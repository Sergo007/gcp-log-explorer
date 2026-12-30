//! gcloud's credentials, for the Google Cloud Client Libraries for Rust (`google-cloud-auth`).
//!
//! Application Default Credentials come first (`gcloud auth application-default login`, or
//! `GOOGLE_APPLICATION_CREDENTIALS`): they are what the client libraries read by themselves.
//! Without them the access token of the account signed in to the CLI is used
//! (`gcloud auth print-access-token`). `GLE_AUTH=adc|gcloud` picks one.

use google_cloud_auth::credentials::{CacheableResource, CredentialsProvider, EntityTag};
use google_cloud_gax::error::CredentialsError;
use http::{Extensions, HeaderMap, HeaderValue};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::Command;

pub use google_cloud_auth::credentials::Credentials;

pub const GCLOUD_INSTALL: &str = "https://cloud.google.com/sdk/docs/install";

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

/// Credentials that were checked to give a token.
#[derive(Clone, Debug)]
pub struct SignIn {
    pub credentials: Credentials,
    pub source: Source,
    /// The account's e-mail, when it is known.
    pub account: Option<String>,
}

/// Signs in with `prefer` (or `GLE_AUTH`), or with whichever credentials exist (ADC first), and
/// checks that they give a token.
pub async fn sign_in(prefer: Option<Source>) -> Result<SignIn, String> {
    let prefer = prefer.or_else(|| std::env::var("GLE_AUTH").ok().and_then(|name| Source::from_name(&name)));
    let cli = || async {
        let credentials = gcloud_cli()?;
        credentials.headers(Extensions::new()).await.map_err(|e| e.to_string())?;
        Ok::<_, String>(credentials)
    };
    let (credentials, source) = match prefer {
        Some(Source::Adc) => (adc().await?, Source::Adc),
        Some(Source::Gcloud) => (cli().await?, Source::Gcloud),
        None => match adc().await {
            Ok(credentials) => (credentials, Source::Adc),
            Err(adc_error) => match cli().await {
                Ok(credentials) => (credentials, Source::Gcloud),
                Err(e) => return Err(format!("{adc_error} And the gcloud CLI gave no token: {e}")),
            },
        },
    };
    let account = match source {
        Source::Adc => adc_account(),
        Source::Gcloud => gcloud_account().await,
    };
    Ok(SignIn { credentials, source, account })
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

// The quota project

/// The header that names the project whose quota a request uses.
const QUOTA_PROJECT: &str = "x-goog-user-project";

/// Credentials whose requests use `project`'s quota.
///
/// gcloud's user credentials name no project, so a request counts against the quota of the
/// project that owns gcloud's own OAuth client — one quota shared by everyone who uses gcloud,
/// and refused at any moment. Naming the project that is read makes the request use that
/// project's own quota (the account needs `serviceusage.services.use` there). Credentials that
/// already name a quota project (`gcloud auth application-default set-quota-project`) keep it.
pub fn billed_to(credentials: Credentials, project: &str) -> Credentials {
    match HeaderValue::from_str(project) {
        Ok(project) => Credentials::from(Billed { inner: credentials, project }),
        Err(_) => credentials,
    }
}

#[derive(Debug)]
struct Billed {
    inner: Credentials,
    project: HeaderValue,
}

impl CredentialsProvider for Billed {
    async fn headers(&self, extensions: Extensions) -> Result<CacheableResource<HeaderMap>, CredentialsError> {
        Ok(match self.inner.headers(extensions).await? {
            CacheableResource::New { entity_tag, mut data } => {
                if !data.contains_key(QUOTA_PROJECT) {
                    data.insert(QUOTA_PROJECT, self.project.clone());
                }
                CacheableResource::New { entity_tag, data }
            }
            unchanged => unchanged,
        })
    }

    async fn try_universe_domain(&self) -> Result<Option<String>, CredentialsError> {
        self.inner.try_universe_domain().await
    }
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

    async fn try_universe_domain(&self) -> Result<Option<String>, CredentialsError> {
        Ok(None)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gcloud_errors_lose_their_prefix_and_say_what_to_do() {
        let e = gcloud_error("ERROR: (gcloud.auth.print-access-token) You do not currently have an active account selected.\nPlease run:\n\n  $ gcloud auth login\n");
        assert_eq!(e, "You do not currently have an active account selected. Run `gcloud auth login` in a terminal, then retry.");
        assert_eq!(gcloud_error("ERROR: something else"), "something else");
        assert_eq!(gcloud_error(""), "it printed nothing");
        assert_eq!(Source::from_name(" ADC "), Some(Source::Adc));
        assert_eq!(Source::from_name("cli"), Some(Source::Gcloud));
        assert_eq!(Source::from_name("other"), None);
    }
}
