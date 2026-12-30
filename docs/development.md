# Development

## Build and test

```bash
cargo run --release                                          # the app
cargo run -p gcp-logging-client --example smoke [project]    # no window: sign in, list projects, read a page
cargo test --workspace
cargo clippy --workspace --all-targets
```

Rust 1.100 is required. `rust-toolchain.toml` selects it, with `rustfmt` and `clippy`.

In debug builds, the UI's dependencies are still compiled with optimizations. GPUI lays out and paints every frame, and an unoptimized build of it does not behave like the app people run.

On macOS the Metal shaders are compiled when the app starts (the `runtime_shaders` feature, on by default), so a build needs only the Command Line Tools. Without the feature it needs the full Xcode.

## How it is built

- **UI:** [GPUI Fast](https://github.com/longbridge/gpui-fast), Zed's GPUI with retained views and cached scroll layers. No web view. The look is Zed's: One Dark and One Light, IBM Plex Sans and Lilex.
- **Async:** a tokio runtime beside GPUI's own executor, in `crates/gpui-tokio`.
- **Google Cloud:** the [Google Cloud Client Libraries for Rust](https://github.com/googleapis/google-cloud-rust): `google-cloud-logging-v2`, `google-cloud-resourcemanager-v3` and `google-cloud-auth`.
- **Credentials:** gcloud's, in `crates/gcp-auth`: Application Default Credentials, or the access token of the CLI's account.

## Layout

```
crates/
  gpui-tokio/           a tokio runtime beside GPUI's executor
  gcp-auth/             gcloud's credentials for the Google clients: ADC, or the CLI's account; the quota project
  gcp-logging-client/   projects, entries, logs; severity; the query language (lql); the quota meter
app/                    the desktop app
  assets/               fonts (SIL OFL) and icons (Lucide, ISC)
  src/
    main.rs         the window and its menus
    app.rs          state, background jobs, title bar, tabs, status bar, palette
    explorer.rs     a tab's page: toolbar, editor, timeline, entries, sidebar
    entry.rs        an entry's summary and its JSON lines
    query_edit.rs   the query editor of several lines
    settings.rs     what is remembered between runs
    widgets.rs, ui.rs, theme.rs, line_edit.rs, scrollbar.rs, selectable.rs   shared UI parts
```

The two `gcp-*` crates have no UI dependency and can be used on their own, from any tokio runtime.

## The smoke example

```bash
cargo run -p gcp-logging-client --example smoke my-project
```

It signs in each way (whichever credentials exist, then ADC, then the CLI's account), lists the projects, and reads one page of the last five minutes of the named project. It is read-only, and prints counts, times and severities, never an entry's payload.

## Environment variables

These work in every build.

| Variable | What it does |
| --- | --- |
| `GLE_AUTH=adc\|gcloud` | Picks the credentials when none was chosen in the app |
| `GLE_GCLOUD=<path>` | The `gcloud` program to run |
| `GLE_PROJECT=<id>` | Starts on one tab of this project. The saved tabs are left alone and nothing is written to the settings file |
| `GLE_QUERY=<query>` | With `GLE_PROJECT`: the tab's query |
| `GLE_OPEN=<n>` | Opens the first `n` entries of a query's first page |
| `GLE_FIELDS=<a,b>` | With `GLE_PROJECT`: the summary line's fields, as paths in an entry (`/jsonPayload/app`), comma separated |
| `GLE_ROOM=<n>` | The characters a line of an open entry has room for: shows long strings broken without a long one at hand |

`GLE_PROJECT` and the ones that go with it are a development aid: a window can be started on a known query without touching your own tabs.

## Notes on the API

- **Entries** are read with `entries.list`, newest first, a page at a time. Logging answers a long scan with empty pages that only carry a token. Up to eight of those are followed in one call, and an empty page with a token then means "still more to scan".
- **A stream** is `entries.list` again every 3 seconds, from the newest entry's own time on. Entries already shown are told apart by their `insertId`.
- **The quota project** is named in the `x-goog-user-project` header of every Logging request, see `gcp_auth::billed_to`.
- **Totals** and the histogram of a whole range are not in the public API, which is why the app counts what it has loaded.
