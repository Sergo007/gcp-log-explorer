//! The page of a tab, as the Cloud console's Logs Explorer lays it out: the project, the time
//! range and the filters, the query editor, the histogram of what was loaded and the entries,
//! each opening into its JSON. The sidebar counts the loaded entries by field and keeps the
//! queries that were run.

use crate::app::{Workspace, run};
use crate::entry::{Entry, JsonLine, Kind, SeverityLook, field_name};
use crate::line_edit;
use crate::query_edit::{self, Did, QueryEdit, Token};
use crate::scrollbar::Scrollbar;
use crate::selectable::selectable;
use crate::settings::SavedTab;
use crate::theme::{self, Theme};
use crate::ui::{self, Kind as Button, Tone};
use crate::widgets::{Input, Opt};
use chrono::{DateTime, Local, Utc};
use gcp_logging_client::{Page, Severity, lql};
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ScrollStrategy, SharedString, Stateful,
    UniformListScrollHandle, Window, div, prelude::*, px, relative, uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A line of the list, and of the query editor.
const ROW: f32 = 24.;
const LINE: f32 = 20.;
const GUTTER: f32 = 34.;
/// How often a streaming tab asks for what is new. Logging allows 60 reads a minute.
const STREAM_EVERY: Duration = Duration::from_secs(3);
/// The pauses before a request Logging refused for quota is sent again: each refusal in a row
/// takes the next one, the last one from then on.
const RETRY_AFTER: [u64; 5] = [2, 4, 8, 16, 30];
/// Entries a tab keeps: a stream left running drops its oldest.
const KEEP: usize = 50_000;
const BUCKETS: usize = 96;

/// The time ranges offered, in seconds.
pub const PRESETS: [(i64, &str); 13] = [
    (60, "1 minute"),
    (300, "5 minutes"),
    (900, "15 minutes"),
    (1800, "30 minutes"),
    (2700, "45 minutes"),
    (3600, "1 hour"),
    (10_800, "3 hours"),
    (21_600, "6 hours"),
    (43_200, "12 hours"),
    (86_400, "1 day"),
    (172_800, "2 days"),
    (604_800, "7 days"),
    (2_592_000, "30 days"),
];

/// The longest range the timeline zooms out to: 30 days.
const LONGEST: i64 = 2_592_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Range {
    /// The last this many seconds, up to now.
    Last(i64),
    /// This many seconds before and after a moment.
    Around(DateTime<Utc>, i64),
}

impl Range {
    fn bounds(self) -> (DateTime<Utc>, Option<DateTime<Utc>>) {
        match self {
            Range::Last(seconds) => (Utc::now() - chrono::Duration::seconds(seconds), None),
            Range::Around(at, seconds) => (at - chrono::Duration::seconds(seconds), Some(at + chrono::Duration::seconds(seconds))),
        }
    }

    /// Half as long, or twice as long: the timeline's zoom. A range up to now stays one.
    fn zoomed(self, closer: bool) -> Range {
        let scale = |seconds: i64| if closer { (seconds / 2).max(1) } else { (seconds * 2).min(LONGEST) };
        match self {
            Range::Last(seconds) => Range::Last(scale(seconds)),
            Range::Around(at, seconds) => Range::Around(at, scale(seconds)),
        }
    }

    /// The range of the same length just before this one, or just after it. After the present
    /// there is nothing: a range that would pass `now` becomes the last so many seconds.
    fn shifted(self, earlier: bool, now: DateTime<Utc>) -> Range {
        let (at, half) = match self {
            Range::Last(seconds) => (now - chrono::Duration::seconds(seconds / 2), (seconds / 2).max(1)),
            Range::Around(at, seconds) => (at, seconds),
        };
        let step = chrono::Duration::seconds(half * 2);
        let at = if earlier { at - step } else { at + step };
        if at + chrono::Duration::seconds(half) >= now { Range::Last(half * 2) } else { Range::Around(at, half) }
    }

    fn label(self, local: bool) -> String {
        match self {
            Range::Last(seconds) => match PRESETS.iter().find(|(s, _)| *s == seconds) {
                Some((_, label)) => format!("Last {label}"),
                None => format!("Last {}", span(seconds)),
            },
            Range::Around(at, seconds) => format!("±{} around {}", span(seconds), clock(at, local)),
        }
    }
}

/// Seconds as the shortest whole unit: `90 min`, `36 h`.
fn span(seconds: i64) -> String {
    match seconds {
        s if s % 86_400 == 0 => format!("{} d", s / 86_400),
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// A typed range: `90m`, `36h`, `10 d`, `45s`, `2w`; a bare number is minutes.
/// The query with `range` (two comparisons of the field at `path`) in place of the bounds it
/// had on that field.
fn with_range(query: &str, path: &str, range: &str) -> String {
    let bound = |line: &str| line.trim().strip_prefix(path).is_some_and(|rest| rest.starts_with(['>', '<']));
    let mut lines: Vec<&str> = query.lines().filter(|line| !bound(line)).collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    lines.extend(range.lines());
    lines.join("\n")
}

/// A field's own name, without the path to it: `patientId` of `/jsonPayload/data/patientId`.
fn short_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The ranges offered around a time held by a field. What is typed instead is read the same
/// way: `30s` or `±30s` is that far both ways, `-10m` only before, `+10m` only after.
const REACHES: [(&str, &str); 12] = [
    ("±1s", "±1 second"),
    ("±10s", "±10 seconds"),
    ("±1m", "±1 minute"),
    ("±5m", "±5 minutes"),
    ("±30m", "±30 minutes"),
    ("±1h", "±1 hour"),
    ("-1m", "1 minute before"),
    ("-5m", "5 minutes before"),
    ("-1h", "1 hour before"),
    ("+1m", "1 minute after"),
    ("+5m", "5 minutes after"),
    ("+1h", "1 hour after"),
];

/// How far before and after a time a reach goes, in seconds.
fn parse_reach(text: &str) -> Option<(i64, i64)> {
    let text = text.trim();
    if let Some(before) = text.strip_prefix('-') {
        return Some((parse_span(before)?, 0));
    }
    if let Some(after) = text.strip_prefix('+') {
        return Some((0, parse_span(after)?));
    }
    let span = parse_span(text.trim_start_matches('±'))?;
    Some((span, span))
}

fn parse_span(text: &str) -> Option<i64> {
    let text = text.trim().to_lowercase();
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    let number: i64 = text[..digits].parse().ok()?;
    let unit = match text[digits..].trim() {
        "s" | "sec" | "seconds" => 1,
        "" | "m" | "min" | "minutes" => 60,
        "h" | "hour" | "hours" => 3600,
        "d" | "day" | "days" => 86_400,
        "w" | "week" | "weeks" => 604_800,
        _ => return None,
    };
    Some(number * unit).filter(|seconds| (1..=366 * 86_400).contains(seconds))
}

fn clock(at: DateTime<Utc>, local: bool) -> String {
    if local { at.with_timezone(&Local).format("%H:%M:%S").to_string() } else { at.format("%H:%M:%S Z").to_string() }
}

/// A time on the timeline's scale, as fine as a scale `width` microseconds long needs: with the
/// day over more than a day, with milliseconds under a minute.
fn scale_time(at: DateTime<Utc>, width: i64, local: bool) -> String {
    let format = match width {
        w if w > 86_400_000_000 => "%m-%d %H:%M",
        w if w >= 60_000_000 => "%H:%M:%S",
        _ => "%H:%M:%S%.3f",
    };
    if local { at.with_timezone(&Local).format(format).to_string() } else { format!("{} Z", at.format(format)) }
}

fn stamp(at: Option<DateTime<Utc>>, local: bool) -> String {
    match at {
        Some(at) if local => at.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        Some(at) => at.format("%Y-%m-%d %H:%M:%S%.3f Z").to_string(),
        None => "—".into(),
    }
}

/// `12,345`.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Which entries a request asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// The newest of the range: a query that was just run.
    First,
    /// The next page, older than what is shown.
    Older,
    /// What arrived since the newest shown: a stream's step.
    Newer,
}

/// The query as it was run: what the pages and the stream go on asking.
#[derive(Clone)]
pub struct Ran {
    project: String,
    /// The conditions without the time range.
    conditions: String,
    /// The conditions within the range.
    filter: String,
    from: DateTime<Utc>,
}

/// A line of the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Entry(usize),
    /// The buttons under an open entry.
    Tools(usize),
    /// A line of an open entry's JSON.
    Json(usize, usize),
    /// "Load older entries", after the last one.
    More,
}

/// The loaded entries counted by a field's values.
pub struct Facet {
    title: &'static str,
    /// The value, how many entries have it, the condition that selects them.
    items: Vec<(SharedString, usize, String)>,
}

pub struct Tab {
    pub id: u64,
    pub project: String,
    pub editor: QueryEdit,
    pub range: Range,
    /// The least severity shown.
    pub severity: Option<Severity>,
    pub entries: Vec<Entry>,
    ids: HashSet<String>,
    rows: Vec<Row>,
    /// The token of the next older page.
    next: Option<String>,
    /// The last page came empty: the scan goes on only when asked.
    stalled: bool,
    /// The last request failed: older entries are asked for again only by hand.
    failed: bool,
    /// Logging refused the last request for quota: it is sent again at this time.
    retry: Option<(Mode, Instant)>,
    /// Refusals for quota in a row.
    refusals: usize,
    pub busy: Option<Mode>,
    error: Option<SharedString>,
    /// Counts queries: an answer to an earlier one is dropped.
    serial: u64,
    ran: Option<Ran>,
    pub streaming: bool,
    streamed_at: Instant,
    took: Option<Duration>,
    list: UniformListScrollHandle,
    bar: Scrollbar,
    /// The loaded entries counted by time, each bucket by severity.
    histogram: Vec<[usize; 9]>,
    /// The first and the last entry the list shows now, for the timeline's mark.
    seen: Option<(usize, usize)>,
    facets: Vec<Facet>,
    /// The project's logs, once the select asked for them.
    log_names: Option<Rc<Vec<Opt>>>,
}

impl Tab {
    fn new(id: u64, saved: &SavedTab, cx: &mut Context<Workspace>) -> Tab {
        let list = UniformListScrollHandle::new();
        let bar = Scrollbar::for_handle(list.0.borrow().base_handle.clone());
        Tab {
            id,
            project: saved.project.clone(),
            editor: QueryEdit::new(&saved.query, cx.focus_handle().tab_index(0).tab_stop(true)),
            range: Range::Last(if saved.seconds > 0 { saved.seconds } else { 3600 }),
            severity: Severity::from_name(&saved.severity).filter(|s| *s != Severity::Default),
            entries: Vec::new(),
            ids: HashSet::new(),
            rows: Vec::new(),
            next: None,
            stalled: false,
            failed: false,
            retry: None,
            refusals: 0,
            busy: None,
            error: None,
            serial: 0,
            ran: None,
            streaming: false,
            streamed_at: Instant::now(),
            took: None,
            list,
            bar,
            histogram: Vec::new(),
            seen: None,
            facets: Vec::new(),
            log_names: None,
        }
    }

    fn saved(&self) -> SavedTab {
        SavedTab {
            project: self.project.clone(),
            query: self.editor.text(),
            seconds: match self.range {
                Range::Last(seconds) => seconds,
                Range::Around(..) => 3600,
            },
            severity: self.severity.map(|s| s.name().to_string()).unwrap_or_default(),
        }
    }

    pub fn search_key(&self) -> String {
        format!("search-{}", self.id)
    }

    /// What the tab is called: the query's first condition.
    pub fn title(&self) -> SharedString {
        let query = self.editor.text();
        let headline = lql::headline(&query);
        if headline.is_empty() {
            return "All logs".into();
        }
        let mut title: String = headline.chars().take(42).collect();
        if headline.chars().count() > 42 {
            title.push('…');
        }
        title.into()
    }

    /// The status bar's words about what is loaded.
    pub fn status(&self) -> SharedString {
        if self.ran.is_none() {
            return SharedString::default();
        }
        let mut text = format!("{} entries", grouped(self.entries.len()));
        if self.next.is_some() {
            text.push_str(", more to load");
        }
        if let Some(took) = self.took {
            text.push_str(&format!(" · {} ms", took.as_millis()));
        }
        if self.streaming {
            text.push_str(" · streaming");
        }
        text.into()
    }

    /// Rebuilds the list's lines from the entries and what is open.
    fn reindex(&mut self) {
        self.rows.clear();
        for (index, entry) in self.entries.iter().enumerate() {
            self.rows.push(Row::Entry(index));
            if entry.open {
                self.rows.push(Row::Tools(index));
                self.rows.extend((0..entry.lines.len()).map(|line| Row::Json(index, line)));
            }
        }
        if self.next.is_some() {
            self.rows.push(Row::More);
        }
    }

    /// Counts the entries again: the histogram and the sidebar's fields.
    fn summarize(&mut self) {
        self.histogram.clear();
        let times = || self.entries.iter().filter_map(|e| e.time);
        if let (Some(from), Some(to)) = (times().min(), times().max()) {
            let width = (to - from).num_microseconds().unwrap_or(i64::MAX).max(1) as f64;
            self.histogram = vec![[0; 9]; BUCKETS];
            for entry in &self.entries {
                let Some(time) = entry.time else { continue };
                let offset = (time - from).num_microseconds().unwrap_or(0) as f64;
                let bucket = ((offset / width) * BUCKETS as f64) as usize;
                self.histogram[bucket.min(BUCKETS - 1)][entry.severity as usize] += 1;
            }
        }
        let mut severities: HashMap<Severity, usize> = HashMap::new();
        let mut resources: HashMap<&SharedString, usize> = HashMap::new();
        let mut logs: HashMap<&SharedString, usize> = HashMap::new();
        for entry in &self.entries {
            *severities.entry(entry.severity).or_default() += 1;
            *resources.entry(&entry.resource).or_default() += 1;
            *logs.entry(&entry.log).or_default() += 1;
        }
        let mut by_severity: Vec<(Severity, usize)> = severities.into_iter().collect();
        by_severity.sort_by(|a, b| b.0.cmp(&a.0));
        let ranked = |counts: HashMap<&SharedString, usize>, condition: &dyn Fn(&str) -> String| {
            let mut items: Vec<(SharedString, usize, String)> = counts
                .into_iter()
                .filter(|(value, _)| !value.is_empty())
                .map(|(value, count)| (value.clone(), count, condition(value)))
                .collect();
            items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            items.truncate(15);
            items
        };
        self.facets = vec![
            Facet {
                title: "Severity",
                items: by_severity.into_iter().map(|(s, count)| (s.name().into(), count, format!("severity={}", s.name()))).collect(),
            },
            Facet { title: "Resource type", items: ranked(resources, &|v| format!("resource.type={}", lql::quote(v))) },
            Facet { title: "Log name", items: ranked(logs, &|v| format!("log_id({})", lql::quote(v))) },
        ];
    }

    /// Takes a page of entries.
    fn take(&mut self, page: Page, mode: Mode, took: Duration) {
        let mut fresh: Vec<Entry> = Vec::with_capacity(page.entries.len());
        for json in page.entries {
            let entry = Entry::new(json);
            // The same entry comes again where two requests meet (a stream asks from the newest on).
            if entry.id.is_empty() || self.ids.insert(entry.id.clone()) {
                fresh.push(entry);
            }
        }
        match mode {
            Mode::First | Mode::Older => {
                self.stalled = fresh.is_empty() && page.next.is_some();
                self.entries.extend(fresh);
                self.next = page.next;
                if mode == Mode::First {
                    self.took = Some(took);
                    let open = std::env::var("GLE_OPEN").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
                    self.entries.iter_mut().take(open).for_each(Entry::toggle);
                }
            }
            Mode::Newer => {
                // They came oldest first; the list is newest first.
                fresh.reverse();
                fresh.append(&mut self.entries);
                self.entries = fresh;
                if self.entries.len() > KEEP {
                    for dropped in self.entries.drain(KEEP..) {
                        self.ids.remove(&dropped.id);
                    }
                }
            }
        }
        self.reindex();
        self.summarize();
    }
}

/// An entry as a click names it: streaming moves entries, so the index is checked against the id.
#[derive(Clone)]
struct At {
    tab: u64,
    index: usize,
    id: String,
}

impl Workspace {
    // Tabs

    /// Opens the tabs of the last run, or one empty tab.
    pub fn restore_tabs(&mut self, cx: &mut Context<Self>) {
        let mut saved = if self.settings.tabs.is_empty() { vec![SavedTab::default()] } else { self.settings.tabs.clone() };
        // `GLE_PROJECT` (with `GLE_QUERY`, `GLE_OPEN=n` to open the first n entries and `GLE_FIELDS`
        // for the summary line's fields, comma separated) starts
        // on one tab of that project and leaves the saved tabs alone: a development aid.
        if let Ok(project) = std::env::var("GLE_PROJECT") {
            self.settings.frozen = true;
            self.settings.active = 0;
            if let Ok(fields) = std::env::var("GLE_FIELDS") {
                self.settings.summary_fields = fields.split(',').map(str::to_string).collect();
            }
            saved = vec![SavedTab { project, query: std::env::var("GLE_QUERY").unwrap_or_default(), seconds: 3600, ..Default::default() }];
        }
        for tab in &saved {
            let id = self.id();
            self.tabs.push(Tab::new(id, tab, cx));
        }
        self.active = self.settings.active.min(self.tabs.len() - 1);
    }

    pub fn save_tabs(&mut self) {
        self.settings.tabs = self.tabs.iter().map(Tab::saved).collect();
        self.settings.active = self.active;
        self.settings.save();
    }

    /// A new tab on the project of the one that is open.
    pub fn new_tab(&mut self, saved: Option<SavedTab>, window: &mut Window, cx: &mut Context<Self>) {
        let saved = saved.unwrap_or_else(|| SavedTab {
            project: self.tab().map(|tab| tab.project.clone()).unwrap_or_default(),
            seconds: self.tab().map_or(3600, |tab| tab.saved().seconds),
            ..Default::default()
        });
        let id = self.id();
        self.tabs.push(Tab::new(id, &saved, cx));
        self.active = self.tabs.len() - 1;
        self.save_tabs();
        self.focus_query(window, cx);
        self.run_query(cx);
    }

    pub fn focus_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab() {
            window.focus(&tab.editor.focus, cx);
        }
        cx.notify();
    }

    fn entry_at(&mut self, at: &At) -> Option<(&mut Tab, usize)> {
        let tab = self.tab_by_id(at.tab)?;
        let index = match tab.entries.get(at.index) {
            Some(entry) if entry.id == at.id => at.index,
            _ => tab.entries.iter().position(|entry| !at.id.is_empty() && entry.id == at.id)?,
        };
        Some((tab, index))
    }

    // The query

    pub fn set_project(&mut self, project: &str, cx: &mut Context<Self>) {
        let project = project.trim().trim_start_matches("projects/").to_string();
        let Some(tab) = self.tab_mut() else { return };
        if project.is_empty() {
            return;
        }
        tab.project = project;
        tab.log_names = None;
        self.run_query(cx);
    }

    pub fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut() else { return };
        tab.range = range;
        if matches!(range, Range::Around(..)) {
            tab.streaming = false;
        }
        self.run_query(cx);
    }

    /// Scrolls the open tab's list to its newest entry at or before `time`.
    pub fn scroll_to_time(&mut self, time: DateTime<Utc>, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut() else { return };
        // The entries are newest first.
        let entry = tab.entries.iter().position(|entry| entry.time.is_some_and(|at| at <= time));
        let row = entry.and_then(|entry| tab.rows.iter().position(|row| matches!(row, Row::Entry(index) if *index == entry)));
        if let Some(row) = row {
            tab.list.scroll_to_item(row, ScrollStrategy::Top);
            cx.notify();
        }
    }

    pub fn toggle_zone(&mut self, cx: &mut Context<Self>) {
        self.settings.local_time = !self.settings.local_time;
        self.settings.save();
        cx.notify();
    }

    /// Adds a condition to the query as a new line and runs it.
    pub fn add_condition(&mut self, condition: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut() else { return };
        // A condition of several lines (a range) adds the lines the query lacks.
        let query = tab.editor.text();
        let missing: Vec<&str> = condition.lines().filter(|wanted| !query.lines().any(|line| line.trim() == *wanted)).collect();
        if missing.is_empty() {
            return;
        }
        missing.into_iter().for_each(|line| tab.editor.append(line));
        self.run_query(cx);
    }

    /// Puts a range on the field at `path` into the query, in place of the one it had, and runs it.
    pub fn set_time_range(&mut self, path: &str, range: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut() else { return };
        let query = with_range(&tab.editor.text(), path, range);
        tab.editor.set(&query);
        self.run_query(cx);
    }

    /// Runs the open tab's query from its newest entries.
    pub fn run_query(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.tab().map(Tab::search_key) else { return };
        let search = self.text(&key);
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if tab.project.is_empty() {
            self.save_tabs();
            cx.notify();
            return;
        }
        let query = tab.editor.text();
        let conditions = lql::conditions(&query, &search, tab.severity);
        let (from, to) = tab.range.bounds();
        tab.ran = Some(Ran { project: tab.project.clone(), filter: lql::within(&conditions, from, to), conditions, from });
        tab.serial += 1;
        tab.entries.clear();
        tab.ids.clear();
        tab.next = None;
        tab.stalled = false;
        tab.failed = false;
        tab.retry = None;
        tab.refusals = 0;
        tab.error = None;
        tab.took = None;
        tab.busy = None;
        tab.reindex();
        tab.summarize();
        tab.list.scroll_to_item(0, ScrollStrategy::Top);
        let (id, project) = (tab.id, tab.project.clone());
        self.settings.remember(&project, &query);
        self.save_tabs();
        self.fetch(id, Mode::First, cx);
    }

    fn fetch(&mut self, id: u64, mode: Mode, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_by_id(id) else { return };
        let Some(ran) = tab.ran.clone() else { return };
        if tab.busy.is_some() {
            return;
        }
        let (filter, token, label) = match mode {
            Mode::First => (ran.filter, None, "Running the query"),
            Mode::Older => (ran.filter, tab.next.clone(), "Loading older entries"),
            Mode::Newer => {
                // From the newest entry on: its own time again, so nothing written in the same
                // instant is missed (what is already shown is told apart by its id).
                let newest = tab.entries.iter().find_map(|e| e.time).unwrap_or(ran.from);
                (lql::within(&ran.conditions, newest, None), None, "Streaming")
            }
        };
        tab.busy = Some(mode);
        tab.retry = None;
        tab.streamed_at = Instant::now();
        let (serial, project, started) = (tab.serial, ran.project.clone(), Instant::now());
        let size = self.settings.page();
        let read = ran.project;
        self.job(
            label,
            cx,
            move |gcp| async move { gcp.entries(&project, &filter, token, mode == Mode::Newer, size).await },
            move |this, result, cx| {
                let refused = result.is_err() && this.gcp.as_ref().is_some_and(|gcp| gcp.quota(&read).refused);
                let Some(tab) = this.tab_by_id(id).filter(|tab| tab.serial == serial) else { return };
                tab.busy = None;
                tab.streamed_at = Instant::now();
                match result {
                    Ok(page) => {
                        tab.failed = false;
                        tab.refusals = 0;
                        tab.error = None;
                        tab.take(page, mode, started.elapsed());
                    }
                    Err(error) if refused => {
                        // Nothing tells when the quota has room again: the request is sent
                        // again after a pause that grows with every refusal in a row.
                        let pause = RETRY_AFTER[tab.refusals.min(RETRY_AFTER.len() - 1)];
                        tab.refusals += 1;
                        tab.retry = Some((mode, Instant::now() + Duration::from_secs(pause)));
                        tab.error = Some(error.into());
                    }
                    Err(error) => {
                        // Any other failure is asked again only by hand.
                        tab.failed = true;
                        tab.error = Some(error.into());
                        tab.streaming = false;
                    }
                }
                cx.notify();
            },
        );
    }

    pub fn load_older(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.tab_by_id(id).is_some_and(|tab| tab.next.is_some() && tab.busy.is_none()) {
            self.fetch(id, Mode::Older, cx);
        }
    }

    /// Starts or stops following the entries as they are written.
    pub fn toggle_stream(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut() else { return };
        if tab.project.is_empty() {
            return;
        }
        if !tab.streaming && matches!(tab.range, Range::Around(..)) {
            self.toast(Tone::Warning, "A stream follows the present: choose a “Last …” time range first.", cx);
            return;
        }
        tab.streaming = !tab.streaming;
        let fresh = tab.streaming && tab.ran.is_none();
        let id = tab.id;
        if fresh {
            self.run_query(cx);
        } else if self.tab().is_some_and(|tab| tab.streaming) {
            self.fetch(id, Mode::Newer, cx);
        }
        cx.notify();
    }

    pub fn close_entries(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut() else { return };
        for entry in tab.entries.iter_mut().filter(|entry| entry.open) {
            entry.toggle();
        }
        tab.reindex();
        cx.notify();
    }

    // The Cloud console

    /// The open tab's query as a link to the console's Logs Explorer.
    pub fn console_url(&self) -> Option<String> {
        let tab = self.tab().filter(|tab| !tab.project.is_empty())?;
        let query = lql::conditions(&tab.editor.text(), &self.text(&tab.search_key()), tab.severity);
        let iso = |t: DateTime<Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let time = match tab.range {
            Range::Last(seconds) => format!("duration=PT{seconds}S"),
            Range::Around(..) => {
                let (from, to) = tab.range.bounds();
                format!("timeRange={}%2F{}", encode(&iso(from)), encode(&iso(to.unwrap_or(from))))
            }
        };
        Some(format!(
            "https://console.cloud.google.com/logs/query;query={};{time}?project={}",
            encode(&query),
            encode(&tab.project)
        ))
    }

    pub fn open_in_console(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self.console_url() {
            cx.open_url(&url);
        }
    }
}

/// Percent-encodes everything a URL's matrix parameter cannot hold as it is.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Once a second: streaming tabs ask for what is new, whether they are shown or not.
pub fn tick(ws: &mut Workspace, cx: &mut Context<Workspace>) {
    let due: Vec<u64> = ws
        .tabs
        .iter()
        .filter(|tab| tab.streaming && tab.retry.is_none() && tab.busy.is_none() && tab.ran.is_some() && tab.streamed_at.elapsed() >= STREAM_EVERY)
        .map(|tab| tab.id)
        .collect();
    for id in due {
        ws.fetch(id, Mode::Newer, cx);
    }
    // The requests Logging refused for quota, whose pause is over.
    let now = Instant::now();
    let again: Vec<(u64, Mode)> =
        ws.tabs.iter().filter(|tab| tab.busy.is_none()).filter_map(|tab| tab.retry.filter(|(_, at)| *at <= now).map(|(mode, _)| (tab.id, mode))).collect();
    for (id, mode) in again {
        ws.fetch(id, mode, cx);
    }
    // The seconds left of a pause are shown.
    if ws.tabs.iter().any(|tab| tab.retry.is_some()) {
        cx.notify();
    }
}

// The page

pub fn render(ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let Some(id) = ws.tab().map(|tab| tab.id) else { return div().into_any_element() };
    let width = f32::from(window.viewport_size().width) - if ws.sidebar_open { theme::SIDEBAR } else { 0. };
    // The characters a line of an open entry has room for, beside its indent, name and buttons.
    let letter = window.text_system().ch_advance(window.text_system().resolve_font(&gpui::font(theme::MONO)), px(theme::SMALL)).map_or(7.2, f32::from);
    let room = (((width - 210.) / letter.max(1.)) as usize).max(40);
    // `GLE_ROOM` narrows it, to see strings broken without a long one at hand.
    let room = std::env::var("GLE_ROOM").ok().and_then(|r| r.parse().ok()).unwrap_or(room);
    if let Some(tab) = ws.tab_mut() {
        let mut changed = false;
        for entry in &mut tab.entries {
            changed |= entry.fit(room);
        }
        if changed {
            tab.reindex();
        }
    }
    let toolbar = ws.toolbar(id, width, window, cx);
    let editor = ws.editor(id, width, window, cx);
    let overview = ws.overview(id, cx);
    let results = ws.results(id, cx);
    div().flex().flex_col().flex_1().min_h_0().child(toolbar).child(editor).children(overview).child(results).into_any_element()
}

impl Workspace {
    /// A toolbar button with an icon before its label.
    fn tool(&self, id: &'static str, icon: &'static str, label: &'static str, kind: Button) -> Stateful<Div> {
        let t = self.theme;
        let color = if kind == Button::Primary { t.on_accent } else { t.muted };
        ui::button(id, label, kind, &t).flex_row_reverse().child(ui::icon(icon, 13., color))
    }

    fn toolbar(&mut self, id: u64, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let local = self.settings.local_time;
        let Some(tab) = self.tab_by_id(id) else { return div() };
        let (project, range, severity, streaming, busy) = (tab.project.clone(), tab.range, tab.severity, tab.streaming, tab.busy);
        let (log_names, search_key) = (tab.log_names.clone(), tab.search_key());

        let project_select = self.select(
            "project",
            (!project.is_empty()).then(|| project.clone().into()),
            "Select a project",
            Some(300.),
            self.projects.clone(),
            true,
            Some(run(|this, _, cx| {
                if this.projects.is_empty() {
                    this.load_projects(cx);
                }
                let loading = this.projects_loading;
                if let Some(dropdown) = this.dropdown.as_mut() {
                    dropdown.loading = loading;
                }
            })),
            Rc::new(|this, option, _, cx| this.set_project(&option.value, cx)),
            window,
            cx,
        );

        let ranges: Vec<Opt> = PRESETS.iter().map(|(seconds, label)| Opt::new(seconds.to_string(), format!("Last {label}"))).collect();
        let range_select = self.select(
            "range",
            Some(range.label(local).into()),
            "Time range",
            Some(210.),
            Rc::new(ranges),
            true,
            None,
            Rc::new(|this, option, _, cx| {
                // An option's value is its seconds; what was typed is a span (`90m`, `36h`).
                let seconds = option.value.parse::<i64>().ok().filter(|_| option.value != option.label).or_else(|| parse_span(&option.value));
                match seconds {
                    Some(seconds) => this.set_range(Range::Last(seconds), cx),
                    None => this.toast(Tone::Warning, "Type a range as 90m, 36h, 10d or 45s.", cx),
                }
            }),
            window,
            cx,
        );

        let mut severities = vec![Opt::new("", "All severities")];
        severities.extend(Severity::ALL.into_iter().skip(1).map(|s| Opt::new(s.name(), format!("{} and higher", capitalized(s.name())))));
        let severity_select = self.select(
            "severity",
            severity.map(|s| format!("{} and higher", capitalized(s.name())).into()),
            "All severities",
            Some(180.),
            Rc::new(severities),
            false,
            None,
            Rc::new(|this, option, _, cx| {
                if let Some(tab) = this.tab_mut() {
                    tab.severity = Severity::from_name(&option.value);
                }
                this.run_query(cx);
            }),
            window,
            cx,
        );

        let logs_select = self.select(
            "logs",
            None,
            "Log name",
            Some(150.),
            log_names.clone().unwrap_or_default(),
            false,
            Some(run(move |this, _, cx| {
                let Some(tab) = this.tab_by_id(id) else { return };
                if tab.log_names.is_some() || tab.project.is_empty() {
                    return;
                }
                let project = tab.project.clone();
                if let Some(dropdown) = this.dropdown.as_mut() {
                    dropdown.loading = true;
                }
                this.job(
                    "Listing the project's logs",
                    cx,
                    {
                        let project = project.clone();
                        move |gcp| async move { gcp.log_names(&project).await }
                    },
                    move |this, result, cx| {
                        let options: Rc<Vec<Opt>> = match result {
                            Ok(names) => Rc::new(
                                names
                                    .iter()
                                    .map(|name| name.split_once("/logs/").map_or(name.as_str(), |(_, log)| log).replace("%2F", "/"))
                                    .map(|log| Opt::plain(&log))
                                    .collect(),
                            ),
                            Err(error) => {
                                this.toast(Tone::Error, format!("The logs could not be listed: {error}"), cx);
                                Rc::default()
                            }
                        };
                        if let Some(dropdown) = this.dropdown.as_mut().filter(|d| d.owner.as_ref() == "logs") {
                            dropdown.options = options.clone();
                            dropdown.loading = false;
                        }
                        // Kept only for the project they were asked for.
                        if let Some(tab) = this.tab_by_id(id).filter(|tab| tab.project == project) {
                            tab.log_names = Some(options);
                        }
                    },
                );
            })),
            Rc::new(|this, option, _, cx| this.add_condition(&format!("log_id({})", lql::quote(&option.value)), cx)),
            window,
            cx,
        );

        let search = self.input(
            &search_key,
            "Search all fields",
            Input {
                width: Some((width - 24.).max(200.)),
                icon: Some("search"),
                max: 500,
                on_enter: Some(run(|this, _, cx| this.run_query(cx))),
                ..Default::default()
            },
            window,
            cx,
        );

        let stream = if streaming {
            self.tool("stream", "pause", "Streaming", Button::Default).border_color(t.accent).text_color(t.accent)
        } else {
            self.tool("stream", "radio", "Stream", Button::Default)
        };
        let running = matches!(busy, Some(Mode::First));
        let run_button: AnyElement = if running {
            ui::disabled(ui::button("run", "Running…", Button::Primary, &t))
                .flex_row_reverse()
                .child(ui::spinning("refresh", 13., t.on_accent, "run-spin"))
                .into_any_element()
        } else {
            self.tool("run", "play", "Run query", Button::Primary)
                .tooltip(ui::tip(if cfg!(target_os = "macos") { "Run the query (⌘↵)" } else { "Run the query (Ctrl+Enter)" }))
                .on_click(cx.listener(|this, _, _, cx| this.run_query(cx)))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.))
            .px(px(12.))
            .pt(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(project_select)
                    .child(range_select)
                    .child(severity_select)
                    .child(logs_select)
                    .child(div().flex_1())
                    .child(
                        stream
                            .tooltip(ui::tip("Follow the entries as they are written"))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_stream(cx))),
                    )
                    .child(run_button),
            )
            .child(search)
    }

    fn editor(&mut self, id: u64, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let hidden = self.settings.hide_timeline;
        let Some(tab) = self.tab_by_id(id) else { return div() };
        // How many characters fit a line: its width over the monospace font's advance.
        tab.editor.show(((width - 24. - GUTTER - 20.) / 7.4).max(20.) as usize);
        let focused = tab.editor.focus.is_focused(window);
        let handle = tab.editor.focus.clone();
        let row = tab.editor.row;
        let empty = tab.editor.lines.len() == 1 && tab.editor.lines[0].text().is_empty();
        let mut lines = div()
            .id("query-lines")
            .flex()
            .flex_col()
            .py(px(4.))
            .max_h(px(LINE * 12. + 8.))
            .min_h(px(LINE * 3. + 8.))
            .overflow_y_scroll();
        for (index, line) in tab.editor.lines.iter().enumerate() {
            // The line in the colours the JSON below has: strings, numbers, words, and comments quiet.
            let colors: Vec<_> = query_edit::tokens(line.text())
                .into_iter()
                .map(|(end, token)| {
                    let color = match token {
                        Token::Plain => t.text,
                        Token::Comment => t.placeholder,
                        Token::Str => t.success,
                        Token::Num => t.warning,
                        Token::Word => t.accent,
                        Token::Op => t.muted,
                    };
                    (end, color)
                })
                .collect();
            let placeholder = if empty { "Write a query in the Logging query language, e.g.  severity>=ERROR" } else { "" };
            let content = line_edit::colored(line, &t, focused && index == row, false, placeholder.into(), &colors);
            let element = div()
                .id(ElementId::NamedInteger("query-line".into(), index as u64))
                .flex()
                .flex_none()
                .items_center()
                .h(px(LINE))
                .cursor_text()
                .when(focused && index == row, |d| d.bg(t.element_hover.opacity(0.45)))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_end()
                        .w(px(GUTTER))
                        .pr(px(10.))
                        .text_size(px(theme::TINY))
                        .text_color(if focused && index == row { t.muted } else { t.placeholder.opacity(0.7) })
                        .child((index + 1).to_string()),
                )
                .child(div().flex_1().min_w_0().overflow_hidden().child(content));
            // The mouse is the editor's, not the line's: a drag selects over lines.
            let element = element
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if let Some(tab) = this.tab_by_id(id) {
                            let at = tab.editor.lines.get(index).and_then(|line| line.index_at(window, event.position));
                            let at = at.unwrap_or(usize::MAX);
                            tab.editor.press_at(index, at, event.click_count, event.modifiers.shift);
                            window.focus(&tab.editor.focus, cx);
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    let Some(tab) = this.tab_by_id(id) else { return };
                    let Some(at) = tab.editor.lines.get(index).and_then(|line| line.index_at(window, event.position)) else { return };
                    if tab.editor.drag_to(index, at, event.dragging()) {
                        cx.notify();
                    }
                }));
            lines = lines.child(element);
        }
        let m = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let link = |id: &'static str, icon: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .h(px(20.))
                .px(px(6.))
                .rounded(px(theme::RADIUS))
                .text_color(t.muted)
                .cursor_pointer()
                .hover(move |s| s.bg(t.element_hover).text_color(t.text))
                .child(ui::icon(icon, 12., t.muted))
                .child(label)
        };
        div().flex().flex_col().flex_none().px(px(12.)).pt(px(8.)).pb(px(6.)).child(
            div()
                .id("query")
                .track_focus(&handle)
                .flex()
                .flex_col()
                .rounded(px(theme::RADIUS))
                .border_1()
                .border_color(if focused { t.border_focused } else { t.border })
                .bg(t.editor)
                .font_family(theme::MONO)
                .text_size(px(theme::SMALL))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    let Some(tab) = this.tab_by_id(id) else { return };
                    match tab.editor.key(event, cx) {
                        // Run query, Tab, the window's shortcuts.
                        Did::Pass => return,
                        Did::Escape => window.focus(&this.focus, cx),
                        Did::Moved | Did::Edited => {}
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(tab) = this.tab_by_id(id) {
                        window.focus(&tab.editor.focus, cx);
                    }
                    cx.notify();
                }))
                .child(lines)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .h(px(26.))
                        .px(px(6.))
                        .border_t_1()
                        .border_color(t.border_variant)
                        .font_family(theme::FONT)
                        .text_size(px(theme::TINY))
                        .text_color(t.placeholder)
                        .child(div().px(px(4.)).child(format!("{m}↵ run  ·  {m}/ comment a line out  ·  {m}L edit the query")))
                        .child(div().flex_1())
                        .child(link("query-timeline", "activity", if hidden { "Show the timeline" } else { "Hide the timeline" }).on_click(
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_timeline(cx);
                            }),
                        ))
                        .child(link("query-clear", "x", "Clear").on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(tab) = this.tab_by_id(id) {
                                tab.editor.set("");
                            }
                            cx.notify();
                        })))
                        .child(link("query-copy", "copy", "Copy").on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(text) = this.tab_by_id(id).map(|tab| tab.editor.text()) {
                                this.copy(text, cx);
                            }
                        })))
                        .child(link("query-console", "external", "Open in the Cloud console").on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_in_console(cx);
                        }))),
                ),
        )
    }

    /// The timeline: the histogram of the loaded entries, between the times of the oldest and the
    /// newest, with the part the list shows framed. A bucket tells what it holds, scrolls the
    /// list to its time and zooms the query to it; the buttons zoom and move the query's range.
    fn overview(&mut self, id: u64, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.theme;
        let local = self.settings.local_time;
        let tab = self.tabs.iter().find(|tab| tab.id == id)?;
        if tab.entries.is_empty() || self.settings.hide_timeline {
            return None;
        }
        let times = || tab.entries.iter().filter_map(|e| e.time);
        let (from, to) = (times().min(), times().max());
        let width = from.zip(to).map_or(1, |(from, to)| (to - from).num_microseconds().unwrap_or(i64::MAX).max(1));
        let most = tab.histogram.iter().map(|bucket| bucket.iter().sum::<usize>()).max().unwrap_or(0).max(1) as f32;
        let command = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let mut bars = div().relative().flex().flex_none().w_full().items_end().gap(px(1.)).h(px(26.));
        for (index, bucket) in tab.histogram.iter().enumerate() {
            let count: usize = bucket.iter().sum();
            let worst = Severity::ALL.into_iter().rev().find(|severity| bucket[*severity as usize] > 0).unwrap_or(Severity::Default);
            let color = match worst.tone() {
                Tone::Error => t.error,
                Tone::Warning => t.warning,
                _ => t.accent.opacity(0.75),
            };
            let bar = if count == 0 {
                div().w_full().h(px(1.)).bg(t.border_variant)
            } else {
                div().w_full().h(px((count as f32 / most * 24.).max(2.))).rounded_t(px(1.)).bg(color)
            };
            let Some(from) = from else {
                bars = bars.child(div().flex().flex_1().h_full().items_end().child(bar));
                continue;
            };
            // The bucket's own stretch of time.
            let edge = |n: usize| from + chrono::Duration::microseconds((width as i128 * n as i128 / BUCKETS as i128) as i64);
            let (start, end) = (edge(index), edge(index + 1));
            let mut tip = format!("{} – {}", stamp(Some(start), local), stamp(Some(end), local));
            for severity in Severity::ALL.into_iter().rev().filter(|severity| bucket[*severity as usize] > 0) {
                tip.push_str(&format!("\n{}: {}", severity.name(), grouped(bucket[severity as usize])));
            }
            tip.push_str(&match count {
                0 => "\nNo loaded entries".to_string(),
                _ => format!("\nTotal: {}", grouped(count)),
            });
            tip.push_str(&format!("\nClick: scroll to this time  ·  {command}click: zoom to it"));
            bars = bars.child(
                div()
                    .id(("bucket", index))
                    .flex()
                    .flex_1()
                    .h_full()
                    .items_end()
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.element_selected))
                    .child(bar)
                    .tooltip(ui::tip(tip))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        let keys = event.modifiers();
                        if keys.platform || keys.control {
                            let half = ((end - start).num_milliseconds() as f64 / 2000.).ceil().max(1.) as i64;
                            this.set_range(Range::Around(start + (end - start) / 2, half), cx);
                        } else {
                            this.scroll_to_time(end, cx);
                        }
                    })),
            );
        }
        // The part of the timeline the list shows now: between its first and its last entry.
        if let (Some((first, last)), Some(from)) = (tab.seen, from) {
            let place = |entry: usize| {
                let time = tab.entries.get(entry).and_then(|e| e.time)?;
                Some(((time - from).num_microseconds().unwrap_or(0) as f32 / width as f32).clamp(0., 1.))
            };
            if let (Some(a), Some(b)) = (place(first), place(last)) {
                let (lo, hi) = (a.min(b), a.max(b));
                bars = bars.child(
                    div()
                        .absolute()
                        .top(px(-2.))
                        .bottom(px(-2.))
                        .left(relative(lo))
                        .w(relative(hi - lo))
                        .min_w(px(3.))
                        .rounded(px(2.))
                        .bg(t.text.opacity(0.10))
                        .border_1()
                        .border_color(t.text.opacity(0.45)),
                );
            }
        }
        // The scale: the time at the ends and at the quarters between them.
        let mut scale = div().relative().flex_none().w_full().h(px(16.)).font_family(theme::MONO).text_size(px(theme::TINY)).text_color(t.placeholder);
        if let Some(from) = from {
            for quarter in 0..=4 {
                let at = from + chrono::Duration::microseconds(width / 4 * quarter);
                // A label is centred on its tick; the first and the last stay inside the ends.
                let label = div().flex().w(px(0.)).whitespace_nowrap().child(div().flex_none().child(scale_time(at, width, local)));
                let label = match quarter {
                    0 => label.justify_start(),
                    4 => label.justify_end(),
                    _ => label.justify_center(),
                };
                scale = scale
                    .child(div().absolute().top_0().left(relative(quarter as f32 / 4.)).w(px(1.)).h(px(3.)).bg(t.border))
                    .child(div().absolute().top(px(3.)).left(relative(quarter as f32 / 4.)).child(label));
            }
        }
        let range = tab.range;
        let ends_now = matches!(range, Range::Last(_));
        let open = tab.entries.iter().filter(|e| e.open).count();
        let button = |id: &'static str, icon: &'static str, tip: &'static str, to: Range, cx: &mut Context<Self>| {
            ui::icon_button(id, icon, tip, Tone::Neutral, &t).on_click(cx.listener(move |this, _, _, cx| this.set_range(to, cx)))
        };
        let now = Utc::now();
        Some(
            div()
                .flex()
                .flex_none()
                .items_start()
                .gap(px(8.))
                .px(px(12.))
                .pb(px(4.))
                .child(button("range-earlier", "chevron-left", "The range before this one", range.shifted(true, now), cx))
                .child(div().flex().flex_col().flex_1().min_w_0().child(bars).child(scale))
                .when(!ends_now, |d| d.child(button("range-later", "chevron-right", "The range after this one", range.shifted(false, now), cx)))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(2.))
                        .child(button("zoom-out", "minus", "Zoom out: twice the range", range.zoomed(false), cx))
                        .child(button("zoom-in", "plus", "Zoom in: half the range", range.zoomed(true), cx)),
                )
                .when(open > 0, |d| {
                    d.child(
                        ui::icon_button("fold-all", "unfold", format!("Fold the {open} open entries"), Tone::Neutral, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.close_entries(cx))),
                    )
                }),
        )
    }

    fn results(&mut self, id: u64, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else { return div().into_any_element() };
        let waiting = |text: &'static str| {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_color(t.muted)
                .child(ui::spinning("refresh", 14., t.muted, "results-spin"))
                .child(text)
                .into_any_element()
        };
        let error = tab.error.clone().map(|error| match tab.retry {
            Some((_, at)) => SharedString::from(format!("{error} Asking again in {} s.", at.saturating_duration_since(Instant::now()).as_secs() + 1)),
            None => error,
        });
        let error = error.map(|error| div().flex_none().px(px(12.)).pb(px(8.)).child(ui::banner(error, Tone::Error, &t)));
        let body: AnyElement = if tab.project.is_empty() {
            let key = if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl+K" };
            ui::empty("cloud", "Choose a project", format!("Pick it in the toolbar, or press {key} and type its name."), &t).into_any_element()
        } else if tab.rows.is_empty() && tab.busy.is_some() {
            waiting("Running the query…")
        } else if tab.rows.is_empty() && matches!(self.auth, crate::app::Auth::Checking) {
            waiting("Signing in to Google Cloud…")
        } else if tab.rows.is_empty() && tab.error.is_some() {
            div().flex_1().into_any_element()
        } else if tab.rows.is_empty() && tab.ran.is_none() {
            ui::empty("play", "Run the query", "Nothing was asked yet.", &t).into_any_element()
        } else if tab.rows.is_empty() {
            ui::empty("search", "No entries match", "Widen the time range or loosen the query.", &t).into_any_element()
        } else {
            let header = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(24.))
                .pl(px(28.))
                .pr(px(12.))
                .border_t_1()
                .border_b_1()
                .border_color(t.border_variant)
                .text_size(px(theme::TINY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.placeholder)
                .child(div().flex().flex_none().justify_center().w(px(SEVERITY)).child("SEVERITY"))
                .child(div().flex_none().w(px(TIME)).child("TIME"))
                .child("SUMMARY")
                .children(self.settings.summary_fields.iter().enumerate().map(|(i, path)| {
                    let path = path.clone();
                    let name = field_name(&path);
                    div()
                        .id(("summary-field", i))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(3.))
                        .h(px(18.))
                        .px(px(6.))
                        .rounded(px(theme::RADIUS))
                        .bg(Tone::Accent.background(&t))
                        .text_color(Tone::Accent.text(&t))
                        .font_family(theme::MONO)
                        .font_weight(FontWeight::NORMAL)
                        .cursor_pointer()
                        .hover(move |s| s.opacity(0.75))
                        .tooltip(ui::tip(format!("Remove {name} from the summary line")))
                        .child(short_name(&path).to_string())
                        .child(ui::icon("x", 10., Tone::Accent.text(&t)))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_summary_field(&path, cx)))
                }));
            let list = uniform_list(
                ElementId::NamedInteger("results".into(), id),
                tab.rows.len(),
                cx.processor(move |this: &mut Workspace, range: std::ops::Range<usize>, window, cx| this.rows(id, range, window, cx)),
            )
            .track_scroll(&tab.list)
            .flex_1()
            .min_h_0();
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(header)
                .child(div().relative().flex().flex_col().flex_1().min_h_0().child(list).child(tab.bar.bar(&t)))
                .into_any_element()
        };
        div().flex().flex_col().flex_1().min_h_0().children(error).child(body).into_any_element()
    }

    /// The list's lines in `range`.
    fn rows(&mut self, id: u64, range: std::ops::Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        // A line of a uniform list is as wide as its content unless it is told its width.
        let width = f32::from(window.viewport_size().width) - if self.sidebar_open { theme::SIDEBAR } else { 0. };
        let local = self.settings.local_time;
        // What the list shows is marked on the timeline, which was drawn before the list: a
        // change is drawn in the next frame.
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            let entry = |row: usize| match tab.rows.get(row)? {
                Row::Entry(entry) | Row::Tools(entry) | Row::Json(entry, _) => Some(*entry),
                Row::More => tab.entries.len().checked_sub(1),
            };
            let seen = entry(range.start).zip(entry(range.end.saturating_sub(1).max(range.start)));
            if seen != tab.seen {
                tab.seen = seen;
                cx.notify();
            }
        }
        let fields = &self.settings.summary_fields;
        // A line that is no longer where it was (folded, pushed by new entries) tells nothing
        // when the pointer leaves it.
        if let Some((_, entry, path, row)) = self.over.as_ref().filter(|over| over.0 == id) {
            let still = self.tabs.iter().find(|tab| tab.id == id).is_some_and(|tab| match tab.rows.get(*row) {
                Some(Row::Json(index, line)) => tab.entries[*index].id == *entry && tab.entries[*index].lines.get(*line).is_some_and(|line| line.path == *path),
                _ => false,
            });
            if !still {
                self.over = None;
            }
        }
        let over = self.over.clone();
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else { return Vec::new() };
        let mut out = Vec::with_capacity(range.len());
        for index in range {
            let Some(row) = tab.rows.get(index).copied() else { continue };
            let at = |entry: usize| At { tab: id, index: entry, id: tab.entries[entry].id.clone() };
            out.push(match row {
                Row::Entry(entry) => entry_row(&t, width, index, at(entry), &tab.entries[entry], fields, local, cx),
                Row::Tools(entry) => tools_row(&t, width, index, at(entry), &tab.entries[entry], cx),
                Row::Json(entry, line) => match tab.entries[entry].lines.get(line) {
                    Some(json) => {
                        let at = at(entry);
                        let lit = json.spans && over.as_ref().is_some_and(|(tab, id, path, _)| *tab == at.tab && *id == at.id && *path == json.path);
                        json_row(&t, width, index, at, json, fields.contains(&json.path), lit, cx)
                    }
                    None => div().h(px(ROW)).into_any_element(),
                },
                Row::More => {
                    // The end of what is loaded came into view: the next page is asked for,
                    // unless the last one came empty (a long scan goes on only when asked), the
                    // last request failed, or one refused for quota waits to be sent again.
                    if tab.busy.is_none() && !tab.stalled && !tab.failed && tab.retry.is_none() {
                        cx.spawn(async move |this, cx| {
                            let _ = this.update(cx, |this, cx| this.load_older(id, cx));
                        })
                        .detach();
                    }
                    let label = if tab.failed {
                        "The last request failed — load older entries"
                    } else if tab.stalled {
                        "Nothing in the part scanned so far — keep scanning older entries"
                    } else if tab.retry.is_some() {
                        "Logging refused the request for quota — ask again now"
                    } else {
                        "Load older entries"
                    };
                    more_row(&t, width, index, id, tab.busy == Some(Mode::Older), label, cx)
                }
            });
        }
        out
    }
}

/// The width of the time column.
const TIME: f32 = 190.;
/// The severity column.
const SEVERITY: f32 = 58.;

fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => format!("{first}{}", chars.as_str().to_lowercase()),
        None => String::new(),
    }
}

fn row_id(index: usize) -> ElementId {
    ElementId::NamedInteger("row".into(), index as u64)
}

/// A small button inside a line of the list.
fn mini(id: &'static str, icon: &'static str, label: &'static str, t: &Theme) -> Stateful<Div> {
    let t = *t;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .h(px(20.))
        .px(px(6.))
        .rounded(px(theme::RADIUS))
        .font_family(theme::FONT)
        .text_size(px(theme::TINY))
        .text_color(t.muted)
        .cursor_pointer()
        .hover(move |s| s.bg(t.element_hover).text_color(t.text))
        .child(ui::icon(icon, 12., t.muted))
        .child(label)
}

fn entry_row(t: &Theme, width: f32, index: usize, at: At, entry: &Entry, fields: &[String], local: bool, cx: &mut Context<Workspace>) -> AnyElement {
    let t = *t;
    let tone = entry.severity.tone();
    let tint = match tone {
        Tone::Error => Some(t.error_background.opacity(0.07)),
        Tone::Warning => Some(t.warning_background.opacity(0.06)),
        _ => None,
    };
    let mark = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(SEVERITY))
        .h(px(18.))
        .rounded(px(theme::RADIUS))
        .font_family(theme::FONT)
        .text_size(px(theme::TINY))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tone.text(&t))
        .when(entry.severity != Severity::Default, |d| d.bg(tone.background(&t)))
        .child(entry.severity.label());
    let key = format!("entry-{}-{index}", at.tab);
    div()
        .id(row_id(index))
        .w(px(width))
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(ROW))
        .pl(px(8.))
        .pr(px(12.))
        .border_b_1()
        .border_color(t.border_variant.opacity(0.5))
        .font_family(theme::MONO)
        .text_size(px(theme::SMALL))
        .cursor_pointer()
        .when_some(tint, |d, tint| d.bg(tint))
        .when(entry.open, |d| d.bg(t.element_selected.opacity(0.6)))
        .hover(move |s| s.bg(t.element_hover.opacity(0.7)))
        .child(ui::icon(if entry.open { "chevron-down" } else { "chevron-right" }, 12., t.muted))
        .child(mark)
        .child(div().flex_none().w(px(TIME)).text_color(t.muted).child(selectable(format!("{key}-time"), stamp(entry.time, local), t.selection).keep_cursor()))
        .children(entry.chips.iter().map(|(text, tone)| ui::badge(text.clone(), *tone, &t).font_family(theme::MONO)))
        .children(entry.added(fields).into_iter().map(|text| ui::badge(text, Tone::Accent, &t).font_family(theme::MONO)))
        .child(div().flex_1().min_w_0().truncate().text_color(t.text).child(selectable(key, entry.summary.clone(), t.selection).keep_cursor()))
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some((tab, index)) = this.entry_at(&at) {
                tab.entries[index].toggle();
                tab.reindex();
            }
            cx.notify();
        }))
        .into_any_element()
}

fn tools_row(t: &Theme, width: f32, index: usize, at: At, entry: &Entry, cx: &mut Context<Workspace>) -> AnyElement {
    let t = *t;
    let json = entry.pretty();
    let time = entry.time;
    let folded = !entry.folded.is_empty();
    div()
        .id(row_id(index))
        .w(px(width))
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(ROW))
        .pl(px(30.))
        .pr(px(12.))
        .bg(t.surface)
        .child(mini("copy", "copy", "Copy JSON", &t).on_click(cx.listener(move |this, _, _, cx| this.copy(json.clone(), cx))))
        .child(
            mini("fold", "unfold", if folded { "Expand nested fields" } else { "Collapse nested fields" }, &t).on_click(cx.listener({
                let at = at.clone();
                move |this, _, _, cx| {
                    if let Some((tab, index)) = this.entry_at(&at) {
                        tab.entries[index].fold_nested();
                        tab.reindex();
                    }
                    cx.notify();
                }
            })),
        )
        .when_some(time, |d, time| {
            d.child(
                mini("around", "clock", "Show ±5 min around", &t)
                    .tooltip(ui::tip("Run the query again in the ten minutes around this entry"))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_range(Range::Around(time, 300), cx))),
            )
        })
        .into_any_element()
}

/// One line of an open entry. `lit`: the pointer is over another line of the same string.
fn json_row(t: &Theme, width: f32, index: usize, at: At, line: &JsonLine, added: bool, lit: bool, cx: &mut Context<Workspace>) -> AnyElement {
    let t = *t;
    let group = SharedString::from(format!("json-{index}"));
    let color = match line.kind {
        Kind::Str | Kind::More => t.success,
        Kind::Num => t.warning,
        Kind::Word => t.accent,
        Kind::Open | Kind::Close | Kind::Folded => t.muted,
    };
    let fold: AnyElement = match line.kind {
        Kind::Open | Kind::Folded => {
            let (at, path) = (at.clone(), line.path.clone());
            div()
                .id("fold")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(16.))
                .rounded(px(theme::RADIUS))
                .cursor_pointer()
                .hover(move |s| s.bg(t.element_hover))
                .child(ui::icon(if line.kind == Kind::Open { "chevron-down" } else { "chevron-right" }, 11., t.muted))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some((tab, index)) = this.entry_at(&at) {
                        tab.entries[index].fold(&path);
                        tab.reindex();
                    }
                    cx.notify();
                }))
                .into_any_element()
        }
        _ => div().flex_none().size(px(16.)).into_any_element(),
    };
    // A string in several lines is one value: its buttons, on its first line, show while the
    // pointer is over any of them.
    let mut actions = div().flex().flex_none().items_center().gap(px(2.)).when(!lit, |d| d.invisible()).group_hover(group.clone(), |s| s.visible());
    let whole = line.spans.then(|| (at.tab, at.id.clone(), line.path.clone(), index));
    // Every line of such a string keeps the same room for them, so the lines end together.
    if line.spans {
        actions = actions.w(px(104.)).justify_end();
    }
    if let Some(path) = &line.time {
        let (path, value) = (path.clone(), line.raw.clone());
        actions = actions.child(ui::icon_button("range", "clock", "Show entries around this time…", Tone::Neutral, &t).on_click(cx.listener(
            move |this, event: &gpui::ClickEvent, window, cx| {
                // A date has one range, its day; a time asks how far around it.
                if let Some(day) = lql::day(&path, &value) {
                    this.set_time_range(&path, &day, cx);
                    return;
                }
                let (path, value) = (path.clone(), value.clone());
                this.open_menu(
                    "time-range",
                    REACHES.iter().map(|(value, label)| Opt::new(*value, *label)).collect(),
                    240.,
                    event.position(),
                    Rc::new(move |this, option, _, cx| {
                        let range = parse_reach(&option.value).and_then(|(before, after)| lql::span(&path, &value, before, after));
                        match range {
                            Some(range) => this.set_time_range(&path, &range, cx),
                            None => this.toast(Tone::Warning, "Type a span such as 30s, 10m or 2h; -10m is before, +10m after.", cx),
                        }
                    }),
                    window,
                    cx,
                );
            },
        )));
    }
    if let Some(filter) = &line.filter {
        let (show, hide) = (filter.clone(), format!("NOT {filter}"));
        // The hint reads as the value does; the query gets the quotes inside it escaped.
        let filter = filter.replace("\\\"", "\"").replace("\\\\", "\\");
        actions = actions
            .child(
                ui::icon_button("show", "filter", format!("Show matching entries:  {filter}"), Tone::Neutral, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.add_condition(&show, cx))),
            )
            .child(
                ui::icon_button("hide", "minus", format!("Hide matching entries:  NOT {filter}"), Tone::Neutral, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.add_condition(&hide, cx))),
            );
    }
    if matches!(line.kind, Kind::Str | Kind::Num | Kind::Word) {
        let path = line.path.clone();
        let name = field_name(&path);
        actions = actions.child(if added {
            ui::icon_button("summary", "list", format!("Remove {name} from the summary line"), Tone::Accent, &t)
        } else {
            ui::icon_button("summary", "list", format!("Add {name} to the summary line"), Tone::Neutral, &t)
        }
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_summary_field(&path, cx))));
    }
    if !matches!(line.kind, Kind::Close | Kind::More) {
        let raw = line.raw.clone();
        actions = actions.child(
            ui::icon_button("copy", "copy", "Copy the value", Tone::Neutral, &t)
                .on_click(cx.listener(move |this, _, _, cx| this.copy(raw.to_string(), cx))),
        );
    }
    div()
        .id(row_id(index))
        .group(group)
        .w(px(width))
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(ROW))
        .pl(px(30. + line.depth as f32 * 16.))
        .pr(px(12.))
        .bg(if lit { t.element_selected.opacity(0.7) } else { t.surface })
        .when_some(whole, |d, whole| {
            d.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.over = Some(whole.clone());
                } else if this.over.as_ref() == Some(&whole) {
                    this.over = None;
                }
                cx.notify();
            }))
        })
        .font_family(theme::MONO)
        .text_size(px(theme::SMALL))
        // The rows sit on `surface`, where `element_hover` is nearly the same shade.
        .hover(move |s| s.bg(t.element_selected.opacity(0.7)))
        .child(fold)
        // A string's further lines start under its first: the name takes its room unseen.
        .when_some(line.key.clone(), |d, key| d.child(div().flex_none().text_color(t.text).when(line.kind == Kind::More, |d| d.invisible()).child(format!("{key}:"))))
        .child(
            div().flex().items_center().h_full().flex_1().min_w_0().truncate().pl(px(4.)).text_color(color).child(selectable(
                format!("json-{}-{index}", at.tab),
                line.text.clone(),
                t.selection,
            )),
        )
        .child(actions)
        .into_any_element()
}

fn more_row(t: &Theme, width: f32, index: usize, tab: u64, loading: bool, label: &'static str, cx: &mut Context<Workspace>) -> AnyElement {
    let t = *t;
    let line = div().id(row_id(index)).w(px(width)).flex().items_center().justify_center().gap(px(8.)).h(px(ROW)).text_size(px(theme::SMALL)).text_color(t.muted);
    if loading {
        return line.child(ui::spinning("refresh", 12., t.muted, "more-spin")).child("Loading older entries…").into_any_element();
    }
    line.child(mini("more", "download", label, &t).on_click(cx.listener(move |this, _, _, cx| this.load_older(tab, cx)))).into_any_element()
}

// The sidebar

pub fn sidebar(ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> Div {
    let t = ws.theme;
    let section = |index: usize, title: &'static str, collapsed: bool, cx: &mut Context<Workspace>| {
        div()
            .id(ElementId::NamedInteger("section".into(), index as u64))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(26.))
            .px(px(8.))
            .cursor_pointer()
            .text_size(px(theme::SMALL))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.text)
            .hover(move |s| s.bg(t.element_hover))
            .child(ui::icon(if collapsed { "chevron-right" } else { "chevron-down" }, 13., t.muted))
            .child(title)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.collapsed[index] = !this.collapsed[index];
                cx.notify();
            }))
    };
    let hint = |text: &'static str| div().flex_none().px(px(25.)).py(px(4.)).text_size(px(theme::SMALL)).text_color(t.placeholder).child(text);
    let item = move |id: ElementId| {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.))
            .h(px(24.))
            .pl(px(25.))
            .pr(px(10.))
            .cursor_pointer()
            .text_size(px(theme::SMALL))
            .text_color(t.muted)
            .hover(move |s| s.bg(t.element_hover).text_color(t.text))
    };

    let mut column = div().id("sidebar-scroll").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().py(px(6.));
    column = column.child(section(0, "Fields", ws.collapsed[0], cx));
    if !ws.collapsed[0] {
        let facets = ws.tab().map(|tab| &tab.facets[..]).unwrap_or_default();
        if facets.iter().all(|facet| facet.items.is_empty()) {
            column = column.child(hint("Counts of the loaded entries appear here."));
        }
        let mut n = 0;
        for facet in facets.iter().filter(|facet| !facet.items.is_empty()) {
            column = column.child(div().flex_none().pl(px(25.)).pt(px(8.)).pb(px(3.)).child(ui::caption(facet.title, &t)));
            for (value, count, condition) in &facet.items {
                n += 1;
                let condition = condition.clone();
                let tone = Severity::from_name(value).filter(|_| facet.title == "Severity").map(|s| s.tone());
                column = column.child(
                    item(ElementId::NamedInteger("facet".into(), n))
                        .when_some(tone, |d, tone| d.child(div().flex_none().size(px(7.)).rounded_full().bg(tone.text(&t))))
                        .child(div().flex_1().min_w_0().truncate().child(value.clone()))
                        .child(div().flex_none().text_size(px(theme::TINY)).text_color(t.placeholder).child(grouped(*count)))
                        .tooltip(ui::tip(format!("Add to the query:  {condition}")))
                        .on_click(cx.listener(move |this, _, _, cx| this.add_condition(&condition, cx))),
                );
            }
        }
    }
    column = column.child(div().flex_none().h(px(10.))).child(section(2, "Summary line", ws.collapsed[2], cx));
    if !ws.collapsed[2] {
        let add = ws.input(
            "summary-add",
            "Add a field: jsonPayload.app",
            Input { mono: true, on_enter: Some(run(|this, _, cx| this.add_typed_summary_field(cx))), ..Default::default() },
            window,
            cx,
        );
        column = column.child(div().flex().flex_none().pl(px(25.)).pr(px(10.)).py(px(4.)).child(add));
        if ws.settings.summary_fields.is_empty() {
            column = column.child(hint("Fields whose values every entry shows before its summary. Add one here, or with the list button on a field of an open entry."));
        }
        let count = ws.settings.summary_fields.len();
        for (index, path) in ws.settings.summary_fields.iter().enumerate() {
            let name = field_name(path);
            let path = path.clone();
            column = column.child(
                item(ElementId::NamedInteger("summary-item".into(), index as u64))
                    .h(px(38.))
                    .cursor_default()
                    .pr(px(6.))
                    .gap(px(2.))
                    .child(
                        div()
                            .id(("summary-name", index))
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_family(theme::MONO).text_size(px(theme::SMALL)).text_color(t.text).child(short_name(&path).to_string()))
                            .child(div().truncate().font_family(theme::MONO).text_size(px(theme::TINY)).text_color(t.placeholder).child(name.clone()))
                            .tooltip(ui::tip(name.clone())),
                    )
                    .when(index > 0, |d| {
                        d.child(
                            ui::icon_button(format!("summary-up-{index}"), "sort-up", "Show it earlier in the line", Tone::Neutral, &t)
                                .on_click(cx.listener(move |this, _, _, cx| this.raise_summary_field(index, cx))),
                        )
                    })
                    .child(
                        ui::icon_button(format!("summary-remove-{index}"), "x", format!("Remove {name} from the summary line"), Tone::Neutral, &t)
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_summary_field(&path, cx))),
                    ),
            );
        }
        if count > 1 {
            column = column.child(
                item("summary-clear".into()).text_size(px(theme::TINY)).text_color(t.placeholder).child("Remove all").on_click(cx.listener(|this, _, _, cx| {
                    this.settings.summary_fields.clear();
                    this.settings.save();
                    cx.notify();
                })),
            );
        }
    }
    column = column.child(div().flex_none().h(px(10.))).child(section(1, "History", ws.collapsed[1], cx));
    if !ws.collapsed[1] {
        if ws.settings.history.is_empty() {
            column = column.child(hint("The queries you run are kept here."));
        }
        for (index, past) in ws.settings.history.iter().enumerate() {
            let (project, query) = (past.project.clone(), past.query.clone());
            let headline = lql::headline(&query).to_string();
            let tip: String = query.lines().take(12).collect::<Vec<_>>().join("\n");
            column = column.child(
                item(ElementId::NamedInteger("past".into(), index as u64))
                    .h(px(38.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_family(theme::MONO).text_size(px(theme::TINY)).child(headline))
                            .child(div().truncate().text_size(px(theme::TINY)).text_color(t.placeholder).child(project.clone())),
                    )
                    .tooltip(ui::tip(tip))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(tab) = this.tab_mut() else { return };
                        tab.editor.set(&query);
                        if !project.is_empty() && project != tab.project {
                            tab.project = project.clone();
                            tab.log_names = None;
                        }
                        this.run_query(cx);
                    })),
            );
        }
    }
    div().flex().flex_col().flex_none().w(px(theme::SIDEBAR)).bg(t.surface).border_r_1().border_color(t.border_variant).child(column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_typed_and_worded() {
        let now = DateTime::parse_from_rfc3339("2026-12-01T12:00:00Z").unwrap().with_timezone(&Utc);
        let at = |minutes: i64| now - chrono::Duration::minutes(minutes);
        assert_eq!(scale_time(now, 3_600_000_000, false), "12:00:00 Z");
        assert_eq!(scale_time(now, 2_000_000, false), "12:00:00.000 Z");
        assert_eq!(scale_time(now, 172_800_000_000, false), "12-01 12:00 Z");
        assert_eq!(Range::Last(3600).zoomed(true), Range::Last(1800));
        assert_eq!(Range::Last(1).zoomed(true), Range::Last(1));
        assert_eq!(Range::Around(now, 600).zoomed(false), Range::Around(now, 1200));
        assert_eq!(Range::Last(LONGEST).zoomed(false), Range::Last(LONGEST));
        // The hour before the last hour, then back: what would pass now is the last hour again.
        assert_eq!(Range::Last(3600).shifted(true, now), Range::Around(at(90), 1800));
        assert_eq!(Range::Around(at(90), 1800).shifted(false, now), Range::Last(3600));
        assert_eq!(Range::Around(at(600), 1800).shifted(false, now), Range::Around(at(540), 1800));
        assert_eq!(parse_reach("±5m"), Some((300, 300)));
        assert_eq!(parse_reach("30s"), Some((30, 30)));
        assert_eq!(parse_reach("-10m"), Some((600, 0)));
        assert_eq!(parse_reach("+2h"), Some((0, 7200)));
        assert_eq!(parse_reach("later"), None);
        assert!(REACHES.iter().all(|(value, _)| parse_reach(value).is_some()));
        assert_eq!(
            with_range("a=1\nt>=\"x\"\nt<=\"y\"\ntt>=3\n", "t", "t>=\"p\"\nt<=\"q\""),
            "a=1\ntt>=3\nt>=\"p\"\nt<=\"q\""
        );
        assert_eq!(parse_span("90m"), Some(5400));
        assert_eq!(parse_span(" 36 H "), Some(129_600));
        assert_eq!(parse_span("45s"), Some(45));
        assert_eq!(parse_span("10"), Some(600));
        assert_eq!(parse_span("2w"), Some(1_209_600));
        assert_eq!(parse_span("soon"), None);
        assert_eq!(parse_span("0m"), None);
        assert_eq!(Range::Last(2700).label(false), "Last 45 minutes");
        assert_eq!(Range::Last(5400).label(false), "Last 90 min");
        assert_eq!(Range::Last(45).label(false), "Last 45 s");
        let at = DateTime::parse_from_rfc3339("2026-11-30T23:24:02.197872Z").unwrap().with_timezone(&Utc);
        assert_eq!(Range::Around(at, 300).label(false), "±5 min around 23:24:02 Z");
        assert_eq!(stamp(Some(at), false), "2026-11-30 23:24:02.197 Z");
        assert_eq!(grouped(48_647_796), "48,647,796");
        assert_eq!(grouped(999), "999");
    }

    #[test]
    fn a_query_is_encoded_for_the_console() {
        assert_eq!(encode("jsonPayload._.app=\"pcc\"\n-- x"), "jsonPayload._.app%3D%22pcc%22%0A--%20x");
    }
}
