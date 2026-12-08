use crate::ids::TabId;
use crate::model::Millis;
use crate::omnibox::bangs::{BangMatch, Bangs};
use crate::omnibox::calc::calculate;
use crate::omnibox::engines::SearchEngine;
use crate::omnibox::providers::{
    ExtensionCandidate, ExtensionOpen, ProviderSection, extension_suggestions,
    global_provider_rows, provider_scope_rows,
};
use crate::omnibox::site_search::{ScopeKind, SearchScope, scoped_search_url};
use crate::omnibox::url::{
    display_url, email_domain_url, fixup_url, host_of, preserve_chrome_scheme, same_address,
    spaced_address_guess,
};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

const DAY_MS: f64 = 86_400_000.0;
const MAX_INDEXED_SHOWN: usize = 2048;
const MAX_INDEXED_TITLE: usize = 512;
const LEADING_PAGE_ROWS: usize = 3;
const LEADING_ROWS: usize = 5;
const CURRENT_PAGE_DERANK: f64 = 80.0;
const OPEN_TAB_BONUS: f64 = 6.0;
const BOOKMARK_BONUS: f64 = 20.0;
const STRONG_MATCH: f64 = 40.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Suggestion {
    Page {
        url: String,
        title: String,
        favicon: Option<String>,
        tab_id: Option<TabId>,
        bookmarked: bool,
        visited: bool,
    },
    Search {
        query: String,
        url: String,
        engine: String,
        suggested: bool,
        bang: bool,
    },
    Calc {
        expression: String,
        value: String,
        url: String,
    },
    Action {
        id: String,
        title: String,
        hint: Option<String>,
        icon: Option<String>,
    },
    Extension {
        id: String,
        title: String,
        icon: Option<String>,
        open: ExtensionOpen,
    },
    Provider {
        provider_id: String,
        provider: String,
        title: String,
        url: String,
        subtitle: Option<String>,
        icon: Option<String>,
    },
}

impl Suggestion {
    pub fn key(&self) -> String {
        match self {
            Suggestion::Page {
                url,
                tab_id: Some(_),
                ..
            } => format!("tab:{}", page_key(url)),
            Suggestion::Page { url, .. } => format!("page:{}", with_root_slash(url)),
            Suggestion::Search { url, .. } => format!("search:{url}"),
            Suggestion::Calc { expression, .. } => format!("calc:{expression}"),
            Suggestion::Action { id, .. } => format!("action:{id}"),
            Suggestion::Extension { id, open, .. } => format!(
                "extension:{}:{id}",
                match open {
                    ExtensionOpen::Action => "action",
                    ExtensionOpen::Options => "options",
                }
            ),
            Suggestion::Provider {
                provider_id, url, ..
            } => format!("provider:{provider_id}:{}", page_key(url)),
        }
    }

    pub fn url(&self) -> Option<&str> {
        match self {
            Suggestion::Page { url, .. }
            | Suggestion::Search { url, .. }
            | Suggestion::Calc { url, .. }
            | Suggestion::Provider { url, .. } => Some(url),
            Suggestion::Action { .. } | Suggestion::Extension { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SuggestionResult {
    pub items: Vec<Suggestion>,
    pub completion: String,
    pub via: Vec<(String, SuggestionVia)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionVia {
    Literal,
    RenamedTab,
    EngineSite,
    SearchFirstInline,
    SpacedAddress,
    OpenTab,
    LeadingTab,
    MatchingTab,
}

impl SuggestionVia {
    pub fn as_str(self) -> &'static str {
        match self {
            SuggestionVia::Literal => "literal",
            SuggestionVia::RenamedTab => "renamed_tab",
            SuggestionVia::EngineSite => "engine_site",
            SuggestionVia::SearchFirstInline => "search_first_inline",
            SuggestionVia::SpacedAddress => "spaced_address",
            SuggestionVia::OpenTab => "open_tab",
            SuggestionVia::LeadingTab => "leading_tab",
            SuggestionVia::MatchingTab => "matching_tab",
        }
    }
}

impl SuggestionResult {
    pub fn via_of(&self, chosen: &Suggestion) -> Option<SuggestionVia> {
        let key = chosen.key();
        self.via
            .iter()
            .find(|(at, _)| *at == key)
            .map(|(_, via)| *via)
    }
}

fn shown_via(
    items: &[Suggestion],
    tagged: &[(Suggestion, SuggestionVia)],
) -> Vec<(String, SuggestionVia)> {
    let mut shown: Vec<(String, SuggestionVia)> = Vec::new();
    for item in items {
        if let Some((_, via)) = tagged.iter().rev().find(|(s, _)| s == item) {
            let key = item.key();
            if !shown.iter().any(|(at, _)| *at == key) {
                shown.push((key, *via));
            }
        }
    }
    shown
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandAction {
    pub id: String,
    pub title: String,
    pub keywords: Vec<String>,
    pub hint: Option<String>,
    pub icon: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct PageRow<'a> {
    pub url: &'a str,
    pub title: &'a str,
    pub favicon: Option<&'a str>,
    pub visits: u32,
    pub last_visit: Millis,
}

#[derive(Clone, Copy, Debug)]
pub struct OpenTabRow<'a> {
    pub id: &'a TabId,
    pub url: &'a str,
    pub title: &'a str,
    pub custom_title: Option<&'a str>,
    pub favicon: Option<&'a str>,
}

pub fn document_key(url: &str) -> &str {
    let doc = url.split('#').next().unwrap_or(url);
    doc.strip_suffix('/').unwrap_or(doc)
}

pub fn route_of(url: &str) -> &str {
    match url.find('#') {
        Some(at) if url[at..].starts_with("#/") || url[at..].starts_with("#!/") => &url[at..],
        _ => "",
    }
}

pub fn page_key(url: &str) -> String {
    format!("{}{}", document_key(url), route_of(url))
}

pub fn with_root_slash(url: &str) -> String {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    let after = if lower.starts_with("https://") {
        8
    } else if lower.starts_with("http://") {
        7
    } else {
        return url.to_owned();
    };
    let host_end = url[after..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| after + i);
    if url[host_end..].starts_with('/') {
        url.to_owned()
    } else {
        format!("{}/{}", &url[..host_end], &url[host_end..])
    }
}

fn clip(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn words_of(lower: &str) -> String {
    let mut out = String::with_capacity(lower.len() + 1);
    let mut gap = true;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if gap {
                out.push(' ');
            }
            out.push(c);
            gap = false;
        } else {
            gap = true;
        }
    }
    out
}

fn log_visits(visits: u32) -> f64 {
    (1.0 + f64::from(visits)).log2() * 8.0
}

#[derive(Clone, Debug)]
struct Candidate {
    url: String,
    title: String,
    favicon: Option<String>,
    visits: u32,
    visit_score: f64,
    last_visit: Millis,
    bookmarked: bool,
    key: String,
    shown: String,
    shown_lower: String,
    shown_words: String,
    shown_clipped: bool,
    title_lower: String,
    title_words: String,
    host_lower: String,
    origin: Option<String>,
    tab_id: Option<TabId>,
    fresh: bool,
    renamed: bool,
}

impl Candidate {
    fn new(url: &str, title: &str, favicon: Option<&str>) -> Self {
        let raw_shown = display_url(url);
        let shown_clipped = raw_shown.len() > MAX_INDEXED_SHOWN;
        let shown = clip(&raw_shown, MAX_INDEXED_SHOWN).to_owned();
        let shown_lower = shown.to_lowercase();
        let title_lower = clip(title, MAX_INDEXED_TITLE).to_lowercase();
        let host_lower = shown_lower
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .to_owned();
        let lower_url = url.get(..8).unwrap_or(url).to_ascii_lowercase();
        let origin =
            (lower_url.starts_with("https://") || lower_url.starts_with("http://")).then(|| {
                let after = url.find("://").map_or(0, |i| i + 3);
                let end = url[after..]
                    .find(['/', '?', '#'])
                    .map_or(url.len(), |i| after + i);
                url[..end].to_owned()
            });
        Candidate {
            url: url.to_owned(),
            title: title.to_owned(),
            favicon: favicon.map(str::to_owned),
            visits: 0,
            visit_score: 0.0,
            last_visit: 0,
            bookmarked: false,
            key: page_key(url),
            shown_words: words_of(&shown_lower),
            title_words: words_of(&title_lower),
            shown,
            shown_lower,
            shown_clipped,
            title_lower,
            host_lower,
            origin: origin.filter(|o| o.len() > o.find("://").map_or(0, |i| i + 3)),
            tab_id: None,
            fresh: false,
            renamed: false,
        }
    }

    fn row(&self, tab_id: Option<&TabId>) -> Suggestion {
        Suggestion::Page {
            url: self.url.clone(),
            title: self.title.clone(),
            favicon: self.favicon.clone(),
            tab_id: tab_id.cloned(),
            bookmarked: self.bookmarked,
            visited: self.visits > 0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SuggestionIndex {
    pages: Vec<Candidate>,
    by_key: HashMap<String, usize>,
    visits_at: HashMap<String, SavedRow>,
    marks_at: HashMap<String, SavedRow>,
}

#[derive(Clone, Debug)]
struct SavedRow {
    url: String,
    title: String,
    favicon: Option<String>,
    visits: u32,
}

impl SavedRow {
    fn of(row: &PageRow<'_>) -> Self {
        SavedRow {
            url: row.url.to_owned(),
            title: row.title.to_owned(),
            favicon: row.favicon.map(str::to_owned),
            visits: row.visits,
        }
    }
}

impl SuggestionIndex {
    pub fn build<'a>(
        history: impl IntoIterator<Item = PageRow<'a>>,
        bookmarks: impl IntoIterator<Item = PageRow<'a>>,
    ) -> Self {
        let mut index = SuggestionIndex::default();
        let marks: Vec<Candidate> = bookmarks
            .into_iter()
            .map(|b| {
                index
                    .marks_at
                    .entry(with_root_slash(b.url))
                    .or_insert_with(|| SavedRow::of(&b));
                let mut c = Candidate::new(b.url, b.title, b.favicon);
                c.bookmarked = true;
                c
            })
            .collect();
        let marked: HashMap<&str, &Candidate> = marks.iter().map(|c| (c.key.as_str(), c)).collect();
        for h in history {
            index
                .visits_at
                .entry(with_root_slash(h.url))
                .or_insert_with(|| SavedRow::of(&h));
            let mut c = Candidate::new(h.url, h.title, h.favicon);
            if index.by_key.contains_key(&c.key) {
                continue;
            }
            c.visits = h.visits;
            c.visit_score = log_visits(h.visits);
            c.last_visit = h.last_visit;
            if let Some(mark) = marked.get(c.key.as_str()) {
                c.bookmarked = true;
                if !mark.title.is_empty()
                    && mark.title_lower != c.title_lower
                    && with_root_slash(&mark.url) == with_root_slash(&c.url)
                {
                    c.title = mark.title.clone();
                    c.title_lower = format!("{}\n{}", mark.title_lower, c.title_lower);
                    c.title_words = words_of(&c.title_lower);
                }
            }
            index.by_key.insert(c.key.clone(), index.pages.len());
            index.pages.push(c);
        }
        for c in marks {
            if !index.by_key.contains_key(&c.key) {
                index.by_key.insert(c.key.clone(), index.pages.len());
                index.pages.push(c);
            }
        }
        index
    }

    pub fn hosts(&self) -> impl Iterator<Item = &str> {
        self.pages
            .iter()
            .map(|c| c.host_lower.as_str())
            .filter(|h| !h.is_empty())
    }

    pub fn len(&self) -> usize {
        self.pages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }
}

#[derive(Clone, Copy)]
pub struct SuggestOptions<'a> {
    pub limit: usize,
    pub now: Millis,
    pub engine: &'a SearchEngine,
    pub website_first: bool,
    pub remote: &'a [String],
    pub remote_sites: &'a [(String, String)],
    pub actions: &'a [CommandAction],
    pub current_tab: Option<&'a TabId>,
    pub current_url: Option<&'a str>,
    pub prevent_inline: bool,
    pub switch_to_open_tab: bool,
    pub bangs: Option<&'a Bangs>,
    pub scope: Option<&'a SearchScope>,
    pub extensions: &'a [ExtensionCandidate],
    pub providers: &'a [ProviderSection],
}

impl<'a> SuggestOptions<'a> {
    pub fn new(engine: &'a SearchEngine, now: Millis) -> Self {
        SuggestOptions {
            limit: 8,
            now,
            engine,
            website_first: true,
            remote: &[],
            remote_sites: &[],
            actions: &[],
            current_tab: None,
            current_url: None,
            prevent_inline: false,
            switch_to_open_tab: true,
            bangs: None,
            scope: None,
            extensions: &[],
            providers: &[],
        }
    }
}

struct QueryToken {
    raw: String,
    spaced: String,
    is_word: bool,
    at_least_3_chars: bool,
}

struct Query {
    q: String,
    spaced_q: String,
    q_at_least_2_chars: bool,
    tokens: Vec<QueryToken>,
    needle: String,
    word: bool,
    segment_starts: Option<[String; 2]>,
}

fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

impl Query {
    fn new(q: &str) -> Self {
        let tokens: Vec<QueryToken> = q
            .split_whitespace()
            .map(|token| QueryToken {
                raw: token.to_owned(),
                spaced: format!(" {token}"),
                is_word: is_word(token),
                at_least_3_chars: token.chars().count() >= 3,
            })
            .collect();
        let needle = tokens
            .iter()
            .max_by_key(|t| t.raw.len())
            .map(|t| t.raw.clone())
            .unwrap_or_default();
        Query {
            segment_starts: (!q.contains(['.', '/'])).then(|| [format!(".{q}"), format!("/{q}")]),
            word: is_word(q),
            q_at_least_2_chars: q.chars().count() >= 2,
            spaced_q: format!(" {q}"),
            needle,
            tokens,
            q: q.to_owned(),
        }
    }

    fn score_words(&self, c: &Candidate) -> f64 {
        let (shown, title) = (&c.shown_lower, &c.title_lower);
        if !shown.contains(&self.needle) && !title.contains(&self.needle) {
            return 0.0;
        }
        let mut s = 0.0;
        if shown.contains(char::is_whitespace) {
            if shown.starts_with(&self.q) {
                s = 100.0;
            } else if self
                .segment_starts
                .as_ref()
                .is_some_and(|[a, b]| shown.contains(a.as_str()) || shown.contains(b.as_str()))
            {
                s = 60.0;
            } else if shown.contains(&self.q) {
                s = 30.0;
            }
        }
        match title.find(&self.q) {
            Some(0) => s += 40.0,
            Some(_) => s += 20.0,
            None => {}
        }
        if s > 0.0 {
            return s;
        }
        for token in &self.tokens {
            if token.is_word && c.title_words.contains(&token.spaced) {
                s += 15.0;
            } else if token.is_word && c.shown_words.contains(&token.spaced) {
                s += 10.0;
            } else if token.at_least_3_chars
                && (title.contains(token.raw.as_str()) || shown.contains(token.raw.as_str()))
            {
                s += 5.0;
            } else {
                return 0.0;
            }
        }
        s
    }

    fn score_word(&self, c: &Candidate) -> f64 {
        let q = &self.q;
        let (si, ti) = (
            c.shown_lower.find(q.as_str()),
            c.title_lower.find(q.as_str()),
        );
        if si.is_none() && ti.is_none() {
            return 0.0;
        }
        let long = self.q_at_least_2_chars;
        let mut s = match si {
            Some(0) => 100.0,
            Some(_)
                if self.segment_starts.as_ref().is_some_and(|[a, b]| {
                    c.shown_lower.contains(a.as_str()) || c.shown_lower.contains(b.as_str())
                }) =>
            {
                60.0
            }
            Some(_) if long => 30.0,
            _ => 0.0,
        };
        match ti {
            Some(0) => s += 40.0,
            Some(_) if long => s += 20.0,
            _ if !long && self.word && c.title_words.contains(&self.spaced_q) => s += 20.0,
            _ => {}
        }
        s
    }

    fn score(&self, c: &Candidate) -> f64 {
        if self.tokens.len() == 1 {
            self.score_word(c)
        } else {
            self.score_words(c)
        }
    }
}

#[derive(Clone)]
struct Ranked<'c> {
    c: &'c Candidate,
    tab: Option<TabId>,
    m: f64,
    s: f64,
}

const TOP_RANKED_HEAP_MAX: usize = 256;

struct TopRanked<'c> {
    ranked: Ranked<'c>,
    order: usize,
}

impl PartialEq for TopRanked<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for TopRanked<'_> {}

impl PartialOrd for TopRanked<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TopRanked<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .ranked
            .s
            .total_cmp(&self.ranked.s)
            .then_with(|| self.order.cmp(&other.order))
    }
}

fn inline_match(c: &Candidate, q: &str) -> bool {
    (c.host_lower.starts_with(q) && c.origin.is_some())
        || (!c.shown_clipped
            && q.contains('/')
            && !c.shown.contains(['?', '#'])
            && c.shown_lower.starts_with(q))
}

fn inline_target(q: &str, c: &Candidate) -> (String, String) {
    let host = c
        .shown
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_owned();
    match &c.origin {
        Some(origin) if host.to_lowercase().starts_with(q) => (host, format!("{origin}/")),
        _ => (c.shown.clone(), c.url.clone()),
    }
}

fn typed_is_page(c: &Candidate, q: &str) -> bool {
    (!c.shown_clipped && q == c.shown_lower) || q == c.host_lower
}

struct Output {
    items: Vec<Suggestion>,
    seen: HashSet<String>,
    limit: usize,
}

impl Output {
    fn push(&mut self, row: Suggestion) {
        if self.items.len() >= self.limit {
            return;
        }
        if self.seen.insert(row.key()) {
            self.items.push(row);
        }
    }
}

fn dedupe_remote<'r>(remote: &'r [String], query: &str) -> Vec<&'r str> {
    let mut seen = HashSet::from([query.trim().to_lowercase()]);
    remote
        .iter()
        .map(|r| r.trim())
        .filter(|r| !r.is_empty() && seen.insert(r.to_lowercase()))
        .collect()
}

fn fuzzy_score(q: &str, tokens: &[&str], text: &str) -> f64 {
    let t = text.to_lowercase();
    if t == q {
        return 1000.0;
    }
    let words: Vec<&str> = t
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut score = if t.starts_with(q) { 200.0 } else { 0.0 };
    let plain: String = t.chars().filter(char::is_ascii_alphanumeric).collect();
    for token in tokens {
        if let Some(i) = words.iter().position(|w| w.starts_with(token)) {
            score += 60.0 + token.len() as f64 * 4.0 - i as f64 * 2.0;
        } else if token.len() >= 3 && t.contains(token) {
            score += 25.0 + token.len() as f64;
        } else if token.len() >= 2 && is_subsequence(token, &plain) {
            score += 8.0;
        } else {
            return 0.0;
        }
    }
    score - words.len() as f64
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut rest = haystack.chars();
    needle.chars().all(|n| rest.any(|h| h == n))
}

pub fn match_actions<'a>(
    query: &str,
    actions: &'a [CommandAction],
    limit: usize,
) -> Vec<(&'a CommandAction, f64, bool)> {
    let q = query
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if q.chars().count() < 2 {
        return Vec::new();
    }
    let tokens: Vec<&str> = q
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut hits: Vec<(&CommandAction, f64, bool)> = actions
        .iter()
        .filter_map(|action| {
            let names = std::iter::once(&action.title).chain(&action.keywords);
            let mut exact = false;
            let score = names
                .enumerate()
                .map(|(i, name)| {
                    exact |= name.to_lowercase() == q;
                    fuzzy_score(&q, &tokens, name) - if i > 0 { 5.0 } else { 0.0 }
                })
                .fold(f64::NEG_INFINITY, f64::max);
            (score > 0.0).then_some((action, score, exact))
        })
        .collect();
    hits.sort_by(|a, b| b.1.total_cmp(&a.1));
    hits.truncate(limit);
    hits
}

fn action_row(action: &CommandAction) -> Suggestion {
    Suggestion::Action {
        id: action.id.clone(),
        title: action.title.clone(),
        hint: action.hint.clone(),
        icon: action.icon.clone(),
    }
}

fn strip_web_scheme(query: &str) -> &str {
    let head = query.get(..8).unwrap_or(query).to_ascii_lowercase();
    let cut = if head.starts_with("https://") {
        8
    } else if head.starts_with("http://") {
        7
    } else {
        return query;
    };
    match query[cut..].chars().next() {
        Some(c) if !c.is_whitespace() => &query[cut..],
        _ => query,
    }
}

pub fn build_suggestions(
    raw: &str,
    index: &SuggestionIndex,
    tabs: &[OpenTabRow<'_>],
    options: &SuggestOptions<'_>,
) -> SuggestionResult {
    let query = raw.trim();
    let provider_scope = options
        .scope
        .is_some_and(|scope| scope.kind == ScopeKind::Provider);
    if query.is_empty() && !provider_scope {
        return SuggestionResult::default();
    }
    let mut out = Output {
        items: Vec::new(),
        seen: HashSet::new(),
        limit: options.limit,
    };
    let engine = options.engine;
    if let Some(scope) = options.scope {
        return scoped_suggestions(query, scope, index, tabs, options);
    }
    if let Some(found) = options.bangs.and_then(|b| b.find(query)) {
        return bang_suggestions(found, index, tabs, options);
    }
    if let Some(text) = query.strip_prefix('?') {
        let text = text.trim();
        if text.is_empty() {
            return SuggestionResult::default();
        }
        out.push(Suggestion::Search {
            query: text.to_owned(),
            url: engine.search_url(text),
            engine: engine.name.clone(),
            suggested: false,
            bang: false,
        });
        for remote in dedupe_remote(options.remote, text).into_iter().take(4) {
            out.push(Suggestion::Search {
                query: remote.to_owned(),
                url: engine.search_url(remote),
                engine: engine.name.clone(),
                suggested: true,
                bang: false,
            });
        }
        return SuggestionResult {
            items: out.items,
            completion: String::new(),
            via: Vec::new(),
        };
    }
    let bare = strip_web_scheme(query);
    let q = bare.to_lowercase();
    let parsed = Query::new(&q);
    let one_word = parsed.tokens.len() == 1;
    let no_inline = options.prevent_inline
        || (one_word && raw.len() != query.len() && raw.ends_with(char::is_whitespace));
    let completes = one_word && !no_inline;
    let current_key = options.current_url.map(page_key);

    let mut tab_of: HashMap<String, TabId> = HashMap::new();
    let mut page_tabs: Vec<(usize, TabId)> = Vec::new();
    let mut extra: Vec<Candidate> = Vec::new();
    for tab in tabs
        .iter()
        .filter(|t| !t.url.is_empty() && Some(t.id) != options.current_tab)
    {
        let key = page_key(tab.url);
        let renamed = tab.custom_title.filter(|t| !t.is_empty());
        if tab_of.contains_key(&key) && renamed.is_none() {
            continue;
        }
        tab_of.insert(key.clone(), tab.id.clone());
        if let Some(&at) = index.by_key.get(&key)
            && renamed.is_none()
        {
            page_tabs.push((at, tab.id.clone()));
            continue;
        }
        let mut c = Candidate::new(tab.url, renamed.unwrap_or(tab.title), tab.favicon);
        if let Some(name) = renamed {
            c.title_lower = format!("{}\n{}", name.to_lowercase(), tab.title.to_lowercase());
            c.title_words = words_of(&c.title_lower);
            c.renamed = true;
            if let Some(&at) = index.by_key.get(&key) {
                let listed = &index.pages[at];
                c.visits = listed.visits;
                c.visit_score = listed.visit_score;
                c.last_visit = listed.last_visit;
                c.bookmarked = listed.bookmarked;
            }
        }
        c.tab_id = Some(tab.id.clone());
        c.fresh = true;
        extra.push(c);
    }
    page_tabs.sort_unstable_by_key(|(at, _)| *at);
    let renamed_keys: HashSet<&str> = extra
        .iter()
        .filter(|c| c.renamed)
        .map(|c| c.key.as_str())
        .collect();

    let keep = options.limit.saturating_add(1);
    let use_heap = keep <= TOP_RANKED_HEAP_MAX;
    let mut ranked_heap: BinaryHeap<TopRanked<'_>> = if use_heap {
        BinaryHeap::with_capacity(keep)
    } else {
        BinaryHeap::new()
    };
    let mut ranked_all: Vec<TopRanked<'_>> = Vec::new();
    let mut tab_rows: Vec<Ranked<'_>> = Vec::new();
    let mut inline: Option<Ranked<'_>> = None;
    let mut order = 0usize;
    let has_renamed = !renamed_keys.is_empty();
    let mut page_tab_cursor = 0usize;
    let page_tabs_len = page_tabs.len();
    for (page_idx, listed, c) in index
        .pages
        .iter()
        .enumerate()
        .map(|(i, c)| (i, true, c))
        .chain(extra.iter().map(|c| (usize::MAX, false, c)))
    {
        if listed && has_renamed && renamed_keys.contains(c.key.as_str()) {
            continue;
        }
        let m = parsed.score(c);
        if m <= 0.0 {
            continue;
        }
        let derank = if current_key.as_deref() == Some(c.key.as_str()) {
            CURRENT_PAGE_DERANK
        } else {
            0.0
        };
        let last = if c.fresh { options.now } else { c.last_visit };
        let age = if last > 0 {
            ((options.now - last) as f64 / DAY_MS).clamp(0.0, 30.0)
        } else {
            10.0
        };
        let tab_ref = if listed {
            while page_tab_cursor < page_tabs_len && page_tabs[page_tab_cursor].0 < page_idx {
                page_tab_cursor += 1;
            }
            if page_tab_cursor < page_tabs_len && page_tabs[page_tab_cursor].0 == page_idx {
                Some(&page_tabs[page_tab_cursor].1)
            } else {
                None
            }
        } else {
            c.tab_id.as_ref()
        };
        let s = m + c.visit_score - age
            + if c.bookmarked { BOOKMARK_BONUS } else { 0.0 }
            + if tab_ref.is_some() {
                OPEN_TAB_BONUS
            } else {
                0.0
            }
            - derank;
        if completes
            && c.visits > 0
            && inline.as_ref().is_none_or(|i| s > i.s)
            && inline_match(c, &q)
        {
            inline = Some(Ranked {
                c,
                tab: tab_ref.cloned(),
                m,
                s,
            });
        }
        if let Some(tab) = tab_ref {
            tab_rows.push(Ranked {
                c,
                tab: Some(tab.clone()),
                m,
                s,
            });
        }
        if use_heap {
            if ranked_heap.len() < keep {
                ranked_heap.push(TopRanked {
                    ranked: Ranked {
                        c,
                        tab: tab_ref.cloned(),
                        m,
                        s,
                    },
                    order,
                });
            } else if ranked_heap
                .peek()
                .is_some_and(|worst| worst.ranked.s.total_cmp(&s).is_lt())
                && let Some(mut worst) = ranked_heap.peek_mut()
            {
                *worst = TopRanked {
                    ranked: Ranked {
                        c,
                        tab: tab_ref.cloned(),
                        m,
                        s,
                    },
                    order,
                };
            }
        } else {
            ranked_all.push(TopRanked {
                ranked: Ranked {
                    c,
                    tab: tab_ref.cloned(),
                    m,
                    s,
                },
                order,
            });
        }
        order += 1;
    }
    let ranked: Vec<Ranked<'_>> = if use_heap {
        ranked_heap
            .into_sorted_vec()
            .into_iter()
            .map(|t| t.ranked)
            .collect()
    } else {
        if keep < ranked_all.len() {
            ranked_all.select_nth_unstable(keep);
            ranked_all.truncate(keep);
        }
        ranked_all.sort_unstable();
        ranked_all.into_iter().map(|t| t.ranked).collect()
    };
    tab_rows.sort_by(|a, b| b.m.total_cmp(&a.m).then(b.s.total_cmp(&a.s)));

    let typed = fixup_url(query)
        .map(|url| preserve_chrome_scheme(query, url))
        .or_else(|| email_domain_url(query));
    let guessed = if typed.is_none() {
        spaced_address_guess(query)
    } else {
        None
    };
    let search = Suggestion::Search {
        query: query.to_owned(),
        url: engine.search_url(query),
        engine: engine.name.clone(),
        suggested: false,
        bang: false,
    };
    let calc = calculate(query);
    let action_hits = match_actions(
        query,
        options.actions,
        if query.chars().count() >= 4 { 4 } else { 2 },
    );
    let action_hits: Vec<_> = action_hits
        .into_iter()
        .filter(|(_, score, exact)| *exact || *score >= 50.0)
        .collect();
    let target = inline.as_ref().map(|i| inline_target(&q, i.c));
    let completion: String = target
        .as_ref()
        .map(|(text, _)| text.chars().skip(bare.chars().count()).collect())
        .unwrap_or_default();

    let open_tab_at = |url: &str| -> Option<Suggestion> {
        if !options.switch_to_open_tab {
            return None;
        }
        let tab = tab_of.get(&page_key(&with_root_slash(url)))?;
        let shown = tabs.iter().find(|t| *t.id == *tab)?;
        Some(Suggestion::Page {
            url: with_root_slash(url),
            title: shown
                .custom_title
                .filter(|t| !t.is_empty())
                .unwrap_or(shown.title)
                .to_owned(),
            favicon: shown.favicon.map(str::to_owned),
            tab_id: Some(tab.clone()),
            bookmarked: false,
            visited: false,
        })
    };
    let known = |url: &str| -> Option<(Suggestion, bool)> {
        let c = &index.pages[*index.by_key.get(&page_key(url))?];
        let opened = with_root_slash(url);
        if with_root_slash(&c.url) == opened {
            return Some((c.row(None), false));
        }
        let visit = index.visits_at.get(&opened);
        let mark = index.marks_at.get(&opened);
        let (title, favicon) = match visit.or(mark) {
            Some(saved) => (saved.title.clone(), saved.favicon.clone()),
            None => (c.title.clone(), c.favicon.clone()),
        };
        let row = Suggestion::Page {
            url: visit.map_or(opened, |v| v.url.clone()),
            title,
            favicon,
            tab_id: None,
            bookmarked: mark.is_some(),
            visited: visit.is_some_and(|v| v.visits > 0),
        };
        Some((row, true))
    };
    let literal = |is: bool| is.then_some(SuggestionVia::Literal);
    let mut tagged: Vec<(Suggestion, SuggestionVia)> = Vec::new();
    let mut tag = |row: Suggestion, via: Option<SuggestionVia>| {
        if let Some(via) = via {
            tagged.push((row.clone(), via));
        }
        row
    };
    let renamed_tab = |c: &Candidate| c.renamed.then_some(SuggestionVia::RenamedTab);

    let tabs_lead = options.switch_to_open_tab && options.website_first && guessed.is_none();
    let tab_leads = tab_rows
        .first()
        .filter(|t| tabs_lead && t.m >= STRONG_MATCH && (!no_inline || typed_is_page(t.c, &q)));
    let site_tab = match &target {
        Some((_, root)) if tabs_lead && !completion.is_empty() => tab_rows.iter().find(|t| {
            t.m >= STRONG_MATCH
                && t.c
                    .origin
                    .as_ref()
                    .is_some_and(|origin| format!("{origin}/").eq_ignore_ascii_case(root))
        }),
        _ => None,
    };
    let matching_tab = |t: &Ranked<'_>| t.c.row(t.tab.as_ref());

    let (extension_rows, extension_exact) =
        extension_suggestions(query, options.extensions, EXTENSION_ROWS);
    let first = if let Some((action, _, true)) = action_hits.first() {
        action_row(action)
    } else if let (Some((_, url)), false) = (&target, completion.is_empty()) {
        let (row, is_literal) = known(url).unwrap_or_else(|| {
            let row = Suggestion::Page {
                url: url.clone(),
                title: String::new(),
                favicon: inline.as_ref().and_then(|i| i.c.favicon.clone()),
                tab_id: None,
                bookmarked: false,
                visited: false,
            };
            (row, false)
        });
        let row = tag(row, literal(is_literal));
        tag(
            row,
            (!options.website_first).then_some(SuggestionVia::SearchFirstInline),
        )
    } else if let Some(url) = &typed {
        match known(url) {
            Some((row, is_literal)) => tag(row, literal(is_literal)),
            None => Suggestion::Page {
                url: url.clone(),
                title: String::new(),
                favicon: None,
                tab_id: None,
                bookmarked: false,
                visited: false,
            },
        }
    } else if let Some(row) = extension_rows.first().filter(|_| extension_exact) {
        row.clone()
    } else if let Some(best) = ranked.iter().find(|b| !b.c.fresh).filter(|b| {
        guessed.is_none()
            && options.website_first
            && b.m >= STRONG_MATCH
            && (!no_inline || typed_is_page(b.c, &q))
    }) {
        tag(best.c.row(None), renamed_tab(best.c))
    } else {
        search.clone()
    };
    out.push(first);
    let preferred_tab = if let Some((_, url)) = target.as_ref().filter(|_| !completion.is_empty()) {
        open_tab_at(url)
            .map(|row| (row, SuggestionVia::OpenTab))
            .or_else(|| site_tab.map(|t| (matching_tab(t), SuggestionVia::MatchingTab)))
    } else if let Some(url) = &typed {
        open_tab_at(url).map(|row| (row, SuggestionVia::OpenTab))
    } else {
        tab_leads.map(|t| (matching_tab(t), SuggestionVia::MatchingTab))
    };
    if let Some((row, via)) = preferred_tab {
        out.push(tag(row, Some(via)));
    }
    out.push(search);
    let mut guess_row = None;
    if let Some(guess) = &guessed {
        let row = tabs
            .iter()
            .find(|t| Some(t.id) != options.current_tab && same_address(t.url, guess))
            .map(|t| Suggestion::Page {
                url: t.url.to_owned(),
                title: t.custom_title.unwrap_or(t.title).to_owned(),
                favicon: t.favicon.map(str::to_owned),
                tab_id: Some(t.id.clone()),
                bookmarked: false,
                visited: false,
            })
            .or_else(|| known(guess).map(|(row, is_literal)| tag(row, literal(is_literal))))
            .unwrap_or(Suggestion::Page {
                url: guess.clone(),
                title: String::new(),
                favicon: None,
                tab_id: None,
                bookmarked: false,
                visited: false,
            });
        guess_row = Some(row.clone());
        out.push(row);
    }
    if let Some(calc) = calc {
        out.push(Suggestion::Calc {
            url: engine.search_url(&calc.expression),
            expression: calc.expression,
            value: calc.display,
        });
    }
    for (action, _, _) in &action_hits {
        out.push(action_row(action));
    }
    for row in &extension_rows {
        out.push(row.clone());
    }
    let listed: Vec<&Ranked<'_>> = ranked
        .iter()
        .filter(|r| guessed.as_ref().is_none_or(|g| !same_address(&r.c.url, g)))
        .collect();
    let mut lead: Vec<&Ranked<'_>> = Vec::new();
    for r in &listed {
        if lead.len() >= LEADING_PAGE_ROWS {
            break;
        }
        if !lead.iter().any(|l| l.c.key == r.c.key) {
            lead.push(r);
        }
    }
    let bar = if lead.len() == LEADING_PAGE_ROWS {
        lead[LEADING_PAGE_ROWS - 1].m
    } else {
        0.0
    };
    for t in tab_rows.iter().take(LEADING_ROWS) {
        if lead.len() >= LEADING_ROWS {
            break;
        }
        if t.m >= bar && !lead.iter().any(|l| l.c.key == t.c.key) {
            lead.push(t);
        }
    }
    for (at, r) in lead.iter().enumerate() {
        let via = if at < 3 {
            renamed_tab(r.c)
        } else {
            Some(SuggestionVia::LeadingTab)
        };
        out.push(tag(r.c.row(r.tab.as_ref()), via));
    }
    for (url, title) in options
        .remote_sites
        .iter()
        .take(2)
        .filter(|(url, _)| guessed.as_ref().is_none_or(|g| !same_address(url, g)))
    {
        let row = match known(url) {
            Some((row, is_literal)) => tag(row, literal(is_literal)),
            None => tag(
                Suggestion::Page {
                    url: url.clone(),
                    title: title.clone(),
                    favicon: None,
                    tab_id: None,
                    bookmarked: false,
                    visited: false,
                },
                Some(SuggestionVia::EngineSite),
            ),
        };
        out.push(row);
    }
    let provider_at = out.items.len();
    for remote in dedupe_remote(options.remote, query).into_iter().take(4) {
        out.push(Suggestion::Search {
            query: remote.to_owned(),
            url: engine.search_url(remote),
            engine: engine.name.clone(),
            suggested: true,
            bang: false,
        });
    }
    let trailing: Vec<Suggestion> = listed
        .iter()
        .filter(|r| !lead.iter().any(|l| l.c.key == r.c.key))
        .map(|r| tag(r.c.row(r.tab.as_ref()), renamed_tab(r.c)))
        .collect();
    let provider_rows = if options.providers.is_empty() {
        Vec::new()
    } else {
        let mut shown = out.items.clone();
        shown.extend(
            trailing
                .iter()
                .filter(|r| {
                    matches!(
                        r,
                        Suggestion::Page {
                            tab_id: Some(_),
                            ..
                        }
                    )
                })
                .cloned(),
        );
        global_provider_rows(options.providers, &shown)
    };
    let offered: Vec<String> = provider_rows
        .iter()
        .filter_map(|r| r.url().map(page_key))
        .collect();
    for row in trailing {
        let tab = matches!(
            row,
            Suggestion::Page {
                tab_id: Some(_),
                ..
            }
        );
        if tab || row.url().is_none_or(|u| !offered.contains(&page_key(u))) {
            out.push(row);
        }
    }
    let mut items = out.items;
    if !provider_rows.is_empty() {
        let at = provider_at.min(items.len());
        items.splice(at..at, provider_rows);
    }
    if let Some(row) = guess_row.filter(|row| items.contains(row)) {
        tagged.push((row, SuggestionVia::SpacedAddress));
    }
    if let Some(first) = items.first().filter(|first| {
        tagged
            .iter()
            .any(|(row, via)| *via == SuggestionVia::MatchingTab && row == *first)
    }) {
        tagged.push((first.clone(), SuggestionVia::MatchingTab));
    }
    let via = shown_via(&items, &tagged);
    SuggestionResult {
        items,
        completion,
        via,
    }
}

const SCOPED_PAGE_ROWS: usize = 4;
const EXTENSION_ROWS: usize = 2;
const SCOPED_SEARCH_POOL: usize = 64;

fn scoped_suggestions(
    query: &str,
    scope: &SearchScope,
    index: &SuggestionIndex,
    tabs: &[OpenTabRow<'_>],
    options: &SuggestOptions<'_>,
) -> SuggestionResult {
    if scope.kind == ScopeKind::Provider {
        return SuggestionResult {
            items: provider_scope_rows(
                query,
                scope.provider_id.as_deref().unwrap_or(""),
                &scope.name,
                (!scope.url.is_empty()).then_some(scope.url.as_str()),
                options.providers,
                options.limit,
            ),
            completion: String::new(),
            via: Vec::new(),
        };
    }
    let mut out = Output {
        items: Vec::new(),
        seen: HashSet::new(),
        limit: options.limit,
    };
    out.push(Suggestion::Search {
        query: query.to_owned(),
        url: scoped_search_url(scope, query, options.engine),
        engine: scope.name.clone(),
        suggested: false,
        bang: false,
    });
    let unscoped = SuggestOptions {
        bangs: None,
        scope: None,
        remote: &[],
        remote_sites: &[],
        actions: &[],
        prevent_inline: true,
        limit: SCOPED_SEARCH_POOL,
        ..*options
    };
    let suffix = format!(".{}", scope.host);
    let pages = build_suggestions(query, index, tabs, &unscoped);
    for row in pages
        .items
        .into_iter()
        .filter(|row| match row {
            Suggestion::Page { url, .. } => {
                let host = host_of(url);
                host == scope.host || host.ends_with(&suffix)
            }
            _ => false,
        })
        .take(SCOPED_PAGE_ROWS)
    {
        out.push(row);
    }
    SuggestionResult {
        items: out.items,
        completion: String::new(),
        via: Vec::new(),
    }
}

fn bang_suggestions(
    found: BangMatch,
    index: &SuggestionIndex,
    tabs: &[OpenTabRow<'_>],
    options: &SuggestOptions<'_>,
) -> SuggestionResult {
    let mut out = Output {
        items: Vec::new(),
        seen: HashSet::new(),
        limit: options.limit,
    };
    if found.query.is_empty() {
        out.push(Suggestion::Page {
            url: found.bang.home.clone(),
            title: found.bang.name,
            favicon: None,
            tab_id: None,
            bookmarked: false,
            visited: false,
        });
        return SuggestionResult {
            items: out.items,
            completion: String::new(),
            via: Vec::new(),
        };
    }
    out.push(Suggestion::Search {
        query: found.query.clone(),
        url: found.url.clone(),
        engine: found.bang.name.clone(),
        suggested: false,
        bang: true,
    });
    let site = host_of(&found.bang.home);
    let scoped = SuggestOptions {
        bangs: None,
        remote: &[],
        remote_sites: &[],
        actions: &[],
        ..*options
    };
    let pages = build_suggestions(&found.query, index, tabs, &scoped);
    for row in pages.items {
        if let Suggestion::Page { url, .. } = &row {
            let host = host_of(url);
            if host == site || host.ends_with(&format!(".{site}")) {
                out.push(row);
            }
        }
    }
    SuggestionResult {
        items: out.items,
        completion: String::new(),
        via: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::omnibox::engines::built_in_engines;

    const NOW: Millis = 1_795_656_501_578;

    fn history() -> Vec<PageRow<'static>> {
        vec![
            PageRow {
                url: "https://github.com/ardia-browser/ardia",
                title: "Ardia on GitHub",
                favicon: None,
                visits: 40,
                last_visit: NOW - 1000,
            },
            PageRow {
                url: "https://github.com/",
                title: "GitHub",
                favicon: None,
                visits: 90,
                last_visit: NOW - 5000,
            },
            PageRow {
                url: "https://gist.github.com/x",
                title: "A gist",
                favicon: None,
                visits: 2,
                last_visit: NOW - 30 * 86_400_000,
            },
            PageRow {
                url: "https://docs.rs/serde",
                title: "serde - Rust",
                favicon: None,
                visits: 5,
                last_visit: NOW - 86_400_000,
            },
            PageRow {
                url: "https://news.ycombinator.com/",
                title: "Hacker News",
                favicon: None,
                visits: 12,
                last_visit: NOW - 3 * 86_400_000,
            },
        ]
    }

    fn bookmarks() -> Vec<PageRow<'static>> {
        vec![
            PageRow {
                url: "https://docs.rs/serde",
                title: "Serde docs",
                favicon: None,
                visits: 0,
                last_visit: 0,
            },
            PageRow {
                url: "https://rust-lang.org/",
                title: "Rust",
                favicon: None,
                visits: 0,
                last_visit: 0,
            },
        ]
    }

    fn suggest(text: &str, tabs: &[OpenTabRow<'_>]) -> SuggestionResult {
        let index = SuggestionIndex::build(history(), bookmarks());
        let engines = built_in_engines();
        build_suggestions(text, &index, tabs, &SuggestOptions::new(&engines[0], NOW))
    }

    #[test]
    fn typing_a_host_prefix_completes_inline_to_the_most_visited_origin() {
        let result = suggest("git", &[]);
        assert_eq!(result.completion, "hub.com");
        assert!(
            matches!(&result.items[0], Suggestion::Page { url, .. } if url == "https://github.com/")
        );
        assert!(matches!(&result.items[1], Suggestion::Search { query, .. } if query == "git"));
        assert!(result.items.len() <= 8);
    }

    #[test]
    fn a_trailing_space_stops_inline_completion() {
        let result = suggest("git ", &[]);
        assert_eq!(result.completion, "");
    }

    #[test]
    fn open_tabs_offer_switch_to_tab_rows() {
        let tab = TabId::new("tab-1");
        let tabs = [OpenTabRow {
            id: &tab,
            url: "https://news.ycombinator.com/",
            title: "HN",
            custom_title: None,
            favicon: None,
        }];
        let result = suggest("hacker", &tabs);
        assert!(
            result
                .items
                .iter()
                .any(|s| matches!(s, Suggestion::Page { tab_id: Some(id), .. } if id == &tab)),
            "{:?}",
            result.items
        );
    }

    #[test]
    fn a_matching_open_tab_follows_the_completed_site() {
        let tab = TabId::new("tab-gh");
        let tabs = [OpenTabRow {
            id: &tab,
            url: "https://github.com/notifications",
            title: "Notifications",
            custom_title: None,
            favicon: None,
        }];
        let result = suggest("git", &tabs);
        assert!(
            matches!(&result.items[0], Suggestion::Page { url, tab_id: None, .. } if url == "https://github.com/"),
            "{:?}",
            result.items
        );
        assert_eq!(
            result.via_of(&result.items[1]),
            Some(SuggestionVia::MatchingTab)
        );
        assert!(
            matches!(&result.items[1], Suggestion::Page { tab_id: Some(id), .. } if id == &tab)
        );
        assert_eq!(result.completion, "hub.com");
        for query in ["github.com/notifications", "notifications", "git "] {
            let result = suggest(query, &tabs);
            assert!(
                !matches!(
                    &result.items[0],
                    Suggestion::Page {
                        tab_id: Some(_),
                        ..
                    }
                ),
                "{query}: {:?}",
                result.items
            );
            assert!(
                result.items.iter().any(
                    |row| matches!(row, Suggestion::Page { tab_id: Some(id), .. } if id == &tab)
                )
            );
        }
    }

    #[test]
    fn renamed_tabs_match_their_new_name() {
        let tab = TabId::new("tab-2");
        let tabs = [OpenTabRow {
            id: &tab,
            url: "https://docs.rs/serde",
            title: "serde - Rust",
            custom_title: Some("Work Notes"),
            favicon: None,
        }];
        let result = suggest("work notes", &tabs);
        assert!(result.items.iter().any(|s| matches!(s, Suggestion::Page { title, tab_id: Some(_), .. } if title == "Work Notes")), "{:?}", result.items);
    }

    #[test]
    fn rows_say_why_they_were_offered_as_the_old_suggester_did() {
        let tab = TabId::new("tab-2");
        let tabs = [OpenTabRow {
            id: &tab,
            url: "https://docs.rs/serde",
            title: "serde - Rust",
            custom_title: Some("Work Notes"),
            favicon: None,
        }];
        let result = suggest("work notes", &tabs);
        let renamed = result
            .items
            .iter()
            .find(|s| matches!(s, Suggestion::Page { title, .. } if title == "Work Notes"))
            .expect("renamed row");
        assert_eq!(result.via_of(renamed), Some(SuggestionVia::RenamedTab));
        let search = result
            .items
            .iter()
            .find(|s| matches!(s, Suggestion::Search { .. }))
            .expect("search row");
        assert_eq!(result.via_of(search), None);
        let plain = suggest("git", &[]);
        assert_eq!(plain.via_of(&plain.items[0]), None);
        let index = SuggestionIndex::build(history(), bookmarks());
        let engines = built_in_engines();
        let mut options = SuggestOptions::new(&engines[0], NOW);
        options.website_first = false;
        let search_first = build_suggestions("git", &index, &[], &options);
        assert_eq!(
            search_first.via_of(&search_first.items[0]),
            Some(SuggestionVia::SearchFirstInline)
        );
    }

    #[test]
    fn bookmarks_merge_into_history_and_get_a_boost() {
        let index = SuggestionIndex::build(history(), bookmarks());
        assert_eq!(index.len(), 6);
        let result = suggest("serde", &[]);
        assert!(result.items.iter().any(|s| matches!(s, Suggestion::Page { url, bookmarked: true, .. } if url == "https://docs.rs/serde")));
    }

    #[test]
    fn urls_math_and_search_only_mode() {
        let typed = suggest("example.org/path", &[]);
        assert!(
            matches!(&typed.items[0], Suggestion::Page { url, .. } if url == "https://example.org/path")
        );
        let math = suggest("2+2", &[]);
        assert!(
            math.items
                .iter()
                .any(|s| matches!(s, Suggestion::Calc { value, .. } if value == "4"))
        );
        let search_only = suggest("?github", &[]);
        assert_eq!(search_only.items.len(), 1);
        assert!(
            matches!(&search_only.items[0], Suggestion::Search { query, .. } if query == "github")
        );
        assert_eq!(suggest("   ", &[]), SuggestionResult::default());
    }

    #[test]
    fn remote_queries_are_deduplicated_and_capped() {
        let index = SuggestionIndex::build(history(), bookmarks());
        let engines = built_in_engines();
        let remote: Vec<String> = [
            "rust",
            "Rust",
            "rust lang",
            "rust book",
            "rust analyzer",
            "rust std",
            "rusty",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let mut options = SuggestOptions::new(&engines[0], NOW);
        options.remote = &remote;
        let result = build_suggestions("rust", &index, &[], &options);
        let suggested = result
            .items
            .iter()
            .filter(|s| {
                matches!(
                    s,
                    Suggestion::Search {
                        suggested: true,
                        ..
                    }
                )
            })
            .count();
        assert!(suggested <= 4);
        assert!(result.items.iter().all(|s| !matches!(s, Suggestion::Search { query, suggested: true, .. } if query.eq_ignore_ascii_case("rust"))));
    }

    #[test]
    fn commands_match_by_fuzzy_title_and_keywords() {
        let actions = vec![
            CommandAction {
                id: "newTab".into(),
                title: "New Tab".into(),
                keywords: vec![],
                hint: Some("⌘T".into()),
                icon: None,
            },
            CommandAction {
                id: "reopenClosedTab".into(),
                title: "Reopen Closed Tab".into(),
                keywords: vec!["undo close".into()],
                hint: None,
                icon: None,
            },
        ];
        let hits = match_actions("new tab", &actions, 3);
        assert_eq!(hits[0].0.id, "newTab");
        assert!(hits[0].2);
        assert_eq!(
            match_actions("undo", &actions, 3)[0].0.id,
            "reopenClosedTab"
        );
        assert!(match_actions("n", &actions, 3).is_empty());
        let index = SuggestionIndex::build(history(), bookmarks());
        let engines = built_in_engines();
        let mut options = SuggestOptions::new(&engines[0], NOW);
        options.actions = &actions;
        let result = build_suggestions("new tab", &index, &[], &options);
        assert!(matches!(&result.items[0], Suggestion::Action { id, .. } if id == "newTab"));
    }

    #[test]
    fn bangs_scope_suggestions_to_their_site() {
        let index = SuggestionIndex::build(history(), bookmarks());
        let engines = built_in_engines();
        let mut options = SuggestOptions::new(&engines[0], NOW);
        options.bangs = Some(Bangs::bundled());
        let result = build_suggestions("!gh ardia", &index, &[], &options);
        assert!(matches!(
            &result.items[0],
            Suggestion::Search { bang: true, .. }
        ));
        assert!(result.items.iter().skip(1).all(
            |s| matches!(s, Suggestion::Page { url, .. } if host_of(url).ends_with("github.com"))
        ));
        let home = build_suggestions("!gh", &index, &[], &options);
        assert!(
            matches!(&home.items[0], Suggestion::Page { url, .. } if url.starts_with("https://github.com"))
        );
    }

    fn email_rows(
        text: &str,
        history: Vec<PageRow<'_>>,
        tabs: &[OpenTabRow<'_>],
        prevent_inline: bool,
        website_first: bool,
    ) -> SuggestionResult {
        let index = SuggestionIndex::build(history, Vec::new());
        let engines = built_in_engines();
        let mut options = SuggestOptions::new(&engines[0], NOW);
        options.prevent_inline = prevent_inline;
        options.website_first = website_first;
        build_suggestions(text, &index, tabs, &options)
    }

    fn searches_for(row: &Suggestion, text: &str) -> bool {
        matches!(row, Suggestion::Search { query, url, suggested: false, bang: false, .. }
            if query == text && url.contains(&crate::omnibox::url::encode_uri_component(text)))
    }

    #[test]
    fn a_custom_domain_email_leads_with_its_site_then_searches_the_email() {
        for prevent_inline in [false, true] {
            for website_first in [true, false] {
                let result = email_rows(
                    "haroon@jamil.no",
                    history(),
                    &[],
                    prevent_inline,
                    website_first,
                );
                assert_eq!(
                    result.items[0],
                    Suggestion::Page {
                        url: "https://jamil.no".into(),
                        title: String::new(),
                        favicon: None,
                        tab_id: None,
                        bookmarked: false,
                        visited: false,
                    },
                    "prevent_inline {prevent_inline}, website_first {website_first}"
                );
                assert!(
                    searches_for(&result.items[1], "haroon@jamil.no"),
                    "{:?}",
                    result.items
                );
                assert_eq!(result.completion, "");
            }
        }
        let shouted = email_rows("  Haroon@Jamil.NO ", history(), &[], true, true);
        assert!(
            matches!(&shouted.items[0], Suggestion::Page { url, .. } if url == "https://jamil.no")
        );
        assert!(searches_for(&shouted.items[1], "Haroon@Jamil.NO"));
    }

    #[test]
    fn a_custom_domain_email_reuses_a_visited_site_and_an_open_tab() {
        let visited = vec![PageRow {
            url: "https://jamil.no/",
            title: "Jamil",
            favicon: Some("https://jamil.no/favicon.ico"),
            visits: 3,
            last_visit: NOW - 1000,
        }];
        let result = email_rows("haroon@jamil.no", visited, &[], true, true);
        assert!(
            matches!(&result.items[0], Suggestion::Page { url, title, favicon: Some(_), visited: true, tab_id: None, .. }
                if url == "https://jamil.no/" && title == "Jamil"),
            "{:?}",
            result.items
        );
        assert!(searches_for(&result.items[1], "haroon@jamil.no"));

        let tab = TabId::new("tab-jamil");
        let tabs = [OpenTabRow {
            id: &tab,
            url: "https://jamil.no/",
            title: "Jamil",
            custom_title: None,
            favicon: None,
        }];
        let switched = email_rows("haroon@jamil.no", history(), &tabs, true, true);
        assert!(
            matches!(&switched.items[0], Suggestion::Page { tab_id: None, url, .. }
                if url == "https://jamil.no"),
            "{:?}",
            switched.items
        );
        assert!(
            matches!(&switched.items[1], Suggestion::Page { tab_id: Some(id), url, .. }
                if id == &tab && url == "https://jamil.no/"),
            "{:?}",
            switched.items
        );
        assert_eq!(
            switched.via_of(&switched.items[1]),
            Some(SuggestionVia::OpenTab)
        );
        assert!(searches_for(&switched.items[2], "haroon@jamil.no"));
    }

    #[test]
    fn an_idn_email_finds_its_punycode_tab_and_history() {
        let visited = vec![PageRow {
            url: "https://xn--mnchen-3ya.de/",
            title: "München",
            favicon: Some("https://xn--mnchen-3ya.de/favicon.ico"),
            visits: 2,
            last_visit: NOW - 1000,
        }];
        let result = email_rows("haroon@münchen.de", visited, &[], true, true);
        assert!(
            matches!(&result.items[0], Suggestion::Page { url, title, visited: true, tab_id: None, .. }
                if url == "https://xn--mnchen-3ya.de/" && title == "München"),
            "{:?}",
            result.items
        );
        assert!(searches_for(&result.items[1], "haroon@münchen.de"));

        let tab = TabId::new("tab-munchen");
        let tabs = [OpenTabRow {
            id: &tab,
            url: "https://xn--mnchen-3ya.de/",
            title: "München",
            custom_title: None,
            favicon: None,
        }];
        let switched = email_rows("haroon@MÜNCHEN.de", history(), &tabs, true, true);
        assert!(
            matches!(&switched.items[0], Suggestion::Page { tab_id: None, url, .. }
                if url == "https://xn--mnchen-3ya.de"),
            "{:?}",
            switched.items
        );
        assert!(
            matches!(&switched.items[1], Suggestion::Page { tab_id: Some(id), .. } if id == &tab),
            "{:?}",
            switched.items
        );
        assert_eq!(
            switched.via_of(&switched.items[1]),
            Some(SuggestionVia::OpenTab)
        );
        assert!(searches_for(&switched.items[2], "haroon@MÜNCHEN.de"));

        let fullwidth = email_rows("haroon@ｇｍａｉｌ.com", history(), &[], true, true);
        assert!(searches_for(&fullwidth.items[0], "haroon@ｇｍａｉｌ.com"));
    }

    #[test]
    fn webmail_and_malformed_emails_lead_with_search() {
        for text in [
            "haroon@gmail.com",
            "foo@icloud.com",
            "a@proton.me",
            "haroon@localhost",
            "haroon@foo.local",
            "user:pass@jamil.no",
            "haroon@jamil.no/path",
        ] {
            let result = email_rows(text, history(), &[], true, true);
            assert!(
                result
                    .items
                    .iter()
                    .all(|row| !matches!(row, Suggestion::Page { url, .. } if url.contains("jamil.no") || url.contains("gmail.com") || url.contains("icloud.com") || url.contains("proton.me"))),
                "{text}: {:?}",
                result.items
            );
            assert!(
                searches_for(&result.items[0], text),
                "{text}: {:?}",
                result.items
            );
        }
    }

    #[test]
    fn keys_normalize_root_slashes_and_routes() {
        assert_eq!(with_root_slash("https://a.com"), "https://a.com/");
        assert_eq!(with_root_slash("https://a.com?x"), "https://a.com/?x");
        assert_eq!(with_root_slash("ftp://a"), "ftp://a");
        assert_eq!(
            page_key("https://a.com/x/#/route"),
            "https://a.com/x#/route"
        );
        assert_eq!(page_key("https://a.com/x#frag"), "https://a.com/x");
        assert_eq!(route_of("https://a.com/#!/r"), "#!/r");
    }

    #[test]
    fn large_histories_stay_fast_and_bounded() {
        let urls: Vec<String> = (0..20_000)
            .map(|i| format!("https://site{i}.example.com/page/{i}"))
            .collect();
        let rows: Vec<PageRow<'_>> = urls
            .iter()
            .map(|u| PageRow {
                url: u,
                title: "Some page title",
                favicon: None,
                visits: 3,
                last_visit: NOW,
            })
            .collect();
        let index = SuggestionIndex::build(rows, Vec::new());
        let engines = built_in_engines();
        let started = std::time::Instant::now();
        let result = build_suggestions(
            "site19999",
            &index,
            &[],
            &SuggestOptions::new(&engines[0], NOW),
        );
        assert!(result.items.len() <= 8);
        assert!(
            started.elapsed().as_millis() < 500,
            "{:?}",
            started.elapsed()
        );
    }

    fn saved(
        url: &'static str,
        title: &'static str,
        favicon: Option<&'static str>,
    ) -> PageRow<'static> {
        PageRow {
            url,
            title,
            favicon,
            visits: 3,
            last_visit: NOW - 1000,
        }
    }

    fn suggest_from(
        typed: &str,
        history: Vec<PageRow<'_>>,
        marks: Vec<PageRow<'_>>,
    ) -> SuggestionResult {
        let engines = built_in_engines();
        let options = SuggestOptions::new(&engines[0], NOW);
        let index = SuggestionIndex::build(history, marks);
        build_suggestions(typed, &index, &[], &options)
    }

    fn page(row: &Suggestion) -> (&str, &str, Option<&str>, bool, bool) {
        match row {
            Suggestion::Page {
                url,
                title,
                favicon,
                bookmarked,
                visited,
                ..
            } => (url, title, favicon.as_deref(), *bookmarked, *visited),
            other => panic!("not a page: {other:?}"),
        }
    }

    fn via_of(result: &SuggestionResult) -> Option<SuggestionVia> {
        let key = result.items[0].key();
        result
            .via
            .iter()
            .find(|(at, _)| *at == key)
            .map(|(_, via)| *via)
    }

    #[test]
    fn a_typed_address_keeps_its_fragment_when_the_page_is_saved_under_another() {
        let share = "https://excalidraw.com/#json=id,key";
        for url in [
            "https://excalidraw.com/",
            "https://excalidraw.com",
            "https://excalidraw.com/#json=old,key",
            "https://excalidraw.com/#room=a",
        ] {
            let result = suggest_from(share, vec![saved(url, "Excalidraw", Some("icon"))], vec![]);
            assert_eq!(
                page(&result.items[0]),
                (share, "Excalidraw", Some("icon"), false, false),
                "saved {url}: opens the typed address with the saved title and icon, and isn't offered for removal"
            );
            assert_eq!(via_of(&result), Some(SuggestionVia::Literal), "saved {url}");
        }
        let marked = suggest_from(
            share,
            vec![],
            vec![saved("https://excalidraw.com/", "Excalidraw", None)],
        );
        assert_eq!(page(&marked.items[0]).0, share, "a bookmarked page too");
        let guide = suggest_from(
            "https://docs.example.com/guide#install",
            vec![saved("https://docs.example.com/guide", "Guide", None)],
            vec![],
        );
        assert_eq!(
            page(&guide.items[0]).0,
            "https://docs.example.com/guide#install"
        );
    }

    #[test]
    fn a_typed_address_saved_as_typed_stays_its_own_history_row() {
        let share = "https://excalidraw.com/#json=id,key";
        let exact = suggest_from(share, vec![saved(share, "Excalidraw", None)], vec![]);
        assert_eq!(
            page(&exact.items[0]),
            (share, "Excalidraw", None, false, true)
        );
        assert_eq!(
            via_of(&exact),
            None,
            "the exact saved address is no literal row"
        );

        let twice = vec![
            saved(
                "https://excalidraw.com/#json=old,key",
                "Old board",
                Some("old"),
            ),
            saved(share, "Shared board", Some("shared")),
        ];
        let later = suggest_from(share, twice, vec![]);
        assert_eq!(
            page(&later.items[0]),
            (share, "Shared board", Some("shared"), false, true),
            "saved under two fragments: the typed one, with its own title, icon and remove button"
        );

        let marks = vec![saved(share, "Board", None)];
        let marked = suggest_from(
            share,
            vec![saved("https://excalidraw.com/", "Excalidraw", None)],
            marks,
        );
        assert_eq!(
            page(&marked.items[0]),
            (share, "Board", None, true, false),
            "the exact address is bookmarked"
        );
    }

    #[test]
    fn a_typed_address_opens_its_own_slash_form() {
        let board = "https://example.com/board";
        let plain = suggest_from(
            board,
            vec![
                saved("https://example.com/board/", "Board with slash", None),
                saved(board, "Board", None),
            ],
            vec![],
        );
        assert_eq!(page(&plain.items[0]), (board, "Board", None, false, true));
        let room = "https://example.com/board#room";
        let slash_only = suggest_from(
            room,
            vec![saved(
                "https://example.com/board/#room",
                "Room with slash",
                None,
            )],
            vec![],
        );
        assert_eq!(
            page(&slash_only.items[0]),
            (room, "Room with slash", None, false, false),
            "no exact row: the typed address, not the saved slash form"
        );
    }

    #[test]
    fn a_typed_route_borrows_only_from_its_own_route() {
        let history = vec![
            saved("https://a.com/#/a", "Route A", Some("a.ico")),
            saved("https://a.com/#/b", "Route B", Some("b.ico")),
        ];
        let b = suggest_from("https://a.com/#/b", history.clone(), vec![]);
        assert_eq!(
            page(&b.items[0]),
            ("https://a.com/#/b", "Route B", Some("b.ico"), false, true)
        );
        let c = suggest_from("https://a.com/#/c", history, vec![]);
        assert_eq!(
            page(&c.items[0]),
            ("https://a.com/#/c", "", None, false, false)
        );
    }

    #[test]
    fn an_inline_completion_opens_the_completed_host_not_a_saved_fragment() {
        let linkedin = suggest_from(
            "lin",
            vec![saved("https://www.linkedin.com/#feed", "LinkedIn", None)],
            vec![],
        );
        assert_eq!(linkedin.completion, "kedin.com");
        assert_eq!(
            page(&linkedin.items[0]),
            ("https://www.linkedin.com/", "LinkedIn", None, false, false)
        );
        for typed in ["ugc.hek", "ugc.hekuto.dev"] {
            let grid = suggest_from(
                typed,
                vec![saved("https://ugc.hekuto.dev/#grid", "UGC Radar", None)],
                vec![],
            );
            assert_eq!(
                page(&grid.items[0]).0,
                "https://ugc.hekuto.dev/",
                "{typed}: the host, not the saved #grid"
            );
        }
    }
}
