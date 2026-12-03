//! The stories of every repository of one org, so that a story can name a story of another
//! repository by its bare id (`VC-109`). Each repository declares the prefixes it owns. An id
//! resolves through its prefix, and a prefix that two repositories declare is ambiguous.

use crate::lenient_story::Js;

pub(crate) struct OrgRepo {
    pub(crate) key: String,
    pub(crate) prefixes: Vec<String>,
    pub(crate) stories: Vec<Js>,
}

pub(crate) struct OrgIndex {
    repos: Vec<OrgRepo>,
    /// Repositories of the org that could not be read (ST-226): key and declared prefixes.
    /// Their stories are unknown, not absent.
    unreadable: Vec<(String, Vec<String>)>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Resolved<'a> {
    Found(&'a Js),
    Missing,
    /// The keys of the repositories that could own the id.
    Ambiguous(Vec<&'a str>),
}

/// The prefix of a story id: the text before the last `-`, when digits follow it.
pub(crate) fn prefix_of(id: &str) -> Option<&str> {
    let (prefix, number) = id.rsplit_once('-')?;
    let numbered = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    (numbered && !prefix.is_empty()).then_some(prefix)
}

/// Where a story is: the key of the one repository that holds it.
#[derive(Debug, PartialEq)]
pub(crate) enum Located<'a> {
    In(&'a str),
    Missing,
    Ambiguous,
}

fn has_id(story: &Js, id: &str) -> bool {
    matches!(story.get("id"), Js::Str(own) if own == id)
}

impl OrgIndex {
    pub(crate) fn new(repos: Vec<OrgRepo>) -> Self {
        Self {
            repos,
            unreadable: Vec::new(),
        }
    }

    /// Records a repository of the org whose stories could not be read.
    pub(crate) fn with_unreadable(mut self, key: String, prefixes: Vec<String>) -> Self {
        self.unreadable.push((key, prefixes));
        self
    }

    /// The key of an unreadable repository that a story needs, if any (ST-226). `links` are
    /// the ids the story links: each needs the unreadable repository that declares its prefix,
    /// and an id whose prefix nobody declares and that no readable repository holds might be
    /// in any unreadable one. `mentions` are ids its text names: each needs the unreadable
    /// repository that declares its prefix. `spike` is the id of a spike, whose dependents
    /// might be in an unreadable repository when no readable one lists it.
    pub(crate) fn unreadable_for(
        &self,
        links: &[&str],
        mentions: &[&str],
        spike: Option<&str>,
    ) -> Option<&str> {
        let first = self.unreadable.first().map(|(key, _)| key.as_str())?;
        let declarer = |id: &str| {
            let prefix = prefix_of(id)?;
            self.unreadable
                .iter()
                .find(|(_, prefixes)| prefixes.iter().any(|p| p == prefix))
                .map(|(key, _)| key.as_str())
        };
        let unaccounted = |id: &str| {
            let declared = prefix_of(id).is_some_and(|p| !self.owners(p).is_empty());
            let held = self
                .repos
                .iter()
                .any(|repo| repo.stories.iter().any(|s| has_id(s, id)));
            !declared && !held
        };
        links
            .iter()
            .find_map(|id| declarer(id).or_else(|| unaccounted(id).then_some(first)))
            .or_else(|| mentions.iter().find_map(|id| declarer(id)))
            .or_else(|| spike.filter(|id| !self.has_dependent(id)).map(|_| first))
    }

    /// The keys of the repositories that declare `prefix`.
    pub(crate) fn owners(&self, prefix: &str) -> Vec<&str> {
        self.repos
            .iter()
            .filter(|repo| repo.prefixes.iter().any(|p| p == prefix))
            .map(|repo| repo.key.as_str())
            .collect()
    }

    /// The story with `id`. The repository that declares the prefix owns the id. An id whose
    /// prefix no repository declares resolves when exactly one repository holds it, which
    /// covers a repository that keeps stories from before it changed its prefix.
    pub(crate) fn resolve(&self, id: &str) -> Resolved<'_> {
        match self.holders(id) {
            Err(owners) => Resolved::Ambiguous(owners),
            Ok(holders) => match holders.as_slice() {
                [repo] => repo
                    .stories
                    .iter()
                    .rev()
                    .find(|s| has_id(s, id))
                    .map_or(Resolved::Missing, Resolved::Found),
                [] => Resolved::Missing,
                many => Resolved::Ambiguous(many.iter().map(|repo| repo.key.as_str()).collect()),
            },
        }
    }

    /// The repositories that can hold `id`: the one that declares its prefix, or each one that
    /// holds the id when no repository declares the prefix. `Err` names the repositories that
    /// declare one prefix.
    fn holders(&self, id: &str) -> Result<Vec<&OrgRepo>, Vec<&str>> {
        let owners = prefix_of(id).map(|p| self.owners(p)).unwrap_or_default();
        let holds = |repo: &&OrgRepo| repo.stories.iter().any(|s| has_id(s, id));
        match owners.len() {
            0 => Ok(self.repos.iter().filter(holds).collect()),
            1 => Ok(self
                .repos
                .iter()
                .filter(|repo| repo.key == owners[0])
                .collect()),
            _ => Err(owners),
        }
    }

    /// The repository that holds the story `id`, by the rules of `resolve`.
    pub(crate) fn locate(&self, id: &str) -> Located<'_> {
        match self.holders(id).as_deref() {
            Ok([repo]) if repo.stories.iter().any(|s| has_id(s, id)) => Located::In(&repo.key),
            Ok([_] | []) => Located::Missing,
            Ok(_) | Err(_) => Located::Ambiguous,
        }
    }

    /// The stories of the repository `key`.
    pub(crate) fn stories(&self, key: &str) -> &[Js] {
        self.repos
            .iter()
            .find(|repo| repo.key == key)
            .map_or(&[], |repo| &repo.stories)
    }

    /// Whether a story of any repository lists `id` in `depends_on`.
    pub(crate) fn has_dependent(&self, id: &str) -> bool {
        self.repos
            .iter()
            .flat_map(|repo| &repo.stories)
            .any(|story| match story.get("depends_on") {
                Js::Arr(deps) => deps.iter().any(|d| matches!(d, Js::Str(d) if d == id)),
                _ => false,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn story(id: &str, depends_on: &[&str]) -> Js {
        Js::Obj(vec![
            ("id".into(), Js::Str(id.into())),
            (
                "depends_on".into(),
                Js::Arr(depends_on.iter().map(|d| Js::Str((*d).into())).collect()),
            ),
        ])
    }

    fn repo(key: &str, prefixes: &[&str], stories: Vec<Js>) -> OrgRepo {
        OrgRepo {
            key: key.into(),
            prefixes: prefixes.iter().map(|p| (*p).into()).collect(),
            stories,
        }
    }

    fn org() -> OrgIndex {
        OrgIndex::new(vec![
            repo(
                "core",
                &["VC"],
                vec![story("VC-109", &[]), story("ST-001", &[])],
            ),
            repo("web", &["VE"], vec![story("VE-046", &["VC-109"])]),
        ])
    }

    #[test]
    fn an_unreadable_repository_is_needed_only_by_ids_it_could_hold() {
        let org = org().with_unreadable("gone".into(), vec!["GX".into()]);
        assert_eq!(org.unreadable_for(&["VC-109"], &[], None), None);
        assert_eq!(org.unreadable_for(&["GX-001"], &[], None), Some("gone"));
        assert_eq!(org.unreadable_for(&[], &["GX-002"], None), Some("gone"));
        assert_eq!(
            org.unreadable_for(&["ZZ-404"], &[], None),
            Some("gone"),
            "unaccounted"
        );
        assert_eq!(
            org.unreadable_for(&[], &["ZZ-404"], None),
            None,
            "prose is not a link"
        );
        assert_eq!(org.unreadable_for(&[], &[], Some("SP-999")), Some("gone"));
        assert_eq!(
            super::OrgIndex::new(Vec::new()).unreadable_for(&["GX-001"], &[], None),
            None
        );
    }

    #[test]
    fn a_prefix_is_the_text_before_the_number() {
        assert_eq!(prefix_of("VC-109"), Some("VC"));
        assert_eq!(prefix_of("MY-TEAM-7"), Some("MY-TEAM"));
        for odd in ["VC", "VC-", "-109", "VC-1a", ""] {
            assert_eq!(prefix_of(odd), None, "{odd}");
        }
    }

    #[test]
    fn an_id_resolves_through_the_repository_that_declares_its_prefix() {
        let org = org();
        assert!(matches!(org.resolve("VC-109"), Resolved::Found(s) if has_id(s, "VC-109")));
        assert_eq!(org.resolve("VC-999"), Resolved::Missing);
        assert_eq!(org.resolve("XX-1"), Resolved::Missing);
        assert_eq!(org.resolve("not an id"), Resolved::Missing);
    }

    #[test]
    fn an_id_of_an_undeclared_prefix_resolves_when_one_repository_holds_it() {
        let mut repos = org().repos;
        assert!(matches!(
            OrgIndex::new(std::mem::take(&mut repos)).resolve("ST-001"),
            Resolved::Found(_)
        ));
        let two = OrgIndex::new(vec![
            repo("core", &["VC"], vec![story("ST-001", &[])]),
            repo("web", &["VE"], vec![story("ST-001", &[])]),
        ]);
        assert_eq!(
            two.resolve("ST-001"),
            Resolved::Ambiguous(vec!["core", "web"])
        );
    }

    #[test]
    fn a_prefix_that_two_repositories_declare_is_ambiguous() {
        let org = OrgIndex::new(vec![
            repo("web", &["VE"], vec![story("VE-046", &[])]),
            repo("other", &["VE"], vec![]),
        ]);
        assert_eq!(org.owners("VE"), ["web", "other"]);
        assert_eq!(
            org.resolve("VE-046"),
            Resolved::Ambiguous(vec!["web", "other"])
        );
    }

    #[test]
    fn a_story_is_located_in_the_one_repository_that_holds_it() {
        let org = org();
        assert_eq!(org.locate("VC-109"), Located::In("core"));
        assert_eq!(org.locate("ST-001"), Located::In("core"));
        assert_eq!(org.locate("VC-999"), Located::Missing);
        assert_eq!(org.locate("XX-1"), Located::Missing);
        assert_eq!(org.stories("web").len(), 1);
        assert!(org.stories("none").is_empty());
        let two = OrgIndex::new(vec![
            repo("core", &["VC"], vec![story("ST-001", &[])]),
            repo("web", &["VE"], vec![story("ST-001", &[])]),
            repo("other", &["VE"], vec![]),
        ]);
        assert_eq!(two.locate("ST-001"), Located::Ambiguous);
        assert_eq!(two.locate("VE-1"), Located::Ambiguous);
    }

    #[test]
    fn a_dependent_in_any_repository_is_found() {
        let org = org();
        assert!(org.has_dependent("VC-109"));
        assert!(!org.has_dependent("VE-046"));
    }
}
