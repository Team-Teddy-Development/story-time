//! `story released --running <sha> [--json]` (ST-232): read-only. Lists the done stories whose
//! delivered commit the running commit contains, so "released" is read from what an environment
//! runs, whichever deploy path put it there. The delivered commit is the `delivered: PR #N (sha)`
//! note the merge hooks write on a story's first done line; containment is `git merge-base
//! --is-ancestor`. A story with no such note, or a sha git cannot find, is unknown, never released.
//!
//! `--unaccepted` (ST-246) adds the stories that are not done, split or archived but whose ID a
//! commit message in the running commit's history names: code that runs while nobody has accepted
//! it. It reads only; acceptance stays with story-accept.

use crate::{config, lenient_story, list, Failure};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

const USAGE: &str = "Usage: story released --running <commit> [--unaccepted] [--json]";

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
    let mut unfinished: Vec<Unfinished> = vec![];
    for id in ids {
        let text = fs::read_to_string(dir.join(format!("{id}.md"))).map_err(|e| e.to_string())?;
        let Ok(parsed) = lenient_story::parse(&text) else {
            continue;
        };
        let parsed = parsed.to_value();
        let status = parsed["status"].as_str().unwrap_or("");
        if status != "done" {
            if !CLOSED.contains(&status) {
                unfinished.push(Unfinished::from_card(&id, status, &parsed));
            }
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
    let mut report = json!({"running": running, "released": released, "not_released": not_released, "unknown": unknown});
    if flags.has("unaccepted") {
        let history = history(&root, &running)?;
        report["unaccepted"] = Value::Array(unaccepted(&unfinished, &history));
    }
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
    if let Some(rows) = report["unaccepted"].as_array() {
        out.push_str(&format!("unaccepted: {}\n", rows.len()));
        for r in rows {
            let prs: Vec<String> = r["commits"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter_map(|c| c["pr"].as_u64().map(|n| format!("PR #{n}")))
                .collect();
            out.push_str(&format!(
                "  {} {} {}/{} criteria{}\n",
                r["id"].as_str().unwrap_or(""),
                r["status"].as_str().unwrap_or(""),
                r["criteria"]["ticked"],
                r["criteria"]["total"],
                if prs.is_empty() {
                    String::new()
                } else {
                    format!(" {}", prs.join(", "))
                }
            ));
        }
    }
    out
}

/// Statuses that end a story's acceptance; `--unaccepted` never lists them.
const CLOSED: [&str; 3] = ["done", "split", "archived"];

/// A story that is not finished, with what `--unaccepted` reports about its card.
struct Unfinished {
    id: String,
    status: String,
    ticked: usize,
    total: usize,
}

impl Unfinished {
    fn from_card(id: &str, status: &str, card: &Value) -> Self {
        let criteria = crate::story::acceptance_criteria(card);
        Self {
            id: id.to_owned(),
            status: status.to_owned(),
            ticked: criteria.iter().filter(|c| c["done"] == true).count(),
            total: criteria.len(),
        }
    }
}

/// One commit the running commit contains: its full sha and message.
struct Commit {
    sha: String,
    message: String,
}

/// Every commit the running commit contains, newest first.
fn history(root: &Path, running: &str) -> Result<Vec<Commit>, Failure> {
    let out = Command::new("git")
        .args(["log", "--format=%H%x1f%B%x1e", running])
        .current_dir(root)
        .output()
        .map_err(|_| "git could not start.".to_owned())?;
    if !out.status.success() {
        return Err("git log failed.".to_owned().into());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\u{1e}')
        .filter_map(|record| {
            let (sha, message) = record.trim_start().split_once('\u{1f}')?;
            Some(Commit {
                sha: sha.to_owned(),
                message: message.to_owned(),
            })
        })
        .collect())
}

/// The unfinished stories some contained commit names, each with those commits.
fn unaccepted(stories: &[Unfinished], history: &[Commit]) -> Vec<Value> {
    stories
        .iter()
        .filter_map(|s| {
            let commits: Vec<Value> = history
                .iter()
                .filter(|c| names(&c.message, &s.id))
                .map(|c| json!({"sha": &c.sha[..7], "pr": pr_number(&c.message)}))
                .collect();
            (!commits.is_empty()).then(|| {
                json!({
                    "id": s.id,
                    "status": s.status,
                    "criteria": {"ticked": s.ticked, "total": s.total},
                    "commits": commits,
                })
            })
        })
        .collect()
}

/// Whether `message` names `id` as a whole token: no letter or digit right before or after it.
fn names(message: &str, id: &str) -> bool {
    message.match_indices(id).any(|(at, _)| {
        let before = message[..at].chars().next_back();
        let after = message[at + id.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// The PR number from a squash subject ending `(#N)` or a `Merge pull request #N` subject.
fn pr_number(message: &str) -> Option<u64> {
    let subject = message.lines().next()?.trim_end();
    let digits = if let Some(rest) = subject.strip_prefix("Merge pull request #") {
        rest.split(|c: char| !c.is_ascii_digit()).next()?
    } else {
        subject.strip_suffix(')')?.rsplit_once("(#")?.1
    };
    digits.parse().ok()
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
    fn names_matches_whole_tokens_only() {
        assert!(names("ST-24: x (#1)", "ST-24"));
        assert!(!names("ST-24: x (#1)", "ST-246"));
        assert!(!names("ST-246: x", "ST-24"));
        assert!(names("from example-org/story-time/ST-24", "ST-24"));
        assert!(names("branch ST-24-fix", "ST-24"));
        assert!(!names("XST-24", "ST-24"));
    }

    #[test]
    fn pr_number_reads_squash_and_merge_subjects() {
        assert_eq!(pr_number("ST-244: track (#535)\n\nbody"), Some(535));
        assert_eq!(pr_number("Merge pull request #9 from a/b"), Some(9));
        assert_eq!(pr_number("chore: no pr"), None);
        assert_eq!(pr_number("fix (#abc)"), None);
    }

    #[test]
    fn only_the_first_done_line_counts() {
        let log = "- 2026-11-20 set status=in-progress \u{2014} delivered: PR #1 (aaaaaaa)\n- 2026-11-21 set status=done \u{2014} delivered: PR #2 (bbbbbbb)\n- 2026-11-22 set status=done \u{2014} delivered: PR #3 (ccccccc)\n";
        assert_eq!(first_done_delivery(log), Some((2, "bbbbbbb".to_owned())));
    }
}
