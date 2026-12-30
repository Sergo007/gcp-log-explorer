//! A log entry as the list shows it: its severity, time and one-line summary, the lines of its
//! JSON when it is open, each with the query-language comparison that selects what is clicked.

use crate::ui::Tone;
use chrono::{DateTime, Utc};
use gcp_logging_client::Severity;
use gcp_logging_client::lql::{comparison, is_time, segment};
use gpui::SharedString;
use serde_json::Value;
use std::collections::HashSet;
use std::rc::Rc;

/// How a severity is drawn.
pub trait SeverityLook {
    /// The word in the list's first column.
    fn label(self) -> &'static str;
    fn tone(self) -> Tone;
}

impl SeverityLook for Severity {
    fn label(self) -> &'static str {
        match self {
            Severity::Default => "·",
            Severity::Debug => "DEBUG",
            Severity::Info => "INFO",
            Severity::Notice => "NOTICE",
            Severity::Warning => "WARN",
            Severity::Error => "ERROR",
            Severity::Critical => "CRIT",
            Severity::Alert => "ALERT",
            Severity::Emergency => "EMERG",
        }
    }

    fn tone(self) -> Tone {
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
    /// A further line of a string that is long or has several lines.
    More,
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
    /// The field's LQL path when its value is a date or a time: a range can be asked around it.
    pub time: Option<String>,
    /// The line is one of several that show one string.
    pub spans: bool,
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
    /// The characters a line of the JSON has room for: longer strings go on in further lines.
    room: usize,
}

/// The lines one string is shown in at most.
const STRING_LINES: usize = 500;

/// A string as the open entry shows it: quoted, a line for each of its lines, and those longer
/// than `room` characters broken (after a space when one is near).
fn wrapped(text: &str, room: usize) -> Vec<String> {
    let room = room.max(1);
    let shown = format!("\"{}\"", text.replace("\r\n", "\n"));
    let mut out = Vec::new();
    for line in shown.split('\n') {
        let chars: Vec<char> = line.chars().flat_map(|c| std::iter::repeat_n(if c.is_control() { ' ' } else { c }, if c == '\t' { 4 } else { 1 })).collect();
        let mut rest = &chars[..];
        while rest.len() > room {
            let cut = rest[..room].iter().rposition(|c| *c == ' ').filter(|at| *at >= room / 2).map_or(room, |at| at + 1);
            out.push(rest[..cut].iter().collect());
            rest = &rest[cut..];
        }
        out.push(rest.iter().collect());
        if out.len() >= STRING_LINES {
            out.truncate(STRING_LINES);
            out.push("…".to_string());
            break;
        }
    }
    out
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

/// The value at a line's path (`/labels/run.googleapis.com/x/id`). A field's name may itself
/// hold a slash, so every field that the path can start with is tried.
pub fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(value);
    }
    let rest = path.strip_prefix('/')?;
    match value {
        Value::Object(fields) => fields.iter().find_map(|(name, child)| {
            // A path that was typed has a slash for every dot of a name (`field_path`).
            let typed = name.contains('.').then(|| name.replace('.', "/"));
            [Some(name.as_str()), typed.as_deref()].into_iter().flatten().find_map(|name| {
                let rest = rest.strip_prefix(name)?;
                if rest.is_empty() || rest.starts_with('/') { at(child, rest) } else { None }
            })
        }),
        Value::Array(items) => {
            let (index, rest) = rest.find('/').map_or((rest, ""), |cut| rest.split_at(cut));
            at(items.get(index.parse::<usize>().ok()?)?, rest)
        }
        _ => None,
    }
}

/// A field added to the summary line, named as LQL names it: `jsonPayload.app`.
pub fn field_name(path: &str) -> String {
    path.trim_start_matches('/').replace('/', ".")
}

/// The path of a field as it is typed: `jsonPayload.app`, `labels."run.googleapis.com/kind"`, or
/// already a path (`/jsonPayload/app`).
pub fn field_path(typed: &str) -> Option<String> {
    let typed = typed.trim().replace('"', "");
    let path = if typed.starts_with('/') { typed } else { format!("/{}", typed.replace('.', "/")) };
    let whole = path.len() > 1 && !path.ends_with('/') && !path.contains("//") && !path.contains(char::is_whitespace);
    whole.then_some(path)
}

/// The longest value shown in the summary line for an added field.
const ADDED: usize = 80;

impl Entry {
    /// What the entry holds in the fields added to the summary line; a field it lacks is left out.
    pub fn added(&self, fields: &[String]) -> Vec<SharedString> {
        let mut out = Vec::new();
        for path in fields {
            let text = match at(&self.json, path) {
                None | Some(Value::Null) => continue,
                Some(Value::String(text)) => text.clone(),
                Some(other) => other.to_string(),
            };
            let mut short: String = one_line(&text).chars().take(ADDED).collect();
            if text.chars().count() > ADDED {
                short.push('…');
            }
            out.push(short.into());
        }
        out
    }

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
            room: 100,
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

    /// Tells how many characters a line has room for; true when the lines changed with it.
    pub fn fit(&mut self, room: usize) -> bool {
        if self.room == room {
            return false;
        }
        self.room = room;
        self.lay_out();
        self.open
    }

    fn lay_out(&mut self) {
        let mut lines = Vec::new();
        if self.open {
            if let Some(fields) = self.json.as_object() {
                for (key, value) in fields {
                    walk(value, Some(key.as_str().into()), 0, &format!("/{key}"), Some(segment(key)), &self.folded, self.room, &mut lines);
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
    room: usize,
    out: &mut Vec<JsonLine>,
) {
    let (open, close, count, word) = match value {
        Value::Object(fields) => ("{", "}", fields.len(), if fields.len() == 1 { "field" } else { "fields" }),
        Value::Array(items) => ("[", "]", items.len(), if items.len() == 1 { "item" } else { "items" }),
        Value::String(text) => {
            // A level takes about three characters of the line, the name its own and a colon.
            let taken = depth * 3 + key.as_ref().map_or(0, |key| key.chars().count() + 1);
            let raw: SharedString = text.clone().into();
            let time = lql.clone().filter(|_| is_time(text));
            let filter = lql.and_then(|path| comparison(&path, value));
            let mut first = Some((filter, time));
            let pieces = wrapped(text, room.saturating_sub(taken).max(24));
            let spans = pieces.len() > 1;
            for piece in pieces {
                let kind = if first.is_some() { Kind::Str } else { Kind::More };
                let (filter, time) = first.take().unwrap_or_default();
                out.push(JsonLine { depth, key: key.clone(), kind, text: piece.into(), raw: raw.clone(), path: path.to_string(), filter, time, spans });
            }
            return;
        }
        leaf => {
            let (kind, text, raw) = match leaf {
                Value::Number(n) => (Kind::Num, n.to_string(), n.to_string()),
                other => (Kind::Word, other.to_string(), other.to_string()),
            };
            let time = lql.clone().filter(|_| leaf.as_str().is_some_and(is_time));
            let filter = lql.and_then(|path| comparison(&path, leaf));
            out.push(JsonLine { depth, key, kind, text: text.into(), raw: raw.into(), path: path.to_string(), filter, time, spans: false });
            return;
        }
    };
    let raw: SharedString = serde_json::to_string_pretty(value).unwrap_or_default().into();
    if count == 0 || folded.contains(path) {
        let text = if count == 0 { format!("{open}{close}") } else { format!("{open}…{close}  {count} {word}") };
        let kind = if count == 0 { Kind::Word } else { Kind::Folded };
        out.push(JsonLine { depth, key, kind, text: text.into(), raw, path: path.to_string(), filter: None, time: None, spans: false });
        return;
    }
    out.push(JsonLine { depth, key, kind: Kind::Open, text: open.into(), raw, path: path.to_string(), filter: None, time: None, spans: false });
    match value {
        Value::Object(fields) => {
            for (name, child) in fields {
                let lql = lql.as_ref().map(|parent| format!("{parent}.{}", segment(name)));
                walk(child, Some(name.as_str().into()), depth + 1, &format!("{path}/{name}"), lql, folded, room, out);
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                // LQL has no index: a comparison on a repeated field matches any of its values.
                walk(child, Some(index.to_string().into()), depth + 1, &format!("{path}/{index}"), lql.clone(), folded, room, out);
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
        filter: None, time: None, spans: false,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_long_string_goes_on_in_further_lines() {
        assert_eq!(wrapped("short", 40), ["\"short\""]);
        assert_eq!(wrapped("Traceback:\n  File \"a.py\"\n", 40), ["\"Traceback:", "  File \"a.py\"", "\""]);
        assert_eq!(wrapped("one two three four", 10), ["\"one two ", "three ", "four\""]);
        assert_eq!(wrapped("abcdefghijklmnop", 6), ["\"abcde", "fghijk", "lmnop\""]);
        let mut entry = Entry::new(json!({"jsonPayload": {"trace": "a\nb"}}));
        entry.toggle();
        let kinds: Vec<Kind> = entry.lines.iter().map(|line| line.kind).collect();
        assert_eq!(kinds, [Kind::Open, Kind::Str, Kind::More, Kind::Close]);
        assert_eq!(entry.lines[2].raw.as_ref(), "a\nb");
        assert!(entry.lines[2].filter.is_none());
    }

    #[test]
    fn fields_added_to_the_summary() {
        let entry = Entry::new(json!({
            "jsonPayload": {"app": "pcc", "n": 3, "list": [{"id": "a"}], "none": null},
            "labels": {"run.googleapis.com/kind": "job"},
        }));
        let fields = ["/jsonPayload/app", "/jsonPayload/missing", "/jsonPayload/n", "/jsonPayload/list/0/id", "/jsonPayload/none", "/labels/run.googleapis.com/kind"]
            .map(String::from);
        assert_eq!(entry.added(&fields), ["pcc", "3", "a", "job"]);
        assert_eq!(field_name("/jsonPayload/app"), "jsonPayload.app");
        // Typed by hand: dots, quotes, a name that holds dots and a slash.
        assert_eq!(field_path(" jsonPayload.app ").as_deref(), Some("/jsonPayload/app"));
        assert_eq!(field_path("/jsonPayload/app").as_deref(), Some("/jsonPayload/app"));
        assert_eq!(field_path("a..b"), None);
        assert_eq!(field_path("  "), None);
        let typed = field_path("labels.\"run.googleapis.com/kind\"").unwrap();
        assert_eq!(entry.added(&[typed]), ["job"]);
    }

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
}
