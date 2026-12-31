//! H.264 decoding through Media Foundation, on the GPU where possible, and display through Direct3D 11.
//!
//! The remote picture lives in `canvas`. Video fills in the blocks that changed, exact pixels replace
//! blocks that stopped moving, and the canvas is what gets drawn in the window.

use crate::{layout::{fit_below, Area}, screen::Overlay};
use anyhow::{bail, ensure, Context, Result};
use slip_client::{canvas::merge_rows, decoder::{new_decoder, set_output}, stills::Stills};
use slip_proto::tiles::{Move, Tile};
use std::{collections::HashMap, mem::{offset_of, ManuallyDrop}, sync::Arc};
use windows::{
    core::{s, Interface, PCSTR},
    Win32::{
        Foundation::{HMODULE, HWND, RECT},
        Graphics::{
            Direct3D::{Fxc::D3DCompile, *},
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
        Media::MediaFoundation::*,
        System::Com::{CoInitializeEx, COINIT_MULTITHREADED},
    },
};

const SHADERS: &str = r"
Texture2D<float4> tex0 : register(t0);
Texture2D<float2> tex1 : register(t1);
SamplerState smooth : register(s0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD; };
// One triangle that covers the whole target.
V vs(uint i : SV_VertexID) {
    V o; o.uv = float2((i << 1) & 2, i & 2);
    o.pos = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}
// BT.709 video levels to full-range color.
float4 video(V v) : SV_Target {
    float y = (tex0.Load(int3(v.pos.xy, 0)).r - 16.0 / 255.0) * (255.0 / 219.0);
    float2 c = (tex1.SampleLevel(smooth, v.uv, 0) - 128.0 / 255.0) * (255.0 / 224.0);
    return float4(y + 1.5748 * c.y, y - 0.1873 * c.x - 0.4681 * c.y, y + 1.8556 * c.x, 1);
}
float4 copy(V v) : SV_Target { return float4(tex0.SampleLevel(smooth, v.uv, 0).rgb, 1); }
// The controls. Their positions are in points, and one constant turns those into the window's size.
cbuffer Window : register(b0) { float2 per_point; };
struct U { float4 pos : SV_Position; float2 uv : TEXCOORD; float4 color : COLOR; };
U ui_vs(float2 pos : POSITION, float2 uv : TEXCOORD, float4 color : COLOR) {
    U o; o.pos = float4(pos * per_point * float2(2, -2) + float2(-1, 1), 0, 1); o.uv = uv; o.color = color;
    return o;
}
float4 ui_ps(U u) : SV_Target { return u.color * tex0.Sample(smooth, u.uv); }
";

/// Where decoded pictures are read from: one NV12 texture, or separate brightness and color ones.
struct Planes {
    on_gpu: bool,
    size: (u32, u32),
    tex: Vec<ID3D11Texture2D>,
    views: [Option<ID3D11ShaderResourceView>; 2],
}

struct Canvas {
    size: (u32, u32),
    tex: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    view: ID3D11ShaderResourceView,
}

/// The window, which another thread owns.
pub struct Surface(isize);

impl Surface {
    pub fn new(window: &Arc<winit::window::Window>) -> Result<Self> {
        Ok(Self(crate::system::handle(window).context("the window has no handle")?.0 as isize))
    }
}

/// Draws what egui made.
struct Ui {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    input: ID3D11InputLayout,
    blend: ID3D11BlendState,
    constants: ID3D11Buffer,
    textures: HashMap<egui::TextureId, (ID3D11Texture2D, ID3D11ShaderResourceView)>,
    /// Vertices and indices of all shapes, one after the other.
    buffers: Option<(ID3D11Buffer, ID3D11Buffer)>,
    overlay: Option<Overlay>,
}

pub struct Video {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    swap: IDXGISwapChain1,
    window: (u32, u32),
    video_shader: ID3D11PixelShader,
    copy_shader: ID3D11PixelShader,
    vs: ID3D11VertexShader,
    ui: Ui,
    /// Absent without a GPU decoder; Windows then decodes on the CPU.
    manager: Option<IMFDXGIDeviceManager>,
    /// Whether to use it.
    wanted: bool,
    decoder: Option<IMFTransform>,
    planes: Option<Planes>,
    canvas: Option<Canvas>,
    /// Where moved areas are kept on their way, and its size.
    lifted: Option<(ID3D11Texture2D, (u32, u32))>,
    /// Changed areas whose picture has not come out of the decoder yet.
    pending: Vec<Tile>,
    time: i64,
}

impl Video {
    /// Create and use on one thread only.
    pub fn new(surface: Surface, window: (u32, u32), no_gpu: bool) -> Result<Self> {
        let hwnd = HWND(surface.0 as *mut _);
        let window = (window.0.max(1), window.1.max(1));
        // SAFETY: ordinary COM calls with valid arguments, on the thread that keeps the objects.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            let video = D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT;
            let (device, ctx, gpu) = match new_device(if no_gpu { D3D_DRIVER_TYPE_WARP } else { D3D_DRIVER_TYPE_HARDWARE }, video) {
                Ok((d, c)) if !no_gpu => (d, c, true),
                // For example inside a virtual machine: Windows then draws on the CPU.
                _ => {
                    let plain = |kind| new_device(kind, D3D11_CREATE_DEVICE_BGRA_SUPPORT);
                    let hardware = if no_gpu { Err(anyhow::anyhow!("not wanted")) } else { plain(D3D_DRIVER_TYPE_HARDWARE) };
                    let (d, c) = hardware
                        .or_else(|_| plain(D3D_DRIVER_TYPE_WARP))
                        .context("Windows cannot draw with Direct3D 11")?;
                    (d, c, false)
                }
            };
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);

            let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: window.0,
                Height: window.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES)?;
            let dxgi: IDXGIDevice1 = device.cast()?;
            dxgi.SetMaximumFrameLatency(1)?;
            let _ = dxgi.SetGPUThreadPriority(7);

            let (mut vs, mut video_shader, mut copy_shader) = (None, None, None);
            device.CreateVertexShader(&compile(s!("vs"), s!("vs_4_0"))?, None, Some(&mut vs))?;
            device.CreatePixelShader(&compile(s!("video"), s!("ps_4_0"))?, None, Some(&mut video_shader))?;
            device.CreatePixelShader(&compile(s!("copy"), s!("ps_4_0"))?, None, Some(&mut copy_shader))?;
            let (mut sampler, mut raster) = (None, None);
            let edge = D3D11_TEXTURE_ADDRESS_CLAMP;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, AddressU: edge, AddressV: edge, AddressW: edge,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ScissorEnable: true.into(), DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut raster),
            )?;
            let ui = Ui::new(&device)?;
            // These never change.
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.PSSetSamplers(0, Some(&[sampler]));
            ctx.RSSetState(raster.as_ref());

            // Virtual graphics cards claim video support they do not have, so make sure with a real decoder.
            let manager = if gpu { new_manager(&device).ok() } else { None };
            let manager = manager.filter(|m| new_decoder(Some(m), (1280, 720)).is_ok());
            Ok(Self {
                video_shader: video_shader.context("no shader")?, copy_shader: copy_shader.context("no shader")?, vs: vs.context("no shader")?, ui,
                device, ctx, swap, window, manager, wanted: true, decoder: None, planes: None, canvas: None, lifted: None, pending: vec![], time: 0,
            })
        }
    }

    /// How pictures are decoded, for people wondering why it is slow.
    pub fn describe(&self) -> String {
        if self.wanted && self.manager.is_some() { "GPU" } else { "CPU" }.into()
    }

    /// Whether the GPU can decode. Always known here.
    pub fn hardware(&self) -> Option<bool> {
        Some(self.manager.is_some())
    }

    /// Whether to decode on the GPU if possible. The next frame must be a keyframe.
    pub fn use_hardware(&mut self, on: bool) {
        self.wanted = on;
        self.reset();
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

    /// Prepares for pictures of this size.
    pub fn set_size(&mut self, size: (u32, u32)) -> Result<()> {
        if self.size() == Some(size) {
            return Ok(());
        }
        ensure!((16..=8192).contains(&size.0) && (16..=8192).contains(&size.1), "unusable picture size {size:?}");
        self.canvas = None;
        self.decoder = None;
        self.pending.clear();
        // SAFETY: plain resource creation.
        unsafe {
            let bind = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;
            let tex = self.texture(size, DXGI_FORMAT_B8G8R8A8_UNORM, bind)?;
            let mut target = None;
            self.device.CreateRenderTargetView(&tex, None, Some(&mut target))?;
            let target = target.context("no canvas")?;
            self.ctx.ClearRenderTargetView(&target, &[0.0, 0.0, 0.0, 1.0]);
            self.canvas = Some(Canvas { size, view: self.view(&tex, DXGI_FORMAT_B8G8R8A8_UNORM)?, target, tex });
        }
        Ok(())
    }

    unsafe fn texture(&self, (w, h): (u32, u32), format: DXGI_FORMAT, bind: i32) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind as u32,
            ..Default::default()
        };
        let mut t = None;
        self.device.CreateTexture2D(&desc, None, Some(&mut t))?;
        t.context("no texture")
    }

    unsafe fn view(&self, tex: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<ID3D11ShaderResourceView> {
        let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 } },
        };
        let mut v = None;
        self.device.CreateShaderResourceView(tex, Some(&desc), Some(&mut v))?;
        v.context("no texture view")
    }

    /// Decodes one frame and puts its changed areas on the canvas. Returns whether a picture came out.
    pub fn decode(&mut self, data: &[u8], changed: Vec<Tile>) -> Result<bool> {
        let size = self.size().context("no picture size yet")?;
        self.pending.extend(changed);
        if self.decoder.is_none() {
            let gpu = self.manager.as_ref().filter(|_| self.wanted).map(|m| new_decoder(Some(m), size));
            self.decoder = Some(match gpu {
                Some(Ok(d)) => d,
                other => {
                    if let Some(Err(e)) = other {
                        eprintln!("decoding on the CPU, because the GPU decoder failed: {e:#}");
                        self.manager = None;
                    }
                    new_decoder(None, size)?
                }
            });
        }
        let decoder = self.decoder.clone().context("no decoder")?;
        // SAFETY: the buffer is locked while written, and `data` fits its size.
        unsafe {
            let buf = MFCreateMemoryBuffer(data.len().try_into()?)?;
            let mut p = std::ptr::null_mut();
            buf.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            buf.Unlock()?;
            buf.SetCurrentLength(data.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            // The times only need to increase; pictures are shown as soon as they are decoded.
            sample.SetSampleTime(self.time)?;
            sample.SetSampleDuration(100_000)?;
            self.time += 100_000;
            decoder.ProcessInput(0, &sample, 0).context("decoder refused a frame")?;
            let mut got = false;
            while self.take_output(&decoder)? {
                got = true;
            }
            if got {
                self.draw_video()?;
            }
            Ok(got)
        }
    }

    unsafe fn take_output(&mut self, decoder: &IMFTransform) -> Result<bool> {
        loop {
            let info = decoder.GetOutputStreamInfo(0)?;
            let mut out = MFT_OUTPUT_DATA_BUFFER::default();
            if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0 {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
                out.pSample = ManuallyDrop::new(Some(sample));
            }
            let mut out = [out];
            let mut status = 0;
            let r = decoder.ProcessOutput(0, &mut out, &mut status);
            let [out] = out;
            let sample = ManuallyDrop::into_inner(out.pSample);
            drop(ManuallyDrop::into_inner(out.pEvents));
            match r {
                Ok(()) => {
                    let Some(sample) = sample else { return Ok(false) };
                    self.load(decoder, &sample)?;
                    return Ok(true);
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => set_output(decoder)?,
                Err(e) => return Err(e).context("decode"),
            }
        }
    }

    /// Copies a decoded picture to where the shaders can read it.
    unsafe fn load(&mut self, decoder: &IMFTransform, sample: &IMFSample) -> Result<()> {
        let size = self.size().context("no size")?;
        let buf = sample.GetBufferByIndex(0)?;
        let on_gpu = buf.cast::<IMFDXGIBuffer>();
        if self.planes.as_ref().is_none_or(|p| p.size != size || p.on_gpu != on_gpu.is_ok()) {
            let bind = D3D11_BIND_SHADER_RESOURCE.0;
            let (y, uv) = (DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM);
            self.planes = Some(if on_gpu.is_ok() {
                let t = self.texture(size, DXGI_FORMAT_NV12, bind)?;
                let views = [Some(self.view(&t, y)?), Some(self.view(&t, uv)?)];
                Planes { on_gpu: true, size, views, tex: vec![t] }
            } else {
                let (a, b) = (self.texture(size, y, bind)?, self.texture((size.0 / 2, size.1 / 2), uv, bind)?);
                let views = [Some(self.view(&a, y)?), Some(self.view(&b, uv)?)];
                Planes { on_gpu: false, size, views, tex: vec![a, b] }
            });
        }
        let planes = self.planes.as_ref().context("no planes")?;
        if let Ok(buf) = on_gpu {
            let mut tex: Option<ID3D11Texture2D> = None;
            buf.GetResource(&ID3D11Texture2D::IID, &mut tex as *mut _ as *mut _)?;
            // The decoder pads pictures to whole blocks; take only the real part.
            let real = D3D11_BOX { left: 0, top: 0, front: 0, right: size.0, bottom: size.1, back: 1 };
            let from = tex.context("no decoded texture")?;
            self.ctx.CopySubresourceRegion(&planes.tex[0], 0, 0, 0, 0, &from, buf.GetSubresourceIndex()?, Some(&real));
            return Ok(());
        }
        let ty = decoder.GetOutputCurrentType(0)?;
        let full = ty.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (width, height) = ((full >> 32) as u32, full as u32);
        let pitch = ty.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(width);
        ensure!(width >= size.0 && height >= size.1 && pitch >= width && pitch <= 1 << 16, "unexpected decoder output");
        let (mut p, mut len) = (std::ptr::null_mut(), 0);
        buf.Lock(&mut p, None, Some(&mut len))?;
        let luma = pitch as usize * height as usize;
        let enough = len as usize >= luma + luma / 2;
        if enough {
            self.ctx.UpdateSubresource(&planes.tex[0], 0, None, p.cast(), pitch, 0);
            self.ctx.UpdateSubresource(&planes.tex[1], 0, None, p.add(luma).cast(), pitch, 0);
        }
        buf.Unlock()?;
        ensure!(enough, "the decoder returned a short picture");
        Ok(())
    }

    unsafe fn draw_video(&mut self) -> Result<()> {
        let (c, p) = (self.canvas.as_ref().context("no canvas")?, self.planes.as_ref().context("no picture")?);
        let whole = Area { x: 0, y: 0, w: c.size.0 as i32, h: c.size.1 as i32 };
        self.target(&c.target, whole, &self.video_shader, &p.views);
        for t in merge_rows(std::mem::take(&mut self.pending)) {
            self.scissor(Area { x: t.x as i32, y: t.y as i32, w: t.w as i32, h: t.h as i32 });
            self.ctx.Draw(3, 0);
        }
        Ok(())
    }

    unsafe fn target(
        &self, to: &ID3D11RenderTargetView, a: Area, shader: &ID3D11PixelShader, from: &[Option<ID3D11ShaderResourceView>],
    ) {
        // Nothing can be read and drawn to at once, so let go of the last source first.
        self.ctx.PSSetShaderResources(0, Some(&[None, None]));
        self.ctx.OMSetRenderTargets(Some(&[Some(to.clone())]), None);
        self.ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
            TopLeftX: a.x as f32, TopLeftY: a.y as f32, Width: a.w as f32, Height: a.h as f32, MinDepth: 0.0, MaxDepth: 1.0,
        }]));
        self.ctx.IASetInputLayout(None);
        self.ctx.VSSetShader(&self.vs, None);
        self.ctx.OMSetBlendState(None, None, u32::MAX);
        self.ctx.PSSetShader(shader, None);
        self.ctx.PSSetShaderResources(0, Some(from));
    }

    unsafe fn scissor(&self, a: Area) {
        self.ctx.RSSetScissorRects(Some(&[RECT { left: a.x, top: a.y, right: a.x + a.w, bottom: a.y + a.h }]));
    }

    /// Whether the decoder took pictures that it has not given back yet.
    pub fn behind(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Copies areas within the canvas, all of them inside it. Comes before the video of the same update.
    pub fn shift(&mut self, moves: &[Move]) -> Result<()> {
        let c = self.canvas.as_ref().context("no canvas")?;
        // By way of another texture, because areas may overlap.
        if self.lifted.as_ref().is_none_or(|(_, size)| *size != c.size) {
            // SAFETY: plain resource creation.
            self.lifted = Some((unsafe { self.texture(c.size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE.0)? }, c.size));
        }
        let (lifted, _) = self.lifted.as_ref().context("no texture")?;
        let copy = |from: &ID3D11Texture2D, to: &ID3D11Texture2D, a: Tile, b: Tile| {
            let area = D3D11_BOX { left: a.x, top: a.y, front: 0, right: a.x + a.w, bottom: a.y + a.h, back: 1 };
            // SAFETY: both textures are of the canvas' size and format, and callers checked the areas.
            unsafe { self.ctx.CopySubresourceRegion(to, 0, b.x, b.y, 0, from, 0, Some(&area)) };
        };
        moves.iter().for_each(|m| copy(&c.tex, lifted, m.from(), m.from()));
        moves.iter().for_each(|m| copy(lifted, &c.tex, m.from(), m.to));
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
            let to = D3D11_BOX { left: t.x, top: t.y, front: 0, right: t.x + t.w, bottom: t.y + t.h, back: 1 };
            // SAFETY: the area is inside the canvas and `now` holds all its rows, both checked above.
            unsafe { self.ctx.UpdateSubresource(&c.tex, 0, Some(&to), now.as_ptr().cast(), t.w * 4, 0) };
        }
        Ok(())
    }

    /// Puts the parts of a still image in place.
    pub fn stills(&mut self, s: &Stills) -> Result<()> {
        s.replace(&mut self.pending);
        let c = self.canvas.as_ref().context("no canvas")?;
        for (t, at) in &s.parts {
            ensure!(t.x + t.w <= c.size.0 && t.y + t.h <= c.size.1, "still image outside the picture");
            let from = &s.bgra[*at..];
            ensure!(from.len() >= (t.h as usize - 1) * s.stride + t.w as usize * 4, "the still image is cut short");
            let to = D3D11_BOX { left: t.x, top: t.y, front: 0, right: t.x + t.w, bottom: t.y + t.h, back: 1 };
            // SAFETY: the area is inside the canvas and `from` holds all its rows, both checked above.
            unsafe { self.ctx.UpdateSubresource(&c.tex, 0, Some(&to), from.as_ptr().cast(), s.stride as u32, 0) };
        }
        Ok(())
    }

    /// Takes the controls to draw on top from now on.
    pub fn overlay(&mut self, o: Overlay) -> Result<bool> {
        self.ui.take(&self.device, &self.ctx, o)?;
        Ok(true)
    }

    pub fn resize(&mut self, window: (u32, u32)) -> Result<()> {
        if window != self.window && window.0 > 0 && window.1 > 0 {
            // SAFETY: the pipeline is told to let go of the back buffer, and nothing else holds it.
            unsafe {
                self.ctx.OMSetRenderTargets(None, None);
                self.swap.ResizeBuffers(0, window.0, window.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            }
            self.window = window;
        }
        Ok(())
    }

    /// Draws the canvas and shows it without waiting for the display.
    pub fn present(&mut self) -> Result<()> {
        // SAFETY: every view is made from live textures of this device.
        unsafe {
            let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
            let mut target = None;
            self.device.CreateRenderTargetView(&back, None, Some(&mut target))?;
            let target = target.context("no window target")?;
            self.ctx.ClearRenderTargetView(&target, &[0.0, 0.0, 0.0, 1.0]);
            let window = (self.window.0 as i32, self.window.1 as i32);
            if let Some(c) = &self.canvas {
                let a = fit_below(self.ui.overlay.as_ref().map_or(0, |o| o.top as i32), window, (c.size.0 as i32, c.size.1 as i32));
                self.target(&target, a, &self.copy_shader, &[Some(c.view.clone())]);
                self.scissor(a);
                self.ctx.Draw(3, 0);
            }
            if let Some(o) = &self.ui.overlay {
                self.target(&target, Area { x: 0, y: 0, w: window.0, h: window.1 }, &self.ui.ps, &[None]);
                self.ui.draw(&self.ctx, o, window);
            }
            self.ctx.PSSetShaderResources(0, Some(&[None]));
            self.ctx.OMSetRenderTargets(None, None);
            self.swap.Present(0, DXGI_PRESENT(0)).ok().context("show picture")?;
            // Hand the work to the GPU now, instead of when the driver's queue fills up.
            self.ctx.Flush();
        }
        Ok(())
    }

    /// Reads back the canvas as raw BGRA, to check the whole chain in tests.
    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        let c = self.canvas.as_ref().context("nothing decoded yet")?;
        // SAFETY: the staging copy is mapped for the time it is read, within its own pitch and size.
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            c.tex.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let mut copy = None;
            self.device.CreateTexture2D(&d, None, Some(&mut copy))?;
            let copy = copy.context("no staging texture")?;
            self.ctx.CopyResource(&copy, &c.tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let mut out = vec![];
            for y in 0..c.size.1 as usize {
                let row = (m.pData as *const u8).add(y * m.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(row, c.size.0 as usize * 4));
            }
            self.ctx.Unmap(&copy, 0);
            std::fs::write(path, out).with_context(|| format!("write {}", path.display()))
        }
    }
}

fn buffer(device: &ID3D11Device, data: *const std::ffi::c_void, bytes: usize, bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC { ByteWidth: bytes as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: bind.0 as u32, ..Default::default() };
    let first = D3D11_SUBRESOURCE_DATA { pSysMem: data, ..Default::default() };
    let mut b = None;
    // SAFETY: callers pass data of this many bytes, or none.
    unsafe { device.CreateBuffer(&desc, (!data.is_null()).then_some(&raw const first), Some(&mut b))? };
    b.context("no buffer")
}

impl Ui {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let element = |name: PCSTR, format, offset: usize| D3D11_INPUT_ELEMENT_DESC {
            SemanticName: name, Format: format, AlignedByteOffset: offset as u32, InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA, ..Default::default()
        };
        let layout = [
            element(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, offset_of!(egui::epaint::Vertex, pos)),
            element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, offset_of!(egui::epaint::Vertex, uv)),
            element(s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, offset_of!(egui::epaint::Vertex, color)),
        ];
        // Colors come multiplied with their opacity already.
        let mut blend = D3D11_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(), SrcBlend: D3D11_BLEND_ONE, DestBlend: D3D11_BLEND_INV_SRC_ALPHA, BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE, DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA, BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let (mut vs, mut ps, mut input, mut state) = (None, None, None, None);
        // SAFETY: plain resource creation with valid arguments.
        unsafe {
            let code = compile(s!("ui_vs"), s!("vs_4_0"))?;
            device.CreateVertexShader(&code, None, Some(&mut vs))?;
            device.CreateInputLayout(&layout, &code, Some(&mut input))?;
            device.CreatePixelShader(&compile(s!("ui_ps"), s!("ps_4_0"))?, None, Some(&mut ps))?;
            device.CreateBlendState(&blend, Some(&mut state))?;
        }
        Ok(Self {
            vs: vs.context("no shader")?, ps: ps.context("no shader")?, input: input.context("no layout")?, blend: state.context("no blending")?,
            constants: buffer(device, std::ptr::null(), 16, D3D11_BIND_CONSTANT_BUFFER)?, textures: HashMap::new(), buffers: None, overlay: None,
        })
    }

    fn take(&mut self, device: &ID3D11Device, ctx: &ID3D11DeviceContext, mut o: Overlay) -> Result<()> {
        for (id, deltas) in o.textures.set.drain() {
            for d in deltas {
                let egui::ImageData::Color(image) = &d.image;
                let (w, h) = (image.resolution()[0] as u32, image.resolution()[1] as u32);
                let (pixels, pitch) = (image.pixels().as_ptr().cast(), w * 4);
                // SAFETY: the image holds all its rows, and a patch lies inside the texture it is for.
                unsafe {
                    if let Some([x, y]) = d.pos {
                        let Some((tex, _)) = self.textures.get(&id) else { continue };
                        let (x, y) = (x as u32, y as u32);
                        let to = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
                        ctx.UpdateSubresource(tex, 0, Some(&to), pixels, pitch, 0);
                        continue;
                    }
                    let desc = D3D11_TEXTURE2D_DESC {
                        Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default()
                    };
                    let first = D3D11_SUBRESOURCE_DATA { pSysMem: pixels, SysMemPitch: pitch, ..Default::default() };
                    let (mut tex, mut view) = (None, None);
                    device.CreateTexture2D(&desc, Some(&first), Some(&mut tex))?;
                    let tex: ID3D11Texture2D = tex.context("no texture")?;
                    device.CreateShaderResourceView(&tex, None, Some(&mut view))?;
                    self.textures.insert(id, (tex, view.context("no texture view")?));
                }
            }
        }
        for id in o.textures.free.drain() {
            self.textures.remove(&id);
        }
        let meshes = || o.shapes.iter().filter_map(|s| if let egui::epaint::Primitive::Mesh(m) = &s.primitive { Some(m) } else { None });
        let vertices: Vec<egui::epaint::Vertex> = meshes().flat_map(|m| m.vertices.iter().copied()).collect();
        let indices: Vec<u32> = meshes().flat_map(|m| m.indices.iter().copied()).collect();
        self.buffers = if indices.is_empty() {
            None
        } else {
            let v = buffer(device, vertices.as_ptr().cast(), size_of_val(&vertices[..]), D3D11_BIND_VERTEX_BUFFER)?;
            Some((v, buffer(device, indices.as_ptr().cast(), size_of_val(&indices[..]), D3D11_BIND_INDEX_BUFFER)?))
        };
        self.overlay = Some(o);
        Ok(())
    }

    /// Draws into the current target.
    unsafe fn draw(&self, ctx: &ID3D11DeviceContext, o: &Overlay, window: (i32, i32)) {
        let Some((vertices, indices)) = &self.buffers else { return };
        let k = o.pixels_per_point;
        let per_point = [k / window.0 as f32, k / window.1 as f32, 0.0, 0.0];
        ctx.UpdateSubresource(&self.constants, 0, None, per_point.as_ptr().cast(), 0, 0);
        ctx.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
        ctx.IASetInputLayout(&self.input);
        let (stride, offset) = (size_of::<egui::epaint::Vertex>() as u32, 0);
        ctx.IASetVertexBuffers(0, 1, Some(&Some(vertices.clone())), Some(&stride), Some(&offset));
        ctx.IASetIndexBuffer(indices, DXGI_FORMAT_R32_UINT, 0);
        ctx.VSSetShader(&self.vs, None);
        ctx.OMSetBlendState(&self.blend, None, u32::MAX);
        let (mut first, mut base) = (0u32, 0i32);
        for s in &o.shapes {
            let egui::epaint::Primitive::Mesh(m) = &s.primitive else { continue };
            if let Some((_, view)) = self.textures.get(&m.texture_id) {
                let c = s.clip_rect;
                let px = |v: f32, most: i32| ((v * k).round() as i32).clamp(0, most);
                ctx.PSSetShaderResources(0, Some(&[Some(view.clone())]));
                ctx.RSSetScissorRects(Some(&[RECT {
                    left: px(c.min.x, window.0), top: px(c.min.y, window.1), right: px(c.max.x, window.0), bottom: px(c.max.y, window.1),
                }]));
                ctx.DrawIndexed(m.indices.len() as u32, first, base);
            }
            first += m.indices.len() as u32;
            base += m.vertices.len() as i32;
        }
    }
}

unsafe fn new_device(kind: D3D_DRIVER_TYPE, flags: D3D11_CREATE_DEVICE_FLAG) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut ctx) = (None, None);
    let level = [D3D_FEATURE_LEVEL_11_0];
    D3D11CreateDevice(
        None, kind, HMODULE::default(), flags, Some(&level), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx),
    )?;
    Ok((device.context("no device")?, ctx.context("no context")?))
}

unsafe fn new_manager(device: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
    let (mut token, mut manager) = (0, None);
    MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
    let manager = manager.context("no device manager")?;
    manager.ResetDevice(device, token)?;
    Ok(manager)
}

unsafe fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let (mut code, mut errors) = (None, None);
    let r = D3DCompile(
        SHADERS.as_ptr().cast(), SHADERS.len(), None, None, None, entry, target, 0, 0, &mut code, Some(&mut errors),
    );
    let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()).to_vec();
    if let (Err(e), Some(b)) = (&r, &errors) {
        bail!("shader: {e}: {}", String::from_utf8_lossy(&bytes(b)));
    }
    r?;
    Ok(bytes(&code.context("no shader code")?))
}
