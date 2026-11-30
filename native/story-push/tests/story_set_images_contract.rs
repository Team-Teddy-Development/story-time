//! ST-219: `story set <id> --image PATH` adds an image to a story that already exists. The image
//! is saved under `<backlogDir>/assets/<ID>/`, numbered after the ones the story has, and linked
//! from its `## Images` section, the same way `story new --image` files one (ST-218).

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

const SETTINGS: &str = r#"{
  "tracker": "github",
  "sync": "ask",
  "backlogDir": "backlog",
  "prefix": "ST",
  "github": { "repo": "example/fixture" }
}
"#;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRpng-body";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIFjpeg-body";
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
const LIMIT: usize = 5 * 1024 * 1024;

struct Fixture {
    base: PathBuf,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "story-set-images-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let root = base.join("project");
        fs::create_dir_all(root.join("backlog")).unwrap();
        fs::create_dir_all(root.join(".story-time")).unwrap();
        fs::write(root.join(".story-time/settings.json"), SETTINGS).unwrap();
        let base = base.canonicalize().unwrap();
        let root = root.canonicalize().unwrap();
        Self { base, root }
    }
    /// A file outside the project, as a user's screenshot is.
    fn outside(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.base.join("inbox").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_owned()
    }
    fn read(&self, relative: &str) -> Vec<u8> {
        fs::read(self.root.join(relative)).unwrap_or_else(|e| panic!("{relative}: {e}"))
    }
    fn text(&self, relative: &str) -> String {
        String::from_utf8(self.read(relative)).unwrap()
    }
    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, into: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    into.insert(path.clone(), Vec::new());
                    walk(&path, into);
                } else {
                    into.insert(path.clone(), fs::read(&path).unwrap());
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(&self.root, &mut files);
        files
    }
    fn story(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_story"))
            .args(args)
            .env_clear()
            .env("PATH", "/nonexistent")
            .env("HOME", &self.base)
            .current_dir(&self.root)
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let output = self.story(args);
        assert!(
            output.status.success(),
            "story {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn changelog(story: &str) -> Vec<&str> {
    story
        .split("## Changelog\n")
        .nth(1)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.starts_with("- "))
        .collect()
}

// AC1
#[test]
fn story_set_image_appends_after_the_images_the_story_already_has() {
    let fixture = Fixture::new();
    let first = fixture.outside("before.png", PNG);
    fixture.ok(&["new", "--title", "Has one image", "--image", &first]);

    let added = fixture.outside("Error Toast.jpeg", JPEG);
    let out = fixture.ok(&["set", "ST-001", "--image", &added]);
    assert_eq!(out, "ST-001 updated.\n");

    assert_eq!(fixture.read("backlog/assets/ST-001/1-before.png"), PNG);
    assert_eq!(
        fixture.read("backlog/assets/ST-001/2-error-toast.jpg"),
        JPEG
    );
    let story = fixture.text("backlog/ST-001.md");
    assert!(
        story.contains(
            "## Images\n\
             ![before](assets/ST-001/1-before.png)\n\
             ![Error Toast](assets/ST-001/2-error-toast.jpg)\n\n## Changelog\n"
        ),
        "{story}"
    );
    let log = changelog(&story);
    assert!(
        log.last()
            .unwrap()
            .ends_with("image added assets/ST-001/2-error-toast.jpg"),
        "{log:?}"
    );
    assert_eq!(
        fs::read(&added).unwrap(),
        JPEG,
        "the source is left in place"
    );
}

// AC1
#[test]
fn story_set_image_creates_the_images_section_before_the_changelog() {
    let fixture = Fixture::new();
    fixture.ok(&["new", "--title", "No image yet", "--ac", "it works"]);
    let shot = fixture.outside("shot.png", PNG);
    fixture.ok(&["set", "ST-001", "--image", &shot, "--image", &shot]);

    assert_eq!(fixture.read("backlog/assets/ST-001/1-shot.png"), PNG);
    assert_eq!(fixture.read("backlog/assets/ST-001/2-shot.png"), PNG);
    let story = fixture.text("backlog/ST-001.md");
    assert!(
        story.contains(
            "## Acceptance Criteria\n- [ ] it works\n\n\
             ## Images\n\
             ![shot](assets/ST-001/1-shot.png)\n\
             ![shot](assets/ST-001/2-shot.png)\n\n## Changelog\n"
        ),
        "{story}"
    );
}

// AC2
#[test]
fn story_set_applies_a_field_change_and_an_image_together() {
    let fixture = Fixture::new();
    fixture.ok(&["new", "--title", "Sized with a picture"]);
    let shot = fixture.outside("legend.png", PNG);
    fixture.ok(&[
        "set",
        "ST-001",
        "size=3",
        "--image",
        &shot,
        "--note",
        "from review",
    ]);

    let story = fixture.text("backlog/ST-001.md");
    assert!(story.contains("\nsize: 3\n"), "{story}");
    assert!(
        story.contains("![legend](assets/ST-001/1-legend.png)"),
        "{story}"
    );
    let log = changelog(&story);
    let tail = &log[log.len() - 2..];
    assert!(tail[0].ends_with("set size=3 — from review"), "{log:?}");
    assert!(
        tail[1].ends_with("image added assets/ST-001/1-legend.png"),
        "{log:?}"
    );
}

// AC2: --json prints the saved story
#[test]
fn story_set_image_json_prints_the_story_with_its_images_section() {
    let fixture = Fixture::new();
    fixture.ok(&["new", "--title", "Json"]);
    let shot = fixture.outside("a.png", PNG);
    let out = fixture.ok(&["set", "ST-001", "--image", &shot, "--json"]);
    let story: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        story["sections"]["Images"], "![a](assets/ST-001/1-a.png)",
        "{story}"
    );
}

// AC3
#[test]
fn story_set_refuses_a_bad_image_and_leaves_the_project_unchanged() {
    let fixture = Fixture::new();
    let png = fixture.outside("ok.png", PNG);
    let mut nine = vec!["new".to_owned(), "--title".into(), "Nine images".into()];
    for _ in 0..9 {
        nine.extend(["--image".to_owned(), png.clone()]);
    }
    fixture.ok(&nine.iter().map(String::as_str).collect::<Vec<_>>());

    let svg = fixture.outside("vector.svg", SVG);
    let renamed_svg = fixture.outside("sneaky.png", SVG);
    let big = fixture.outside("huge.png", &[PNG, &vec![0u8; LIMIT]].concat());
    let cases: Vec<(Vec<String>, &str)> = vec![
        (
            vec!["ST-001".into(), "--image".into(), svg],
            "PNG, JPEG, GIF or WebP",
        ),
        (
            vec![
                "ST-001".into(),
                "size=3".into(),
                "--image".into(),
                renamed_svg,
            ],
            "PNG, JPEG, GIF or WebP",
        ),
        (vec!["ST-001".into(), "--image".into(), big], "5 MiB"),
        (
            vec![
                "ST-001".into(),
                "--image".into(),
                png.clone(),
                "--image".into(),
                png.clone(),
            ],
            "at most 10 images",
        ),
        (
            vec!["ST-404".into(), "--image".into(), png.clone()],
            "Story ST-404 not found.",
        ),
        (
            vec![
                "ST-001".into(),
                "status=nope".into(),
                "--image".into(),
                png.clone(),
            ],
            "Unknown status",
        ),
    ];
    let before = fixture.snapshot();
    for (extra, cause) in cases {
        let mut args = vec!["set".to_owned()];
        args.extend(extra.iter().cloned());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = fixture.story(&refs);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{extra:?} succeeded");
        assert!(stderr.contains(cause), "{extra:?}: {stderr}");
        assert_eq!(fixture.snapshot(), before, "{extra:?} changed the project");
    }
    // The tenth image is still allowed.
    fixture.ok(&["set", "ST-001", "--image", &png]);
    assert_eq!(fixture.read("backlog/assets/ST-001/10-ok.png"), PNG);
}

// AC5
#[test]
fn story_set_with_neither_a_pair_nor_an_image_prints_the_unchanged_usage() {
    let fixture = Fixture::new();
    fixture.ok(&["new", "--title", "Usage"]);
    let output = fixture.story(&["set", "ST-001"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Usage: story set <id> key=value..."),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
