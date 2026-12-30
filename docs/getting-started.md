# Getting started

This guide takes you from a fresh checkout to a query that has been run and narrowed down.

## 1. Sign in with gcloud

GCP Log Explorer has no sign-in of its own. It uses the credentials of the [gcloud CLI](https://cloud.google.com/sdk/docs/install).

```bash
gcloud auth application-default login
```

If you already use gcloud on this machine, you can skip this step: the account signed in to the CLI (`gcloud auth login`) works too.

The account needs the **Logs Viewer** role on the projects you want to read. See [sign-in, permissions and quota](sign-in.md) for the details.

## 2. Build and open the app

You need Rust 1.100 or later. With `rustup` installed, the repository's toolchain file selects the right version.

```bash
git clone https://github.com/Sergo007/gcp-log-explorer.git
cd gcp-log-explorer
cargo run --release
```

The first build takes a few minutes.

Shortcuts in these guides are written for macOS. On Linux and Windows, use Ctrl in place of ⌘.

## 3. Choose a project

Do either:

- Click **Select a project** in the toolbar and type part of the project's ID, name or folder.
- Press ⌘K and type part of the project's name.

If the project is not in the list, type its ID and press Enter.

The app reads the last hour of the project's logs at once.

## 4. Run a query

1. Press ⌘L to put the caret in the query editor.
2. Write a query in the Logging query language, for example:

   ```
   resource.type="cloud_run_revision"
   severity>=ERROR
   ```

3. Press ⌘↵, or click **Run query**.

Entries appear newest first. Older ones load as you scroll down.

## 5. Narrow it down

1. Click an entry to open it as a JSON tree.
2. Move the pointer over a field. Click the filter button to add `field="value"` to the query, or the minus button to exclude it.
3. The query runs again with the new condition.

See [reading entries](entries.md) for everything an open entry offers.

## 6. Find your way around

| Part of the window | What it is for |
| --- | --- |
| Title bar | The sidebar button, the search box (⌘K) and the account in use. Click the account to sign in again |
| Sidebar (⌘B) | Counts of the loaded entries by field, the fields of the summary line, and the query history |
| Tabs | One per query. ⌘T opens a new one on the same project |
| Toolbar | The project, the time range, the severity, the log name, **Stream** and **Run query**, then **Search all fields** |
| Query editor (⌘L) | The query, with links to hide the timeline, clear, copy, and open the query in the Cloud console |
| Timeline (⇧⌘H) | A histogram of the loaded entries |
| Status bar | The project, what is loaded, the read quota, the page size, UTC or local time, and the theme |

## Where to go next

- [Queries](queries.md) for time ranges, filters, tabs and streaming.
- [Reading entries](entries.md) to get from one entry to the ones around it.
- [Coming from the Cloud console](cloud-console.md) if you know the console's Logs Explorer.
