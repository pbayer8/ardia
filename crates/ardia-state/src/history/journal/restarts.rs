use super::*;
use crate::closed::ClosedLists;

pub(super) struct RestartEvidence<'a> {
    layouts: &'a [HistoryLayoutSnapshot],
    boundaries: HashMap<TabId, Vec<Millis>>,
}

impl<'a> RestartEvidence<'a> {
    pub(super) fn new(
        profile: &ProfileId,
        layouts: &'a [HistoryLayoutSnapshot],
        closed: &ClosedLists,
        visits: &VecDeque<AttributedVisit>,
    ) -> Self {
        let mut boundaries = HashMap::<TabId, Vec<Millis>>::new();
        for row in visits {
            let v = &row.visit;
            let times = boundaries.entry(v.tab.clone()).or_default();
            times.push(v.at);
            times.extend(v.ended.map(|(at, _)| at));
        }
        for (id, at) in closed.history_tab_closures(profile) {
            boundaries.entry(TabId::from(id)).or_default().push(at);
        }
        for times in boundaries.values_mut() {
            times.sort_unstable();
        }
        Self {
            layouts,
            boundaries,
        }
    }

    pub(super) fn allows(
        &self,
        v: &TabVisit,
        window: &WindowId,
        observed: Millis,
        end: Millis,
    ) -> bool {
        !self.boundaries.get(&v.tab).is_some_and(|times| {
            times
                .get(times.partition_point(|at| *at <= observed))
                .is_some_and(|at| *at <= end)
        }) && layouts_allow(self.layouts, v, window, observed, end)
    }
}

pub(in crate::history) fn layouts_allow(
    layouts: &[HistoryLayoutSnapshot],
    v: &TabVisit,
    window: &WindowId,
    observed: Millis,
    end: Millis,
) -> bool {
    let relevant = layouts.partition_point(|s| s.at < observed);
    layouts[relevant..]
        .iter()
        .take_while(|s| s.at <= end)
        .all(|s| {
            s.tabs
                .iter()
                .find(|t| t.tab == v.tab)
                .map_or(!s.complete, |t| {
                    &t.placement.window == window
                        && t.generation == v.generation
                        && t.url == v.url
                        && t.profile_since.is_none_or(|at| at == v.opened_at)
                        && t.created_at.is_none_or(|at| {
                            at <= v.at && (!v.opening_recorded || at == v.opened_at)
                        })
                })
        })
}
