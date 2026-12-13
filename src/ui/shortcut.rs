//! Shortcut tab of the settings view: three modifier dropdowns and a key
//! dropdown. Keys can't be recorded by pressing them because Windows handles
//! many Win+key combinations before an app sees them.

use eframe::egui::{self, Align, ComboBox, Key, Layout, Modifiers, RichText};

use super::palette::Status;
use super::styles::*;
use crate::config::SUGGESTED_HOTKEY;
use crate::os::hotkey::{KEYS, Mod, Shortcut, same_shortcut};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutAction {
    /// Use this shortcut text (already validated).
    Save(String),
    Cancel,
}

pub struct ShortcutEditor {
    choice: Shortcut,
    /// The shortcut in use now, shown for reference.
    current: String,
    /// Error from the last save attempt (e.g. the combination is taken).
    pub status: Option<Status>,
}

impl ShortcutEditor {
    /// Start from the current shortcut, or the default if the dropdowns can't
    /// show it (e.g. a key that isn't offered).
    pub fn new(current: &str) -> Self {
        let parsed = Shortcut::from_text(current);
        let status = parsed.is_none().then(|| {
            Status::Info(format!(
                "“{current}” can't be shown in the dropdowns; pick a new shortcut"
            ))
        });
        ShortcutEditor {
            choice: parsed.unwrap_or_default(),
            current: current.to_string(),
            status,
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<ShortcutAction> {
        let mut action = None;
        let text = self.choice.to_text();

        // Enter/Esc act on the view, unless a dropdown is open (then they
        // pick or close the dropdown).
        if !egui::Popup::is_any_open(ui.ctx()) {
            let (enter, escape) = ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::Enter),
                    i.consume_key(Modifiers::NONE, Key::Escape),
                )
            });
            if escape {
                return Some(ShortcutAction::Cancel);
            }
            if enter && let Ok(t) = &text {
                action = Some(ShortcutAction::Save(t.clone()));
            }
        }

        ui.label(RichText::new(format!("Opens QuickSwitch from anywhere. Current: {}", self.current)).color(TEXT_WEAK));
        ui.add_space(18.0);

        let before = self.choice.clone();
        ui.horizontal(|ui| {
            for (i, slot) in self.choice.mods.iter_mut().enumerate() {
                ComboBox::from_id_salt(("shortcut-mod", i))
                    .width(96.0)
                    .selected_text(slot.map_or("(none)", Mod::label))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(slot, None, "(none)");
                        for m in Mod::ALL {
                            ui.selectable_value(slot, Some(m), m.label());
                        }
                    })
                    .response
                    .accessible_name(format!("Modifier key {}", i + 1));
                ui.label(RichText::new("+").color(TEXT_WEAK));
            }
            ComboBox::from_id_salt("shortcut-key")
                .width(96.0)
                .height(180.0)
                .selected_text(self.choice.key)
                .show_ui(ui, |ui| {
                    for &k in KEYS {
                        ui.selectable_value(&mut self.choice.key, k, k);
                    }
                })
                .response
                .accessible_name("Key");
        });
        // The efficiency tip, until the one-hand shortcut is in use or picked.
        let picked_suggested = text.as_ref().is_ok_and(|t| same_shortcut(t, SUGGESTED_HOTKEY));
        if !same_shortcut(&self.current, SUGGESTED_HOTKEY) && !picked_suggested {
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(ACCENT.gamma_multiply(0.12))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(super::tip::pill("EFFICIENCY TIP"));
                        ui.label(format!("{SUGGESTED_HOTKEY} opens QuickSwitch with one hand."));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button(format!("Use {SUGGESTED_HOTKEY}")).clicked()
                                && let Some(s) = Shortcut::from_text(SUGGESTED_HOTKEY)
                            {
                                self.choice = s;
                            }
                        });
                    });
                });
        }
        if self.choice != before {
            self.status = None;
        }

        ui.add_space(14.0);
        match (&self.status, &text) {
            (Some(Status::Error(msg)), _) | (None, Err(msg)) => {
                ui.label(RichText::new(msg).color(ERROR));
            }
            (Some(Status::Info(msg)), _) => {
                ui.label(RichText::new(msg).color(TEXT_WEAK));
            }
            (None, Ok(t)) if *t == self.current => {
                ui.label(RichText::new("This is the current shortcut.").color(TEXT_WEAK));
            }
            (None, Ok(t)) => {
                ui.label(RichText::new(format!("New shortcut: {t}")).color(TEXT));
            }
        }

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Enter save   Esc cancel")
                        .size(SMALL_FONT)
                        .color(TEXT_FAINT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let save = ui.add_enabled(text.is_ok(), egui::Button::new("Save"));
                    if save.clicked()
                        && let Ok(t) = &text
                    {
                        action = Some(ShortcutAction::Save(t.clone()));
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some(ShortcutAction::Cancel);
                    }
                });
            });
        });

        action
    }
}
