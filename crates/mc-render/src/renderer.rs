//! wgpu renderer.
//!
//! Design goals, in order: high frame rate, low memory, and a look close to the
//! vanilla client. Chunk geometry is uploaded once per revision into exact-size
//! buffers, culled per section against the view frustum, and drawn with one
//! texture bind group for the whole world. Nothing is re-uploaded per frame.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use mc_world::math::Aabb;
use wgpu::util::DeviceExt;

use crate::atlas::Atlas;
use crate::camera::Camera;
use crate::mesher::{SectionMesh, Vertex};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    fog_color: [f32; 4],
    /// (fog start, fog end, sky light factor, time of day)
    params: [f32; 4],
    /// (viewport width, viewport height, 0, 0) for the HUD pass.
    screen: [f32; 4],
    /// Zenith colour, gamma space (vanilla `World.getSkyColor`).
    sky_color: [f32; 4],
    /// Horizon/fog colour, gamma space (vanilla `updateFogColor`).
    fog_srgb: [f32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    /// (tan(fov/2), aspect, 0, 0) for the sky ray reconstruction.
    proj: [f32; 4],
}

/// Colours that make up the sky: the zenith colour, the fog/horizon colour and
/// the skylight factor the mesher baked into the terrain.
#[derive(Debug, Clone, Copy)]
pub struct Sky {
    pub color: [f32; 3],
    pub fog: [f32; 3],
    pub light: f32,
}

impl Default for Sky {
    fn default() -> Self {
        Self {
            color: [0.47, 0.65, 1.0],
            fog: [0.70, 0.81, 1.0],
            light: 1.0,
        }
    }
}

struct GpuMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    bounds: Aabb,
    revision: u32,
    /// Bytes of GPU memory held, shown by the F3 overlay.
    bytes: u64,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HudVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [u8; 4],
}

pub struct Renderer {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,

    chunk_pipeline: wgpu::RenderPipeline,
    /// Additive, two-sided variant used for the sun and the moon.
    celestial_pipeline: wgpu::RenderPipeline,
    /// Full-screen gradient drawn behind the world.
    sky_pipeline: wgpu::RenderPipeline,
    hud_pipeline: wgpu::RenderPipeline,

    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    chunk_bind_group: wgpu::BindGroup,
    first_frame: bool,
    /// Entity texture atlas and its bind group (same pipeline, other texture).
    #[allow(dead_code)]
    entity_texture: wgpu::Texture,
    entity_bind_group: wgpu::BindGroup,
    entity_vertices: Vec<Vertex>,
    entity_buffer: wgpu::Buffer,
    /// Vertex capacity of `entity_buffer`.
    #[allow(dead_code)]
    entity_capacity: u64,
    /// One buffer per unindexed batch: `queue.write_buffer` calls are staged
    /// before the command buffer runs, so sharing one buffer would make every
    /// draw read the last upload.
    outline_buffer: wgpu::Buffer,
    held_block_buffer: wgpu::Buffer,
    held_item_buffer: wgpu::Buffer,
    cloud_buffer: wgpu::Buffer,
    /// Selection-outline geometry, drawn with the block atlas' white cell.
    outline_vertices: Vec<Vertex>,
    /// Held block geometry (block atlas) and held item sprite (item atlas).
    held_block_vertices: Vec<Vertex>,
    held_item_vertices: Vec<Vertex>,
    /// Cloud layer: geometry rebuilt when the player moves, texture with a
    /// repeating sampler so the layer can tile past its edges.
    cloud_vertices: Vec<Vertex>,
    cloud_bind_group: wgpu::BindGroup,
    #[allow(dead_code)]
    cloud_texture: wgpu::Texture,
    /// The sun and moon quads, textured separately from the block atlas.
    sun_vertices: Vec<Vertex>,
    moon_vertices: Vec<Vertex>,
    sun_buffer: wgpu::Buffer,
    moon_buffer: wgpu::Buffer,
    sun_bind_group: wgpu::BindGroup,
    moon_bind_group: wgpu::BindGroup,
    /// Sky colours for the current frame.
    sky: Sky,
    /// Bitmap font metrics, built from the player's own font sheet.
    font: Option<crate::font::Font>,
    /// One batch per HUD texture, drawn back to front.
    hud_batches: [HudBatch; HUD_LAYERS],
    hud_bind_groups: [wgpu::BindGroup; HUD_LAYERS],
    item_bind_group: wgpu::BindGroup,
    /// Kept alive for the lifetime of the bind groups.
    #[allow(dead_code)]
    hud_texture: wgpu::Texture,
    #[allow(dead_code)]
    gui_texture: wgpu::Texture,
    #[allow(dead_code)]
    item_texture: wgpu::Texture,
    hud_size: (u32, u32),

    atlas_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,

    meshes: HashMap<(i32, i32, u8), GpuMesh>,

    /// Animated block textures (frames live CPU-side, uploaded as they change).
    animated: Vec<crate::atlas::AnimatedTexture>,
    pub atlas_cell: u32,
    /// GPU bytes in use by chunk geometry.
    pub gpu_bytes: u64,
    /// Adapter name and backend, shown in the debug overlay and the log.
    pub adapter_info: String,
}

const MAX_HUD_QUADS: usize = 4096;

/// Builds the bind group shared by every pipeline: the camera uniform, one
/// texture and a nearest sampler.
fn make_bind_group_with(
    device: &wgpu::Device,
    camera_buffer: &wgpu::Buffer,
    layout: &wgpu::BindGroupLayout,
    tex: &wgpu::TextureView,
    label: &str,
    address: wgpu::AddressMode,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: camera_buffer.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(tex) },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&device.create_sampler(
                    &wgpu::SamplerDescriptor {
                        label: Some("nearest"),
                        mag_filter: wgpu::FilterMode::Nearest,
                        min_filter: wgpu::FilterMode::Nearest,
                        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                        address_mode_u: address,
                        address_mode_v: address,
                        address_mode_w: address,
                        ..Default::default()
                    },
                )),
            },
        ],
    })
}

/// Optional textures the renderer uploads at startup. Anything missing falls
/// back to a 1x1 white pixel so the draw paths stay valid.
#[derive(Default)]
pub struct Textures {
    /// The bitmap font sheet (`font/ascii`).
    pub font: Option<crate::assets::Image>,
    /// `environment/clouds`.
    pub clouds: Option<crate::assets::Image>,
    /// `environment/sun`.
    pub sun: Option<crate::assets::Image>,
    /// `environment/moon_phases`.
    pub moon: Option<crate::assets::Image>,
}

/// Which texture a HUD quad samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudTexture {
    /// The bitmap font sheet (smallest index: plain quads live here too).
    Font = 0,
    /// The block texture atlas (block item icons).
    Block = 1,
    /// Container backgrounds and GUI chrome.
    Gui = 2,
    /// Item sprites.
    Item = 3,
    /// Entity textures (skins), used for the player head in the inventory.
    Entity = 4,
}

/// Draw order across the HUD pass.
const HUD_LAYERS: usize = 5;
const HUD_DRAW_ORDER: [HudTexture; HUD_LAYERS] = [
    HudTexture::Gui,
    HudTexture::Block,
    HudTexture::Item,
    HudTexture::Entity,
    HudTexture::Font,
];

struct HudBatch {
    vertices: Vec<HudVertex>,
    indices: Vec<u32>,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
}

impl Renderer {
    pub fn new(
        instance: &wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
        atlas: &Atlas,
        entity_atlas: &crate::atlas::EntityAtlas,
        gui_atlas: &crate::atlas::GuiAtlas,
        item_atlas: &crate::atlas::ItemAtlas,
        textures: Textures,
    ) -> Self {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .expect("no suitable GPU adapter");

        let info = adapter.get_info();
        let adapter_info = format!(
            "{} ({:?}, {:?})",
            info.name, info.backend, info.device_type
        );
        log::info!("gpu adapter: {adapter_info}");

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("mc-device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
            ..Default::default()
        }))
        .expect("failed to create device");

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8UnormSrgb
                        | wgpu::TextureFormat::Rgba8UnormSrgb
                        | wgpu::TextureFormat::Rgba16Float
                )
            })
            .unwrap_or(caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::AutoNoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::default(),
        };
        surface.configure(&device, &config);

        // --- atlas texture -------------------------------------------------
        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("block-atlas"),
            size: wgpu::Extent3d {
                width: atlas.width,
                height: atlas.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &atlas_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &atlas.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(atlas.width * 4),
                rows_per_image: Some(atlas.height),
            },
            wgpu::Extent3d { width: atlas.width, height: atlas.height, depth_or_array_layers: 1 },
        );
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // --- HUD texture ---------------------------------------------------
        let font = textures.font.as_ref().map(crate::font::Font::build);
        let (hud_w, hud_h, hud_pixels) = match &textures.font {
            Some(img) => (img.width.max(1), img.height.max(1), img.pixels.clone()),
            None => (1, 1, vec![255, 255, 255, 255]),
        };
        let hud_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hud"),
            size: wgpu::Extent3d { width: hud_w, height: hud_h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &hud_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &hud_pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(hud_w * 4),
                rows_per_image: Some(hud_h),
            },
            wgpu::Extent3d { width: hud_w, height: hud_h, depth_or_array_layers: 1 },
        );
        let hud_view = hud_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // --- cloud texture --------------------------------------------------
        let (cloud_w, cloud_h, cloud_pixels) = match &textures.clouds {
            Some(img) => (img.width.max(1), img.height.max(1), img.pixels.clone()),
            None => (1, 1, vec![255, 255, 255, 255]),
        };
        let cloud_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("clouds"),
            size: wgpu::Extent3d { width: cloud_w, height: cloud_h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &cloud_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &cloud_pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(cloud_w * 4),
                rows_per_image: Some(cloud_h),
            },
            wgpu::Extent3d { width: cloud_w, height: cloud_h, depth_or_array_layers: 1 },
        );
        let cloud_view = cloud_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // --- sun and moon ---------------------------------------------------
        let make_texture = |label: &str, image: Option<&crate::assets::Image>| {
            let (w, h, pixels) = match image {
                Some(img) => (img.width.max(1), img.height.max(1), img.pixels.clone()),
                None => (1, 1, vec![255, 255, 255, 255]),
            };
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        };
        let sun_view = make_texture("sun", textures.sun.as_ref());
        let moon_view = make_texture("moon-phases", textures.moon.as_ref());

        // --- entity texture -------------------------------------------------
        let entity_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("entity-atlas"),
            size: wgpu::Extent3d {
                width: entity_atlas.width,
                height: entity_atlas.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &entity_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &entity_atlas.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(entity_atlas.width * 4),
                rows_per_image: Some(entity_atlas.height),
            },
            wgpu::Extent3d {
                width: entity_atlas.width,
                height: entity_atlas.height,
                depth_or_array_layers: 1,
            },
        );
        let entity_view = entity_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // --- GUI and item atlases ------------------------------------------
        let upload = |label: &str, width: u32, height: u32, pixels: &[u8]| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            );
            texture
        };
        let gui_texture = upload("gui-atlas", gui_atlas.width, gui_atlas.height, &gui_atlas.pixels);
        let item_texture =
            upload("item-atlas", item_atlas.width, item_atlas.height, &item_atlas.pixels);

        // --- bind groups ---------------------------------------------------
        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("camera-uniform"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("main-bgl"),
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

        let make_bind_group = |tex: &wgpu::TextureView, label: &str| {
            make_bind_group_with(&device, &camera_buffer, &bind_group_layout, tex, label, wgpu::AddressMode::ClampToEdge)
        };

        let chunk_bind_group = make_bind_group(&atlas_view, "chunk-bg");
        let cloud_bind_group = make_bind_group_with(
            &device,
            &camera_buffer,
            &bind_group_layout,
            &cloud_view,
            "cloud-bg",
            wgpu::AddressMode::Repeat,
        );
        let sun_bind_group =
            make_bind_group(&sun_view, "sun-bg");
        let moon_bind_group =
            make_bind_group(&moon_view, "moon-bg");
        let hud_bind_group = make_bind_group(&hud_view, "hud-bg");
        let entity_bind_group = make_bind_group(&entity_view, "entity-bg");
        let gui_view = gui_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let gui_bind_group = make_bind_group(&gui_view, "gui-bg");
        let item_view = item_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let item_bind_group = make_bind_group(&item_view, "item-bg");

        let hud_bind_groups = [
            hud_bind_group,
            chunk_bind_group.clone(),
            gui_bind_group,
            item_bind_group.clone(),
            entity_bind_group.clone(),
        ];

        // --- pipelines -----------------------------------------------------
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let chunk_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("chunk"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/chunk.wgsl").into()),
        });
        let hud_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("hud"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/hud.wgsl").into()),
        });
        let sky_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sky"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/sky.wgsl").into()),
        });

        let depth_format = wgpu::TextureFormat::Depth32Float;
        let chunk_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("chunk-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &chunk_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x3,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 12,
                            shader_location: 1,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Unorm8x4,
                            offset: 20,
                            shader_location: 2,
                        },
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: Some(wgpu::Face::Back),
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &chunk_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // The sky is one oversized triangle drawn before the world; it needs no
        // vertex buffer and ignores depth.
        let sky_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sky-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &sky_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &sky_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // The sun and moon textures are white-on-black without an alpha
        // channel, so vanilla draws them additively and with culling off.
        let celestial_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("celestial-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &chunk_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x3,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 12,
                            shader_location: 1,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Unorm8x4,
                            offset: 20,
                            shader_location: 2,
                        },
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &chunk_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::SrcAlpha,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let hud_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hud-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &hud_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<HudVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 8,
                            shader_location: 1,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Unorm8x4,
                            offset: 16,
                            shader_location: 2,
                        },
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &hud_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let depth_view = create_depth(&device, &config);
        let entity_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("entity-vertices"),
            size: 65536 * std::mem::size_of::<Vertex>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let small_vertex_buffer = |label: &str, vertices: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: vertices * std::mem::size_of::<Vertex>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let outline_buffer = small_vertex_buffer("outline-vertices", 4096);
        let held_block_buffer = small_vertex_buffer("held-block-vertices", 4096);
        let held_item_buffer = small_vertex_buffer("held-item-vertices", 4096);
        let cloud_buffer = small_vertex_buffer("cloud-vertices", 16384);
        let sun_buffer = small_vertex_buffer("sun-vertices", 64);
        let moon_buffer = small_vertex_buffer("moon-vertices", 64);

        // Every batch gets room for MAX_HUD_QUADS quads: four vertices and
        // six indices each.
        let hud_batches = std::array::from_fn(|index| {
            let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("hud-vertices"),
                size: (MAX_HUD_QUADS * 4 * std::mem::size_of::<HudVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("hud-indices"),
                size: (MAX_HUD_QUADS * 6 * 4) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let _ = index;
            HudBatch { vertices: Vec::new(), indices: Vec::new(), vertex_buffer, index_buffer }
        });

        Self {
            device,
            queue,
            surface,
            config,
            chunk_pipeline,
            celestial_pipeline,
            sky_pipeline,
            hud_pipeline,
            camera_buffer,
            camera_bind_group: chunk_bind_group.clone(),
            chunk_bind_group,
            hud_bind_groups,
            hud_texture,
            hud_size: (hud_w, hud_h),
            font,
            atlas_texture,
            depth_view,
            meshes: HashMap::new(),
            hud_batches,
            gui_texture,
            item_texture,
            item_bind_group,
            first_frame: true,
            entity_texture,
            entity_bind_group,
            entity_vertices: Vec::new(),
            entity_buffer,
            entity_capacity: 65536,
            outline_buffer,
            held_block_buffer,
            held_item_buffer,
            cloud_buffer,
            outline_vertices: Vec::new(),
            held_block_vertices: Vec::new(),
            held_item_vertices: Vec::new(),
            cloud_vertices: Vec::new(),
            cloud_bind_group,
            cloud_texture,
            sun_vertices: Vec::new(),
            moon_vertices: Vec::new(),
            sun_buffer,
            moon_buffer,
            sun_bind_group,
            moon_bind_group,
            sky: Sky::default(),
            animated: atlas.animated.clone(),
            atlas_cell: atlas.cell,
            gpu_bytes: 0,
            adapter_info,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.depth_view = create_depth(&self.device, &self.config);
    }

    pub fn hud_size(&self) -> (u32, u32) {
        self.hud_size
    }

    /// Glyph metrics of the loaded font sheet, if one was found.
    pub fn font(&self) -> Option<&crate::font::Font> {
        self.font.as_ref()
    }

    /// Width of `text` in screen pixels at `scale`.
    pub fn text_width(&self, text: &str, scale: f32) -> f32 {
        match &self.font {
            Some(font) => font.text_width(text, scale),
            None => text.chars().count() as f32 * 8.0 * scale,
        }
    }

    /// Uploads (or replaces) the geometry of one section.
    pub fn upload_section(&mut self, key: (i32, i32, u8), mesh: &SectionMesh, revision: u32) {
        if mesh.is_empty() {
            self.remove_section(key);
            return;
        }

        let vb = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("chunk-vb"),
            contents: bytemuck::cast_slice(&mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let ib = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("chunk-ib"),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let bytes = (mesh.vertices.len() * std::mem::size_of::<Vertex>()
            + mesh.indices.len() * 4) as u64;

        if let Some(old) = self.meshes.remove(&key) {
            self.gpu_bytes = self.gpu_bytes.saturating_sub(old.bytes);
        }
        self.gpu_bytes += bytes;

        self.meshes.insert(
            key,
            GpuMesh {
                vertex_buffer: vb,
                index_buffer: ib,
                index_count: mesh.indices.len() as u32,
                bounds: mesh.bounds.unwrap_or(Aabb::block(0, 0, 0)),
                revision,
                bytes,
            },
        );
    }

    pub fn remove_section(&mut self, key: (i32, i32, u8)) {
        if let Some(old) = self.meshes.remove(&key) {
            self.gpu_bytes = self.gpu_bytes.saturating_sub(old.bytes);
        }
    }

    pub fn has_section(&self, key: (i32, i32, u8), revision: u32) -> bool {
        self.meshes.get(&key).map(|m| m.revision == revision).unwrap_or(false)
    }

    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// Re-uploads animated texture frames that changed this frame.
    pub fn update_animations(&mut self, elapsed_ms: f32) {
        let cell = self.atlas_cell;
        let mut changed_rects = Vec::new();
        for anim in &mut self.animated {
            let frames = anim.frames.len().max(1) as u32;
            let frame = ((elapsed_ms / anim.frame_time_ms) as u32) % frames;
            if frame != anim.current {
                anim.current = frame;
                changed_rects.push(anim.rect);
            }
        }
        if changed_rects.is_empty() {
            return;
        }
        for rect in changed_rects {
            if let Some(index) = self.animated.iter().position(|a| a.rect.x == rect.x && a.rect.y == rect.y) {
                let anim = &self.animated[index];
                let pixels = anim.frames[anim.current as usize].clone();
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.atlas_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: rect.x, y: rect.y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &pixels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(cell * 4),
                        rows_per_image: Some(cell),
                    },
                    wgpu::Extent3d { width: cell, height: cell, depth_or_array_layers: 1 },
                );
            }
        }
    }

    /// Entity geometry for this frame (rebuilt by the client every frame).
    pub fn set_entity_vertices(&mut self, vertices: Vec<Vertex>) {
        self.entity_vertices = vertices;
    }

    /// Selection outline for the targeted block.
    pub fn set_outline_vertices(&mut self, vertices: Vec<Vertex>) {
        self.outline_vertices = vertices;
    }

    /// First-person view model: the held block (block atlas) and the held item
    /// sprite (item atlas), both in world space in front of the camera.
    pub fn set_held_vertices(&mut self, block: Vec<Vertex>, item: Vec<Vertex>) {
        self.held_block_vertices = block;
        self.held_item_vertices = item;
    }

    /// Clears the HUD batches; call before pushing quads.
    pub fn begin_hud(&mut self) {
        for batch in &mut self.hud_batches {
            batch.vertices.clear();
            batch.indices.clear();
        }
    }

    /// Pushes a quad with explicit corner positions and texture coordinates.
    ///
    /// Item icons are isometric cubes, so their faces are parallelograms; the
    /// axis-aligned helpers cannot express them.
    pub fn push_hud_quad_corners(
        &mut self,
        texture: HudTexture,
        corners: [[f32; 2]; 4],
        uvs: [[f32; 2]; 4],
        color: [u8; 4],
    ) {
        let batch = &mut self.hud_batches[texture as usize];
        if (batch.vertices.len() / 4) >= MAX_HUD_QUADS {
            return;
        }
        let base = batch.vertices.len() as u32;
        for i in 0..4 {
            batch.vertices.push(HudVertex { pos: corners[i], uv: uvs[i], color });
        }
        batch
            .indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// Pushes a quad into the batch for `texture`.
    pub fn push_hud_quad_tex(
        &mut self,
        texture: HudTexture,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uv: [f32; 4],
        color: [u8; 4],
    ) {
        let batch = &mut self.hud_batches[texture as usize];
        if (batch.vertices.len() / 4) >= MAX_HUD_QUADS {
            return;
        }
        let base = batch.vertices.len() as u32;
        let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        let uvs = [[uv[0], uv[1]], [uv[2], uv[1]], [uv[2], uv[3]], [uv[0], uv[3]]];
        for i in 0..4 {
            batch.vertices.push(HudVertex { pos: corners[i], uv: uvs[i], color });
        }
        batch
            .indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// Pushes a quad that samples the block atlas (block item icons, GUI).
    pub fn push_hud_block_quad(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uv: [f32; 4],
        color: [u8; 4],
    ) {
        self.push_hud_quad_tex(HudTexture::Block, x, y, w, h, uv, color);
    }

    /// Pushes a quad that samples the container GUI sheet.
    pub fn push_hud_gui_quad(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uv: [f32; 4],
        color: [u8; 4],
    ) {
        self.push_hud_quad_tex(HudTexture::Gui, x, y, w, h, uv, color);
    }

    /// Pushes a quad that samples the item sprite atlas.
    pub fn push_hud_item_quad(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uv: [f32; 4],
        color: [u8; 4],
    ) {
        self.push_hud_quad_tex(HudTexture::Item, x, y, w, h, uv, color);
    }

    /// Pushes a textured quad in HUD pixel space (origin top-left).
    pub fn push_hud_quad(&mut self, x: f32, y: f32, w: f32, h: f32, uv: [f32; 4], color: [u8; 4]) {
        self.push_hud_quad_tex(HudTexture::Font, x, y, w, h, uv, color);
    }

    /// Pushes a solid colour quad (used for panels and bars).
    pub fn push_hud_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) {
        self.push_hud_quad(x, y, w, h, [-1.0, -1.0, -1.0, -1.0], color);
    }

    /// Solid colour quad in a specific batch, for overlays that must sit under
    /// (or over) a particular texture layer.
    pub fn push_hud_rect_tex(
        &mut self,
        texture: HudTexture,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [u8; 4],
    ) {
        self.push_hud_quad_tex(texture, x, y, w, h, [-1.0, -1.0, -1.0, -1.0], color);
    }

    /// Uploads everything this frame needs: the camera uniform and both HUD
    /// vertex batches.
    fn prepare_frame(&mut self, camera: &Camera, sky: Sky) {
        let forward = camera.forward();
        // Same basis `Mat4::view` builds: right = forward x up, up = right x
        // forward.
        let right = {
            let v = [
                forward[1] * 0.0 - forward[2] * 1.0,
                forward[2] * 0.0 - forward[0] * 0.0,
                forward[0] * 1.0 - forward[1] * 0.0,
            ];
            let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
            [v[0] / len, v[1] / len, v[2] / len]
        };
        let up = [
            right[1] * forward[2] - right[2] * forward[1],
            right[2] * forward[0] - right[0] * forward[2],
            right[0] * forward[1] - right[1] * forward[0],
        ];
        let uniform = CameraUniform {
            view_proj: camera.view_projection().to_cols_array_2d(),
            camera_pos: [camera.pos[0] as f32, camera.pos[1] as f32, camera.pos[2] as f32, 1.0],
            // The target is sRGB, so the skylight tint has to be linear here
            // for the presented colour to match the value the client chose.
            fog_color: [
                crate::srgb_to_linear(sky.fog[0]),
                crate::srgb_to_linear(sky.fog[1]),
                crate::srgb_to_linear(sky.fog[2]),
                1.0,
            ],
            params: [
                camera.fog_start as f32,
                camera.fog_end as f32,
                sky.light,
                0.0,
            ],
            screen: [self.config.width as f32, self.config.height as f32, 0.0, 0.0],
            // The sky shader mixes in gamma space, like the fixed-function
            // pipeline, and converts the result itself.
            sky_color: [sky.color[0], sky.color[1], sky.color[2], 1.0],
            fog_srgb: [sky.fog[0], sky.fog[1], sky.fog[2], 1.0],
            forward: [forward[0], forward[1], forward[2], 0.0],
            right: [right[0], right[1], right[2], 0.0],
            up: [up[0], up[1], up[2], 0.0],
            proj: [
                (camera.fov.to_radians() * 0.5).tan(),
                camera.aspect,
                0.0,
                0.0,
            ],
        };
        self.sky = sky;
        self.queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&uniform));

        for batch in &self.hud_batches {
            if batch.indices.is_empty() {
                continue;
            }
            self.queue.write_buffer(&batch.vertex_buffer, 0, bytemuck::cast_slice(&batch.vertices));
            self.queue.write_buffer(&batch.index_buffer, 0, bytemuck::cast_slice(&batch.indices));
        }

    }

    /// Replaces the cloud layer for this frame. Vertices are world-space; the
    /// shader makes them camera-relative.
    pub fn set_cloud_vertices(&mut self, vertices: &[Vertex]) {
        self.cloud_vertices.clear();
        self.cloud_vertices.extend_from_slice(vertices);
    }

    /// Replaces the sun and moon quads for this frame.
    pub fn set_celestial(&mut self, sun: &[Vertex], moon: &[Vertex]) {
        self.sun_vertices.clear();
        self.sun_vertices.extend_from_slice(sun);
        self.moon_vertices.clear();
        self.moon_vertices.extend_from_slice(moon);
    }

    /// Draws one frame: world then HUD.
    pub fn render(&mut self, camera: &Camera, sky: Sky) {
        self.prepare_frame(camera, sky);
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                match self.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(f) => f,
                    _ => return,
                }
            }
            _ => return,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        self.encode_world_and_hud(&mut encoder, &view, camera, sky);

        self.queue.submit(Some(encoder.finish()));
        // A `SurfaceTexture` that is dropped without `present` is *discarded*,
        // so the window never showed anything and the swapchain ran dry.
        drop(view);
        self.queue.present(frame);

        if self.first_frame {
            self.first_frame = false;
            log::info!(
                "first frame presented: {}x{} {:?}, {} chunk sections uploaded",
                self.config.width,
                self.config.height,
                self.config.format,
                self.meshes.len()
            );
        }
    }

    /// Records the world pass and the HUD pass into `encoder`.
    fn encode_world_and_hud(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        camera: &Camera,
        sky: Sky,
    ) {
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("world"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: crate::srgb_to_linear(sky.fog[0]) as f64,
                            g: crate::srgb_to_linear(sky.fog[1]) as f64,
                            b: crate::srgb_to_linear(sky.fog[2]) as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            // Sky first: one triangle covering the view, no depth.
            pass.set_pipeline(&self.sky_pipeline);
            pass.set_bind_group(0, &self.chunk_bind_group, &[]);
            pass.draw(0..3, 0..1);

            pass.set_pipeline(&self.chunk_pipeline);
            pass.set_bind_group(0, &self.chunk_bind_group, &[]);

            // The cloud layer sits behind the terrain in depth, so it can be
            // drawn before it.
            if !self.cloud_vertices.is_empty() {
                self.queue.write_buffer(
                    &self.cloud_buffer,
                    0,
                    bytemuck::cast_slice(&self.cloud_vertices),
                );
                pass.set_bind_group(0, &self.cloud_bind_group, &[]);
                pass.set_vertex_buffer(0, self.cloud_buffer.slice(..));
                pass.draw(0..self.cloud_vertices.len() as u32, 0..1);
                pass.set_bind_group(0, &self.chunk_bind_group, &[]);
            }

            // Sun and moon sit in the sky, drawn additively over everything.
            pass.set_pipeline(&self.celestial_pipeline);
            if !self.sun_vertices.is_empty() {
                self.queue.write_buffer(&self.sun_buffer, 0, bytemuck::cast_slice(&self.sun_vertices));
                pass.set_bind_group(0, &self.sun_bind_group, &[]);
                pass.set_vertex_buffer(0, self.sun_buffer.slice(..));
                pass.draw(0..self.sun_vertices.len() as u32, 0..1);
            }
            if !self.moon_vertices.is_empty() {
                self.queue.write_buffer(&self.moon_buffer, 0, bytemuck::cast_slice(&self.moon_vertices));
                pass.set_bind_group(0, &self.moon_bind_group, &[]);
                pass.set_vertex_buffer(0, self.moon_buffer.slice(..));
                pass.draw(0..self.moon_vertices.len() as u32, 0..1);
            }
            pass.set_pipeline(&self.chunk_pipeline);
            pass.set_bind_group(0, &self.chunk_bind_group, &[]);

            let frustum = camera.frustum();
            for mesh in self.meshes.values() {
                if !frustum.intersects_aabb(&mesh.bounds) {
                    continue;
                }
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }

            // Selection outline uses the block atlas' white cell.
            if !self.outline_vertices.is_empty() {
                self.queue.write_buffer(
                    &self.outline_buffer,
                    0,
                    bytemuck::cast_slice(&self.outline_vertices),
                );
                pass.set_vertex_buffer(0, self.outline_buffer.slice(..));
                pass.draw(0..self.outline_vertices.len() as u32, 0..1);
            }

            // Held block and item, drawn last so they sit over the terrain.
            if !self.held_block_vertices.is_empty() {
                self.queue.write_buffer(
                    &self.held_block_buffer,
                    0,
                    bytemuck::cast_slice(&self.held_block_vertices),
                );
                pass.set_bind_group(0, &self.chunk_bind_group, &[]);
                pass.set_vertex_buffer(0, self.held_block_buffer.slice(..));
                pass.draw(0..self.held_block_vertices.len() as u32, 0..1);
            }

            if !self.held_item_vertices.is_empty() {
                self.queue.write_buffer(
                    &self.held_item_buffer,
                    0,
                    bytemuck::cast_slice(&self.held_item_vertices),
                );
                pass.set_bind_group(0, &self.item_bind_group, &[]);
                pass.set_vertex_buffer(0, self.held_item_buffer.slice(..));
                pass.draw(0..self.held_item_vertices.len() as u32, 0..1);
            }

            // Entities share the world pipeline but use the skin atlas.
            if !self.entity_vertices.is_empty() {
                self.queue.write_buffer(
                    &self.entity_buffer,
                    0,
                    bytemuck::cast_slice(&self.entity_vertices),
                );
                pass.set_bind_group(0, &self.entity_bind_group, &[]);
                pass.set_vertex_buffer(0, self.entity_buffer.slice(..));
                pass.draw(0..self.entity_vertices.len() as u32, 0..1);
            }
        }

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hud"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            // GUI chrome, then icons, then text on top.
            pass.set_pipeline(&self.hud_pipeline);
            for layer in HUD_DRAW_ORDER {
                let batch = &self.hud_batches[layer as usize];
                if batch.indices.is_empty() {
                    continue;
                }
                pass.set_bind_group(0, &self.hud_bind_groups[layer as usize], &[]);
                pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
                pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..batch.indices.len() as u32, 0, 0..1);
            }
        }
    }

    /// Renders one frame into an offscreen texture and writes it as a PNG.
    ///
    /// `--screenshot` uses this so a frame can be inspected without a display;
    /// it also makes a visual regression visible in an automated run.
    pub fn capture(
        &mut self,
        path: &std::path::Path,
        camera: &Camera,
        sky: Sky,
    ) -> Result<(), String> {
        let (width, height) = (self.config.width, self.config.height);
        let format = self.config.format;
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("capture"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());

        self.prepare_frame(camera, sky);

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("capture"),
        });
        self.encode_world_and_hud(&mut encoder, &view, camera, sky);

        // Readback rows must be aligned to 256 bytes.
        let unpadded = width * 4;
        let padded = unpadded.div_ceil(256) * 256;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture-readback"),
            size: (padded * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| format!("gpu poll failed: {e:?}"))?;
        let data = slice
            .get_mapped_range()
            .map_err(|e| format!("mapped range failed: {e:?}"))?
            .to_vec();

        let mut rgba = vec![0u8; (width * height * 4) as usize];
        let bgra = matches!(
            format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        for y in 0..height as usize {
            let src = &data[y * padded as usize..y * padded as usize + unpadded as usize];
            let dst = &mut rgba[y * unpadded as usize..(y + 1) * unpadded as usize];
            if bgra {
                for x in 0..width as usize {
                    dst[x * 4] = src[x * 4 + 2];
                    dst[x * 4 + 1] = src[x * 4 + 1];
                    dst[x * 4 + 2] = src[x * 4];
                    dst[x * 4 + 3] = src[x * 4 + 3];
                }
            } else {
                dst.copy_from_slice(src);
            }
        }
        readback.unmap();

        let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
        let writer = std::io::BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&rgba).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Number of draw calls issued last frame (mesh count after culling is
    /// tracked by the caller for the F3 overlay).
    pub fn visible_sections(&self, camera: &Camera) -> usize {
        let frustum = camera.frustum();
        self.meshes.values().filter(|m| frustum.intersects_aabb(&m.bounds)).count()
    }

    pub fn set_present_mode(&mut self, vsync: bool) {
        self.config.present_mode = if vsync {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        self.surface.configure(&self.device, &self.config);
    }

    /// Font sheet dimensions, needed to lay out text.
    pub fn hud_dimensions(&self) -> (u32, u32) {
        self.hud_size
    }

    pub fn camera_bind_group(&self) -> &wgpu::BindGroup {
        &self.camera_bind_group
    }
}

fn create_depth(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth"),
        size: wgpu::Extent3d {
            width: config.width,
            height: config.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}
