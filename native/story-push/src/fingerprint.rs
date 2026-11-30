//! ST-219: the content hash a card records when push syncs it to the tracker.
//!
//! The hash covers what the tracker receives: the card without its push bookkeeping, and the
//! rendered tracker card, so a renderer or settings change also counts as a change. A card whose
//! recorded `tracker_hash` matches is in sync, and push leaves it and its tracker item alone.
use ring::digest::{digest, SHA256};
use serde_json::{json, Map, Value};

/// The frontmatter key that records the hash of the content last sent to the tracker.
pub(crate) const KEY: &str = "tracker_hash";
/// Frontmatter that push itself writes and the tracker never receives.
const BOOKKEEPING: [&str; 4] = ["remote_url", "updated", "pending_create", KEY];
/// Sections that push writes or that the tracker card leaves out of its body.
const BOOKKEEPING_SECTIONS: [&str; 1] = ["Changelog"];

pub(crate) struct Fingerprint<'a> {
    config: &'a Value,
}
impl<'a> Fingerprint<'a> {
    pub(crate) fn new(config: &'a Value) -> Self {
        Self { config }
    }

    /// The hash of the tracker content of `story`.
    pub(crate) fn of(&self, story: &Value) -> Result<String, String> {
        let content = content(story);
        let tracker = self.config["tracker"].as_str().unwrap_or("");
        // A tracker the renderer does not know still hashes the card content alone.
        let card = crate::story::tracker_card(&content, tracker, self.config).ok();
        let canonical =
            canonical(&json!({"v": 1, "tracker": tracker, "story": content, "card": card}));
        let bytes = serde_json::to_vec(&canonical).map_err(|e| e.to_string())?;
        Ok(digest(&SHA256, &bytes).as_ref()[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }

    /// Whether the hash `story` records is the hash of its current tracker content.
    pub(crate) fn in_sync(&self, story: &Value) -> bool {
        recorded(story).is_some_and(|h| self.of(story).is_ok_and(|now| now == h))
    }

    /// `story` with its tracker hash set to the hash of its content.
    pub(crate) fn stamp(&self, story: &Value) -> Result<Value, String> {
        let mut out = story.clone();
        out[KEY] = json!(self.of(story)?);
        Ok(out)
    }
}

/// The hash `story` records, if any.
pub(crate) fn recorded(story: &Value) -> Option<&str> {
    story.get(KEY).and_then(Value::as_str)
}

/// `story` without the fields push writes for its own records.
pub(crate) fn content(story: &Value) -> Value {
    let mut out = story.clone();
    if let Some(meta) = out.as_object_mut() {
        for key in BOOKKEEPING {
            meta.remove(key);
        }
    }
    if let Some(sections) = out.get_mut("sections").and_then(Value::as_object_mut) {
        for name in BOOKKEEPING_SECTIONS {
            sections.remove(name);
        }
    }
    out
}

/// `value` with every object's keys sorted, so the hash does not depend on file order.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = Map::new();
            for key in keys {
                out.insert(key.clone(), canonical(&map[key]));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}
