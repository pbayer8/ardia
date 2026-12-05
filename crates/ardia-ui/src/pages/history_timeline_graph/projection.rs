use super::super::history_timeline_model::Snapshot;
use super::*;
use ardia_state::groups::GroupColor;
use std::collections::{BTreeSet, HashSet, VecDeque};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum FolderKey {
    Group(String),
    Tile(String),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum FoldTarget {
    Section(usize),
    Folder(FolderKey),
}

#[derive(Default)]
pub(super) struct Folds {
    collapsed_sections: HashSet<usize>,
    expanded_folders: HashSet<FolderKey>,
}

impl Folds {
    pub(super) fn toggle(&mut self, key: &FoldTarget) {
        match key {
            FoldTarget::Section(index) => {
                if !self.collapsed_sections.remove(index) {
                    self.collapsed_sections.insert(*index);
                }
            }
            FoldTarget::Folder(folder) => {
                if !self.expanded_folders.remove(folder) {
                    self.expanded_folders.insert(folder.clone());
                }
            }
        }
    }

    pub(super) fn reveal(&mut self, day: &TimelineSlice, lane: usize, at: i64) -> bool {
        let Some((route, _)) = strips(day, lane)
            .into_iter()
            .rev()
            .find(|(_, strip)| strip.start <= at && at <= strip.end)
        else {
            return false;
        };
        let mut changed = self.collapsed_sections.remove(&route.section);
        for folder in route.folders {
            changed |= self.expanded_folders.insert(folder.id);
        }
        changed
    }

    pub(super) fn folder_open(&self, key: &FolderKey) -> bool {
        self.expanded_folders.contains(key)
    }

    pub(super) fn reveal_folder(&mut self, day: &TimelineSlice, key: &FolderKey, at: i64) {
        self.expanded_folders.insert(key.clone());
        let route = day
            .lanes
            .iter()
            .filter_map(|lane| lane.snapshot_at(at))
            .map(Route::of)
            .find(|route| route.folders.iter().any(|folder| &folder.id == key));
        if let Some(route) = route {
            self.collapsed_sections.remove(&route.section);
            for folder in route
                .folders
                .into_iter()
                .take_while(|folder| &folder.id != key)
            {
                self.expanded_folders.insert(folder.id);
            }
        }
    }

    fn open(&self, key: &FoldTarget) -> bool {
        match key {
            FoldTarget::Section(index) => !self.collapsed_sections.contains(index),
            FoldTarget::Folder(folder) => self.folder_open(folder),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Mark {
    pub lane: usize,
    pub visit: usize,
    pub start: i64,
    pub end: i64,
}

#[derive(Clone)]
pub(super) struct Header {
    pub key: FoldTarget,
    pub title: String,
    pub color: Option<GroupColor>,
    pub folder: bool,
    pub open: bool,
    pub count: usize,
}

pub(super) struct Row {
    pub heading: Option<Header>,
    pub marks: Vec<Mark>,
}

pub(super) struct Enclosure {
    pub row: usize,
    pub last: usize,
    pub start: i64,
    pub end: i64,
    pub padding: f32,
    pub bottom: f32,
}

#[derive(Default)]
struct Branch {
    children: Vec<(Folder, Branch)>,
    strips: Vec<Strip>,
    order: usize,
}

#[derive(Clone, PartialEq, Eq)]
struct Folder {
    id: FolderKey,
    title: String,
    color: Option<GroupColor>,
}

#[derive(Clone, PartialEq, Eq, Default)]
struct Route {
    section: usize,
    folders: Vec<Folder>,
}

impl Route {
    fn of(s: &Snapshot) -> Self {
        let mut folders = Vec::new();
        if s.tile {
            if let Some(folder) = &s.tile_folder {
                folders.push(Folder {
                    id: FolderKey::Tile(folder.id.clone()),
                    title: crate::sidebar::folders::folder_name(&folder.name),
                    color: None,
                });
            }
        } else {
            folders.extend(s.groups.iter().map(|group| Folder {
                id: FolderKey::Group(group.id.clone()),
                title: crate::sidebar::folders::folder_name(&group.name),
                color: group.color.as_deref().and_then(GroupColor::from_key),
            }));
        }
        let pinned = s.pinned || s.groups.iter().any(|g| g.pinned);
        Self {
            section: if s.tile {
                0
            } else if pinned {
                1
            } else {
                2
            },
            folders,
        }
    }
}

#[derive(Clone)]
struct Strip {
    known: bool,
    lane: usize,
    start: i64,
    end: i64,
    marks: Vec<Mark>,
    order: usize,
}

#[derive(Clone, Copy)]
struct Slot {
    known: bool,
    start: i64,
    end: i64,
    row: usize,
}

pub(super) struct LaneLayout {
    pub day: Rc<TimelineSlice>,
    pub rows: Vec<Row>,
    pub sections: Vec<usize>,
    row_tops: Vec<f32>,
    pub enclosures: Vec<Enclosure>,
    pub links: Vec<Link>,
    openers: Vec<Option<usize>>,
    slots: Vec<Vec<Slot>>,
}

#[derive(Clone, Copy)]
pub(super) struct Endpoint {
    pub row: usize,
    pub mark: usize,
}

pub(super) struct Link {
    pub at: i64,
    pub from: Endpoint,
    pub to: Endpoint,
    pub opens_tab: bool,
}

fn page_indices(lane: &Lane) -> Vec<usize> {
    let mut pages: Vec<usize> = Vec::new();
    for (i, page) in lane.visits.iter().enumerate() {
        if page.observation
            && pages.last().is_some_and(|&j| {
                let last = &lane.visits[j];
                !page.url.is_empty() && page.url == last.url && page.title == last.title
            })
        {
            continue;
        }
        pages.push(i);
    }
    pages
}

fn strips(day: &TimelineSlice, index: usize) -> Vec<(Route, Strip)> {
    let lane = &day.lanes[index];
    let start = lane.start.max(day.start);
    let end = lane
        .end
        .unwrap_or(day.observed_until)
        .min(day.observed_until)
        .min(day.end);
    if end < start {
        return Vec::new();
    }
    let mut sections: Vec<(i64, Option<Route>, usize)> = vec![(start, None, usize::MAX)];
    for (at, placement) in lane.placements() {
        if *at > end {
            break;
        }
        let current = sections.last_mut().unwrap();
        if placement.as_ref().is_some_and(|s| s.inferred) && current.1.is_some() {
            continue;
        }
        let next = placement.as_ref().map(Route::of);
        let order = placement
            .as_ref()
            .and_then(|s| s.order)
            .unwrap_or(usize::MAX);
        let same = match (&current.1, &next) {
            (Some(a), Some(b)) => {
                a.section == b.section
                    && a.folders
                        .iter()
                        .map(|f| &f.id)
                        .eq(b.folders.iter().map(|f| &f.id))
            }
            (None, None) => true,
            _ => false,
        };
        if *at <= start || current.0 == *at {
            *current = ((*at).max(start), next, order);
        } else if !same {
            sections.push((*at, next, order));
        } else {
            current.1 = next;
        }
    }
    let pages = page_indices(lane);
    let mut result = Vec::new();
    for (i, (from, placement, order)) in sections.iter().enumerate() {
        let route = placement.clone().unwrap_or_else(|| Route {
            section: 2,
            folders: Vec::new(),
        });
        let stop = sections.get(i + 1).map_or(end, |(s, _, _)| *s);
        let mut marks = Vec::new();
        let first = pages
            .partition_point(|&p| lane.visits[p].at <= *from)
            .saturating_sub(1);
        for j in first..pages.len() {
            let visit = pages[j];
            let at = lane.visits[visit].at;
            if at > stop || at == stop && i + 1 < sections.len() {
                break;
            }
            let a = (*from).max(at);
            let b = pages
                .get(j + 1)
                .map_or(stop, |&k| lane.visits[k].at.min(stop));
            if b >= a {
                marks.push(Mark {
                    lane: index,
                    visit,
                    start: a,
                    end: b,
                });
            }
        }
        result.push((
            route,
            Strip {
                known: placement.is_some(),
                lane: index,
                start: *from,
                end: stop,
                marks,
                order: *order,
            },
        ));
    }
    result
}

impl Branch {
    fn insert(&mut self, folders: &[Folder], strip: Strip) {
        self.order = self.order.min(strip.order);
        if let Some((folder, rest)) = folders.split_first() {
            let i = self
                .children
                .iter()
                .position(|(other, _)| other.id == folder.id)
                .unwrap_or_else(|| {
                    self.children.push((
                        folder.clone(),
                        Branch {
                            order: usize::MAX,
                            ..Default::default()
                        },
                    ));
                    self.children.len() - 1
                });
            self.children[i].1.insert(rest, strip);
        } else {
            self.strips.push(strip);
        }
    }

    fn all<'a>(&'a self, out: &mut Vec<&'a Strip>) {
        out.extend(&self.strips);
        for (_, next) in &self.children {
            next.all(out);
        }
    }
}

fn interleave(strips: &[&Strip], day: &TimelineSlice) -> Vec<Mark> {
    let source: Vec<_> = strips
        .iter()
        .flat_map(|s| s.marks.iter().copied())
        .collect();
    let mut events = Vec::with_capacity(2 * source.len());
    for (i, mark) in source.iter().enumerate() {
        events.push((mark.start, true, i));
        if mark.end > mark.start {
            events.push((mark.end, false, i));
        }
    }
    events.sort_unstable();
    let mut active = BTreeSet::new();
    let mut out: Vec<Mark> = Vec::new();
    let mut pos = 0;
    while pos < events.len() {
        let at = events[pos].0;
        let mut stop = pos;
        while stop < events.len() && events[stop].0 == at {
            let (_, entering, i) = events[stop];
            let mark = source[i];
            let key = (day.lanes[mark.lane].visits[mark.visit].at, mark.start, i);
            if mark.start == mark.end {
                out.push(mark);
            } else if entering {
                active.insert(key);
            } else {
                active.remove(&key);
            }
            stop += 1;
        }
        if let (Some((_, _, i)), Some(&(end, _, _))) = (active.last(), events.get(stop)) {
            let mark = source[*i];
            if let Some(last) = out.last_mut()
                && last.end == at
                && last.lane == mark.lane
                && last.visit == mark.visit
            {
                last.end = end;
            } else {
                out.push(Mark {
                    start: at,
                    end,
                    ..mark
                });
            }
        }
        pos = stop;
    }
    out
}

impl LaneLayout {
    pub(super) fn new(day: &Rc<TimelineSlice>, folds: &Folds) -> Self {
        let mut sections: [Branch; 3] = std::array::from_fn(|_| Branch {
            order: usize::MAX,
            ..Default::default()
        });
        for index in 0..day.lanes.len() {
            for (route, strip) in strips(day, index) {
                sections[route.section].insert(&route.folders, strip);
            }
        }
        let ids: HashMap<_, _> = day
            .lanes
            .iter()
            .enumerate()
            .map(|(i, lane)| (lane.id.as_str(), i))
            .collect();
        let openers = day
            .lanes
            .iter()
            .map(|lane| {
                let &parent = ids.get(lane.parent.as_deref()?)?;
                (!interval_at(&day.lanes[parent].unknown, lane.start)).then_some(parent)
            })
            .collect();
        let mut layout = Self {
            day: day.clone(),
            rows: Vec::new(),
            sections: Vec::with_capacity(3),
            row_tops: vec![TOP],
            slots: vec![Vec::new(); day.lanes.len()],
            links: Vec::new(),
            openers,
            enclosures: Vec::new(),
        };
        for (i, branch) in sections.iter_mut().enumerate() {
            let mut all = Vec::new();
            branch.all(&mut all);
            if all.is_empty() {
                continue;
            }
            let key = FoldTarget::Section(i);
            let open = folds.open(&key);
            let row = layout.heading(Header {
                key,
                title: ["Top Apps", "Pinned tabs", "Tabs"][i].into(),
                color: None,
                folder: false,
                open,
                count: all.iter().map(|s| s.lane).collect::<HashSet<_>>().len(),
            });
            layout.sections.push(row);
            if !open {
                for s in all {
                    layout.place(s, row);
                }
            } else {
                layout.branch(branch, folds);
            }
        }
        for slots in &mut layout.slots {
            slots.sort_by_key(|s| (s.start, s.end));
        }
        for (lane, slots) in layout.slots.iter().enumerate() {
            for pair in slots.windows(2) {
                let [before, after] = [pair[0], pair[1]];
                if before.known
                    && after.known
                    && before.end == after.start
                    && before.row != after.row
                    && let (Some(from), Some(to)) = (
                        layout.mark_at(before.row, lane, after.start),
                        layout.mark_at(after.row, lane, after.start),
                    )
                {
                    layout.links.push(Link {
                        at: after.start,
                        from,
                        to,
                        opens_tab: false,
                    });
                }
            }
        }
        for (child, parent) in layout.openers.iter().enumerate() {
            let Some(parent) = *parent else { continue };
            let at = day.lanes[child].start;
            if let (Some(parent_row), Some(child_slot)) =
                (layout.row_at(parent, at), layout.slot_at(child, at))
                && parent_row != child_slot.row
                && let (Some(from), Some(to)) = (
                    layout.mark_at(parent_row, parent, at),
                    layout.birth_mark(child_slot, child, at),
                )
            {
                layout.links.push(Link {
                    at,
                    from,
                    to,
                    opens_tab: true,
                });
            }
        }
        layout.links.sort_by_key(|link| link.at);
        let mut ends = vec![0.; layout.rows.len()];
        for folder in &mut layout.enclosures {
            ends[folder.last] += FOLDER_PAD;
            folder.bottom = ends[folder.last];
        }
        let mut top = TOP;
        for (index, row) in layout.rows.iter().enumerate() {
            let folded = row.heading.as_ref().is_some_and(|h| h.folder && !h.open);
            top += ROW + ends[index] + if folded { FOLDER_TITLE } else { 0. };
            layout.row_tops.push(top);
        }
        for folder in &mut layout.enclosures {
            folder.bottom =
                layout.row_tops[folder.last + 1] - ends[folder.last] + folder.bottom - 5.;
        }
        layout
    }

    pub(super) fn row_y(&self, index: usize) -> f32 {
        self.row_tops[index]
    }

    pub(super) fn row_for_y(&self, y: f32) -> usize {
        self.row_tops
            .partition_point(|&top| top <= y)
            .saturating_sub(1)
    }

    fn heading(&mut self, heading: Header) -> usize {
        let i = self.rows.len();
        self.rows.push(Row {
            heading: Some(heading),
            marks: Vec::new(),
        });
        i
    }

    fn place(&mut self, s: &Strip, row: usize) {
        self.slots[s.lane].push(Slot {
            known: s.known,
            start: s.start,
            end: s.end,
            row,
        });
    }

    pub(super) fn row_at(&self, lane: usize, time: i64) -> Option<usize> {
        self.slot_at(lane, time).map(|slot| slot.row)
    }

    pub(super) fn folder_at(&self, key: &FolderKey, at: i64) -> Option<&Enclosure> {
        self.enclosures.iter().find(|folder| {
            folder.start <= at
                && at <= folder.end
                && self.rows[folder.row].heading.as_ref().is_some_and(
                    |header| matches!(&header.key, FoldTarget::Folder(id) if id == key),
                )
        })
    }

    fn slot_at(&self, lane: usize, time: i64) -> Option<Slot> {
        let slots = &self.slots[lane];
        let stop = slots.partition_point(|s| s.start <= time);
        slots
            .get(stop.checked_sub(1)?)
            .filter(|s| time <= s.end)
            .copied()
    }

    fn mark_at(&self, row: usize, lane: usize, at: i64) -> Option<Endpoint> {
        let marks = &self.rows[row].marks;
        let first = marks.partition_point(|m| m.end < at);
        let stop = marks.partition_point(|m| m.start <= at);
        (first..stop)
            .rfind(|&i| marks[i].lane == lane && marks[i].end >= at)
            .map(|mark| Endpoint { row, mark })
    }

    fn birth_mark(&self, slot: Slot, lane: usize, at: i64) -> Option<Endpoint> {
        let marks = &self.rows[slot.row].marks;
        let first = marks.partition_point(|mark| mark.end < at);
        marks[first..]
            .iter()
            .take_while(|mark| mark.start <= slot.end)
            .position(|mark| mark.lane == lane)
            .map(|offset| Endpoint {
                row: slot.row,
                mark: first + offset,
            })
    }

    fn branch(&mut self, branch: &mut Branch, folds: &Folds) -> f32 {
        let mut child_padding = 0.0_f32;
        branch.children.sort_by(|(a, l), (b, r)| {
            l.order
                .cmp(&r.order)
                .then(a.title.cmp(&b.title))
                .then(a.id.cmp(&b.id))
        });
        for (folder, node) in &mut branch.children {
            let key = FoldTarget::Folder(folder.id.clone());
            let open = folds.open(&key);
            let mut all = Vec::new();
            node.all(&mut all);
            let start = all.iter().map(|s| s.start).min().unwrap_or(self.day.start);
            let end = all.iter().map(|s| s.end).max().unwrap_or(start);
            let row = self.heading(Header {
                key,
                title: folder.title.clone(),
                color: folder.color,
                folder: true,
                open,
                count: all.iter().map(|s| s.lane).collect::<HashSet<_>>().len(),
            });
            let padding = if open {
                self.branch(node, folds) + FOLDER_PAD
            } else {
                for s in &all {
                    self.place(s, row);
                }
                self.rows[row].marks = interleave(&all, &self.day);
                FOLDER_PAD
            };
            self.enclosures.push(Enclosure {
                row,
                last: self.rows.len() - 1,
                start,
                end,
                padding,
                bottom: 0.,
            });
            child_padding = child_padding.max(padding);
        }
        for track in grouped_tracks(&mut branch.strips, &self.day, &self.openers) {
            let row = self.rows.len();
            for s in &track {
                self.place(s, row);
            }
            let marks = track.iter().flat_map(|s| s.marks.iter().copied()).collect();
            self.rows.push(Row {
                heading: None,
                marks,
            });
        }
        child_padding
    }
}

fn oldest_track_key(track: &[&Strip]) -> (usize, i64, usize) {
    (
        track.iter().map(|s| s.order).min().unwrap_or(usize::MAX),
        track[0].start,
        track[0].lane,
    )
}

fn family_root(roots: &mut HashMap<usize, usize>, lane: usize) -> usize {
    let mut root = lane;
    while let Some(&parent) = roots.get(&root) {
        root = parent;
    }
    let mut current = lane;
    while current != root {
        current = roots.insert(current, root).unwrap();
    }
    root
}

fn includes_end(strip: &Strip) -> bool {
    strip.start == strip.end
        || strip
            .marks
            .last()
            .is_some_and(|mark| mark.start == strip.end)
}

struct TrackBlock<'a> {
    start: i64,
    end: (i64, bool),
    rows: Vec<Vec<&'a Strip>>,
}

fn grouped_tracks<'a>(
    strips: &'a mut [Strip],
    day: &TimelineSlice,
    openers: &[Option<usize>],
) -> Vec<Vec<&'a Strip>> {
    let mut spans = HashMap::<usize, Vec<(i64, i64)>>::new();
    for strip in strips.iter() {
        spans
            .entry(strip.lane)
            .or_default()
            .push((strip.start, strip.end));
    }
    for intervals in spans.values_mut() {
        intervals.sort_unstable();
    }
    let mut roots = HashMap::new();
    let mut related = HashSet::new();
    let mut parents = HashMap::new();
    for strip in strips.iter().filter(|s| s.start == day.lanes[s.lane].start) {
        let Some(parent) = openers[strip.lane] else {
            continue;
        };
        let Some(intervals) = spans.get(&parent) else {
            continue;
        };
        let stop = intervals.partition_point(|&(start, _)| start <= strip.start);
        if stop == 0 || intervals[stop - 1].1 < strip.start {
            continue;
        }
        parents.insert(strip.lane, parent);
        related.extend([strip.lane, parent]);
        let a = family_root(&mut roots, parent);
        let b = family_root(&mut roots, strip.lane);
        if a != b {
            roots.insert(a.max(b), a.min(b));
        }
    }
    if related.is_empty() {
        let mut tracks = pack_tracks(strips, day);
        tracks.sort_by_cached_key(|track| oldest_track_key(track));
        return tracks;
    }

    strips.sort_by_key(|s| (s.start, s.order, s.lane));
    let mut families = HashMap::<usize, Vec<&Strip>>::new();
    let mut blocks = Vec::new();
    for strip in strips.iter() {
        if related.contains(&strip.lane) {
            families
                .entry(family_root(&mut roots, strip.lane))
                .or_default()
                .push(strip);
        } else {
            blocks.push(TrackBlock {
                start: strip.start,
                end: (strip.end, includes_end(strip)),
                rows: vec![vec![strip]],
            });
        }
    }
    for family in families.into_values() {
        let start = family[0].start;
        let end = family
            .iter()
            .map(|s| (s.end, includes_end(s)))
            .max()
            .unwrap();
        let mut by_lane = HashMap::<usize, Vec<&Strip>>::new();
        for strip in family {
            by_lane.entry(strip.lane).or_default().push(strip);
        }
        let mut rows: Vec<_> = by_lane.into_values().collect();
        rows.sort_by_cached_key(|track| oldest_track_key(track));
        let order = opener_order(&rows, &parents);
        blocks.push(TrackBlock {
            start,
            end,
            rows: order
                .into_iter()
                .map(|i| std::mem::take(&mut rows[i]))
                .collect(),
        });
    }
    blocks.sort_by_key(|b| (b.start, oldest_track_key(&b.rows[0])));
    let mut rows: Vec<Vec<&Strip>> = Vec::new();
    let mut busy = BTreeSet::<(i64, bool, usize, usize)>::new();
    let mut free = BTreeSet::new();
    let mut previous = HashMap::new();
    let mut by_identity = HashMap::new();
    for block in blocks {
        while let Some(&(end, includes_end, row, count)) = busy.first() {
            if (end, includes_end) > (block.start, false) {
                break;
            }
            busy.pop_first();
            free.extend(row..row + count);
        }
        let count = block.rows.len();
        let row = if count == 1 {
            let first = block.rows[0][0];
            previous
                .get(&first.lane)
                .copied()
                .filter(|r| free.contains(r))
                .or_else(|| {
                    row_identities(day, first.marks.first().copied())
                        .find_map(|key| by_identity.get(&key).copied().filter(|r| free.contains(r)))
                })
                .or_else(|| free.first().copied())
                .unwrap_or(rows.len())
        } else {
            free_run(&free, rows.len(), count)
        };
        if row + count > rows.len() {
            rows.resize_with(row + count, Vec::new);
        }
        busy.insert((block.end.0, block.end.1, row, count));
        for (i, track) in block.rows.into_iter().enumerate() {
            let r = row + i;
            free.remove(&r);
            for strip in &track {
                previous.insert(strip.lane, r);
            }
            for key in row_identities(day, track.last().and_then(|s| s.marks.last()).copied()) {
                by_identity.insert(key, r);
            }
            rows[r].extend(track);
        }
    }
    rows
}

fn free_run(free: &BTreeSet<usize>, total: usize, count: usize) -> usize {
    let mut start = total;
    let mut end = total;
    for &row in free {
        if row != end {
            start = row;
        }
        end = row + 1;
        if end - start >= count {
            return start;
        }
    }
    if end == total { start } else { total }
}

fn opener_order(tracks: &[Vec<&Strip>], parents: &HashMap<usize, usize>) -> Vec<usize> {
    let slots: HashMap<_, _> = tracks
        .iter()
        .enumerate()
        .map(|(row, track)| (track[0].lane, row))
        .collect();
    let mut descendants = vec![Vec::new(); tracks.len()];
    let mut has_parent = vec![false; tracks.len()];
    for (row, track) in tracks.iter().enumerate() {
        if let Some(&parent) = parents.get(&track[0].lane).and_then(|lane| slots.get(lane)) {
            has_parent[row] = true;
            descendants[parent].push(row);
        }
    }
    let mut order = Vec::with_capacity(tracks.len());
    let mut seen = vec![false; tracks.len()];
    let mut pending = VecDeque::new();
    for root in (0..tracks.len())
        .filter(|&row| !has_parent[row])
        .chain(0..tracks.len())
    {
        pending.push_back(root);
        while let Some(row) = pending.pop_front() {
            if !std::mem::replace(&mut seen[row], true) {
                order.push(row);
                pending.extend(&descendants[row]);
            }
        }
    }
    order
}

#[derive(PartialEq, Eq, Hash)]
enum RowIdentity<'a> {
    Page(&'a str),
    Site(String),
}

fn row_identities(
    day: &TimelineSlice,
    mark: Option<Mark>,
) -> impl Iterator<Item = RowIdentity<'_>> {
    let url = mark
        .map(|m| day.lanes[m.lane].visits[m.visit].url.as_str())
        .filter(|url| !url.is_empty());
    url.into_iter().flat_map(|url| {
        let site = ardia_state::omnibox::url::host_of(url);
        [
            Some(RowIdentity::Page(url)),
            (!site.is_empty()).then_some(RowIdentity::Site(site)),
        ]
        .into_iter()
        .flatten()
    })
}

fn pack_tracks<'a>(strips: &'a mut [Strip], day: &TimelineSlice) -> Vec<Vec<&'a Strip>> {
    strips.sort_by_key(|s| (s.start, s.order, s.lane));
    pack_sorted_tracks(strips.iter(), day)
}

fn pack_sorted_tracks<'a>(
    strips: impl IntoIterator<Item = &'a Strip>,
    day: &TimelineSlice,
) -> Vec<Vec<&'a Strip>> {
    let mut tracks: Vec<Vec<&Strip>> = Vec::new();
    let mut busy = BTreeSet::<(i64, bool, usize)>::new();
    let mut free = BTreeSet::new();
    let mut by_identity = HashMap::<RowIdentity<'_>, BTreeSet<usize>>::new();
    let mut previous = HashMap::new();
    for strip in strips {
        while let Some(&(end, includes_end, row)) = busy.first() {
            if (end, includes_end) > (strip.start, false) {
                break;
            }
            busy.pop_first();
            free.insert(row);
            let last = tracks[row].last().and_then(|s| s.marks.last()).copied();
            for key in row_identities(day, last) {
                by_identity.entry(key).or_default().insert(row);
            }
        }
        let row = previous
            .get(&strip.lane)
            .copied()
            .filter(|index| free.contains(index))
            .or_else(|| {
                row_identities(day, strip.marks.first().copied())
                    .find_map(|key| by_identity.get(&key)?.first().copied())
            })
            .or_else(|| free.first().copied());
        let row = if let Some(row) = row {
            free.remove(&row);
            let last = tracks[row].last().and_then(|s| s.marks.last()).copied();
            for key in row_identities(day, last) {
                if let Some(matches) = by_identity.get_mut(&key) {
                    matches.remove(&row);
                    if matches.is_empty() {
                        by_identity.remove(&key);
                    }
                }
            }
            row
        } else {
            tracks.push(Vec::new());
            tracks.len() - 1
        };
        busy.insert((strip.end, includes_end(strip), row));
        tracks[row].push(strip);
        previous.insert(strip.lane, row);
    }
    tracks
}
