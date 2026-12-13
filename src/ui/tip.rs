//! The efficiency tip, shown once in place of the search box: a small
//! keyboard shows that Ctrl+Shift+Q sits under the left hand, and one click
//! switches to it. The default shortcut stays Ctrl+Win+K.

use eframe::egui::{self, Align, Align2, Color32, FontId, Key, Layout, Modifiers, Pos2, Rect, RichText, Stroke, vec2};

use super::styles::*;
use crate::config::{DEFAULT_HOTKEY, SUGGESTED_HOTKEY};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipAction {
    Switch,
    Keep,
}

#[derive(Default)]
pub struct Tip {
    /// Why switching failed (the keys are taken); the old shortcut still works.
    pub error: Option<String>,
}

/// Keys of the drawn keyboard: label, width in key units, how it is marked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Plain,
    /// Part of the suggested shortcut.
    Go,
    /// Part of the shortcut in use now.
    Now,
}

/// A drawn key: label, width in key units, marking.
type DrawnKey = (&'static str, f32, Mark);

/// Rows of the drawn keyboard: indent in key units, then the keys.
const ROWS: [(f32, &[DrawnKey]); 4] = [
    (
        0.0,
        &[
            ("Q", 1.0, Mark::Go),
            ("W", 1.0, Mark::Plain),
            ("E", 1.0, Mark::Plain),
            ("R", 1.0, Mark::Plain),
            ("T", 1.0, Mark::Plain),
            ("Y", 1.0, Mark::Plain),
            ("U", 1.0, Mark::Plain),
            ("I", 1.0, Mark::Plain),
            ("O", 1.0, Mark::Plain),
            ("P", 1.0, Mark::Plain),
        ],
    ),
    (
        0.3,
        &[
            ("A", 1.0, Mark::Plain),
            ("S", 1.0, Mark::Plain),
            ("D", 1.0, Mark::Plain),
            ("F", 1.0, Mark::Plain),
            ("G", 1.0, Mark::Plain),
            ("H", 1.0, Mark::Plain),
            ("J", 1.0, Mark::Plain),
            ("K", 1.0, Mark::Now),
            ("L", 1.0, Mark::Plain),
        ],
    ),
    (
        0.0,
        &[
            ("Shift", 1.6, Mark::Go),
            ("Z", 1.0, Mark::Plain),
            ("X", 1.0, Mark::Plain),
            ("C", 1.0, Mark::Plain),
            ("V", 1.0, Mark::Plain),
            ("B", 1.0, Mark::Plain),
            ("N", 1.0, Mark::Plain),
            ("M", 1.0, Mark::Plain),
        ],
    ),
    (
        0.0,
        &[
            ("Ctrl", 1.6, Mark::Go),
            ("Win", 1.0, Mark::Now),
            ("Alt", 1.0, Mark::Plain),
            ("", 4.6, Mark::Plain),
            ("Alt", 1.0, Mark::Plain),
        ],
    ),
];

const KEY: f32 = 26.0;
const GAP: f32 = 4.0;
const PAD: f32 = 10.0;

impl Tip {
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<TipAction> {
        let mut action = None;
        let (enter, escape) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if enter {
            action = Some(TipAction::Switch);
        }
        if escape {
            action = Some(TipAction::Keep);
        }

        ui.label(pill("EFFICIENCY TIP"));
        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                keyboard(ui);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    legend_swatch(ui, ACCENT.gamma_multiply(0.6), None);
                    ui.label(RichText::new(SUGGESTED_HOTKEY).size(SMALL_FONT).color(TEXT_WEAK));
                    ui.add_space(8.0);
                    legend_swatch(ui, Color32::TRANSPARENT, Some(TEXT_WEAK));
                    ui.label(
                        RichText::new(format!("{DEFAULT_HOTKEY} (now)"))
                            .size(SMALL_FONT)
                            .color(TEXT_WEAK),
                    );
                });
            });
            ui.add_space(14.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("One hand is enough").size(SEARCH_FONT));
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "With {SUGGESTED_HOTKEY}, your left hand opens search and your right hand stays on the mouse."
                    ))
                    .color(TEXT_WEAK),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!(
                        "{DEFAULT_HOTKEY} stays the default. You can change it any time in Settings → Shortcut."
                    ))
                    .size(SMALL_FONT)
                    .color(TEXT_FAINT),
                );
                if let Some(e) = &self.error {
                    ui.add_space(8.0);
                    ui.label(RichText::new(e).color(ERROR));
                }
            });
        });

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Enter switch   Esc keep")
                        .size(SMALL_FONT)
                        .color(TEXT_FAINT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let switch =
                        egui::Button::new(RichText::new(format!("Switch to {SUGGESTED_HOTKEY}")).color(Color32::WHITE))
                            .fill(ACCENT);
                    if ui.add(switch).clicked() {
                        action = Some(TipAction::Switch);
                    }
                    if ui.button(format!("Keep {DEFAULT_HOTKEY}")).clicked() {
                        action = Some(TipAction::Keep);
                    }
                });
            });
        });
        action
    }
}

/// A small label on an accent background ("EFFICIENCY TIP").
pub fn pill(text: &str) -> RichText {
    RichText::new(text)
        .size(SMALL_FONT)
        .strong()
        .color(HIGHLIGHT)
        .background_color(ACCENT.gamma_multiply(0.18))
}

fn legend_swatch(ui: &mut egui::Ui, fill: Color32, outline: Option<Color32>) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2.0, fill);
    if let Some(c) = outline {
        dashed_rect(ui.painter(), rect, c);
    }
}

/// The left part of a keyboard with the two shortcuts marked, and a soft glow
/// where the left hand rests.
fn keyboard(ui: &mut egui::Ui) {
    let width = PAD * 2.0 + 10.0 * KEY + 9.0 * GAP;
    let height = PAD * 2.0 + 4.0 * KEY + 3.0 * GAP;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        8.0,
        Color32::from_rgb(0x18, 0x19, 0x1d),
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );
    // The left hand: over Q, Shift and Ctrl.
    let hand = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(2.4 * KEY, height - 8.0));
    painter.rect_filled(hand, 18.0, ACCENT.gamma_multiply(0.14));

    let label_font = FontId::proportional(10.5);
    for (row, (indent, keys)) in ROWS.iter().enumerate() {
        let mut x = rect.left() + PAD + indent * KEY;
        let y = rect.top() + PAD + row as f32 * (KEY + GAP);
        for &(label, units, mark) in keys.iter() {
            let w = units * KEY + (units - 1.0).max(0.0) * GAP;
            let key = Rect::from_min_size(Pos2::new(x, y), vec2(w, KEY));
            let (fill, text) = match mark {
                Mark::Go => (ACCENT.gamma_multiply(0.45), Color32::WHITE),
                Mark::Now => (ROW_HOVER, TEXT),
                Mark::Plain => (ROW_HOVER, TEXT_FAINT),
            };
            painter.rect_filled(key, 4.0, fill);
            match mark {
                Mark::Go => {
                    painter.rect_stroke(key, 4.0, Stroke::new(1.0, HIGHLIGHT), egui::StrokeKind::Inside);
                }
                Mark::Now => dashed_rect(&painter, key, TEXT_WEAK),
                Mark::Plain => {}
            }
            if !label.is_empty() {
                painter.text(key.center(), Align2::CENTER_CENTER, label, label_font.clone(), text);
            }
            x += w + GAP;
        }
    }
}

fn dashed_rect(painter: &egui::Painter, r: Rect, color: Color32) {
    let r = r.shrink(0.5);
    let points = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    painter.extend(egui::Shape::dashed_line(&points, Stroke::new(1.0, color), 3.0, 2.0));
}
