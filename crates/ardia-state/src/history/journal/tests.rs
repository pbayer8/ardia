use super::*;
use crate::actions::{Action, NewTab};
use crate::ids::IdGen;
use crate::persistence::session::{LoadOptions, SESSION, SessionData};
use crate::settings::SettingsPatch;
use crate::store::load_state;
use crate::windows::WindowKind;
use serde_json::{Value, json};

fn fixture() -> (tempfile::TempDir, DataDir, ProfileId) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = DataDir::new(tmp.path());
    let mut state = BrowserState::from_session(SessionData::fresh(LoadOptions::default()), 1);
    let ids = IdGen::with_launch("history");
    let window = state
        .apply(
            Action::OpenWindow {
                kind: WindowKind::Main,
                profile: None,
                url: None,
                frame: None,
            },
            10,
            &ids,
        )
        .unwrap()
        .window
        .unwrap();
    for (at, url) in [(20, "https://one.example/"), (30, "https://two.example/")] {
        state
            .apply(
                Action::NewTab {
                    window: window.clone(),
                    tab: NewTab {
                        url: Some(url.into()),
                        ..NewTab::default()
                    },
                },
                at,
                &ids,
            )
            .unwrap();
    }
    state
        .apply(
            Action::UpdateSettings {
                patch: SettingsPatch::new().set("historyTimeMachine", true),
                from_sync: false,
            },
            40,
            &ids,
        )
        .unwrap();
    let profile = state.windows[&window].profile_id.clone();
    dir.write_private_atomic(
        SESSION,
        &serde_json::to_vec(&state.to_session_value()).unwrap(),
    )
    .unwrap();
    JournalFiles::default().save(&dir, &state, 100).unwrap();
    (tmp, dir, profile)
}

fn edit_journal(dir: &DataDir, profile: &ProfileId, edit: impl FnOnce(&mut Value)) {
    let file = name(profile);
    let mut json = serde_json::from_slice(&dir.read(&file, MAX_BYTES).unwrap().unwrap()).unwrap();
    edit(&mut json);
    dir.write_private_atomic(&file, &serde_json::to_vec(&json).unwrap())
        .unwrap();
}

fn visits<'a>(state: &'a BrowserState, profile: &ProfileId) -> Vec<&'a TabVisit> {
    state
        .history_of(profile)
        .unwrap()
        .tab_visits()
        .map(|(_, v)| v)
        .collect()
}

#[test]
fn reopening_marks_only_the_interval_between_observations_and_persists_it() {
    let (_tmp, dir, profile) = fixture();
    let (state, _, mut files) = load_state(&dir, LoadOptions::default(), 200);
    let reopened = visits(&state, &profile);
    assert_eq!(reopened.len(), 2);
    for v in &reopened {
        assert_eq!(v.moves.len(), 2);
        assert_eq!(v.moves[0], (101, None));
        assert_eq!(v.moves[1].0, 200);
        assert_eq!(v.restart_gaps, [(101, 200)]);
        assert_eq!(
            v.restart_placements(0),
            Some((&v.placement, v.moves[1].1.as_ref().unwrap()))
        );
    }
    files.journals.save(&dir, &state, 300).unwrap();
    let disk: Value =
        serde_json::from_slice(&dir.read(&name(&profile), MAX_BYTES).unwrap().unwrap()).unwrap();
    for row in disk["visits"].as_array().unwrap() {
        assert_eq!(row["visit"]["moves"][0], json!([101, null]));
        assert_eq!(row["visit"]["restart_gaps"], json!([[101, 200]]));
    }
    let (again, _, _) = load_state(&dir, LoadOptions::default(), 400);
    for (before, after) in reopened.iter().zip(visits(&again, &profile)) {
        assert_eq!(before.moves, after.moves[..2]);
        assert_eq!(after.restart_gaps, [(101, 200), (301, 400)]);
        assert_eq!(after.moves[2], (301, None));
        assert_eq!(after.moves[3].0, 400);
    }
}

#[test]
fn paused_closed_redacted_or_contradictory_layouts_remain_unknown() {
    for reason in [
        "paused", "closed", "redacted", "window", "page", "missing", "lifetime",
    ] {
        let (_tmp, dir, profile) = fixture();
        edit_journal(&dir, &profile, |j| {
            let visit = &j["visits"][0]["visit"];
            let tab = visit["tab"].clone();
            let mut placement = visit["placement"].clone();
            let mut page = visit["url"].clone();
            match reason {
                "paused" => j["visits"][0]["visit"]["moves"] = json!([[90, null]]),
                "closed" => j["visits"][0]["visit"]["ended"] = json!([120, "Closed"]),
                "redacted" => j["redacted"] = json!(true),
                "lifetime" => j["visits"][0]["visit"]["opened_at"] = json!(5),
                _ => {
                    if reason == "window" {
                        placement["window"] = json!("elsewhere");
                    }
                    if reason == "page" {
                        page = json!("https://changed.example/");
                    }
                    let mut rows = vec![
                        json!({"tab":tab, "profile_since":null, "generation":0, "created_at":null, "url":page, "pin_home":null, "title":"", "placement":placement}),
                    ];
                    if reason == "missing" {
                        rows.clear();
                    }
                    j["layout_consumed"] = json!(true);
                    j["layouts"] = json!([{"at":150, "complete":true, "tabs":rows}]);
                }
            }
        });
        let (state, _, _) = load_state(&dir, LoadOptions::default(), 200);
        let reopened = visits(&state, &profile);
        assert!(reopened[0].restart_gaps.is_empty(), "{reason}");
        if reason == "lifetime" {
            assert_eq!(reopened.len(), 3);
            assert_eq!(reopened[0].moves, [(101, None)]);
        }
    }
}

#[test]
fn coincident_pauses_in_old_journals_remain_unknown_after_an_upgrade() {
    let (_tmp, dir, profile) = fixture();
    edit_journal(&dir, &profile, |j| {
        for row in j["visits"].as_array_mut().unwrap() {
            let v = &mut row["visit"];
            assert!(v.get("restart_gaps").is_none());
            v["moves"] = json!([[51, null], [80, v["placement"]]]);
        }
    });
    let (state, _, _) = load_state(&dir, LoadOptions::default(), 200);
    for v in visits(&state, &profile) {
        assert!(v.restart_placements(0).is_none());
        assert_eq!(v.restart_gaps, [(101, 200)]);
    }
}

#[test]
fn a_saved_close_blocks_continuity_even_if_the_recovered_session_contains_the_tab() {
    let (_tmp, dir, profile) = fixture();
    let (state, _, _) = load_state(&dir, LoadOptions::default(), 200);
    let id = visits(&state, &profile)[0].tab.clone();
    let tab = &state.tabs[&id];
    let mut session = state.to_session_value();
    session["closedTabs"] = json!([{
        "kind":"tab", "id":"closed-fixture", "tab":tab.snapshot(), "tabId":id,
        "windowId":tab.window_id, "index":0, "group":null, "closedAt":95
    }]);
    dir.write_private_atomic(SESSION, &serde_json::to_vec(&session).unwrap())
        .unwrap();
    let (recovered, _, _) = load_state(&dir, LoadOptions::default(), 250);
    assert!(recovered.tabs.contains_key(&id));
    for v in visits(&recovered, &profile) {
        assert_eq!(v.restart_gaps.is_empty(), v.tab == id);
    }
}

#[test]
fn pruning_compaction_and_erasure_invalidate_the_original_witnesses() {
    let (_tmp, dir, profile) = fixture();
    let (state, _, _) = load_state(&dir, LoadOptions::default(), 200);
    let original = state.history_of(&profile).unwrap();
    let mut erased = original.as_ref().clone();
    erased.remove_between(140, 160);
    assert!(erased.tab_visits().all(|(_, v)| v.restart_gaps.is_empty()));

    let mut pruned = original.as_ref().clone();
    let mut missing = pruned.tab_visits[0].clone();
    Arc::make_mut(&mut missing.visit).at = 150;
    Arc::make_mut(&mut pruned.tab_visits).push_back(missing);
    pruned.retain_tab_evidence(None, |row| row.visit.at != 150);
    assert!(pruned.tab_visits[0].visit.restart_gaps.is_empty());
    assert_eq!(pruned.tab_visits[1].visit.restart_gaps, [(101, 200)]);

    let mut compacted = original.tab_visits[0].visit.as_ref().clone();
    compacted
        .moves
        .extend((201..500).map(|at| (at, Some(compacted.placement.clone()))));
    compacted.limit_moves();
    assert!(compacted.restart_gaps.is_empty());
    assert_eq!(compacted.moves[0], (101, None));
}
