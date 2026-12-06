//! `story new`: Node's `createStory` writing a draft story file with the next free id. Like
//! Node, it never contacts a tracker; `story push` publishes the story afterwards.

use crate::{
    adoption_apply,
    config::{self, Flags},
    js_number,
    lenient_story::{trim, Js},
    list::{self, backlog_dir, CreateError},
    next_id::{format_id, next_id, number},
    story_images::{self, Image},
    Failure,
};
use chrono::Utc;
use std::path::Path;

pub(crate) const TYPES: [&str; 4] = ["story", "spike", "bug", "chore"];
const STATEMENT_TODO: &str = "TODO: As a <persona>, I want <goal>, so that <benefit>.";
const PERSONA_TODO: &str = "- Who: TODO: name who to test as (the product user)\n\
     - Sign in as: TODO: role or account, no secrets (or N/A)\n\
     - Playbook: TODO: path to an existing playbook, or derive\n\
     - Success: TODO: the observable outcome for this persona";

pub fn run(args: &[String]) -> Result<String, Failure> {
    let flags = Flags::parse(args)?;
    let loaded = config::load(flags.value("config"))?;
    let settings =
        config::parse(&loaded.raw).map_err(|e| format!("{}: {e}", loaded.path.display()))?;
    let dir = backlog_dir(flags.value("dir"), &loaded.root, &settings)?;
    let prefix = match flags.value("prefix") {
        Some(prefix) => prefix.to_owned(),
        None => std::env::var("STORY_TIME_PREFIX")
            .unwrap_or_else(|_| settings["prefix"].as_str().unwrap_or("ST").to_owned()),
    };
    let images = story_images::from_paths(&flags.values("image").unwrap_or_default())?;
    let _lock = adoption_apply::lock_for_write(&loaded.root)?;
    let date = Utc::now().format("%Y-%m-%d").to_string();
    let story = match flags.value("toil") {
        // ST-242: a spike for a toil row, opened through the spike saga.
        Some(task) => {
            if flags.value("type").is_some_and(|t| t != "spike") {
                return Err("--toil files a spike; leave out --type or use --type spike.".into());
            }
            if !images.is_empty() {
                return Err("--toil does not take --image; add images with story set.".into());
            }
            let tracker = crate::toil::project::BacklogSpikes {
                dir: &dir,
                prefix: &prefix,
                date: &date,
                args,
                created: Default::default(),
            };
            let (story, created) =
                crate::toil::project::new_spike(&loaded.root, &settings, &tracker, task)?;
            if !created && !flags.has("json") {
                let id = story.get("id").string();
                return Ok(format!(
                    "{id} is already the open spike for the toil row {task}.\n"
                ));
            }
            story
        }
        None => {
            create(&flags, &images, &dir, &prefix, &date, usize::MAX, 0.0).map_err(String::from)?
        }
    };
    let id = story.get("id").string();
    Ok(if flags.has("json") {
        format!("{}\n", story.json())
    } else {
        format!("{id} created: {}\n", dir.join(format!("{id}.md")).display())
    })
}

/// `createStory` followed by `FileSystemStoryRepository.save`, except that an id another process
/// took after `next_id` read the backlog is skipped instead of overwritten, for at most
/// `attempts` ids; then the last id taken is the error. The number of the id is above `floor`,
/// for a caller that knows ids the backlog directory does not hold.
///
/// `images` are already validated. They are written after the story file, under its id; a
/// failed image write removes the story file again, so the call is all or nothing (ST-218).
pub(crate) fn create(
    flags: &Flags,
    images: &[Image],
    dir: &Path,
    prefix: &str,
    date: &str,
    attempts: usize,
    floor: f64,
) -> Result<Js, CreateError> {
    let title = flags
        .value("title")
        .map(trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| CreateError::Other("A story needs a title.".into()))?;
    let kind = flags.value("type").unwrap_or("story");
    if !TYPES.contains(&kind) {
        return Err(CreateError::Other(format!(
            "Unknown type \"{kind}\". Use one of: {}.",
            TYPES.join(", ")
        )));
    }
    let text = |key: &str| Js::Str(key.into());
    let bullets = flags
        .values("ac")
        .unwrap_or_default()
        .iter()
        .map(|a| format!("- [ ] {a}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut sections: Vec<(String, Js)> = Vec::new();
    if kind == "spike" {
        let question = flags
            .value("question")
            .unwrap_or("TODO: the one question this spike answers.");
        sections.push(("Question".into(), text(question)));
        let exit = if bullets.is_empty() {
            "- [ ] TODO: decision recorded with evidence"
        } else {
            &bullets
        };
        sections.push(("Exit Criteria".into(), text(exit)));
    } else {
        let statement = flags.value("statement").unwrap_or(STATEMENT_TODO);
        sections.push(("Story".into(), text(statement)));
        sections.push(("Persona".into(), text(PERSONA_TODO)));
        if !bullets.is_empty() {
            sections.push(("Acceptance Criteria".into(), text(&bullets)));
        }
    }
    if let (true, Some(_)) = (kind == "spike", flags.value("toil")) {
        sections.push(("Trust Pyramid".into(), text(crate::toil::spike::PYRAMID)));
    }
    sections.push(("Changelog".into(), text(&changelog(flags, date))));

    let mut taken = (floor, String::new());
    for _ in 0..attempts {
        let next = next_id(dir, prefix).map_err(CreateError::Other)?;
        let n = number(&next, prefix).unwrap_or(0.0).max(taken.0 + 1.0);
        let id = format_id(prefix, n);
        let mut with_images = sections.clone();
        if !images.is_empty() {
            let at = with_images.len() - 1;
            with_images.insert(
                at,
                (
                    story_images::SECTION.into(),
                    text(&story_images::section(&id, images, 0)),
                ),
            );
        }
        let story = draft(flags, &id, title, kind, date, &with_images);
        match list::create(dir, &story) {
            Ok(()) => {
                if let Err(error) = story_images::save(dir, &id, images, 0) {
                    let _ = std::fs::remove_file(dir.join(format!("{id}.md")));
                    return Err(CreateError::Other(error));
                }
                return Ok(story);
            }
            Err(CreateError::Taken(message)) => taken = (n, message),
            Err(error) => return Err(error),
        }
    }
    Err(CreateError::Taken(taken.1))
}

/// The first changelog lines. A size set at creation logs `set size=N`, as `story set` does, so
/// velocity counts the story's points (ST-206).
fn changelog(flags: &Flags, date: &str) -> String {
    let mut log = format!("- {date} created");
    if let Some(size) = flags.value("size") {
        let size = js_number::to_string(js_number::string_to_number(size));
        log.push_str(&format!("\n- {date} set size={size}"));
    }
    log
}

fn draft(
    flags: &Flags,
    id: &str,
    title: &str,
    kind: &str,
    date: &str,
    sections: &[(String, Js)],
) -> Js {
    let text = |key: &str| Js::Str(key.into());
    let mut fields = vec![
        ("id".to_owned(), text(id)),
        ("title".into(), text(title)),
        ("status".into(), text("draft")),
        ("type".into(), text(kind)),
    ];
    for key in ["epic", "persona", "toil"] {
        if let Some(value) = flags.value(key) {
            fields.push((key.into(), text(value)));
        }
    }
    for (field, flag) in [
        ("value", "value"),
        ("time_criticality", "time-criticality"),
        ("risk_reduction", "risk-reduction"),
        ("size", "size"),
    ] {
        if let Some(value) = flags.value(flag) {
            fields.push((field.into(), Js::Num(js_number::string_to_number(value))));
        }
    }
    if let Some(timebox) = flags.value("timebox") {
        fields.push(("timebox".into(), text(timebox)));
    }
    fields.extend([
        ("depends_on".into(), Js::Arr(Vec::new())),
        ("created".into(), text(date)),
        ("updated".into(), text(date)),
        ("sections".into(), Js::Obj(sections.to_vec())),
    ]);
    Js::Obj(fields)
}
