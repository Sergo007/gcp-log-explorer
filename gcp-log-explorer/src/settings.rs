//! What the explorer remembers between runs: the look, the open tabs (project, query, range) and
//! the queries that were run. Kept as JSON in the user's config folder
//! (`gcp-log-explorer/settings.json`). No token and no log entry is ever written.

use crate::theme::Appearance;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Queries kept in the history.
const HISTORY: usize = 40;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTab {
    pub project: String,
    pub query: String,
    /// The range: the last this many seconds.
    pub seconds: i64,
    /// The least severity shown; empty for all.
    pub severity: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Past {
    pub project: String,
    pub query: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    /// Times in the local zone instead of UTC.
    pub local_time: bool,
    /// The histogram above the entries is not shown.
    pub hide_timeline: bool,
    /// The fields added to the summary line, as paths in an entry (`/jsonPayload/app`).
    pub summary_fields: Vec<String>,
    /// Entries asked for in one request; 0 for the usual 300.
    pub page_size: usize,
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    /// The queries that were run, newest first.
    pub history: Vec<Past>,
    /// `adc` or `gcloud`, when the person chose; otherwise whichever exists.
    pub auth: String,
    /// Nothing is written: the window was started on a project given by `GLE_PROJECT`.
    #[serde(skip)]
    pub frozen: bool,
}

fn path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("gcp-log-explorer").join("settings.json"))
}

impl Settings {
    /// Entries asked for in one request.
    pub fn page(&self) -> usize {
        match self.page_size {
            0 => gcp_logging_client::PAGE,
            size => size.min(gcp_logging_client::LARGEST_PAGE),
        }
    }

    pub fn load() -> Self {
        path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Puts a query that was run at the top of the history.
    pub fn remember(&mut self, project: &str, query: &str) {
        if query.trim().is_empty() {
            return;
        }
        let past = Past {
            project: project.to_string(),
            query: query.to_string(),
        };
        self.history.retain(|other| *other != past);
        self.history.insert(0, past);
        self.history.truncate(HISTORY);
    }

    /// Best effort: a settings file that cannot be written is not worth an error on screen.
    pub fn save(&self) {
        if self.frozen {
            return;
        }
        let Some(path) = path() else { return };
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }
}
