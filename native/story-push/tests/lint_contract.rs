use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

const GOOD_STORY: &str =
    "As a billing admin, I want invoices exported, so that I can reconcile them.";
const GOOD_AC: &str = "- [ ] Given an invoice, when I export, then a CSV row is written.";

struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "story-lint-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn write(&self, relative: &str, text: &str) -> &Self {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        self
    }
    fn story(&self, id: &str, frontmatter: &str, sections: &[(&str, &str)]) -> &Self {
        let body: String = sections
            .iter()
            .map(|(name, text)| format!("\n## {name}\n{text}\n"))
            .collect();
        self.write(
            &format!("backlog/{id}.md"),
            &format!("---\nid: {id}\n{frontmatter}\n---\n{body}"),
        )
    }
    fn files(&self) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
        fn walk(dir: &Path, into: &mut BTreeMap<PathBuf, (u32, Vec<u8>)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let meta = fs::symlink_metadata(&path).unwrap();
                let mode = meta.permissions().mode();
                if meta.file_type().is_symlink() {
                    let target = fs::read_link(&path).unwrap();
                    into.insert(path, (mode, target.into_os_string().into_encoded_bytes()));
                } else if meta.is_dir() {
                    into.insert(path.clone(), (mode, Vec::new()));
                    walk(&path, into);
                } else {
                    into.insert(path.clone(), (mode, fs::read(&path).unwrap()));
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(&self.0, &mut files);
        files
    }
    fn run(&self, native: bool, args: &[&str]) -> Output {
        let mut cmd = if native {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_story"));
            cmd.env_clear().env("PATH", "/nonexistent");
            cmd
        } else {
            let mut cmd = Command::new("node");
            cmd.arg(legacy())
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap());
            cmd
        };
        cmd.arg("lint")
            .args(args)
            .env("HOME", &self.0)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
    fn compare(&self, args: &[&str]) -> Output {
        let before = self.files();
        let node = self.run(false, args);
        assert_eq!(before, self.files(), "Node changed files for {args:?}");
        let native = self.run(true, args);
        assert_eq!(before, self.files(), "native changed files for {args:?}");
        assert_eq!(
            String::from_utf8_lossy(&native.stdout),
            String::from_utf8_lossy(&node.stdout),
            "stdout differs for {args:?}; native stderr: {}; node stderr: {}",
            String::from_utf8_lossy(&native.stderr),
            String::from_utf8_lossy(&node.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&native.stderr),
            String::from_utf8_lossy(&node.stderr),
            "stderr differs for {args:?}"
        );
        assert_eq!(
            native.status.code(),
            node.status.code(),
            "exit code differs for {args:?}"
        );
        native
    }
    fn both_forms(&self, args: &[&str], code: i32) -> String {
        let mut plain = String::new();
        for extra in [&[][..], &["--json"][..]] {
            let all: Vec<&str> = args.iter().chain(extra).copied().collect();
            let out = self.compare(&all);
            assert_eq!(out.status.code(), Some(code), "{all:?} exit code");
            if extra.is_empty() {
                plain = String::from_utf8(out.stdout).unwrap();
            }
        }
        plain
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn legacy() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../skills/story-time/scripts/story.mjs")
}

const SCORED: &str = "status: ready\nsize: 3\nvalue: 5\ntime_criticality: 3\nrisk_reduction: 2";

fn every_rule(s: &Sandbox) {
    s.write("model/state/invoice.toml", "name = \"invoice\"\n");
    s.story(
        "ST-001",
        &format!("title: Clean story\n{SCORED}\nstate_machine: model/state/invoice.toml"),
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-002",
        &format!("title:  \n{SCORED}"),
        &[
            ("Story", "Save the cart to the DB."),
            ("Acceptance Criteria", GOOD_AC),
        ],
    );
    s.story(
        "ST-003",
        &format!("title: No benefit\n{SCORED}"),
        &[
            ("Story", "As a shopper, I want to save my cart."),
            ("Acceptance Criteria", GOOD_AC),
        ],
    );
    s.story(
        "ST-004",
        &format!("title: Generic persona\n{SCORED}"),
        &[
            ("Story", "As an end-users, I want x, so that y."),
            ("Acceptance Criteria", GOOD_AC),
        ],
    );
    s.story(
        "ST-005",
        "title: No criteria, unestimated, unscored\nstatus: draft",
        &[("Story", GOOD_STORY)],
    );
    s.story(
        "ST-006",
        &format!("title: Untestable and vague criteria\n{SCORED}"),
        &[
            ("Story", GOOD_STORY),
            (
                "Acceptance Criteria",
                "- [ ] cart is saved\n* [x] Given a, when b, then it is fast\n\
                 - [X] Given the page, when it loads, then it is User Friendly.\n\
                 - [ ]\n- nothing and so on\n  -   [ ]   spaced",
            ),
        ],
    );
    let many: String = (0..9)
        .map(|i| format!("- [ ] Given {i}, when {i}, then {i}\n"))
        .collect();
    s.story(
        "ST-007",
        "title: Too many criteria\nstatus: ready\nsize: 13\nvalue: 1\ntime_criticality: 1",
        &[("Story", GOOD_STORY), ("Acceptance Criteria", &many)],
    );
    s.story(
        "ST-008",
        &format!("title: Large\n{SCORED}\nsize: 8\ndepends_on: [ST-001, ST-404, ST-005, ST-020]"),
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-009",
        "title: Bare spike\nstatus: draft\ntype: spike",
        &[],
    );
    s.story(
        "ST-010",
        "title: Answered spike\nstatus: ready\ntype: spike\ntimebox: 2d",
        &[
            ("Question", "Can we use X?"),
            ("Exit Criteria", "- [ ] Decision recorded quickly"),
        ],
    );
    s.story(
        "ST-011",
        &format!("title: Missing machine\n{SCORED}\nstate_machine: model/state/missing.toml\ndepends_on: [ST-010]"),
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-012",
        "title: One-criterion chore\nstatus: ready\ntype: chore",
        &[("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-013",
        "title: Closed spike\nstatus: done\ntype: spike\ntimebox: 1d",
        &[("Question", "  ")],
    );
    s.story(
        "ST-020",
        "title: Done dependency\nstatus: done\nsize: 1\nvalue: 1\ntime_criticality: 1\nrisk_reduction: 1",
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
}

#[test]
fn every_rule_and_a_clean_story_match_node() {
    let s = Sandbox::new();
    every_rule(&s);
    let plain = s.both_forms(&[], 1);
    for rule in [
        "title.present",
        "statement.format",
        "statement.benefit",
        "statement.persona",
        "ac.present",
        "ac.gherkin",
        "ac.vague",
        "ac.count",
        "size.estimated",
        "size.small",
        "value.scored",
        "independent.deps",
        "spike.timebox",
        "spike.question",
        "spike.unblocks",
        "state_machine.exists",
    ] {
        assert!(
            plain.contains(&format!(" {rule} ")),
            "fixture never triggers {rule}"
        );
    }
    assert!(plain.contains("ST-001  Clean story  READY (0 errors, 0 warnings)"));
}

#[test]
fn per_id_forms_match_node() {
    let s = Sandbox::new();
    every_rule(&s);
    s.both_forms(&["ST-001"], 0);
    s.both_forms(&["ST-012", "ST-020"], 0);
    s.both_forms(&["ST-009", "ST-001"], 1);
    s.both_forms(&["ST-001", "ST-001"], 0);
    s.both_forms(&["ST-999"], 1);
    s.both_forms(&["bad"], 1);
    s.both_forms(&[""], 2);
    s.both_forms(&["bad", ""], 2);
    s.both_forms(&["ST-999", "bad"], 1);
    s.both_forms(&["ST-001", "--unknown", "value"], 0);
    s.both_forms(&["--dir", "elsewhere"], 0);
    s.both_forms(&["--dir", "elsewhere", "ST-001"], 1);
    for args in [&["--dir"][..], &["--config"][..]] {
        let out = s.compare(args);
        assert_eq!(out.status.code(), Some(2), "{args:?} is a usage error");
    }
}

#[test]
fn statement_and_criteria_text_edge_cases_match_node() {
    let s = Sandbox::new();
    for (i, (story, ac)) in [
        ("as THE Admin,I can x,so that y", GOOD_AC),
        (
            "  As an\u{a0}\u{3000}user ,  I need x so that   y.  ",
            GOOD_AC,
        ),
        (
            "As a person, I want x, ſo that y.",
            "- [ ] given A WHEN b Then c",
        ),
        (
            "As a visitor\n, I want\nmulti\nline, so that\nz.",
            "- [ ] Givenx when y then z",
        ),
        (
            "As a Customers, I want x, so that y",
            "- [ ] Given a, when b, thenc",
        ),
        ("As someone, I want x", "- [ ] Given_x, when y, then z\r"),
        (
            "As a\u{feff}user, I want x, so that y.",
            "- [ ] Given é, when b, then it is \u{212A}ind and nice",
        ),
        (
            "TODO: As a <persona>, I want <goal>, so that <benefit>.",
            "- [ ] Given a, when b, then it is easily done, etc",
        ),
        (
            "As an, I want, so that.",
            "- [ ] Given a, when b, then flexible-ish\n-\t[x]\tGiven a, when b, then efficient",
        ),
    ]
    .iter()
    .enumerate()
    {
        s.story(
            &format!("ST-{:03}", i + 1),
            &format!("title: Case {i}\n{SCORED}\ntype: story"),
            &[("Story", story), ("Acceptance Criteria", ac)],
        );
    }
    s.story(
        "ST-050",
        &format!("title: Bug skips statement\n{SCORED}\ntype: bug"),
        &[("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-051",
        &format!("title: Empty type needs statement\n{SCORED}\ntype: \"\""),
        &[("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-052",
        &format!("title: Exit criteria fallback\n{SCORED}"),
        &[("Story", GOOD_STORY), ("Exit Criteria", GOOD_AC)],
    );
    s.story(
        "ST-053",
        &format!("title: Empty AC section wins over Exit Criteria\n{SCORED}"),
        &[
            ("Story", GOOD_STORY),
            ("Acceptance Criteria", ""),
            ("Exit Criteria", GOOD_AC),
        ],
    );
    s.story(
        "ST-054",
        "title: Odd numbers\nstatus: ready\nsize: 12.5\nvalue: \"5\"\ntime_criticality: true\nrisk_reduction: 0",
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-055",
        &format!("title: Two-criterion chore\n{SCORED}\ntype: chore\nsize:"),
        &[("Acceptance Criteria", &format!("{GOOD_AC}\n{GOOD_AC}"))],
    );
    s.story(
        "ST-056",
        &format!("title: Numeric depends_on is ignored\n{SCORED}\ndepends_on: 0"),
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-057",
        &format!("title: Boolean depends_on is ignored\n{SCORED}\ndepends_on: true"),
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.both_forms(&[], 1);
}

#[test]
fn dependency_and_spike_value_shapes_match_node() {
    let s = Sandbox::new();
    s.story(
        "ST-001",
        "title: Spike by string\nstatus: draft\ntype: spike\ntimebox: 1d",
        &[("Question", "Q?")],
    );
    s.story(
        "ST-002",
        "title: Spike by substring\nstatus: refined\ntype: spike\ntimebox: 1d",
        &[("Question", "Q?")],
    );
    s.story(
        "ST-003",
        "title: Archived spike\nstatus: archived\ntype: spike",
        &[],
    );
    s.story(
        "ST-004",
        &format!("title: String depends_on is a substring list\n{SCORED}\ndepends_on: \"\""),
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-005",
        &format!("title: Odd elements\n{SCORED}\ndepends_on: [, 5, [ST-001], ST-003, ST-003]"),
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-006",
        &format!(
            "title: Empty list and falsy machine\n{SCORED}\ndepends_on: []\nstate_machine: \"\""
        ),
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.story(
        "ST-007",
        &format!("title: Directory machine path\n{SCORED}\nstate_machine: model/../model/./state/"),
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    s.write("model/state/x.toml", "");
    s.both_forms(&[], 1);
    s.write(
        "backlog/ST-004.md",
        &format!("---\nid: ST-004\ntitle: Names spikes in a string\n{SCORED}\ndepends_on: \"xST-001, ST-002x\"\n---\n"),
    );
    let out = s.compare(&["ST-001"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "a string depends_on unblocks every spike id it contains"
    );
}

#[test]
fn a_split_parent_keeps_its_estimate_without_a_size_finding() {
    let s = Sandbox::new();
    let scored = "value: 5\ntime_criticality: 3\nrisk_reduction: 2";
    let sections = [("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)];
    s.story(
        "ST-001",
        &format!(
            "title: Split parent\nstatus: split\nsize: 13\n{scored}\nchildren: [ST-002, ST-003]"
        ),
        &sections,
    );
    s.story(
        "ST-002",
        &format!("title: Child five\nstatus: ready\nsize: 5\n{scored}"),
        &sections,
    );
    s.story(
        "ST-003",
        &format!("title: Child eight\nstatus: ready\nsize: 8\n{scored}"),
        &sections,
    );
    s.story(
        "ST-004",
        &format!("title: Unsplit\nstatus: ready\nsize: 13\n{scored}"),
        &sections,
    );
    for (id, children) in [("ST-005", ""), ("ST-006", "\nchildren: []")] {
        s.story(
            id,
            &format!("title: Marked split by hand\nstatus: split\nsize: 13\n{scored}{children}"),
            &sections,
        );
        let hand_split = s.both_forms(&[id], 1);
        assert!(
            hand_split.contains("Size 13 >= 13: too big to finish in a sprint. Split it."),
            "{hand_split}"
        );
    }
    s.both_forms(&["ST-001", "ST-002"], 0);
    let parent = s.both_forms(&["ST-001"], 0);
    assert!(!parent.contains("size.small"), "{parent}");
    let child = s.both_forms(&["ST-003"], 0);
    assert!(
        child.contains(" size.small ") && child.contains("Size 8 is large"),
        "{child}"
    );
    let unsplit = s.both_forms(&["ST-004"], 1);
    assert!(
        unsplit.contains("Size 13 >= 13: too big to finish in a sprint. Split it."),
        "{unsplit}"
    );
}

#[test]
fn values_javascript_cannot_lint_fail_like_node() {
    for (frontmatter, other) in [
        ("title: 5", None),
        ("title: true", None),
        ("title: [a]", None),
        ("title: x\ndepends_on: ST-002", None),
        ("title: x\nstate_machine: 5", None),
        ("title: x\nstate_machine: -0", None),
        ("title: x\nstate_machine: 1.5", None),
        ("title: x\nstate_machine: true", None),
        ("title: x\nstate_machine: [a]", None),
        (
            "title: x\ntype: spike\nstatus: draft",
            Some("title: y\ndepends_on: 7"),
        ),
        (
            "title: x\ntype: spike\nstatus: draft",
            Some("title: y\ndepends_on: false"),
        ),
        (
            "title: x\ntype: spike\nstatus: draft",
            Some("title: y\ndepends_on: [ST-001]\n"),
        ),
    ] {
        let s = Sandbox::new();
        s.story("ST-001", frontmatter, &[("Story", GOOD_STORY)]);
        if let Some(other) = other {
            s.story("ST-002", other, &[]);
        }
        for args in [&[][..], &["ST-001"][..], &["--json"][..]] {
            s.compare(args);
        }
    }
}

#[test]
fn empty_and_malformed_backlogs_match_node() {
    let s = Sandbox::new();
    s.both_forms(&[], 0);
    s.write("backlog/README.md", "# Backlog\n");
    s.both_forms(&[], 0);
    s.write("backlog/ST-001.md", "no frontmatter\n");
    s.both_forms(&[], 1);
    s.both_forms(&["ST-001"], 1);
}

#[test]
fn a_machine_outside_the_root_reads_the_same_whether_it_exists() {
    let s = Sandbox::new();
    let outside = Sandbox::new();
    outside.write("present.toml", "name = \"present\"\n");
    let away = outside.0.file_name().unwrap().to_str().unwrap();
    let abs = outside.0.to_str().unwrap();
    std::os::unix::fs::symlink(&outside.0, s.0.join("away")).unwrap();
    fs::create_dir_all(s.0.join("model")).unwrap();
    std::os::unix::fs::symlink(
        outside.0.join("present.toml"),
        s.0.join("model/present.toml"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        outside.0.join("missing.toml"),
        s.0.join("model/missing.toml"),
    )
    .unwrap();
    let pairs = [
        format!("../{away}/NAME.toml"),
        format!("{abs}/NAME.toml"),
        "away/NAME.toml".to_owned(),
        "model/NAME.toml".to_owned(),
    ];
    for (n, pattern) in pairs.iter().enumerate() {
        for (k, name) in ["present", "missing"].iter().enumerate() {
            s.story(
                &format!("ST-0{}{}", n + 1, k),
                &format!(
                    "title: Outside\n{SCORED}\nstate_machine: {}",
                    pattern.replace("NAME", name)
                ),
                &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
            );
        }
    }
    let out = s.compare(&["--json"]);
    let results: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let findings = |id: &str, path: &str| -> Vec<(String, String, String)> {
        results
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap()["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["rule"].as_str().unwrap().to_owned(),
                    f["severity"].as_str().unwrap().to_owned(),
                    f["message"].as_str().unwrap().replace(path, "PATH"),
                )
            })
            .collect()
    };
    for (n, pattern) in pairs.iter().enumerate() {
        let present = findings(
            &format!("ST-0{}0", n + 1),
            &pattern.replace("NAME", "present"),
        );
        let missing = findings(
            &format!("ST-0{}1", n + 1),
            &pattern.replace("NAME", "missing"),
        );
        assert_eq!(present, missing, "{pattern}");
        assert_eq!(
            present,
            [(
                "state_machine.exists".to_owned(),
                "error".to_owned(),
                "state_machine: PATH is outside the repository (paths are relative to the repo root). Keep the model inside the repository.".to_owned()
            )],
            "{pattern}"
        );
    }
}

/// ST-207: a dependency filed on an unmerged branch (a story-time/<id> proposal) is a warning;
/// an id known on no branch stays an error.
#[test]
fn a_dependency_on_an_unmerged_branch_warns_and_an_unknown_one_errors() {
    let s = Sandbox::new();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(&s.0)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    s.story(
        "ST-001",
        "title: Waits on a proposal\nstatus: draft\ntype: story\nsize: 2\ndepends_on: [ST-002, ST-099]",
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "main"]);
    git(&["checkout", "-q", "-b", "story-time/ST-002"]);
    s.story(
        "ST-002",
        "title: Proposed\nstatus: draft\ntype: story\nsize: 1\ndepends_on: []",
        &[("Story", GOOD_STORY), ("Acceptance Criteria", GOOD_AC)],
    );
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "proposal"]);
    git(&["checkout", "-q", "main"]);
    assert!(!s.0.join("backlog/ST-002.md").exists());

    let out = Command::new(env!("CARGO_BIN_EXE_story"))
        .args(["lint", "ST-001", "--json"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", &s.0)
        .current_dir(&s.0)
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let findings = report[0]["findings"].as_array().unwrap();
    let about = |id: &str| -> Vec<&serde_json::Value> {
        findings
            .iter()
            .filter(|f| f["message"].as_str().unwrap_or_default().contains(id))
            .collect()
    };
    let proposed = about("ST-002");
    assert_eq!(proposed.len(), 1, "{report}");
    assert_eq!(proposed[0]["severity"], "warning", "{report}");
    let unknown = about("ST-099");
    assert_eq!(unknown.len(), 1, "{report}");
    assert_eq!(unknown[0]["severity"], "error", "{report}");
}

/// ST-250: a refined story with `persona:` must name a playbook and give every AC a
/// pasteable verify command. `definitionOfReady` mentioning persona makes both errors.
fn native_lint(s: &Sandbox, id: &str) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_story"))
        .args(["lint", id, "--json"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", &s.0)
        .current_dir(&s.0)
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

fn rules(report: &serde_json::Value) -> Vec<(&str, &str)> {
    report[0]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["rule"].as_str().unwrap(),
                f["severity"].as_str().unwrap(),
            )
        })
        .collect()
}

fn persona_fixture(s: &Sandbox, id: &str, persona: Option<&str>, sections: &[(&str, &str)]) {
    let persona = persona.map(|p| format!("persona: {p}\n")).unwrap_or_default();
    s.story(
        id,
        &format!("title: Agent-verifiable\n{SCORED}\n{persona}"),
        sections,
    );
}

#[test]
fn persona_playbook_and_ac_verify_warn_on_a_refined_story() {
    let s = Sandbox::new();
    persona_fixture(
        &s,
        "ST-001",
        Some("billing admin"),
        &[
            ("Story", GOOD_STORY),
            (
                "Acceptance Criteria",
                "- [ ] Given an invoice, when I export, then a CSV row is written.\n  verify: `cargo test --locked --test export_contract`\n- [ ] Given a timeout, when I export, then I see an error.",
            ),
            (
                "Persona",
                "- Who: billing admin\n- Sign in as: N/A\n- Playbook: TODO\n- Success: TODO",
            ),
        ],
    );
    let report = native_lint(&s, "ST-001");
    let found = rules(&report);
    assert!(found.contains(&("persona.playbook", "warning")), "{report}");
    assert!(found.contains(&("ac.verify", "warning")), "{report}");
}

#[test]
fn a_playbook_reference_or_derive_and_verify_on_each_ac_are_ready() {
    for (n, (playbook, second)) in [
        ("docs/runbooks/export.md", "(test: `cargo test --test export_contract`)"),
        ("derive", "verify: `cargo test --locked`"),
        ("N/A", "verify: `cargo test --locked`"),
    ]
    .iter()
    .enumerate()
    {
        let s = Sandbox::new();
        let persona = format!(
            "- Who: billing admin\n- Sign in as: N/A\n- Playbook: {playbook}\n- Success: CSV downloads"
        );
        let criteria = format!(
            "- [ ] Given an invoice, when I export, then a CSV row is written.\n  verify: `cargo test --locked`\n- [ ] Given a timeout, when I export, then I see an error. {second}"
        );
        persona_fixture(
            &s,
            "ST-001",
            Some("billing admin"),
            &[
                ("Story", GOOD_STORY),
                ("Acceptance Criteria", &criteria),
                ("Persona", &persona),
            ],
        );
        let report = native_lint(&s, "ST-001");
        let found = rules(&report);
        assert!(
            !found.iter().any(|(rule, _)| matches!(*rule, "persona.playbook" | "ac.verify")),
            "case {n}: {report}"
        );
    }
}

#[test]
fn persona_lint_skips_drafts_spikes_and_stories_without_a_persona_field() {
    let cases = [
        ("ST-001", "status: draft\ntype: story\npersona: billing admin\nsize: 3\nvalue: 5\ntime_criticality: 3\nrisk_reduction: 2"),
        ("ST-002", "status: ready\ntype: spike\npersona: billing admin\ntimebox: 1d"),
        ("ST-003", SCORED),
    ];
    for (id, frontmatter) in cases {
        let s = Sandbox::new();
        s.story(
            id,
            &format!("title: Skipped\n{frontmatter}"),
            &[
                ("Story", GOOD_STORY),
                ("Acceptance Criteria", GOOD_AC),
            ],
        );
        let report = native_lint(&s, id);
        let found = rules(&report);
        assert!(
            !found.iter().any(|(rule, _)| matches!(*rule, "persona.playbook" | "ac.verify")),
            "{id}: {report}"
        );
    }
}

#[test]
fn definition_of_ready_mentioning_persona_makes_the_new_findings_errors() {
    let s = Sandbox::new();
    s.write(
        ".story-time/settings.json",
        r#"{"tracker":"files","sync":"off","definitionOfReady":["Persona and verify are required"]}"#,
    );
    persona_fixture(
        &s,
        "ST-001",
        Some("billing admin"),
        &[
            ("Story", GOOD_STORY),
            ("Acceptance Criteria", GOOD_AC),
        ],
    );
    let report = native_lint(&s, "ST-001");
    let found = rules(&report);
    assert!(found.contains(&("persona.playbook", "error")), "{report}");
    assert!(found.contains(&("ac.verify", "error")), "{report}");
}
