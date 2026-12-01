//! A log entry as the list shows it: its severity, time and one-line summary, the lines of its
//! JSON when it is open, and the Logging query language (LQL) that selects what is clicked.

use crate::ui::Tone;
use chrono::{DateTime, Utc};
use gpui::SharedString;
use serde_json::Value;
use std::collections::HashSet;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    Default,
    Debug,
    Info,
    Notice,
    Warning,
    Error,
    Critical,
    Alert,
    Emergency,
}

impl Severity {
    pub const ALL: [Severity; 9] = [
        Severity::Default,
        Severity::Debug,
        Severity::Info,
        Severity::Notice,
        Severity::Warning,
        Severity::Error,
        Severity::Critical,
        Severity::Alert,
        Severity::Emergency,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Severity::Default => "DEFAULT",
            Severity::Debug => "DEBUG",
            Severity::Info => "INFO",
            Severity::Notice => "NOTICE",
            Severity::Warning => "WARNING",
            Severity::Error => "ERROR",
            Severity::Critical => "CRITICAL",
            Severity::Alert => "ALERT",
            Severity::Emergency => "EMERGENCY",
        }
    }

    pub fn from_name(name: &str) -> Option<Severity> {
        Severity::ALL.into_iter().find(|s| s.name().eq_ignore_ascii_case(name.trim()))
    }

    /// The mark in the list's first column.
    pub fn letter(self) -> &'static str {
        match self {
            Severity::Default => "·",
            Severity::Debug => "D",
            Severity::Info => "I",
            Severity::Notice => "N",
            Severity::Warning => "W",
            Severity::Error => "E",
            Severity::Critical => "C",
            Severity::Alert => "A",
            Severity::Emergency => "!",
        }
    }

    pub fn tone(self) -> Tone {
        match self {
            Severity::Default | Severity::Debug => Tone::Neutral,
            Severity::Info | Severity::Notice => Tone::Accent,
            Severity::Warning => Tone::Warning,
            _ => Tone::Error,
        }
    }
}

/// What a JSON line holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// An object or array that is open: its children follow, then a `Close`.
    Open,
    /// An object or array folded into one line.
    Folded,
    Close,
    Str,
    Num,
    /// `true`, `false`, `null`.
    Word,
}

/// One line of an open entry's JSON.
#[derive(Clone, Debug)]
pub struct JsonLine {
    pub depth: usize,
    /// The field's name, or the index in an array.
    pub key: Option<SharedString>,
    pub kind: Kind,
    /// The value as drawn (`"text"`, `42`, `{`, `{…} 3 fields`).
    pub text: SharedString,
    /// The value as copied: a string without its quotes, a container as JSON.
    pub raw: SharedString,
    /// Where the line is in the entry, for folding (`/jsonPayload/_`).
    pub path: String,
    /// The LQL comparison that selects entries with this value (`jsonPayload._.app="pcc"`).
    pub filter: Option<String>,
}

pub struct Entry {
    pub json: Value,
    pub id: String,
    pub time: Option<DateTime<Utc>>,
    pub severity: Severity,
    /// Short facts before the summary: an HTTP request's method, status, size and time.
    pub chips: Vec<(SharedString, Tone)>,
    pub summary: SharedString,
    pub resource: SharedString,
    /// The log's id (`run.googleapis.com/stdout`), without its project.
    pub log: SharedString,
    pub open: bool,
    /// The folded containers, by path.
    pub folded: HashSet<String>,
    /// The JSON's lines while the entry is open.
    pub lines: Rc<Vec<JsonLine>>,
}

/// The summary is one line of the list: a long payload is cut.
const SUMMARY: usize = 600;

fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(SUMMARY));
    for c in text.chars().take(SUMMARY) {
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

/// Bytes as the console words them: `4.82 KiB`.
fn size(bytes: f64) -> String {
    if bytes < 1024. {
        format!("{bytes} B")
    } else if bytes < 1024. * 1024. {
        format!("{:.2} KiB", bytes / 1024.)
    } else {
        format!("{:.2} MiB", bytes / 1024. / 1024.)
    }
}

/// A duration of the API (`0.170s`) as `170 ms`.
fn latency(text: &str) -> String {
    match text.trim_end_matches('s').parse::<f64>() {
        Ok(seconds) if seconds < 1. => format!("{} ms", (seconds * 1000.).round()),
        Ok(seconds) => format!("{seconds:.2} s"),
        Err(_) => text.to_string(),
    }
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str().and_then(|s| s.parse().ok()))
}

/// The value with every object's fields in alphabetical order, as the console shows an entry
/// (the API's own order depends on how the entry was written).
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut fields: Vec<(String, Value)> = fields.into_iter().collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(fields.into_iter().map(|(key, value)| (key, sorted(value))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

impl Entry {
    pub fn new(json: Value) -> Entry {
        let json = sorted(json);
        let text = |key: &str| json.get(key).and_then(Value::as_str).unwrap_or_default();
        let time = DateTime::parse_from_rfc3339(text("timestamp")).ok().map(|t| t.with_timezone(&Utc));
        let severity = Severity::from_name(text("severity")).unwrap_or(Severity::Default);
        let log = text("logName").split_once("/logs/").map_or("", |(_, id)| id).replace("%2F", "/");
        let resource = json.pointer("/resource/type").and_then(Value::as_str).unwrap_or_default().to_string();
        let mut chips = Vec::new();
        let mut summary = String::new();
        if let Some(request) = json.get("httpRequest").filter(|r| r.is_object()) {
            let field = |key: &str| request.get(key).and_then(Value::as_str).unwrap_or_default();
            if !field("requestMethod").is_empty() {
                chips.push((field("requestMethod").to_string().into(), Tone::Neutral));
            }
            if let Some(status) = request.get("status").and_then(number).filter(|s| *s > 0.) {
                let tone = if status >= 500. {
                    Tone::Error
                } else if status >= 400. {
                    Tone::Warning
                } else {
                    Tone::Neutral
                };
                chips.push((format!("{status}").into(), tone));
            }
            if let Some(bytes) = request.get("responseSize").and_then(number) {
                chips.push((size(bytes).into(), Tone::Neutral));
            }
            if !field("latency").is_empty() {
                chips.push((latency(field("latency")).into(), Tone::Accent));
            }
            summary = field("requestUrl").to_string();
        }
        if let Some(audit) = json.get("protoPayload").filter(|p| p.is_object()) {
            let field = |key: &str| audit.get(key).and_then(Value::as_str).unwrap_or_default();
            if !field("serviceName").is_empty() {
                chips.push((field("serviceName").trim_end_matches(".googleapis.com").to_string().into(), Tone::Neutral));
            }
            let who = audit.pointer("/authenticationInfo/principalEmail").and_then(Value::as_str).unwrap_or_default();
            let parts = [field("methodName"), field("resourceName"), who];
            summary = parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  ");
            if summary.is_empty() {
                summary = audit.to_string();
            }
        }
        if summary.is_empty() {
            summary = match (json.get("textPayload"), json.get("jsonPayload")) {
                (Some(Value::String(text)), _) => text.clone(),
                (_, Some(payload)) => ["message", "msg", "MESSAGE"]
                    .iter()
                    .find_map(|key| payload.get(key).and_then(Value::as_str))
                    .map(str::to_string)
                    .unwrap_or_else(|| payload.to_string()),
                _ => String::new(),
            };
        }
        Entry {
            id: text("insertId").to_string(),
            time,
            severity,
            chips,
            summary: one_line(&summary).into(),
            resource: resource.into(),
            log: log.into(),
            open: false,
            folded: HashSet::new(),
            lines: Rc::default(),
            json,
        }
    }

    /// Opens or closes the entry.
    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.lay_out();
    }

    /// Folds or unfolds the container at `path`.
    pub fn fold(&mut self, path: &str) {
        if !self.folded.remove(path) {
            self.folded.insert(path.to_string());
        }
        self.lay_out();
    }

    /// Folds every nested field, or unfolds them all when some are folded.
    pub fn fold_nested(&mut self) {
        if self.folded.is_empty() {
            if let Some(fields) = self.json.as_object() {
                self.folded = fields.iter().filter(|(_, v)| v.is_object() || v.is_array()).map(|(k, _)| format!("/{k}")).collect();
            }
        } else {
            self.folded.clear();
        }
        self.lay_out();
    }

    fn lay_out(&mut self) {
        let mut lines = Vec::new();
        if self.open {
            if let Some(fields) = self.json.as_object() {
                for (key, value) in fields {
                    walk(value, Some(key.as_str().into()), 0, &format!("/{key}"), Some(segment(key)), &self.folded, &mut lines);
                }
            }
        }
        self.lines = Rc::new(lines);
    }

    pub fn pretty(&self) -> String {
        serde_json::to_string_pretty(&self.json).unwrap_or_default()
    }
}

fn walk(
    value: &Value,
    key: Option<SharedString>,
    depth: usize,
    path: &str,
    lql: Option<String>,
    folded: &HashSet<String>,
    out: &mut Vec<JsonLine>,
) {
    let (open, close, count, word) = match value {
        Value::Object(fields) => ("{", "}", fields.len(), if fields.len() == 1 { "field" } else { "fields" }),
        Value::Array(items) => ("[", "]", items.len(), if items.len() == 1 { "item" } else { "items" }),
        leaf => {
            let (kind, text, raw) = match leaf {
                Value::String(s) => (Kind::Str, format!("\"{}\"", one_line(s)), s.clone()),
                Value::Number(n) => (Kind::Num, n.to_string(), n.to_string()),
                other => (Kind::Word, other.to_string(), other.to_string()),
            };
            let filter = lql.and_then(|path| comparison(&path, leaf));
            out.push(JsonLine { depth, key, kind, text: text.into(), raw: raw.into(), path: path.to_string(), filter });
            return;
        }
    };
    let raw: SharedString = serde_json::to_string_pretty(value).unwrap_or_default().into();
    if count == 0 || folded.contains(path) {
        let text = if count == 0 { format!("{open}{close}") } else { format!("{open}…{close}  {count} {word}") };
        let kind = if count == 0 { Kind::Word } else { Kind::Folded };
        out.push(JsonLine { depth, key, kind, text: text.into(), raw, path: path.to_string(), filter: None });
        return;
    }
    out.push(JsonLine { depth, key, kind: Kind::Open, text: open.into(), raw, path: path.to_string(), filter: None });
    match value {
        Value::Object(fields) => {
            for (name, child) in fields {
                let lql = lql.as_ref().map(|parent| format!("{parent}.{}", segment(name)));
                walk(child, Some(name.as_str().into()), depth + 1, &format!("{path}/{name}"), lql, folded, out);
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                // LQL has no index: a comparison on a repeated field matches any of its values.
                walk(child, Some(index.to_string().into()), depth + 1, &format!("{path}/{index}"), lql.clone(), folded, out);
            }
        }
        _ => {}
    }
    out.push(JsonLine {
        depth,
        key: None,
        kind: Kind::Close,
        text: close.into(),
        raw: SharedString::default(),
        path: path.to_string(),
        filter: None,
    });
}

// The query language

/// A field name as a path segment: quoted unless it is a plain identifier.
fn segment(name: &str) -> String {
    let plain = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain { name.to_string() } else { quote(name) }
}

/// A string as an LQL literal.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `path="value"`, for the values a comparison can be written for.
fn comparison(path: &str, value: &Value) -> Option<String> {
    match value {
        // A whole stack trace is not something to compare with.
        Value::String(s) if s.chars().count() <= 400 => Some(match path {
            "severity" => format!("severity={s}"),
            _ => format!("{path}={}", quote(s)),
        }),
        Value::Number(n) => Some(format!("{path}={n}")),
        Value::Bool(b) => Some(format!("{path}={b}")),
        _ => None,
    }
}

/// What the query and the toolbar ask for, without the time range: the query as typed (its `--`
/// comments are LQL's own), then the text searched in all fields and the least severity, each on
/// its line (lines are joined by AND, which binds looser than OR). Empty when nothing is asked.
pub fn conditions(query: &str, search: &str, severity: Option<Severity>) -> String {
    let mut lines: Vec<String> = Vec::new();
    if has_conditions(query) {
        lines.push(query.trim_end().to_string());
    }
    if !search.trim().is_empty() {
        lines.push(quote(search.trim()));
    }
    if let Some(severity) = severity.filter(|s| *s != Severity::Default) {
        lines.push(format!("severity>={}", severity.name()));
    }
    lines.join("\n")
}

/// `conditions` within a time range: the filter sent to Logging.
pub fn within(conditions: &str, from: DateTime<Utc>, to: Option<DateTime<Utc>>) -> String {
    let stamp = |t: DateTime<Utc>| quote(&t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true));
    let mut filter = String::from(conditions);
    if !filter.is_empty() {
        filter.push('\n');
    }
    filter.push_str(&format!("timestamp>={}", stamp(from)));
    if let Some(to) = to {
        filter.push_str(&format!("\ntimestamp<={}", stamp(to)));
    }
    filter
}

#[cfg(test)]
fn compose(query: &str, search: &str, severity: Option<Severity>, from: DateTime<Utc>, to: Option<DateTime<Utc>>) -> String {
    within(&conditions(query, search, severity), from, to)
}

/// Whether the query has anything but comments and blank lines.
pub fn has_conditions(query: &str) -> bool {
    query.lines().any(|line| !line.trim().is_empty() && !line.trim_start().starts_with("--"))
}

/// The first line of a query that is not a comment: what a tab and the history call it.
pub fn headline(query: &str) -> &str {
    query.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with("--")).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_entry_is_summarized_by_its_payload() {
        let entry = Entry::new(json!({
            "insertId": "a1",
            "logName": "projects/p/logs/run.googleapis.com%2Fstdout",
            "resource": {"type": "cloud_run_revision"},
            "severity": "ERROR",
            "timestamp": "2026-11-30T23:24:02.197872Z",
            "jsonPayload": {"message": "line one\nline two", "_": {"app": "pcc"}},
        }));
        assert_eq!(entry.severity, Severity::Error);
        assert_eq!(entry.log.as_ref(), "run.googleapis.com/stdout");
        assert_eq!(entry.resource.as_ref(), "cloud_run_revision");
        assert_eq!(entry.summary.as_ref(), "line one line two");
        assert_eq!(entry.time.unwrap().timestamp_subsec_micros(), 197_872);

        let request = Entry::new(json!({
            "httpRequest": {"requestMethod": "GET", "status": 404, "responseSize": "2652", "latency": "0.170s", "requestUrl": "https://x/y"},
        }));
        let chips: Vec<&str> = request.chips.iter().map(|(text, _)| text.as_ref()).collect();
        assert_eq!(chips, ["GET", "404", "2.59 KiB", "170 ms"]);
        assert_eq!(request.chips[1].1, Tone::Warning);
        assert_eq!(request.summary.as_ref(), "https://x/y");
        assert_eq!(request.severity, Severity::Default);

        let text = Entry::new(json!({"textPayload": "plain"}));
        assert_eq!(text.summary.as_ref(), "plain");
        let bare = Entry::new(json!({"jsonPayload": {"a": 1}}));
        assert_eq!(bare.summary.as_ref(), r#"{"a":1}"#);
    }

    #[test]
    fn an_open_entry_is_laid_out_in_lines_that_fold() {
        let mut entry = Entry::new(json!({
            "jsonPayload": {"_": {"app": "pcc", "status": 200, "ok": true, "none": null}, "list": [{"k8s-pod/app": "x"}], "empty": {}},
            "severity": "INFO",
        }));
        assert!(entry.lines.is_empty());
        entry.toggle();
        let shown: Vec<String> = entry
            .lines
            .iter()
            .map(|l| format!("{}{}{}", "  ".repeat(l.depth), l.key.as_ref().map(|k| format!("{k}: ")).unwrap_or_default(), l.text))
            .collect();
        assert_eq!(
            shown,
            [
                "jsonPayload: {",
                "  _: {",
                "    app: \"pcc\"",
                "    none: null",
                "    ok: true",
                "    status: 200",
                "  }",
                "  empty: {}",
                "  list: [",
                "    0: {",
                "      k8s-pod/app: \"x\"",
                "    }",
                "  ]",
                "}",
                "severity: \"INFO\"",
            ]
        );
        let filter = |key: &str| entry.lines.iter().find(|l| l.key.as_deref() == Some(key)).and_then(|l| l.filter.clone());
        assert_eq!(filter("app").as_deref(), Some(r#"jsonPayload._.app="pcc""#));
        assert_eq!(filter("status").as_deref(), Some("jsonPayload._.status=200"));
        assert_eq!(filter("ok").as_deref(), Some("jsonPayload._.ok=true"));
        assert_eq!(filter("none"), None);
        assert_eq!(filter("k8s-pod/app").as_deref(), Some(r#"jsonPayload.list."k8s-pod/app"="x""#));
        assert_eq!(filter("severity").as_deref(), Some("severity=INFO"));

        entry.fold("/jsonPayload/_");
        assert_eq!(entry.lines[1].text.as_ref(), "{…}  4 fields");
        assert_eq!(entry.lines[1].kind, Kind::Folded);
        assert_eq!(entry.lines.len(), 10);
        entry.fold("/jsonPayload/_");
        assert_eq!(entry.lines.len(), 15);
        entry.fold_nested();
        assert_eq!(entry.lines.len(), 2);
        entry.fold_nested();
        assert_eq!(entry.lines.len(), 15);
        entry.toggle();
        assert!(entry.lines.is_empty());
    }

    #[test]
    fn the_filter_joins_the_query_with_what_the_toolbar_adds() {
        let from = DateTime::parse_from_rfc3339("2026-11-30T23:00:00Z").unwrap().with_timezone(&Utc);
        let to = from + chrono::Duration::minutes(45);
        let query = "-- jsonPayload._.app=\"matrix\"\njsonPayload._.app=\"pcc\" OR severity=ERROR\n";
        assert_eq!(
            compose(query, " not \"found\" ", Some(Severity::Warning), from, Some(to)),
            "-- jsonPayload._.app=\"matrix\"\njsonPayload._.app=\"pcc\" OR severity=ERROR\n\"not \\\"found\\\"\"\nseverity>=WARNING\n\
             timestamp>=\"2026-11-30T23:00:00.000000Z\"\ntimestamp<=\"2026-11-30T23:45:00.000000Z\""
        );
        // A query of comments only is no query: its last line would swallow what follows it.
        assert_eq!(compose("-- nothing\n  ", "", Some(Severity::Default), from, None), "timestamp>=\"2026-11-30T23:00:00.000000Z\"");
        assert_eq!(headline(query), "jsonPayload._.app=\"pcc\" OR severity=ERROR");
        assert_eq!(headline("-- only"), "");
    }
}
