//! ST-232: `story released --running <sha>` lists the done stories the running commit contains.

use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

struct Repo(PathBuf);

impl Repo {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "story-released-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("backlog")).unwrap();
        fs::create_dir_all(path.join(".story-time")).unwrap();
        fs::write(
            path.join(".story-time/settings.json"),
            r#"{"tracker":"files","sync":"off","prefix":"ST","team":{"sprintDays":10,"wipLimit":1}}"#,
        )
        .unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        Self(path)
    }

    /// Commit a code change and return its full sha.
    fn commit(&self, name: &str) -> String {
        fs::write(self.0.join(name), name).unwrap();
        git(&self.0, &["add", "-A"]);
        git(&self.0, &["commit", "-q", "-m", name]);
        git(&self.0, &["rev-parse", "HEAD"])
    }

    fn story(&self, id: &str, status: &str, changelog: &[String]) {
        let log = changelog
            .iter()
            .map(|l| format!("- {l}\n"))
            .collect::<String>();
        fs::write(
            self.0.join("backlog").join(format!("{id}.md")),
            format!(
                "---\nid: {id}\ntitle: {id} title\nstatus: {status}\ntype: story\ncreated: 2026-12-01\nupdated: 2026-12-02\n---\n\n## Story\nAs a user, I want x, so that y.\n\n## Acceptance Criteria\n- [x] Given a, when b, then c.\n\n## Changelog\n- 2026-12-01 created\n{log}"
            ),
        )
        .unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_story"))
            .arg("released")
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }

    fn json(&self, running: &str) -> Value {
        let out = self.run(&["--running", running, "--json"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

fn done(pr: u32, sha: &str) -> String {
    format!(
        "2026-12-02 set status=done \u{2014} accepted with evidence \u{2014} delivered: PR #{pr} ({})",
        &sha[..7]
    )
}

fn ids(report: &Value, key: &str) -> Vec<String> {
    report[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn released_lists_done_stories_the_running_commit_contains() {
    let repo = Repo::new();
    let a = repo.commit("a");
    let b = repo.commit("b");
    let running = b.clone();
    let c = repo.commit("c");
    repo.story("ST-001", "done", &[done(1, &a)]);
    repo.story("ST-002", "done", &[done(2, &b)]);
    repo.story("ST-003", "done", &[done(3, &c)]);
    let r = repo.json(&running);
    assert_eq!(r["running"], running);
    assert_eq!(ids(&r, "released"), ["ST-001", "ST-002"]);
    assert_eq!(r["released"][0]["pr"], 1);
    assert_eq!(r["released"][0]["sha"], &a[..7]);
    assert_eq!(ids(&r, "not_released"), ["ST-003"]);
}

#[test]
fn a_rollback_un_releases_a_story() {
    let repo = Repo::new();
    let a = repo.commit("a");
    let b = repo.commit("b");
    repo.story("ST-001", "done", &[done(1, &a)]);
    repo.story("ST-002", "done", &[done(2, &b)]);
    let r = repo.json(&a);
    assert_eq!(ids(&r, "released"), ["ST-001"]);
    assert_eq!(ids(&r, "not_released"), ["ST-002"]);
}

#[test]
fn a_story_without_a_findable_delivered_commit_is_unknown() {
    let repo = Repo::new();
    let a = repo.commit("a");
    repo.story(
        "ST-001",
        "done",
        &["2026-12-02 set status=done \u{2014} accepted".to_owned()],
    );
    repo.story(
        "ST-002",
        "done",
        &[done(2, "deadbee0000000000000000000000000000000ff")],
    );
    let r = repo.json(&a);
    assert!(ids(&r, "released").is_empty());
    assert_eq!(ids(&r, "unknown"), ["ST-001", "ST-002"]);
    assert!(r["unknown"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("no delivered"));
    assert!(r["unknown"][1]["reason"]
        .as_str()
        .unwrap()
        .contains("not found"));
}

#[test]
fn stories_that_are_not_done_are_left_out_and_nothing_is_written() {
    let repo = Repo::new();
    let a = repo.commit("a");
    repo.story(
        "ST-001",
        "in-progress",
        &["2026-12-02 set status=in-progress".to_owned()],
    );
    repo.story("ST-002", "done", &[done(2, &a)]);
    let before = fs::read_to_string(repo.0.join("backlog/ST-002.md")).unwrap();
    let r = repo.json(&a);
    assert_eq!(ids(&r, "released"), ["ST-002"]);
    assert!(ids(&r, "not_released").is_empty() && ids(&r, "unknown").is_empty());
    assert_eq!(
        fs::read_to_string(repo.0.join("backlog/ST-002.md")).unwrap(),
        before
    );
    assert_eq!(
        git(&repo.0, &["status", "--porcelain", "--", "backlog"]),
        "?? backlog/"
    );
}

#[test]
fn text_output_counts_each_group() {
    let repo = Repo::new();
    let a = repo.commit("a");
    repo.story("ST-001", "done", &[done(1, &a)]);
    let out = repo.run(&["--running", &a]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("released: 1"), "{text}");
    assert!(text.contains("ST-001"), "{text}");
}

#[test]
fn a_missing_or_unresolvable_running_commit_is_a_usage_error() {
    let repo = Repo::new();
    repo.commit("a");
    for args in [vec![], vec!["--running", "not-a-commit"]] {
        let out = repo.run(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Usage: story released"),
            "{args:?}"
        );
    }
}

// ST-246: `--unaccepted` lists unfinished stories whose code the running commit already contains.

impl Repo {
    /// Commit a change with a full message and return its full sha.
    fn commit_msg(&self, name: &str, message: &str) -> String {
        fs::write(self.0.join(name), name).unwrap();
        git(&self.0, &["add", "-A"]);
        git(&self.0, &["commit", "-q", "-m", message]);
        git(&self.0, &["rev-parse", "HEAD"])
    }

    fn card(&self, id: &str, status: &str, criteria: &[bool]) {
        let boxes = criteria
            .iter()
            .map(|t| {
                format!(
                    "- [{}] Given a, when b, then c.\n",
                    if *t { "x" } else { " " }
                )
            })
            .collect::<String>();
        fs::write(
            self.0.join("backlog").join(format!("{id}.md")),
            format!(
                "---\nid: {id}\ntitle: {id} title\nstatus: {status}\ntype: story\ncreated: 2026-12-01\nupdated: 2026-12-02\n---\n\n## Story\nAs a user, I want x, so that y.\n\n## Acceptance Criteria\n{boxes}\n## Changelog\n- 2026-12-01 created\n"
            ),
        )
        .unwrap();
    }

    fn unaccepted(&self, running: &str) -> Value {
        let out = self.run(&["--running", running, "--unaccepted", "--json"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

#[test]
fn unaccepted_lists_an_unfinished_story_with_running_code() {
    let repo = Repo::new();
    let a = repo.commit_msg("a", "ST-001: build the thing (#7)");
    let b = repo.commit_msg(
        "b",
        "Merge pull request #9 from example-org/story-time/ST-001\n\nSecond part",
    );
    repo.card("ST-001", "in-progress", &[true, false]);
    let r = repo.unaccepted(&b);
    assert_eq!(ids(&r, "unaccepted"), ["ST-001"]);
    let row = &r["unaccepted"][0];
    assert_eq!(row["status"], "in-progress");
    assert_eq!(row["criteria"]["ticked"], 1);
    assert_eq!(row["criteria"]["total"], 2);
    let commits = row["commits"].as_array().unwrap();
    let shas: Vec<&str> = commits.iter().map(|c| c["sha"].as_str().unwrap()).collect();
    assert_eq!(shas, [&b[..7], &a[..7]]);
    assert_eq!(commits[0]["pr"], 9);
    assert_eq!(commits[1]["pr"], 7);
}

#[test]
fn unaccepted_leaves_out_stories_whose_code_is_not_running() {
    let repo = Repo::new();
    let a = repo.commit_msg("a", "chore: unrelated");
    repo.commit_msg("b", "ST-001: merged after the running commit (#8)");
    repo.card("ST-001", "in-progress", &[false]);
    repo.card("ST-002", "ready", &[false]);
    let r = repo.unaccepted(&a);
    assert!(ids(&r, "unaccepted").is_empty());
}

#[test]
fn unaccepted_matches_an_id_only_as_a_whole_token() {
    let repo = Repo::new();
    let a = repo.commit_msg("a", "ST-24: a shorter id (#1)");
    repo.card("ST-246", "in-progress", &[false]);
    repo.card("ST-24", "draft", &[]);
    let r = repo.unaccepted(&a);
    assert_eq!(ids(&r, "unaccepted"), ["ST-24"]);
}

#[test]
fn unaccepted_never_lists_done_split_or_archived_stories() {
    let repo = Repo::new();
    let a = repo.commit_msg("a", "ST-001 ST-002 ST-003 ST-004 (#3)");
    repo.story("ST-001", "done", &[done(3, &a)]);
    repo.card("ST-002", "split", &[]);
    repo.card("ST-003", "archived", &[]);
    repo.card("ST-004", "refined", &[]);
    let r = repo.unaccepted(&a);
    assert_eq!(ids(&r, "unaccepted"), ["ST-004"]);
    assert_eq!(ids(&r, "released"), ["ST-001"]);
}

#[test]
fn without_the_flag_the_report_keeps_the_st_232_keys() {
    let repo = Repo::new();
    let a = repo.commit_msg("a", "ST-001: x (#1)");
    repo.card("ST-001", "in-progress", &[false]);
    let r = repo.json(&a);
    let mut keys: Vec<&String> = r.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["not_released", "released", "running", "unknown"]);
}

#[test]
fn unaccepted_text_counts_and_writes_nothing() {
    let repo = Repo::new();
    let a = repo.commit_msg("a", "ST-001: x (#1)");
    repo.card("ST-001", "in-progress", &[true, true]);
    let before = fs::read_to_string(repo.0.join("backlog/ST-001.md")).unwrap();
    let out = repo.run(&["--running", &a, "--unaccepted"]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("unaccepted: 1"), "{text}");
    assert!(
        text.contains("ST-001 in-progress 2/2 criteria PR #1"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(repo.0.join("backlog/ST-001.md")).unwrap(),
        before
    );
}
