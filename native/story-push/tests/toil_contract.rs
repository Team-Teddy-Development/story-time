//! ST-237: `story toil` counts routine work done by hand, and `story lint` asks for a spike once
//! the same task reaches the threshold. Each test drives the built `story` binary in a sandbox.

use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const URL: &str = "https://example.test/evidence/1";

struct Sandbox(PathBuf);

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Sandbox {
    fn new(toil: Option<Value>) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "story-toil-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".story-time")).unwrap();
        fs::create_dir_all(dir.join("backlog")).unwrap();
        let mut settings = json!({"tracker": "files", "sync": "off"});
        if let Some(toil) = toil {
            settings["toil"] = toil;
        }
        fs::write(dir.join(".story-time/settings.json"), settings.to_string()).unwrap();
        Self(dir)
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_story"))
            .args(args)
            .env_clear()
            .env("PATH", "/nonexistent")
            .env("HOME", &self.0)
            .current_dir(&self.0)
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn ok(&self, args: &[&str]) -> String {
        let (code, out, err) = self.run(args);
        assert_eq!(code, 0, "story {args:?} failed:\n{out}\n{err}");
        out
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(args)).unwrap()
    }

    fn record(&self, id: &str, date: &str, context: &str) -> Value {
        self.json(&[
            "toil",
            "record",
            id,
            "--evidence",
            URL,
            "--date",
            date,
            "--context",
            context,
            "--json",
        ])
    }

    fn lint(&self) -> (i32, Vec<Value>) {
        let (code, out, err) = self.run(&["lint", "--json"]);
        let all: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{out}{err}"));
        let toil = all
            .iter()
            .find(|entry| entry["id"] == "toil")
            .map(|entry| entry["findings"].as_array().unwrap().clone())
            .unwrap_or_default();
        (code, toil)
    }

    fn rules(&self) -> Vec<String> {
        self.lint()
            .1
            .iter()
            .map(|f| f["rule"].as_str().unwrap().to_owned())
            .collect()
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

#[test]
fn ac1_recording_twice_on_one_day_and_context_counts_once() {
    let s = Sandbox::new(None);
    let first = s.record("renumber-ids", "2026-12-01", "essentials-home");
    assert_eq!(first["action"], "created");
    let again = s.record("renumber-ids", "2026-12-01", "essentials-home");
    assert_eq!(again["action"], "unchanged");
    let shown = s.json(&["toil", "show", "renumber-ids", "--json"]);
    assert_eq!(shown["occurrences"].as_array().unwrap().len(), 1);
    assert_eq!(shown["occurrences"][0]["evidence"], URL);
    assert!(s.path("backlog/toil.toml").exists());
    assert!(s.path("backlog/toil.md").exists());
}

#[test]
fn dry_run_writes_nothing() {
    let s = Sandbox::new(None);
    let out = s.json(&[
        "toil",
        "record",
        "renumber-ids",
        "--evidence",
        URL,
        "--dry-run",
        "--json",
    ]);
    assert_eq!(out["action"], "created");
    assert_eq!(out["dry_run"], true);
    assert!(!s.path("backlog/toil.toml").exists());
}

#[test]
fn ac2_three_occurrences_ask_for_a_spike_until_one_is_linked_or_declined() {
    let s = Sandbox::new(None);
    s.record("renumber-ids", "2026-12-01", "a");
    s.record("renumber-ids", "2026-12-02", "a");
    assert!(!s.rules().contains(&"toil.spike".to_owned()));
    let third = s.record("renumber-ids", "2026-12-02", "b");
    assert_eq!(third["count"], 3);
    assert_eq!(third["spike_required"], true);
    let (code, findings) = s.lint();
    assert_eq!(code, 1);
    let spike = findings.iter().find(|f| f["rule"] == "toil.spike").unwrap();
    assert!(spike["message"].as_str().unwrap().contains("renumber-ids"));

    s.ok(&["toil", "set", "renumber-ids", "--spike", "ST-9"]);
    assert!(!s.rules().contains(&"toil.spike".to_owned()));

    s.ok(&["toil", "set", "renumber-ids", "--spike", ""]);
    assert!(s.rules().contains(&"toil.spike".to_owned()));
    let (code, _, err) = s.run(&["toil", "set", "renumber-ids", "--no", "  "]);
    assert_ne!(code, 0, "a no without a reason is refused");
    assert!(err.contains("reason"), "{err}");
    s.ok(&[
        "toil",
        "set",
        "renumber-ids",
        "--no",
        "the task ends with the migration",
    ]);
    assert!(!s.rules().contains(&"toil.spike".to_owned()));
}

#[test]
fn ac3_a_toil_spike_is_prefilled_and_linked_back() {
    let s = Sandbox::new(None);
    s.record("renumber-ids", "2026-12-01", "a");
    let made = s.json(&[
        "new",
        "--type",
        "spike",
        "--toil",
        "renumber-ids",
        "--title",
        "Spike renumbering",
        "--json",
    ]);
    let id = made["id"].as_str().unwrap();
    let text = fs::read_to_string(s.path(&format!("backlog/{id}.md"))).unwrap();
    assert!(text.contains("toil: renumber-ids"), "{text}");
    let question = text.split("## Question\n").nth(1).unwrap();
    assert!(
        question.starts_with("Could the routine task renumber-ids"),
        "{text}"
    );
    assert!(question.contains("and should it be?"), "{text}");
    let exits = text
        .split("## Exit Criteria\n")
        .nth(1)
        .unwrap()
        .lines()
        .take_while(|l| l.starts_with("- ["))
        .collect::<Vec<_>>();
    assert_eq!(exits.len(), 2, "{text}");
    assert!(exits[0].contains("estimated story"), "{text}");
    assert!(exits[1].contains("\"no\""), "{text}");
    let row = s.json(&["toil", "show", "renumber-ids", "--json"]);
    assert_eq!(row["spike"], id);
    assert!(text.contains("timebox: 1d"), "{text}");
    let (_, out, _) = s.run(&["lint", id, "--json"]);
    let lint: Value = serde_json::from_str(&out).unwrap();
    let rules: Vec<_> = lint[0]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule"].as_str().unwrap().to_owned())
        .collect();
    assert!(!rules.iter().any(|r| r.starts_with("spike.")), "{rules:?}");

    let (code, _, err) = s.run(&[
        "new",
        "--type",
        "spike",
        "--toil",
        "missing-task",
        "--title",
        "x",
    ]);
    assert_ne!(code, 0);
    assert!(err.contains("missing-task"), "{err}");
    let (code, _, err) = s.run(&["new", "--toil", "renumber-ids", "--title", "x"]);
    assert_ne!(code, 0);
    assert!(err.contains("spike"), "{err}");
}

#[test]
fn ac4_a_closed_row_whose_playbook_remains_is_reported() {
    let s = Sandbox::new(None);
    s.record("renumber-ids", "2026-12-01", "a");
    fs::create_dir_all(s.path("docs")).unwrap();
    fs::write(s.path("docs/renumber.md"), "renumber-ids by hand\n").unwrap();
    s.ok(&[
        "toil",
        "set",
        "renumber-ids",
        "--playbook",
        "docs/renumber.md",
        "--closed",
        "true",
    ]);
    assert!(s.rules().contains(&"toil.closed-with-playbook".to_owned()));
    fs::remove_file(s.path("docs/renumber.md")).unwrap();
    assert!(!s.rules().contains(&"toil.closed-with-playbook".to_owned()));
}

#[test]
fn ac5_a_playbook_naming_no_row_or_story_is_an_orphan() {
    let s = Sandbox::new(Some(json!({"playbookDir": "docs/playbooks"})));
    fs::create_dir_all(s.path("docs/playbooks")).unwrap();
    fs::write(
        s.path("docs/playbooks/lonely.md"),
        "Do the thing by hand.\n",
    )
    .unwrap();
    fs::write(
        s.path("docs/playbooks/named.md"),
        "Steps for renumber-ids until it is gone.\n",
    )
    .unwrap();
    s.record("renumber-ids", "2026-12-01", "a");
    let findings = s.lint().1;
    let orphans: Vec<_> = findings
        .iter()
        .filter(|f| f["rule"] == "toil.orphan-playbook")
        .collect();
    assert_eq!(orphans.len(), 1, "{findings:?}");
    assert!(orphans[0]["message"]
        .as_str()
        .unwrap()
        .contains("lonely.md"));

    let made = s.json(&["new", "--title", "Remove the lonely chore", "--json"]);
    let id = made["id"].as_str().unwrap();
    fs::write(
        s.path("docs/playbooks/lonely.md"),
        format!("Do the thing by hand until {id} ships.\n"),
    )
    .unwrap();
    assert!(!s.rules().contains(&"toil.orphan-playbook".to_owned()));
}

#[test]
fn ac6_the_threshold_comes_from_settings() {
    let s = Sandbox::new(Some(json!({"threshold": 5})));
    for day in 1..=4 {
        s.record("renumber-ids", &format!("2026-12-0{day}"), "a");
    }
    assert!(!s.rules().contains(&"toil.spike".to_owned()));
    let fifth = s.record("renumber-ids", "2026-12-05", "a");
    assert_eq!(fifth["threshold"], 5);
    assert!(s.rules().contains(&"toil.spike".to_owned()));
}

#[test]
fn toil_spike_can_be_a_warning() {
    let s = Sandbox::new(Some(json!({"spike": "warning"})));
    for day in 1..=3 {
        s.record("renumber-ids", &format!("2026-12-0{day}"), "a");
    }
    let (code, findings) = s.lint();
    assert_eq!(code, 0);
    assert_eq!(findings[0]["severity"], "warning");
}

#[test]
fn ac7_a_hand_edited_table_fails_the_check_until_regenerated() {
    let s = Sandbox::new(None);
    s.record("renumber-ids", "2026-12-01", "a");
    s.ok(&["toil", "render", "--check"]);
    let table = s.path("backlog/toil.md");
    let text = fs::read_to_string(&table).unwrap();
    assert!(text.contains("| renumber-ids |"), "{text}");
    fs::write(&table, text.replace("renumber-ids", "renamed-by-hand")).unwrap();
    let (code, _, err) = s.run(&["toil", "render", "--check"]);
    assert_eq!(code, 1);
    assert!(err.contains("story toil render"), "{err}");
    assert!(s.rules().contains(&"toil.table-edited".to_owned()));
    s.ok(&["toil", "render"]);
    s.ok(&["toil", "render", "--check"]);
    assert_eq!(fs::read_to_string(&table).unwrap(), text);
}

#[test]
fn ac8_a_done_spike_must_leave_a_removing_story_or_a_no() {
    let s = Sandbox::new(None);
    s.record("renumber-ids", "2026-12-01", "a");
    let made = s.json(&[
        "new",
        "--type",
        "spike",
        "--toil",
        "renumber-ids",
        "--title",
        "Spike it",
        "--json",
    ]);
    let id = made["id"].as_str().unwrap().to_owned();
    let path = s.path(&format!("backlog/{id}.md"));
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("status: draft", "status: done")).unwrap();
    assert!(s.rules().contains(&"toil.spike-unresolved".to_owned()));
    s.ok(&["toil", "set", "renumber-ids", "--removed-by", "ST-50"]);
    assert!(!s.rules().contains(&"toil.spike-unresolved".to_owned()));
}

#[test]
fn list_sorts_by_count_and_reports_how_much_is_still_prose() {
    let s = Sandbox::new(None);
    s.record("flip-status", "2026-12-01", "a");
    s.record("renumber-ids", "2026-12-01", "a");
    s.record("renumber-ids", "2026-12-02", "a");
    s.ok(&["toil", "set", "flip-status", "--layer", "must-check"]);
    let listed = s.json(&["toil", "list", "--json"]);
    let ids: Vec<_> = listed["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["renumber-ids", "flip-status"]);
    assert_eq!(listed["layers"]["how"], 1);
    assert_eq!(listed["layers"]["must-check"], 1);
    assert_eq!(listed["prose"], 1);
    let human = s.ok(&["toil", "list"]);
    assert!(human.contains("1 of 2 rows still prose"), "{human}");
}

#[test]
fn must_is_prose_is_a_warning() {
    let s = Sandbox::new(None);
    s.record("renumber-ids", "2026-12-01", "a");
    s.ok(&["toil", "set", "renumber-ids", "--layer", "must-prose"]);
    let (code, findings) = s.lint();
    assert_eq!(code, 0);
    let f = findings
        .iter()
        .find(|f| f["rule"] == "toil.must-is-prose")
        .unwrap();
    assert_eq!(f["severity"], "warning");
}

#[test]
fn a_backlog_without_toil_lints_as_before() {
    let s = Sandbox::new(None);
    let (code, out, _) = s.run(&["lint", "--json"]);
    assert_eq!(code, 0);
    assert_eq!(out.trim(), "[]");
}

#[test]
fn bad_input_is_refused() {
    let s = Sandbox::new(None);
    let (code, _, err) = s.run(&["toil", "record", "Bad Id", "--evidence", URL]);
    assert_ne!(code, 0);
    assert!(err.contains("task id"), "{err}");
    let (code, _, err) = s.run(&["toil", "record", "renumber-ids"]);
    assert_ne!(code, 0);
    assert!(err.contains("--evidence"), "{err}");
    let (code, _, err) = s.run(&["toil", "show", "nothing-here"]);
    assert_ne!(code, 0);
    assert!(err.contains("nothing-here"), "{err}");
    s.record("renumber-ids", "2026-12-01", "a");
    let (code, _, err) = s.run(&["toil", "set", "renumber-ids", "--layer", "vibes"]);
    assert_ne!(code, 0);
    assert!(err.contains("layer"), "{err}");
}
