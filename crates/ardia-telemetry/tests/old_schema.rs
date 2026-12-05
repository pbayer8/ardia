use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_telemetry::schema::{self, ANY_KEY, Status};
use ardia_telemetry::{AppInfo, Config, Poster, counts};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .to_path_buf()
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn names_in_port_sources() -> BTreeSet<String> {
    let literal = regex::Regex::new(r#""([$a-z][a-z0-9_$]*)""#).expect("regex");
    let test_module = regex::Regex::new(r"#\[cfg\(test\)\]\nmod \w+ \{").expect("regex");
    let mut files = Vec::new();
    for krate in std::fs::read_dir(crates_dir()).expect("crates").flatten() {
        rust_sources(&krate.path().join("src"), &mut files);
    }
    let mut names = BTreeSet::new();
    for file in files {
        if file.ends_with("ardia-telemetry/src/schema.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let shipped = test_module
            .find(&text)
            .map_or(text.as_str(), |at| &text[..at.start()]);
        names.extend(literal.captures_iter(shipped).map(|c| c[1].to_owned()));
    }
    names
}

#[test]
fn every_old_event_and_field_is_sent_not_applicable_or_listed_as_not_yet() {
    let named = names_in_port_sources();
    let mut unaccounted = Vec::new();
    let mut now_sent = Vec::new();
    for (event, old) in schema::old_events() {
        let event_named = named.contains(event);
        match schema::event_status(event) {
            Status::NotApplicable => continue,
            Status::NotYet => {
                if event_named {
                    now_sent.push(event.clone());
                }
                continue;
            }
            Status::Sent if !event_named => unaccounted.push(event.clone()),
            Status::Sent => {}
        }
        for field in old.fields.iter().filter(|field| *field != ANY_KEY) {
            let key = format!("{event}.{field}");
            match schema::status(event, field) {
                Status::Sent if !named.contains(field) => unaccounted.push(key),
                Status::NotYet if named.contains(field) => now_sent.push(key),
                _ => {}
            }
        }
    }
    assert!(
        unaccounted.is_empty(),
        "the old app sends these but nothing in crates/ names them; send them under the old name, or add a file for each under crates/ardia-telemetry/port-fields/not_applicable/ (holding the reason) or not_yet/: {unaccounted:?}"
    );
    assert!(
        now_sent.is_empty(),
        "these are named in crates/ now; delete their files from crates/ardia-telemetry/port-fields/not_yet/: {now_sent:?}"
    );
}

#[test]
fn every_port_only_field_is_named_in_crates_and_never_shadows_an_old_one() {
    let named = names_in_port_sources();
    for (key, meaning) in &schema::port_fields().port_only {
        let (event, field) = key.split_once('.').expect("event.field");
        assert!(
            named.contains(field),
            "{key} is listed but nothing counts it"
        );
        assert!(
            schema::old_events()
                .get(event)
                .is_none_or(|old| !old.fields.iter().any(|f| f == field)),
            "{key} is an old field; it belongs to the old schema, not port_only"
        );
        assert!(meaning.len() > 20, "{key}: say what it counts");
    }
}

#[test]
fn every_not_applicable_entry_says_why() {
    for (key, reason) in &schema::port_fields().not_applicable {
        assert!(
            reason.len() > 40,
            "{key}: say why it does not apply to GPUI"
        );
        assert!(
            !schema::port_fields().not_yet.contains(key),
            "{key} is in both lists"
        );
    }
}

#[derive(Default)]
struct Capture {
    bodies: Mutex<Vec<String>>,
}

impl Poster for Capture {
    fn post(&self, _url: &str, _headers: &[(&str, &str)], body: &[u8]) -> u16 {
        self.bodies
            .lock()
            .push(String::from_utf8_lossy(body).into_owned());
        200
    }
}

impl Capture {
    fn event(&self, name: &str) -> Option<BTreeSet<String>> {
        for body in self.bodies.lock().iter() {
            let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            for scope in parsed["resourceLogs"][0]["scopeLogs"]
                .as_array()
                .into_iter()
                .flatten()
            {
                for record in scope["logRecords"].as_array().into_iter().flatten() {
                    if record["body"]["stringValue"] == name {
                        return Some(
                            record["attributes"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|a| a["key"].as_str().map(str::to_owned))
                                .collect(),
                        );
                    }
                }
            }
        }
        None
    }
}

#[test]
fn a_full_usage_snapshot_carries_every_old_key_the_port_measures() {
    let _scope = ardia_telemetry::scope::isolated();
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(
        dir.path().join("telemetry.json"),
        json!({"version": 2, "sharing": true, "installId": "11111111-2222-4333-8444-555555555555", "decidedAt": 1, "askDoneAt": 1, "lastVersion": "9.9.9", "lastBuild": "gpui"}).to_string(),
    )
    .expect("doc");
    let poster = Arc::new(Capture::default());
    ardia_telemetry::start(Config {
        data_dir: dir.path().to_path_buf(),
        info: AppInfo {
            app_version: "9.9.9".into(),
            app_build: Some("gpui".into()),
            isolated: true,
            ..AppInfo::default()
        },
        url: Some("http://127.0.0.1:9/otel/v1/logs".into()),
        poster: Some(poster.clone()),
        continuing: false,
        launch_props: Map::new(),
        io_dir: None,
    });
    counts::count("tabs_opened");
    ardia_telemetry::emit_usage(ardia_telemetry::consent_now().as_ref());
    ardia_telemetry::flush();
    let until = Instant::now() + Duration::from_secs(60);
    let keys = loop {
        if let Some(keys) = poster.event("usage_counts") {
            break keys;
        }
        assert!(Instant::now() < until, "usage_counts was never posted");
        std::thread::sleep(Duration::from_millis(20));
    };
    let old: BTreeSet<String> = schema::old_events()["usage_counts"]
        .fields
        .iter()
        .cloned()
        .collect();
    let measured: BTreeSet<String> = schema::sent_fields("usage_counts")
        .iter()
        .map(|field| (*field).to_owned())
        .collect();
    let missing: Vec<&String> = measured
        .difference(&keys)
        .filter(|field| {
            !schema::SENT_ONLY_WHEN_SET.contains(&format!("usage_counts.{field}").as_str())
        })
        .collect();
    assert!(missing.is_empty(), "missing from the payload: {missing:?}");
    let unmeasured_sent: Vec<&String> = old
        .difference(&measured)
        .filter(|field| keys.contains(*field))
        .collect();
    assert!(
        unmeasured_sent.is_empty(),
        "sent though listed as not measured: {unmeasured_sent:?}"
    );
    ardia_telemetry::client::stop();
}
