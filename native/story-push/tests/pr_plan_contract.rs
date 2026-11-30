//! `story pr-plan` (ST-225): the CLI suggests ladders of stacked PRs and bundles of stories
//! from a real backlog, and writes nothing.

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "story-pr-plan-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("backlog")).unwrap();
        fs::create_dir_all(path.join(".story-time")).unwrap();
        fs::write(
            path.join(".story-time/settings.json"),
            json!({"tracker": "files", "sync": "off", "prefix": "ST"}).to_string(),
        )
        .unwrap();
        Self(path)
    }

    fn story(&self, id: &str, status: &str, front: &str, body: &str) -> &Self {
        fs::write(
            self.0.join("backlog").join(format!("{id}.md")),
            format!("---\nid: {id}\ntitle: {id}\nstatus: {status}\ntype: story\n{front}created: 2026-01-02\nupdated: 2026-01-02\n---\n\n## Story\nAs a user, I want {id}. {body}\n\n## Changelog\n- 2026-01-02 created\n"),
        )
        .unwrap();
        self
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_story"))
            .args(args)
            .env_clear()
            .env("PATH", "/nonexistent")
            .env("HOME", &self.0)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }

    fn plan(&self, args: &[&str]) -> Value {
        let mut all = vec!["pr-plan", "--json"];
        all.extend(args);
        let out = self.run(&all);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        fs::read_dir(self.0.join("backlog"))
            .unwrap()
            .map(|e| e.unwrap())
            .map(|e| {
                (
                    e.file_name().into_string().unwrap(),
                    fs::read(e.path()).unwrap(),
                )
            })
            .collect()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn ids(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

/// A backlog with a three-rung chain, two stories that name the same file, one loner, one
/// waiting story, one unsized story, and stories that are not ready.
fn backlog() -> Project {
    let p = Project::new();
    p.story("ST-001", "ready", "size: 5\ndepends_on: []\n", "")
        .story("ST-002", "ready", "size: 5\ndepends_on: [ST-001]\n", "")
        .story("ST-003", "ready", "size: 3\ndepends_on: [ST-002]\n", "")
        .story(
            "ST-004",
            "ready",
            "size: 2\ndepends_on: []\n",
            "Touches `src/report.rs`.",
        )
        .story(
            "ST-005",
            "ready",
            "size: 1\ndepends_on: []\n",
            "Also edits `src/report.rs`.",
        )
        .story(
            "ST-006",
            "ready",
            "size: 2\ndepends_on: []\n",
            "Touches `src/other.rs`.",
        )
        .story("ST-007", "ready", "size: 1\ndepends_on: [ST-010]\n", "")
        .story("ST-008", "ready", "depends_on: []\n", "")
        .story("ST-009", "done", "size: 1\ndepends_on: []\n", "")
        .story("ST-010", "draft", "size: 1\ndepends_on: []\n", "")
        .story(
            "ST-011",
            "ready",
            "size: 1\ndepends_on: [ST-009]\n",
            "Touches `src/other.rs`.",
        );
    p
}

#[test]
fn json_plans_every_ready_story_into_ladders_bundles_and_singles() {
    let p = backlog();
    let plan = p.plan(&[]);
    assert_eq!(plan["advisory"], true);
    assert_eq!(plan["limits"], json!({"max_points": 8, "max_stories": 3}));
    assert_eq!(plan["stories"], 8);
    assert_eq!(plan["pull_requests"], 5);
    assert_eq!(plan["saved"], 3);

    let groups = plan["groups"].as_array().unwrap();
    let kinds: Vec<&str> = groups.iter().map(|g| g["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["ladder", "bundle", "bundle", "single"]);

    let rungs = groups[0]["prs"].as_array().unwrap();
    assert_eq!(ids(&rungs[0]["ids"]), ["ST-001"]);
    assert_eq!(rungs[0]["base"], Value::Null);
    assert_eq!(rungs[0]["pr"], 1);
    assert_eq!(ids(&rungs[1]["ids"]), ["ST-002", "ST-003"]);
    assert_eq!(rungs[1]["base"], 1);
    assert_eq!(rungs[1]["points"], 8);

    let report = &groups[1]["prs"][0];
    assert_eq!(ids(&report["ids"]), ["ST-004", "ST-005"]);
    assert_eq!(report["shared"], json!(["src/report.rs"]));
    assert_eq!(report["points"], 3);
    assert!(report["reason"].as_str().unwrap().contains("src/report.rs"));

    assert_eq!(ids(&groups[2]["prs"][0]["ids"]), ["ST-006", "ST-011"]);

    assert_eq!(ids(&groups[3]["prs"][0]["ids"]), ["ST-008"]);
    assert_eq!(groups[3]["prs"][0]["points"], Value::Null);

    assert_eq!(plan["waiting"], json!([{"id": "ST-007", "on": ["ST-010"]}]));
    assert_eq!(
        plan["unknown"],
        json!([{"id": "ST-008", "reason": "not sized"}])
    );
}

#[test]
fn ids_and_limits_narrow_the_plan() {
    let p = backlog();
    let plan = p.plan(&[
        "--ids",
        "ST-001,ST-002,ST-003",
        "--max-points",
        "20",
        "--max-stories",
        "2",
    ]);
    assert_eq!(plan["limits"], json!({"max_points": 20, "max_stories": 2}));
    assert_eq!(plan["stories"], 3);
    let rungs = plan["groups"][0]["prs"].as_array().unwrap();
    let packed: Vec<Vec<String>> = rungs.iter().map(|r| ids(&r["ids"])).collect();
    assert_eq!(packed, [vec!["ST-001", "ST-002"], vec!["ST-003"]]);
}

#[test]
fn an_unknown_id_or_a_bad_limit_is_a_usage_error() {
    let p = backlog();
    let missing = p.run(&["pr-plan", "--ids", "ST-404"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no story ST-404"));
    let bad = p.run(&["pr-plan", "--max-points", "zero"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("Usage: story pr-plan"));
}

#[test]
fn text_output_names_each_pr_and_the_runs_saved() {
    let p = backlog();
    let out = p.run(&["pr-plan"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("8 stories in 5 PRs (3 fewer PR runs)"),
        "{text}"
    );
    assert!(text.contains("Ladder:"), "{text}");
    assert!(text.contains("PR 2 (base PR 1): ST-002, ST-003"), "{text}");
    assert!(text.contains("Bundle: PR 3: ST-004, ST-005"), "{text}");
    assert!(text.contains("waiting ST-007 on ST-010"), "{text}");
    assert!(text.contains("advisory"), "{text}");
}

#[test]
fn pr_plan_writes_no_file() {
    let p = backlog();
    let before = p.files();
    p.plan(&[]);
    let _ = p.run(&["pr-plan"]);
    assert_eq!(p.files(), before);
}
