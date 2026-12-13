//! What's new, shown once in place of the search box on the first open after
//! an update: the changelog lines of every version since the one that ran
//! before.

use eframe::egui::{self, Align, Key, Layout, Modifiers, RichText};

use super::styles::*;
use super::tip::pill;
use crate::changelog::VersionNotes;

pub struct WhatsNew {
    pub notes: Vec<VersionNotes>,
}

impl WhatsNew {
    /// `true` once the user moves on (Enter, Esc or Continue).
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let mut done =
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter) | i.consume_key(Modifiers::NONE, Key::Escape));

        ui.horizontal(|ui| {
            ui.label(pill("WHAT'S NEW"));
            ui.add_space(6.0);
            ui.label(RichText::new(format!("QuickSwitch {}", crate::update::VERSION)).size(SEARCH_FONT));
        });
        ui.add_space(8.0);

        let footer = 34.0;
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - footer).max(40.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for v in &self.notes {
                    let head = if v.date.is_empty() {
                        v.version.clone()
                    } else {
                        format!("{}   {}", v.version, v.date)
                    };
                    ui.label(RichText::new(head).size(SMALL_FONT).color(TEXT_FAINT));
                    for line in &v.lines {
                        ui.label(format!("•  {line}"));
                    }
                    ui.add_space(6.0);
                }
            });

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Enter or Esc continue")
                        .size(SMALL_FONT)
                        .color(TEXT_FAINT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Continue").clicked() {
                        done = true;
                    }
                });
            });
        });
        done
    }
}
