//! The "How to use" guide: step-by-step instructions for every way the app is used, shown as a
//! dialog. Opens by itself on the first start and from the title bar's "How to use" button.
//!
//! A child module of `ui`, so it works directly on `TransferApp`'s fields.

use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Sense, Stroke, Vec2};

use super::TransferApp;
use crate::anim;
use crate::theme::{self, BG_OBSIDIAN};

pub(super) struct HelpDialog {
    pub topic: usize,
    pub closing: bool,
}

/// One block of a topic: a plain paragraph, a small heading, a numbered step, or a tip.
enum Part {
    Text(&'static str),
    Heading(&'static str),
    Step(&'static str, &'static str),
    Tip(&'static str),
}
use Part::{Heading, Step, Text, Tip};

struct Topic {
    nav: &'static str,
    title: &'static str,
    parts: &'static [Part],
}

const TOPICS: &[Topic] = &[
    Topic {
        nav: "Start here",
        title: "How it works",
        parts: &[
            Text(
                "Fortnite keeps your settings (sensitivity, keybinds, HUD, audio, building and \
                 editing, controller) in Epic's cloud, on your Epic account. When the game starts \
                 it downloads them from there. This app signs in to the same account to read \
                 those settings and to put other settings there.",
            ),
            Step(
                "Close Fortnite",
                "The game only loads settings when it starts. Change them here while it is \
                 closed. If it is still running, the app closes it for you before writing.",
            ),
            Step(
                "Press Sign in with Epic",
                "It's on the My settings page. Epic's page opens in your browser: sign in there \
                 with the account you play on and confirm the code the app shows.",
            ),
            Step(
                "Done: you see your settings",
                "My settings shows them tab by tab, and keeps a copy of them on this PC.",
            ),
            Tip(
                "The account in the Epic Games Launcher doesn't matter. The app has its own \
                 sign-in, so you can switch accounts here without touching the launcher.",
            ),
            Tip(
                "The app remembers the sign-in. If you don't open it for about a day, Epic ends \
                 it and you just sign in again.",
            ),
        ],
    },
    Topic {
        nav: "Swap between people",
        title: "Two people, one PC",
        parts: &[
            Text(
                "Each person keeps their settings as a preset on this PC. Before playing, put \
                 your preset on the account. It works the same whether you share one Epic \
                 account or each have your own.",
            ),
            Heading("ONCE, FOR EACH PERSON"),
            Step(
                "Sign in with the account their settings are on",
                "My settings → Sign in with Epic.",
            ),
            Step(
                "Press Save as preset…",
                "At the bottom of My settings. Name it after the person, for example \"Alex\".",
            ),
            Step(
                "Press Sign out",
                "On the left, under the account. Then do the same for the next person.",
            ),
            Heading("EVERY TIME YOU SWAP"),
            Step(
                "Sign in with the account that is going to play",
                "Its settings are the ones that get replaced. Skip this if it's already signed in.",
            ),
            Step(
                "Open Presets and click your preset",
                "The page switch is at the top. You can look through the preset tab by tab first.",
            ),
            Step(
                "Press Apply to …",
                "At the bottom. The name on the button is the account whose settings get \
                 replaced. Check it, then confirm.",
            ),
            Step("Start Fortnite", "Your settings are there."),
            Tip(
                "Changed something in the game and want to keep it? Save a new preset with the \
                 same name, or rename the old one first.",
            ),
        ],
    },
    Topic {
        nav: "Copy to another account",
        title: "Copy your settings to another account",
        parts: &[
            Heading("ONE ACCOUNT AT A TIME (EASIEST)"),
            Step(
                "Sign in with the account to copy from",
                "My settings → Sign in with Epic.",
            ),
            Step("Press Save as preset…", "Any name will do."),
            Step(
                "Sign out, then sign in with the account to copy to",
                "Sign out is on the left, under the account.",
            ),
            Step(
                "Presets → click the preset → Apply to …",
                "Check that the name on the button is the account you copy to.",
            ),
            Heading("BOTH ACCOUNTS AT ONCE"),
            Step(
                "Open Transfer",
                "Sign in on the left with the account to copy from, and on the right with the \
                 account to copy to.",
            ),
            Step("Press Copy settings →", "Read the check and confirm."),
            Tip(
                "The whole settings file is copied, not single settings. If the other account \
                 had keys changed that you never changed, they go back to default, so it ends up \
                 exactly like yours.",
            ),
        ],
    },
    Topic {
        nav: "Undo a reset",
        title: "Pressed Reset to default by mistake?",
        parts: &[
            Text(
                "The app keeps copies of your settings on this PC. Put one from before the reset \
                 back.",
            ),
            Step("Close Fortnite", "If it's open."),
            Step(
                "Sign in with that account",
                "My settings → Sign in with Epic. Skip this if it's already signed in.",
            ),
            Step(
                "Press Restore a copy…",
                "At the bottom of My settings. Copies are listed newest first, with the date.",
            ),
            Step(
                "Pick a copy from before the reset and confirm",
                "Not sure which one? Pick the newest one from before you pressed reset. Your \
                 current settings are kept as a copy too, so you can always go back.",
            ),
            Step("Start Fortnite", "Your old settings are back."),
            Tip(
                "A copy is kept when you open the app and your settings have changed, and \
                 before every overwrite. A reset made before you ever opened the app can't be \
                 undone.",
            ),
        ],
    },
    Topic {
        nav: "Good to know",
        title: "Good to know",
        parts: &[
            Tip(
                "Changed something in Fortnite? Press Apply in its settings and close the game, \
                 then press Refresh here to see it.",
            ),
            Tip(
                "Before the app writes anything, it keeps a copy of what was there, then checks \
                 the new file after writing. Every change can be undone with Restore a copy….",
            ),
            Tip(
                "Presets and copies stay on this PC. Open them with the Folder and Backups \
                 buttons.",
            ),
            Tip("Your password never goes through the app: you sign in on Epic's own page."),
            Tip(
                "Copying files inside the Fortnite folder doesn't work: the game replaces them \
                 with the cloud copy when it starts. That's why the app signs in.",
            ),
        ],
    },
];

impl TransferApp {
    pub(super) fn open_help(&mut self) {
        if self.help.is_none() {
            self.help = Some(HelpDialog {
                topic: 0,
                closing: false,
            });
        }
        if !self.settings.seen_help && !self.preview_mode {
            self.settings.seen_help = true;
            self.settings_dirty_at = Some(std::time::Instant::now());
        }
    }

    pub(super) fn render_help(&mut self, ctx: &egui::Context) {
        let Some(mut dlg) = self.help.take() else {
            return;
        };
        let t = anim::tween_from(
            ctx,
            egui::Id::new("help_t"),
            0.0,
            if dlg.closing { 0.0 } else { 1.0 },
            if dlg.closing { 0.14 } else { 0.28 },
            anim::ease_out_cubic,
        );
        if dlg.closing && t <= 0.01 {
            return;
        }
        // A minimized (or not yet sized) window has no room to lay the guide out in.
        let screen = ctx.screen_rect();
        if screen.width() < 400.0 || screen.height() < 300.0 {
            self.help = Some(dlg);
            return;
        }
        let mut close = false;
        let height = (screen.height() - 120.0).clamp(300.0, 470.0);
        let backdrop = Self::modal(ctx, "help", t, dlg.closing, 720.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::sb("How to use", 17.0).color(theme::TEXT_WHITE));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::inverted_button(ui, "Got it", true).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(12.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(176.0, height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (i, topic) in TOPICS.iter().enumerate() {
                            if nav_item(ui, topic.nav, i == dlg.topic) {
                                dlg.topic = i;
                            }
                        }
                    },
                );
                egui::Frame::new()
                    .fill(BG_OBSIDIAN)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(18))
                    .show(ui, |ui| {
                        // 720 wide minus the nav column, the gap and this frame's margins.
                        let w = 720.0 - 176.0 - 16.0 - 36.0 - 2.0;
                        ui.set_width(w);
                        egui::ScrollArea::vertical()
                            .id_salt(("help_body", dlg.topic))
                            .max_height(height - 36.0)
                            .min_scrolled_height(height - 36.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(w - 10.0);
                                    render_topic(ui, &TOPICS[dlg.topic]);
                                });
                            });
                    });
            });
        });
        if !dlg.closing {
            let keys = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Escape),
                    i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::ArrowUp),
                )
            });
            if keys.1 {
                dlg.topic = (dlg.topic + 1).min(TOPICS.len() - 1);
            }
            if keys.2 {
                dlg.topic = dlg.topic.saturating_sub(1);
            }
            if backdrop || close || keys.0 {
                dlg.closing = true;
            }
        }
        ctx.request_repaint();
        self.help = Some(dlg);
    }
}

fn nav_item(ui: &mut egui::Ui, text: &str, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(176.0, 32.0), Sense::click());
    let p = ui.painter();
    if selected || resp.hovered() {
        p.rect_filled(
            rect,
            CornerRadius::same(8),
            if selected {
                theme::BG_ELEVATED
            } else {
                theme::BG_HOVER
            },
        );
    }
    if selected {
        p.rect_filled(
            egui::Rect::from_min_size(rect.min + Vec2::new(0.0, 8.0), Vec2::new(2.0, 16.0)),
            CornerRadius::same(1),
            theme::TEXT_WHITE,
        );
    }
    let color = if selected {
        theme::TEXT_WHITE
    } else if resp.hovered() {
        theme::TEXT_PRIMARY
    } else {
        theme::TEXT_SECONDARY
    };
    let font = if selected {
        theme::sb(text, 13.0)
    } else {
        RichText::new(text).size(13.0)
    };
    let galley = egui::WidgetText::from(font.color(color)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let pos = egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, color);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn render_topic(ui: &mut egui::Ui, topic: &Topic) {
    ui.spacing_mut().item_spacing.y = 4.0;
    ui.label(theme::sb(topic.title, 16.0).color(theme::TEXT_WHITE));
    ui.add_space(6.0);
    let mut n = 0;
    for part in topic.parts {
        match part {
            Text(s) => {
                ui.label(RichText::new(*s).color(theme::TEXT_SECONDARY).size(13.0));
                ui.add_space(8.0);
            }
            Heading(s) => {
                n = 0;
                ui.add_space(6.0);
                ui.label(theme::sb(*s, 10.5).color(theme::TEXT_MUTED));
                ui.add_space(2.0);
            }
            Step(head, body) => {
                n += 1;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                    let p = ui.painter();
                    p.circle(
                        rect.center(),
                        11.5,
                        theme::BG_ELEVATED,
                        Stroke::new(1.0_f32, theme::BORDER_STRONG),
                    );
                    p.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        n.to_string(),
                        egui::FontId::new(12.0, theme::semibold_family()),
                        theme::TEXT_WHITE,
                    );
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add_space(3.0);
                        ui.label(theme::sb(*head, 13.5).color(theme::TEXT_PRIMARY));
                        ui.label(RichText::new(*body).color(theme::TEXT_SECONDARY).size(12.5));
                    });
                });
                ui.add_space(8.0);
            }
            Tip(s) => {
                ui.add_space(2.0);
                egui::Frame::new()
                    .fill(theme::BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(*s).color(theme::TEXT_PRIMARY).size(12.5));
                    });
                ui.add_space(6.0);
            }
        }
    }
}
