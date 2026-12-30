//! gcp-log-explorer: a native Logs Explorer for Google Cloud Logging. One GPUI Fast window, no
//! web view, built the way trnzt-admin is. The Google Cloud clients (googleapis/google-cloud-rust)
//! are async on a tokio runtime beside GPUI's executor (`crates/gpui-tokio`), with gcloud's credentials.

// Windows: a release build opens no console window beside its own (a debug build keeps it, for logs).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod assets;
mod entry;
mod explorer;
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
                MenuItem::action("Toggle Timeline", app::ToggleTimeline),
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

fn main() {
    gpui_platform::application().with_assets(assets::Assets).run(|cx: &mut App| {
        // Before anything spawns a request.
        gpui_tokio::init(cx);
        cx.text_system().add_fonts(assets::fonts()).expect("bundled fonts");
        app::init(cx);
        cx.set_menus(menus());
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        let window = cx.open_window(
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
        );
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        // The window opens on the next turn of the event loop; the app comes forward once it has.
        cx.spawn(async move |cx| {
            window.await.expect("window");
            cx.update(|cx| cx.activate(true));
        })
        .detach();
    });
}
