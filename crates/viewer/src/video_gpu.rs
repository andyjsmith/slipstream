//! Linux and macOS: decoding through FFmpeg, on the GPU where possible, and display through Vulkan, Metal or OpenGL.
//!
//! The remote picture lives in `canvas`. Video fills in the blocks that changed, exact pixels replace
//! blocks that stopped moving, and the canvas is what gets drawn in the window.

use crate::{layout::{fit_below, merge_rows, Area}, screen::Overlay};
use anyhow::{bail, ensure, Context, Result};
use egui_wgpu::{Renderer, ScreenDescriptor};
use slip_proto::tiles::Tile;
use std::{ffi::{c_char, c_int, CStr}, sync::Arc};
use wgpu::*;

const SHADERS: &str = r"
@group(0) @binding(0) var smooth_: sampler;
@group(0) @binding(1) var tex0: texture_2d<f32>;
@group(0) @binding(2) var tex1: texture_2d<f32>;
struct V { @builtin(position) pos: vec4f, @location(0) uv: vec2f }
// One triangle that covers the whole target.
@vertex fn vs(@builtin(vertex_index) i: u32) -> V {
    let uv = vec2f(f32((i << 1) & 2), f32(i & 2));
    return V(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}
// BT.709 video levels to full-range colour.
@fragment fn video(v: V) -> @location(0) vec4f {
    let y = (textureLoad(tex0, vec2i(v.pos.xy), 0).r - 16.0 / 255.0) * (255.0 / 219.0);
    let c = (textureSampleLevel(tex1, smooth_, v.uv, 0).rg - 128.0 / 255.0) * (255.0 / 224.0);
    return vec4f(y + 1.5748 * c.y, y - 0.1873 * c.x - 0.4681 * c.y, y + 1.8556 * c.x, 1);
}
@fragment fn copy(v: V) -> @location(0) vec4f { return vec4f(textureSampleLevel(tex0, smooth_, v.uv, 0).rgb, 1); }
";

#[repr(C)]
#[derive(Default)]
struct Picture {
    plane: [Option<std::ptr::NonNull<u8>>; 3],
    stride: [c_int; 3],
    width: c_int,
    height: c_int,
    nv12: c_int,
}
enum Raw {}
extern "C" {
    fn slip_decoder_new(gpu: c_int, how: *mut *const c_char) -> *mut Raw;
    fn slip_decoder_free(d: *mut Raw);
    fn slip_decode(d: *mut Raw, data: *const u8, len: c_int, out: *mut Picture) -> c_int;
}
/// FFmpeg reads a little past the end.
const PADDING: usize = 64;

struct Decoder(*mut Raw, Option<String>);
// SAFETY: used by one thread at a time.
unsafe impl Send for Decoder {}
impl Decoder {
    fn new(gpu: bool) -> Result<Self> {
        let mut how = std::ptr::null();
        // SAFETY: the name is a constant inside FFmpeg.
        unsafe {
            let d = slip_decoder_new(gpu.into(), &mut how);
            ensure!(!d.is_null(), "FFmpeg has no H.264 decoder");
            Ok(Self(d, (!how.is_null()).then(|| CStr::from_ptr(how).to_string_lossy().into_owned())))
        }
    }
}
impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: made by the matching call, and freed once.
        unsafe { slip_decoder_free(self.0) };
    }
}

struct Canvas {
    size: (u32, u32),
    tex: Texture,
    view: TextureView,
    luma: Texture,
    chroma: Texture,
    from_video: BindGroup,
    to_window: BindGroup,
}

/// The part that has to be made on the window's own thread.
pub struct Surface {
    instance: Instance,
    surface: wgpu::Surface<'static>,
}

impl Surface {
    pub fn new(window: &Arc<winit::window::Window>, display: Box<dyn wgpu::wgt::WgpuHasDisplayHandle>) -> Result<Self> {
        let instance = Instance::new(InstanceDescriptor::new_with_display_handle_from_env(display));
        let surface = instance.create_surface(window.clone()).context("no graphics interface for this window")?;
        Ok(Self { instance, surface })
    }
}

pub struct Video {
    device: Device,
    queue: Queue,
    surface: wgpu::Surface<'static>,
    config: SurfaceConfiguration,
    layout: BindGroupLayout,
    sampler: Sampler,
    video_pipeline: RenderPipeline,
    copy_pipeline: RenderPipeline,
    ui: Renderer,
    overlay: Option<Overlay>,
    gpu: bool,
    decoder: Option<Decoder>,
    canvas: Option<Canvas>,
    /// Changed areas whose picture has not come out of the decoder yet.
    pending: Vec<Tile>,
    packet: Vec<u8>,
    chroma: Vec<u8>,
}

const CANVAS: TextureFormat = TextureFormat::Bgra8Unorm;

fn extent((width, height): (u32, u32)) -> Extent3d {
    Extent3d { width, height, depth_or_array_layers: 1 }
}

impl Video {
    pub fn new(s: Surface, window: (u32, u32), no_gpu: bool) -> Result<Self> {
        let Surface { instance, surface } = s;
        let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .context("no way to draw was found")?;
        println!("drawing with {} ({})", adapter.get_info().name, adapter.get_info().backend);
        let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
            required_limits: Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))?;
        let caps = surface.get_capabilities(&adapter);
        // Colours are passed on as they are, so the plain formats are the right ones.
        let format = [TextureFormat::Bgra8Unorm, TextureFormat::Rgba8Unorm].into_iter().find(|f| caps.formats.contains(f));
        let format = format.or(caps.formats.first().copied()).context("the window takes no pictures")?;
        let mode = [PresentMode::Mailbox, PresentMode::Immediate].into_iter().find(|m| caps.present_modes.contains(m));
        let mut config = surface.get_default_config(&adapter, window.0.max(1), window.1.max(1)).context("the window takes no pictures")?;
        (config.format, config.view_formats) = (format, vec![]);
        config.present_mode = mode.unwrap_or(PresentMode::Fifo);
        config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &config);

        let texture = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true }, view_dimension: TextureViewDimension::D2, multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0, visibility: ShaderStages::FRAGMENT, ty: BindingType::Sampler(SamplerBindingType::Filtering), count: None,
                },
                texture(1),
                texture(2),
            ],
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(SHADERS.into()) });
        let pipes = device.create_pipeline_layout(&PipelineLayoutDescriptor { bind_group_layouts: &[Some(&layout)], ..Default::default() });
        let pipeline = |entry: &str, format: TextureFormat| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: None,
                layout: Some(&pipes),
                vertex: VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &shader, entry_point: Some(entry), compilation_options: Default::default(), targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (video_pipeline, copy_pipeline) = (pipeline("video", CANVAS), pipeline("copy", format));
        let sampler = device.create_sampler(&SamplerDescriptor { mag_filter: FilterMode::Linear, min_filter: FilterMode::Linear, ..Default::default() });
        let ui = Renderer::new(&device, format, Default::default());
        Ok(Self {
            device, queue, surface, config, layout, sampler, video_pipeline, copy_pipeline, ui, overlay: None, gpu: !no_gpu, decoder: None,
            canvas: None, pending: vec![], packet: vec![], chroma: vec![],
        })
    }

    /// How pictures are decoded, for people wondering why it is slow.
    pub fn describe(&self) -> String {
        match &self.decoder {
            Some(Decoder(_, Some(how))) => format!("GPU ({how})"),
            _ => "CPU".into(),
        }
    }

    /// Starts over with a fresh decoder. The next frame must be a keyframe.
    pub fn reset(&mut self) {
        self.decoder = None;
    }

    pub fn clear(&mut self) {
        self.reset();
        self.canvas = None;
    }

    pub fn size(&self) -> Option<(u32, u32)> {
        self.canvas.as_ref().map(|c| c.size)
    }

    fn texture(&self, size: (u32, u32), format: TextureFormat, more: TextureUsages) -> Texture {
        self.device.create_texture(&TextureDescriptor {
            label: None, size: extent(size), mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2, format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | more, view_formats: &[],
        })
    }

    /// Prepares for pictures of this size.
    pub fn set_size(&mut self, size: (u32, u32)) -> Result<()> {
        if self.size() == Some(size) {
            return Ok(());
        }
        let most = self.device.limits().max_texture_dimension_2d;
        ensure!((16..=most).contains(&size.0) && (16..=most).contains(&size.1), "unusable picture size {size:?}");
        self.decoder = None;
        self.pending.clear();
        let tex = self.texture(size, CANVAS, TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC);
        let luma = self.texture(size, TextureFormat::R8Unorm, TextureUsages::empty());
        let chroma = self.texture((size.0.div_ceil(2), size.1.div_ceil(2)), TextureFormat::Rg8Unorm, TextureUsages::empty());
        let view = tex.create_view(&Default::default());
        let group = |a: &TextureView, b: &TextureView| {
            self.device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &self.layout,
                entries: &[
                    BindGroupEntry { binding: 0, resource: BindingResource::Sampler(&self.sampler) },
                    BindGroupEntry { binding: 1, resource: BindingResource::TextureView(a) },
                    BindGroupEntry { binding: 2, resource: BindingResource::TextureView(b) },
                ],
            })
        };
        let (y, uv) = (luma.create_view(&Default::default()), chroma.create_view(&Default::default()));
        let (from_video, to_window) = (group(&y, &uv), group(&view, &uv));
        self.canvas = Some(Canvas { size, tex, view, luma, chroma, from_video, to_window });
        Ok(())
    }

    fn write(&self, tex: &Texture, at: (u32, u32), size: (u32, u32), data: &[u8], stride: u32) {
        self.queue.write_texture(
            TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: Origin3d { x: at.0, y: at.1, z: 0 }, aspect: TextureAspect::All },
            data,
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            extent(size),
        );
    }

    /// Decodes one frame and puts its changed areas on the canvas. Returns whether a picture came out.
    pub fn decode(&mut self, data: &[u8], changed: Vec<Tile>) -> Result<bool> {
        let size = self.size().context("no picture size yet")?;
        self.pending.extend(changed);
        self.packet.clear();
        self.packet.extend_from_slice(data);
        self.packet.resize(data.len() + PADDING, 0);
        let mut p = Picture::default();
        let r = loop {
            let d = match &self.decoder {
                Some(d) => d,
                None => self.decoder.insert(Decoder::new(self.gpu)?),
            };
            // SAFETY: the data is padded as FFmpeg wants it.
            let r = unsafe { slip_decode(d.0, self.packet.as_ptr(), data.len() as c_int, &mut p) };
            if r < 0 && d.1.is_some() {
                eprintln!("decoding on the CPU, because the GPU decoder failed (code {r})");
                (self.gpu, self.decoder) = (false, None);
                continue;
            }
            break r;
        };
        ensure!(r >= 0, "FFmpeg error {r}");
        if r == 0 {
            return Ok(false);
        }
        let (w, h) = (p.width as u32, p.height as u32);
        if w < size.0 || h < size.1 {
            bail!("the picture is {w}x{h} instead of {}x{}", size.0, size.1);
        }
        let half = (size.0.div_ceil(2), size.1.div_ceil(2));
        let plane = |i: usize, bytes: u32, rows: u32| {
            let stride = p.stride[i] as usize;
            let start = p.plane[i].context("a part of the picture is missing")?;
            // SAFETY: FFmpeg holds this many rows, the last of which may end where the picture does.
            anyhow::Ok(unsafe { std::slice::from_raw_parts(start.as_ptr(), stride * (rows as usize - 1) + bytes as usize) })
        };
        let c = self.canvas.as_ref().context("no canvas")?;
        self.write(&c.luma, (0, 0), size, plane(0, size.0, size.1)?, p.stride[0] as u32);
        if p.nv12 != 0 {
            self.write(&c.chroma, (0, 0), half, plane(1, half.0 * 2, half.1)?, p.stride[1] as u32);
        } else {
            let (u, v) = (plane(1, half.0, half.1)?, plane(2, half.0, half.1)?);
            self.chroma.resize((half.0 * half.1 * 2) as usize, 0);
            let rows = u.chunks(p.stride[1] as usize).zip(v.chunks(p.stride[2] as usize));
            for (out, (u, v)) in self.chroma.chunks_exact_mut(half.0 as usize * 2).zip(rows) {
                for (o, (u, v)) in out.chunks_exact_mut(2).zip(u.iter().zip(v)) {
                    (o[0], o[1]) = (*u, *v);
                }
            }
            self.write(&c.chroma, (0, 0), half, &self.chroma, half.0 * 2);
        }
        let mut e = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin(&mut e, &c.view, LoadOp::Load);
            pass.set_pipeline(&self.video_pipeline);
            pass.set_bind_group(0, &c.from_video, &[]);
            for t in merge_rows(std::mem::take(&mut self.pending)) {
                pass.set_scissor_rect(t.x, t.y, t.w, t.h);
                pass.draw(0..3, 0..1);
            }
        }
        // Right away: exact pixels written next must come after this.
        self.queue.submit([e.finish()]);
        Ok(true)
    }

    /// Puts exact pixels on the canvas. `bgra` holds all tiles one after the other.
    pub fn exact(&mut self, tiles: &[Tile], bgra: &[u8]) -> Result<()> {
        let c = self.canvas.as_ref().context("no canvas")?;
        let mut rest = bgra;
        for t in tiles {
            ensure!(t.x + t.w <= c.size.0 && t.y + t.h <= c.size.1, "exact pixels outside the picture");
            let (now, after) = rest.split_at_checked((t.w * t.h * 4) as usize).context("exact pixels are missing")?;
            rest = after;
            self.write(&c.tex, (t.x, t.y), (t.w, t.h), now, t.w * 4);
        }
        Ok(())
    }

    pub fn resize(&mut self, window: (u32, u32)) -> Result<()> {
        if window != (self.config.width, self.config.height) && window.0 > 0 && window.1 > 0 {
            (self.config.width, self.config.height) = window;
            self.surface.configure(&self.device, &self.config);
        }
        Ok(())
    }

    /// Takes the controls to draw on top from now on.
    pub fn overlay(&mut self, mut o: Overlay) -> Result<()> {
        for (id, deltas) in o.textures.set.drain() {
            for d in deltas {
                self.ui.update_texture(&self.device, &self.queue, id, &d);
            }
        }
        // The last picture that used these was drawn already.
        for id in o.textures.free.drain() {
            self.ui.free_texture(&id);
        }
        self.overlay = Some(o);
        Ok(())
    }

    /// Draws the canvas and shows it without waiting for the display.
    pub fn present(&mut self) -> Result<()> {
        let mut tries = 0;
        let frame = loop {
            match self.surface.get_current_texture() {
                CurrentSurfaceTexture::Success(t) => break t,
                CurrentSurfaceTexture::Suboptimal(t) if tries > 0 => break t,
                CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return Ok(()),
                other => {
                    tries += 1;
                    ensure!(tries < 4, "the window cannot be drawn to any longer");
                    drop(other);
                    self.surface.configure(&self.device, &self.config);
                }
            }
        };
        let size = [self.config.width, self.config.height];
        let view = frame.texture.create_view(&Default::default());
        let mut e = self.device.create_command_encoder(&Default::default());
        let screen = self.overlay.as_ref().map(|o| ScreenDescriptor { size_in_pixels: size, pixels_per_point: o.pixels_per_point });
        let mut before = vec![];
        if let (Some(o), Some(s)) = (&self.overlay, &screen) {
            before = self.ui.update_buffers(&self.device, &self.queue, &mut e, &o.shapes, s);
        }
        {
            let mut pass = begin(&mut e, &view, LoadOp::Clear(Color::BLACK)).forget_lifetime();
            if let Some(c) = &self.canvas {
                let top = self.overlay.as_ref().map_or(0, |o| o.top);
                let Area { x, y, w, h } = fit_below(top as i32, (size[0] as i32, size[1] as i32), (c.size.0 as i32, c.size.1 as i32));
                // The area may reach past a small window by a few pixels, which is allowed for the viewport only.
                pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
                pass.set_pipeline(&self.copy_pipeline);
                pass.set_bind_group(0, &c.to_window, &[]);
                pass.draw(0..3, 0..1);
                pass.set_viewport(0.0, 0.0, size[0] as f32, size[1] as f32, 0.0, 1.0);
            }
            if let (Some(o), Some(s)) = (&self.overlay, &screen) {
                self.ui.render(&mut pass, &o.shapes, s);
            }
        }
        self.queue.submit(before.into_iter().chain([e.finish()]));
        self.queue.present(frame);
        Ok(())
    }

    /// Reads back the canvas as raw BGRA, to check the whole chain in tests.
    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        let c = self.canvas.as_ref().context("nothing decoded yet")?;
        let stride = (c.size.0 * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&BufferDescriptor {
            label: None, size: u64::from(stride * c.size.1), usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        let mut e = self.device.create_command_encoder(&Default::default());
        e.copy_texture_to_buffer(
            c.tex.as_image_copy(),
            TexelCopyBufferInfo { buffer: &buffer, layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None } },
            extent(c.size),
        );
        self.queue.submit([e.finish()]);
        buffer.slice(..).map_async(MapMode::Read, |_| {});
        self.device.poll(PollType::wait_indefinitely())?;
        let data = buffer.slice(..).get_mapped_range()?;
        let out: Vec<u8> = data.chunks(stride as usize).flat_map(|r| &r[..c.size.0 as usize * 4]).copied().collect();
        std::fs::write(path, out).with_context(|| format!("write {}", path.display()))
    }
}

fn begin<'a>(e: &'a mut CommandEncoder, view: &TextureView, load: LoadOp<Color>) -> RenderPass<'a> {
    e.begin_render_pass(&RenderPassDescriptor {
        color_attachments: &[Some(RenderPassColorAttachment {
            view, depth_slice: None, resolve_target: None, ops: Operations { load, store: StoreOp::Store },
        })],
        ..Default::default()
    })
}
