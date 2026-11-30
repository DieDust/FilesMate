//! Semantic colors shared by every surface. JSON colors are opaque sRGB #RRGGBB.
use crate::{Skin, ThemeSnapshot};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(u32);
impl Color {
    pub fn new(rgb: u32) -> Result<Self, String> {
        if rgb > 0xffffff {
            return Err("Color exceeds 24-bit RGB".into());
        }
        Ok(Self(rgb))
    }
    pub fn rgb(self) -> u32 {
        self.0
    }
}
impl Serialize for Color {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("#{:06X}", self.0))
    }
}
impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = String::deserialize(d)?;
        if value.len() != 7
            || !value.starts_with('#')
            || !value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        {
            return Err(serde::de::Error::custom("Expected opaque #RRGGBB color"));
        }
        Ok(Self(
            u32::from_str_radix(&value[1..], 16).map_err(serde::de::Error::custom)?,
        ))
    }
}

/// Required semantic roles. Extensions survive import/edit/export without affecting rendering.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Palette {
    pub window: Color,
    pub panel: Color,
    pub floating: Color,
    /// Added compatibly: older schema-1 documents use their window color until exported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<Color>,
    pub text: Color,
    pub secondary_text: Color,
    pub disabled_text: Color,
    pub border: Color,
    pub hover: Color,
    pub selected: Color,
    pub focus: Color,
    pub search_hit: Color,
    pub search_hit_text: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub danger: Color,
    pub folder: Color,
    /// A reference palette for accent derivation. Absent in early schema-1 files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_base: Option<AutoBase>,
    /// Empty means automatic accent linkage. Only explicit editor overrides go here.
    #[serde(deserialize_with = "read_overrides")]
    pub overrides: BTreeSet<String>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoBase {
    pub accent: Color,
    pub panel: Color,
    pub hover: Color,
    pub selected: Color,
    pub search_hit: Color,
    pub on_accent: Color,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}
pub const COLOR_ROLES: [&str; 16] = [
    "window",
    "panel",
    "floating",
    "text",
    "secondary_text",
    "disabled_text",
    "border",
    "hover",
    "selected",
    "focus",
    "search_hit",
    "search_hit_text",
    "accent",
    "on_accent",
    "danger",
    "folder",
];
pub const LINKED_ROLES: [&str; 6] = [
    "hover",
    "selected",
    "focus",
    "search_hit",
    "search_hit_text",
    "on_accent",
];

fn read_overrides<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeSet<String>, D::Error> {
    let roles = Vec::<String>::deserialize(d)?;
    let unique: BTreeSet<_> = roles.iter().cloned().collect();
    if unique.len() != roles.len() {
        return Err(serde::de::Error::custom("Duplicate color override"));
    }
    Ok(unique)
}

impl Palette {
    pub fn color(&self, role: usize) -> Color {
        if role == 16 {
            self.sidebar_color()
        } else {
            self.colors()[role]
        }
    }
    pub fn sidebar_color(&self) -> Color {
        self.sidebar.unwrap_or(self.window)
    }
    pub fn set_sidebar(&mut self, color: Color) {
        self.sidebar = Some(color);
    }
    pub fn colors(&self) -> [Color; 16] {
        [
            self.window,
            self.panel,
            self.floating,
            self.text,
            self.secondary_text,
            self.disabled_text,
            self.border,
            self.hover,
            self.selected,
            self.focus,
            self.search_hit,
            self.search_hit_text,
            self.accent,
            self.on_accent,
            self.danger,
            self.folder,
        ]
    }
    pub fn set_color(&mut self, role: usize, color: Color) -> Result<(), String> {
        if role == 16 {
            self.set_sidebar(color);
            return Ok(());
        }
        let target = match role {
            0 => &mut self.window,
            1 => &mut self.panel,
            2 => &mut self.floating,
            3 => &mut self.text,
            4 => &mut self.secondary_text,
            5 => &mut self.disabled_text,
            6 => &mut self.border,
            7 => &mut self.hover,
            8 => &mut self.selected,
            9 => &mut self.focus,
            10 => &mut self.search_hit,
            11 => &mut self.search_hit_text,
            12 => &mut self.accent,
            13 => &mut self.on_accent,
            14 => &mut self.danger,
            15 => &mut self.folder,
            _ => return Err("Unknown color role".into()),
        };
        *target = color;
        if LINKED_ROLES.contains(&COLOR_ROLES[role]) {
            self.overrides.insert(COLOR_ROLES[role].into());
        }
        self.resolve_auto();
        Ok(())
    }
    pub fn restore_auto(&mut self) {
        self.overrides.clear();
        self.resolve_auto();
    }
    pub fn resolve_auto(&mut self) {
        let accent = self.accent.rgb();
        let panel = self.panel.rgb();
        let derive = |role: &str, amount: f32| {
            self.auto_base
                .as_ref()
                .map(|base| {
                    let reference = match role {
                        "hover" => base.hover,
                        "selected" => base.selected,
                        _ => base.search_hit,
                    };
                    derive_from_reference(
                        reference.rgb(),
                        accent,
                        base.accent.rgb(),
                        panel,
                        base.panel.rgb(),
                        amount,
                    )
                })
                .unwrap_or_else(|| blend(accent, panel, amount))
        };
        let on_accent = self
            .auto_base
            .as_ref()
            .filter(|base| base.accent.rgb() == accent)
            .map(|base| base.on_accent.rgb())
            .unwrap_or_else(|| {
                if luminance(accent) > 0.179 {
                    0x000000
                } else {
                    0xffffff
                }
            });
        for (role, color) in [
            ("hover", derive("hover", 0.10)),
            ("selected", derive("selected", 0.22)),
            ("focus", accent),
            ("search_hit", derive("search_hit", 0.32)),
            ("search_hit_text", self.text.rgb()),
            ("on_accent", on_accent),
        ] {
            if self.overrides.contains(role) {
                continue;
            }
            match role {
                "hover" => self.hover = Color(color),
                "selected" => self.selected = Color(color),
                "focus" => self.focus = Color(color),
                "search_hit" => self.search_hit = Color(color),
                "search_hit_text" => self.search_hit_text = Color(color),
                "on_accent" => self.on_accent = Color(color),
                _ => unreachable!(),
            }
        }
    }
    pub fn builtin(skin: Skin) -> Self {
        let t = ThemeSnapshot::new(skin, 0);
        let mut palette = Self {
            window: Color(t.canvas),
            panel: Color(t.panel),
            floating: Color(t.raised),
            sidebar: Some(Color(t.sidebar)),
            text: Color(t.text),
            secondary_text: Color(t.muted),
            disabled_text: Color(t.disabled),
            border: Color(t.border),
            hover: Color(t.hover),
            selected: Color(t.selected),
            focus: Color(t.focus),
            search_hit: Color(t.search_hit),
            search_hit_text: Color(t.search_hit_text),
            accent: Color(t.accent),
            on_accent: Color(t.on_accent),
            danger: Color(t.danger),
            folder: Color(t.folder),
            auto_base: Some(AutoBase {
                accent: Color(t.accent),
                panel: Color(t.panel),
                hover: Color(t.hover),
                selected: Color(t.selected),
                search_hit: Color(t.search_hit),
                on_accent: Color(t.on_accent),
                extensions: BTreeMap::new(),
            }),
            overrides: BTreeSet::new(),
            extensions: BTreeMap::new(),
        };
        palette.resolve_auto();
        palette
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.extensions.keys().any(|k| {
            COLOR_ROLES.contains(&k.as_str())
                || ["sidebar", "overrides", "auto_base"].contains(&k.as_str())
        }) {
            return Err("Palette extension shadows a known color role".into());
        }
        if self.auto_base.as_ref().is_some_and(|base| {
            base.extensions.keys().any(|k| {
                [
                    "accent",
                    "panel",
                    "hover",
                    "selected",
                    "search_hit",
                    "on_accent",
                ]
                .contains(&k.as_str())
            })
        }) {
            return Err("Automatic color extension shadows a known field".into());
        }
        if self
            .overrides
            .iter()
            .any(|k| !LINKED_ROLES.contains(&k.as_str()))
        {
            return Err("Unknown automatic color role".into());
        }
        Ok(())
    }
    pub fn apply(&self, t: &mut ThemeSnapshot) {
        let mut resolved = self.clone();
        resolved.resolve_auto();
        resolved.apply_resolved(t);
    }
    fn apply_resolved(&self, t: &mut ThemeSnapshot) {
        t.canvas = self.window.rgb();
        t.panel = self.panel.rgb();
        t.raised = self.floating.rgb();
        t.sidebar = self.sidebar_color().rgb();
        t.text = self.text.rgb();
        t.muted = self.secondary_text.rgb();
        t.disabled = self.disabled_text.rgb();
        t.border = self.border.rgb();
        t.hover = self.hover.rgb();
        t.selected = self.selected.rgb();
        t.focus = self.focus.rgb();
        t.search_hit = self.search_hit.rgb();
        t.search_hit_text = self.search_hit_text.rgb();
        t.accent = self.accent.rgb();
        t.on_accent = self.on_accent.rgb();
        t.danger = self.danger.rgb();
        t.folder = self.folder.rgb();
        t.custom_colors = true;
    }
}

fn derive_from_reference(
    reference: u32,
    accent: u32,
    original_accent: u32,
    panel: u32,
    original_panel: u32,
    amount: f32,
) -> u32 {
    let mut color = 0;
    for shift in [0, 8, 16] {
        let channel = |value: u32| ((value >> shift) & 255) as f32;
        let value = channel(reference)
            + (channel(accent) - channel(original_accent)) * amount
            + (channel(panel) - channel(original_panel)) * (1. - amount);
        color |= (value.round().clamp(0., 255.) as u32) << shift;
    }
    color
}

fn luminance(color: u32) -> f32 {
    let linear = |shift: u32| {
        let value = ((color >> shift) & 255u32) as f32 / 255.;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    linear(16) * 0.2126 + linear(8) * 0.7152 + linear(0) * 0.0722
}

/// Opaque sRGB blend used only to derive default or composite state surfaces.
pub fn blend(ink: u32, base: u32, alpha: f32) -> u32 {
    let mut value = 0;
    for shift in [0, 8, 16] {
        let a = ((ink >> shift) & 255) as f32;
        let b = ((base >> shift) & 255) as f32;
        value |= ((a * alpha + b * (1. - alpha)).round() as u32) << shift;
    }
    value
}
