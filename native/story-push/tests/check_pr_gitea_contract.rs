//! ST-161: `story check-pr` with `tracker: gitea` reads pull requests and issues from the Gitea
//! API and applies rules 1 to 4 with the same messages and exit codes as on GitHub. Each case
//! runs twice on the same backlog: once with `tracker: github` against the stub `gh`, once with
//! `tracker: gitea` against a fake Gitea 1.21 API, and the two outputs must be equal.
mod common;

use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Command, Output},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const TOKEN: &str = "test-only-gitea-token";

/// How the tracker answers for one issue number.
#[derive(Clone, Copy)]
enum Issue {
    Story,
    Other,
    PullRequest,
    Fails,
    /// No such issue: Gitea answers 404, and `gh api` exits non-zero.
    Missing,
}

/// A fake Gitea API that answers `GET /api/v1/repos/acme/shop/issues/<n>` and logs each path.
struct FakeGitea {
    base: String,
    issues: Arc<Mutex<HashMap<u64, Issue>>>,
    log: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}
impl FakeGitea {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let issues = Arc::new(Mutex::new(HashMap::new()));
        let log = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (i, l, s) = (issues.clone(), log.clone(), stop.clone());
        let handle = thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => serve(stream, &i, &l),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("fake Gitea accept failed: {e}"),
                }
            }
        });
        Self {
            base,
            issues,
            log,
            stop,
            handle: Some(handle),
        }
    }
}
impl Drop for FakeGitea {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            handle.join().unwrap();
        }
    }
}

fn serve(mut stream: TcpStream, issues: &Mutex<HashMap<u64, Issue>>, log: &Mutex<Vec<String>>) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(stream.read(&mut byte).unwrap(), 1);
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    assert!(
        head.to_lowercase()
            .contains(&format!("authorization: token {TOKEN}")),
        "{head}"
    );
    let path = head.lines().next().unwrap().split(' ').nth(1).unwrap();
    log.lock().unwrap().push(path.to_owned());
    let number = path
        .strip_prefix("/api/v1/repos/acme/shop/issues/")
        .and_then(|n| n.parse::<u64>().ok());
    let (status, body) = match number.and_then(|n| issues.lock().unwrap().get(&n).copied()) {
        Some(Issue::Story) => (
            200,
            json!({"number": number, "labels": [{"name": "story"}], "pull_request": null}),
        ),
        Some(Issue::Other) => (
            200,
            json!({"number": number, "labels": [{"name": "docs"}], "pull_request": null}),
        ),
        Some(Issue::PullRequest) => (
            200,
            json!({"number": number, "labels": [{"name": "story"}], "pull_request": {"merged": false}}),
        ),
        Some(Issue::Fails) => (500, json!({"message": "boom"})),
        Some(Issue::Missing) | None => (404, json!({"message": "not found"})),
    };
    let text = body.to_string();
    write!(
        stream,
        "HTTP/1.1 {status} Fake\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    )
    .unwrap();
}

/// One backlog, checked through either tracker.
struct Repo {
    path: PathBuf,
    gitea: FakeGitea,
}
impl Repo {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "story-check-pr-gitea-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join(".story-time")).unwrap();
        fs::create_dir_all(path.join("backlog")).unwrap();
        common::install_stub_gh(&path.join("bin"));
        Self {
            path: path.canonicalize().unwrap(),
            gitea: FakeGitea::start(),
        }
    }
    fn card(&self, id: &str, status: &str, remote: Option<u64>, ticked: &[bool]) {
        let remote = remote.map(|n| format!("remote: {n}\n")).unwrap_or_default();
        let criteria: String = ticked
            .iter()
            .map(|t| {
                format!(
                    "- [{}] Given a, when b, then c\n",
                    if *t { "x" } else { " " }
                )
            })
            .collect();
        fs::write(
            self.path.join(format!("backlog/{id}.md")),
            format!("---\nid: {id}\ntitle: Story {id}\nstatus: {status}\ntype: story\n{remote}---\n\n## Story\nAs a user, I want it.\n\n## Acceptance Criteria\n{criteria}"),
        )
        .unwrap();
    }
    /// The same answer for issue `n` on both trackers.
    fn issue(&self, n: u64, issue: Issue) {
        self.gitea.issues.lock().unwrap().insert(n, issue);
        let prefix = format!("api repos/acme/shop/issues/{n} ");
        match issue {
            Issue::Story => common::respond(&self.path, &prefix, 0, "story\n", ""),
            Issue::Other => common::respond(&self.path, &prefix, 0, "docs\n", ""),
            Issue::PullRequest => common::respond(&self.path, &prefix, 0, "PULL_REQUEST\n", ""),
            Issue::Fails => common::respond(&self.path, &prefix, 1, "", "HTTP 500"),
            Issue::Missing => common::respond(&self.path, &prefix, 1, "", "HTTP 404"),
        }
    }
    fn check(&self, tracker: &str, body: &str, mode: &str) -> Output {
        self.run(tracker, &[], body, mode, true)
    }
    /// `check-pr` with `extra` flags. Gitea Actions has no `gh`, so a Gitea run gets a PATH
    /// without the stub, and `token` sets GITEA_TOKEN.
    fn run(&self, tracker: &str, extra: &[&str], body: &str, mode: &str, token: bool) -> Output {
        let (settings, bin) = match tracker {
            "github" => (
                json!({"tracker": "github", "sync": "auto", "github": {"repo": "acme/shop"}}),
                self.path.join("bin"),
            ),
            _ => (
                json!({"tracker": "gitea", "sync": "auto", "gitea": {"baseUrl": self.gitea.base, "owner": "acme", "repo": "shop"}}),
                self.path.join("no-gh"),
            ),
        };
        fs::write(
            self.path.join(".story-time/settings.json"),
            settings.to_string(),
        )
        .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_story"));
        command
            .arg("check-pr")
            .args(extra)
            .env_clear()
            .env("PATH", common::path_with_git(&bin))
            .env("HOME", &self.path)
            .env("PR_BODY", body)
            .env("REPO", "acme/shop")
            .env("STORY_ACCEPTANCE", mode)
            .current_dir(&self.path);
        if token {
            command.env("GITEA_TOKEN", TOKEN);
        }
        command.output().unwrap()
    }
    /// Runs `body` on both trackers, requires equal stdout, stderr and exit code, and returns
    /// the Gitea output.
    fn same(&self, body: &str, mode: &str) -> Output {
        let github = self.check("github", body, mode);
        let gitea = self.check("gitea", body, mode);
        let show = |o: &Output| {
            format!(
                "exit {:?}\nstdout {}\nstderr {}",
                o.status.code(),
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
        };
        assert_eq!(show(&gitea), show(&github), "{body:?} in {mode} mode");
        gitea
    }
    fn gitea_paths(&self) -> Vec<String> {
        self.gitea.log.lock().unwrap().clone()
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn rule_1_link_findings_match_github() {
    let r = Repo::new();
    r.card("ST-001", "done", Some(5), &[true]);
    r.issue(5, Issue::Story);
    r.issue(7, Issue::Other);
    r.issue(8, Issue::PullRequest);
    r.issue(9, Issue::Fails);
    r.issue(404, Issue::Missing);
    let pass = r.same("Stories: ST-001 (#5)\nCloses #5", "fail");
    assert_eq!(pass.status.code(), Some(0));
    assert_eq!(r.gitea_paths(), ["/api/v1/repos/acme/shop/issues/5"]);
    for (body, message) in [
        ("Stories: ST-009", "ST-009: card not found"),
        ("Stories: ST-001 (#7)", "#7: not a story issue"),
        ("Stories: ST-001 (#8)", "#8: is a pull request"),
        ("Stories: ST-001 (#9)", "#9: issue lookup failed"),
        ("Stories: ST-001 (#404)", "#404: issue lookup failed"),
    ] {
        for mode in ["warn", "fail"] {
            let o = r.same(body, mode);
            assert_eq!(o.status.code(), Some(1), "{body}");
            assert!(stderr(&o).contains(message), "{body}: {}", stderr(&o));
        }
    }
    assert!(
        r.gitea_paths()
            .iter()
            .all(|p| p.starts_with("/api/v1/repos/acme/shop/issues/")),
        "{:?}",
        r.gitea_paths()
    );
}

#[test]
fn rules_2_and_3_match_github_in_warn_and_fail_mode() {
    let r = Repo::new();
    r.card("ST-001", "in-progress", Some(5), &[true, false]);
    r.card("ST-002", "done", Some(6), &[true]);
    r.card("ST-003", "done", None, &[true]);
    r.issue(5, Issue::Story);
    r.issue(6, Issue::Story);
    for body in [
        "Stories: ST-001 (#5)",
        "Stories: ST-002 (#5)",
        "Stories: ST-003",
        "Stories: #6",
        "Stories: #5",
        "Stories: ST-001 (#5) (partial)",
    ] {
        let warn = r.same(body, "warn");
        let fail = r.same(body, "fail");
        assert_eq!(warn.status.code(), Some(0), "{body}: {}", stderr(&warn));
        if body.contains("ST-001 (#5)") && !body.contains("partial") {
            assert_eq!(fail.status.code(), Some(1), "{body}");
        }
    }
}

#[test]
fn rule_4_closing_keywords_match_github() {
    let r = Repo::new();
    r.card("ST-001", "done", Some(5), &[true]);
    r.card("ST-002", "in-progress", Some(6), &[false]);
    r.issue(5, Issue::Story);
    r.issue(6, Issue::Story);
    r.issue(7, Issue::Other);
    r.issue(8, Issue::PullRequest);
    r.issue(9, Issue::Fails);
    let covered = r.same(
        "Stories: ST-001 (#5)\nCloses #5\nFixes #7\nCloses #8",
        "fail",
    );
    assert_eq!(covered.status.code(), Some(0), "{}", stderr(&covered));
    let uncovered = r.same("Stories: ST-002 (#6) (partial)\nCloses #6", "fail");
    assert!(stderr(&uncovered).contains("#6 is not covered by a passing reference"));
    let failed = r.same("Stories: ST-001 (#5)\nCloses #9", "warn");
    assert!(stderr(&failed).contains("#9: issue lookup failed"));
}

#[test]
fn json_reports_match_github() {
    let r = Repo::new();
    r.card("ST-001", "in-progress", Some(5), &[false]);
    r.issue(5, Issue::Story);
    r.issue(8, Issue::PullRequest);
    let body = "Stories: ST-001 (#5), #8";
    let report = |tracker: &str| -> Value {
        let o = r.run(tracker, &["--json"], body, "fail", true);
        assert_eq!(o.status.code(), Some(1));
        serde_json::from_slice(&o.stdout).unwrap()
    };
    let github = report("github");
    assert_eq!(report("gitea"), github);
    assert_eq!(github["result"], "fail");
}

#[test]
fn a_missing_gitea_token_is_a_lookup_failure_not_a_crash() {
    let r = Repo::new();
    r.card("ST-001", "done", Some(5), &[true]);
    r.issue(5, Issue::Story);
    let o = r.run("gitea", &[], "Stories: ST-001 (#5)", "warn", false);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("FAIL: #5: issue lookup failed"),
        "{}",
        stderr(&o)
    );
    assert!(r.gitea_paths().is_empty(), "no request without a token");
}
