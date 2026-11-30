//! The port the planner's stories come through, and its adapter over the backlog files.

use super::planner::Candidate;
use crate::{lenient_story::Js, list};
use std::{collections::BTreeSet, path::PathBuf};

/// The stories to plan and the ids whose dependency is already met.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Selection {
    pub(crate) candidates: Vec<Candidate>,
    pub(crate) settled: BTreeSet<String>,
}

/// Which stories to plan: the named ids, or every story with status `ready`.
pub(crate) enum Scope {
    Ready,
    Ids(Vec<String>),
}

/// Port: where the planner's stories come from. The CLI and the MCP tool share the file
/// adapter; tests can supply any other.
pub(crate) trait StorySource {
    fn select(&self, scope: &Scope) -> Result<Selection, String>;
}

/// Adapter: the Markdown story files of one backlog directory.
pub(crate) struct BacklogSource {
    pub(crate) dir: PathBuf,
}

const SETTLED: [&str; 3] = ["done", "split", "archived"];

impl StorySource for BacklogSource {
    fn select(&self, scope: &Scope) -> Result<Selection, String> {
        let stories = list::stories(&self.dir, None)?;
        let settled = stories
            .iter()
            .filter(|s| SETTLED.contains(&s.get("status").string().as_str()))
            .map(|s| s.get("id").string())
            .collect();
        let chosen: Vec<&Js> = match scope {
            Scope::Ready => stories
                .iter()
                .filter(|s| *s.get("status") == Js::Str("ready".into()))
                .collect(),
            Scope::Ids(ids) => {
                let mut chosen = Vec::new();
                for id in ids {
                    let story = stories
                        .iter()
                        .find(|s| s.get("id").string() == *id)
                        .ok_or_else(|| format!("no story {id}"))?;
                    if !chosen.iter().any(|c: &&Js| std::ptr::eq(*c, story)) {
                        chosen.push(story);
                    }
                }
                chosen
            }
        };
        Ok(Selection {
            candidates: chosen.into_iter().map(candidate).collect(),
            settled,
        })
    }
}

fn candidate(story: &Js) -> Candidate {
    let points = match story.get("size") {
        Js::Num(n) if n.is_finite() && *n >= 0.0 => Some(*n),
        Js::Str(s) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0),
        _ => None,
    };
    let depends_on = match story.get("depends_on") {
        Js::Arr(ids) => ids
            .iter()
            .filter(|id| !matches!(id, Js::Undefined))
            .map(Js::string)
            .filter(|id| !id.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    let mut areas: BTreeSet<String> = BTreeSet::new();
    if let Js::Str(epic) = story.get("epic") {
        if !epic.trim().is_empty() {
            areas.insert(format!("epic:{}", epic.trim()));
        }
    }
    for (name, text) in story.get("sections").props() {
        if name != "Changelog" {
            areas.extend(paths(&text.string()));
        }
    }
    Candidate {
        id: story.get("id").string(),
        points,
        depends_on,
        areas,
    }
}

/// The file paths a text names in backticks: a token with no space that holds a `/`, or ends in
/// an extension with a letter in it (`mcp.rs`, not `1.5`).
pub(crate) fn paths(text: &str) -> BTreeSet<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .map(str::trim)
        .filter(|t| !t.is_empty() && !t.contains(char::is_whitespace))
        .filter(|t| !t.starts_with('-'))
        .filter(|t| {
            t.contains('/')
                || t.rsplit_once('.').is_some_and(|(stem, ext)| {
                    !stem.is_empty()
                        && (1..=5).contains(&ext.len())
                        && ext.chars().all(|c| c.is_ascii_alphanumeric())
                        && ext.chars().any(|c| c.is_ascii_alphabetic())
                })
        })
        .map(|t| t.trim_start_matches("./").to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::paths;

    #[test]
    fn paths_are_backticked_tokens_that_look_like_files() {
        let found = paths(
            "Edit `src/mcp.rs` and `lib.rs`, run `story pr-plan`, see `1.5`, `--json`, `./a/b`, `ST-1`.",
        );
        let found: Vec<&str> = found.iter().map(String::as_str).collect();
        assert_eq!(found, ["a/b", "lib.rs", "src/mcp.rs"]);
    }
}
