//! `story_velocity`, `story_burndown` and `story_forecast`: the read-only tools of the delivery
//! figures (ST-197), and `story_pr_plan`, the PR ladders and bundles of `story pr-plan` (ST-225). Each one runs the code of its CLI command on the repository's story files
//! and returns that command's JSON, so a tool and its command cannot disagree.

use super::{fail, invalid, strings, with_redactions, Repo, Server, ToolError};
use crate::{burndown, forecast, metrics, pr_plan, sprint, Failure};
use chrono::{NaiveDate, Utc};
use serde_json::{json, Map, Value};
use std::fs;

type Command = fn(&[String]) -> Result<String, Failure>;

/// Runs `command` on the story files of the repository the call names, with the settings and
/// backlog the server resolved for it, and parses the JSON it prints.
fn report(repo: &Repo, command: Command, flags: Vec<(&str, String)>) -> Result<Value, ToolError> {
    let settings = [crate::config::FILE, crate::config::LEGACY_FILE]
        .map(|file| repo.root.path.join(file))
        .into_iter()
        .find(|path| path.exists())
        .unwrap_or_else(|| repo.root.path.join(crate::config::FILE));
    let mut argv = vec![
        "--config".to_owned(),
        settings.to_string_lossy().into_owned(),
        "--dir".to_owned(),
        repo.dir.to_string_lossy().into_owned(),
        "--json".to_owned(),
    ];
    for (flag, value) in flags {
        argv.push(format!("--{flag}"));
        argv.push(value);
    }
    within_limits(repo)?;
    let text = command(&argv).map_err(|failure| {
        let message = repo.strip(&failure.message);
        let first = message.lines().next().unwrap_or_default();
        if failure.code == 2 {
            invalid("", first.to_owned())
        } else if first.starts_with("no story ") {
            fail("story_not_found", first)
        } else {
            fail("report_failed", &message)
        }
    })?;
    serde_json::from_str(&text).map_err(|_| fail("report_failed", "The report is not JSON."))
}

/// The commands read every story file themselves, so each file must first pass what `Repo::bytes`
/// holds every other tool to: it resolves inside the repository and is at most 1 MiB.
fn within_limits(repo: &Repo) -> Result<(), ToolError> {
    let Ok(entries) = fs::read_dir(&repo.dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        if let Some(id) = entry.file_name().to_str().and_then(crate::story_file_id) {
            repo.bytes(id)?;
        }
    }
    Ok(())
}

/// The days a `today` may be from now. A server that takes `today` from a client would otherwise
/// let a date in year 9999 make the forecast walk the whole calendar.
const EARLIEST: (i32, u32, u32) = (2000, 1, 1);
const LATEST: (i32, u32, u32) = (2100, 1, 1);

/// `today` as the call gives it, or the server's UTC date, always checked and always passed on,
/// so that no call reads the zone of the process.
fn today(args: &Map<String, Value>) -> Result<(&'static str, String), ToolError> {
    let day = match text(args, "today") {
        Some(raw) => sprint::parse_date(raw)
            .ok_or_else(|| invalid("/today", "/today is not a YYYY-MM-DD date.".into()))?,
        None => Utc::now().date_naive(),
    };
    let bound = |(y, m, d): (i32, u32, u32)| NaiveDate::from_ymd_opt(y, m, d).unwrap();
    if day < bound(EARLIEST) || day >= bound(LATEST) {
        return Err(invalid("/today", "/today is outside 2000 to 2099.".into()));
    }
    Ok(("today", day.to_string()))
}

fn text<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn given<'a>(args: &'a Map<String, Value>, keys: &[&'a str]) -> Vec<(&'a str, String)> {
    keys.iter()
        .filter_map(|key| Some((*key, text(args, key)?.to_owned())))
        .collect()
}

pub(super) fn story_velocity(
    server: &Server,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let repo = server.open(args)?;
    let all = report(&repo, metrics::run, given(args, &["from", "to"]))?;
    let velocity = all["figures"]
        .as_array()
        .and_then(|figures| figures.iter().find(|f| f["metric"] == "velocity"))
        .cloned()
        .ok_or_else(|| fail("report_failed", "The metrics have no velocity figure."))?;
    Ok(repo.at(velocity))
}

pub(super) fn story_burndown(
    server: &Server,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let repo = server.open(args)?;
    let mut flags = given(args, &["sprint"]);
    flags.push(today(args)?);
    Ok(repo.at(report(&repo, burndown::run_burndown, flags)?))
}

pub(super) fn story_forecast(
    server: &Server,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let repo = server.open(args)?;
    let mut flags = given(args, &["sprint", "epic"]);
    flags.push(today(args)?);
    if let Some(ids) = strings(args, "ids") {
        for id in &ids {
            repo.check_id(id)?;
        }
        flags.push(("ids", ids.join(",")));
    }
    if let Some(seed) = args.get("seed").and_then(Value::as_u64) {
        flags.push(("seed", seed.to_string()));
    }
    Ok(repo.at(report(&repo, forecast::run, flags)?))
}

pub(super) fn story_pr_plan(
    server: &Server,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let repo = server.open(args)?;
    let mut flags = Vec::new();
    if let Some(ids) = strings(args, "ids") {
        for id in &ids {
            repo.check_id(id)?;
        }
        flags.push(("ids", ids.join(",")));
    }
    for (key, flag) in [("max_points", "max-points"), ("max_stories", "max-stories")] {
        if let Some(n) = args.get(key).and_then(Value::as_u64) {
            flags.push((flag, n.to_string()));
        }
    }
    Ok(repo.at(report(&repo, pr_plan::run, flags)?))
}

fn nullable_number() -> Value {
    json!({"type": ["number", "null"]})
}

fn unknown() -> Value {
    json!({"type": "array", "items": {"type": "object", "required": ["id", "reason"]}})
}

pub(super) fn velocity_schema() -> Value {
    let stat = json!({"type": ["object", "string"]});
    with_redactions(json!({
        "type": "object",
        "required": [
            "metric", "value", "units", "window", "source", "definition",
            "closed_sprints", "sprints", "last_3", "last_6", "unknown"
        ],
        "properties": {
            "metric": {"type": "string", "enum": ["velocity"]},
            "value": {"type": ["number", "string"]},
            "units": {"type": "string"},
            "window": {"type": "string"},
            "source": {"type": "string"},
            "definition": {"type": "string"},
            "closed_sprints": {"type": "integer", "minimum": 0},
            "sprints": {"type": "array", "items": {
                "type": "object",
                "required": ["id", "start", "end", "completed_points"],
                "properties": {
                    "id": {"type": "string"},
                    "start": {"type": "string"},
                    "end": {"type": "string"},
                    "completed_points": {"type": "number"},
                }
            }},
            "last_3": stat,
            "last_6": stat,
            "unknown": unknown(),
        }
    }))
}

pub(super) fn burndown_schema() -> Value {
    with_redactions(json!({
        "type": "object",
        "required": [
            "metric", "units", "window", "source", "definition", "sprint", "as_of", "unknown", "rows"
        ],
        "properties": {
            "metric": {"type": "string", "enum": ["burndown"]},
            "units": {"type": "string"},
            "window": {"type": "string"},
            "source": {"type": "string"},
            "definition": {"type": "string"},
            "sprint": {"type": "object", "required": ["id", "start", "end"]},
            "as_of": {"type": "string"},
            "unknown": unknown(),
            "rows": {"type": "array", "items": {
                "type": "object",
                "required": ["day", "scope", "remaining", "ideal", "weekend", "today"],
                "properties": {
                    "day": {"type": "string"},
                    "scope": {"type": "number"},
                    "remaining": nullable_number(),
                    "ideal": {"type": "number"},
                    "weekend": {"type": "boolean"},
                    "today": {"type": "boolean"},
                }
            }},
        }
    }))
}

pub(super) fn forecast_schema() -> Value {
    with_redactions(json!({
        "type": "object",
        "required": [
            "metric", "units", "window", "source", "definition", "target", "today",
            "remaining_points", "sample_source", "sample_count", "runs", "seed", "rows", "unknown"
        ],
        "properties": {
            "metric": {"type": "string", "enum": ["forecast"]},
            "units": {"type": "string"},
            "window": {"type": "string"},
            "source": {"type": "string"},
            "definition": {"type": "string"},
            "target": {"type": "object"},
            "today": {"type": "string"},
            "remaining_points": {"type": "number"},
            "sample_source": {"type": "string"},
            "sample_count": {"type": "integer", "minimum": 0},
            "runs": {"type": "integer", "minimum": 1},
            "seed": {"type": "integer", "minimum": 0},
            "rows": {"type": "array", "items": {
                "type": "object",
                "required": ["percentile", "date"],
                "properties": {
                    "percentile": {"type": "integer"},
                    "date": {"type": "string"},
                    "reason": {"type": "string"},
                }
            }},
            "unknown": unknown(),
        }
    }))
}

pub(super) fn pr_plan_schema() -> Value {
    let ids = json!({"type": "array", "items": {"type": "string"}});
    with_redactions(json!({
        "type": "object",
        "required": [
            "advisory", "definition", "limits", "stories", "pull_requests", "saved", "groups",
            "waiting", "unknown"
        ],
        "properties": {
            "advisory": {"type": "boolean", "enum": [true]},
            "definition": {"type": "string"},
            "limits": {
                "type": "object",
                "required": ["max_points", "max_stories"],
                "properties": {
                    "max_points": {"type": "number"},
                    "max_stories": {"type": "integer", "minimum": 1},
                }
            },
            "stories": {"type": "integer", "minimum": 0},
            "pull_requests": {"type": "integer", "minimum": 0},
            "saved": {"type": "integer", "minimum": 0},
            "groups": {"type": "array", "items": {
                "type": "object",
                "required": ["kind", "prs"],
                "properties": {
                    "kind": {"type": "string", "enum": ["ladder", "bundle", "single"]},
                    "prs": {"type": "array", "items": {
                        "type": "object",
                        "required": ["pr", "ids", "points", "base", "shared", "reason"],
                        "properties": {
                            "pr": {"type": "integer", "minimum": 1},
                            "ids": ids,
                            "points": nullable_number(),
                            "base": {"type": ["integer", "null"]},
                            "shared": ids,
                            "reason": {"type": "string"},
                        }
                    }},
                }
            }},
            "waiting": {"type": "array", "items": {
                "type": "object",
                "required": ["id", "on"],
                "properties": {"id": {"type": "string"}, "on": ids}
            }},
            "unknown": unknown(),
        }
    }))
}
