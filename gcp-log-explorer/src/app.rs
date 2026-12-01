//! The window: its state, the work it runs in the background, and the frame around the query
//! tabs (title bar, sidebar, tabs, status bar), laid out as Zed lays out its workspace.

use crate::explorer::{self, Tab};
use crate::line_edit::LineEdit;
use crate::selectable;
use crate::settings::Settings;
use crate::theme::{self, Theme};
use crate::ui::{self, Kind, Look, Tone};
use crate::widgets::{Dropdown, Opt};
use gcp_logging_client::{Gcp, Source};
use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, KeyDownEvent, SharedString, Stateful, Subscription, Window, actions,
    div, prelude::*, px,
};
use gpui_tokio::Tokio;
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

actions!(
    gcp_log_explorer,
    [Quit, NewTab, CloseTab, NextTab, PreviousTab, RunQuery, ToggleComment, ToggleStream, FocusQuery, CommandPalette, ToggleSidebar, ToggleTimeline]
);

/// Something a click does.
pub type Run = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub fn run(f: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static) -> Run {
    Rc::new(f)
}

/// Whether there are credentials to ask Google Cloud with.
pub enum Auth {
    Checking,
    SignedIn,
    Failed(SharedString),
}

pub struct Toast {
    pub id: u64,
    pub tone: Tone,
    pub text: SharedString,
}

pub struct Field {
    pub edit: LineEdit,
    pub focus: FocusHandle,
}

pub struct Palette {
    pub index: usize,
}

pub struct Workspace {
    pub theme: Theme,
    pub settings: Settings,
    pub gcp: Option<Gcp>,
    pub auth: Auth,
    /// Counts sign-ins: an answer that belongs to an earlier one is dropped.
    pub epoch: u64,
    /// The projects the account can open, as the options of the project select.
    pub projects: Rc<Vec<Opt>>,
    pub projects_loading: bool,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub sidebar_open: bool,
    /// The sidebar's sections that are closed: fields, history, summary line.
    pub collapsed: [bool; 3],
    /// The string of an open entry the pointer is over, when it is shown in several lines: the
    /// tab, the entry's id, the field's path and the row. All its lines are lit together.
    pub over: Option<(u64, String, String, usize)>,
    pub focus: FocusHandle,
    pub fields: HashMap<SharedString, Field>,
    pub dropdown: Option<Dropdown>,
    pub palette: Option<Palette>,
    pub toasts: Vec<Toast>,
    next_id: u64,
    /// The jobs running now, for the status bar.
    pub pending: Vec<(u64, SharedString)>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load();
        let theme = Theme::of(settings.appearance, window.appearance());
        cx.set_global(Look(theme));
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.apply_theme(window, cx);
        });
        let activation = cx.observe_window_activation(window, |_, _, cx| cx.notify());
        // The clock of everything that refreshes by itself (`tick`).
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        selectable::set_focus(focus.clone());
        let mut this = Workspace {
            theme,
            gcp: None,
            auth: Auth::Checking,
            epoch: 0,
            projects: Rc::default(),
            projects_loading: false,
            tabs: Vec::new(),
            active: 0,
            sidebar_open: true,
            collapsed: [false, false, false],
            over: None,
            focus,
            fields: HashMap::new(),
            dropdown: None,
            palette: None,
            toasts: Vec::new(),
            next_id: 0,
            pending: Vec::new(),
            settings,
            _subscriptions: vec![appearance, activation],
        };
        this.restore_tabs(cx);
        this.sign_in(None, cx);
        this
    }

    pub fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme = Theme::of(self.settings.appearance, window.appearance());
        cx.set_global(Look(self.theme));
        cx.notify();
    }

    pub fn cycle_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.appearance = self.settings.appearance.next();
        self.settings.save();
        self.apply_theme(window, cx);
    }

    // Background work

    /// Runs `work` on the tokio runtime with the Google Cloud clients, then `done` here, on the
    /// main thread, with its result. `work` is a closure that makes the future
    /// (`move |gcp| async move { gcp.list_projects().await }`). The status bar names it while it
    /// runs. A result that arrives after another sign-in is dropped.
    pub fn job<T, F>(
        &mut self,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        work: impl FnOnce(Gcp) -> F,
        done: impl FnOnce(&mut Workspace, Result<T, String>, &mut Context<Workspace>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        let Some(gcp) = self.gcp.clone() else {
            let reason = match &self.auth {
                Auth::Failed(error) => error.to_string(),
                _ => "Still signing in to Google Cloud.".to_string(),
            };
            done(self, Err(reason), cx);
            cx.notify();
            return;
        };
        let id = self.id();
        self.pending.push((id, label.into()));
        let epoch = self.epoch;
        let task = Tokio::spawn_result(cx, work(gcp), |e| format!("The request was stopped: {e}"));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pending.retain(|(pending, _)| *pending != id);
                if this.epoch == epoch {
                    done(this, result, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Finds the credentials (those of `prefer`, the saved choice, or whichever exist) and makes
    /// the clients: at start, on "Sign in again", after a switch of credentials.
    pub fn sign_in(&mut self, prefer: Option<Source>, cx: &mut Context<Self>) {
        if let Some(source) = prefer {
            self.settings.auth = match source {
                Source::Adc => "adc".into(),
                Source::Gcloud => "gcloud".into(),
            };
            self.settings.save();
        }
        let prefer = prefer.or_else(|| Source::from_name(&self.settings.auth));
        self.auth = Auth::Checking;
        self.gcp = None;
        self.epoch += 1;
        self.pending.clear();
        for tab in &mut self.tabs {
            tab.busy = None;
        }
        let (id, epoch) = (self.id(), self.epoch);
        self.pending.push((id, "Signing in to Google Cloud".into()));
        let task = Tokio::spawn_result(cx, Gcp::connect(prefer), |e| format!("Signing in was stopped: {e}"));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pending.retain(|(pending, _)| *pending != id);
                if this.epoch != epoch {
                    return;
                }
                match result {
                    Ok(gcp) => {
                        this.gcp = Some(gcp);
                        this.auth = Auth::SignedIn;
                        this.load_projects(cx);
                        // What the open tab could not ask without credentials.
                        if this.tab().is_some_and(|tab| !tab.project.is_empty()) {
                            this.run_query(cx);
                        }
                    }
                    Err(error) => this.auth = Auth::Failed(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn load_projects(&mut self, cx: &mut Context<Self>) {
        if self.projects_loading {
            return;
        }
        self.projects_loading = true;
        self.job(
            "Listing projects",
            cx,
            |gcp| async move { gcp.list_projects().await },
            |this, result, cx| {
                this.projects_loading = false;
                match result {
                    Ok(projects) => {
                        let options: Vec<Opt> = projects
                            .into_iter()
                            .map(|p| {
                                let mut label = p.id.clone();
                                if !p.name.is_empty() && p.name != p.id {
                                    label = format!("{label}  —  {}", p.name);
                                }
                                if !p.folder.is_empty() {
                                    label = format!("{label}  ·  {}", p.folder);
                                }
                                Opt::new(p.id, label)
                            })
                            .collect();
                        this.projects = Rc::new(options);
                        // The project select may be open, waiting for them.
                        if let Some(dropdown) = this.dropdown.as_mut().filter(|d| d.owner.as_ref() == "project") {
                            dropdown.options = this.projects.clone();
                            dropdown.loading = false;
                        }
                    }
                    // The id can still be typed in the select.
                    Err(error) => this.toast(Tone::Error, format!("The projects could not be listed: {error}"), cx),
                }
            },
        );
    }

    // Messages

    pub fn toast(&mut self, tone: Tone, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let id = self.id();
        self.toasts.push(Toast { id, tone, text: text.into() });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
        // Errors stay longer: they are read, and often copied.
        let seconds = if tone == Tone::Error { 14 } else { 4 };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(seconds)).await;
            let _ = this.update(cx, |this, cx| {
                this.toasts.retain(|toast| toast.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn copy(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.into()));
        self.toast(Tone::Success, "Copied", cx);
    }

    // Tabs

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn tab_by_id(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let closed = self.tabs.remove(index);
        self.fields.remove(closed.search_key().as_str());
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.save_tabs();
        cx.notify();
    }

    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tabs.len() {
            self.active = index;
            self.dropdown = None;
            self.save_tabs();
            cx.notify();
        }
    }

    /// Once a second: the tabs that stream ask for what is new.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if matches!(self.auth, Auth::SignedIn) {
            explorer::tick(self, cx);
        }
        // The quota's count falls as its requests leave the minute.
        let project = self.tab().map(|tab| tab.project.clone()).unwrap_or_default();
        if self.gcp.as_ref().is_some_and(|gcp| gcp.quota(&project).used > 0) {
            cx.notify();
        }
    }

    /// Escape closes the topmost thing that is open.
    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dropdown.is_some() {
            self.dropdown = None;
        } else {
            self.palette = None;
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = Some(Palette { index: 0 });
        self.set_text("palette", "", cx);
        self.focus_field("palette", window, cx);
        cx.notify();
    }

    /// Adds the field at `path` to every entry's summary line, or takes it out.
    pub fn toggle_summary_field(&mut self, path: &str, cx: &mut Context<Self>) {
        let fields = &mut self.settings.summary_fields;
        match fields.iter().position(|field| field == path) {
            Some(index) => drop(fields.remove(index)),
            None => fields.push(path.to_string()),
        }
        self.settings.save();
        cx.notify();
    }

    /// Adds the field typed in the sidebar to the summary line.
    pub fn add_typed_summary_field(&mut self, cx: &mut Context<Self>) {
        let typed = self.text("summary-add");
        if typed.trim().is_empty() {
            return;
        }
        match crate::entry::field_path(&typed) {
            Some(path) => {
                if !self.settings.summary_fields.contains(&path) {
                    self.settings.summary_fields.push(path);
                    self.settings.save();
                }
                self.set_text("summary-add", "", cx);
            }
            None => self.toast(Tone::Warning, "Name a field as the query does: jsonPayload.app, resource.labels.service_name.", cx),
        }
        cx.notify();
    }

    /// Moves a field of the summary line one place towards its start.
    pub fn raise_summary_field(&mut self, index: usize, cx: &mut Context<Self>) {
        if index > 0 && index < self.settings.summary_fields.len() {
            self.settings.summary_fields.swap(index - 1, index);
            self.settings.save();
            cx.notify();
        }
    }

    pub fn toggle_timeline(&mut self, cx: &mut Context<Self>) {
        self.settings.hide_timeline = !self.settings.hide_timeline;
        self.settings.save();
        cx.notify();
    }

    /// What the palette offers for the typed text.
    fn palette_commands(&self) -> Vec<(SharedString, SharedString, &'static str, Run)> {
        let mut all: Vec<(SharedString, SharedString, &'static str, Run)> = Vec::new();
        let mut add = |title: &str, group: &str, icon: &'static str, action: Run| {
            all.push((
                title.to_string().into(),
                group.to_string().into(),
                icon,
                run(move |this, window, cx| {
                    this.palette = None;
                    window.focus(&this.focus, cx);
                    action(this, window, cx);
                }),
            ));
        };
        add("Run query", "Query", "play", run(|this, _, cx| this.run_query(cx)));
        add("Stream logs: start or stop", "Query", "radio", run(|this, _, cx| this.toggle_stream(cx)));
        add("New query tab", "Query", "plus", run(|this, window, cx| this.new_tab(None, window, cx)));
        add("Edit the query", "Query", "pencil", run(|this, window, cx| this.focus_query(window, cx)));
        add("Open the query in the Cloud console", "Query", "external", run(|this, _, cx| this.open_in_console(cx)));
        add("Copy the query's link to the Cloud console", "Query", "link", run(|this, _, cx| {
            if let Some(url) = this.console_url() {
                this.copy(url, cx);
            }
        }));
        for (seconds, label) in explorer::PRESETS {
            add(&format!("Last {label}"), "Time range", "clock", run(move |this, _, cx| this.set_range(explorer::Range::Last(seconds), cx)));
        }
        add("Fold every open entry", "View", "unfold", run(|this, _, cx| this.close_entries(cx)));
        add("Timeline: show or hide", "View", "activity", run(|this, _, cx| this.toggle_timeline(cx)));
        add("Summary line: remove the added fields", "View", "list", run(|this, _, cx| {
            this.settings.summary_fields.clear();
            this.settings.save();
            cx.notify();
        }));
        add("Switch theme", "View", "sun", run(|this, window, cx| this.cycle_appearance(window, cx)));
        add("Show times in UTC or in the local zone", "View", "clock", run(|this, _, cx| this.toggle_zone(cx)));
        add("Clear the query history", "View", "trash", run(|this, _, cx| {
            this.settings.history.clear();
            this.settings.save();
            cx.notify();
        }));
        add("Reload the projects", "Account", "refresh", run(|this, _, cx| this.load_projects(cx)));
        add("Sign in again", "Account", "user", run(|this, _, cx| this.sign_in(None, cx)));
        add("Use Application Default Credentials", "Account", "user", run(|this, _, cx| this.sign_in(Some(Source::Adc), cx)));
        add("Use the gcloud CLI's account", "Account", "user", run(|this, _, cx| this.sign_in(Some(Source::Gcloud), cx)));
        for project in self.projects.iter() {
            let id = project.value.clone();
            add(&project.label, "Project", "cloud", run(move |this, _, cx| this.set_project(&id, cx)));
        }
        let query = self.text("palette").to_lowercase();
        all.retain(|(title, group, _, _)| {
            query.split_whitespace().all(|word| title.to_lowercase().contains(word) || group.to_lowercase().contains(word))
        });
        all.truncate(60);
        all
    }
}

// The frame

impl Workspace {
    fn title_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let account: AnyElement = match &self.auth {
            Auth::Checking => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(t.muted)
                .child(ui::spinning("refresh", 12., t.muted, "auth-spin"))
                .child("Signing in…")
                .into_any_element(),
            Auth::SignedIn => {
                let gcp = self.gcp.as_ref();
                let source = gcp.map_or("", |g| g.source.label());
                let who = gcp.and_then(|g| g.account.clone()).unwrap_or_else(|| source.to_string());
                div()
                    .id("account")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .h(px(22.))
                    .rounded(px(theme::RADIUS))
                    .text_color(t.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.element_hover).text_color(t.text))
                    .child(ui::icon("user", 13., t.muted))
                    .child(SharedString::from(who))
                    .tooltip(ui::tip(format!("Signed in with: {source}. Click to sign in again.")))
                    .on_click(cx.listener(|this, _, _, cx| this.sign_in(None, cx)))
                    .into_any_element()
            }
            Auth::Failed(_) => div()
                .id("account")
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(6.))
                .h(px(22.))
                .rounded(px(theme::RADIUS))
                .text_color(t.error)
                .cursor_pointer()
                .hover(move |s| s.bg(t.element_hover))
                .child(ui::icon("alert", 13., t.error))
                .child("Not signed in")
                .on_click(cx.listener(|this, _, _, cx| this.sign_in(None, cx)))
                .into_any_element(),
        };
        // macOS draws its traffic lights over the bar's left end.
        let lights = if cfg!(target_os = "macos") && !window.is_fullscreen() { 78. } else { 10. };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(theme::TITLEBAR))
            .pl(px(lights))
            .pr(px(10.))
            .bg(t.background)
            .border_b_1()
            .border_color(t.border)
            .text_size(px(theme::SMALL))
            .child(
                ui::icon_button("toggle-sidebar", "sidebar", "Toggle the sidebar", Tone::Neutral, &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.sidebar_open = !this.sidebar_open;
                        cx.notify();
                    },
                )),
            )
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child("Logs Explorer"))
            .child(div().flex_1())
            .child(
                div()
                    .id("open-palette")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(22.))
                    .px(px(8.))
                    .rounded(px(theme::RADIUS))
                    .border_1()
                    .border_color(t.border)
                    .text_color(t.placeholder)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.element_hover))
                    .child(ui::icon("search", 12., t.placeholder))
                    .child("Project or command…")
                    .child(ui::keys(if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl+K" }, &t))
                    .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))),
            )
            .child(account)
    }

    fn tab_bar(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let mut bar = div().id("tab-bar").flex().flex_none().h(px(theme::TABBAR)).bg(t.surface).overflow_x_scroll();
        let tabs: Vec<(SharedString, SharedString, bool, bool)> =
            self.tabs.iter().map(|tab| (tab.title(), tab.project.clone().into(), tab.busy.is_some(), tab.streaming)).collect();
        for (index, (title, project, busy, streaming)) in tabs.into_iter().enumerate() {
            let on = index == self.active;
            let group = SharedString::from(format!("tab-group-{index}"));
            let mark: AnyElement = if busy {
                ui::spinning("refresh", 13., t.accent, format!("tab-spin-{index}")).into_any_element()
            } else {
                ui::icon(if streaming { "radio" } else { "list" }, 13., if on || streaming { t.accent } else { t.muted }).into_any_element()
            };
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("tab-{index}")))
                    .group(group.clone())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h_full()
                    .max_w(px(360.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .border_r_1()
                    .border_color(t.border_variant)
                    .text_size(px(theme::TEXT))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.editor).text_color(t.text))
                    .when(!on, |d| d.border_b_1().text_color(t.muted).hover(move |s| s.text_color(t.text)))
                    .child(mark)
                    .child(div().min_w_0().truncate().child(title))
                    .child(div().flex_none().text_size(px(theme::TINY)).text_color(t.placeholder).child(project))
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-close-{index}")))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(18.))
                            .rounded(px(theme::RADIUS))
                            .when(!on, |d| d.invisible().group_hover(group, |s| s.visible()))
                            .hover(move |s| s.bg(t.element_hover))
                            .child(ui::icon("x", 12., t.muted))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if this.tabs.len() == 1 {
                                    window.remove_window();
                                } else {
                                    this.close_tab(index, cx);
                                }
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(index, cx))),
            );
        }
        bar.child(
            div().flex().items_center().px(px(6.)).border_b_1().border_color(t.border_variant).child(
                ui::icon_button("new-tab", "plus", "New query tab", Tone::Neutral, &t)
                    .on_click(cx.listener(|this, _, window, cx| this.new_tab(None, window, cx))),
            ),
        )
        .child(div().flex_1().border_b_1().border_color(t.border_variant))
    }

    fn status_bar(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let working: AnyElement = match self.pending.last() {
            Some((_, label)) => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(ui::spinning("refresh", 11., t.accent, "status-spin"))
                .child(label.clone())
                .when(self.pending.len() > 1, |d| d.child(format!("(+{})", self.pending.len() - 1)))
                .into_any_element(),
            None => div().into_any_element(),
        };
        let project: SharedString = self.tab().map(|tab| tab.project.clone()).filter(|p| !p.is_empty()).unwrap_or("no project".into()).into();
        // The project whose quota the open tab's requests use.
        let read = self.tab().map(|tab| tab.project.to_string()).unwrap_or_default();
        let status = self.tab().map(|tab| tab.status());
        let small = move |id: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(5.))
                .h(px(20.))
                .rounded(px(theme::RADIUS))
                .cursor_pointer()
                .hover(move |s| s.bg(t.element_hover).text_color(t.text))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(theme::STATUSBAR))
            .px(px(10.))
            .bg(t.background)
            .border_t_1()
            .border_color(t.border)
            .text_size(px(theme::TINY))
            .text_color(t.muted)
            .child(div().flex().items_center().gap(px(5.)).child(ui::icon("cloud", 12., t.muted)).child(project))
            .when_some(status, |d, status| d.child(div().text_color(t.placeholder).child(status)))
            .child(working)
            .child(div().flex_1())
            .children(self.gcp.as_ref().filter(|_| self.tab().is_some_and(|tab| !tab.project.is_empty())).map(|gcp| {
                let quota = gcp.quota(&read);
                let color = if quota.refused || quota.used >= quota.limit {
                    t.error
                } else if quota.used * 10 >= quota.limit * 7 {
                    t.warning
                } else {
                    t.muted
                };
                let refused = if quota.refused { " Logging refused the last request for quota." } else { "" };
                div()
                    .id("quota")
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(5.))
                    .h(px(20.))
                    .text_color(color)
                    .child(ui::icon("activity", 12., color))
                    .child(format!("Quota {}/{}", quota.used, quota.limit))
                    .tooltip(ui::tip(format!(
                        "Read requests this window sent to Cloud Logging with this project's quota in the last minute, of the {} it may make.{refused} Logging does not tell how much is left or when it has room again, and other programs reading with the same project's quota are not counted.",
                        quota.limit
                    )))
            }))
            .child(
                small("page")
                    .child(ui::icon("download", 12., t.muted))
                    .child(format!("{} per request", self.settings.page()))
                    .tooltip(ui::tip("Entries asked for in one request, 1 to 1000: larger pages use less of the read quota and take longer to arrive"))
                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                        this.open_menu(
                            "page-size",
                            ["100", "300", "500", "1000"].iter().map(|size| Opt::new(*size, format!("{size} entries"))).collect(),
                            200.,
                            event.position(),
                            Rc::new(|this, option, _, cx| match option.value.trim().parse::<usize>() {
                                Ok(size) if (1..=gcp_logging_client::LARGEST_PAGE).contains(&size) => {
                                    this.settings.page_size = size;
                                    this.settings.save();
                                    cx.notify();
                                }
                                _ => this.toast(Tone::Warning, "Type a number from 1 to 1000.", cx),
                            }),
                            window,
                            cx,
                        );
                    })),
            )
            .child(
                small("zone")
                    .child(ui::icon("clock", 12., t.muted))
                    .child(if self.settings.local_time { "Local time" } else { "UTC" })
                    .tooltip(ui::tip("Show times in UTC or in the local zone"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_zone(cx))),
            )
            .child(
                small("appearance")
                    .child(ui::icon(if t.dark { "moon" } else { "sun" }, 12., t.muted))
                    .child(self.settings.appearance.label())
                    .on_click(cx.listener(|this, _, window, cx| this.cycle_appearance(window, cx))),
            )
            .child(concat!("v", env!("CARGO_PKG_VERSION")))
    }

    /// The banner above the page when there are no credentials.
    fn auth_banner(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let Auth::Failed(error) = &self.auth else { return None };
        let t = self.theme;
        let missing = gcp_auth::find_gcloud().is_none();
        Some(
            div().px(px(12.)).pt(px(10.)).bg(t.editor).child(
                ui::banner(error.clone(), Tone::Error, &t).child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(6.))
                        .when(missing, |d| {
                            d.child(
                                ui::button("install-gcloud", "Install gcloud", Kind::Default, &t)
                                    .on_click(|_, _, cx| cx.open_url(gcp_auth::GCLOUD_INSTALL)),
                            )
                        })
                        .child(
                            ui::button("retry-auth", "Retry", Kind::Primary, &t)
                                .on_click(cx.listener(|this, _, _, cx| this.sign_in(None, cx))),
                        ),
                ),
            ),
        )
    }

    fn palette_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let index = self.palette.as_ref()?.index;
        let t = self.theme;
        let commands = self.palette_commands();
        let index = index.min(commands.len().saturating_sub(1));
        let runs: Vec<Run> = commands.iter().map(|c| c.3.clone()).collect();
        let count = commands.len();
        let field = self.input(
            "palette",
            "Open a project or run a command",
            crate::widgets::Input {
                width: Some(520.),
                bare: true,
                on_enter: Some(run(move |this, window, cx| {
                    if let Some(action) = runs.get(index) {
                        action(this, window, cx);
                    }
                })),
                on_edit: Some(run(|this, _, _| {
                    if let Some(palette) = this.palette.as_mut() {
                        palette.index = 0;
                    }
                })),
                on_arrow: Some(Rc::new(move |this, down, _, _| {
                    if let Some(palette) = this.palette.as_mut() {
                        palette.index =
                            if down { (palette.index + 1).min(count.saturating_sub(1)) } else { palette.index.saturating_sub(1) };
                    }
                })),
                ..Default::default()
            },
            window,
            cx,
        );
        let mut list = div().id("palette-list").flex().flex_col().max_h(px(360.)).overflow_y_scroll().py(px(4.));
        for (i, (title, group, icon, action)) in commands.into_iter().enumerate() {
            let on = i == index;
            list = list.child(
                div()
                    .id(SharedString::from(format!("palette-{i}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .mx(px(4.))
                    .px(px(8.))
                    .rounded(px(theme::RADIUS))
                    .cursor_pointer()
                    .text_size(px(theme::TEXT))
                    .text_color(t.text)
                    .when(on, |d| d.bg(t.element_selected))
                    .hover(move |s| s.bg(t.element_hover))
                    .child(ui::icon(icon, 14., t.muted))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().flex_none().text_size(px(theme::TINY)).text_color(t.placeholder).child(group))
                    .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx))),
            );
        }
        if count == 0 {
            list = list.child(div().px(px(12.)).py(px(8.)).text_size(px(theme::SMALL)).text_color(t.placeholder).child("Nothing matches"));
        }
        Some(
            div()
                .id("palette-scrim")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .pt(px(90.))
                .occlude()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.palette = None;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .id("palette")
                        .flex()
                        .flex_col()
                        .w(px(560.))
                        .h_auto()
                        .max_h(px(420.))
                        .rounded(px(theme::RADIUS_LARGE))
                        .bg(t.surface)
                        .border_1()
                        .border_color(t.border)
                        .shadow_lg()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(38.))
                                .px(px(12.))
                                .border_b_1()
                                .border_color(t.border_variant)
                                .child(ui::icon("search", 14., t.placeholder))
                                .child(field),
                        )
                        .child(list),
                )
                .into_any_element(),
        )
    }

    fn toasts(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.toasts.is_empty() {
            return None;
        }
        let t = self.theme;
        let mut column =
            div().absolute().right(px(14.)).bottom(px(theme::STATUSBAR + 12.)).flex().flex_col().gap(px(8.)).w(px(420.));
        for toast in &self.toasts {
            let (id, text) = (toast.id, toast.text.clone());
            let copy = text.clone();
            let icon = match toast.tone {
                Tone::Error | Tone::Warning => "alert",
                Tone::Success => "check",
                _ => "info",
            };
            column = column.child(
                div()
                    .id(SharedString::from(format!("toast-{id}")))
                    .occlude()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .p(px(10.))
                    .rounded(px(theme::RADIUS_LARGE))
                    .bg(t.surface)
                    .border_1()
                    .border_color(toast.tone.text(&t).opacity(0.5))
                    .shadow_lg()
                    .text_size(px(theme::SMALL))
                    .text_color(t.text)
                    .child(div().pt(px(1.)).child(ui::icon(icon, 14., toast.tone.text(&t))))
                    .child(div().flex_1().min_w_0().child(selectable::selectable(format!("toast-{id}"), text, t.selection)))
                    .when(toast.tone == Tone::Error, |d| {
                        d.child(
                            ui::icon_button(SharedString::from(format!("toast-copy-{id}")), "copy", "Copy the message", Tone::Neutral, &t)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.to_string()));
                                })),
                        )
                    })
                    .child(
                        ui::icon_button(SharedString::from(format!("toast-x-{id}")), "x", "Dismiss", Tone::Neutral, &t).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.toasts.retain(|toast| toast.id != id);
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }
        Some(column)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let page = explorer::render(self, window, cx);
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.tab_bar(cx))
            .children(self.auth_banner(cx))
            .child(div().flex().flex_col().flex_1().min_h_0().bg(t.editor).child(page));
        let title_bar = self.title_bar(window, cx);
        let sidebar = self.sidebar_open.then(|| explorer::sidebar(self, window, cx));
        let status_bar = self.status_bar(cx);
        let palette = self.palette_overlay(window, cx);
        let menu = self.floating_menu(window, cx);
        let toasts = self.toasts(cx);
        div()
            .id("root")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.background)
            .text_color(t.text)
            .font_family(theme::FONT)
            .text_size(px(theme::TEXT))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if this.palette.is_some() || this.dropdown.is_some() {
                    this.escape(window, cx);
                } else if this.tabs.len() <= 1 {
                    window.remove_window();
                } else {
                    this.close_tab(this.active, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(None, window, cx)))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| {
                if !this.tabs.is_empty() {
                    this.activate((this.active + 1) % this.tabs.len(), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| {
                if !this.tabs.is_empty() {
                    this.activate((this.active + this.tabs.len() - 1) % this.tabs.len(), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RunQuery, _, cx| {
                if matches!(this.auth, Auth::Failed(_)) {
                    this.sign_in(None, cx);
                } else {
                    this.run_query(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleComment, _, cx| {
                if let Some(tab) = this.tab_mut() {
                    tab.editor.toggle_comment();
                    this.save_tabs();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleStream, _, cx| this.toggle_stream(cx)))
            .on_action(cx.listener(|this, _: &FocusQuery, window, cx| this.focus_query(window, cx)))
            .on_action(cx.listener(|this, _: &CommandPalette, window, cx| this.open_palette(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_open = !this.sidebar_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleTimeline, _, cx| this.toggle_timeline(cx)))
            // A press anywhere drops the selected text; a press in text then starts a new one.
            .capture_any_mouse_down(cx.listener(|_, _, _, cx| {
                if selectable::clear() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| match event.keystroke.key.as_str() {
                "c" if event.keystroke.modifiers.secondary(cx) => {
                    if let Some(text) = selectable::selected() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    }
                }
                "escape" => {
                    if selectable::clear() {
                        cx.notify();
                    }
                    this.escape(window, cx)
                }
                "tab" => {
                    if event.keystroke.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    cx.notify();
                }
                _ => {}
            }))
            .child(title_bar)
            .child(div().flex().flex_1().min_h_0().children(sidebar).child(body))
            .child(status_bar)
            .children(palette)
            .children(menu)
            .children(toasts)
    }
}

/// Quits when the last window closes, and binds the keys.
pub fn init(cx: &mut App) {
    use gpui::KeyBinding;
    // Cmd on macOS, Ctrl elsewhere.
    let mac = cfg!(target_os = "macos");
    let mut keys = vec![
        KeyBinding::new(if mac { "cmd-w" } else { "ctrl-w" }, CloseTab, None),
        KeyBinding::new(if mac { "cmd-t" } else { "ctrl-t" }, NewTab, None),
        KeyBinding::new(if mac { "cmd-enter" } else { "ctrl-enter" }, RunQuery, None),
        KeyBinding::new(if mac { "cmd-r" } else { "ctrl-r" }, RunQuery, None),
        KeyBinding::new(if mac { "cmd-/" } else { "ctrl-/" }, ToggleComment, None),
        KeyBinding::new(if mac { "cmd-shift-s" } else { "ctrl-shift-s" }, ToggleStream, None),
        KeyBinding::new(if mac { "cmd-l" } else { "ctrl-l" }, FocusQuery, None),
        KeyBinding::new(if mac { "cmd-k" } else { "ctrl-k" }, CommandPalette, None),
        KeyBinding::new(if mac { "cmd-shift-p" } else { "ctrl-shift-p" }, CommandPalette, None),
        KeyBinding::new(if mac { "cmd-p" } else { "ctrl-p" }, CommandPalette, None),
        KeyBinding::new(if mac { "cmd-b" } else { "ctrl-b" }, ToggleSidebar, None),
        KeyBinding::new(if mac { "cmd-shift-h" } else { "ctrl-shift-h" }, ToggleTimeline, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
    ];
    if mac {
        keys.push(KeyBinding::new("cmd-q", Quit, None));
        keys.push(KeyBinding::new("cmd-}", NextTab, None));
        keys.push(KeyBinding::new("cmd-{", PreviousTab, None));
    }
    cx.bind_keys(keys);
    cx.on_action(|_: &Quit, cx| cx.quit());
}
