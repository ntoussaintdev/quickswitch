//! Messages into the app's command queue.
//!
//! Tray, hotkey, second-launch and shell-worker callbacks run outside the egui
//! frame. They push one of these and call `egui::Context::request_repaint`,
//! which wakes `App::logic` even while the popup is hidden.

use eframe::egui;

use crate::search::{BrowserTabInfo, TabInfo};

#[derive(Debug)]
pub enum AppCommand {
    /// Hotkey: open if hidden, hide if shown.
    Toggle,
    /// Tray click / menu / second launch: open (or refocus).
    Open,
    /// Tray menu "Settings…": open the settings view.
    OpenSettings,
    /// Tray menu "Web search in results" was clicked.
    ToggleWebSearch,
    /// Tray menu "Start with Windows" was clicked.
    ToggleStartup,
    /// Tray menu "Search browser tabs" was clicked.
    ToggleBrowserTabs,
    /// Tray menu "Exit".
    Exit,
    /// Tray menu "Install update …".
    InstallUpdate,
    /// The update thread's news.
    Update(crate::update::Event),
    /// Shell worker finished listing Explorer tabs.
    Tabs { generation: u64, tabs: Vec<TabInfo> },
    /// Shell worker finished switching to a tab.
    TabSelected {
        explorer_hwnd: isize,
        result: Result<(), String>,
    },
    /// Shell worker finished reading browser tabs.
    BrowserTabs { generation: u64, tabs: Vec<BrowserTabInfo> },
    /// Shell worker finished switching to a browser tab. `gone`: the tab or
    /// window no longer exists.
    BrowserTabSelected {
        window_hwnd: isize,
        result: Result<(), String>,
        gone: bool,
    },
}

/// Cloneable sender that also wakes the egui loop.
#[derive(Clone)]
pub struct CommandSender {
    tx: crossbeam_channel::Sender<AppCommand>,
    ctx: egui::Context,
}

impl CommandSender {
    pub fn new(tx: crossbeam_channel::Sender<AppCommand>, ctx: egui::Context) -> Self {
        CommandSender { tx, ctx }
    }

    pub fn send(&self, cmd: AppCommand) {
        if self.tx.send(cmd).is_ok() {
            self.ctx.request_repaint();
        }
    }
}
