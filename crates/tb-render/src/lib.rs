//! The only crate that knows about wgpu (ARCHITECTURE §3.1, §9): turns a [`Scene`] into
//! GPU work. Draws only when asked; there is no render loop here.
//!
//! Passes, in order: background gradient (in the shader, no cached texture), glass
//! panels, then each layer's quads and glyphs under its clip rect.

mod font;

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};
use tb_scene::{BackgroundKind, CellMetrics, Rgba, Scene};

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
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PanelInstance {
    rect: [f32; 4],
    tint: [f32; 4],
    params: [f32; 4],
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

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    atlas_tex: wgpu::Texture,
    bg_pipe: wgpu::RenderPipeline,
    panel_pipe: wgpu::RenderPipeline,
    quad_pipe: wgpu::RenderPipeline,
    glyph_pipe: wgpu::RenderPipeline,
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
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&atlas_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tblocked shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shader.wgsl"))),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tblocked layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });

        let make = |label: &str, vs: &str, fs: &str, attrs: &[wgpu::VertexAttribute], stride: u64, strip: bool| {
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
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let bg_pipe = make("background", "vs_bg", "fs_bg", &[], 0, false);
        let panel_pipe = make(
            "panels",
            "vs_panel",
            "fs_panel",
            &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
            std::mem::size_of::<PanelInstance>() as u64,
            true,
        );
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

        Ok(Renderer {
            panels: GrowBuffer::new(&device, "panels", 4 * 1024),
            quads: GrowBuffer::new(&device, "quads", 64 * 1024),
            glyphs: GrowBuffer::new(&device, "glyphs", 256 * 1024),
            surface,
            device,
            queue,
            config,
            globals,
            bind_group,
            atlas_tex,
            bg_pipe,
            panel_pipe,
            quad_pipe,
            glyph_pipe,
            fonts,
            font_pt,
            frames: 0,
        })
    }

    pub fn cell_metrics(&self) -> CellMetrics {
        self.fonts.metrics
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
                if bgra {
                    out.extend_from_slice(&[px[2], px[1], px[0], 255]);
                } else {
                    out.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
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
        let g = Globals {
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
        };
        self.queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&g));

        // Instances. Glyph lookups may rasterize into the atlas, so do them before upload.
        let panels: Vec<PanelInstance> = scene
            .panels
            .iter()
            .map(|p| PanelInstance {
                rect: [p.rect.x, p.rect.y, p.rect.w, p.rect.h],
                tint: rgba(p.tint),
                params: [p.radius, p.opacity, p.border, p.border_width],
            })
            .collect();
        let mut quads = Vec::new();
        let mut glyphs = Vec::new();
        let mut ranges = Vec::with_capacity(scene.layers.len());
        let baseline = self.fonts.baseline;
        for layer in &scene.layers {
            let q0 = quads.len() as u32;
            let g0 = glyphs.len() as u32;
            quads.extend(
                layer
                    .quads
                    .iter()
                    .map(|q| QuadInstance {
                        rect: [q.rect.x, q.rect.y, q.rect.w, q.rect.h],
                        color: rgba(q.color),
                        params: [q.radius, 0.0, 0.0, 0.0],
                    }),
            );
            for cg in &layer.glyphs {
                if let Some(e) = self.fonts.glyph(cg.ch, cg.style) {
                    glyphs.push(GlyphInstance {
                        rect: [cg.x + e.left, cg.y + baseline - e.top, e.width, e.height],
                        uv: e.uv,
                        color: rgba(cg.color),
                    });
                }
            }
            ranges.push((layer.clip, q0..quads.len() as u32, g0..glyphs.len() as u32));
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

        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.bg_pipe);
            pass.draw(0..3, 0..1);
            if !panels.is_empty() {
                pass.set_pipeline(&self.panel_pipe);
                pass.set_vertex_buffer(0, self.panels.buf.slice(..));
                pass.draw(0..4, 0..panels.len() as u32);
            }
            let (sw, sh) = (width, height);
            for (clip, qr, gr) in ranges {
                match clip {
                    Some(c) => {
                        let x = (c.x.max(0.0) as u32).min(sw);
                        let y = (c.y.max(0.0) as u32).min(sh);
                        let w = ((c.x + c.w).max(0.0) as u32).min(sw).saturating_sub(x);
                        let h = ((c.y + c.h).max(0.0) as u32).min(sh).saturating_sub(y);
                        if w == 0 || h == 0 {
                            continue;
                        }
                        pass.set_scissor_rect(x, y, w, h);
                    }
                    None => pass.set_scissor_rect(0, 0, sw, sh),
                }
                if !qr.is_empty() {
                    pass.set_pipeline(&self.quad_pipe);
                    pass.set_vertex_buffer(0, self.quads.buf.slice(..));
                    pass.draw(0..4, qr);
                }
                if !gr.is_empty() {
                    pass.set_pipeline(&self.glyph_pipe);
                    pass.set_vertex_buffer(0, self.glyphs.buf.slice(..));
                    pass.draw(0..4, gr);
                }
            }
        }
        enc
    }
}
