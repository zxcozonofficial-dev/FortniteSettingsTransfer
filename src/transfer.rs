//! The two write operations, written against a small `Cloud` trait so they can be tested
//! without Epic:
//!
//! * `copy_file`: source file -> target account (back up target first, verify after).
//! * `restore_backup`: a local backup -> its own account (back up current file first, verify after).
//! * `apply_preset`: a saved preset -> any account (back up current file first, verify after).
//!
//! The `.Sav` content is never re-encoded: the whole file is copied byte for byte.

use std::path::PathBuf;

use crate::epic_api::{AuthSession, CloudFile, EpicClient, find_cloud_file};
use crate::presets::{Preset, PresetStore};
use crate::storage::{AppStorage, BackupEntry, BackupReason, sha1_hex, sha256_hex};

/// One account's cloud storage, as seen by the transfer logic.
pub trait Cloud {
    fn account_id(&self) -> &str;
    fn display_name(&self) -> &str;
    fn list(&mut self) -> Result<Vec<CloudFile>, String>;
    fn download(&mut self, unique_filename: &str) -> Result<Vec<u8>, String>;
    fn upload(&mut self, unique_filename: &str, bytes: &[u8]) -> Result<(), String>;
}

/// `Cloud` backed by Epic's cloudstorage endpoints.
pub struct EpicCloud<'a> {
    pub client: &'a EpicClient,
    pub session: &'a mut AuthSession,
}

impl Cloud for EpicCloud<'_> {
    fn account_id(&self) -> &str {
        &self.session.account_id
    }
    fn display_name(&self) -> &str {
        &self.session.display_name
    }
    fn list(&mut self) -> Result<Vec<CloudFile>, String> {
        self.client
            .list_cloud_files(self.session)
            .map_err(|e| e.to_string())
    }
    fn download(&mut self, unique_filename: &str) -> Result<Vec<u8>, String> {
        self.client
            .download_cloud_file(self.session, unique_filename)
            .map_err(|e| e.to_string())
    }
    fn upload(&mut self, unique_filename: &str, bytes: &[u8]) -> Result<(), String> {
        self.client
            .upload_cloud_file(self.session, unique_filename, bytes)
            .map_err(|e| e.to_string())
    }
}

/// Progress stages shown in the UI stepper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Download,
    Backup,
    Upload,
    Verify,
}

impl Stage {
    pub const ALL: [Stage; 4] = [Stage::Download, Stage::Backup, Stage::Upload, Stage::Verify];

    pub fn label(self) -> &'static str {
        match self {
            Stage::Download => "Download",
            Stage::Backup => "Back up",
            Stage::Upload => "Upload",
            Stage::Verify => "Verify",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Stage::Download => 0,
            Stage::Backup => 1,
            Stage::Upload => 2,
            Stage::Verify => 3,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WriteReport {
    pub filename: String,
    pub size: usize,
    pub sha256: String,
    /// Backup of what the written account had before, if it had the file at all.
    pub backup_of_previous: Option<PathBuf>,
    /// Extra copy of the source file (transfer only).
    pub source_snapshot: Option<PathBuf>,
    /// The account already had exactly these bytes; nothing was uploaded.
    pub already_identical: bool,
}

/// Downloads a file and checks it against what the listing says (size, and SHA-256 / SHA-1
/// when Epic gives them: newer files only carry the SHA-1).
fn download_checked(cloud: &mut dyn Cloud, file: &CloudFile) -> Result<Vec<u8>, String> {
    let bytes = cloud.download(&file.unique_filename)?;
    if bytes.is_empty() {
        return Err(format!("{} downloaded empty", file.filename));
    }
    if file.length > 0 && bytes.len() as u64 != file.length {
        return Err(format!(
            "{} download is incomplete ({} of {} bytes)",
            file.filename,
            bytes.len(),
            file.length
        ));
    }
    let bad256 = !file.hash256.is_empty() && sha256_hex(&bytes) != file.hash256;
    let bad1 = !file.hash.is_empty() && sha1_hex(&bytes) != file.hash;
    if bad256 || bad1 {
        return Err(format!(
            "{} download does not match Epic's checksum",
            file.filename
        ));
    }
    Ok(bytes)
}

/// Name to upload to, backup path, and the bytes that were there.
type Backed = (String, Option<PathBuf>, Option<Vec<u8>>);

/// Saves the account's current copy of `filename` (if any) before it gets overwritten.
/// Returns the name to upload to and the backup path. Any failure aborts the write.
fn backup_current(
    cloud: &mut dyn Cloud,
    storage: &AppStorage,
    filename: &str,
    fallback_unique: &str,
    reason: BackupReason,
    log: &mut dyn FnMut(String),
) -> Result<Backed, String> {
    let files = cloud.list()?;
    let Some(current) = find_cloud_file(&files, filename).cloned() else {
        log(format!(
            "{} has no {filename} yet: nothing to back up.",
            cloud.display_name()
        ));
        return Ok((fallback_unique.to_string(), None, None));
    };
    let bytes = download_checked(cloud, &current)?;
    let path = storage
        .write_backup(
            reason,
            cloud.account_id(),
            cloud.display_name(),
            &current.filename,
            &current.unique_filename,
            &bytes,
        )
        .map_err(|e| format!("Could not save the backup, nothing was changed: {e}"))?;
    log(format!(
        "Backed up {}'s {} ({} bytes) to {}",
        cloud.display_name(),
        current.filename,
        bytes.len(),
        path.display()
    ));
    Ok((current.unique_filename, Some(path), Some(bytes)))
}

/// Uploads, then downloads again and compares byte for byte.
fn upload_verified(
    cloud: &mut dyn Cloud,
    unique: &str,
    bytes: &[u8],
    backup: Option<&PathBuf>,
    stage: &mut dyn FnMut(Stage),
) -> Result<(), String> {
    let hint = match backup {
        Some(p) => format!(
            " The previous file is backed up at {}; use Restore.",
            p.display()
        ),
        None => String::new(),
    };
    stage(Stage::Upload);
    cloud
        .upload(unique, bytes)
        .map_err(|e| format!("Upload failed: {e}.{hint}"))?;
    stage(Stage::Verify);
    let back = cloud
        .download(unique)
        .map_err(|e| format!("Uploaded, but could not download it again to verify: {e}.{hint}"))?;
    if back != bytes {
        return Err(format!(
            "Verification failed: the account now has {} bytes that differ from what was sent.{hint}",
            back.len()
        ));
    }
    Ok(())
}

/// Copies `filename` from `src` to `dst` as a whole file.
pub fn copy_file(
    src: &mut dyn Cloud,
    dst: &mut dyn Cloud,
    storage: &AppStorage,
    filename: &str,
    stage: &mut dyn FnMut(Stage),
    log: &mut dyn FnMut(String),
) -> Result<WriteReport, String> {
    if src.account_id() == dst.account_id() {
        return Err("Source and target are the same Epic account.".into());
    }
    stage(Stage::Download);
    let src_files = src.list()?;
    let file = find_cloud_file(&src_files, filename)
        .cloned()
        .ok_or_else(|| {
            format!(
                "{} has no {filename} in Epic cloud storage.",
                src.display_name()
            )
        })?;
    let bytes = download_checked(src, &file)?;
    log(format!(
        "Downloaded {}'s {} ({} bytes).",
        src.display_name(),
        file.filename,
        bytes.len()
    ));

    stage(Stage::Backup);
    let snapshot = storage
        .write_backup(
            BackupReason::SourceSnapshot,
            src.account_id(),
            src.display_name(),
            &file.filename,
            &file.unique_filename,
            &bytes,
        )
        .map_err(|e| {
            format!("Could not save a copy of the source file, nothing was changed: {e}")
        })?;
    let (unique, backup, current) = backup_current(
        dst,
        storage,
        &file.filename,
        &file.unique_filename,
        BackupReason::BeforeTransfer,
        log,
    )?;

    let mut report = WriteReport {
        filename: file.filename.clone(),
        size: bytes.len(),
        sha256: sha256_hex(&bytes),
        backup_of_previous: backup,
        source_snapshot: Some(snapshot),
        already_identical: false,
    };
    if current.as_deref() == Some(bytes.as_slice()) {
        report.already_identical = true;
        log(format!(
            "{} already has identical settings; nothing uploaded.",
            dst.display_name()
        ));
        return Ok(report);
    }
    upload_verified(
        dst,
        &unique,
        &bytes,
        report.backup_of_previous.as_ref(),
        stage,
    )?;
    log(format!(
        "Uploaded to {} and verified ({} bytes, sha256 {}).",
        dst.display_name(),
        bytes.len(),
        &report.sha256[..12]
    ));
    Ok(report)
}

/// Uploads a local backup back to the account it was taken from.
pub fn restore_backup(
    dst: &mut dyn Cloud,
    storage: &AppStorage,
    entry: &BackupEntry,
    stage: &mut dyn FnMut(Stage),
    log: &mut dyn FnMut(String),
) -> Result<WriteReport, String> {
    if entry.meta.account_id != dst.account_id() {
        return Err(format!(
            "This backup belongs to {} ({}), not to {}.",
            entry.meta.display_name,
            entry.meta.account_id,
            dst.display_name()
        ));
    }
    stage(Stage::Download);
    let bytes = storage
        .read_backup(entry)
        .map_err(|e| format!("Could not read the backup: {e}"))?;
    if bytes.is_empty() {
        return Err("The backup is empty.".into());
    }
    let report = write_bytes(
        dst,
        storage,
        &entry.meta.filename,
        &entry.meta.unique_filename,
        &bytes,
        BackupReason::BeforeRestore,
        stage,
        log,
    )?;
    if !report.already_identical {
        log(format!(
            "Restored {} on {} and verified ({} bytes).",
            entry.meta.filename,
            dst.display_name(),
            bytes.len()
        ));
    }
    Ok(report)
}

/// Writes a saved preset to an account (any account: presets are meant to move around).
pub fn apply_preset(
    dst: &mut dyn Cloud,
    storage: &AppStorage,
    presets: &PresetStore,
    preset: &Preset,
    stage: &mut dyn FnMut(Stage),
    log: &mut dyn FnMut(String),
) -> Result<WriteReport, String> {
    stage(Stage::Download);
    let bytes = presets.read(preset)?;
    if bytes.is_empty() {
        return Err("The preset is empty.".into());
    }
    let report = write_bytes(
        dst,
        storage,
        &preset.meta.filename,
        &preset.meta.unique_filename,
        &bytes,
        BackupReason::BeforePreset,
        stage,
        log,
    )?;
    if !report.already_identical {
        log(format!(
            "Applied preset \"{}\" to {} and verified ({} bytes).",
            preset.meta.name,
            dst.display_name(),
            bytes.len()
        ));
    }
    Ok(report)
}

/// Downloads an account's current copy of `filename` (for saving it as a preset).
pub fn fetch_file(cloud: &mut dyn Cloud, filename: &str) -> Result<(CloudFile, Vec<u8>), String> {
    let files = cloud.list()?;
    let file = find_cloud_file(&files, filename).cloned().ok_or_else(|| {
        format!(
            "{} has no {filename} in the cloud yet.",
            cloud.display_name()
        )
    })?;
    let bytes = download_checked(cloud, &file)?;
    Ok((file, bytes))
}

/// Backs up the account's current file, then uploads `bytes` and verifies them.
#[allow(clippy::too_many_arguments)]
fn write_bytes(
    dst: &mut dyn Cloud,
    storage: &AppStorage,
    filename: &str,
    fallback_unique: &str,
    bytes: &[u8],
    reason: BackupReason,
    stage: &mut dyn FnMut(Stage),
    log: &mut dyn FnMut(String),
) -> Result<WriteReport, String> {
    stage(Stage::Backup);
    let (unique, backup, current) =
        backup_current(dst, storage, filename, fallback_unique, reason, log)?;
    let mut report = WriteReport {
        filename: filename.to_string(),
        size: bytes.len(),
        sha256: sha256_hex(bytes),
        backup_of_previous: backup,
        source_snapshot: None,
        already_identical: false,
    };
    if current.as_deref() == Some(bytes) {
        report.already_identical = true;
        log(format!(
            "{} already has exactly this file; nothing uploaded.",
            dst.display_name()
        ));
        return Ok(report);
    }
    upload_verified(
        dst,
        &unique,
        bytes,
        report.backup_of_previous.as_ref(),
        stage,
    )?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// In-memory account. `corrupt_uploads` simulates a server that stores something else.
    struct FakeCloud {
        id: String,
        name: String,
        files: BTreeMap<String, Vec<u8>>,
        uploads: usize,
        corrupt_uploads: bool,
        fail_upload: bool,
    }

    impl FakeCloud {
        fn new(id: &str) -> Self {
            Self {
                id: id.into(),
                name: format!("Player_{id}"),
                files: BTreeMap::new(),
                uploads: 0,
                corrupt_uploads: false,
                fail_upload: false,
            }
        }
        fn with(mut self, name: &str, bytes: &[u8]) -> Self {
            self.files.insert(name.into(), bytes.to_vec());
            self
        }
    }

    impl Cloud for FakeCloud {
        fn account_id(&self) -> &str {
            &self.id
        }
        fn display_name(&self) -> &str {
            &self.name
        }
        fn list(&mut self) -> Result<Vec<CloudFile>, String> {
            Ok(self
                .files
                .iter()
                .map(|(k, v)| CloudFile {
                    unique_filename: k.clone(),
                    filename: k.clone(),
                    hash: sha1_hex(v),
                    // Like Epic's newer (DSS) files: SHA-1 only for "B…" accounts.
                    hash256: if self.id.starts_with('B') {
                        String::new()
                    } else {
                        sha256_hex(v)
                    },
                    length: v.len() as u64,
                    uploaded: String::new(),
                })
                .collect())
        }
        fn download(&mut self, unique: &str) -> Result<Vec<u8>, String> {
            self.files
                .get(unique)
                .cloned()
                .ok_or_else(|| "file_not_found".into())
        }
        fn upload(&mut self, unique: &str, bytes: &[u8]) -> Result<(), String> {
            if self.fail_upload {
                return Err("HTTP 403".into());
            }
            self.uploads += 1;
            let mut stored = bytes.to_vec();
            if self.corrupt_uploads {
                stored[0] ^= 0xFF;
            }
            self.files.insert(unique.into(), stored);
            Ok(())
        }
    }

    const F: &str = "ClientSettings.Sav";

    fn run_copy(
        src: &mut FakeCloud,
        dst: &mut FakeCloud,
        st: &AppStorage,
    ) -> (Result<WriteReport, String>, Vec<Stage>) {
        let mut stages = Vec::new();
        let res = copy_file(src, dst, st, F, &mut |s| stages.push(s), &mut |_| {});
        (res, stages)
    }

    #[test]
    fn copy_backs_up_uploads_and_verifies() {
        let st = crate::storage::temp_storage("copy_ok");
        let mut src = FakeCloud::new("A").with(F, b"source-settings");
        let mut dst = FakeCloud::new("B").with(F, b"target-old");
        let (res, stages) = run_copy(&mut src, &mut dst, &st);
        let rep = res.unwrap();
        assert_eq!(stages, Stage::ALL.to_vec());
        assert_eq!(dst.files[F], b"source-settings");
        assert_eq!(src.files[F], b"source-settings");
        assert!(!rep.already_identical);

        let backups = st.list_backups();
        let before = backups
            .iter()
            .find(|b| b.meta.reason == BackupReason::BeforeTransfer)
            .unwrap();
        assert_eq!(before.meta.account_id, "B");
        assert_eq!(st.read_backup(before).unwrap(), b"target-old");
        assert!(
            backups
                .iter()
                .any(|b| b.meta.reason == BackupReason::SourceSnapshot && b.meta.account_id == "A")
        );

        // Rolling back puts the old target file back, after backing up the transferred one.
        let mut stages = Vec::new();
        restore_backup(&mut dst, &st, before, &mut |s| stages.push(s), &mut |_| {}).unwrap();
        assert_eq!(dst.files[F], b"target-old");
        assert_eq!(stages, Stage::ALL.to_vec());
        assert!(
            st.list_backups()
                .iter()
                .any(|b| b.meta.reason == BackupReason::BeforeRestore)
        );
        let _ = std::fs::remove_dir_all(&st.base_dir);
    }

    #[test]
    fn copy_to_account_without_the_file() {
        let st = crate::storage::temp_storage("copy_new");
        let mut src = FakeCloud::new("A").with(F, b"source-settings");
        let mut dst = FakeCloud::new("B");
        let rep = run_copy(&mut src, &mut dst, &st).0.unwrap();
        assert!(rep.backup_of_previous.is_none());
        assert_eq!(dst.files[F], b"source-settings");
        let _ = std::fs::remove_dir_all(&st.base_dir);
    }

    #[test]
    fn identical_files_are_not_uploaded() {
        let st = crate::storage::temp_storage("copy_same");
        let mut src = FakeCloud::new("A").with(F, b"same");
        let mut dst = FakeCloud::new("B").with(F, b"same");
        let rep = run_copy(&mut src, &mut dst, &st).0.unwrap();
        assert!(rep.already_identical);
        assert_eq!(dst.uploads, 0);
        let _ = std::fs::remove_dir_all(&st.base_dir);
    }

    #[test]
    fn refuses_bad_inputs() {
        let st = crate::storage::temp_storage("copy_bad");
        // Same account on both sides.
        let mut a = FakeCloud::new("A").with(F, b"x");
        let mut a2 = FakeCloud::new("A").with(F, b"y");
        assert!(run_copy(&mut a, &mut a2, &st).0.is_err());
        assert_eq!(a2.uploads, 0);
        // Source has no settings file.
        let mut empty = FakeCloud::new("C");
        let mut b = FakeCloud::new("B").with(F, b"keep");
        assert!(run_copy(&mut empty, &mut b, &st).0.is_err());
        assert_eq!(b.files[F], b"keep");
        // Backup of the target can't be written: nothing is uploaded.
        let blocked = AppStorage::new(st.base_dir.join("blocked"));
        std::fs::create_dir_all(&blocked.base_dir).unwrap();
        std::fs::write(&blocked.backups_dir, b"a file where the folder should be").unwrap();
        let mut src = FakeCloud::new("A").with(F, b"new");
        assert!(run_copy(&mut src, &mut b, &blocked).0.is_err());
        assert_eq!(b.uploads, 0);
        assert_eq!(b.files[F], b"keep");
        // Backup belonging to another account is not restored.
        let mut d = FakeCloud::new("D").with(F, b"d");
        let mut e = FakeCloud::new("E").with(F, b"e");
        run_copy(&mut d, &mut e, &st).0.unwrap();
        let of_e = st
            .list_backups()
            .into_iter()
            .find(|x| x.meta.account_id == "E")
            .unwrap();
        let mut other = FakeCloud::new("Z").with(F, b"z");
        assert!(restore_backup(&mut other, &st, &of_e, &mut |_| {}, &mut |_| {}).is_err());
        assert_eq!(other.uploads, 0);
        let _ = std::fs::remove_dir_all(&st.base_dir);
    }

    #[test]
    fn detects_failed_or_corrupted_upload() {
        let st = crate::storage::temp_storage("copy_corrupt");
        let mut src = FakeCloud::new("A").with(F, b"source-settings");
        let mut dst = FakeCloud::new("B").with(F, b"target-old");
        dst.corrupt_uploads = true;
        let err = run_copy(&mut src, &mut dst, &st).0.unwrap_err();
        assert!(err.contains("Verification failed"), "{err}");
        assert!(err.contains("Restore"), "{err}");

        let mut dst2 = FakeCloud::new("B2").with(F, b"target-old");
        dst2.fail_upload = true;
        let err = run_copy(&mut src, &mut dst2, &st).0.unwrap_err();
        assert!(err.starts_with("Upload failed"), "{err}");
        let _ = std::fs::remove_dir_all(&st.base_dir);
    }

    #[test]
    fn corrupted_download_is_rejected() {
        let st = crate::storage::temp_storage("copy_dl");
        struct Liar(FakeCloud);
        impl Cloud for Liar {
            fn account_id(&self) -> &str {
                self.0.account_id()
            }
            fn display_name(&self) -> &str {
                self.0.display_name()
            }
            fn list(&mut self) -> Result<Vec<CloudFile>, String> {
                self.0.list()
            }
            fn download(&mut self, u: &str) -> Result<Vec<u8>, String> {
                let mut b = self.0.download(u)?;
                b[0] ^= 1;
                Ok(b)
            }
            fn upload(&mut self, u: &str, b: &[u8]) -> Result<(), String> {
                self.0.upload(u, b)
            }
        }
        let mut src = Liar(FakeCloud::new("A").with(F, b"source-settings"));
        let mut dst = FakeCloud::new("B").with(F, b"target-old");
        let err = copy_file(&mut src, &mut dst, &st, F, &mut |_| {}, &mut |_| {}).unwrap_err();
        assert!(err.contains("checksum"), "{err}");
        assert_eq!(dst.uploads, 0);
        let _ = std::fs::remove_dir_all(&st.base_dir);
    }

    #[test]
    fn presets_save_and_apply_with_backup() {
        let st = crate::storage::temp_storage("presets");
        let presets = PresetStore::new(&st.base_dir);
        let mut a = FakeCloud::new("A").with(F, b"brother-settings");
        let (file, bytes) = fetch_file(&mut a, F).unwrap();
        assert!(fetch_file(&mut a, "Nope.Sav").is_err());
        let p = presets
            .create(
                "Brother",
                &crate::presets::Source {
                    account_id: a.account_id(),
                    display_name: a.display_name(),
                    filename: &file.filename,
                    unique_filename: &file.unique_filename,
                    bytes: &bytes,
                },
            )
            .unwrap();

        // Same account, settings changed since: the preset puts them back, old ones backed up.
        a.files.insert(F.into(), b"my-settings".to_vec());
        let rep = apply_preset(&mut a, &st, &presets, &p, &mut |_| {}, &mut |_| {}).unwrap();
        assert_eq!(a.files[F], b"brother-settings");
        let backup = std::fs::read(rep.backup_of_previous.unwrap()).unwrap();
        assert_eq!(backup, b"my-settings");
        assert_eq!(st.list_backups()[0].meta.reason, BackupReason::BeforePreset);

        // Applying again changes nothing.
        let rep = apply_preset(&mut a, &st, &presets, &p, &mut |_| {}, &mut |_| {}).unwrap();
        assert!(rep.already_identical);
        assert_eq!(a.uploads, 1);

        // Another account (even one without the file) can take the preset too.
        let mut b = FakeCloud::new("B");
        apply_preset(&mut b, &st, &presets, &p, &mut |_| {}, &mut |_| {}).unwrap();
        assert_eq!(b.files[F], b"brother-settings");

        // A broken upload is reported, with the backup path.
        let mut c = FakeCloud::new("C").with(F, b"c-old");
        c.corrupt_uploads = true;
        let err = apply_preset(&mut c, &st, &presets, &p, &mut |_| {}, &mut |_| {}).unwrap_err();
        assert!(
            err.contains("Verification failed") && err.contains("Restore"),
            "{err}"
        );
    }
}
