//! The Presets page: named settings kept on this PC, shown tab by tab, compared with an
//! account's current settings, and applied to any signed-in account.
//!
//! A child module of `ui`, so it works directly on `TransferApp`'s fields.

use std::collections::HashMap;
use std::thread;

use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Pos2, Rect, RichText, Sense, Stroke, StrokeKind,
    Vec2,
};
use fst::presets::{self, Preset, PresetStore};
use fst::sav;
use fst::settings_view::{self, SettingsView, Tab};
use fst::storage::Slot;
use fst::transfer::{self, EpicCloud};

use super::{Action, ConfirmKind, Ev, TransferApp, fmt_size};
use crate::anim;
use crate::theme::{self, BG_ELEVATED, BG_OBSIDIAN, BG_SURFACE};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Page {
    /// The signed-in account's own settings: view, automatic copies, restore.
    Home,
    Presets,
    Transfer,
}

/// Why an account's settings file is being downloaded.
#[derive(Clone, Debug)]
pub(super) enum Fetch {
    Create(String),
    Update(String),
    Compare,
    /// The My settings page's view of the account (also taken as an automatic copy).
    Home,
}

pub(super) struct Compare {
    pub slot: Slot,
    pub account_id: String,
    pub name: String,
    pub result: Option<Result<SettingsView, String>>,
}

pub(super) enum NamePurpose {
    Create(Slot),
    Rename(String),
}

pub(super) struct NameDialog {
    pub purpose: NamePurpose,
    pub text: String,
    pub error: Option<String>,
    pub closing: Option<bool>,
    pub focus: bool,
}

pub(super) struct DeleteDialog {
    pub preset: Preset,
    pub closing: Option<bool>,
}

/// Everything the Presets page keeps.
pub(super) struct PresetState {
    pub store: PresetStore,
    pub list: Vec<Preset>,
    pub selected: Option<String>,
    pub tab: Tab,
    pub search: String,
    pub only_diffs: bool,
    /// Parsed view of the selected preset, keyed by its SHA-256.
    pub view: Option<(String, Result<SettingsView, String>)>,
    pub compare: Option<Compare>,
    pub name_dialog: Option<NameDialog>,
    pub delete_dialog: Option<DeleteDialog>,
    /// "Downloading X's settings…" while a save/update/compare download runs.
    pub busy: Option<String>,
}

impl PresetState {
    pub fn new(store: PresetStore) -> Self {
        let list = store.list();
        Self {
            store,
            selected: list.first().map(|p| p.meta.id.clone()),
            list,
            tab: Tab::Overview,
            search: String::new(),
            only_diffs: false,
            view: None,
            compare: None,
            name_dialog: None,
            delete_dialog: None,
            busy: None,
        }
    }

    pub fn selected(&self) -> Option<&Preset> {
        let id = self.selected.as_deref()?;
        self.list.iter().find(|p| p.meta.id == id)
    }

    pub fn reload(&mut self) {
        self.list = self.store.list();
        if self.selected().is_none() {
            self.selected = self.list.first().map(|p| p.meta.id.clone());
        }
    }
}

pub(super) fn short_date(iso: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(iso, "%Y-%m-%dT%H:%M:%S")
        .map(|d| d.format("%-d %b %Y, %H:%M").to_string())
        .unwrap_or_else(|_| iso.replace('T', " "))
}

/// Pill-shaped option. Returns the click response.
pub(super) fn pill(
    ui: &mut egui::Ui,
    text: &str,
    selected: bool,
    badge: Option<usize>,
) -> egui::Response {
    let font = egui::FontId::proportional(12.5);
    let label = match badge {
        Some(n) if n > 0 => format!("{text}  {n}"),
        _ => text.to_string(),
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label, font, theme::TEXT_PRIMARY);
    let size = Vec2::new(galley.size().x + 22.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hover = anim::tween(
        ui.ctx(),
        resp.id.with("h"),
        if resp.hovered() { 1.0 } else { 0.0 },
        0.12,
        anim::ease_out_cubic,
    );
    let (fill, fg, stroke) = if selected {
        (theme::INVERTED_BG, theme::INVERTED_FG, theme::INVERTED_BG)
    } else {
        (
            anim::lerp_color(Color32::TRANSPARENT, theme::BG_HOVER, hover),
            anim::lerp_color(theme::TEXT_SECONDARY, theme::TEXT_WHITE, hover),
            theme::BORDER_SUBTLE,
        )
    };
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(14),
        fill,
        Stroke::new(1.0_f32, stroke),
        StrokeKind::Inside,
    );
    p.galley_with_override_text_color(
        Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        fg,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

impl TransferApp {
    // ── State changes ───────────────────────────────────────────────

    /// The selected preset parsed for display (cached by checksum).
    pub(super) fn ensure_preset_view(&mut self) {
        let Some(p) = self.presets.selected().cloned() else {
            self.presets.view = None;
            return;
        };
        if self
            .presets
            .view
            .as_ref()
            .is_some_and(|(k, _)| *k == p.meta.sha256)
        {
            return;
        }
        let view = self
            .presets
            .store
            .read(&p)
            .and_then(|b| sav::parse(&b))
            .map(|d| settings_view::build(&d));
        self.presets.view = Some((p.meta.sha256.clone(), view));
    }

    pub(super) fn select_preset(&mut self, id: String) {
        if self.presets.selected.as_deref() != Some(&id) {
            self.presets.selected = Some(id);
            self.presets.search.clear();
            self.ensure_preset_view();
        }
    }

    /// Downloads an account's current settings file in the background.
    pub(super) fn fetch_settings(&mut self, slot: Slot, purpose: Fetch, ctx: &egui::Context) {
        if self.presets.busy.is_some() || self.job_running() {
            return;
        }
        let Some(sess) = self.acc(slot).session.clone() else {
            return;
        };
        let filename = match (&purpose, self.presets.selected()) {
            (Fetch::Compare | Fetch::Update(_), Some(p)) => p.meta.filename.clone(),
            _ => self.file_name.clone(),
        };
        self.presets.busy = Some(match purpose {
            Fetch::Compare => format!(
                "Downloading {}'s current settings to compare…",
                sess.display_name
            ),
            _ => format!("Downloading {}'s {filename}…", sess.display_name),
        });
        if self.preview_mode {
            return;
        }
        self.spawn_fetch(slot, sess, filename, purpose, ctx);
    }

    /// Downloads `filename` for `sess` on a worker thread; the result comes back as
    /// `Ev::PresetFetched` with the (possibly refreshed) session.
    pub(super) fn spawn_fetch(
        &self,
        slot: Slot,
        mut sess: fst::epic_api::AuthSession,
        filename: String,
        purpose: Fetch,
        ctx: &egui::Context,
    ) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = {
                let mut c = EpicCloud {
                    client: &client,
                    session: &mut sess,
                };
                transfer::fetch_file(&mut c, &filename)
            };
            let _ = tx.send(Ev::PresetFetched {
                slot,
                purpose,
                result,
                session: sess,
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn on_preset_fetched(
        &mut self,
        slot: Slot,
        purpose: Fetch,
        result: Result<(fst::epic_api::CloudFile, Vec<u8>), String>,
    ) {
        self.presets.busy = None;
        let Some(sess) = self.acc(slot).session.clone() else {
            return;
        };
        let (file, bytes) = match result {
            Ok(x) => x,
            Err(e) => {
                self.push_log(format!(
                    "[PRESET] Could not download {}'s settings: {e}",
                    sess.display_name
                ));
                if matches!(purpose, Fetch::Compare)
                    && let Some(c) = &mut self.presets.compare
                {
                    c.result = Some(Err(e));
                } else {
                    self.set_toast("Download failed (see log)");
                    self.show_log = true;
                }
                return;
            }
        };
        let source = presets::Source {
            account_id: &sess.account_id,
            display_name: &sess.display_name,
            filename: &file.filename,
            unique_filename: &file.unique_filename,
            bytes: &bytes,
        };
        match purpose {
            Fetch::Create(name) => match self.presets.store.create(&name, &source) {
                Ok(p) => {
                    self.push_log(format!(
                        "[PRESET] Saved \"{}\" from {} ({}).",
                        p.meta.name,
                        sess.display_name,
                        fmt_size(p.meta.size)
                    ));
                    self.set_toast(format!("Preset \"{}\" saved", p.meta.name));
                    self.presets.reload();
                    self.select_preset(p.meta.id);
                }
                Err(e) => {
                    self.push_log(format!("[PRESET] {e}"));
                    self.set_toast(e);
                }
            },
            Fetch::Update(id) => match self.presets.store.update_data(&id, &source) {
                Ok(p) => {
                    self.push_log(format!(
                        "[PRESET] Updated \"{}\" with {}'s current settings (old version kept in presets\\deleted).",
                        p.meta.name, sess.display_name
                    ));
                    self.set_toast(format!("Preset \"{}\" updated", p.meta.name));
                    self.presets.reload();
                    self.ensure_preset_view();
                }
                Err(e) => {
                    self.push_log(format!("[PRESET] {e}"));
                    self.set_toast(e);
                }
            },
            Fetch::Compare => {
                if let Some(c) = &mut self.presets.compare
                    && c.account_id == sess.account_id
                {
                    c.result = Some(sav::parse(&bytes).map(|d| settings_view::build(&d)));
                }
            }
            Fetch::Home => {}
        }
    }

    pub(super) fn start_compare(&mut self, slot: Option<Slot>, ctx: &egui::Context) {
        let Some(slot) = slot else {
            self.presets.compare = None;
            self.presets.only_diffs = false;
            return;
        };
        let Some(sess) = self.acc(slot).session.clone() else {
            return;
        };
        if self.presets.busy.is_some() {
            return;
        }
        self.presets.compare = Some(Compare {
            slot,
            account_id: sess.account_id.clone(),
            name: sess.display_name.clone(),
            result: None,
        });
        self.fetch_settings(slot, Fetch::Compare, ctx);
    }

    pub(super) fn open_apply_confirm(&mut self, slot: Slot) {
        if self.job_running() || self.acc(slot).session.is_none() {
            return;
        }
        let Some(preset) = self.presets.selected().cloned() else {
            return;
        };
        self.confirm = Some(super::Confirm {
            kind: ConfirmKind::ApplyPreset { preset, slot },
            closing: None,
            game_closed: false,
        });
    }

    // ── Rendering ───────────────────────────────────────────────────

    /// Transfer / Presets switch for the title bar.
    pub(super) fn page_switch(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let items = [
            (Page::Home, "My settings"),
            (Page::Presets, "Presets"),
            (Page::Transfer, "Transfer"),
        ];
        let seg_w = 84.0;
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(seg_w * items.len() as f32 + 6.0, 30.0),
            Sense::hover(),
        );
        let p = ui.painter();
        p.rect(
            rect,
            CornerRadius::same(9),
            BG_ELEVATED,
            Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
            StrokeKind::Inside,
        );
        let sel_i = items
            .iter()
            .position(|(pg, _)| *pg == self.page)
            .unwrap_or(0) as f32;
        let x = anim::tween(
            ui.ctx(),
            egui::Id::new("page_switch_x"),
            sel_i,
            0.22,
            anim::ease_out_cubic,
        );
        let knob = Rect::from_min_size(
            Pos2::new(rect.left() + 3.0 + x * seg_w, rect.top() + 3.0),
            Vec2::new(seg_w, rect.height() - 6.0),
        );
        p.rect_filled(knob, CornerRadius::same(7), theme::INVERTED_BG);
        for (i, (page, label)) in items.iter().enumerate() {
            let r = Rect::from_min_size(
                Pos2::new(rect.left() + 3.0 + i as f32 * seg_w, rect.top() + 3.0),
                Vec2::new(seg_w, rect.height() - 6.0),
            );
            let resp = ui.interact(r, egui::Id::new(("page_switch", i)), Sense::click());
            let on = (x - i as f32).abs() < 0.5;
            let fg = if on {
                theme::INVERTED_FG
            } else if resp.hovered() {
                theme::TEXT_WHITE
            } else {
                theme::TEXT_SECONDARY
            };
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                *label,
                egui::FontId::new(12.5, egui::FontFamily::Name("semibold".into())),
                fg,
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() && *page != self.page {
                actions.push(Action::SetPage(*page));
            }
        }
    }

    pub(super) fn render_presets_page(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let area = ui.available_rect_before_wrap();
        let gap = 14.0;
        let list_w = 290.0_f32.min(area.width() * 0.34);
        let left = Rect::from_min_size(area.min, Vec2::new(list_w, area.height()));
        let right = Rect::from_min_max(Pos2::new(area.left() + list_w + gap, area.top()), area.max);
        ui.allocate_new_ui(
            egui::UiBuilder::new().max_rect(left).id_salt("preset_list"),
            |ui| {
                self.render_preset_list(ui, actions);
            },
        );
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(right)
                .id_salt("preset_detail"),
            |ui| {
                self.render_preset_detail(ui, actions);
            },
        );
    }

    pub(super) fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
        let full = ui.available_rect_before_wrap();
        egui::Frame::new()
            .fill(BG_SURFACE)
            .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.set_min_size(full.size() - Vec2::splat(32.0));
                ui.set_max_width(full.width() - 32.0);
                add(ui);
            });
    }

    fn signed_in(&self) -> Vec<(Slot, String)> {
        Slot::BOTH
            .into_iter()
            .filter_map(|s| {
                self.acc(s)
                    .session
                    .as_ref()
                    .map(|x| (s, x.display_name.clone()))
            })
            .collect()
    }

    fn render_preset_list(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let signed = self.signed_in();
        let busy = self.presets.busy.is_some() || self.job_running();
        Self::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::sb("PRESETS", 11.0).color(theme::TEXT_MUTED));
                ui.label(
                    RichText::new(self.presets.list.len().to_string())
                        .monospace()
                        .size(11.0)
                        .color(theme::TEXT_DIM),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::ghost_button(ui, "Folder")
                        .on_hover_text("Open the presets folder on this PC")
                        .clicked()
                    {
                        actions.push(Action::OpenPresetsFolder);
                    }
                });
            });
            ui.add_space(8.0);

            // Save area pinned to the bottom.
            let save_h = if signed.is_empty() {
                86.0
            } else {
                54.0 + 40.0 * signed.len() as f32
            };
            let list_h = (ui.available_height() - save_h).max(60.0);
            egui::ScrollArea::vertical()
                .id_salt("preset_list_scroll")
                .max_height(list_h)
                .min_scrolled_height(list_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    if self.presets.list.is_empty() {
                        ui.add_space(18.0);
                        ui.vertical_centered(|ui| {
                            ui.label(theme::sb("No presets yet", 14.0).color(theme::TEXT_PRIMARY));
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Save your current Fortnite settings below, give them a name, and put them back any time.",
                                )
                                .color(theme::TEXT_MUTED)
                                .size(12.0),
                            );
                        });
                    }
                    for p in &self.presets.list {
                        let selected = self.presets.selected.as_deref() == Some(&p.meta.id);
                        if self.preset_row(ui, p, selected).clicked() {
                            actions.push(Action::SelectPreset(p.meta.id.clone()));
                        }
                    }
                });

            ui.add_space(6.0);
            let (line, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
            ui.painter()
                .rect_filled(line, CornerRadius::ZERO, theme::BORDER_SUBTLE);
            ui.add_space(8.0);
            ui.label(theme::sb("SAVE CURRENT SETTINGS", 11.0).color(theme::TEXT_MUTED));
            ui.add_space(4.0);
            if signed.is_empty() {
                ui.label(
                    RichText::new("Sign in on My settings first.")
                        .color(theme::TEXT_DIM)
                        .size(12.0),
                );
                if theme::ghost_button(ui, "Go to My settings →").clicked() {
                    actions.push(Action::SetPage(Page::Home));
                }
            }
            for (slot, name) in signed {
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), theme::CONTROL_H + 4.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if theme::outline_button(ui, format!("+  From {name}"), !busy)
                            .on_hover_text(format!(
                                "Download {name}'s {} and save it as a new preset",
                                self.file_name
                            ))
                            .clicked()
                        {
                            actions.push(Action::AskSavePreset(slot));
                        }
                    },
                );
            }
        });
    }

    fn preset_row(&self, ui: &mut egui::Ui, p: &Preset, selected: bool) -> egui::Response {
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
        let hover = anim::tween(
            ui.ctx(),
            resp.id.with("h"),
            if resp.hovered() { 1.0 } else { 0.0 },
            0.12,
            anim::ease_out_cubic,
        );
        let sel = anim::tween(
            ui.ctx(),
            resp.id.with("s"),
            if selected { 1.0 } else { 0.0 },
            0.18,
            anim::ease_out_cubic,
        );
        let fill = anim::lerp_color(
            anim::lerp_color(Color32::TRANSPARENT, theme::BG_HOVER, hover),
            BG_ELEVATED,
            sel,
        );
        let p_ = ui.painter();
        p_.rect(
            rect,
            CornerRadius::same(10),
            fill,
            Stroke::new(
                1.0_f32,
                anim::lerp_color(Color32::TRANSPARENT, theme::BORDER_DEFAULT, sel),
            ),
            StrokeKind::Inside,
        );
        if sel > 0.01 {
            let bar = Rect::from_min_size(
                Pos2::new(rect.left() + 6.0, rect.center().y - 10.0 * sel),
                Vec2::new(3.0, 20.0 * sel),
            );
            p_.rect_filled(bar, CornerRadius::same(2), theme::TEXT_WHITE);
        }
        let x = rect.left() + 18.0;
        let w = rect.width() - 28.0;
        let name = super::elided(
            ui.painter(),
            &p.meta.name,
            egui::FontId::new(13.5, egui::FontFamily::Name("semibold".into())),
            theme::TEXT_WHITE,
            w,
        );
        ui.painter()
            .galley(Pos2::new(x, rect.top() + 9.0), name, theme::TEXT_WHITE);
        let sub = super::elided(
            ui.painter(),
            &format!(
                "from {} · {}",
                p.meta.source_display_name,
                short_date(&p.meta.updated_at)
            ),
            egui::FontId::proportional(11.5),
            theme::TEXT_MUTED,
            w,
        );
        ui.painter()
            .galley(Pos2::new(x, rect.top() + 29.0), sub, theme::TEXT_MUTED);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp
    }

    fn render_preset_detail(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let signed = self.signed_in();
        let busy = self.presets.busy.is_some() || self.job_running();
        Self::card(ui, |ui| {
            let Some(p) = self.presets.selected() else {
                ui.add_space(ui.available_height() * 0.32);
                ui.vertical_centered(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                    theme::paint_app_mark_at(ui.painter(), r, true);
                    ui.add_space(12.0);
                    ui.label(theme::sb("Presets", 18.0).color(theme::TEXT_WHITE));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Save settings under a name and put them back with one click:\nyour own setup, a friend's who plays on your PC, a controller night.",
                        )
                        .color(theme::TEXT_SECONDARY)
                        .size(12.5),
                    );
                });
                return;
            };

            // Header.
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(
                        egui::Label::new(theme::sb(&p.meta.name, 20.0).color(theme::TEXT_WHITE))
                            .truncate(),
                    );
                    let version = match &self.presets.view {
                        Some((_, Ok(v))) => format!(" · {}", v.version),
                        _ => String::new(),
                    };
                    ui.label(
                        RichText::new(format!(
                            "from {} · saved {} · {} · {}{version}",
                            p.meta.source_display_name,
                            short_date(&p.meta.updated_at),
                            p.meta.filename,
                            fmt_size(p.meta.size),
                        ))
                        .color(theme::TEXT_MUTED)
                        .size(11.5),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if theme::ghost_button(ui, "Delete").clicked() && !busy {
                        actions.push(Action::AskDeletePreset);
                    }
                    if theme::ghost_button(ui, "Rename").clicked() && !busy {
                        actions.push(Action::AskRenamePreset);
                    }
                    for (slot, name) in signed.iter().rev() {
                        if theme::ghost_button(ui, format!("Re-save from {name}"))
                            .on_hover_text(format!(
                                "Replace this preset with {name}'s current settings (the old version is kept in presets\\deleted)"
                            ))
                            .clicked()
                            && !busy
                        {
                            actions.push(Action::UpdatePreset(*slot));
                        }
                    }
                });
            });
            ui.add_space(10.0);

            // Compare chips.
            let diff = self.preset_diff();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new("Compare with")
                        .color(theme::TEXT_MUTED)
                        .size(12.0),
                );
                let cur = self.presets.compare.as_ref().map(|c| c.slot);
                if pill(ui, "Off", cur.is_none(), None).clicked() && cur.is_some() {
                    actions.push(Action::ComparePreset(None));
                }
                for (slot, name) in &signed {
                    if pill(ui, name, cur == Some(*slot), None).clicked()
                        && cur != Some(*slot)
                        && !busy
                    {
                        actions.push(Action::ComparePreset(Some(*slot)));
                    }
                }
                if signed.is_empty() {
                    ui.label(
                        RichText::new("(sign in to compare)")
                            .color(theme::TEXT_DIM)
                            .size(12.0),
                    );
                }
                if let Some(c) = &self.presets.compare {
                    ui.add_space(6.0);
                    match (&c.result, &diff) {
                        (None, _) => {
                            theme::paint_spinner(ui, 14.0);
                            ui.label(
                                RichText::new("downloading…")
                                    .color(theme::TEXT_MUTED)
                                    .size(12.0),
                            );
                        }
                        (Some(Err(e)), _) => {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("couldn't compare: {e}"))
                                        .color(theme::TEXT_SECONDARY)
                                        .size(12.0),
                                )
                                .truncate(),
                            );
                        }
                        (Some(Ok(_)), Some(d)) => {
                            let n = d.len();
                            let text = match n {
                                0 => format!("same as {}'s current settings", c.name),
                                1 => format!("1 difference from {}", c.name),
                                _ => format!("{n} differences from {}", c.name),
                            };
                            ui.label(theme::sb(text, 12.0).color(theme::TEXT_WHITE));
                            if n > 0 {
                                let mut only = self.presets.only_diffs;
                                if theme::mono_checkbox(ui, &mut only, true).clicked() {
                                    actions.push(Action::ToggleOnlyDiffs);
                                }
                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new("only changes")
                                                .color(theme::TEXT_SECONDARY)
                                                .size(12.0),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .clicked()
                                {
                                    actions.push(Action::ToggleOnlyDiffs);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            });
            ui.add_space(10.0);

            let view = match &self.presets.view {
                Some((_, Ok(v))) => v,
                Some((_, Err(e))) => {
                    ui.add_space(20.0);
                    ui.label(
                        theme::sb("Can't show this preset's settings", 14.0)
                            .color(theme::TEXT_WHITE),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{e}\nThe file itself is kept as is and can still be applied."
                        ))
                        .color(theme::TEXT_SECONDARY)
                        .size(12.5),
                    );
                    return;
                }
                None => {
                    theme::paint_spinner(ui, 18.0);
                    return;
                }
            };

            // Tabs.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for tab in Tab::ALL {
                    let badge = diff.as_ref().map(|d| {
                        view.tab(tab)
                            .flat_map(|g| &g.rows)
                            .filter(|r| d.contains_key(r.id.as_str()))
                            .count()
                    });
                    if pill(ui, tab.title(), self.presets.tab == tab, badge).clicked() {
                        actions.push(Action::PresetTab(tab));
                    }
                }
            });
            ui.add_space(8.0);
            if self.presets.tab == Tab::All {
                let mut q = self.presets.search.clone();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut q)
                        .hint_text("Search settings…")
                        .desired_width(260.0),
                );
                if resp.changed() {
                    actions.push(Action::PresetSearch(q));
                }
                ui.add_space(6.0);
            }

            egui::ScrollArea::vertical()
                .id_salt(("preset_rows", self.presets.tab.title()))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Self::render_groups(
                        ui,
                        view,
                        diff.as_ref(),
                        self.presets.tab,
                        &self.presets.search,
                        self.presets.only_diffs,
                    );
                });
        });
    }

    /// Rows whose value differs from the compared account: id → that account's value.
    fn preset_diff(&self) -> Option<HashMap<String, String>> {
        let Some(Compare {
            result: Some(Ok(other)),
            ..
        }) = &self.presets.compare
        else {
            return None;
        };
        let Some((_, Ok(mine))) = &self.presets.view else {
            return None;
        };
        let theirs = other.values();
        let mut d = HashMap::new();
        for (id, v) in mine.values() {
            let now = theirs.get(id).copied().unwrap_or("—");
            if now != v {
                d.insert(id.to_string(), now.to_string());
            }
        }
        Some(d)
    }

    pub(super) fn render_groups(
        ui: &mut egui::Ui,
        view: &SettingsView,
        diff: Option<&HashMap<String, String>>,
        tab: Tab,
        search: &str,
        only_diffs: bool,
    ) {
        let q = search.trim().to_lowercase();
        let only = only_diffs && diff.is_some();
        let mut shown = 0;
        for g in view.tab(tab) {
            let rows: Vec<_> = g
                .rows
                .iter()
                .filter(|r| {
                    q.is_empty()
                        || r.label.to_lowercase().contains(&q)
                        || r.value.to_lowercase().contains(&q)
                        || r.id.to_lowercase().contains(&q)
                })
                .filter(|r| !only || diff.is_some_and(|d| d.contains_key(&r.id)))
                .collect();
            if rows.is_empty() {
                continue;
            }
            shown += rows.len();
            ui.add_space(4.0);
            ui.label(theme::sb(g.title.to_uppercase(), 11.0).color(theme::TEXT_MUTED));
            if let Some(n) = &g.note {
                ui.label(RichText::new(n).color(theme::TEXT_DIM).size(11.5));
            }
            ui.add_space(4.0);
            egui::Frame::new()
                .fill(BG_OBSIDIAN)
                .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(4, 4))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, r) in rows.iter().enumerate() {
                        let changed = diff.and_then(|d| d.get(&r.id));
                        let raw = r.id.strip_prefix("Raw.");
                        Self::setting_row(
                            ui,
                            i,
                            &r.label,
                            &r.value,
                            changed.map(String::as_str),
                            raw,
                        );
                    }
                });
            ui.add_space(10.0);
        }
        if shown == 0 {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(if only {
                        "Nothing on this tab differs."
                    } else if !q.is_empty() {
                        "No setting matches your search."
                    } else {
                        "Nothing stored here."
                    })
                    .color(theme::TEXT_MUTED)
                    .size(12.5),
                );
            });
        }
    }

    fn setting_row(
        ui: &mut egui::Ui,
        i: usize,
        label: &str,
        value: &str,
        now: Option<&str>,
        raw: Option<&str>,
    ) {
        let h = 30.0;
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(rect, CornerRadius::same(6), theme::BG_HOVER);
        } else if i % 2 == 1 {
            p.rect_filled(rect, CornerRadius::same(6), theme::BG_ROW_ALT);
        }
        let mut x = rect.left() + 10.0;
        if now.is_some() {
            p.circle_filled(Pos2::new(x + 3.0, rect.center().y), 3.0, theme::TEXT_WHITE);
            x += 14.0;
        }
        let val_font = egui::FontId::new(12.5, egui::FontFamily::Name("semibold".into()));
        let val = ui
            .painter()
            .layout_no_wrap(value.to_string(), val_font, theme::TEXT_WHITE);
        let mut right = rect.right() - 10.0 - val.size().x;
        ui.painter().galley(
            Pos2::new(right, rect.center().y - val.size().y / 2.0),
            val,
            theme::TEXT_WHITE,
        );
        if let Some(now) = now {
            let arrow = ui.painter().layout_no_wrap(
                format!("{now}  →  "),
                egui::FontId::proportional(12.0),
                theme::TEXT_MUTED,
            );
            right -= arrow.size().x;
            ui.painter().galley(
                Pos2::new(right, rect.center().y - arrow.size().y / 2.0),
                arrow,
                theme::TEXT_MUTED,
            );
        }
        let lab = super::elided(
            ui.painter(),
            label,
            egui::FontId::proportional(12.5),
            theme::TEXT_PRIMARY,
            (right - x - 12.0).max(40.0),
        );
        ui.painter().galley(
            Pos2::new(x, rect.center().y - lab.size().y / 2.0),
            lab,
            theme::TEXT_PRIMARY,
        );
        let mut tip = Vec::new();
        if let Some(now) = now {
            tip.push(format!("Now: {now}   →   with this preset: {value}"));
        }
        if let Some(raw) = raw {
            tip.push(format!("Stored as {raw}"));
        }
        if !tip.is_empty() {
            resp.on_hover_text(tip.join("\n"));
        }
    }

    /// Top row of the bottom dock on the Presets page.
    pub(super) fn presets_dock_row(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let signed = self.signed_in();
        let can =
            self.presets.selected().is_some() && !self.job_running() && self.presets.busy.is_none();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let n = signed.len();
            for (i, (slot, name)) in signed.iter().rev().enumerate() {
                let label = format!("Apply to {name}  →");
                // The right-most button is the primary one.
                let resp = if i == 0 || n == 1 {
                    theme::inverted_button(ui, label, can)
                } else {
                    theme::outline_button(ui, label, can)
                };
                if resp
                    .on_hover_text(format!(
                        "Back up {name}'s current settings, then put this preset on {name}"
                    ))
                    .clicked()
                {
                    actions.push(Action::AskApplyPreset(*slot));
                }
            }
            if signed.is_empty() {
                ui.label(
                    RichText::new("Sign in on the Transfer page to apply presets")
                        .color(theme::TEXT_MUTED)
                        .size(12.5),
                );
            }
        });
    }

    pub(super) fn presets_status(&self) -> String {
        if let Some(b) = &self.presets.busy {
            return b.clone();
        }
        match (self.presets.selected(), self.signed_in().is_empty()) {
            (None, true) => "Sign in on the Transfer page, then save your first preset.".into(),
            (None, false) => "Save your current settings as your first preset.".into(),
            (Some(p), true) => format!("\"{}\" is ready. Sign in to apply it.", p.meta.name),
            (Some(p), false) if !self.game_running.is_empty() => format!(
                "\"{}\" is ready. Fortnite is running on this PC; it will be closed before applying.",
                p.meta.name
            ),
            (Some(p), false) => format!(
                "\"{}\" is ready to apply. Close Fortnite on the account first.",
                p.meta.name
            ),
        }
    }

    // ── Dialogs ─────────────────────────────────────────────────────

    pub(super) fn open_name_dialog(&mut self, purpose: NamePurpose) {
        let text = match &purpose {
            NamePurpose::Rename(_) => self
                .presets
                .selected()
                .map(|p| p.meta.name.clone())
                .unwrap_or_default(),
            NamePurpose::Create(_) => String::new(),
        };
        self.presets.name_dialog = Some(NameDialog {
            purpose,
            text,
            error: None,
            closing: None,
            focus: true,
        });
    }

    pub(super) fn render_name_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dlg) = self.presets.name_dialog.take() else {
            return;
        };
        let closing = dlg.closing.is_some();
        let t = anim::tween_from(
            ctx,
            egui::Id::new("name_dlg_t"),
            0.0,
            if closing { 0.0 } else { 1.0 },
            if closing { 0.14 } else { 0.26 },
            anim::ease_out_cubic,
        );
        if closing && t <= 0.01 {
            if dlg.closing == Some(true) {
                let name = dlg.text.trim().to_string();
                match dlg.purpose {
                    NamePurpose::Create(slot) => {
                        self.fetch_settings(slot, Fetch::Create(name), ctx)
                    }
                    NamePurpose::Rename(id) => match self.presets.store.rename(&id, &name) {
                        Ok(p) => {
                            self.push_log(format!("[PRESET] Renamed to \"{}\".", p.meta.name));
                            self.presets.reload();
                        }
                        Err(e) => self.set_toast(e),
                    },
                }
            }
            return;
        }
        let (title, sub, ok) = match &dlg.purpose {
            NamePurpose::Create(slot) => (
                "Save as preset".to_string(),
                format!(
                    "{}'s current {} is downloaded and kept on this PC under this name. Nothing on the account changes.",
                    self.acc(*slot).name(),
                    self.file_name
                ),
                "Save preset",
            ),
            NamePurpose::Rename(_) => (
                "Rename preset".to_string(),
                "Only the name changes.".to_string(),
                "Rename",
            ),
        };
        let mut submit = false;
        let mut cancel = false;
        let backdrop = Self::modal(ctx, "name_dlg", t, closing, 400.0, |ui| {
            ui.label(theme::sb(&title, 17.0).color(theme::TEXT_WHITE));
            ui.add_space(2.0);
            ui.label(RichText::new(&sub).color(theme::TEXT_SECONDARY).size(12.5));
            ui.add_space(12.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut dlg.text)
                    .hint_text("e.g. Mine, Brother, Controller")
                    .char_limit(presets::MAX_NAME_CHARS)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(10, 7)),
            );
            if dlg.focus {
                resp.request_focus();
                dlg.focus = false;
            }
            if resp.changed() {
                dlg.error = None;
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                submit = true;
            }
            if let Some(e) = &dlg.error {
                ui.add_space(4.0);
                ui.label(theme::sb(e, 12.0).color(theme::TEXT_WHITE));
            }
            ui.add_space(14.0);
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), theme::CONTROL_H),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if theme::inverted_button(ui, ok, !dlg.text.trim().is_empty()).clicked() {
                        submit = true;
                    }
                    if theme::outline_button(ui, "Cancel", true).clicked() {
                        cancel = true;
                    }
                },
            );
        });
        if !closing {
            if backdrop || cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                dlg.closing = Some(false);
            } else if submit {
                let except = match &dlg.purpose {
                    NamePurpose::Rename(id) => Some(id.as_str()),
                    NamePurpose::Create(_) => None,
                };
                match self.presets.store.check_name(&dlg.text, except) {
                    Ok(clean) => {
                        dlg.text = clean;
                        dlg.closing = Some(true);
                    }
                    Err(e) => dlg.error = Some(e),
                }
            }
        }
        self.presets.name_dialog = Some(dlg);
    }

    pub(super) fn render_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dlg) = self.presets.delete_dialog.take() else {
            return;
        };
        let closing = dlg.closing.is_some();
        let t = anim::tween_from(
            ctx,
            egui::Id::new("del_dlg_t"),
            0.0,
            if closing { 0.0 } else { 1.0 },
            if closing { 0.14 } else { 0.26 },
            anim::ease_out_cubic,
        );
        if closing && t <= 0.01 {
            if dlg.closing == Some(true) {
                match self.presets.store.delete(&dlg.preset.meta.id) {
                    Ok(()) => {
                        self.push_log(format!(
                            "[PRESET] Deleted \"{}\" (moved to presets\\deleted).",
                            dlg.preset.meta.name
                        ));
                        self.set_toast("Preset deleted");
                        self.presets.selected = None;
                        self.presets.compare = None;
                        self.presets.reload();
                        self.ensure_preset_view();
                    }
                    Err(e) => self.set_toast(format!("Could not delete: {e}")),
                }
            }
            return;
        }
        let mut ok = false;
        let mut cancel = false;
        let name = dlg.preset.meta.name.clone();
        let backdrop = Self::modal(ctx, "del_dlg", t, closing, 380.0, |ui| {
            ui.label(theme::sb(format!("Delete \"{name}\"?"), 17.0).color(theme::TEXT_WHITE));
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "The preset is moved to presets\\deleted on this PC, so you can still get it back. Your accounts aren't touched.",
                )
                .color(theme::TEXT_SECONDARY)
                .size(12.5),
            );
            ui.add_space(14.0);
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), theme::CONTROL_H),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if theme::inverted_button(ui, "Delete", true).clicked() {
                        ok = true;
                    }
                    if theme::outline_button(ui, "Cancel", true).clicked() {
                        cancel = true;
                    }
                },
            );
        });
        if !closing {
            if backdrop || cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                dlg.closing = Some(false);
            } else if ok {
                dlg.closing = Some(true);
            }
        }
        self.presets.delete_dialog = Some(dlg);
    }

    /// Confirm-dialog body for applying a preset.
    pub(super) fn apply_confirm_body(&self, ui: &mut egui::Ui, preset: &Preset, slot: Slot) {
        let target = self.acc(slot).name().to_string();
        ui.label(
            theme::sb(format!("Apply \"{}\" to {target}?", preset.meta.name), 17.0)
                .color(theme::TEXT_WHITE),
        );
        ui.add_space(2.0);
        ui.label(super::mixed(
            &[
                "The preset's ",
                &preset.meta.filename,
                " replaces the one on ",
                &target,
                ". Keybinds, sensitivity, HUD and other in-game options change to the preset's.",
            ],
            13.0,
            theme::TEXT_SECONDARY,
            theme::TEXT_WHITE,
        ));
        ui.add_space(12.0);
        let files = self.acc(slot).files.clone().unwrap_or_default();
        let current = fst::epic_api::find_cloud_file(&files, &preset.meta.filename);
        egui::Frame::new()
            .fill(BG_OBSIDIAN)
            .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                Self::kv_row(
                    ui,
                    "Preset",
                    &preset.meta.name,
                    Some(&format!("from {}", preset.meta.source_display_name)),
                );
                let id = self
                    .acc(slot)
                    .session
                    .as_ref()
                    .map(|s| super::short_id(&s.account_id))
                    .unwrap_or_default();
                Self::kv_row(ui, "To", &target, Some(&id));
                Self::kv_row(
                    ui,
                    "New file",
                    &fmt_size(preset.meta.size),
                    Some(&format!("saved {}", short_date(&preset.meta.updated_at))),
                );
                match current {
                    Some(r) => Self::kv_row(
                        ui,
                        "Replaces",
                        &fmt_size(r.length),
                        Some(&format!("uploaded {}", r.uploaded_short())),
                    ),
                    None => Self::kv_row(ui, "Replaces", "nothing", Some("no such file yet")),
                }
                Self::kv_row(
                    ui,
                    "Backup",
                    "backups/",
                    Some("current file is saved first"),
                );
            });
    }
}
