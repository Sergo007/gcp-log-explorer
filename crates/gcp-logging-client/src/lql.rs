//! The parts of the Logging query language (LQL) a client writes: literals, field paths,
//! comparisons, and the filter that joins a typed query with a time range.

use crate::Severity;
use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Timelike, Utc};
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

fn date(value: &str) -> Option<NaiveDate> {
    let value = value.trim();
    if value.len() == 10 { NaiveDate::parse_from_str(value, "%Y-%m-%d").ok() } else { None }
}

/// Whether the value is a date (`2026-12-01`) or a time (`2026-12-01T13:52:28.882644Z`).
pub fn is_time(value: &str) -> bool {
    date(value).is_some() || DateTime::parse_from_rfc3339(value.trim()).is_ok()
}

/// For a date: the two comparisons, one per line, that select that day.
pub fn day(path: &str, value: &str) -> Option<String> {
    let day = date(value)?;
    Some(format!("{path}>={}\n{path}<{}", quote(&day.to_string()), quote(&day.succ_opt()?.to_string())))
}

/// For a time: the two comparisons, one per line, that select from `before` seconds before it
/// to `after` seconds after it. The bounds are written the way the value is (the same digits of
/// a second, the same zone), because a payload's time is a string and strings compare as text.
pub fn span(path: &str, value: &str, before: i64, after: i64) -> Option<String> {
    let value = value.trim();
    let at = DateTime::parse_from_rfc3339(value).ok()?;
    let digits = value.split_once('.').map_or(0, |(_, rest)| rest.chars().take_while(char::is_ascii_digit).count().min(9));
    let zulu = value.ends_with(['Z', 'z']);
    let written = |at: DateTime<FixedOffset>| {
        let mut out = at.format("%Y-%m-%dT%H:%M:%S").to_string();
        if digits > 0 {
            out.push('.');
            out.push_str(&format!("{:09}", at.nanosecond() % 1_000_000_000)[..digits]);
        }
        if zulu { out.push('Z') } else { out.push_str(&at.format("%:z").to_string()) }
        quote(&out)
    };
    Some(format!("{path}>={}\n{path}<={}", written(at - Duration::seconds(before)), written(at + Duration::seconds(after))))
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
    fn a_time_gives_the_range_around_it() {
        assert_eq!(
            span("jsonPayload._.timestamp", "2026-12-01T13:52:28.882644Z", 60, 60).unwrap(),
            "jsonPayload._.timestamp>=\"2026-12-01T13:51:28.882644Z\"\njsonPayload._.timestamp<=\"2026-12-01T13:53:28.882644Z\""
        );
        assert_eq!(span("t", "2026-12-31T23:59:30+02:00", 0, 300).unwrap(), "t>=\"2026-12-31T23:59:30+02:00\"\nt<=\"2027-01-01T00:04:30+02:00\"");
        assert_eq!(span("t", "2026-12-01T00:00:10Z", 30, 0).unwrap(), "t>=\"2026-11-30T23:59:40Z\"\nt<=\"2026-12-01T00:00:10Z\"");
        assert_eq!(day("day", "2026-12-31").unwrap(), "day>=\"2026-12-31\"\nday<\"2027-01-01\"");
        assert!(is_time("2026-12-31") && is_time("2026-12-01T13:52:28Z"));
        assert!(!is_time("post_pcc_webhook_dispatch") && !is_time("23556201860017491"));
        assert_eq!(span("name", "2026-12-31", 60, 60), None);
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
