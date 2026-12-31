<h1 align="center">GCP Log Explorer</h1>

<p align="center">
  <b>A native Logs Explorer for Google Cloud Logging.</b><br>
  One desktop window. Your gcloud sign-in, no browser tab, no Electron.
</p>

<p align="center">
  <a href="docs/getting-started.md"><b>Get started</b></a> ·
  <a href="docs/README.md"><b>Docs</b></a> ·
  <a href="docs/cloud-console.md"><b>Coming from the Cloud console</b></a> ·
  <a href="docs/queries.md"><b>Queries</b></a> ·
  <a href="docs/shortcuts.md"><b>Shortcuts</b></a>
</p>

<h2 align="center">Why we built it</h2>

The Logs Explorer of the Cloud console is a page in a browser tab. It gets heavy when many entries are loaded, and every query you want to keep open costs another tab.

GCP Log Explorer does the same job in one desktop window. It is written in Rust on [GPUI](https://www.gpui.rs), the UI framework the [Zed](https://zed.dev) editor is built on, and draws its window on the GPU with no browser inside. It reads Cloud Logging with the credentials gcloud already has, so there is nothing to register and nothing to configure.

<h2 align="center">What you get</h2>

- **The query language you know:** queries are written in the Logging query language, in an editor of several lines with colours and `--` comments. The same query opens in the Cloud console with one click. See [queries](docs/queries.md).
- **Tabs:** each tab is a query of its own, with its project, time range and results. The tabs, and the last 40 queries you ran, are there again next time.
- **Entries you can dig into:** an entry opens as a JSON tree. Any value can be added to the query, or excluded from it, with one click, and a field that holds a time gives you the entries around that time. See [reading entries](docs/entries.md).
- **Your own summary line:** put any field of an entry, such as `jsonPayload.app`, in front of every entry's summary.
- **A timeline:** a histogram of the loaded entries by severity. Click a bar to scroll to that time, ⌘-click to zoom the query to it.
- **Streaming:** follow new entries as they are written, in as many tabs as you like.
- **Honest about quota:** requests use the quota of the project you read, the status bar shows how much of it the window used in the last minute, and a request refused for quota is sent again by itself. See [sign-in, permissions and quota](docs/sign-in.md#quota).
- **Nothing sensitive on disk:** no token and no log entry is ever written. See [settings and privacy](docs/settings.md).

<h2 align="center">What you need</h2>

- **The gcloud CLI**, signed in to an account that can read the project's logs (the Logs Viewer role). See [sign-in, permissions and quota](docs/sign-in.md).
- **Rust 1.100 or later**, to build from source. The toolchain file in the repository selects it for you if you use `rustup`.
- **macOS, Linux or Windows.** GCP Log Explorer is developed on macOS.

<h2 align="center">Run it</h2>

```bash
gcloud auth application-default login   # once, if you have not signed in yet

git clone https://github.com/Sergo007/gcp-log-explorer.git
cd gcp-log-explorer
cargo run --release
```

The [getting started guide](docs/getting-started.md) takes you from there to your first query.

<h2 align="center">What it does not do yet</h2>

- **Totals:** the number of all matching entries and the histogram of the whole time range are not shown, because the public API does not give them. The timeline and the field counts are of the entries loaded so far.
- **Severity:** the severity filter is "this and higher", not a set of chosen levels.
- **Scope:** one project per query. Folders, organizations, log buckets and log views cannot be queried.
- **Other:** saved and shared queries, Log Analytics (SQL), log-based metrics, alerts, and downloading the results as a file.

The full list is in [coming from the Cloud console](docs/cloud-console.md#what-the-console-does-and-gcp-log-explorer-does-not-yet).

<p align="center">
  <a href="docs/development.md"><b>Build guide</b></a> ·
  <a href="docs/development.md#layout"><b>Developer docs</b></a> ·
  <a href="https://github.com/Sergo007/gcp-log-explorer/issues"><b>Issues</b></a>
</p>

<sub>GCP Log Explorer is released under the [GNU LGPL, version 3](LICENSE). Dependencies keep their own licences. The bundled fonts, IBM Plex Sans and Lilex, are under the SIL Open Font License, see [their notices](app/assets/fonts). The icons are from Lucide, under the ISC License.</sub>

<sub>NOT AN OFFICIAL GOOGLE PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH GOOGLE LLC. Google Cloud is a trademark of Google LLC.</sub>
