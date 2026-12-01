//! The parts of the Logging query language (LQL) a client writes: literals, field paths,
//! comparisons, and the filter that joins a typed query with a time range.

use crate::Severity;
use chrono::{DateTime, Utc};
use serde_json::Value;

/// A field name as a path segment: quoted unless it is a plain identifier.
pub fn segment(name: &str) -> String {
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
pub fn comparison(path: &str, value: &Value) -> Option<String> {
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
