# Settings and privacy

GCP Log Explorer keeps one small file of settings. It writes no token and no log entry to disk.

## What is never written

- **Tokens and credentials.** They stay with gcloud. The app asks for a token when it needs one and keeps it in memory.
- **Log entries.** What a query found lives in the window and is gone when you close it.

The app talks only to Google Cloud: Cloud Logging for entries and log names, and Resource Manager for the list of projects and folders.

## What is remembered

| What | Where you change it |
| --- | --- |
| The open tabs: project, query, time range and severity | By using the tabs |
| The last 40 queries, each with its project | The sidebar's **History**. ⌘K → **Clear the query history** empties it |
| The fields of the summary line | The sidebar's **Summary line** |
| The theme: system, One Dark or One Light | The theme's name in the status bar, or ⌘K → **Switch theme** |
| Times in UTC or in the local zone | **UTC** in the status bar |
| The timeline shown or hidden | ⇧⌘H |
| Entries asked for in one request | **300 per request** in the status bar |
| Which credentials to use, once you chose | ⌘K → **Use Application Default Credentials** or **Use the gcloud CLI's account** |

Queries are saved as you wrote them. If a query holds something private, such as an email address or an ID, it is in the settings file until it leaves the history.

## Where the file is

| System | File |
| --- | --- |
| macOS | `~/Library/Application Support/gcp-log-explorer/settings.json` |
| Linux | `~/.config/gcp-log-explorer/settings.json` |
| Windows | `%APPDATA%\gcp-log-explorer\settings.json` |

To start over, close the app and delete the file.

## The page size

Click **300 per request** in the status bar to set how many entries one request asks for: 100, 300, 500 or 1000, or type a number from 1 to 1000. 1000 is the most the API allows.

Larger pages use less of the [read quota](sign-in.md#quota) and take longer to arrive.

## The theme

The app follows the system's light or dark setting until you choose otherwise. Click the theme's name in the status bar to go through **System theme**, **One Dark** and **One Light**.
