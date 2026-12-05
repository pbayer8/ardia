use std::sync::Arc;

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::mock::MockCall;
use ardia_engine::{BrowserEngine, MockBrowserEngine};
use ardia_state::actions::Action;
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::settings::SettingsPatch;
use ardia_state::{BrowserState, BrowserStore};
use ardia_ui::UiHost;
use serde_json::{Value, json};

const POLICY: &str = "Remote debugging is turned off by your administrator.";

fn coordinator(
    setup: impl FnOnce(&MockBrowserEngine),
) -> (Arc<MockBrowserEngine>, Arc<AppCoordinator>) {
    let store = Arc::new(BrowserStore::in_memory(
        BrowserState::from_session(
            SessionData::fresh(LoadOptions::default()),
            1_795_000_000_000,
        ),
        IdGen::with_launch("pc"),
    ));
    let engine = Arc::new(MockBrowserEngine::started());
    setup(&engine);
    let shared: Arc<dyn BrowserEngine> = engine.clone();
    let app = AppCoordinator::new(store, shared, CoordinatorConfig::default());
    app.start();
    pump(&app);
    (engine, app)
}

fn pump(app: &AppCoordinator) {
    for _ in 0..12 {
        if app.pump().rounds == 0 {
            break;
        }
    }
}

fn turn_on(app: &AppCoordinator) {
    app.dispatch_action(Action::UpdateSettings {
        patch: SettingsPatch::new().set("cliControl", true),
        from_sync: false,
    })
    .unwrap();
    pump(app);
}

fn sent(engine: &MockBrowserEngine) -> Vec<Value> {
    engine
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            MockCall::Service { name, args, .. } if name == "ac_cli_control" => Some(args),
            _ => None,
        })
        .collect()
}

#[test]
fn a_refused_start_turns_control_back_off_and_keeps_the_reason() {
    let (engine, app) = coordinator(|engine| {
        engine.set_service_handler("ac_cli_control", |_, _| {
            Ok(json!({ "state": "off", "connections": 0, "generation": 0, "reason": POLICY }))
        });
    });
    turn_on(&app);
    assert!(!app.store().snapshot().settings.cli_control);
    assert_eq!(
        UiHost::program_control_note(app.as_ref()).as_deref(),
        Some(POLICY)
    );
    assert_eq!(
        sent(&engine),
        vec![json!({}), json!({ "on": true }), json!({ "on": false })]
    );
}

#[test]
fn a_start_that_never_got_an_answer_turns_control_off_with_its_error() {
    let (_, app) = coordinator(|engine| {
        engine.set_service_handler("ac_cli_control", |_, args| {
            if args.get("on").and_then(Value::as_bool) == Some(true) {
                Err(ardia_engine::EngineError::Failed(
                    "the control server call failed".to_owned(),
                ))
            } else {
                Ok(json!({ "state": "off", "connections": 0, "generation": 0 }))
            }
        });
    });
    turn_on(&app);
    assert!(!app.store().snapshot().settings.cli_control);
}

#[test]
fn a_start_that_works_stays_on_and_says_so() {
    let (_, app) = coordinator(|engine| {
        engine.set_service_handler("ac_cli_control", |_, args| {
            let on = args.get("on").and_then(Value::as_bool) == Some(true);
            Ok(json!({ "state": if on { "on" } else { "off" }, "connections": 0, "generation": 1 }))
        });
    });
    turn_on(&app);
    assert!(app.store().snapshot().settings.cli_control);
    assert_eq!(
        UiHost::program_control_note(app.as_ref()).as_deref(),
        Some("On. Nothing is connected.")
    );
}

#[test]
fn an_engine_without_the_control_service_leaves_the_choice_alone() {
    let (engine, app) = coordinator(|_| {});
    turn_on(&app);
    assert!(app.store().snapshot().settings.cli_control);
    assert_eq!(sent(&engine), vec![json!({}), json!({ "on": true })]);
}
