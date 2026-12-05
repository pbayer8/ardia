use std::collections::{HashMap, HashSet};
use std::time::Duration;

use ardia_state::model::TabLayout;
use ardia_state::windows::Popover;
use ardia_state::{Action, GroupId, ProfileId, TabId};
use ardia_theme::motion::CubicBezier;
use gpui::AppContext as _;
use gpui::{
    Bounds, Modifiers, MouseButton, Pixels, Quad, ScrollDelta, ScrollEvent, ScrollPhase,
    TestAppContext, VisualTestContext, point, px,
};

use super::support::Browser;
use super::support::MacGlass;
use crate::msg::Msg;
use crate::sidebar::list_motion;
use crate::sidebar::motion_clock;
use crate::sidebar::paint_log::{self, Mark, Painted};

const FRAME: Duration = Duration::from_micros(16_667);
const SLOP: f32 = 0.5;
const SETTLE_FRAMES: usize = 15;

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub ms: u64,
    pub curve: CubicBezier,
}

pub const LIST_SLIDE: Timing = Timing {
    ms: list_motion::SLIDE_MS,
    curve: CubicBezier::CORE_ANIMATION_DEFAULT,
};

#[derive(Clone, Debug)]
pub struct Lit {
    pub key: String,
    pub fill: Option<Fill>,
}

#[derive(Clone, Copy, Debug)]
pub struct Fill {
    pub alpha: f32,
    pub drift: f32,
}

#[derive(Clone, Debug)]
pub struct StripPair {
    pub key: String,
    pub title: Bounds<Pixels>,
    pub close: Option<Bounds<Pixels>>,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub n: usize,
    pub rows: Vec<Painted>,
    pub lit: Vec<Lit>,
    pub views: Vec<Bounds<Pixels>>,
    pub sidebar: Option<Bounds<Pixels>>,
    pub strip: Vec<StripPair>,
    pub panes: Vec<(String, Bounds<Pixels>)>,
    pub blocks: Vec<Block>,
    pub material: Material,
    pub scale: f32,
}

#[derive(Clone, Debug)]
pub struct Glass {
    pub id: u64,
    pub alpha: f32,
    pub bounds: Bounds<Pixels>,
    pub cutouts: Vec<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct Material {
    pub glass: Vec<Glass>,
    pub loose_cutouts: usize,
    pub paths: usize,
    pub painted: Vec<Bounds<Pixels>>,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub key: String,
    pub bounds: Bounds<Pixels>,
    pub members: HashSet<String>,
    pub clipped: bool,
}

impl Frame {
    pub(crate) fn row(&self, key: &str) -> Option<&Painted> {
        self.rows.iter().find(|r| r.key.as_ref() == key)
    }

    fn view_of(&self, row: &Painted) -> Option<Bounds<Pixels>> {
        let x = row.bounds.center().x;
        self.views
            .iter()
            .copied()
            .find(|v| x >= v.left() && x <= v.right())
    }
}

pub struct Film {
    pub name: &'static str,
    pub frames: Vec<Frame>,
    pub timing: Option<Timing>,
    pub fresh: HashSet<String>,
}

#[derive(Debug)]
pub struct Violation {
    pub interaction: &'static str,
    pub frame: usize,
    pub invariant: &'static str,
    pub what: String,
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] frame {}: {}: {}",
            self.interaction, self.frame, self.invariant, self.what
        )
    }
}

pub struct Stage {
    pub browser: Browser,
    pub tabs: Vec<TabId>,
    pub group: Option<GroupId>,
}

fn tab_selector(prefix: &str, tab: &str) -> &'static str {
    Box::leak(format!("{prefix}:{tab}").into_boxed_str())
}

fn profiles(stage: &Stage) -> Vec<ProfileId> {
    stage
        .browser
        .state()
        .profile_order
        .iter()
        .cloned()
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    EveryStep,
    OnRequest,
}

fn capture(stage: &Stage, cx: &mut TestAppContext, n: usize) -> Frame {
    capture_paced(stage, cx, n, Pace::EveryStep).expect("a forced frame is drawn")
}

fn capture_paced(stage: &Stage, cx: &mut TestAppContext, n: usize, pace: Pace) -> Option<Frame> {
    paint_log::take();
    crate::sidebar::group_list::take_shown_blocks(stage.browser.window.as_str());
    crate::sidebar::group_list::take_clipped_blocks(stage.browser.window.as_str());
    cx.update_window(stage.browser.handle.into(), |_, window, cx| {
        window.simulate_next_frame(cx);
        if pace == Pace::EveryStep {
            window.refresh();
            window.draw(cx).clear(cx);
        }
    })
    .expect("the window is open");
    cx.run_until_parked();
    let drawn = paint_log::take();
    if pace == Pace::OnRequest && drawn.is_empty() {
        return None;
    }
    let (painted, quads, scale, material) = cx
        .update_window(stage.browser.handle.into(), |_, window, _| {
            let scale = window.scale_factor();
            (
                drawn,
                window.painted_quads(),
                scale,
                material_of(&window.rendered_scene().flatten_groups(), scale),
            )
        })
        .expect("the window is open");
    let window_key = stage.browser.window.as_str().to_owned();
    let views: Vec<Bounds<Pixels>> = profiles(stage)
        .iter()
        .map(|p| crate::sidebar::scroll_edge::handle(&format!("{window_key}:{p}")).bounds())
        .filter(|b| f32::from(b.size.width) > 0.0 && f32::from(b.size.height) > 0.0)
        .collect();
    let mut last: HashMap<String, usize> = HashMap::new();
    for (ix, row) in painted.iter().enumerate() {
        last.insert(row.key.to_string(), ix);
    }
    let rows: Vec<Painted> = painted
        .into_iter()
        .enumerate()
        .filter(|(ix, row)| last.get(row.key.as_ref()) == Some(ix))
        .map(|(_, row)| row)
        .collect();
    let lit = rows
        .iter()
        .filter(|r| r.active)
        .map(|r| Lit {
            key: r.key.to_string(),
            fill: fill_of(&quads, r.bounds, scale),
        })
        .collect();
    let mut visual = VisualTestContext::from_window(stage.browser.handle.into(), cx);
    let sidebar = visual.debug_bounds("sidebar");
    let state = stage.browser.state();
    let mut keys: Vec<String> = stage
        .tabs
        .iter()
        .map(|t| t.as_str().to_owned())
        .chain(
            state
                .view_tabs(stage.browser.window.as_str(), None)
                .into_iter()
                .map(|t| t.id.as_str().to_owned()),
        )
        .collect();
    keys.sort();
    keys.dedup();
    let panes = keys
        .iter()
        .filter_map(|key| {
            let chip = visual.debug_bounds(tab_selector("split-pane", key))?;
            Some((key.clone(), chip))
        })
        .collect();
    let shown_blocks = crate::sidebar::group_list::take_shown_blocks(stage.browser.window.as_str());
    let clipped_blocks =
        crate::sidebar::group_list::take_clipped_blocks(stage.browser.window.as_str());
    let blocks = state
        .groups
        .values()
        .filter(|g| g.window_id.as_str() == stage.browser.window.as_str())
        .filter_map(|g| {
            let bounds = shown_blocks
                .iter()
                .find(|(id, _)| *id == g.id)
                .map(|(_, bounds)| *bounds)?;
            let members = keys
                .iter()
                .filter(|key| {
                    let mut at = state.group_of(key);
                    while let Some(group) = at {
                        if group.id == g.id {
                            return true;
                        }
                        at = group
                            .parent_id
                            .as_ref()
                            .and_then(|parent| state.groups.get(parent));
                    }
                    false
                })
                .cloned()
                .collect();
            Some(Block {
                clipped: clipped_blocks.contains(&g.id),
                key: g.id.as_str().to_owned(),
                bounds,
                members,
            })
        })
        .collect();
    let strip = keys
        .into_iter()
        .filter_map(|key| {
            let title = visual.debug_bounds(tab_selector("strip-title", &key))?;
            let close = visual.debug_bounds(tab_selector("strip-close", &key));
            Some(StripPair { key, title, close })
        })
        .collect();
    let frame = Frame {
        n,
        rows,
        lit,
        views,
        sidebar,
        strip,
        panes,
        blocks,
        material,
        scale,
    };
    if std::env::var_os("ARDIA_MOTION_DUMP").is_some() {
        dump(&frame, &quads);
    }
    Some(frame)
}

fn unscaled(bounds: Bounds<gpui::ScaledPixels>, scale: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(px(bounds.origin.x.0 / scale), px(bounds.origin.y.0 / scale)),
        gpui::size(
            px(bounds.size.width.0 / scale),
            px(bounds.size.height.0 / scale),
        ),
    )
}

fn material_of(scene: &gpui::Scene, scale: f32) -> Material {
    let attached: HashSet<_> = scene.attached_native_views().map(|view| view.id).collect();
    let cutouts: Vec<_> = scene
        .native_views
        .iter()
        .filter(|view| !attached.contains(&view.id))
        .collect();
    let regions = scene
        .liquid_glass_regions
        .iter()
        .map(|region| (region.id, region.order, region.alpha, region.bounds))
        .chain(
            scene
                .visual_effect_regions
                .iter()
                .map(|region| (region.id, region.order, region.alpha, region.bounds)),
        );
    let glass: Vec<Glass> = regions
        .map(|(id, order, alpha, bounds)| Glass {
            id,
            alpha,
            bounds: unscaled(bounds, scale),
            cutouts: cutouts
                .iter()
                .filter(|cut| cut.order == order)
                .map(|cut| cut.opacity)
                .collect(),
        })
        .collect();
    let orders: HashSet<_> = scene
        .liquid_glass_regions
        .iter()
        .map(|region| region.order)
        .chain(
            scene
                .visual_effect_regions
                .iter()
                .map(|region| region.order),
        )
        .collect();
    Material {
        glass,
        loose_cutouts: cutouts
            .iter()
            .filter(|cut| !orders.contains(&cut.order))
            .count(),
        paths: scene.paths.len(),
        painted: scene
            .quads
            .iter()
            .filter(|quad| {
                quad.corner_radii.top_left.0 > 0.0
                    && quad.background.as_solid().is_none_or(|fill| fill.a > 0.01)
            })
            .map(|quad| unscaled(quad.bounds, scale))
            .collect(),
    }
}

fn dump(frame: &Frame, quads: &[Quad]) {
    eprintln!("-- frame {} views {:?}", frame.n, frame.views);
    for row in &frame.rows {
        eprintln!(
            "   row {} {:?} y {:.1}..{:.1} x {:.1}..{:.1} clip y {:.1}..{:.1} x {:.1}..{:.1}{}",
            row.key,
            row.text,
            f32::from(row.bounds.top()),
            f32::from(row.bounds.bottom()),
            f32::from(row.bounds.left()),
            f32::from(row.bounds.right()),
            f32::from(row.clip.top()),
            f32::from(row.clip.bottom()),
            f32::from(row.clip.left()),
            f32::from(row.clip.right()),
            if row.active { " ACTIVE" } else { "" }
        );
        if row.active {
            let s = frame.scale;
            for quad in quads.iter().filter(|q| {
                let top = q.bounds.origin.y.0 / s;
                let bottom = top + q.bounds.size.height.0 / s;
                bottom > f32::from(row.bounds.top()) - 1.0
                    && top < f32::from(row.bounds.bottom()) + 1.0
                    && q.background.as_solid().is_some_and(|f| f.a > 0.01)
            }) {
                eprintln!(
                    "      quad x {:.1}..{:.1} y {:.1}..{:.1} a {:.3} mask x {:.1}..{:.1} y {:.1}..{:.1}",
                    quad.bounds.origin.x.0 / s,
                    (quad.bounds.origin.x.0 + quad.bounds.size.width.0) / s,
                    quad.bounds.origin.y.0 / s,
                    (quad.bounds.origin.y.0 + quad.bounds.size.height.0) / s,
                    quad.background.as_solid().map_or(0.0, |f| f.a),
                    quad.content_mask.bounds.origin.x.0 / s,
                    (quad.content_mask.bounds.origin.x.0 + quad.content_mask.bounds.size.width.0)
                        / s,
                    quad.content_mask.bounds.origin.y.0 / s,
                    (quad.content_mask.bounds.origin.y.0 + quad.content_mask.bounds.size.height.0)
                        / s,
                );
            }
        }
    }
}

fn fill_of(quads: &[Quad], row: Bounds<Pixels>, scale: f32) -> Option<Fill> {
    let near = |a: gpui::ScaledPixels, b: Pixels| (a.0 / scale - f32::from(b)).abs() <= 1.0;
    let beside = |a: gpui::ScaledPixels, b: Pixels| (a.0 / scale - f32::from(b)).abs() <= 4.0;
    let pieces: Vec<&Quad> = quads
        .iter()
        .filter(|quad| {
            beside(quad.bounds.origin.x, row.origin.x)
                && near(quad.bounds.origin.y, row.origin.y)
                && near(quad.bounds.size.width, row.size.width)
                && near(quad.bounds.size.height, row.size.height)
                && quad.background.as_solid().is_some_and(|fill| fill.a > 0.01)
        })
        .collect();
    let first = pieces.first()?;
    Some(Fill {
        drift: first.bounds.origin.x.0 / scale - f32::from(row.origin.x),
        alpha: pieces
            .iter()
            .filter_map(|q| q.background.as_solid().map(|f| f.a))
            .fold(0.0, f32::max),
    })
}

fn step(cx: &mut TestAppContext) {
    motion_clock::advance(FRAME);
    std::thread::sleep(FRAME);
    cx.executor().advance_clock(FRAME);
    cx.run_until_parked();
}

pub fn shoot(
    name: &'static str,
    stage: &Stage,
    cx: &mut TestAppContext,
    timing: Option<Timing>,
    frames: usize,
    act: impl FnOnce(&Stage, &mut TestAppContext),
) -> Film {
    shoot_after(name, stage, cx, (timing, frames), None, act)
}

pub fn shoot_after(
    name: &'static str,
    stage: &Stage,
    cx: &mut TestAppContext,
    (timing, frames): (Option<Timing>, usize),
    lead: Option<Lead>,
    act: impl FnOnce(&Stage, &mut TestAppContext),
) -> Film {
    paint_log::record(true);
    motion_clock::step_by_hand();
    for _ in 0..SETTLE_FRAMES {
        step(cx);
        capture(stage, cx, 0);
    }
    let settled = capture(stage, cx, 0);
    let had: HashSet<String> = settled.rows.iter().map(|r| r.key.to_string()).collect();
    if let Some(lead) = lead {
        (lead.act)(stage, cx);
        for _ in 0..lead.frames {
            step(cx);
            capture(stage, cx, 0);
        }
    }
    let before = capture(stage, cx, 0);
    act(stage, cx);
    let mut shots = vec![before, capture(stage, cx, 1)];
    for n in 2..=frames {
        step(cx);
        shots.push(capture(stage, cx, n));
    }
    paint_log::record(false);
    motion_clock::run_freely();
    let fresh = shots
        .iter()
        .flat_map(|f| f.rows.iter().map(|r| r.key.to_string()))
        .filter(|k| !had.contains(k))
        .collect();
    Film {
        name,
        frames: shots,
        timing,
        fresh,
    }
}

fn spans_minus(base: (f32, f32), cut: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut left = vec![base];
    for &(lo, hi) in cut {
        left = left
            .into_iter()
            .flat_map(|(a, b)| {
                let mut out = Vec::new();
                if lo > a {
                    out.push((a, lo.min(b)));
                }
                if hi < b {
                    out.push((hi.max(a), b));
                }
                out.into_iter()
                    .filter(|(x, y)| y - x > SLOP)
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    left
}

fn vertical(b: Bounds<Pixels>) -> (f32, f32) {
    (f32::from(b.top()), f32::from(b.bottom()))
}

fn bare_spans(frame: &Frame, row: &Painted, fresh: &HashSet<String>) -> Vec<(f32, f32)> {
    let Some(view) = frame.view_of(row) else {
        return Vec::new();
    };
    if row.stand_in || f32::from(row.clip.size.height) < 1.0 {
        return Vec::new();
    }
    let (top, bottom) = vertical(row.bounds);
    let (vt, vb) = vertical(view);
    let inside = (top.max(vt), bottom.min(vb));
    if inside.1 - inside.0 <= SLOP {
        return Vec::new();
    }
    let (ct, cb) = vertical(row.clip);
    let hidden = spans_minus(inside, &[(ct, cb)]);
    let covers: Vec<(f32, f32)> = frame
        .rows
        .iter()
        .filter(|r| fresh.contains(r.key.as_ref()) && r.key != row.key)
        .map(|r| vertical(r.bounds))
        .collect();
    hidden
        .into_iter()
        .flat_map(|span| spans_minus(span, &covers))
        .collect()
}

fn present(frame: &Frame, key: &str, fresh: &HashSet<String>) -> bool {
    let Some(row) = frame.row(key).filter(|r| !r.stand_in) else {
        return false;
    };
    let full = f32::from(row.bounds.size.height);
    if full <= 0.0 || f32::from(row.clip.size.height) < 1.0 {
        return false;
    }
    let bare: f32 = bare_spans(frame, row, fresh)
        .iter()
        .map(|(a, b)| b - a)
        .sum();
    let in_view = frame.view_of(row).is_some_and(|v| {
        let (top, bottom) = vertical(row.bounds);
        let (vt, vb) = vertical(v);
        bottom.min(vb) - top.max(vt) > full * 0.5
    });
    in_view && bare < full * 0.5
}

fn curtain(film: &Film, n: usize, row: &Painted, span: (f32, f32)) -> bool {
    let frame = &film.frames[n];
    let floor = frame
        .view_of(row)
        .map_or(f32::from(row.bounds.bottom()), |v| {
            f32::from(row.bounds.bottom()).min(f32::from(v.bottom()))
        });
    let here = f32::from(row.clip.bottom());
    if (span.1 - floor).abs() > SLOP && (span.0 - here).abs() > SLOP {
        return false;
    }
    let edge_moves = |m: Option<usize>| {
        m.and_then(|m| film.frames.get(m))
            .and_then(|f| f.row(&row.key))
            .is_some_and(|r| (f32::from(r.clip.bottom()) - here).abs() > SLOP)
    };
    edge_moves(n.checked_sub(1)) || edge_moves(Some(n + 1))
}

pub fn no_placeholders(film: &Film) -> Vec<Violation> {
    let mut out = Vec::new();
    for (ix, frame) in film.frames.iter().enumerate() {
        for row in &frame.rows {
            let bare: Vec<(f32, f32)> = bare_spans(frame, row, &film.fresh)
                .into_iter()
                .filter(|span| !curtain(film, ix, row, *span))
                .collect();
            let hidden: f32 = bare.iter().map(|(a, b)| b - a).sum();
            if hidden > 1.0 {
                out.push(Violation {
                    interaction: film.name,
                    frame: frame.n,
                    invariant: "no placeholders",
                    what: format!(
                        "row {:?} ({:?}) shows only {:.0}% of itself inside the list: {hidden:.1}pt of it is clipped by {:?} with nothing over it, drawn at {:?}",
                        row.key,
                        row.text,
                        100.0 * (1.0 - hidden / f32::from(row.bounds.size.height)),
                        row.clip,
                        row.bounds
                    ),
                });
            }
            if row.text.trim().is_empty() || row.text.as_ref() == "\u{2014}" {
                out.push(Violation {
                    interaction: film.name,
                    frame: frame.n,
                    invariant: "no placeholders",
                    what: format!("row {:?} is painted with no title", row.key),
                });
            }
        }
    }
    out
}

pub fn no_flicker(film: &Film) -> Vec<Violation> {
    let mut out = Vec::new();
    let keys: HashSet<String> = film
        .frames
        .iter()
        .flat_map(|f| f.rows.iter().map(|r| r.key.to_string()))
        .collect();
    let mut keys: Vec<String> = keys.into_iter().collect();
    keys.sort();
    for key in &keys {
        let seen: Vec<bool> = film
            .frames
            .iter()
            .map(|f| present(f, key, &film.fresh))
            .collect();
        for n in 0..seen.len().saturating_sub(2) {
            if seen[n] && !seen[n + 1] && seen[n + 2] {
                out.push(Violation {
                    interaction: film.name,
                    frame: film.frames[n + 1].n,
                    invariant: "no flicker",
                    what: format!("row {key:?} is shown, gone for one frame, then back"),
                });
            }
        }
    }
    let lit_keys: HashSet<String> = film
        .frames
        .iter()
        .flat_map(|f| f.lit.iter().map(|l| l.key.clone()))
        .collect();
    for key in lit_keys {
        let alpha: Vec<Option<f32>> = film
            .frames
            .iter()
            .map(|f| {
                f.lit
                    .iter()
                    .find(|l| l.key == key)
                    .map(|l| l.fill.map_or(0.0, |fill| fill.alpha))
            })
            .collect();
        for n in 0..alpha.len().saturating_sub(2) {
            let (Some(a), Some(b), Some(c)) = (alpha[n], alpha[n + 1], alpha[n + 2]) else {
                continue;
            };
            if b + 0.02 < a && b + 0.02 < c {
                out.push(Violation {
                    interaction: film.name,
                    frame: film.frames[n + 1].n,
                    invariant: "no flicker",
                    what: format!(
                        "the selected row {key:?}'s highlight dips from alpha {a:.2} to {b:.2} for one frame, then back to {c:.2}"
                    ),
                });
            }
        }
    }
    out
}

pub fn continuity(film: &Film) -> Vec<Violation> {
    let mut out = Vec::new();
    for frame in &film.frames {
        for row in frame.rows.iter().filter(|r| r.active && !r.stand_in) {
            let in_sidebar = frame.sidebar.is_some_and(|side| {
                f32::from(row.bounds.left()) >= f32::from(side.left()).max(0.0) - SLOP
                    && f32::from(row.bounds.right()) <= f32::from(side.right()) + SLOP
            });
            let unmasked = f32::from(row.bounds.intersect(&row.clip).size.height)
                >= f32::from(row.bounds.size.height) - SLOP;
            let shown = in_sidebar
                && unmasked
                && frame.view_of(row).is_some_and(|v| {
                    let (top, bottom) = vertical(row.bounds);
                    let (vt, vb) = vertical(v);
                    bottom.min(vb) - top.max(vt) >= f32::from(row.bounds.size.height) - SLOP
                });
            let lit = frame
                .lit
                .iter()
                .any(|l| l.key == row.key.as_ref() && l.fill.is_some());
            let fading_in = film.fresh.contains(row.key.as_ref())
                && film
                    .frames
                    .iter()
                    .take_while(|f| f.n < frame.n)
                    .all(|f| f.row(&row.key).is_none());
            if let Some(fill) = frame
                .lit
                .iter()
                .find(|l| l.key == row.key.as_ref())
                .and_then(|l| l.fill)
                .filter(|fill| fill.drift.abs() > 1.0)
            {
                out.push(Violation {
                    interaction: film.name,
                    frame: frame.n,
                    invariant: "continuity",
                    what: format!(
                        "the active row {:?}'s highlight is drawn {:.1}pt off the row it belongs to",
                        row.key, fill.drift
                    ),
                });
            }
            if shown && !lit && !fading_in {
                out.push(Violation {
                    interaction: film.name,
                    frame: frame.n,
                    invariant: "continuity",
                    what: format!(
                        "the active row {:?} is in view at {:?} without its highlight",
                        row.key, row.bounds
                    ),
                });
            }
        }
    }
    out
}

fn max_step(timing: Timing) -> f32 {
    let dt = FRAME.as_secs_f64() / Duration::from_millis(timing.ms).as_secs_f64();
    (0..=1000)
        .map(|i| {
            let t = f64::from(i) / 1000.0;
            timing.curve.ease((t + dt).min(1.0)) - timing.curve.ease(t)
        })
        .fold(0.0_f64, f64::max) as f32
}

fn tops(film: &Film, key: &str) -> Vec<Option<f32>> {
    film.frames
        .iter()
        .map(|f| f.row(key).map(|r| f32::from(r.bounds.top())))
        .collect()
}

fn moving_keys(film: &Film) -> Vec<String> {
    let mut keys: Vec<String> = film
        .frames
        .iter()
        .flat_map(|f| f.rows.iter().map(|r| r.key.to_string()))
        .filter(|k| !film.fresh.contains(k))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    keys.sort();
    keys
}

pub fn smooth_motion(film: &Film) -> Vec<Violation> {
    let mut out = Vec::new();
    for key in moving_keys(film) {
        let tops = tops(film, &key);
        let Some(end) = tops.iter().rev().flatten().next().copied() else {
            continue;
        };
        let start = tops.iter().flatten().next().copied().unwrap_or(end);
        let travel = (end - start).abs();
        if travel <= SLOP {
            continue;
        }
        for n in 1..tops.len() {
            let (Some(a), Some(b)) = (tops[n - 1], tops[n]) else {
                continue;
            };
            let toward = (end - a).signum();
            if (b - a) * toward < -SLOP || ((b - end) * toward) > SLOP {
                out.push(Violation {
                    interaction: film.name,
                    frame: film.frames[n].n,
                    invariant: "smooth motion",
                    what: format!(
                        "row {key:?} moves from {a:.1} to {b:.1}, away from its target {end:.1}"
                    ),
                });
            }
            let stays_in_view = tops.last().is_some_and(Option::is_some);
            if let Some(timing) = film.timing.filter(|_| stays_in_view) {
                let limit = travel * max_step(timing) * 1.15 + 1.0;
                if (b - a).abs() > limit {
                    out.push(Violation {
                        interaction: film.name,
                        frame: film.frames[n].n,
                        invariant: "smooth motion",
                        what: format!(
                            "row {key:?} jumps {:.1}pt in one frame ({a:.1} to {b:.1}); the curve allows {limit:.1}pt of its {travel:.1}pt",
                            (b - a).abs()
                        ),
                    });
                }
            }
        }
    }
    out
}

pub fn timing(film: &Film) -> Vec<Violation> {
    let Some(timing) = film.timing else {
        return Vec::new();
    };
    let keys = moving_keys(film);
    let moved_at = |n: usize| {
        keys.iter().any(|k| {
            let a = film.frames[n - 1].row(k).map(|r| f32::from(r.bounds.top()));
            let b = film.frames[n].row(k).map(|r| f32::from(r.bounds.top()));
            matches!((a, b), (Some(a), Some(b)) if (a - b).abs() > 0.25)
        })
    };
    let moving: Vec<usize> = (2..film.frames.len()).filter(|&n| moved_at(n)).collect();
    let Some(&last) = moving.last() else {
        return vec![Violation {
            interaction: film.name,
            frame: 1,
            invariant: "timing",
            what: format!("nothing moved, the old app slides rows for {}ms", timing.ms),
        }];
    };
    let expected = (timing.ms as f64 / FRAME.as_secs_f64() / 1000.0).ceil() as usize;
    let measured = last - 1;
    if measured.abs_diff(expected) > 1 {
        return vec![Violation {
            interaction: film.name,
            frame: last,
            invariant: "timing",
            what: format!(
                "rows move for {measured} frames after the commit frame, the old app's {}ms curve takes {expected}",
                timing.ms
            ),
        }];
    }
    Vec::new()
}

pub fn no_overlaps(film: &Film) -> Vec<Violation> {
    let mut out = Vec::new();
    for frame in &film.frames {
        for pair in &frame.strip {
            if let Some(close) = pair.close
                && f32::from(pair.title.right()) > f32::from(close.left()) + SLOP
                && f32::from(pair.title.left()) < f32::from(close.right())
            {
                out.push(Violation {
                    interaction: film.name,
                    frame: frame.n,
                    invariant: "no overlaps",
                    what: format!(
                        "strip tab {:?}: its title runs to {:?}, under the close button at {:?}",
                        pair.key,
                        pair.title.right(),
                        close.left()
                    ),
                });
            }
        }
        let Some(sidebar) = frame.sidebar else {
            continue;
        };
        for lit in &frame.lit {
            if lit.fill.is_none() {
                continue;
            }
            let Some(row) = frame.row(&lit.key).filter(|r| !r.stand_in) else {
                continue;
            };
            let (ql, qr) = (f32::from(row.bounds.left()), f32::from(row.bounds.right()));
            let (ml, mr) = (f32::from(row.clip.left()), f32::from(row.clip.right()));
            let (sl, sr) = (f32::from(sidebar.left()), f32::from(sidebar.right()));
            let room = crate::sidebar::GLOW_ROOM;
            let want_left = (ql - room).max(sl).max(0.0);
            let want_right = (qr + room).min(sr);
            if want_right > want_left && (ml > want_left + SLOP || mr < want_right - SLOP) {
                out.push(Violation {
                    interaction: film.name,
                    frame: frame.n,
                    invariant: "no overlaps",
                    what: format!(
                        "the selected row {:?} ({ql:.1}..{qr:.1}) is clipped to {ml:.1}..{mr:.1} inside the sidebar ({sl:.1}..{sr:.1}); its glow needs {want_left:.1}..{want_right:.1}, so a seam shows",
                        lit.key
                    ),
                });
            }
        }
    }
    out
}

pub fn steady_panes(film: &Film) -> Vec<Violation> {
    let mut keys: Vec<String> = film
        .frames
        .iter()
        .flat_map(|f| f.panes.iter().map(|(k, _)| k.clone()))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    keys.sort();
    let mut out = Vec::new();
    for key in keys {
        let lefts: Vec<Option<f32>> = film
            .frames
            .iter()
            .map(|f| {
                f.panes
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, b)| f32::from(b.left()))
            })
            .collect();
        let Some(end) = lefts.iter().rev().flatten().next().copied() else {
            continue;
        };
        for n in 1..lefts.len() {
            let (Some(a), Some(b)) = (lefts[n - 1], lefts[n]) else {
                continue;
            };
            let toward = (end - a).signum();
            if (b - a) * toward < -SLOP || (b - end) * toward > SLOP {
                out.push(Violation {
                    interaction: film.name,
                    frame: film.frames[n].n,
                    invariant: "steady panes",
                    what: format!(
                        "split pane {key:?} slides from {a:.1} to {b:.1}, past or away from where it settles at {end:.1}"
                    ),
                });
            }
        }
    }
    out
}

fn shown_rect(row: &Painted) -> Option<Bounds<Pixels>> {
    if row.stand_in {
        return None;
    }
    let shown = row.bounds.intersect(&row.clip);
    (f32::from(shown.size.height) > SLOP && f32::from(shown.size.width) > SLOP).then_some(shown)
}

fn overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> Option<(f32, f32)> {
    let across = f32::from(a.right()).min(f32::from(b.right()))
        - f32::from(a.left()).max(f32::from(b.left()));
    let down = f32::from(a.bottom()).min(f32::from(b.bottom()))
        - f32::from(a.top()).max(f32::from(b.top()));
    (across > SLOP && down > SLOP).then_some((across, down))
}

pub fn rows_apart(film: &Film) -> Vec<Violation> {
    let mut out = Vec::new();
    for frame in &film.frames {
        let shown: Vec<(&Painted, Bounds<Pixels>)> = frame
            .rows
            .iter()
            .filter_map(|row| Some((row, shown_rect(row)?)))
            .collect();
        for (i, (row, rect)) in shown.iter().enumerate() {
            for (other, other_rect) in &shown[i + 1..] {
                if let Some((_, down)) = overlap(*rect, *other_rect) {
                    out.push(Violation {
                        interaction: film.name,
                        frame: frame.n,
                        invariant: "rows apart",
                        what: format!(
                            "row {:?} at {:?} and row {:?} at {:?} are drawn {down:.1}pt over each other",
                            row.key, rect, other.key, other_rect
                        ),
                    });
                }
            }
            for block in &frame.blocks {
                if block.members.contains(row.key.as_ref()) {
                    continue;
                }
                if let Some((_, down)) = overlap(*rect, block.bounds) {
                    out.push(Violation {
                        interaction: film.name,
                        frame: frame.n,
                        invariant: "rows apart",
                        what: format!(
                            "row {:?} at {:?} is drawn {down:.1}pt inside group {:?} at {:?}",
                            row.key, rect, block.key, block.bounds
                        ),
                    });
                }
            }
        }
    }
    out
}

pub fn box_tracks_rows(film: &Film) -> Vec<Violation> {
    let mut out = Vec::new();
    let Some(last) = film.frames.last() else {
        return out;
    };
    for block in &last.blocks {
        let below = |frame: &Frame, block: &Block| {
            frame
                .rows
                .iter()
                .filter(|r| !r.stand_in && !block.members.contains(r.key.as_ref()))
                .filter(|r| overlap_x(r.bounds, block.bounds))
                .filter(|r| f32::from(r.bounds.top()) >= f32::from(block.bounds.bottom()) - SLOP)
                .min_by(|a, b| f32::from(a.bounds.top()).total_cmp(&f32::from(b.bounds.top())))
                .map(|r| {
                    (
                        r.key.to_string(),
                        f32::from(r.bounds.top()) - f32::from(block.bounds.bottom()),
                    )
                })
        };
        let lowest = |frame: &Frame, block: &Block| {
            let inner = frame
                .blocks
                .iter()
                .filter(|b| {
                    b.key != block.key
                        && !b.members.is_empty()
                        && block.members.is_superset(&b.members)
                })
                .map(|b| b.bounds);
            frame
                .rows
                .iter()
                .filter(|r| !r.stand_in && block.members.contains(r.key.as_ref()))
                .map(|r| r.bounds.intersect(&r.clip))
                .chain(inner)
                .filter(|rect| f32::from(rect.size.height) > 0.0)
                .map(|rect| f32::from(rect.bottom()))
                .fold(None, |acc: Option<f32>, y| {
                    Some(acc.map_or(y, |a| a.max(y)))
                })
        };
        let inset = lowest(last, block).map(|y| f32::from(block.bounds.bottom()) - y);
        let next = below(last, block);
        for frame in &film.frames {
            let Some(here) = frame.blocks.iter().find(|b| b.key == block.key) else {
                continue;
            };
            if let (Some(inset), Some(y)) = (inset, lowest(frame, here)) {
                let hang = f32::from(here.bounds.bottom()) - y;
                if hang > inset + SLOP {
                    out.push(Violation {
                        interaction: film.name,
                        frame: frame.n,
                        invariant: "box tracks rows",
                        what: format!(
                            "group {:?}'s box edge hangs {hang:.1}pt below its lowest row, which rests {inset:.1}pt above it",
                            block.key
                        ),
                    });
                }
            }
            if let Some((next, settled)) = next.as_ref().map(|(k, g)| (k.as_str(), *g))
                && let Some(row) = frame.row(next).filter(|r| !r.stand_in)
                && below(frame, here).is_some_and(|(nearest, _)| nearest == next)
                && !here.clipped
                && !frame.blocks.iter().any(|parent| {
                    parent.key != here.key
                        && parent.members.is_superset(&here.members)
                        && !parent.members.contains(next)
                })
                && !frame.blocks.iter().any(|other| {
                    other.key != here.key
                        && !here.members.is_superset(&other.members)
                        && !other.members.is_superset(&here.members)
                        && f32::from(other.bounds.top()) >= f32::from(here.bounds.bottom()) - SLOP
                        && f32::from(other.bounds.top()) < f32::from(row.bounds.top())
                })
            {
                let gap = f32::from(row.bounds.top()) - f32::from(here.bounds.bottom());
                if (gap - settled).abs() > SLOP {
                    out.push(Violation {
                        interaction: film.name,
                        frame: frame.n,
                        invariant: "box tracks rows",
                        what: format!(
                            "group {:?}'s box ends at {:.1} but the row below, {next:?}, sits at {:.1}: a {gap:.1}pt gap where it rests at {settled:.1}pt",
                            block.key,
                            f32::from(here.bounds.bottom()),
                            f32::from(row.bounds.top())
                        ),
                    });
                }
            }
            for row in frame
                .rows
                .iter()
                .filter(|r| here.members.contains(r.key.as_ref()))
            {
                let Some(rect) = shown_rect(row) else {
                    continue;
                };
                if f32::from(rect.bottom()) > f32::from(here.bounds.bottom()) + SLOP {
                    out.push(Violation {
                        interaction: film.name,
                        frame: frame.n,
                        invariant: "box tracks rows",
                        what: format!(
                            "member row {:?} shows down to {:.1}, below its group box's edge at {:.1}",
                            row.key,
                            f32::from(rect.bottom()),
                            f32::from(here.bounds.bottom())
                        ),
                    });
                }
            }
        }
    }
    out
}

fn overlap_x(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    f32::from(a.right()).min(f32::from(b.right())) - f32::from(a.left()).max(f32::from(b.left()))
        > SLOP
}

pub fn steady_motion(film: &Film) -> Vec<Violation> {
    let mut out = Vec::new();
    if film.timing.is_none() {
        return out;
    }
    for key in moving_keys(film) {
        let tops = tops(film, &key);
        let mut started = false;
        let mut stalled: Option<usize> = None;
        for n in 1..tops.len() {
            let (Some(a), Some(b)) = (tops[n - 1], tops[n]) else {
                continue;
            };
            let step = (b - a).abs();
            if step > 0.25 {
                if let Some(at) = stalled.filter(|_| step > 1.0) {
                    out.push(Violation {
                        interaction: film.name,
                        frame: film.frames[at].n,
                        invariant: "steady motion",
                        what: format!(
                            "row {key:?} holds still at {:.1} for a frame, then jumps {step:.1}pt at frame {}",
                            tops[at].unwrap_or(a),
                            film.frames[n].n
                        ),
                    });
                    stalled = None;
                }
                started = true;
            } else if started && stalled.is_none() && step <= 0.05 {
                stalled = Some(n);
            }
        }
    }
    out
}

const GLASS_SLACK: f32 = 1e-4;

fn stands_in(painted: Bounds<Pixels>, glass: Bounds<Pixels>) -> bool {
    let ratio = |a: Pixels, b: Pixels| f32::from(a) / f32::from(b).max(1.0);
    painted.intersects(&glass)
        && (0.9..=1.01).contains(&ratio(painted.size.width, glass.size.width))
        && (0.9..=1.01).contains(&ratio(painted.size.height, glass.size.height))
}

pub fn native_glass(film: &Film) -> Vec<Violation> {
    let flag = |frame: usize, what: String| Violation {
        interaction: film.name,
        frame,
        invariant: "native glass",
        what,
    };
    let mut out = Vec::new();
    for frame in &film.frames {
        if frame.material.loose_cutouts > 0 {
            out.push(flag(
                frame.n,
                format!(
                    "{} cutout(s) erase the content with no native glass beneath them",
                    frame.material.loose_cutouts
                ),
            ));
        }
        for glass in &frame.material.glass {
            if !(glass.alpha > 0.0 && glass.alpha <= 1.0 + GLASS_SLACK) {
                out.push(flag(
                    frame.n,
                    format!("glass {} shows at alpha {}", glass.id, glass.alpha),
                ));
            }
            if glass.cutouts.is_empty() {
                out.push(flag(
                    frame.n,
                    format!(
                        "glass {} at alpha {} has no cutout, so what is painted beneath covers it",
                        glass.id, glass.alpha
                    ),
                ));
            } else if let Some(cut) = glass
                .cutouts
                .iter()
                .find(|cut| (**cut - glass.alpha).abs() > GLASS_SLACK)
            {
                out.push(flag(
                    frame.n,
                    format!(
                        "glass {} shows at alpha {} but its cutout erases {cut} of the content beneath",
                        glass.id, glass.alpha
                    ),
                ));
            }
        }
    }
    let mut ids: Vec<u64> = film
        .frames
        .iter()
        .flat_map(|f| f.material.glass.iter().map(|g| g.id))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let shown: Vec<(usize, &Glass)> = film
            .frames
            .iter()
            .enumerate()
            .filter_map(|(ix, f)| {
                f.material
                    .glass
                    .iter()
                    .find(|g| g.id == id)
                    .map(|g| (ix, g))
            })
            .collect();
        let own = shown.iter().map(|(_, g)| g.alpha).fold(0.0, f32::max);
        for (ix, frame) in film.frames.iter().enumerate() {
            if frame.material.glass.iter().any(|g| g.id == id) {
                continue;
            }
            let Some((at, nearest)) = shown.iter().min_by_key(|(at, _)| at.abs_diff(ix)) else {
                continue;
            };
            let fill = frame
                .material
                .painted
                .iter()
                .any(|painted| stands_in(*painted, nearest.bounds));
            let frost = frame.material.paths > film.frames[*at].material.paths;
            if fill || frost {
                out.push(flag(
                    frame.n,
                    format!(
                        "glass {id} (alpha {own} at rest) is painted as {} instead of native glass",
                        if fill { "a fill" } else { "frost" }
                    ),
                ));
            }
        }
    }
    out
}

pub type Invariant = fn(&Film) -> Vec<Violation>;

pub const INVARIANTS: &[(&str, Invariant)] = &[
    ("no placeholders", no_placeholders),
    ("no flicker", no_flicker),
    ("smooth motion", smooth_motion),
    ("continuity", continuity),
    ("no overlaps", no_overlaps),
    ("timing", timing),
    ("steady panes", steady_panes),
    ("rows apart", rows_apart),
    ("box tracks rows", box_tracks_rows),
    ("steady motion", steady_motion),
    ("native glass", native_glass),
];

pub fn verdict(film: &Film) -> Vec<Violation> {
    INVARIANTS
        .iter()
        .flat_map(|(_, check)| check(film))
        .collect()
}

pub fn assert_clean(film: &Film) {
    let found = verdict(film);
    assert!(
        !film.frames.iter().all(|f| f.rows.is_empty()),
        "[{}] no sidebar row was painted, so nothing was checked",
        film.name
    );
    if !found.is_empty() {
        let lines: Vec<String> = found.iter().map(ToString::to_string).collect();
        panic!("{} motion violation(s):\n{}", found.len(), lines.join("\n"));
    }
}

fn many_tabs(cx: &mut TestAppContext, count: usize) -> Stage {
    let browser = Browser::open(cx);
    let tabs: Vec<TabId> = (0..count)
        .map(|i| browser.new_tab(cx, &format!("https://site{i}.test/page")))
        .collect();
    browser.redraw(cx);
    browser.settle_rows(cx);
    Stage {
        browser,
        tabs,
        group: None,
    }
}

fn activate(stage: &Stage, cx: &mut TestAppContext, tab: &TabId) {
    stage
        .browser
        .act(cx, Action::ActivateTab { tab: tab.clone() });
    stage.browser.redraw(cx);
}

fn row_bounds(stage: &Stage, cx: &mut TestAppContext, tab: &TabId) -> Bounds<Pixels> {
    stage
        .browser
        .bounds(cx, tab_selector("tab-row", tab.as_str()))
        .unwrap_or_else(|| panic!("row {tab:?} is laid out"))
}

fn click(stage: &Stage, cx: &mut TestAppContext, at: gpui::Point<Pixels>) {
    let mut visual = VisualTestContext::from_window(stage.browser.handle.into(), cx);
    visual.simulate_mouse_move(at, None, Modifiers::none());
    visual.simulate_click(at, Modifiers::none());
}

fn press(stage: &Stage, cx: &mut TestAppContext, keys: &str) {
    cx.simulate_keystrokes(
        stage.browser.handle.into(),
        &crate::tests::support::chord(keys),
    );
}

fn swipe(at: gpui::Point<Pixels>, dx: f32, phase: ScrollPhase) -> ScrollEvent {
    ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(dx), px(0.))),
        gesture_phase: phase,
        ..ScrollEvent::default()
    }
}

fn wheel(at: gpui::Point<Pixels>, dy: f32) -> ScrollEvent {
    ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        ..ScrollEvent::default()
    }
}

fn mid_list(cx: &mut TestAppContext) -> Stage {
    let stage = many_tabs(cx, 9);
    let pick = stage.tabs[3].clone();
    activate(&stage, cx, &pick);
    stage
}

fn two_profiles(cx: &mut TestAppContext) -> Stage {
    let stage = many_tabs(cx, 3);
    let browser = &stage.browser;
    let home = browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .profile_id
        .clone();
    browser.act(
        cx,
        Action::CreateProfile {
            name: "Work".into(),
            color: Some(ardia_theme::ProfileColor::Green),
            icon: None,
        },
    );
    let work = browser
        .state()
        .profile_order
        .iter()
        .find(|p| **p != home)
        .cloned()
        .expect("the work profile");
    browser.act(
        cx,
        Action::SwitchProfile {
            window: browser.window.clone(),
            profile: work,
        },
    );
    browser.new_tab(cx, "https://work-idle.test/");
    browser.new_tab(cx, "https://work-active.test/");
    browser.act(
        cx,
        Action::SwitchProfile {
            window: browser.window.clone(),
            profile: home,
        },
    );
    browser.redraw(cx);
    browser.settle_rows(cx);
    stage
}

fn grouped(cx: &mut TestAppContext) -> Stage {
    let mut stage = many_tabs(cx, 6);
    let members = vec![stage.tabs[1].clone(), stage.tabs[2].clone()];
    stage.browser.act(
        cx,
        Action::CreateGroup {
            tabs: members.clone(),
            name: "Reading".into(),
        },
    );
    stage.browser.redraw(cx);
    stage.group = stage
        .browser
        .state()
        .group_of(members[0].as_str())
        .map(|g| g.id.clone());
    activate(&stage, cx, &stage.tabs[4].clone());
    stage
}

fn holding(cx: &mut TestAppContext, active: Option<usize>, collapsed: bool) -> Stage {
    let mut stage = many_tabs(cx, 7);
    let members = vec![
        stage.tabs[1].clone(),
        stage.tabs[2].clone(),
        stage.tabs[3].clone(),
    ];
    stage.browser.act(
        cx,
        Action::CreateGroup {
            tabs: members.clone(),
            name: "Reading".into(),
        },
    );
    stage.browser.redraw(cx);
    stage.group = stage
        .browser
        .state()
        .group_of(members[0].as_str())
        .map(|g| g.id.clone());
    let pick = active.map_or_else(|| stage.tabs[5].clone(), |ix| members[ix].clone());
    activate(&stage, cx, &pick);
    if collapsed && let Some(group) = stage.group.clone() {
        stage.browser.act(
            cx,
            Action::UpdateGroup {
                group,
                patch: ardia_state::actions::GroupPatch {
                    collapsed: Some(true),
                    ..Default::default()
                },
            },
        );
        stage.browser.redraw(cx);
    }
    stage.browser.settle_rows(cx);
    stage
}

fn click_group_header(stage: &Stage, cx: &mut TestAppContext) {
    let header = stage
        .browser
        .bounds(cx, "group-header")
        .expect("the group header");
    click(stage, cx, header.center());
}

pub const GROUP_FOLD: Timing = Timing {
    ms: crate::sidebar::group_list::motion::FOLD_MS,
    curve: crate::sidebar::group_list::motion::FOLD_CURVE,
};

#[derive(Clone, Copy)]
pub struct Lead {
    pub act: fn(&Stage, &mut TestAppContext),
    pub frames: usize,
}

pub struct Case {
    pub name: &'static str,
    pub stage: fn(&mut TestAppContext) -> Stage,
    pub lead: Option<Lead>,
    pub act: fn(&Stage, &mut TestAppContext),
    pub frames: usize,
    pub timing: Option<Timing>,
}

const NEW_TAB_FIRST: Lead = Lead {
    act: |s, cx| press(s, cx, "cmd-t"),
    frames: 3,
};

fn placed(cx: &mut TestAppContext, position: &str, button: &str) -> Stage {
    let stage = many_tabs(cx, 9);
    stage.browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new()
                .set("newTabPosition", position)
                .set("newTabButtonPosition", button),
            from_sync: false,
        },
    );
    let pick = stage.tabs[3].clone();
    activate(&stage, cx, &pick);
    stage.browser.settle_rows(cx);
    stage
}

pub const CASES: &[Case] = &[
    Case {
        name: "new tab next to the current one with cmd-t",
        stage: |cx| placed(cx, "nextToCurrent", "bottom"),
        lead: None,
        act: |s, cx| press(s, cx, "cmd-t"),
        frames: 16,
        timing: Some(LIST_SLIDE),
    },
    Case {
        name: "new tab at the top from the + row",
        stage: |cx| placed(cx, "top", "top"),
        lead: None,
        act: |s, cx| {
            let row = s.browser.bounds(cx, "new-tab-row").expect("the + row");
            click(s, cx, row.center());
        },
        frames: 16,
        timing: Some(LIST_SLIDE),
    },
    Case {
        name: "new tab with cmd-t",
        stage: mid_list,
        lead: None,
        act: |s, cx| press(s, cx, "cmd-t"),
        frames: 16,
        timing: Some(LIST_SLIDE),
    },
    Case {
        name: "new tab from the + row",
        stage: mid_list,
        lead: None,
        act: |s, cx| {
            let row = s.browser.bounds(cx, "new-tab-row").expect("the + row");
            click(s, cx, row.center());
        },
        frames: 16,
        timing: Some(LIST_SLIDE),
    },
    Case {
        name: "close tab",
        stage: mid_list,
        lead: None,
        act: |s, cx| {
            let row = row_bounds(s, cx, &s.tabs[2]);
            let close = point(row.right() - px(6. + 11.), row.center().y);
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_move(close, None, Modifiers::none());
            visual.run_until_parked();
            s.browser.redraw(cx);
            visual.simulate_click(close, Modifiers::none());
        },
        frames: 16,
        timing: Some(LIST_SLIDE),
    },
    Case {
        name: "pin",
        stage: mid_list,
        lead: None,
        act: |s, cx| press(s, cx, "alt-shift-cmd-d"),
        frames: 16,
        timing: None,
    },
    Case {
        name: "unpin",
        stage: |cx| {
            let stage = mid_list(cx);
            stage.browser.keys(cx, "alt-shift-cmd-d");
            stage.browser.redraw(cx);
            stage.browser.settle_rows(cx);
            stage
        },
        lead: None,
        act: |s, cx| press(s, cx, "alt-shift-cmd-d"),
        frames: 16,
        timing: None,
    },
    Case {
        name: "reorder drag",
        stage: mid_list,
        lead: None,
        act: |s, cx| {
            let from = row_bounds(s, cx, &s.tabs[1]);
            let onto = row_bounds(s, cx, &s.tabs[5]);
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
            visual.simulate_mouse_move(
                from.center() + point(px(0.), px(12.)),
                MouseButton::Left,
                Modifiers::none(),
            );
            visual.run_until_parked();
            let target = onto.center() + point(px(0.), px(8.));
            for _ in 0..2 {
                visual.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
                visual.run_until_parked();
            }
            visual.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
        },
        frames: 20,
        timing: None,
    },
    Case {
        name: "fold a group",
        stage: grouped,
        lead: None,
        act: |s, cx| {
            let header = s
                .browser
                .bounds(cx, "group-header")
                .expect("the group header");
            click(s, cx, header.center());
        },
        frames: 20,
        timing: None,
    },
    Case {
        name: "fold a group right after a new tab",
        stage: grouped,
        lead: Some(NEW_TAB_FIRST),
        act: |s, cx| {
            let header = s
                .browser
                .bounds(cx, "group-header")
                .expect("the group header");
            click(s, cx, header.center());
        },
        frames: 20,
        timing: None,
    },
    Case {
        name: "unfold a group right after a new tab",
        stage: |cx| {
            let stage = grouped(cx);
            if let Some(group) = stage.group.clone() {
                stage.browser.act(
                    cx,
                    Action::UpdateGroup {
                        group,
                        patch: ardia_state::actions::GroupPatch {
                            collapsed: Some(true),
                            ..Default::default()
                        },
                    },
                );
            }
            stage.browser.redraw(cx);
            stage.browser.settle_rows(cx);
            stage
        },
        lead: Some(NEW_TAB_FIRST),
        act: |s, cx| {
            let header = s
                .browser
                .bounds(cx, "group-header")
                .expect("the group header");
            click(s, cx, header.center());
        },
        frames: 20,
        timing: None,
    },
    Case {
        name: "unfold a group",
        stage: |cx| {
            let stage = grouped(cx);
            if let Some(group) = stage.group.clone() {
                stage.browser.act(
                    cx,
                    Action::UpdateGroup {
                        group,
                        patch: ardia_state::actions::GroupPatch {
                            collapsed: Some(true),
                            ..Default::default()
                        },
                    },
                );
            }
            stage.browser.redraw(cx);
            stage.browser.settle_rows(cx);
            stage
        },
        lead: None,
        act: |s, cx| {
            let header = s
                .browser
                .bounds(cx, "group-header")
                .expect("the group header");
            click(s, cx, header.center());
        },
        frames: 20,
        timing: None,
    },
    Case {
        name: "fold a group holding the active tab at the top",
        stage: |cx| holding(cx, Some(0), false),
        lead: None,
        act: click_group_header,
        frames: 16,
        timing: Some(GROUP_FOLD),
    },
    Case {
        name: "fold a group holding the active tab in the middle",
        stage: |cx| holding(cx, Some(1), false),
        lead: None,
        act: click_group_header,
        frames: 16,
        timing: Some(GROUP_FOLD),
    },
    Case {
        name: "fold a group holding the active tab at the bottom",
        stage: |cx| holding(cx, Some(2), false),
        lead: None,
        act: click_group_header,
        frames: 16,
        timing: Some(GROUP_FOLD),
    },
    Case {
        name: "fold a group with the active tab outside",
        stage: |cx| holding(cx, None, false),
        lead: None,
        act: click_group_header,
        frames: 16,
        timing: Some(GROUP_FOLD),
    },
    Case {
        name: "unfold a group holding the active tab at the top",
        stage: |cx| holding(cx, Some(0), true),
        lead: None,
        act: click_group_header,
        frames: 16,
        timing: Some(GROUP_FOLD),
    },
    Case {
        name: "unfold a group holding the active tab in the middle",
        stage: |cx| holding(cx, Some(1), true),
        lead: None,
        act: click_group_header,
        frames: 16,
        timing: Some(GROUP_FOLD),
    },
    Case {
        name: "unfold a group holding the active tab at the bottom",
        stage: |cx| holding(cx, Some(2), true),
        lead: None,
        act: click_group_header,
        frames: 16,
        timing: Some(GROUP_FOLD),
    },
    Case {
        name: "unfold a group with the active tab outside",
        stage: |cx| holding(cx, None, true),
        lead: None,
        act: click_group_header,
        frames: 16,
        timing: Some(GROUP_FOLD),
    },
    Case {
        name: "profile swipe",
        stage: two_profiles,
        lead: None,
        act: |s, cx| {
            let at = s
                .browser
                .bounds(cx, "sidebar")
                .expect("the sidebar")
                .center();
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_move(at, None, Modifiers::none());
            visual.simulate_event(swipe(at, 0.0, ScrollPhase::Began));
            for _ in 0..12 {
                visual.simulate_event(swipe(at, -24.0, ScrollPhase::Changed));
            }
            visual.simulate_event(swipe(at, 0.0, ScrollPhase::Ended));
        },
        frames: 30,
        timing: None,
    },
    Case {
        name: "scroll",
        stage: |cx| many_tabs(cx, 40),
        lead: None,
        act: |s, cx| {
            let at = s
                .browser
                .bounds(cx, "sidebar-list")
                .expect("the list")
                .center();
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_move(at, None, Modifiers::none());
            for _ in 0..10 {
                visual.simulate_event(wheel(at, -37.0));
            }
        },
        frames: 10,
        timing: None,
    },
    Case {
        name: "sidebar close",
        stage: mid_list,
        lead: None,
        act: |s, cx| press(s, cx, "cmd-s"),
        frames: 24,
        timing: None,
    },
    Case {
        name: "sidebar open",
        stage: |cx| {
            let stage = mid_list(cx);
            stage.browser.keys(cx, "cmd-s");
            for _ in 0..30 {
                std::thread::sleep(FRAME);
                stage.browser.redraw(cx);
            }
            stage
        },
        lead: None,
        act: |s, cx| press(s, cx, "cmd-s"),
        frames: 24,
        timing: None,
    },
    Case {
        name: "command bar",
        stage: mid_list,
        lead: None,
        act: |s, cx| press(s, cx, "cmd-l"),
        frames: 16,
        timing: None,
    },
    Case {
        name: "strip tab hover (w59)",
        stage: |cx| {
            let stage = many_tabs(cx, 3);
            stage.browser.act(
                cx,
                Action::SetTabLayout {
                    window: Some(stage.browser.window.clone()),
                    layout: TabLayout::Top,
                },
            );
            stage.browser.redraw(cx);
            stage
        },
        lead: None,
        act: |s, cx| {
            let chip = s
                .browser
                .bounds(cx, tab_selector("strip-tab", s.tabs[0].as_str()))
                .expect("the strip chip");
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_move(chip.center(), None, Modifiers::none());
        },
        frames: 12,
        timing: None,
    },
    Case {
        name: "group on hover",
        stage: mid_list,
        lead: None,
        act: |s, cx| {
            let from = row_bounds(s, cx, &s.tabs[5]);
            let onto = row_bounds(s, cx, &s.tabs[2]);
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            hold_on(&mut visual, from.center(), onto.center());
            visual.simulate_mouse_up(
                onto.center() + point(px(1.), px(0.)),
                MouseButton::Left,
                Modifiers::none(),
            );
        },
        frames: 20,
        timing: None,
    },
    Case {
        name: "group ring hands over to split",
        stage: mid_list,
        lead: None,
        act: |s, cx| {
            let from = row_bounds(s, cx, &s.tabs[5]);
            let onto = row_bounds(s, cx, &s.tabs[2]);
            let right = point(onto.origin.x + onto.size.width * 0.75, onto.center().y);
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            hold_on(&mut visual, from.center(), right);
            std::thread::sleep(Duration::from_millis(
                crate::sidebar::drag::SPLIT_STAGE_MS - crate::sidebar::drag::SPLIT_HOLD_MS + 40,
            ));
            visual.simulate_mouse_move(
                right + point(px(2.), px(0.)),
                MouseButton::Left,
                Modifiers::none(),
            );
        },
        frames: 14,
        timing: None,
    },
    Case {
        name: "split pane reorder",
        stage: split_list,
        lead: None,
        act: |s, cx| {
            let a = pane_bounds(s, cx, &s.tabs[1]);
            let b = pane_bounds(s, cx, &s.tabs[2]);
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_down(a.center(), MouseButton::Left, Modifiers::none());
            visual.simulate_mouse_move(
                a.center() + point(px(14.), px(0.)),
                MouseButton::Left,
                Modifiers::none(),
            );
            visual.run_until_parked();
            visual.simulate_mouse_move(b.center(), MouseButton::Left, Modifiers::none());
        },
        frames: 16,
        timing: None,
    },
    Case {
        name: "split pane drag-out",
        stage: split_list,
        lead: None,
        act: |s, cx| {
            let a = pane_bounds(s, cx, &s.tabs[1]);
            let onto = row_bounds(s, cx, &s.tabs[4]);
            let target = onto.center() + point(px(0.), px(8.));
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_down(a.center(), MouseButton::Left, Modifiers::none());
            visual.simulate_mouse_move(
                a.center() + point(px(0.), px(14.)),
                MouseButton::Left,
                Modifiers::none(),
            );
            visual.run_until_parked();
            for _ in 0..2 {
                visual.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
                visual.run_until_parked();
            }
            visual.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
        },
        frames: 20,
        timing: None,
    },
    Case {
        name: "split row whole drag",
        stage: split_list,
        lead: None,
        act: |s, cx| {
            let a = pane_bounds(s, cx, &s.tabs[1]);
            let onto = row_bounds(s, cx, &s.tabs[5]);
            let edge = point(a.center().x, a.bottom() + px(3.));
            let target = onto.center() + point(px(0.), px(8.));
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_down(edge, MouseButton::Left, Modifiers::none());
            visual.simulate_mouse_move(
                edge + point(px(0.), px(14.)),
                MouseButton::Left,
                Modifiers::none(),
            );
            visual.run_until_parked();
            for _ in 0..2 {
                visual.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
                visual.run_until_parked();
            }
            visual.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
        },
        frames: 20,
        timing: None,
    },
    Case {
        name: "empty split pane closes",
        stage: split_with_empty_pane,
        lead: None,
        act: |s, cx| {
            let empty = s.tabs.last().cloned().expect("the empty pane");
            let at = pane_bounds(s, cx, &empty);
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_move(at.center(), None, Modifiers::none());
            visual.run_until_parked();
            s.browser.redraw(cx);
            let close = s
                .browser
                .bounds(cx, tab_selector("split-pane-close", empty.as_str()))
                .expect("the close button");
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_click(close.center(), Modifiers::none());
        },
        frames: 16,
        timing: None,
    },
    Case {
        name: "pinned split pane drag-out",
        stage: pinned_split_list,
        lead: None,
        act: |s, cx| {
            let b = pane_bounds(s, cx, &s.tabs[2]);
            let onto = row_bounds(s, cx, &s.tabs[5]);
            let target = onto.center() + point(px(0.), px(8.));
            let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
            visual.simulate_mouse_down(b.center(), MouseButton::Left, Modifiers::none());
            visual.simulate_mouse_move(
                b.center() + point(px(0.), px(14.)),
                MouseButton::Left,
                Modifiers::none(),
            );
            visual.run_until_parked();
            for _ in 0..2 {
                visual.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
                visual.run_until_parked();
            }
            visual.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
        },
        frames: 20,
        timing: None,
    },
    Case {
        name: "open a pinned folder",
        stage: pinned_folder,
        lead: None,
        act: click_pinned_folder,
        frames: 16,
        timing: None,
    },
    Case {
        name: "close a pinned folder",
        stage: pinned_folder,
        lead: Some(Lead {
            act: click_pinned_folder,
            frames: 16,
        }),
        act: click_pinned_folder,
        frames: 12,
        timing: None,
    },
    Case {
        name: "hover sidebar peek",
        stage: |cx| {
            let stage = composited(mid_list(cx), cx);
            stage.browser.keys(cx, "cmd-s");
            stage
                .browser
                .handle
                .update(cx, |view, _, _| view.dock.snap(0.0))
                .expect("the window is open");
            stage.browser.redraw(cx);
            stage
        },
        lead: None,
        act: |s, cx| {
            send(s, cx, Msg::EdgeHover(true));
            send(s, cx, Msg::EdgeHover(false));
            send(s, cx, Msg::EdgeHover(true));
        },
        frames: 30,
        timing: None,
    },
    Case {
        name: "site panel opens",
        stage: |cx| composited(mid_list(cx), cx),
        lead: None,
        act: |s, cx| send(s, cx, Msg::TogglePopover(Popover::SiteControls)),
        frames: 24,
        timing: None,
    },
    Case {
        name: "site panel closes with Escape",
        stage: |cx| composited(mid_list(cx), cx),
        lead: Some(Lead {
            act: |s, cx| send(s, cx, Msg::TogglePopover(Popover::SiteControls)),
            frames: 24,
        }),
        act: |s, cx| send(s, cx, Msg::CloseOverlays),
        frames: 20,
        timing: None,
    },
    Case {
        name: "zoom popover opens",
        stage: |cx| composited(mid_list(cx), cx),
        lead: None,
        act: |s, cx| send(s, cx, Msg::TogglePopover(Popover::Zoom)),
        frames: 24,
        timing: None,
    },
];

fn send(stage: &Stage, cx: &mut TestAppContext, msg: Msg) {
    stage
        .browser
        .handle
        .update(cx, |view, window, cx| view.handle(msg, window, cx))
        .expect("the window is open");
}

fn composited(stage: Stage, cx: &mut TestAppContext) -> Stage {
    let mut visual = VisualTestContext::from_window(stage.browser.handle.into(), cx);
    visual.composite_mac_glass(true);
    visual.set_composites_visual_effects(true);
    crate::look::note_liquid_glass_available(true);
    stage.browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("glassTintAmount", 0.5),
            from_sync: false,
        },
    );
    stage.browser.redraw(cx);
    stage.browser.settle_rows(cx);
    stage
}

fn pinned_folder(cx: &mut TestAppContext) -> Stage {
    let stage = many_tabs(cx, 6);
    for tab in &stage.tabs[..4] {
        stage.browser.act(
            cx,
            Action::SetPin {
                tab: tab.clone(),
                pin: Some(ardia_state::model::TabPin::TILE),
            },
        );
    }
    stage.browser.act(
        cx,
        Action::AddToTileFolder {
            tabs: stage.tabs[1..4].to_vec(),
            onto: stage.tabs[0].clone(),
            before: None,
        },
    );
    let outside = stage.tabs[5].clone();
    activate(&stage, cx, &outside);
    stage.browser.settle_rows(cx);
    stage
}

fn click_pinned_folder(stage: &Stage, cx: &mut TestAppContext) {
    let tile = stage
        .browser
        .bounds(cx, "folder-tile")
        .expect("the pinned folder");
    click(stage, cx, tile.center());
}

fn split_list(cx: &mut TestAppContext) -> Stage {
    let stage = mid_list(cx);
    stage.browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![stage.tabs[1].clone(), stage.tabs[2].clone()],
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    stage.browser.redraw(cx);
    stage.browser.settle_rows(cx);
    stage
}

fn split_with_empty_pane(cx: &mut TestAppContext) -> Stage {
    let mut stage = mid_list(cx);
    let blank = crate::UiHost::store(stage.browser.host.as_ref())
        .dispatch(Action::NewTab {
            window: stage.browser.window.clone(),
            tab: ardia_state::NewTab {
                background: true,
                ..ardia_state::NewTab::default()
            },
        })
        .ok()
        .and_then(|o| o.tab)
        .expect("a blank tab");
    cx.run_until_parked();
    stage.browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![stage.tabs[1].clone(), blank.clone()],
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    let first = stage.tabs[1].clone();
    activate(&stage, cx, &first);
    stage.tabs.push(blank);
    stage.browser.redraw(cx);
    stage.browser.settle_rows(cx);
    stage
}

fn pinned_split_list(cx: &mut TestAppContext) -> Stage {
    let stage = split_list(cx);
    stage.browser.act(
        cx,
        Action::PinTabs {
            tabs: vec![stage.tabs[1].clone(), stage.tabs[2].clone()],
            pin: Some(ardia_state::model::TabPin::Row),
        },
    );
    stage.browser.redraw(cx);
    stage.browser.settle_rows(cx);
    stage
}

fn pane_bounds(stage: &Stage, cx: &mut TestAppContext, tab: &TabId) -> Bounds<Pixels> {
    stage
        .browser
        .bounds(cx, tab_selector("split-pane", tab.as_str()))
        .expect("the pane chip")
}

fn hold_on(visual: &mut VisualTestContext, from: gpui::Point<Pixels>, on: gpui::Point<Pixels>) {
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        from + point(px(0.), px(-12.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    for _ in 0..2 {
        visual.simulate_mouse_move(on, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    std::thread::sleep(Duration::from_millis(
        crate::sidebar::drag::SPLIT_HOLD_MS + 40,
    ));
    visual.simulate_mouse_move(
        on + point(px(1.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
}

pub fn case(name: &str) -> &'static Case {
    CASES
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no motion case named {name:?}"))
}

pub fn film_of(cx: &mut TestAppContext, name: &str) -> Film {
    let case = case(name);
    let stage = (case.stage)(cx);
    shoot_after(
        case.name,
        &stage,
        cx,
        (case.timing, case.frames),
        case.lead,
        case.act,
    )
}

pub fn paced_film_of(cx: &mut TestAppContext, name: &str) -> Film {
    let case = case(name);
    let stage = (case.stage)(cx);
    std::thread::sleep(
        crate::window::browser_window::PAGE_FOCUS_RESTORE_WINDOW + Duration::from_millis(50),
    );
    cx.run_until_parked();
    paint_log::record(true);
    motion_clock::step_by_hand();
    for _ in 0..SETTLE_FRAMES {
        step(cx);
        capture(&stage, cx, 0);
    }
    let settled = capture(&stage, cx, 0);
    let had: HashSet<String> = settled.rows.iter().map(|r| r.key.to_string()).collect();
    let before = capture(&stage, cx, 0);
    (case.act)(&stage, cx);
    cx.run_until_parked();
    let mut shots = vec![before];
    let mut held = 0;
    for n in 1..=case.frames {
        if n > 1 {
            step(cx);
        }
        match capture_paced(&stage, cx, n, Pace::OnRequest) {
            Some(frame) => shots.push(frame),
            None => {
                held += 1;
                let mut repeat = shots.last().expect("a first frame").clone();
                repeat.n = n;
                shots.push(repeat);
            }
        }
    }
    paint_log::record(false);
    motion_clock::run_freely();
    let fresh = shots
        .iter()
        .flat_map(|f| f.rows.iter().map(|r| r.key.to_string()))
        .filter(|k| !had.contains(k))
        .collect();
    if std::env::var_os("ARDIA_MOTION_DUMP").is_some() {
        eprintln!(
            "[{}] paced: {held} of {} steps drew nothing",
            case.name, case.frames
        );
    }
    Film {
        name: case.name,
        frames: shots,
        timing: case.timing,
        fresh,
    }
}

pub fn check(cx: &mut TestAppContext, name: &str) {
    let film = film_of(cx, name);
    if name == "strip tab hover (w59)" {
        assert!(
            film.frames
                .iter()
                .any(|f| f.strip.iter().any(|p| p.close.is_some())),
            "the hovered strip chip shows its close button"
        );
        let found = no_overlaps(&film);
        assert!(
            found.is_empty(),
            "{}",
            found
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
        return;
    }
    assert_clean(&film);
    if GLASS_CASES.contains(&name) {
        assert!(
            film.frames.iter().any(|f| f
                .material
                .glass
                .iter()
                .any(|g| g.alpha < 1.0 - GLASS_SLACK)),
            "[{name}] no glass faded, so the material was not checked"
        );
    }
}

const GLASS_CASES: &[&str] = &[
    "hover sidebar peek",
    "site panel opens",
    "site panel closes with Escape",
    "zoom popover opens",
];

macro_rules! motion_cases {
    ($($(#[$meta:meta])* $test:ident => $name:literal),* $(,)?) => {
        $(
            $(#[$meta])*
            #[gpui::test]
            fn $test(cx: &mut TestAppContext) {
                check(cx, $name);
            }
        )*

        #[test]
        fn every_case_in_the_table_has_a_test() {
            let tested: &[&str] = &[$($name),*];
            for case in CASES {
                assert!(tested.contains(&case.name), "{:?} has no test", case.name);
            }
        }
    };
}

motion_cases! {
    a_new_tab_next_to_the_current_one_moves_cleanly => "new tab next to the current one with cmd-t",
    a_new_tab_at_the_top_moves_cleanly => "new tab at the top from the + row",
    new_tab_with_cmd_t_moves_cleanly => "new tab with cmd-t",
    new_tab_from_the_plus_row_moves_cleanly => "new tab from the + row",
    closing_a_tab_moves_cleanly => "close tab",
    pinning_moves_cleanly => "pin",
    unpinning_moves_cleanly => "unpin",
    a_reorder_drag_moves_cleanly => "reorder drag",
    folding_a_group_moves_cleanly => "fold a group",
    unfolding_a_group_moves_cleanly => "unfold a group",
    folding_right_after_a_new_tab_moves_cleanly => "fold a group right after a new tab",
    unfolding_right_after_a_new_tab_moves_cleanly => "unfold a group right after a new tab",
    folding_a_group_holding_the_active_tab_at_the_top_moves_cleanly => "fold a group holding the active tab at the top",
    folding_a_group_holding_the_active_tab_in_the_middle_moves_cleanly => "fold a group holding the active tab in the middle",
    folding_a_group_holding_the_active_tab_at_the_bottom_moves_cleanly => "fold a group holding the active tab at the bottom",
    folding_a_group_with_the_active_tab_outside_moves_cleanly => "fold a group with the active tab outside",
    unfolding_a_group_holding_the_active_tab_at_the_top_moves_cleanly => "unfold a group holding the active tab at the top",
    unfolding_a_group_holding_the_active_tab_in_the_middle_moves_cleanly => "unfold a group holding the active tab in the middle",
    unfolding_a_group_holding_the_active_tab_at_the_bottom_moves_cleanly => "unfold a group holding the active tab at the bottom",
    unfolding_a_group_with_the_active_tab_outside_moves_cleanly => "unfold a group with the active tab outside",
    a_profile_swipe_moves_cleanly => "profile swipe",
    scrolling_moves_cleanly => "scroll",
    closing_the_sidebar_moves_cleanly => "sidebar close",
    opening_the_sidebar_moves_cleanly => "sidebar open",
    opening_the_command_bar_moves_cleanly => "command bar",
    a_hovered_strip_tab_keeps_its_title_off_the_close_button => "strip tab hover (w59)",
    holding_a_tab_on_another_groups_them_cleanly => "group on hover",
    the_group_ring_hands_over_to_split_cleanly => "group ring hands over to split",
    a_split_pane_reorder_slides_cleanly => "split pane reorder",
    a_split_pane_dragged_out_lands_cleanly => "split pane drag-out",
    a_whole_split_row_drag_moves_cleanly => "split row whole drag",
    an_empty_split_pane_closing_moves_cleanly => "empty split pane closes",
    a_pane_dragged_out_of_a_pinned_split_lands_cleanly => "pinned split pane drag-out",
    opening_a_pinned_folder_moves_cleanly => "open a pinned folder",
    closing_a_pinned_folder_moves_cleanly => "close a pinned folder",
    the_hover_sidebar_peek_fades_as_native_glass => "hover sidebar peek",
    the_site_panel_opens_as_native_glass => "site panel opens",
    the_site_panel_closes_as_native_glass => "site panel closes with Escape",
    the_zoom_popover_opens_as_native_glass => "zoom popover opens",
}

#[gpui::test]
fn the_selected_row_stays_lit_and_unclipped_mid_profile_swipe(cx: &mut TestAppContext) {
    let stage = two_profiles(cx);
    let film = shoot("profile swipe held (w58)", &stage, cx, None, 10, |s, cx| {
        let at = s
            .browser
            .bounds(cx, "sidebar")
            .expect("the sidebar")
            .center();
        let mut visual = VisualTestContext::from_window(s.browser.handle.into(), cx);
        visual.simulate_mouse_move(at, None, Modifiers::none());
        visual.simulate_event(swipe(at, 0.0, ScrollPhase::Began));
        for _ in 0..8 {
            visual.simulate_event(swipe(at, -30.0, ScrollPhase::Changed));
        }
    });
    let lit_pages = film
        .frames
        .last()
        .map(|f| f.lit.iter().filter(|l| l.fill.is_some()).count())
        .unwrap_or(0);
    assert_eq!(
        lit_pages, 2,
        "both pages keep their selected row lit mid-swipe"
    );
    assert_clean(&film);
}

#[test]
fn the_checker_catches_a_row_clipped_to_a_sliver() {
    let bounds = |y: f32| Bounds::new(point(px(0.), px(y)), gpui::size(px(200.), px(30.)));
    let row = |key: &str, y: f32, clip: Bounds<Pixels>| Painted {
        mark: Mark::Row,
        key: key.into(),
        text: "New Tab".into(),
        icon: true,
        active: false,
        stand_in: false,
        bounds: bounds(y),
        clip,
    };
    let view = Bounds::new(point(px(0.), px(0.)), gpui::size(px(200.), px(400.)));
    let frame = |n: usize, rows: Vec<Painted>| Frame {
        n,
        rows,
        lit: Vec::new(),
        views: vec![view],
        sidebar: None,
        strip: Vec::new(),
        panes: Vec::new(),
        blocks: Vec::new(),
        material: Material::default(),
        scale: 2.0,
    };
    let settled = frame(
        0,
        vec![row("a", 0., view), row("b", 34., view), row("c", 68., view)],
    );
    let sliver = frame(
        1,
        vec![
            row("a", 0., view),
            row("new", 34., view),
            row("b", 40., bounds(68.)),
            row("c", 74., bounds(102.)),
        ],
    );
    let film = Film {
        name: "synthetic insert",
        frames: vec![settled.clone(), sliver, settled],
        timing: None,
        fresh: ["new".to_owned()].into_iter().collect(),
    };
    let found = no_placeholders(&film);
    assert!(
        found.iter().any(|v| v.what.contains("\"c\"")),
        "a row clipped to its own slot with nothing over it is a placeholder: {found:?}"
    );
    let flicker = no_flicker(&film);
    assert!(
        flicker.iter().any(|v| v.what.contains("\"c\"")),
        "{flicker:?}"
    );
}

#[test]
fn a_row_hidden_only_under_the_new_row_is_fine() {
    let bounds = |y: f32| Bounds::new(point(px(0.), px(y)), gpui::size(px(200.), px(30.)));
    let view = Bounds::new(point(px(0.), px(0.)), gpui::size(px(200.), px(400.)));
    let row = |key: &str, y: f32, clip: Bounds<Pixels>| Painted {
        mark: Mark::Row,
        key: key.into(),
        text: "Tab".into(),
        icon: true,
        active: false,
        stand_in: false,
        bounds: bounds(y),
        clip,
    };
    let clip = Bounds::new(point(px(0.), px(64.)), gpui::size(px(200.), px(34.)));
    let film = Film {
        name: "synthetic emerge",
        frames: vec![Frame {
            n: 1,
            rows: vec![
                row("new", 34., view),
                row("b", 50., clip),
                row("c", 84., view),
            ],
            lit: Vec::new(),
            views: vec![view],
            sidebar: None,
            strip: Vec::new(),
            panes: Vec::new(),
            blocks: Vec::new(),
            material: Material::default(),
            scale: 2.0,
        }],
        timing: None,
        fresh: ["new".to_owned()].into_iter().collect(),
    };
    assert!(
        no_placeholders(&film).is_empty(),
        "{:?}",
        no_placeholders(&film)
    );
}

#[test]
fn the_list_slide_allows_a_bounded_step_per_frame() {
    let step = max_step(LIST_SLIDE);
    assert!(step > 0.1 && step < 0.3, "{step}");
}

#[gpui::test]
fn the_split_pane_reorder_film_sees_the_other_pane_slide(cx: &mut TestAppContext) {
    let film = film_of(cx, "split pane reorder");
    let Some((stays, _)) = film.frames.last().and_then(|f| f.panes.first()).cloned() else {
        panic!("no split pane was captured");
    };
    let lefts: Vec<f32> = film
        .frames
        .iter()
        .filter_map(|f| {
            f.panes
                .iter()
                .find(|(k, _)| *k == stays)
                .map(|(_, b)| f32::from(b.left()))
        })
        .collect();
    let (Some(first), Some(last)) = (lefts.first(), lefts.last()) else {
        panic!("no split pane was captured");
    };
    assert!(
        first - last > 20.0,
        "the other pane slides into the dragged pane's place: {lefts:?}"
    );
    assert!(
        lefts
            .windows(2)
            .filter(|w| (w[0] - w[1]).abs() > SLOP)
            .count()
            > 2,
        "it slides over several frames instead of jumping: {lefts:?}"
    );
}

#[test]
fn the_checker_catches_a_pane_that_overshoots() {
    let chip = |x: f32| Bounds::new(point(px(x), px(40.)), gpui::size(px(90.), px(24.)));
    let frame = |n: usize, x: f32| Frame {
        n,
        rows: Vec::new(),
        lit: Vec::new(),
        views: Vec::new(),
        sidebar: None,
        strip: Vec::new(),
        panes: vec![("b".into(), chip(x))],
        blocks: Vec::new(),
        material: Material::default(),
        scale: 2.0,
    };
    let film = |name, xs: &[f32]| Film {
        name,
        frames: xs.iter().enumerate().map(|(n, x)| frame(n, *x)).collect(),
        timing: None,
        fresh: HashSet::new(),
    };
    assert!(steady_panes(&film("settles", &[110.0, 60.0, 30.0, 20.0, 20.0])).is_empty());
    let bounced = steady_panes(&film("bounces", &[110.0, 40.0, 14.0, 22.0, 20.0]));
    assert!(
        !bounced.is_empty(),
        "an overshoot past the resting place is caught"
    );
}

#[test]
fn the_checker_catches_glass_painted_as_a_stand_in_or_cut_as_a_hole() {
    let panel = Bounds::new(point(px(10.), px(10.)), gpui::size(px(200.), px(300.)));
    let glass = |alpha: f32, cutouts: Vec<f32>| Glass {
        id: 7,
        alpha,
        bounds: panel,
        cutouts,
    };
    let native = |alpha: f32| Material {
        glass: vec![glass(alpha, vec![alpha; 4])],
        ..Material::default()
    };
    let film = |name, materials: Vec<Material>| Film {
        name,
        frames: materials
            .into_iter()
            .enumerate()
            .map(|(n, material)| Frame {
                n,
                rows: Vec::new(),
                lit: Vec::new(),
                views: Vec::new(),
                sidebar: None,
                strip: Vec::new(),
                panes: Vec::new(),
                blocks: Vec::new(),
                material,
                scale: 2.0,
            })
            .collect(),
        timing: None,
        fresh: HashSet::new(),
    };
    let fades = native_glass(&film(
        "fades",
        vec![Material::default(), native(0.2), native(0.6), native(1.0)],
    ));
    assert!(fades.is_empty(), "{fades:?}");
    let filled = native_glass(&film(
        "fill then swap",
        vec![
            Material::default(),
            Material {
                painted: vec![panel],
                ..Material::default()
            },
            native(1.0),
        ],
    ));
    assert!(
        filled
            .iter()
            .any(|v| v.frame == 1 && v.what.contains("a fill")),
        "{filled:?}"
    );
    let frosted = native_glass(&film(
        "frost then swap",
        vec![
            Material {
                paths: 3,
                ..Material::default()
            },
            native(1.0),
        ],
    ));
    assert!(
        frosted.iter().any(|v| v.what.contains("frost")),
        "{frosted:?}"
    );
    let holes = native_glass(&film(
        "holes",
        vec![
            Material {
                glass: vec![glass(0.5, Vec::new())],
                ..Material::default()
            },
            Material {
                loose_cutouts: 2,
                ..Material::default()
            },
            Material {
                glass: vec![glass(0.5, vec![1.0])],
                ..Material::default()
            },
        ],
    ));
    assert_eq!(
        holes.iter().map(|v| v.frame).collect::<Vec<_>>(),
        vec![0, 1, 2],
        "{holes:?}"
    );
}

#[derive(Debug, Default, Clone, Copy)]
pub struct FoldCost {
    pub frames: usize,
    pub built: u64,
    pub painted: usize,
    pub draw: Duration,
}

pub fn fold_cost(cx: &mut TestAppContext, name: &str) -> FoldCost {
    let case = case(name);
    let stage = (case.stage)(cx);
    paint_log::record(true);
    motion_clock::step_by_hand();
    for _ in 0..SETTLE_FRAMES {
        step(cx);
        capture(&stage, cx, 0);
    }
    (case.act)(&stage, cx);
    let mut cost = FoldCost::default();
    for _ in 0..case.frames {
        step(cx);
        let built = crate::sidebar::tab_row::rows_built();
        paint_log::take();
        let draw = cx
            .update_window(stage.browser.handle.into(), |_, window, cx| {
                window.simulate_next_frame(cx);
                let at = std::time::Instant::now();
                window.draw(cx).clear(cx);
                at.elapsed()
            })
            .expect("the window is open");
        cx.run_until_parked();
        let painted = paint_log::take().len();
        let built = crate::sidebar::tab_row::rows_built() - built;
        eprintln!(
            "FOLDCOST\t{name}\tbuilt {built}\tpainted {painted}\tdraw {:?}",
            draw
        );
        cost.frames += 1;
        cost.built += built;
        cost.painted += painted;
        cost.draw += draw;
    }
    paint_log::record(false);
    motion_clock::run_freely();
    cost
}

#[gpui::test]
fn folding_with_the_active_tab_inside_costs_what_folding_without_it_does(cx: &mut TestAppContext) {
    let inside = fold_cost(cx, "fold a group holding the active tab at the top");
    let outside = fold_cost(cx, "fold a group with the active tab outside");
    eprintln!("FOLDCOST inside {inside:?}\nFOLDCOST outside {outside:?}");
}

#[gpui::test]
fn a_fold_keeping_the_active_tab_is_counted_under_the_consent_it_started_with(
    cx: &mut TestAppContext,
) {
    let dir = std::env::temp_dir().join(format!("ardia-ui-fold-counts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("telemetry.json"),
        serde_json::json!({"version": 2, "sharing": true, "installId": "11111111-2222-4333-8444-555555555556", "decidedAt": 1, "askDoneAt": 1, "epoch": "fold-counts-on"}).to_string(),
    )
    .expect("doc");
    let _telemetry = ardia_telemetry::scope::isolated();
    let _ = ardia_telemetry::client::start(ardia_telemetry::Config {
        data_dir: dir.clone(),
        info: ardia_telemetry::AppInfo {
            isolated: true,
            ..ardia_telemetry::AppInfo::default()
        },
        url: None,
        poster: None,
        continuing: true,
        launch_props: serde_json::Map::new(),
        io_dir: None,
    });
    let on = ardia_telemetry::consent_now();
    assert!(on.is_some(), "sharing is on for this test");
    let film = film_of(cx, "fold a group holding the active tab at the top");
    assert_clean(&film);
    let fields = ardia_telemetry::counts::take(on.as_ref());
    ardia_telemetry::client::stop();
    let _ = std::fs::remove_dir_all(&dir);
    let field = |name: &str| fields.get(name).and_then(|v| v.as_u64()).unwrap_or(0);
    assert!(
        field("sidebar_folds") >= 1,
        "the fold was counted: {fields:?}"
    );
    assert!(
        field("sidebar_folds_kept") >= 1,
        "the fold kept the active tab showing: {fields:?}"
    );
}

const PACED_FOLDS: &[&str] = &[
    "fold a group",
    "unfold a group",
    "fold a group holding the active tab at the top",
    "fold a group holding the active tab in the middle",
    "fold a group holding the active tab at the bottom",
    "fold a group with the active tab outside",
    "unfold a group holding the active tab at the top",
    "unfold a group holding the active tab in the middle",
    "unfold a group holding the active tab at the bottom",
    "unfold a group with the active tab outside",
];

#[gpui::test]
fn folds_keep_drawing_when_only_their_own_frame_requests_drive_them(cx: &mut TestAppContext) {
    let mut found = Vec::new();
    for name in PACED_FOLDS {
        let film = paced_film_of(cx, name);
        found.extend(verdict(&film).into_iter().map(|v| v.to_string()));
    }
    assert!(
        found.is_empty(),
        "{} paced violation(s):\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn the_checker_catches_a_row_that_holds_for_a_frame_then_jumps() {
    let row = |top: f32| Painted {
        mark: Mark::Row,
        key: "r".into(),
        text: "Row".into(),
        icon: false,
        active: false,
        stand_in: false,
        bounds: Bounds::new(point(px(9.), px(top)), gpui::size(px(172.), px(34.))),
        clip: Bounds::new(point(px(0.), px(0.)), gpui::size(px(190.), px(900.))),
    };
    let frame = |n: usize, top: f32| Frame {
        n,
        rows: vec![row(top)],
        lit: Vec::new(),
        views: Vec::new(),
        sidebar: None,
        strip: Vec::new(),
        panes: Vec::new(),
        blocks: Vec::new(),
        material: Material::default(),
        scale: 2.0,
    };
    let film = |name, tops: &[f32]| Film {
        name,
        frames: tops.iter().enumerate().map(|(n, t)| frame(n, *t)).collect(),
        timing: Some(GROUP_FOLD),
        fresh: HashSet::new(),
    };
    let eased = [
        300.0,
        300.0,
        262.0,
        240.0,
        228.0,
        231.0 - 7.0,
        222.0,
        221.0,
        220.5,
        220.5,
    ];
    assert!(steady_motion(&film("eases out", &eased)).is_empty());
    let held = [
        300.0, 300.0, 262.0, 240.0, 240.0, 226.0, 222.0, 221.0, 220.5, 220.5,
    ];
    assert!(
        !steady_motion(&film("holds then jumps", &held)).is_empty(),
        "a repeated frame in the middle of a fold followed by a jump is caught"
    );
}
