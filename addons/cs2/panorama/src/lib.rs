//! Panorama, Counter-Strike 2's UI framework, from the installed game's files: its layouts
//! (`.vxml_c`), style sheets (`.vcss_c`), images (`.vsvg_c`, `.vtex_c`) and fonts
//! (`stratum2.uifont`), laid out on the CPU and drawn as Panorama's renderer draws them: quads
//! and composition layers on the GPU ([`display`], [`gpu`]), text and vector images rasterized
//! into textures. The game's panel code and scripts are replaced by code driving the panels (the
//! HUD's controllers, the loadout menu).

/// The WGSL of `path` in `cs2/shaders/`.
macro_rules! shader {
    ($path:literal) => {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../shaders/", $path))
    };
}

pub mod anim;
pub mod css;
pub mod display;
pub mod flow;
pub mod gpu;
pub mod images;
pub mod layout;
pub mod paint;
pub mod raster;
mod store;
pub mod style;
pub mod svg;
pub mod text;
pub mod tree;
pub mod ui;

use std::sync::Arc;

use std::collections::{HashMap, HashSet};

use cs2_assets::items::Localization;
use cs2_assets::{Vpk, read_resource};
pub use cs2_assets::{Error, Result};
use tiny_skia::Transform;

use crate::css::StyleSheet;
use crate::display::{Canvas, TextureOp};
use crate::images::Images;
use crate::layout::Node;
use crate::paint::Painter;
use crate::store::Store;
use crate::text::Fonts;
use crate::tree::{Rect, Tree};

/// The name of a document's own rules among its style sheets ([`Panorama::build`]'s `css`), for
/// scoping panels to them ([`tree::STYLES_ATTR`]).
pub const OWN_STYLES: &str = "code";

/// Panorama lays panels out for a screen this many units high.
pub const REFERENCE_HEIGHT: f32 = 1080.0;

/// The least a document is laid out wide, in units: 4:3's width, the narrowest shape CS2's
/// windows are made for ([`SHAPES`]).
pub const LEAST_WIDTH: f32 = REFERENCE_HEIGHT * 4.0 / 3.0;

/// The screen shapes CS2's style sheets have rules of their own for (`.AspectRatio4x3 …`): the
/// class of each and its width over its height. client.dll keeps the nearest one's on the root
/// of every window (`CCSGO_MainMenu`, `CCSGO_Hud`, `CCSGO_LoadingScreen`, `CCSGO_GlobalPopups`,
/// `0x1801951E0`, by the list at `0x181D2F110`, where 17:9 counts as 16:9).
const SHAPES: [(&str, f32); 5] = [
    ("AspectRatio16x9", 16.0 / 9.0),
    ("AspectRatio16x9", 17.0 / 9.0),
    ("AspectRatio16x10", 16.0 / 10.0),
    ("AspectRatio4x3", 4.0 / 3.0),
    ("AspectRatio21x9", 21.0 / 9.0),
];

/// The class of the shape nearest to a `w` × `h` screen's ([`SHAPES`]).
fn shape((w, h): (u32, u32)) -> &'static str {
    let ratio = w as f32 / h.max(1) as f32;
    SHAPES.iter().min_by(|a, b| (a.1 - ratio).abs().total_cmp(&(b.1 - ratio).abs())).map_or(SHAPES[0].0, |s| s.0)
}

/// How a document is laid out on a screen of `size` pixels: its width and height in units and
/// the pixels a unit; `None` for an empty screen. The screen is [`REFERENCE_HEIGHT`] units
/// high, or, narrower than 4:3 (5:4), [`LEAST_WIDTH`] wide and taller. (CS2 squeezes its windows
/// across there, by `ui-scale` on their roots; here they keep their proportions.)
pub fn layout_size((w, h): (u32, u32)) -> Option<(f32, f32, f32)> {
    if w == 0 || h == 0 {
        return None;
    }
    let (w, h) = (w as f32, h as f32);
    let scale = (h / REFERENCE_HEIGHT).min(w / LEAST_WIDTH);
    Some((w / scale, h / scale, scale))
}

/// The pixels a unit on a screen of `size` pixels ([`layout_size`]).
pub fn unit_scale(size: (u32, u32)) -> f32 {
    layout_size(size).map_or(1.0, |(_, _, scale)| scale)
}

/// What documents draw from: the game's archives, fonts and localized text.
pub struct Panorama {
    vpk: Arc<Vpk>,
    fonts: Fonts,
    images: Images,
    tokens: Arc<Localization>,
    plural: tree::Plural,
}

/// A document: a layout's panels with the elements' layouts loaded into theirs; each element
/// is drawn into a canvas of its own.
pub struct Document {
    pub tree: Tree,
    /// The elements' panels, in the order they were asked for; `None` for one the layout has no
    /// panel for.
    pub elements: Vec<Option<usize>>,
    /// Set by whatever changes the tree; drawing clears it.
    pub dirty: bool,
    /// Per element: changed since it was last drawn (set with [`Screen::dirty`]).
    pub repaint: Vec<bool>,
    /// Per element: an animation or transition was still running in it at the last drawing.
    moving: Vec<bool>,
    /// The panels code made clickable, with what a click on each does; their places on the
    /// screen come with the frames.
    pub buttons: Vec<(usize, u32)>,
    /// The text entry code laid out last (the chat's), for clicks; its places on the screen come
    /// with the frames.
    pub text_entry: Option<EntryStops>,
    /// The labels code wants the text's places of (the chat's history, to select from); theirs
    /// on the screen come with the frames.
    pub text_labels: Vec<LabelStops>,
    size: (u32, u32),
    /// Panels code changed since the last drawing ([`Document::touch`]).
    touched: Vec<usize>,
    /// The panels moving (transitions, animations) at the last drawing.
    was_moving: Vec<usize>,
    /// Per element: it showed something at its last drawing.
    shown: Vec<bool>,
    /// The textures the canvases draw from.
    store: Store,
    /// Not drawn yet.
    fresh: bool,
    /// The `ParticleScenePanel`s' scenes, by panel: their control points from the start, their
    /// systems run while they show.
    scenes: HashMap<usize, cs2_particles::system::Scene>,
}

impl Document {
    /// A document of `tree` whose `elements` (panels, each drawn into a frame of its own) are
    /// given.
    pub fn new(tree: Tree, elements: Vec<Option<usize>>) -> Document {
        let n = elements.len();
        Document { tree, elements, dirty: true, repaint: vec![true; n], moving: vec![false; n], buttons: Vec::new(), text_entry: None, text_labels: Vec::new(), size: (0, 0), touched: Vec::new(), was_moving: Vec::new(), shown: vec![false; n], store: Store::new(n), fresh: true, scenes: HashMap::new() }
    }

    /// The document is for a screen of `size` pixels: its root takes the class of the screen's
    /// shape ([`SHAPES`]). Whether that is another size.
    fn resize(&mut self, size: (u32, u32)) -> bool {
        if self.size == size {
            return false;
        }
        self.size = size;
        let shape = shape(size);
        for (class, _) in SHAPES {
            self.tree.set_class(0, class, class == shape);
        }
        true
    }

    /// Panel `i` changed (its text, its image, its state): it is drawn again where it is.
    pub fn touch(&mut self, i: usize) {
        self.touched.push(i);
        self.dirty = true;
    }

    /// Element `k` changed: it is drawn again.
    pub fn changed(&mut self, k: usize) {
        self.dirty = true;
        if let Some(r) = self.repaint.get_mut(k) {
            *r = true;
        }
    }

    /// `SetControlPoint` on `ParticleScenePanel` `panel`: its control point `cp` at `pos` (a new
    /// place counts as a change).
    pub fn set_control_point(&mut self, panel: usize, cp: usize, pos: [f32; 3]) {
        self.scenes.entry(panel).or_default().set_control_point(cp, pos);
    }

    /// Something is still to draw: a change, an element moving, a scene code started or stopped.
    pub fn busy(&self) -> bool {
        self.dirty || self.moving.iter().any(|&m| m) || !self.tree.sounds.is_empty() || !self.tree.particle_calls.is_empty()
    }
}

/// What a drawing gives: the elements drawn again (by index, `None` for one that shows
/// nothing) and the changes to their textures to apply first, and where the clickable panels
/// shown are.
pub struct Drawn {
    /// The first drawing of a document: what was drawn of another before goes.
    pub reset: bool,
    pub canvases: Vec<(usize, Option<Canvas>)>,
    pub textures: Vec<TextureOp>,
    pub buttons: Vec<Button>,
    pub text_entry: Option<TextHits>,
    pub text_labels: Vec<LabelHits>,
    /// The sound events its panels played since the last drawing ([`Tree::sounds`]), in order.
    pub sounds: Vec<String>,
    /// The elements in the order they paint: their panels' order in the document, a later one
    /// over an earlier one.
    pub order: Vec<usize>,
}

impl Drawn {
    /// `later`'s drawing over this one: each element's newest canvas, every texture change in
    /// order, the newest clickable places and text entry (only `later`'s when it starts a
    /// document).
    pub fn merge(&mut self, mut later: Drawn) {
        if later.reset {
            later.sounds.splice(0..0, std::mem::take(&mut self.sounds));
            *self = later;
            return;
        }
        self.sounds.extend(later.sounds);
        self.order = later.order;
        for (k, canvas) in later.canvases {
            self.canvases.retain(|(j, _)| *j != k);
            self.canvases.push((k, canvas));
        }
        self.textures.extend(later.textures);
        self.buttons = later.buttons;
        self.text_entry = later.text_entry;
        self.text_labels = later.text_labels;
    }
}

/// A clickable panel's screen rectangle (pixels) and what a click on it does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Button {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub action: u32,
}

impl Button {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }
}

/// A text entry's caret places as code laid them out: the entry's box, the run its text is
/// drawn in, and each place's byte index in the text and x within the run.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryStops {
    pub entry: usize,
    pub run: usize,
    pub stops: Vec<(usize, f32)>,
}

/// A text entry's box on the screen (pixels) and its caret places: each one's byte index in
/// the text and x on the screen.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextHits {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub stops: Vec<(usize, i32)>,
}

impl TextHits {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }

    /// The caret place nearest `x`.
    pub fn nearest(&self, x: i32) -> Option<usize> {
        self.stops.iter().min_by_key(|&&(_, sx)| (sx - x).abs()).map(|&(i, _)| i)
    }
}

/// A label code wants the text's places of: the panel (a label of coloured runs), code's tag
/// for it, and the panel whose box cuts it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LabelStops {
    pub label: usize,
    pub tag: u64,
    pub clip: usize,
}

/// A label's text as drawn (its runs joined) and its lines on the screen, as it wraps them,
/// within the box cutting it: each line's box (the label's width) and its places (byte index
/// in `text`, x on the screen), the line's end the next one's start.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LabelHits {
    pub tag: u64,
    pub text: String,
    pub rows: Vec<TextHits>,
}

/// Whether panel `i` lies under panel `above` (or is it).
fn is_under(tree: &Tree, i: usize, above: usize) -> bool {
    let mut at = Some(i);
    while let Some(p) = at {
        if p == above {
            return true;
        }
        at = tree.panels[p].parent;
    }
    false
}

/// The element (by index) each panel draws in: the nearest element root above it.
fn element_of(tree: &Tree, elements: &[Option<usize>]) -> Vec<Option<usize>> {
    let mut out = vec![None; tree.panels.len()];
    let mut stack = vec![(0usize, None)];
    while let Some((i, mut k)) = stack.pop() {
        if let Some(e) = elements.iter().position(|&e| e == Some(i)) {
            k = Some(e);
        }
        out[i] = k;
        stack.extend(tree.panels[i].children.iter().map(|&c| (c, k)));
    }
    out
}

impl Panorama {
    /// The installed game's Panorama resources, with text in `language` (`russian`).
    pub fn load(language: &str) -> Result<Panorama> {
        let vpk = cs2_assets::package()?;
        let fonts = Fonts::load_installed()?;
        let tokens = cs2_assets::store::localization(language)?;
        Ok(Panorama { vpk, fonts, images: Images::default(), tokens, plural: tree::Plural::of(language) })
    }

    /// The game's archives.
    pub fn vpk(&self) -> &Arc<Vpk> {
        &self.vpk
    }

    /// Raster images decode no larger than `limit` on a side (icons shown small).
    pub fn set_image_limit(&mut self, limit: u32) {
        self.images.set_limit(limit);
    }

    /// Layout `path` (`panorama/layout/itemtile.vxml`) from the game's archives: its style
    /// sheets, root panel and snippets, for code to build with.
    pub fn layout(&self, path: &str) -> Result<layout::Layout> {
        layout::load(&self.vpk, path)
    }

    /// A document code built: `root` styled by the style sheets `styles` (resources, in order,
    /// each one's `@define`s carried to those after it) and then by `css`, code's own rules;
    /// its elements the panels with the ids `elements`.
    pub fn build(&self, root: &Node, styles: &[&str], css: &str, elements: &[&str]) -> Document {
        let mut defines = HashMap::new();
        let mut sheets: Vec<StyleSheet> = styles.iter().filter_map(|s| self.sheet(s, &mut defines).map(|sheet| StyleSheet { name: (*s).to_owned(), ..sheet }).map_err(|e| log::warn!("Panorama style {s}: {e}")).ok()).collect();
        sheets.push(StyleSheet { name: OWN_STYLES.to_owned(), ..css::parse(css, &mut defines) });
        let mut tree = Tree::new(root, &sheets, HashMap::new());
        tree.plural = self.plural;
        let elements = elements.iter().map(|id| tree.find(0, id)).collect();
        Document::new(tree, elements)
    }

    /// A token's text (`buymenu_money`), when the game has it.
    pub fn text(&self, token: &str) -> Option<String> {
        localized(&self.tokens, token)
    }

    /// Where, past its start, a caret after `text` stands in label `i`'s font as last styled
    /// (the text's width and the spacing after it).
    pub fn caret_x(&self, tree: &Tree, i: usize, text: &str) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let s = &tree.panels[i].style;
        let face = self.fonts.face(&s.font_family, s.font_weight, s.italic, s.condensed);
        self.fonts.width(face, text, s.font_size, s.letter_spacing) + s.letter_spacing
    }

    /// Puts an image code made (a radar's map) under `name`, for panels to show.
    pub fn set_image(&mut self, name: &str, image: images::Image) {
        self.images.insert(name, image);
    }

    /// The document of `layout` (`panorama/layout/hud/hud.vxml`) with `elements` (panel type,
    /// layout: `("CSGOMoneyPanel", "panorama/layout/hud/hudmoney.vxml")`) loaded into its
    /// panels of those types (a type the layout lacks gets a panel at its root's end, for a
    /// panel of code's own made of another layout), and the snippets of `snippet_layouts` for
    /// code to load (a panel
    /// code makes loading another file's snippet: `avatar.vxml`'s `AvatarParty`). Each layout's
    /// style sheets style its own panels only, as Panorama scopes them (a money panel in the buy
    /// menu takes none of the buy menu's rules); `css`, code's own rules, styles any.
    pub fn document(&self, layout: &str, elements: &[(&str, &str)], snippet_layouts: &[&str], css: &str) -> Result<Document> {
        let hud = layout::load(&self.vpk, layout)?;
        let mut styles = hud.styles.clone();
        let mut snippets: HashMap<String, Node> = scoped_snippets(hud.snippets, &hud.styles);
        let mut root = hud.root;
        scope(&mut root, &hud.styles);
        for (kind, _) in elements {
            if !has_kind(&root, kind) {
                root.children.push(Node { kind: (*kind).to_owned(), attrs: Vec::new(), children: Vec::new() });
            }
        }
        self.graft(&mut root, elements, &mut styles, &mut snippets);
        for path in snippet_layouts {
            match layout::load(&self.vpk, path) {
                Ok(extra) => {
                    // The document's own snippets keep their names.
                    for (name, snippet) in scoped_snippets(extra.snippets, &extra.styles) {
                        snippets.entry(name).or_insert(snippet);
                    }
                    styles.extend(extra.styles);
                }
                Err(e) => log::warn!("Panorama {path}: {e}"),
            }
        }
        // `@define`s carry from one sheet to the ones after it.
        let mut defines = HashMap::new();
        let mut seen = HashSet::new();
        let mut sheets: Vec<StyleSheet> = styles
            .iter()
            .map(|s| resource_path(s))
            .filter(|s| seen.insert(s.clone()))
            .filter_map(|s| self.sheet(&s, &mut defines).map(|sheet| StyleSheet { name: s.clone(), ..sheet }).map_err(|e| log::warn!("Panorama style {s}: {e}")).ok())
            .collect();
        sheets.push(StyleSheet { name: OWN_STYLES.to_owned(), ..css::parse(css, &mut defines) });
        let mut tree = Tree::new(&root, &sheets, snippets);
        tree.plural = self.plural;
        let elements: Vec<Option<usize>> = elements.iter().map(|(kind, _)| tree.panels.iter().position(|p| p.kind == *kind)).collect();
        Ok(Document::new(tree, elements))
    }

    /// Loads the layout of each panel of `node`'s subtree that is one of `elements` into it
    /// ([`Node::load`]), scoped to its own style sheets; those are added to `styles`, its
    /// snippets to `snippets`.
    fn graft(&self, node: &mut Node, elements: &[(&str, &str)], styles: &mut Vec<String>, snippets: &mut HashMap<String, Node>) {
        if let Some((_, path)) = elements.iter().find(|(kind, _)| *kind == node.kind) {
            match layout::load(&self.vpk, path) {
                Ok(element) => {
                    snippets.extend(scoped_snippets(element.snippets, &element.styles));
                    let mut root = element.root;
                    scope(&mut root, &element.styles);
                    styles.extend(element.styles);
                    node.load(root);
                }
                Err(e) => log::warn!("Panorama {path}: {e}"),
            }
        }
        for child in &mut node.children {
            self.graft(child, elements, styles, snippets);
        }
    }

    fn sheet(&self, path: &str, defines: &mut HashMap<String, String>) -> Result<StyleSheet> {
        self.sheet_within(path, defines, 0)
    }

    /// `path`'s rules after those of the sheets it imports (`@import url("…")`, a few deep).
    fn sheet_within(&self, path: &str, defines: &mut HashMap<String, String>, depth: usize) -> Result<StyleSheet> {
        let res = read_resource(&self.vpk, path)?;
        let block = res.find(b"DATA").ok_or_else(|| Error::NotFound(format!("{path}: no DATA block")))?;
        let text = css::text_of(res.block_data(block)).ok_or_else(|| Error::NotFound(format!("{path}: no style text")))?;
        let mut sheet = StyleSheet::default();
        for import in css::imports(text).into_iter().filter(|_| depth < 4) {
            match self.sheet_within(&resource_path(&import), defines, depth + 1) {
                Ok(imported) => {
                    sheet.rules.extend(imported.rules);
                    sheet.keyframes.extend(imported.keyframes);
                }
                Err(e) => log::warn!("Panorama style {path}: {import}: {e}"),
            }
        }
        let own = css::parse(text, defines);
        sheet.rules.extend(own.rules);
        sheet.keyframes.extend(own.keyframes);
        Ok(sheet)
    }

    /// The elements changed or moving since the last drawing, drawn at `now` (seconds, any
    /// clock) for a `screen_w` × `screen_h` screen, with the sounds played since; `None` when
    /// nothing changed, nothing moves and nothing sounded. An element is drawn again whole when
    /// something in it changed — a panel's style, its place, its content, a running transition
    /// or animation, a video it shows — (all of them when the size changed).
    pub fn render(&mut self, screen: &mut Document, screen_w: u32, screen_h: u32, now: f64) -> Option<Drawn> {
        let resized = screen.resize((screen_w, screen_h));
        if !screen.busy() && !resized {
            return None;
        }
        let mut styled = screen.tree.restyle(now);
        screen.dirty = false;
        let mut moving = screen.tree.animate(now);
        // A video shown plays on: its panel moves while it can be seen; so does a particle scene.
        self.images.set_time(now);
        moving.extend(playing(&screen.tree));
        for (panel, call) in std::mem::take(&mut screen.tree.particle_calls) {
            let scene = screen.scenes.entry(panel).or_default();
            match call {
                Some(name) => scene.restart(name),
                None => scene.stop(),
            }
        }
        moving.extend(run_scenes(&screen.tree, &mut screen.scenes, &self.vpk, now));
        let tree = &screen.tree;
        let elem_of = element_of(tree, &screen.elements);
        let now_moving: Vec<bool> = (0..screen.elements.len()).map(|k| moving.iter().any(|&p| elem_of[p] == Some(k))).collect();
        // The glyph pages start over when full: every canvas is built again on new ones.
        let reset = screen.store.glyphs_full();
        if reset {
            screen.store.reset_glyphs();
        }
        let forced: Vec<bool> = (0..screen.elements.len()).map(|k| resized || reset || screen.repaint[k]).collect();
        screen.moving = now_moving;
        screen.repaint.iter_mut().for_each(|r| *r = false);
        let Some((layout_w, layout_h, scale)) = layout_size((screen_w, screen_h)) else {
            let canvases = (0..screen.elements.len()).map(|k| (k, None)).collect();
            for k in 0..screen.elements.len() {
                screen.store.finish_element(k, false);
            }
            screen.shown.iter_mut().for_each(|s| *s = false);
            return Some(Drawn { reset: std::mem::replace(&mut screen.fresh, false), canvases, textures: screen.store.finish(), buttons: Vec::new(), text_entry: None, text_labels: Vec::new(), sounds: std::mem::take(&mut screen.tree.sounds), order: paint_order(screen) });
        };
        let before: Vec<Rect> = screen.tree.panels.iter().map(|p| p.rect).collect();
        let Panorama { vpk, fonts, images, tokens, .. } = self;
        let localize = |token: &str| localized(tokens, token);
        flow::layout(&mut screen.tree, &mut Meter { fonts, images, vpk, localize: &localize }, layout_w, layout_h);
        // An open drop-down menu goes where it fits by its height, a context menu onto the
        // screen, laid out again when one moved.
        let fit_menus = ui::fit_context_menus(&mut screen.tree, layout_w, layout_h);
        if ui::fit_drop_down_menus(&mut screen.tree, layout_h) || fit_menus {
            styled.extend(screen.tree.restyle(now));
            screen.tree.animate(now);
            flow::layout(&mut screen.tree, &mut Meter { fonts, images, vpk, localize: &localize }, layout_w, layout_h);
        }
        // A tooltip goes by its panel, a side tried a pass (each laid out with its own classes).
        for _ in 0..12 {
            if !ui::fit_tooltips(&mut screen.tree, layout_w, layout_h) {
                break;
            }
            styled.extend(screen.tree.restyle(now));
            screen.tree.animate(now);
            flow::layout(&mut screen.tree, &mut Meter { fonts, images, vpk, localize: &localize }, layout_w, layout_h);
        }
        // Panels a flow moved slide there: their elements keep moving.
        let sliding = screen.tree.slide(now);
        for &p in &sliding {
            if let Some(Some(k)) = elem_of.get(p) {
                screen.moving[*k] = true;
            }
        }
        let moving: Vec<usize> = moving.into_iter().chain(sliding).collect();
        let tree = &screen.tree;
        // What changed: its element is drawn again.
        let mut sources: Vec<usize> = styled;
        sources.extend((0..tree.panels.len()).filter(|&i| before.get(i) != Some(&tree.panels[i].rect)));
        // What moves now, and what moved at the last drawing (drawn once more, at rest).
        sources.extend(moving.iter().copied());
        sources.append(&mut screen.was_moving);
        screen.was_moving = moving;
        sources.append(&mut screen.touched);
        let mut changed = forced.clone();
        for p in sources {
            // A panel's element, or the elements under it (a change above them).
            match elem_of.get(p).copied().flatten() {
                Some(k) => changed[k] = true,
                None => {
                    for (k, el) in screen.elements.iter().enumerate() {
                        if el.is_some_and(|e| is_under(tree, e, p)) {
                            changed[k] = true;
                        }
                    }
                }
            }
        }
        let roots: Vec<usize> = screen.elements.iter().flatten().copied().collect();
        let mut canvases = Vec::new();
        let (sw, sh) = (screen_w as f32, screen_h as f32);
        for (k, el) in screen.elements.iter().enumerate() {
            if !changed[k] {
                continue;
            }
            let shown_at = el.filter(|&i| shown(tree, i)).and_then(|i| {
                let skip: Vec<usize> = roots.iter().copied().filter(|&r| r != i).collect();
                let bounds = paint::bounds(tree, i, Transform::identity(), None, &skip)?;
                let solid = paint::solid_bounds(tree, i, Transform::identity(), None, &skip)
                    .map(|b| [(b.x * scale).floor() as i32, (b.y * scale).floor() as i32, (b.w * scale).ceil() as i32, (b.h * scale).ceil() as i32]);
                // A margin for transforms and antialiasing past the boxes.
                let pad = 4.0;
                let (mut x0, mut y0) = ((bounds.x * scale).floor() - pad, (bounds.y * scale).floor() - pad);
                let (mut w, mut h) = ((bounds.w * scale).ceil() + 2.0 * pad + 1.0, (bounds.h * scale).ceil() + 2.0 * pad + 1.0);
                // An element no bigger than twice the screen keeps its whole canvas, its size
                // where it is, so one sliding across the edge draws into the same texture each
                // frame; a bigger one is cut to the screen.
                if w > 2.0 * sw || h > 2.0 * sh || x0 + w <= 0.0 || y0 + h <= 0.0 || x0 >= sw || y0 >= sh {
                    let (x1, y1) = ((x0 + w).min(sw), (y0 + h).min(sh));
                    (x0, y0) = (x0.max(0.0), y0.max(0.0));
                    (w, h) = (x1 - x0, y1 - y0);
                }
                (w > 0.0 && h > 0.0).then_some((i, x0 as i32, y0 as i32, w as u32, h as u32, solid))
            });
            let Some((i, x0, y0, width, height, solid)) = shown_at else {
                screen.store.finish_element(k, false);
                if std::mem::replace(&mut screen.shown[k], false) || forced[k] {
                    canvases.push((k, None));
                }
                continue;
            };
            let lists = Painter { tree, fonts, images, store: &mut screen.store, vpk, localize: &localize, skip: &roots, canvas: [0.0, 0.0, width as f32, height as f32], scenes: &screen.scenes }
                .paint(i, Transform::from_translate(-x0 as f32, -y0 as f32).pre_scale(scale, scale));
            screen.store.finish_element(k, true);
            screen.shown[k] = true;
            canvases.push((k, Some(Canvas { x: x0, y: y0, width, height, solid, normal: lists.normal, additive: lists.additive, blur: lists.blur })));
        }
        let textures = screen.store.finish();
        let buttons = screen
            .buttons
            .iter()
            .filter(|&&(i, _)| shown(tree, i))
            .map(|&(i, action)| {
                let r = tree.panels[i].rect;
                let (x0, y0) = ((r.x * scale).round() as i32, (r.y * scale).round() as i32);
                let (x1, y1) = (((r.x + r.w) * scale).round() as i32, ((r.y + r.h) * scale).round() as i32);
                Button { x: x0, y: y0, w: x1 - x0, h: y1 - y0, action }
            })
            .collect();
        let px = |v: f32| (v * scale).round() as i32;
        let text_entry = screen.text_entry.as_ref().filter(|e| shown(tree, e.entry)).map(|e| {
            let (r, run) = (tree.panels[e.entry].rect, tree.panels[e.run].rect);
            TextHits { x: px(r.x), y: px(r.y), w: px(r.x + r.w) - px(r.x), h: px(r.y + r.h) - px(r.y), stops: e.stops.iter().map(|&(i, x)| (i, px(run.x + x))).collect() }
        });
        let text_labels = screen.text_labels.iter().filter(|l| shown(tree, l.label)).filter_map(|l| label_hits(fonts, tree, l, scale)).collect();
        Some(Drawn { reset: std::mem::replace(&mut screen.fresh, false), canvases, textures, buttons, text_entry, text_labels, sounds: std::mem::take(&mut screen.tree.sounds), order: paint_order(screen) })
    }
}

/// Label `l`'s lines on the screen at `scale` pixels a unit, as the painter lays its runs out
/// (wrapped to its box, aligned, a line's runs one after another); the lines out of its cutting
/// panel's box left out. `None` for a panel without runs.
fn label_hits(fonts: &Fonts, tree: &Tree, l: &LabelStops, scale: f32) -> Option<LabelHits> {
    let p = tree.panels.get(l.label)?;
    let runs = p.runs.as_ref()?;
    let clip = tree.panels.get(l.clip)?.rect;
    let (s, r) = (&p.style, p.rect);
    let face = fonts.face(&s.font_family, s.font_weight, s.italic, s.condensed);
    let (cx, cy) = (r.x + s.padding[3], r.y + s.padding[0]);
    let cw = r.w - s.padding[1] - s.padding[3];
    let (size, spacing) = (s.font_size, s.letter_spacing);
    let (_, line_height) = fonts.line(face, size);
    let px = |v: f32| (v * scale).round() as i32;
    let mut text = String::new();
    let mut rows = Vec::new();
    for (n, line) in fonts.wrap_runs(face, runs, size, spacing, (cw > 0.0).then_some(cw + 0.5)).iter().enumerate() {
        let whole: String = line.iter().map(|(t, _)| t.as_str()).collect();
        let width = fonts.width(face, whole.trim_end(), size, spacing);
        let mut pen = match s.text_align {
            style::Align::Start => cx,
            style::Align::Center => cx + (cw - width) / 2.0,
            style::Align::End => cx + cw - width,
        };
        let mut stops = vec![(text.len(), px(pen))];
        for (run, _) in line {
            let carets = fonts.carets(face, run, size, spacing);
            for ((i, c), x) in run.char_indices().zip(&carets) {
                stops.push((text.len() + i + c.len_utf8(), px(pen + x)));
            }
            pen += carets.last().copied().unwrap_or(0.0);
            text.push_str(run);
        }
        let y = cy + line_height * n as f32;
        if y + line_height > clip.y && y < clip.y + clip.h {
            rows.push(TextHits { x: px(cx), y: px(y), w: px(cx + cw) - px(cx), h: px(y + line_height) - px(y), stops });
        }
    }
    Some(LabelHits { tag: l.tag, text, rows })
}

/// `screen`'s elements in the order their panels come in the document (a panel's index is its
/// place there): the order they paint.
fn paint_order(screen: &Document) -> Vec<usize> {
    let mut order: Vec<(usize, usize)> = screen.elements.iter().enumerate().filter_map(|(k, p)| p.map(|p| (p, k))).collect();
    order.sort_unstable();
    order.into_iter().map(|(_, k)| k).collect()
}

/// A token's text, when the game has it.
fn localized(tokens: &Localization, token: &str) -> Option<String> {
    let text = tokens.text(token);
    (text != token).then(|| text.to_owned())
}

/// Panel `i` can be seen: it and its parents show, with some opacity.
fn seen(tree: &Tree, i: usize) -> bool {
    let mut at = Some(i);
    while let Some(p) = at {
        let s = &tree.panels[p].style;
        if !s.visible || s.opacity <= 0.0 {
            return false;
        }
        at = tree.panels[p].parent;
    }
    true
}

/// The panels showing a video as their background where it can be seen.
fn playing(tree: &Tree) -> Vec<usize> {
    (0..tree.panels.len()).filter(|&i| tree.panels[i].style.background_image.as_deref().is_some_and(images::is_movie) && seen(tree, i)).collect()
}

/// The `ParticleScenePanel`s seen and active (as code started or stopped them, else unless
/// `startActive="false"`), their scenes run on to `now` (with the system code gave them, else
/// `particleName`); the others' scenes wait. The panels moving: those whose scenes run on, and
/// those whose scenes just ended (what they drew goes).
fn run_scenes(tree: &Tree, scenes: &mut HashMap<usize, cs2_particles::system::Scene>, vpk: &Arc<Vpk>, now: f64) -> Vec<usize> {
    let point = |i: usize, name: &str| {
        let v: Vec<f32> = tree.attr(i, name).unwrap_or("").split_whitespace().filter_map(|x| x.parse().ok()).collect();
        [0, 1, 2].map(|k| v.get(k).copied().unwrap_or(0.0))
    };
    let mut moving = Vec::new();
    for i in (0..tree.panels.len()).filter(|&i| tree.panels[i].kind == "ParticleScenePanel") {
        let active = scenes.get(&i).and_then(|s| s.active).unwrap_or(tree.attr(i, "startActive") != Some("false"));
        let name = scenes.get(&i).and_then(|s| s.name.clone()).or_else(|| tree.attr(i, "particleName").map(str::to_owned));
        let live = match name.filter(|_| active && seen(tree, i)) {
            Some(name) => {
                let fov = tree.attr(i, "fov").and_then(|f| f.trim().parse().ok()).unwrap_or(60.0);
                let setup = cs2_particles::system::Setup { name: &name, camera: point(i, "cameraOrigin"), look_at: point(i, "lookAt"), fov };
                let scene = scenes.entry(i).or_default();
                scene.step(vpk, &setup, now);
                !scene.finished()
            }
            None => {
                if let Some(scene) = scenes.get_mut(&i) {
                    scene.pause();
                }
                false
            }
        };
        if let Some(scene) = scenes.get_mut(&i)
            && (live || std::mem::replace(&mut scene.was_live, live))
        {
            scene.was_live = live;
            moving.push(i);
        }
    }
    moving
}

/// A panel of type `kind` is in `node`'s subtree.
fn has_kind(node: &Node, kind: &str) -> bool {
    node.kind == kind || node.children.iter().any(|c| has_kind(c, kind))
}

/// A style sheet include's resource (`s2r://panorama/styles/hud/hud.vcss_c`, `file://{resources}/styles/csgostyles.css`).
fn resource_path(name: &str) -> String {
    let name = name.strip_prefix("s2r://").unwrap_or(name);
    let name = name.strip_prefix("file://{resources}/").map_or_else(|| name.to_owned(), |rest| format!("panorama/{rest}"));
    let name = name.trim_end_matches("_c");
    match name.strip_suffix(".css") {
        Some(stem) => format!("{stem}.vcss"),
        None => name.to_owned(),
    }
}

/// Marks a layout's (or snippet's) root with the style sheets its layout includes
/// ([`tree::STYLES_ATTR`]), which with code's own rules style it and the panels under it.
fn scope(root: &mut Node, styles: &[String]) {
    let list: Vec<String> = styles.iter().map(|s| resource_path(s)).chain([OWN_STYLES.to_owned()]).collect();
    root.attrs.push((tree::STYLES_ATTR.to_owned(), list.join("|")));
}

/// A layout's snippets, each scoped to the layout's style sheets.
fn scoped_snippets(snippets: Vec<(String, Node)>, styles: &[String]) -> HashMap<String, Node> {
    snippets
        .into_iter()
        .map(|(name, mut node)| {
            scope(&mut node, styles);
            (name, node)
        })
        .collect()
}

/// Whether panel `i` and all its ancestors are visible.
fn shown(tree: &Tree, i: usize) -> bool {
    let mut at = Some(i);
    while let Some(p) = at {
        let s = &tree.panels[p].style;
        if !s.visible || s.opacity <= 0.0 {
            return false;
        }
        at = tree.panels[p].parent;
    }
    true
}

/// Text and image sizes for the layout.
struct Meter<'a> {
    fonts: &'a Fonts,
    images: &'a mut Images,
    vpk: &'a Vpk,
    localize: &'a dyn Fn(&str) -> Option<String>,
}

impl flow::Measure for Meter<'_> {
    fn text(&mut self, tree: &Tree, i: usize, max_width: Option<f32>) -> (f32, f32) {
        let s = &tree.panels[i].style;
        let face = self.fonts.face(&s.font_family, s.font_weight, s.italic, s.condensed);
        let line = self.fonts.line(face, s.font_size).1;
        if let Some(runs) = &tree.panels[i].runs {
            let lines = self.fonts.wrap_runs(face, runs, s.font_size, s.letter_spacing, max_width);
            let widest = lines.iter().map(|l| self.fonts.width(face, &l.iter().map(|(t, _)| t.as_str()).collect::<String>(), s.font_size, s.letter_spacing)).fold(0.0, f32::max);
            return (widest, line * lines.len() as f32);
        }
        let mut text = tree.label_text(i, self.localize);
        if s.uppercase {
            text = crate::text::uppercase(&text);
        }
        let width = self.fonts.width(face, &text, s.font_size, s.letter_spacing);
        match max_width.filter(|&m| !s.nowrap && width > m + 0.5 && m > 0.0) {
            // A label given a width wraps its text to it (a shrinking one too: it shrinks only
            // when the lines overflow its box).
            Some(max) => {
                let lines = self.fonts.wrap(face, &text, s.font_size, s.letter_spacing, max);
                let widest = lines.iter().map(|l| self.fonts.width(face, l, s.font_size, s.letter_spacing)).fold(0.0, f32::max);
                (widest, line * lines.len() as f32)
            }
            None => (width, line),
        }
    }

    fn image(&mut self, tree: &Tree, i: usize) -> Option<(f32, f32)> {
        let src = tree.panels[i].src.as_deref()?;
        self.images.get(self.vpk, src).map(|image| image.natural())
    }

    fn caret(&mut self, tree: &Tree, i: usize, at: usize) -> f32 {
        let (p, s) = (&tree.panels[i], &tree.panels[i].style);
        let text = p.text.as_deref().unwrap_or("");
        let Some(before) = text.get(..at) else { return 0.0 };
        let face = self.fonts.face(&s.font_family, s.font_weight, s.italic, s.condensed);
        if before.is_empty() { 0.0 } else { self.fonts.width(face, before, s.font_size, s.letter_spacing) + s.letter_spacing }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_includes_name_compiled_resources() {
        assert_eq!(resource_path("s2r://panorama/styles/hud/hud.vcss_c"), "panorama/styles/hud/hud.vcss");
        assert_eq!(resource_path("file://{resources}/styles/csgostyles.css"), "panorama/styles/csgostyles.vcss");
    }

    #[test]
    fn a_document_is_laid_out_by_the_screens_height_and_no_narrower_than_4_3() {
        assert_eq!(layout_size((1920, 1080)), Some((1920.0, 1080.0, 1.0)));
        assert_eq!(layout_size((2560, 1080)), Some((2560.0, 1080.0, 1.0)));
        // Every 4:3 mode the same, to less than a rounding a wrapping row allows.
        for (w, h) in [(640, 480), (800, 600), (1024, 768), (1152, 864), (1280, 960), (1400, 1050), (1600, 1200)] {
            let (width, height, scale) = layout_size((w, h)).unwrap();
            assert!((width - 1440.0).abs() < 0.005 && (height - 1080.0).abs() < 0.005 && (scale - h as f32 / 1080.0).abs() < 1e-6, "{w} x {h}: {width} x {height}");
        }
        assert_eq!(layout_size((1280, 1024)), Some((1440.0, 1152.0, 1280.0 / 1440.0)), "5:4 as wide as 4:3, taller");
        assert_eq!(layout_size((0, 1080)), None);
    }

    #[test]
    fn a_documents_root_has_the_class_of_the_nearest_shape_and_its_rules_apply() {
        for (size, class) in [((640, 480), "4x3"), ((1280, 1024), "4x3"), ((2160, 1440), "16x10"), ((1680, 1050), "16x10"), ((1366, 768), "16x9"), ((2560, 1440), "16x9"), ((4096, 2160), "16x9"), ((3440, 1440), "21x9"), ((5120, 1440), "21x9")] {
            assert_eq!(shape(size), format!("AspectRatio{class}"), "{size:?}");
        }
        let sheet = css::parse(".box { width: 400px; } .AspectRatio4x3 .box { width: 300px; }", &mut HashMap::new());
        let node = |class: &str, children| Node { kind: "Panel".to_owned(), attrs: vec![("class".to_owned(), class.to_owned())], children };
        let mut d = Document::new(Tree::new(&node("window", vec![node("box", Vec::new())]), &[sheet], HashMap::new()), vec![Some(0)]);
        let mut width = |size| {
            let resized = d.resize(size);
            d.tree.restyle(0.0);
            d.tree.animate(0.0);
            (resized, d.tree.panels[1].style.width, d.tree.panels[0].classes.clone())
        };
        let px = |v| style::Size::Len(style::Len::Px(v));
        assert_eq!(width((1920, 1080)), (true, px(400.0), vec!["window".to_owned(), "AspectRatio16x9".to_owned()]));
        assert_eq!(width((1024, 768)), (true, px(300.0), vec!["window".to_owned(), "AspectRatio4x3".to_owned()]), "one shape's class at a time");
        assert_eq!(width((1024, 768)), (false, px(300.0), vec!["window".to_owned(), "AspectRatio4x3".to_owned()]));
    }
}
