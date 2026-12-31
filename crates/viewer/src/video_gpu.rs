//! Linux and macOS: decoding through FFmpeg, on the GPU where possible, and display through Vulkan, Metal or OpenGL.
//!
//! The remote picture lives in `canvas`. Video fills in the blocks that changed, exact pixels replace
//! blocks that stopped moving, and the canvas is what gets drawn in the window.

use crate::{layout::{fit_below, Area}, screen::Overlay};
use anyhow::{ensure, Context, Result};
use egui_wgpu::{Renderer, ScreenDescriptor};
use slip_client::{canvas::{merge_rows, Chroma}, decoder::Decoder, stills::Stills};
use slip_proto::tiles::{Move, Tile};
use std::sync::Arc;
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
// BT.709 video levels to full-range color.
@fragment fn video(v: V) -> @location(0) vec4f {
    let y = (textureLoad(tex0, vec2i(v.pos.xy), 0).r - 16.0 / 255.0) * (255.0 / 219.0);
    let c = (textureSampleLevel(tex1, smooth_, v.uv, 0).rg - 128.0 / 255.0) * (255.0 / 224.0);
    return vec4f(y + 1.5748 * c.y, y - 0.1873 * c.x - 0.4681 * c.y, y + 1.8556 * c.x, 1);
}
@fragment fn copy(v: V) -> @location(0) vec4f { return vec4f(textureSampleLevel(tex0, smooth_, v.uv, 0).rgb, 1); }
";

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
    #[cfg(target_os = "linux")]
    x11: Option<u32>,
}

/// A window that gets its pictures from us, not from the graphics driver.
#[cfg(target_os = "linux")]
struct Direct {
    window: crate::window_x11::Window,
    /// As large as the window. For what is not just a part of the canvas.
    whole: Option<Texture>,
    /// How the pictures get out of the textures.
    out: Option<Buffer>,
}

impl Surface {
    pub fn new(window: &Arc<winit::window::Window>, display: Box<dyn wgpu::wgt::WgpuHasDisplayHandle>) -> Result<Self> {
        let instance = Instance::new(InstanceDescriptor::new_with_display_handle_from_env(display));
        let surface = instance.create_surface(window.clone()).context("no graphics interface for this window")?;
        #[cfg(target_os = "linux")]
        let x11 = {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match window.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Xlib(h)) => Some(h.window as u32),
                Ok(RawWindowHandle::Xcb(h)) => Some(h.window.get()),
                _ => None,
            }
        };
        Ok(Self {
            instance,
            surface,
            #[cfg(target_os = "linux")]
            x11,
        })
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
    decoder: Decoder,
    canvas: Option<Canvas>,
    /// Where moved areas are kept on their way.
    lifted: Option<Texture>,
    /// Changed areas whose picture has not come out of the decoder yet.
    pending: Vec<Tile>,
    chroma: Vec<u8>,
    /// The window takes the canvas as it is.
    plain: bool,
    #[cfg(target_os = "linux")]
    direct: Option<Direct>,
    /// What changed on the canvas since it was last shown.
    changed: Vec<Tile>,
    /// More than that looks different now.
    anew: bool,
}

const CANVAS: TextureFormat = TextureFormat::Bgra8Unorm;

fn extent((width, height): (u32, u32)) -> Extent3d {
    Extent3d { width, height, depth_or_array_layers: 1 }
}

impl Video {
    pub fn new(s: Surface, window: (u32, u32), no_gpu: bool) -> Result<Self> {
        #[cfg(target_os = "linux")]
        let x11 = s.x11;
        let Surface { instance, surface, .. } = s;
        let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .context("no way to draw was found")?;
        #[cfg(target_os = "linux")]
        let direct = x11.filter(|_| adapter.get_info().device_type == DeviceType::Cpu).and_then(|w| {
            let window = crate::window_x11::Window::new(w).inspect_err(|e| eprintln!("pictures go through the driver: {e:#}")).ok()?;
            Some(Direct { window, whole: None, out: None })
        });
        println!("drawing with {} ({})", adapter.get_info().name, adapter.get_info().backend);
        let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
            required_limits: Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))?;
        let caps = surface.get_capabilities(&adapter);
        // Colors are passed on as they are, so the plain formats are the right ones.
        let format = [TextureFormat::Bgra8Unorm, TextureFormat::Rgba8Unorm].into_iter().find(|f| caps.formats.contains(f));
        let format = format.or(caps.formats.first().copied()).context("the window takes no pictures")?;
        let mode = [PresentMode::Mailbox, PresentMode::Immediate].into_iter().find(|m| caps.present_modes.contains(m));
        let mut config = surface.get_default_config(&adapter, window.0.max(1), window.1.max(1)).context("the window takes no pictures")?;
        (config.format, config.view_formats) = (format, vec![]);
        // Without a GPU, copying the picture as it is takes far less time than drawing it.
        let plain = format == CANVAS && caps.usages.contains(TextureUsages::COPY_DST);
        if plain {
            config.usage |= TextureUsages::COPY_DST;
        }
        config.present_mode = mode.unwrap_or(PresentMode::Fifo);
        config.desired_maximum_frame_latency = 1;
        #[cfg(target_os = "linux")]
        let (is_direct, format, plain) = if direct.is_some() { (true, CANVAS, true) } else { (false, format, plain) };
        #[cfg(not(target_os = "linux"))]
        let is_direct = false;
        if !is_direct {
            surface.configure(&device, &config);
        }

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
            device, queue, surface, config, layout, sampler, video_pipeline, copy_pipeline, ui, overlay: None, decoder: Decoder::new(!no_gpu),
            canvas: None, lifted: None, pending: vec![], chroma: vec![], plain,
            #[cfg(target_os = "linux")]
            direct,
            changed: vec![], anew: true,
        })
    }

    /// How pictures are decoded, for people wondering why it is slow.
    pub fn describe(&self) -> String {
        self.decoder.describe()
    }

    /// Whether the GPU can decode. None if nobody knows yet.
    pub fn hardware(&self) -> Option<bool> {
        self.decoder.hardware()
    }

    /// Whether to decode on the GPU if possible. The next frame must be a keyframe.
    pub fn use_hardware(&mut self, on: bool) {
        self.decoder.use_hardware(on);
    }

    /// Starts over with a fresh decoder. The next frame must be a keyframe.
    pub fn reset(&mut self) {
        self.decoder.reset();
    }

    pub fn clear(&mut self) {
        self.reset();
        self.lifted = None;
        self.canvas = None;
        self.anew = true;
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
        self.decoder.reset();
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
        self.anew = true;
        self.canvas = Some(Canvas { size, tex, view, luma, chroma, from_video, to_window });
        Ok(())
    }

    fn write(queue: &Queue, tex: &Texture, at: (u32, u32), size: (u32, u32), data: &[u8], stride: u32) {
        queue.write_texture(
            TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: Origin3d { x: at.0, y: at.1, z: 0 }, aspect: TextureAspect::All },
            data,
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            extent(size),
        );
    }

    /// Decodes one frame and puts its changed areas on the canvas. Returns whether a picture came out.
    pub fn decode(&mut self, data: &[u8], changed: Vec<Tile>) -> Result<bool> {
        let c = self.canvas.as_ref().context("no picture size yet")?;
        self.pending.extend(changed);
        let Some(p) = self.decoder.decode(data, c.size)? else { return Ok(false) };
        let half = (c.size.0.div_ceil(2), c.size.1.div_ceil(2));
        Self::write(&self.queue, &c.luma, (0, 0), c.size, p.luma.0, p.luma.1 as u32);
        match p.color {
            Chroma::Pairs(uv, stride) => Self::write(&self.queue, &c.chroma, (0, 0), half, uv, stride as u32),
            Chroma::Apart([(u, su), (v, sv)]) => {
                self.chroma.resize((half.0 * half.1 * 2) as usize, 0);
                let rows = u.chunks(su).zip(v.chunks(sv));
                for (out, (u, v)) in self.chroma.chunks_exact_mut(half.0 as usize * 2).zip(rows) {
                    for (o, (u, v)) in out.chunks_exact_mut(2).zip(u.iter().zip(v)) {
                        (o[0], o[1]) = (*u, *v);
                    }
                }
                Self::write(&self.queue, &c.chroma, (0, 0), half, &self.chroma, half.0 * 2);
            }
        }
        let mut e = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin(&mut e, &c.view, LoadOp::Load);
            pass.set_pipeline(&self.video_pipeline);
            pass.set_bind_group(0, &c.from_video, &[]);
            for t in merge_rows(std::mem::take(&mut self.pending)) {
                pass.set_scissor_rect(t.x, t.y, t.w, t.h);
                pass.draw(0..3, 0..1);
                self.changed.push(t);
            }
        }
        // Right away: exact pixels written next must come after this.
        self.queue.submit([e.finish()]);
        Ok(true)
    }

    /// Whether the decoder took pictures that it has not given back yet.
    pub fn behind(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Copies areas within the canvas, all of them inside it. Comes before the video of the same update.
    pub fn shift(&mut self, moves: &[Move]) -> Result<()> {
        let size = self.size().context("no canvas")?;
        // By way of another texture, because areas may overlap.
        if self.lifted.as_ref().is_none_or(|t| (t.width(), t.height()) != size) {
            self.lifted = Some(self.texture(size, CANVAS, TextureUsages::COPY_SRC));
        }
        let (c, lifted) = (self.canvas.as_ref().context("no canvas")?, self.lifted.as_ref().context("no texture")?);
        let mut e = self.device.create_command_encoder(&Default::default());
        let mut copy = |from: &Texture, to: &Texture, a: Tile, b: Tile| {
            let at = |t: Tile| Origin3d { x: t.x, y: t.y, z: 0 };
            e.copy_texture_to_texture(
                TexelCopyTextureInfo { origin: at(a), ..from.as_image_copy() }, TexelCopyTextureInfo { origin: at(b), ..to.as_image_copy() }, extent((a.w, a.h)),
            );
        };
        moves.iter().for_each(|m| copy(&c.tex, lifted, m.from(), m.from()));
        moves.iter().for_each(|m| copy(lifted, &c.tex, m.from(), m.to));
        self.changed.extend(moves.iter().map(|m| m.to));
        self.queue.submit([e.finish()]);
        Ok(())
    }

    /// Puts exact pixels on the canvas. `bgra` holds all tiles one after the other.
    pub fn exact(&mut self, tiles: &[Tile], bgra: &[u8]) -> Result<()> {
        let c = self.canvas.as_ref().context("no canvas")?;
        let mut rest = bgra;
        for t in tiles {
            ensure!(t.x + t.w <= c.size.0 && t.y + t.h <= c.size.1, "exact pixels outside the picture");
            let (now, after) = rest.split_at_checked((t.w * t.h * 4) as usize).context("exact pixels are missing")?;
            rest = after;
            Self::write(&self.queue, &c.tex, (t.x, t.y), (t.w, t.h), now, t.w * 4);
            self.changed.push(*t);
        }
        Ok(())
    }

    /// Puts the parts of a still image in place.
    pub fn stills(&mut self, s: &Stills) -> Result<()> {
        s.replace(&mut self.pending);
        let c = self.canvas.as_ref().context("no canvas")?;
        for (t, at) in &s.parts {
            ensure!(t.x + t.w <= c.size.0 && t.y + t.h <= c.size.1, "still image outside the picture");
            Self::write(&self.queue, &c.tex, (t.x, t.y), (t.w, t.h), &s.bgra[*at..], s.stride as u32);
            self.changed.push(*t);
        }
        Ok(())
    }

    pub fn resize(&mut self, window: (u32, u32)) -> Result<()> {
        if window != (self.config.width, self.config.height) && window.0 > 0 && window.1 > 0 {
            (self.config.width, self.config.height) = window;
            if !self.is_direct() {
                self.surface.configure(&self.device, &self.config);
            }
        }
        // Also comes when parts of the window were lost.
        self.anew = true;
        Ok(())
    }

    fn is_direct(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.direct.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Takes the controls to draw on top from now on. Returns whether they look different.
    pub fn overlay(&mut self, mut o: Overlay) -> Result<bool> {
        let same = o.textures.set.is_empty() && self.overlay.as_ref().is_some_and(|was| was.looks_like(&o));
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
        self.anew |= !same;
        Ok(!same)
    }

    /// Draws the canvas and shows it without waiting for the display.
    pub fn present(&mut self) -> Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(mut d) = self.direct.take() {
            let r = self.present_directly(&mut d);
            self.direct = Some(d);
            return r;
        }
        self.changed.clear();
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
        self.draw(&frame.texture);
        self.queue.present(frame);
        Ok(())
    }

    /// Hands over what changed, or everything if that is not only on the canvas.
    #[cfg(target_os = "linux")]
    fn present_directly(&mut self, d: &mut Direct) -> Result<()> {
        let (width, height) = (self.config.width, self.config.height);
        let stride = (width * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
        if d.whole.as_ref().is_none_or(|t| (t.width(), t.height()) != (width, height)) {
            d.whole = Some(self.texture((width, height), CANVAS, TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC));
            d.out = Some(self.device.create_buffer(&BufferDescriptor {
                label: None, size: u64::from(stride * height), usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ, mapped_at_creation: false,
            }));
            self.anew = true;
        }
        let (whole, out) = (d.whole.as_ref().context("no texture")?, d.out.as_ref().context("no buffer")?);
        let changed = merge_rows(std::mem::take(&mut self.changed));
        let parts = if std::mem::take(&mut self.anew) || changed.is_empty() { None } else { self.parts(&changed) };
        let (from, by, areas) = match (parts, &self.canvas) {
            (Some((areas, by)), Some(c)) => (&c.tex, by, areas),
            _ => {
                self.draw(whole);
                (whole, (0, 0), vec![Area { x: 0, y: 0, w: width as i32, h: height as i32 }])
            }
        };
        let mut e = self.device.create_command_encoder(&Default::default());
        for a in &areas {
            let origin = Origin3d { x: (a.x - by.0) as u32, y: (a.y - by.1) as u32, z: 0 };
            let layout = TexelCopyBufferLayout {
                offset: a.y as u64 * u64::from(stride) + a.x as u64 * 4, bytes_per_row: Some(stride), rows_per_image: None,
            };
            e.copy_texture_to_buffer(
                TexelCopyTextureInfo { origin, ..from.as_image_copy() }, TexelCopyBufferInfo { buffer: out, layout }, extent((a.w as u32, a.h as u32)),
            );
        }
        self.queue.submit([e.finish()]);
        out.slice(..).map_async(MapMode::Read, |_| {});
        self.device.poll(PollType::wait_indefinitely())?;
        let shown = d.window.show(&out.slice(..).get_mapped_range()?, stride as usize, &areas);
        out.unmap();
        shown
    }

    /// Where these areas of the canvas are in the window, and where the canvas is. None if that takes more than copying them.
    #[cfg(target_os = "linux")]
    fn parts(&self, changed: &[Tile]) -> Option<(Vec<Area>, (i32, i32))> {
        let (at, true) = self.place()? else { return None };
        let areas: Vec<Area> = changed.iter().map(|t| Area { x: at.x + t.x as i32, y: at.y + t.y as i32, w: t.w as i32, h: t.h as i32 }).collect();
        let controls = self.overlay.iter().flat_map(|o| o.places());
        for c in controls {
            if areas.iter().any(|a| a.x < c.x + c.w && c.x < a.x + a.w && a.y < c.y + c.h && c.y < a.y + a.h) {
                return None;
            }
        }
        Some((areas, (at.x, at.y)))
    }

    /// Where the canvas goes in the window, and whether it can be copied there as it is.
    fn place(&self) -> Option<(Area, bool)> {
        let (c, size) = (self.canvas.as_ref()?, (self.config.width as i32, self.config.height as i32));
        let top = self.overlay.as_ref().map_or(0, |o| o.top);
        let a = fit_below(top as i32, size, (c.size.0 as i32, c.size.1 as i32));
        let inside = a.x >= 0 && a.y >= 0 && a.x + a.w <= size.0 && a.y + a.h <= size.1;
        Some((a, self.plain && inside && (a.w, a.h) == (c.size.0 as i32, c.size.1 as i32)))
    }

    /// Draws everything on a texture as large as the window.
    fn draw(&mut self, target: &Texture) {
        let size = [self.config.width, self.config.height];
        let view = target.create_view(&Default::default());
        let mut e = self.device.create_command_encoder(&Default::default());
        let screen = self.overlay.as_ref().map(|o| ScreenDescriptor { size_in_pixels: size, pixels_per_point: o.pixels_per_point });
        let mut before = vec![];
        if let (Some(o), Some(s)) = (&self.overlay, &screen) {
            before = self.ui.update_buffers(&self.device, &self.queue, &mut e, &o.shapes, s);
        }
        let place = self.place();
        let area = self.canvas.as_ref().zip(place.map(|p| p.0));
        let same = area.as_ref().filter(|_| place.is_some_and(|p| p.1));
        if let Some((c, a)) = same {
            if c.size != size.into() {
                drop(begin(&mut e, &view, LoadOp::Clear(Color::BLACK)));
            }
            let mut to = target.as_image_copy();
            to.origin = Origin3d { x: a.x as u32, y: a.y as u32, z: 0 };
            e.copy_texture_to_texture(c.tex.as_image_copy(), to, extent(c.size));
        }
        let controls = self.overlay.as_ref().is_some_and(|o| !o.shapes.is_empty());
        if same.is_none() || controls {
            let load = if same.is_some() { LoadOp::Load } else { LoadOp::Clear(Color::BLACK) };
            let mut pass = begin(&mut e, &view, load).forget_lifetime();
            if let (Some((c, area)), None) = (&area, same) {
                let Area { x, y, w, h } = *area;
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
