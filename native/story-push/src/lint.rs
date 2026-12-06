//! The INVEST / Definition of Ready lint from the Node `invest.mjs`, rule for rule, and
//! `story lint [id...] [--json]`. `set`, `rank`, and `judge` reuse [`lint_story`].
//!
//! Stories are the lenient [`Js`] values Node lints, so each rule keeps JavaScript's
//! truthiness and equality, and a value Node's rule throws on fails with Node's message.

use crate::{
    config::{self, Flags},
    criterion_level,
    lenient_story::{lines, trim, Js},
    list,
    org_index::{prefix_of, OrgIndex, Resolved},
    refined, show, Failure,
};
use regex_lite::Regex;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Severity {
    Error,
    Warning,
}
impl Severity {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Finding {
    pub(crate) rule: &'static str,
    pub(crate) invest: &'static str,
    pub(crate) severity: Severity,
    pub(crate) message: String,
}

/// `ctx` in Node: the whole backlog, and the project root that `state_machine` paths are
/// relative to. A rule that needs one skips when it is absent. `org` holds the stories of every
/// repository of the org; without it, a link to another repository cannot be checked.
#[derive(Clone, Copy, Default)]
pub(crate) struct Context<'a> {
    pub(crate) stories: Option<&'a [Js]>,
    pub(crate) root: Option<&'a Path>,
    pub(crate) org: Option<&'a OrgIndex>,
    /// The story prefixes that the registry of a hosted server declares for this repository.
    pub(crate) declared: Option<&'a [String]>,
    /// `team.refinedStaleDays`; `None` means [`refined::STALE_DAYS`].
    pub(crate) refined_stale_days: Option<u64>,
    /// Whether `definitionOfReady` requires a Persona, making persona lint errors.
    pub(crate) persona_required: bool,
    /// Story ids on other branches, such as an open `story-time/<id>` proposal (ST-207). A link
    /// to one of them is a warning, not an error, until it merges.
    pub(crate) unmerged: Option<&'a [String]>,
}

type Found = Result<Vec<(Severity, String)>, String>;

struct Rule {
    id: &'static str,
    invest: &'static str,
    check: fn(&Js, &Context) -> Found,
}

const RULES: [Rule; 25] = [
    rule("title.present", "N", title_present),
    rule("statement.format", "V", statement_format),
    rule("statement.benefit", "V", statement_benefit),
    rule("statement.persona", "V", statement_persona),
    rule("ac.present", "T", ac_present),
    rule("ac.gherkin", "T", ac_gherkin),
    rule("ac.vague", "T", ac_vague),
    rule("ac.count", "S", ac_count),
    rule("persona.playbook", "T", persona_playbook),
    rule("ac.verify", "T", ac_verify),
    rule("size.estimated", "E", size_estimated),
    rule("size.small", "S", size_small),
    rule("value.scored", "V", value_scored),
    rule("independent.deps", "I", independent_deps),
    rule(
        "independent.foreign_unresolved",
        "I",
        independent_foreign_unresolved,
    ),
    rule("links.ambiguous", "I", links_ambiguous),
    rule("links.prose_mention", "I", links_prose_mention),
    rule("links.undeclared_prefix", "I", links_undeclared_prefix),
    rule("spike.timebox", "E", spike_timebox),
    rule("spike.question", "T", spike_question),
    rule("spike.unblocks", "V", spike_unblocks),
    rule("state_machine.exists", "T", state_machine_exists),
    rule("sprint.format", "E", sprint_format),
    rule("built_by.value", "E", built_by_value),
    rule("refined.stale", "N", refined_stale),
];

const fn rule(id: &'static str, invest: &'static str, check: fn(&Js, &Context) -> Found) -> Rule {
    Rule { id, invest, check }
}

/// `lintStory(story, ctx).findings`, in rule order. `Err` carries the TypeError Node throws.
pub(crate) fn lint_story(story: &Js, ctx: &Context) -> Result<Vec<Finding>, String> {
    let mut findings = Vec::new();
    for rule in &RULES {
        for (severity, message) in (rule.check)(story, ctx)? {
            findings.push(Finding {
                rule: rule.id,
                invest: rule.invest,
                severity,
                message,
            });
        }
    }
    Ok(findings)
}

pub(crate) fn ready(findings: &[Finding]) -> bool {
    !findings.iter().any(|f| f.severity == Severity::Error)
}

/// JavaScript's `\s`, the characters inside a class.
pub(crate) const SPACE: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
const SIZE_WARN: f64 = 8.0;
const SIZE_MAX: f64 = 13.0;
const AC_MAX: usize = 8;

// regex-lite folds case for ASCII only, as JavaScript's non-Unicode `i` flag does here.
pub(crate) static STATEMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?is)^[{SPACE}]*As (?:an?[{SPACE}]+|the[{SPACE}]+)?(.+?),[{SPACE}]*I (?:want|need|can)[{SPACE}]+(.+?)(?:,?[{SPACE}]*so that[{SPACE}]+(.+?))?\.?[{SPACE}]*$"
    ))
    .unwrap()
});
static GENERIC_PERSONA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:end[-{SPACE}]?)?(?:user|someone|anyone|somebody|person|people|customer|visitor)s?$"
    ))
    .unwrap()
});
pub(crate) static GHERKIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)^Given\b.+\bwhen\b.+\bthen\b").unwrap());
pub(crate) static VAGUE: LazyLock<Regex> = LazyLock::new(|| {
    let words = [
        "fast",
        "quickly",
        "easy",
        "easily",
        "simple",
        "intuitive",
        "user-friendly",
        "seamless",
        "robust",
        "properly",
        "correctly",
        "appropriate",
        "etc",
        "and so on",
        "as needed",
        "should work",
        "efficient",
        "flexible",
        "nice",
    ]
    .map(|w| w.replace(['-', ' '], &format!("[-{SPACE}]")))
    .join("|");
    Regex::new(&format!(r"(?i)\b({words})\b")).unwrap()
});
static LIST_ITEM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^[{SPACE}]*[-*][{SPACE}]+(?:\[( |x|X)\][{SPACE}]+)?([^\n\r\x{{2028}}\x{{2029}}]+)$"
    ))
    .unwrap()
});

fn err(message: impl Into<String>) -> Found {
    Ok(vec![(Severity::Error, message.into())])
}
fn warn(message: impl Into<String>) -> Found {
    Ok(vec![(Severity::Warning, message.into())])
}
fn none() -> Found {
    Ok(Vec::new())
}

fn truthy(v: &Js) -> bool {
    match v {
        Js::Undefined => false,
        Js::Bool(b) => *b,
        Js::Num(n) => *n != 0.0 && !n.is_nan(),
        Js::Str(s) => !s.is_empty(),
        Js::Arr(_) | Js::Obj(_) => true,
    }
}

/// SameValueZero, which `Map`, `Set`, and `Array.prototype.includes` use.
fn same_value_zero(a: &Js, b: &Js) -> bool {
    match (a, b) {
        (Js::Undefined, Js::Undefined) => true,
        (Js::Bool(a), Js::Bool(b)) => a == b,
        (Js::Num(a), Js::Num(b)) => a == b || (a.is_nan() && b.is_nan()),
        (Js::Str(a), Js::Str(b)) => a == b,
        _ => false,
    }
}

fn is_str(v: &Js, s: &str) -> bool {
    matches!(v, Js::Str(v) if v == s)
}

fn finite(v: &Js) -> Option<f64> {
    match v {
        Js::Num(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

pub(crate) fn is_spike(s: &Js) -> bool {
    is_str(s.get("type"), "spike")
}

fn needs_statement(s: &Js) -> bool {
    !truthy(s.get("type")) || is_str(s.get("type"), "story")
}

fn section<'a>(s: &'a Js, name: &str) -> &'a Js {
    s.get("sections").get(name)
}

fn statement(s: &Js) -> String {
    match section(s, "Story") {
        Js::Undefined => String::new(),
        v => v.string(),
    }
}

/// `acceptanceCriteria(story)`: the item texts of Acceptance Criteria, else Exit Criteria.
pub(crate) fn acceptance_criteria(s: &Js) -> Vec<String> {
    criteria(s).into_iter().map(|(_, text)| text).collect()
}

/// Each criterion item with its checkbox: `Some(true)` ticked, `Some(false)` open, `None` none.
pub(crate) fn criteria(s: &Js) -> Vec<(Option<bool>, String)> {
    let raw = match section(s, "Acceptance Criteria") {
        Js::Undefined => match section(s, "Exit Criteria") {
            Js::Undefined => String::new(),
            v => v.string(),
        },
        v => v.string(),
    };
    let items: Vec<&str> = lines(&raw)
        .into_iter()
        .filter(|line| LIST_ITEM.is_match(line))
        .collect();
    let base = criterion_level::base(items.iter().copied());
    items
        .into_iter()
        .filter(|line| criterion_level::indent(line) == base)
        .filter_map(|line| LIST_ITEM.captures(line))
        .map(|m| (m.get(1).map(|b| b.as_str() != " "), trim(&m[2]).to_owned()))
        .collect()
}

/// A line without its line ending.
fn bare(line: &str) -> &str {
    line.strip_suffix('\n')
        .map_or(line, |s| s.strip_suffix('\r').unwrap_or(s))
}

pub(crate) fn tick_criteria(raw: &str) -> Option<String> {
    let mut ticked = raw.to_owned();
    let mut offset = 0;
    let base = criterion_level::base(
        raw.split_inclusive('\n')
            .map(bare)
            .filter(|line| LIST_ITEM.is_match(line)),
    );
    for line in raw.split_inclusive('\n') {
        let text = bare(line);
        if criterion_level::indent(text) != base {
            offset += line.len();
            continue;
        }
        if let Some(matched) = LIST_ITEM.captures(text) {
            let checkbox = matched.get(1)?;
            if checkbox.as_str() == " " {
                let start = offset + checkbox.start();
                ticked.replace_range(start..start + 1, "x");
            }
        }
        offset += line.len();
    }
    Some(ticked)
}

fn refined_stale(s: &Js, ctx: &Context) -> Found {
    let limit = ctx.refined_stale_days.unwrap_or(refined::STALE_DAYS);
    match refined::waiting(s).and_then(|w| w.days) {
        Some(days) if days.unsigned_abs() > limit => warn(format!(
            "In refined for {days} days, past the {limit}-day limit. Run story-ready: promote it to ready or name the remaining gap."
        )),
        _ => none(),
    }
}

fn title_present(s: &Js, _: &Context) -> Found {
    match s.get("title") {
        Js::Undefined => err("Story has no title."),
        Js::Str(t) if trim(t).is_empty() => err("Story has no title."),
        Js::Str(_) => none(),
        _ => Err("s.title?.trim is not a function".into()),
    }
}

fn statement_format(s: &Js, _: &Context) -> Found {
    if !needs_statement(s) || STATEMENT.is_match(&statement(s)) {
        return none();
    }
    err(r###""## Story" must read "As a <persona>, I want <goal>, so that <benefit>.""###)
}

fn statement_benefit(s: &Js, _: &Context) -> Found {
    match STATEMENT.captures(&statement(s)) {
        Some(m) if needs_statement(s) && m.get(3).is_none() => {
            err(r#"Statement has no "so that <benefit>". Without the why, value cannot be judged."#)
        }
        _ => none(),
    }
}

fn statement_persona(s: &Js, _: &Context) -> Found {
    let text = statement(s);
    match STATEMENT.captures(&text) {
        Some(m) if needs_statement(s) && GENERIC_PERSONA.is_match(trim(&m[1])) => warn(format!(
            r#"Generic persona "{}". Name who benefits (e.g. "billing admin", "first-time buyer")."#,
            trim(&m[1])
        )),
        _ => none(),
    }
}

fn ac_present(s: &Js, _: &Context) -> Found {
    if is_spike(s) || !acceptance_criteria(s).is_empty() {
        return none();
    }
    err("No acceptance criteria. A story nobody can test cannot be done.")
}

fn ac_gherkin(s: &Js, _: &Context) -> Found {
    if is_spike(s) {
        return none();
    }
    Ok(acceptance_criteria(s)
        .into_iter()
        .filter(|ac| !GHERKIN.is_match(ac))
        .map(|ac| {
            (
                Severity::Warning,
                format!(r#"Criterion is not Given/When/Then: "{ac}""#),
            )
        })
        .collect())
}

fn ac_vague(s: &Js, _: &Context) -> Found {
    Ok(acceptance_criteria(s)
        .into_iter()
        .filter_map(|ac| {
            let word = VAGUE.captures(&ac)?[1].to_owned();
            Some((
                Severity::Warning,
                format!(
                    r#"Vague word "{word}" in "{ac}". Replace it with a measurable threshold."#
                ),
            ))
        })
        .collect())
}

fn ac_count(s: &Js, _: &Context) -> Found {
    let n = acceptance_criteria(s).len();
    if n <= AC_MAX {
        return none();
    }
    warn(format!(
        "{n} acceptance criteria (> {AC_MAX}). The story is probably several stories; consider story-split."
    ))
}

/// ST-250: only refined/ready story|bug cards that already carry a persona field
/// are asked for the agent-facing Persona and AC verify commands.
fn agent_verifiable(s: &Js) -> bool {
    let kind = match s.get("type") {
        Js::Str(kind) => kind.as_str(),
        _ => "",
    };
    let persona = match s.get("persona") {
        Js::Str(persona) => trim(persona),
        _ => "",
    };
    matches!(s.get("status").string().as_str(), "refined" | "ready")
        && matches!(kind, "" | "story" | "bug")
        && !persona.is_empty()
}

fn persona_finding(ctx: &Context, message: String) -> Found {
    let severity = if ctx.persona_required {
        Severity::Error
    } else {
        Severity::Warning
    };
    Ok(vec![(severity, message)])
}

fn persona_playbook(s: &Js, ctx: &Context) -> Found {
    if !agent_verifiable(s) {
        return none();
    }
    let body = section(s, "Persona");
    if matches!(body, Js::Undefined) {
        return persona_finding(
            ctx,
            "Persona section is missing. Name who to test as and a Playbook path or `derive`."
                .into(),
        );
    }
    let body = body.string();
    let line = lines(&body).into_iter().find_map(|line| {
        let line = trim(line);
        let line = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .unwrap_or(line);
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case("playbook")
            .then(|| trim(value).to_owned())
    });
    let Some(value) = line else {
        return persona_finding(
            ctx,
            "Persona has no Playbook line. Name an existing playbook path or `derive`."
                .into(),
        );
    };
    if value.is_empty() || value.to_ascii_lowercase().contains("todo") {
        return persona_finding(
            ctx,
            "Persona still has a TODO Playbook. Name an existing path, `derive`, or N/A."
                .into(),
        );
    }
    none()
}

/// An AC's `verify:` may sit on the criterion line or on any indented line below it.
fn ac_verify(s: &Js, ctx: &Context) -> Found {
    if !agent_verifiable(s) {
        return none();
    }
    let raw = match section(s, "Acceptance Criteria") {
        Js::Undefined => String::new(),
        v => v.string(),
    };
    let items: Vec<&str> = lines(&raw)
        .into_iter()
        .filter(|line| LIST_ITEM.is_match(line))
        .collect();
    let base = criterion_level::base(items.iter().copied());
    let has_verify = |line: &str| line.contains("verify:") || line.contains("(test:");
    let mut missing = Vec::new();
    let mut current: Option<usize> = None;
    let mut verified = Vec::new();
    for line in lines(&raw) {
        let is_criterion = criterion_level::indent(line) == base
            && LIST_ITEM.captures(line).is_some_and(|m| m.get(1).is_some());
        if is_criterion {
            current = Some(verified.len());
            verified.push(has_verify(line));
        } else if let Some(index) = current {
            if has_verify(line) {
                verified[index] = true;
            }
        }
    }
    for (index, ok) in verified.iter().enumerate() {
        if !ok {
            missing.push(index + 1);
        }
    }
    if missing.is_empty() {
        return none();
    }
    let list = missing
        .iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let severity = if ctx.persona_required {
        Severity::Error
    } else {
        Severity::Warning
    };
    Ok(vec![(
        severity,
        format!(
            "AC {list} has no pasteable verify: command (or (test: …)). Add one so an agent can run it."
        ),
    )])
}

fn size_estimated(s: &Js, _: &Context) -> Found {
    let one_criterion_chore = is_str(s.get("type"), "chore") && acceptance_criteria(s).len() == 1;
    if is_spike(s) || one_criterion_chore || finite(s.get("size")).is_some() {
        return none();
    }
    err("Not estimated. Run story-estimate.")
}

fn size_small(s: &Js, _: &Context) -> Found {
    if is_str(s.get("status"), "split") && matches!(s.get("children"), Js::Arr(c) if !c.is_empty())
    {
        return none();
    }
    let Some(size) = finite(s.get("size")) else {
        return none();
    };
    let shown = s.get("size").string();
    if size >= SIZE_MAX {
        return err(format!(
            "Size {shown} >= {SIZE_MAX}: too big to finish in a sprint. Split it."
        ));
    }
    if size >= SIZE_WARN {
        return warn(format!(
            "Size {shown} is large. Look for a split before committing."
        ));
    }
    none()
}

fn value_scored(s: &Js, _: &Context) -> Found {
    if is_spike(s) {
        return none();
    }
    let missing: Vec<_> = ["value", "time_criticality", "risk_reduction"]
        .into_iter()
        .filter(|k| finite(s.get(k)).is_none())
        .collect();
    if missing.is_empty() {
        return none();
    }
    warn(format!(
        "Missing WSJF inputs: {}. story-pick cannot rank it.",
        missing.join(", ")
    ))
}

/// The string ids of a list field. Other elements are not links.
fn linked<'a>(s: &'a Js, key: &str) -> Vec<&'a str> {
    match s.get(key) {
        Js::Arr(items) => items
            .iter()
            .filter_map(|item| match item {
                Js::Str(id) => Some(id.as_str()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn local<'a>(stories: &'a [Js], id: &str) -> Option<&'a Js> {
    stories
        .iter()
        .rev()
        .find(|x| matches!(x.get("id"), Js::Str(own) if own == id))
}

/// Whether `id` belongs to another repository: it has a prefix that neither the story nor any
/// story of this backlog has.
fn foreign(id: &str, s: &Js, stories: &[Js]) -> bool {
    let Some(prefix) = prefix_of(id) else {
        return false;
    };
    let owned =
        |story: &Js| matches!(story.get("id"), Js::Str(own) if prefix_of(own) == Some(prefix));
    !owned(s) && !stories.iter().any(owned)
}

/// The finding for a linked id that this backlog does not hold. With the org, the id resolves
/// in another repository or is an error. Without it, an id of another repository is left to
/// `independent.foreign_unresolved`. An ambiguous id is left to `links.ambiguous`.
fn absent(
    id: &str,
    s: &Js,
    stories: &[Js],
    ctx: &Context,
    verb: &str,
    blocks: bool,
) -> Option<(Severity, String)> {
    let missing = || {
        if ctx
            .unmerged
            .is_some_and(|ids| ids.iter().any(|known| known == id))
        {
            return Some((
                Severity::Warning,
                format!("{verb} {id}, which exists only on an unmerged branch. Not independent until it merges."),
            ));
        }
        Some((
            Severity::Error,
            format!("{verb} {id}, which does not exist."),
        ))
    };
    match ctx.org.map(|org| org.resolve(id)) {
        Some(Resolved::Found(dep)) if blocks && !is_str(dep.get("status"), "done") => Some((
            Severity::Warning,
            format!(
                "{verb} {id} ({}). Not independent until it is done.",
                dep.get("status").string()
            ),
        )),
        Some(Resolved::Found(_) | Resolved::Ambiguous(_)) => None,
        Some(Resolved::Missing) => missing(),
        None if foreign(id, s, stories) => None,
        None => missing(),
    }
}

fn independent_deps(s: &Js, ctx: &Context) -> Found {
    let Some(stories) = ctx.stories else {
        return none();
    };
    let deps: &[Js] = match s.get("depends_on") {
        Js::Arr(deps) => deps,
        Js::Str(text) if !text.is_empty() => {
            return Err("s.depends_on.flatMap is not a function".into())
        }
        _ => &[],
    };
    let mut found: Vec<(Severity, String)> = deps
        .iter()
        .filter_map(|id| {
            match stories
                .iter()
                .rev()
                .find(|x| same_value_zero(x.get("id"), id))
            {
                None => match id {
                    Js::Str(text) => absent(text, s, stories, ctx, "Depends on", true),
                    _ => Some((
                        Severity::Error,
                        format!("Depends on {}, which does not exist.", id.string()),
                    )),
                },
                Some(dep) if is_str(dep.get("status"), "done") => None,
                Some(dep) => Some((
                    Severity::Warning,
                    format!(
                        "Depends on {} ({}). Not independent until it is done.",
                        id.string(),
                        dep.get("status").string()
                    ),
                )),
            }
        })
        .collect();
    // A related story is not a blocker: it must exist, and its status raises nothing.
    found.extend(
        linked(s, "relates_to")
            .into_iter()
            .filter(|id| local(stories, id).is_none())
            .filter_map(|id| absent(id, s, stories, ctx, "Relates to", false)),
    );
    Ok(found)
}

/// The ids a story links (depends_on, relates_to) and the ids its text names outside the
/// changelog (ST-226: what a lint of it can need from other repositories).
pub(crate) fn named_ids(s: &Js) -> (Vec<&str>, Vec<&str>) {
    let mut mentioned = Vec::new();
    for (name, content) in s.get("sections").props() {
        let Js::Str(text) = content else { continue };
        if name == "Changelog" {
            continue;
        }
        for found in STORY_ID.find_iter(text) {
            if !mentioned.contains(&found.as_str()) {
                mentioned.push(found.as_str());
            }
        }
    }
    (links(s), mentioned)
}

/// The story ids that `text` names, in order.
pub(crate) fn ids_in(text: &str) -> Vec<&str> {
    STORY_ID
        .find_iter(text)
        .map(|found| found.as_str())
        .collect()
}

/// Every id the story links, once each, in `depends_on` then `relates_to` order.
fn links(s: &Js) -> Vec<&str> {
    let mut ids = linked(s, "depends_on");
    ids.extend(linked(s, "relates_to"));
    let mut seen = Vec::new();
    ids.retain(|id| {
        let new = !seen.contains(id);
        seen.push(*id);
        new
    });
    ids
}

fn independent_foreign_unresolved(s: &Js, ctx: &Context) -> Found {
    let (Some(stories), None) = (ctx.stories, ctx.org) else {
        return none();
    };
    Ok(links(s)
        .into_iter()
        .filter(|id| local(stories, id).is_none() && foreign(id, s, stories))
        .map(|id| {
            (
                Severity::Warning,
                format!(
                    "{id} is in another repository, so this lint cannot check it. Run `story mcp` with a --root for each repository to check it."
                ),
            )
        })
        .collect())
}

fn links_ambiguous(s: &Js, ctx: &Context) -> Found {
    let Some(org) = ctx.org else {
        return none();
    };
    Ok(links(s)
        .into_iter()
        .filter_map(|id| match org.resolve(id) {
            Resolved::Ambiguous(keys) => Some((
                Severity::Error,
                format!(
                    "{id} is ambiguous: the repositories {} can each own it. One repository must declare each prefix.",
                    keys.join(", ")
                ),
            )),
            _ => None,
        })
        .collect())
}

static STORY_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z][A-Z0-9]*(?:-[A-Z][A-Z0-9]*)*-[0-9]+\b").unwrap());

/// A story of another repository that the text names but no link field lists. The changelog
/// is a record of past changes, so it is not searched.
fn links_prose_mention(s: &Js, ctx: &Context) -> Found {
    let (Some(org), Some(stories)) = (ctx.org, ctx.stories) else {
        return none();
    };
    let linked = links(s);
    let mut mentioned: Vec<&str> = Vec::new();
    for (name, content) in s.get("sections").props() {
        let Js::Str(text) = content else { continue };
        if name == "Changelog" {
            continue;
        }
        for found in STORY_ID.find_iter(text) {
            let id = found.as_str();
            let declared = prefix_of(id).is_some_and(|p| !org.owners(p).is_empty());
            let elsewhere = declared && foreign(id, s, stories);
            if elsewhere && !linked.contains(&id) && !mentioned.contains(&id) {
                mentioned.push(id);
            }
        }
    }
    Ok(mentioned
        .into_iter()
        .map(|id| {
            (
                Severity::Warning,
                format!(
                    "The text names {id}, a story of another repository, with no link. Add it to depends_on or relates_to."
                ),
            )
        })
        .collect())
}

/// A hosted server resolves a link through the prefix that each repository declares in the
/// registry. A story whose prefix its own repository does not declare cannot be the target of
/// a link, so it is an error.
fn links_undeclared_prefix(s: &Js, ctx: &Context) -> Found {
    let (Some(declared), Js::Str(id)) = (ctx.declared, s.get("id")) else {
        return Ok(Vec::new());
    };
    match prefix_of(id) {
        Some(prefix) if !declared.iter().any(|d| d == prefix) => Ok(vec![(
            Severity::Error,
            format!(
                "{id} has the prefix {prefix}, but the registry declares only {} for this repository. Add the prefix to the registry entry or give the story a declared prefix.",
                declared.join(", ")
            ),
        )]),
        _ => Ok(Vec::new()),
    }
}

fn sprint_format(s: &Js, _: &Context) -> Found {
    match s.get("sprint") {
        Js::Undefined => none(),
        Js::Str(id) if crate::sprint::valid_id(id) => none(),
        other => err(format!(
            "sprint must be YYYY-Snn (for example 2026-S23), got \"{}\".",
            other.string()
        )),
    }
}

fn built_by_value(s: &Js, _: &Context) -> Found {
    match s.get("built_by") {
        Js::Undefined => none(),
        Js::Str(kind) if crate::set::BUILDERS.contains(&kind.as_str()) => none(),
        _ => err(crate::set::BUILT_BY),
    }
}

fn spike_timebox(s: &Js, _: &Context) -> Found {
    if is_spike(s) && !truthy(s.get("timebox")) {
        return err("Spike has no timebox (e.g. timebox: 2d).");
    }
    none()
}

fn spike_question(s: &Js, _: &Context) -> Found {
    let answered = matches!(section(s, "Question"), Js::Str(q) if !trim(q).is_empty());
    if is_spike(s) && !answered {
        return err(r###"Spike has no "## Question" to answer."###);
    }
    none()
}

fn spike_unblocks(s: &Js, ctx: &Context) -> Found {
    let closed = ["done", "split", "archived"]
        .iter()
        .any(|c| is_str(s.get("status"), c));
    let Some(stories) = ctx.stories.filter(|_| is_spike(s) && !closed) else {
        return none();
    };
    // ST-242: a spike filed for a toil row unblocks that row's decision; the accept gate makes
    // it name the removing story or a recorded no.
    if matches!(s.get("toil"), Js::Str(task) if !task.is_empty()) {
        return none();
    }
    let id = s.get("id");
    for x in stories {
        let listed = match x.get("depends_on") {
            Js::Undefined => false,
            Js::Arr(deps) => deps.iter().any(|d| same_value_zero(d, id)),
            Js::Str(deps) => deps.contains(&id.string()),
            _ => return Err("x.depends_on?.includes is not a function".into()),
        };
        if listed {
            return none();
        }
    }
    if let (Some(org), Js::Str(id)) = (ctx.org, id) {
        if org.has_dependent(id) {
            return none();
        }
    }
    err(format!(
        "No story lists {} in depends_on. A spike must unblock a named story: link it, or archive the spike.",
        id.string()
    ))
}

fn state_machine_exists(s: &Js, ctx: &Context) -> Found {
    let machine = s.get("state_machine");
    let Some(root) = ctx.root.filter(|_| truthy(machine)) else {
        return none();
    };
    let path = match machine {
        Js::Str(path) => path,
        other => {
            let received = match other {
                Js::Num(n) if *n == 0.0 && n.is_sign_negative() => "type number (-0)".into(),
                Js::Num(_) => format!("type number ({})", other.string()),
                Js::Bool(b) => format!("type boolean ({b})"),
                Js::Arr(_) => "an instance of Array".into(),
                _ => "an instance of Object".into(),
            };
            return Err(format!(
                r#"The "paths[1]" argument must be of type string. Received {received}"#
            ));
        }
    };
    match place(root, path) {
        Place::Present => none(),
        Place::Missing => err(format!(
            "state_machine: {path} does not exist (paths are relative to the repo root). Write it with the state-machine skill."
        )),
        Place::Outside => err(format!(
            "state_machine: {path} is outside the repository (paths are relative to the repo root). Keep the model inside the repository."
        )),
    }
}

enum Place {
    Present,
    Missing,
    Outside,
}

/// Where a root-relative path lands. Symlinks are read, never followed, so nothing outside the
/// root is ever examined and an outside path reads the same whether or not it exists.
fn place(root: &Path, path: &str) -> Place {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let inside = |p: &Path| -> Option<Vec<std::ffi::OsString>> {
        let rest = config::resolve(p).ok()?;
        let rest = rest.strip_prefix(&root).ok()?;
        Some(rest.iter().rev().map(ToOwned::to_owned).collect())
    };
    let Some(mut pending) = inside(&root.join(path)) else {
        return Place::Outside;
    };
    let mut current = root.clone();
    let mut hops = 0;
    while let Some(part) = pending.pop() {
        let next = current.join(&part);
        let Ok(meta) = fs::symlink_metadata(&next) else {
            return Place::Missing;
        };
        if !meta.file_type().is_symlink() {
            current = next;
            continue;
        }
        hops += 1;
        let (true, Ok(link)) = (hops <= 40, fs::read_link(&next)) else {
            return Place::Missing;
        };
        let rest: PathBuf = pending.iter().rev().collect();
        let Some(resolved) = inside(&current.join(link).join(rest)) else {
            return Place::Outside;
        };
        pending = resolved;
        current = root.clone();
    }
    Place::Present
}

/// `story lint [id...] [--dir D] [--config C] [--json]`: exit 1 when any story is not ready.
pub fn run(args: &[String]) -> Result<(String, u8), Failure> {
    let flags = Flags::parse(args)?;
    let loaded = config::load(flags.value("config"))?;
    let settings =
        config::parse(&loaded.raw).map_err(|e| format!("{}: {e}", loaded.path.display()))?;
    let dir = list::backlog_dir(flags.value("dir"), &loaded.root, &settings)?;
    let all = list::stories(&dir, None)?;
    let targets = if flags.positional.is_empty() {
        all.clone()
    } else {
        show::require_all(&dir, &flags.positional)?
    };
    let unmerged = crate::next_id::reserved_ids(&dir).unwrap_or_default();
    let ctx = Context {
        stories: Some(&all),
        root: Some(&loaded.root),
        org: None,
        declared: None,
        refined_stale_days: refined_stale_days(&settings),
        persona_required: persona_required(&settings),
        unmerged: Some(&unmerged),
    };
    let mut results = Vec::new();
    for story in &targets {
        results.push((story, lint_story(story, &ctx)?));
    }
    // ST-242: the toil ledger is linted with the whole backlog, not with named stories.
    let toil = if flags.positional.is_empty() {
        crate::toil::project::lint_findings(&loaded.root, &settings, &all)?
    } else {
        None
    };
    let toil_failed = toil
        .as_ref()
        .is_some_and(|f| f.iter().any(|f| f.severity == Severity::Error));
    let code = u8::from(results.iter().any(|(_, f)| !ready(f)) || toil_failed);
    let output = if flags.has("json") {
        let mut entries: Vec<Js> = results.iter().map(|(s, f)| json(s, f)).collect();
        if let Some(findings) = &toil {
            entries.push(toil_json(findings));
        }
        Js::Arr(entries).json()
    } else if results.is_empty() && toil.is_none() {
        "No stories.".into()
    } else {
        results
            .iter()
            .map(|(s, f)| human(s, f))
            .chain(toil.as_deref().map(toil_human))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    Ok((format!("{output}\n"), code))
}

fn json(story: &Js, findings: &[Finding]) -> Js {
    let items = findings
        .iter()
        .map(|f| {
            Js::Obj(vec![
                ("rule".into(), Js::Str(f.rule.into())),
                ("invest".into(), Js::Str(f.invest.into())),
                ("severity".into(), Js::Str(f.severity.name().into())),
                ("message".into(), Js::Str(f.message.clone())),
            ])
        })
        .collect();
    Js::Obj(vec![
        ("id".into(), story.get("id").clone()),
        ("findings".into(), Js::Arr(items)),
        ("ready".into(), Js::Bool(ready(findings))),
        ("title".into(), story.get("title").clone()),
    ])
}

/// The toil entry of `story lint --json`, shaped like a story's entry with id `toil`.
fn toil_json(findings: &[crate::toil::rules::ToilFinding]) -> Js {
    let items = findings
        .iter()
        .map(|f| {
            Js::Obj(vec![
                ("rule".into(), Js::Str(f.rule.into())),
                ("invest".into(), Js::Str("toil".into())),
                ("severity".into(), Js::Str(f.severity.name().into())),
                ("message".into(), Js::Str(f.message.clone())),
                ("task".into(), f.task.clone().map_or(Js::Undefined, Js::Str)),
            ])
        })
        .collect();
    let ready = !findings.iter().any(|f| f.severity == Severity::Error);
    Js::Obj(vec![
        ("id".into(), Js::Str("toil".into())),
        ("findings".into(), Js::Arr(items)),
        ("ready".into(), Js::Bool(ready)),
        ("title".into(), Js::Str("Toil ledger".into())),
    ])
}

fn toil_human(findings: &[crate::toil::rules::ToilFinding]) -> String {
    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let verdict = if errors == 0 { "OK" } else { "NOT OK" };
    let head = format!(
        "toil  Toil ledger  {verdict} ({errors} errors, {} warnings)",
        findings.len() - errors
    );
    std::iter::once(head)
        .chain(findings.iter().map(|f| {
            format!(
                "  {:<7} [toil] {:<25} {}",
                f.severity.name(),
                f.rule,
                f.message
            )
        }))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `formatLint`.
fn human(story: &Js, findings: &[Finding]) -> String {
    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let verdict = if ready(findings) {
        "READY"
    } else {
        "NOT READY"
    };
    let head = format!(
        "{}  {}  {verdict} ({errors} errors, {} warnings)",
        story.get("id").string(),
        story.get("title").string(),
        findings.len() - errors
    );
    std::iter::once(head)
        .chain(findings.iter().map(|f| {
            format!(
                "  {:<7} [{}] {:<20} {}",
                f.severity.name(),
                f.invest,
                f.rule,
                f.message
            )
        }))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `team.refinedStaleDays` from validated settings.
pub(crate) fn refined_stale_days(settings: &serde_json::Value) -> Option<u64> {
    settings["team"]["refinedStaleDays"]
        .as_f64()
        .map(|n| n as u64)
}

/// True when any `definitionOfReady` line asks for persona/verify evidence.
pub(crate) fn persona_required(settings: &serde_json::Value) -> bool {
    settings["definitionOfReady"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|line| line.as_str())
        .any(|line| {
            line.split(|c: char| !c.is_ascii_alphabetic())
                .any(|word| word.eq_ignore_ascii_case("persona"))
        })
}

#[cfg(test)]
mod criteria_tests {
    use super::*;

    #[test]
    fn an_indented_note_belongs_to_the_criterion_above_it() {
        let raw = "- [ ] Given one\n  - Note: about one\n- [x] Given two\n";
        let ticked = tick_criteria(raw).expect("every criterion has a checkbox");
        assert_eq!(
            ticked,
            "- [x] Given one\n  - Note: about one\n- [x] Given two\n"
        );
        let indented = "  - [ ] Given one\n  - [ ] Given two";
        assert_eq!(
            tick_criteria(indented).as_deref(),
            Some("  - [x] Given one\n  - [x] Given two")
        );
        assert_eq!(tick_criteria("- [ ] Given one\n- no box"), None);
    }

    #[test]
    fn a_spike_filed_for_a_toil_row_unblocks_that_row() {
        let spike = crate::lenient_story::parse(
            "---\nid: ST-009\ntitle: Spike\nstatus: draft\ntype: spike\ntoil: renumber-ids\n---\n",
        )
        .unwrap();
        let stories = [spike.clone()];
        let ctx = Context {
            stories: Some(&stories),
            ..Context::default()
        };
        assert_eq!(spike_unblocks(&spike, &ctx), Ok(Vec::new()));
    }
}
