# AGENTS.md

GCP Log Explorer is a native desktop Logs Explorer for Google Cloud Logging in Rust (GPUI), signed in with gcloud's credentials.

- `app/`: the desktop app (GPUI Fast)
- `crates/gcp-auth/`: gcloud's credentials: ADC, or the CLI's account; the quota project
- `crates/gcp-logging-client/`: projects, entries, logs, the query language, no UI
- `crates/gpui-tokio/`: tokio beside GPUI's executor

Run: `cargo run`. Check: `cargo test --workspace`, `cargo fmt`. More in [docs/development.md](docs/development.md).

Commit titles are `kind: what changed`. They become the release notes: `feat:` and `fix:` are listed, so use them only for what users notice; the rest is `docs:`, `ci:`, `chore:`, `refactor:`, `test:`. See [docs/releases.md](docs/releases.md).
