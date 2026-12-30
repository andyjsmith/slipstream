//! Draws the desktop and its pointer.

use anyhow::{ensure, Context, Result};
use slip_proto::{tiles::Tile, CursorImage};
use wgpu::*;

const SHADERS: &str = r"
struct Place { rect: vec4f, window: vec2f, unused: vec2f }
@group(0) @binding(0) var linear_: sampler;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var<uniform> place: Place;
struct V { @builtin(position) pos: vec4f, @location(0) uv: vec2f }
@vertex fn vs(@builtin(vertex_index) i: u32) -> V {
    let uv = vec2f(f32(i & 1), f32(i >> 1));
    let p = (place.rect.xy + uv * place.rect.zw) / place.window;
    return V(vec4f(p * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}
@fragment fn fs(v: V) -> @location(0) vec4f {
    // Where the picture is drawn smaller than it is, four places in each pixel, or thin lines would come and go.
    let size = vec2f(textureDimensions(tex));
    let by = max(size / place.rect.zw - 1.0, vec2f(0)) * 0.25 / size;
    let sum = (textureSampleLevel(tex, linear_, v.uv - by, 0) + textureSampleLevel(tex, linear_, v.uv + by, 0)
        + textureSampleLevel(tex, linear_, v.uv + vec2f(by.x, -by.y), 0) + textureSampleLevel(tex, linear_, v.uv + vec2f(-by.x, by.y), 0));
    return 0.25 * sum.bgra;
}
";

/// The pictures are BGRA, and the shader swaps that. OpenGL on phones has BGRA only as an extension, which does not work everywhere.
const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

/// A picture and where it goes.
struct Sheet {
    size: (u32, u32),
    tex: Texture,
    place: Buffer,
    group: BindGroup,
}

/// Everything but the window, which comes and goes.
pub struct Gpu {
    pub device: Device,
    pub queue: Queue,
    layout: BindGroupLayout,
    sampler: Sampler,
    pipeline: RenderPipeline,
    format: TextureFormat,
    desktop: Option<Sheet>,
    cursor: Option<(Sheet, (f32, f32))>,
}

/// The part that belongs to the drawing thread alone, since it waits for the display.
pub struct Window {
    surface: Surface<'static>,
    config: SurfaceConfiguration,
}

/// Where things are drawn, in pixels of the window.
pub struct Scene {
    pub desktop: [f32; 4],
    pub scale: f32,
    pub density: f32,
    pub pointer: Option<(f32, f32)>,
}

fn extent((width, height): (u32, u32)) -> Extent3d {
    Extent3d { width, height, depth_or_array_layers: 1 }
}

/// A few areas that hold all of these. Each one costs the graphics driver far more than some pixels that did not change.
fn bands(changed: &[Tile], height: u32) -> Vec<Tile> {
    const ROWS: u32 = 64;
    // From where to where something changed, for each band of rows.
    let mut all = vec![(u32::MAX, 0u32); height.div_ceil(ROWS) as usize];
    for t in changed.iter().filter(|t| t.w > 0 && t.h > 0) {
        for band in t.y / ROWS..=(t.y + t.h - 1) / ROWS {
            if let Some(b) = all.get_mut(band as usize) {
                *b = (b.0.min(t.x), b.1.max(t.x + t.w));
            }
        }
    }
    let mut out: Vec<Tile> = vec![];
    for (i, (left, right)) in all.into_iter().enumerate().filter(|(_, b)| b.0 < b.1) {
        let y = i as u32 * ROWS;
        let (h, w) = (ROWS.min(height - y), right - left);
        match out.last_mut() {
            Some(o) if o.y + o.h == y && (o.x, o.w) == (left, w) => o.h += h,
            _ => out.push(Tile { x: left, y, w, h }),
        }
    }
    out
}

impl Window {
    /// Also sets up the GPU, unless there is one that can draw here.
    pub fn new(instance: &Instance, surface: Surface<'static>, size: (u32, u32), old: Option<Gpu>) -> Result<(Self, Gpu)> {
        let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::LowPower, compatible_surface: Some(&surface), ..Default::default()
        }))
        .context("no way to draw was found")?;
        let caps = surface.get_capabilities(&adapter);
        let format = [TextureFormat::Bgra8Unorm, TextureFormat::Rgba8Unorm].into_iter().find(|f| caps.formats.contains(f));
        let format = format.or(caps.formats.first().copied()).context("the window takes no pictures")?;
        let gpu = match old.filter(|g| g.format == format) {
            Some(g) => g,
            None => Gpu::new(&adapter, format)?,
        };
        let mut config = surface.get_default_config(&adapter, size.0.max(1), size.1.max(1)).context("the window takes no pictures")?;
        (config.format, config.view_formats) = (format, vec![]);
        // Newer pictures take the place of those that wait, where the system can do that.
        config.present_mode = if caps.present_modes.contains(&PresentMode::Mailbox) { PresentMode::Mailbox } else { PresentMode::Fifo };
        config.desired_maximum_frame_latency = 1;
        surface.configure(&gpu.device, &config);
        Ok((Self { surface, config }, gpu))
    }

    pub fn resize(&mut self, device: &Device, size: (u32, u32)) {
        (self.config.width, self.config.height) = (size.0.max(1), size.1.max(1));
        self.surface.configure(device, &self.config);
    }

    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// The next picture to draw on. Waits for the display. None if nobody would see it.
    pub fn next(&self, device: &Device) -> Result<Option<SurfaceTexture>> {
        let mut tries = 0;
        loop {
            match self.surface.get_current_texture() {
                CurrentSurfaceTexture::Success(t) => return Ok(Some(t)),
                CurrentSurfaceTexture::Suboptimal(t) if tries > 0 => return Ok(Some(t)),
                CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return Ok(None),
                other => {
                    tries += 1;
                    ensure!(tries < 4, "the window cannot be drawn to any longer");
                    drop(other);
                    self.surface.configure(device, &self.config);
                }
            }
        }
    }
}

impl Gpu {
    fn new(adapter: &Adapter, format: TextureFormat) -> Result<Self> {
        println!("drawing with {} ({})", adapter.get_info().name, adapter.get_info().backend);
        let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
            required_limits: Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()), ..Default::default()
        }))?;
        let entry = |binding, visibility, ty| BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, ShaderStages::FRAGMENT, BindingType::Sampler(SamplerBindingType::Filtering)),
                entry(1, ShaderStages::FRAGMENT, BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true }, view_dimension: TextureViewDimension::D2, multisampled: false,
                }),
                entry(2, ShaderStages::VERTEX_FRAGMENT, BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
            ],
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(SHADERS.into()) });
        let pipes = device.create_pipeline_layout(&PipelineLayoutDescriptor { bind_group_layouts: &[Some(&layout)], ..Default::default() });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: None,
            layout: Some(&pipes),
            vertex: VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: PrimitiveState { topology: PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                // The pointer's colors are multiplied by its alpha already, and the desktop has none.
                targets: &[Some(ColorTargetState { format, blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&SamplerDescriptor { mag_filter: FilterMode::Linear, min_filter: FilterMode::Linear, ..Default::default() });
        Ok(Self { device, queue, layout, sampler, pipeline, format, desktop: None, cursor: None })
    }

    fn sheet(&self, size: (u32, u32)) -> Result<Sheet> {
        let most = self.device.limits().max_texture_dimension_2d;
        ensure!((1..=most).contains(&size.0) && (1..=most).contains(&size.1), "this device cannot draw {}x{}", size.0, size.1);
        let tex = self.device.create_texture(&TextureDescriptor {
            label: None, size: extent(size), mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2, format: FORMAT,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST, view_formats: &[],
        });
        let place = self.device.create_buffer(&BufferDescriptor { label: None, size: 32, usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST, mapped_at_creation: false });
        let group = self.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[
                BindGroupEntry { binding: 0, resource: BindingResource::Sampler(&self.sampler) },
                BindGroupEntry { binding: 1, resource: BindingResource::TextureView(&tex.create_view(&Default::default())) },
                BindGroupEntry { binding: 2, resource: place.as_entire_binding() },
            ],
        });
        Ok(Sheet { size, tex, place, group })
    }

    fn write(&self, sheet: &Sheet, at: Tile, pixels: &[u8]) {
        let stride = sheet.size.0 * 4;
        let start = at.y as usize * stride as usize + at.x as usize * 4;
        self.queue.write_texture(
            TexelCopyTextureInfo { texture: &sheet.tex, mip_level: 0, origin: Origin3d { x: at.x, y: at.y, z: 0 }, aspect: TextureAspect::All },
            &pixels[start..],
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            extent((at.w, at.h)),
        );
    }

    /// Takes over what changed. `pixels` is the whole desktop.
    pub fn show(&mut self, size: (u32, u32), pixels: &[u8], changed: &[Tile]) -> Result<()> {
        let same = self.desktop.as_ref().is_some_and(|d| d.size == size);
        if !same {
            self.desktop = Some(self.sheet(size)?);
        }
        let d = self.desktop.as_ref().context("no desktop")?;
        if same {
            bands(changed, size.1).into_iter().for_each(|t| self.write(d, t, pixels));
        } else {
            self.write(d, Tile { x: 0, y: 0, w: size.0, h: size.1 }, pixels);
        }
        Ok(())
    }

    pub fn set_cursor(&mut self, c: Option<&CursorImage>) {
        // The host's numbers are not trusted to fit its picture.
        let c = c.filter(|c| c.width > 0 && c.height > 0 && c.bgra.len() as u64 == u64::from(c.width) * u64::from(c.height) * 4);
        self.cursor = c.and_then(|c| {
            let s = self.sheet((c.width, c.height)).ok()?;
            self.write(&s, Tile { x: 0, y: 0, w: c.width, h: c.height }, &c.bgra);
            Some((s, (c.hot_x as f32, c.hot_y as f32)))
        });
    }

    pub fn draw(&self, target: &Texture, scene: &Scene) {
        let put = |s: &Sheet, rect: [f32; 4]| {
            let all = [rect[0], rect[1], rect[2], rect[3], target.width() as f32, target.height() as f32, 0.0, 0.0];
            self.queue.write_buffer(&s.place, 0, &all.map(f32::to_ne_bytes).concat());
        };
        let mut e = self.device.create_command_encoder(&Default::default());
        {
            let view = target.create_view(&Default::default());
            let mut pass = e.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &view, depth_slice: None, resolve_target: None, ops: Operations { load: LoadOp::Clear(Color::BLACK), store: StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            if let Some(d) = &self.desktop {
                put(d, scene.desktop);
                pass.set_bind_group(0, &d.group, &[]);
                pass.draw(0..4, 0..1);
            }
            if let (Some((s, hot)), Some(at)) = (&self.cursor, scene.pointer) {
                // As large as the desktop has it, but never too small to find.
                let k = scene.scale.max(18.0 * scene.density / s.size.1 as f32);
                put(s, [(at.0 - hot.0 * k).round(), (at.1 - hot.1 * k).round(), s.size.0 as f32 * k, s.size.1 as f32 * k]);
                pass.set_bind_group(0, &s.group, &[]);
                pass.draw(0..4, 0..1);
            }
        }
        self.queue.submit([e.finish()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_changes_become_few_areas_that_hold_them() {
        let t = |x, y, w, h| Tile { x, y, w, h };
        assert_eq!(bands(&[], 100), []);
        assert_eq!(bands(&[t(16, 0, 16, 16), t(320, 48, 16, 16)], 1080), [t(16, 0, 320, 64)]);
        // Across bands, and at the end of a desktop whose height is no multiple of them.
        assert_eq!(bands(&[t(0, 60, 1920, 1020)], 1080), [t(0, 0, 1920, 1080)]);
        assert_eq!(bands(&[t(0, 0, 8, 8), t(8, 1072, 8, 8)], 1080), [t(0, 0, 8, 64), t(8, 1024, 8, 56)]);
    }
}
