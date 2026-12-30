# Reading entries

The entries a query found are listed newest first. This guide covers the list, an open entry, and the tools that take you from one entry to the ones you are looking for.

## The list

Each line is one entry:

| Column | What it shows |
| --- | --- |
| Severity | `DEBUG`, `INFO`, `NOTICE`, `WARN`, `ERROR`, `CRIT`, `ALERT`, `EMERG`, or a dot for an entry with no severity. Warnings and errors are tinted |
| Time | The entry's timestamp, to the millisecond |
| Summary | What the entry is about, in one line |

The summary depends on what the entry holds:

| The entry | Its summary |
| --- | --- |
| An HTTP request | Chips with the method, the status, the response size and the latency, then the address. A status of 400 or more is yellow, 500 or more is red |
| An audit log | A chip with the service, then the method, the resource and who did it |
| A text payload | The text |
| A JSON payload | Its `message` or `msg` field, or the payload itself when it has neither |

### Load older entries

Older entries load by themselves when you scroll to the end of the list. The status bar tells how many are loaded and whether there are more.

The last line of the list tells when loading has stopped and why. Click it to go on:

| The line says | What happened |
| --- | --- |
| Load older entries | Nothing, the next page is about to load |
| Nothing in the part scanned so far — keep scanning older entries | Logging scanned a stretch of time and found no match yet. The scan goes on only when you ask |
| The last request failed — load older entries | The request failed. The message above the list tells why |
| Logging refused the request for quota — ask again now | The read quota is used up. The request is sent again by itself, see [quota](sign-in.md#when-a-request-is-refused) |

### Times in UTC or in your zone

Times are shown in UTC. Click **UTC** in the status bar to show them in your local zone, and **Local time** to go back.

### Copy text

Drag over a time, a summary or a value to select it, and press ⌘C.

## An open entry

Click an entry to open it. Its JSON is shown as a tree, with the fields in alphabetical order as in the Cloud console. Click the entry's line again to close it.

The line under the entry has three buttons:

| Button | What it does |
| --- | --- |
| Copy JSON | Copies the whole entry |
| Collapse nested fields | Folds every object and list of the entry into one line each. Click again to expand them |
| Show ±5 min around | Runs the query again in the ten minutes around this entry's time |

To fold one object or list, click the arrow before it.

When several entries are open, the fold button beside the timeline closes them all. So does ⌘K → **Fold every open entry**.

### Long strings

A string with several lines, such as a stack trace, shows each of them on its own line. A line longer than the window goes on in the next one.

It is still one value. The pointer over any of its lines lights them all, and the buttons on its first line act on the whole string.

## Filter by a value

Move the pointer over a field of an open entry. Buttons appear at the end of its line:

| Button | What it does |
| --- | --- |
| Clock | Shows the entries around this time. Only on a field that holds a date or a time, see [time fields](#time-fields) |
| Filter | **Show matching entries:** adds `field="value"` to the query and runs it |
| Minus | **Hide matching entries:** adds `NOT field="value"` to the query and runs it |
| List | Adds the field to the summary line of every entry, see [the summary line](#the-summary-line) |
| Copy | Copies the value. For an object or a list, copies it as JSON |

The filter and minus buttons are there for strings, numbers, `true` and `false`. A string longer than 400 characters has none, because a whole stack trace is not something to compare with.

## Time fields

A payload often holds times of its own, such as `jsonPayload.createdAt`. A field whose value is a time gets a clock button.

1. Move the pointer over the field and click the clock.
2. Choose how far around that time to look: **±1 second** to **±1 hour**, or only before or after it.
3. The query gets two lines that bound the field, and runs.

To use another span, type it in the menu and press Enter:

| You type | The range |
| --- | --- |
| `30s` | 30 seconds before to 30 seconds after |
| `-10m` | The 10 minutes before |
| `+2h` | The 2 hours after |

Choosing again replaces the bounds the query had on that field.

A field that holds a date, such as `2026-12-31`, has no menu: the clock adds that day.

This bounds the payload's field, not the entry's timestamp. If the time is outside the tab's time range, widen the range too.

## The summary line

You can put fields of your own before every entry's summary: the app name, a request ID, a user.

To add a field, do either:

- Open an entry, move the pointer over the field, and click the list button.
- In the sidebar's **Summary line** section, type the field as the query names it and press Enter: `jsonPayload.app`, `resource.labels.service_name`.

Each added field shows its value as a chip in every entry that has it. An entry without the field shows nothing for it.

| To | Do this |
| --- | --- |
| Remove a field | Click its chip in the list's header, or its `x` in the sidebar |
| Show a field earlier in the line | Click the up arrow beside it in the sidebar |
| Remove them all | Click **Remove all** in the sidebar |

The fields are kept for every tab and for the next run.

## The timeline

Above the entries is a histogram of the entries **loaded so far**, from the oldest to the newest of them. A bar's colour tells its worst severity: red for errors, yellow for warnings.

A frame marks the part the list is scrolled to.

| To | Do this |
| --- | --- |
| See what a bar holds | Move the pointer over it: its time and its counts by severity |
| Scroll the list to a time | Click the bar |
| Zoom the query to a bar | ⌘-click it. The query runs again for that bar's time only |
| Zoom in or out | Click `+` for half the range, `−` for twice the range, up to 30 days |
| Move to the range before | Click the left arrow |
| Move to the range after | Click the right arrow. It is there when the range does not end now |

To hide the timeline, press ⇧⌘H, or click **Hide the timeline** under the query.

The timeline does not show the whole time range. See [what differs from the console](cloud-console.md#what-differs).

## The sidebar

Press ⌘B to show or hide the sidebar. It has three sections. Click a section's title to fold it.

| Section | What it holds |
| --- | --- |
| Fields | Counts of the loaded entries by severity, resource type and log name. Click a value to add it to the query |
| Summary line | The fields added to the summary line |
| History | The queries you ran. See [history](queries.md#history) |

The counts, like the timeline, are of the entries loaded so far. Each group shows its 15 most frequent values.
