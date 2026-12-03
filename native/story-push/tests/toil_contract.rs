//! ST-242: `story toil`, the toil lint codes, and `story new --type spike --toil`, run through
//! the built binary against a throwaway project.

use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const URL: &str = "https://example.com/example-org/example-repo/pull/1";

struct Project(PathBuf);

impl Project {
    fn new(settings: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "story-toil-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".story-time")).unwrap();
        fs::create_dir_all(root.join("backlog")).unwrap();
        fs::write(root.join(".story-time/settings.json"), settings).unwrap();
        Self(root)
    }
    fn plain() -> Self {
        Self::new(r#"{"prefix": "ST"}"#)
    }
    fn story(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_story"))
            .args(args)
            .current_dir(&self.0)
            .env_remove("STORY_TIME_CONFIG")
            .env_remove("STORY_TIME_PREFIX")
            .env("OTEL_SDK_DISABLED", "true")
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let out = self.story(args);
        assert!(
            out.status.success(),
            "story {args:?} failed: {}{}",
            text(&out.stdout),
            text(&out.stderr)
        );
        text(&out.stdout)
    }
    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(args)).unwrap()
    }
    fn record(&self, task: &str, date: &str, context: &str) -> Value {
        self.json(&[
            "toil",
            "record",
            task,
            "--evidence",
            URL,
            "--date",
            date,
            "--context",
            context,
            "--json",
        ])
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap()
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    /// The toil entry of `story lint --json`: (exit code, rules with their row).
    fn toil_lint(&self) -> (i32, Vec<(String, Value)>) {
        let out = self.story(&["lint", "--json"]);
        let all: Value = serde_json::from_str(&text(&out.stdout)).unwrap();
        let toil = all.as_array().unwrap().iter().find(|e| e["id"] == "toil");
        let rules = toil
            .map(|t| {
                t["findings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| (f["rule"].as_str().unwrap().to_owned(), f["task"].clone()))
                    .collect()
            })
            .unwrap_or_default();
        (out.status.code().unwrap(), rules)
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn ac1_recording_twice_on_the_same_day_and_context_keeps_one_occurrence() {
    let p = Project::plain();
    let first = p.record("renumber-ids", "2026-12-03", "example-org/example-repo");
    let second = p.record("renumber-ids", "2026-12-03", "example-org/example-repo");
    assert_eq!(first["recorded"], "new-row");
    assert_eq!(second["recorded"], "already-recorded");
    assert_eq!(second["task"]["count"], 1);
    let shown = p.json(&["toil", "show", "renumber-ids", "--json"]);
    assert_eq!(shown["task"]["occurrences"].as_array().unwrap().len(), 1);
    assert_eq!(shown["task"]["occurrences"][0]["evidence"], URL);
    assert!(p
        .read("backlog/toil.toml")
        .contains("id = \"renumber-ids\""));
}

#[test]
fn a_dry_run_reports_without_writing() {
    let p = Project::plain();
    let out = p.json(&[
        "toil",
        "record",
        "renumber-ids",
        "--evidence",
        URL,
        "--dry-run",
        "--json",
    ]);
    assert_eq!(out["recorded"], "new-row");
    assert_eq!(out["dryRun"], true);
    assert!(!p.0.join("backlog/toil.toml").exists());
    assert!(!p.0.join("backlog/toil.md").exists());
}

#[test]
fn record_needs_evidence() {
    let p = Project::plain();
    let out = p.story(&["toil", "record", "renumber-ids"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stderr).contains("--evidence"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn ac2_the_third_occurrence_requires_a_spike_until_one_is_linked_or_declined() {
    let p = Project::plain();
    p.record("renumber-ids", "2026-12-01", "a");
    p.record("renumber-ids", "2026-12-02", "a");
    assert_eq!(p.toil_lint(), (0, vec![]));
    let third = p.record("renumber-ids", "2026-12-03", "a");
    assert_eq!(third["needsSpike"], true);
    let (code, rules) = p.toil_lint();
    assert_eq!(
        (code, rules),
        (
            1,
            vec![("toil.spike".to_owned(), Value::from("renumber-ids"))]
        )
    );
    let human = text(&p.story(&["lint"]).stdout);
    assert!(
        human.contains("toil.spike") && human.contains("renumber-ids"),
        "{human}"
    );

    p.ok(&[
        "toil",
        "set",
        "renumber-ids",
        "--no",
        "judgment",
        "--reason",
        "each collision needs a reviewer",
    ]);
    assert_eq!(p.toil_lint(), (0, vec![]));
    p.ok(&["toil", "set", "renumber-ids", "--no", "none"]);
    assert_eq!(
        p.toil_lint().1.len(),
        1,
        "the no stopped holding, so the spike is due again"
    );
    p.ok(&["toil", "set", "renumber-ids", "--spike", "ST-009"]);
    assert_eq!(p.toil_lint(), (0, vec![]));
}

#[test]
fn ac3_a_spike_for_a_toil_row_is_prefilled_and_written_back() {
    let p = Project::plain();
    for day in ["2026-12-01", "2026-12-02", "2026-12-03"] {
        p.record("renumber-ids", day, "a");
    }
    let created = p.json(&["new", "--type", "spike", "--toil", "renumber-ids", "--json"]);
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["toil"], "renumber-ids");
    let question = created["sections"]["Question"].as_str().unwrap();
    assert!(
        question.starts_with("Could") && question.contains("should it be?"),
        "{question}"
    );
    let exits = created["sections"]["Exit Criteria"].as_str().unwrap();
    assert_eq!(
        exits
            .lines()
            .filter(|l| l.starts_with("- [ ] Given"))
            .count(),
        2,
        "{exits}"
    );
    assert!(created["sections"]["Trust Pyramid"]
        .as_str()
        .unwrap()
        .contains("**What**"));
    let shown = p.json(&["toil", "show", "renumber-ids", "--json"]);
    assert_eq!(shown["task"]["spike"], Value::from(id.clone()));
    assert_eq!(p.toil_lint(), (0, vec![]));

    let again = p.json(&["new", "--type", "spike", "--toil", "renumber-ids", "--json"]);
    assert_eq!(
        again["id"],
        Value::from(id.clone()),
        "an open spike is reused, not filed twice"
    );
    let human = p.ok(&["new", "--type", "spike", "--toil", "renumber-ids"]);
    assert_eq!(
        human,
        format!("{id} is already the open spike for the toil row renumber-ids.\n")
    );
    assert_eq!(
        fs::read_dir(p.0.join("backlog"))
            .unwrap()
            .filter(|e| e
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("ST-"))
            .count(),
        1
    );
}

#[test]
fn a_toil_spike_is_accepted_only_once_the_row_names_its_outcome() {
    let p = Project::plain();
    p.record("renumber-ids", "2026-12-01", "a");
    let id = p.json(&["new", "--type", "spike", "--toil", "renumber-ids", "--json"])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    p.ok(&["set", &id, "status=in-progress"]);
    let refused = p.story(&["set", &id, "status=done"]);
    assert!(!refused.status.success());
    assert!(
        text(&refused.stderr).contains("story toil set renumber-ids --story"),
        "{}",
        text(&refused.stderr)
    );
    p.ok(&["toil", "set", "renumber-ids", "--story", "ST-777"]);
    p.ok(&["set", &id, "status=done"]);
}

#[test]
fn ac4_a_closed_row_whose_playbook_exists_is_reported() {
    let p = Project::plain();
    p.record("re-register", "2026-12-01", "a");
    p.write(
        "docs/playbooks/re-register.md",
        "Until re-register is automated, run the generator.\n",
    );
    p.ok(&[
        "toil",
        "set",
        "re-register",
        "--playbook",
        "docs/playbooks/re-register.md",
        "--status",
        "closed",
    ]);
    assert_eq!(
        p.toil_lint(),
        (
            1,
            vec![(
                "toil.closed-with-playbook".to_owned(),
                Value::from("re-register")
            )]
        )
    );
    fs::remove_file(p.0.join("docs/playbooks/re-register.md")).unwrap();
    assert_eq!(p.toil_lint(), (0, vec![]));
}

#[test]
fn ac5_a_playbook_naming_no_row_or_story_is_an_orphan() {
    let p = Project::new(r#"{"prefix": "ST", "toil": {"playbooks": "ops/runbooks"}}"#);
    p.write("ops/runbooks/mystery.md", "# Restart the thing\n");
    p.write("ops/runbooks/known.md", "Deleted by ST-001.\n");
    p.write("backlog/ST-001.md", "---\nid: ST-001\ntitle: Known\nstatus: draft\ntype: story\n---\n\n## Story\nAs a dev, I want x, so that y.\n");
    let (code, rules) = p.toil_lint();
    assert_eq!(
        (code, rules),
        (1, vec![("toil.orphan-playbook".to_owned(), Value::Null)])
    );
}

#[test]
fn ac6_the_threshold_comes_from_settings() {
    let p = Project::new(r#"{"prefix": "ST", "toil": {"threshold": 5}}"#);
    for day in 1..=4 {
        p.record("renumber-ids", &format!("2026-12-0{day}"), "a");
    }
    assert_eq!(p.toil_lint(), (0, vec![]));
    p.record("renumber-ids", "2026-12-05", "a");
    assert_eq!(
        p.toil_lint().1,
        vec![("toil.spike".to_owned(), Value::from("renumber-ids"))]
    );
}

#[test]
fn the_spike_finding_can_be_a_warning() {
    let p = Project::new(r#"{"prefix": "ST", "toil": {"spikeSeverity": "warning"}}"#);
    for day in 1..=3 {
        p.record("renumber-ids", &format!("2026-12-0{day}"), "a");
    }
    assert_eq!(
        p.toil_lint(),
        (
            0,
            vec![("toil.spike".to_owned(), Value::from("renumber-ids"))]
        )
    );
}

#[test]
fn ac7_a_hand_edited_table_fails_until_it_is_rendered_again() {
    let p = Project::plain();
    p.record("renumber-ids", "2026-12-01", "a");
    let table = p.read("backlog/toil.md");
    assert!(
        table.contains("Do not edit by hand") && table.contains("| renumber-ids |"),
        "{table}"
    );
    p.write("backlog/toil.md", &table.replace("| 1 |", "| 0 |"));
    assert_eq!(
        p.toil_lint(),
        (1, vec![("toil.table-drift".to_owned(), Value::Null)])
    );
    p.ok(&["toil", "render"]);
    assert_eq!(p.read("backlog/toil.md"), table);
    assert_eq!(p.toil_lint(), (0, vec![]));
}

#[test]
fn list_sorts_by_count_and_says_how_much_is_still_prose() {
    let p = Project::plain();
    p.record("flip-status", "2026-12-01", "a");
    for day in 1..=2 {
        p.record("renumber-ids", &format!("2026-12-0{day}"), "a");
    }
    p.ok(&["toil", "set", "flip-status", "--layer", "what"]);
    let listed = p.json(&["toil", "list", "--json"]);
    let ids: Vec<&str> = listed["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["renumber-ids", "flip-status"]);
    assert_eq!(listed["summary"]["prose"], 1);
    assert_eq!(listed["summary"]["layers"]["what"], 1);
    let human = p.ok(&["toil", "list"]);
    assert!(human.contains("1 of 2 rows are still prose"), "{human}");
}

#[test]
fn invalid_toil_settings_are_refused() {
    let p = Project::new(r#"{"prefix": "ST", "toil": {"threshold": 0}}"#);
    let out = p.story(&["toil", "list"]);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("toil.threshold"),
        "{}",
        text(&out.stderr)
    );
    let config =
        Project::new(r#"{"prefix": "ST", "toil": {"threshold": 4}}"#).json(&["config", "--json"]);
    assert_eq!(config["toil"]["threshold"], 4);
}

#[test]
fn a_project_without_toil_files_lints_as_before() {
    let p = Project::plain();
    assert_eq!(p.toil_lint(), (0, vec![]));
    let all: Value = serde_json::from_str(&p.ok(&["lint", "--json"])).unwrap();
    assert_eq!(all, Value::Array(vec![]));
}
