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
