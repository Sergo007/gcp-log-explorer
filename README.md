# gcp-log-explorer

A native Logs Explorer for Google Cloud Logging: what the Cloud console's Logs Explorer page does, in one
desktop window. Built the way `trnzt-admin` is (`cybx-plutform-admin-panel`): drawn with
[GPUI Fast](https://github.com/longbridge/gpui-fast), no web view, Zed's look (One Dark / One Light, IBM Plex Sans,
Lilex). The Google clients are the [Google Cloud Client Libraries for Rust](https://github.com/googleapis/google-cloud-rust)
(`google-cloud-logging-v2`, `google-cloud-resourcemanager-v3`, `google-cloud-auth`), async on a tokio runtime that
runs beside GPUI's executor (`crates/gpui-tokio`).

```bash
cargo run --release
cargo run -p gcp-logging-client --example smoke [project]   # no window: sign in, list projects, read a page (prints no payload)
```

## Credentials

gcloud's, nothing else is asked for:

1. Application Default Credentials (`gcloud auth application-default login`, or `GOOGLE_APPLICATION_CREDENTIALS`);
2. without them, the account signed in to the CLI (`gcloud auth print-access-token`, asked again every five minutes).

The command palette switches between the two; `GLE_AUTH=adc|gcloud` forces one. The account needs
`logging.logEntries.list` on the project (Logs Viewer) and, to list projects, `resourcemanager.projects.get`.
No token and no log entry is written to disk; `settings.json` in the config folder (`gcp-log-explorer/`) keeps the
theme, the open tabs (project, query, range) and the last 40 queries.

## What it does

- **Tabs**: each is a query of its own (project, query, range, results).
- **Project**: a select of every project the account sees, with its folder; type to filter, or type an id and press Enter.
- **Time range**: the last 1 minute … 30 days, or type one (`90m`, `36h`, `10d`). "Show ±5 min around" on an entry
  looks around its time.
- **Severity**, **Log name** (the project's logs, added as `log_id("…")`), **Search all fields**.
- **Query editor**: several lines of the Logging query language; `--` comments, the caret's line or the selected lines
  are commented out with ⌘/. A selection runs over lines: by a drag, by Shift with the arrows, by ⌘A.
- **Entries**: newest first, 300 a page, older pages load as the list is scrolled. HTTP requests and audit logs get
  their summary chips. A click opens the entry as a JSON tree: fold fields, copy a value or the entry, and
  **Show / Hide matching entries** on any value adds `path="value"` (or `NOT …`) to the query.
- **Stream**: follows new entries (asks every 3 s).
- **Sidebar**: counts of the loaded entries by severity, resource type and log name (a click adds the condition), and
  the query history.
- **Summary line fields**: the list button on a field of an open entry adds its value to every entry's summary line.
  The sidebar's **Summary line** section manages them: type a field to add it (`jsonPayload.app`), reorder, remove.
- **Long strings**: in an open entry a string with several lines (a traceback) shows each of them on its own line,
  and a line longer than the window goes on in the next one, as in the console. It stays one value: the pointer over any
  of its lines lights them all, and the buttons on its first line act on the whole string.
- **Time fields**: a field holding a time gets a clock button that offers ranges around it (±1 s … ±1 h, or only
  before or after; a typed `30s`, `-10m`, `+2h` works too) and writes the chosen one into the query in place of the
  field's earlier range. A field holding a date gets that day.
- **Quota**: requests use the quota of the project that is read (`x-goog-user-project`), not the quota of gcloud's
  own OAuth client, which every gcloud user shares; the account needs `serviceusage.services.use` on the project.
  The status bar counts the read requests the window sent with the open tab's project in the last minute against its
  limit (60 until Logging tells another), and turns red when Logging refuses one; it only shows, nothing waits for it.
  A request refused for quota is sent again by itself after 2, 4, 8, 16, then every 30 seconds; after any other
  failure paging stops until asked.
- **Page size**: the status bar's **300 per request** sets how many entries one request asks for (100, 300, 500,
  1000, or a typed number up to 1000, the most the API allows). Larger pages use less of the read quota.
- **Timeline**: a histogram of the loaded entries, with a frame around the part the list is scrolled to. A bucket
  tells its time and its counts by severity; a click scrolls the list to it, a ⌘-click zooms the query to it. The
  buttons beside it zoom the range in and out and move to the range before or after. Hidden and shown with ⇧⌘H or the
  link under the query.
- **Open in the Cloud console** opens the same query there.

## Keys (Ctrl in place of ⌘ off macOS)

| Key | What |
| --- | --- |
| ⌘↵, ⌘R | Run the query |
| ⌘/ | Comment the line or the selected lines out, or back in |
| ⌘L | Edit the query |
| ⌘⇧S | Start or stop the stream |
| ⌘K, ⌘P | Open a project, run a command |
| ⌘T, ⌘W, Ctrl+Tab | New tab, close tab, next tab |
| ⌘B | Toggle the sidebar |
| ⇧⌘H | Show or hide the timeline |

## What differs from the console

- The total number of matching entries and the histogram of the whole range are not shown: the public API does not
  give them. The histogram and the field counts are of the entries loaded so far.
- Severity is "this and higher", not a set.

## Layout

```
crates/
  gpui-tokio/           a tokio runtime beside GPUI's executor (Zed's `gpui_tokio`, for gpui-fast; from trnzt-admin)
  gcp-auth/             gcloud's credentials for the Google clients: ADC, or the CLI's account
  gcp-logging-client/   projects, entries, logs (google-cloud-rust); severity; the query language (`lql`)
gcp-log-explorer/       the desktop app
  assets/               fonts (SIL OFL) and icons (Lucide, ISC)
  src/
    main.rs         the window
    app.rs          state, background jobs, title bar, tabs, status bar, palette
    explorer.rs     a tab's page: toolbar, editor, histogram, entries, sidebar
    entry.rs        an entry's summary and its JSON lines
    query_edit.rs   the multi-line query editor
    widgets.rs, ui.rs, theme.rs, line_edit.rs, scrollbar.rs, selectable.rs   from trnzt-admin
```

The two `gcp-*` crates have no UI dependency and can be used on their own, from any tokio runtime.

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
```

Rust 1.98 (`rust-toolchain.toml`); GPUI Fast is pinned to 0.1.13, the version trnzt-admin is tested with.
