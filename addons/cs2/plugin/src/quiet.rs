//! A quiet join (not in the original, nor in CS2; switched in settings, on by default): the
//! sounds a server has the client play as it joins are left out. Servers' admin plugins greet
//! a player with music and shouts by stuffing the client's own sound commands (`mp3 play`,
//! `spk`, `play`: AMX's `client_cmd`) as it connects, as it enters the game, or a few seconds
//! after; while the client connects and loads a level, and for [`QUIET`] seconds after it has
//! entered, those commands are dropped from what the server stuffs. What the game itself
//! plays (its radio, its round sounds: user messages and sounds, no stuffed text) is not
//! touched, nor anything the server stuffs later in the game.

use gs_console::cvar::Cvars;

/// The switch (an archived, hidden cvar; on by default) and its label's token.
pub(crate) const SWITCH: (&str, &str) = ("cs2_quiet_join", "#CS2Port_QuietJoin");
/// How long after entering a level's game the server's sound commands are still dropped
/// [INFERENCE: greeting plugins play theirs on entering or a task's few seconds after].
const QUIET: f32 = 20.0;

/// The server's `text` without the commands that play a sound, while the switch is on and the
/// client joins (`entered` under [`QUIET`], or `None`: still connecting); `None` when nothing
/// of it is dropped.
pub(crate) fn server_text(cvars: &Cvars, text: &str, entered: Option<f32>) -> Option<String> {
    if cvars.value(SWITCH.0) == 0.0 || entered.is_some_and(|t| t >= QUIET) {
        return None;
    }
    let commands = commands(text);
    if !commands.iter().any(|c| plays(c)) {
        return None;
    }
    let mut kept = String::with_capacity(text.len());
    for command in commands {
        if plays(command) {
            log::info!("CS2 quiet join: the server's \"{}\" left out", command.trim());
        } else {
            kept.push_str(command);
            kept.push('\n');
        }
    }
    Some(kept)
}

/// `text`'s commands as the console splits them: at line ends, and at semicolons outside
/// quotes.
fn commands(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '\n' | '\r' => quoted = false,
            _ => {}
        }
        if c == '\n' || c == '\r' || (c == ';' && !quoted) {
            out.push(&text[start..i]);
            start = i + c.len_utf8();
        }
    }
    out.push(&text[start..]);
    out.retain(|c| !c.trim().is_empty());
    out
}

/// The command starts a sound: `spk`, `speak`, `play`, `playvol`; `mp3` and `cd` asked to play
/// or loop (their `stop` and the rest are kept).
fn plays(command: &str) -> bool {
    let mut words = command.split_whitespace().map(|w| w.trim_matches('"').to_ascii_lowercase());
    match words.next().as_deref() {
        Some("spk" | "speak" | "play" | "playvol") => true,
        Some("mp3" | "cd") => matches!(words.next().as_deref(), Some("play" | "playfile" | "loop" | "loopfile")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_commands_go_and_the_rest_stays() {
        let text = "mp3 play \"sound/misc/welcome;loud.mp3\"; echo hi\nSPK \"vox/hello\";mp3 stop\ncd loop 3\nname x\n";
        let kept: Vec<&str> = commands(text).into_iter().filter(|c| !plays(c)).map(str::trim).collect();
        assert_eq!(kept, ["echo hi", "mp3 stop", "name x"]);
    }
}
