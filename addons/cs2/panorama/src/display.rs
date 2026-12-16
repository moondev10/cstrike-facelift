//! What an element draws, as Panorama's renderer draws it (`CSource2Surface`): quads drawn by
//! the GPU — a box's background (a colour or a gradient), border and shadow as one shape with
//! rounded corners (Panorama's `panorama_fancyquad`), an image, a glyph, a cached shadow — and
//! composition layers: a panel whose `opacity`, `wash-color`, `brightness`, `saturation`,
//! `blur` or `opacity-mask` applies to it and its children together is drawn into a texture of
//! its own, which is then drawn with those effects. Text, vector images and shadows of text and
//! images are rasterized on the CPU into textures the document keeps ([`TextureOp`]), as
//! Panorama's text and SVGs are (Pango and cairo).

pub use cs2_particles::cards::Particles;
pub use cs2_particles::textures::{TexFormat, TexId};
pub use cs2_render::crosshair::{self, Params as CrosshairParams};

/// A change to a document's textures, to apply in order before drawing the canvases that come
/// with it.
#[derive(Debug, Clone, PartialEq)]
pub enum TextureOp {
    /// A texture made, its texels clear.
    Create { id: TexId, width: u32, height: u32, format: TexFormat },
    /// Texels written: `width` × `height` from `(x, y)`, rows in order.
    Write { id: TexId, x: u32, y: u32, width: u32, height: u32, data: Vec<u8> },
    /// A texture no canvas draws any more.
    Free(TexId),
}

/// How a [`Quad`] colours what it covers.
pub mod kind {
    /// Its colour.
    pub const FILL: u32 = 0;
    /// A linear gradient: its texture is the gradient's row, from `gradient.xy` to `gradient.zw`.
    pub const LINEAR: u32 = 1;
    /// A radial gradient: around `gradient.xy`, out to `gradient.z`.
    pub const RADIAL: u32 = 2;
    /// Its texture (premultiplied) over the area, times its colour.
    pub const IMAGE: u32 = 3;
    /// Its texture repeated: the texture coordinates run past 0..1.
    pub const TILED: u32 = 4;
    /// Its colour through its texture's coverage (a glyph).
    pub const GLYPH: u32 = 5;
    /// Its colour through its texture's coverage times its strength, at most whole (a blurred
    /// shadow).
    pub const SHADOW: u32 = 6;
    /// Its colour through a blurred rounded rectangle (its shape, `sigma`) times its strength,
    /// at most whole (`box-shadow`).
    pub const BOX_SHADOW: u32 = 7;
}

/// A quad the GPU draws: `area` (in its panel's units) mapped to canvas pixels by `transform`,
/// coloured by `kind`, cut to `shape` (a rectangle with corners of radii `rx`, `ry`; with a
/// `border`, only that wide a band inside its edge) and to `clip`, then its effects applied: `tint`
/// multiplies its colour (`wash-color` and `brightness`) and its opacity, `saturation` mixes it
/// with its grey.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Quad {
    /// The linear part (`x' = a x + c y + tx`, `y' = b x + d y + ty`): `a b c d`.
    pub transform: [f32; 4],
    /// `tx ty`.
    pub translate: [f32; 2],
    pub kind: u32,
    /// A box shadow's shape ([`crate::style::ShadowShape`]).
    pub shadow: u32,
    /// What is drawn: `x0 y0 x1 y1`.
    pub area: [f32; 4],
    /// The rounded rectangle cut to: `x0 y0 x1 y1`.
    pub shape: [f32; 4],
    /// `border` (of a box shadow, how far its cast shape is spread from the box: inwards when
    /// negative), `sigma` (a box shadow's blur), `strength` (a shadow's), `saturation`.
    pub params: [f32; 4],
    /// Premultiplied.
    pub color: [f32; 4],
    pub tint: [f32; 4],
    /// A gradient's geometry, in the area's units; of a box shadow, the box (`x0 y0 x1 y1`).
    pub gradient: [f32; 4],
    /// The texture coordinates at the area's corners: `u0 v0 u1 v1`.
    pub uv: [f32; 4],
    /// The canvas pixels it may draw into: `x0 y0 x1 y1`.
    pub clip: [f32; 4],
    /// The shape's corners' horizontal and vertical radii: top left, top right, bottom right,
    /// bottom left.
    pub rx: [f32; 4],
    pub ry: [f32; 4],
}

impl Quad {
    /// A quad of `kind` over `area` (also its shape), drawn by `transform` (`a b c d tx ty`)
    /// within `clip`, in `color`; no effects.
    pub fn new(kind: u32, transform: [f32; 6], area: [f32; 4], color: [f32; 4], clip: [f32; 4]) -> Quad {
        Quad {
            transform: [transform[0], transform[1], transform[2], transform[3]],
            translate: [transform[4], transform[5]],
            kind,
            shadow: 0,
            area,
            shape: area,
            params: [0.0, 0.0, 1.0, 1.0],
            color,
            tint: [1.0; 4],
            gradient: [0.0; 4],
            uv: [0.0, 0.0, 1.0, 1.0],
            clip,
            rx: [0.0; 4],
            ry: [0.0; 4],
        }
    }

    /// Rounds its shape's corners by `radii` (`[horizontal, vertical]` each).
    pub fn round(&mut self, radii: [[f32; 2]; 4]) {
        (self.rx, self.ry) = (radii.map(|r| r[0]), radii.map(|r| r[1]));
    }

    /// Whether it carries effects already (a tint or a saturation).
    pub fn has_effects(&self) -> bool {
        self.tint != [1.0; 4] || self.params[3] != 1.0
    }
}

/// How a composition layer is drawn into what holds it: `tint` (`wash-color` × `brightness`,
/// and the opacity), `saturation`, blurred by `blur` (a gaussian's deviation, pixels) first,
/// through `mask` (the alpha of a texture over the canvas pixels its affine map `a b c d tx ty`
/// takes into 0..1), within `clip`, within the sector `radial` keeps (`cx cy start sweep`: canvas
/// pixels and degrees, 0 up, clockwise).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Composite {
    pub tint: [f32; 4],
    pub saturation: f32,
    pub blur: f32,
    pub mask: Option<(TexId, [f32; 6])>,
    pub clip: [f32; 4],
    pub radial: Option<[f32; 4]>,
    pub blend: LayerBlend,
}

/// How a composition layer goes onto what holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerBlend {
    /// Over it, by its alpha.
    Over,
    /// Cutting away what is under it by its alpha.
    Cut,
    /// Its light added, what is under it kept (an additive panel's: what it blends within
    /// itself, black parts masking its own light, darkens nothing outside it).
    Add,
}

/// A canvas's drawing, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    Quad(Quad, Option<TexId>),
    /// A composition layer over canvas pixels `x0 y0 x1 y1`: what follows, up to its
    /// [`Cmd::Pop`], is drawn into it.
    Push([i32; 4]),
    /// The layer ends, drawn so.
    Pop(Composite),
    Particles(std::sync::Arc<Particles>),
    Crosshair(std::sync::Arc<Crosshair>),
}

/// CS2's crosshair drawn by its own program ([`cs2_render::crosshair`]) as its preview panel
/// draws it (`CCSGO_CrosshairPreview`): its shapes about the crosshair's point at `origin`
/// (canvas pixels), within `clip` (canvas pixels `x0 y0 x1 y1`).
#[derive(Debug, Clone, PartialEq)]
pub struct Crosshair {
    pub params: std::sync::Arc<CrosshairParams>,
    pub origin: [i32; 2],
    pub clip: [i32; 4],
}

/// An element as drawn: a canvas of `width` × `height` pixels placed at `(x, y)` on the screen,
/// with what blends normally, what adds onto the world (`-s2-mix-blend-mode: additive`) and the
/// shape of where the world shows blurred under it (`world-blur`; only its alpha counts). Each
/// list draws into a canvas of its own, premultiplied, blending normally within it.
#[derive(Debug, Clone, PartialEq)]
pub struct Canvas {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// The box (`x y w h`, screen pixels) of what it draws but its particle scenes, which draw
    /// only while an effect plays; none when they are all it has.
    pub solid: Option<[i32; 4]>,
    pub normal: Vec<Cmd>,
    pub additive: Vec<Cmd>,
    pub blur: Vec<Cmd>,
}
