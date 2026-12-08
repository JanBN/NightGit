//! Transient notifications in the bottom right corner.
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use egui::{Align2, CornerRadius, Frame, Margin, Order, RichText, Sense, Stroke, vec2};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum ToastKind {
    Success,
    Error,
    Info,
}

struct Toast {
    kind: ToastKind,
    title: String,
    body: String,
    expires: Instant,
}

#[derive(Default)]
pub struct Toasts(Vec<Toast>);

impl Toasts {
    pub fn push(&mut self, kind: ToastKind, title: impl Into<String>, body: impl Into<String>) {
        let secs = if kind == ToastKind::Error { 10 } else { 4 };
        let title = title.into();
        let body: String = body.into().trim().chars().take(600).collect();
        // Do not stack identical messages.
        self.0.retain(|t| t.title != title || t.body != body);
        self.0.push(Toast { kind, title, body, expires: Instant::now() + Duration::from_secs(secs) });
        if self.0.len() > 4 {
            self.0.remove(0);
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.0.retain(|t| t.expires > now);
        let Some(next) = self.0.iter().map(|t| t.expires).min() else { return };
        ctx.request_repaint_after(next - now);

        let mut dismissed = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .order(Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -16.0))
            .show(ctx, |ui| {
                let p = Palette::of(ui);
                for (i, toast) in self.0.iter().enumerate() {
                    let color = match toast.kind {
                        ToastKind::Success => p.added,
                        ToastKind::Error => p.deleted,
                        ToastKind::Info => p.accent,
                    };
                    let response = Frame::new()
                        .fill(p.bg)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(8))
                        .shadow(ui.visuals().popup_shadow)
                        .inner_margin(Margin { left: 16, right: 14, top: 10, bottom: 10 })
                        .show(ui, |ui| {
                            ui.set_width(320.0);
                            ui.label(RichText::new(&toast.title).font(semibold(13.5)).color(color));
                            if !toast.body.is_empty() {
                                ui.add(
                                    egui::Label::new(RichText::new(&toast.body).color(p.text_dim))
                                        .wrap(),
                                );
                            }
                        })
                        .response;
                    let bar = egui::Rect::from_min_size(
                        response.rect.min + vec2(5.0, 10.0),
                        vec2(3.0, response.rect.height() - 20.0),
                    );
                    ui.painter().rect_filled(bar, 2.0, color);
                    if response.interact(Sense::click()).on_hover_text("Click to dismiss").clicked() {
                        dismissed = Some(i);
                    }
                    ui.add_space(4.0);
                }
            });
        if let Some(i) = dismissed {
            self.0.remove(i);
        }
    }
}
