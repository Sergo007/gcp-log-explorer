# Sign-in, permissions and quota

GCP Log Explorer asks for no password and no key. It uses the credentials the gcloud CLI already has on your machine.

## Which credentials are used

The app looks for credentials in this order:

1. **Application Default Credentials.** The file that `gcloud auth application-default login` writes, or the key file the `GOOGLE_APPLICATION_CREDENTIALS` environment variable names.
2. **The gcloud CLI's account.** The account that `gcloud auth login` signed in. The app asks gcloud for its access token (`gcloud auth print-access-token`), and asks again every five minutes.

The title bar shows the account in use. Move the pointer over it to see which of the two it came from.

## Switch credentials

Press ⌘K and run one of:

| Command | What it does |
| --- | --- |
| Use Application Default Credentials | Signs in with ADC, and keeps that choice for next time |
| Use the gcloud CLI's account | Signs in with the CLI's account, and keeps that choice for next time |
| Sign in again | Reads the credentials again, for example after you ran `gcloud auth login` in a terminal |

Clicking the account in the title bar also signs in again.

Two environment variables help when the defaults do not fit:

| Variable | What it does |
| --- | --- |
| `GLE_AUTH=adc` or `GLE_AUTH=gcloud` | Picks the credentials, as long as you have not chosen one in the app |
| `GLE_GCLOUD=<path>` | The `gcloud` program to run, when the app cannot find it |

The app looks for `gcloud` on the `PATH` and in the folders its installers use, so it is found even when the app is started from Finder or a desktop menu.

## If sign-in fails

A red banner above the page tells what went wrong, with a **Retry** button. When gcloud is not installed, an **Install gcloud** button opens its installation page.

| The banner says | What to do |
| --- | --- |
| There are no Application Default Credentials | Run `gcloud auth application-default login` |
| The Application Default Credentials give no token | They expired or were revoked. Run `gcloud auth application-default login` again |
| The gcloud CLI was not found | Install gcloud, or set `GLE_GCLOUD` to its path |
| You do not currently have an active account selected | Run `gcloud auth login` |

After you fix it in a terminal, click **Retry**, or press ⌘↵.

## Permissions

The account needs these permissions:

| To | Permission | A role that has it |
| --- | --- | --- |
| Read a project's entries | `logging.logEntries.list` | Logs Viewer (`roles/logging.viewer`) |
| Fill the **Log name** list | `logging.logs.list` | Logs Viewer |
| List the projects | `resourcemanager.projects.get` | Browser, or any Viewer role on the project |
| Use the project's own quota | `serviceusage.services.use` | Service Usage Consumer (`roles/serviceusage.serviceUsageConsumer`) |

Some entries need more. Data Access audit logs, for example, need the Private Logs Viewer role, as in the Cloud console.

If the account cannot list projects, the app tells you so and still works: type the project's ID in the project select and press Enter.

Folder names beside the projects are shown when the account can read the folders. Without that the projects are listed without them.

## Quota

Cloud Logging limits how many read requests a project may make in a minute. The limit is 60 unless your project has another.

### Whose quota is used

Every request names the project it reads as its quota project. That way the request uses that project's own quota.

Without this, gcloud's user credentials would use the quota of gcloud's own OAuth client, which every gcloud user in the world shares and which can be refused at any moment.

If your Application Default Credentials already name a quota project (`gcloud auth application-default set-quota-project`), that project is kept.

### The quota meter

The status bar shows **Quota 12/60**: the read requests this window sent with the open tab's project in the last minute, out of the limit.

- It turns yellow at 70 % of the limit.
- It turns red when the limit is reached or Logging refuses a request.

The meter only shows. Nothing waits for it, and requests that other programs make with the same project's quota are not counted. When Logging refuses a request it tells the project's real limit, and the meter uses that number from then on.

### When a request is refused

A request refused for quota is sent again by itself, after 2 seconds, then 4, 8, 16, and then every 30 seconds. The message above the list counts down to the next try. To try at once, click **Logging refused the request for quota — ask again now** at the end of the list.

After any other failure, the app does not ask again until you do.

### Use less quota

- **Ask for larger pages.** Click **300 per request** in the status bar and choose 500 or 1000. One request then brings more entries. Larger pages take longer to arrive.
- **Stream in fewer tabs.** Each streaming tab sends a request every 3 seconds, which is 20 of the 60 a minute.
- **Narrow the query.** A query that matches few entries in a long time range makes Logging scan a lot, one request after another.
