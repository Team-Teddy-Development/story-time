//! ST-258: the Japanese delivery models attach to Story Time's lifecycle without
//! breaking Node lint parity. varsity-home owns the canonical 13 ADRs.

use std::{fs, path::PathBuf};

fn repo_file(path: &str) -> String {
    let full = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    fs::read_to_string(&full).unwrap_or_else(|e| panic!("{}: {e}", full.display()))
}

fn skill(name: &str) -> String {
    repo_file(&format!("skills/{name}/SKILL.md"))
}

fn position(text: &str, needle: &str) -> usize {
    text.find(needle)
        .unwrap_or_else(|| panic!("missing instruction: {needle}"))
}

#[test]
fn the_adr_maps_the_delivery_subset_to_the_canonical_home_adrs() {
    let adr = repo_file("docs/adr/0010-japanese-delivery-models.md");
    for required in [
        "Accepted by the owner on 2026-12-05",
        "varsity-home",
        "0017",
        "0029",
        "**story-map**",
        "**retrospective**",
        "**story-accept**",
        "**story-kickoff**",
        "**refinement**",
        "**acceptance-criteria**",
    ] {
        position(&adr, required);
    }
    for concept in [
        "Fu",
        "Root cause",
        "Ringi",
        "Hansei",
        "Omotenashi",
        "Kaizen",
        "Gemba",
        "Wabi-sabi",
        "Ma",
    ] {
        assert!(adr.contains(concept), "ADR does not map {concept}");
    }
    for not_copied in [
        "radical pivots",
        "diversification",
        "Chowa and Kyosei",
        "Shinise",
    ] {
        position(&adr, not_copied);
    }
    position(&adr, "byte for byte");
}

#[test]
fn story_map_names_the_fu_problem_and_measure_before_the_backbone() {
    let text = skill("story-map");
    let fu = position(&text, "**Fu**");
    assert!(
        fu < position(&text, "## 2. Backbone"),
        "Fu comes before the backbone"
    );
    position(&text, "Problem:");
    position(&text, "Measure:");
}

#[test]
fn bug_kickoff_finds_the_first_wrong_state_before_the_first_test() {
    let text = skill("story-kickoff");
    let root_cause = position(&text, "**Root cause**");
    position(&text, "first wrong state");
    let first_test = position(&text, "Write the **first** test");
    assert!(
        root_cause < first_test,
        "root cause precedes the first red test"
    );
}

#[test]
fn retrospective_is_a_hansei_kai_with_the_missing_stretch_and_wabi_sabi() {
    let text = skill("retrospective");
    position(&text, "Hansei-kai");
    position(&text, "## What was missing");
    position(&text, "No problems");
    position(&text, "Kaizen");
    position(&text, "Wabi-sabi");
    position(&text, "success");
}

#[test]
fn acceptance_requires_gemba_and_records_accepted_imperfections() {
    let text = skill("story-accept");
    position(&text, "**Gemba**");
    position(&text, "Observation:");
    position(&text, "Wabi-sabi");
    position(&text, "review condition");
}

#[test]
fn refinement_and_story_map_record_ringi_and_ma_for_contested_decisions() {
    for name in ["refinement", "story-map"] {
        let text = skill(name);
        position(&text, "Ringi");
        position(&text, "consulted:");
        position(&text, "Ma");
        position(&text, "opened:");
        position(&text, "interval:");
    }
}

#[test]
fn user_facing_criteria_include_the_omotenashi_recovery_path() {
    let text = skill("acceptance-criteria");
    position(&text, "Omotenashi");
    position(&text, "recovery");
}

#[test]
fn no_long_dashes_in_the_changed_surfaces() {
    for text in [
        repo_file("docs/adr/0010-japanese-delivery-models.md"),
        skill("retrospective"),
        skill("story-accept"),
        skill("refinement"),
        skill("acceptance-criteria"),
    ] {
        assert!(!text.contains('\u{2014}'), "no em dash in changed surfaces");
        assert!(!text.contains('\u{2013}'), "no en dash in changed surfaces");
    }
    for name in ["story-map", "story-kickoff"] {
        let text = skill(name);
        let added = text
            .split("## Japanese delivery models")
            .nth(1)
            .unwrap_or("");
        assert!(
            !added.contains('\u{2014}'),
            "no em dash in the added {name} section"
        );
        assert!(
            !added.contains('\u{2013}'),
            "no en dash in the added {name} section"
        );
    }
}
