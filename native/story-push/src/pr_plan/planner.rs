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
        self.groups
            .iter()
            .map(|g| g.prs().iter().map(|p| p.ids.len()).sum::<usize>())
            .sum()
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
    let waiting = waiting(candidates, settled);
    let held: BTreeSet<&str> = waiting.iter().map(|w| w.id.as_str()).collect();
    let planned: Vec<&Candidate> = candidates
        .iter()
        .filter(|c| !held.contains(c.id.as_str()))
        .collect();

    // Each group keyed by the input position of its first story, so groups keep that order.
    let mut groups: Vec<(usize, Group)> = Vec::new();
    let mut loose: Vec<usize> = Vec::new();
    for component in components(&planned) {
        if component.len() == 1 {
            loose.push(component[0]);
        } else {
            let first = component[0];
            groups.push((first, ladder(&planned, &component, limits)));
        }
    }
    groups.extend(bundles(&planned, &loose, limits));
    groups.sort_by_key(|(first, _)| *first);

    Plan {
        groups: groups.into_iter().map(|(_, g)| g).collect(),
        waiting,
        unsized_ids: planned
            .iter()
            .filter(|c| c.points.is_none())
            .map(|c| c.id.clone())
            .collect(),
    }
}

/// The stories whose dependencies are neither settled nor planned, to a fixed point, so a story
/// that depends on a waiting story waits too.
fn waiting(candidates: &[Candidate], settled: &BTreeSet<String>) -> Vec<Waiting> {
    let mut held: Vec<Waiting> = Vec::new();
    loop {
        let open: BTreeSet<&str> = candidates
            .iter()
            .map(|c| c.id.as_str())
            .filter(|id| !held.iter().any(|w| w.id == *id))
            .collect();
        let next: Vec<Waiting> = candidates
            .iter()
            .filter(|c| open.contains(c.id.as_str()))
            .filter_map(|c| {
                let on: Vec<String> = c
                    .depends_on
                    .iter()
                    .filter(|d| !settled.contains(*d) && !open.contains(d.as_str()))
                    .cloned()
                    .collect();
                (!on.is_empty()).then(|| Waiting {
                    id: c.id.clone(),
                    on,
                })
            })
            .collect();
        if next.is_empty() {
            break;
        }
        held.extend(next);
    }
    let position = |id: &str| candidates.iter().position(|c| c.id == id);
    held.sort_by_key(|w| position(&w.id));
    held
}

/// The planned stories joined by a dependency between them, each component in input order.
fn components(planned: &[&Candidate]) -> Vec<Vec<usize>> {
    let mut root: Vec<usize> = (0..planned.len()).collect();
    fn find(root: &mut [usize], i: usize) -> usize {
        let mut i = i;
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    for (i, story) in planned.iter().enumerate() {
        for dep in &story.depends_on {
            if let Some(j) = planned.iter().position(|c| &c.id == dep) {
                let (a, b) = (find(&mut root, i), find(&mut root, j));
                root[a.max(b)] = a.min(b);
            }
        }
    }
    let roots: Vec<usize> = (0..planned.len()).map(|i| find(&mut root, i)).collect();
    let mut out: Vec<Vec<usize>> = Vec::new();
    for (i, r) in roots.iter().enumerate() {
        match out.iter_mut().find(|c| roots[c[0]] == *r) {
            Some(component) => component.push(i),
            None => out.push(vec![i]),
        }
    }
    out
}

/// A component's stories in dependency order (Kahn's algorithm, earliest input first), packed
/// into rungs: a story joins the rung being built while that rung stays within the limits.
fn ladder(planned: &[&Candidate], component: &[usize], limits: &Limits) -> Group {
    let inside = |dep: &String| component.iter().copied().find(|&j| &planned[j].id == dep);
    let mut done: Vec<usize> = Vec::new();
    while done.len() < component.len() {
        let next = component
            .iter()
            .copied()
            .filter(|i| !done.contains(i))
            .find(|&i| {
                planned[i]
                    .depends_on
                    .iter()
                    .filter_map(inside)
                    .all(|j| done.contains(&j))
            })
            // A cycle: take the earliest story left, so the plan still ends.
            .unwrap_or_else(|| *component.iter().find(|i| !done.contains(i)).unwrap());
        done.push(next);
    }
    let mut rungs: Vec<Vec<usize>> = Vec::new();
    for i in done {
        match rungs.last_mut() {
            Some(rung) if fits(planned, rung, i, limits) => rung.push(i),
            _ => rungs.push(vec![i]),
        }
    }
    if rungs.len() == 1 {
        return Group::Bundle(pr(
            planned,
            &rungs[0],
            "dependent stories that fit one PR together".into(),
        ));
    }
    let count = rungs.len();
    Group::Ladder(
        rungs
            .iter()
            .enumerate()
            .map(|(n, rung)| {
                let reason = if n == 0 {
                    format!("rung 1 of {count}: base on the default branch")
                } else {
                    format!("rung {} of {count}: base on rung {n}", n + 1)
                };
                pr(planned, rung, reason)
            })
            .collect(),
    )
}

/// Independent stories bundled by the area that most of them share, first-fit within the
/// limits; whatever no area joins ships alone.
fn bundles(planned: &[&Candidate], loose: &[usize], limits: &Limits) -> Vec<(usize, Group)> {
    let mut out: Vec<(usize, Group)> = Vec::new();
    let mut open: Vec<usize> = loose.to_vec();
    let mut spent: BTreeSet<&str> = BTreeSet::new();
    loop {
        let bundleable = |i: &usize| planned[*i].points.is_some_and(|p| p <= limits.max_points);
        let mut best: Option<(&str, Vec<usize>)> = None;
        for &i in open.iter().filter(|i| bundleable(i)) {
            for area in &planned[i].areas {
                if spent.contains(area.as_str()) {
                    continue;
                }
                let members: Vec<usize> = open
                    .iter()
                    .copied()
                    .filter(|j| bundleable(j) && planned[*j].areas.contains(area))
                    .collect();
                let better = match &best {
                    None => true,
                    Some((name, held)) => {
                        members.len() > held.len()
                            || (members.len() == held.len() && area.as_str() < *name)
                    }
                };
                if members.len() >= 2 && better {
                    best = Some((area.as_str(), members));
                }
            }
        }
        let Some((area, members)) = best else { break };
        spent.insert(area);
        let mut packed: Vec<Vec<usize>> = Vec::new();
        for i in members {
            match packed.iter_mut().find(|b| fits(planned, b, i, limits)) {
                Some(bundle) => bundle.push(i),
                None => packed.push(vec![i]),
            }
        }
        for bundle in packed.into_iter().filter(|b| b.len() >= 2) {
            open.retain(|i| !bundle.contains(i));
            let reason = format!("independent stories that share {area}");
            out.push((bundle[0], Group::Bundle(pr(planned, &bundle, reason))));
        }
    }
    for i in open {
        let reason = match planned[i].points {
            None => "not sized, so it ships alone".to_owned(),
            Some(p) if p > limits.max_points => "larger than the point limit of one PR".to_owned(),
            Some(_) => "shares no area or dependency with another planned story".to_owned(),
        };
        out.push((i, Group::Single(pr(planned, &[i], reason))));
    }
    out
}

/// Whether `i` can join `rung` within the limits. An unsized story joins nothing.
fn fits(planned: &[&Candidate], rung: &[usize], i: usize, limits: &Limits) -> bool {
    let Some(points) = rung
        .iter()
        .chain(std::iter::once(&i))
        .map(|&j| planned[j].points)
        .sum::<Option<f64>>()
    else {
        return false;
    };
    rung.len() < limits.max_stories && points <= limits.max_points + 1e-9
}

fn pr(planned: &[&Candidate], members: &[usize], reason: String) -> Pr {
    let mut shared: Vec<String> = Vec::new();
    for (n, &i) in members.iter().enumerate() {
        for area in &planned[i].areas {
            let again = members[n + 1..]
                .iter()
                .any(|&j| planned[j].areas.contains(area));
            if again && !shared.contains(area) {
                shared.push(area.clone());
            }
        }
    }
    shared.sort();
    Pr {
        ids: members.iter().map(|&i| planned[i].id.clone()).collect(),
        points: members.iter().map(|&i| planned[i].points).sum(),
        shared,
        reason,
    }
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
        let bundles: Vec<Vec<&str>> = plan.groups.iter().map(|g| ids(&g.prs()[0])).collect();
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
                Waiting {
                    id: "ST-1".into(),
                    on: vec!["ST-9".into()]
                },
                Waiting {
                    id: "ST-2".into(),
                    on: vec!["ST-1".into()]
                },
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
        let firsts: Vec<&str> = plan
            .groups
            .iter()
            .map(|g| g.prs()[0].ids[0].as_str())
            .collect();
        assert_eq!(firsts, ["ST-1", "ST-2"]);
    }
}
