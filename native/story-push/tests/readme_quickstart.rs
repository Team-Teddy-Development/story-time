//! ST-181: one onboarding path at the top of README.md. The quickstart names its
//! prerequisites, its required steps and what success looks like; its commands, run as
//! written in a fresh git repository with no tracker credentials, end with `story list`
//! showing the draft story they created; and each of its links opens a README section.
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn readme() -> String {
    fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../README.md")).unwrap()
}

/// The text of `## Quickstart`, up to the next `## ` heading.
fn quickstart(raw: &str) -> &str {
    let start = raw
        .find("\n## Quickstart\n")
        .expect("README has a ## Quickstart section");
    let body = &raw[start + 1..];
    let end = body[3..].find("\n## ").map_or(body.len(), |i| i + 3);
    &body[..end]
}

/// GitHub's anchor for a heading: lowercase, punctuation dropped, spaces to hyphens.
fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

#[test]
fn the_quickstart_comes_first_and_names_prerequisites_steps_and_success() {
    let raw = readme();
    let quick = raw.find("\n## Quickstart\n").expect("## Quickstart");
    let first_other = raw
        .match_indices("\n## ")
        .map(|(i, _)| i)
        .find(|i| *i != quick)
        .unwrap();
    assert!(quick < first_other, "## Quickstart is the first section");
    let text = quickstart(&raw);
    for heading in ["### Prerequisites", "### Steps", "### Success"] {
        assert!(text.contains(heading), "the quickstart has {heading}");
    }
}

#[test]
fn the_quickstart_commands_create_a_draft_that_story_list_shows_without_credentials() {
    let raw = readme();
    let text = quickstart(&raw);
    let mut commands = Vec::new();
    let mut in_block = false;
    for line in text.lines() {
        if line.starts_with("```") {
            in_block = !in_block && line.trim() == "```bash";
            continue;
        }
        if in_block && line.starts_with("story ") {
            commands.push(line.to_owned());
        }
    }
    assert!(
        commands.iter().any(|c| c.starts_with("story new ")),
        "the quickstart creates a story: {commands:?}"
    );
    assert_eq!(
        commands.last().map(String::as_str),
        Some("story list"),
        "the quickstart ends with story list"
    );

    let dir = std::env::temp_dir().join(format!(
        "story-quickstart-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(git.success());
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_story"));
    let path = format!(
        "{}:{}",
        bin.parent().unwrap().display(),
        std::env::var("PATH").unwrap()
    );
    let mut last = String::new();
    for command in &commands {
        let out = Command::new("sh")
            .args(["-c", command])
            .env_clear()
            .env("PATH", &path)
            .env("HOME", &dir)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        last = String::from_utf8_lossy(&out.stdout).into_owned();
    }
    let _ = fs::remove_dir_all(&dir);
    let row = last
        .lines()
        .find(|l| l.starts_with("ST-001"))
        .unwrap_or_else(|| panic!("story list shows ST-001: {last}"));
    assert!(row.contains("draft"), "{row}");
}

#[test]
fn each_quickstart_link_opens_a_readme_section() {
    let raw = readme();
    let anchors: Vec<String> = raw
        .lines()
        .filter_map(|l| {
            l.trim_start_matches('#')
                .strip_prefix(' ')
                .filter(|_| l.starts_with('#'))
        })
        .map(slug)
        .collect();
    let text = quickstart(&raw);
    let links: Vec<&str> = text
        .match_indices("](#")
        .map(|(i, _)| {
            let rest = &text[i + 3..];
            &rest[..rest.find(')').unwrap()]
        })
        .collect();
    for needed in ["installer", "pushing", "mcp"] {
        assert!(
            links.iter().any(|l| l.contains(needed)),
            "the quickstart links a section about {needed}: {links:?}"
        );
    }
    for link in links {
        assert!(
            anchors.iter().any(|a| a == link),
            "#{link} names no README heading"
        );
    }
}
