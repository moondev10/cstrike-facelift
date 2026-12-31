//! StatTrak™: the kills a weapon's counter shows (CS2's `kill eater` attribute, which its item
//! server counts), counted here on this computer by weapon and finish — both teams' same weapon
//! and finish share a count — and kept in a text file, a line per count:
//!
//! ```text
//! weapon_ak47 cu_ak47_bloodsport 154
//! weapon_knife_karambit - 3
//! ```
//!
//! `-` stands for no finish. Lines that are not counts are skipped, and so is a last line not
//! ended: the rest of it is missing. The file is written by a thread, whole and beside the old
//! one, which it then replaces: a crash at any moment leaves one or the other. What it writes
//! is what the file holds by then with this session's kills on top, so that another copy of
//! the game running keeps its own.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use crate::weapons::{self, EQUIPMENT, GRENADE};
use crate::{DEFAULT_KNIVES, KNIVES, TeamLoadout, knife, stand_in_item};

/// The finish of a weapon without one, in the file.
const NO_FINISH: &str = "-";

/// Kills by weapon item (`weapon_ak47`) and finish (a paint kit, or [`NO_FINISH`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts(BTreeMap<String, BTreeMap<String, u32>>);

impl Counts {
    pub fn parse(text: &str) -> Counts {
        let mut out = Counts::default();
        for line in text.split_inclusive('\n').filter(|l| l.ends_with('\n')) {
            let mut words = line.split_whitespace();
            if let (Some(item), Some(finish), Some(Ok(kills)), None) = (words.next(), words.next(), words.next().map(str::parse::<u32>), words.next()) {
                out.0.entry(item.to_owned()).or_default().insert(finish.to_owned(), kills);
            }
        }
        out
    }

    pub fn to_text(&self) -> String {
        self.0.iter().flat_map(|(item, finishes)| finishes.iter().map(move |(finish, kills)| format!("{item} {finish} {kills}\n"))).collect()
    }

    /// The kills made with `item` in `finish`.
    pub fn of(&self, item: &str, finish: Option<&str>) -> u32 {
        self.0.get(item).and_then(|f| f.get(finish.unwrap_or(NO_FINISH))).copied().unwrap_or(0)
    }

    fn set(&mut self, item: &str, finish: Option<&str>, kills: u32) {
        self.0.entry(item.to_owned()).or_default().insert(finish.unwrap_or(NO_FINISH).to_owned(), kills);
    }

    fn apply(&mut self, Event { item, finish, kill }: &Event) {
        let finish = finish.as_deref();
        self.set(item, finish, if *kill { self.of(item, finish).saturating_add(1) } else { 0 });
    }

    /// The counts in the file at `path`, none without one.
    fn read(path: &Path) -> std::io::Result<Counts> {
        match std::fs::read(path) {
            Ok(data) => Ok(Counts::parse(&String::from_utf8_lossy(&data))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Counts::default()),
            Err(e) => Err(e),
        }
    }
}

/// What happened to a count: one more kill, or back to zero.
struct Event {
    item: String,
    finish: Option<String>,
    kill: bool,
}

/// The counts and the file they are kept in.
#[derive(Default)]
pub struct Counter {
    counts: Arc<Counts>,
    /// Takes what to change in the file; none without one (a tool's).
    writer: Option<(Sender<Event>, JoinHandle<()>)>,
}

impl Counter {
    /// The counts kept in the file at `path` (none yet without one), written back as they
    /// change. A file there is but cannot be read is left alone: the counts last the session.
    pub fn open(path: PathBuf) -> Counter {
        let counts = match Counts::read(&path) {
            Ok(counts) => counts,
            Err(e) => {
                log::warn!("CS2 StatTrak: {}: {e}; the counts of this session are not kept", path.display());
                return Counter::default();
            }
        };
        let (tx, rx) = channel();
        let thread = std::thread::Builder::new().name("cs2 stattrak".to_owned()).spawn(move || write_counts(&path, &rx));
        let writer = thread.map_err(|e| log::warn!("CS2 StatTrak: no writing thread: {e}")).ok().map(|t| (tx, t));
        Counter { counts: Arc::new(counts), writer }
    }

    pub fn counts(&self) -> &Arc<Counts> {
        &self.counts
    }

    /// One more kill with `item` in `finish`.
    pub fn add(&mut self, item: &str, finish: Option<&str>) {
        self.change(item, finish, true);
    }

    /// Back to zero.
    pub fn reset(&mut self, item: &str, finish: Option<&str>) {
        self.change(item, finish, false);
    }

    fn change(&mut self, item: &str, finish: Option<&str>, kill: bool) {
        let event = Event { item: item.to_owned(), finish: finish.map(str::to_owned), kill };
        Arc::make_mut(&mut self.counts).apply(&event);
        if let Some((tx, _)) = &self.writer {
            // (The thread ends with the counter.)
            let _ = tx.send(event);
        }
    }
}

impl Drop for Counter {
    /// The game ends: what is still to be written is.
    fn drop(&mut self) {
        if let Some((tx, thread)) = self.writer.take() {
            drop(tx);
            let _ = thread.join();
        }
    }
}

/// The writing thread: what it is told into the file at `path`. What could not be written
/// goes with the next, or is tried once more at the end.
fn write_counts(path: &Path, events: &Receiver<Event>) {
    let mut unwritten = Vec::new();
    loop {
        let next = events.recv().ok();
        let ended = next.is_none();
        unwritten.extend(next);
        unwritten.extend(events.try_iter());
        if !unwritten.is_empty() {
            match write(path, &unwritten) {
                Ok(()) => unwritten.clear(),
                Err(e) => log::warn!("CS2 StatTrak: {}: {e}", path.display()),
            }
        }
        if ended {
            break;
        }
    }
}

/// The counts the file at `path` holds by now changed by `events`.
fn write(path: &Path, events: &[Event]) -> std::io::Result<()> {
    let mut counts = Counts::read(path)?;
    events.iter().for_each(|e| counts.apply(e));
    replace(path, counts.to_text().as_bytes())
}

/// The file at `path` made `data`, the old one there until the new one is whole on the disk
/// (under a name of this process's own).
fn replace(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let new = path.with_extension(format!("{}.new", std::process::id()));
    let mut file = std::fs::File::create(&new)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&new, path)
}

/// Whether CS2 makes StatTrak™ ones of `item`: its guns and the knives that drop, not the
/// teams' own knives, the grenades or the bomb.
pub fn has_stat_trak(item: &str) -> bool {
    let gun = |w: &weapons::Weapon| w.category != GRENADE && w.category != EQUIPMENT && weapons::item_of_model(w.model).is_some_and(|i| item.strip_prefix("weapon_") == Some(i));
    KNIVES.iter().any(|k| k.item == item && !DEFAULT_KNIVES.contains(k)) || weapons::WEAPONS.iter().any(gun)
}

/// The item of `team` a death message's `weapon` (`ak47`, `knife`) names when it is a StatTrak™
/// one, whose count the kill goes to.
pub fn counted(team: &TeamLoadout, weapon: &str) -> Option<String> {
    let item = if weapon == "knife" { knife(&team.knife)?.item.to_owned() } else { format!("weapon_{}", stand_in_item(weapon)?) };
    team.stat_trak.contains(&item).then_some(item)
}

/// `name` as CS2 names a StatTrak™ item (`StatTrak™ AK-47 | Redline`; a knife that drops:
/// `★ StatTrak™ Karambit`): client.dll `sub_181120060` puts the quality's name (`unusual`'s ★
/// before the StatTrak™ one) where the language's `ItemNameWithQualityFormat` has it. `text`
/// gives a token's text.
pub fn stat_trak_name(name: &str, knife: bool, text: &dyn Fn(&str) -> Option<String>) -> String {
    let mark = text("#KillEaterRank0").unwrap_or_else(|| "StatTrak™".to_owned());
    let quality = if knife { format!("{} {mark}", text("#unusual").unwrap_or_else(|| "★".to_owned())) } else { mark };
    text("#ItemNameWithQualityFormat").unwrap_or_else(|| "%s1 %s2%s3".to_owned()).replace("%s3", "").replace("%s1", &quality).replace("%s2", name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_survive_their_file_junk_and_a_line_cut_short() {
        let mut c = Counts::default();
        c.set("weapon_ak47", Some("cu_ak47_bloodsport"), 154);
        c.set("weapon_ak47", None, 7);
        c.set("weapon_knife_karambit", Some("aa_fade"), 3);
        let text = c.to_text();
        assert_eq!(Counts::parse(&text), c);
        assert_eq!((c.of("weapon_ak47", None), c.of("weapon_ak47", Some("aa_fade")), c.of("weapon_awp", None)), (7, 0, 0), "each finish its own");
        let junk = Counts::parse("\u{0}\u{fffd}\nweapon_awp cu_awp_asimov\nweapon_awp cu_awp_asimov -4\nweapon_awp - 12 13\nweapon_awp - 12\r\n");
        assert_eq!(junk.to_text(), "weapon_awp - 12\n");
        // Cut in the middle of a number: not a smaller count, no count.
        let cut = Counts::parse(&text[..text.find("154").unwrap() + 2]);
        assert_eq!((cut.of("weapon_ak47", None), cut.of("weapon_ak47", Some("cu_ak47_bloodsport"))), (7, 0));
    }

    #[test]
    fn two_copies_of_the_game_keep_each_others_kills() {
        let dir = std::env::temp_dir().join(format!("cs2-stattrak-two-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("counts.txt");
        std::fs::write(&path, "weapon_ak47 - 100\nweapon_awp - 7\n").unwrap();
        let (mut a, mut b) = (Counter::open(path.clone()), Counter::open(path.clone()));
        (0..5).for_each(|_| a.add("weapon_ak47", None));
        drop(a);
        b.add("weapon_ak47", None);
        b.reset("weapon_awp", None);
        b.add("weapon_awp", None);
        drop(b);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "weapon_ak47 - 106\nweapon_awp - 1\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_cut_short_leaves_the_old_counts() {
        let dir = std::env::temp_dir().join(format!("cs2-stattrak-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("counts.txt");
        let mut counter = Counter::open(path.clone());
        counter.add("weapon_ak47", None);
        counter.add("weapon_ak47", None);
        drop(counter);
        // A write that never ended, beside the file.
        std::fs::write(path.with_extension(format!("{}.new", std::process::id())), "weapon_ak47 - ").unwrap();
        let mut counter = Counter::open(path.clone());
        assert_eq!(counter.counts().of("weapon_ak47", None), 2);
        counter.add("weapon_ak47", None);
        counter.reset("weapon_awp", None);
        drop(counter);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "weapon_ak47 - 3\nweapon_awp - 0\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_kill_counts_for_the_stat_trak_weapon_it_was_made_with() {
        let mut team = crate::Loadout::default().teams[0].clone();
        team.knife = "knife_karambit".into();
        for item in ["weapon_glock", "weapon_mp5sd", "weapon_knife_karambit"] {
            team.stat_trak.insert(item.into());
        }
        let items = ["glock18", "mp5navy", "knife", "ak47", "grenade", "worldspawn"].map(|w| counted(&team, w));
        assert_eq!(items, [Some("weapon_glock".to_owned()), Some("weapon_mp5sd".to_owned()), Some("weapon_knife_karambit".to_owned()), None, None, None]);
        assert!(has_stat_trak("weapon_glock") && has_stat_trak("weapon_knife_karambit"));
        assert!(!["weapon_knife_t", "weapon_knife", "weapon_hegrenade", "weapon_c4", "sporty_gloves"].iter().any(|i| has_stat_trak(i)));
    }
}
