//! The `toil` key of `.story-time/settings.json`:
//! `{ "threshold": 3, "ledger": "backlog/toil.toml", "table": "backlog/toil.md",
//!    "playbooks": "docs/playbooks", "spikeSeverity": "error" }`. Paths are relative to the
//! project root; `ledger` and `table` default to files in the backlog directory.

use crate::lint::Severity;
use serde_json::Value;

pub(crate) const DEFAULT_THRESHOLD: u64 = 3;
pub(crate) const DEFAULT_PLAYBOOKS: &str = "docs/playbooks";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToilSettings {
    pub(crate) threshold: u64,
    pub(crate) ledger: String,
    pub(crate) table: String,
    pub(crate) playbooks: String,
    pub(crate) spike_severity: Severity,
}

/// Validates the raw `toil` value for `config::parse`, which keeps what it returns.
pub(crate) fn validate(raw: &Value) -> Result<Value, String> {
    const KEYS: [&str; 5] = ["threshold", "ledger", "table", "playbooks", "spikeSeverity"];
    let object = raw
        .as_object()
        .ok_or("toil must be an object such as {\"threshold\": 3}.")?;
    if let Some(key) = object.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!(
            "Unknown toil key \"{key}\". Use one of: {}.",
            KEYS.join(", ")
        ));
    }
    let mut out = serde_json::Map::new();
    if let Some(threshold) = object.get("threshold") {
        let n = threshold.as_f64().filter(|n| n.fract() == 0.0 && *n >= 1.0);
        let Some(n) = n else {
            return Err("toil.threshold must be a positive integer, such as 3.".into());
        };
        out.insert("threshold".into(), Value::from(n as u64));
    }
    for key in ["ledger", "table", "playbooks"] {
        if let Some(value) = object.get(key) {
            let path = value
                .as_str()
                .filter(|p| relative_inside(p))
                .ok_or_else(|| {
                    format!("toil.{key} must be a path relative to the project root, inside it.")
                })?;
            out.insert(key.into(), Value::from(path));
        }
    }
    if let Some(severity) = object.get("spikeSeverity") {
        let severity = severity
            .as_str()
            .filter(|s| ["error", "warning"].contains(s))
            .ok_or("toil.spikeSeverity must be \"error\" or \"warning\".")?;
        out.insert("spikeSeverity".into(), Value::from(severity));
    }
    Ok(Value::Object(out))
}

/// A non-empty relative path with no `..` part, so a ledger never reaches outside the project.
fn relative_inside(path: &str) -> bool {
    let p = std::path::Path::new(path);
    !path.is_empty()
        && p.is_relative()
        && p.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
}

impl ToilSettings {
    /// From settings that `config::parse` validated.
    pub(crate) fn from_settings(settings: &Value) -> Self {
        let toil = &settings["toil"];
        let dir = settings["backlogDir"]
            .as_str()
            .unwrap_or("backlog")
            .trim_end_matches('/');
        let path = |key: &str, default: String| toil[key].as_str().map_or(default, str::to_owned);
        Self {
            threshold: toil["threshold"].as_u64().unwrap_or(DEFAULT_THRESHOLD),
            ledger: path("ledger", format!("{dir}/toil.toml")),
            table: path("table", format!("{dir}/toil.md")),
            playbooks: path("playbooks", DEFAULT_PLAYBOOKS.into()),
            spike_severity: match toil["spikeSeverity"].as_str() {
                Some("warning") => Severity::Warning,
                _ => Severity::Error,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_follow_the_backlog_directory() {
        let settings = ToilSettings::from_settings(&json!({"backlogDir": "stories"}));
        assert_eq!(
            settings,
            ToilSettings {
                threshold: 3,
                ledger: "stories/toil.toml".into(),
                table: "stories/toil.md".into(),
                playbooks: "docs/playbooks".into(),
                spike_severity: Severity::Error,
            }
        );
    }

    #[test]
    fn each_setting_can_be_configured() {
        let toil = validate(&json!({"threshold": 5, "ledger": "ops/toil.toml", "table": "ops/TOIL.md", "playbooks": "ops/runbooks", "spikeSeverity": "warning"})).unwrap();
        let settings = ToilSettings::from_settings(&json!({"backlogDir": "backlog", "toil": toil}));
        assert_eq!(settings.threshold, 5);
        assert_eq!(settings.ledger, "ops/toil.toml");
        assert_eq!(settings.table, "ops/TOIL.md");
        assert_eq!(settings.playbooks, "ops/runbooks");
        assert_eq!(settings.spike_severity, Severity::Warning);
    }

    #[test]
    fn invalid_settings_are_refused_with_the_key() {
        for (raw, key) in [
            (json!({"threshold": 0}), "toil.threshold"),
            (json!({"threshold": 2.5}), "toil.threshold"),
            (json!({"spikeSeverity": "fatal"}), "toil.spikeSeverity"),
            (json!({"ledger": 3}), "toil.ledger"),
            (json!({"ledger": "../outside.toml"}), "toil.ledger"),
            (json!({"ledger": "/etc/toil.toml"}), "toil.ledger"),
            (json!({"owner": "me"}), "owner"),
            (json!("yes"), "toil"),
        ] {
            let error = validate(&raw).unwrap_err();
            assert!(error.contains(key), "{raw}: {error}");
        }
    }
}
