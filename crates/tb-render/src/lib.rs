//! The only crate that knows about wgpu (ARCHITECTURE §3.1, §9): turns a [`Scene`] into
//! GPU work. Draws only when asked; there is no render loop here.
//!
//! Passes, in order: background gradient (in the shader, no cached texture), then each
//! layer's glass panels, quads and glyphs under its clip rect.
//!
//! When the scene asks for a blur ([`tb_scene::Blur`]), the background and the layers
//! behind the blur point are first drawn again into a ¼-resolution texture and blurred
//! with a few Kawase passes (ARCHITECTURE §9.3); `backdrop` panels sample that texture.
//! The textures (about 1 MB at Retina window sizes) exist only once a blur was asked for.

mod font;

use std::borrow::Cow;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use tb_scene::{BackgroundKind, CellMetrics, Rect, Rgba, Scene};

pub use font::Fonts;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    screen: [f32; 2],
    kind: u32,
    angle: f32,
    c0: [f32; 4],
    c1: [f32; 4],
    c2: [f32; 4],
    /// Physical pixels per target pixel (1, or 4 in the ¼-resolution blur pass).
    px_scale: f32,
    /// Window opacity (the background's alpha inside `region`).
    opacity: f32,
    _pad: [f32; 2],
    /// x0, y0, x1, y1 in physical pixels: where `opacity` applies (opaque outside).
    region: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PanelInstance {
    rect: [f32; 4],
    tint: [f32; 4],
    /// radius, opacity, border width, backdrop (0/1)
    params: [f32; 4],
    border: [f32; 4],
    /// alpha, unused ×3
    extra: [f32; 4],
}

/// Blur textures are this much smaller than the window, per side.
const BLUR_DOWNSCALE: u32 = 4;
const MAX_BLUR_PASSES: u32 = 6;

struct BlurTargets {
    size: (u32, u32),
    views: [wgpu::TextureView; 2],
    /// group(1) bind groups sampling texture 0 / 1.
    groups: [wgpu::BindGroup; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct QuadInstance {
    rect: [f32; 4],
    color: [f32; 4],
    /// radius, unused ×3
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ImageInstance {
    rect: [f32; 4],
    /// alpha, unused ×3
    params: [f32; 4],
}

/// One uploaded image. Kept only while drawn: textures not used in a frame are dropped
/// after it (FEATURES §20.2: GPU memory = the images on screen).
struct ImageTexture {
    _tex: wgpu::Texture,
    group: wgpu::BindGroup,
    bytes: usize,
    /// Holds the pixels alive, so the key can't be reused for other pixels meanwhile.
    _source: std::sync::Arc<dyn tb_scene::ImageSource>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlyphInstance {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
}

fn rgba(c: Rgba) -> [f32; 4] {
    [c.r, c.g, c.b, c.a]
}

/// A vertex buffer that grows (×2) when a frame needs more room.
struct GrowBuffer {
    buf: wgpu::Buffer,
    cap: u64,
    label: &'static str,
}

impl GrowBuffer {
    fn new(device: &wgpu::Device, label: &'static str, cap: u64) -> Self {
        GrowBuffer { buf: Self::alloc(device, label, cap), cap, label }
    }

    fn alloc(device: &wgpu::Device, label: &'static str, cap: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: cap,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if data.len() as u64 > self.cap {
            self.cap = (data.len() as u64).next_power_of_two();
            self.buf = Self::alloc(device, self.label, self.cap);
        }
        queue.write_buffer(&self.buf, 0, data);
    }
}

fn blur_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("blur source"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

/// Scissor rect for `clip` in a target of `size`, `scale` target pixels per physical one.
fn scissor(clip: Option<Rect>, (sw, sh): (u32, u32), scale: f32) -> Option<(u32, u32, u32, u32)> {
    let Some(c) = clip else { return Some((0, 0, sw, sh)) };
    let x = ((c.x * scale).floor().max(0.0) as u32).min(sw);
    let y = ((c.y * scale).floor().max(0.0) as u32).min(sh);
    let w = (((c.x + c.w) * scale).ceil().max(0.0) as u32).min(sw).saturating_sub(x);
    let h = (((c.y + c.h) * scale).ceil().max(0.0) as u32).min(sh).saturating_sub(y);
    (w > 0 && h > 0).then_some((x, y, w, h))
}

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// Globals and bind group for the ¼-resolution pass.
    globals_small: wgpu::Buffer,
    bind_group_small: wgpu::BindGroup,
    blur_layout: wgpu::BindGroupLayout,
    blur_sampler: wgpu::Sampler,
    /// group(1) when no blur texture is in use.
    no_blur: wgpu::BindGroup,
    blur: Option<BlurTargets>,
    blur_pipe: wgpu::RenderPipeline,
    blur_offsets: wgpu::Buffer,
    atlas_tex: wgpu::Texture,
    bg_pipe: wgpu::RenderPipeline,
    panel_pipe: wgpu::RenderPipeline,
    erase_pipe: wgpu::RenderPipeline,
    backdrop_pipe: wgpu::RenderPipeline,
    /// The surface is configured opaque (window opacity 1).
    opaque: bool,
    quad_pipe: wgpu::RenderPipeline,
    glyph_pipe: wgpu::RenderPipeline,
    image_pipe: wgpu::RenderPipeline,
    images: GrowBuffer,
    image_cache: std::collections::HashMap<u64, ImageTexture>,
    panels: GrowBuffer,
    quads: GrowBuffer,
    glyphs: GrowBuffer,
    pub fonts: Fonts,
    font_pt: f32,
    pub frames: u64,
}

#[derive(Debug)]
pub struct RenderError(pub String);

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RenderError {}

fn err(e: impl std::fmt::Display) -> RenderError {
    RenderError(e.to_string())
}

impl Renderer {
    /// `window` is anything wgpu can draw into (e.g. `Arc<winit::window::Window>`).
    pub fn new(
        window: impl wgpu::DisplayAndWindowHandle + 'static,
        width: u32,
        height: u32,
        scale: f32,
        font_pt: f32,
    ) -> Result<Renderer, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = instance.create_surface(window).map_err(err)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .map_err(err)?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("tblocked"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(err)?;

        let caps = surface.get_capabilities(&adapter);
        // A non-sRGB format: colours pass through as authored (CSS-like blending).
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: Default::default(),
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
        };
        surface.configure(&device, &config);

        let fonts = Fonts::new(font_pt, scale).map_err(RenderError)?;
        let atlas_size = fonts.atlas.size;
        let atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d { width: atlas_size, height: atlas_size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let atlas_view = atlas_tex.create_view(&Default::default());
        let group0 = |label: &str, buf: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&atlas_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
                ],
            })
        };
        let bind_group = group0("globals", &globals);
        let globals_small = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals (blur pass)"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group_small = group0("globals (blur pass)", &globals_small);

        // group(1): the blurred backdrop, sampled by backdrop panels and the blur passes.
        let blur_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blur layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let blur_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("blur sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let dummy = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("no blur"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let no_blur = blur_group(&device, &blur_layout, &dummy.create_view(&Default::default()), &blur_sampler);
        let blur_offsets = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blur offsets"),
            size: (MAX_BLUR_PASSES as u64) * 16,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let offsets: Vec<[f32; 4]> = (0..MAX_BLUR_PASSES).map(|i| [i as f32 + 0.5, 0.0, 0.0, 0.0]).collect();
        queue.write_buffer(&blur_offsets, 0, bytemuck::cast_slice(&offsets));

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tblocked shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shader.wgsl"))),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tblocked layout"),
            bind_group_layouts: &[Some(&layout), Some(&blur_layout)],
            immediate_size: 0,
        });

        let make_with = |label: &str,
                         vs: &str,
                         fs: &str,
                         attrs: &[wgpu::VertexAttribute],
                         stride: u64,
                         strip: bool,
                         blend: wgpu::BlendState| {
            let buffers = [Some(wgpu::VertexBufferLayout {
                array_stride: stride,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: attrs,
            })];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: if attrs.is_empty() { &[] } else { &buffers },
                },
                primitive: wgpu::PrimitiveState {
                    topology: if strip {
                        wgpu::PrimitiveTopology::TriangleStrip
                    } else {
                        wgpu::PrimitiveTopology::TriangleList
                    },
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let make = |label: &str, vs: &str, fs: &str, attrs: &[wgpu::VertexAttribute], stride: u64, strip: bool| {
            make_with(label, vs, fs, attrs, stride, strip, wgpu::BlendState::ALPHA_BLENDING)
        };
        let panel_attrs =
            wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4];
        let panel_stride = std::mem::size_of::<PanelInstance>() as u64;
        // Backdrop panels: erase (dst × (1 − a)), then add the premultiplied backdrop.
        let erase = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let erase_pipe = make_with(
            "backdrop erase",
            "vs_panel",
            "fs_erase",
            &panel_attrs,
            panel_stride,
            true,
            wgpu::BlendState { color: erase, alpha: erase },
        );
        let backdrop_pipe = make_with(
            "backdrop panels",
            "vs_panel",
            "fs_backdrop",
            &panel_attrs,
            panel_stride,
            true,
            wgpu::BlendState { color: add, alpha: add },
        );
        let bg_pipe = make("background", "vs_bg", "fs_bg", &[], 0, false);
        let panel_pipe = make("panels", "vs_panel", "fs_panel", &panel_attrs, panel_stride, true);
        let blur_pipe = make("blur", "vs_blur", "fs_blur", &wgpu::vertex_attr_array![0 => Float32x4], 16, false);
        let quad_pipe = make(
            "quads",
            "vs_quad",
            "fs_quad",
            &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
            std::mem::size_of::<QuadInstance>() as u64,
            true,
        );
        let glyph_pipe = make(
            "glyphs",
            "vs_glyph",
            "fs_glyph",
            &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
            std::mem::size_of::<GlyphInstance>() as u64,
            true,
        );
        let image_pipe = make(
            "images",
            "vs_image",
            "fs_image",
            &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4],
            std::mem::size_of::<ImageInstance>() as u64,
            true,
        );

        Ok(Renderer {
            image_pipe,
            images: GrowBuffer::new(&device, "images", 1024),
            image_cache: std::collections::HashMap::new(),
            panels: GrowBuffer::new(&device, "panels", 4 * 1024),
            quads: GrowBuffer::new(&device, "quads", 64 * 1024),
            glyphs: GrowBuffer::new(&device, "glyphs", 256 * 1024),
            surface,
            device,
            queue,
            config,
            globals,
            bind_group,
            globals_small,
            bind_group_small,
            blur_layout,
            blur_sampler,
            no_blur,
            blur: None,
            blur_pipe,
            blur_offsets,
            atlas_tex,
            bg_pipe,
            panel_pipe,
            erase_pipe,
            backdrop_pipe,
            quad_pipe,
            opaque: true,
            glyph_pipe,
            fonts,
            font_pt,
            frames: 0,
        })
    }

    /// Bytes of image textures held (the images drawn in the last frame).
    pub fn image_texture_bytes(&self) -> usize {
        self.image_cache.values().map(|t| t.bytes).sum()
    }

    /// Upload `img` unless its texture is cached. False if it can't be drawn.
    fn image_texture(&mut self, img: &tb_scene::ImageQuad) -> bool {
        if self.image_cache.contains_key(&img.key) {
            return true;
        }
        let (w, h) = img.source.size();
        let max = self.device.limits().max_texture_dimension_2d;
        let data = img.source.rgba();
        if w == 0 || h == 0 || w > max || h > max || data.len() < (w * h * 4) as usize {
            return false;
        }
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("image"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data[..(w * h * 4) as usize],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
            size,
        );
        let group =
            blur_group(&self.device, &self.blur_layout, &tex.create_view(&Default::default()), &self.blur_sampler);
        self.image_cache.insert(
            img.key,
            ImageTexture { _tex: tex, group, bytes: (w * h * 4) as usize, _source: img.source.clone() },
        );
        true
    }

    pub fn cell_metrics(&self) -> CellMetrics {
        self.fonts.metrics
    }

    /// Cell size of the chrome font ([`tb_scene::FontStyle::small`]).
    pub fn small_metrics(&self) -> CellMetrics {
        self.fonts.small_metrics
    }

    /// Change the font size (config hot reload).
    pub fn set_font_size(&mut self, pt: f32, scale: f32) -> Result<(), RenderError> {
        self.font_pt = pt;
        self.set_scale(scale)
    }

    /// The ¼-resolution blur targets for a window of `w`×`h`, created on first use.
    fn blur_targets(&mut self, w: u32, h: u32) -> &BlurTargets {
        let size = ((w / BLUR_DOWNSCALE).max(1), (h / BLUR_DOWNSCALE).max(1));
        if self.blur.as_ref().is_none_or(|b| b.size != size) {
            let make = || {
                self.device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("blur"),
                        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: self.config.format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let views = [make(), make()];
            let groups = [
                blur_group(&self.device, &self.blur_layout, &views[0], &self.blur_sampler),
                blur_group(&self.device, &self.blur_layout, &views[1], &self.blur_sampler),
            ];
            self.blur = Some(BlurTargets { size, views, groups });
        }
        self.blur.as_ref().unwrap()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        self.surface.configure(&self.device, &self.config);
    }

    /// The display's scale factor changed: re-rasterize the font at the new size.
    pub fn set_scale(&mut self, scale: f32) -> Result<(), RenderError> {
        self.fonts = Fonts::new(self.font_pt, scale).map_err(RenderError)?;
        Ok(())
    }

    pub fn render(&mut self, scene: &Scene) -> Result<(), RenderError> {
        // A translucent window needs a non-opaque layer; keep it opaque otherwise so the
        // compositor can skip blending what is behind the window.
        let opaque = scene.background.opacity >= 1.0;
        if opaque != self.opaque {
            self.opaque = opaque;
            self.config.alpha_mode =
                if opaque { wgpu::CompositeAlphaMode::Opaque } else { wgpu::CompositeAlphaMode::PostMultiplied };
            self.surface.configure(&self.device, &self.config);
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Timeout => return Ok(()),
            other => return Err(RenderError(format!("surface: {other:?}"))),
        };

        let view = frame.texture.create_view(&Default::default());
        let (w, h) = (self.config.width, self.config.height);
        let enc = self.draw(scene, &view, w, h);
        self.queue.submit([enc.finish()]);
        self.queue.present(frame);
        self.frames += 1;
        Ok(())
    }

    /// Render `scene` offscreen and return RGBA8 pixels (for `--snapshot` and visual tests).
    pub fn snapshot(&mut self, scene: &Scene) -> Result<(u32, u32, Vec<u8>), RenderError> {
        let (w, h) = (self.config.width, self.config.height);
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("snapshot"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        let mut enc = self.draw(scene, &view, w, h);
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snapshot readback"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(err)?;
        let data = slice.get_mapped_range().map_err(err)?;
        let bgra = matches!(self.config.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let line = &data[(y * row) as usize..(y * row + w * 4) as usize];
            for px in line.as_chunks::<4>().0 {
                // Premultiplied in the target; PNGs want straight alpha.
                let (r, g, b, a) = if bgra { (px[2], px[1], px[0], px[3]) } else { (px[0], px[1], px[2], px[3]) };
                let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
                out.extend_from_slice(&[un(r), un(g), un(b), a]);
            }
        }
        drop(data);
        buf.unmap();
        Ok((w, h, out))
    }

    /// Record every pass for `scene` into a new encoder targeting `view`.
    fn draw(&mut self, scene: &Scene, view: &wgpu::TextureView, width: u32, height: u32) -> wgpu::CommandEncoder {
        // Globals.
        let bg = &scene.background;
        let mut g = Globals {
            screen: [width as f32, height as f32],
            kind: match bg.kind {
                BackgroundKind::Solid => 0,
                BackgroundKind::Linear => 1,
                BackgroundKind::Mesh => 2,
            },
            angle: bg.angle_deg,
            c0: rgba(bg.colors[0]),
            c1: rgba(bg.colors[1]),
            c2: rgba(bg.colors[2]),
            px_scale: 1.0,
            opacity: bg.opacity.clamp(0.0, 1.0),
            _pad: [0.0; 2],
            region: match scene.see_through {
                Some(r) => [r.x, r.y, r.x + r.w, r.y + r.h],
                None => [f32::MIN, f32::MIN, f32::MAX, f32::MAX],
            },
        };
        self.queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&g));
        g.px_scale = BLUR_DOWNSCALE as f32;
        self.queue.write_buffer(&self.globals_small, 0, bytemuck::bytes_of(&g));

        // Instances. Glyph lookups may rasterize into the atlas, so do them before upload.
        let mut panels = Vec::new();
        let mut quads = Vec::new();
        let mut glyphs = Vec::new();
        let mut images = Vec::new();
        let mut image_keys = Vec::new();
        let mut ranges = Vec::with_capacity(scene.layers.len());
        for layer in &scene.layers {
            let i0 = images.len() as u32;
            for im in &layer.images {
                if self.image_texture(im) {
                    images.push(ImageInstance {
                        rect: [im.rect.x, im.rect.y, im.rect.w, im.rect.h],
                        params: [im.alpha, 0.0, 0.0, 0.0],
                    });
                    image_keys.push(im.key);
                }
            }
            let p0 = panels.len() as u32;
            let q0 = quads.len() as u32;
            let g0 = glyphs.len() as u32;
            // Backdrop panels first (they replace what is under them), then plain ones.
            let mut sorted: Vec<&tb_scene::Panel> = layer.panels.iter().collect();
            sorted.sort_by_key(|p| !p.backdrop);
            let pb = p0 + sorted.iter().filter(|p| p.backdrop).count() as u32;
            panels.extend(sorted.into_iter().map(|p| PanelInstance {
                rect: [p.rect.x, p.rect.y, p.rect.w, p.rect.h],
                tint: rgba(p.tint),
                params: [p.radius, p.opacity, p.border_width, p.backdrop as u32 as f32],
                border: rgba(p.border),
                extra: [p.alpha, 0.0, 0.0, 0.0],
            }));
            quads.extend(layer.quads.iter().map(|q| QuadInstance {
                rect: [q.rect.x, q.rect.y, q.rect.w, q.rect.h],
                color: rgba(q.color),
                params: [q.radius, 0.0, 0.0, 0.0],
            }));
            for cg in &layer.glyphs {
                if let Some(e) = self.fonts.glyph(cg.ch, cg.style) {
                    let baseline = if cg.style.small { self.fonts.small_baseline } else { self.fonts.baseline };
                    glyphs.push(GlyphInstance {
                        rect: [cg.x + e.left, cg.y + baseline - e.top, e.width, e.height],
                        uv: e.uv,
                        color: rgba(cg.color),
                    });
                }
            }
            ranges.push(LayerRanges {
                clip: layer.clip,
                backdrop: p0..pb,
                panels: pb..panels.len() as u32,
                quads: q0..quads.len() as u32,
                images: i0..images.len() as u32,
                glyphs: g0..glyphs.len() as u32,
            });
        }
        // Textures not drawn this frame go (pay only for what's visible).
        if self.image_cache.len() > image_keys.len() {
            self.image_cache.retain(|k, _| image_keys.contains(k));
        }
        if self.fonts.atlas.dirty {
            let size = self.fonts.atlas.size;
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &self.fonts.atlas.pixels,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size), rows_per_image: Some(size) },
                wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            );
            self.fonts.atlas.dirty = false;
        }
        self.panels.upload(&self.device, &self.queue, bytemuck::cast_slice(&panels));
        self.quads.upload(&self.device, &self.queue, bytemuck::cast_slice(&quads));
        self.glyphs.upload(&self.device, &self.queue, bytemuck::cast_slice(&glyphs));
        self.images.upload(&self.device, &self.queue, bytemuck::cast_slice(&images));

        let mut enc = self.device.create_command_encoder(&Default::default());

        // The blurred backdrop: background + layers[..at] at ¼ resolution, then Kawase.
        let mut backdrop = None;
        if let Some(blur) = scene.blur {
            let at = blur.at.min(ranges.len());
            self.blur_targets(width, height);
            let t = self.blur.as_ref().unwrap();
            let size = t.size;
            let small = 1.0 / BLUR_DOWNSCALE as f32;
            let passes = ((2.0 * blur.radius * small).sqrt().ceil() as u32).clamp(1, MAX_BLUR_PASSES);
            {
                let mut pass = begin(&mut enc, &t.views[0], "blur source");
                pass.set_bind_group(0, &self.bind_group_small, &[]);
                pass.set_bind_group(1, &self.no_blur, &[]);
                pass.set_pipeline(&self.bg_pipe);
                pass.draw(0..3, 0..1);
                for r in &ranges[..at] {
                    let Some((x, y, w, h)) = scissor(r.clip, size, small) else { continue };
                    pass.set_scissor_rect(x, y, w, h);
                    self.draw_layer(&mut pass, r, &image_keys, &self.no_blur);
                }
            }
            let mut src = 0;
            for i in 0..passes {
                let dst = 1 - src;
                let mut pass = begin(&mut enc, &t.views[dst], "blur");
                pass.set_bind_group(0, &self.bind_group_small, &[]);
                pass.set_bind_group(1, &t.groups[src], &[]);
                pass.set_pipeline(&self.blur_pipe);
                pass.set_vertex_buffer(0, self.blur_offsets.slice(..));
                pass.draw(0..3, i..i + 1);
                src = dst;
            }
            backdrop = Some(src);
        }

        {
            let mut pass = begin(&mut enc, view, "frame");
            pass.set_bind_group(0, &self.bind_group, &[]);
            let group1 = match (backdrop, &self.blur) {
                (Some(i), Some(t)) => &t.groups[i],
                _ => &self.no_blur,
            };
            pass.set_bind_group(1, group1, &[]);
            pass.set_pipeline(&self.bg_pipe);
            pass.draw(0..3, 0..1);
            for r in &ranges {
                let Some((x, y, w, h)) = scissor(r.clip, (width, height), 1.0) else { continue };
                pass.set_scissor_rect(x, y, w, h);
                self.draw_layer(&mut pass, r, &image_keys, group1);
            }
        }
        enc
    }

    /// `group1` is the frame's group(1) (the backdrop); image draws rebind it per image
    /// and put it back.
    fn draw_layer(&self, pass: &mut wgpu::RenderPass<'_>, r: &LayerRanges, keys: &[u64], group1: &wgpu::BindGroup) {
        if !r.backdrop.is_empty() {
            pass.set_vertex_buffer(0, self.panels.buf.slice(..));
            pass.set_pipeline(&self.erase_pipe);
            pass.draw(0..4, r.backdrop.clone());
            pass.set_pipeline(&self.backdrop_pipe);
            pass.draw(0..4, r.backdrop.clone());
        }
        if !r.panels.is_empty() {
            pass.set_pipeline(&self.panel_pipe);
            pass.set_vertex_buffer(0, self.panels.buf.slice(..));
            pass.draw(0..4, r.panels.clone());
        }
        if !r.quads.is_empty() {
            pass.set_pipeline(&self.quad_pipe);
            pass.set_vertex_buffer(0, self.quads.buf.slice(..));
            pass.draw(0..4, r.quads.clone());
        }
        if !r.images.is_empty() {
            pass.set_pipeline(&self.image_pipe);
            pass.set_vertex_buffer(0, self.images.buf.slice(..));
            for i in r.images.clone() {
                let Some(t) = self.image_cache.get(&keys[i as usize]) else { continue };
                pass.set_bind_group(1, &t.group, &[]);
                pass.draw(0..4, i..i + 1);
            }
            pass.set_bind_group(1, group1, &[]);
        }
        if !r.glyphs.is_empty() {
            pass.set_pipeline(&self.glyph_pipe);
            pass.set_vertex_buffer(0, self.glyphs.buf.slice(..));
            pass.draw(0..4, r.glyphs.clone());
        }
    }
}

/// One scene layer's instance ranges.
struct LayerRanges {
    clip: Option<Rect>,
    backdrop: Range<u32>,
    panels: Range<u32>,
    quads: Range<u32>,
    images: Range<u32>,
    glyphs: Range<u32>,
}

fn begin<'a>(enc: &'a mut wgpu::CommandEncoder, view: &'a wgpu::TextureView, label: &str) -> wgpu::RenderPass<'a> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}
