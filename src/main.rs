//! gcp_log_explorer: a native Logs Explorer for Google Cloud Logging. One GPUI Fast window, no
//! web view, built the way trnzt-admin is. The Google Cloud clients (googleapis/google-cloud-rust)
//! are async on a tokio runtime beside GPUI's executor (`gpui_tokio`), with gcloud's credentials.

// Windows: a release build opens no console window beside its own (a debug build keeps it, for logs).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod assets;
mod entry;
mod explorer;
mod gcp;
mod gpui_tokio;
mod line_edit;
mod query_edit;
mod scrollbar;
mod selectable;
mod settings;
mod theme;
mod ui;
mod widgets;

use gpui::{App, Bounds, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions, point, prelude::*, px, size};

fn menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "Logs Explorer".into(),
            items: vec![MenuItem::action("Quit Logs Explorer", app::Quit)],
            disabled: false,
        },
        Menu {
            name: "Query".into(),
            items: vec![
                MenuItem::action("Run Query", app::RunQuery),
                MenuItem::action("Stream Logs", app::ToggleStream),
                MenuItem::action("Edit Query", app::FocusQuery),
                MenuItem::action("Comment Line Out", app::ToggleComment),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Project or Command…", app::CommandPalette),
                MenuItem::action("Toggle Sidebar", app::ToggleSidebar),
                MenuItem::separator(),
                MenuItem::action("New Tab", app::NewTab),
                MenuItem::action("Next Tab", app::NextTab),
                MenuItem::action("Previous Tab", app::PreviousTab),
                MenuItem::action("Close Tab", app::CloseTab),
            ],
            disabled: false,
        },
    ]
}

/// `--check [project]`: signs in and reads without a window, to see that the credentials work.
fn check(project: Option<String>) {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("the tokio runtime could not start");
    if let Err(error) = runtime.block_on(gcp::check(project)) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--check") {
        return check(args.next());
    }
    gpui_platform::application().with_assets(assets::Assets).run(|cx: &mut App| {
        // Before anything spawns a request.
        gpui_tokio::init(cx);
        cx.text_system().add_fonts(assets::fonts()).expect("bundled fonts");
        app::init(cx);
        cx.set_menus(menus());
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(900.), px(560.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Logs Explorer".into()),
                    // macOS: the window's content runs under the title bar, as Zed's does, and the
                    // explorer's own bar sits beside the traffic lights. Elsewhere the system draws
                    // its title bar above it.
                    appears_transparent: cfg!(target_os = "macos"),
                    traffic_light_position: Some(point(px(12.), px(11.))),
                }),
                app_id: Some("gcp-log-explorer".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| app::Workspace::new(window, cx)),
        )
        .expect("window");
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
