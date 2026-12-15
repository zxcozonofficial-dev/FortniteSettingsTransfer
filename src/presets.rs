//! Named settings presets kept on this PC: `presets/<id>.sav` (the exact bytes from the cloud)
//! plus `presets/<id>.json`. Deleting moves both into `presets/deleted/`, so nothing is lost by
//! a misclick.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::storage::sha256_hex;

pub const MAX_NAME_CHARS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetMeta {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub updated_at: String,
    /// Account the settings were taken from.
    pub source_account_id: String,
    pub source_display_name: String,
    /// Cloud file it applies to, e.g. `ClientSettings.Sav`.
    pub filename: String,
    pub unique_filename: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub meta: PresetMeta,
    pub data_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct PresetStore {
    pub dir: PathBuf,
}

/// Where the settings in a new or updated preset come from.
pub struct Source<'a> {
    pub account_id: &'a str,
    pub display_name: &'a str,
    pub filename: &'a str,
    pub unique_filename: &'a str,
    pub bytes: &'a [u8],
}

pub fn clean_name(name: &str) -> Result<String, String> {
    let n: String = name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if n.is_empty() {
        return Err("Give the preset a name.".into());
    }
    if n.chars().count() > MAX_NAME_CHARS {
        return Err(format!("Keep the name under {MAX_NAME_CHARS} characters."));
    }
    Ok(n)
}

fn now() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn write_verified(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    if fs::read(&tmp)? != bytes {
        let _ = fs::remove_file(&tmp);
        return Err(io::Error::other("file did not read back identically"));
    }
    fs::rename(&tmp, path)
}

impl PresetStore {
    pub fn new(base_dir: &Path) -> Self {
        Self {
            dir: base_dir.join("presets"),
        }
    }

    fn paths(&self, id: &str) -> (PathBuf, PathBuf) {
        (
            self.dir.join(format!("{id}.sav")),
            self.dir.join(format!("{id}.json")),
        )
    }

    /// Presets sorted by name. Entries with a missing or wrong-sized data file are left out.
    pub fn list(&self) -> Vec<Preset> {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out: Vec<Preset> = rd
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| {
                let meta: PresetMeta = serde_json::from_slice(&fs::read(e.path()).ok()?).ok()?;
                let (data_path, _) = self.paths(&meta.id);
                (fs::metadata(&data_path).ok()?.len() == meta.size)
                    .then_some(Preset { meta, data_path })
            })
            .collect();
        out.sort_by_key(|p| (p.meta.name.to_lowercase(), p.meta.created_at.clone()));
        out
    }

    /// Cleans a name and checks it is free (ignoring the preset `except_id` being renamed).
    pub fn check_name(&self, name: &str, except_id: Option<&str>) -> Result<String, String> {
        let name = clean_name(name)?;
        self.check_unique(&name, except_id)?;
        Ok(name)
    }

    fn check_unique(&self, name: &str, except_id: Option<&str>) -> Result<(), String> {
        let taken = self.list().into_iter().any(|p| {
            p.meta.name.to_lowercase() == name.to_lowercase()
                && Some(p.meta.id.as_str()) != except_id
        });
        if taken {
            return Err(format!("There is already a preset called \"{name}\"."));
        }
        Ok(())
    }

    fn save_meta(&self, meta: &PresetMeta) -> Result<(), String> {
        let (_, meta_path) = self.paths(&meta.id);
        let json = serde_json::to_vec_pretty(meta).map_err(|e| e.to_string())?;
        write_verified(&meta_path, &json).map_err(|e| format!("Could not save the preset: {e}"))
    }

    pub fn create(&self, name: &str, src: &Source) -> Result<Preset, String> {
        let name = clean_name(name)?;
        if src.bytes.is_empty() {
            return Err("The settings file is empty.".into());
        }
        self.check_unique(&name, None)?;
        fs::create_dir_all(&self.dir)
            .map_err(|e| format!("Could not create {}: {e}", self.dir.display()))?;
        let stamp = Local::now();
        let mut id = stamp.format("%Y%m%d%H%M%S%3f").to_string();
        let mut n = 0;
        while self.paths(&id).0.exists() || self.paths(&id).1.exists() {
            n += 1;
            id = format!("{}{n}", stamp.format("%Y%m%d%H%M%S%3f"));
        }
        let (data_path, _) = self.paths(&id);
        write_verified(&data_path, src.bytes)
            .map_err(|e| format!("Could not save the preset: {e}"))?;
        let meta = PresetMeta {
            id,
            name,
            created_at: now(),
            updated_at: now(),
            source_account_id: src.account_id.to_string(),
            source_display_name: src.display_name.to_string(),
            filename: src.filename.to_string(),
            unique_filename: src.unique_filename.to_string(),
            size: src.bytes.len() as u64,
            sha256: sha256_hex(src.bytes),
        };
        if let Err(e) = self.save_meta(&meta) {
            let _ = fs::remove_file(&data_path);
            return Err(e);
        }
        Ok(Preset { meta, data_path })
    }

    /// Replaces a preset's settings with newer ones (same name and id).
    pub fn update_data(&self, id: &str, src: &Source) -> Result<Preset, String> {
        let mut p = self.get(id)?;
        if src.bytes.is_empty() {
            return Err("The settings file is empty.".into());
        }
        // Keep the previous version, like a delete would.
        let bin = self.dir.join("deleted");
        fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
        let old = bin.join(format!(
            "{}_{}_before-update.sav",
            Local::now().format("%Y%m%d_%H%M%S"),
            crate::storage::file_safe(&p.meta.name)
        ));
        fs::copy(&p.data_path, &old).map_err(|e| format!("Could not keep the old version: {e}"))?;
        write_verified(&p.data_path, src.bytes)
            .map_err(|e| format!("Could not save the preset: {e}"))?;
        p.meta.updated_at = now();
        p.meta.source_account_id = src.account_id.to_string();
        p.meta.source_display_name = src.display_name.to_string();
        p.meta.filename = src.filename.to_string();
        p.meta.unique_filename = src.unique_filename.to_string();
        p.meta.size = src.bytes.len() as u64;
        p.meta.sha256 = sha256_hex(src.bytes);
        self.save_meta(&p.meta)?;
        Ok(p)
    }

    pub fn get(&self, id: &str) -> Result<Preset, String> {
        self.list()
            .into_iter()
            .find(|p| p.meta.id == id)
            .ok_or_else(|| "That preset no longer exists.".to_string())
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<Preset, String> {
        let name = clean_name(name)?;
        self.check_unique(&name, Some(id))?;
        let mut p = self.get(id)?;
        p.meta.name = name;
        p.meta.updated_at = now();
        self.save_meta(&p.meta)?;
        Ok(p)
    }

    /// Moves the preset into `presets/deleted/`.
    pub fn delete(&self, id: &str) -> Result<(), String> {
        let p = self.get(id)?;
        let bin = self.dir.join("deleted");
        fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
        let (data, meta) = self.paths(id);
        let stamp = Local::now().format("%Y%m%d_%H%M%S");
        let base = format!("{stamp}_{}", crate::storage::file_safe(&p.meta.name));
        fs::rename(&data, bin.join(format!("{base}.sav"))).map_err(|e| e.to_string())?;
        fs::rename(&meta, bin.join(format!("{base}.json"))).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The preset's bytes, checked against its SHA-256.
    pub fn read(&self, p: &Preset) -> Result<Vec<u8>, String> {
        let bytes =
            fs::read(&p.data_path).map_err(|e| format!("Could not read the preset: {e}"))?;
        if sha256_hex(&bytes) != p.meta.sha256 {
            return Err("The preset file is damaged (checksum mismatch).".into());
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (PresetStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "fst-presets-{}-{}",
            std::process::id(),
            Local::now().format("%H%M%S%f")
        ));
        (PresetStore::new(&dir), dir)
    }

    fn src(bytes: &[u8]) -> Source<'_> {
        Source {
            account_id: "acc1",
            display_name: "Player",
            filename: "ClientSettings.Sav",
            unique_filename: "ClientSettings.Sav",
            bytes,
        }
    }

    #[test]
    fn create_rename_update_delete() {
        let (s, dir) = store();
        assert!(s.list().is_empty());
        let a = s.create("  Brother's   settings ", &src(b"one")).unwrap();
        assert_eq!(a.meta.name, "Brother's settings");
        assert_eq!(s.read(&a).unwrap(), b"one");
        let b = s.create("Mine", &src(b"two")).unwrap();
        assert!(
            s.create("mine", &src(b"x")).is_err(),
            "names are unique, case-insensitively"
        );
        assert!(s.create("", &src(b"x")).is_err());
        assert!(s.create(&"x".repeat(41), &src(b"x")).is_err());
        assert!(s.create("Empty", &src(b"")).is_err());
        let names: Vec<_> = s.list().into_iter().map(|p| p.meta.name).collect();
        assert_eq!(names, ["Brother's settings", "Mine"]);

        assert!(s.rename(&b.meta.id, "brother's SETTINGS").is_err());
        let b = s.rename(&b.meta.id, "Main").unwrap();
        assert_eq!(s.get(&b.meta.id).unwrap().meta.name, "Main");

        let b = s.update_data(&b.meta.id, &src(b"three")).unwrap();
        assert_eq!(s.read(&b).unwrap(), b"three");
        assert_eq!(b.meta.size, 5);

        s.delete(&a.meta.id).unwrap();
        assert_eq!(s.list().len(), 1);
        assert_eq!(
            fs::read_dir(s.dir.join("deleted")).unwrap().count(),
            3,
            "old version of the update + the deleted preset's two files"
        );

        // Tampered data is refused.
        fs::write(&b.data_path, b"thr3e").unwrap();
        assert!(s.read(&s.get(&b.meta.id).unwrap()).is_err());
        let _ = fs::remove_dir_all(dir);
    }
}
