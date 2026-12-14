//! CS2's response rules for the agents' voices (`scripts/talker/<voice>.vrr`): the sound events
//! each voice speaks for a concept (`TLK_Radio.CoverMe` → `leet.CoverMe01`, `leet.CoverMe02`),
//! and the event files they are in.

use std::collections::HashMap;

use cs2_assets::kv3::Value;

/// Groups a group's `RESPONSE` points into are followed this deep.
const MAX_DEPTH: usize = 4;

#[derive(Debug, Default)]
pub(crate) struct Talker {
    /// By voice (`leet`), each concept's events (by lower-case concept: `radio.coverme`).
    voices: HashMap<String, HashMap<String, Vec<String>>>,
    /// The event files the voices speak from.
    pub(crate) files: Vec<String>,
}

impl Talker {
    /// Every voice's rules (the shared and co-op ones left out).
    pub(crate) fn load(vpk: &cs2_assets::Vpk) -> Talker {
        let mut talker = Talker::default();
        let paths: Vec<String> = vpk.paths().filter(|p| p.starts_with("scripts/talker/") && p.ends_with(".vrr_c")).map(str::to_owned).collect();
        for path in paths {
            let voice = path.trim_start_matches("scripts/talker/").trim_end_matches(".vrr_c").to_owned();
            if matches!(voice.as_str(), "response_rules" | "shared" | "coopvoice") || voice.ends_with("_coop") {
                continue;
            }
            match cs2_audio::player::read_data(vpk, &path) {
                Ok(data) => {
                    talker.files.extend(data.array("m_SoundEventScripts").iter().filter_map(Value::as_str).map(str::to_owned));
                    talker.voices.insert(voice, concepts(&data));
                }
                Err(e) => log::warn!("CS2 sounds: {e}"),
            }
        }
        talker
    }

    /// Whether `voice` has rules.
    pub(crate) fn has(&self, voice: &str) -> bool {
        self.voices.contains_key(voice)
    }

    /// The events `voice` speaks for `concept` (any case).
    pub(crate) fn events(&self, voice: &str, concept: &str) -> Option<&[String]> {
        self.voices.get(voice)?.get(&concept.to_ascii_lowercase()).map(Vec::as_slice).filter(|e| !e.is_empty())
    }
}

/// A voice file's concepts and their events: each concept (its rule's `TLK_` requirement)
/// with the group of the fewest requirements, its responses followed into the groups they
/// point to.
fn concepts(data: &Value) -> HashMap<String, Vec<String>> {
    let groups: HashMap<&str, Vec<(&str, &str)>> = data
        .array("m_ResponseGroups")
        .iter()
        .filter_map(|g| Some((g.str("m_name")?, g.array("m_responses").iter().filter_map(|r| Some((r.str("m_type")?, r.str("m_value")?))).collect())))
        .collect();
    let mut chosen: HashMap<String, (usize, &str)> = HashMap::new();
    for g in data.array("m_ResponseGroups") {
        let (Some(name), Some(rule)) = (g.str("m_name"), g.get("m_pEmbeddedRule")) else { continue };
        let requirements: Vec<&str> = rule.array("m_Requirements").iter().filter_map(Value::as_str).collect();
        let Some(concept) = requirements.iter().find_map(|r| r.strip_prefix("TLK_")) else { continue };
        let entry = chosen.entry(concept.to_ascii_lowercase()).or_insert((usize::MAX, name));
        if requirements.len() < entry.0 {
            *entry = (requirements.len(), name);
        }
    }
    chosen.into_iter().map(|(concept, (_, group))| (concept, expand(&groups, group, 0))).collect()
}

/// The events of `group`: its `SPEAK`s, and those of the groups its `RESPONSE`s name.
fn expand(groups: &HashMap<&str, Vec<(&str, &str)>>, group: &str, depth: usize) -> Vec<String> {
    let Some(responses) = groups.get(group) else { return Vec::new() };
    responses
        .iter()
        .flat_map(|&(kind, value)| match kind {
            "SPEAK" => vec![value.to_owned()],
            "RESPONSE" if depth < MAX_DEPTH => expand(groups, value, depth + 1),
            _ => Vec::new(),
        })
        .collect()
}
