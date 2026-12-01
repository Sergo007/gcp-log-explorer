//! Signs in each way and reads: `cargo run -p gcp-logging-client --example smoke [project]`.
//! Read-only. It prints counts, times and severities; never an entry's payload.
use gcp_logging_client::{Gcp, Source};
use std::time::Instant;

fn main() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    runtime.block_on(smoke(std::env::args().nth(1)));
}

async fn smoke(project: Option<String>) {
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
        match gcp.entries(project, &format!("timestamp>=\"{since}\""), None, false, gcp_logging_client::PAGE).await {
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
}
