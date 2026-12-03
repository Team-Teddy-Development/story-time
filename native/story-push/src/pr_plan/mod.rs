//! `story pr-plan [--ids A,B] [--max-points N] [--max-stories N] [--dir D] [--config C]
//! [--json]` (ST-225): suggests how to deliver ready stories in fewer pull requests, as ladders
//! of stacked PRs for dependency chains and bundles of independent stories that share an epic
//! or a file path, so fewer PRs run CI. Advisory and read-only.
//!
//! This module is the composition root: it parses flags, opens the backlog through the
//! [`source::StorySource`] port, runs the pure [`planner`] and renders its plan.

pub(crate) mod planner;
pub(crate) mod source;

use crate::{config, list, metrics::number, Failure};
use planner::{Group, Limits, Plan};
use serde_json::{json, Value};
use source::{BacklogSource, Scope, StorySource};

pub const USAGE: &str =
    "Usage: story pr-plan [--ids A,B] [--max-points N] [--max-stories N] [--json]";

const DEFINITION: &str = "stories joined by depends_on are stacked in dependency order and packed into rungs within the limits; a chain that needs more than one rung is a ladder whose rungs each base on the rung before; independent stories that share an epic or a backticked file path are bundled first-fit within the limits; a story whose dependency is neither settled nor planned waits; an unsized story is never bundled";

pub fn run(args: &[String]) -> Result<String, Failure> {
    let usage = |message: String| Failure {
        code: 2,
        message: format!("{message}\n{USAGE}"),
    };
    let flags = config::Flags::parse(args)?;
    let limits = limits(&flags).map_err(usage)?;
    let scope = match flags.value("ids") {
        Some(raw) => {
            let ids: Vec<String> = raw
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect();
            if ids.is_empty() {
                return Err(usage("--ids names no story".into()));
            }
            Scope::Ids(ids)
        }
        None => Scope::Ready,
    };
    let loaded = config::load(flags.value("config"))?;
    let settings =
        config::parse(&loaded.raw).map_err(|e| format!("{}: {e}", loaded.path.display()))?;
    let dir = list::backlog_dir(flags.value("dir"), &loaded.root, &settings)?;
    let report = report(&BacklogSource { dir }, &scope, &limits)?;
    Ok(if flags.has("json") {
        format!("{}\n", serde_json::to_string_pretty(&report).unwrap())
    } else {
        text(&report)
    })
}

fn limits(flags: &config::Flags) -> Result<Limits, String> {
    let mut limits = Limits::default();
    if let Some(raw) = flags.value("max-points") {
        limits.max_points = raw
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n > 0.0)
            .ok_or_else(|| format!("--max-points must be a positive number: {raw}"))?;
    }
    if let Some(raw) = flags.value("max-stories") {
        limits.max_stories = raw
            .parse::<usize>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("--max-stories must be a positive integer: {raw}"))?;
    }
    Ok(limits)
}

/// The plan of `scope` from `source`, as `--json` prints it.
pub(crate) fn report(
    source: &dyn StorySource,
    scope: &Scope,
    limits: &Limits,
) -> Result<Value, String> {
    let selection = source.select(scope)?;
    let plan = planner::plan(&selection.candidates, &selection.settled, limits);
    Ok(to_json(&plan, limits))
}

fn to_json(plan: &Plan, limits: &Limits) -> Value {
    let mut next = 0usize;
    let groups: Vec<Value> = plan
        .groups
        .iter()
        .map(|group| {
            let kind = match group {
                Group::Ladder(_) => "ladder",
                Group::Bundle(_) => "bundle",
                Group::Single(_) => "single",
            };
            let prs: Vec<Value> = group
                .prs()
                .iter()
                .enumerate()
                .map(|(n, pr)| {
                    next += 1;
                    let base = if n == 0 { Value::Null } else { json!(next - 1) };
                    json!({
                        "pr": next,
                        "ids": pr.ids,
                        "points": pr.points.map_or(Value::Null, number),
                        "base": base,
                        "shared": pr.shared,
                        "reason": pr.reason,
                    })
                })
                .collect();
            json!({"kind": kind, "prs": prs})
        })
        .collect();
    let stories = plan.stories();
    let prs = plan.pull_requests();
    json!({
        "advisory": true,
        "definition": DEFINITION,
        "limits": {"max_points": number(limits.max_points), "max_stories": limits.max_stories},
        "stories": stories,
        "pull_requests": prs,
        "saved": stories - prs,
        "groups": groups,
        "waiting": plan.waiting.iter().map(|w| json!({"id": w.id, "on": w.on})).collect::<Vec<_>>(),
        "unknown": plan.unsized_ids.iter().map(|id| json!({"id": id, "reason": "not sized"})).collect::<Vec<_>>(),
    })
}

fn text(report: &Value) -> String {
    let plain = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    let list = |v: &Value| {
        v.as_array()
            .unwrap()
            .iter()
            .map(plain)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let line = |pr: &Value| {
        let base = match &pr["base"] {
            Value::Null => String::new(),
            base => format!(" (base PR {base})"),
        };
        let points = match &pr["points"] {
            Value::Null => "unsized".to_owned(),
            p => format!("{p} points"),
        };
        format!(
            "PR {}{base}: {} ({points}) - {}",
            pr["pr"],
            list(&pr["ids"]),
            plain(&pr["reason"])
        )
    };
    let mut out = format!(
        "{} stories in {} PRs ({} fewer PR runs). This plan is advisory.\n",
        report["stories"], report["pull_requests"], report["saved"]
    );
    for group in report["groups"].as_array().unwrap() {
        let prs = group["prs"].as_array().unwrap();
        match group["kind"].as_str().unwrap() {
            "ladder" => {
                out += "Ladder:\n";
                for pr in prs {
                    out += &format!("  {}\n", line(pr));
                }
            }
            "bundle" => out += &format!("Bundle: {}\n", line(&prs[0])),
            _ => out += &format!("Single: {}\n", line(&prs[0])),
        }
    }
    for w in report["waiting"].as_array().unwrap() {
        out += &format!("waiting {} on {}\n", plain(&w["id"]), list(&w["on"]));
    }
    for u in report["unknown"].as_array().unwrap() {
        out += &format!("unknown {}: {}\n", plain(&u["id"]), plain(&u["reason"]));
    }
    out
}
