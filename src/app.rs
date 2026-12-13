//! The eframe app: lifecycle and commands in `App::logic`, the palette in
//! `App::ui` (plan §4, §7.3).
//!
//! Hidden-window notes for eframe 0.37 (checked against its source):
//! - eframe shows the root window after its first paint no matter what
//!   `with_visible(false)` said. So the window starts off-screen and
//!   non-activating (`with_active(false)`), paints once, and is then hidden
//!   with `ViewportCommand::Visible(false)`. The user never sees it.
//! - Visibility always goes through `ViewportCommand::Visible` so winit's own
//!   visibility state stays correct. Position and focus use Win32 directly:
//!   egui's `ViewportCommand::Focus` is implemented in winit with a simulated
//!   Alt keypress, which the plan rules out (§8, focus stealing).

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use crossbeam_channel::Receiver;
use eframe::egui::{self, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::actions::web::Engine;
use crate::actions::{self, paths};
use crate::changelog::{self, VersionNotes};
use crate::command::{AppCommand, CommandSender};
use crate::config::{Config, SUGGESTED_HOTKEY};
use crate::os::hotkey::Hotkeys;
use crate::os::instance::{PrimaryInstance, Signal};
use crate::os::tray::Tray;
use crate::os::{self, windows as win};
use crate::search::browsers::Engine as TabEngine;
use crate::search::matcher::Ranker;
use crate::search::worker::{Request, TabWorker};
use crate::search::{
    Kind, Qualifier, SearchItem, Shown, Snapshot, Target, WebMode, display_path, file_item, folder_item,
    parse_qualifier, web_item,
};
use crate::startup;
use crate::ui::palette::{Palette, PaletteAction, Status};
use crate::ui::settings::{General, Settings, SettingsAction};
use crate::ui::styles;
use crate::ui::tip::{Tip, TipAction};
use crate::ui::whats_new::WhatsNew;
use crate::update::{self, InstallKind, UpdateWorker};

/// Shown once in place of the search box when the popup opens.
enum Overlay {
    WhatsNew(WhatsNew),
    Tip(Tip),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Startup {
    /// Waiting for eframe's mandatory first paint (window is off-screen).
    AwaitFirstPaint,
    /// First paint done; hide on the next logic pass.
    Painted,
    Done,
}

pub struct QuickSwitchApp {
    hwnd: isize,
    rx: Receiver<AppCommand>,
    tray: Option<Tray>,
    hotkeys: Option<Hotkeys>,
    worker: Option<TabWorker>,
    instance: Option<PrimaryInstance>,
    config: Config,
    config_path: Option<PathBuf>,
    home: PathBuf,
    exe: PathBuf,

    ranker: Ranker,
    palette: Palette,
    /// The settings view, shown instead of the palette while set.
    settings: Option<Settings>,
    snapshot: Snapshot,
    /// Ranked results currently on screen.
    shown: Vec<Shown>,
    /// The query is a folder path (suggestions instead of search).
    path_mode: bool,
    /// Last folder listed for suggestions (reused while only the partial name changes).
    dir_cache: Option<(PathBuf, Rc<Vec<paths::DirEntry>>)>,
    /// Remembered folders changed since the last save.
    config_dirty: bool,
    generation: u64,

    startup: Startup,
    visible: bool,
    had_focus: bool,
    /// Re-center once after showing (a monitor/DPI change can shift the window).
    place_again: Option<(windows::Win32::Foundation::RECT, f32)>,
    focus_attempts: u8,
    /// Explorer or browser window we asked the worker to switch a tab in.
    pending_tab: Option<isize>,
    /// The browser tab row being switched to (dropped if the tab is gone).
    pending_browser: Option<SearchItem>,
    /// Waiting for the worker's Explorer tabs / browser tabs.
    explorer_pending: bool,
    browsers_pending: bool,
    /// Footer text while browser / Terminal tabs are read.
    browsers_label: &'static str,
    exiting: bool,

    /// What's new or the efficiency tip, in place of the search box.
    overlay: Option<Overlay>,
    /// What's new waiting for the next open (after an update).
    whats_new: Option<Vec<VersionNotes>>,
    updates: Option<UpdateWorker>,
    update_source: Option<update::Source>,
    install_kind: InstallKind,
    update_info: update::Info,
    /// A downloaded, checked update waiting to install.
    update_ready: Option<update::Ready>,
    /// When the popup was last hidden (start counts as hidden).
    hidden_since: Instant,
    /// Why the tip's Switch failed, for the tip to show.
    last_shortcut_error: Option<String>,
}

impl QuickSwitchApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        mut instance: Option<PrimaryInstance>,
        tx: crossbeam_channel::Sender<AppCommand>,
        rx: Receiver<AppCommand>,
    ) -> Self {
        let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => 0,
        };
        styles::apply(&cc.egui_ctx);
        if hwnd != 0 {
            win::round_corners(hwnd);
        }

        let sender = CommandSender::new(tx, cc.egui_ctx.clone());

        let config_path = Config::default_path();
        let had_config = config_path.as_ref().is_some_and(|p| p.is_file());
        let (mut config, warning) = match &config_path {
            Some(p) => Config::load(p),
            None => (Config::default(), None),
        };
        if let Some(w) = warning {
            os::log(&w);
        }

        if let Some(inst) = instance.as_mut() {
            let s = sender.clone();
            inst.listen(move |signal| {
                s.send(match signal {
                    Signal::Open => AppCommand::Open,
                    Signal::Exit => AppCommand::Exit,
                })
            });
        }

        // Tray and hotkey must be created here, on the event-loop thread.
        let (hotkeys, problems) = Hotkeys::register(sender.clone(), &config.hotkey, config.fallback_hotkey.as_deref());
        let hotkey_label = hotkeys.as_ref().and_then(|h| h.active_label.clone());
        let tray = match Tray::new(
            sender.clone(),
            hotkey_label.as_deref().unwrap_or("no shortcut"),
            startup::is_enabled(),
            config.browser_tabs,
            config.web_search,
        ) {
            Ok(t) => Some(t),
            Err(e) => {
                os::warn(format!("QuickSwitch could not create its tray icon: {e}"));
                None
            }
        };
        if !problems.is_empty() {
            let mut msg = problems.join("\n");
            msg.push_str(
                "\n\nQuickSwitch is still running: click its tray icon, or run QuickSwitch.exe again, to open search. \
                 Pick another shortcut in \u{201c}Settings\u{2026}\u{201d} in the tray menu.",
            );
            if let Some(t) = &tray {
                t.set_tooltip("QuickSwitch (shortcut unavailable; click to open)");
            }
            os::warn(msg);
        }

        // What's new: once after an update. A config from before 0.5.0 has
        // no version, so it counts as 0.4.4; a first install shows nothing.
        let previous = config
            .last_run_version
            .clone()
            .or_else(|| had_config.then(|| "0.4.4".to_string()));
        let whats_new = match &previous {
            Some(prev) if changelog::is_newer(update::VERSION, prev) => {
                Some(changelog::notes_since(changelog::CHANGELOG, prev, update::VERSION)).filter(|n| !n.is_empty())
            }
            _ => None,
        };
        if whats_new.is_none() && config.last_run_version.as_deref() != Some(update::VERSION) {
            config.last_run_version = Some(update::VERSION.to_string());
            if let Some(p) = &config_path
                && let Err(e) = config.save(p)
            {
                os::log(&format!("Could not save config: {e}"));
            }
        }

        let exe = std::env::current_exe().unwrap_or_default();
        let install_kind = update::install_kind(&exe);
        let update_source = update::Source::built_in();
        let (updates, update_state) = match (&update_source, update::download_dir()) {
            (Some(source), Some(dir)) => (
                Some(UpdateWorker::start(
                    sender.clone(),
                    source.clone(),
                    install_kind,
                    dir,
                    config.update_check,
                )),
                update::State::NotChecked,
            ),
            _ => (
                None,
                update::State::Off("This build of QuickSwitch doesn't update itself.".into()),
            ),
        };

        let worker = TabWorker::start(sender);

        QuickSwitchApp {
            hwnd,
            rx,
            tray,
            hotkeys,
            worker: Some(worker),
            instance,
            config,
            config_path,
            home: std::env::home_dir().unwrap_or_else(|| PathBuf::from("C:\\")),
            exe,
            ranker: Ranker::default(),
            palette: Palette::default(),
            settings: None,
            snapshot: Snapshot::default(),
            shown: Vec::new(),
            path_mode: false,
            dir_cache: None,
            config_dirty: false,
            generation: 0,
            startup: Startup::AwaitFirstPaint,
            visible: false,
            had_focus: false,
            place_again: None,
            focus_attempts: 0,
            pending_tab: None,
            pending_browser: None,
            explorer_pending: false,
            browsers_pending: false,
            browsers_label: "Reading browser tabs…",
            exiting: false,
            overlay: None,
            whats_new,
            updates,
            update_source,
            install_kind,
            update_info: update::Info {
                state: update_state,
                checked_at: None,
            },
            update_ready: None,
            hidden_since: Instant::now(),
            last_shortcut_error: None,
        }
    }

    // ----- lifecycle --------------------------------------------------------

    /// Open the popup: What's new or the efficiency tip first when due,
    /// otherwise the search box.
    fn open(&mut self, ctx: &egui::Context) {
        let was_visible = self.visible;
        self.show_popup(ctx);
        if was_visible || self.settings.is_some() || self.overlay.is_some() {
            return;
        }
        self.next_overlay();
    }

    /// Show What's new if it waits, else the tip if it is due.
    fn next_overlay(&mut self) {
        if let Some(notes) = self.whats_new.take() {
            self.config.last_run_version = Some(update::VERSION.to_string());
            self.save_config();
            self.overlay = Some(Overlay::WhatsNew(WhatsNew { notes }));
        } else if self.config.offer_shortcut_tip() {
            self.overlay = Some(Overlay::Tip(Tip::default()));
        } else {
            if !self.config.shortcut_tip_seen
                && !crate::os::hotkey::same_shortcut(&self.config.hotkey, crate::config::DEFAULT_HOTKEY)
            {
                // A shortcut of their own: no tip (the Shortcut tab's note stays).
                self.config.shortcut_tip_seen = true;
                self.save_config();
            }
            self.overlay = None;
        }
    }

    /// The tip was answered or dismissed: it doesn't come back.
    fn tip_seen(&mut self) {
        if !self.config.shortcut_tip_seen {
            self.config.shortcut_tip_seen = true;
            self.save_config();
        }
    }

    fn show_popup(&mut self, ctx: &egui::Context) {
        if self.visible {
            self.palette.request_focus();
            win::show_and_focus(self.hwnd);
            return;
        }
        // Pick the monitor before we take the foreground ourselves.
        let (work, scale) = win::active_monitor();

        self.generation += 1;
        self.snapshot = Snapshot::new(self.generation, win::enumerate());
        self.snapshot.set_history(self.history_items());
        self.dir_cache = None;
        self.palette.reset();
        self.pending_tab = None;
        self.pending_browser = None;
        self.explorer_pending = false;
        self.browsers_pending = false;
        if let Some(w) = &self.worker {
            if !self.snapshot.explorer_windows().is_empty() {
                w.request(Request::Scan {
                    generation: self.generation,
                });
                self.explorer_pending = true;
            }
            let config = &self.config;
            let browsers: Vec<_> = self
                .snapshot
                .browser_windows()
                .into_iter()
                .filter(|b| {
                    if b.spec.engine == TabEngine::Terminal {
                        config.terminal_tabs
                    } else {
                        config.browser_tabs
                    }
                })
                .collect();
            if !browsers.is_empty() {
                self.browsers_label = if browsers.iter().all(|b| b.spec.engine == TabEngine::Terminal) {
                    "Reading Terminal tabs…"
                } else {
                    "Reading browser tabs…"
                };
                w.request(Request::ScanBrowsers {
                    generation: self.generation,
                    windows: browsers,
                });
                self.browsers_pending = true;
            }
        }
        self.update_busy();
        self.refresh_results();

        win::place(self.hwnd, work, scale, styles::POPUP_SIZE);
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        self.visible = true;
        self.had_focus = false;
        self.place_again = Some((work, scale));
        self.focus_attempts = 3;
        ctx.request_repaint();
    }

    fn hide(&mut self, ctx: &egui::Context) {
        if self.visible {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        if self.visible {
            self.hidden_since = Instant::now();
        }
        self.visible = false;
        self.settings = None;
        if matches!(self.overlay.take(), Some(Overlay::Tip(_))) {
            self.tip_seen();
        }
        self.pending_tab = None;
        self.pending_browser = None;
        self.explorer_pending = false;
        self.browsers_pending = false;
        self.palette.busy = None;
        // Results hold window handles; don't keep them around while hidden.
        self.shown.clear();
        self.snapshot = Snapshot::default();
        self.dir_cache = None;
        if self.config_dirty {
            self.save_config();
        }
    }

    fn exit(&mut self, ctx: &egui::Context) {
        if self.exiting {
            return;
        }
        self.exiting = true;
        self.hide(ctx);
        self.hotkeys = None; // unregisters the shortcut
        self.tray = None; // removes the icon
        if let Some(mut w) = self.worker.take() {
            w.shutdown();
        }
        self.updates = None;
        if let Some(mut i) = self.instance.take() {
            i.stop();
        }
        self.save_config();
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn toggle_startup(&mut self) {
        let want = !startup::is_enabled();
        if let Err(e) = startup::set_enabled(want, &self.exe) {
            os::warn(format!("Could not change “Start with Windows”: {e}"));
        }
        if let Some(t) = &self.tray {
            t.set_startup_checked(startup::is_enabled());
        }
    }

    /// Tray "Settings…": show the popup with the settings view.
    fn open_settings(&mut self, ctx: &egui::Context) {
        self.show_popup(ctx);
        if matches!(self.overlay.take(), Some(Overlay::Tip(_))) {
            self.tip_seen();
        }
        let general = General {
            max_results: self.config.max_results,
            browser_tabs: self.config.browser_tabs,
            terminal_tabs: self.config.terminal_tabs,
            web_search: self.config.web_search,
            start_with_windows: startup::is_enabled(),
            recent_count: self.config.recent.len(),
            folder_count: self.config.folders.len(),
            clear_recent: false,
            clear_folders: false,
        };
        self.settings = Some(Settings::new(
            general,
            &self.config.hotkey,
            &self.config.search_engine,
            &self.config.custom_search_url,
            crate::ui::settings::UpdatesEditor {
                check: self.config.update_check,
                auto_install: self.config.update_auto_install,
                info: self.update_info.clone(),
                can_install: self.can_install(),
            },
        ));
    }

    /// Apply the Updates tab and return to the search.
    fn save_updates(&mut self, check: bool, auto_install: bool) {
        self.config.update_check = check;
        self.config.update_auto_install = auto_install;
        self.save_config();
        if let Some(u) = &self.updates {
            u.request(update::Request::SetAutoCheck(check));
        }
        self.settings = None;
        self.palette.request_focus();
        self.palette.status = Some(Status::Info("Settings saved".into()));
    }

    fn can_install(&self) -> bool {
        self.install_kind == InstallKind::Installed && self.update_ready.is_some() && self.update_source.is_some()
    }

    /// Start the downloaded installer and exit; it installs over this copy and
    /// starts QuickSwitch again.
    fn install_update(&mut self, ctx: &egui::Context) {
        if !self.can_install() {
            return;
        }
        let (Some(ready), Some(source)) = (&self.update_ready, &self.update_source) else {
            return;
        };
        match update::start_installer(ready, source) {
            Ok(()) => {
                os::log(&format!("Installing update {}", ready.feed.version));
                self.exit(ctx);
            }
            Err(e) => {
                os::log(&e);
                self.update_ready = None;
                if let Some(t) = &mut self.tray {
                    t.set_update(None);
                }
                self.set_update_info(update::Info {
                    state: update::State::Failed(e),
                    checked_at: self.update_info.checked_at.clone(),
                });
            }
        }
    }

    fn set_update_info(&mut self, info: update::Info) {
        if let Some(s) = self.settings.as_mut() {
            s.updates.info = info.clone();
        }
        self.update_info = info;
        let can = self.can_install();
        if let Some(s) = self.settings.as_mut() {
            s.updates.can_install = can;
        }
    }

    fn handle_update(&mut self, ctx: &egui::Context, event: update::Event) {
        match event {
            update::Event::Info(info) => self.set_update_info(info),
            update::Event::Ready(ready) => {
                if let Some(t) = &mut self.tray
                    && self.install_kind == InstallKind::Installed
                {
                    t.set_update(Some(&ready.feed.version));
                }
                self.update_ready = Some(ready);
                let info = self.update_info.clone();
                self.set_update_info(info);
            }
            update::Event::Tick => {
                let idle = !self.visible && self.hidden_since.elapsed() >= update::IDLE_BEFORE_INSTALL;
                if idle && self.config.update_auto_install && self.can_install() {
                    self.install_update(ctx);
                }
            }
        }
    }

    /// Apply the General tab and return to the search.
    fn save_general(&mut self, g: General) {
        self.config.max_results = g.max_results.clamp(1, crate::config::MAX_RESULTS);
        self.config.browser_tabs = g.browser_tabs;
        self.config.terminal_tabs = g.terminal_tabs;
        self.config.web_search = g.web_search;
        if g.clear_recent {
            self.config.recent.clear();
        }
        if g.clear_folders {
            self.config.folders.clear();
            self.snapshot.set_history(Vec::new());
        }
        self.save_config();
        if g.start_with_windows != startup::is_enabled()
            && let Err(e) = startup::set_enabled(g.start_with_windows, &self.exe)
        {
            os::warn(format!("Could not change “Start with Windows”: {e}"));
        }
        if let Some(t) = &self.tray {
            t.set_browser_tabs_checked(self.config.browser_tabs);
            t.set_web_search_checked(self.config.web_search);
            t.set_startup_checked(startup::is_enabled());
        }
        self.settings = None;
        self.palette.request_focus();
        self.refresh_results();
        self.palette.status = Some(Status::Info("Settings saved".into()));
    }

    /// Use the picked search engine and return to the search.
    fn save_web(&mut self, engine: String, custom_url: String) {
        self.config.search_engine = engine;
        self.config.custom_search_url = custom_url;
        self.save_config();
        self.settings = None;
        self.palette.request_focus();
        self.palette.status = Some(Status::Info(format!("Web search: {}", self.engine().name)));
    }

    /// Switch to the picked shortcut. On failure the old one stays active and
    /// the settings view shows why.
    fn save_shortcut(&mut self, text: String) {
        let result = match self.hotkeys.as_mut() {
            Some(h) => h.replace(&text),
            None => Err("Global shortcuts are unavailable on this system.".into()),
        };
        match result {
            Ok(()) => {
                if let Some(t) = &self.tray {
                    t.set_hotkey_label(&text);
                }
                self.config.hotkey = text.clone();
                self.save_config();
                self.settings = None;
                self.palette.request_focus();
                self.palette.status = Some(Status::Info(format!("Shortcut changed to {text}")));
            }
            Err(e) => {
                if let Some(settings) = self.settings.as_mut() {
                    settings.shortcut.status = Some(Status::Error(e));
                } else {
                    self.last_shortcut_error = Some(e);
                }
            }
        }
    }

    fn save_config(&mut self) {
        self.config_dirty = false;
        if let Some(p) = &self.config_path
            && let Err(e) = self.config.save(p)
        {
            os::log(&format!("Could not save config: {e}"));
        }
    }

    /// Remembered folders as search items.
    fn history_items(&self) -> Vec<SearchItem> {
        self.config
            .folders
            .iter()
            .map(|f| folder_item(PathBuf::from(f), &self.home))
            .collect()
    }

    // ----- search -----------------------------------------------------------

    fn refresh_results(&mut self) {
        let query = self.palette.query.clone();
        self.palette.status = None;
        self.palette.empty_hint = None;
        self.path_mode = paths::looks_like_path(&query);
        if self.path_mode {
            self.shown = self.folder_suggestions(&query);
            return;
        }
        let limit = self.config.max_results;
        let qualifier = parse_qualifier(&query);

        // A type filter ("browser: mail") searches every result of its kinds,
        // the ones an empty query hides included. Without one, remembered
        // folders and background tabs are searchable, but an empty query
        // lists only open windows and tabs, one row per browser window.
        let (pool, text, web): (Vec<SearchItem>, &str, WebMode) = match qualifier {
            Some((q, rest)) => {
                self.palette.status = Some(Status::Info(match q.web {
                    WebMode::Gpt => "Enter asks ChatGPT in your browser".to_string(),
                    _ => format!("Only {}", q.label),
                }));
                let pool = self
                    .snapshot
                    .items
                    .iter()
                    .filter(|i| q.kinds.contains(&i.kind()))
                    .cloned()
                    .collect();
                (pool, rest, q.web)
            }
            None if query.trim().is_empty() => (self.snapshot.listed_items().to_vec(), "", WebMode::None),
            None => (self.snapshot.items.clone(), query.as_str(), WebMode::None),
        };

        // The web row: first for web:/browser:, the only row for gpt:, and
        // without a filter (when switched on) first only if nothing else
        // matches, otherwise last.
        let engine = self.engine();
        let row = match web {
            WebMode::Gpt => web_item(text, &engine, true),
            WebMode::First => web_item(text, &engine, false),
            WebMode::None if qualifier.is_none() && self.config.web_search => web_item(text, &engine, false),
            WebMode::None => None,
        };
        let room = if row.is_some() {
            limit.saturating_sub(1).max(1)
        } else {
            limit
        };
        let hits = if web == WebMode::Gpt {
            Vec::new()
        } else {
            self.ranker.rank(&pool, text, &self.config.recent, room)
        };
        let mut shown: Vec<Shown> = hits
            .into_iter()
            .map(|h| Shown {
                item: pool[h.index].clone(),
                title_hl: h.title_hl,
                subtitle_hl: h.subtitle_hl,
                completion: None,
            })
            .collect();
        if let Some(row) = row {
            if web != WebMode::None || shown.is_empty() {
                shown.insert(0, Shown::plain(row));
            } else {
                shown.push(Shown::plain(row));
            }
        }
        if shown.is_empty()
            && let Some((q, _)) = qualifier
        {
            self.palette.empty_hint = Some(self.empty_hint(q, text));
        }
        self.shown = shown;
    }

    /// What an empty result list says under a type filter: a prompt when
    /// nothing is typed yet, otherwise that nothing of that kind matches.
    fn empty_hint(&self, q: Qualifier, text: &str) -> String {
        let text = text.trim();
        let mut hint = if text.is_empty() {
            q.empty.to_string()
        } else {
            format!("No {} match \u{201c}{text}\u{201d}", q.label)
        };
        let reading = (self.explorer_pending && q.kinds.contains(&Kind::ExplorerTab))
            || (self.browsers_pending && (q.kinds.contains(&Kind::BrowserTab) || q.kinds.contains(&Kind::TerminalTab)));
        if reading {
            hint.push_str(" (still reading tabs\u{2026})");
        }
        hint
    }

    /// The search engine chosen in Settings.
    fn engine(&self) -> Engine {
        Engine::from_settings(&self.config.search_engine, &self.config.custom_search_url)
    }

    /// Ctrl+Enter: search the web for the typed text (after any filter word;
    /// `gpt:` asks ChatGPT), whatever row is selected.
    fn web_search_now(&mut self, ctx: &egui::Context) {
        let query = self.palette.query.clone();
        let (text, gpt) = match parse_qualifier(&query) {
            Some((q, rest)) => (rest.to_string(), q.web == WebMode::Gpt),
            None => (query.clone(), false),
        };
        if let Some(item) = web_item(&text, &self.engine(), gpt) {
            self.activate_item(ctx, item);
        }
    }

    /// Folder input: the subfolders of the typed folder that match the last,
    /// partly typed name, like a wildcard `ls`.
    fn folder_suggestions(&mut self, query: &str) -> Vec<Shown> {
        let completion = match paths::completion(query, &self.home) {
            None => return Vec::new(),
            Some(Err(e)) if e == paths::UNC_NOT_LISTED => {
                // Network paths are not listed or checked while typing: an
                // unreachable server could stall the popup.
                return match paths::resolve(query, &self.home) {
                    Some(Ok(p)) => {
                        let mut item = self.folder_result(p);
                        item.subtitle.push_str(" · checked when opened");
                        vec![Shown::plain(item)]
                    }
                    Some(Err(msg)) => {
                        self.palette.status = Some(Status::Error(msg));
                        Vec::new()
                    }
                    None => Vec::new(),
                };
            }
            Some(Err(msg)) => {
                self.palette.status = Some(Status::Error(msg));
                return Vec::new();
            }
            Some(Ok(c)) => c,
        };
        // A pasted or typed file path: the file itself is the first row.
        let file = paths::file(query, &self.home);
        let entries = match self.list_dir(&completion.dir) {
            Ok(e) => e,
            Err(_) if file.is_some() => Rc::new(Vec::new()),
            Err(_) => {
                self.palette.status = Some(Status::Error(format!(
                    "Folder not found: {}",
                    display_path(&completion.dir, &self.home)
                )));
                return Vec::new();
            }
        };

        let limit = self.config.max_results;
        let mut out = Vec::new();
        if let Some(path) = file {
            out.push(Shown::plain(file_item(path, &self.home)));
        }
        if completion.partial.is_empty() {
            // Right after a separator: the folder itself first.
            out.push(Shown::plain(self.folder_result(completion.dir.clone())));
        }
        let partial_lower = completion.partial.to_lowercase();
        let mut matches: Vec<(u32, usize, Vec<usize>)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                !e.hidden || (!partial_lower.is_empty() && e.name.to_lowercase().starts_with(&partial_lower))
            })
            .filter_map(|(i, e)| {
                self.ranker
                    .match_name(&e.name, &completion.partial)
                    .map(|(score, hl)| (score, i, hl))
            })
            .collect();
        matches.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, i, hl) in matches.into_iter().take(limit.saturating_sub(out.len())) {
            let name = &entries[i].name;
            let item = self.folder_result(completion.dir.join(name));
            // A tab's title is the folder's display name, which is normally the
            // same as the folder name; only then do the highlights line up.
            let title_hl = if item.title == *name { hl } else { Vec::new() };
            out.push(Shown {
                item,
                title_hl,
                subtitle_hl: Vec::new(),
                completion: Some(completion.complete(name)),
            });
        }
        if out.is_empty() {
            self.palette.status = Some(Status::Error(format!(
                "No folder matching “{}” in {}",
                completion.partial,
                display_path(&completion.dir, &self.home)
            )));
        }
        out
    }

    /// Subfolders of `dir`, cached while the user types in the same folder.
    fn list_dir(&mut self, dir: &Path) -> std::io::Result<Rc<Vec<paths::DirEntry>>> {
        if let Some((cached, entries)) = &self.dir_cache
            && cached == dir
        {
            return Ok(entries.clone());
        }
        let entries = Rc::new(paths::list_dirs(dir)?);
        self.dir_cache = Some((dir.to_path_buf(), entries.clone()));
        Ok(entries)
    }

    /// The row for a folder: its open Explorer tab if there is one (Enter
    /// switches to it), otherwise a folder to open.
    fn folder_result(&self, path: PathBuf) -> SearchItem {
        match self.snapshot.tab_for(&path) {
            Some(tab) => tab.clone(),
            None => folder_item(path, &self.home),
        }
    }

    fn activate(&mut self, ctx: &egui::Context, index: usize) {
        let Some(item) = self.shown.get(index).map(|s| s.item.clone()) else {
            return;
        };
        self.activate_item(ctx, item);
    }

    fn activate_item(&mut self, ctx: &egui::Context, item: SearchItem) {
        match &item.target {
            Target::Window { hwnd } => match win::activate(*hwnd) {
                Ok(()) => {
                    self.remember(&item);
                    self.hide(ctx);
                }
                Err(e) => self.fail(*hwnd, e),
            },
            Target::ExplorerTab {
                explorer_hwnd,
                tab_hwnd,
                name,
                nth,
                ..
            } => {
                let explorer = *explorer_hwnd;
                if !win::is_window(explorer) {
                    self.fail(explorer, "That Explorer window has closed.".into());
                    return;
                }
                self.remember(&item);
                // Already the shown tab: just bring its window forward.
                if win::active_explorer_tab(explorer) == Some(*tab_hwnd) {
                    match win::activate(explorer) {
                        Ok(()) => self.hide(ctx),
                        Err(e) => self.fail(explorer, e),
                    }
                    return;
                }
                // A minimized window has no tab strip to click: restore it first.
                if win::is_minimized(explorer) {
                    let _ = win::activate(explorer);
                }
                if let Some(w) = &self.worker {
                    w.request(Request::Select {
                        explorer_hwnd: explorer,
                        tab_hwnd: *tab_hwnd,
                        name: name.clone(),
                        nth: *nth,
                    });
                    self.pending_tab = Some(explorer);
                    self.update_busy();
                }
            }
            Target::BrowserTab {
                window_hwnd,
                key,
                name,
                nth,
                ..
            } => {
                let window = *window_hwnd;
                if !win::is_window(window) {
                    self.fail(window, "That window has closed.".into());
                    return;
                }
                self.remember(&item);
                // A minimized window has no tab strip to read: restore it first.
                if win::is_minimized(window) {
                    let _ = win::activate(window);
                }
                if let Some(w) = &self.worker {
                    w.request(Request::SelectBrowserTab {
                        window_hwnd: window,
                        key: *key,
                        name: name.clone(),
                        nth: *nth,
                    });
                    self.pending_tab = Some(window);
                    self.pending_browser = Some(item.clone());
                    self.update_busy();
                }
            }
            Target::OpenFile { path } => match actions::open_file(path) {
                Ok(()) => self.hide(ctx),
                Err(e) => self.palette.status = Some(Status::Error(e)),
            },
            Target::Web { url } => match actions::open_url(url) {
                Ok(()) => self.hide(ctx),
                Err(e) => self.palette.status = Some(Status::Error(e)),
            },
            Target::OpenFolder { path } => {
                // Already open in a tab (the scan may have finished after the
                // row was built): switch to it instead of opening another.
                if let Some(tab) = self.snapshot.tab_for(path).cloned() {
                    self.activate_item(ctx, tab);
                    return;
                }
                match actions::open_folder(path) {
                    Ok(()) => {
                        self.remember(&item);
                        self.hide(ctx);
                    }
                    // A network path is only checked on Enter, and may be a file.
                    Err(_) if path.is_file() => self.activate_item(ctx, file_item(path.clone(), &self.home)),
                    Err(e) => {
                        if !path.is_dir() {
                            self.config.forget_folder(path);
                            self.config_dirty = true;
                            self.snapshot.remove_folder(path);
                            self.refresh_results();
                        }
                        self.palette.status = Some(Status::Error(e));
                    }
                }
            }
        }
    }

    /// Shift+Enter: show a file in Explorer; any other row activates as usual.
    fn reveal(&mut self, ctx: &egui::Context, index: usize) {
        let Some(item) = self.shown.get(index).map(|s| s.item.clone()) else {
            return;
        };
        match &item.target {
            Target::OpenFile { path } => match actions::reveal(path) {
                Ok(()) => self.hide(ctx),
                Err(e) => self.palette.status = Some(Status::Error(e)),
            },
            _ => self.activate_item(ctx, item),
        }
    }

    /// Show an error; if the target window is gone, refresh rather than crash.
    fn fail(&mut self, hwnd: isize, msg: String) {
        if !win::is_window(hwnd) {
            self.snapshot.remove_window(hwnd);
            self.refresh_results();
        }
        self.palette.status = Some(Status::Error(msg));
    }

    /// Footer progress text for whatever the worker is still doing.
    fn update_busy(&mut self) {
        self.palette.busy = if self.pending_tab.is_some() {
            Some("Switching tab…".into())
        } else if self.explorer_pending {
            Some("Reading Explorer tabs…".into())
        } else if self.browsers_pending {
            Some(self.browsers_label.into())
        } else {
            None
        };
    }

    fn remember(&mut self, item: &SearchItem) {
        self.config.push_recent(&item.recent_key);
        if let Some(folder) = item.folder() {
            self.config.push_folder(folder);
        }
        self.save_config();
    }

    fn handle(&mut self, ctx: &egui::Context, cmd: AppCommand) {
        match cmd {
            AppCommand::Toggle => {
                if self.visible {
                    self.hide(ctx);
                } else {
                    self.open(ctx);
                }
            }
            AppCommand::Open => self.open(ctx),
            AppCommand::OpenSettings => self.open_settings(ctx),
            AppCommand::ToggleWebSearch => {
                self.config.web_search = !self.config.web_search;
                self.save_config();
                if let Some(t) = &self.tray {
                    t.set_web_search_checked(self.config.web_search);
                }
            }
            AppCommand::ToggleStartup => self.toggle_startup(),
            AppCommand::ToggleBrowserTabs => {
                self.config.browser_tabs = !self.config.browser_tabs;
                self.save_config();
                if let Some(t) = &self.tray {
                    t.set_browser_tabs_checked(self.config.browser_tabs);
                }
            }
            AppCommand::Exit => self.exit(ctx),
            AppCommand::InstallUpdate => self.install_update(ctx),
            AppCommand::Update(event) => self.handle_update(ctx, event),
            AppCommand::Tabs { generation, tabs } => {
                // Late answers (palette closed or reopened since) are ignored.
                if self.visible && self.snapshot.merge_tabs(generation, &tabs, &self.home) {
                    if self.config.note_folders(tabs.iter().filter_map(|t| t.path.as_deref())) {
                        self.config_dirty = true;
                    }
                    self.explorer_pending = false;
                    self.update_busy();
                    self.refresh_results();
                }
            }
            AppCommand::BrowserTabs { generation, tabs } => {
                if self.visible && self.snapshot.merge_browser_tabs(generation, &tabs) {
                    self.browsers_pending = false;
                    self.update_busy();
                    self.refresh_results();
                }
            }
            AppCommand::BrowserTabSelected {
                window_hwnd,
                result,
                gone,
            } => {
                if self.pending_tab != Some(window_hwnd) {
                    return;
                }
                self.pending_tab = None;
                let item = self.pending_browser.take();
                self.update_busy();
                let result = result.and_then(|()| {
                    if win::is_foreground(window_hwnd) {
                        Ok(())
                    } else {
                        win::activate(window_hwnd)
                    }
                });
                match result {
                    Ok(()) => self.hide(ctx),
                    Err(e) => {
                        if gone && let Some(item) = item {
                            self.snapshot.remove_item(&item);
                            self.refresh_results();
                        }
                        self.fail(window_hwnd, e);
                    }
                }
            }
            AppCommand::TabSelected { explorer_hwnd, result } => {
                if self.pending_tab != Some(explorer_hwnd) {
                    return;
                }
                self.pending_tab = None;
                self.update_busy();
                let bring_forward = |()| {
                    if win::is_foreground(explorer_hwnd) {
                        Ok(())
                    } else {
                        win::activate(explorer_hwnd)
                    }
                };
                match result.and_then(bring_forward) {
                    Ok(()) => self.hide(ctx),
                    Err(e) => self.fail(explorer_hwnd, e),
                }
            }
        }
    }
}

impl eframe::App for QuickSwitchApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.startup == Startup::Painted {
            // Skip the hide if the user already opened the popup meanwhile.
            if !self.visible {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
            self.startup = Startup::Done;
        }

        // Alt+F4 or a system close on the popup hides it; only Exit quits.
        if ctx.input(|i| i.viewport().close_requested()) && !self.exiting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide(ctx);
        }

        while let Ok(cmd) = self.rx.try_recv() {
            self.handle(ctx, cmd);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.startup == Startup::AwaitFirstPaint {
            self.startup = Startup::Painted;
            ctx.request_repaint();
            return;
        }
        if !self.visible || self.exiting {
            return;
        }

        if let Some((work, scale)) = self.place_again.take() {
            win::place(self.hwnd, work, scale, styles::POPUP_SIZE);
        }
        if self.focus_attempts > 0 {
            if win::is_foreground(self.hwnd) {
                self.focus_attempts = 0;
            } else {
                self.focus_attempts -= 1;
                win::show_and_focus(self.hwnd);
                ctx.request_repaint();
            }
        }

        // Hide when focus moves elsewhere (click-away), but only after the
        // popup actually had focus once since it was shown.
        match ctx.input(|i| i.viewport().focused) {
            Some(true) => self.had_focus = true,
            Some(false) if self.had_focus && self.pending_tab.is_none() => {
                self.hide(&ctx);
                return;
            }
            _ => {}
        }

        if let Some(settings) = self.settings.as_mut() {
            match settings.show(ui) {
                Some(SettingsAction::SaveGeneral(g)) => self.save_general(g),
                Some(SettingsAction::SaveShortcut(text)) => self.save_shortcut(text),
                Some(SettingsAction::SaveWeb { engine, custom_url }) => self.save_web(engine, custom_url),
                Some(SettingsAction::SaveUpdates { check, auto_install }) => self.save_updates(check, auto_install),
                Some(SettingsAction::CheckForUpdates) => {
                    if let Some(u) = &self.updates {
                        u.request(update::Request::CheckNow);
                    }
                }
                Some(SettingsAction::InstallUpdate) => self.install_update(&ctx),
                Some(SettingsAction::OpenPage(url)) => {
                    if let Err(e) = actions::open_url(&url) {
                        os::log(&e);
                    } else {
                        self.hide(&ctx);
                    }
                }
                Some(SettingsAction::Cancel) => self.hide(&ctx),
                None => {}
            }
            return;
        }

        match self.overlay.as_mut() {
            Some(Overlay::WhatsNew(view)) => {
                if overlay_frame(ui, |ui| view.show(ui)) {
                    self.next_overlay();
                    self.palette.request_focus();
                }
                return;
            }
            Some(Overlay::Tip(tip)) => {
                match overlay_frame(ui, |ui| tip.show(ui)) {
                    Some(TipAction::Switch) => {
                        self.save_shortcut(SUGGESTED_HOTKEY.to_string());
                        if self.config.hotkey == SUGGESTED_HOTKEY {
                            self.tip_seen();
                            self.overlay = None;
                        } else if let Some(Overlay::Tip(tip)) = self.overlay.as_mut() {
                            tip.error = self.last_shortcut_error.take();
                        }
                    }
                    Some(TipAction::Keep) => {
                        self.tip_seen();
                        self.overlay = None;
                        self.palette.request_focus();
                        self.palette.status = Some(Status::Info(format!(
                            "Kept {}. The tip is also in Settings → Shortcut.",
                            self.config.hotkey
                        )));
                    }
                    None => {}
                }
                return;
            }
            None => {}
        }

        match self.palette.show(ui, &self.shown, self.path_mode) {
            Some(PaletteAction::Hide) => self.hide(&ctx),
            Some(PaletteAction::QueryChanged | PaletteAction::Completed) => self.refresh_results(),
            Some(PaletteAction::Activate(i)) => self.activate(&ctx, i),
            Some(PaletteAction::WebSearch) => self.web_search_now(&ctx),
            Some(PaletteAction::Reveal(i)) => self.reveal(&ctx, i),
            None => {}
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        styles::BG.to_normalized_gamma_f32()
    }
}

/// The popup's frame (background, border, margins) around an overlay view,
/// as the settings view draws it.
fn overlay_frame<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    use eframe::egui::{Align, Layout, Stroke};
    let rect = ui.max_rect();
    ui.painter().rect(
        rect,
        8.0,
        styles::BG,
        Stroke::new(1.0, styles::BORDER),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink2(egui::vec2(20.0, 14.0));
    let mut content = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    add(&mut content)
}
