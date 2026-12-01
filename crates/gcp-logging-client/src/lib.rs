//! Cloud Logging as the explorer reads it: the projects an account can open, a project's log
//! entries and its logs, with the Google Cloud Client Libraries for Rust
//! (googleapis/google-cloud-rust) and gcloud's credentials (`gcp-auth`). Also the parts of the
//! Logging query language a client writes ([`lql`]). No UI dependency: usable from any tokio runtime.

pub mod lql;
mod severity;

use gcp_auth::{Credentials, SignIn};
use google_cloud_gax::paginator::ItemPaginator;
use google_cloud_logging_v2::client::LoggingServiceV2;
use google_cloud_resourcemanager_v3::client::{Folders, Projects};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use gcp_auth::Source;
pub use severity::Severity;

/// Entries asked for in one request unless told otherwise, and the most the API allows.
pub const PAGE: usize = 300;
pub const LARGEST_PAGE: usize = 1000;

/// A project the account can open.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    /// The display name of the folder it is in, when it is in one that can be read.
    pub folder: String,
}

/// Read requests (`entries.list`, `logs.list`) a project may make to Logging in a minute, until
/// Logging tells the project's own limit (it does when it refuses a request).
pub const READS_PER_MINUTE: usize = 60;
const MINUTE: Duration = Duration::from_secs(60);

/// The read requests these clients made with one project's quota in the last minute, and the
/// last one refused for quota.
#[derive(Default)]
struct Meter {
    reads: VecDeque<Instant>,
    refused: Option<Instant>,
    /// The project's limit, as a refusal told it.
    limit: Option<usize>,
}

/// How much of a project's read quota these clients used in the last minute. Other programs
/// that read with the same project's quota are not counted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quota {
    pub used: usize,
    pub limit: usize,
    /// Logging refused a request for quota within the last minute, and answered none since.
    pub refused: bool,
}

/// One answer of `entries.list`: entries as the JSON the Cloud console shows.
pub struct Page {
    pub entries: Vec<Value>,
    /// The token of the next (older) page; `None` at the end.
    pub next: Option<String>,
}

/// The clients, signed in. Cloning shares their connections.
#[derive(Clone)]
pub struct Gcp {
    credentials: Credentials,
    /// A Logging client for each project that was read: its requests use that project's quota.
    logging: Arc<Mutex<HashMap<String, LoggingServiceV2>>>,
    projects: Projects,
    folders: Folders,
    pub source: Source,
    /// The account's e-mail, when it is known.
    pub account: Option<String>,
    meters: Arc<Mutex<HashMap<String, Meter>>>,
}

/// A failure, worded for the person: the service's status and message when it sent one.
pub fn explain(error: &google_cloud_gax::error::Error) -> String {
    if let Some(status) = error.status() {
        let message = status.message.trim();
        return if message.is_empty() { format!("{:?}", status.code) } else { format!("{:?}: {message}", status.code) };
    }
    let mut text = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(inner) = source {
        let inner_text = inner.to_string();
        if !text.contains(&inner_text) {
            text = format!("{text}: {inner_text}");
        }
        source = inner.source();
    }
    text
}

impl Gcp {
    /// Signs in (`gcp_auth::sign_in`) and makes the clients.
    pub async fn connect(prefer: Option<Source>) -> Result<Gcp, String> {
        let SignIn { credentials, source, account } = gcp_auth::sign_in(prefer).await?;
        let failed = |e: google_cloud_gax::client_builder::Error| format!("The Google Cloud client could not start: {e}");
        Ok(Gcp {
            logging: Arc::default(),
            projects: Projects::builder().with_credentials(credentials.clone()).build().await.map_err(failed)?,
            folders: Folders::builder().with_credentials(credentials.clone()).build().await.map_err(failed)?,
            credentials,
            source,
            account,
            meters: Arc::default(),
        })
    }

    /// The Logging client whose requests use `project`'s quota (`gcp_auth::billed_to`).
    async fn logging(&self, project: &str) -> Result<LoggingServiceV2, String> {
        if let Some(client) = self.logging.lock().unwrap_or_else(|e| e.into_inner()).get(project) {
            return Ok(client.clone());
        }
        let credentials = gcp_auth::billed_to(self.credentials.clone(), project);
        let client = LoggingServiceV2::builder()
            .with_credentials(credentials)
            .build()
            .await
            .map_err(|e| format!("The Google Cloud client could not start: {e}"))?;
        self.logging.lock().unwrap_or_else(|e| e.into_inner()).insert(project.to_string(), client.clone());
        Ok(client)
    }

    fn meter<T>(&self, project: &str, change: impl FnOnce(&mut Meter) -> T) -> T {
        let mut meters = self.meters.lock().unwrap_or_else(|e| e.into_inner());
        change(meters.entry(project.to_string()).or_default())
    }

    /// Counts a read request about to be sent.
    fn read(&self, project: &str) {
        self.meter(project, |meter| {
            let now = Instant::now();
            while meter.reads.front().is_some_and(|at| now.duration_since(*at) >= MINUTE) {
                meter.reads.pop_front();
            }
            meter.reads.push_back(now);
        });
    }

    /// A read was answered: the quota has room again, whatever was refused before.
    fn answered(&self, project: &str) {
        self.meter(project, |meter| meter.refused = None);
    }

    /// Words a failed read, and notes when it was the quota that refused it, with the limit
    /// the refusal tells.
    fn failed(&self, project: &str, error: &google_cloud_gax::error::Error) -> String {
        use google_cloud_gax::error::rpc::{Code, StatusDetails};
        if let Some(status) = error.status().filter(|status| status.code == Code::ResourceExhausted) {
            let limit = status.details.iter().find_map(|detail| match detail {
                StatusDetails::ErrorInfo(info) => info.metadata.get("quota_limit_value")?.parse::<usize>().ok(),
                _ => None,
            });
            self.meter(project, |meter| {
                meter.refused = Some(Instant::now());
                meter.limit = limit.or(meter.limit);
            });
        }
        explain(error)
    }

    /// `project`'s read quota as these clients used it in the last minute.
    pub fn quota(&self, project: &str) -> Quota {
        self.meter(project, |meter| {
            let now = Instant::now();
            let recent = |at: &&Instant| now.duration_since(**at) < MINUTE;
            Quota {
                used: meter.reads.iter().filter(recent).count(),
                limit: meter.limit.unwrap_or(READS_PER_MINUTE),
                refused: meter.refused.as_ref().is_some_and(|at| now.duration_since(*at) < MINUTE),
            }
        })
    }

    /// Every active project the account can see, sorted by id, with its folder's name.
    pub async fn list_projects(&self) -> Result<Vec<Project>, String> {
        let mut found = Vec::new();
        let mut items = self.projects.search_projects().set_page_size(500).by_item();
        while let Some(item) = items.next().await {
            let project = item.map_err(|e| explain(&e))?;
            if project.state == google_cloud_resourcemanager_v3::model::project::State::Active {
                found.push(project);
            }
            if found.len() >= 5000 {
                break;
            }
        }
        // Folder names are a nicety: an account that may not list folders still gets its projects.
        let mut folders: HashMap<String, String> = HashMap::new();
        if found.iter().any(|p| p.parent.starts_with("folders/")) {
            let mut items = self.folders.search_folders().set_page_size(500).by_item();
            while let Some(Ok(folder)) = items.next().await {
                folders.insert(folder.name, folder.display_name);
            }
        }
        let mut projects: Vec<Project> = found
            .into_iter()
            .map(|p| Project {
                folder: folders.get(&p.parent).cloned().unwrap_or_default(),
                id: p.project_id,
                name: p.display_name,
            })
            .collect();
        projects.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(projects)
    }

    /// One page of at most `size` of `project`'s entries that match `filter`, newest first
    /// unless `ascending`.
    ///
    /// Logging answers a long scan with empty pages that only carry a token; those are followed
    /// here (a bounded number of them), so an empty page with a token means "still more to scan".
    pub async fn entries(&self, project: &str, filter: &str, token: Option<String>, ascending: bool, size: usize) -> Result<Page, String> {
        let mut token = token;
        let logging = self.logging(project).await?;
        for _ in 0..8 {
            let mut request = logging
                .list_log_entries()
                .set_resource_names([format!("projects/{project}")])
                .set_filter(filter)
                .set_order_by(if ascending { "timestamp asc" } else { "timestamp desc" })
                .set_page_size(size.clamp(1, LARGEST_PAGE) as i32);
            if let Some(token) = token.take() {
                request = request.set_page_token(token);
            }
            self.read(project);
            let answer = request.send().await.map_err(|e| self.failed(project, &e))?;
            self.answered(project);
            let next = Some(answer.next_page_token).filter(|t| !t.is_empty());
            if !answer.entries.is_empty() || next.is_none() {
                let entries = answer
                    .entries
                    .iter()
                    .map(|entry| serde_json::to_value(entry).unwrap_or(Value::Null))
                    .filter(Value::is_object)
                    .map(named)
                    .collect();
                return Ok(Page { entries, next });
            }
            token = next;
        }
        Ok(Page { entries: Vec::new(), next: token })
    }

    /// The ids of the project's logs (`cloudaudit.googleapis.com%2Factivity`, `run.googleapis.com%2Fstdout`…).
    pub async fn log_names(&self, project: &str) -> Result<Vec<String>, String> {
        let mut names = Vec::new();
        let mut token = String::new();
        let logging = self.logging(project).await?;
        for _ in 0..5 {
            let mut request = logging.list_logs().set_parent(format!("projects/{project}")).set_page_size(1000);
            if !token.is_empty() {
                request = request.set_page_token(token);
            }
            self.read(project);
            let answer = request.send().await.map_err(|e| self.failed(project, &e))?;
            self.answered(project);
            names.extend(answer.log_names);
            token = answer.next_page_token;
            if token.is_empty() {
                break;
            }
        }
        Ok(names)
    }
}

/// The SDK writes an entry's severity as its number (200); the console and LQL name it (INFO).
fn named(mut entry: Value) -> Value {
    if let Some(severity) = entry.get_mut("severity")
        && let Some(name) = severity.as_i64().and_then(Severity::from_number).map(Severity::name)
    {
        *severity = Value::String(name.to_string());
    }
    entry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severity_numbers_become_names() {
        assert_eq!(named(serde_json::json!({"severity": 500}))["severity"], "ERROR");
        assert_eq!(named(serde_json::json!({"severity": 250}))["severity"], "INFO");
        assert_eq!(named(serde_json::json!({"severity": "WARNING"}))["severity"], "WARNING");
    }
}
