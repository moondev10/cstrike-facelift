//! The original's class menus and text windows (the MOTD, the map briefing, the spectator help)
//! in the CS2 HUD's own panels for them ([`cs2_hud::classselect`], [`cs2_hud::motd`]): their
//! buttons and text read off the original's open menu, a class's portrait
//! (`gfx/vgui/<class>.tga`) and description (its info pane, `classes/<class>.res`) off the
//! game's files; clicks press the original's buttons, keys go on to the original's.

use std::collections::HashMap;
use std::sync::Arc;

use cs_client::hud::{Hud, HudEngine, MenuAction, MenuInput, MenuButton};
use cs2_hud::classselect::{AUTO, CLASS, Class, ClassSelect, Portrait};
use cs2_hud::controllers::Team;
use cs2_hud::motd::{OK, PAGE, TextWindow};
use gs_draw::localize::Localize;
use gs_fs::FileSystem;

#[derive(Default)]
pub(crate) struct Windows {
    /// A class's portrait and description, read once.
    portraits: HashMap<String, Option<Arc<Portrait>>>,
    infos: HashMap<String, String>,
    /// The commands of the classes shown, of the random pick, of the text window's OK.
    classes: Vec<String>,
    auto: Option<String>,
    ok: Option<String>,
    /// Their panels as last drawn.
    buttons: Vec<cs2_panorama::Button>,
}

impl Windows {
    /// The class menu the original shows (VGUI menu 26 or 27, not under the scoreboard).
    pub(crate) fn class_select(&mut self, hud: &Hud, eng: &dyn HudEngine, fs: &FileSystem, localize: &Localize) -> ClassSelect {
        let team = match hud.viewport.open_menu().filter(|_| !hud.viewport.scoreboard_shown()) {
            Some(26) => Team::Terrorist,
            Some(27) => Team::Ct,
            _ => {
                self.classes.clear();
                self.auto = None;
                return ClassSelect::default();
            }
        };
        let buttons = hud.viewport.open_buttons(hud, eng, localize);
        let (auto, classes): (Vec<&MenuButton>, Vec<&MenuButton>) = buttons.iter().filter(|b| b.enabled && b.name != "cancelbutton").partition(|b| b.name.starts_with("autoselect"));
        self.auto = auto.first().map(|b| b.command.clone());
        self.classes = classes.iter().map(|b| b.command.clone()).collect();
        let classes = classes
            .iter()
            .map(|b| {
                let name = b.name.to_ascii_lowercase();
                let portrait = self.portraits.entry(name.clone()).or_insert_with(|| portrait(fs, &name)).clone();
                let info = self.infos.entry(name.clone()).or_insert_with(|| info(fs, &name, localize)).clone();
                // The key stands apart from the name (`1 PHOENIX CONNEXION`).
                let text = b.key.and_then(|k| b.text.trim_start().strip_prefix(k.to_ascii_uppercase()).or_else(|| b.text.trim_start().strip_prefix(k))).unwrap_or(&b.text);
                Class { name: text.trim().to_owned(), key: b.key, info, portrait }
            })
            .collect();
        ClassSelect { visible: true, team, classes, auto: self.auto.is_some(), hover: self.hover(hud, |a| (CLASS..=AUTO).contains(&a)) }
    }

    /// The text window the original shows (VGUI menu 4, 5 or 9, not under the scoreboard), the
    /// MOTD's page where the game's browser shows it.
    pub(crate) fn text_window(&mut self, hud: &Hud, eng: &dyn HudEngine, localize: &Localize) -> Option<TextWindow> {
        let open = hud.viewport.open_menu().filter(|_| !hud.viewport.scoreboard_shown());
        let Some((title, text)) = hud.viewport.open_text().filter(|_| open.is_some()) else {
            self.ok = None;
            return None;
        };
        self.ok = Some(hud.viewport.open_buttons(hud, eng, localize).into_iter().find(|b| b.name.eq_ignore_ascii_case("ok")).map_or_else(|| "okay".to_owned(), |b| b.command));
        let page = open == Some(5) && eng.motd_shows_pages();
        Some(TextWindow { title: title.unwrap_or_default().to_owned(), text: text.to_owned(), page, hover: self.hover(hud, |a| a == OK).is_some() })
    }

    /// The panels just drawn: the class menu's and the text window's.
    pub(crate) fn set_buttons(&mut self, buttons: &[cs2_panorama::Button]) {
        self.buttons = buttons.iter().filter(|b| (CLASS..=AUTO).contains(&b.action) || matches!(b.action, OK | PAGE)).copied().collect();
    }

    /// The hovered panel's action among those `wanted`.
    fn hover(&self, hud: &Hud, wanted: impl Fn(u32) -> bool) -> Option<u32> {
        let (x, y) = hud.viewport.cursor();
        self.buttons.iter().filter(|b| wanted(b.action) && b.action != PAGE).find(|b| b.contains(x, y)).map(|b| b.action)
    }

    /// Input on the class menu or the text window: a click presses its button; keys go on to
    /// the original's (a class's number, Enter).
    pub(crate) fn input(&self, input: &MenuInput) -> MenuAction {
        let MenuInput::Click(x, y) = *input else { return MenuAction::Pass };
        let Some(action) = self.buttons.iter().filter(|b| b.action != PAGE).find(|b| b.contains(x, y)).map(|b| b.action) else { return MenuAction::Stay };
        let command = match action {
            AUTO => self.auto.clone(),
            OK => self.ok.clone(),
            a => usize::try_from(a - CLASS).ok().and_then(|n| self.classes.get(n).cloned()),
        };
        command.map_or(MenuAction::Stay, MenuAction::Press)
    }

    /// Where the MOTD's page shows, while it does.
    pub(crate) fn page_rect(&self) -> Option<(i32, i32, i32, i32)> {
        self.ok.as_ref()?;
        self.buttons.iter().find(|b| b.action == PAGE).map(|b| (b.x, b.y, b.w, b.h))
    }
}

/// `gfx/vgui/<class>.tga`, as the original's info pane shows it.
fn portrait(fs: &FileSystem, class: &str) -> Option<Arc<Portrait>> {
    let image = gs_assets::RgbaImage::load(fs, &format!("gfx/vgui/{class}.tga")).map_err(|e| log::debug!("class portrait {class}: {e}")).ok()?;
    Some(Arc::new(Portrait { name: format!("cs2hud/class-{class}"), width: image.width, height: image.height, rgba: image.pixels }))
}

/// The description in `classes/<class>.res` (its second label's text), on one line.
fn info(fs: &FileSystem, class: &str, localize: &Localize) -> String {
    let Ok(data) = fs.read(&format!("classes/{class}.res")) else { return String::new() };
    let text = String::from_utf8_lossy(&data);
    let labels: Vec<&str> = text.match_indices("\"labelText\"").filter_map(|(at, _)| text[at + 11..].split('"').nth(1)).collect();
    let Some(token) = labels.get(1) else { return String::new() };
    localize.text(token).replace("\\n", " ").split_whitespace().collect::<Vec<_>>().join(" ")
}
