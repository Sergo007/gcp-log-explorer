# Coming from the Cloud console

GCP Log Explorer does what the Logs Explorer page of the Cloud console does, in a desktop window. If you know the console, most of it will be familiar.

## What is the same

| In the console | In GCP Log Explorer |
| --- | --- |
| The query pane | The query editor (⌘L). The same Logging query language, the same queries |
| The time range selector | The time range select, with the same ranges and typed ones such as `90m` |
| The severity and log name menus | The **Severity** and **Log name** selects |
| The search box | **Search all fields** |
| Expanding an entry | Click the entry. The fields are in the same alphabetical order |
| **Show matching entries**, **Hide matching entries** | The filter and minus buttons on a field of an open entry |
| **Add field to summary line** | The list button on a field, or the sidebar's **Summary line** section |
| The Fields pane | The sidebar's **Fields** section |
| The timeline | The timeline, with zoom and scrolling |
| **Stream logs** | **Stream** (⇧⌘S) |
| Recent queries | The sidebar's **History** section |
| UTC or local time | **UTC** / **Local time** in the status bar |

## Move a query between the two

Queries are plain text in the same language, so they copy both ways.

- **From the app to the console:** click **Open in the Cloud console** under the query. The console opens with the same project, query and time range.
- **From the console to the app:** copy the query from the console's query pane and paste it into the query editor.

To share a query with someone, press ⌘K and run **Copy the query's link to the Cloud console**. The link opens in the console for anyone who can read the project.

## What differs

- **The timeline and the field counts are of the loaded entries.** The console shows a histogram of the whole time range and the total number of matches. The public API gives neither, so the app counts what it has loaded. Scroll down, or ask for larger pages, to load more.
- **Severity is "this and higher".** The console lets you tick a set of severities. For one level only, write `severity=WARNING` in the query, or click it in the sidebar.
- **The time range is not in the query.** The app adds the `timestamp` bounds itself when it sends the query. A `timestamp` condition you write yourself is still honoured, within the tab's time range.
- **One window, many tabs.** Each tab keeps its own project and query, and they are restored when you start the app.
- **Time fields have a clock.** A field of the payload that holds a time gives the entries around it. See [time fields](entries.md#time-fields).
- **The read quota is on screen.** See [quota](sign-in.md#quota).

## What the console does and GCP Log Explorer does not yet

- **Scope:** queries over a folder, an organization, a billing account, a log bucket or a log view. The app reads one project at a time.
- **Totals:** the number of all matching entries and the histogram of the whole range.
- **Queries:** saved queries, shared queries, suggested queries, and autocompletion in the editor.
- **Analysis:** Log Analytics (SQL), charts, and log-based metrics.
- **Actions on entries:** pinning, AI summaries, links to traces and to the resource's page, and creating alerts or sinks from a query.
- **Export:** downloading the results as CSV or JSON. You can copy an entry's JSON.
- **A custom time range by dates:** a range is "the last so long", or around an entry, a bar of the timeline, or a time field.

For any of these, [open the query in the Cloud console](queries.md#open-the-query-in-the-cloud-console).
