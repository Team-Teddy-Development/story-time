//! Which list items of a criteria section are criteria (ST-205).
//!
//! The items at the shallowest list indent are the criteria. A deeper item
//! is a note under the criterion above it, so lint, accept and check-pr all
//! count the same criteria.

/// Leading whitespace of a line, in characters.
pub(crate) fn indent(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).count()
}

/// The indent of the criteria: the shallowest indent among the list items.
pub(crate) fn base<'a>(items: impl IntoIterator<Item = &'a str>) -> usize {
    items.into_iter().map(indent).min().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shallowest_list_item_sets_the_criterion_level() {
        assert_eq!(indent("  - note"), 2);
        assert_eq!(indent("\t- note"), 1);
        assert_eq!(base(["  - [ ] a", "    - note", "  - [ ] b"]), 2);
        assert_eq!(base(std::iter::empty()), 0);
    }
}
