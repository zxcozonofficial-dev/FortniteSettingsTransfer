//! Turns a parsed `ClientSettings.Sav` into labelled rows grouped by tab, for the preset viewer.
//! Pure data → strings; no UI code here.

use std::collections::{BTreeMap, HashMap};

use crate::sav::{KeyProfile, SaveData, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Overview,
    Sensitivity,
    Keybinds,
    BuildEdit,
    Hud,
    Audio,
    All,
}

impl Tab {
    pub const ALL: [Tab; 7] = [
        Tab::Overview,
        Tab::Sensitivity,
        Tab::Keybinds,
        Tab::BuildEdit,
        Tab::Hud,
        Tab::Audio,
        Tab::All,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Sensitivity => "Sensitivity",
            Tab::Keybinds => "Keybinds",
            Tab::BuildEdit => "Build & Edit",
            Tab::Hud => "HUD & Visuals",
            Tab::Audio => "Audio",
            Tab::All => "All settings",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Stable id for comparing two files (`MouseSensitivityX`, `key:AutoRun`, …).
    pub id: String,
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub tab: Tab,
    pub title: String,
    pub note: Option<String>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingsView {
    /// `Fortnite 44.00`.
    pub version: String,
    pub groups: Vec<Group>,
}

impl SettingsView {
    pub fn tab(&self, tab: Tab) -> impl Iterator<Item = &Group> {
        self.groups.iter().filter(move |g| g.tab == tab)
    }

    pub fn row_count(&self, tab: Tab) -> usize {
        self.tab(tab).map(|g| g.rows.len()).sum()
    }

    /// id → value for every row (first one wins), used to compare two files.
    pub fn values(&self) -> HashMap<&str, &str> {
        let mut m = HashMap::new();
        for g in &self.groups {
            for r in &g.rows {
                m.entry(r.id.as_str()).or_insert(r.value.as_str());
            }
        }
        m
    }
}

#[derive(Clone, Copy)]
enum Fmt {
    /// 0.0375 → 3.8 %
    Pct,
    /// 0.53 → 53 %
    Vol,
    /// 1.45 → 1.45×
    Mult,
    Secs,
    Deg,
    Num,
    Raw,
}

/// (property, tab, group, label, format)
const KNOWN: &[(&str, Tab, &str, &str, Fmt)] = &[
    (
        "MouseSensitivityX",
        Tab::Sensitivity,
        "Mouse",
        "X-axis sensitivity",
        Fmt::Pct,
    ),
    (
        "MouseSensitivityY",
        Tab::Sensitivity,
        "Mouse",
        "Y-axis sensitivity",
        Fmt::Pct,
    ),
    (
        "TargetingSlow",
        Tab::Sensitivity,
        "Mouse",
        "Targeting sensitivity (ADS)",
        Fmt::Pct,
    ),
    (
        "ScopedSlow",
        Tab::Sensitivity,
        "Mouse",
        "Scope sensitivity",
        Fmt::Pct,
    ),
    (
        "EditingMultiplier",
        Tab::Sensitivity,
        "Mouse",
        "Edit mode multiplier",
        Fmt::Mult,
    ),
    (
        "MouseZoomScaling",
        Tab::Sensitivity,
        "Mouse",
        "Zoom scaling",
        Fmt::Raw,
    ),
    (
        "MotionTargetingSlow",
        Tab::Sensitivity,
        "Motion (gyro)",
        "Gyro targeting",
        Fmt::Pct,
    ),
    (
        "MotionScopedSlow",
        Tab::Sensitivity,
        "Motion (gyro)",
        "Gyro scope",
        Fmt::Pct,
    ),
    (
        "MotionHarvestingToolSlow",
        Tab::Sensitivity,
        "Motion (gyro)",
        "Gyro harvesting tool",
        Fmt::Pct,
    ),
    (
        "bEditConfirmOnReleaseEnabled",
        Tab::BuildEdit,
        "Editing",
        "Confirm edit on release",
        Fmt::Raw,
    ),
    (
        "bResetConfirmOnReleaseEnabled",
        Tab::BuildEdit,
        "Editing",
        "Confirm reset on release",
        Fmt::Raw,
    ),
    (
        "bQuickEditEnabled",
        Tab::BuildEdit,
        "Editing",
        "Quick edit",
        Fmt::Raw,
    ),
    (
        "EditButtonHoldTime",
        Tab::BuildEdit,
        "Editing",
        "Edit hold time",
        Fmt::Secs,
    ),
    (
        "SimpleEditButtonHoldTime",
        Tab::BuildEdit,
        "Editing",
        "Simple edit hold time",
        Fmt::Secs,
    ),
    (
        "bSmartBuildEnabled",
        Tab::BuildEdit,
        "Building",
        "Smart build",
        Fmt::Raw,
    ),
    (
        "bDisablePreEditsWhenPlacingBuilding",
        Tab::BuildEdit,
        "Building",
        "Disable pre-edits",
        Fmt::Raw,
    ),
    (
        "bEnableTryBuildOnFocus",
        Tab::BuildEdit,
        "Building",
        "Build on focus",
        Fmt::Raw,
    ),
    (
        "BuildingTweakZone",
        Tab::BuildEdit,
        "Building",
        "Build tweak zone",
        Fmt::Raw,
    ),
    (
        "CombatTweakZone",
        Tab::BuildEdit,
        "Building",
        "Combat tweak zone",
        Fmt::Raw,
    ),
    (
        "TweakZoneScale",
        Tab::BuildEdit,
        "Building",
        "Tweak zone scale",
        Fmt::Mult,
    ),
    (
        "TweakZoneOverlap",
        Tab::BuildEdit,
        "Building",
        "Tweak zone overlap",
        Fmt::Num,
    ),
    (
        "bQuickWeaponInstantToggleEnabled",
        Tab::BuildEdit,
        "Gameplay",
        "Instant weapon toggle",
        Fmt::Raw,
    ),
    (
        "bUseHoldToSwapPickup",
        Tab::BuildEdit,
        "Gameplay",
        "Hold to swap pickup",
        Fmt::Raw,
    ),
    (
        "SlideButtonHoldTime",
        Tab::BuildEdit,
        "Gameplay",
        "Slide hold time",
        Fmt::Secs,
    ),
    (
        "bForceFeedbackEnabled",
        Tab::BuildEdit,
        "Gameplay",
        "Vibration",
        Fmt::Raw,
    ),
    (
        "bContextTutorialEnabled",
        Tab::BuildEdit,
        "Gameplay",
        "Context tutorials",
        Fmt::Raw,
    ),
    (
        "FirstPersonFieldOfView",
        Tab::BuildEdit,
        "Gameplay",
        "First-person field of view",
        Fmt::Deg,
    ),
    (
        "ColorBlindMode",
        Tab::Hud,
        "Visuals",
        "Color blind mode",
        Fmt::Raw,
    ),
    (
        "ColorBlindStrength",
        Tab::Hud,
        "Visuals",
        "Color blind strength",
        Fmt::Num,
    ),
    (
        "HitFeedbackMode",
        Tab::Hud,
        "Visuals",
        "Hit feedback",
        Fmt::Raw,
    ),
    ("MasterVolume", Tab::Audio, "Volume", "Master", Fmt::Vol),
    (
        "SoundFXVolume",
        Tab::Audio,
        "Volume",
        "Sound effects",
        Fmt::Vol,
    ),
    (
        "VoiceChatMethod",
        Tab::Audio,
        "Voice chat",
        "Voice chat method",
        Fmt::Raw,
    ),
    (
        "bEnableVoiceChatPTT",
        Tab::Audio,
        "Voice chat",
        "Push to talk",
        Fmt::Raw,
    ),
    (
        "VoiceChatOpenMicSelfMuted",
        Tab::Audio,
        "Voice chat",
        "Open mic muted",
        Fmt::Raw,
    ),
];

pub fn build(s: &SaveData) -> SettingsView {
    let mut v = SettingsView {
        version: version_label(&s.branch),
        groups: Vec::new(),
    };
    let mut groups: Vec<Group> = Vec::new();
    let mut push = |tab: Tab, group: &str, row: Row| {
        if let Some(g) = groups.iter_mut().find(|g| g.tab == tab && g.title == group) {
            g.rows.push(row);
        } else {
            groups.push(Group {
                tab,
                title: group.to_string(),
                note: None,
                rows: vec![row],
            });
        }
    };

    for &(name, tab, group, label, fmt) in KNOWN {
        if let Some(val) = s.get(name) {
            push(tab, group, row(name, label, fmt_value(val, fmt)));
        }
    }

    // Controller sensitivity: flatten GamepadUserOptions.
    if let Some(Value::Struct(opts)) = s.get("GamepadUserOptions") {
        for sub in opts {
            if let Value::Struct(fields) = &sub.value {
                for f in fields {
                    let fmt = if f.name.contains("Multiplier") {
                        Fmt::Mult
                    } else {
                        Fmt::Raw
                    };
                    if let Some(text) = scalar(&f.value, fmt) {
                        push(
                            Tab::Sensitivity,
                            "Controller",
                            row(
                                &format!("Gamepad.{}", f.name),
                                &gamepad_label(&f.name),
                                text,
                            ),
                        );
                    }
                }
            }
        }
    }

    // Volume sliders.
    if let Some(Value::Map(m)) = s.get("BusNameVolumesMap") {
        for (k, val) in m {
            if let (Some(k), Some(text)) = (k.as_str(), scalar(val, Fmt::Vol)) {
                let label = humanize(k.trim_start_matches("CB_Slider_"));
                push(Tab::Audio, "Mixer", row(&format!("Bus.{k}"), &label, text));
            }
        }
    }

    // Quickbar preferred items.
    if let Some(Value::Map(m)) = s.get("UserHUDQuickbarSlotPreferredItemTypes") {
        for (k, val) in m {
            if let (Some(n), Some(t)) = (k.as_f64(), val.as_str()) {
                push(
                    Tab::Hud,
                    "Preferred quickbar items",
                    row(
                        &format!("Quickbar.{n}"),
                        &format!("Slot {n}"),
                        enum_label(t),
                    ),
                );
            }
        }
    }

    // HUD elements: defaults, overridden by explicit visibility choices.
    let mut hud: BTreeMap<String, bool> = BTreeMap::new();
    for name in ["UserHUDDefaultMappings", "UserHUDVisibiltyMappings"] {
        if let Some(Value::Map(m)) = s.get(name) {
            for (k, val) in m {
                if let (Some(tag), Some(on)) = (gameplay_tag(k), val.as_bool()) {
                    hud.insert(tag, on);
                }
            }
        }
    }
    for (tag, on) in hud {
        let label = tag
            .trim_start_matches("HUD.")
            .split('.')
            .map(humanize)
            .collect::<Vec<_>>()
            .join(" · ");
        let value = if on { "Shown" } else { "Hidden" };
        push(
            Tab::Hud,
            "HUD elements",
            row(&format!("HUD.{tag}"), &label, value.into()),
        );
    }
    if let Some(Value::Array(layouts)) = s.get("CustomHUDLayoutData") {
        let entries: usize = layouts
            .iter()
            .filter_map(|l| match l.field("LayoutEntries") {
                Some(Value::Array(e)) => Some(e.len()),
                _ => None,
            })
            .sum();
        let value = if entries == 0 {
            "Default layout".to_string()
        } else {
            format!("{entries} moved elements")
        };
        push(
            Tab::Hud,
            "Visuals",
            row("CustomHUDLayoutData", "Custom HUD layout", value),
        );
    }

    // Keyboard & mouse keys the player changed.
    let profile = s.current_key_profile();
    let kbm: Vec<_> = profile
        .map(|p| {
            p.mappings
                .iter()
                .filter(|m| m.device_type != 2 && m.device != "Gamepad")
                .collect()
        })
        .unwrap_or_default();
    let mut kbm_group = Group {
        tab: Tab::Keybinds,
        title: "Keyboard & mouse".into(),
        note: Some(match profile {
            Some(p) => format!(
                "Only keys you changed are stored; the rest use Fortnite's defaults. Profile: {}.",
                profile_label(p)
            ),
            None => "This file has no keyboard profile the app could read.".into(),
        }),
        rows: Vec::new(),
    };
    for m in &kbm {
        let (id, label) = match m.slot {
            0 => (format!("Key.{}", m.action), humanize(&m.action)),
            n => (
                format!("Key.{}.{n}", m.action),
                format!("{} (key {})", humanize(&m.action), n + 1),
            ),
        };
        kbm_group.rows.push(row(&id, &label, key_label(&m.key)));
    }
    if kbm_group.rows.is_empty() && profile.is_some() {
        kbm_group
            .rows
            .push(row("Key.none", "Changed keys", "None (all default)".into()));
    }
    groups.push(kbm_group);

    // Custom controller layout.
    if let Some(Value::Array(binds)) = s.get("CustomGamepadActionBindings") {
        let mut g = Group {
            tab: Tab::Keybinds,
            title: "Controller (custom layout)".into(),
            note: None,
            rows: Vec::new(),
        };
        for b in binds {
            let Some(action) = b.field("ActionName").and_then(Value::as_str) else {
                continue;
            };
            let keys: Vec<String> = ["KeyBind1", "KeyBind2"]
                .iter()
                .filter_map(|k| b.field(k)?.field("KeyName")?.as_str())
                .filter(|k| *k != "None" && !k.is_empty())
                .map(key_label)
                .collect();
            if keys.is_empty() {
                continue;
            }
            let label = pad_action_label(action);
            let id = format!("Pad.{action}");
            if g.rows.iter().any(|r| r.id == id) {
                continue;
            }
            g.rows.push(row(&id, &label, keys.join(", ")));
        }
        if !g.rows.is_empty() {
            groups.push(g);
        }
    }

    // Overview: the numbers people actually compare.
    let mut overview = Vec::new();
    let pick = |id: &str| {
        groups
            .iter()
            .flat_map(|g| &g.rows)
            .find(|r| r.id == id)
            .cloned()
    };
    for (id, label) in [
        ("MouseSensitivityX", "Mouse X sensitivity"),
        ("MouseSensitivityY", "Mouse Y sensitivity"),
        ("TargetingSlow", "Targeting (ADS)"),
        ("ScopedSlow", "Scope"),
        ("EditingMultiplier", "Edit mode multiplier"),
        ("bEditConfirmOnReleaseEnabled", "Confirm edit on release"),
        (
            "Gamepad.LookSensitivityPreset",
            "Controller look sensitivity",
        ),
        ("ColorBlindMode", "Color blind mode"),
        ("Bus.CB_Slider_Main", "Main volume"),
    ] {
        if let Some(mut r) = pick(id) {
            r.label = label.into();
            overview.push(r);
        }
    }
    overview.push(row(
        "Overview.Keys",
        "Changed keyboard keys",
        kbm.len().to_string(),
    ));
    groups.insert(
        0,
        Group {
            tab: Tab::Overview,
            title: "At a glance".into(),
            note: None,
            rows: overview,
        },
    );

    // Everything with a simple value, by raw name.
    let mut all = Group {
        tab: Tab::All,
        title: "Every stored value".into(),
        note: Some("Everything the file stores. Hover a row for Fortnite's internal name.".into()),
        rows: Vec::new(),
    };
    let mut rows: Vec<Row> = s
        .props
        .iter()
        .map(|p| {
            let known = KNOWN.iter().find(|k| k.0 == p.name);
            let fmt = known.map(|k| k.4).unwrap_or(Fmt::Raw);
            let label = known
                .map(|k| k.3.to_string())
                .unwrap_or_else(|| humanize(&p.name));
            let value = scalar(&p.value, fmt).unwrap_or_else(|| match &p.value {
                Value::Array(a) => count(a.len(), "item"),
                Value::Map(m) => count(m.len(), "entry"),
                Value::Struct(f) => count(f.len(), "field"),
                _ => "(not readable)".into(),
            });
            row(&format!("Raw.{}", p.name), &label, value)
        })
        .collect();
    rows.sort_by_key(|r| r.label.to_lowercase());
    all.rows = rows;
    groups.push(all);

    v.groups = groups;
    v
}

fn count(n: usize, what: &str) -> String {
    match (n, what) {
        (1, _) => format!("1 {what}"),
        (_, "entry") => format!("{n} entries"),
        _ => format!("{n} {what}s"),
    }
}

fn gamepad_label(name: &str) -> String {
    match name {
        "LookSensitivityPreset" => "Look sensitivity".into(),
        "LookSensitivityPresetAds" => "ADS look sensitivity".into(),
        "LookBuildModeMultiplier" => "Build mode multiplier".into(),
        "LookEditModeMultiplier" => "Edit mode multiplier".into(),
        "bUseAdvancedOptions" => "Advanced options".into(),
        _ => humanize(name),
    }
}

/// `GamepadSelectNextWeapon` → `Select Next Weapon`, `Trait.HighTower.Power.Type.Utility` →
/// `High Tower Power Type Utility`.
fn pad_action_label(action: &str) -> String {
    let a = action.trim_start_matches("Trait.");
    let a = a.strip_prefix("Gamepad").unwrap_or(a);
    let a = a.strip_suffix("Gamepad").unwrap_or(a);
    a.split('.').map(humanize).collect::<Vec<_>>().join(" ")
}

fn row(id: &str, label: &str, value: String) -> Row {
    Row {
        id: id.to_string(),
        label: label.to_string(),
        value,
    }
}

fn version_label(branch: &str) -> String {
    match branch.rsplit_once("Release-") {
        Some((_, v)) => format!("Fortnite {v}"),
        None if branch.is_empty() => "Fortnite".into(),
        None => branch.trim_start_matches('+').replace('+', " "),
    }
}

fn profile_label(p: &KeyProfile) -> String {
    let id = p
        .identifier
        .trim_start_matches("InputUserSettings.Profiles.");
    humanize(id)
}

fn gameplay_tag(v: &Value) -> Option<String> {
    v.field("TagName")?.as_str().map(str::to_string)
}

fn fmt_value(v: &Value, fmt: Fmt) -> String {
    scalar(v, fmt).unwrap_or_else(|| "(not readable)".into())
}

fn trim_num(x: f64, decimals: usize) -> String {
    let s = format!("{x:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn scalar(v: &Value, fmt: Fmt) -> Option<String> {
    Some(match v {
        Value::Bool(b) => if *b { "On" } else { "Off" }.to_string(),
        Value::Str(s) if s.contains("::") => enum_label(s),
        Value::Str(s) if s.is_empty() => "(empty)".into(),
        Value::Str(s) => {
            if s.chars().count() > 80 {
                format!("{}…", s.chars().take(80).collect::<String>())
            } else {
                s.clone()
            }
        }
        Value::Int(i) => i.to_string(),
        Value::Float(f) => match fmt {
            Fmt::Pct => format!("{}%", trim_num(f * 100.0, 1)),
            Fmt::Vol => format!("{}%", (f * 100.0).round()),
            Fmt::Mult => format!("{}×", trim_num(*f, 2)),
            Fmt::Secs => format!("{} s", trim_num(*f, 2)),
            Fmt::Deg => format!("{}°", trim_num(*f, 0)),
            Fmt::Num | Fmt::Raw => trim_num(*f, 3),
        },
        _ => return None,
    })
}

/// `EFortGamepadSensitivity::Fast` → `Fast`, `EPreferred::SniperAndBow` → `Sniper And Bow`.
fn enum_label(s: &str) -> String {
    humanize(s.rsplit("::").next().unwrap_or(s))
}

/// `bQuickEditEnabled` → `Quick Edit Enabled`, `Valet_Rock_Boost` → `Valet Rock Boost`.
pub fn humanize(s: &str) -> String {
    let s = s
        .strip_prefix('b')
        .filter(|r| r.starts_with(char::is_uppercase))
        .unwrap_or(s);
    // `InitialbToggleDoubleTapAutorunMobile`: a bool prefix glued inside the name.
    let fixed;
    let s = match s
        .strip_prefix("Initialb")
        .filter(|r| r.starts_with(char::is_uppercase))
    {
        Some(rest) => {
            fixed = format!("Initial{rest}");
            fixed.as_str()
        }
        None => s,
    };
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            continue;
        }
        if i > 0 && c.is_uppercase() && !out.ends_with(' ') {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                out.push(' ');
            }
        }
        out.push(c);
    }
    out.trim().to_string()
}

/// Unreal key names as people say them.
pub fn key_label(key: &str) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("LeftMouseButton", "Left mouse"),
        ("RightMouseButton", "Right mouse"),
        ("MiddleMouseButton", "Middle mouse"),
        ("ThumbMouseButton", "Mouse 4"),
        ("ThumbMouseButton2", "Mouse 5"),
        ("MouseScrollUp", "Wheel up"),
        ("MouseScrollDown", "Wheel down"),
        ("SpaceBar", "Space"),
        ("LeftShift", "Left Shift"),
        ("RightShift", "Right Shift"),
        ("LeftControl", "Left Ctrl"),
        ("RightControl", "Right Ctrl"),
        ("LeftAlt", "Left Alt"),
        ("RightAlt", "Right Alt"),
        ("CapsLock", "Caps Lock"),
        ("Escape", "Esc"),
        ("BackSpace", "Backspace"),
        ("Tilde", "`"),
        ("Zero", "0"),
        ("One", "1"),
        ("Two", "2"),
        ("Three", "3"),
        ("Four", "4"),
        ("Five", "5"),
        ("Six", "6"),
        ("Seven", "7"),
        ("Eight", "8"),
        ("Nine", "9"),
        ("Gamepad_FaceButton_Bottom", "A / Cross"),
        ("Gamepad_FaceButton_Right", "B / Circle"),
        ("Gamepad_FaceButton_Left", "X / Square"),
        ("Gamepad_FaceButton_Top", "Y / Triangle"),
        ("Gamepad_LeftShoulder", "LB / L1"),
        ("Gamepad_RightShoulder", "RB / R1"),
        ("Gamepad_LeftTrigger", "LT / L2"),
        ("Gamepad_RightTrigger", "RT / R2"),
        ("Gamepad_LeftThumbstick", "Left stick press"),
        ("Gamepad_RightThumbstick", "Right stick press"),
        ("Gamepad_DPad_Up", "D-pad up"),
        ("Gamepad_DPad_Down", "D-pad down"),
        ("Gamepad_DPad_Left", "D-pad left"),
        ("Gamepad_DPad_Right", "D-pad right"),
        ("Gamepad_Special_Left", "View / Share"),
        ("Gamepad_Special_Right", "Menu / Options"),
    ];
    if let Some((_, n)) = NAMES.iter().find(|(k, _)| *k == key) {
        return n.to_string();
    }
    if key.is_empty() || key == "None" {
        return "—".into();
    }
    if key.chars().count() == 1 {
        // A letter key bound while a Russian layout was active (looks just like a Latin one).
        let cyrillic = key.chars().all(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
        let up = key.to_uppercase();
        return if cyrillic {
            format!("{up} (RU layout)")
        } else {
            up
        };
    }
    if let Some(rest) = key.strip_prefix("NumPad") {
        return format!("Num {}", key_label(rest));
    }
    humanize(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sav;

    #[test]
    fn labels_read_like_the_game() {
        assert_eq!(humanize("bQuickEditEnabled"), "Quick Edit Enabled");
        assert_eq!(humanize("Valet_Rock_Boost"), "Valet Rock Boost");
        assert_eq!(
            humanize("LookSensitivityPresetAds"),
            "Look Sensitivity Preset Ads"
        );
        assert_eq!(humanize("HUDLayout"), "HUD Layout");
        assert_eq!(humanize("blastberry"), "blastberry");
        assert_eq!(
            humanize("InitialbToggleDoubleTapAutorunMobile"),
            "Initial Toggle Double Tap Autorun Mobile"
        );
        assert_eq!(count(1, "item"), "1 item");
        assert_eq!(count(3, "entry"), "3 entries");
        assert_eq!(
            enum_label("EFortPreferredItemSlotItemType::SniperAndBow"),
            "Sniper And Bow"
        );
        assert_eq!(key_label("х"), "Х (RU layout)");
        assert_eq!(key_label("f"), "F");
        assert_eq!(key_label("ThumbMouseButton2"), "Mouse 5");
        assert_eq!(key_label("NumPadOne"), "Num 1");
        assert_eq!(key_label("None"), "—");
        assert_eq!(version_label("++Fortnite+Release-44.00"), "Fortnite 44.00");
        assert_eq!(scalar(&Value::Float(0.0375), Fmt::Pct).unwrap(), "3.8%");
        assert_eq!(scalar(&Value::Float(0.352), Fmt::Pct).unwrap(), "35.2%");
        assert_eq!(scalar(&Value::Float(1.45), Fmt::Mult).unwrap(), "1.45×");
        assert_eq!(scalar(&Value::Float(105.0), Fmt::Deg).unwrap(), "105°");
    }

    #[test]
    fn builds_tabs_from_a_file() {
        let s = sav::parse(&sav::tests::sample_sav(0.064, true)).unwrap();
        let v = build(&s);
        assert_eq!(v.version, "Fortnite 44.00");
        let sens: Vec<_> = v.tab(Tab::Sensitivity).flat_map(|g| &g.rows).collect();
        assert!(
            sens.iter()
                .any(|r| r.label == "X-axis sensitivity" && r.value == "6.4%")
        );
        let keys: Vec<_> = v.tab(Tab::Keybinds).flat_map(|g| &g.rows).collect();
        assert!(
            keys.iter()
                .any(|r| r.label == "Auto Run (key 2)" && r.value == "Х (RU layout)")
        );
        assert!(v.row_count(Tab::Overview) >= 3);
        assert!(v.row_count(Tab::All) >= 5);
        let all: Vec<_> = v.tab(Tab::All).flat_map(|g| &g.rows).collect();
        assert!(all.iter().any(|r| r.id == "Raw.MouseSensitivityX"
            && r.label == "X-axis sensitivity"
            && r.value == "6.4%"));
        assert!(
            all.iter()
                .any(|r| r.id == "Raw.BusNameVolumesMap" && r.label == "Bus Name Volumes Map")
        );
        assert!(
            v.tab(Tab::Audio)
                .flat_map(|g| &g.rows)
                .any(|r| r.value == "50%")
        );
    }

    #[test]
    fn comparing_two_files_finds_the_differences() {
        let a = build(&sav::parse(&sav::tests::sample_sav(0.064, true)).unwrap());
        let b = build(&sav::parse(&sav::tests::sample_sav(0.05, false)).unwrap());
        let (va, vb) = (a.values(), b.values());
        let diff: Vec<_> = va
            .iter()
            .filter(|(k, v)| vb.get(*k) != Some(v))
            .map(|(k, _)| *k)
            .collect();
        assert!(diff.contains(&"MouseSensitivityX"));
        assert!(diff.contains(&"bEditConfirmOnReleaseEnabled"));
        assert!(!diff.contains(&"TargetingSlow"));
    }
}
