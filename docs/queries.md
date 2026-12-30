# Queries

A query is made of what the toolbar holds (the project, the time range, the severity, the search text) and what you write in the query editor. Each tab has its own.

## The project

Click the project select in the toolbar. It lists every active project the account can see, with its name and its folder. Type to filter the list.

If a project is missing from the list, type its ID and press Enter.

You can also press ⌘K and type part of a project's name: the palette lists projects beside its commands.

The list is read once when the app starts. To read it again, press ⌘K and run **Reload the projects**.

## The time range

Click the time range select and choose from **Last 1 minute** to **Last 30 days**.

To use another length, type it and press Enter:

| You type | The range |
| --- | --- |
| `45s` | The last 45 seconds |
| `90m`, or just `90` | The last 90 minutes |
| `36h` | The last 36 hours |
| `10d` | The last 10 days |
| `2w` | The last 2 weeks |

A range of this kind always ends now. Two other kinds of range come from the entries themselves:

- **Around an entry:** open an entry and click **Show ±5 min around**. See [reading entries](entries.md#an-open-entry).
- **A part of the timeline:** ⌘-click a bar, or use the buttons beside the timeline. See [the timeline](entries.md#the-timeline).

The time range is always the `timestamp` of the entry. You do not write it in the query.

## Severity

The severity select shows entries of the chosen severity **and higher**: **Warning and higher** shows warnings, errors, and everything above them. **All severities** removes the filter.

To see one severity only, write it in the query (`severity=WARNING`), or click it in the sidebar.

## Log name

The **Log name** select lists the project's logs. Choosing one adds a line such as `log_id("run.googleapis.com/stdout")` to the query and runs it.

## Search all fields

Type a text in **Search all fields** and press Enter. Entries that hold that text in any field are shown, as with a quoted text in the query language.

## The query editor

Write the query in the [Logging query language](https://cloud.google.com/logging/docs/view/logging-query-language). Press ⌘L to put the caret in the editor, and ⌘↵ to run the query.

```
-- errors of one service
resource.type="cloud_run_revision"
resource.labels.service_name="checkout"
severity>=ERROR OR httpRequest.status>=500
```

- **Lines are joined by AND.** Use `OR` inside a line.
- **Comments start with `--`.** Press ⌘/ to comment the caret's line out, or back in. With several lines selected, they are commented out together.
- **Colours** tell strings, numbers, `AND` `OR` `NOT`, and comments apart.
- **Selecting** works over lines: drag, hold Shift with the arrows, or press ⌘A.
- **Undo and redo** are ⌘Z and ⇧⌘Z.
- **Esc** leaves the editor.

Under the editor:

| Link | What it does |
| --- | --- |
| Hide the timeline | Hides or shows the histogram above the entries |
| Clear | Empties the editor |
| Copy | Copies the query |
| Open in the Cloud console | Opens the same query, project and time range in the console's Logs Explorer |

### How the parts are joined

What is sent to Cloud Logging is your query, then the search text, then the severity, then the time range, each joined by AND. A query that holds only comments counts as no query.

### Add conditions without typing

Most of a query can be clicked together:

- Open an entry and click the filter or the minus button beside a value. See [filter by a value](entries.md#filter-by-a-value).
- Click a severity, a resource type or a log name in the sidebar. See [the sidebar](entries.md#the-sidebar).

Each click adds a line to the query and runs it. A line the query already has is not added twice.

## Tabs

Each tab is a query of its own: its project, query, time range, severity and results.

| To | Do this |
| --- | --- |
| Open a new tab | Press ⌘T, or click `+` after the tabs. It starts on the project and the time range of the open tab |
| Close a tab | Press ⌘W, or click its `x`. Closing the last tab closes the window |
| Move between tabs | Press Ctrl+Tab and Ctrl+⇧Tab |

A tab is named after the first line of its query that is not a comment. A tab with no query is named **All logs**.

The tabs are there again the next time you start the app, with their project, query, time range and severity. Their entries are read again.

## History

The sidebar's **History** section keeps the last 40 queries you ran, newest first, each with its project.

Click one to put it in the open tab and run it. If it was run on another project, the tab changes to that project.

To empty the history, press ⌘K and run **Clear the query history**.

## Stream new entries

Click **Stream**, or press ⇧⌘S, to follow the entries as they are written. The app asks for new entries every 3 seconds and puts them at the top of the list. Click **Streaming**, or press ⇧⌘S again, to stop.

- A stream follows the present, so it needs a **Last …** time range. Choosing a range around a moment stops the stream.
- A tab goes on streaming while another tab is shown. Its icon in the tab bar tells that it streams.
- A tab keeps 50,000 entries. A stream left running drops its oldest.
- Each streaming tab uses 20 read requests a minute of the project's 60. See [quota](sign-in.md#quota).

## Open the query in the Cloud console

Click **Open in the Cloud console** under the editor. The console's Logs Explorer opens in your browser with the same project, query and time range.

To copy the link instead, press ⌘K and run **Copy the query's link to the Cloud console**.
