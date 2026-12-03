//! ST-234: which registry repository a call means when it names a story id and no repository.
//! A repository is a candidate when it declares the id's prefix and the caller may use its org.
//! The server then keeps the one candidate, or the one candidate that holds the story.

use super::registry::RegistryRepo;

/// The keys of the repositories that may hold `id`, in registry order.
pub(super) fn candidates<'a>(
    repos: &'a [RegistryRepo],
    id: &str,
    uses: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    let Some((prefix, _)) = id.rsplit_once('-') else {
        return Vec::new();
    };
    repos
        .iter()
        .filter(|repo| repo.prefixes.iter().any(|p| p == prefix) && uses(&repo.org))
        .map(|repo| repo.key.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::registry::Forge;

    fn repo(key: &str, org: &str, prefixes: &[&str]) -> RegistryRepo {
        RegistryRepo {
            key: key.into(),
            org: org.into(),
            clone: format!("https://example.com/{key}.git"),
            forge: Forge::GitHub,
            allow_http: false,
            default_branch: None,
            prefixes: prefixes.iter().map(|p| (*p).to_owned()).collect(),
        }
    }

    #[test]
    fn a_candidate_declares_the_prefix_and_is_in_an_org_the_caller_uses() {
        let repos = [
            repo("core", "a", &["VC", "ST"]),
            repo("web", "a", &["VE"]),
            repo("teddy", "b", &["VC"]),
        ];
        let any = |_: &str| true;
        assert_eq!(candidates(&repos, "VE-046", any), ["web"]);
        assert_eq!(candidates(&repos, "VC-109", any), ["core", "teddy"]);
        assert_eq!(candidates(&repos, "VC-109", |org| org == "a"), ["core"]);
        assert!(candidates(&repos, "XX-001", any).is_empty());
        assert!(candidates(&repos, "nodash", any).is_empty());
    }
}
