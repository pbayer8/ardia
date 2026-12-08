use ardia_engine::services::{DownloadCommand, Services};
use ardia_state::BrowserState;
use ardia_state::actions::Action;
use ardia_state::downloads::{
    Download, DownloadState, download_belongs_to, download_engine_profile, download_session,
};
use serde_json::{Value, json};

use super::kit::{bad, didnt, failed, now, page, profile_arg, refused, shown};
use super::old;
use super::table::{Done, Run, SocketMethod};
use crate::coordinator::AppCoordinator;
use crate::ipc::ControlError;

fn awaits_keep(d: &Download) -> bool {
    ardia_ui::pages::downloads::awaits_keep(d)
}

fn state_name(d: &Download) -> &'static str {
    d.state.key()
}

fn row(d: &Download) -> Value {
    json!({
        "id": d.id,
        "url": d.url,
        "filename": d.filename,
        "path": d.path,
        "state": state_name(d),
        "paused": d.paused,
        "dangerous": d.dangerous == Some(true),
        "awaitsKeep": awaits_keep(d),
        "received": ardia_state::json::js_number(d.received),
        "total": ardia_state::json::js_number(d.total),
        "speed": ardia_state::json::js_number(d.speed),
        "mimeType": d.mime_type,
        "profile": download_engine_profile(d),
        "startTime": d.start_time.map(ardia_state::json::js_number),
    })
}

fn own_downloads(s: &BrowserState) -> Vec<Download> {
    s.downloads
        .items()
        .iter()
        .filter(|d| download_session(s, d).is_none())
        .cloned()
        .collect()
}

fn download_of(s: &BrowserState, value: Option<&Value>) -> Result<Download, ControlError> {
    own_downloads(s)
        .into_iter()
        .find(|d| value.and_then(Value::as_str) == Some(d.id.as_str()))
        .ok_or_else(|| {
            ControlError::new(
                "no_window",
                format!("There's no download {}.", shown(value)),
            )
        })
}

fn engine_dir(c: &AppCoordinator, s: &BrowserState, p: &Value) -> Result<String, ControlError> {
    let profile = profile_arg(s, p.get("profile"))?;
    Ok(c.service_profile_dir(&profile)
        .unwrap_or_else(|| s.engine_profile(&profile)))
}

fn list(c: &AppCoordinator, _: u64, p: &Value) -> Result<Value, ControlError> {
    let s = now(c);
    let wanted_profile = match p.get("profile") {
        Some(_) => {
            let profile = profile_arg(&s, p.get("profile"))?;
            let dir = c.service_profile_dir(&profile);
            Some((profile, dir))
        }
        None => None,
    };
    let wanted = p.get("state").and_then(Value::as_str);
    let rows = own_downloads(&s)
        .iter()
        .filter(|d| {
            wanted_profile.as_ref().is_none_or(|(profile, dir)| {
                download_belongs_to(&s, d, profile)
                    || dir
                        .as_deref()
                        .is_some_and(|dir| d.profile.as_deref() == Some(dir))
            })
        })
        .filter(|d| wanted.is_none_or(|w| state_name(d) == w))
        .map(row)
        .collect();
    Ok(page(rows, p))
}

fn in_progress(d: &Download) -> Option<String> {
    (d.state != DownloadState::Downloading)
        .then(|| format!("Download {} is {}.", d.id, state_name(d)))
}

fn engine_call(
    c: &AppCoordinator,
    p: &Value,
    command: DownloadCommand,
    when: fn(&Download) -> Option<String>,
    done: Done,
) {
    let s = now(c);
    let d = match download_of(&s, p.get("id")) {
        Ok(d) => d,
        Err(e) => return done(Err(e)),
    };
    if let Some(problem) = when(&d) {
        return done(Err(refused(problem)));
    }
    if crate::webkit::downloads::handles(d.id.as_str()) {
        crate::webkit::downloads::command(command.as_str(), d.id.as_str());
        return done(Ok(json!({ "ok": true })));
    }
    let Some(engine) = c.engine() else {
        return done(Err(failed("The engine isn't running.")));
    };
    let reply = Services::new(engine.as_ref(), &d.profile.clone().unwrap_or_default())
        .downloads()
        .command(d.id.as_str(), command);
    c.spawn(async move {
        done(
            reply
                .await
                .map(|_| json!({ "ok": true }))
                .map_err(|e| failed(e.to_string())),
        );
    });
}

fn pause(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    engine_call(
        c,
        &p,
        DownloadCommand::Pause,
        |d| {
            in_progress(d).or_else(|| {
                d.paused
                    .then(|| format!("Download {} is already paused.", d.id))
            })
        },
        done,
    );
}

fn resume(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    engine_call(
        c,
        &p,
        DownloadCommand::Resume,
        |d| {
            in_progress(d)
                .or_else(|| (!d.paused).then(|| format!("Download {} isn't paused.", d.id)))
        },
        done,
    );
}

fn cancel(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    engine_call(c, &p, DownloadCommand::Cancel, in_progress, done);
}

fn keep(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    engine_call(
        c,
        &p,
        DownloadCommand::Keep,
        |d| (!awaits_keep(d)).then(|| format!("Download {} isn't waiting to be kept.", d.id)),
        done,
    );
}

fn open_or_reveal(c: &AppCoordinator, p: &Value, reveal: bool) -> Result<Value, ControlError> {
    let s = now(c);
    let d = download_of(&s, p.get("id"))?;
    if d.state != DownloadState::Finished {
        return Err(refused(format!(
            "Download {} is {}, so there's no file yet.",
            d.id,
            state_name(&d)
        )));
    }
    if c.config().background {
        return Err(refused(if reveal {
            format!(
                "Download {} wasn't shown: revealing a download needs the person, and this Ardia runs in the background.",
                d.id
            )
        } else {
            format!(
                "Download {} wasn't opened: opening a download needs the person, and this Ardia runs in the background.",
                d.id
            )
        }));
    }
    let verb = if reveal { "revealing" } else { "opening" };
    let gone = || {
        didnt(format!(
            "{verb} {} failed (the file may be gone).",
            d.filename
        ))
    };
    if d.path.is_empty() || !std::path::Path::new(&d.path).exists() {
        return Err(gone());
    }
    let opened = if reveal {
        crate::native_ui::reveal_path(&d.path)
    } else {
        c.open_download_file(&d.path)
    };
    if !opened {
        return Err(gone());
    }
    Ok(json!({ "ok": true }))
}

fn open(c: &AppCoordinator, _: u64, p: &Value) -> Result<Value, ControlError> {
    open_or_reveal(c, p, false)
}

fn reveal(c: &AppCoordinator, _: u64, p: &Value) -> Result<Value, ControlError> {
    open_or_reveal(c, p, true)
}

fn remove(c: &AppCoordinator, _: u64, p: &Value) -> Result<Value, ControlError> {
    let s = now(c);
    let d = download_of(&s, p.get("id"))?;
    if d.state == DownloadState::Downloading {
        return Err(refused(format!(
            "Download {} is still downloading; cancel it first.",
            d.id
        )));
    }
    c.dispatch_action(Action::RemoveDownload {
        id: d.id.to_string(),
    })
    .map_err(|e| didnt(e.to_string()))?;
    Ok(json!({ "ok": true }))
}

fn clear(c: &AppCoordinator, _: u64, _: &Value) -> Result<Value, ControlError> {
    let s = now(c);
    let before = own_downloads(&s).len();
    for d in own_downloads(&s)
        .iter()
        .filter(|d| d.state != DownloadState::Downloading)
    {
        let _ = c.dispatch_action(Action::RemoveDownload {
            id: d.id.to_string(),
        });
    }
    Ok(json!({ "removed": before - own_downloads(&now(c)).len() }))
}

fn settings_reply(value: &Value) -> Value {
    json!({
        "folder": value.get("folder").cloned().unwrap_or(json!("")),
        "askWhereToSave": value.get("askWhereToSave").cloned().unwrap_or(json!(false)),
        "managed": value.get("managed").cloned().unwrap_or(json!(false)),
    })
}

fn settings(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let s = now(c);
    let dir = match engine_dir(c, &s, &p) {
        Ok(dir) => dir,
        Err(e) => return done(Err(e)),
    };
    let Some(engine) = c.engine() else {
        return done(Err(failed("The engine isn't running.")));
    };
    let reply = Services::new(engine.as_ref(), &dir).downloads().settings();
    c.spawn(async move {
        done(
            reply
                .await
                .map(|v| settings_reply(&v))
                .map_err(|e| failed(e.to_string())),
        );
    });
}

fn absolute_folder(text: &str) -> bool {
    text.starts_with('/') && !text.contains('\0')
}

fn set_settings(c: &AppCoordinator, connection: u64, p: Value, done: Done) {
    let folder = p.get("folder").and_then(Value::as_str).map(str::to_owned);
    let ask = p.get("askWhereToSave").and_then(Value::as_bool);
    if folder.is_none() && ask.is_none() {
        return done(Err(bad(
            "downloads.setSettings needs folder or askWhereToSave.",
        )));
    }
    if folder.as_deref().is_some_and(|f| !absolute_folder(f)) {
        return done(Err(bad("folder is an absolute path.")));
    }
    let s = now(c);
    let dir = match engine_dir(c, &s, &p) {
        Ok(dir) => dir,
        Err(e) => return done(Err(e)),
    };
    let Some(engine) = c.engine() else {
        return done(Err(failed("The engine isn't running.")));
    };
    let current = Services::new(engine.as_ref(), &dir).downloads().settings();
    let weak = c.weak();
    c.spawn(async move {
        let managed = match current.await {
            Ok(v) => v.get("managed").and_then(Value::as_bool).unwrap_or(false),
            Err(e) => return done(Err(failed(e.to_string()))),
        };
        if managed {
            return done(Err(refused(
                "A policy sets this profile's download settings.",
            )));
        }
        let Some(c) = weak.upgrade() else {
            return done(Err(failed(crate::ipc::LEFT_BEFORE_ANSWER)));
        };
        if !c.program_control_on() || !c.control_connection_live(connection) {
            return done(Err(failed(crate::control_ops::kit::STOPPED)));
        }
        let Some(engine) = c.engine() else {
            return done(Err(failed("The engine isn't running.")));
        };
        let reply = Services::new(engine.as_ref(), &dir)
            .downloads()
            .set_settings(folder.as_deref(), ask);
        done(
            reply
                .await
                .map(|v| settings_reply(&v))
                .map_err(|e| failed(e.to_string())),
        );
    });
}
pub const METHODS: &[SocketMethod] = &[
    SocketMethod {
        name: "downloads.list",
        mutates: false,
        description: "Downloads, newest first, with progress and where the file is",
        params: || old::params("downloads.list"),
        result: "{items: [download], total, nextOffset}",
        run: Run::Now(list),
        wait: None,
    },
    SocketMethod {
        name: "downloads.pause",
        mutates: true,
        description: "Pause a download",
        params: || old::params("downloads.pause"),
        result: "{ok}",
        run: Run::Later(pause),
        wait: None,
    },
    SocketMethod {
        name: "downloads.resume",
        mutates: true,
        description: "Resume a paused download",
        params: || old::params("downloads.resume"),
        result: "{ok}",
        run: Run::Later(resume),
        wait: None,
    },
    SocketMethod {
        name: "downloads.cancel",
        mutates: true,
        description: "Cancel a download",
        params: || old::params("downloads.cancel"),
        result: "{ok}",
        run: Run::Later(cancel),
        wait: None,
    },
    SocketMethod {
        name: "downloads.keep",
        mutates: true,
        description: "Keep a download Ardia held as dangerous",
        params: || old::params("downloads.keep"),
        result: "{ok}",
        run: Run::Later(keep),
        wait: None,
    },
    SocketMethod {
        name: "downloads.open",
        mutates: true,
        description: "Open a finished download with its app",
        params: || old::params("downloads.open"),
        result: "{ok}",
        run: Run::Now(open),
        wait: None,
    },
    SocketMethod {
        name: "downloads.reveal",
        mutates: true,
        description: "Show a finished download in Finder",
        params: || old::params("downloads.reveal"),
        result: "{ok}",
        run: Run::Now(reveal),
        wait: None,
    },
    SocketMethod {
        name: "downloads.remove",
        mutates: true,
        description: "Remove a download from the list (the file stays)",
        params: || old::params("downloads.remove"),
        result: "{ok}",
        run: Run::Now(remove),
        wait: None,
    },
    SocketMethod {
        name: "downloads.clear",
        mutates: true,
        description: "Remove every download that isn't running from the list",
        params: || old::params("downloads.clear"),
        result: "{removed}",
        run: Run::Now(clear),
        wait: None,
    },
    SocketMethod {
        name: "downloads.settings",
        mutates: false,
        description: "Where a profile saves downloads and whether it asks",
        params: || old::params("downloads.settings"),
        result: "{folder, askWhereToSave, managed}",
        run: Run::Later(settings),
        wait: None,
    },
    SocketMethod {
        name: "downloads.setSettings",
        mutates: true,
        description: "Change where a profile saves downloads and whether it asks",
        params: || old::params("downloads.setSettings"),
        result: "{folder, askWhereToSave, managed}",
        run: Run::Later(set_settings),
        wait: None,
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use ardia_engine::{BrowserEngine, MockBrowserEngine};
    use ardia_state::ids::IdGen;
    use ardia_state::profiles::Profile;
    use ardia_state::{BrowserStore, ProfileId};
    use ardia_theme::ProfileColor;
    use std::sync::Arc;

    #[test]
    fn list_keeps_trailing_space_and_nested_profile_folders_distinct() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let blank_id = ProfileId::new("blank-prefix");
        let nested_id = ProfileId::new("nested-prefix");
        let mut blank_profile = Profile::new(blank_id.clone(), "Blank", ProfileColor::Purple, 0);
        blank_profile.data_id = Some("Profile ".into());
        let mut nested_profile = Profile::new(nested_id.clone(), "Nested", ProfileColor::Blue, 0);
        nested_profile.data_id = Some("Profile Profile ".into());
        let mut state = BrowserState::from_session(
            ardia_state::persistence::session::SessionData::fresh(Default::default()),
            0,
        );
        Arc::make_mut(&mut state.profiles).insert(blank_id.clone(), Arc::new(blank_profile));
        Arc::make_mut(&mut state.profile_order).push(blank_id.clone());
        Arc::make_mut(&mut state.profiles).insert(nested_id.clone(), Arc::new(nested_profile));
        Arc::make_mut(&mut state.profile_order).push(nested_id.clone());
        let store = Arc::new(BrowserStore::in_memory(
            state,
            IdGen::with_launch("control-dl-list"),
        ));
        let engine: Arc<dyn BrowserEngine> = Arc::new(MockBrowserEngine::started());
        let app = AppCoordinator::new(
            store,
            engine,
            crate::coordinator::CoordinatorConfig::default(),
        );
        app.start();
        for (id, folder) in [
            ("blank-dl", "/data/Chromium/Profile "),
            ("nested-dl", "/data/Chromium/Profile Profile "),
        ] {
            let download: Download = serde_json::from_value(json!({
                "id": id,
                "url": format!("https://dl.example/{id}"),
                "filename": id,
                "path": format!("/tmp/{id}"),
                "state": "finished",
                "received": 1,
                "total": 1,
                "profile": folder,
            }))
            .unwrap();
            app.dispatch_quietly(Action::UpsertDownload {
                download: Box::new(download),
            });
        }
        let blank_rows = list(&app, 0, &json!({ "profile": blank_id.as_str() })).unwrap();
        let ids: Vec<&str> = blank_rows["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["blank-dl"]);

        let nested_rows = list(&app, 0, &json!({ "profile": nested_id.as_str() })).unwrap();
        let nested_ids: Vec<&str> = nested_rows["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        assert_eq!(nested_ids, vec!["nested-dl"]);
    }
}
