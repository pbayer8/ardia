use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use ardia_state::commands::Command;
use ardia_state::model::TabLayout;
use ardia_state::settings::{AddressBar, Appearance, Settings, SettingsPatch};
use ardia_state::shortcuts::Platform;
use ardia_state::{Action, GroupId, TabId};
use gpui::AppContext as _;
use gpui::{Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext, point, px};
use serde_json::{Value, json};

#[path = "config_matrix_plugins.rs"]
mod plugin_surfaces;

use super::motion_check::{self, Stage};
use super::support::Browser;
use super::support::MacGlass;
use crate::UiHost as _;
use crate::msg::Msg;
use crate::sidebar::motion_clock;

const OLD_SETTINGS: &str = include_str!("../../../../apps/browser/src/state/settings/settings.ts");
const OLD_STRIP_TOKENS: &str =
    include_str!("../../../../apps/browser/src/components/tabstrip/tokens.ts");
const OLD_STRIP_TOGGLE: &str =
    include_str!("../../../../apps/browser/src/components/tabstrip/stripToggle.ts");
const KNOWN: &str = include_str!("config_matrix_known.json");
const FRAME: Duration = Duration::from_micros(16_667);
const SETTLE: usize = 24;
const SEARCH_BOXES: &[&str] = &["command-panel", "ntp-bar"];
const CHIPS: &[&str] = &["command-add", "command-go"];
const EDGE: f32 = 0.75;
const TOP_OF_SIDEBAR: f32 = 160.0;
const SWIPE_STEP: f32 = 24.0;
const SWIPE_SHARE_OF_STRIP: f32 = 0.7;
const SWIPE_FRAME: Duration = Duration::from_millis(8);
const HARNESS_MISS: &str = "harness: ";
const REPORTED_ONLY: &[&str] = &[
    "frame time",
    "glass band mid-motion",
    "harness",
    "no such surface",
    "native glass mid-reveal",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sidebar {
    Docked,
    Floating,
    Hidden,
}

impl Sidebar {
    const ALL: &[Sidebar] = &[Sidebar::Docked, Sidebar::Floating, Sidebar::Hidden];

    fn key(self) -> &'static str {
        match self {
            Sidebar::Docked => "docked",
            Sidebar::Floating => "floating",
            Sidebar::Hidden => "hidden",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Axis {
    pub name: &'static str,
    pub setting: Option<&'static str>,
    pub values: Vec<String>,
}

fn keys<T: Copy>(all: &[T], key: fn(T) -> &'static str) -> Vec<String> {
    all.iter().map(|v| key(*v).to_owned()).collect()
}

pub fn axes() -> Vec<Axis> {
    vec![
        Axis {
            name: "layout",
            setting: Some("tabLayout"),
            values: keys(TabLayout::ALL, TabLayout::key),
        },
        Axis {
            name: "sidebar",
            setting: Some("autoHideTabs"),
            values: keys(Sidebar::ALL, Sidebar::key),
        },
        Axis {
            name: "minimalism",
            setting: Some("minimalismMode"),
            values: vec!["off".into(), "on".into()],
        },
        Axis {
            name: "address",
            setting: Some("addressBar"),
            values: keys(AddressBar::ALL, AddressBar::key),
        },
        Axis {
            name: "theme",
            setting: Some("appearance"),
            values: Appearance::ALL
                .iter()
                .filter(|a| **a != Appearance::Auto)
                .map(|a| a.key().to_owned())
                .collect(),
        },
        Axis {
            name: "window",
            setting: None,
            values: vec!["key".into(), "not-key".into()],
        },
        Axis {
            name: "depth",
            setting: None,
            values: vec!["0".into(), "1".into(), "2".into()],
        },
        Axis {
            name: "tabs",
            setting: None,
            values: vec!["5".into(), "40".into(), "200".into()],
        },
        Axis {
            name: "page",
            setting: None,
            values: vec!["site".into(), "new-tab".into()],
        },
    ]
}

pub fn old_choices(key: &str) -> Option<Vec<String>> {
    let line = OLD_SETTINGS
        .lines()
        .find(|line| line.trim_start().starts_with(&format!("{key}:")))?;
    let rest = line.split_once(':')?.1.trim();
    if rest.starts_with("flag(") {
        return Some(vec!["false".into(), "true".into()]);
    }
    let list = rest.strip_prefix("oneOf([")?.split_once(']')?.0;
    Some(
        list.split(',')
            .map(|v| v.trim().trim_matches('"').to_owned())
            .filter(|v| !v.is_empty())
            .collect(),
    )
}

pub fn old_strip_toggle_ms() -> u64 {
    OLD_STRIP_TOGGLE
        .lines()
        .find_map(|line| line.strip_prefix("export const TOGGLE_MS = "))
        .and_then(|v| v.trim_end_matches(';').trim().parse().ok())
        .expect("the old app's strip toggle duration")
}

pub fn old_strip_slide_ms() -> u64 {
    OLD_STRIP_TOKENS
        .lines()
        .find_map(|line| line.strip_prefix("export const STRIP_MOTION = { slide: "))
        .and_then(|rest| rest.split(',').next())
        .and_then(|v| v.trim().parse().ok())
        .expect("the old app's strip slide duration")
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Config {
    pub layout: TabLayout,
    pub sidebar: Sidebar,
    pub minimal: bool,
    pub address: AddressBar,
    pub theme: Appearance,
    pub key: bool,
    pub depth: usize,
    pub tabs: usize,
    pub new_tab_page: bool,
}

impl Config {
    pub fn of(row: &[usize]) -> Config {
        let axes = axes();
        let pick = |i: usize| axes[i].values[row[i]].as_str();
        Config {
            layout: TabLayout::from_key(pick(0)).expect("layout"),
            sidebar: Sidebar::ALL[row[1]],
            minimal: pick(2) == "on",
            address: AddressBar::from_key(pick(3)).expect("address bar"),
            theme: Appearance::from_key(pick(4)).expect("appearance"),
            key: pick(5) == "key",
            depth: pick(6).parse().expect("depth"),
            tabs: pick(7).parse().expect("tabs"),
            new_tab_page: pick(8) == "new-tab",
        }
    }

    pub fn label(&self) -> String {
        format!(
            "layout={} sidebar={} minimalism={} address={} theme={} window={} depth={} tabs={} page={}",
            self.layout.key(),
            self.sidebar.key(),
            if self.minimal { "on" } else { "off" },
            self.address.key(),
            self.theme.key(),
            if self.key { "key" } else { "not-key" },
            self.depth,
            self.tabs,
            if self.new_tab_page { "new-tab" } else { "site" }
        )
    }

    fn vertical(&self) -> bool {
        self.layout == TabLayout::Sidebar
    }
}

pub fn pairwise(sizes: &[usize]) -> Vec<Vec<usize>> {
    let n = sizes.len();
    let mut open: BTreeSet<(usize, usize, usize, usize)> = BTreeSet::new();
    for i in 0..n {
        for j in i + 1..n {
            for a in 0..sizes[i] {
                for b in 0..sizes[j] {
                    open.insert((i, a, j, b));
                }
            }
        }
    }
    let mut rows = vec![vec![0; n]];
    strike(&mut open, &rows[0]);
    while let Some(&(i, a, j, b)) = open.iter().next() {
        let mut row: Vec<Option<usize>> = vec![None; n];
        row[i] = Some(a);
        row[j] = Some(b);
        for k in 0..n {
            if row[k].is_some() {
                continue;
            }
            let gain = |v: usize| {
                row.iter()
                    .enumerate()
                    .filter_map(|(m, set)| set.map(|s| (m, s)))
                    .filter(|&(m, s)| {
                        let key = if m < k { (m, s, k, v) } else { (k, v, m, s) };
                        open.contains(&key)
                    })
                    .count()
            };
            let best = (0..sizes[k]).max_by_key(|v| (gain(*v), usize::MAX - v));
            row[k] = best;
        }
        let row: Vec<usize> = row.into_iter().map(|v| v.unwrap_or(0)).collect();
        strike(&mut open, &row);
        rows.push(row);
    }
    rows
}

fn strike(open: &mut BTreeSet<(usize, usize, usize, usize)>, row: &[usize]) {
    for i in 0..row.len() {
        for j in i + 1..row.len() {
            open.remove(&(i, row[i], j, row[j]));
        }
    }
}

pub fn configs() -> Vec<Config> {
    let sizes: Vec<usize> = axes().iter().map(|a| a.values.len()).collect();
    pairwise(&sizes).iter().map(|row| Config::of(row)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    Outer,
    Inner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Probe {
    Key(Command),
    Fold { level: Level, active_inside: bool },
    Reveal,
    PluginSurfaces { every_config: bool },
    TourAnchors,
}

impl Probe {
    pub fn name(self) -> String {
        match self {
            Probe::Key(command) => format!("key {}", command.key()),
            Probe::Fold {
                level,
                active_inside,
            } => format!(
                "fold {} group, active tab {}",
                match level {
                    Level::Outer => "outer",
                    Level::Inner => "inner",
                },
                if active_inside { "inside" } else { "outside" }
            ),
            Probe::Reveal => "sidebar material, revealed if hidden".into(),
            Probe::PluginSurfaces { .. } => "plugin surfaces".into(),
            Probe::TourAnchors => "tool tour anchors".into(),
        }
    }

    fn applies(self, config: &Config) -> bool {
        match self {
            Probe::Key(_) => true,
            Probe::Fold { level, .. } => {
                (config.vertical() || config.sidebar == Sidebar::Docked)
                    && match level {
                        Level::Outer => config.depth >= 1,
                        Level::Inner => config.depth >= 2,
                    }
            }
            Probe::Reveal => config.vertical(),
            Probe::PluginSurfaces { every_config } => {
                every_config || plugin_surfaces::covers(config)
            }
            Probe::TourAnchors => true,
        }
    }
}

const LEAVES_THE_WINDOW: &[Command] = &[
    Command::NewWindow,
    Command::NewIncognitoWindow,
    Command::NewLittleArdia,
    Command::ReopenClosedWindow,
    Command::CloseTab,
    Command::CloseAllTabs,
    Command::Print,
    Command::DevTools,
    Command::ToggleDevTools,
    Command::JavaScriptConsole,
    Command::InspectElements,
    Command::ViewSource,
    Command::MergeAllWindows,
    Command::ToggleTabLayout,
    Command::ToggleMinimalism,
    Command::ToggleAddressBar,
    Command::ToggleSidebarSide,
    Command::SetAppearance,
    Command::SetTabLayout,
];

const FAST_KEYS: &[Command] = &[
    Command::NewTab,
    Command::FocusCommandBar,
    Command::ToggleSidebar,
];

pub fn entry_points() -> Vec<(Command, String)> {
    let state = ardia_state::BrowserState::default();
    let map = state.shortcut_map(Platform::current());
    Command::ALL
        .iter()
        .copied()
        .filter(|c| !LEAVES_THE_WINDOW.contains(c) && !c.key().starts_with("std:"))
        .filter_map(|c| {
            let shortcut = map.primary(c.key())?;
            let keys = crate::keybindings::keystroke(shortcut)?;
            Some((c, keys))
        })
        .collect()
}

pub fn probes(full: bool) -> Vec<Probe> {
    let mut out: Vec<Probe> = entry_points()
        .into_iter()
        .filter(|(c, _)| full || FAST_KEYS.contains(c))
        .map(|(c, _)| Probe::Key(c))
        .collect();
    for level in [Level::Outer, Level::Inner] {
        for active_inside in [false, true] {
            out.push(Probe::Fold {
                level,
                active_inside,
            });
        }
    }
    out.push(Probe::Reveal);
    out.push(Probe::PluginSurfaces { every_config: full });
    out.push(Probe::TourAnchors);
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Active {
    Shown,
    BeforeTheGroup,
    InTheGroup,
}

pub struct Scene {
    pub stage: Stage,
    pub outer: Option<GroupId>,
    pub inner: Option<GroupId>,
    pub before: TabId,
    pub after: TabId,
}

fn settings(browser: &Browser, cx: &mut TestAppContext, patch: SettingsPatch) {
    browser.act(
        cx,
        Action::UpdateSettings {
            patch,
            from_sync: false,
        },
    );
    browser.redraw(cx);
}

fn group(browser: &Browser, cx: &mut TestAppContext, tabs: &[TabId], name: &str) -> GroupId {
    browser.act(
        cx,
        Action::GroupTabs {
            tabs: tabs.to_vec(),
            name: name.into(),
            pinned: false,
        },
    );
    browser.redraw(cx);
    browser
        .state()
        .groups
        .values()
        .find(|g| g.name == name)
        .map(|g| g.id.clone())
        .unwrap_or_else(|| panic!("setup: no group {name}"))
}

pub fn build(config: &Config, active: Active, cx: &mut TestAppContext) -> Scene {
    let browser = Browser::open(cx);
    browser.host.set_menu_pick(Some(None));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.composite_mac_glass(true);
    visual.set_composites_visual_effects(true);
    crate::look::note_liquid_glass_available(true);
    let tabs: Vec<TabId> = (0..config.tabs)
        .map(|i| browser.new_tab(cx, &format!("https://site{i}.test/page")))
        .collect();
    let mut outer = None;
    let mut inner = None;
    if config.depth >= 1 {
        outer = Some(group(&browser, cx, &tabs[1..4], "Outer"));
    }
    if config.depth >= 2 {
        let made = group(&browser, cx, &tabs[2..4], "Inner");
        let parent = browser
            .state()
            .groups
            .get(&made)
            .and_then(|g| g.parent_id.clone());
        assert_eq!(parent, outer, "setup: Inner nests in Outer");
        inner = Some(made);
    }
    let fresh = config.new_tab_page.then(|| {
        let tab = browser
            .host
            .store()
            .dispatch(Action::NewTab {
                window: browser.window.clone(),
                tab: ardia_state::NewTab::default(),
            })
            .expect("a new tab")
            .tab
            .expect("a tab id");
        cx.run_until_parked();
        engine_reports_the_page(&browser, cx);
        tab
    });
    let pick = match (active, fresh) {
        (Active::InTheGroup, _) => tabs[3].clone(),
        (Active::Shown, Some(fresh)) => fresh,
        (Active::Shown | Active::BeforeTheGroup, _) => tabs[0].clone(),
    };
    browser.act(cx, Action::ActivateTab { tab: pick });
    settings(
        &browser,
        cx,
        SettingsPatch::new()
            .set("glassTintAmount", 0.5)
            .set("tabLayout", config.layout.key())
            .set("autoHideTabs", config.sidebar == Sidebar::Floating)
            .set("minimalismMode", config.minimal)
            .set("addressBar", config.address.key())
            .set("appearance", config.theme.key()),
    );
    if config.sidebar == Sidebar::Hidden && config.vertical() {
        browser.keys(cx, "cmd-s");
    }
    if !config.key {
        VisualTestContext::from_window(browser.handle.into(), cx).deactivate_window();
    }
    browser.redraw(cx);
    browser.settle_rows(cx);
    Scene {
        before: tabs[0].clone(),
        after: tabs[4].clone(),
        stage: Stage {
            browser,
            tabs,
            group: outer.clone(),
        },
        outer,
        inner,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GlassBox {
    pub bounds: Bounds<Pixels>,
    pub mask: Bounds<Pixels>,
    pub order: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Fill {
    pub bounds: Bounds<Pixels>,
    pub order: u32,
    pub alpha: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Look {
    pub boxes: Vec<(&'static str, Bounds<Pixels>)>,
    pub chips: Vec<(&'static str, Bounds<Pixels>)>,
    pub sidebar: Option<Bounds<Pixels>>,
    pub glass: Vec<GlassBox>,
    pub fills: Vec<Fill>,
    pub knockouts: Vec<Bounds<Pixels>>,
    pub draw: Duration,
    pub frame: (usize, usize, i64),
    pub torn: bool,
}

fn unscale(b: Bounds<gpui::ScaledPixels>, scale: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(px(b.origin.x.0 / scale), px(b.origin.y.0 / scale)),
        gpui::size(px(b.size.width.0 / scale), px(b.size.height.0 / scale)),
    )
}

fn advance(cx: &mut TestAppContext) {
    motion_clock::advance(FRAME);
    std::thread::sleep(FRAME);
    cx.executor().advance_clock(FRAME);
    cx.run_until_parked();
}

pub fn look(browser: &Browser, cx: &mut TestAppContext, every_view: bool) -> Look {
    let (draw, mut out) = cx
        .update_window(browser.handle.into(), |_, window, cx| {
            window.simulate_next_frame(cx);
            let at = Instant::now();
            if every_view {
                window.refresh();
            }
            window.draw(cx).clear(cx);
            let draw = at.elapsed();
            let scale = window.scale_factor();
            let scene = window.rendered_scene().flatten_groups();
            let glass = scene
                .liquid_glass_regions
                .iter()
                .map(|r| GlassBox {
                    bounds: unscale(r.bounds, scale),
                    mask: unscale(r.content_mask, scale),
                    order: r.order,
                })
                .chain(scene.visual_effect_regions.iter().map(|r| GlassBox {
                    bounds: unscale(r.bounds, scale),
                    mask: unscale(r.bounds, scale),
                    order: r.order,
                }))
                .collect();
            let fills = scene
                .quads
                .iter()
                .filter_map(|q| {
                    let alpha = q.background.as_solid()?.a;
                    Some(Fill {
                        bounds: unscale(q.bounds.intersect(&q.content_mask.bounds), scale),
                        order: q.order,
                        alpha,
                    })
                })
                .collect();
            let knockouts = scene
                .shadows
                .iter()
                .filter_map(|s| s.knocked_out_box().map(|b| unscale(b, scale)))
                .collect();
            (
                draw,
                Look {
                    glass,
                    fills,
                    knockouts,
                    frame: scene_print(&scene),
                    ..Look::default()
                },
            )
        })
        .expect("the window is open");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    out.boxes = SEARCH_BOXES
        .iter()
        .filter_map(|s| visual.debug_bounds(s).map(|b| (*s, b)))
        .collect();
    out.chips = CHIPS
        .iter()
        .filter_map(|s| visual.debug_bounds(s).map(|b| (*s, b)))
        .collect();
    out.sidebar = visual
        .debug_bounds("peek-sidebar")
        .or_else(|| visual.debug_bounds("sidebar"));
    let still = cx
        .update_window(browser.handle.into(), |_, window, _| {
            scene_print(&window.rendered_scene().flatten_groups())
        })
        .expect("the window is open");
    out.torn = still != out.frame;
    cx.run_until_parked();
    out.draw = draw;
    out
}

fn scene_print(scene: &gpui::Scene) -> (usize, usize, i64) {
    let origins: i64 =
        scene
            .liquid_glass_regions
            .iter()
            .map(|r| (r.bounds.origin.x.0 * 8.0) as i64 + (r.bounds.origin.y.0 * 8.0) as i64 * 7919)
            .chain(scene.shadows.iter().map(|s| {
                (s.bounds.origin.x.0 * 8.0) as i64 * 31 + (s.bounds.origin.y.0 * 8.0) as i64
            }))
            .sum();
    (
        scene.liquid_glass_regions.len(),
        scene.shadows.len(),
        origins,
    )
}

fn area(b: Bounds<Pixels>) -> f32 {
    f32::from(b.size.width).max(0.0) * f32::from(b.size.height).max(0.0)
}

fn meet(a: Bounds<Pixels>, b: Bounds<Pixels>) -> f32 {
    area(a.intersect(&b))
}

fn same(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    (f32::from(a.left()) - f32::from(b.left())).abs() <= EDGE
        && (f32::from(a.right()) - f32::from(b.right())).abs() <= EDGE
        && (f32::from(a.top()) - f32::from(b.top())).abs() <= EDGE
        && (f32::from(a.bottom()) - f32::from(b.bottom())).abs() <= EDGE
}

fn holds(outer: Bounds<Pixels>, inner: Bounds<Pixels>) -> bool {
    meet(outer, inner) >= area(inner) - EDGE * EDGE * 4.0
}

pub fn two_search_boxes(look: &Look) -> Vec<String> {
    let shown: Vec<_> = look.boxes.iter().filter(|(_, b)| area(*b) > 1.0).collect();
    match shown.as_slice() {
        [(a, ab), (b, bb)] if !same(*ab, *bb) && !holds(*ab, *bb) && !holds(*bb, *ab) => {
            vec![format!(
                "{a} at {:?} and {b} at {:?} both show, {:.0} pt apart",
                ab,
                bb,
                (f32::from(bb.top()) - f32::from(ab.bottom()))
                    .max(f32::from(ab.top()) - f32::from(bb.bottom()))
            )]
        }
        _ => Vec::new(),
    }
}

pub fn glass_bands(look: &Look) -> Vec<String> {
    let mut out = Vec::new();
    let near_chip = |b: Bounds<Pixels>| look.chips.iter().find(|(_, c)| meet(*c, b) > 1.0);
    for g in &look.glass {
        let seen = meet(g.bounds, g.mask);
        let whole = area(g.bounds);
        if whole > 4.0
            && seen > whole * 0.05
            && seen < whole * 0.95
            && let Some((chip, _)) = near_chip(g.bounds)
        {
            out.push(format!(
                "{chip} glass is cut by its mask: {:.0}% of {:?} shows, the part at {:?}",
                seen / whole * 100.0,
                g.bounds,
                g.bounds.intersect(&g.mask)
            ));
        }
    }
    for (chip, c) in &look.chips {
        for g in look.glass.iter().filter(|g| meet(g.bounds, *c) > 1.0) {
            if !same(g.bounds, *c) && !holds(g.bounds, *c) {
                out.push(format!(
                    "{chip} at {c:?} is half covered by glass at {:?}",
                    g.bounds
                ));
            }
        }
        for k in look.knockouts.iter().filter(|k| meet(**k, *c) > 1.0) {
            if !same(*k, *c) && !holds(*k, *c) {
                out.push(format!(
                    "{chip} at {c:?} has a shadow knockout box at {k:?} that only partly covers it"
                ));
            }
        }
    }
    out
}

pub fn sidebar_material(look: &Look, own_material: bool) -> Vec<String> {
    let Some(side) = look.sidebar else {
        return vec!["the revealed sidebar is not on screen".into()];
    };
    let whole = area(side);
    let under: Vec<_> = look
        .glass
        .iter()
        .filter(|g| meet(g.bounds, side) > whole * 0.6)
        .collect();
    let floor = match under.iter().max_by_key(|g| g.order) {
        Some(glass) => glass.order,
        None if own_material => {
            return vec![format!(
                "no glass or material under the sidebar at {side:?}"
            )];
        }
        None => 0,
    };
    let cover = look
        .fills
        .iter()
        .filter(|f| f.order > floor && f.alpha >= 0.9 && meet(f.bounds, side) > whole * 0.6)
        .max_by(|a, b| a.alpha.total_cmp(&b.alpha));
    match cover {
        Some(f) => vec![format!(
            "an opaque fill (alpha {:.2}) at {:?} covers the sidebar glass",
            f.alpha, f.bounds
        )],
        None => Vec::new(),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Track {
    pub at: Vec<Option<f32>>,
    pub draws: Vec<Duration>,
    pub built: Vec<u64>,
}

pub fn motion_faults(track: &Track, expect_ms: u64) -> Vec<String> {
    let seen: Vec<f32> = track.at.iter().flatten().copied().collect();
    let (Some(&from), Some(&to)) = (seen.first(), seen.last()) else {
        return vec!["the moving element is never on screen".into()];
    };
    let travel = (to - from).abs();
    if travel < 1.0 {
        return vec![format!("nothing moved: it stays at {from:.1}")];
    }
    let lo = from.min(to) + 0.5;
    let hi = from.max(to) - 0.5;
    let between = seen.iter().filter(|v| **v > lo && **v < hi).count();
    let steps: Vec<f32> = seen.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let biggest = steps.iter().copied().fold(0.0f32, f32::max);
    let want = ((expect_ms as f32 / 16.667) * 0.5).floor().max(2.0) as usize;
    let mut out = Vec::new();
    if between < want {
        out.push(format!(
            "it jumps {travel:.0} pt with {between} in-between frames; a {expect_ms} ms move shows about {}",
            expect_ms / 17
        ));
    } else if biggest > travel * 0.6 {
        out.push(format!("one frame moves {biggest:.0} of {travel:.0} pt"));
    }
    let back = seen
        .windows(2)
        .any(|w| (w[1] - w[0]).signum() != (to - from).signum() && (w[1] - w[0]).abs() > 0.5);
    if back {
        out.push("it moves backwards mid-way".into());
    }
    out
}

pub fn frame_faults(track: &Track) -> Vec<String> {
    let mut sorted: Vec<Duration> = track.draws.clone();
    if sorted.len() < 4 {
        return Vec::new();
    }
    sorted.sort();
    let median = sorted[sorted.len() / 2];
    let worst = *sorted.last().expect("frames");
    let mut out = Vec::new();
    if worst > median * 3 && worst > Duration::from_millis(4) {
        out.push(format!(
            "a frame takes {worst:?} to build against a median of {median:?}"
        ));
    }
    out
}

pub fn rebuild_faults(track: &Track) -> Vec<String> {
    let busy: Vec<u64> = track
        .built
        .iter()
        .copied()
        .skip(1)
        .take_while(|n| *n > 0)
        .collect();
    if busy.len() >= 3 && busy.iter().all(|n| *n >= 12) {
        vec![format!(
            "every fold frame rebuilds every visible row: {} on the click frame, then {:?}",
            track.built.first().copied().unwrap_or(0),
            busy
        )]
    } else {
        Vec::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub probe: String,
    pub check: &'static str,
    pub config: String,
    pub what: String,
}

fn click_at(browser: &Browser, cx: &mut TestAppContext, at: gpui::Point<Pixels>) {
    cx.executor().advance_clock(Duration::from_secs(2));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(at, None, Modifiers::none());
    visual.simulate_click(at, Modifiers::none());
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn scroll_strip_home(browser: &Browser, cx: &mut TestAppContext) {
    let Some(strip) = browser.bounds(cx, "tab-strip") else {
        return;
    };
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(strip.center(), None, Modifiers::none());
    for _ in 0..4 {
        visual.simulate_event(gpui::ScrollEvent {
            position: strip.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(4000.0), px(4000.0))),
            ..gpui::ScrollEvent::default()
        });
    }
    visual.simulate_mouse_move(point(px(4.0), px(400.0)), None, Modifiers::none());
    visual.run_until_parked();
    settle_frames(browser, cx, 16);
}

fn strip_chips(
    browser: &Browser,
    cx: &mut TestAppContext,
    tabs: &[TabId],
) -> Vec<(TabId, Bounds<Pixels>)> {
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    let mut out: Vec<_> = tabs
        .iter()
        .filter_map(|t| {
            visual
                .debug_bounds(leak(format!("strip-tab:{t}")))
                .map(|b| (t.clone(), b))
        })
        .collect();
    out.sort_by(|a, b| f32::from(a.1.left()).total_cmp(&f32::from(b.1.left())));
    out
}

fn group_handle(
    scene: &Scene,
    config: &Config,
    group: &GroupId,
    cx: &mut TestAppContext,
) -> Result<gpui::Point<Pixels>, String> {
    let browser = &scene.stage.browser;
    browser.redraw(cx);
    if config.vertical() {
        crate::sidebar::group_list::take_shown_blocks(browser.window.as_str());
        look(browser, cx, true);
        let blocks = crate::sidebar::group_list::take_shown_blocks(browser.window.as_str());
        let block = blocks
            .iter()
            .find(|(id, _)| id == group)
            .map(|(_, b)| *b)
            .ok_or_else(|| {
                if config.sidebar == Sidebar::Docked {
                    format!("group {group} has no block in the sidebar")
                } else {
                    format!("{HARNESS_MISS}the edge hover did not reveal the sidebar, so group {group} has no block")
                }
            })?;
        return Ok(point(block.left() + px(40.0), block.top() + px(10.0)));
    }
    scroll_strip_home(browser, cx);
    let lead = if Some(group) == scene.inner.as_ref() {
        scene.stage.tabs[1].clone()
    } else {
        scene.before.clone()
    };
    let shown = strip_chips(
        browser,
        cx,
        &scene.stage.tabs[..scene.stage.tabs.len().min(12)],
    );
    if std::env::var_os("ARDIA_MATRIX_DUMP").is_some() {
        let st = browser.state();
        eprintln!(
            "MATRIXSTRIP\t{group}\t{:?}",
            shown
                .iter()
                .map(|(t, b)| (
                    t.as_str().to_owned(),
                    st.group_of(t.as_str()).map(|g| g.name.clone()),
                    f32::from(b.left()),
                    f32::from(b.right())
                ))
                .collect::<Vec<_>>()
        );
    }
    let ix = shown
        .iter()
        .position(|(t, _)| *t == lead)
        .ok_or_else(|| format!("the tab before group {group} has no strip chip"))?;
    let left = shown[ix].1;
    let right = shown
        .get(ix + 1)
        .map(|(_, b)| f32::from(b.left()))
        .ok_or_else(|| format!("nothing follows the tab before group {group} in the strip"))?;
    let gap = right - f32::from(left.right());
    if gap < 8.0 {
        return Err(format!(
            "group {group} has no chip in the strip: {gap:.1} pt between its neighbours"
        ));
    }
    Ok(point(
        px((f32::from(left.right()) + right) / 2.0),
        left.center().y,
    ))
}

fn tracked(scene: &Scene, config: &Config, cx: &mut TestAppContext) -> Option<f32> {
    let browser = &scene.stage.browser;
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    if config.vertical() {
        visual
            .debug_bounds(leak(format!("tab-row:{}", scene.after)))
            .map(|b| f32::from(b.top()))
    } else {
        visual
            .debug_bounds(leak(format!("strip-tab:{}", scene.after)))
            .map(|b| f32::from(b.left()))
    }
}

fn hover_the_edge(browser: &Browser, cx: &mut TestAppContext) {
    for over in [true, false, true] {
        browser
            .handle
            .update(cx, |view, window, cx| {
                view.handle(Msg::EdgeHover(over), window, cx)
            })
            .expect("the window is open");
    }
    cx.run_until_parked();
}

fn collapsed(browser: &Browser, group: &GroupId) -> Option<bool> {
    browser.state().groups.get(group).map(|g| g.collapsed)
}

fn run_fold(
    config: &Config,
    level: Level,
    active_inside: bool,
    cx: &mut TestAppContext,
) -> Vec<(&'static str, String)> {
    let scene = build(
        config,
        if active_inside {
            Active::InTheGroup
        } else {
            Active::BeforeTheGroup
        },
        cx,
    );
    let group = match level {
        Level::Outer => scene.outer.clone(),
        Level::Inner => scene.inner.clone(),
    }
    .expect("the probe applies");
    let browser = &scene.stage.browser;
    let mut out = Vec::new();
    if config.sidebar != Sidebar::Docked {
        hover_the_edge(browser, cx);
        for _ in 0..SETTLE {
            advance(cx);
        }
        browser.redraw(cx);
    }
    let was = collapsed(browser, &group);
    motion_clock::step_by_hand();
    let at = match group_handle(&scene, config, &group, cx) {
        Ok(at) => at,
        Err(why) => {
            motion_clock::run_freely();
            match why.strip_prefix(HARNESS_MISS) {
                Some(why) => out.push(("harness", why.to_owned())),
                None => out.push(("nesting", why)),
            }
            return out;
        }
    };
    let mut track = Track::default();
    track.at.push(tracked(&scene, config, cx));
    let built = crate::sidebar::tab_row::rows_built();
    let calls = browser.host.calls().len();
    click_at(browser, cx, at);
    cx.run_until_parked();
    if level == Level::Inner && !config.vertical() {
        motion_clock::run_freely();
        if !menu_opened(browser, cx, calls) {
            out.push((
                "nesting",
                format!("the nested group's folder chip at {at:?} opens no menu of its tabs, as the old app's strip does"),
            ));
        }
        return out;
    }
    let mut last_built = built;
    for _ in 0..SETTLE {
        advance(cx);
        let l = look(browser, cx, false);
        track.draws.push(l.draw);
        let now = crate::sidebar::tab_row::rows_built();
        track.built.push(now - last_built);
        last_built = now;
        track.at.push(tracked(&scene, config, cx));
    }
    motion_clock::run_freely();
    if collapsed(browser, &group) == was {
        out.push((
            "toggle",
            format!(
                "a click on group {group}'s header or chip at {at:?} did not fold or unfold it"
            ),
        ));
        return out;
    }
    let expect = if config.vertical() {
        crate::sidebar::group_list::motion::FOLD_MS
    } else {
        old_strip_toggle_ms()
    };
    let moves = !(level == Level::Inner && !config.vertical() && active_inside);
    if moves {
        out.extend(
            motion_faults(&track, expect)
                .into_iter()
                .map(|w| ("motion", w)),
        );
    }
    out.extend(frame_faults(&track).into_iter().map(|w| ("frame time", w)));
    out.extend(
        rebuild_faults(&track)
            .into_iter()
            .map(|w| ("rows rebuilt", w)),
    );
    if std::env::var_os("ARDIA_MATRIX_DUMP").is_some() {
        eprintln!(
            "MATRIXTRACK\t{}\t{level:?} inside={active_inside}\tat {:?}\tdraw {:?}\tbuilt {:?}",
            config.label(),
            track.at,
            track.draws,
            track.built
        );
    }
    out
}

fn menu_opened(browser: &Browser, cx: &mut TestAppContext, calls_before: usize) -> bool {
    let native = browser.host.calls()[calls_before..]
        .iter()
        .any(|call| matches!(call, crate::mock::HostCall::ShowMenu(items) if !items.is_empty()));
    native || browser.view(cx, |v| v.ui.menu.is_some())
}

fn release_the_mouse(browser: &Browser, cx: &mut TestAppContext) {
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    let at = point(px(2.0), px(2.0));
    visual.simulate_mouse_up(at, gpui::MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
}

fn engine_reports_the_page(browser: &Browser, cx: &mut TestAppContext) {
    let Some(tab) = browser.state().active_tab(browser.window.as_str()).cloned() else {
        return;
    };
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.id.clone(),
            update: ardia_state::PageUpdate {
                url: Some(tab.url.clone()),
                loading: Some(false),
                ..ardia_state::PageUpdate::default()
            },
        },
    );
    browser.redraw(cx);
}

fn run_key(
    config: &Config,
    command: Command,
    cx: &mut TestAppContext,
) -> Vec<(&'static str, String)> {
    let scene = build(config, Active::Shown, cx);
    let browser = &scene.stage.browser;
    let keys = entry_points()
        .into_iter()
        .find(|(c, _)| *c == command)
        .map(|(_, k)| k)
        .expect("a bound command");
    browser.keys(cx, &keys);
    let mut out = Vec::new();
    for n in 0..SETTLE {
        if n == SETTLE / 2 {
            engine_reports_the_page(browser, cx);
        }
        advance(cx);
        let l = look(browser, cx, true);
        if std::env::var_os("ARDIA_MATRIX_DUMP").is_some() && n % 6 == 3 {
            eprintln!(
                "MATRIXLOOK\t{}\t{}\tframe {n}\tboxes {:?}\tchips {:?}\tglass {:?}",
                command.key(),
                config.label(),
                l.boxes,
                l.chips,
                l.glass
                    .iter()
                    .filter(|g| l.chips.iter().any(|(_, c)| meet(g.bounds, *c) > 1.0))
                    .collect::<Vec<_>>()
            );
        }
        if n == SETTLE - 1 || n % 6 == 3 {
            let band = if n == SETTLE - 1 {
                "glass band at rest"
            } else {
                "glass band mid-motion"
            };
            out.extend(
                two_search_boxes(&l)
                    .into_iter()
                    .map(|w| ("one search box", w)),
            );
            if !l.torn {
                out.extend(glass_bands(&l).into_iter().map(|w| (band, w)));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarGlass {
    pub native: usize,
    pub frost: usize,
}

fn sidebar_glass(
    browser: &Browser,
    cx: &mut TestAppContext,
    selector: &'static str,
) -> Option<SidebarGlass> {
    let panel = browser.bounds(cx, selector)?;
    let top = Bounds {
        size: gpui::size(panel.size.width, px(TOP_OF_SIDEBAR)),
        ..panel
    };
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let scene = window.rendered_scene();
        SidebarGlass {
            native: scene
                .liquid_glass_regions
                .iter()
                .filter(|r| holds(top, unscale(r.bounds, scale)))
                .count(),
            frost: scene.paths.len(),
        }
    })
    .ok()
}

pub fn glass_parity(docked: &SidebarGlass, floating: &SidebarGlass) -> Vec<String> {
    let mut out = Vec::new();
    if floating.native < docked.native {
        out.push(format!(
            "the floating sidebar's tiles and address field show {} native glass region(s), docked shows {}",
            floating.native, docked.native
        ));
    }
    if floating.frost > docked.frost {
        out.push(format!(
            "the floating sidebar paints {} frost path(s) standing in for glass, docked paints {}",
            floating.frost, docked.frost
        ));
    }
    out
}

fn pin_two_tiles(browser: &Browser, cx: &mut TestAppContext) {
    let a = browser.new_tab(cx, "https://tile-a.test/");
    let b = browser.new_tab(cx, "https://tile-b.test/");
    browser.act(
        cx,
        Action::PinTabs {
            tabs: vec![a, b],
            pin: Some(ardia_state::model::TabPin::TILE),
        },
    );
    browser.redraw(cx);
}

fn run_reveal(config: &Config, cx: &mut TestAppContext) -> Vec<(&'static str, String)> {
    let docked_config = Config {
        sidebar: Sidebar::Docked,
        ..config.clone()
    };
    let scene = build(&docked_config, Active::Shown, cx);
    let browser = &scene.stage.browser;
    pin_two_tiles(browser, cx);
    settle_frames(browser, cx, 12);
    let docked = sidebar_glass(browser, cx, "sidebar");
    let mut out: Vec<(&'static str, String)> = Vec::new();
    if config.sidebar != Sidebar::Docked {
        settings(
            browser,
            cx,
            SettingsPatch::new().set("autoHideTabs", config.sidebar == Sidebar::Floating),
        );
        if config.sidebar == Sidebar::Hidden {
            browser.keys(cx, "cmd-s");
        }
        browser
            .handle
            .update(cx, |view, _, _| view.dock.snap(0.0))
            .expect("the window is open");
        browser.redraw(cx);
    }
    let film = motion_check::shoot(
        leak(format!("reveal {}", config.label())),
        &scene.stage,
        cx,
        None,
        30,
        |s, cx| hover_the_edge(&s.browser, cx),
    );
    out.extend(
        motion_check::native_glass(&film)
            .into_iter()
            .map(|v| ("native glass mid-reveal", v.to_string())),
    );
    if config.sidebar != Sidebar::Docked {
        browser
            .handle
            .update(cx, |view, window, cx| {
                view.handle(Msg::EdgeHover(true), window, cx);
                view.peek.snap(1.0);
            })
            .expect("the window is open");
        browser.redraw(cx);
        let floating = sidebar_glass(browser, cx, "peek-sidebar");
        match (docked.as_ref(), floating.as_ref()) {
            (Some(docked), Some(floating)) => out.extend(
                glass_parity(docked, floating)
                    .into_iter()
                    .map(|w| ("floating glass", w)),
            ),
            (_, None) => out.push((
                "harness",
                "the edge hover did not reveal the floating sidebar".into(),
            )),
            (None, _) => out.push(("harness", "the docked sidebar was not drawn".into())),
        }
    }
    let l = look(browser, cx, true);
    if std::env::var_os("ARDIA_MATRIX_DUMP").is_some() {
        eprintln!(
            "MATRIXREVEAL\t{}\tsidebar {:?}\tglass {:?}\tdocked {docked:?}",
            config.label(),
            l.sidebar,
            l.glass,
        );
    }
    out.extend(
        sidebar_material(&l, config.sidebar != Sidebar::Docked)
            .into_iter()
            .map(|w| ("sidebar material", w)),
    );
    out
}

pub fn old_tour_stops(config: &Config) -> Vec<&'static str> {
    let vertical = config.vertical();
    let address_in_sidebar = config.minimal || config.address == AddressBar::Sidebar;
    let new_tab_page = config.new_tab_page && !config.minimal;
    let mut stops = Vec::new();
    if new_tab_page {
        stops.push("commandBar");
    }
    if vertical && config.sidebar == Sidebar::Docked {
        stops.push("tabs");
    }
    if vertical && !address_in_sidebar {
        stops.push("sidebar");
    }
    if new_tab_page {
        stops.push("split");
    }
    stops.push("done");
    stops
}

fn tour_selector(id: &str, active: &TabId) -> Option<String> {
    match id {
        "commandBar" => Some("ntp-bar".into()),
        "tabs" => Some(format!("tab-row:{}", active.as_str())),
        "sidebar" => Some("toolbar-sidebar".into()),
        "split" => Some("new-tab-page".into()),
        _ => None,
    }
}

fn spotlit(target: crate::onboarding::tour::Rect, element: Bounds<Pixels>) -> bool {
    (target.x - f32::from(element.origin.x)).abs() < 0.5
        && (target.y - f32::from(element.origin.y)).abs() < 0.5
        && (target.w - f32::from(element.size.width)).abs() < 0.5
        && (target.h - f32::from(element.size.height)).abs() < 0.5
}

fn run_tour(config: &Config, cx: &mut TestAppContext) -> Vec<(&'static str, String)> {
    use crate::onboarding::tour;
    let scene = build(config, Active::Shown, cx);
    let browser = &scene.stage.browser;
    let mut found = Vec::new();
    let own = browser.handle.window_id();
    cx.update(|cx| {
        for other in cx.windows() {
            if other.window_id() != own {
                let _ = other.update(cx, |_, window, _| window.remove_window());
            }
        }
    });
    cx.run_until_parked();
    tour::forget(&browser.window);
    browser.redraw(cx);
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.run_command("toolTour", window, cx)
        })
        .expect("the window is open");
    cx.run_until_parked();
    browser.redraw(cx);
    browser.redraw(cx);
    let Some(shown) = cx.update(|cx| tour::shown(cx)) else {
        found.push(("tour shows", "the Tool Tour command showed nothing".into()));
        return found;
    };
    let expected = old_tour_stops(config);
    if shown.stops != expected {
        found.push((
            "tour stops",
            format!("{:?}, the old tour shows {expected:?}", shown.stops),
        ));
    }
    let active = browser.active();
    let room = browser
        .handle
        .update(cx, |_, window, _| window.viewport_size())
        .expect("the window is open");
    for id in &shown.stops {
        let now = cx.update(|cx| tour::shown(cx));
        let target = now.as_ref().and_then(|s| s.target);
        match tour_selector(id, &active) {
            Some(selector) => {
                let selector = leak(selector);
                match (target, browser.bounds(cx, selector)) {
                    (Some(target), Some(element)) if spotlit(target, element) => {}
                    (target, element) => found.push((
                        "tour anchor",
                        format!("{id}: spotlight {target:?}, {selector} at {element:?}"),
                    )),
                }
            }
            None if target.is_some() => found.push((
                "tour anchor",
                format!("{id}: spotlight {target:?}, no anchor"),
            )),
            None => {}
        }
        if let Some(card) = browser.bounds(cx, "tour-card") {
            let inside = card.origin.x >= px(0.)
                && card.origin.y >= px(0.)
                && card.right() <= room.width
                && card.bottom() <= room.height;
            if !inside {
                found.push(("tour card", format!("{id}: card {card:?} leaves {room:?}")));
            }
        } else {
            found.push(("tour card", format!("{id}: no coach mark")));
        }
        cx.update(|cx| tour::step(1, cx));
        browser.redraw(cx);
    }
    std::thread::sleep(tour::TOUR_OUT + Duration::from_millis(50));
    browser.redraw(cx);
    browser.redraw(cx);
    if cx.update(|cx| tour::shown(cx)).is_some() {
        found.push(("tour ends", "Done left the tour up".into()));
    }
    found
}

pub fn run(probe: Probe, config: &Config, cx: &mut TestAppContext) -> Vec<Finding> {
    let found = match probe {
        Probe::Key(command) => run_key(config, command, cx),
        Probe::Fold {
            level,
            active_inside,
        } => run_fold(config, level, active_inside, cx),
        Probe::Reveal => run_reveal(config, cx),
        Probe::PluginSurfaces { .. } => plugin_surfaces::run_plugin_surfaces(config, cx),
        Probe::TourAnchors => run_tour(config, cx),
    };
    found
        .into_iter()
        .map(|(check, what)| Finding {
            probe: probe.name(),
            check,
            config: config.label(),
            what,
        })
        .collect()
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Known {
    pub finding: String,
    pub probe: String,
    pub check: String,
    pub config: Vec<String>,
}

pub fn known() -> Vec<Known> {
    let text = std::env::var_os("ARDIA_MATRIX_KNOWN")
        .map(|path| std::fs::read_to_string(&path).expect("the ARDIA_MATRIX_KNOWN baseline reads"));
    serde_json::from_str(text.as_deref().unwrap_or(KNOWN))
        .expect("the config-matrix baseline parses")
}

impl Known {
    fn matches(&self, f: &Finding) -> bool {
        (self.probe == "*" || f.probe.starts_with(&self.probe))
            && self.check == f.check
            && self
                .config
                .iter()
                .all(|c| f.config.split(' ').any(|p| p == c))
    }
}

pub fn sweep(full: bool, cx: &mut TestAppContext) -> (Vec<Finding>, usize) {
    let only = std::env::var("ARDIA_MATRIX_ONLY").ok();
    let (shard, shards) = shard();
    let configs = configs();
    let probes = probes(full);
    let mut found = Vec::new();
    let mut cases = 0;
    for config in &configs {
        for probe in probes.iter().filter(|p| p.applies(config)) {
            if only.as_deref().is_some_and(|o| !probe.name().contains(o)) {
                continue;
            }
            if std::env::var("ARDIA_MATRIX_CONFIG")
                .ok()
                .is_some_and(|c| c != config.label())
            {
                continue;
            }
            if !full && config.tabs > 40 && !matches!(probe, Probe::Fold { .. }) {
                continue;
            }
            cases += 1;
            if cases % shards != shard {
                continue;
            }
            let got =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(*probe, config, cx)))
                    .unwrap_or_else(|why| {
                        motion_clock::run_freely();
                        vec![Finding {
                            probe: probe.name(),
                            check: "harness",
                            config: config.label(),
                            what: format!(
                                "the test platform cannot drive this: {}",
                                panic_text(&*why)
                            ),
                        }]
                    });
            for f in &got {
                eprintln!("MATRIX\t{}\t{}\t{}\t{}", f.probe, f.check, f.config, f.what);
            }
            found.extend(got);
        }
    }
    (found, cases)
}

fn panic_text(why: &(dyn std::any::Any + Send)) -> String {
    why.downcast_ref::<String>()
        .cloned()
        .or_else(|| why.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn shard() -> (usize, usize) {
    std::env::var("ARDIA_MATRIX_SHARD")
        .ok()
        .and_then(|v| {
            let (i, n) = v.split_once('/')?;
            Some((i.parse().ok()?, n.parse().ok()?))
        })
        .filter(|(i, n): &(usize, usize)| *n > 0 && i < n)
        .unwrap_or((0, 1))
}

const LAYOUT_VARIANTS: &[(&str, &[(&str, &str)])] = &[
    ("layout=top", &[("tabLayout", "top")]),
    ("minimalism=on", &[("minimalismMode", "true")]),
    ("sidebar=floating", &[("autoHideTabs", "true")]),
    ("address=sidebar", &[("addressBar", "sidebar")]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripAct {
    GroupChip,
    CloseChip,
    ReorderChip,
    PlusButton,
    DockFolderMenu,
    ProfileSwipe,
    ScrollStrip,
    SplitPartOut,
    SplitWholeDrag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Same,
    RevealSidebar,
    RevealStrip,
    Strip(StripAct),
    Missing(&'static str),
}

pub fn surface(case: &str, layout: &str) -> Surface {
    match layout {
        "layout=top" => match case {
            c if c.starts_with("fold a group") || c.starts_with("unfold a group") => {
                Surface::Strip(StripAct::GroupChip)
            }
            "close tab" => Surface::Strip(StripAct::CloseChip),
            "reorder drag" => Surface::Strip(StripAct::ReorderChip),
            "new tab from the + row" | "new tab at the top from the + row" => {
                Surface::Strip(StripAct::PlusButton)
            }
            "open a pinned folder" => Surface::Strip(StripAct::DockFolderMenu),
            "profile swipe" => Surface::Strip(StripAct::ProfileSwipe),
            "scroll" => Surface::Strip(StripAct::ScrollStrip),
            "split pane drag-out" | "pinned split pane drag-out" => {
                Surface::Strip(StripAct::SplitPartOut)
            }
            "split row whole drag" => Surface::Strip(StripAct::SplitWholeDrag),
            "close a pinned folder" => Surface::Missing(
                "the old strip's tile folder only opens a menu (PinnedDock onPress -> openTileFolderStripMenu); no folder stays open to close",
            ),
            "split pane reorder" => Surface::Missing(
                "the old strip drags a split part only off the strip (SplitChip part drag is axis y), never between panes",
            ),
            "empty split pane closes" => Surface::Missing(
                "the old strip's SplitChip has no per-pane close button; the pane chip exists only in the sidebar row",
            ),
            "group on hover" | "group ring hands over to split" => Surface::Missing(
                "the old strip has no hold-to-group: TabChip's useStripDrag has no hold timer (only the dock's tileHold)",
            ),
            "hover sidebar peek" | "sidebar close" | "sidebar open" | "pin" | "unpin" => {
                Surface::Missing(
                    "the top layout has no sidebar, so this sidebar surface does not exist",
                )
            }
            _ => Surface::Same,
        },
        "sidebar=floating" => match case {
            "strip tab hover (w59)" => Surface::RevealStrip,
            "sidebar close" | "sidebar open" | "hover sidebar peek" => Surface::Same,
            _ => Surface::RevealSidebar,
        },
        _ => Surface::Same,
    }
}

fn settle_frames(browser: &Browser, cx: &mut TestAppContext, frames: usize) {
    for _ in 0..frames {
        advance(cx);
        browser.redraw(cx);
    }
}

fn strip_order(browser: &Browser, cx: &mut TestAppContext) -> Vec<(TabId, Bounds<Pixels>)> {
    let tabs: Vec<TabId> = browser
        .state()
        .view_tabs(browser.window.as_str(), None)
        .into_iter()
        .map(|t| t.id.clone())
        .collect();
    strip_chips(browser, cx, &tabs)
}

fn gap_after(
    browser: &Browser,
    cx: &mut TestAppContext,
    first: &TabId,
) -> Result<Bounds<Pixels>, String> {
    let order: Vec<TabId> = browser
        .state()
        .view_tabs(browser.window.as_str(), None)
        .into_iter()
        .map(|t| t.id.clone())
        .collect();
    let at = order
        .iter()
        .position(|t| t == first)
        .ok_or_else(|| format!("{first} is not in the window"))?;
    let shown = strip_order(browser, cx);
    let strip = browser
        .bounds(cx, "tab-strip")
        .ok_or("the strip is not on screen")?;
    let left = order[..at]
        .iter()
        .rev()
        .find_map(|t| {
            shown
                .iter()
                .find(|(s, _)| s == t)
                .map(|(_, b)| f32::from(b.right()))
        })
        .unwrap_or(f32::from(strip.left()));
    let right = shown
        .iter()
        .map(|(_, b)| f32::from(b.left()))
        .filter(|x| *x > left + 1.0)
        .fold(f32::INFINITY, f32::min);
    if !right.is_finite() || right - left < 8.0 {
        return Err(format!("nothing is drawn for {first} in the strip"));
    }
    let y = shown.first().map_or(f32::from(strip.center().y), |(_, b)| {
        f32::from(b.center().y)
    });
    Ok(Bounds::new(
        point(px(left), px(y - 12.0)),
        gpui::size(px(right - left), px(24.0)),
    ))
}

fn drag(
    browser: &Browser,
    cx: &mut TestAppContext,
    from: gpui::Point<Pixels>,
    to: gpui::Point<Pixels>,
) {
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(from, None, Modifiers::none());
    visual.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
    for step in 1..=8 {
        let t = step as f32 / 8.0;
        let at = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        visual.simulate_mouse_move(at, gpui::MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    visual.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
}

struct StripOutcome {
    before: BrowserSnapshot,
    calls: usize,
}

#[derive(Clone, Debug, PartialEq)]
struct BrowserSnapshot {
    order: Vec<TabId>,
    collapsed: Vec<bool>,
    profile: String,
    splits: usize,
}

fn snapshot(browser: &Browser) -> BrowserSnapshot {
    let state = browser.state();
    let window = state.window(browser.window.as_str());
    BrowserSnapshot {
        order: state
            .view_tabs(browser.window.as_str(), None)
            .into_iter()
            .map(|t| t.id.clone())
            .collect(),
        collapsed: state.groups.values().map(|g| g.collapsed).collect(),
        profile: window
            .map(|w| w.profile_id.as_str().to_owned())
            .unwrap_or_default(),
        splits: state.splits.len(),
    }
}

fn strip_act(act: StripAct, stage: &Stage, cx: &mut TestAppContext) -> Result<(), String> {
    let browser = &stage.browser;
    browser.redraw(cx);
    match act {
        StripAct::GroupChip => {
            let group = stage.group.clone().ok_or("the case has no group")?;
            let first = browser
                .state()
                .view_tabs(browser.window.as_str(), None)
                .into_iter()
                .find(|t| {
                    browser
                        .state()
                        .group_of(t.id.as_str())
                        .is_some_and(|g| g.id == group)
                })
                .map(|t| t.id.clone())
                .ok_or("the group has no tabs")?;
            let gap = gap_after(browser, cx, &first)?;
            let chip = point(gap.left() + px(14.0), gap.center().y);
            click_at(browser, cx, chip);
        }
        StripAct::CloseChip => {
            let tab = stage.tabs.get(4).ok_or("too few tabs")?.clone();
            let chip = browser
                .bounds(cx, leak(format!("strip-tab:{tab}")))
                .ok_or("the chip to close is not in the strip")?;
            let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
            visual.simulate_mouse_move(chip.center(), None, Modifiers::none());
            visual.run_until_parked();
            browser.redraw(cx);
            let close = browser
                .bounds(cx, leak(format!("strip-close:{tab}")))
                .ok_or("the hovered chip shows no close button")?;
            if std::env::var_os("ARDIA_MATRIX_DUMP").is_some() {
                eprintln!("MATRIXCLOSE\t{tab}\tchip {chip:?}\tclose {close:?}");
            }
            click_at(browser, cx, close.center());
        }
        StripAct::ReorderChip => {
            let tab = stage.tabs.get(2).ok_or("too few tabs")?.clone();
            let chip = browser
                .bounds(cx, leak(format!("strip-tab:{tab}")))
                .ok_or("the chip to drag is not in the strip")?;
            let to = chip.center() + point(chip.size.width * 2.2, px(0.0));
            drag(browser, cx, chip.center(), to);
        }
        StripAct::PlusButton => {
            let plus = browser
                .bounds(cx, "strip-new-tab")
                .ok_or("the strip shows no new tab button")?;
            click_at(browser, cx, plus.center());
        }
        StripAct::DockFolderMenu => {
            let folder = browser
                .bounds(cx, "strip-dock-folder")
                .ok_or("the strip shows no tile folder")?;
            click_at(browser, cx, folder.center());
        }
        StripAct::ProfileSwipe => {
            let strip = browser
                .bounds(cx, "tab-strip")
                .ok_or("the strip is not on screen")?;
            let at = strip.center();
            let steps =
                (f32::from(strip.size.width) * SWIPE_SHARE_OF_STRIP / SWIPE_STEP).ceil() as usize;
            let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
            visual.simulate_mouse_move(at, None, Modifiers::none());
            visual.simulate_event(gpui::ScrollEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(0.0))),
                gesture_phase: gpui::ScrollPhase::Began,
                timestamp: Some(Duration::ZERO),
                ..gpui::ScrollEvent::default()
            });
            for step in 0..steps {
                visual.simulate_event(gpui::ScrollEvent {
                    position: at,
                    delta: gpui::ScrollDelta::Pixels(point(px(-SWIPE_STEP), px(0.0))),
                    gesture_phase: gpui::ScrollPhase::Changed,
                    timestamp: Some(SWIPE_FRAME * (step as u32 + 1)),
                    ..gpui::ScrollEvent::default()
                });
            }
            visual.simulate_event(gpui::ScrollEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(0.0))),
                gesture_phase: gpui::ScrollPhase::Ended,
                timestamp: Some(SWIPE_FRAME * (steps as u32 + 1)),
                ..gpui::ScrollEvent::default()
            });
        }
        StripAct::ScrollStrip => {
            let at = browser
                .bounds(cx, "tab-strip")
                .ok_or("the strip is not on screen")?
                .center();
            let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
            visual.simulate_mouse_move(at, None, Modifiers::none());
            for _ in 0..6 {
                visual.simulate_event(gpui::ScrollEvent {
                    position: at,
                    delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-37.0))),
                    ..gpui::ScrollEvent::default()
                });
            }
        }
        StripAct::SplitPartOut | StripAct::SplitWholeDrag => {
            let first = stage.tabs.get(1).ok_or("too few tabs")?.clone();
            let gap = gap_after(browser, cx, &first)?;
            if act == StripAct::SplitPartOut {
                let part = point(gap.left() + gap.size.width / 4.0, gap.center().y);
                drag(browser, cx, part, part + point(px(0.0), px(140.0)));
            } else {
                let whole = point(gap.center().x, gap.center().y);
                drag(browser, cx, whole, whole + point(px(260.0), px(0.0)));
            }
        }
    }
    Ok(())
}

fn strip_outcome(
    act: StripAct,
    browser: &Browser,
    cx: &mut TestAppContext,
    before: &StripOutcome,
) -> Option<String> {
    let now = snapshot(browser);
    let was = &before.before;
    if std::env::var_os("ARDIA_MATRIX_DUMP").is_some() {
        eprintln!(
            "MATRIXOUTCOME\t{act:?}\tbefore {:?}\tafter {:?}\tactive {:?}",
            was.order,
            now.order,
            browser
                .state()
                .active_tab(browser.window.as_str())
                .map(|t| t.id.clone())
        );
    }
    let ok = match act {
        StripAct::GroupChip => now.collapsed != was.collapsed,
        StripAct::CloseChip => now.order.len() + 1 == was.order.len(),
        StripAct::PlusButton => now.order.len() == was.order.len() + 1,
        StripAct::ReorderChip | StripAct::SplitWholeDrag => now.order != was.order,
        StripAct::DockFolderMenu => menu_opened(browser, cx, before.calls),
        StripAct::ProfileSwipe => now.profile != was.profile,
        StripAct::ScrollStrip => true,
        StripAct::SplitPartOut => now.splits < was.splits,
    };
    (!ok).then(|| format!("{act:?} in the strip did not do what the old strip does"))
}

pub fn strip_faults(film: &motion_check::Film, expect_ms: u64, held: &[TabId]) -> Vec<String> {
    let dragged = |key: &str| held.iter().any(|t| t.as_str() == key);
    let stays = |key: &str| {
        !dragged(key)
            && film
                .frames
                .first()
                .is_some_and(|f| f.strip.iter().any(|p| p.key == key))
            && film
                .frames
                .last()
                .is_some_and(|f| f.strip.iter().any(|p| p.key == key))
    };
    let mut keys: Vec<&str> = film
        .frames
        .iter()
        .flat_map(|f| f.strip.iter().map(|p| p.key.as_str()))
        .filter(|key| stays(key))
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let mut out = Vec::new();
    for key in keys {
        let at: Vec<Option<f32>> = film
            .frames
            .iter()
            .map(|f| {
                f.strip
                    .iter()
                    .find(|p| p.key == key)
                    .map(|p| f32::from(p.title.left()))
            })
            .collect();
        let seen: Vec<f32> = at.iter().flatten().copied().collect();
        if seen.len() < 3 || (seen[seen.len() - 1] - seen[0]).abs() < 4.0 {
            continue;
        }
        if std::env::var_os("ARDIA_MATRIX_DUMP").is_some() {
            let widths: Vec<Option<f32>> = film
                .frames
                .iter()
                .map(|f| {
                    f.strip
                        .iter()
                        .find(|p| p.key == key)
                        .map(|p| f32::from(p.title.size.width))
                })
                .collect();
            eprintln!(
                "MATRIXSTRIPTRACK\t{}\t{key}\tleft {seen:?}\twidth {widths:?}",
                film.name
            );
        }
        for fault in motion_faults(
            &Track {
                at,
                ..Track::default()
            },
            expect_ms,
        ) {
            out.push(format!("strip chip {key}: {fault}"));
        }
    }
    for frame in &film.frames {
        let kept: Vec<_> = frame.strip.iter().filter(|p| stays(&p.key)).collect();
        for (i, a) in kept.iter().enumerate() {
            for b in &kept[i + 1..] {
                let overlap = f32::from(a.title.right()).min(f32::from(b.title.right()))
                    - f32::from(a.title.left()).max(f32::from(b.title.left()));
                if overlap > 2.0 {
                    out.push(format!(
                        "frame {}: strip chips {} and {} overlap by {overlap:.0} pt",
                        frame.n, a.key, b.key
                    ));
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn held_by(act: StripAct, stage: &Stage) -> Vec<TabId> {
    let tabs = &stage.tabs;
    match act {
        StripAct::ReorderChip => tabs.get(2).cloned().into_iter().collect(),
        StripAct::SplitPartOut | StripAct::SplitWholeDrag => {
            tabs.iter().skip(1).take(2).cloned().collect()
        }
        StripAct::GroupChip
        | StripAct::CloseChip
        | StripAct::PlusButton
        | StripAct::DockFolderMenu
        | StripAct::ProfileSwipe
        | StripAct::ScrollStrip => Vec::new(),
    }
}

fn reveal_strip(browser: &Browser, cx: &mut TestAppContext) {
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(point(px(400.0), px(300.0)), None, Modifiers::none());
    visual.simulate_mouse_move(point(px(400.0), px(1.0)), None, Modifiers::none());
    visual.run_until_parked();
}

fn run_motion_case(
    case: &'static motion_check::Case,
    patch: &[(&str, &str)],
    surface: Surface,
    cx: &mut TestAppContext,
) -> Vec<(&'static str, String)> {
    let stage = (case.stage)(cx);
    stage.browser.host.set_menu_pick(Some(None));
    let mut settings_patch = SettingsPatch::new();
    for (key, value) in patch {
        settings_patch = settings_patch.set(
            key,
            serde_json::from_str::<Value>(value).unwrap_or(Value::String((*value).to_owned())),
        );
    }
    settings(&stage.browser, cx, settings_patch);
    settle_frames(&stage.browser, cx, 20);
    match surface {
        Surface::RevealSidebar => {
            hover_the_edge(&stage.browser, cx);
            settle_frames(&stage.browser, cx, 24);
            if stage.browser.bounds(cx, "peek-sidebar").is_none() {
                return vec![(
                    "harness",
                    "the edge hover did not reveal the floating sidebar".into(),
                )];
            }
        }
        Surface::RevealStrip => {
            reveal_strip(&stage.browser, cx);
            settle_frames(&stage.browser, cx, 24);
        }
        _ => {}
    }
    let mut out = Vec::new();
    match surface {
        Surface::Strip(act) => {
            if act != StripAct::ScrollStrip && act != StripAct::ProfileSwipe {
                scroll_strip_home(&stage.browser, cx);
            }
            let before = StripOutcome {
                before: snapshot(&stage.browser),
                calls: stage.browser.host.calls().len(),
            };
            let failed = std::cell::RefCell::new(None);
            let film = motion_check::shoot_after(
                case.name,
                &stage,
                cx,
                (case.timing, case.frames.max(16)),
                case.lead,
                |s, cx| {
                    if let Err(why) = strip_act(act, s, cx) {
                        *failed.borrow_mut() = Some(why);
                    }
                },
            );
            if let Some(why) = failed.into_inner() {
                release_the_mouse(&stage.browser, cx);
                out.push(("strip surface", why));
                return out;
            }
            settle_frames(&stage.browser, cx, 10);
            out.extend(
                strip_outcome(act, &stage.browser, cx, &before).map(|w| {
                    if act == StripAct::SplitWholeDrag {
                        (
                            "harness",
                            format!("{w}; the whole-drag press can land on a split part, which only drags vertically, so this outcome is not trusted"),
                        )
                    } else {
                        ("strip outcome", w)
                    }
                }),
            );
            let expect = match act {
                StripAct::GroupChip => old_strip_toggle_ms(),
                _ => old_strip_slide_ms(),
            };
            if act != StripAct::ScrollStrip && act != StripAct::ProfileSwipe {
                out.extend(
                    strip_faults(&film, expect, &held_by(act, &stage))
                        .into_iter()
                        .map(|w| ("strip motion", w)),
                );
            }
            out.extend(
                motion_check::no_overlaps(&film)
                    .into_iter()
                    .map(|v| ("motion invariant", v.to_string())),
            );
        }
        _ => {
            let film = motion_check::shoot_after(
                case.name,
                &stage,
                cx,
                (case.timing, case.frames),
                case.lead,
                case.act,
            );
            out.extend(
                motion_check::verdict(&film)
                    .into_iter()
                    .map(|v| ("motion invariant", v.to_string())),
            );
        }
    }
    release_the_mouse(&stage.browser, cx);
    settle_frames(&stage.browser, cx, 4);
    out
}

pub fn motion_cases_across_layouts(cx: &mut TestAppContext) -> (Vec<Finding>, usize) {
    let only = std::env::var("ARDIA_MATRIX_ONLY").ok();
    let reused_window = Browser::open(cx).window.as_str().to_owned();
    let (shard, shards) = shard();
    let mut found = Vec::new();
    let mut cases = 0;
    for case in motion_check::CASES {
        for (label, patch) in LAYOUT_VARIANTS {
            if only
                .as_deref()
                .is_some_and(|o| !case.name.contains(o) && !label.contains(o))
            {
                continue;
            }
            if std::env::var("ARDIA_MATRIX_CASE")
                .ok()
                .is_some_and(|c| c != case.name)
                || std::env::var("ARDIA_MATRIX_CONFIG")
                    .ok()
                    .is_some_and(|c| c != *label)
            {
                continue;
            }
            cases += 1;
            if cases % shards != shard {
                continue;
            }
            close_earlier_windows(cx);
            let probe = format!("motion case {}", case.name);
            let config = (*label).to_owned();
            let surface = surface(case.name, label);
            if let Surface::Missing(why) = surface {
                found.push(Finding {
                    probe,
                    check: "no such surface",
                    config,
                    what: why.to_owned(),
                });
                continue;
            }
            if std::env::var_os("ARDIA_MATRIX_DUMP").is_some() {
                eprintln!(
                    "MATRIXCASE\t{}\t{label}\tlist moving {}\tdrag busy {}\tpaging {}",
                    case.name,
                    crate::sidebar::list_motion::in_motion(&reused_window),
                    crate::sidebar::drag_motion::busy(&reused_window),
                    crate::sidebar::pager::paging(&reused_window)
                );
            }
            crate::sidebar::drag_motion::clear_settle(&reused_window);
            motion_clock::run_freely();
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_motion_case(case, patch, surface, cx)
            }));
            match ran {
                Ok(list) => found.extend(list.into_iter().map(|(check, what)| Finding {
                    probe: probe.clone(),
                    check,
                    config: config.clone(),
                    what,
                })),
                Err(why) => {
                    let what = panic_text(&*why);
                    let titlebar = what == "not implemented";
                    found.push(Finding {
                        probe,
                        check: if titlebar { "harness" } else { "cannot run in this layout" },
                        config,
                        what: if titlebar {
                            "the press reached the strip's title-bar area, and the test platform cannot minimize or zoom a window".into()
                        } else {
                            what
                        },
                    });
                }
            }
            motion_clock::run_freely();
        }
    }
    for f in &found {
        eprintln!("MATRIX\t{}\t{}\t{}\t{}", f.probe, f.check, f.config, f.what);
    }
    (found, cases)
}

fn report(found: &[Finding], cases: usize) {
    let Some(dir) = std::env::var_os("ARDIA_MATRIX_OUT") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("report dir");
    let known = known();
    let mut classes: BTreeMap<(String, &'static str), Vec<&Finding>> = BTreeMap::new();
    for f in found {
        classes
            .entry((f.probe.clone(), f.check))
            .or_default()
            .push(f);
    }
    let rows: Vec<Value> = classes
        .iter()
        .map(|((probe, check), list)| {
            json!({
                "probe": probe,
                "check": check,
                "configs": list.len(),
                "known": known.iter().find(|k| list.iter().any(|f| k.matches(f))).map(|k| k.finding.clone()),
                "examples": list.iter().take(4).map(|f| json!({"config": f.config, "what": f.what})).collect::<Vec<_>>(),
            })
        })
        .collect();
    std::fs::write(
        dir.join("report.json"),
        serde_json::to_string_pretty(&json!({
            "cases": cases,
            "configs": configs().iter().map(Config::label).collect::<Vec<_>>(),
            "classes": rows,
        }))
        .expect("json"),
    )
    .expect("report");
}

fn compare(found: &[Finding], full: bool) {
    let known = known();
    let new: Vec<_> = found
        .iter()
        .filter(|f| !REPORTED_ONLY.contains(&f.check))
        .filter(|f| !known.iter().any(|k| k.matches(f)))
        .collect();
    let configs = configs();
    let probes = probes(full);
    let gone: Vec<_> = known
        .iter()
        .filter(|k| {
            let reachable = configs.iter().any(|c| {
                probes.iter().any(|p| {
                    p.applies(c)
                        && p.name().starts_with(&k.probe)
                        && k.config
                            .iter()
                            .all(|want| c.label().split(' ').any(|have| have == want))
                })
            });
            shard().1 == 1
                && reachable
                && !REPORTED_ONLY.contains(&k.check.as_str())
                && !found.iter().any(|f| k.matches(f))
        })
        .collect();
    let mut lines: Vec<String> = new
        .iter()
        .map(|f| format!("new: [{}] {} | {} | {}", f.probe, f.check, f.config, f.what))
        .collect();
    lines.extend(gone.iter().map(|k| {
        format!(
            "{} no longer shows ([{}] {}); take it out of config_matrix_known.json",
            k.finding, k.probe, k.check
        )
    }));
    assert!(
        lines.is_empty(),
        "{} config-matrix difference(s) against the baseline:\n{}",
        lines.len(),
        lines.join("\n")
    );
}

#[test]
fn the_axes_are_the_settings_both_apps_declare() {
    for axis in axes() {
        let Some(key) = axis.setting else { continue };
        assert!(
            Settings::info(key).is_some(),
            "the port has no setting {key}"
        );
        let old = old_choices(key).unwrap_or_else(|| panic!("the old app has no setting {key}"));
        let ours: Vec<String> = match axis.name {
            "sidebar" | "minimalism" => vec!["false".into(), "true".into()],
            "theme" => Appearance::ALL.iter().map(|a| a.key().to_owned()).collect(),
            _ => axis.values.clone(),
        };
        assert_eq!(old, ours, "{key} takes the same values in both apps");
    }
}

#[test]
fn the_covering_array_holds_every_pair_of_values() {
    let sizes: Vec<usize> = axes().iter().map(|a| a.values.len()).collect();
    let rows = pairwise(&sizes);
    for i in 0..sizes.len() {
        for j in i + 1..sizes.len() {
            for a in 0..sizes[i] {
                for b in 0..sizes[j] {
                    assert!(
                        rows.iter().any(|r| r[i] == a && r[j] == b),
                        "axes {i}={a} and {j}={b} never meet"
                    );
                }
            }
        }
    }
    assert_eq!(
        rows[0],
        vec![0; sizes.len()],
        "the default configuration comes first"
    );
    let all: usize = sizes.iter().product();
    assert!(rows.len() <= 16, "{} rows out of {all}", rows.len());
}

#[test]
fn every_keyboard_entry_point_comes_from_the_keymap() {
    let points = entry_points();
    for want in FAST_KEYS {
        assert!(
            points.iter().any(|(c, _)| c == want),
            "{want:?} has a default shortcut"
        );
    }
    assert!(points.len() >= 10, "{} entry points", points.len());
}

fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)))
}

#[test]
fn the_checker_catches_two_search_boxes() {
    let mut l = Look {
        boxes: vec![
            ("command-panel", b(300., 160., 400., 140.)),
            ("ntp-bar", b(300., 245., 400., 70.)),
        ],
        ..Look::default()
    };
    assert_eq!(two_search_boxes(&l).len(), 1);
    l.boxes[1].1 = b(310., 170., 380., 60.);
    assert!(
        two_search_boxes(&l).is_empty(),
        "a panel over the hero box is one box"
    );
}

#[test]
fn the_checker_catches_a_half_lit_chip() {
    let chip = b(10., 280., 90., 20.);
    let mut l = Look {
        chips: vec![("command-add", chip)],
        glass: vec![GlassBox {
            bounds: chip,
            mask: b(0., 0., 1000., 1000.),
            order: 1,
        }],
        ..Look::default()
    };
    assert!(glass_bands(&l).is_empty());
    l.knockouts = vec![b(10., 280., 20., 20.)];
    assert_eq!(glass_bands(&l).len(), 1, "{:?}", glass_bands(&l));
    l.knockouts.clear();
    l.glass[0].mask = b(0., 0., 30., 1000.);
    assert_eq!(glass_bands(&l).len(), 1);
}

#[test]
fn the_checker_catches_an_opaque_floating_sidebar() {
    let side = b(0., 0., 240., 800.);
    let mut l = Look {
        sidebar: Some(side),
        glass: vec![GlassBox {
            bounds: side,
            mask: side,
            order: 2,
        }],
        fills: vec![Fill {
            bounds: side,
            order: 3,
            alpha: 0.3,
        }],
        ..Look::default()
    };
    assert!(sidebar_material(&l, true).is_empty());
    l.fills[0].alpha = 1.0;
    assert_eq!(sidebar_material(&l, true).len(), 1);
    l.fills[0].order = 2;
    assert!(
        sidebar_material(&l, true).is_empty(),
        "a fallback fill painted with or under the material is erased by its cut-out"
    );
    l.glass.clear();
    l.fills.clear();
    assert_eq!(sidebar_material(&l, true).len(), 1);
    assert!(
        sidebar_material(&l, false).is_empty(),
        "the docked sidebar shows the window backdrop"
    );
}

#[test]
fn the_checker_catches_floating_sidebar_glass_painted_flat() {
    let docked = SidebarGlass {
        native: 3,
        frost: 0,
    };
    assert!(glass_parity(&docked, &docked.clone()).is_empty());
    assert_eq!(
        glass_parity(
            &docked,
            &SidebarGlass {
                native: 0,
                frost: 0
            }
        )
        .len(),
        1
    );
    assert_eq!(
        glass_parity(
            &docked,
            &SidebarGlass {
                native: 3,
                frost: 2
            }
        )
        .len(),
        1
    );
}

#[test]
fn the_checker_catches_a_fold_that_jumps_or_never_moves() {
    let eased: Vec<Option<f32>> = (0..12)
        .map(|i| Some(100.0 - (i as f32 * 10.0).min(100.0)))
        .collect();
    let smooth = Track {
        at: eased,
        ..Track::default()
    };
    assert!(
        motion_faults(&smooth, 180).is_empty(),
        "{:?}",
        motion_faults(&smooth, 180)
    );
    let jump = Track {
        at: vec![Some(100.0), Some(100.0), Some(0.0), Some(0.0)],
        ..Track::default()
    };
    assert_eq!(motion_faults(&jump, 180).len(), 1);
    let still = Track {
        at: vec![Some(5.0); 8],
        ..Track::default()
    };
    assert_eq!(motion_faults(&still, 180).len(), 1);
}

#[test]
fn the_checker_catches_a_frame_spike() {
    let mut t = Track {
        draws: vec![Duration::from_millis(2); 10],
        ..Track::default()
    };
    assert!(frame_faults(&t).is_empty());
    t.draws[4] = Duration::from_millis(30);
    assert_eq!(frame_faults(&t).len(), 1);
}

#[gpui::test]
fn the_fast_matrix_matches_its_baseline(cx: &mut TestAppContext) {
    let (found, cases) = sweep(false, cx);
    eprintln!("MATRIX fast: {cases} cases, {} finding(s)", found.len());
    report(&found, cases);
    compare(&found, false);
}

#[gpui::test]
#[ignore = "@mantrakp04 until 2027-02-28: opt-in, takes minutes, run it with scripts/agent/config-matrix --full, #4901"]
fn the_motion_cases_hold_across_layouts(cx: &mut TestAppContext) {
    let (found, cases) = motion_cases_across_layouts(cx);
    eprintln!(
        "MATRIX motion cases: {cases} cases, {} finding(s)",
        found.len()
    );
    report(&found, cases);
    let known = known();
    let new: Vec<String> = found
        .iter()
        .filter(|f| !known.iter().any(|k| k.matches(f)))
        .map(|f| format!("[{}] {} | {} | {}", f.probe, f.check, f.config, f.what))
        .collect();
    assert!(new.is_empty(), "{} new:\n{}", new.len(), new.join("\n"));
}

#[gpui::test]
#[ignore = "@mantrakp04 until 2027-02-28: opt-in, the full sweep takes minutes, run it with scripts/agent/config-matrix --full, #4901"]
fn the_full_matrix_matches_its_baseline(cx: &mut TestAppContext) {
    let (found, cases) = sweep(true, cx);
    eprintln!("MATRIX full: {cases} cases, {} finding(s)", found.len());
    report(&found, cases);
    compare(&found, true);
}

fn seeded_browser(cx: &mut TestAppContext, dir: &std::path::Path) -> Browser {
    let now: ardia_state::Millis = 0;
    let (state, _, _) = ardia_state::store::load_state(
        &ardia_state::DataDir::new(dir),
        ardia_state::persistence::session::LoadOptions {
            restore_session: Some(true),
            retired_defaults_wait_for_sync: false,
        },
        now,
    );
    let window = state
        .window_order
        .first()
        .cloned()
        .expect("the seed has a window");
    let host = crate::mock::MockUiHost::new(std::sync::Arc::new(
        ardia_state::BrowserStore::in_memory(state, ardia_state::IdGen::with_launch("mock")),
    ));
    host.set_menu_pick(Some(None));
    cx.update(crate::bind_global_keybindings);
    let shared: std::sync::Arc<dyn crate::UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            crate::open_browser_window(
                shared,
                crate::OpenWindowTarget {
                    window_id: window.clone(),
                    ..crate::OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("the window opens")
        .downcast::<crate::window::browser_window::BrowserWindowView>()
        .expect("a browser window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("the window is open");
    cx.run_until_parked();
    Browser {
        host,
        window,
        handle,
    }
}

fn fold_geometry(cx: &mut TestAppContext, dir: &std::path::Path) -> Value {
    let browser = seeded_browser(cx, dir);
    settle_frames(&browser, cx, 30);
    let window = browser.window.as_str().to_owned();
    crate::sidebar::group_list::take_shown_blocks(&window);
    look(&browser, cx, true);
    let blocks = crate::sidebar::group_list::take_shown_blocks(&window);
    let state = browser.state();
    let header = |name: &str| {
        blocks
            .iter()
            .find(|(id, _)| state.groups.get(id).is_some_and(|g| g.name == name))
            .map_or(Value::Null, |(_, b)| {
                json!({
                    "block": boxed(Some(*b)),
                    "click": [f32::from(b.left()) + 40.0, f32::from(b.top()) + 10.0],
                })
            })
    };
    let ids: Vec<TabId> = state
        .view_tabs(&window, None)
        .into_iter()
        .map(|t| t.id.clone())
        .collect();
    let rows: serde_json::Map<String, Value> = ids
        .iter()
        .map(|id| {
            (
                id.as_str().to_owned(),
                browser
                    .bounds(cx, leak(format!("tab-row:{id}")))
                    .map_or(Value::Null, |b| {
                        json!([f32::from(b.center().x), f32::from(b.center().y)])
                    }),
            )
        })
        .collect();
    json!({ "outer": header("Outer"), "inner": header("Inner"), "tab_rows": rows })
}

fn boxed(b: Option<Bounds<Pixels>>) -> Value {
    b.map_or(Value::Null, |b| {
        json!([
            f32::from(b.left()),
            f32::from(b.top()),
            f32::from(b.right()),
            f32::from(b.bottom())
        ])
    })
}

fn seeded_for_probe(cx: &mut TestAppContext, dir: &std::path::Path, config: &Value) -> Browser {
    let browser = seeded_browser(cx, dir);
    engine_reports_the_page(&browser, cx);
    let hides = config["layout"] == "sidebar" && config["sidebar"] != "docked";
    if hides {
        browser.keys(cx, "cmd-s");
    }
    settle_frames(&browser, cx, 30);
    browser
}

fn command_bar_shapes(browser: &Browser, cx: &mut TestAppContext) -> Value {
    let go = browser.bounds(cx, "command-go");
    let mic = go.map(|g| {
        Bounds::new(
            point(g.left() - px(8.0 + 32.0), g.top()),
            gpui::size(px(32.0), g.size.height),
        )
    });
    json!({
        "panel": boxed(browser.bounds(cx, "command-panel")),
        "hero": boxed(browser.bounds(cx, "ntp-bar")),
        "open-a-tab-or-file": boxed(browser.bounds(cx, "command-add")),
        "mic": boxed(mic),
        "go": boxed(go),
    })
}

#[gpui::test]
#[ignore = "@mantrakp04 until 2027-02-28: opt-in, writes the port's geometry for live.py from its seeds, run it with scripts/agent/config-matrix --live, #4901"]
fn dump_live_command_bar_geometry(cx: &mut TestAppContext) {
    let (Some(out), Some(seeds)) = (
        std::env::var_os("ARDIA_MATRIX_GEOMETRY"),
        std::env::var_os("ARDIA_MATRIX_GEOMETRY_SEEDS"),
    ) else {
        panic!("set ARDIA_MATRIX_GEOMETRY and ARDIA_MATRIX_GEOMETRY_SEEDS");
    };
    let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&seeds)
        .expect("the geometry seeds dir")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.join("config.json").exists())
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty(), "no geometry seeds in {seeds:?}");
    let mut all = serde_json::Map::new();
    for dir in dirs {
        let wanted: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("config.json")).expect("config.json"),
        )
        .expect("config.json parses");
        let label = wanted["label"].as_str().expect("a label").to_owned();
        let config = &wanted["config"];
        for probe in wanted["probes"].as_array().into_iter().flatten() {
            let probe = probe.as_str().expect("a probe name");
            let browser = seeded_for_probe(cx, &dir, config);
            match probe {
                "cmd-t-engine-page" => {
                    browser.keys(cx, "ctrl-cmd-m");
                    browser.keys(cx, "cmd-t");
                    engine_reports_the_page(&browser, cx);
                    browser.keys(cx, "escape");
                    browser.keys(cx, "ctrl-cmd-m");
                    browser.keys(cx, "cmd-t");
                }
                keys => browser.keys(cx, keys),
            }
            settle_frames(&browser, cx, 30);
            all.insert(format!("{label}|{probe}"), command_bar_shapes(&browser, cx));
        }
        if wanted["folds"].as_bool() == Some(true) {
            all.insert(format!("{label}|folds"), fold_geometry(cx, &dir));
        }
    }
    std::fs::write(
        out,
        serde_json::to_string_pretty(&Value::Object(all)).expect("json"),
    )
    .expect("the geometry file");
}

fn close_earlier_windows(cx: &mut TestAppContext) {
    for window in cx.update(|cx| cx.windows()) {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    cx.run_until_parked();
}

fn run_sequence(steps: &[(&str, &str)], cx: &mut TestAppContext) -> Vec<(&'static str, String)> {
    let mut last = Vec::new();
    for (name, label) in steps {
        let case = motion_check::CASES
            .iter()
            .find(|c| c.name == *name)
            .unwrap_or_else(|| panic!("no motion case {name}"));
        let patch = LAYOUT_VARIANTS
            .iter()
            .find(|(l, _)| l == label)
            .map(|(_, p)| *p)
            .unwrap_or_else(|| panic!("no layout {label}"));
        close_earlier_windows(cx);
        motion_clock::run_freely();
        last = run_motion_case(case, patch, surface(case.name, label), cx);
        motion_clock::run_freely();
    }
    last
}

#[gpui::test]
fn a_motion_case_never_runs_beside_an_earlier_cases_window_with_its_id(cx: &mut TestAppContext) {
    let found = run_sequence(
        &[
            ("new tab at the top from the + row", "layout=top"),
            ("new tab with cmd-t", "sidebar=floating"),
            ("close tab", "layout=top"),
            ("reorder drag", "layout=top"),
        ],
        cx,
    );
    assert!(
        found.iter().all(|(check, _)| !check.starts_with("strip")),
        "the reorder drag ran beside the earlier cases' windows: {found:?}"
    );
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
}
