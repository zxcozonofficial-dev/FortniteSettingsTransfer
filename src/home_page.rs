//! The My settings page: one signed-in account's own Fortnite settings, tab by tab, with an
//! automatic copy on this PC whenever they change, and a one-click way back to any copy.
//!
//! This is the app's home: everything here works with a single account. Copying to a second
//! account lives on the Transfer page.
//!
//! A child module of `ui`, so it works directly on `TransferApp`'s fields.

use eframe::egui::{
    self, Align, CornerRadius, Layout, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use fst::epic_api::CloudFile;
use fst::sav;
use fst::settings_view::{self, SettingsView, Tab};
use fst::storage::{Slot, sha256_hex};

use super::presets_page::{Fetch, Page, pill, short_date};
use super::{Action, TransferApp, fmt_size, short_id};
use crate::theme::{self, BG_OBSIDIAN};

/// The shown account's settings as last downloaded.
pub(super) struct Loaded {
    pub file: CloudFile,
    pub sha256: String,
    pub view: Result<SettingsView, String>,
    /// When the newest copy on this PC was taken, if it holds exactly these settings.
    pub saved_at: Option<String>,
}

pub(super) struct Current {
    pub account_id: String,
    pub result: Result<Loaded, String>,
}

/// Everything the My settings page keeps.
pub(super) struct HomeState {
    /// Account to show when two are signed in (falls back to whichever is signed in).
    pub account: Option<String>,
    pub tab: Tab,
    pub search: String,
    pub current: Option<Current>,
    /// Account whose settings are being downloaded.
    pub loading: Option<String>,
}

impl HomeState {
    pub fn new() -> Self {
        Self {
            account: None,
            tab: Tab::Overview,
            search: String::new(),
            current: None,
            loading: None,
        }
    }

    /// The loaded settings, if they belong to `account_id`.
    pub fn loaded_for(&self, account_id: &str) -> Option<&Loaded> {
        match &self.current {
            Some(Current {
                account_id: id,
                result: Ok(l),
            }) if id == account_id => Some(l),
            _ => None,
        }
    }
}

impl TransferApp {
    // ── State ───────────────────────────────────────────────────────

    /// The signed-in account My settings shows.
    pub(super) fn home_slot(&self) -> Option<Slot> {
        self.home
            .account
            .as_deref()
            .and_then(|id| self.slot_of(id))
            .or_else(|| {
                Slot::BOTH
                    .into_iter()
                    .find(|s| self.acc(*s).session.is_some())
            })
    }

    /// Starts downloading the shown account's settings when they aren't loaded yet. Runs every
    /// frame on every page, so a fresh sign-in is always backed up, wherever it happened.
    pub(super) fn ensure_home(&mut self, ctx: &egui::Context) {
        if self.preview_mode || self.job_running() {
            return;
        }
        let Some(slot) = self.home_slot() else {
            self.home.current = None;
            return;
        };
        let Some(sess) = self.acc(slot).session.clone() else {
            return;
        };
        let id = sess.account_id.clone();
        let have = self
            .home
            .current
            .as_ref()
            .is_some_and(|c| c.account_id == id);
        if have || self.home.loading.as_deref() == Some(&id) {
            return;
        }
        self.home.loading = Some(id);
        self.spawn_fetch(slot, sess, self.file_name.clone(), Fetch::Home, ctx);
    }

    /// Download the shown account's settings again (after a write, or on Refresh).
    pub(super) fn reload_home(&mut self) {
        self.home.current = None;
    }

    pub(super) fn on_home_fetched(
        &mut self,
        slot: Slot,
        result: Result<(CloudFile, Vec<u8>), String>,
    ) {
        let Some(sess) = self.acc(slot).session.clone() else {
            self.home.loading = None;
            return;
        };
        if self.home.loading.as_deref() == Some(&sess.account_id) {
            self.home.loading = None;
        }
        let result = result.map(|(file, bytes)| {
            let sha256 = sha256_hex(&bytes);
            let view = sav::parse(&bytes).map(|d| settings_view::build(&d));
            let saved_at = match self.storage.auto_backup(
                &sess.account_id,
                &sess.display_name,
                &file.filename,
                &file.unique_filename,
                &bytes,
            ) {
                Ok(Some(b)) => {
                    self.push_log(format!(
                        "[BACKUP] Saved a copy of {}'s {} on this PC ({}): it changed since the last copy.",
                        sess.display_name,
                        file.filename,
                        fmt_size(b.meta.size)
                    ));
                    Some(b.meta.created_at)
                }
                Ok(None) => self
                    .storage
                    .newest_backup(&sess.account_id, &file.filename)
                    .map(|b| b.meta.created_at),
                Err(e) => {
                    self.push_log(format!(
                        "[WARN] Could not save a copy of {}'s settings: {e}",
                        sess.display_name
                    ));
                    None
                }
            };
            Loaded {
                file,
                sha256,
                view,
                saved_at,
            }
        });
        if let Err(e) = &result {
            self.push_log(format!(
                "[CLOUD] Could not download {}'s settings: {e}",
                sess.display_name
            ));
        }
        self.home.current = Some(Current {
            account_id: sess.account_id,
            result,
        });
    }

    pub(super) fn home_status(&self) -> String {
        let Some(slot) = self.home_slot() else {
            return if self.accounts.iter().any(|a| a.signing_in) {
                "Signing in…".into()
            } else {
                "Sign in to see your Fortnite settings.".into()
            };
        };
        let a = self.acc(slot);
        let name = a.name();
        let id = a.session.as_ref().map(|s| s.account_id.as_str());
        match &self.home.current {
            Some(c) if Some(c.account_id.as_str()) == id => match &c.result {
                Ok(l) => match &l.saved_at {
                    Some(at) => format!(
                        "{name}'s settings are saved on this PC ({}). Restore a copy any time.",
                        short_date(at)
                    ),
                    None => format!("{name}'s settings are loaded."),
                },
                Err(e) => e.clone(),
            },
            _ => format!("Downloading {name}'s settings…"),
        }
    }

    // ── Rendering ───────────────────────────────────────────────────

    pub(super) fn render_home_page(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(slot) = self.home_slot() else {
            self.render_home_welcome(ui, actions);
            return;
        };
        let area = ui.available_rect_before_wrap();
        let gap = 14.0;
        let side_w = 290.0_f32.min(area.width() * 0.34);
        let left = Rect::from_min_size(area.min, Vec2::new(side_w, area.height()));
        let right = Rect::from_min_max(Pos2::new(area.left() + side_w + gap, area.top()), area.max);
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(left).id_salt("home_side"),
            |ui| self.render_home_side(ui, slot, actions),
        );
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(right).id_salt("home_view"),
            |ui| self.render_home_view(ui, slot, actions),
        );
    }

    /// Nobody signed in: what the app does, and the one button that starts it.
    fn render_home_welcome(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let slot = Slot::Source;
        let a = self.acc(slot);
        Self::card(ui, |ui| {
            if let Some(p) = &a.prompt {
                let max = ui.max_rect();
                let w = 400.0_f32.min(max.width());
                let col = Rect::from_min_size(
                    Pos2::new(max.center().x - w / 2.0, max.top()),
                    Vec2::new(w, max.height()),
                );
                ui.allocate_new_ui(
                    egui::UiBuilder::new().max_rect(col).id_salt("home_code"),
                    |ui| {
                        ui.add_space(ui.available_height() * 0.12);
                        self.render_code_card(ui, slot, a, p, actions);
                    },
                );
                return;
            }
            if a.signing_in {
                ui.add_space(ui.available_height() * 0.36);
                ui.vertical_centered(|ui| {
                    theme::paint_spinner(ui, 26.0);
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(&a.login_status)
                            .color(theme::TEXT_SECONDARY)
                            .size(12.5),
                    );
                    ui.add_space(10.0);
                    if a.login_cancel.is_some() && theme::ghost_button(ui, "Cancel").clicked() {
                        actions.push(Action::CancelLogin(slot));
                    }
                });
                return;
            }

            ui.add_space((ui.available_height() * 0.13).max(8.0));
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                theme::paint_app_mark_at(ui.painter(), r, true);
                ui.add_space(14.0);
                ui.label(theme::sb("Your Fortnite settings, kept safe", 21.0).color(theme::TEXT_WHITE));
                ui.add_space(6.0);
                ui.add_sized(
                    Vec2::new(ui.available_width().min(520.0), 38.0),
                    egui::Label::new(
                        RichText::new(
                            "Sign in to see your keybinds, sensitivity and HUD tab by tab. A copy stays on this PC, \
                             so a reset to default or a bad change is one click to undo.",
                        )
                        .color(theme::TEXT_SECONDARY)
                        .size(12.5),
                    )
                    .wrap(),
                );
                ui.add_space(16.0);
                if theme::inverted_button(ui, "Sign in with Epic", !self.job_running()).clicked() {
                    actions.push(Action::Login(slot));
                }
                if let Some(err) = &a.error {
                    ui.add_space(10.0);
                    ui.add_sized(
                        Vec2::new(ui.available_width().min(420.0), 30.0),
                        egui::Label::new(
                            RichText::new(err).color(theme::TEXT_SECONDARY).size(11.5),
                        )
                        .wrap(),
                    );
                }
            });

            // Three things it does, along the bottom.
            let tiles = [
                (
                    "Every setting, by tab",
                    "Keybinds, sensitivity, build & edit, HUD and audio, in plain words.",
                ),
                (
                    "Copies on this PC",
                    "Saved whenever your settings change. Restore any of them later.",
                ),
                (
                    "Presets & other accounts",
                    "Name a setup to switch to, or copy yours to another account.",
                ),
            ];
            // Painted on the card's bottom edge, outside the layout flow, so they never push the
            // card past its frame.
            let h = 86.0;
            let max = ui.max_rect();
            let gap = 10.0;
            let w = (max.width() - gap * 2.0) / 3.0;
            let p = ui.painter();
            for (i, (title, body)) in tiles.iter().enumerate() {
                let r = Rect::from_min_size(
                    Pos2::new(max.left() + i as f32 * (w + gap), max.bottom() - h),
                    Vec2::new(w, h),
                );
                p.rect(
                    r,
                    CornerRadius::same(10),
                    BG_OBSIDIAN,
                    Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                    StrokeKind::Inside,
                );
                let inner = r.shrink2(Vec2::new(14.0, 12.0));
                let t = p.layout(
                    title.to_string(),
                    egui::FontId::new(13.0, egui::FontFamily::Name("semibold".into())),
                    theme::TEXT_PRIMARY,
                    inner.width(),
                );
                let th = t.size().y;
                p.galley(inner.min, t, theme::TEXT_PRIMARY);
                let b = p.layout(
                    body.to_string(),
                    egui::FontId::proportional(11.5),
                    theme::TEXT_MUTED,
                    inner.width(),
                );
                p.galley(inner.min + Vec2::new(0.0, th + 5.0), b, theme::TEXT_MUTED);
            }
        });
    }

    /// Left column: whose settings these are, the copy on this PC, and the way to another account.
    fn render_home_side(&self, ui: &mut egui::Ui, slot: Slot, actions: &mut Vec<Action>) {
        let a = self.acc(slot);
        let Some(sess) = a.session.as_ref() else {
            return;
        };
        let others: Vec<(Slot, &str)> = Slot::BOTH
            .into_iter()
            .filter_map(|s| a_name(self, s).map(|n| (s, n)))
            .collect();
        let loaded = self.home.loaded_for(&sess.account_id);
        let failed = self
            .home
            .current
            .as_ref()
            .is_some_and(|c| c.account_id == sess.account_id && c.result.is_err());
        let busy = self.job_running() || a.busy();
        Self::card(ui, |ui| {
            ui.label(theme::sb("ACCOUNT", 11.0).color(theme::TEXT_MUTED));
            ui.add_space(8.0);
            if others.len() > 1 {
                // Two accounts signed in (one for Transfer): pick whose settings to show.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for (s, name) in &others {
                        if pill(ui, name, *s == slot, None).clicked()
                            && *s != slot
                            && let Some(x) = &self.acc(*s).session
                        {
                            actions.push(Action::HomeAccount(x.account_id.clone()));
                        }
                    }
                });
                ui.add_space(10.0);
            }
            ui.add(
                egui::Label::new(theme::sb(&sess.display_name, 20.0).color(theme::TEXT_WHITE))
                    .truncate(),
            );
            ui.label(
                RichText::new(format!("ID {}", short_id(&sess.account_id)))
                    .monospace()
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::ghost_button(ui, "Refresh")
                    .on_hover_text("Download the settings again")
                    .clicked()
                    && !busy
                {
                    actions.push(Action::HomeRefresh);
                }
                if theme::ghost_button(ui, "Sign out").clicked() && !busy {
                    actions.push(Action::SignOut(slot));
                }
            });

            ui.add_space(12.0);
            divider(ui);
            ui.add_space(12.0);

            ui.label(theme::sb("COPY ON THIS PC", 11.0).color(theme::TEXT_MUTED));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                let p = ui.painter();
                match loaded.map(|l| l.saved_at.is_some()) {
                    _ if failed => {
                        p.circle_stroke(
                            r.center(),
                            9.5,
                            Stroke::new(1.2_f32, theme::BORDER_STRONG),
                        );
                    }
                    Some(true) => {
                        p.circle_filled(r.center(), 10.0, theme::INVERTED_BG);
                        super::paint_check(p, r.center(), 9.0, theme::INVERTED_FG);
                    }
                    Some(false) => {
                        p.circle_stroke(
                            r.center(),
                            9.5,
                            Stroke::new(1.2_f32, theme::BORDER_STRONG),
                        );
                    }
                    None => theme::paint_spinner(ui, 18.0),
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let (title, sub) = match loaded {
                        _ if failed => ("Nothing to copy".to_string(), String::new()),
                        Some(Loaded {
                            saved_at: Some(at), ..
                        }) => ("Saved".to_string(), short_date(at)),
                        Some(_) => ("Not saved".to_string(), "see the log".to_string()),
                        None => ("Checking…".to_string(), String::new()),
                    };
                    ui.label(theme::sb(title, 13.5).color(theme::TEXT_WHITE));
                    if !sub.is_empty() {
                        ui.label(RichText::new(sub).color(theme::TEXT_MUTED).size(11.5));
                    }
                });
            });
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "A new copy is kept each time your settings change, so you can undo a reset or a bad change.",
                    )
                    .color(theme::TEXT_MUTED)
                    .size(11.5),
                )
                .wrap(),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if theme::ghost_button(ui, "Open folder")
                    .on_hover_text("Open the folder the copies are kept in")
                    .clicked()
                {
                    actions.push(Action::OpenBackups);
                }
            });

            // "Another account" pinned to the bottom.
            let foot_h = 104.0;
            ui.add_space((ui.available_height() - foot_h).max(10.0));
            divider(ui);
            ui.add_space(12.0);
            ui.label(theme::sb("ANOTHER ACCOUNT", 11.0).color(theme::TEXT_MUTED));
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new("Copy these settings to your other Epic account.")
                        .color(theme::TEXT_MUTED)
                        .size(11.5),
                )
                .wrap(),
            );
            ui.horizontal(|ui| {
                if theme::ghost_button(ui, "Transfer  →").clicked() {
                    actions.push(Action::SetPage(Page::Transfer));
                }
            });
        });
    }

    /// Right column: the settings themselves.
    fn render_home_view(&self, ui: &mut egui::Ui, slot: Slot, actions: &mut Vec<Action>) {
        let Some(sess) = self.acc(slot).session.as_ref() else {
            return;
        };
        let current = self
            .home
            .current
            .as_ref()
            .filter(|c| c.account_id == sess.account_id);
        Self::card(ui, |ui| {
            let loaded = match current.map(|c| &c.result) {
                None => {
                    ui.add_space(ui.available_height() * 0.38);
                    ui.vertical_centered(|ui| {
                        theme::paint_spinner(ui, 24.0);
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(format!("Downloading {}'s settings…", sess.display_name))
                                .color(theme::TEXT_SECONDARY)
                                .size(12.5),
                        );
                    });
                    return;
                }
                Some(Err(e)) => {
                    let none_yet = e.contains("no ") && e.contains("in the cloud yet");
                    ui.add_space(ui.available_height() * 0.3);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            theme::sb(
                                if none_yet {
                                    "No PC settings on this account yet"
                                } else {
                                    "Couldn't download the settings"
                                },
                                16.0,
                            )
                            .color(theme::TEXT_WHITE),
                        );
                        ui.add_space(4.0);
                        ui.add_sized(
                            Vec2::new(ui.available_width().min(440.0), 34.0),
                            egui::Label::new(
                                RichText::new(if none_yet {
                                    format!(
                                        "Fortnite saves {} after you play on PC and change a setting. {e}",
                                        self.file_name
                                    )
                                } else {
                                    e.clone()
                                })
                                .color(theme::TEXT_SECONDARY)
                                .size(12.0),
                            )
                            .wrap(),
                        );
                        ui.add_space(10.0);
                        if theme::outline_button(ui, "Try again", !self.job_running()).clicked() {
                            actions.push(Action::HomeRefresh);
                        }
                    });
                    return;
                }
                Some(Ok(l)) => l,
            };

            // Header.
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let two = Slot::BOTH.iter().all(|s| self.acc(*s).session.is_some());
                let title = if two {
                    format!("{}'s settings", sess.display_name)
                } else {
                    "Your settings".to_string()
                };
                ui.add(
                    egui::Label::new(theme::sb(title, 20.0).color(theme::TEXT_WHITE)).truncate(),
                );
                let version = match &loaded.view {
                    Ok(v) => format!(" · {}", v.version),
                    Err(_) => String::new(),
                };
                let changed = chrono::DateTime::parse_from_rfc3339(&loaded.file.uploaded)
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%-d %b %Y, %H:%M")
                            .to_string()
                    })
                    .unwrap_or_else(|_| loaded.file.uploaded.clone());
                ui.label(
                    RichText::new(format!(
                        "{} · {}{version} · last changed {changed}",
                        loaded.file.filename,
                        fmt_size(loaded.file.length),
                    ))
                    .color(theme::TEXT_MUTED)
                    .size(11.5),
                );
            });
            ui.add_space(12.0);

            let view = match &loaded.view {
                Ok(v) => v,
                Err(e) => {
                    ui.add_space(20.0);
                    ui.label(theme::sb("Can't show these settings", 14.0).color(theme::TEXT_WHITE));
                    ui.label(
                        RichText::new(format!(
                            "{e}\nThe file was still downloaded and a copy is kept on this PC."
                        ))
                        .color(theme::TEXT_SECONDARY)
                        .size(12.5),
                    );
                    return;
                }
            };

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for tab in Tab::ALL {
                    if pill(ui, tab.title(), self.home.tab == tab, None).clicked() {
                        actions.push(Action::HomeTab(tab));
                    }
                }
            });
            ui.add_space(8.0);
            if self.home.tab == Tab::All {
                let mut q = self.home.search.clone();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut q)
                        .hint_text("Search settings…")
                        .desired_width(260.0),
                );
                if resp.changed() {
                    actions.push(Action::HomeSearch(q));
                }
                ui.add_space(6.0);
            }
            egui::ScrollArea::vertical()
                .id_salt(("home_rows", self.home.tab.title()))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Self::render_groups(ui, view, None, self.home.tab, &self.home.search, false);
                });
        });
    }

    /// Right side of the bottom dock on My settings.
    pub(super) fn home_dock_row(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let slot = self.home_slot();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let can = slot.is_some() && !self.job_running();
            if theme::inverted_button(ui, "Restore a copy…", can)
                .on_hover_text("Put an earlier copy of your settings back on your account")
                .clicked()
            {
                actions.push(Action::HomeRestore);
            }
            let has_file = slot
                .and_then(|s| self.acc(s).session.as_ref())
                .is_some_and(|x| self.home.loaded_for(&x.account_id).is_some());
            let can_save = can && has_file && self.presets.busy.is_none();
            if theme::outline_button(ui, "Save as preset…", can_save)
                .on_hover_text("Keep your current settings under a name")
                .clicked()
                && let Some(s) = slot
            {
                actions.push(Action::AskSavePreset(s));
            }
        });
    }
}

fn a_name(app: &TransferApp, slot: Slot) -> Option<&str> {
    app.acc(slot)
        .session
        .as_ref()
        .map(|s| s.display_name.as_str())
}

fn divider(ui: &mut egui::Ui) {
    let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(line, CornerRadius::ZERO, theme::BORDER_SUBTLE);
}
