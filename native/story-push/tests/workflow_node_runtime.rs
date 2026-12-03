//! ST-155: every workflow action that ships JavaScript must run on Node.js 24.
//!
//! GitHub forces Node 20 actions onto Node 24 and warns
//! ("Node.js 20 is deprecated"). This test pins the first major of each
//! `actions/*` JavaScript action whose `action.yml` declares `using: node24`,
//! so a workflow that reintroduces an older major fails here before it warns
//! in CI.
use std::{fs, path::PathBuf};

/// First major release of each action that runs on `node24`.
const NODE24_MAJOR: [(&str, u32); 5] = [
    ("actions/checkout", 5),
    ("actions/setup-node", 5),
    ("actions/cache", 5),
    ("actions/upload-artifact", 6),
    ("actions/download-artifact", 7),
];

fn workflows() -> Vec<(String, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
    let mut files: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("yml" | "yaml")
            )
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no workflows under {}", dir.display());
    files
        .into_iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(&path).unwrap())
        })
        .collect()
}

/// Returns every `uses: owner/name@ref` reference in a workflow.
fn uses_refs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let rest = line.trim_start().trim_start_matches("- ").trim_start();
            let value = rest.strip_prefix("uses:")?.trim();
            let value = value
                .split('#')
                .next()
                .unwrap()
                .trim()
                .trim_matches(['\'', '"']);
            let (action, git_ref) = value.split_once('@')?;
            Some((action.to_string(), git_ref.to_string()))
        })
        .collect()
}

fn major(git_ref: &str) -> Option<u32> {
    git_ref.strip_prefix('v')?.split('.').next()?.parse().ok()
}

#[test]
fn uses_refs_reads_list_and_key_forms() {
    let text = "      - uses: actions/checkout@v5\n        uses: actions/cache@v5.0.1 # pinned\n      - run: echo uses: nope\n";
    assert_eq!(
        uses_refs(text),
        vec![
            ("actions/checkout".to_string(), "v5".to_string()),
            ("actions/cache".to_string(), "v5.0.1".to_string()),
        ]
    );
}

#[test]
fn every_javascript_action_runs_on_node24() {
    let mut stale = Vec::new();
    for (file, text) in workflows() {
        for (action, git_ref) in uses_refs(&text) {
            let Some((_, minimum)) = NODE24_MAJOR.iter().find(|(name, _)| *name == action) else {
                continue;
            };
            match major(&git_ref) {
                Some(found) if found >= *minimum => {}
                _ => stale.push(format!("{file}: {action}@{git_ref} (needs v{minimum}+)")),
            }
        }
    }
    assert!(
        stale.is_empty(),
        "actions still on Node.js 20:\n{}",
        stale.join("\n")
    );
}
