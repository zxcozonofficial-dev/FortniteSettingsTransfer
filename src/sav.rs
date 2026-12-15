//! Read-only reader for Fortnite's `ClientSettings.Sav`.
//!
//! The app never re-encodes these files: copies, presets and restores always move the original
//! bytes. This reader only exists to *show* what is inside (sensitivity, keybinds, HUD, …), so it
//! is best-effort: anything it can't decode is kept as [`Value::Unreadable`] and skipped.
//!
//! Layout (Fortnite 44.x, Unreal Engine 5.6 property tags):
//! ```text
//! "ECFD" u32 u32 u32(raw size) zlib(...)            optional compression wrapper
//!   u32 magic, i32 ue4 ver, i32 ue5 ver, u16×3 engine, u32 changelist, FString branch,
//!   i32, u8, u8, i32 n, n × (guid, i32) custom versions, u8
//!   tagged properties … "None"                     the settings object
//!   5 bytes, tagged properties … "None"            Enhanced Input user settings
//!   i32, i32, i32 n, n × key profile               player-mapped keys per profile
//! ```

use std::io::Read;

const MAX_RAW: usize = 64 * 1024 * 1024;
const MAX_DEPTH: usize = 24;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    /// Struct with tagged fields.
    Struct(Vec<Prop>),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
    /// Natively serialized struct the reader doesn't know, or a value it failed to decode.
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Prop {
    pub name: String,
    /// Full type, e.g. `ArrayProperty(StructProperty(FortActionKeyMapping(/Script/FortniteGame)))`.
    pub ty: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyMapping {
    /// Enhanced Input mapping name, e.g. `AutoRun`.
    pub action: String,
    /// Unreal key name, e.g. `LeftMouseButton`, `SpaceBar`, or a character like `х`.
    pub key: String,
    /// `KBM`, `Gamepad`, …
    pub device: String,
    /// `EHardwareDevicePrimaryType`: 1 keyboard & mouse, 2 gamepad, 3 touch, …
    pub device_type: u8,
    /// `EPlayerMappableKeySlot`: 0 = first key, 1 = second key, …
    pub slot: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyProfile {
    pub identifier: String,
    pub mappings: Vec<KeyMapping>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SaveData {
    /// e.g. `++Fortnite+Release-44.00`.
    pub branch: String,
    pub props: Vec<Prop>,
    /// Enhanced Input settings object (current profile, upgraded legacy mappings).
    pub input_props: Vec<Prop>,
    /// Player-mapped keys per input profile. Empty when the block couldn't be read.
    pub key_profiles: Vec<KeyProfile>,
}

impl Value {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Float(f) => Some(*f),
            Value::Int(i) => Some(*i as f64),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    /// Field of a struct value.
    pub fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Struct(f) => find(f, name),
            _ => None,
        }
    }
}

pub fn find<'a>(props: &'a [Prop], name: &str) -> Option<&'a Value> {
    props.iter().find(|p| p.name == name).map(|p| &p.value)
}

impl SaveData {
    pub fn get(&self, name: &str) -> Option<&Value> {
        find(&self.props, name)
    }

    /// Profile the game currently uses (by `CurrentProfileIdentifierString`), else the first.
    pub fn current_key_profile(&self) -> Option<&KeyProfile> {
        let want = find(&self.input_props, "CurrentProfileIdentifierString")
            .and_then(Value::as_str)
            .unwrap_or("");
        self.key_profiles
            .iter()
            .find(|p| p.identifier == want)
            .or_else(|| self.key_profiles.first())
    }
}

/// Unwraps the optional `ECFD` zlib container.
pub fn decompress(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() < 16 || &bytes[..4] != b"ECFD" {
        return Ok(bytes.to_vec());
    }
    let raw_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    if raw_len > MAX_RAW {
        return Err(format!(
            "settings file claims {raw_len} bytes unpacked; too big"
        ));
    }
    let mut out = Vec::with_capacity(raw_len);
    flate2::read::ZlibDecoder::new(&bytes[16..])
        .take(MAX_RAW as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("settings file is not valid zlib data: {e}"))?;
    if out.len() != raw_len {
        return Err(format!(
            "settings file unpacked to {} bytes, header says {raw_len}",
            out.len()
        ));
    }
    Ok(out)
}

/// Parses a whole `ClientSettings*.Sav` (compressed or not).
pub fn parse(bytes: &[u8]) -> Result<SaveData, String> {
    let raw = decompress(bytes)?;
    let mut r = Reader { d: &raw, o: 0 };
    let mut out = SaveData::default();
    r.skip(12)?; // magic, ue4 version, ue5 version
    r.skip(10)?; // engine major/minor/patch, changelist
    out.branch = r.fstr()?;
    r.skip(6)?;
    let n = r.count(20)?;
    r.skip(n * 20)?;
    r.skip(1)?;
    out.props = r.props(0)?;

    // The rest is extra data the game appends; failures here only hide the keybinds view.
    let mut r2 = Reader { d: &raw, o: r.o };
    if let Ok(p) = r2.skip(5).and_then(|_| r2.props(0)) {
        out.input_props = p;
        if let Ok(k) = r2.key_profiles() {
            out.key_profiles = k;
        }
    }
    Ok(out)
}

struct Reader<'a> {
    d: &'a [u8],
    o: usize,
}

impl Reader<'_> {
    fn left(&self) -> usize {
        self.d.len().saturating_sub(self.o)
    }
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        if n > self.left() {
            return Err(format!("unexpected end of data at {}", self.o));
        }
        let s = &self.d[self.o..self.o + n];
        self.o += n;
        Ok(s)
    }
    fn skip(&mut self, n: usize) -> Result<(), String> {
        self.take(n).map(|_| ())
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn arr<const N: usize>(&mut self) -> Result<[u8; N], String> {
        Ok(self.take(N)?.try_into().unwrap())
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.arr()?))
    }
    /// A count of items that each take at least `min_size` bytes.
    fn count(&mut self, min_size: usize) -> Result<usize, String> {
        let n = self.i32()?;
        if n < 0 || (n as usize).saturating_mul(min_size.max(1)) > self.left() {
            return Err(format!("bad count {n} at {}", self.o - 4));
        }
        Ok(n as usize)
    }
    fn fstr(&mut self) -> Result<String, String> {
        let n = self.i32()?;
        if n == 0 {
            return Ok(String::new());
        }
        if n > 0 {
            let b = self.take(n as usize)?;
            let b = b.strip_suffix(&[0]).unwrap_or(b);
            // Latin-1.
            return Ok(b.iter().map(|&c| c as char).collect());
        }
        let units = (n as i64).unsigned_abs() as usize;
        let b = self.take(units.saturating_mul(2))?;
        let mut w: Vec<u16> = b
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        if w.last() == Some(&0) {
            w.pop();
        }
        Ok(String::from_utf16_lossy(&w))
    }

    /// FPropertyTypeName: name plus nested parameters.
    fn type_name(&mut self, depth: usize) -> Result<TypeName, String> {
        if depth > MAX_DEPTH {
            return Err("type name nests too deep".into());
        }
        let name = self.fstr()?;
        let n = self.count(8)?;
        let mut params = Vec::with_capacity(n);
        for _ in 0..n {
            params.push(self.type_name(depth + 1)?);
        }
        Ok(TypeName { name, params })
    }

    fn props(&mut self, depth: usize) -> Result<Vec<Prop>, String> {
        if depth > MAX_DEPTH {
            return Err("properties nest too deep".into());
        }
        let mut out = Vec::new();
        loop {
            let name = self.fstr()?;
            if name.is_empty() || name == "None" {
                return Ok(out);
            }
            let ty = self.type_name(0)?;
            let size = self.i32()?;
            if size < 0 || size as usize > self.left() {
                return Err(format!("property {name} has bad size {size}"));
            }
            let flags = self.u8()?;
            if flags & 0x01 != 0 {
                self.skip(4)?; // array index
            }
            if flags & 0x02 != 0 {
                self.skip(16)?; // property guid
            }
            if flags & 0x04 != 0 {
                let ext = self.u8()?;
                if ext & 0x02 != 0 {
                    self.skip(1)?;
                }
            }
            let start = self.o;
            let end = start + size as usize;
            let value = if ty.name == "BoolProperty" {
                Value::Bool(flags & 0x10 != 0)
            } else {
                let mut sub = Reader {
                    d: &self.d[..end],
                    o: start,
                };
                sub.value(&ty, depth + 1, Some(size as usize))
                    .unwrap_or_else(Value::Unreadable)
            };
            self.o = end;
            out.push(Prop {
                name,
                ty: ty.to_string(),
                value,
            });
        }
    }

    /// One value of type `ty`. `size` is known for tagged values, `None` inside containers.
    fn value(&mut self, ty: &TypeName, depth: usize, size: Option<usize>) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err("values nest too deep".into());
        }
        Ok(match ty.name.as_str() {
            "BoolProperty" => Value::Bool(self.u8()? != 0),
            "Int8Property" => Value::Int(self.u8()? as i8 as i64),
            "Int16Property" => Value::Int(i16::from_le_bytes(self.arr()?) as i64),
            "UInt16Property" => Value::Int(u16::from_le_bytes(self.arr()?) as i64),
            "IntProperty" => Value::Int(self.i32()? as i64),
            "UInt32Property" => Value::Int(u32::from_le_bytes(self.arr()?) as i64),
            "Int64Property" => Value::Int(i64::from_le_bytes(self.arr()?)),
            "UInt64Property" => Value::Int(u64::from_le_bytes(self.arr()?) as i64),
            "FloatProperty" => Value::Float(f32::from_le_bytes(self.arr()?) as f64),
            "DoubleProperty" => Value::Float(f64::from_le_bytes(self.arr()?)),
            "StrProperty" | "NameProperty" | "EnumProperty" => Value::Str(self.fstr()?),
            "ByteProperty" => {
                let is_enum = ty.params.first().is_some_and(|p| p.name != "None");
                if is_enum {
                    Value::Str(self.fstr()?)
                } else {
                    Value::Int(self.u8()? as i64)
                }
            }
            "StructProperty" => {
                let sname = ty.params.first().map(|p| p.name.as_str()).unwrap_or("");
                self.struct_value(sname, depth, size)?
            }
            "ArrayProperty" => {
                let inner = ty.params.first().ok_or("array without item type")?;
                let n = self.count(1)?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(self.value(inner, depth + 1, None)?);
                }
                Value::Array(v)
            }
            "SetProperty" => {
                let inner = ty.params.first().ok_or("set without item type")?;
                let removed = self.count(1)?;
                for _ in 0..removed {
                    self.value(inner, depth + 1, None)?;
                }
                let n = self.count(1)?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(self.value(inner, depth + 1, None)?);
                }
                Value::Array(v)
            }
            "MapProperty" => {
                let (k, vt) = match ty.params.as_slice() {
                    [k, v, ..] => (k, v),
                    _ => return Err("map without key/value types".into()),
                };
                let removed = self.count(1)?;
                for _ in 0..removed {
                    self.value(k, depth + 1, None)?;
                }
                let n = self.count(1)?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    let key = self.value(k, depth + 1, None)?;
                    let val = self.value(vt, depth + 1, None)?;
                    v.push((key, val));
                }
                Value::Map(v)
            }
            other => match size {
                Some(n) => {
                    self.skip(n)?;
                    Value::Unreadable(other.to_string())
                }
                None => return Err(format!("can't read {other} inside a container")),
            },
        })
    }

    fn struct_value(
        &mut self,
        name: &str,
        depth: usize,
        size: Option<usize>,
    ) -> Result<Value, String> {
        let floats = |r: &mut Self, n: usize, double: bool| -> Result<Value, String> {
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                v.push(Value::Float(if double {
                    f64::from_le_bytes(r.arr()?)
                } else {
                    f32::from_le_bytes(r.arr()?) as f64
                }));
            }
            Ok(Value::Array(v))
        };
        Ok(match name {
            "Guid" => {
                let b = self.take(16)?;
                Value::Str(b.iter().map(|x| format!("{x:02x}")).collect())
            }
            "DateTime" | "Timespan" => Value::Int(i64::from_le_bytes(self.arr()?)),
            "LinearColor" => floats(self, 4, false)?,
            "Vector2D" => floats(self, 2, true)?,
            "Vector" | "Rotator" => floats(self, 3, true)?,
            "Quat" => floats(self, 4, true)?,
            "Color" => Value::Array(
                self.take(4)?
                    .iter()
                    .map(|&b| Value::Int(b as i64))
                    .collect(),
            ),
            "IntPoint" => Value::Array(vec![
                Value::Int(self.i32()? as i64),
                Value::Int(self.i32()? as i64),
            ]),
            "GameplayTagContainer" => {
                let n = self.count(4)?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(Value::Str(self.fstr()?));
                }
                Value::Array(v)
            }
            _ => match self.props(depth + 1) {
                Ok(p) => Value::Struct(p),
                Err(e) if size.is_some() => Value::Unreadable(format!("{name}: {e}")),
                Err(e) => return Err(e),
            },
        })
    }

    fn key_profiles(&mut self) -> Result<Vec<KeyProfile>, String> {
        self.skip(8)?;
        let n = self.count(8)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            let class = self.fstr()?;
            if !class.contains("MappableKeyProfile") {
                return Err(format!("unexpected key profile class {class:?}"));
            }
            let _object = self.fstr()?;
            let m = self.count(16)?;
            let mut mappings = Vec::with_capacity(m);
            for _ in 0..m {
                let action = self.fstr()?;
                let key = self.fstr()?;
                let _platform = self.fstr()?;
                let device = self.fstr()?;
                // Rest of FHardwareDeviceIdentifier (primary type, supported-features mask),
                // then the key slot. Inferred from real files: KBM is always `1, 3`
                // (keypress | pointer).
                let device_type = self.u8()?;
                let _features = self.i32()?;
                let slot = self.u8()?;
                mappings.push(KeyMapping {
                    action,
                    key,
                    device,
                    device_type,
                    slot,
                });
            }
            let identifier = self.fstr()?;
            out.push(KeyProfile {
                identifier,
                mappings,
            });
        }
        Ok(out)
    }
}

struct TypeName {
    name: String,
    params: Vec<TypeName>,
}

impl std::fmt::Display for TypeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)?;
        if !self.params.is_empty() {
            f.write_str("(")?;
            for (i, p) in self.params.iter().enumerate() {
                if i > 0 {
                    f.write_str(",")?;
                }
                write!(f, "{p}")?;
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // ---- tiny writer for synthetic save files ----
    pub struct W(pub Vec<u8>);
    impl W {
        pub fn i32(&mut self, v: i32) -> &mut Self {
            self.0.extend_from_slice(&v.to_le_bytes());
            self
        }
        pub fn u8(&mut self, v: u8) -> &mut Self {
            self.0.push(v);
            self
        }
        pub fn s(&mut self, v: &str) -> &mut Self {
            if v.is_ascii() {
                self.i32(v.len() as i32 + 1);
                self.0.extend_from_slice(v.as_bytes());
                self.0.push(0);
            } else {
                let w: Vec<u16> = v.encode_utf16().chain([0]).collect();
                self.i32(-(w.len() as i32));
                for u in w {
                    self.0.extend_from_slice(&u.to_le_bytes());
                }
            }
            self
        }
        /// Type name without params.
        pub fn t(&mut self, name: &str) -> &mut Self {
            self.s(name).i32(0)
        }
        pub fn float(&mut self, name: &str, v: f32) -> &mut Self {
            self.s(name).t("FloatProperty").i32(4).u8(0);
            self.0.extend_from_slice(&v.to_le_bytes());
            self
        }
        pub fn boolean(&mut self, name: &str, v: bool) -> &mut Self {
            self.s(name)
                .t("BoolProperty")
                .i32(0)
                .u8(if v { 0x10 } else { 0 })
        }
        pub fn enum_(&mut self, name: &str, en: &str, v: &str) -> &mut Self {
            let mut body = W(Vec::new());
            body.s(v);
            self.s(name).s("EnumProperty").i32(2);
            self.s(en).i32(1).t("/Script/FortniteGame");
            self.t("ByteProperty");
            self.i32(body.0.len() as i32).u8(0);
            self.0.extend_from_slice(&body.0);
            self
        }
    }

    /// A small but structurally faithful `ClientSettings.Sav`, zlib-wrapped like the real one.
    pub fn sample_sav(sens: f32, edit_on_release: bool) -> Vec<u8> {
        let mut w = W(Vec::new());
        w.i32(0xA2189DE9u32 as i32).i32(522).i32(1018);
        w.0.extend_from_slice(&[6, 0, 0, 0, 0, 0]);
        w.i32(61384392).s("++Fortnite+Release-44.00");
        w.i32(95).u8(1).u8(3).i32(1);
        w.0.extend_from_slice(&[0xAB; 16]);
        w.i32(3).u8(0);
        w.float("MouseSensitivityX", sens)
            .float("MouseSensitivityY", sens)
            .float("TargetingSlow", 0.352)
            .boolean("bEditConfirmOnReleaseEnabled", edit_on_release)
            .enum_(
                "ColorBlindMode",
                "EColorBlindMode",
                "EColorBlindMode::Tritanope",
            );
        // Map<Name, Float> volumes.
        let mut body = W(Vec::new());
        body.i32(0)
            .i32(1)
            .s("CB_Slider_Main")
            .0
            .extend_from_slice(&0.5f32.to_le_bytes());
        w.s("BusNameVolumesMap")
            .s("MapProperty")
            .i32(2)
            .t("NameProperty")
            .t("FloatProperty");
        w.i32(body.0.len() as i32).u8(0);
        w.0.extend_from_slice(&body.0);
        // Native struct the reader knows.
        let mut tags = W(Vec::new());
        tags.i32(1).s("Tutorial.Seen");
        w.s("SeenOnboardingTutorials").s("StructProperty").i32(1);
        w.s("GameplayTagContainer").i32(1).t("/Script/GameplayTags");
        w.i32(tags.0.len() as i32).u8(0x08);
        w.0.extend_from_slice(&tags.0);
        // Unknown type with a known size is skipped, not fatal.
        w.s("Mystery").t("TextProperty").i32(3).u8(0);
        w.0.extend_from_slice(&[1, 2, 3]);
        w.s("None");
        // Enhanced Input block.
        w.0.extend_from_slice(&[0; 5]);
        w.s("CurrentProfileIdentifierString").t("StrProperty");
        let mut body = W(Vec::new());
        body.s("ConfigG_Athena");
        w.i32(body.0.len() as i32).u8(0);
        w.0.extend_from_slice(&body.0);
        w.s("None");
        w.i32(0).i32(2).i32(2);
        for (ident, key) in [
            ("InputUserSettings.Profiles.Default", "F"),
            ("ConfigG_Athena", "х"),
        ] {
            w.s("/Script/FortniteGame.FortEnhancedPlayerMappableKeyProfile")
                .s("FortEnhancedPlayerMappableKeyProfile_1")
                .i32(1)
                .s("AutoRun")
                .s(key)
                .s("WindowsApplication")
                .s("KBM")
                .u8(1)
                .i32(3)
                .u8(1)
                .s(ident);
        }
        let raw = w.0;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut z, &raw).unwrap();
        let packed = z.finish().unwrap();
        let mut out = b"ECFD".to_vec();
        out.extend_from_slice(&63001u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&packed);
        out
    }

    #[test]
    fn parses_synthetic_settings() {
        let s = parse(&sample_sav(0.064, true)).unwrap();
        assert_eq!(s.branch, "++Fortnite+Release-44.00");
        assert!((s.get("MouseSensitivityX").unwrap().as_f64().unwrap() - 0.064).abs() < 1e-6);
        assert_eq!(
            s.get("bEditConfirmOnReleaseEnabled"),
            Some(&Value::Bool(true))
        );
        assert_eq!(
            s.get("ColorBlindMode").and_then(Value::as_str),
            Some("EColorBlindMode::Tritanope")
        );
        match s.get("BusNameVolumesMap") {
            Some(Value::Map(m)) => assert_eq!(m[0].0, Value::Str("CB_Slider_Main".into())),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            s.get("SeenOnboardingTutorials"),
            Some(&Value::Array(vec![Value::Str("Tutorial.Seen".into())]))
        );
        assert!(matches!(s.get("Mystery"), Some(Value::Unreadable(_))));
        assert_eq!(s.key_profiles.len(), 2);
        let cur = s.current_key_profile().unwrap();
        assert_eq!(cur.identifier, "ConfigG_Athena");
        assert_eq!(cur.mappings[0].key, "х");
        assert_eq!(cur.mappings[0].device, "KBM");
        assert_eq!((cur.mappings[0].device_type, cur.mappings[0].slot), (1, 1));
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert!(parse(b"").is_err());
        assert!(parse(b"ECFD\0\0\0\0\x01\0\0\0\xff\xff\xff\x7fxx").is_err());
        let good = sample_sav(0.05, false);
        // Every truncation must fail cleanly or parse partially, never panic.
        let raw = decompress(&good).unwrap();
        for cut in (0..raw.len()).step_by(7) {
            let _ = parse(&raw[..cut]);
        }
        let mut flipped = raw.clone();
        for i in (0..flipped.len()).step_by(13) {
            flipped[i] ^= 0x5A;
            let _ = parse(&flipped);
        }
    }

    /// Runs against a real downloaded file when one is around (not in CI).
    #[test]
    fn parses_real_file_if_present() {
        let Ok(dir) = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/backups/probe"))
        else {
            return;
        };
        for e in dir.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "Sav") {
                let s = parse(&std::fs::read(&p).unwrap()).unwrap();
                assert!(s.get("MouseSensitivityX").is_some(), "{p:?}");
                assert!(!s.key_profiles.is_empty(), "{p:?}");
            }
        }
    }
}
