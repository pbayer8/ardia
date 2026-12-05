use super::*;
use crate::model::PageEngine;
use std::collections::BTreeSet;

impl History {
    pub(super) fn match_chromium_navigations(&mut self, engine: &[HistoryEntry]) {
        if self.tab_visits.is_empty() {
            return;
        }
        let mut observations = HashMap::new();
        let mut commits = Vec::new();
        let mut engine_times = HashMap::<&str, BTreeSet<Millis>>::new();
        for (index, row) in self.tab_visits.iter().enumerate() {
            let v = &row.visit;
            let key = (&v.profile, &v.tab, v.generation);
            if v.observation {
                observations.insert(key, v);
            } else if let Some(observed) = observations.remove(&key)
                && v.engine == PageEngine::Chromium
                && observed.url == v.url
                && observed.ended.is_none()
                && observed.at <= v.at
            {
                commits.push((index, v, observed.at));
                engine_times.entry(&v.url).or_default();
            }
        }
        for page in engine {
            if let Some(times) = engine_times.get_mut(page.url.as_str()) {
                times.extend(&page.visit_times);
                times.insert(page.last_visit);
            }
        }
        let mut matches = HashMap::new();
        for (index, v, observed) in commits {
            let start = observed.max(v.at.saturating_sub(1000));
            let mut times = engine_times[v.url.as_str()].range(start..=v.at);
            if let Some(&at) = times.next()
                && times.next().is_none()
            {
                matches
                    .entry((v.url.as_str(), at))
                    .and_modify(|owner| *owner = None)
                    .or_insert(Some(index));
            }
        }
        let mut by_row = vec![None; self.tab_visits.len()];
        for ((_, at), index) in matches {
            if let Some(index) = index {
                by_row[index] = Some(at);
            }
        }
        for (index, at) in by_row.into_iter().enumerate() {
            if self.tab_visits[index].chromium_navigation_at != at {
                Arc::make_mut(&mut self.tab_visits)[index].chromium_navigation_at = at;
            }
        }
    }

    pub fn chromium_navigation_times(
        &self,
        profile: &ProfileId,
        until: Millis,
    ) -> impl Iterator<Item = (&str, Millis)> {
        self.tab_visits.iter().filter_map(move |row| {
            let at = row.chromium_navigation_at?;
            (&row.visit.profile == profile
                && row.visit.at <= until
                && self
                    .entries
                    .get(&row.page)
                    .is_some_and(|page| has_time(page, at)))
            .then_some((row.page.as_ref(), at))
        })
    }
}
