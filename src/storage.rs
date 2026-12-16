//! Everything kept on disk: the two saved sign-ins (DPAPI-encrypted), `settings.json`, and the
//! `backups/` folder with a copy of every cloud file before it is overwritten.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::epic_api::DeviceAuth;

/// Which side of the transfer an account is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    /// The account settings are copied from.
    Source,
    /// The account whose settings get overwritten.
    Target,
}

impl Slot {
    pub const BOTH: [Slot; 2] = [Slot::Source, Slot::Target];

    pub fn key(self) -> &'static str {
        match self {
            Slot::Source => "source",
            Slot::Target => "target",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Slot::Source => "Source",
            Slot::Target => "Target",
        }
    }

    pub fn other(self) -> Slot {
        match self {
            Slot::Source => Slot::Target,
            Slot::Target => Slot::Source,
        }
    }
}

/// What is remembered between launches to sign in again without the browser.
/// Stored DPAPI-encrypted in `session_<slot>.dat`; never written in plain text.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedLogin {
    DeviceAuth {
        display_name: String,
        auth: DeviceAuth,
    },
    /// Fallback when Epic refuses to create a device auth: works until the refresh token expires.
    Refresh {
        display_name: String,
        account_id: String,
        refresh_token: String,
    },
}

impl SavedLogin {
    pub fn display_name(&self) -> &str {
        match self {
            SavedLogin::DeviceAuth { display_name, .. }
            | SavedLogin::Refresh { display_name, .. } => display_name,
        }
    }
}

/// Persisted UI preferences (`settings.json`). Every field has a default so old/partial
/// files keep loading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub show_log: bool,
    /// Cloud file picked on the source side last time.
    pub file_name: String,
    /// Outer window position (logical points) and inner size.
    pub window_pos: Option<[f32; 2]>,
    pub window_size: Option<[f32; 2]>,
    pub maximized: bool,
    /// The "How to use" guide was shown once (it opens by itself on the first start).
    pub seen_help: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_log: false,
            file_name: crate::epic_api::CLIENT_SETTINGS_FILE.to_string(),
            window_pos: None,
            window_size: None,
            maximized: false,
            seen_help: false,
        }
    }
}

/// Why a backup was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupReason {
    /// The target's file right before a transfer overwrote it.
    BeforeTransfer,
    /// The source's file that was copied (kept so every transfer can be traced).
    SourceSnapshot,
    /// The account's file right before a restore overwrote it.
    BeforeRestore,
    /// The account's file right before a preset was applied over it.
    BeforePreset,
    /// A copy taken when the app sees the account's settings changed since the last backup,
    /// so an accidental reset or a bad change can be undone.
    Auto,
}

impl BackupReason {
    pub fn label(self) -> &'static str {
        match self {
            BackupReason::BeforeTransfer => "before transfer",
            BackupReason::SourceSnapshot => "copied from",
            BackupReason::BeforeRestore => "before restore",
            BackupReason::BeforePreset => "before preset",
            BackupReason::Auto => "automatic copy",
        }
    }

    fn file_tag(self) -> &'static str {
        match self {
            BackupReason::BeforeTransfer => "before-transfer",
            BackupReason::SourceSnapshot => "source-snapshot",
            BackupReason::BeforeRestore => "before-restore",
            BackupReason::BeforePreset => "before-preset",
            BackupReason::Auto => "auto",
        }
    }
}

/// Sidecar `.json` written next to every backed-up `.Sav`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupMeta {
    pub created_at: String,
    pub reason: BackupReason,
    pub account_id: String,
    pub display_name: String,
    /// Human name (`ClientSettings.Sav`).
    pub filename: String,
    /// Name in the cloud URL; restore uploads to this.
    pub unique_filename: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct BackupEntry {
    pub meta: BackupMeta,
    pub data_path: PathBuf,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// SHA-1 (hex): what Epic reports as `hash` for every cloud file.
pub fn sha1_hex(bytes: &[u8]) -> String {
    Sha1::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Keeps letters, digits, `-`, `_` and `.`; everything else becomes `_` (display names can hold
/// any Unicode, which must not end up as odd characters in a file name).
pub fn file_safe(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '_' || c == '.');
    if trimmed.is_empty() {
        "account".to_string()
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone)]
pub struct AppStorage {
    pub base_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub settings_path: PathBuf,
}

impl AppStorage {
    pub fn new(base_dir: PathBuf) -> Self {
        Self {
            backups_dir: base_dir.join("backups"),
            settings_path: base_dir.join("settings.json"),
            base_dir,
        }
    }

    pub fn session_path(&self, slot: Slot) -> PathBuf {
        self.base_dir.join(format!("session_{}.dat", slot.key()))
    }

    pub fn load_login(&self, slot: Slot) -> Option<SavedLogin> {
        let cipher = fs::read(self.session_path(slot)).ok()?;
        let plain = crate::secure_store::unprotect(&cipher)?;
        serde_json::from_slice(&plain).ok()
    }

    pub fn save_login(&self, slot: Slot, login: &SavedLogin) -> io::Result<()> {
        fs::create_dir_all(&self.base_dir)?;
        let plain =
            serde_json::to_vec(login).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let cipher = crate::secure_store::protect(&plain)
            .ok_or_else(|| io::Error::other("DPAPI encryption failed"))?;
        let path = self.session_path(slot);
        let tmp = path.with_extension("dat.tmp");
        fs::write(&tmp, cipher)?;
        fs::rename(&tmp, &path)
    }

    pub fn clear_login(&self, slot: Slot) {
        let _ = fs::remove_file(self.session_path(slot));
    }

    /// Source becomes target and the other way round (the saved sign-ins follow).
    pub fn swap_logins(&self) -> io::Result<()> {
        let a = self.session_path(Slot::Source);
        let b = self.session_path(Slot::Target);
        let tmp = self.base_dir.join("session_swap.dat.tmp");
        let a_exists = a.exists();
        let b_exists = b.exists();
        if a_exists {
            fs::rename(&a, &tmp)?;
        }
        if b_exists {
            fs::rename(&b, &a)?;
        }
        if a_exists {
            fs::rename(&tmp, &b)?;
        }
        Ok(())
    }

    pub fn load_settings(&self) -> Settings {
        fs::read_to_string(&self.settings_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        fs::create_dir_all(&self.base_dir)?;
        let json = serde_json::to_string_pretty(settings)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let tmp = self.settings_path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &self.settings_path)
    }

    /// Writes `bytes` plus its sidecar `.json` into `backups/` and reads the data back to make
    /// sure it landed intact. Returns the path of the data file.
    #[allow(clippy::too_many_arguments)]
    pub fn write_backup(
        &self,
        reason: BackupReason,
        account_id: &str,
        display_name: &str,
        filename: &str,
        unique_filename: &str,
        bytes: &[u8],
    ) -> io::Result<PathBuf> {
        fs::create_dir_all(&self.backups_dir)?;
        let now = Local::now();
        let stem = format!(
            "{}_{}_{}_{}",
            now.format("%Y%m%d_%H%M%S"),
            reason.file_tag(),
            file_safe(display_name),
            file_safe(filename),
        );
        // Never overwrite an older backup, even within the same second.
        let mut n = 0;
        let (data_path, meta_path) = loop {
            let stem_n = if n == 0 {
                stem.clone()
            } else {
                format!("{stem}_{n}")
            };
            let data = self.backups_dir.join(format!("{stem_n}.bak"));
            let meta = self.backups_dir.join(format!("{stem_n}.json"));
            if !data.exists() && !meta.exists() {
                break (data, meta);
            }
            n += 1;
        };

        let meta = BackupMeta {
            created_at: now.format("%Y-%m-%dT%H:%M:%S").to_string(),
            reason,
            account_id: account_id.to_string(),
            display_name: display_name.to_string(),
            filename: filename.to_string(),
            unique_filename: unique_filename.to_string(),
            size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
        };
        fs::write(&data_path, bytes)?;
        if fs::read(&data_path)? != bytes {
            return Err(io::Error::other(
                "backup file did not read back identically",
            ));
        }
        let json = serde_json::to_string_pretty(&meta)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(&meta_path, json)?;
        Ok(data_path)
    }

    /// All readable backups, newest first.
    pub fn list_backups(&self) -> Vec<BackupEntry> {
        let Ok(dir) = fs::read_dir(&self.backups_dir) else {
            return Vec::new();
        };
        let mut out: Vec<BackupEntry> = dir
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|meta_path| {
                let raw = fs::read_to_string(&meta_path).ok()?;
                let meta: BackupMeta = serde_json::from_str(&raw).ok()?;
                let data_path = meta_path.with_extension("bak");
                let len = fs::metadata(&data_path).ok()?.len();
                (len == meta.size).then_some(BackupEntry { meta, data_path })
            })
            .collect();
        out.sort_by(|a, b| {
            b.meta
                .created_at
                .cmp(&a.meta.created_at)
                .then_with(|| b.data_path.cmp(&a.data_path))
        });
        out
    }

    /// The newest backup of `filename` for this account, whatever the reason.
    pub fn newest_backup(&self, account_id: &str, filename: &str) -> Option<BackupEntry> {
        self.list_backups().into_iter().find(|b| {
            b.meta.account_id == account_id && b.meta.filename.eq_ignore_ascii_case(filename)
        })
    }

    /// Saves an automatic copy of the account's current file unless the newest backup of it
    /// already holds exactly these bytes. Returns the new backup, or `None` when nothing changed.
    pub fn auto_backup(
        &self,
        account_id: &str,
        display_name: &str,
        filename: &str,
        unique_filename: &str,
        bytes: &[u8],
    ) -> io::Result<Option<BackupEntry>> {
        let sha = sha256_hex(bytes);
        if self
            .newest_backup(account_id, filename)
            .is_some_and(|b| b.meta.sha256 == sha)
        {
            return Ok(None);
        }
        let path = self.write_backup(
            BackupReason::Auto,
            account_id,
            display_name,
            filename,
            unique_filename,
            bytes,
        )?;
        Ok(self
            .list_backups()
            .into_iter()
            .find(|b| b.data_path == path))
    }

    /// Reads a backup and checks it against the checksum recorded when it was taken.
    pub fn read_backup(&self, entry: &BackupEntry) -> io::Result<Vec<u8>> {
        let bytes = fs::read(&entry.data_path)?;
        if sha256_hex(&bytes) != entry.meta.sha256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "backup file is damaged (checksum mismatch)",
            ));
        }
        Ok(bytes)
    }

    pub fn open_backups_dir(&self) -> io::Result<()> {
        fs::create_dir_all(&self.backups_dir)?;
        open::that(&self.backups_dir)?;
        Ok(())
    }
}

/// Where settings, sessions and backups live.
///
/// Portable by default: next to the executable, as long as that folder is writable.
/// When it isn't (e.g. `C:\Program Files`), falls back to `%APPDATA%\FortniteSettingsTransfer`.
pub fn resolve_app_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    if is_writable_dir(&exe_dir) {
        return exe_dir;
    }
    match std::env::var_os("APPDATA") {
        Some(appdata) => {
            let dir = PathBuf::from(appdata).join("FortniteSettingsTransfer");
            let _ = fs::create_dir_all(&dir);
            dir
        }
        None => exe_dir,
    }
}

fn is_writable_dir(dir: &Path) -> bool {
    let probe = dir.join(format!(".fst_write_probe_{}", std::process::id()));
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
pub(crate) fn temp_storage(tag: &str) -> AppStorage {
    let dir = std::env::temp_dir().join(format!("fst_test_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    AppStorage::new(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_match_known_values() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(file_safe("Ninja"), "Ninja");
        assert_eq!(file_safe("Пётр TTV|pro"), "TTV_pro");
        assert_eq!(file_safe("../../evil"), "evil");
        assert_eq!(file_safe("■■■"), "account");
        assert_eq!(file_safe("ClientSettings.Sav"), "ClientSettings.Sav");
    }

    #[test]
    fn auto_backup_only_when_settings_changed() {
        let st = temp_storage("auto");
        let save = |bytes: &[u8]| {
            st.auto_backup("acc", "Me", "ClientSettings.Sav", "uniq", bytes)
                .unwrap()
        };
        let first = save(b"settings A").expect("first copy is saved");
        assert_eq!(first.meta.reason, BackupReason::Auto);
        assert!(save(b"settings A").is_none(), "same bytes: no new copy");
        assert!(save(b"settings B").is_some(), "changed: new copy");
        // Going back to A is a change again (e.g. after an accidental reset was undone).
        assert!(save(b"settings A").is_some());
        assert_eq!(st.list_backups().len(), 3);
        let newest = st.newest_backup("acc", "clientsettings.sav").unwrap();
        assert_eq!(st.read_backup(&newest).unwrap(), b"settings A");
        assert!(
            st.newest_backup("someone else", "ClientSettings.Sav")
                .is_none()
        );
        let _ = fs::remove_dir_all(&st.base_dir);
    }

    #[test]
    fn backup_roundtrip_and_checksum() {
        let st = temp_storage("backup");
        let a = st
            .write_backup(
                BackupReason::BeforeTransfer,
                "acc_t",
                "Target Guy",
                "ClientSettings.Sav",
                "ClientSettings.Sav",
                b"old-target-bytes",
            )
            .unwrap();
        let b = st
            .write_backup(
                BackupReason::SourceSnapshot,
                "acc_s",
                "Source",
                "ClientSettings.Sav",
                "ClientSettings.Sav",
                b"source-bytes",
            )
            .unwrap();
        assert_ne!(a, b);
        let list = st.list_backups();
        assert_eq!(list.len(), 2);
        let t = list.iter().find(|e| e.meta.account_id == "acc_t").unwrap();
        assert_eq!(t.meta.reason, BackupReason::BeforeTransfer);
        assert_eq!(t.meta.size, 16);
        assert_eq!(st.read_backup(t).unwrap(), b"old-target-bytes");
        assert!(
            t.data_path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .contains("before-transfer_Target_Guy_ClientSettings.Sav")
        );

        // Same-size tampering is caught by the checksum; a size change hides the entry.
        fs::write(&t.data_path, b"OLD-TARGET-BYTES").unwrap();
        assert!(st.read_backup(t).is_err());
        fs::write(&t.data_path, b"short").unwrap();
        assert_eq!(st.list_backups().len(), 1);

        let _ = fs::remove_dir_all(&st.base_dir);
    }

    #[test]
    fn logins_settings_and_swap() {
        let st = temp_storage("logins");
        assert!(st.load_login(Slot::Source).is_none());
        let login = |name: &str| SavedLogin::DeviceAuth {
            display_name: name.into(),
            auth: DeviceAuth {
                account_id: format!("id_{name}"),
                device_id: "dev".into(),
                secret: "s3cr3t-token".into(),
            },
        };
        st.save_login(Slot::Source, &login("A")).unwrap();
        let raw = fs::read(st.session_path(Slot::Source)).unwrap();
        assert!(!raw.windows(12).any(|w| w == b"s3cr3t-token"));
        assert_eq!(st.load_login(Slot::Source).unwrap().display_name(), "A");

        // Swap with only one side signed in, then with both.
        st.swap_logins().unwrap();
        assert!(st.load_login(Slot::Source).is_none());
        assert_eq!(st.load_login(Slot::Target).unwrap().display_name(), "A");
        st.save_login(Slot::Source, &login("B")).unwrap();
        st.swap_logins().unwrap();
        assert_eq!(st.load_login(Slot::Source).unwrap().display_name(), "A");
        assert_eq!(st.load_login(Slot::Target).unwrap().display_name(), "B");
        st.clear_login(Slot::Target);
        assert!(st.load_login(Slot::Target).is_none());

        let mut s = st.load_settings();
        assert_eq!(s, Settings::default());
        s.show_log = true;
        s.window_size = Some([1000.0, 700.0]);
        st.save_settings(&s).unwrap();
        assert_eq!(st.load_settings(), s);

        let _ = fs::remove_dir_all(&st.base_dir);
    }
}
