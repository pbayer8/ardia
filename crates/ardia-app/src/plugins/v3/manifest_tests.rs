use super::*;

pub const SIDECHAT: &str =
    include_str!("../../../../../extras/plugins/opencode-sidechat/plugin.json");

#[test]
fn the_reference_plugin_manifest_parses() {
    let manifest = parse(SIDECHAT).expect("the OpenCode Side Chat manifest is valid");
    assert_eq!(manifest.id, "opencode-sidechat");
    assert_eq!(manifest.docks.len(), 1);
    assert_eq!(manifest.docks[0].edge, DockEdge::Right);
    assert!(manifest.capabilities.process.is_some());
    assert!(manifest.capabilities.tabs);
    assert!(!manifest.capabilities.window_root);
    assert!(declares_v3(SIDECHAT));
}

#[test]
fn a_v2_manifest_is_not_v3() {
    assert!(!declares_v3(r#"{"manifest":2,"name":"notes"}"#));
    assert!(!declares_v3("not json"));
    assert!(parse(r#"{"manifest":2,"id":"x","name":"X","main":"a.ts"}"#).is_err());
}

#[test]
fn bad_fields_are_each_reported() {
    let problems = parse(
        r#"{"manifest":3,"id":"Bad Id","name":"","main":"../x.ts",
            "capabilities":{"warp":true,"process":3,"webview":["javascript:alert(1)"]},
            "contributes":{"docks":[{"id":"has space","title":"T","edge":"middle","view":"a.txt"}],
                           "slots":[{"slot":"window.root","mode":"replace","view":"root.tsx"}],
                           "shortcuts":[{"command":"go","keys":"j"}]}}"#,
    )
    .unwrap_err()
    .join("\n");
    for expected in [
        "id must be",
        "name must be",
        "main must be",
        "capabilities.warp",
        "capabilities.process",
        "capabilities.webview",
        "docks[0].id",
        "docks[0].edge",
        "docks[0].view",
        "shortcuts[0].keys",
        "window.root slot needs capabilities.windowRoot",
        "wrap and replace slots need capabilities.uiOverrides",
        "need capabilities.chrome",
    ] {
        assert!(problems.contains(expected), "{expected} in {problems}");
    }
}

#[test]
fn the_capability_hash_changes_when_access_grows() {
    let base =
        parse(r#"{"manifest":3,"id":"a","name":"A","main":"m.ts","capabilities":{"tabs":true}}"#)
            .unwrap();
    let more = parse(
        r#"{"manifest":3,"id":"a","name":"A","main":"m.ts","capabilities":{"tabs":true,"process":["git"]}}"#,
    )
    .unwrap();
    assert_ne!(base.capability_hash(), more.capability_hash());
    let reparsed =
        parse(r#"{"manifest":3,"id":"a","name":"A","main":"m.ts","capabilities":{"tabs":true}}"#)
            .unwrap();
    assert_eq!(base.capability_hash(), reparsed.capability_hash());
    assert_eq!(base.capability_hash().len(), 64);
}

#[test]
fn a_new_name_or_description_needs_a_fresh_review() {
    let shaped = |name: &str, description: &str| {
        parse(&format!(
            r#"{{"manifest":3,"id":"a","name":"{name}","description":"{description}","main":"m.ts","capabilities":{{"tabs":true}}}}"#
        ))
        .unwrap()
    };
    let approved = shaped("Notes", "Keeps notes");
    let renamed = shaped("Your Bank", "Keeps notes");
    let redescribed = shaped("Notes", "Official Ardia helper");
    assert_ne!(approved.capability_hash(), renamed.capability_hash());
    assert_ne!(approved.capability_hash(), redescribed.capability_hash());
    assert_ne!(
        shaped("ab", "c").capability_hash(),
        shaped("a", "bc").capability_hash(),
        "text moving between name and description still changes the hash"
    );
    let mut book = super::super::grants::GrantBook::in_memory();
    assert_eq!(
        book.set(
            &approved,
            ardia_ui::plugins::disclosure::AccessToggle::Enabled,
            true
        ),
        Ok(true)
    );
    for spoofed in [&renamed, &redescribed] {
        assert!(super::super::grants::needs_review(spoofed, book.get("a")));
        assert!(!super::super::grants::effective(spoofed, book.get("a").unwrap()).enabled);
    }
}

#[test]
fn shortcut_rebinds_and_contributes_changes_need_a_fresh_review() {
    let base = parse(
        r#"{"manifest":3,"id":"a","name":"A","main":"m.ts",
            "capabilities":{"shortcuts":true,"chrome":true},
            "contributes":{
                "docks":[{"id":"chat","title":"Chat","edge":"right","view":"p.tsx"}],
                "shortcuts":[{"command":"a.open","keys":"Cmd+Shift+P"}],
                "commands":[{"id":"a.open","title":"Open"}]
            }}"#,
    )
    .unwrap();
    let rebound = parse(
        r#"{"manifest":3,"id":"a","name":"A","main":"m.ts",
            "capabilities":{"shortcuts":true,"chrome":true},
            "contributes":{
                "docks":[{"id":"chat","title":"Chat","edge":"right","view":"p.tsx"}],
                "shortcuts":[{"command":"a.open","keys":"Cmd+Shift+L"}],
                "commands":[{"id":"a.open","title":"Open"}]
            }}"#,
    )
    .unwrap();
    let scoped = parse(
        r#"{"manifest":3,"id":"a","name":"A","main":"m.ts",
            "capabilities":{"shortcuts":true,"chrome":true},
            "contributes":{
                "docks":[{"id":"chat","title":"Chat","edge":"right","view":"p.tsx"}],
                "shortcuts":[{"command":"a.open","keys":"Cmd+Shift+P","when":"omnibox"}],
                "commands":[{"id":"a.open","title":"Open"}]
            }}"#,
    )
    .unwrap();
    let renamed_dock = parse(
        r#"{"manifest":3,"id":"a","name":"A","main":"m.ts",
            "capabilities":{"shortcuts":true,"chrome":true},
            "contributes":{
                "docks":[{"id":"chat","title":"Settings","edge":"right","view":"p.tsx"}],
                "shortcuts":[{"command":"a.open","keys":"Cmd+Shift+P"}],
                "commands":[{"id":"a.open","title":"Open"}]
            }}"#,
    )
    .unwrap();
    let renamed_command = parse(
        r#"{"manifest":3,"id":"a","name":"A","main":"m.ts",
            "capabilities":{"shortcuts":true,"chrome":true},
            "contributes":{
                "docks":[{"id":"chat","title":"Chat","edge":"right","view":"p.tsx"}],
                "shortcuts":[{"command":"a.open","keys":"Cmd+Shift+P"}],
                "commands":[{"id":"a.open","title":"Sign In"}]
            }}"#,
    )
    .unwrap();
    for changed in [&rebound, &scoped, &renamed_dock, &renamed_command] {
        assert_ne!(base.capability_hash(), changed.capability_hash());
    }
}

#[test]
fn entry_paths_stay_inside_the_plugin() {
    for good in ["main.ts", "src/panel.tsx", "dist/index.js"] {
        assert!(valid_entry(good), "{good}");
    }
    for bad in [
        "",
        "/abs.ts",
        "../up.ts",
        "a/../b.ts",
        "x.txt",
        "~/x.ts",
        "a\\b.ts",
        "c:x.ts",
    ] {
        assert!(!valid_entry(bad), "{bad}");
    }
}
