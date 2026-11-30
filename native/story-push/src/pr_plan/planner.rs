//! The pure planner of `story pr-plan` (ST-225): given the stories to deliver, the ids that are
//! already settled and the size limits of one PR, it suggests ladders of stacked PRs for
//! dependency chains and bundles of independent stories that share an area. It reads and writes
//! nothing, so every rule is proved here without a backlog.

use std::collections::BTreeSet;

/// One story to deliver, as the planner needs it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Candidate {
    pub(crate) id: String,
    /// `None` when the story carries no size.
    pub(crate) points: Option<f64>,
    pub(crate) depends_on: Vec<String>,
    /// What the story touches: `epic:<id>` and the file paths it names.
    pub(crate) areas: BTreeSet<String>,
}

/// The most one PR should hold.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Limits {
    pub(crate) max_points: f64,
    pub(crate) max_stories: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_points: 8.0,
            max_stories: 3,
        }
    }
}

/// One suggested pull request.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pr {
    pub(crate) ids: Vec<String>,
    /// The sum of the stories' points, `None` when any story is unsized.
    pub(crate) points: Option<f64>,
    /// The areas that at least two of its stories share.
    pub(crate) shared: Vec<String>,
    pub(crate) reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Group {
    /// Stacked PRs: each rung after the first is based on the rung before it.
    Ladder(Vec<Pr>),
    /// Two or more stories in one PR.
    Bundle(Pr),
    /// One story in one PR.
    Single(Pr),
}

/// A story the plan leaves out until the stories it depends on are done or planned.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Waiting {
    pub(crate) id: String,
    pub(crate) on: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Plan {
    pub(crate) groups: Vec<Group>,
    pub(crate) waiting: Vec<Waiting>,
    /// Planned stories that carry no size, so none of them is bundled.
    pub(crate) unsized_ids: Vec<String>,
}

impl Plan {
    pub(crate) fn stories(&self) -> usize {
        self.groups.iter().map(|g| g.prs().iter().map(|p| p.ids.len()).sum::<usize>()).sum()
    }

    pub(crate) fn pull_requests(&self) -> usize {
        self.groups.iter().map(|g| g.prs().len()).sum()
    }
}

impl Group {
    pub(crate) fn prs(&self) -> &[Pr] {
        match self {
            Group::Ladder(rungs) => rungs,
            Group::Bundle(pr) | Group::Single(pr) => std::slice::from_ref(pr),
        }
    }
}

/// The plan for `candidates`, in their order. `settled` holds the ids whose dependency is met
/// (done, split or archived).
pub(crate) fn plan(candidates: &[Candidate], settled: &BTreeSet<String>, limits: &Limits) -> Plan {
    let _ = (candidates, settled, limits);
    Plan::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn story(id: &str, points: Option<f64>, depends_on: &[&str], areas: &[&str]) -> Candidate {
        Candidate {
            id: id.into(),
            points,
            depends_on: depends_on.iter().map(|s| s.to_string()).collect(),
            areas: areas.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn ids(pr: &Pr) -> Vec<&str> {
        pr.ids.iter().map(String::as_str).collect()
    }

    fn none() -> BTreeSet<String> {
        BTreeSet::new()
    }

    fn small() -> Limits {
        Limits {
            max_points: 5.0,
            max_stories: 3,
        }
    }

    #[test]
    fn a_dependency_chain_too_big_for_one_pr_is_a_ladder_in_dependency_order() {
        let stories = [
            story("ST-3", Some(3.0), &["ST-2"], &[]),
            story("ST-1", Some(3.0), &[], &[]),
            story("ST-2", Some(3.0), &["ST-1"], &[]),
        ];
        let plan = plan(&stories, &none(), &small());
        let [Group::Ladder(rungs)] = plan.groups.as_slice() else {
            panic!("expected one ladder: {plan:?}");
        };
        let order: Vec<Vec<&str>> = rungs.iter().map(ids).collect();
        assert_eq!(order, [["ST-1"], ["ST-2"], ["ST-3"]]);
        assert_eq!(plan.pull_requests(), 3);
    }

    #[test]
    fn consecutive_rungs_that_fit_the_limits_are_packed_into_one_rung() {
        let stories = [
            story("ST-1", Some(2.0), &[], &[]),
            story("ST-2", Some(2.0), &["ST-1"], &[]),
            story("ST-3", Some(5.0), &["ST-2"], &[]),
        ];
        let plan = plan(&stories, &none(), &small());
        let [Group::Ladder(rungs)] = plan.groups.as_slice() else {
            panic!("expected one ladder: {plan:?}");
        };
        let order: Vec<Vec<&str>> = rungs.iter().map(ids).collect();
        assert_eq!(order, [vec!["ST-1", "ST-2"], vec!["ST-3"]]);
        assert_eq!(rungs[0].points, Some(4.0));
    }

    #[test]
    fn a_dependency_chain_that_fits_one_pr_is_a_bundle() {
        let stories = [
            story("ST-1", Some(1.0), &[], &[]),
            story("ST-2", Some(2.0), &["ST-1"], &[]),
        ];
        let plan = plan(&stories, &none(), &small());
        let [Group::Bundle(pr)] = plan.groups.as_slice() else {
            panic!("expected one bundle: {plan:?}");
        };
        assert_eq!(ids(pr), ["ST-1", "ST-2"]);
        assert_eq!(plan.pull_requests(), 1);
        assert_eq!(plan.stories(), 2);
    }

    #[test]
    fn a_diamond_is_stacked_so_every_story_follows_what_it_depends_on() {
        let stories = [
            story("ST-4", Some(5.0), &["ST-2", "ST-3"], &[]),
            story("ST-3", Some(5.0), &["ST-1"], &[]),
            story("ST-2", Some(5.0), &["ST-1"], &[]),
            story("ST-1", Some(5.0), &[], &[]),
        ];
        let plan = plan(&stories, &none(), &small());
        let [Group::Ladder(rungs)] = plan.groups.as_slice() else {
            panic!("expected one ladder: {plan:?}");
        };
        let order: Vec<Vec<&str>> = rungs.iter().map(ids).collect();
        assert_eq!(order, [["ST-1"], ["ST-3"], ["ST-2"], ["ST-4"]]);
    }

    #[test]
    fn independent_stories_that_share_an_area_are_bundled_within_the_limits() {
        let stories = [
            story("ST-1", Some(1.0), &[], &["epic:EP-1"]),
            story("ST-2", Some(1.0), &[], &["epic:EP-1"]),
            story("ST-3", Some(1.0), &[], &["epic:EP-1"]),
            story("ST-4", Some(1.0), &[], &["epic:EP-1"]),
        ];
        let plan = plan(&stories, &none(), &small());
        assert_eq!(plan.groups.len(), 2, "{plan:?}");
        let Group::Bundle(first) = &plan.groups[0] else {
            panic!("expected a bundle: {plan:?}");
        };
        assert_eq!(ids(first), ["ST-1", "ST-2", "ST-3"]);
        assert_eq!(first.shared, ["epic:EP-1"]);
        let Group::Single(rest) = &plan.groups[1] else {
            panic!("expected a single: {plan:?}");
        };
        assert_eq!(ids(rest), ["ST-4"]);
    }

    #[test]
    fn the_point_limit_splits_a_bundle() {
        let stories = [
            story("ST-1", Some(3.0), &[], &["src/a.rs"]),
            story("ST-2", Some(3.0), &[], &["src/a.rs"]),
            story("ST-3", Some(2.0), &[], &["src/a.rs"]),
        ];
        let plan = plan(&stories, &none(), &small());
        let bundles: Vec<Vec<&str>> = plan
            .groups
            .iter()
            .map(|g| ids(&g.prs()[0]))
            .collect();
        assert_eq!(bundles, [vec!["ST-1", "ST-3"], vec!["ST-2"]]);
    }

    #[test]
    fn stories_that_share_nothing_are_single_prs() {
        let stories = [
            story("ST-1", Some(1.0), &[], &["src/a.rs"]),
            story("ST-2", Some(1.0), &[], &["src/b.rs"]),
        ];
        let plan = plan(&stories, &none(), &small());
        assert!(
            plan.groups.iter().all(|g| matches!(g, Group::Single(_))),
            "{plan:?}"
        );
        assert_eq!(plan.pull_requests(), 2);
    }

    #[test]
    fn a_story_waits_on_an_unsettled_dependency_outside_the_plan_and_so_do_its_dependents() {
        let stories = [
            story("ST-1", Some(1.0), &["ST-9"], &["epic:EP-1"]),
            story("ST-2", Some(1.0), &["ST-1"], &["epic:EP-1"]),
            story("ST-3", Some(1.0), &["ST-8"], &["epic:EP-1"]),
        ];
        let settled: BTreeSet<String> = ["ST-8".to_string()].into();
        let plan = plan(&stories, &settled, &small());
        assert_eq!(
            plan.waiting,
            [
                Waiting { id: "ST-1".into(), on: vec!["ST-9".into()] },
                Waiting { id: "ST-2".into(), on: vec!["ST-1".into()] },
            ]
        );
        let [Group::Single(pr)] = plan.groups.as_slice() else {
            panic!("expected one single: {plan:?}");
        };
        assert_eq!(ids(pr), ["ST-3"]);
    }

    #[test]
    fn an_unsized_story_is_never_bundled_and_is_reported() {
        let stories = [
            story("ST-1", None, &[], &["epic:EP-1"]),
            story("ST-2", Some(1.0), &[], &["epic:EP-1"]),
        ];
        let plan = plan(&stories, &none(), &small());
        assert_eq!(plan.unsized_ids, ["ST-1"]);
        assert!(
            plan.groups.iter().all(|g| matches!(g, Group::Single(_))),
            "{plan:?}"
        );
        assert_eq!(plan.groups[0].prs()[0].points, None);
    }

    #[test]
    fn an_unsized_story_takes_its_own_rung_of_a_ladder() {
        let stories = [
            story("ST-1", Some(1.0), &[], &[]),
            story("ST-2", None, &["ST-1"], &[]),
            story("ST-3", Some(1.0), &["ST-2"], &[]),
        ];
        let plan = plan(&stories, &none(), &small());
        let [Group::Ladder(rungs)] = plan.groups.as_slice() else {
            panic!("expected one ladder: {plan:?}");
        };
        let order: Vec<Vec<&str>> = rungs.iter().map(ids).collect();
        assert_eq!(order, [["ST-1"], ["ST-2"], ["ST-3"]]);
    }

    #[test]
    fn a_story_bigger_than_the_point_limit_is_a_single_pr() {
        let stories = [
            story("ST-1", Some(8.0), &[], &["epic:EP-1"]),
            story("ST-2", Some(1.0), &[], &["epic:EP-1"]),
        ];
        let plan = plan(&stories, &none(), &small());
        assert_eq!(plan.pull_requests(), 2, "{plan:?}");
    }

    #[test]
    fn groups_follow_the_order_of_their_first_story() {
        let stories = [
            story("ST-1", Some(1.0), &[], &["src/z.rs"]),
            story("ST-2", Some(1.0), &[], &["epic:EP-1"]),
            story("ST-3", Some(1.0), &[], &["epic:EP-1"]),
        ];
        let plan = plan(&stories, &none(), &small());
        let firsts: Vec<&str> = plan.groups.iter().map(|g| g.prs()[0].ids[0].as_str()).collect();
        assert_eq!(firsts, ["ST-1", "ST-2"]);
    }
}
