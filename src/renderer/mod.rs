//! wgpu renderer: instanced rounded rects plus textured quads for glyphs and images.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use winit::window::Window;

use crate::draw::{DrawList, GlyphCmd};
use crate::font::{Fonts, FontSize, FontStyle};

const ATLAS_SIZE: u32 = 2048;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    screen: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RectInstance {
    rect: [f32; 4],
    color: [f32; 4],
    clip: [f32; 4],
    radius: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct QuadInstance {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    clip: [f32; 4],
    kind: u32,
}

#[derive(Clone, Copy)]
struct GlyphEntry {
    uv: [f32; 4],
    width: f32,
    height: f32,
    left: f32,
    top: f32,
    colored: bool,
}

struct Atlas {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    x: u32,
    y: u32,
    row_height: u32,
}

impl Atlas {
    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w + 1 > ATLAS_SIZE || h + 1 > ATLAS_SIZE {
            return None;
        }
        if self.x + w + 1 > ATLAS_SIZE {
            self.x = 0;
            self.y += self.row_height + 1;
            self.row_height = 0;
        }
        if self.y + h + 1 > ATLAS_SIZE {
            return None;
        }
        let pos = (self.x, self.y);
        self.x += w + 1;
        self.row_height = self.row_height.max(h);
        Some(pos)
    }

    fn clear(&mut self) {
        self.x = 0;
        self.y = 0;
        self.row_height = 0;
    }
}

struct GpuImage {
    bind_group: wgpu::BindGroup,
    last_used: u64,
}

enum Target {
    Surface { surface: wgpu::Surface<'static>, config: wgpu::SurfaceConfiguration },
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    target: Target,
    format: wgpu::TextureFormat,
    pub transparent: bool,
    rect_pipeline: wgpu::RenderPipeline,
    quad_pipeline: wgpu::RenderPipeline,
    globals_buffer: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    linear_sampler: wgpu::Sampler,
    atlas: Atlas,
    glyphs: HashMap<(char, FontStyle, FontSize), Option<GlyphEntry>>,
    images: HashMap<u64, GpuImage>,
    rect_buffer: wgpu::Buffer,
    quad_buffer: wgpu::Buffer,
    frame: u64,
    pub fonts: Fonts,
}

/// Create a surface for the window on the given backends and pick an adapter that can draw to it.
fn open_adapter(
    window: &Arc<Window>,
    display: winit::event_loop::OwnedDisplayHandle,
    backends: wgpu::Backends,
) -> anyhow_like::Result<(wgpu::Surface<'static>, wgpu::Adapter)> {
    let mut desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display));
    desc.backends = backends;
    // DirectX 12 only presents with an alpha channel when its swapchain is on a composition
    // visual; one made directly from the window is always opaque.
    desc.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
    let instance = wgpu::Instance::new(desc);
    let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;

    let request = |fallback: bool| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: fallback,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
    };
    // Machines without a usable GPU (VMs, remote desktops) still have a software adapter,
    // such as WARP on Windows, which is only offered when asked for explicitly.
    let adapter = request(false).or_else(|err| {
        log::warn!("No GPU adapter ({err}); trying a software renderer");
        request(true)
    });
    let adapter = adapter.map_err(|e| e.to_string())?;
    Ok((surface, adapter))
}

impl Renderer {
    pub fn new(
        window: Arc<Window>,
        display: winit::event_loop::OwnedDisplayHandle,
        fonts: Fonts,
        backend: &str,
    ) -> anyhow_like::Result<Renderer> {
        // Vulkan plus the platform's native API, and OpenGL.
        let any = wgpu::Backends::PRIMARY | wgpu::Backends::GL;
        let attempts: &[wgpu::Backends] = match backend {
            "vulkan" => &[wgpu::Backends::VULKAN],
            "gl" => &[wgpu::Backends::GL],
            "dx12" => &[wgpu::Backends::DX12],
            // On Windows only DirectX 12 can present a window with an alpha channel, so it is
            // tried first, software adapter included.
            _ if cfg!(windows) => &[wgpu::Backends::DX12, any],
            _ => &[any],
        };
        let mut opened = Err("no GPU backend to try".to_string());
        for &backends in attempts {
            opened = open_adapter(&window, display.clone(), backends);
            match &opened {
                Ok(_) => break,
                Err(err) => log::warn!("No adapter for {backends:?}: {err}"),
            }
        }
        let (surface, adapter) = opened?;
        let info = adapter.get_info();
        log::info!("Using GPU adapter: {} ({:?})", info.name, info.backend);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("alphaterm"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        // The default handler panics; a rendering glitch should not take the terminal down.
        device.on_uncaptured_error(Arc::new(|err| log::error!("GPU error: {err}")));

        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("surface is not supported by the adapter")?;
        let caps = surface.get_capabilities(&adapter);
        // Blend in gamma space like most terminals, with a full 8-bit alpha channel
        // (10-bit formats only have 2 bits of alpha).
        let format = [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm]
            .into_iter()
            .find(|f| caps.formats.contains(f))
            .or_else(|| caps.formats.iter().copied().find(|f| !f.is_srgb()))
            .unwrap_or(config.format.remove_srgb_suffix());
        config.format = format;
        let premultiplied = caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied);
        config.alpha_mode = if premultiplied { wgpu::CompositeAlphaMode::PreMultiplied } else { caps.alpha_modes[0] };
        // wgpu's GL backend reports only "opaque", but on Wayland its EGL surface keeps the
        // alpha channel and the compositor blends it.
        let transparent = premultiplied || (cfg!(unix) && info.backend == wgpu::Backend::Gl);
        config.present_mode = wgpu::PresentMode::AutoVsync;
        config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &config);

        let target = Target::Surface { surface, config };
        Ok(Self::with_device(device, queue, target, format, transparent, fonts))
    }

    fn with_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        target: Target,
        format: wgpu::TextureFormat,
        transparent: bool,
        fonts: Fonts,
    ) -> Renderer {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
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

        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals_buffer.as_entire_binding() }],
        });

        let rect_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rect"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let quad_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("quad"),
            bind_group_layouts: &[Some(&globals_layout), Some(&texture_layout)],
            immediate_size: 0,
        });

        let blend = Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        });

        let rect_attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32];
        let rect_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rect"),
            layout: Some(&rect_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("rect_vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<RectInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &rect_attrs,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("rect_fs"),
                compilation_options: Default::default(),
                targets: &[blend.clone()],
            }),
            multiview_mask: None,
            cache: None,
        });

        let quad_attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Uint32];
        let quad_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("quad"),
            layout: Some(&quad_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("quad_vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<QuadInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &quad_attrs,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("quad_fs"),
                compilation_options: Default::default(),
                targets: &[blend],
            }),
            multiview_mask: None,
            cache: None,
        });

        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d { width: ATLAS_SIZE, height: ATLAS_SIZE, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas_texture.create_view(&Default::default());
        let atlas_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("atlas"),
            layout: &texture_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&atlas_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&nearest_sampler) },
            ],
        });

        let rect_buffer = Self::instance_buffer(&device, 4096 * std::mem::size_of::<RectInstance>() as u64);
        let quad_buffer = Self::instance_buffer(&device, 16384 * std::mem::size_of::<QuadInstance>() as u64);

        Renderer {
            device,
            queue,
            target,
            format,
            transparent,
            rect_pipeline,
            quad_pipeline,
            globals_buffer,
            globals_bind_group,
            texture_layout,
            linear_sampler,
            atlas: Atlas { texture: atlas_texture, bind_group: atlas_bind_group, x: 0, y: 0, row_height: 0 },
            glyphs: HashMap::new(),
            images: HashMap::new(),
            rect_buffer,
            quad_buffer,
            frame: 0,
            fonts,
        }
    }

    fn instance_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let Target::Surface { surface, config } = &mut self.target;
        config.width = width.max(1);
        config.height = height.max(1);
        surface.configure(&self.device, config);
    }

    pub fn size(&self) -> (u32, u32) {
        let Target::Surface { config, .. } = &self.target;
        (config.width, config.height)
    }

    /// Drop cached glyphs, e.g. after the font size changed.
    pub fn clear_glyph_cache(&mut self) {
        self.glyphs.clear();
        self.atlas.clear();
    }

    pub fn has_image(&self, id: u64) -> bool {
        self.images.contains_key(&id)
    }

    pub fn upload_image(&mut self, id: u64, width: u32, height: u32, rgba: &[u8]) {
        let max = self.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max || height > max || rgba.len() != (width as usize * height as usize * 4) {
            log::warn!("Skipping image {id} ({width}x{height}): unsupported size");
            return;
        }
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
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
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
            size,
        );
        let view = texture.create_view(&Default::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.linear_sampler) },
            ],
        });
        self.images.insert(id, GpuImage { bind_group, last_used: self.frame });
    }

    fn glyph_entry(&mut self, c: char, style: FontStyle, size: FontSize) -> Option<Option<GlyphEntry>> {
        let key = (c, style, size);
        if let Some(entry) = self.glyphs.get(&key) {
            return Some(*entry);
        }
        let Some(raster) = self.fonts.rasterize(c, style, size) else {
            self.glyphs.insert(key, None);
            return Some(None);
        };
        if raster.width == 0 || raster.height == 0 {
            self.glyphs.insert(key, None);
            return Some(None);
        }
        // `None` here means the atlas is full.
        let (x, y) = self.atlas.alloc(raster.width, raster.height)?;
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.atlas.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &raster.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(raster.width * 4),
                rows_per_image: Some(raster.height),
            },
            wgpu::Extent3d { width: raster.width, height: raster.height, depth_or_array_layers: 1 },
        );
        let s = ATLAS_SIZE as f32;
        let entry = GlyphEntry {
            uv: [x as f32 / s, y as f32 / s, raster.width as f32 / s, raster.height as f32 / s],
            width: raster.width as f32,
            height: raster.height as f32,
            left: raster.left as f32,
            top: raster.top as f32,
            colored: raster.colored,
        };
        self.glyphs.insert(key, Some(entry));
        Some(Some(entry))
    }

    fn glyph_instance(&mut self, g: &GlyphCmd) -> Option<Option<QuadInstance>> {
        let entry = match self.glyph_entry(g.c, g.style, g.size)? {
            Some(entry) => entry,
            None => return Some(None),
        };
        let mut rect = [g.x + entry.left, g.y - entry.top, entry.width, entry.height];
        if entry.colored {
            // Color emoji bitmaps can be larger than the cell; fit them into the line height.
            let m = self.fonts.metrics(g.size);
            if entry.height > m.height * 1.05 {
                let scale = m.height / entry.height;
                rect = [g.x, g.y - m.baseline, entry.width * scale, entry.height * scale];
            }
        }
        Some(Some(QuadInstance {
            rect,
            uv: entry.uv,
            color: g.color,
            clip: g.clip,
            kind: if entry.colored { 1 } else { 0 },
        }))
    }

    /// Render a frame to the window surface.
    pub fn render(&mut self, list: &DrawList) {
        let Target::Surface { surface, config } = &self.target;
        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                surface.configure(&self.device, config);
                return;
            },
            _ => return,
        };
        let view = frame.texture.create_view(&Default::default());
        self.encode(list, &view);
        self.queue.present(frame);
    }

    fn encode(&mut self, list: &DrawList, view: &wgpu::TextureView) {
        self.frame += 1;
        let (width, height) = self.size();
        self.queue.write_buffer(
            &self.globals_buffer,
            0,
            bytemuck::bytes_of(&Globals { screen: [width as f32, height as f32], _pad: [0.0; 2] }),
        );

        // Resolve everything into instance arrays; retry once with a fresh atlas when it overflows.
        let mut attempt = 0;
        let (rects, quads, batches) = loop {
            match self.build_instances(list) {
                Some(result) => break result,
                None if attempt == 0 => {
                    log::debug!("Glyph atlas full, clearing");
                    self.clear_glyph_cache();
                    attempt += 1;
                },
                None => {
                    log::warn!("Glyph atlas overflow");
                    return;
                },
            }
        };

        let rect_bytes = bytemuck::cast_slice::<_, u8>(&rects);
        if rect_bytes.len() as u64 > self.rect_buffer.size() {
            self.rect_buffer = Self::instance_buffer(&self.device, (rect_bytes.len() as u64).next_power_of_two());
        }
        let quad_bytes = bytemuck::cast_slice::<_, u8>(&quads);
        if quad_bytes.len() as u64 > self.quad_buffer.size() {
            self.quad_buffer = Self::instance_buffer(&self.device, (quad_bytes.len() as u64).next_power_of_two());
        }
        if !rect_bytes.is_empty() {
            self.queue.write_buffer(&self.rect_buffer, 0, rect_bytes);
        }
        if !quad_bytes.is_empty() {
            self.queue.write_buffer(&self.quad_buffer, 0, quad_bytes);
        }

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_bind_group, &[]);
            for batch in &batches {
                match batch {
                    Batch::Rects(range) => {
                        pass.set_pipeline(&self.rect_pipeline);
                        pass.set_vertex_buffer(0, self.rect_buffer.slice(..));
                        pass.draw(0..6, range.clone());
                    },
                    Batch::Quads(range, texture) => {
                        let bind_group = match texture {
                            None => &self.atlas.bind_group,
                            Some(id) => match self.images.get(id) {
                                Some(image) => &image.bind_group,
                                None => continue,
                            },
                        };
                        pass.set_pipeline(&self.quad_pipeline);
                        pass.set_bind_group(1, bind_group, &[]);
                        pass.set_vertex_buffer(0, self.quad_buffer.slice(..));
                        pass.draw(0..6, range.clone());
                    },
                }
            }
        }
        self.queue.submit([encoder.finish()]);

        // Free image textures that have not been drawn for a while.
        let frame = self.frame;
        self.images.retain(|_, image| frame - image.last_used < 600);
    }

    #[allow(clippy::type_complexity)]
    fn build_instances(&mut self, list: &DrawList) -> Option<(Vec<RectInstance>, Vec<QuadInstance>, Vec<Batch>)> {
        let mut rects = Vec::new();
        let mut quads = Vec::new();
        let mut batches = Vec::new();
        for layer in &list.layers {
            let start = rects.len() as u32;
            rects.extend(layer.rects.iter().map(|r| RectInstance {
                rect: r.rect,
                color: r.color,
                clip: r.clip,
                radius: r.radius,
            }));
            if rects.len() as u32 > start {
                batches.push(Batch::Rects(start..rects.len() as u32));
            }

            for image in &layer.images {
                let Some(gpu) = self.images.get_mut(&image.id) else { continue };
                gpu.last_used = self.frame;
                let start = quads.len() as u32;
                quads.push(QuadInstance {
                    rect: image.rect,
                    uv: image.uv,
                    color: [1.0; 4],
                    clip: image.clip,
                    kind: 2,
                });
                batches.push(Batch::Quads(start..start + 1, Some(image.id)));
            }

            let start = quads.len() as u32;
            for glyph in &layer.glyphs {
                if let Some(instance) = self.glyph_instance(glyph)? {
                    quads.push(instance);
                }
            }
            if quads.len() as u32 > start {
                batches.push(Batch::Quads(start..quads.len() as u32, None));
            }
        }
        Some((rects, quads, batches))
    }

    /// Render a frame into an offscreen texture and return it as RGBA8 pixels.
    pub fn capture(&mut self, list: &DrawList) -> (u32, u32, Vec<u8>) {
        let (width, height) = self.size();
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("capture"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        self.encode(list, &view);

        let bytes_per_row = (width * 4).div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture"),
            size: (bytes_per_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        let _ = self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        let data = buffer.get_mapped_range(..).expect("mapped capture buffer").to_vec();
        let bgra = matches!(self.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height {
            let start = (row * bytes_per_row) as usize;
            for px in data[start..start + (width * 4) as usize].chunks_exact(4) {
                let (r, g, b, a) = if bgra { (px[2], px[1], px[0], px[3]) } else { (px[0], px[1], px[2], px[3]) };
                // The framebuffer is premultiplied; PNG wants straight alpha.
                let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
                out.extend_from_slice(&[un(r), un(g), un(b), a]);
            }
        }
        (width, height, out)
    }
}

enum Batch {
    Rects(std::ops::Range<u32>),
    Quads(std::ops::Range<u32>, Option<u64>),
}

/// Minimal string error type so renderer setup errors can be reported.
pub mod anyhow_like {
    pub type Result<T> = std::result::Result<T, String>;
}
