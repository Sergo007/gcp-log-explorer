//! Google Cloud, as the explorer uses it: who is signed in, the projects they can open and the
//! log entries of a project. The clients are the Google Cloud Client Libraries for Rust
//! (googleapis/google-cloud-rust); nothing here knows about the window.
//!
//! The credentials are gcloud's. Application Default Credentials come first
//! (`gcloud auth application-default login`, or `GOOGLE_APPLICATION_CREDENTIALS`): they are what
//! the client libraries read by themselves. Without them the access token of the account
//! signed in to the CLI is used (`gcloud auth print-access-token`). `GLE_AUTH=adc|gcloud` picks one.

use google_cloud_auth::credentials::{CacheableResource, Credentials, CredentialsProvider, EntityTag};
use google_cloud_gax::error::CredentialsError;
use google_cloud_gax::paginator::ItemPaginator;
use google_cloud_logging_v2::client::LoggingServiceV2;
use google_cloud_resourcemanager_v3::client::{Folders, Projects};
use http::{Extensions, HeaderMap, HeaderValue};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::Command;

pub const GCLOUD_INSTALL: &str = "https://cloud.google.com/sdk/docs/install";

/// Entries asked for in one request (the API allows 1000).
pub const PAGE: i32 = 300;

/// Where the credentials come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Application Default Credentials.
    Adc,
    /// The account signed in to the gcloud CLI.
    Gcloud,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Adc => "Application Default Credentials",
            Source::Gcloud => "gcloud CLI account",
        }
    }

    pub fn from_name(name: &str) -> Option<Source> {
        match name.trim().to_lowercase().as_str() {
            "adc" => Some(Source::Adc),
            "gcloud" | "cli" => Some(Source::Gcloud),
            _ => None,
        }
    }
}

/// A project the account can open.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    /// The display name of the folder it is in, when it is in one that can be read.
    pub folder: String,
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
    logging: LoggingServiceV2,
    projects: Projects,
    folders: Folders,
    pub source: Source,
    /// The account's e-mail, when it is known.
    pub account: Option<String>,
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
    /// Signs in with `prefer`, or with whichever credentials exist (ADC first), and checks that
    /// they give a token.
    pub async fn connect(prefer: Option<Source>) -> Result<Gcp, String> {
        let prefer = prefer.or_else(|| std::env::var("GLE_AUTH").ok().and_then(|name| Source::from_name(&name)));
        let (credentials, source) = match prefer {
            Some(Source::Adc) => (adc().await?, Source::Adc),
            Some(Source::Gcloud) => (gcloud_cli()?, Source::Gcloud),
            None => match adc().await {
                Ok(credentials) => (credentials, Source::Adc),
                Err(adc_error) => match gcloud_cli() {
                    Ok(credentials) => match credentials.headers(Extensions::new()).await {
                        Ok(_) => (credentials, Source::Gcloud),
                        Err(e) => return Err(format!("{adc_error} And the gcloud CLI gave no token: {e}")),
                    },
                    Err(e) => return Err(e),
                },
            },
        };
        if prefer == Some(Source::Gcloud) {
            credentials.headers(Extensions::new()).await.map_err(|e| e.to_string())?;
        }
        let account = match source {
            Source::Adc => adc_account(),
            Source::Gcloud => gcloud_account().await,
        };
        let failed = |e: google_cloud_gax::client_builder::Error| format!("The Google Cloud client could not start: {e}");
        Ok(Gcp {
            logging: LoggingServiceV2::builder().with_credentials(credentials.clone()).build().await.map_err(failed)?,
            projects: Projects::builder().with_credentials(credentials.clone()).build().await.map_err(failed)?,
            folders: Folders::builder().with_credentials(credentials).build().await.map_err(failed)?,
            source,
            account,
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

    /// One page of `project`'s entries that match `filter`, newest first unless `ascending`.
    ///
    /// Logging answers a long scan with empty pages that only carry a token; those are followed
    /// here (a bounded number of them), so an empty page with a token means "still more to scan".
    pub async fn entries(&self, project: &str, filter: &str, token: Option<String>, ascending: bool) -> Result<Page, String> {
        let mut token = token;
        for _ in 0..8 {
            let mut request = self
                .logging
                .list_log_entries()
                .set_resource_names([format!("projects/{project}")])
                .set_filter(filter)
                .set_order_by(if ascending { "timestamp asc" } else { "timestamp desc" })
                .set_page_size(PAGE);
            if let Some(token) = token.take() {
                request = request.set_page_token(token);
            }
            let answer = request.send().await.map_err(|e| explain(&e))?;
            let next = Some(answer.next_page_token).filter(|t| !t.is_empty());
            if !answer.entries.is_empty() || next.is_none() {
                let entries = answer
                    .entries
                    .iter()
                    .map(|entry| serde_json::to_value(entry).unwrap_or(Value::Null))
                    .filter(Value::is_object)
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
        for _ in 0..5 {
            let mut request = self.logging.list_logs().set_parent(format!("projects/{project}")).set_page_size(1000);
            if !token.is_empty() {
                request = request.set_page_token(token);
            }
            let answer = request.send().await.map_err(|e| explain(&e))?;
            names.extend(answer.log_names);
            token = answer.next_page_token;
            if token.is_empty() {
                break;
            }
        }
        Ok(names)
    }
}

// Application Default Credentials

fn adc_file() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        dirs::home_dir().map(|home| home.join(".config"))
    };
    base.map(|base| base.join("gcloud").join("application_default_credentials.json")).filter(|path| path.is_file())
}

/// ADC, checked: the file exists and gives a token.
async fn adc() -> Result<Credentials, String> {
    if adc_file().is_none() {
        return Err("There are no Application Default Credentials (run `gcloud auth application-default login`).".into());
    }
    let credentials = google_cloud_auth::credentials::Builder::default()
        .build()
        .map_err(|e| format!("The Application Default Credentials cannot be read: {e}."))?;
    credentials.headers(Extensions::new()).await.map_err(|e| {
        format!("The Application Default Credentials give no token ({e}). Run `gcloud auth application-default login`.")
    })?;
    Ok(credentials)
}

/// Whose the ADC file is: gcloud writes the account in it, a key file names its service account.
fn adc_account() -> Option<String> {
    let text = std::fs::read_to_string(adc_file()?).ok()?;
    let json: Value = serde_json::from_str(&text).ok()?;
    ["account", "client_email"]
        .iter()
        .find_map(|key| json.get(key).and_then(Value::as_str))
        .filter(|account| !account.is_empty())
        .map(str::to_string)
}

// The gcloud CLI

/// How long a token of the CLI is used before gcloud is asked again (it answers from its own
/// cache and renews the token when it is about to expire).
const CLI_TOKEN_AGE: Duration = Duration::from_secs(300);

/// Credentials that ask the gcloud CLI for the access token of its active account.
#[derive(Debug)]
struct GcloudCli {
    gcloud: PathBuf,
    cached: tokio::sync::Mutex<Option<(HeaderMap, EntityTag, Instant)>>,
}

impl CredentialsProvider for GcloudCli {
    async fn headers(&self, extensions: Extensions) -> Result<CacheableResource<HeaderMap>, CredentialsError> {
        let mut cached = self.cached.lock().await;
        if cached.as_ref().is_none_or(|(_, _, at)| at.elapsed() >= CLI_TOKEN_AGE) {
            let token = gcloud(&self.gcloud, &["auth", "print-access-token", "--quiet"])
                .await
                .map_err(|e| CredentialsError::from_msg(false, e))?;
            let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| CredentialsError::from_msg(false, "gcloud printed something that is not a token"))?;
            value.set_sensitive(true);
            let mut headers = HeaderMap::new();
            headers.insert(http::header::AUTHORIZATION, value);
            *cached = Some((headers, EntityTag::new(), Instant::now()));
        }
        let (headers, tag, _) = cached.as_ref().expect("the token was just fetched");
        if extensions.get::<EntityTag>() == Some(tag) {
            return Ok(CacheableResource::NotModified);
        }
        Ok(CacheableResource::New { entity_tag: tag.clone(), data: headers.clone() })
    }

    async fn universe_domain(&self) -> Option<String> {
        None
    }
}

fn gcloud_cli() -> Result<Credentials, String> {
    let gcloud = find_gcloud().ok_or_else(|| {
        format!("The gcloud CLI was not found. Install it ({GCLOUD_INSTALL}) and run `gcloud auth login`, or set GLE_GCLOUD to its path.")
    })?;
    Ok(Credentials::from(GcloudCli { gcloud, cached: Default::default() }))
}

async fn gcloud_account() -> Option<String> {
    let gcloud = find_gcloud()?;
    gcloud_run(&gcloud, &["config", "get-value", "account", "--quiet"]).await.ok().filter(|a| a.contains('@'))
}

/// Runs gcloud and returns what it printed, trimmed; its error, shortened, when it failed.
async fn gcloud(gcloud: &Path, args: &[&str]) -> Result<String, String> {
    let printed = gcloud_run(gcloud, args).await?;
    if printed.is_empty() { Err("gcloud printed nothing. Run `gcloud auth login` in a terminal, then retry.".into()) } else { Ok(printed) }
}

async fn gcloud_run(gcloud: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(gcloud);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // gcloud must not ask anything: there is no terminal to answer in.
    command.env("CLOUDSDK_CORE_DISABLE_PROMPTS", "1");
    command.kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let output = command.output().await.map_err(|e| format!("{}: {e}", gcloud.display()))?;
    if !output.status.success() {
        return Err(gcloud_error(&String::from_utf8_lossy(&output.stderr)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// gcloud's error, without its "ERROR: (gcloud.auth…)" prefix and with what to do about the usual cause.
fn gcloud_error(stderr: &str) -> String {
    let text = stderr.trim();
    let text = text.strip_prefix("ERROR: ").unwrap_or(text);
    let text = match text.split_once(") ") {
        Some((head, rest)) if head.starts_with("(gcloud") => rest,
        _ => text,
    };
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("it printed nothing").trim();
    let lower = text.to_lowercase();
    if lower.contains("gcloud auth login") || lower.contains("credentialed accounts") || lower.contains("reauth") {
        format!("{first} Run `gcloud auth login` in a terminal, then retry.")
    } else {
        first.to_string()
    }
}

/// The `gcloud` to run: `GLE_GCLOUD`, then `PATH`, then where the installers put it. An app
/// started from Finder or a desktop menu does not get the shell's `PATH`, so the usual folders
/// are looked in too.
pub fn find_gcloud() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("GLE_GCLOUD").map(PathBuf::from) {
        if path.is_file() {
            return Some(path);
        }
    }
    let names: &[&str] = if cfg!(windows) { &["gcloud.cmd", "gcloud.exe"] } else { &["gcloud"] };
    let mut folders: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        folders.push(home.join("google-cloud-sdk").join("bin"));
        folders.push(home.join(".local").join("bin"));
        folders.push(home.join("Downloads").join("google-cloud-sdk").join("bin"));
    }
    if cfg!(windows) {
        for var in ["LOCALAPPDATA", "ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
                folders.push(base.join("Google").join("Cloud SDK").join("google-cloud-sdk").join("bin"));
            }
        }
    } else {
        for folder in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/snap/bin",
            "/opt/homebrew/share/google-cloud-sdk/bin",
            "/usr/local/share/google-cloud-sdk/bin",
            "/usr/local/google-cloud-sdk/bin",
            "/usr/lib/google-cloud-sdk/bin",
            "/opt/google-cloud-sdk/bin",
        ] {
            folders.push(PathBuf::from(folder));
        }
    }
    folders.into_iter().flat_map(|folder| names.iter().map(move |name| folder.join(name))).find(|path| path.is_file())
}

/// `--check [project]`: signs in and reads without a window, to see that the credentials work.
/// It prints counts, times and severities; never an entry's payload.
pub async fn check(project: Option<String>) -> Result<(), String> {
    for source in [None, Some(Source::Adc), Some(Source::Gcloud)] {
        let name = source.map_or("auto", |s| s.label());
        let gcp = match Gcp::connect(source).await {
            Ok(gcp) => gcp,
            Err(e) => {
                println!("[{name}] sign-in failed: {e}");
                continue;
            }
        };
        println!("[{name}] signed in with {} (account known: {})", gcp.source.label(), gcp.account.is_some());
        match gcp.list_projects().await {
            Ok(projects) => println!(
                "[{name}] {} projects, {} in a named folder",
                projects.len(),
                projects.iter().filter(|p| !p.folder.is_empty()).count()
            ),
            Err(e) => println!("[{name}] projects failed: {e}"),
        }
        let Some(project) = &project else { continue };
        let since = (chrono::Utc::now() - chrono::Duration::minutes(5)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let started = Instant::now();
        match gcp.entries(project, &format!("timestamp>=\"{since}\""), None, false).await {
            Ok(page) => {
                println!("[{name}] {} entries in {} ms, more: {}", page.entries.len(), started.elapsed().as_millis(), page.next.is_some());
                for entry in page.entries.iter().take(3) {
                    let keys: Vec<&str> = entry.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
                    println!("  {} {} {keys:?}", entry["timestamp"].as_str().unwrap_or("?"), entry["severity"].as_str().unwrap_or("DEFAULT"));
                }
            }
            Err(e) => println!("[{name}] entries failed: {e}"),
        }
        match gcp.log_names(project).await {
            Ok(names) => println!("[{name}] {} logs", names.len()),
            Err(e) => println!("[{name}] logs failed: {e}"),
        }
    }
    Ok(())
}
