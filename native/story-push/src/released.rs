//! `story released --running <sha> [--json]` (ST-232): read-only. Lists the done stories whose
//! delivered commit the running commit contains, so "released" is read from what an environment
//! runs, whichever deploy path put it there. The delivered commit is the `delivered: PR #N (sha)`
//! note the merge hooks write on a story's first done line; containment is `git merge-base
//! --is-ancestor`. A story with no such note, or a sha git cannot find, is unknown, never released.

use crate::{config, lenient_story, list, Failure};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

const USAGE: &str = "Usage: story released --running <commit> [--json]";

/// The PR number and sha from a `delivered: PR #N (sha)` note.
pub(crate) fn delivered(note: &str) -> Option<(u64, String)> {
    let rest = &note[note.find("delivered: PR #")? + "delivered: PR #".len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let pr = digits.parse().ok()?;
    let sha: String = rest[digits.len()..]
        .trim_start()
        .strip_prefix('(')?
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    (sha.len() >= 7).then_some((pr, sha))
}

/// The delivered note on the first `set ... status=done` changelog line.
fn first_done_delivery(changelog: &str) -> Option<(u64, String)> {
    changelog
        .lines()
        .filter_map(|l| l.strip_prefix("- "))
        .find(|l| {
            l.split_once(' ').is_some_and(|(_, rest)| {
                rest.strip_prefix("set ").is_some_and(|r| {
                    r.split(" \u{2014} ")
                        .next()
                        .unwrap_or("")
                        .split(", ")
                        .any(|p| p.trim() == "status=done")
                })
            })
        })
        .and_then(delivered)
}

enum Verdict {
    Released,
    NotReleased,
    Unknown(String),
}

fn git_ok(root: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .is_ok_and(|o| o.status.success())
}

fn resolve(root: &Path, rev: &str) -> Option<String> {
    let out = Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ])
        .current_dir(root)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub fn run(args: &[String]) -> Result<(String, u8), Failure> {
    let flags = config::Flags::parse(args)?;
    let usage = |message: String| Failure {
        code: 2,
        message: format!("{message}\n{USAGE}"),
    };
    let rev = flags
        .value("running")
        .ok_or_else(|| usage("--running is required.".to_owned()))?;
    let loaded = config::load(flags.value("config"))?;
    let settings =
        config::parse(&loaded.raw).map_err(|e| format!("{}: {e}", loaded.path.display()))?;
    let dir = list::backlog_dir(flags.value("dir"), &loaded.root, &settings)?;
    let root = loaded.root.clone();
    let running = resolve(&root, rev).ok_or_else(|| {
        usage(format!(
            "--running {rev} is not a commit in this repository."
        ))
    })?;

    let mut ids: Vec<String> = fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| {
            crate::story_file_id(&e.ok()?.file_name().into_string().ok()?).map(str::to_owned)
        })
        .collect();
    ids.sort();
    let (mut released, mut not_released, mut unknown) = (vec![], vec![], vec![]);
    for id in ids {
        let text = fs::read_to_string(dir.join(format!("{id}.md"))).map_err(|e| e.to_string())?;
        let Ok(parsed) = lenient_story::parse(&text) else {
            continue;
        };
        let parsed = parsed.to_value();
        if parsed["status"].as_str() != Some("done") {
            continue;
        }
        let delivery = first_done_delivery(parsed["sections"]["Changelog"].as_str().unwrap_or(""));
        let verdict = match &delivery {
            None => Verdict::Unknown("no delivered: PR #N (sha) note on its done line".to_owned()),
            Some((_, sha)) => match resolve(&root, sha) {
                None => Verdict::Unknown(format!(
                    "delivered commit {sha} not found in this repository"
                )),
                Some(full) if git_ok(&root, &["merge-base", "--is-ancestor", &full, &running]) => {
                    Verdict::Released
                }
                Some(_) => Verdict::NotReleased,
            },
        };
        let mut entry = json!({"id": id, "pr": delivery.as_ref().map(|d| d.0), "sha": delivery.as_ref().map(|d| d.1.clone())});
        match verdict {
            Verdict::Released => released.push(entry),
            Verdict::NotReleased => not_released.push(entry),
            Verdict::Unknown(reason) => {
                entry["reason"] = Value::String(reason);
                unknown.push(entry);
            }
        }
    }
    let report = json!({"running": running, "released": released, "not_released": not_released, "unknown": unknown});
    let out = if flags.has("json") {
        format!("{}\n", serde_json::to_string_pretty(&report).unwrap())
    } else {
        text(&report)
    };
    Ok((out, 0))
}

fn text(report: &Value) -> String {
    let mut out = format!("running: {}\n", report["running"].as_str().unwrap_or(""));
    for key in ["released", "not_released", "unknown"] {
        let rows = report[key].as_array().map(Vec::as_slice).unwrap_or(&[]);
        out.push_str(&format!("{key}: {}\n", rows.len()));
        for r in rows {
            let pr = r["pr"]
                .as_u64()
                .map(|n| format!(" PR #{n}"))
                .unwrap_or_default();
            let reason = r["reason"]
                .as_str()
                .map(|s| format!(" ({s})"))
                .unwrap_or_default();
            out.push_str(&format!(
                "  {}{pr}{reason}\n",
                r["id"].as_str().unwrap_or("")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivered_reads_pr_and_sha() {
        assert_eq!(
            delivered("accepted \u{2014} delivered: PR #1594 (8a6c1c6)"),
            Some((1594, "8a6c1c6".to_owned()))
        );
        assert_eq!(delivered("delivered: PR #12"), None);
        assert_eq!(delivered("accepted"), None);
    }

    #[test]
    fn only_the_first_done_line_counts() {
        let log = "- 2026-11-20 set status=in-progress \u{2014} delivered: PR #1 (aaaaaaa)\n- 2026-11-21 set status=done \u{2014} delivered: PR #2 (bbbbbbb)\n- 2026-11-22 set status=done \u{2014} delivered: PR #3 (ccccccc)\n";
        assert_eq!(first_done_delivery(log), Some((2, "bbbbbbb".to_owned())));
    }
}
