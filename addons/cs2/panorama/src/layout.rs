//! Panorama's layouts (`.vxml_c`): the XML compiled into a KV3 tree in the resource's `LaCo`
//! block (`m_AST.m_pRoot`): `STYLES` and `SCRIPTS` include other resources, `PANEL`s carry
//! their type, `PANEL_ATTRIBUTE`s and child panels, `SNIPPETS` name panels code (and `Frame`s
//! with a `snippet` attribute) load into panels.

use cs2_assets::kv3::{self, Value};
use cs2_assets::{Error, Result, Vpk, read_resource};

/// A layout file: the style sheets it includes, in order, its root panel and its snippets.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub styles: Vec<String>,
    pub root: Node,
    pub snippets: Vec<(String, Node)>,
}

/// A panel of a layout.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    /// `Panel`, `Label`, `Image`, `ProgressBar`, `CSGOHudHealthAmmoCenter`, …
    pub kind: String,
    /// Attributes in order (`class`, `id`, `text`, `src` — a compiled resource's path, …).
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// `BLoadLayoutSnippet` / a panel's layout: `root`'s attributes join this panel's (classes
    /// added, the panel's own kept otherwise), its children come before the panel's own.
    pub fn load(&mut self, root: Node) {
        for (name, value) in root.attrs {
            match self.attrs.iter_mut().find(|(n, _)| *n == name) {
                Some((_, own)) if name == "class" => {
                    own.push(' ');
                    own.push_str(&value);
                }
                Some(_) => {}
                None => self.attrs.push((name, value)),
            }
        }
        let own = std::mem::take(&mut self.children);
        self.children = root.children;
        self.children.extend(own);
    }
}

/// `path` (`panorama/layout/hud/hudhealthammocenter.vxml`) from the game's archives.
pub fn load(vpk: &Vpk, path: &str) -> Result<Layout> {
    let res = read_resource(vpk, path)?;
    let block = res.find(b"LaCo").ok_or_else(|| Error::NotFound(format!("{path}: no layout block")))?;
    let tree = kv3::parse(res.block_data(block))?;
    let root = tree.get("m_AST").and_then(|a| a.get("m_pRoot")).ok_or_else(|| Error::NotFound(format!("{path}: no layout tree")))?;
    let mut styles = Vec::new();
    let mut snippets = Vec::new();
    let mut panel = None;
    for child in root.array("vecChildren") {
        match child.str("eType") {
            Some("STYLES") => styles.extend(child.array("vecChildren").iter().filter_map(include)),
            Some("SNIPPETS") => snippets.extend(child.array("vecChildren").iter().chain(child.get("child")).filter_map(snippet)),
            Some("PANEL") if panel.is_none() => panel = Some(node(child)),
            _ => {}
        }
    }
    let root = panel.ok_or_else(|| Error::NotFound(format!("{path}: no root panel")))?;
    Ok(Layout { styles, root, snippets })
}

/// A `SNIPPET`'s name and panel.
fn snippet(v: &Value) -> Option<(String, Node)> {
    if v.str("eType") != Some("SNIPPET") {
        return None;
    }
    let panel = v.array("vecChildren").iter().chain(v.get("child")).find(|c| c.str("eType") == Some("PANEL"))?;
    Some((v.str("name")?.to_owned(), node(panel)))
}

/// An `INCLUDE`'s compiled resource.
fn include(v: &Value) -> Option<String> {
    let child = v.get("child")?;
    (child.str("eType") == Some("REFERENCE_COMPILED")).then(|| child.str("name").map(str::to_owned)).flatten()
}

fn node(v: &Value) -> Node {
    let mut out = Node { kind: v.str("name").unwrap_or("Panel").to_owned(), ..Node::default() };
    // A panel with one attribute or child keeps it in `child` instead of `vecChildren`.
    for child in v.array("vecChildren").iter().chain(v.get("child")) {
        match child.str("eType") {
            Some("PANEL_ATTRIBUTE") => {
                let name = child.str("name").unwrap_or_default().to_owned();
                let value = child.get("child").and_then(|c| c.str("name")).unwrap_or_default().to_owned();
                out.attrs.push((name, value));
            }
            Some("PANEL") => out.children.push(node(child)),
            _ => {}
        }
    }
    out
}
