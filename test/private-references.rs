//! ST-230: Story Time is a generic tool. Its tracked code, tests, workflows and current docs
//! must not name the maintainer's own projects, hosts or network, so a clone carries no tie to
//! one deployment. Deployment-specific values (repositories served, hostnames, registries) are
//! supplied at deploy time, outside this repository.
//!
//! Build and run from the repository root:
//!   rustc --edition=2021 -D warnings --test test/private-references.rs -o /tmp/private-references
//!   /tmp/private-references
//!
//! The built-in denylist is stored as FNV-1a digests, so this file does not itself publish the
//! names it guards against. Operators add plain terms of their own through
//! `STORY_TIME_PRIVATE_TERMS` (comma separated), for example from a CI variable.
//!
//! Design (ports and adapters):
//! - `TrackedFiles` is the port for the files under scan (`GitTrackedFiles` reads `git ls-files`;
//!   tests use `InMemoryFiles`).
//! - `TermPolicy` is the port deciding whether a token is private (`HashedTerms`, `PlainTerms`,
//!   composed by `AnyTerm`).
//! - `Scanner` is the domain service; it depends only on the two ports and an `Allowlist`.

use std::{collections::BTreeMap, path::Path, process::Command};

// ---------------------------------------------------------------------------------------------
// Ports

/// The set of files to scan, by repository-relative path.
pub trait TrackedFiles {
    fn paths(&self) -> Vec<String>;
    /// Text content, or `None` for a binary or unreadable file.
    fn read(&self, path: &str) -> Option<String>;
}

/// Decides whether one normalised token names something private.
pub trait TermPolicy {
    fn is_private(&self, candidate: &str) -> bool;
}

// ---------------------------------------------------------------------------------------------
// Term policies

/// FNV-1a 64. Stable across Rust releases, unlike `DefaultHasher`. Obfuscation, not secrecy.
pub fn fnv1a(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub struct HashedTerms(pub &'static [u64]);

impl TermPolicy for HashedTerms {
    fn is_private(&self, candidate: &str) -> bool {
        self.0.contains(&fnv1a(candidate))
    }
}

pub struct PlainTerms(pub Vec<String>);

impl PlainTerms {
    /// Comma-separated terms; blanks are ignored, case is folded.
    pub fn parse(list: &str) -> Self {
        Self(
            list.split(',')
                .map(|term| term.trim().to_ascii_lowercase())
                .filter(|term| !term.is_empty())
                .collect(),
        )
    }
}

impl TermPolicy for PlainTerms {
    fn is_private(&self, candidate: &str) -> bool {
        self.0.iter().any(|term| term == candidate)
    }
}

pub struct AnyTerm(pub Vec<Box<dyn TermPolicy>>);

impl TermPolicy for AnyTerm {
    fn is_private(&self, candidate: &str) -> bool {
        self.0.iter().any(|policy| policy.is_private(candidate))
    }
}

/// Digests of the maintainer's own project names, hostnames, network addresses and home path
/// segments (lower case). Add one with `fnv1a("term")`.
pub const BUILT_IN: &[u64] = &[
    0x3306_274f_18e4_c089,
    0x1bb0_26b3_fc11_9753,
    0x6e0a_f8d1_1302_2b12,
    0x8ebe_3251_d691_d5f7,
    0x52c4_0e57_ea00_6c3e,
    0xa3b5_2398_b578_6e0c,
    0xe719_6b92_f3d6_ebea,
    0xe719_6692_f3d6_e36b,
    0xa5f2_bae0_1660_06f2,
    0x9e92_7b8e_7cee_3598,
    0x160b_907a_2164_0bc3,
];

// ---------------------------------------------------------------------------------------------
// Tokenising

/// Candidate strings for a token: every contiguous run of its `.`/`-`/`_` separated parts,
/// joined both by `-` and by `.`. So `ci.example.net` yields `example.net` and
/// `acme-cluster-1` yields `acme-cluster`.
pub fn candidates(token: &str) -> Vec<String> {
    let parts: Vec<&str> = token
        .split(['.', '-', '_'])
        .filter(|part| !part.is_empty())
        .collect();
    let mut out = Vec::new();
    for start in 0..parts.len() {
        for end in start + 1..=parts.len() {
            let run = &parts[start..end];
            out.push(run.join("-"));
            if run.len() > 1 {
                out.push(run.join("."));
            }
        }
    }
    out
}

fn tokens(line: &str) -> impl Iterator<Item = String> + '_ {
    line.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .filter(|token| !token.is_empty())
        .map(str::to_ascii_lowercase)
}

// ---------------------------------------------------------------------------------------------
// Allowlist

/// Path prefixes kept as dated history (backlog cards, signed verification evidence). They are
/// scanned by nothing here; shrinking this list is tracked work, growing it needs review.
pub struct Allowlist(pub &'static [&'static str]);

impl Allowlist {
    pub fn covers(&self, path: &str) -> bool {
        self.0.iter().any(|prefix| path.starts_with(prefix))
    }
}

pub const HISTORY: Allowlist = Allowlist(&[
    // Project data: story cards and their changelogs.
    "backlog/",
    // This guard names the paths it skips.
    "test/private-references.rs",
    // Dated evidence and review records, kept as written.
    "docs/acceptance/",
    "docs/adoption-preview/",
    "docs/cartographer/",
    "docs/designs/gap-sweep-review/",
    "docs/designs/hosted-story-mcp-review/",
    "docs/designs/merge-sync-design-review/",
    "docs/gitea-delivery-handoff.md",
    "docs/integration-2026-11-11.md",
    "docs/planning/",
    "docs/rca/",
    "docs/setup-help-gates.md",
    "docs/setup-help-verification.md",
    "docs/spikes/",
    "docs/ST-017-verification.md",
    "docs/verification/",
    // The deployment-specific admission tool and its contract, pending removal.
    "tools/cartographer-preflight/",
    "tests/cartographer_setup.rs",
]);

// ---------------------------------------------------------------------------------------------
// Domain service

#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    pub line: usize,
    pub token: String,
}

pub struct Scanner<'a> {
    pub files: &'a dyn TrackedFiles,
    pub policy: &'a dyn TermPolicy,
    pub allow: &'a Allowlist,
}

impl Scanner<'_> {
    pub fn scan(&self) -> Vec<Finding> {
        let mut findings = Vec::new();
        for path in self.files.paths() {
            // The path itself can name a project (a directory or file name).
            if self.allow.covers(&path) {
                continue;
            }
            if let Some(token) = tokens(&path).find(|t| self.private(t)) {
                findings.push(Finding { path: path.clone(), line: 0, token });
            }
            let Some(text) = self.files.read(&path) else { continue };
            for (index, line) in text.lines().enumerate() {
                if let Some(token) = tokens(line).find(|t| self.private(t)) {
                    findings.push(Finding { path: path.clone(), line: index + 1, token });
                }
            }
        }
        findings
    }

    fn private(&self, token: &str) -> bool {
        candidates(token).iter().any(|c| self.policy.is_private(c))
    }
}

// ---------------------------------------------------------------------------------------------
// Adapters

pub struct GitTrackedFiles<'a>(pub &'a Path);

impl TrackedFiles for GitTrackedFiles<'_> {
    fn paths(&self) -> Vec<String> {
        let output = Command::new("git")
            .args(["ls-files", "-z"])
            .current_dir(self.0)
            .output()
            .expect("git ls-files runs");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .collect()
    }

    fn read(&self, path: &str) -> Option<String> {
        let bytes = std::fs::read(self.0.join(path)).ok()?;
        String::from_utf8(bytes).ok()
    }
}

pub struct InMemoryFiles(pub BTreeMap<String, String>);

impl InMemoryFiles {
    pub fn of(files: &[(&str, &str)]) -> Self {
        Self(files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect())
    }
}

impl TrackedFiles for InMemoryFiles {
    fn paths(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
}

/// The policy used against the repository: the built-in digests plus any operator terms.
pub fn repository_policy() -> AnyTerm {
    let extra = std::env::var("STORY_TIME_PRIVATE_TERMS").unwrap_or_default();
    AnyTerm(vec![Box::new(HashedTerms(BUILT_IN)), Box::new(PlainTerms::parse(&extra))])
}

fn repository_root() -> std::path::PathBuf {
    let source = Path::new(file!());
    let source = if source.is_absolute() {
        source.to_path_buf()
    } else {
        Path::new(env!("PWD")).join(source)
    };
    source.parent().unwrap().parent().unwrap().to_path_buf()
}

// ---------------------------------------------------------------------------------------------
// Tests

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Allowlist = Allowlist(&[]);

    fn scan(files: &[(&str, &str)], terms: &str, allow: &Allowlist) -> Vec<Finding> {
        let files = InMemoryFiles::of(files);
        let policy = PlainTerms::parse(terms);
        Scanner { files: &files, policy: &policy, allow }.scan()
    }

    #[test]
    fn fnv1a_matches_the_published_vectors() {
        assert_eq!(fnv1a(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a("a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a("foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn candidates_cover_hyphenated_and_dotted_runs() {
        let found = candidates("ci.example.net");
        assert!(found.contains(&"example.net".to_owned()));
        assert!(found.contains(&"ci".to_owned()));
        let found = candidates("acme-cluster-1");
        assert!(found.contains(&"acme-cluster".to_owned()));
        assert!(found.contains(&"acme".to_owned()));
        assert!(candidates("10.1.2.3").contains(&"10.1.2.3".to_owned()));
    }

    #[test]
    fn a_private_term_in_content_is_reported_with_its_line() {
        let findings = scan(
            &[("src/a.rs", "fn main() {}\nlet url = \"https://ci.acme.test/x\";\n")],
            "acme.test",
            &NONE,
        );
        assert_eq!(
            findings,
            vec![Finding { path: "src/a.rs".into(), line: 2, token: "ci.acme.test".into() }]
        );
    }

    #[test]
    fn matching_folds_case_and_reaches_inside_repository_urls() {
        let findings = scan(
            &[("README.md", "clone https://github.com/Acme-Org/acme-core.git\n")],
            "acme",
            &NONE,
        );
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 1);
    }

    #[test]
    fn a_private_term_in_a_path_is_reported_as_line_zero() {
        let findings = scan(&[("docs/acme/README.md", "generic text\n")], "acme", &NONE);
        assert_eq!(
            findings,
            vec![Finding { path: "docs/acme/README.md".into(), line: 0, token: "acme".into() }]
        );
    }

    #[test]
    fn substrings_inside_unrelated_words_do_not_match() {
        assert!(scan(&[("a.md", "acmeish and preacme\n")], "acme", &NONE).is_empty());
    }

    #[test]
    fn allowlisted_paths_are_skipped() {
        let allow = Allowlist(&["backlog/"]);
        assert!(scan(&[("backlog/ST-001.md", "acme\n")], "acme", &allow).is_empty());
        assert_eq!(scan(&[("src/x.rs", "acme\n")], "acme", &allow).len(), 1);
    }

    #[test]
    fn generic_examples_pass() {
        let text = "clone = \"https://github.com/example-org/example-repo.git\"\nhost = story.example.com\n";
        assert!(scan(&[("README.md", text)], "acme,acme.test", &NONE).is_empty());
    }

    #[test]
    fn hashed_and_plain_policies_compose() {
        static DIGESTS: [u64; 1] = [0xaf63_dc4c_8601_ec8c]; // fnv1a("a")
        let policy = AnyTerm(vec![
            Box::new(HashedTerms(&DIGESTS)),
            Box::new(PlainTerms::parse(" Beta , ,")),
        ]);
        assert!(policy.is_private("a"));
        assert!(policy.is_private("beta"));
        assert!(!policy.is_private("gamma"));
    }

    #[test]
    fn built_in_digests_are_distinct() {
        let mut sorted = BUILT_IN.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), BUILT_IN.len());
    }

    #[test]
    fn tracked_files_name_no_private_project_host_or_network() {
        let root = repository_root();
        let files = GitTrackedFiles(&root);
        let policy = repository_policy();
        let findings = Scanner { files: &files, policy: &policy, allow: &HISTORY }.scan();
        let report: Vec<String> = findings
            .iter()
            .map(|f| format!("{}:{}: {}", f.path, f.line, f.token))
            .collect();
        assert!(
            findings.is_empty(),
            "{} private reference(s); move deployment values to deploy-time config and use \
             example-org/example-repo style examples:\n{}",
            findings.len(),
            report.join("\n")
        );
    }
}
