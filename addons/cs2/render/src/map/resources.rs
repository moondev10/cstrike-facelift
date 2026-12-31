//! What a map's drawing is made of on the GPU: its textures uploaded, the layouts and the
//! groups of the frame and of each material, the pipelines, and the constants CS2's shaders
//! read, laid out as they read them.

use super::*;

/// What a map's textures are uploaded with.
pub(super) struct Uploader<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) vpk: &'a Vpk,
    pub(super) textures: Textures,
    pub(super) bc: bool,
}

impl<'a> Uploader<'a> {
    pub(super) fn new(device: &'a wgpu::Device, queue: &'a wgpu::Queue, vpk: &'a Vpk) -> Uploader<'a> {
        Uploader { device, queue, vpk, textures: Textures::new(device), bc: device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC) }
    }

    /// `t` as a material samples it (a resource at the size materials are read at).
    pub(super) fn material(&mut self, t: &Texture) -> wgpu::TextureView {
        match t {
            Texture::Resource { path, srgb } => self.textures.get(self.device, self.queue, self.vpk, path, *srgb).unwrap_or_else(|| self.textures.solid(self.device, self.queue, [255; 4], *srgb)),
            Texture::Solid { rgba, srgb } => self.textures.solid(self.device, self.queue, *rgba, *srgb),
            Texture::Image(image) => self.image(image).0.create_view(&Default::default()),
        }
    }

    /// `t` at its full size, as `dimension` (a flat texture's first layer, a volume, a cube),
    /// with its size (layers or slices deep); `None` (logged) when it cannot be read.
    pub(super) fn full(&mut self, t: &Texture, dimension: wgpu::TextureViewDimension) -> Option<(wgpu::TextureView, (u32, u32, u32), u32)> {
        let (texture, size) = match t {
            Texture::Resource { path, srgb } => {
                let mips = read_resource(self.vpk, path).and_then(|r| texture::load(&r, LIGHTMAP_SIZE)).map_err(|e| log::warn!("CS2 map texture {path}: {e}")).ok()?;
                let size = (mips.width, mips.height, mips.depth.max(mips.faces));
                (upload(self.device, self.queue, path, &mips, *srgb, self.bc).map_err(|e| log::warn!("CS2 map texture {path}: {e}")).ok()?, size)
            }
            Texture::Image(image) => self.image(image),
            Texture::Solid { rgba, srgb } => {
                let cube = matches!(dimension, wgpu::TextureViewDimension::Cube | wgpu::TextureViewDimension::CubeArray);
                let layers = if cube { 6 } else { 1 };
                let mips = Mips { format: Format::Rgba8, width: 1, height: 1, faces: layers, depth: 1, levels: vec![rgba.repeat(layers as usize)] };
                (upload(self.device, self.queue, "cs2 map solid", &mips, *srgb, false).ok()?, (1, 1, layers))
            }
        };
        let flat = matches!(dimension, wgpu::TextureViewDimension::D2);
        let layers = texture.depth_or_array_layers();
        let whole = match dimension {
            wgpu::TextureViewDimension::Cube => layers == 6,
            wgpu::TextureViewDimension::CubeArray => layers % 6 == 0,
            _ => true,
        };
        if !whole {
            return None;
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(dimension), array_layer_count: flat.then_some(1), ..Default::default() });
        Some((view, size, texture.mip_level_count()))
    }

    /// An image of the caller's on the GPU, with its mips when asked.
    pub(super) fn image(&mut self, image: &Image) -> (wgpu::Texture, (u32, u32, u32)) {
        let (format, pixel) = match image.format {
            ImageFormat::Rgba8 { srgb: true } => (wgpu::TextureFormat::Rgba8UnormSrgb, 4),
            ImageFormat::Rgba8 { srgb: false } => (wgpu::TextureFormat::Rgba8Unorm, 4),
            ImageFormat::Rg8 => (wgpu::TextureFormat::Rg8Unorm, 2),
            ImageFormat::Rgba16Float => (wgpu::TextureFormat::Rgba16Float, 8),
        };
        // (Baked light may be drawn anew under other light styles: `styles`.)
        let drawn = if image.format == ImageFormat::Rgba16Float { wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() };
        let volume = image.depth > 1;
        let levels = if image.mips && !volume && image.format != ImageFormat::Rgba16Float { mip_chain(image, pixel as usize) } else { vec![image.data.clone()] };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cs2 map image"),
            size: wgpu::Extent3d { width: image.width, height: image.height, depth_or_array_layers: image.depth.max(1) },
            mip_level_count: levels.len() as u32,
            sample_count: 1,
            dimension: if volume { wgpu::TextureDimension::D3 } else { wgpu::TextureDimension::D2 },
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | drawn,
            view_formats: &[],
        });
        for (level, data) in levels.iter().enumerate() {
            let (w, h) = ((image.width >> level).max(1), (image.height >> level).max(1));
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: level as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * pixel), rows_per_image: Some(h) },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: image.depth.max(1) },
            );
        }
        (texture, (image.width, image.height, image.depth.max(1)))
    }
}

/// The levels of an image of `channels` bytes a texel down to 1×1, each the average of the level
/// above's 2×2 (in linear light for sRGB colour).
pub(super) fn mip_chain(image: &Image, channels: usize) -> Vec<Vec<u8>> {
    let srgb = image.format == ImageFormat::Rgba8 { srgb: true };
    let to_linear: Vec<f32> = (0..=255u32).map(|v| srgb_to_linear(v as f32 / 255.0)).collect();
    let decode = |v: u8, channel: usize| if srgb && channel < 3 { to_linear[usize::from(v)] } else { f32::from(v) / 255.0 };
    let encode = |v: f32, channel: usize| (if srgb && channel < 3 { linear_to_srgb(v) } else { v } * 255.0).round().clamp(0.0, 255.0) as u8;
    let mut levels = vec![image.data.clone()];
    let (mut w, mut h) = (image.width as usize, image.height as usize);
    while w > 1 || h > 1 {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let Some(above) = levels.last() else { break };
        let mut next = vec![0u8; nw * nh * channels];
        for y in 0..nh {
            for x in 0..nw {
                for c in 0..channels {
                    let at = |sx: usize, sy: usize| above.get(((sy.min(h - 1) * w) + sx.min(w - 1)) * channels + c).copied().unwrap_or(0);
                    let sum = decode(at(2 * x, 2 * y), c) + decode(at(2 * x + 1, 2 * y), c) + decode(at(2 * x, 2 * y + 1), c) + decode(at(2 * x + 1, 2 * y + 1), c);
                    next[(y * nw + x) * channels + c] = encode(sum / 4.0, c);
                }
            }
        }
        levels.push(next);
        (w, h) = (nw, nh);
    }
    levels
}

pub(super) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

pub(super) fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// CS2's least cable radius per unit ahead of the eye (client.dll's csgo per-view constants
/// +628, `sub_1811FA820`: the tangent of the view's field of view over the screen's height, times
/// `r_csgo_cable_pixel_radius_clamp` 1.2) [INFERENCE: the field of view across the screen].
pub(super) fn cable_pixel_radius(camera: &Camera) -> f32 {
    const PIXELS: f32 = 1.2;
    let fov = 2.0 * (1.0 / camera.view_proj.row(0).truncate().length().max(1e-6)).atan();
    (fov / camera.size.1.max(1) as f32).tan() * PIXELS
}

pub(super) struct Layouts {
    pub(super) frame: wgpu::BindGroupLayout,
    /// Each shader's material group's ([`Shader::program`]).
    pub(super) materials: [wgpu::BindGroupLayout; 14],
}

impl Layouts {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let texture = |binding: u32, dimension: wgpu::TextureViewDimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: dimension, multisampled: false },
            count: None,
        };
        let sampler = |binding: u32| wgpu::BindGroupLayoutEntry { binding, visibility: fragment, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None };
        let uniform = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let (d2, d3) = (wgpu::TextureViewDimension::D2, wgpu::TextureViewDimension::D3);
        let frame = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 map frame"),
            entries: &[
                uniform(0),
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: fragment, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }, count: None },
                texture(2, d2),
                texture(3, d2),
                texture(4, d3),
                texture(5, d3),
                texture(6, d2),
                sampler(7),
                texture(8, wgpu::TextureViewDimension::Cube),
                texture(9, d2),
                texture(10, d2),
                texture(11, wgpu::TextureViewDimension::CubeArray),
                wgpu::BindGroupLayoutEntry { binding: 12, visibility: fragment, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }, count: None },
                texture(13, d2),
                wgpu::BindGroupLayoutEntry { binding: 14, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: d3, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 15, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                uniform(16),
                uniform(17),
            ],
        });
        let generic = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 map material"),
            entries: &[uniform(0), texture(1, d2), texture(2, d2), texture(3, d2), texture(4, d2), texture(5, d2), texture(6, d2), texture(7, d2), texture(8, d2), sampler(9)],
        });
        let environment = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 map environment material"),
            entries: &[uniform(0), texture(1, d2), texture(2, d2), texture(3, d2), texture(4, d2), sampler(5)],
        });
        let mut blend_entries: Vec<wgpu::BindGroupLayoutEntry> = vec![uniform(0)];
        blend_entries.extend((1..=13).map(|b| texture(b, d2)));
        blend_entries.push(sampler(14));
        let blend = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map environment blend material"), entries: &blend_entries });
        let foliage = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 map foliage material"),
            entries: &[uniform(0), texture(1, d2), texture(2, d2), texture(3, d2), texture(4, d2), texture(5, d2), sampler(6)],
        });
        let mut complex_entries: Vec<wgpu::BindGroupLayoutEntry> = vec![uniform(0)];
        complex_entries.extend((1..=10).map(|b| texture(b, d2)));
        complex_entries.push(sampler(11));
        let complex = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map complex material"), entries: &complex_entries });
        let overlay = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cs2 map overlay material"),
            entries: &[uniform(0), texture(1, d2), texture(2, d2), texture(3, d2), texture(4, d2), texture(5, d2), texture(6, d2), sampler(7)],
        });
        let mut vertexlit_entries: Vec<wgpu::BindGroupLayoutEntry> = vec![uniform(0)];
        vertexlit_entries.extend((1..=9).map(|b| texture(b, d2)));
        vertexlit_entries.push(sampler(10));
        let vertexlit = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map vertexlit material"), entries: &vertexlit_entries });
        let simple = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map simple material"), entries: &[uniform(0), texture(1, d2), texture(2, d2), texture(3, d2), sampler(4)] });
        let mut parallax_entries: Vec<wgpu::BindGroupLayoutEntry> = vec![uniform(0)];
        parallax_entries.extend((1..=7).map(|b| texture(b, d2)));
        parallax_entries.push(sampler(8));
        let parallax = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map parallax material"), entries: &parallax_entries });
        let glass = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map glass material"), entries: &[uniform(0), texture(1, d2), texture(2, d2), texture(3, d2), sampler(4)] });
        let water = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map water material"), entries: &[uniform(0), texture(1, d2), texture(2, d2), texture(3, d2), texture(4, d2), texture(5, d2), sampler(6)] });
        let cables = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map cables material"), entries: &[uniform(0), texture(1, d2), texture(2, d2), texture(3, d2), sampler(4)] });
        let effects = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map effects material"), entries: &[uniform(0), texture(1, d2), texture(2, d2), texture(3, d2), texture(4, d2), sampler(5)] });
        let unlit = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cs2 map unlit material"), entries: &[uniform(0), texture(1, d2), texture(2, d2), sampler(3)] });
        Self { frame, materials: [generic, environment, blend, foliage, complex, overlay, vertexlit, simple, parallax, glass, water, cables, effects, unlit] }
    }
}

/// CS2's `g_sUserConfig` for address modes `[u, v]` (`g_nTextureAddressModeU`, `…V`): trilinear,
/// anisotropic. Mirror once (4) as mirror: the same within one mirrored repeat [INFERENCE: the
/// materials taking it stay there]; border transparent black.
pub(super) fn user_config(device: &wgpu::Device, [u, v]: [u32; 2]) -> wgpu::Sampler {
    let mode = |m: u32| match m {
        1 | 4 => wgpu::AddressMode::MirrorRepeat,
        2 => wgpu::AddressMode::ClampToEdge,
        3 => wgpu::AddressMode::ClampToBorder,
        _ => wgpu::AddressMode::Repeat,
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("cs2 map material"),
        address_mode_u: mode(u),
        address_mode_v: mode(v),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: 8,
        border_color: (u == 3 || v == 3).then_some(wgpu::SamplerBorderColor::TransparentBlack),
        ..Default::default()
    })
}

/// A material's group: its constants and its textures, as its shader takes them; its sampler
/// from `samplers` (by address modes, made once).
pub(super) fn material_group(uploader: &mut Uploader, layouts: &Layouts, samplers: &mut HashMap<[u32; 2], wgpu::Sampler>, m: &Material) -> GpuMaterial {
    let (constants, textures, two_sided): (Vec<u8>, &[Texture], bool) = match &m.shader {
        Shader::Generic { params: p, textures } => {
            let uniform = ParamsUniform {
                kind: m.kind as u32,
                flags: p.flags,
                fancy: p.fancy,
                pad: 0,
                tint1: p.tint1,
                tint2: p.tint2,
                color_tint: p.color_tint,
                border_tint: p.border_tint,
                blend: p.blend,
                bevel: p.bevel,
                misc: p.misc,
                xforms: p.xforms,
                detail: p.detail,
                detail_scale: p.detail_scale,
            };
            (bytemuck::bytes_of(&uniform).to_vec(), textures.as_slice(), p.flags & TWO_SIDED != 0)
        }
        Shader::Environment(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::EnvironmentBlend(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::Foliage(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::Complex(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::Overlay(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, false),
        Shader::VertexLit(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::Simple(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::Parallax(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::Glass(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::Water(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::Cables(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, false),
        Shader::Effects(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
        Shader::Unlit(e) => (bytemuck::bytes_of(&e.params).to_vec(), &e.textures, e.two_sided),
    };
    let program = m.shader.program();
    let device = uploader.device;
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 map material"), contents: &constants, usage: wgpu::BufferUsages::UNIFORM });
    let views: Vec<wgpu::TextureView> = textures.iter().map(|t| uploader.material(t)).collect();
    let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }];
    entries.extend(views.iter().enumerate().map(|(i, v)| wgpu::BindGroupEntry { binding: i as u32 + 1, resource: wgpu::BindingResource::TextureView(v) }));
    let sampler = samplers.entry(m.address).or_insert_with(|| user_config(device, m.address));
    entries.push(wgpu::BindGroupEntry { binding: views.len() as u32 + 1, resource: wgpu::BindingResource::Sampler(sampler) });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("cs2 map material"), layout: &layouts.materials[program], entries: &entries });
    let pass = match &m.shader {
        Shader::Complex(c) if c.additive => Pass::Additive,
        Shader::Overlay(o) if o.blend_mode == overlay::MOD2X => Pass::Mod2x,
        // Overlays never write depth: all are drawn over what is behind them.
        Shader::Overlay(_) => Pass::Blended,
        Shader::Glass(_) => Pass::Glass,
        Shader::Water(_) => Pass::Water,
        Shader::Cables(_) => Pass::Cable,
        Shader::Effects(e) => match (e.additive, e.two_sided) {
            (true, true) => Pass::AdditiveTwoSided,
            (true, false) => Pass::Additive,
            (false, true) => Pass::BlendedTwoSided,
            (false, false) => Pass::Blended,
        },
        // csgo_unlitgeneric's stock blend mode 4: blending off, depth written.
        Shader::Unlit(_) if two_sided => Pass::TwoSided,
        Shader::Unlit(_) => Pass::Opaque,
        _ if m.translucent => Pass::Blended,
        _ if two_sided => Pass::TwoSided,
        _ => Pass::Opaque,
    };
    GpuMaterial { group: RwLock::new(group), pass, program: m.shader.pipelines() }
}

/// The sky's pipeline: a triangle over the screen at the far plane, behind what the frame's pass
/// draws, writing no depth.
pub(super) fn sky_pipeline(device: &wgpu::Device, layout: &wgpu::PipelineLayout, shader: &wgpu::ShaderModule, Targets { color, depth, samples }: Targets) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cs2 map sky"),
        layout: Some(layout),
        vertex: wgpu::VertexState { module: shader, entry_point: Some("vs_sky"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_sky"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format: color, blend: None, write_mask: wgpu::ColorWrites::ALL })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
        multiview_mask: None,
        cache: None,
    })
}

/// Which of the map's pipelines: the frame's, the mirrored map's (which turns the faces round),
/// the 3D skybox's (its depth squeezed behind all else of the map), or the depth prepass's
/// (depth alone, alpha-tested materials tested).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Variant {
    Plain,
    Mirrored,
    Skybox,
    Depth,
}

/// The map's pipeline for `pass`, in `variant`, in its program's render `state` (its depth
/// bias; alpha to coverage where the targets have samples to cover, in its colour passes).
pub(super) fn pipeline(device: &wgpu::Device, layout: &wgpu::PipelineLayout, shader: &wgpu::ShaderModule, Targets { color, depth, samples }: Targets, pass: Pass, variant: Variant, state: RenderState) -> wgpu::RenderPipeline {
    const VERTEX: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32x2, 4 => Float32x2, 5 => Unorm8x4, 11 => Float32x2, 12 => Unorm8x4];
    const INSTANCE: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4, 10 => Uint32, 13 => Float32, 14 => Float32];
    // The water's output replaces what is behind it, its depth written [INFERENCE: its pixel
    // program's output alpha is 1, its render state the default's]; a rope blends over the frame
    // after its depth prepass.
    let blended = (pass.see_through() && pass != Pass::Water) || pass == Pass::Cable;
    let keep_alpha = wgpu::BlendState::ALPHA_BLENDING.alpha;
    let blend = match pass {
        Pass::Additive | Pass::AdditiveTwoSided => wgpu::BlendState { color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::SrcAlpha, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add }, alpha: keep_alpha },
        Pass::Mod2x => wgpu::BlendState { color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Dst, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add }, alpha: keep_alpha },
        Pass::Glass => wgpu::BlendState { color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::SrcAlpha, operation: wgpu::BlendOperation::Add }, alpha: keep_alpha },
        _ => wgpu::BlendState::ALPHA_BLENDING,
    };
    let color_targets = [Some(wgpu::ColorTargetState { format: color, blend: blended.then_some(blend), write_mask: wgpu::ColorWrites::ALL })];
    let depth_only = variant == Variant::Depth;
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(if blended { "cs2 map blended" } else { "cs2 map" }),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(if variant == Variant::Skybox { "vs_skybox" } else { "vs_main" }),
            compilation_options: Default::default(),
            buffers: &[
                Some(wgpu::VertexBufferLayout { array_stride: size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &VERTEX }),
                Some(wgpu::VertexBufferLayout { array_stride: size_of::<InstanceRow>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &INSTANCE }),
            ],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(if depth_only { "fs_depth" } else { "fs_main" }),
            compilation_options: Default::default(),
            targets: if depth_only { &[] } else { &color_targets },
        }),
        // CS2's meshes face counter-clockwise; their backs are culled but two-sided materials'.
        primitive: wgpu::PrimitiveState {
            front_face: if variant == Variant::Mirrored { wgpu::FrontFace::Cw } else { wgpu::FrontFace::Ccw },
            cull_mode: (!matches!(pass, Pass::TwoSided | Pass::BlendedTwoSided | Pass::AdditiveTwoSided)).then_some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth,
            depth_write_enabled: Some(!blended || variant == Variant::Depth),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: state.bias,
        }),
        multisample: wgpu::MultisampleState { count: samples, alpha_to_coverage_enabled: state.coverage && samples > 1 && !depth_only, ..Default::default() },
        multiview_mask: None,
        cache: None,
    })
}

/// The frame's groups and what they hold.
pub(super) struct FrameGroups {
    /// The frame's (the water's reflection bound) and the mirrored map's, each with its own
    /// uniform buffer; besides, the probe volumes, the baked lighting's textures, the fog's sky.
    pub(super) main: (wgpu::BindGroup, wgpu::Buffer),
    pub(super) mirror: (wgpu::BindGroup, wgpu::Buffer),
    /// The reflection's colour and depth targets.
    pub(super) reflection: (wgpu::TextureView, wgpu::TextureView),
    /// The colour correction, for the frame's shared post-processing.
    pub(super) lut: wgpu::TextureView,
    /// The frame's constants but the camera's.
    pub(super) uniform: FrameUniform,
    /// The fog's sky and constants, for CS2's world particles ([`crate::particle_scene`]).
    pub(super) fog_sky: wgpu::TextureView,
    pub(super) particle_fog: crate::particle_scene::ViewFog,
    /// The light probe volumes for CS2's own programs ([`crate::particle_scene::Probes`]).
    pub(super) probes: crate::particle_scene::Probes,
    /// The engine's dynamic lights and its [`LightCurve`] ([`Map::set_light_curve`]).
    pub(super) dynamic: wgpu::Buffer,
    pub(super) curve: wgpu::Buffer,
    /// The baked light the shaders read, for its light styles to be drawn into ([`Relight`]).
    pub(super) irradiance: wgpu::TextureView,
}

pub(super) fn frame_group(uploader: &mut Uploader, layouts: &Layouts, l: &Lighting) -> FrameGroups {
    use wgpu::TextureViewDimension as D;
    let blank = |u: &mut Uploader, rgba: [u8; 4], dimension: D| {
        let image = Image { width: 1, height: 1, depth: 1, format: ImageFormat::Rgba8 { srgb: false }, data: rgba.to_vec(), mips: false };
        let (texture, _) = u.image(&image);
        texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(dimension), ..Default::default() })
    };
    let blank_3d = |u: &mut Uploader, rgba: [u8; 4]| {
        let image = Image { width: 1, height: 1, depth: 2, format: ImageFormat::Rgba8 { srgb: false }, data: rgba.repeat(2), mips: false };
        u.image(&image).0.create_view(&Default::default())
    };
    let irradiance = l.irradiance.as_ref().and_then(|t| uploader.full(t, D::D2));
    // CS2's lightmap size (worldrenderer's baked constants: the largest of its lightmaps; CS2
    // bakes them all one size, a scene of the caller's may bake its shadows finer).
    let shadows = l.shadows.as_ref().and_then(|t| uploader.full(t, D::D2));
    let lightmap_size = [&irradiance, &shadows].into_iter().flatten().map(|(_, (w, h, _), _)| (*w).max(*h)).max().unwrap_or(0);
    let irradiance = irradiance.map_or_else(|| blank(uploader, [0, 0, 0, 255], D::D2), |(v, ..)| v);
    let directional = l.directional.as_ref().and_then(|t| uploader.full(t, D::D2));
    let has_directional = directional.is_some();
    let directional = directional.map_or_else(|| blank(uploader, [128, 128, 255, 255], D::D2), |(v, ..)| v);
    let shadows = shadows.map_or_else(|| blank(uploader, [0; 4], D::D2), |(v, ..)| v);
    // csgo_lightmappedgeneric's environment BRDF lookup (`textures/dev/brdf_lut`'s layer 1).
    let brdf_lut = uploader.textures.layer(uploader.device, uploader.queue, uploader.vpk, BRDF_LUT, 1).unwrap_or_else(|| blank(uploader, [0, 255, 0, 255], D::D2));
    let water_waves = uploader.material(&Texture::Resource { path: WATER_WAVES.to_owned(), srgb: false });
    let foliage_noise = uploader.full(&Texture::Resource { path: FOLIAGE_NOISE.to_owned(), srgb: false }, D::D3).map_or_else(|| blank_3d(uploader, [128; 4]), |(v, ..)| v);
    let atlas = l.probes.as_ref().and_then(|p| uploader.full(&p.atlas, D::D3));
    let atlas_size = atlas.as_ref().map_or((1, 1, 6), |(_, s, _)| *s);
    let probes = atlas.map_or_else(|| blank_3d(uploader, [0, 0, 0, 255]), |(v, ..)| v);
    let probe_shadows = l.probes.as_ref().and_then(|p| uploader.full(&p.shadows, D::D3)).map_or_else(|| blank_3d(uploader, [0; 4]), |(v, ..)| v);
    let lut = match l.post.lut.as_ref().filter(|t| t.valid()) {
        Some(t) => {
            let data = t.rgba[..(t.size * t.size * t.size * 4) as usize].to_vec();
            uploader.image(&Image { width: t.size, height: t.size, depth: t.size, format: ImageFormat::Rgba8 { srgb: false }, data, mips: false }).0.create_view(&Default::default())
        }
        None => blank_3d(uploader, [255; 4]),
    };
    let fog_sky = l.fog.as_ref().and_then(|f| uploader.full(&f.sky, D::Cube));
    let fog_mips = fog_sky.as_ref().map_or(1, |(.., m)| *m);
    let fog_view = match fog_sky {
        Some((v, ..)) => v,
        None => uploader.full(&Texture::Solid { rgba: [0; 4], srgb: false }, D::Cube).map_or_else(|| blank(uploader, [0; 4], D::D2), |(v, ..)| v),
    };
    let cubes = l.env_maps.as_ref().and_then(|e| uploader.full(&e.cubes, D::CubeArray));
    let cubes_view = match cubes {
        Some((v, ..)) => v,
        None => uploader.full(&Texture::Solid { rgba: [0; 4], srgb: false }, D::CubeArray).map_or_else(|| blank(uploader, [0; 4], D::D2), |(v, ..)| v),
    };
    let mut rows: Vec<VolumeRow> = l.probes.as_ref().map(|p| p.volumes.iter().map(|v| volume_row(v, atlas_size)).collect()).unwrap_or_default();
    let count = rows.len();
    if rows.is_empty() {
        // A storage buffer may not be empty.
        rows.push(VolumeRow::zeroed());
    }
    let mut env_rows: Vec<EnvMapRow> = l.env_maps.as_ref().map(|e| e.maps.iter().map(env_map_row).collect()).unwrap_or_default();
    let env_count = env_rows.len();
    if env_rows.is_empty() {
        env_rows.push(EnvMapRow::zeroed());
    }
    let device = uploader.device;
    let volumes = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 map volumes"), contents: bytemuck::cast_slice(&rows), usage: wgpu::BufferUsages::STORAGE });
    let env_maps = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cs2 map environment maps"), contents: bytemuck::cast_slice(&env_rows), usage: wgpu::BufferUsages::STORAGE });
    let uniform_buffer = |label: &str, size: u64| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let frame_size = size_of::<FrameUniform>() as u64;
    let (frame, mirror_frame) = (uniform_buffer("cs2 map frame", frame_size), uniform_buffer("cs2 map mirrored frame", frame_size));
    let (dynamic, curve) = (uniform_buffer("cs2 map dynamic lights", dlights::DYNAMIC_SIZE), uniform_buffer("cs2 map light curve", size_of::<dlights::CurveUniform>() as u64));
    let clamp = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("cs2 map clamp"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let trilinear_wrap = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("cs2 map trilinear wrap"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let texture = |label: &str, (width, height): (u32, u32), levels: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size, mip_level_count: levels, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] })
    };
    let drawn = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    let target = |label: &str, size: (u32, u32), format: wgpu::TextureFormat, usage: wgpu::TextureUsages| texture(label, size, 1, format, usage).create_view(&Default::default());
    let reflection = target("cs2 map reflection", REFLECTION, REFLECTION_COLOR, drawn);
    let reflection_depth = target("cs2 map reflection depth", REFLECTION, REFLECTION_DEPTH, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let no_reflection = blank(uploader, [0; 4], D::D2);
    let group = |buffer: &wgpu::Buffer, reflected: &wgpu::TextureView| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cs2 map frame"),
            layout: &layouts.frame,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: volumes.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&irradiance) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&shadows) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&probes) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&probe_shadows) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&directional) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Sampler(&clamp) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&fog_view) },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(reflected) },
                wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&brdf_lut) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&cubes_view) },
                wgpu::BindGroupEntry { binding: 12, resource: env_maps.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 13, resource: wgpu::BindingResource::TextureView(&water_waves) },
                wgpu::BindGroupEntry { binding: 14, resource: wgpu::BindingResource::TextureView(&foliage_noise) },
                wgpu::BindGroupEntry { binding: 15, resource: wgpu::BindingResource::Sampler(&trilinear_wrap) },
                wgpu::BindGroupEntry { binding: 16, resource: dynamic.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 17, resource: curve.as_entire_binding() },
            ],
        })
    };
    let (main, mirror) = (group(&frame, &reflection), group(&mirror_frame, &no_reflection));
    let (sun_dir, sun_color, sun_roughness) = match l.sun {
        Some(s) => {
            let t = s.towards.normalize_or_zero();
            ([t.x, t.y, t.z, s.shadow_channel.map_or(-1.0, |c| c as f32)], s.color.extend(0.0).to_array(), s.min_roughness)
        }
        None => ([0.0, 0.0, 1.0, -1.0], [0.0; 4], 0.0),
    };
    let uniform = FrameUniform {
        view_proj: Mat4::IDENTITY.to_cols_array_2d(),
        eye: [0.0; 4],
        sun_dir,
        sun_color,
        ambient: l.ambient,
        counts: [l.lightmap_scale[0], l.lightmap_scale[1], count as f32, 1.0],
        fog: l.fog.as_ref().map_or([[0.0; 4]; 4], |f| fog_constants(f, fog_mips)),
        mirror: [0.0; 4],
        screen: [0.0; 4],
        // scenesystem's light binner: the sun's least roughness, at least 0.04.
        lighting: [lightmap_size as f32, MIN_SPEC_LIGHTMAP_SIZE, f32::from(u8::from(has_directional)), sun_roughness.max(0.04)],
        env: [NORMALIZATION_SLOPE, NORMALIZATION_MAX - NORMALIZATION_SLOPE, ENV_MAP_LOD, env_count as f32],
        gradient_fog: l.gradient_fog.as_ref().map_or([[0.0; 4]; 4], gradient_fog_constants),
        weather: WEATHER,
        view: VIEW,
        wind: WIND,
        to_world: Mat4::IDENTITY.to_cols_array_2d(),
        forward: [0.0; 4],
        up: [0.0; 4],
        cables: [0.0; 4],
    };
    let particle_fog = crate::particle_scene::ViewFog { gradient: l.gradient_fog.as_ref().map(gradient_fog_constants), cube: l.fog.as_ref().map(|f| fog_constants(f, fog_mips)) };
    let probe_table = crate::particle_scene::Probes::new(l.probes.as_ref().map_or(&[][..], |p| &p.volumes), atlas_size, probes.clone(), probe_shadows.clone());
    FrameGroups { main: (main, frame), mirror: (mirror, mirror_frame), reflection: (reflection, reflection_depth), lut, uniform, fog_sky: fog_view.clone(), particle_fog, probes: probe_table, dynamic, curve, irradiance }
}

/// The frame's post-processing constants as materialsystem2 builds them from `post`
/// (`sub_18005AD60`'s `PostProcessingConstantBuffer_t`: 2 to the exposure bias, the curve, 2 to
/// the white point and 1 / the curve there; `sub_18005B420`'s vignette) and client.dll's
/// pipeline sets them for its passes (`sub_1811E4110`: the bloom's strengths normalized by their
/// sum, else all added; the threshold, the greatest strength; `sub_1811F88A0`: each level's
/// weight times tint).
pub fn frame_post(post: &Post) -> shadows::FramePost {
    let Curve { shoulder: a, linear: b, angle: c, toe: d, toe_num: e, toe_denom: f, white } = post.curve;
    let curve = |x: f32| (x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f) - e / f;
    let white = 2f32.powf(white);
    let bl = &post.bloom;
    let sum = bl.add + bl.screen + bl.blur;
    let bloom = if sum.abs() >= 1e-5 { [bl.add / sum, bl.screen / sum, bl.blur / sum, bl.blur] } else { [1.0, 0.0, 0.0, 0.0] };
    let width = bl.width.max(1e-4);
    let tints = std::array::from_fn(|i| {
        let (t, w) = (bl.tints[i], bl.weights[i]);
        [t[0] * w, t[1] * w, t[2] * w, 0.0]
    });
    let contrast = post.contrast.map_or([[0.0; 4]; 2], |l| [[l.strength, l.edge, l.start, l.end], [l.blur, 1.0, 0.0, 0.0]]);
    let correction = post.lut.as_ref().filter(|l| l.valid()).map_or([1.0, 0.0, 0.0, 0.0], |l| [l.weight, 1.0, 0.0, 0.0]);
    shadows::FramePost {
        tonemap: [[post.exposure, a, b, c], [d, e, f, white], [1.0 / curve(white), 0.0, 0.0, 0.0]],
        bloom,
        threshold: [-bl.threshold / width, 1.0 / width, bl.skybox, bl.add.max(bl.screen).max(bl.blur)],
        tints,
        contrast,
        vignette: post.vignette.map_or([[0.0; 4]; 3], vignette_constants),
        correction,
    }
}

/// `VignetteConstantBuffer_t` as `sub_18005B420` fills it from a vignette (one volume's, at its
/// full weight), and `D_VIGNETTE` after it: none without strength, else 1 (by its roundness),
/// or 2 (round) past a roundness of 0.995.
pub(super) fn vignette_constants(v: Vignette) -> [[f32; 4]; 3] {
    if v.strength == 0.0 {
        return [[0.0; 4]; 3];
    }
    let darken = if -v.strength >= 0.0 { (-v.strength).min(1.0) } else { 0.0 };
    let lighten = if v.strength >= 0.0 { v.strength.min(1.0) } else { 0.0 };
    let roundness = if v.roundness >= 0.0 { v.roundness.min(1.0) } else { 0.0 };
    let r = roundness * 0.75 + 0.25;
    let mode = if roundness > 0.995 { 2.0 } else { 1.0 };
    [
        [v.center[0], -v.center[1], 1.0 - darken, lighten * 3.0 * lighten],
        [v.tint[0], v.tint[1], v.tint[2], (v.feather + v.feather).max(0.001)],
        [v.radius.max(0.01), 2.0 / r, -r * 0.5, mode],
    ]
}

/// CS2's gradient fog constants (`map.wgsl`'s `Frame::gradient_fog`) as client.dll fills its
/// per-view constants (`sub_181214280`): [−start / span, the height's offset, 1 / span, its scale]
/// (no height fog: 1 and 1e-7), [the falloff exponent, the vertical one (0 without height fog),
/// 0, 0], [the colour, the most opacity], [start², where it ends in height times the direction
/// it thins in (none without a vertical exponent), that direction, 0].
pub(super) fn gradient_fog_constants(f: &GradientFog) -> [[f32; 4]; 4] {
    let [start_height, end_height] = f.height.unwrap_or([0.0, 0.0]);
    let vertical = if f.height.is_some() { f.vertical } else { 0.0 };
    let span = f.end - f.start;
    let (offset, scale, vertical, sign) = if start_height == end_height {
        (1.0, 1e-7, 0.0, 1.0)
    } else {
        let hspan = start_height - end_height;
        (-end_height / hspan, 1.0 / hspan, vertical, if end_height <= start_height { -1.0 } else { 1.0 })
    };
    [
        [-f.start / span, offset, 1.0 / span, scale],
        [f.falloff, vertical, 0.0, 0.0],
        f.color.extend(f.max_opacity).to_array(),
        [f.start * f.start, if vertical == 0.0 { f32::INFINITY } else { sign * end_height }, sign, 0.0],
    ]
}

/// CS2's cubemap fog constants (`map.wgsl`'s `Frame::fog`), the sky blurred over `mips` mips.
pub(super) fn fog_constants(f: &Fog, mips: u32) -> [[f32; 4]; 4] {
    let span = (f.end - f.start).max(1.0);
    let (height_row, limit) = match f.height {
        Some([h0, h1, exponent]) => {
            let hspan = (h1 - h0).max(1.0);
            ([h1 / hspan, -1.0 / hspan, exponent], [h1, 1.0])
        }
        None => ([1.0, 0.0, 1.0], [1.0, 0.0]),
    };
    [
        [-f.start / span, 1.0 / span, f.lod_bias, f.falloff],
        [height_row[0], height_row[1], height_row[2], mips.saturating_sub(1) as f32],
        [f.start * f.start, limit[0], limit[1], f.max_opacity],
        [f.brightness, 1.0, 0.0, 0.0],
    ]
}

/// [`fog_constants`], its sky `share` as bright.
pub(super) fn fog_under(mut rows: [[f32; 4]; 4], share: f32) -> [[f32; 4]; 4] {
    rows[3][0] *= share;
    rows
}

/// [`gradient_fog_constants`], its colour `share` as bright.
pub(super) fn gradient_fog_under(mut rows: [[f32; 4]; 4], share: f32) -> [[f32; 4]; 4] {
    rows[2][..3].iter_mut().for_each(|c| *c *= share);
    rows
}

/// A probe volume's row (`map.wgsl`'s `Volume`), its atlas `atlas` texels (six slices deep).
pub(super) fn volume_row(v: &ProbeVolume, atlas: (u32, u32, u32)) -> VolumeRow {
    let (aw, ah, ad) = (atlas.0 as f32, atlas.1 as f32, (atlas.2 / 6).max(1) as f32);
    let to_local = Mat4::from_mat3(v.rotation.transpose()) * Mat4::from_translation(-v.origin);
    let to_box = Mat4::from_scale(1.0 / (v.maxs - v.mins).max(Vec3::splat(1e-3))) * Mat4::from_translation(-v.mins) * to_local;
    let rows = |m: Mat4| {
        let t = m.transpose().to_cols_array_2d();
        [t[0], t[1], t[2]]
    };
    let inv = |x: f32| if x > 0.0 { 1.0 / x } else { 1e6 };
    let size = v.size.max(Vec3::ONE);
    VolumeRow {
        to_local: rows(to_local),
        mins: v.mins.extend(0.0).to_array(),
        maxs: v.maxs.extend(0.0).to_array(),
        fade: [inv(v.fade.x), inv(v.fade.y), inv(v.fade.z), 0.0],
        to_box: rows(to_box),
        scale: [size.x / aw, size.y / ah, size.z / ad, 0.0],
        offset: [v.atlas.x / aw, v.atlas.y / ah, v.atlas.z / ad, 0.0],
        inset: [0.5 / size.x, 0.5 / size.y, 0.5 / size.z, 0.0],
    }
}

/// An environment map's row (`map.wgsl`'s `EnvMap`), as the light binner fills it from its
/// scene object (`sub_1801B0FB0`: a sphere's box left zero).
pub(super) fn env_map_row(e: &EnvMap) -> EnvMapRow {
    let t = e.transform.inverse().transpose().to_cols_array_2d();
    let inv = |x: f32| if x == 0.0 { f32::MAX } else { 1.0 / x };
    let (mins, maxs, fade, sphere) = match e.shape {
        EnvShape::Box { mins, maxs, fade } => (mins - Vec3::splat(ENV_MAP_MARGIN), maxs + Vec3::splat(ENV_MAP_MARGIN), [inv(fade.x), inv(fade.y), inv(fade.z), 0.0], 0.0),
        EnvShape::Sphere { radius, fade } => {
            let (r, f) = (radius + ENV_MAP_MARGIN, fade.max(1e-5));
            (Vec3::ZERO, Vec3::ZERO, [1.0 / f, -(r - f) / f, r, f], 1.0)
        }
    };
    // The client's test (`sub_180231190`): its axes exactly the world's.
    let rotated = if Mat3::from_mat4(e.transform) == Mat3::IDENTITY { 0.0 } else { 2.0 };
    let origin = e.transform.w_axis.truncate();
    EnvMapRow {
        to_local: [t[0], t[1], t[2]],
        mins: mins.extend(e.slice as f32).to_array(),
        maxs: maxs.extend(0.0).to_array(),
        fade,
        origin: origin.extend(sphere + rotated).to_array(),
        tint: e.tint.extend(0.0).to_array(),
        normalization: e.normalization.to_array(),
    }
}

/// `l` as the shaders read it, its light scaled by `fade`, its shadow in atlas `rect` at
/// `strength`.
pub(super) fn light_row(l: &Light, fade: f32, rect: [f32; 4], strength: f32) -> LightRow {
    let rows = |m: Mat4| m.transpose().to_cols_array_2d();
    let bounds = l.bounds.map_or([[0.0; 4]; 3], |b| {
        let r = rows(b);
        [r[0], r[1], r[2]]
    });
    // CS2 clamps the channel to 4, whose mask is the first's.
    let shadow_mask = match l.shadow_channel {
        Some(c) => [0, 1, 2, 3].map(|i| if i == c.min(4) % 4 { 1.0 } else { 0.0 }),
        None => [0.0; 4],
    };
    LightRow {
        to_light: rows(l.to_light),
        bounds,
        position: l.position.extend(l.start2).to_array(),
        fades: [l.distance_fade[0], l.distance_fade[1], l.skirts[0], l.skirts[1]],
        color: (l.color * fade).extend(0.0).to_array(),
        axis: l.axis.extend(0.0).to_array(),
        angle: [l.angle_fade[0], l.angle_fade[1], 0.0, 0.0],
        window: [l.window[0], l.window[1], l.window[2], l.min_roughness],
        shadow_mask,
        shadow_rect: rect,
        shadow: [strength, 0.0, 0.0, 0.0],
        line: (l.line_axis * l.line).extend(0.0).to_array(),
    }
}
