use std::sync::Arc;

use ardia_state::groups::TabGroup;
use ardia_state::model::{TabPage, TabPin, TileFolder};
use ardia_state::persistence::session::SessionData;
use ardia_state::profiles::Profile;
use ardia_state::sync::{ProfileLink, SyncDoc};
use ardia_state::sync_engine::scope::SyncFile;
use ardia_state::sync_engine::scope::{
    Listing, ScopeOptions, ScopeState, SyncScopeArgs, Transport, TransportError, sync_scope,
};
use ardia_state::sync_engine::{Clock, IndexMap, parse_sync_file};
use ardia_state::tabs::Tab;
use ardia_state::windows::{BrowserWindow, WindowKind};
use ardia_state::{BrowserState, BrowserStore, GroupId, ProfileId, TabId, WindowId};
use ardia_theme::ProfileColor;
use parking_lot::Mutex;
use serde_json::{Map, Value, json};

use super::open_tabs::{OPEN_TAB, OPEN_TABS_ON, closed_open_tabs};
use crate::sync_engine::adapters::{AdapterMemory, CycleContext, DeviceDetails};
use crate::sync_engine::host::SyncHost;

const NOW: i64 = 1_795_000_000_000;

fn now() -> i64 {
    NOW
}

#[derive(Default)]
struct Folder {
    files: Mutex<Vec<(String, String)>>,
    counter: Mutex<u64>,
}

impl Transport for Folder {
    fn write(&self, _scope: &str, payload: &str) -> Result<String, TransportError> {
        let mut n = self.counter.lock();
        *n += 1;
        let id = format!("f{n}");
        self.files.lock().push((id.clone(), payload.to_owned()));
        Ok(id)
    }

    fn read(&self, _scope: &str, known: &[String]) -> Result<Listing, TransportError> {
        let files = self.files.lock();
        Ok(Listing {
            files: files
                .iter()
                .filter(|(id, _)| !known.contains(id))
                .cloned()
                .collect(),
            pending: Vec::new(),
            damaged: Vec::new(),
            present: files.iter().map(|(id, _)| id.clone()).collect(),
        })
    }

    fn remove(&self, _scope: &str, ids: &[String]) -> Result<(), TransportError> {
        self.files.lock().retain(|(id, _)| !ids.contains(id));
        Ok(())
    }
}

fn profile() -> ProfileId {
    ProfileId::new("default")
}

fn base_state(window: &str, home_url: &str) -> SessionData {
    let mut data = SessionData::default();
    let p = Profile::new(profile(), "Personal", ProfileColor::Plum, NOW);
    data.profiles.insert(profile(), p);
    data.profile_order.push(profile());
    let w = WindowId::new(window);
    let mut win = BrowserWindow::new(w.clone(), WindowKind::Main, profile(), NOW);
    let home = TabId::new(format!("{window}-home"));
    let mut tab = Tab::new(home.clone(), w.clone(), profile(), home_url, NOW);
    tab.page = TabPage::LOADED;
    win.tab_ids.push(home.clone());
    win.active_tab_ids.insert(profile(), home.clone());
    data.tabs.insert(home, tab);
    data.windows.insert(w.clone(), win);
    data.window_order.push(w);
    data
}

fn pin_tab(data: &mut SessionData, window: &str, id: &str, url: &str, pin: Option<TabPin>) {
    let w = WindowId::new(window);
    let mut tab = Tab::new(TabId::new(id), w.clone(), profile(), url, NOW);
    tab.pin = pin;
    tab.pinned_url = Some(url.to_owned());
    data.tabs.insert(TabId::new(id), tab);
    let win = data.windows.get_mut(&w).unwrap();
    let at = win.tab_ids.len() - 1;
    win.tab_ids.insert(at, TabId::new(id));
}

struct Device {
    store: Arc<BrowserStore>,
    cx: CycleContext,
    scope: ScopeState,
    clock: Clock,
    id: String,
}

impl Device {
    fn new(id: &str, data: SessionData) -> Device {
        let state = BrowserState::from_session(data, NOW);
        let store = Arc::new(BrowserStore::in_memory(
            state,
            ardia_state::ids::IdGen::with_launch(id),
        ));
        let mut doc = SyncDoc {
            enabled: true,
            device_id: Some(id.to_owned()),
            ..SyncDoc::default()
        };
        doc.profiles.insert(
            "default".into(),
            ProfileLink {
                sync_id: "S1".into(),
                enabled: true,
                extra: Map::new(),
            },
        );
        let host = SyncHost::detached(store.clone());
        let cx = CycleContext {
            view: crate::sync_engine::adapters::CycleView::live(&host),
            host,
            doc: Arc::new(Mutex::new(doc)),
            device_id: id.to_owned(),
            device_name: id.to_owned(),
            app_records: Arc::new(IndexMap::new()),
            memory: Arc::new(Mutex::new(AdapterMemory::default())),
            details: DeviceDetails::default(),
            removed_profile_keys: Arc::new(Default::default()),
            removed_device_keys: Arc::new(Default::default()),
            keys: None,
        };
        Device {
            store,
            cx,
            scope: ScopeState::default(),
            clock: Clock::with_now(id, None, now),
            id: id.to_owned(),
        }
    }

    fn sync(&mut self, folder: &Folder) {
        super::prepare_scope(&self.cx, &profile(), &mut self.scope);
        let mut adapters = super::adapters(&self.cx, &profile(), true);
        let at = || NOW;
        sync_scope(SyncScopeArgs {
            scope: "p:S1",
            state: &mut self.scope,
            transport: folder,
            adapters: &mut adapters,
            clock: &mut self.clock,
            device: &self.id,
            now: &at,
            options: ScopeOptions::default(),
        })
        .unwrap();
    }

    fn state(&self) -> Arc<BrowserState> {
        self.store.snapshot()
    }

    fn edit(&self, edit: impl FnOnce(&mut BrowserState)) {
        let mut next = (*self.state()).clone();
        edit(&mut next);
        self.store.replace(next);
    }

    fn pins_by_key(&self) -> IndexMap<String, Arc<Tab>> {
        let s = self.state();
        s.tabs
            .values()
            .filter(|t| {
                t.pin.is_some()
                    || ardia_state::groups::pinned_group_members(&s.groups).contains(&t.id)
            })
            .map(|t| (t.pin_key().to_owned(), t.clone()))
            .collect()
    }
}

fn logs(folder: &Folder) -> Vec<(String, Vec<String>)> {
    folder
        .files
        .lock()
        .iter()
        .filter_map(|(_, payload)| match parse_sync_file(payload)? {
            SyncFile::Log(log) => Some((
                log.device.clone(),
                log.ops
                    .iter()
                    .map(|op| serde_json::to_string(&json!([op.k, op.v])).unwrap())
                    .collect(),
            )),
            SyncFile::Snapshot(_) => None,
        })
        .collect()
}

fn golden_device() -> SessionData {
    let mut data = base_state("wA", "https://home.example/");
    let folder = |name: &str| {
        Some(TabPin::Tile {
            folder: Some(TileFolder {
                id: "id1".into(),
                name: name.into(),
                renamed_at: Some(NOW),
            }),
        })
    };
    pin_tab(
        &mut data,
        "wA",
        "id3",
        "https://mail.example/",
        Some(TabPin::TILE),
    );
    pin_tab(
        &mut data,
        "wA",
        "id0",
        "https://cal.example/",
        folder("Work"),
    );
    pin_tab(
        &mut data,
        "wA",
        "id2",
        "https://docs.example/",
        folder("Work"),
    );
    pin_tab(
        &mut data,
        "wA",
        "id4",
        "https://news.example/",
        Some(TabPin::TILE),
    );
    pin_tab(
        &mut data,
        "wA",
        "id5",
        "https://row.example/",
        Some(TabPin::Row),
    );
    pin_tab(
        &mut data,
        "wA",
        "id6",
        "https://row2.example/",
        Some(TabPin::Row),
    );
    pin_tab(&mut data, "wA", "id8", "https://g1.example/", None);
    pin_tab(&mut data, "wA", "id9", "https://g2.example/", None);
    let mut group = TabGroup::new(
        GroupId::new("id7"),
        WindowId::new("wA"),
        profile(),
        vec![TabId::new("id8"), TabId::new("id9")],
        NOW,
    );
    group.pinned = true;
    group.name = "Group".into();
    data.groups.insert(GroupId::new("id7"), group);
    let chosen: Map<String, Value> = ["id3", "id0", "id2", "id4", "id5", "id6"]
        .iter()
        .map(|k| ((*k).to_owned(), json!("0mwwsalis.0000.devA")))
        .collect();
    data.pin_choices
        .insert("default".into(), Value::Object(chosen));
    data
}

fn golden() -> Vec<(String, Vec<String>)> {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/browser/src/state/sync/fixtures/pin-records.json"
    ))
    .unwrap();
    let records: Vec<Value> = serde_json::from_str(&text).unwrap();
    records
        .iter()
        .map(|r| {
            (
                r["device"].as_str().unwrap().to_owned(),
                r["ops"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|o| o.as_str().unwrap().to_owned())
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn a_mac_publishes_the_same_pinned_records_as_the_old_adapters() {
    let folder = Folder::default();
    let mut a = Device::new("devA", golden_device());
    a.sync(&folder);
    let published = logs(&folder);
    let expected = golden();
    assert_eq!(published[0], expected[0]);
    assert_eq!(published[1], expected[1]);
    assert!(a.state().persisted.pin_choices.get("default").is_none());
}

#[test]
fn pins_rows_folders_groups_order_and_homes_reach_another_mac_unloaded() {
    let folder = Folder::default();
    let mut a = Device::new("devA", golden_device());
    let mut b = Device::new("devB", base_state("wB", "https://b-home.example/"));
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    let pins = b.pins_by_key();
    for key in ["id3", "id0", "id2", "id4", "id5", "id6", "id8", "id9"] {
        let t = pins.get(key).unwrap_or_else(|| panic!("{key} arrived"));
        assert!(t.page.is_asleep(), "{key} stays unloaded");
        assert_eq!(t.window_id.as_str(), "wB");
    }
    assert_eq!(pins["id5"].pin, Some(TabPin::Row));
    assert_eq!(pins["id3"].pin, Some(TabPin::TILE));
    assert_eq!(
        pins["id0"]
            .pin
            .as_ref()
            .and_then(TabPin::folder)
            .map(|f| f.name.as_str()),
        Some("Work")
    );
    let s = b.state();
    let group = s
        .groups
        .values()
        .find(|g| g.pinned && g.pin_key() == "id7")
        .unwrap();
    assert_eq!(group.name, "Group");
    assert_eq!(group.tab_ids.len(), 2);
    assert_eq!(
        pins["id8"].pinned_url.as_deref(),
        Some("https://g1.example/")
    );
    let order: Vec<String> = s.windows["wB"]
        .tab_ids
        .iter()
        .map(|t| s.tabs[t].pin_key().to_owned())
        .collect();
    assert_eq!(
        order,
        [
            "id3", "id0", "id2", "id4", "id5", "id6", "id8", "id9", "wB-home"
        ]
    );
    let before = b.state();
    b.sync(&folder);
    assert_eq!(
        *before.tabs,
        *b.state().tabs,
        "an idle round changes nothing"
    );
}

#[test]
fn an_unpin_removes_the_unloaded_copy_and_a_row_change_follows() {
    let folder = Folder::default();
    let mut a = Device::new("devA", golden_device());
    let mut b = Device::new("devB", base_state("wB", "https://b-home.example/"));
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    a.store
        .dispatch(ardia_state::Action::SetPin {
            tab: TabId::new("id5"),
            pin: None,
        })
        .unwrap();
    a.edit(|s| {
        let tabs = Arc::make_mut(&mut s.tabs);
        Arc::make_mut(tabs.get_mut("id4").unwrap()).pin = Some(TabPin::Row);
    });
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    let pins = b.pins_by_key();
    assert!(!pins.contains_key("id5"));
    assert!(!b.state().tabs.values().any(|t| t.pin_key() == "id5"));
    assert_eq!(pins["id4"].pin, Some(TabPin::Row));
}

#[test]
fn a_profile_without_a_window_keeps_synced_pins_parked() {
    let folder = Folder::default();
    let mut a = Device::new("devA", golden_device());
    let mut data = base_state("wB", "https://b-home.example/");
    data.windows
        .get_mut(&WindowId::new("wB"))
        .unwrap()
        .profile_id = ProfileId::new("other");
    let mut other = Profile::new(ProfileId::new("other"), "Work", ProfileColor::Plum, NOW);
    other.created_at = NOW;
    data.profiles.insert(ProfileId::new("other"), other);
    data.profile_order.push(ProfileId::new("other"));
    let home = TabId::new("wB-home");
    data.tabs.get_mut(&home).unwrap().profile_id = ProfileId::new("other");
    data.windows
        .get_mut(&WindowId::new("wB"))
        .unwrap()
        .active_tab_ids = [(ProfileId::new("other"), home)].into_iter().collect();
    let mut b = Device::new("devB", data);
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    let s = b.state();
    let park = s
        .persisted
        .parked_pins
        .get(&profile())
        .expect("pins parked");
    let keys: Vec<&str> = park.tabs.iter().map(|p| p.id.as_str()).collect();
    assert!(keys.contains(&"id3") && keys.contains(&"id8"));
    assert!(
        park.groups
            .iter()
            .any(|g| g.id == "id7" && g.name == "Group")
    );
    assert!(
        !s.tabs
            .values()
            .any(|t| t.profile_id == profile() && t.pin.is_some())
    );
}

fn open_tabs_device(id: &str, window: &str) -> Device {
    let mut data = base_state(window, "https://start.example/");
    data.profiles.get_mut(&profile()).unwrap().sync_tabs = true;
    Device::new(id, data)
}

fn add_regular(d: &Device, window: &str, id: &str, url: &str) {
    d.edit(|s| {
        let mut tab = Tab::new(TabId::new(id), WindowId::new(window), profile(), url, NOW);
        tab.title = format!("{id} title");
        tab.page = TabPage::LOADED;
        Arc::make_mut(&mut s.tabs).insert(TabId::new(id), Arc::new(tab));
        let w = Arc::make_mut(&mut s.windows).get_mut(window).unwrap();
        Arc::make_mut(w).tab_ids.push(TabId::new(id));
    });
}

#[test]
fn open_tabs_arrive_unloaded_and_closes_follow() {
    let folder = Folder::default();
    let mut a = open_tabs_device("devA", "wA");
    let mut b = open_tabs_device("devB", "wB");
    add_regular(&a, "wA", "t1", "https://one.example/");
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    let record = a.scope.records.get(&format!("{OPEN_TAB}t1")).unwrap();
    assert_eq!(
        serde_json::to_string(&record.v).unwrap(),
        r#"{"u":"https://one.example/","t":"t1 title","pos":"l","g":null,"a":1794999960000}"#
    );
    let arrived = b.state().tabs.get("t1").cloned().expect("t1 arrived on B");
    assert_eq!(arrived.page.kind, ardia_state::model::PageKind::Idle);
    assert_eq!(arrived.url, "https://one.example/");
    let prev = a.state();
    a.store
        .dispatch(ardia_state::Action::CloseTabs {
            tabs: vec![TabId::new("t1")],
            last_closes_window: false,
        })
        .unwrap();
    let closed = closed_open_tabs(&prev, &a.state(), false);
    assert_eq!(closed, vec![(profile(), "t1".to_owned())]);
    crate::sync_engine::adapters::tabs::record_open_tab_closes(&mut a.cx.doc.lock(), &closed);
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    assert!(a.scope.records[&format!("{OPEN_TAB}t1")].v.is_null());
    assert!(b.state().tabs.get("t1").is_none(), "the close reached B");
    assert!(a.cx.doc_extra("tabCloses").is_none(), "the close settled");
}

#[test]
fn sending_five_closes_at_once_counts_one_mass_close_send() {
    let started = crate::telemetry::test_client::start(true);
    let taken = |field: &str| {
        ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref())
            .get(field)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    let folder = Folder::default();
    let mut a = open_tabs_device("devA", "wA");
    let ids: Vec<String> = (1..=6).map(|n| format!("m{n}")).collect();
    for id in &ids {
        add_regular(&a, "wA", id, &format!("https://{id}.example/"));
    }
    a.sync(&folder);
    taken("sync_open_tabs_mass_close_sends");
    let prev = a.state();
    a.store
        .dispatch(ardia_state::Action::CloseTabs {
            tabs: ids[..4].iter().map(|id| TabId::new(id.as_str())).collect(),
            last_closes_window: false,
        })
        .unwrap();
    let closed = closed_open_tabs(&prev, &a.state(), false);
    crate::sync_engine::adapters::tabs::record_open_tab_closes(&mut a.cx.doc.lock(), &closed);
    a.sync(&folder);
    assert_eq!(
        taken("sync_open_tabs_mass_close_sends"),
        0,
        "four closes aren't a mass close"
    );
    let rest: Vec<TabId> = ids[4..].iter().map(|id| TabId::new(id.as_str())).collect();
    add_regular(&a, "wA", "m7", "https://m7.example/");
    add_regular(&a, "wA", "m8", "https://m8.example/");
    add_regular(&a, "wA", "m9", "https://m9.example/");
    a.sync(&folder);
    taken("sync_open_tabs_mass_close_sends");
    let prev_all = a.state();
    let mut five = rest;
    five.extend(["m7", "m8", "m9"].map(TabId::new));
    a.store
        .dispatch(ardia_state::Action::CloseTabs {
            tabs: five,
            last_closes_window: false,
        })
        .unwrap();
    let closed = closed_open_tabs(&prev_all, &a.state(), false);
    assert_eq!(closed.len(), 5);
    crate::sync_engine::adapters::tabs::record_open_tab_closes(&mut a.cx.doc.lock(), &closed);
    a.sync(&folder);
    assert_eq!(taken("sync_open_tabs_mass_close_sends"), 1);
    drop(started);
}

#[test]
fn switching_open_tabs_off_tombstones_records_and_keeps_tabs_elsewhere() {
    let folder = Folder::default();
    let mut a = open_tabs_device("devA", "wA");
    let mut b = open_tabs_device("devB", "wB");
    add_regular(&a, "wA", "t1", "https://one.example/");
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    a.edit(|s| {
        let profiles = Arc::make_mut(&mut s.profiles);
        Arc::make_mut(profiles.get_mut(&profile()).unwrap()).sync_tabs = false;
    });
    a.cx.set_link_extra(&profile(), "tabsRetire", Some(Value::Bool(true)));
    let flag = ardia_state::sync_engine::SyncRecord {
        h: a.clock.tick(),
        v: json!({ "on": false }),
        o: ("devA".into(), 1),
    };
    a.cx.app_records = Arc::new([("ptab:S1".to_owned(), flag)].into_iter().collect());
    a.sync(&folder);
    assert_eq!(a.scope.records[OPEN_TABS_ON].v, json!({ "on": false }));
    assert!(a.scope.records[&format!("{OPEN_TAB}t1")].v.is_null());
    b.sync(&folder);
    assert!(b.state().tabs.contains_key("t1"), "B keeps the tab it has");
    assert!(a.state().tabs.contains_key("t1"), "A keeps its tab");
}

#[test]
fn records_this_mac_does_not_own_are_left_alone() {
    let folder = Folder::default();
    let mut a = open_tabs_device("devA", "wA");
    let mut b = Device::new("devB", base_state("wB", "https://b-home.example/"));
    add_regular(&a, "wA", "t1", "https://one.example/");
    a.sync(&folder);
    b.sync(&folder);
    b.sync(&folder);
    assert!(!b.scope.records[&format!("{OPEN_TAB}t1")].v.is_null());
    assert!(
        !logs(&folder)
            .iter()
            .any(|(device, ops)| device == "devB" && ops.iter().any(|op| op.contains("otab:")))
    );
    assert!(
        !b.state().tabs.contains_key("t1"),
        "a Mac with the switch off opens nothing"
    );
}

#[test]
fn a_group_set_to_none_travels_as_null_plus_its_look_record() {
    let folder = Folder::default();
    let mut data = golden_device();
    data.groups.get_mut(&GroupId::new("id7")).unwrap().color =
        Some(ardia_state::groups::GroupColor::NoColor);
    let mut a = Device::new("devA", data);
    let mut b = Device::new("devB", base_state("wB", "https://b-home.example/"));
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    let ops: Vec<String> = logs(&folder).into_iter().flat_map(|(_, ops)| ops).collect();
    assert!(ops.contains(&r#"["pgc:id7","none"]"#.to_owned()));
    assert!(
        ops.contains(&r#"["pin:g:id7",{"n":"Group","i":null,"c":null,"pos":"zl"}]"#.to_owned())
    );
    let s = b.state();
    let group = s.groups.values().find(|g| g.pin_key() == "id7").unwrap();
    assert_eq!(group.color, Some(ardia_state::groups::GroupColor::NoColor));
}

#[test]
fn a_tab_opened_while_sync_prepares_its_update_survives_the_apply() {
    let folder = Folder::default();
    let mut a = Device::new("devA", golden_device());
    let mut b = Device::new("devB", base_state("wB", "https://b-home.example/"));
    a.sync(&folder);
    let mut opened = false;
    *b.cx.host.before_install.lock() = Some(Box::new(move |store: &BrowserStore| {
        if std::mem::replace(&mut opened, true) {
            return;
        }
        let mut next = (*store.snapshot()).clone();
        let id = TabId::new("local-new");
        let w = WindowId::new("wB");
        let tab = Tab::new(
            id.clone(),
            w.clone(),
            profile(),
            "https://local.example/",
            NOW,
        );
        Arc::make_mut(&mut next.tabs).insert(id.clone(), Arc::new(tab));
        let window = Arc::make_mut(Arc::make_mut(&mut next.windows).get_mut(&w).unwrap());
        window.tab_ids.push(id);
        store.replace(next);
    }));
    b.sync(&folder);
    *b.cx.host.before_install.lock() = None;
    let s = b.state();
    assert!(s.tabs.contains_key(&TabId::new("local-new")));
    assert!(s.windows["wB"].tab_ids.contains(&TabId::new("local-new")));
    assert!(
        b.pins_by_key().contains_key("id3"),
        "the pins still arrived"
    );
}

fn synced_pair() -> (Folder, Device, Device) {
    let folder = Folder::default();
    let mut a = Device::new("devA", golden_device());
    let mut b = Device::new("devB", base_state("wB", "https://b-home.example/"));
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    (folder, a, b)
}

fn sync_both(folder: &Folder, a: &mut Device, b: &mut Device) {
    for _ in 0..2 {
        a.sync(folder);
        b.sync(folder);
    }
}

fn sleeping_with_restore(d: &Device, key: &str, url: Option<&str>) -> TabId {
    let id = d.pins_by_key()[key].id.clone();
    d.edit(|s| {
        let tabs = Arc::make_mut(&mut s.tabs);
        let t = Arc::make_mut(tabs.get_mut(&id).unwrap());
        if let Some(url) = url {
            t.url = url.to_owned();
        }
        t.page = TabPage {
            wake: Some(format!("restore:{id}")),
            ..TabPage::ASLEEP
        };
    });
    id
}

fn set_pinned_url(d: &Device, key: &str, url: &str) {
    let id = d.pins_by_key()[key].id.clone();
    d.store
        .dispatch(ardia_state::Action::SetPinnedUrl {
            tab: id,
            url: Some(url.to_owned()),
        })
        .unwrap();
}

#[test]
fn a_hash_only_pinned_url_edit_from_another_mac_moves_a_sleeping_pin_and_drops_its_old_history() {
    let (folder, mut a, mut b) = synced_pair();
    let route = "https://mail.example/#/inbox";
    let mail = sleeping_with_restore(&b, "id3", None);
    set_pinned_url(&a, "id3", route);
    sync_both(&folder, &mut a, &mut b);
    let t = b.state().tabs[&mail].clone();
    assert_eq!(t.pinned_url.as_deref(), Some(route));
    assert_eq!(t.url, route);
    assert!(t.page.is_asleep());
    assert_eq!(
        t.page.wake, None,
        "the old entry isn't restored over the new route"
    );
}

#[test]
fn with_reopen_at_pinned_url_off_another_macs_edit_to_an_unrelated_pin_keeps_a_closed_pins_last_page()
 {
    let (folder, mut a, mut b) = synced_pair();
    let away = "https://mail.example/inbox/42";
    b.store
        .dispatch(ardia_state::Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new()
                .set("pinnedTabsReopenAtPinnedUrl", false),
            from_sync: false,
        })
        .unwrap();
    let mail = sleeping_with_restore(&b, "id3", Some(away));
    let rename = |a: &Device, title: &str| {
        let id = a.pins_by_key()["id6"].id.clone();
        a.store
            .dispatch(ardia_state::Action::RenameTab {
                tab: id,
                title: Some(title.to_owned()),
            })
            .unwrap();
    };
    rename(&a, "Renamed");
    sync_both(&folder, &mut a, &mut b);
    assert_eq!(
        b.pins_by_key()["id6"].custom_title.as_deref(),
        Some("Renamed")
    );
    assert_eq!(
        b.state().tabs[&mail].url,
        away,
        "the closed pin kept its last page"
    );
    b.store
        .dispatch(ardia_state::Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new()
                .set("pinnedTabsReopenAtPinnedUrl", true),
            from_sync: false,
        })
        .unwrap();
    rename(&a, "Renamed again");
    sync_both(&folder, &mut a, &mut b);
    assert_eq!(
        b.state().tabs[&mail].url,
        "https://mail.example/",
        "on again, the next edit sends it home"
    );
}

const PHONE_DEPTH: usize = 40;

fn phone_log(folder: &Folder, ops: Vec<(String, Value)>) {
    let ops: Vec<Value> = ops
        .into_iter()
        .enumerate()
        .map(|(i, (k, v))| {
            json!({
                "k": k,
                "h": ardia_state::sync_engine::format_hlc(NOW - 60_000, i as u64, "phone"),
                "v": v,
            })
        })
        .collect();
    let payload =
        json!({"v": 1, "kind": "log", "device": "phone", "seq": 1, "at": NOW, "ops": ops});
    folder.write("p:S1", &payload.to_string()).unwrap();
}

fn within_the_limit(s: &BrowserState) -> bool {
    s.groups.keys().all(|g| {
        ardia_state::groups::depth(&s.groups, g.as_str()) <= ardia_state::groups::MAX_GROUP_DEPTH
    })
}

fn kept(d: &Device, key: &str) -> Value {
    d.scope
        .records
        .get(key)
        .unwrap_or_else(|| panic!("{key} is missing"))
        .v
        .clone()
}

#[test]
fn a_phone_open_tab_tree_deeper_than_the_limit_round_trips_through_a_mac() {
    let folder = Folder::default();
    let mut ops = vec![(OPEN_TABS_ON.to_owned(), json!({"on": true}))];
    for d in 0..PHONE_DEPTH {
        let parent = d
            .checked_sub(1)
            .map_or(Value::Null, |p| json!(format!("G{p}")));
        ops.push((
            format!("{}G{d}", super::open_tabs::OPEN_GROUP),
            json!({"n": format!("Level {d}"), "i": null, "c": null, "p": parent}),
        ));
    }
    let deepest = format!("G{}", PHONE_DEPTH - 1);
    ops.push((
        format!("{OPEN_TAB}phone-tab"),
        json!({"u": "https://deep.example/", "t": "Deep", "pos": "l", "g": deepest, "a": NOW - 60_000}),
    ));
    phone_log(&folder, ops);
    let mut mac = open_tabs_device("mac", "wM");
    for _ in 0..3 {
        mac.sync(&folder);
    }
    let s = mac.state();
    assert!(
        s.tabs.values().any(|t| t.url == "https://deep.example/"),
        "the deep tab arrived"
    );
    assert!(within_the_limit(&s));
    let mut other = open_tabs_device("other", "wO");
    for _ in 0..2 {
        other.sync(&folder);
    }
    for device in [&mac, &other] {
        for d in 0..PHONE_DEPTH {
            let group = kept(device, &format!("{}G{d}", super::open_tabs::OPEN_GROUP));
            assert!(!group.is_null(), "G{d} was published as deleted");
            let parent = d
                .checked_sub(1)
                .map_or(Value::Null, |p| json!(format!("G{p}")));
            assert_eq!(group["p"], parent, "G{d} keeps its parent");
        }
        assert_eq!(
            kept(device, &format!("{OPEN_TAB}phone-tab"))["g"],
            json!(deepest)
        );
    }
}

#[test]
fn a_phone_pinned_nest_deeper_than_the_limit_round_trips_through_a_mac() {
    let folder = Folder::default();
    let mut ops = vec![(
        format!("{}P", super::PIN_GROUP),
        json!({"n": "Phone", "i": null, "c": null, "pos": "l"}),
    )];
    for d in 1..=PHONE_DEPTH {
        let parent = if d == 1 {
            "P".to_owned()
        } else {
            format!("N{}", d - 1)
        };
        ops.push((
            format!("{}N{d}", super::PIN_NEST_GROUP),
            json!({"n": format!("Nest {d}"), "i": null, "c": null, "p": parent}),
        ));
    }
    ops.push((
        format!("{}k1", super::PIN_TAB),
        json!({"g": "P", "u": "https://pinned-deep.example/", "t": null, "i": null, "ti": "", "pos": "l"}),
    ));
    let deepest = format!("N{PHONE_DEPTH}");
    ops.push((format!("{}k1", super::PIN_NEST_TAB), json!({"g": deepest})));
    phone_log(&folder, ops);
    let mut mac = Device::new("mac", base_state("wM", "https://start.example/"));
    for _ in 0..3 {
        mac.sync(&folder);
    }
    let s = mac.state();
    assert!(
        s.tabs
            .values()
            .any(|t| t.url == "https://pinned-deep.example/"),
        "the pinned tab arrived"
    );
    assert!(within_the_limit(&s));
    let mut other = Device::new("other", base_state("wO", "https://start.example/"));
    for _ in 0..2 {
        other.sync(&folder);
    }
    for device in [&mac, &other] {
        for d in 1..=PHONE_DEPTH {
            let group = kept(device, &format!("{}N{d}", super::PIN_NEST_GROUP));
            assert!(!group.is_null(), "N{d} was published as deleted");
        }
        assert_eq!(
            kept(device, &format!("{}k1", super::PIN_NEST_TAB))["g"],
            json!(deepest)
        );
    }
}

fn group_keyed(d: &Device, key: &str) -> GroupId {
    d.state()
        .groups
        .values()
        .find(|g| g.pin_key() == key)
        .unwrap_or_else(|| panic!("no local group for {key}"))
        .id
        .clone()
}

fn tab_at(d: &Device, url: &str) -> TabId {
    d.state()
        .tabs
        .values()
        .find(|t| t.url == url)
        .unwrap_or_else(|| panic!("no tab at {url}"))
        .id
        .clone()
}

fn live_record(d: &Device, key: &str) -> Value {
    let value = kept(d, key);
    assert!(!value.is_null(), "{key} was published as deleted");
    value
}

#[test]
fn moving_an_ancestor_toward_the_root_keeps_a_phones_folded_open_tab_groups() {
    let folder = Folder::default();
    let mut ops = vec![(OPEN_TABS_ON.to_owned(), json!({"on": true}))];
    for d in 0..PHONE_DEPTH {
        let parent = d
            .checked_sub(1)
            .map_or(Value::Null, |p| json!(format!("G{p}")));
        ops.push((
            format!("{}G{d}", super::open_tabs::OPEN_GROUP),
            json!({"n": format!("Level {d}"), "i": null, "c": null, "p": parent}),
        ));
    }
    let deepest = format!("G{}", PHONE_DEPTH - 1);
    ops.push((
        format!("{OPEN_TAB}phone-tab"),
        json!({"u": "https://deep.example/", "t": "Deep", "pos": "l", "g": deepest, "a": NOW - 60_000}),
    ));
    phone_log(&folder, ops);
    let mut mac = open_tabs_device("mac", "wM");
    for _ in 0..3 {
        mac.sync(&folder);
    }
    add_regular(&mac, "wM", "keep", "https://keep.example/");
    mac.store
        .dispatch(ardia_state::Action::AddToGroup {
            group: group_keyed(&mac, "G0"),
            tabs: vec![TabId::new("keep")],
        })
        .unwrap();
    mac.sync(&folder);
    mac.cx.memory.lock().clear();
    mac.store
        .dispatch(ardia_state::Action::MoveGroup {
            group: group_keyed(&mac, "G1"),
            before: None,
            pinned: false,
            parent: None,
        })
        .unwrap();
    assert!(within_the_limit(&mac.state()));
    for _ in 0..3 {
        mac.sync(&folder);
    }
    let group = |d: usize| format!("{}G{d}", super::open_tabs::OPEN_GROUP);
    for d in 0..PHONE_DEPTH {
        live_record(&mac, &group(d));
    }
    assert_eq!(
        live_record(&mac, &group(1))["p"],
        Value::Null,
        "G1 moved up"
    );
    let tab = format!("{OPEN_TAB}phone-tab");
    assert_eq!(
        kept(&mac, &tab)["g"],
        json!(deepest),
        "the tab keeps its deep group"
    );
    let local = tab_at(&mac, "https://deep.example/");
    mac.store
        .dispatch(ardia_state::Action::RemoveFromGroups {
            tabs: vec![local.clone()],
        })
        .unwrap();
    for _ in 0..2 {
        mac.sync(&folder);
    }
    let moved = kept(&mac, &tab)["g"].clone();
    assert_ne!(moved, json!(deepest), "moving the tab moves it");
    let holder = group_keyed(&mac, moved.as_str().expect("the tab stays grouped"));
    assert!(mac.state().groups[&holder].tab_ids.contains(&local));
}

#[test]
fn moving_an_ancestor_toward_the_root_keeps_a_phones_folded_pinned_nest() {
    let folder = Folder::default();
    let mut ops = vec![(
        format!("{}P", super::PIN_GROUP),
        json!({"n": "Phone", "i": null, "c": null, "pos": "l"}),
    )];
    for d in 1..=PHONE_DEPTH {
        let parent = if d == 1 {
            "P".to_owned()
        } else {
            format!("N{}", d - 1)
        };
        ops.push((
            format!("{}N{d}", super::PIN_NEST_GROUP),
            json!({"n": format!("Nest {d}"), "i": null, "c": null, "p": parent}),
        ));
    }
    ops.push((
        format!("{}k1", super::PIN_TAB),
        json!({"g": "P", "u": "https://pinned-deep.example/", "t": null, "i": null, "ti": "", "pos": "l"}),
    ));
    ops.push((
        format!("{}k2", super::PIN_TAB),
        json!({"g": "P", "u": "https://pinned-top.example/", "t": null, "i": null, "ti": "", "pos": "m"}),
    ));
    let deepest = format!("N{PHONE_DEPTH}");
    ops.push((format!("{}k1", super::PIN_NEST_TAB), json!({"g": deepest})));
    phone_log(&folder, ops);
    let mut mac = Device::new("mac", base_state("wM", "https://start.example/"));
    for _ in 0..3 {
        mac.sync(&folder);
    }
    mac.cx.memory.lock().clear();
    mac.store
        .dispatch(ardia_state::Action::MoveGroup {
            group: group_keyed(&mac, "N1"),
            before: None,
            pinned: true,
            parent: None,
        })
        .unwrap();
    assert!(within_the_limit(&mac.state()));
    for _ in 0..3 {
        mac.sync(&folder);
    }
    for d in 2..=PHONE_DEPTH {
        live_record(&mac, &format!("{}N{d}", super::PIN_NEST_GROUP));
    }
    assert_eq!(
        kept(&mac, &format!("{}k1", super::PIN_NEST_TAB))["g"],
        json!(deepest),
        "the pin keeps its deep group"
    );
}

fn idle_tabs_on_both(folder: &Folder, a: &mut Device, b: &mut Device, ids: &[String]) {
    const HOUR: i64 = 60 * 60 * 1000;
    for id in ids {
        add_regular(a, "wA", id, &format!("https://{id}.example/"));
    }
    a.edit(|s| {
        for id in ids {
            let tab = Arc::make_mut(&mut s.tabs).get_mut(id.as_str()).unwrap();
            Arc::make_mut(tab).last_active_at = NOW - 13 * HOUR;
        }
    });
    for _ in 0..2 {
        a.sync(folder);
        b.sync(folder);
    }
    for id in ids {
        assert!(b.state().tabs.contains_key(id.as_str()), "{id} reached B");
    }
}

fn send_closes_made_since(d: &Device, before: &BrowserState) -> usize {
    let closes = closed_open_tabs(before, &d.state(), false);
    crate::sync_engine::adapters::tabs::record_open_tab_closes(&mut d.cx.doc.lock(), &closes);
    closes.len()
}

fn open_at(d: &Device, url: &str) -> usize {
    d.state().tabs.values().filter(|t| t.url == url).count()
}

fn retitle(d: &Device, id: &str, title: &str) {
    d.edit(|s| {
        let tab = Arc::make_mut(&mut s.tabs).get_mut(id).unwrap();
        Arc::make_mut(tab).title = title.to_owned();
    });
}

fn reopenable(d: &Device, id: &str) -> bool {
    let url = format!("https://{id}.example/");
    let s = d.state();
    s.closed
        .tabs
        .iter()
        .chain(s.closed.cleaned_tabs.iter())
        .any(|c| c.tab.url == url)
}

#[test]
fn another_macs_automatic_clean_up_does_not_wipe_open_tabs_on_this_mac() {
    let folder = Folder::default();
    let mut a = open_tabs_device("devA", "wA");
    let mut b = open_tabs_device("devB", "wB");
    let ids: Vec<String> = (1..=6).map(|n| format!("w{n}")).collect();
    idle_tabs_on_both(&folder, &mut a, &mut b, &ids);

    let before_sweep = b.state();
    let _timer = crate::auto_clean_up::start_with(&b.store, Box::new(|| NOW))
        .expect("B's automatic clean-up starts");
    b.store
        .dispatch(ardia_state::Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new()
                .set("cleanUpInactiveTabsAfterMinutes", 720.0),
            from_sync: false,
        })
        .expect("B turns on clean-up after 12 hours");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while ids
        .iter()
        .any(|id| b.state().tabs.contains_key(id.as_str()))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "B's timer never swept the idle tabs"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        ids.iter().all(|id| reopenable(&b, id)),
        "B keeps them in Recently Cleaned"
    );
    assert_eq!(
        send_closes_made_since(&b, &before_sweep),
        0,
        "a clean-up isn't a close for other Macs"
    );
    for _ in 0..2 {
        b.sync(&folder);
        a.sync(&folder);
    }
    let a_state = a.state();
    let wiped: Vec<&String> = ids
        .iter()
        .filter(|id| !a_state.tabs.contains_key(id.as_str()))
        .collect();
    assert!(
        wiped.is_empty(),
        "B's automatic clean-up closed {wiped:?} on A, in a profile A never left"
    );
    retitle(&a, "w1", "edited on A");
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    let back: Vec<&String> = ids
        .iter()
        .filter(|id| {
            b.state()
                .tabs
                .values()
                .any(|t| t.url == format!("https://{id}.example/"))
        })
        .collect();
    assert!(back.is_empty(), "B reopened {back:?} it had cleaned up");

    let url = "https://w2.example/";
    let moved = "https://w2.example/moved-on-a";
    a.edit(|s| {
        let tab = Arc::make_mut(&mut s.tabs).get_mut("w2").unwrap();
        Arc::make_mut(tab).url = moved.to_owned();
    });
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    let entry = b
        .state()
        .closed
        .cleaned_tabs
        .iter()
        .find(|c| c.tab.url == url)
        .map(|c| c.id.clone())
        .expect("w2 is in B's Recently Cleaned");
    b.store
        .dispatch(ardia_state::Action::RestoreClosed {
            id: entry,
            window: Some(WindowId::new("wB")),
        })
        .expect("B brings w2 back from Recently Cleaned");
    for _ in 0..2 {
        b.sync(&folder);
        a.sync(&folder);
    }
    let keyed = |d: &Device| {
        d.state()
            .tabs
            .values()
            .filter(|t| t.pin_key() == "w2")
            .count()
    };
    let either = |d: &Device| open_at(d, url) + open_at(d, moved);
    assert_eq!(keyed(&b), 1, "B's restored w2 takes back its sync key");
    assert_eq!(either(&b), 1, "B has one w2");
    assert_eq!(keyed(&a), 1, "A keeps its w2");
    assert_eq!(either(&a), 1, "A has one w2, not a copy");
    assert_eq!(open_at(&a, moved), 1, "A's newer page is kept");
}

#[test]
fn a_close_from_another_mac_can_be_reopened_here() {
    let folder = Folder::default();
    let mut a = open_tabs_device("devA", "wA");
    let mut b = open_tabs_device("devB", "wB");
    let ids: Vec<String> = (1..=6).map(|n| format!("c{n}")).collect();
    idle_tabs_on_both(&folder, &mut a, &mut b, &ids);

    let before = b.state();
    b.store
        .dispatch(ardia_state::Action::CloseTabs {
            tabs: ids.iter().map(|id| TabId::new(id.as_str())).collect(),
            last_closes_window: false,
        })
        .unwrap();
    assert_eq!(send_closes_made_since(&b, &before), ids.len());
    for _ in 0..2 {
        b.sync(&folder);
        a.sync(&folder);
    }
    let a_state = a.state();
    assert!(
        ids.iter().all(|id| !a_state.tabs.contains_key(id.as_str())),
        "a real close still closes the tab on A"
    );
    let lost: Vec<&String> = ids.iter().filter(|id| !reopenable(&a, id)).collect();
    assert!(
        lost.is_empty(),
        "A can't reopen {lost:?} from Recently Closed"
    );

    let url = "https://c1.example/";
    let entry = a
        .state()
        .closed
        .tabs
        .iter()
        .find(|c| c.tab.url == url)
        .map(|c| c.id.clone())
        .expect("c1 is in A's Recently Closed");
    a.store
        .dispatch(ardia_state::Action::RestoreClosed {
            id: entry,
            window: Some(WindowId::new("wA")),
        })
        .expect("A reopens c1");
    let reopened = a
        .state()
        .tabs
        .values()
        .find(|t| t.url == url)
        .map(|t| t.pin_key().to_owned())
        .expect("c1 is open on A again");
    assert_ne!(reopened, "c1", "the reopened tab syncs under a new key");
    for _ in 0..2 {
        a.sync(&folder);
        b.sync(&folder);
    }
    assert!(
        b.state().tabs.values().any(|t| t.url == url),
        "the tab A reopened reaches B"
    );
}

#[test]
fn cleaning_up_a_tab_shared_across_windows_sends_no_close_for_its_other_copy() {
    let a = open_tabs_device("devA", "wA");
    let dispatch = |action| a.store.dispatch(action).expect("action");
    dispatch(ardia_state::Action::OpenWindow {
        kind: WindowKind::Main,
        profile: Some(profile()),
        url: None,
        frame: None,
    });
    add_regular(&a, "wA", "s1", "https://shared.example/");
    dispatch(ardia_state::Action::UpdateSettings {
        patch: ardia_state::settings::SettingsPatch::new().set("shareTabsAcrossWindows", true),
        from_sync: false,
    });
    let copies: Vec<TabId> = a
        .state()
        .tabs
        .values()
        .filter(|t| t.pin_key() == "s1")
        .map(|t| t.id.clone())
        .collect();
    assert!(copies.len() >= 2, "every window lists s1: {copies:?}");
    let before = a.state();
    dispatch(ardia_state::Action::CleanUpTabs {
        tabs: vec![TabId::new("s1")],
    });
    assert!(
        !a.state().tabs.values().any(|t| t.pin_key() == "s1"),
        "the sweep took every copy"
    );
    assert_eq!(
        closed_open_tabs(&before, &a.state(), false),
        Vec::<(ProfileId, String)>::new(),
        "no copy of a cleaned-up tab goes out as a close"
    );
}
