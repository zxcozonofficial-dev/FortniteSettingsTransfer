use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Pos2, Rect, RichText, Sense, Stroke, StrokeKind,
    Vec2,
};
use fst::epic_api::{AuthSession, CloudFile, DeviceAuthPrompt, EpicClient, find_cloud_file};
use fst::game_process::{self, GameProcess};
use fst::storage::{AppStorage, BackupEntry, SavedLogin, Settings, Slot};
use fst::transfer::{self, EpicCloud, Stage, WriteReport};

use crate::anim;
use crate::theme::{self, BG_ELEVATED, BG_OBSIDIAN, BG_SURFACE};
use crate::window_fx;

#[path = "help_page.rs"]
mod help_page;
#[path = "home_page.rs"]
mod home_page;
#[path = "presets_page.rs"]
mod presets_page;
use help_page::HelpDialog;
use home_page::HomeState;
use presets_page::{DeleteDialog, Fetch, NamePurpose, Page, PresetState};

const TOAST_SECS: f32 = 3.2;
/// Intro timeline (seconds): two tiles appear, settings flow from one to the other, the tiles
/// merge into the app mark, the wordmark types in; at INTRO_FLY the mark flies into the title bar.
const INTRO_FLY: f32 = 1.75;
const INTRO_TOTAL: f32 = 2.4;
/// Outro length before the window actually closes (seconds).
const OUTRO_TOTAL: f32 = 0.66;
const TITLE: &str = "Fortnite Settings Transfer";

enum Ev {
    Log(String),
    /// A job is force-closing Fortnite on this PC (true) / done with that (false).
    ClosingGame(bool),
    LoginPrompt(Slot, DeviceAuthPrompt),
    LoginStatus(Slot, String),
    LoginOk(Slot, AuthSession),
    LoginFailed(Slot, String),
    Files {
        slot: Slot,
        result: Result<Vec<CloudFile>, String>,
        session: AuthSession,
    },
    Stage(Stage),
    JobDone {
        result: Result<WriteReport, String>,
        sessions: Vec<(Slot, AuthSession)>,
    },
    PresetFetched {
        slot: Slot,
        purpose: Fetch,
        result: Result<(CloudFile, Vec<u8>), String>,
        session: AuthSession,
    },
}

#[derive(Default)]
struct Account {
    session: Option<AuthSession>,
    signing_in: bool,
    prompt: Option<DeviceAuthPrompt>,
    login_status: String,
    login_cancel: Option<Arc<AtomicBool>>,
    files: Option<Vec<CloudFile>>,
    loading: bool,
    error: Option<String>,
}

impl Account {
    fn busy(&self) -> bool {
        self.signing_in || self.loading
    }
    fn name(&self) -> &str {
        self.session
            .as_ref()
            .map(|s| s.display_name.as_str())
            .unwrap_or("")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Transfer,
    Restore,
    Preset,
}

struct Job {
    kind: JobKind,
    stage: Stage,
    running: bool,
    /// Ok(summary) / Err(message) once finished.
    result: Option<Result<String, String>>,
    /// Account written to (for messages).
    target_name: String,
    /// Preset name for preset jobs.
    detail: String,
    closing_game: bool,
}

enum ConfirmKind {
    Transfer {
        file: CloudFile,
        replaced: Option<CloudFile>,
    },
    Restore {
        entry: BackupEntry,
        slot: Slot,
    },
    ApplyPreset {
        preset: fst::presets::Preset,
        slot: Slot,
    },
}

struct Confirm {
    kind: ConfirmKind,
    /// Set when the dialog is animating out; `true` = user confirmed.
    closing: Option<bool>,
    game_closed: bool,
}

struct RestoreDialog {
    /// Set when animating out; `Some(true)` = continue to the confirmation.
    closing: Option<bool>,
    backups: Vec<BackupEntry>,
    chosen: Option<usize>,
    /// Opened from My settings: only this account's copies, worded for one account.
    account: Option<(String, String)>,
    /// (account id, SHA-256) of the settings an account has right now, when known: a copy
    /// equal to them would change nothing.
    current: Option<(String, String)>,
}

enum Action {
    Login(Slot),
    CancelLogin(Slot),
    ReopenPage(Slot),
    SignOut(Slot),
    Refresh(Slot),
    PickFile(String),
    AskTransfer,
    Swap,
    OpenBackups,
    OpenHelp,
    OpenRestore,
    ToggleLog,
    CopyLog,
    SetPage(Page),
    SelectPreset(String),
    PresetTab(fst::settings_view::Tab),
    PresetSearch(String),
    AskSavePreset(Slot),
    AskRenamePreset,
    AskDeletePreset,
    UpdatePreset(Slot),
    ComparePreset(Option<Slot>),
    ToggleOnlyDiffs,
    AskApplyPreset(Slot),
    OpenPresetsFolder,
    HomeAccount(String),
    HomeTab(fst::settings_view::Tab),
    HomeSearch(String),
    HomeRefresh,
    HomeRestore,
}

pub struct TransferApp {
    client: EpicClient,
    storage: AppStorage,
    tx: Sender<Ev>,
    rx: Receiver<Ev>,

    accounts: [Account; 2],
    file_name: String,
    job: Option<Job>,
    confirm: Option<Confirm>,
    restore: Option<RestoreDialog>,
    help: Option<HelpDialog>,

    show_log: bool,
    logs: Vec<String>,
    toast_msg: Option<(String, Instant)>,
    /// Debug-only offline preview: fake data, never talks to Epic.
    preview_mode: bool,
    /// DWM draws rounded corners + shadow (Windows 11).
    native_frame: bool,

    // Window-level motion
    hwnd: Option<window_fx::Hwnd>,
    motion: bool,
    start_time: Option<f64>,
    layered: bool,
    closing_since: Option<f64>,
    close_done: bool,

    // Persistence
    settings: Settings,
    settings_dirty_at: Option<Instant>,

    /// Fortnite processes on this PC, refreshed every couple of seconds.
    game_running: Vec<GameProcess>,
    game_checked: Option<Instant>,

    page: Page,
    presets: PresetState,
    home: HomeState,
}

fn idx(slot: Slot) -> usize {
    match slot {
        Slot::Source => 0,
        Slot::Target => 1,
    }
}

fn fmt_size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MB", n as f64 / (1024.0 * 1024.0))
    }
}

fn short_id(id: &str) -> String {
    if id.len() > 12 && id.is_ascii() {
        format!("{}…{}", &id[..6], &id[id.len() - 4..])
    } else {
        id.to_string()
    }
}

fn stamp() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

/// Rich text with mixed regular / semibold runs: `parts` alternate regular, bold, regular, …
fn mixed(parts: &[&str], size: f32, regular: Color32, bold: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for (i, part) in parts.iter().enumerate() {
        let (family, color) = if i % 2 == 1 {
            (egui::FontFamily::Name("semibold".into()), bold)
        } else {
            (egui::FontFamily::Proportional, regular)
        };
        job.append(
            part,
            0.0,
            egui::TextFormat::simple(egui::FontId::new(size, family), color),
        );
    }
    job
}

/// Single-line galley cut with "…" to fit `max_w`.
fn elided(
    p: &egui::Painter,
    text: &str,
    font: egui::FontId,
    color: Color32,
    max_w: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
    p.layout_job(job)
}

fn paint_check(p: &egui::Painter, c: Pos2, s: f32, color: Color32) {
    let stroke = Stroke::new(1.8_f32, color);
    let p1 = Pos2::new(c.x - s * 0.30, c.y + s * 0.02);
    let p2 = Pos2::new(c.x - s * 0.08, c.y + s * 0.24);
    let p3 = Pos2::new(c.x + s * 0.32, c.y - s * 0.20);
    p.line_segment([p1, p2], stroke);
    p.line_segment([p2, p3], stroke);
}

/// Three slider lines (a "settings" glyph) used by the intro tiles.
fn paint_sliders(p: &egui::Painter, rect: Rect, lit: f32, alpha: f32) {
    let col = anim::lerp_color(theme::TEXT_DIM, theme::TEXT_WHITE, lit).gamma_multiply(alpha);
    let w = rect.width();
    for (k, knob) in [(0, 0.68f32), (1, 0.32), (2, 0.55)] {
        let y = rect.top() + w * (0.32 + k as f32 * 0.18);
        let x0 = rect.left() + w * 0.24;
        let x1 = rect.right() - w * 0.24;
        p.line_segment(
            [Pos2::new(x0, y), Pos2::new(x1, y)],
            Stroke::new(w * 0.035, col.gamma_multiply(0.55)),
        );
        p.circle_filled(Pos2::new(anim::lerp(x0, x1, knob), y), w * 0.06, col);
    }
}

impl TransferApp {
    pub fn new(cc: &eframe::CreationContext<'_>, storage: AppStorage, settings: Settings) -> Self {
        theme::configure_fonts_and_style(&cc.egui_ctx);
        let client = EpicClient::new().expect("Failed to initialize HTTP client");
        let (tx, rx) = mpsc::channel();

        let hwnd = window_fx::hwnd_of(cc);
        let motion = window_fx::system_animations_enabled();
        if let (Some(h), true) = (hwnd, motion) {
            // Start fully transparent; the intro fades the whole window in.
            window_fx::set_alpha(h, 0);
        }

        let file_name = if fst::epic_api::is_safe_cloud_name(&settings.file_name) {
            settings.file_name.clone()
        } else {
            fst::epic_api::CLIENT_SETTINGS_FILE.to_string()
        };

        let presets = PresetState::new(fst::presets::PresetStore::new(&storage.base_dir));
        #[allow(unused_mut)]
        let mut app = Self {
            client,
            storage,
            tx,
            rx,
            accounts: [Account::default(), Account::default()],
            file_name,
            job: None,
            confirm: None,
            restore: None,
            help: None,
            show_log: settings.show_log,
            logs: Vec::new(),
            toast_msg: None,
            preview_mode: false,
            native_frame: hwnd.map(window_fx::apply_native_frame).unwrap_or(false),
            hwnd,
            motion,
            start_time: None,
            layered: hwnd.is_some() && motion,
            closing_since: None,
            close_done: false,
            settings,
            settings_dirty_at: None,
            game_running: Vec::new(),
            game_checked: None,
            page: Page::Home,
            presets,
            home: HomeState::new(),
        };
        app.ensure_preset_view();
        app.push_log(format!(
            "[INIT] Data folder: {}",
            app.storage.base_dir.display()
        ));

        #[cfg(debug_assertions)]
        if let Ok(mode) = std::env::var("FST_PREVIEW") {
            app.setup_preview(&mode);
            return app;
        }

        // First start: show how the app is used before anything else.
        if !app.settings.seen_help {
            app.open_help();
        }

        for slot in Slot::BOTH {
            app.start_saved_login(slot, &cc.egui_ctx);
        }
        app
    }

    fn acc(&self, slot: Slot) -> &Account {
        &self.accounts[idx(slot)]
    }

    fn acc_mut(&mut self, slot: Slot) -> &mut Account {
        &mut self.accounts[idx(slot)]
    }

    fn job_running(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.running)
    }

    fn any_busy(&self) -> bool {
        self.job_running() || self.accounts.iter().any(Account::busy)
    }

    fn same_account(&self) -> bool {
        match (&self.accounts[0].session, &self.accounts[1].session) {
            (Some(a), Some(b)) => a.account_id == b.account_id,
            _ => false,
        }
    }

    fn push_log(&mut self, line: impl Into<String>) {
        self.logs.push(format!("{}  {}", stamp(), line.into()));
        if self.logs.len() > 2000 {
            let drain = self.logs.len() - 1500;
            self.logs.drain(0..drain);
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast_msg = Some((
            msg.into(),
            Instant::now() + Duration::from_secs_f32(TOAST_SECS),
        ));
    }

    /// Why the Copy button is disabled, or `None` when a transfer can start.
    fn transfer_blocker(&self) -> Option<String> {
        let src = self.acc(Slot::Source);
        let dst = self.acc(Slot::Target);
        if self.job_running() {
            return Some("Working…".into());
        }
        if src.session.is_none() || dst.session.is_none() {
            return Some("Sign in to both accounts to continue.".into());
        }
        if self.same_account() {
            return Some("Source and target are the same Epic account.".into());
        }
        if src.busy() || dst.busy() {
            return Some("Loading cloud files…".into());
        }
        match (&src.files, &dst.files) {
            (Some(files), Some(_)) => {
                if find_cloud_file(files, &self.file_name).is_none() {
                    return Some(format!("{} has no {} to copy.", src.name(), self.file_name));
                }
            }
            _ => return Some("Cloud files could not be loaded. Press Refresh.".into()),
        }
        None
    }

    // ── Sign-in ─────────────────────────────────────────────────────

    fn start_login(&mut self, slot: Slot, ctx: &egui::Context) {
        if self.preview_mode {
            self.set_toast("Preview mode: sign-in is disabled");
            return;
        }
        if self.acc(slot).busy() || self.job_running() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let a = self.acc_mut(slot);
            a.signing_in = true;
            a.prompt = None;
            a.error = None;
            a.login_status = "Requesting a sign-in code from Epic…".into();
            a.login_cancel = Some(cancel.clone());
        }
        let client = self.client.clone();
        let storage = self.storage.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();

        thread::spawn(move || {
            let prompt = match client.start_device_login() {
                Ok(p) => p,
                Err(e) => {
                    let _ = tx.send(Ev::LoginFailed(slot, format!("Epic API error: {e}")));
                    ctx.request_repaint();
                    return;
                }
            };
            let _ = open::that(&prompt.verification_uri_complete);
            let _ = tx.send(Ev::LoginPrompt(slot, prompt.clone()));
            ctx.request_repaint();

            let deadline = Instant::now() + Duration::from_secs(prompt.expires_in);
            while !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
                let rem = deadline.saturating_duration_since(Instant::now()).as_secs();
                let _ = tx.send(Ev::LoginStatus(
                    slot,
                    format!("Waiting for you to confirm in the browser · {rem}s left"),
                ));
                ctx.request_repaint();

                let next_poll = Instant::now() + Duration::from_secs(prompt.interval);
                while Instant::now() < next_poll {
                    if cancel.load(Ordering::Relaxed) {
                        let _ = tx.send(Ev::LoginFailed(slot, "Sign-in cancelled.".into()));
                        ctx.request_repaint();
                        return;
                    }
                    thread::sleep(Duration::from_millis(200));
                }

                match client.poll_device_login_once(&prompt.device_code) {
                    Ok(Some(sess)) => {
                        remember_login(&client, &storage, slot, &sess, &tx);
                        let _ = tx.send(Ev::LoginOk(slot, sess));
                        ctx.request_repaint();
                        return;
                    }
                    Ok(None) => continue,
                    Err(e) => {
                        let _ = tx.send(Ev::LoginFailed(slot, format!("Sign-in failed: {e}")));
                        ctx.request_repaint();
                        return;
                    }
                }
            }
            let msg = if cancel.load(Ordering::Relaxed) {
                "Sign-in cancelled."
            } else {
                "The code expired. Try again."
            };
            let _ = tx.send(Ev::LoginFailed(slot, msg.into()));
            ctx.request_repaint();
        });
    }

    /// Signs in silently with the credential saved by a previous run, if any.
    fn start_saved_login(&mut self, slot: Slot, ctx: &egui::Context) {
        let Some(saved) = self.storage.load_login(slot) else {
            return;
        };
        {
            let a = self.acc_mut(slot);
            a.signing_in = true;
            a.login_status = format!("Signing in as {}…", saved.display_name());
        }
        let client = self.client.clone();
        let storage = self.storage.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = match &saved {
                SavedLogin::DeviceAuth { auth, .. } => client.login_with_device_auth(auth),
                SavedLogin::Refresh {
                    display_name,
                    account_id,
                    refresh_token,
                } => client
                    .refresh_session(&AuthSession {
                        access_token: String::new(),
                        refresh_token: refresh_token.clone(),
                        account_id: account_id.clone(),
                        display_name: display_name.clone(),
                        expires_at_unix: 0.0,
                        refresh_expires_at: String::new(),
                    })
                    // A refresh rotates the token; persist the newest one at once so an
                    // unclean exit can't leave a dead token on disk.
                    .inspect(|sess| {
                        let _ = storage.save_login(
                            slot,
                            &SavedLogin::Refresh {
                                display_name: sess.display_name.clone(),
                                account_id: sess.account_id.clone(),
                                refresh_token: sess.refresh_token.clone(),
                            },
                        );
                    }),
            };
            match result {
                Ok(sess) => {
                    let _ = tx.send(Ev::Log(format!(
                        "[AUTH] {}: restored saved sign-in ({}).",
                        slot.title(),
                        sess.display_name
                    )));
                    let _ = tx.send(Ev::LoginOk(slot, sess));
                }
                Err(e) if e.is_auth_rejected() => {
                    storage.clear_login(slot);
                    let _ = tx.send(Ev::Log(format!(
                        "[AUTH] {}: saved sign-in is no longer valid ({e}); it was removed.",
                        slot.title()
                    )));
                    let _ = tx.send(Ev::LoginFailed(
                        slot,
                        "Saved sign-in expired. Sign in again.".into(),
                    ));
                }
                Err(e) => {
                    let _ = tx.send(Ev::LoginFailed(
                        slot,
                        format!(
                            "Couldn't reach Epic: {e}. Saved sign-in kept, press Sign in to retry."
                        ),
                    ));
                }
            }
            ctx.request_repaint();
        });
    }

    fn cancel_login(&mut self, slot: Slot) {
        if let Some(flag) = &self.acc(slot).login_cancel {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn sign_out(&mut self, slot: Slot) {
        if self.acc(slot).busy() || self.job_running() {
            return;
        }
        let saved = self.storage.load_login(slot);
        if !self.preview_mode {
            self.storage.clear_login(slot);
        }
        if let Some(sess) = self.acc_mut(slot).session.take() {
            self.push_log(format!(
                "[AUTH] {}: signed out of {}.",
                slot.title(),
                sess.display_name
            ));
            if !self.preview_mode {
                let client = self.client.clone();
                thread::spawn(move || {
                    if let Some(SavedLogin::DeviceAuth { auth, .. }) = saved {
                        client.delete_device_auth(&sess, &auth.device_id);
                    }
                    client.logout(&sess.access_token);
                });
            }
        }
        *self.acc_mut(slot) = Account::default();
        self.job = None;
    }

    fn swap(&mut self) {
        if self.any_busy() {
            return;
        }
        if let (false, Err(e)) = (self.preview_mode, self.storage.swap_logins()) {
            self.push_log(format!("[WARN] Could not swap saved sign-ins: {e}"));
            self.set_toast("Could not swap the saved sign-ins");
            return;
        }
        self.accounts.swap(0, 1);
        self.job = None;
        self.push_log(format!(
            "[SWAP] Source is now {}, target is now {}.",
            if self.acc(Slot::Source).name().is_empty() {
                "empty"
            } else {
                self.acc(Slot::Source).name()
            },
            if self.acc(Slot::Target).name().is_empty() {
                "empty"
            } else {
                self.acc(Slot::Target).name()
            }
        ));
        self.set_toast("Swapped source and target");
    }

    // ── Cloud files ─────────────────────────────────────────────────

    fn load_files(&mut self, slot: Slot, ctx: &egui::Context) {
        if self.preview_mode {
            return;
        }
        let Some(mut sess) = self.acc(slot).session.clone() else {
            return;
        };
        if self.acc(slot).loading {
            return;
        }
        {
            let a = self.acc_mut(slot);
            a.loading = true;
            a.error = None;
        }
        let client = self.client.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = client
                .list_cloud_files(&mut sess)
                .map_err(|e| e.to_string());
            let _ = tx.send(Ev::Files {
                slot,
                result,
                session: sess,
            });
            ctx.request_repaint();
        });
    }

    // ── Transfer & restore ──────────────────────────────────────────

    fn open_transfer_confirm(&mut self) {
        if self.transfer_blocker().is_some() {
            return;
        }
        let src = self.acc(Slot::Source).files.as_deref().unwrap_or(&[]);
        let dst = self.acc(Slot::Target).files.as_deref().unwrap_or(&[]);
        let Some(file) = find_cloud_file(src, &self.file_name).cloned() else {
            return;
        };
        let replaced = find_cloud_file(dst, &file.filename).cloned();
        self.confirm = Some(Confirm {
            kind: ConfirmKind::Transfer { file, replaced },
            closing: None,
            game_closed: false,
        });
    }

    fn start_job(&mut self, kind: ConfirmKind, ctx: &egui::Context) {
        if self.job_running() {
            return;
        }
        let (job_kind, target_slot, detail) = match &kind {
            ConfirmKind::Transfer { .. } => (JobKind::Transfer, Slot::Target, String::new()),
            ConfirmKind::Restore { slot, .. } => (JobKind::Restore, *slot, String::new()),
            ConfirmKind::ApplyPreset { preset, slot } => {
                (JobKind::Preset, *slot, preset.meta.name.clone())
            }
        };
        let target_name = self.acc(target_slot).name().to_string();
        self.job = Some(Job {
            kind: job_kind,
            stage: Stage::Download,
            running: true,
            result: None,
            target_name,
            detail,
            closing_game: false,
        });
        if self.preview_mode {
            return;
        }
        let client = self.client.clone();
        let storage = self.storage.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let stage_tx = tx.clone();
        let stage_ctx = ctx.clone();
        let mut on_stage = move |s: Stage| {
            let _ = stage_tx.send(Ev::Stage(s));
            stage_ctx.request_repaint();
        };
        let log_tx = tx.clone();
        let mut on_log = move |l: String| {
            let _ = log_tx.send(Ev::Log(format!("[COPY] {l}")));
        };

        match kind {
            ConfirmKind::Transfer { file, .. } => {
                let (Some(mut src), Some(mut dst)) = (
                    self.acc(Slot::Source).session.clone(),
                    self.acc(Slot::Target).session.clone(),
                ) else {
                    self.job = None;
                    return;
                };
                self.push_log(format!(
                    "[COPY] {} → {}: {}",
                    src.display_name, dst.display_name, file.filename
                ));
                thread::spawn(move || {
                    if let Err(e) = close_game_first(&tx, &ctx) {
                        let _ = tx.send(Ev::JobDone {
                            result: Err(e),
                            sessions: vec![(Slot::Source, src), (Slot::Target, dst)],
                        });
                        ctx.request_repaint();
                        return;
                    }
                    let result = {
                        let mut s = EpicCloud {
                            client: &client,
                            session: &mut src,
                        };
                        let mut d = EpicCloud {
                            client: &client,
                            session: &mut dst,
                        };
                        transfer::copy_file(
                            &mut s,
                            &mut d,
                            &storage,
                            &file.filename,
                            &mut on_stage,
                            &mut on_log,
                        )
                    };
                    let _ = tx.send(Ev::JobDone {
                        result,
                        sessions: vec![(Slot::Source, src), (Slot::Target, dst)],
                    });
                    ctx.request_repaint();
                });
            }
            ConfirmKind::Restore { entry, slot } => {
                let Some(mut sess) = self.acc(slot).session.clone() else {
                    self.job = None;
                    return;
                };
                self.push_log(format!(
                    "[RESTORE] {} ← backup from {}",
                    sess.display_name, entry.meta.created_at
                ));
                thread::spawn(move || {
                    if let Err(e) = close_game_first(&tx, &ctx) {
                        let _ = tx.send(Ev::JobDone {
                            result: Err(e),
                            sessions: vec![(slot, sess)],
                        });
                        ctx.request_repaint();
                        return;
                    }
                    let result = {
                        let mut d = EpicCloud {
                            client: &client,
                            session: &mut sess,
                        };
                        transfer::restore_backup(
                            &mut d,
                            &storage,
                            &entry,
                            &mut on_stage,
                            &mut on_log,
                        )
                    };
                    let _ = tx.send(Ev::JobDone {
                        result,
                        sessions: vec![(slot, sess)],
                    });
                    ctx.request_repaint();
                });
            }
            ConfirmKind::ApplyPreset { preset, slot } => {
                let Some(mut sess) = self.acc(slot).session.clone() else {
                    self.job = None;
                    return;
                };
                let presets = self.presets.store.clone();
                self.push_log(format!(
                    "[PRESET] Applying \"{}\" to {}",
                    preset.meta.name, sess.display_name
                ));
                thread::spawn(move || {
                    if let Err(e) = close_game_first(&tx, &ctx) {
                        let _ = tx.send(Ev::JobDone {
                            result: Err(e),
                            sessions: vec![(slot, sess)],
                        });
                        ctx.request_repaint();
                        return;
                    }
                    let result = {
                        let mut d = EpicCloud {
                            client: &client,
                            session: &mut sess,
                        };
                        transfer::apply_preset(
                            &mut d,
                            &storage,
                            &presets,
                            &preset,
                            &mut on_stage,
                            &mut on_log,
                        )
                    };
                    let _ = tx.send(Ev::JobDone {
                        result,
                        sessions: vec![(slot, sess)],
                    });
                    ctx.request_repaint();
                });
            }
        }
    }

    /// `account`: open from My settings with only that signed-in account's copies.
    fn open_restore_dialog(&mut self, account: Option<Slot>) {
        if self.job_running() {
            return;
        }
        let mut backups = if self.preview_mode {
            self.restore.take().map(|r| r.backups).unwrap_or_default()
        } else {
            self.storage.list_backups()
        };
        let account = account
            .and_then(|s| self.acc(s).session.as_ref())
            .map(|s| (s.account_id.clone(), s.display_name.clone()));
        let current = self.home.current.as_ref().and_then(|c| {
            c.result
                .as_ref()
                .ok()
                .map(|l| (c.account_id.clone(), l.sha256.clone()))
        });
        let mut chosen = None;
        if let Some((id, _)) = &account {
            backups.retain(|b| &b.meta.account_id == id);
            // Preselect the newest copy that differs from now: after an accidental reset the
            // newest copy is often the reset itself.
            chosen = backups.iter().position(|b| {
                current
                    .as_ref()
                    .is_none_or(|(cid, sha)| cid != id || *sha != b.meta.sha256)
            });
        }
        self.restore = Some(RestoreDialog {
            closing: None,
            backups,
            chosen,
            account,
            current,
        });
    }

    /// A refresh-token sign-in changes its token on every refresh: save the newest one at once,
    /// so a crash or power cut doesn't leave a dead token on disk.
    fn persist_refresh(&self, slot: Slot) {
        if self.preview_mode {
            return;
        }
        let Some(sess) = self.acc(slot).session.as_ref() else {
            return;
        };
        let Some(SavedLogin::Refresh {
            account_id,
            refresh_token,
            ..
        }) = self.storage.load_login(slot)
        else {
            return;
        };
        if account_id == sess.account_id
            && !sess.refresh_token.is_empty()
            && refresh_token != sess.refresh_token
        {
            let _ = self.storage.save_login(
                slot,
                &SavedLogin::Refresh {
                    display_name: sess.display_name.clone(),
                    account_id: sess.account_id.clone(),
                    refresh_token: sess.refresh_token.clone(),
                },
            );
        }
    }

    /// Which signed-in slot owns this backup.
    fn slot_of(&self, account_id: &str) -> Option<Slot> {
        Slot::BOTH.into_iter().find(|s| {
            self.acc(*s)
                .session
                .as_ref()
                .is_some_and(|x| x.account_id == account_id)
        })
    }

    // ── Events ──────────────────────────────────────────────────────

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Ev::Log(l) => self.push_log(l),
                Ev::LoginPrompt(slot, p) => {
                    self.push_log(format!(
                        "[AUTH] {}: confirm code {} in the browser.",
                        slot.title(),
                        p.user_code
                    ));
                    self.acc_mut(slot).prompt = Some(p);
                }
                Ev::LoginStatus(slot, s) => self.acc_mut(slot).login_status = s,
                Ev::LoginOk(slot, sess) => {
                    let name = sess.display_name.clone();
                    let until = sess.refresh_expires_at.replace('T', " ");
                    {
                        let a = self.acc_mut(slot);
                        a.signing_in = false;
                        a.prompt = None;
                        a.login_cancel = None;
                        a.session = Some(sess);
                    }
                    self.push_log(format!("[AUTH] {}: signed in as {name}.", slot.title()));
                    self.persist_refresh(slot);
                    if !until.is_empty()
                        && let Some(SavedLogin::Refresh { .. }) = self.storage.load_login(slot)
                    {
                        self.push_log(format!(
                                "[AUTH] {}: Epic keeps this sign-in until {} UTC, then you sign in again.",
                                slot.title(),
                                until.chars().take(16).collect::<String>()
                            ));
                    }
                    if self.same_account() {
                        self.push_log(format!(
                            "[WARN] {name} is signed in on both sides. Sign out of one and use your other account."
                        ));
                        self.set_toast("That's the same account on both sides");
                    }
                    self.load_files(slot, ctx);
                }
                Ev::LoginFailed(slot, msg) => {
                    self.push_log(format!("[AUTH] {}: {msg}", slot.title()));
                    let a = self.acc_mut(slot);
                    a.signing_in = false;
                    a.prompt = None;
                    a.login_cancel = None;
                    a.error = Some(msg);
                }
                Ev::Files {
                    slot,
                    result,
                    session,
                } => {
                    let a = self.acc_mut(slot);
                    a.loading = false;
                    let same = a
                        .session
                        .as_ref()
                        .is_some_and(|s| s.account_id == session.account_id);
                    if !same {
                        continue; // signed out or swapped meanwhile
                    }
                    a.session = Some(session);
                    self.persist_refresh(slot);
                    let a = self.acc_mut(slot);
                    match result {
                        Ok(files) => {
                            let n = files.len();
                            a.files = Some(files);
                            a.error = None;
                            let name = a.name().to_string();
                            self.push_log(format!(
                                "[CLOUD] {}: {n} cloud file(s) for {name}.",
                                slot.title()
                            ));
                        }
                        Err(e) => {
                            a.files = None;
                            a.error = Some(e.clone());
                            self.push_log(format!(
                                "[CLOUD] {}: could not list cloud files: {e}",
                                slot.title()
                            ));
                        }
                    }
                }
                Ev::PresetFetched {
                    slot,
                    purpose,
                    result,
                    session,
                } => {
                    let a = self.acc_mut(slot);
                    let home = matches!(purpose, Fetch::Home);
                    if a.session
                        .as_ref()
                        .is_some_and(|s| s.account_id == session.account_id)
                    {
                        a.session = Some(session);
                        self.persist_refresh(slot);
                        if home {
                            self.on_home_fetched(slot, result);
                        } else {
                            self.on_preset_fetched(slot, purpose, result);
                        }
                    } else if home {
                        self.home.loading = None;
                    } else {
                        self.presets.busy = None;
                    }
                }
                Ev::ClosingGame(on) => {
                    if let Some(j) = &mut self.job {
                        j.closing_game = on;
                    }
                    self.game_checked = None;
                }
                Ev::Stage(s) => {
                    if let Some(j) = &mut self.job {
                        j.stage = s;
                    }
                }
                Ev::JobDone { result, sessions } => {
                    for (slot, sess) in sessions {
                        let a = self.acc_mut(slot);
                        if a.session
                            .as_ref()
                            .is_some_and(|s| s.account_id == sess.account_id)
                        {
                            a.session = Some(sess);
                        }
                        self.persist_refresh(slot);
                    }
                    let Some(job) = &mut self.job else { continue };
                    job.running = false;
                    let msg = match &result {
                        Ok(rep) if rep.already_identical => Ok(format!(
                            "{} already had exactly these settings. Nothing was changed.",
                            job.target_name
                        )),
                        Ok(rep) => Ok(match job.kind {
                            JobKind::Transfer => format!(
                                "Done. {} now has the copied {} ({}), verified byte for byte.",
                                job.target_name,
                                rep.filename,
                                fmt_size(rep.size as u64)
                            ),
                            JobKind::Restore => format!(
                                "Restored. {} has the backed-up {} again, verified byte for byte.",
                                job.target_name, rep.filename
                            ),
                            JobKind::Preset => format!(
                                "Done. {} now has preset \"{}\", verified byte for byte.",
                                job.target_name, job.detail
                            ),
                        }),
                        Err(e) => Err(e.clone()),
                    };
                    let kind = job.kind;
                    job.result = Some(msg.clone());
                    match msg {
                        Ok(m) => {
                            self.push_log(format!("[DONE] {m}"));
                            self.set_toast(match kind {
                                JobKind::Transfer => "Settings copied",
                                JobKind::Restore => "Backup restored",
                                JobKind::Preset => "Preset applied",
                            });
                        }
                        Err(e) => {
                            self.push_log(format!("[FAIL] {e}"));
                            self.show_log = true;
                        }
                    }
                    // Show the new upload times; a running comparison is now out of date.
                    for slot in Slot::BOTH {
                        self.load_files(slot, ctx);
                    }
                    self.reload_home();
                    if let Some(c) = self.presets.compare.as_ref().map(|c| c.slot) {
                        self.start_compare(Some(c), ctx);
                    }
                }
            }
        }
    }

    // ── Rendering: account cards ────────────────────────────────────

    fn render_card(&self, ui: &mut egui::Ui, slot: Slot, actions: &mut Vec<Action>) {
        let a = self.acc(slot);
        let ctx = ui.ctx().clone();
        let full = ui.available_rect_before_wrap();
        egui::Frame::new()
            .fill(BG_SURFACE)
            .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(egui::Margin::same(18))
            .show(ui, |ui| {
                ui.set_min_size(full.size() - Vec2::splat(36.0));
                ui.set_max_width(full.width() - 36.0);

                // Header
                ui.horizontal(|ui| {
                    ui.label(theme::sb(slot.title().to_uppercase(), 11.0).color(theme::TEXT_MUTED));
                    ui.label(
                        RichText::new(match slot {
                            Slot::Source => "copy settings from",
                            Slot::Target => "gets these settings",
                        })
                        .color(theme::TEXT_DIM)
                        .size(11.5),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if a.session.is_some() {
                            theme::tag_pill(
                                ui,
                                match slot {
                                    Slot::Source => "READ ONLY",
                                    Slot::Target => "OVERWRITTEN",
                                },
                                slot == Slot::Target,
                            );
                        }
                    });
                });
                ui.add_space(14.0);

                let state_key = (
                    a.session.as_ref().map(|s| s.account_id.clone()),
                    a.signing_in,
                    a.prompt.is_some(),
                );
                let fade = anim::ease_out_cubic(
                    (anim::since_change(&ctx, ui.id().with(("card_state", slot.key())), state_key)
                        / 0.3)
                        .min(1.0),
                );
                if fade < 1.0 {
                    ctx.request_repaint();
                }
                ui.set_opacity(fade);

                if let Some(sess) = &a.session {
                    self.render_signed_in(ui, slot, a, sess, actions);
                } else if let Some(p) = &a.prompt {
                    self.render_code_card(ui, slot, a, p, actions);
                } else if a.signing_in {
                    ui.add_space(60.0);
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
                } else {
                    self.render_signed_out(ui, slot, a, actions);
                }
            });
    }

    fn render_signed_out(
        &self,
        ui: &mut egui::Ui,
        slot: Slot,
        a: &Account,
        actions: &mut Vec<Action>,
    ) {
        let other_signed_in = self.acc(slot.other()).session.is_some();
        ui.add_space((ui.available_height() * 0.18).max(10.0));
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
            let p = ui.painter();
            p.circle_stroke(r.center(), 26.0, Stroke::new(1.0_f32, theme::BORDER_DEFAULT));
            p.circle_filled(r.center() + Vec2::new(0.0, -6.0), 6.5, theme::TEXT_MUTED);
            p.rect_filled(
                Rect::from_center_size(r.center() + Vec2::new(0.0, 9.0), Vec2::new(20.0, 9.0)),
                CornerRadius {
                    nw: 6,
                    ne: 6,
                    sw: 2,
                    se: 2,
                },
                theme::TEXT_MUTED,
            );
            ui.add_space(12.0);
            ui.label(
                theme::sb(
                    match slot {
                        Slot::Source => "Account to copy from",
                        Slot::Target => "Account to copy to",
                    },
                    16.0,
                )
                .color(theme::TEXT_WHITE),
            );
            ui.add_space(2.0);
            let hint = match (slot, other_signed_in) {
                (Slot::Target, true) | (Slot::Source, true) => {
                    "Sign in with your other account. Epic will ask you to log in again, so use the second account there."
                }
                (Slot::Source, false) => "The account whose keybinds, sensitivity and HUD you want to keep.",
                (Slot::Target, false) => "The account that should get them. Its current settings are backed up first.",
            };
            ui.add_sized(
                Vec2::new(ui.available_width().min(300.0), 34.0),
                egui::Label::new(RichText::new(hint).color(theme::TEXT_MUTED).size(12.0)).wrap(),
            );
            ui.add_space(12.0);
            if theme::inverted_button(ui, "Sign in with Epic", !self.job_running()).clicked() {
                actions.push(Action::Login(slot));
            }
            if let Some(err) = &a.error {
                ui.add_space(10.0);
                ui.add_sized(
                    Vec2::new(ui.available_width().min(320.0), 30.0),
                    egui::Label::new(RichText::new(err).color(theme::TEXT_SECONDARY).size(11.5))
                        .wrap(),
                );
            }
        });
    }

    fn render_code_card(
        &self,
        ui: &mut egui::Ui,
        slot: Slot,
        a: &Account,
        p: &DeviceAuthPrompt,
        actions: &mut Vec<Action>,
    ) {
        ui.add_space((ui.available_height() * 0.12).max(8.0));
        ui.vertical_centered(|ui| {
            ui.label(theme::sb("Confirm this code on Epic's page", 15.0).color(theme::TEXT_WHITE));
            ui.add_space(4.0);
            ui.label(
                RichText::new(if self.page == Page::Transfer {
                    format!(
                        "Log in with the account you want as {}.",
                        slot.title().to_lowercase()
                    )
                } else {
                    "Log in with the Epic account you play Fortnite on.".to_string()
                })
                .color(theme::TEXT_MUTED)
                .size(12.0),
            );
            ui.add_space(14.0);
            egui::Frame::new()
                .fill(BG_OBSIDIAN)
                .stroke(Stroke::new(1.0_f32, theme::BORDER_DEFAULT))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::symmetric(22, 12))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(&p.user_code)
                            .monospace()
                            .size(26.0)
                            .color(theme::TEXT_WHITE),
                    );
                });
            ui.add_space(10.0);
            ui.label(
                RichText::new(&a.login_status)
                    .color(theme::TEXT_SECONDARY)
                    .size(11.5),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let w = 230.0;
                ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                if theme::outline_button(ui, "Open page again  ↗", true).clicked() {
                    actions.push(Action::ReopenPage(slot));
                }
                if theme::ghost_button(ui, "Cancel").clicked() {
                    actions.push(Action::CancelLogin(slot));
                }
            });
        });
    }

    fn render_signed_in(
        &self,
        ui: &mut egui::Ui,
        slot: Slot,
        a: &Account,
        sess: &AuthSession,
        actions: &mut Vec<Action>,
    ) {
        let can_act = !a.busy() && !self.job_running();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(
                    egui::Label::new(theme::sb(&sess.display_name, 19.0).color(theme::TEXT_WHITE))
                        .truncate(),
                );
                ui.label(
                    RichText::new(format!("ID {}", short_id(&sess.account_id)))
                        .monospace()
                        .size(11.0)
                        .color(theme::TEXT_DIM),
                )
                .on_hover_text(&sess.account_id);
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if theme::ghost_button(ui, "Sign out").clicked() && can_act {
                    actions.push(Action::SignOut(slot));
                }
                if theme::ghost_button(ui, "Refresh").clicked() && can_act {
                    actions.push(Action::Refresh(slot));
                }
            });
        });

        if slot == Slot::Target && self.same_account() {
            ui.add_space(10.0);
            egui::Frame::new()
                .fill(theme::INVERTED_BG)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        theme::sb(
                            "Same account as Source. Sign out and sign in with your other account.",
                            12.0,
                        )
                        .color(theme::INVERTED_FG),
                    );
                });
        }

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.label(theme::sb("CLOUD FILES", 10.5).color(theme::TEXT_MUTED));
            if let Some(f) = &a.files {
                ui.label(
                    RichText::new(f.len().to_string())
                        .monospace()
                        .size(11.0)
                        .color(theme::TEXT_DIM),
                );
            }
        });
        ui.add_space(6.0);

        let list_h = (ui.available_height() - 44.0).max(80.0);
        egui::Frame::new()
            .fill(BG_OBSIDIAN)
            .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::same(4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(list_h);
                if a.loading && a.files.is_none() {
                    ui.add_space(list_h / 2.0 - 20.0);
                    ui.vertical_centered(|ui| {
                        theme::paint_spinner(ui, 20.0);
                        ui.label(
                            RichText::new("Loading cloud files…")
                                .color(theme::TEXT_MUTED)
                                .size(12.0),
                        );
                    });
                    return;
                }
                let Some(files) = &a.files else {
                    ui.add_space(list_h / 2.0 - 26.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(a.error.as_deref().unwrap_or("Cloud files not loaded."))
                                .color(theme::TEXT_SECONDARY)
                                .size(12.0),
                        );
                        ui.add_space(6.0);
                        if theme::outline_button(ui, "Retry", can_act).clicked() {
                            actions.push(Action::Refresh(slot));
                        }
                    });
                    return;
                };
                egui::ScrollArea::vertical()
                    .id_salt(("files", slot.key()))
                    .max_height(list_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let selected_present = find_cloud_file(files, &self.file_name).is_some();
                        if files.is_empty() {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(
                                    "  No files in this account's Fortnite cloud storage.",
                                )
                                .color(theme::TEXT_MUTED)
                                .size(12.0),
                            );
                        }
                        for f in files {
                            let selected = f.filename.eq_ignore_ascii_case(&self.file_name);
                            if self.file_row(ui, slot, f, selected, can_act) && slot == Slot::Source
                            {
                                actions.push(Action::PickFile(f.filename.clone()));
                            }
                        }
                        if slot == Slot::Target && !selected_present {
                            self.missing_row(ui);
                        }
                    });
            });

        ui.add_space(8.0);
        let note = match slot {
            Slot::Source => format!(
                "Pick a file. {} = PC keybinds, sensitivity, HUD, options.",
                fst::epic_api::CLIENT_SETTINGS_FILE
            ),
            Slot::Target => {
                if a.files
                    .as_deref()
                    .and_then(|f| find_cloud_file(f, &self.file_name))
                    .is_some()
                {
                    format!("{} will be backed up, then replaced.", self.file_name)
                } else {
                    format!(
                        "{} doesn't exist here yet; it will be created.",
                        self.file_name
                    )
                }
            }
        };
        ui.add(egui::Label::new(RichText::new(note).color(theme::TEXT_DIM).size(11.5)).truncate());
    }

    /// One cloud file. Returns `true` when clicked.
    fn file_row(
        &self,
        ui: &mut egui::Ui,
        slot: Slot,
        f: &CloudFile,
        selected: bool,
        enabled: bool,
    ) -> bool {
        let w = ui.available_width();
        let sense = if slot == Slot::Source && enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 38.0), sense);
        let ctx = ui.ctx();
        let hov = ctx.animate_bool_with_time(
            resp.id.with("hov"),
            resp.hovered() && slot == Slot::Source,
            0.12,
        );
        let sel = ctx.animate_bool_with_time(resp.id.with("sel"), selected, 0.18);
        let p = ui.painter();
        let bg = anim::lerp_color(
            anim::lerp_color(Color32::TRANSPARENT, theme::BG_HOVER, hov),
            BG_ELEVATED,
            sel,
        );
        p.rect_filled(rect, CornerRadius::same(7), bg);
        if sel > 0.0 {
            p.rect_stroke(
                rect,
                CornerRadius::same(7),
                Stroke::new(1.0_f32, theme::BORDER_STRONG.gamma_multiply(sel)),
                StrokeKind::Inside,
            );
        }
        let cy = rect.center().y;
        let mut x = rect.left() + 14.0;
        if slot == Slot::Source {
            // Radio dot.
            let c = Pos2::new(x + 6.0, cy);
            p.circle_stroke(
                c,
                6.5,
                Stroke::new(
                    1.2_f32,
                    anim::lerp_color(theme::BORDER_STRONG, theme::TEXT_WHITE, sel),
                ),
            );
            if sel > 0.0 {
                p.circle_filled(c, 3.4 * anim::ease_out_back(sel), theme::TEXT_WHITE);
            }
            x += 22.0;
        } else {
            // File glyph.
            let r = Rect::from_min_size(Pos2::new(x, cy - 7.0), Vec2::new(11.0, 14.0));
            p.rect_stroke(
                r,
                CornerRadius::same(2),
                Stroke::new(1.1_f32, theme::TEXT_MUTED),
                StrokeKind::Inside,
            );
            x += 22.0;
        }
        let name_col = if selected {
            theme::TEXT_WHITE
        } else {
            theme::TEXT_PRIMARY
        };
        let font = if selected {
            egui::FontId::new(13.0, egui::FontFamily::Name("semibold".into()))
        } else {
            egui::FontId::proportional(13.0)
        };
        let date: String = f.uploaded_short().chars().take(10).collect();
        let right_text = format!("{}   {date}", fmt_size(f.length));
        let rg = p.layout_no_wrap(right_text, egui::FontId::monospace(11.0), theme::TEXT_MUTED);
        let right_w = rg.size().x;
        let mut tag_w = 0.0;
        if slot == Slot::Target && selected {
            tag_w = 92.0;
        }
        let name_max = (rect.right() - 14.0 - right_w - 14.0 - tag_w - x).max(30.0);
        let ng = elided(p, &f.filename, font, name_col, name_max);
        p.galley(Pos2::new(x, cy - ng.size().y / 2.0), ng.clone(), name_col);
        if tag_w > 0.0 {
            let tr = Rect::from_min_size(
                Pos2::new(x + ng.size().x + 8.0, cy - 8.5),
                Vec2::new(70.0, 17.0),
            );
            p.rect_filled(tr, CornerRadius::same(4), theme::INVERTED_BG);
            p.text(
                tr.center(),
                egui::Align2::CENTER_CENTER,
                "REPLACED",
                egui::FontId::new(9.5, egui::FontFamily::Name("semibold".into())),
                theme::INVERTED_FG,
            );
        }
        p.galley(
            Pos2::new(rect.right() - 14.0 - right_w, cy - rg.size().y / 2.0),
            rg,
            theme::TEXT_MUTED,
        );
        let resp = resp.on_hover_text(format!(
            "{}\n{} bytes · uploaded {}\nsha256 {}",
            f.unique_filename,
            f.length,
            if f.uploaded.is_empty() {
                "?"
            } else {
                &f.uploaded
            },
            if f.hash256.is_empty() {
                "?"
            } else {
                &f.hash256
            }
        ));
        resp.clicked()
    }

    fn missing_row(&self, ui: &mut egui::Ui) {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
        let p = ui.painter();
        // Dashed outline: "this file will appear here".
        let r = rect.shrink(1.0);
        let dash = |a: Pos2, b: Pos2| {
            p.add(egui::Shape::dashed_line(
                &[a, b],
                Stroke::new(1.0_f32, theme::BORDER_STRONG),
                4.0,
                3.0,
            ));
        };
        dash(r.left_top(), r.right_top());
        dash(r.right_top(), r.right_bottom());
        dash(r.right_bottom(), r.left_bottom());
        dash(r.left_bottom(), r.left_top());
        p.text(
            Pos2::new(rect.left() + 36.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            format!("{}  (will be created)", self.file_name),
            egui::FontId::proportional(12.5),
            theme::TEXT_MUTED,
        );
    }

    /// The arrow between the two cards; settings "flow" along it while a transfer runs.
    fn paint_bridge(&self, ui: &egui::Ui, rect: Rect) {
        let ctx = ui.ctx();
        let p = ui.painter();
        let c = rect.center();
        let running = self
            .job
            .as_ref()
            .is_some_and(|j| j.running && j.kind == JobKind::Transfer);
        let ready = self.transfer_blocker().is_none();
        let lit = anim::tween(
            ctx,
            egui::Id::new("bridge_lit"),
            if running || ready { 1.0 } else { 0.0 },
            0.35,
            anim::ease_out_cubic,
        );
        let line_col = anim::lerp_color(theme::BORDER_SUBTLE, theme::BORDER_STRONG, lit);
        p.line_segment(
            [Pos2::new(rect.left(), c.y), Pos2::new(rect.right(), c.y)],
            Stroke::new(1.0_f32, line_col),
        );
        if running {
            let t = ui.input(|i| i.time) as f32;
            for k in 0..4 {
                let ph = (t * 0.9 + k as f32 * 0.25).fract();
                let x = anim::lerp(rect.left(), rect.right(), ph);
                let a = (ph * (1.0 - ph) * 4.0).min(1.0);
                p.circle_filled(
                    Pos2::new(x, c.y),
                    2.4,
                    Color32::from_white_alpha((230.0 * a) as u8),
                );
            }
            ctx.request_repaint();
        }
        let r = 17.0;
        p.circle(
            c,
            r,
            anim::lerp_color(BG_SURFACE, theme::INVERTED_BG, lit),
            Stroke::new(
                1.0_f32,
                anim::lerp_color(theme::BORDER_DEFAULT, theme::INVERTED_BG, lit),
            ),
        );
        let fg = anim::lerp_color(theme::TEXT_MUTED, theme::INVERTED_FG, lit);
        let s = Stroke::new(1.8_f32, fg);
        p.line_segment([c + Vec2::new(-6.0, 0.0), c + Vec2::new(5.5, 0.0)], s);
        p.line_segment([c + Vec2::new(1.5, -4.5), c + Vec2::new(6.0, 0.0)], s);
        p.line_segment([c + Vec2::new(1.5, 4.5), c + Vec2::new(6.0, 0.0)], s);
    }

    // ── Rendering: bottom dock ──────────────────────────────────────

    fn render_stepper(&self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let (cur, running, failed) = match &self.job {
            Some(j) => (
                Some(j.stage.index()),
                j.running,
                matches!(j.result, Some(Err(_))),
            ),
            None => (None, false, false),
        };
        let done_all = matches!(
            self.job.as_ref().and_then(|j| j.result.as_ref()),
            Some(Ok(_))
        );
        let step_w = 96.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(step_w * 4.0, 40.0), Sense::hover());
        let p = ui.painter();
        let y = rect.top() + 12.0;
        let prog = anim::tween(
            &ctx,
            egui::Id::new("stepper_prog"),
            if done_all {
                3.0
            } else {
                cur.unwrap_or(0) as f32
            },
            0.35,
            anim::ease_out_cubic,
        );
        let x_of = |i: f32| rect.left() + step_w * (i + 0.5);
        p.line_segment(
            [Pos2::new(x_of(0.0), y), Pos2::new(x_of(3.0), y)],
            Stroke::new(1.0_f32, theme::BORDER_DEFAULT),
        );
        if cur.is_some() {
            p.line_segment(
                [Pos2::new(x_of(0.0), y), Pos2::new(x_of(prog), y)],
                Stroke::new(1.5_f32, theme::TEXT_WHITE),
            );
        }
        for st in Stage::ALL {
            let i = st.index();
            let c = Pos2::new(x_of(i as f32), y);
            let is_done = done_all || cur.is_some_and(|k| i < k);
            let is_active = cur == Some(i) && !done_all;
            let is_failed = is_active && failed;
            let r = 10.0;
            if is_done {
                p.circle_filled(c, r, theme::INVERTED_BG);
                paint_check(p, c, 12.0, theme::INVERTED_FG);
            } else if is_failed {
                p.circle(c, r, BG_OBSIDIAN, Stroke::new(1.5_f32, theme::TEXT_WHITE));
                let s = Stroke::new(1.6_f32, theme::TEXT_WHITE);
                p.line_segment([c + Vec2::splat(-3.5), c + Vec2::splat(3.5)], s);
                p.line_segment([c + Vec2::new(3.5, -3.5), c + Vec2::new(-3.5, 3.5)], s);
            } else if is_active && running {
                p.circle(
                    c,
                    r,
                    BG_OBSIDIAN,
                    Stroke::new(1.0_f32, theme::BORDER_DEFAULT),
                );
                let t = ui.input(|i| i.time) as f32 * 5.0;
                let pts: Vec<Pos2> = (0..=16)
                    .map(|k| c + Vec2::angled(t + k as f32 / 16.0 * 2.2) * r)
                    .collect();
                p.add(egui::Shape::line(
                    pts,
                    Stroke::new(1.6_f32, theme::TEXT_WHITE),
                ));
                p.circle_filled(c, 2.6, theme::TEXT_WHITE);
                ctx.request_repaint();
            } else {
                p.circle(
                    c,
                    r,
                    BG_OBSIDIAN,
                    Stroke::new(1.0_f32, theme::BORDER_DEFAULT),
                );
                p.text(
                    c,
                    egui::Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    egui::FontId::monospace(10.5),
                    theme::TEXT_DIM,
                );
            }
            let lab_col = if is_done || is_active {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_MUTED
            };
            p.text(
                Pos2::new(c.x, rect.bottom() - 2.0),
                egui::Align2::CENTER_BOTTOM,
                st.label(),
                egui::FontId::proportional(11.5),
                lab_col,
            );
        }
    }

    fn status_line(&self) -> (String, bool) {
        if let Some(j) = &self.job {
            if j.running && j.closing_game {
                return ("Closing Fortnite on this PC…".to_string(), false);
            }
            if j.running {
                let what = match (j.kind, j.stage) {
                    (JobKind::Transfer, Stage::Download) => format!(
                        "Downloading {}'s {}…",
                        self.acc(Slot::Source).name(),
                        self.file_name
                    ),
                    (JobKind::Restore, Stage::Download) => "Reading the backup…".to_string(),
                    (JobKind::Preset, Stage::Download) => {
                        format!("Reading preset \"{}\"…", j.detail)
                    }
                    (_, Stage::Backup) => format!("Backing up {}'s current file…", j.target_name),
                    (_, Stage::Upload) => format!("Uploading to {}…", j.target_name),
                    (_, Stage::Verify) => "Downloading it again to verify…".to_string(),
                };
                return (what, false);
            }
            match &j.result {
                Some(Ok(m)) => return (m.clone(), false),
                Some(Err(e)) => return (e.clone(), true),
                None => {}
            }
        }
        if self.page == Page::Presets {
            return (self.presets_status(), false);
        }
        if self.page == Page::Home {
            return (self.home_status(), false);
        }
        match self.transfer_blocker() {
            Some(b) => (b, false),
            None if !self.game_running.is_empty() => (
                format!(
                    "Ready: {} → {}. Fortnite is running on this PC; it will be closed before the copy.",
                    self.acc(Slot::Source).name(),
                    self.acc(Slot::Target).name(),
                ),
                false,
            ),
            None => (
                format!(
                    "Ready: {} → {}. Close Fortnite on {} before you copy.",
                    self.acc(Slot::Source).name(),
                    self.acc(Slot::Target).name(),
                    self.acc(Slot::Target).name()
                ),
                false,
            ),
        }
    }

    fn render_dock(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        theme::surface_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                self.render_stepper(ui);
                if self.page == Page::Presets {
                    self.presets_dock_row(ui, actions);
                    return;
                }
                if self.page == Page::Home {
                    self.home_dock_row(ui, actions);
                    return;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let ready = self.transfer_blocker().is_none();
                    let label = if ready {
                        format!("Copy to {}  →", self.acc(Slot::Target).name())
                    } else {
                        "Copy settings  →".to_string()
                    };
                    if theme::inverted_button(ui, label, ready).clicked() {
                        actions.push(Action::AskTransfer);
                    }
                    if theme::outline_button(ui, "⇄  Swap", !self.any_busy())
                        .on_hover_text("Make the target the source and the other way round")
                        .clicked()
                    {
                        actions.push(Action::Swap);
                    }
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let (text, err) = self.status_line();
                if err {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 7.0, theme::INVERTED_BG);
                    ui.painter().text(
                        r.center(),
                        egui::Align2::CENTER_CENTER,
                        "!",
                        egui::FontId::new(11.0, egui::FontFamily::Name("semibold".into())),
                        theme::INVERTED_FG,
                    );
                }
                let rt = if err {
                    theme::sb(&text, 12.5).color(theme::TEXT_WHITE)
                } else {
                    RichText::new(&text).color(theme::TEXT_SECONDARY).size(12.5)
                };
                let right_w = 150.0;
                ui.allocate_ui_with_layout(
                    Vec2::new((ui.available_width() - right_w).max(100.0), 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(egui::Label::new(rt).truncate()).on_hover_text(&text);
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.show_log && theme::ghost_button(ui, "Copy log").clicked() {
                        actions.push(Action::CopyLog);
                    }
                    if theme::ghost_button(
                        ui,
                        if self.show_log {
                            "Hide log"
                        } else {
                            "Show log"
                        },
                    )
                    .clicked()
                    {
                        actions.push(Action::ToggleLog);
                    }
                });
            });

            let open = anim::tween(
                ui.ctx(),
                egui::Id::new("log_open"),
                if self.show_log { 1.0 } else { 0.0 },
                0.25,
                anim::ease_out_cubic,
            );
            if open > 0.01 {
                let h = 130.0 * open;
                ui.add_space(8.0 * open);
                egui::Frame::new()
                    .fill(BG_OBSIDIAN)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(h - 12.0);
                        ui.set_opacity(open);
                        egui::ScrollArea::vertical()
                            .id_salt("log_scroll")
                            .stick_to_bottom(true)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for line in &self.logs {
                                    ui.label(
                                        RichText::new(line)
                                            .monospace()
                                            .size(11.0)
                                            .color(theme::TEXT_SECONDARY),
                                    );
                                }
                            });
                    });
            }
        });
    }

    // ── Modals ──────────────────────────────────────────────────────

    /// Backdrop + centered dialog. Returns `true` when the backdrop was clicked.
    fn modal(
        ctx: &egui::Context,
        id: &str,
        t: f32,
        closing: bool,
        width: f32,
        add: impl FnOnce(&mut egui::Ui),
    ) -> bool {
        let screen = ctx.screen_rect();
        let mut backdrop_clicked = false;
        egui::Area::new(egui::Id::new((id, "backdrop")))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let resp = ui.allocate_rect(screen, Sense::click());
                ui.painter().rect_filled(
                    screen,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha((200.0 * t) as u8),
                );
                backdrop_clicked = resp.clicked() && !closing;
            });
        egui::Area::new(egui::Id::new((id, "window")))
            .order(egui::Order::Tooltip)
            .anchor(
                egui::Align2::CENTER_CENTER,
                Vec2::new(0.0, 18.0 * (1.0 - t)),
            )
            .interactable(!closing)
            .show(ctx, |ui| {
                ui.set_opacity(t);
                egui::Frame::new()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER_DEFAULT))
                    .corner_radius(CornerRadius::same(14))
                    .shadow(ctx.style().visuals.window_shadow)
                    .inner_margin(egui::Margin::same(22))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        add(ui);
                    });
            });
        backdrop_clicked
    }

    fn kv_row(ui: &mut egui::Ui, k: &str, v: &str, sub: Option<&str>) {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(72.0, 18.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(72.0);
                    ui.label(RichText::new(k).color(theme::TEXT_MUTED).size(12.0));
                },
            );
            ui.add(egui::Label::new(theme::sb(v, 12.5).color(theme::TEXT_WHITE)).truncate());
            if let Some(s) = sub {
                ui.add(
                    egui::Label::new(RichText::new(s).color(theme::TEXT_DIM).size(11.5)).truncate(),
                );
            }
        });
    }

    fn render_confirm(&mut self, ctx: &egui::Context) {
        let Some(mut confirm) = self.confirm.take() else {
            return;
        };
        let closing = confirm.closing.is_some();
        let t = anim::tween_from(
            ctx,
            egui::Id::new("confirm_t"),
            0.0,
            if closing { 0.0 } else { 1.0 },
            if closing { 0.16 } else { 0.28 },
            anim::ease_out_cubic,
        );
        if closing && t <= 0.01 {
            if confirm.closing == Some(true) {
                self.start_job(confirm.kind, ctx);
            }
            return;
        }

        let mut cancel = false;
        let mut proceed = false;
        let target_slot = match &confirm.kind {
            ConfirmKind::Transfer { .. } => Slot::Target,
            ConfirmKind::Restore { slot, .. } | ConfirmKind::ApplyPreset { slot, .. } => *slot,
        };
        let target = self.acc(target_slot).session.clone();
        let source = self.acc(Slot::Source).session.clone();
        let target_name = target
            .as_ref()
            .map(|s| s.display_name.clone())
            .unwrap_or_default();
        let target_files = self.acc(target_slot).files.clone().unwrap_or_default();
        let game_here = !self.game_running.is_empty();
        let backups_dir = if self.preview_mode {
            r"…\FortniteSettingsTransfer\backups".to_string()
        } else {
            self.storage.backups_dir.display().to_string()
        };

        let backdrop = Self::modal(ctx, "confirm", t, closing, 440.0, |ui| {
            match &confirm.kind {
                ConfirmKind::Transfer { file, replaced } => {
                    ui.label(
                        theme::sb(format!("Overwrite {target_name}'s settings?"), 17.0)
                            .color(theme::TEXT_WHITE),
                    );
                    ui.add_space(2.0);
                    ui.label(mixed(
                        &[
                            "The whole ",
                            &file.filename,
                            " from ",
                            source.as_ref().map(|s| s.display_name.as_str()).unwrap_or(""),
                            " replaces the one on ",
                            &target_name,
                            ". Keybinds, sensitivity, HUD and other in-game options on the target change to match the source.",
                        ],
                        13.0,
                        theme::TEXT_SECONDARY,
                        theme::TEXT_WHITE,
                    ));
                    ui.add_space(12.0);
                    egui::Frame::new()
                        .fill(BG_OBSIDIAN)
                        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 6.0;
                            if let Some(s) = &source {
                                Self::kv_row(
                                    ui,
                                    "From",
                                    &s.display_name,
                                    Some(&short_id(&s.account_id)),
                                );
                            }
                            if let Some(s) = &target {
                                Self::kv_row(
                                    ui,
                                    "To",
                                    &s.display_name,
                                    Some(&short_id(&s.account_id)),
                                );
                            }
                            Self::kv_row(
                                ui,
                                "New file",
                                &fmt_size(file.length),
                                Some(&format!("uploaded {}", file.uploaded_short())),
                            );
                            match replaced {
                                Some(r) => Self::kv_row(
                                    ui,
                                    "Replaces",
                                    &fmt_size(r.length),
                                    Some(&format!("uploaded {}", r.uploaded_short())),
                                ),
                                None => Self::kv_row(
                                    ui,
                                    "Replaces",
                                    "nothing",
                                    Some("target has no such file yet"),
                                ),
                            }
                            Self::kv_row(
                                ui,
                                "Backup",
                                "backups/",
                                Some("target's file is saved first"),
                            );
                        });
                }
                ConfirmKind::Restore { entry, .. } => {
                    ui.label(
                        theme::sb(format!("Restore a backup to {target_name}?"), 17.0)
                            .color(theme::TEXT_WHITE),
                    );
                    ui.add_space(2.0);
                    let current = find_cloud_file(&target_files, &entry.meta.filename);
                    ui.label(mixed(
                        &[
                            "Uploads the backed-up ",
                            &entry.meta.filename,
                            " to ",
                            &target_name,
                            ", replacing what is there now. The current file is backed up first, so this can be undone too.",
                        ],
                        13.0,
                        theme::TEXT_SECONDARY,
                        theme::TEXT_WHITE,
                    ));
                    ui.add_space(12.0);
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
                                "Backup",
                                &entry.meta.created_at.replace('T', " "),
                                Some(entry.meta.reason.label()),
                            );
                            Self::kv_row(
                                ui,
                                "Account",
                                &entry.meta.display_name,
                                Some(&short_id(&entry.meta.account_id)),
                            );
                            Self::kv_row(
                                ui,
                                "File",
                                &entry.meta.filename,
                                Some(&fmt_size(entry.meta.size)),
                            );
                            match current {
                                Some(r) => Self::kv_row(
                                    ui,
                                    "Replaces",
                                    &fmt_size(r.length),
                                    Some(&format!("uploaded {}", r.uploaded_short())),
                                ),
                                None => Self::kv_row(
                                    ui,
                                    "Replaces",
                                    "nothing",
                                    Some("the account has no such file"),
                                ),
                            }
                        });
                }
                ConfirmKind::ApplyPreset { preset, slot } => {
                    self.apply_confirm_body(ui, preset, *slot);
                }
            }
            ui.add_space(12.0);
            if game_here {
                egui::Frame::new()
                    .fill(theme::INVERTED_BG)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(
                            theme::sb("Fortnite is running on this PC", 13.0)
                                .color(theme::INVERTED_FG),
                        );
                        ui.label(
                            RichText::new(
                                "It will be force-closed before anything is written, so it can't upload its own settings over the copy. A match in progress will be lost.",
                            )
                            .color(theme::INVERTED_FG)
                            .size(12.0),
                        );
                    });
                ui.add_space(10.0);
            }
            ui.horizontal(|ui| {
                theme::mono_checkbox(ui, &mut confirm.game_closed, !closing);
                let resp = ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "Fortnite is closed on {target_name} on other devices too (console, phone, another PC). This PC is handled automatically."
                        ))
                        .color(theme::TEXT_PRIMARY)
                        .size(12.5),
                    )
                    .wrap()
                    .sense(Sense::click()),
                );
                if resp.clicked() && !closing {
                    confirm.game_closed = !confirm.game_closed;
                }
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("Backups folder: {backups_dir}"))
                    .color(theme::TEXT_DIM)
                    .size(11.0),
            );
            ui.add_space(14.0);
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), theme::CONTROL_H),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let ok = match &confirm.kind {
                        ConfirmKind::Transfer { .. } => "Back up & overwrite",
                        ConfirmKind::Restore { .. } => "Back up & restore",
                        ConfirmKind::ApplyPreset { .. } => "Back up & apply",
                    };
                    if theme::inverted_button(ui, ok, confirm.game_closed).clicked() {
                        proceed = true;
                    }
                    if theme::outline_button(ui, "Cancel", true).clicked() {
                        cancel = true;
                    }
                },
            );
        });
        if !closing {
            if backdrop || cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                confirm.closing = Some(false);
            } else if proceed && confirm.game_closed {
                confirm.closing = Some(true);
            }
        }
        self.confirm = Some(confirm);
    }

    fn render_restore(&mut self, ctx: &egui::Context) {
        let Some(mut dlg) = self.restore.take() else {
            return;
        };
        let closing = dlg.closing.is_some();
        let t = anim::tween_from(
            ctx,
            egui::Id::new("restore_t"),
            0.0,
            if closing { 0.0 } else { 1.0 },
            if closing { 0.14 } else { 0.28 },
            anim::ease_out_cubic,
        );
        if closing && t <= 0.01 {
            if dlg.closing == Some(true)
                && let Some(entry) = dlg.chosen.and_then(|i| dlg.backups.get(i)).cloned()
                && let Some(slot) = self.slot_of(&entry.meta.account_id)
            {
                self.confirm = Some(Confirm {
                    kind: ConfirmKind::Restore { entry, slot },
                    closing: None,
                    game_closed: false,
                });
            }
            return;
        }

        let mut cancel = false;
        let mut next = false;
        let mut open_folder = false;
        let owners: Vec<Option<Slot>> = dlg
            .backups
            .iter()
            .map(|b| self.slot_of(&b.meta.account_id))
            .collect();
        let same_now: Vec<bool> = dlg
            .backups
            .iter()
            .map(|b| {
                dlg.current
                    .as_ref()
                    .is_some_and(|(id, sha)| *id == b.meta.account_id && *sha == b.meta.sha256)
            })
            .collect();
        let one = dlg.account.clone();

        let backdrop = Self::modal(ctx, "restore", t, closing, 560.0, |ui| {
            ui.label(
                theme::sb(
                    if one.is_some() {
                        "Restore a copy"
                    } else {
                        "Restore a backup"
                    },
                    17.0,
                )
                .color(theme::TEXT_WHITE),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new(match &one {
                    Some((_, name)) => format!(
                        "Copies of {name}'s settings kept on this PC, newest first. \
                         Pick the one from before the reset or change you want to undo."
                    ),
                    None => "Copies kept on this PC, newest first: taken when settings change and before \
                             every overwrite. You can only restore to an account that is signed in here."
                        .to_string(),
                })
                .color(theme::TEXT_SECONDARY)
                .size(12.5),
            );
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(BG_OBSIDIAN)
                .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::same(4))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt("restore_list")
                        .min_scrolled_height(220.0)
                        .max_height(260.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            if dlg.backups.is_empty() {
                                ui.add_space(20.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new(
                                            "No copies yet. One is kept when you sign in, and before every overwrite.",
                                        )
                                        .color(theme::TEXT_MUTED)
                                        .size(12.5),
                                    );
                                });
                                ui.add_space(20.0);
                            }
                            for (i, b) in dlg.backups.iter().enumerate() {
                                let owner = owners[i];
                                let enabled = owner.is_some() && !same_now[i] && !closing;
                                let selected = dlg.chosen == Some(i);
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 44.0),
                                    if enabled {
                                        Sense::click()
                                    } else {
                                        Sense::hover()
                                    },
                                );
                                let hov = ui.ctx().animate_bool_with_time(
                                    resp.id.with("hov"),
                                    resp.hovered() && enabled,
                                    0.12,
                                );
                                let sel = ui.ctx().animate_bool_with_time(
                                    resp.id.with("sel"),
                                    selected,
                                    0.16,
                                );
                                let p = ui.painter();
                                p.rect_filled(
                                    rect,
                                    CornerRadius::same(7),
                                    anim::lerp_color(
                                        anim::lerp_color(
                                            Color32::TRANSPARENT,
                                            theme::BG_HOVER,
                                            hov,
                                        ),
                                        BG_ELEVATED,
                                        sel,
                                    ),
                                );
                                if sel > 0.0 {
                                    p.rect_stroke(
                                        rect,
                                        CornerRadius::same(7),
                                        Stroke::new(
                                            1.0_f32,
                                            theme::BORDER_STRONG.gamma_multiply(sel),
                                        ),
                                        StrokeKind::Inside,
                                    );
                                }
                                let a = if enabled { 1.0 } else { 0.45 };
                                let c = Pos2::new(rect.left() + 20.0, rect.center().y);
                                p.circle_stroke(
                                    c,
                                    6.5,
                                    Stroke::new(
                                        1.2_f32,
                                        anim::lerp_color(
                                            theme::BORDER_STRONG,
                                            theme::TEXT_WHITE,
                                            sel,
                                        )
                                        .gamma_multiply(a),
                                    ),
                                );
                                if sel > 0.0 {
                                    p.circle_filled(
                                        c,
                                        3.4 * anim::ease_out_back(sel),
                                        theme::TEXT_WHITE,
                                    );
                                }
                                let x = rect.left() + 38.0;
                                let date = presets_page::short_date(&b.meta.created_at);
                                p.text(
                                    Pos2::new(x, rect.top() + 8.0),
                                    egui::Align2::LEFT_TOP,
                                    if one.is_some() {
                                        date.clone()
                                    } else {
                                        format!("{}  ·  {}", b.meta.display_name, b.meta.filename)
                                    },
                                    egui::FontId::new(
                                        13.0,
                                        egui::FontFamily::Name("semibold".into()),
                                    ),
                                    theme::TEXT_WHITE.gamma_multiply(a),
                                );
                                let who = if same_now[i] {
                                    "same as the settings now"
                                } else if owner.is_some() {
                                    "signed in here"
                                } else {
                                    "not signed in here"
                                };
                                p.text(
                                    Pos2::new(x, rect.bottom() - 8.0),
                                    egui::Align2::LEFT_BOTTOM,
                                    if one.is_some() {
                                        format!(
                                            "{}  ·  {}  ·  {}{}",
                                            b.meta.reason.label(),
                                            b.meta.filename,
                                            fmt_size(b.meta.size),
                                            if same_now[i] {
                                                "  ·  same as your settings now"
                                            } else {
                                                ""
                                            }
                                        )
                                    } else {
                                        format!(
                                            "{}  ·  {}  ·  {}  ·  {}",
                                            date,
                                            b.meta.reason.label(),
                                            fmt_size(b.meta.size),
                                            who
                                        )
                                    },
                                    egui::FontId::proportional(11.5),
                                    theme::TEXT_MUTED.gamma_multiply(a),
                                );
                                if resp.clicked() && enabled {
                                    dlg.chosen = Some(i);
                                }
                            }
                        });
                });
            ui.add_space(14.0);
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), theme::CONTROL_H),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if theme::inverted_button(ui, "Restore…", dlg.chosen.is_some()).clicked() {
                        next = true;
                    }
                    if theme::outline_button(ui, "Cancel", true).clicked() {
                        cancel = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if theme::ghost_button(ui, "Open backups folder").clicked() {
                            open_folder = true;
                        }
                    });
                },
            );
        });
        if open_folder && let Err(e) = self.storage.open_backups_dir() {
            self.push_log(format!("[WARN] Could not open backups folder: {e}"));
        }
        if !closing {
            if backdrop || cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                dlg.closing = Some(false);
            } else if next && dlg.chosen.is_some() {
                dlg.closing = Some(true);
            }
        }
        self.restore = Some(dlg);
    }

    fn render_toast(&self, ctx: &egui::Context) {
        let Some((msg, exp)) = &self.toast_msg else {
            return;
        };
        let remaining = exp.saturating_duration_since(Instant::now()).as_secs_f32();
        let age = TOAST_SECS - remaining;
        let enter = anim::ease_out_back((age / 0.32).clamp(0.0, 1.0));
        let leave = anim::ease_in_cubic(1.0 - (remaining / 0.3).clamp(0.0, 1.0));
        let alpha = ((age / 0.18).clamp(0.0, 1.0) * (1.0 - leave)).clamp(0.0, 1.0);
        let dy = -14.0 * (1.0 - enter) - 8.0 * leave;
        ctx.request_repaint_after(Duration::from_millis(30));
        egui::Area::new(egui::Id::new("toast_area"))
            .order(egui::Order::Tooltip)
            .anchor(
                egui::Align2::CENTER_TOP,
                Vec2::new(0.0, theme::TITLEBAR_H + 12.0 + dy),
            )
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                egui::Frame::new()
                    .fill(theme::INVERTED_BG)
                    .corner_radius(CornerRadius::same(18))
                    .shadow(ctx.style().visuals.popup_shadow)
                    .inner_margin(egui::Margin::symmetric(16, 8))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(theme::sb(msg, 12.5).color(theme::INVERTED_FG))
                                .wrap_mode(egui::TextWrapMode::Extend),
                        );
                    });
            });
    }

    // ── Window motion ───────────────────────────────────────────────

    /// 0 → 1 as the intro reveals the main UI (1 immediately when motion is off).
    fn intro_progress(&self, ctx: &egui::Context) -> f32 {
        if !self.motion {
            return 1.0;
        }
        let t = (ctx.input(|i| i.time) - self.start_time.unwrap_or(0.0)) as f32;
        anim::ease_out_cubic(anim::phase(t, INTRO_FLY + 0.1, 0.5))
    }

    /// Intro: two tiles, settings flow from one into the other, they merge into the app mark,
    /// the wordmark types in and the mark flies to the title bar. The outro folds it away.
    fn render_intro_outro(&mut self, ctx: &egui::Context, now: f64) {
        if !self.motion {
            if self.closing_since.is_some() {
                self.close_done = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        let mut t = (now - self.start_time.unwrap_or(now)) as f32;

        // Click / key skips straight to the fly-in.
        if self.closing_since.is_none() && t < INTRO_FLY {
            let skip = ctx.input(|i| i.pointer.any_pressed() || !i.keys_down.is_empty());
            if skip && t > 0.15 {
                self.start_time = Some(now - INTRO_FLY as f64);
                t = INTRO_FLY;
            }
        }

        // Whole-window fade (layered alpha), dropped once fully opaque.
        if let Some(h) = self.hwnd {
            if let Some(c0) = self.closing_since {
                let c = (now - c0) as f32;
                let a = 1.0 - anim::ease_in_cubic(anim::phase(c, 0.42, 0.22));
                window_fx::set_alpha(h, (a * 255.0) as u8);
                self.layered = true;
            } else if self.layered {
                let a = anim::ease_out_cubic(anim::phase(t, 0.0, 0.25));
                if a >= 1.0 {
                    window_fx::set_alpha(h, 255);
                    window_fx::clear_layered(h);
                    self.layered = false;
                } else {
                    window_fx::set_alpha(h, (a * 255.0) as u8);
                }
            }
        }

        let screen = ctx.screen_rect();
        let center = screen.center() - Vec2::new(0.0, 22.0);
        let slot = Pos2::new(
            screen.left() + 16.0 + 11.0,
            screen.top() + theme::TITLEBAR_H / 2.0,
        );
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Debug,
            egui::Id::new("intro_outro_overlay"),
        ));
        let mark = |pos: Pos2, size: f32, top: f32, bottom: f32, alpha: f32| {
            theme::paint_transfer_mark(
                &painter,
                Rect::from_center_size(pos, Vec2::splat(size)),
                theme::INVERTED_BG.gamma_multiply(alpha),
                theme::INVERTED_FG.gamma_multiply(alpha),
                theme::INVERTED_BG.gamma_multiply(alpha),
                top,
                bottom,
            );
        };

        if let Some(c0) = self.closing_since {
            let c = (now - c0) as f32;
            if c >= OUTRO_TOTAL && !self.close_done {
                self.close_done = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint();
            let dim = anim::ease_out_cubic(anim::phase(c, 0.0, 0.28));
            painter.rect_filled(screen, CornerRadius::ZERO, BG_OBSIDIAN.gamma_multiply(dim));
            let fly = anim::ease_in_out_cubic(anim::phase(c, 0.0, 0.34));
            let fold = anim::ease_in_cubic(anim::phase(c, 0.36, 0.22));
            let size = anim::lerp(22.0, 72.0, fly) * (1.0 - fold);
            let arrows = 1.0 - anim::ease_in_cubic(anim::phase(c, 0.28, 0.14));
            if size > 0.5 {
                mark(slot.lerp(center, fly), size, arrows, arrows, 1.0);
            }
            return;
        }

        if t >= INTRO_TOTAL {
            return;
        }
        ctx.request_repaint();
        let overlay = 1.0 - anim::ease_in_out_cubic(anim::phase(t, INTRO_FLY + 0.1, 0.45));
        painter.rect_filled(
            screen,
            CornerRadius::ZERO,
            BG_OBSIDIAN.gamma_multiply(overlay),
        );

        // ── Two tiles; settings flow from the left one into the right one ──
        let merge = anim::ease_in_out_cubic(anim::phase(t, 1.05, 0.3));
        let tiles_alpha = (1.0 - anim::phase(t, 1.15, 0.2)) * overlay;
        if tiles_alpha > 0.0 {
            let gap = 76.0 * (1.0 - merge);
            let lit_right = anim::ease_out_cubic(anim::phase(t, 0.62, 0.4));
            for (k, side) in [(0, -1.0f32), (1, 1.0)] {
                let pop = anim::ease_out_back(anim::phase(t, 0.05 + k as f32 * 0.08, 0.32));
                if pop <= 0.0 {
                    continue;
                }
                let c = center + Vec2::new(side * gap, 0.0);
                let r = Rect::from_center_size(c, Vec2::splat(52.0 * pop));
                painter.rect(
                    r,
                    CornerRadius::same(12),
                    BG_SURFACE.gamma_multiply(tiles_alpha),
                    Stroke::new(1.0_f32, theme::BORDER_STRONG.gamma_multiply(tiles_alpha)),
                    StrokeKind::Inside,
                );
                paint_sliders(
                    &painter,
                    r,
                    if k == 0 { 1.0 } else { lit_right },
                    tiles_alpha,
                );
            }
            for d in 0..5 {
                let ph = anim::phase(t, 0.38 + d as f32 * 0.08, 0.42);
                if ph <= 0.0 || ph >= 1.0 {
                    continue;
                }
                let e = anim::ease_in_out_cubic(ph);
                let x = anim::lerp(center.x - gap + 30.0, center.x + gap - 30.0, e);
                let y = center.y - (e * (1.0 - e)) * 4.0 * 16.0 + (d as f32 - 2.0) * 3.0;
                let a = (ph * (1.0 - ph) * 5.0).min(1.0) * tiles_alpha;
                painter.circle_filled(Pos2::new(x, y), 2.6, theme::TEXT_WHITE.gamma_multiply(a));
            }
        }

        // ── Mark: assembles, then flies into the title bar ──
        let pop = anim::ease_out_back(anim::phase(t, 1.12, 0.38));
        if pop > 0.0 {
            let fly = anim::ease_in_out_cubic(anim::phase(t, INTRO_FLY, 0.55));
            let pos = center.lerp(slot, fly);
            let size = anim::lerp(78.0 * pop, 22.0, fly);
            let top = anim::ease_out_cubic(anim::phase(t, 1.22, 0.24));
            let bottom = anim::ease_out_cubic(anim::phase(t, 1.32, 0.24));
            mark(pos, size, top, bottom, anim::phase(t, 1.12, 0.1));
        }

        // ── Wordmark, letter by letter ──
        let word_out = 1.0 - anim::ease_out_cubic(anim::phase(t, INTRO_FLY, 0.2));
        if t > 1.3 && word_out > 0.0 {
            let font = egui::FontId::new(21.0, egui::FontFamily::Name("semibold".into()));
            let full = painter.layout_no_wrap(TITLE.to_string(), font.clone(), theme::TEXT_WHITE);
            let x0 = center.x - full.size().x / 2.0;
            let y = center.y + 58.0;
            let mut prefix = String::new();
            for (i, ch) in TITLE.chars().enumerate() {
                let dx = painter
                    .layout_no_wrap(prefix.clone(), font.clone(), theme::TEXT_WHITE)
                    .size()
                    .x;
                prefix.push(ch);
                let k = anim::ease_out_cubic(anim::phase(t, 1.3 + i as f32 * 0.016, 0.3));
                if k <= 0.0 || ch == ' ' {
                    continue;
                }
                painter.text(
                    Pos2::new(x0 + dx, y + 8.0 * (1.0 - k)),
                    egui::Align2::LEFT_TOP,
                    ch,
                    font.clone(),
                    theme::TEXT_WHITE.gamma_multiply(k * word_out),
                );
            }
        }
    }

    /// Tracks preference changes + window geometry; writes `settings.json` debounced.
    fn persist_settings(&mut self, ctx: &egui::Context, force: bool) {
        if self.preview_mode {
            return;
        }
        let (outer, inner, maximized) = ctx.input(|i| {
            let v = i.viewport();
            (v.outer_rect, v.inner_rect, v.maximized.unwrap_or(false))
        });
        let mut next = self.settings.clone();
        next.show_log = self.show_log;
        next.file_name = self.file_name.clone();
        next.maximized = maximized;
        if !maximized
            && self.closing_since.is_none()
            && let (Some(o), Some(i)) = (outer, inner)
        {
            next.window_pos = Some([o.min.x, o.min.y]);
            next.window_size = Some([i.width(), i.height()]);
        }
        if next != self.settings {
            self.settings = next;
            self.settings_dirty_at = Some(Instant::now());
        }
        let due = self
            .settings_dirty_at
            .is_some_and(|t| force || t.elapsed() >= Duration::from_millis(800));
        if due {
            self.settings_dirty_at = None;
            if let Err(e) = self.storage.save_settings(&self.settings) {
                self.push_log(format!("[WARN] Could not save settings.json: {e}"));
            }
        } else if self.settings_dirty_at.is_some() {
            ctx.request_repaint_after(Duration::from_millis(850));
        }
    }

    fn apply(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Login(s) => self.start_login(s, ctx),
            Action::CancelLogin(s) => self.cancel_login(s),
            Action::ReopenPage(s) => {
                if let Some(p) = &self.acc(s).prompt {
                    let _ = open::that(&p.verification_uri_complete);
                }
            }
            Action::SignOut(s) => self.sign_out(s),
            Action::Refresh(s) => self.load_files(s, ctx),
            Action::PickFile(f) => {
                if !self.job_running() {
                    self.file_name = f;
                    self.job = None;
                }
            }
            Action::AskTransfer => self.open_transfer_confirm(),
            Action::Swap => self.swap(),
            Action::OpenBackups => {
                if let Err(e) = self.storage.open_backups_dir() {
                    self.push_log(format!("[WARN] Could not open backups folder: {e}"));
                }
            }
            Action::OpenRestore => self.open_restore_dialog(None),
            Action::OpenHelp => self.open_help(),
            Action::HomeRestore => {
                let slot = self.home_slot();
                self.open_restore_dialog(slot);
            }
            Action::HomeAccount(id) => {
                self.home.account = Some(id);
                self.home.search.clear();
            }
            Action::HomeTab(t) => {
                self.home.tab = t;
                self.home.search.clear();
            }
            Action::HomeSearch(q) => self.home.search = q,
            Action::HomeRefresh => {
                if !self.job_running() {
                    self.reload_home();
                }
            }
            Action::ToggleLog => self.show_log = !self.show_log,
            Action::SetPage(p) => {
                self.page = p;
                if p == Page::Presets {
                    self.presets.reload();
                    self.ensure_preset_view();
                }
            }
            Action::SelectPreset(id) => self.select_preset(id),
            Action::PresetTab(t) => {
                self.presets.tab = t;
                self.presets.search.clear();
            }
            Action::PresetSearch(q) => self.presets.search = q,
            Action::AskSavePreset(slot) => self.open_name_dialog(NamePurpose::Create(slot)),
            Action::AskRenamePreset => {
                if let Some(id) = self.presets.selected.clone() {
                    self.open_name_dialog(NamePurpose::Rename(id));
                }
            }
            Action::AskDeletePreset => {
                if let Some(p) = self.presets.selected().cloned() {
                    self.presets.delete_dialog = Some(DeleteDialog {
                        preset: p,
                        closing: None,
                    });
                }
            }
            Action::UpdatePreset(slot) => {
                if let Some(id) = self.presets.selected.clone() {
                    self.fetch_settings(slot, Fetch::Update(id), ctx);
                }
            }
            Action::ComparePreset(slot) => self.start_compare(slot, ctx),
            Action::ToggleOnlyDiffs => self.presets.only_diffs = !self.presets.only_diffs,
            Action::AskApplyPreset(slot) => self.open_apply_confirm(slot),
            Action::OpenPresetsFolder => {
                let dir = self.presets.store.dir.clone();
                let _ = std::fs::create_dir_all(&dir);
                if let Err(e) = std::process::Command::new("explorer").arg(&dir).spawn() {
                    self.push_log(format!("[WARN] Could not open presets folder: {e}"));
                }
            }
            Action::CopyLog => {
                ctx.copy_text(self.logs.join("\n"));
                self.set_toast("Log copied");
            }
        }
    }

    #[cfg(debug_assertions)]
    fn setup_preview(&mut self, mode: &str) {
        // Screenshot-friendly: fake accounts and files, no paths, no network.
        self.preview_mode = true;
        self.logs.clear();
        if matches!(
            mode,
            "both" | "code" | "confirm" | "confirmgame" | "running" | "done" | "restore"
        ) {
            self.page = Page::Transfer;
        }
        if mode == "signin" {
            return;
        }
        if let Some(n) = mode.strip_prefix("help") {
            self.open_help();
            if let Some(h) = self.help.as_mut() {
                h.topic = n.parse().unwrap_or(0);
            }
            return;
        }
        if mode == "homecode" {
            let a = &mut self.accounts[0];
            a.signing_in = true;
            a.prompt = Some(DeviceAuthPrompt {
                user_code: "K7QF2ZPD".into(),
                device_code: String::new(),
                verification_uri: String::new(),
                verification_uri_complete: String::new(),
                expires_in: 600,
                interval: 10,
            });
            a.login_status = "Waiting for you to confirm in the browser · 584s left".into();
            return;
        }
        let sess = |name: &str, id: &str| AuthSession {
            access_token: String::new(),
            refresh_token: String::new(),
            account_id: id.into(),
            display_name: name.into(),
            expires_at_unix: f64::MAX,
            refresh_expires_at: String::new(),
        };
        let file = |name: &str, len: u64, up: &str| CloudFile {
            unique_filename: name.into(),
            filename: name.into(),
            hash: String::new(),
            hash256: String::new(),
            length: len,
            uploaded: up.into(),
        };
        self.accounts[0].session = Some(sess("MainPlayer", "3f2a9c1e7b0d4e6f8a1b2c3d4e5f6a7b"));
        self.accounts[0].files = Some(vec![
            file("ClientSettings.Sav", 186_412, "2026-12-15T21:44:09.000Z"),
            file(
                "ClientSettingsSwitch.Sav",
                92_311,
                "2025-07-02T13:10:55.000Z",
            ),
        ]);
        if mode.starts_with("home") && mode != "hometwo" {
            self.setup_preview_home(mode);
            return;
        }
        if mode == "code" {
            self.accounts[1].signing_in = true;
            self.accounts[1].prompt = Some(DeviceAuthPrompt {
                user_code: "K7QF2ZPD".into(),
                device_code: String::new(),
                verification_uri: String::new(),
                verification_uri_complete: String::new(),
                expires_in: 600,
                interval: 10,
            });
            self.accounts[1].login_status =
                "Waiting for you to confirm in the browser · 584s left".into();
            return;
        }
        self.accounts[1].session = Some(sess("SecondAccount", "9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b4a"));
        self.accounts[1].files = Some(vec![file(
            "ClientSettings.Sav",
            171_090,
            "2026-11-30T18:02:37.000Z",
        )]);
        self.push_log("[AUTH] Source: signed in as MainPlayer.");
        self.push_log("[AUTH] Target: signed in as SecondAccount.");
        self.push_log("[CLOUD] Source: 2 cloud file(s) for MainPlayer.");
        self.push_log("[CLOUD] Target: 1 cloud file(s) for SecondAccount.");
        match mode {
            "confirm" => self.open_transfer_confirm(),
            "confirmgame" => {
                self.game_running = vec![GameProcess {
                    pid: 0,
                    name: "FortniteClient-Win64-Shipping.exe".into(),
                }];
                self.open_transfer_confirm();
            }
            "running" => {
                self.job = Some(Job {
                    kind: JobKind::Transfer,
                    stage: Stage::Upload,
                    running: true,
                    result: None,
                    target_name: "SecondAccount".into(),
                    detail: String::new(),
                    closing_game: false,
                });
            }
            "done" => {
                self.show_log = true;
                self.push_log("[COPY] MainPlayer → SecondAccount: ClientSettings.Sav");
                self.push_log("[COPY] Backed up SecondAccount's ClientSettings.Sav (171090 bytes)");
                self.push_log("[COPY] Uploaded to SecondAccount and verified (186412 bytes).");
                self.job = Some(Job {
                    kind: JobKind::Transfer,
                    stage: Stage::Verify,
                    running: false,
                    result: Some(Ok("Done. SecondAccount now has the copied ClientSettings.Sav (182.0 KB), verified byte for byte.".into())),
                    target_name: "SecondAccount".into(),
                    detail: String::new(),
                    closing_game: false,
                });
            }
            "restore" => {
                let meta = |at: &str, reason, name: &str, id: &str, size| BackupEntry {
                    meta: fst::storage::BackupMeta {
                        created_at: at.into(),
                        reason,
                        account_id: id.into(),
                        display_name: name.into(),
                        filename: "ClientSettings.Sav".into(),
                        unique_filename: "ClientSettings.Sav".into(),
                        size,
                        sha256: String::new(),
                    },
                    data_path: Default::default(),
                };
                use fst::storage::BackupReason as R;
                let t = "9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b4a";
                let s = "3f2a9c1e7b0d4e6f8a1b2c3d4e5f6a7b";
                self.restore = Some(RestoreDialog {
                    closing: None,
                    backups: vec![
                        meta(
                            "2026-12-16T00:41:12",
                            R::BeforeTransfer,
                            "SecondAccount",
                            t,
                            171_090,
                        ),
                        meta(
                            "2026-12-16T00:41:11",
                            R::SourceSnapshot,
                            "MainPlayer",
                            s,
                            186_412,
                        ),
                        meta(
                            "2026-12-02T19:20:45",
                            R::BeforeTransfer,
                            "OldAlt",
                            "0000aaaa1111bbbb2222cccc3333dddd",
                            150_022,
                        ),
                    ],
                    chosen: Some(0),
                    account: None,
                    current: None,
                });
            }
            m if m.starts_with("presets") => self.setup_preview_presets(m),
            "hometwo" => self.setup_preview_home(mode),
            _ => {}
        }
    }

    /// My settings with the locally downloaded sample file (debug only).
    #[cfg(debug_assertions)]
    fn setup_preview_home(&mut self, mode: &str) {
        use fst::settings_view::Tab;
        use fst::storage::BackupReason as R;
        self.page = Page::Home;
        let sample = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/backups/probe"))
            .ok()
            .and_then(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .find(|p| p.extension().is_some_and(|x| x == "Sav"))
            })
            .and_then(|p| std::fs::read(p).ok())
            .unwrap_or_default();
        let id = "3f2a9c1e7b0d4e6f8a1b2c3d4e5f6a7b".to_string();
        let sha = fst::storage::sha256_hex(&sample);
        self.home.current = Some(home_page::Current {
            account_id: id.clone(),
            result: if mode == "homenone" {
                Err("MainPlayer has no ClientSettings.Sav in the cloud yet.".into())
            } else {
                Ok(home_page::Loaded {
                    file: CloudFile {
                        unique_filename: "ClientSettings.Sav".into(),
                        filename: "ClientSettings.Sav".into(),
                        hash: String::new(),
                        hash256: String::new(),
                        length: sample.len() as u64,
                        uploaded: "2026-12-15T21:44:09.000Z".into(),
                    },
                    sha256: sha.clone(),
                    view: fst::sav::parse(&sample).map(|d| fst::settings_view::build(&d)),
                    saved_at: Some("2026-12-16T13:03:21".into()),
                })
            },
        });
        match mode {
            "homekeys" => self.home.tab = Tab::Keybinds,
            "homerestore" => {
                let b = |at: &str, reason, sha: &str| BackupEntry {
                    meta: fst::storage::BackupMeta {
                        created_at: at.into(),
                        reason,
                        account_id: id.clone(),
                        display_name: "MainPlayer".into(),
                        filename: "ClientSettings.Sav".into(),
                        unique_filename: "ClientSettings.Sav".into(),
                        size: 24_043,
                        sha256: sha.into(),
                    },
                    data_path: Default::default(),
                };
                self.restore = Some(RestoreDialog {
                    closing: None,
                    backups: vec![
                        b("2026-12-16T13:03:21", R::Auto, &sha),
                        b("2026-12-14T19:40:02", R::Auto, "a"),
                        b("2026-12-11T22:15:47", R::BeforePreset, "b"),
                        b("2026-12-09T17:58:30", R::Auto, "c"),
                    ],
                    chosen: None,
                    account: None,
                    current: None,
                });
                self.open_restore_dialog(Some(Slot::Source));
            }
            _ => {}
        }
    }

    /// Presets page with sample presets made from a locally downloaded file (debug only).
    #[cfg(debug_assertions)]
    fn setup_preview_presets(&mut self, mode: &str) {
        use fst::settings_view::Tab;
        let dir = std::env::temp_dir().join(format!("fst-preview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = fst::presets::PresetStore::new(&dir);
        let sample = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/backups/probe"))
            .ok()
            .and_then(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .find(|p| p.extension().is_some_and(|x| x == "Sav"))
            })
            .and_then(|p| std::fs::read(p).ok());
        if let Some(bytes) = sample {
            for (name, who) in [
                ("Mine", "MainPlayer"),
                ("Brother", "MainPlayer"),
                ("Controller nights", "SecondAccount"),
            ] {
                let _ = store.create(
                    name,
                    &fst::presets::Source {
                        account_id: "preview",
                        display_name: who,
                        filename: "ClientSettings.Sav",
                        unique_filename: "ClientSettings.Sav",
                        bytes: &bytes,
                    },
                );
            }
        }
        self.presets = PresetState::new(store);
        self.page = Page::Presets;
        if let Some(p) = self.presets.list.iter().find(|p| p.meta.name == "Brother") {
            self.presets.selected = Some(p.meta.id.clone());
        }
        self.ensure_preset_view();
        match mode {
            "presetscompare" => {
                self.presets.tab = Tab::Sensitivity;
                if let Some((_, Ok(v))) = &self.presets.view {
                    let mut other = v.clone();
                    for g in &mut other.groups {
                        for r in &mut g.rows {
                            r.value = match r.id.as_str() {
                                "MouseSensitivityX" | "MouseSensitivityY" => "6.4%".into(),
                                "TargetingSlow" => "45%".into(),
                                "EditingMultiplier" => "1.2×".into(),
                                "bEditConfirmOnReleaseEnabled" => "Off".into(),
                                "Key.AutoRun.1" => "Caps Lock".into(),
                                _ => continue,
                            };
                        }
                    }
                    self.presets.compare = Some(presets_page::Compare {
                        slot: Slot::Source,
                        account_id: "x".into(),
                        name: "MainPlayer".into(),
                        result: Some(Ok(other)),
                    });
                }
            }
            "presetskeys" => self.presets.tab = Tab::Keybinds,
            "presetshud" => self.presets.tab = Tab::Hud,
            "presetssave" => {
                self.open_name_dialog(NamePurpose::Create(Slot::Source));
                if let Some(d) = &mut self.presets.name_dialog {
                    d.text = "Sister".into();
                }
            }
            "presetsapply" => self.open_apply_confirm(Slot::Source),
            "presetsempty" => {
                self.presets = PresetState::new(fst::presets::PresetStore::new(&dir.join("none")));
            }
            _ => {}
        }
    }
}

impl eframe::App for TransferApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        if self.start_time.is_none() {
            self.start_time = Some(now);
        }
        // Never close in the middle of an upload; otherwise play the outro first.
        if ctx.input(|i| i.viewport().close_requested()) && !self.close_done {
            if self.job_running() && !self.preview_mode {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.set_toast("Wait until the copy finishes");
            } else if self.motion {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.closing_since.is_none() {
                    self.closing_since = Some(now);
                }
            }
        }
        self.drain_events(ctx);
        self.ensure_home(ctx);
        if let Some((_, exp)) = &self.toast_msg
            && Instant::now() >= *exp
        {
            self.toast_msg = None;
        }
        if self.any_busy() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if !self.preview_mode
            && self
                .game_checked
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        {
            self.game_running = game_process::find_running();
            self.game_checked = Some(Instant::now());
        }
        if self.confirm.is_some() {
            ctx.request_repaint_after(Duration::from_secs(2));
        }

        let mut actions: Vec<Action> = Vec::new();

        // ── Title bar ──
        egui::TopBottomPanel::top("custom_titlebar")
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ctx, |ui| {
                // Greet the player whose settings My settings shows (a second account signed in
                // for Transfer is not "you").
                let name = self
                    .home_slot()
                    .and_then(|s| self.acc(s).session.as_ref())
                    .map(|s| {
                        let n = s.display_name.as_str();
                        if n.chars().count() > 20 {
                            format!("{}…", n.chars().take(19).collect::<String>())
                        } else {
                            n.to_string()
                        }
                    });
                let connected = name.is_some();
                let status = if let Some(n) = name {
                    n
                } else if self.accounts.iter().any(|a| a.signing_in) {
                    "Signing in…".to_string()
                } else {
                    "Not signed in".to_string()
                };
                let busy = self.any_busy();
                let show_mark = !self.motion
                    || (self.closing_since.is_none()
                        && (now - self.start_time.unwrap_or(0.0)) as f32 >= INTRO_FLY + 0.55);
                let job_running = self.job_running();
                let home = self.page == Page::Home;
                theme::custom_title_bar(
                    ctx,
                    ui,
                    TITLE,
                    &status,
                    connected,
                    busy,
                    show_mark,
                    |ui| {
                        // Right-to-left order! My settings has its own restore button.
                        if !home
                            && theme::outline_button(ui, "Restore backup…", !job_running)
                                .on_hover_text("Put a backed-up settings file back on its account")
                                .clicked()
                        {
                            actions.push(Action::OpenRestore);
                        }
                        if theme::ghost_button(ui, "How to use")
                            .on_hover_text("Step-by-step instructions")
                            .clicked()
                        {
                            actions.push(Action::OpenHelp);
                        }
                        if theme::ghost_button(ui, "Backups")
                            .on_hover_text("Open the backups folder")
                            .clicked()
                        {
                            actions.push(Action::OpenBackups);
                        }
                        ui.add_space(8.0);
                        self.page_switch(ui, &mut actions);
                    },
                );
            });

        // ── Bottom dock ──
        egui::TopBottomPanel::bottom("bottom_dock")
            .frame(
                egui::Frame::new()
                    .fill(BG_OBSIDIAN)
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 16,
                        top: 0,
                        bottom: 16,
                    }),
            )
            .show_separator_line(false)
            .show(ctx, |ui| {
                self.render_dock(ui, &mut actions);
            });

        // ── Cards ──
        let intro = self.intro_progress(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_OBSIDIAN)
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 16,
                        top: 16,
                        bottom: 12,
                    }),
            )
            .show(ctx, |ui| {
                match self.page {
                    Page::Presets => {
                        self.render_presets_page(ui, &mut actions);
                        return;
                    }
                    Page::Home => {
                        self.render_home_page(ui, &mut actions);
                        return;
                    }
                    Page::Transfer => {}
                }
                let area = ui.available_rect_before_wrap();
                let bridge_w = 56.0;
                let card_w = (area.width() - bridge_w) / 2.0;
                let slide = 24.0 * (1.0 - intro);
                let left = Rect::from_min_size(
                    area.min + Vec2::new(-slide, 0.0),
                    Vec2::new(card_w, area.height()),
                );
                let right = Rect::from_min_size(
                    Pos2::new(area.left() + card_w + bridge_w + slide, area.top()),
                    Vec2::new(card_w, area.height()),
                );
                let bridge = Rect::from_min_max(
                    Pos2::new(area.left() + card_w, area.top()),
                    Pos2::new(area.left() + card_w + bridge_w, area.bottom()),
                );
                self.paint_bridge(ui, bridge);
                for (slot, rect) in [(Slot::Source, left), (Slot::Target, right)] {
                    ui.allocate_new_ui(
                        egui::UiBuilder::new().max_rect(rect).id_salt(slot.key()),
                        |ui| {
                            self.render_card(ui, slot, &mut actions);
                        },
                    );
                }
            });

        for a in actions {
            self.apply(a, ctx);
        }

        self.render_restore(ctx);
        self.render_name_dialog(ctx);
        self.render_delete_dialog(ctx);
        self.render_confirm(ctx);
        self.render_help(ctx);
        self.render_toast(ctx);
        theme::handle_frameless_resize_and_border(ctx, self.native_frame);
        self.render_intro_outro(ctx, now);
        self.persist_settings(ctx, self.close_done);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // A refresh-token login rotates its token; keep the newest one for next launch.
        if self.preview_mode {
            return;
        }
        for slot in Slot::BOTH {
            if let (Some(SavedLogin::Refresh { .. }), Some(sess)) = (
                self.storage.load_login(slot),
                self.acc(slot).session.as_ref(),
            ) && !sess.refresh_token.is_empty()
            {
                let _ = self.storage.save_login(
                    slot,
                    &SavedLogin::Refresh {
                        display_name: sess.display_name.clone(),
                        account_id: sess.account_id.clone(),
                        refresh_token: sess.refresh_token.clone(),
                    },
                );
            }
        }
        if self.settings_dirty_at.is_some() {
            let _ = self.storage.save_settings(&self.settings);
        }
    }
}

/// After a browser sign-in: save a DPAPI-encrypted credential so the next launch signs in silently.
/// Prefers a device auth (does not expire); falls back to the refresh token.
fn remember_login(
    client: &EpicClient,
    storage: &AppStorage,
    slot: Slot,
    sess: &AuthSession,
    tx: &Sender<Ev>,
) {
    let saved = match client.create_device_auth(sess) {
        Ok(auth) => SavedLogin::DeviceAuth {
            display_name: sess.display_name.clone(),
            auth,
        },
        Err(e) => {
            let _ = tx.send(Ev::Log(format!(
                "[AUTH] {}: device auth unavailable ({e}); remembering the session token instead.",
                slot.title()
            )));
            SavedLogin::Refresh {
                display_name: sess.display_name.clone(),
                account_id: sess.account_id.clone(),
                refresh_token: sess.refresh_token.clone(),
            }
        }
    };
    match storage.save_login(slot, &saved) {
        Ok(()) => {
            let _ = tx.send(Ev::Log(format!(
                "[AUTH] {}: sign-in saved (encrypted for this Windows user). Sign out to forget it.",
                slot.title()
            )));
        }
        Err(e) => {
            let _ = tx.send(Ev::Log(format!("[WARN] Could not save sign-in: {e}")));
        }
    }
}

/// Runs in a job thread before anything is written: force-closes Fortnite on this PC so it can't
/// upload its own settings over the new file when it exits.
fn close_game_first(tx: &Sender<Ev>, ctx: &egui::Context) -> Result<(), String> {
    if game_process::find_running().is_empty() {
        return Ok(());
    }
    let _ = tx.send(Ev::ClosingGame(true));
    ctx.request_repaint();
    let result = game_process::close_all(Duration::from_secs(15));
    let _ = tx.send(Ev::ClosingGame(false));
    match result {
        Ok(closed) => {
            let names: Vec<_> = closed.iter().map(|p| p.name.as_str()).collect();
            let _ = tx.send(Ev::Log(format!(
                "[GAME] Closed Fortnite on this PC: {}.",
                names.join(", ")
            )));
            // Give the OS a moment to release files and sockets.
            thread::sleep(Duration::from_millis(800));
            Ok(())
        }
        Err(e) => {
            let _ = tx.send(Ev::Log(format!("[GAME] {e}")));
            Err(e)
        }
    }
}
