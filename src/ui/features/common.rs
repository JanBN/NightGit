//! Plumbing shared by the feature views: worker tasks, queued events, headers,
//! buttons and the confirmation dialog.
use crate::theme::{Space, TextSize};
use super::FeatureEvent;
use crate::git::GitResult;
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::widgets::{self, Icon};
use egui::{Align, Color32, Key, Layout, Margin, Modifiers, RichText, Sense, Stroke, vec2};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// One background computation. Starting a new one drops the result of the old.
pub struct Task<T> {
    rx: Option<Receiver<GitResult<T>>>,
}

impl<T> Default for Task<T> {
    fn default() -> Self {
        Self { rx: None }
    }
}

impl<T: Send + 'static> Task<T> {
    pub fn start(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce() -> GitResult<T> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(job))
                .unwrap_or_else(|_| Err("The background task failed.".into()));
            // A closed channel means the result is stale: nobody wants it.
            if tx.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
        self.rx = Some(rx);
    }

    pub fn running(&self) -> bool {
        self.rx.is_some()
    }

    pub fn cancel(&mut self) {
        self.rx = None;
    }

    pub fn poll(&mut self) -> Option<GitResult<T>> {
        let result = match self.rx.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("The background task failed.".into()),
        };
        self.rx = None;
        Some(result)
    }
}

/// A view may produce several events at once; the app receives one per frame.
#[derive(Default)]
pub struct Events(VecDeque<FeatureEvent>);

impl Events {
    pub fn push(&mut self, event: FeatureEvent) {
        self.0.push_back(event);
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.push(FeatureEvent::Toast { error: false, text: text.into() });
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.push(FeatureEvent::Toast { error: true, text: text.into() });
    }

    pub fn next(&mut self, ctx: &egui::Context) -> FeatureEvent {
        let event = self.0.pop_front().unwrap_or(FeatureEvent::None);
        if !self.0.is_empty() {
            ctx.request_repaint();
        }
        event
    }
}

/// Whether keyboard shortcuts of a view may act (no text field or popup).
pub fn keys_free(ctx: &egui::Context) -> bool {
    !egui::Popup::is_any_open(ctx) && !ctx.text_edit_focused()
}

pub fn escape(ctx: &egui::Context) -> bool {
    keys_free(ctx) && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
}

pub fn short(hash: &str) -> &str {
    hash.get(..8).unwrap_or(hash)
}

/// Title bar of a view: name, dimmed context, actions right to left (the close
/// button first). Returns true when close was clicked.
pub fn header(
    ui: &mut egui::Ui,
    title: &str,
    context: &str,
    closable: bool,
    actions: impl FnOnce(&mut egui::Ui),
) -> bool {
    let p = Palette::of(ui);
    let mut close = false;
    egui::Frame::new()
        .fill(p.panel_bg)
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 28.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if closable {
                        close = widgets::icon_button(ui, Icon::Close, "Close (Esc)").clicked();
                    }
                    actions(ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        widgets::elided_label(
                            ui,
                            &[
                                (title, semibold(TextSize::MD), p.text),
                                ("   ", egui::FontId::proportional(TextSize::SM), p.text_dim),
                                (context, egui::FontId::proportional(TextSize::SM), p.text_dim),
                            ],
                        )
                        .on_hover_text(format!("{title}\n{context}"));
                    });
                },
            );
        });
    separator(ui);
    close
}

/// Full width hairline without extra spacing.
pub fn separator(ui: &mut egui::Ui) {
    let p = Palette::of(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.border);
}

/// Colored information strip under the header.
pub fn banner(ui: &mut egui::Ui, color: Color32, content: impl FnOnce(&mut egui::Ui)) {
    let p = Palette::of(ui);
    egui::Frame::new()
        .fill(p.bg.lerp_to_gamma(color, 0.13))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(content);
        });
}

pub fn button(ui: &mut egui::Ui, enabled: bool, text: &str) -> egui::Response {
    ui.add_enabled(enabled, egui::Button::new(text))
}

fn filled(ui: &mut egui::Ui, enabled: bool, text: &str, fill: Color32) -> egui::Response {
    let p = Palette::of(ui);
    let button = egui::Button::new(RichText::new(text).color(p.accent_text).font(semibold(TextSize::MD)))
        .fill(fill)
        .stroke(Stroke::NONE)
        .min_size(vec2(96.0, 32.0));
    ui.add_enabled(enabled, button)
}

pub fn primary(ui: &mut egui::Ui, enabled: bool, text: &str) -> egui::Response {
    let fill = Palette::of(ui).accent_fill;
    filled(ui, enabled, text, fill)
}

pub fn danger(ui: &mut egui::Ui, enabled: bool, text: &str) -> egui::Response {
    let fill = Palette::of(ui).danger_fill;
    filled(ui, enabled, text, fill)
}

/// Segmented switch between two options.
pub fn segmented(ui: &mut egui::Ui, second: &mut bool, labels: [&str; 2]) -> bool {
    let before = *second;
    // In a right-to-left bar the second option has to be added first.
    let order = if ui.layout().prefer_right_to_left() { [true, false] } else { [false, true] };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for value in order {
            if ui.selectable_label(*second == value, labels[value as usize]).clicked() {
                *second = value;
            }
        }
    });
    before != *second
}

/// A pending question; `action` is returned when the user agrees.
pub struct Confirm<A> {
    pub title: String,
    pub body: String,
    pub button: String,
    pub destructive: bool,
    pub action: A,
}

/// Shows the dialog if one is pending and returns the confirmed action.
pub fn confirm<A>(ctx: &egui::Context, pending: &mut Option<Confirm<A>>) -> Option<A> {
    let question = pending.as_ref()?;
    let mut yes = false;
    let mut no = false;
    let modal = egui::Modal::new(egui::Id::unique("feature-confirm"))
        .frame(crate::theme::modal_frame(ctx))
        .show(ctx, |ui| {
        let p = Palette::of(ui);
        ui.set_width(420.0);
        ui.label(RichText::new(&question.title).font(semibold(TextSize::LG)));
        ui.add_space(Space::XS);
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(&question.body).color(p.text_dim)).wrap());
        });
        ui.add_space(Space::LG);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.spacing_mut().button_padding = vec2(14.0, 6.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                yes = if question.destructive {
                    danger(ui, true, &question.button).clicked()
                } else {
                    primary(ui, true, &question.button).clicked()
                };
                no = ui
                    .add(egui::Button::new("Cancel").min_size(vec2(84.0, 32.0)))
                    .clicked();
            });
        });
    });
    if yes {
        return pending.take().map(|c| c.action);
    }
    if no || modal.should_close() {
        *pending = None;
    }
    None
}

/// Spinner in the middle of the remaining space.
pub fn loading(ui: &mut egui::Ui) {
    ui.centered_and_justified(|ui| ui.spinner());
}
