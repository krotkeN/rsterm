//! Data-driven UI chrome and terminal ANSI 16 theme definitions.
//!
//! Ships 8 curated built-in themes (`Rsterm Dark`, `Rsterm Light`, `Catppuccin Mocha`,
//! `Catppuccin Latte`, `Tokyo Night`, `Gruvbox Dark`, `Nord`, `One Dark`) plus support for
//! user-defined custom themes serialized as clean `#rrggbb` JSON.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::domain::terminal_render::{ANSI_DARK, ANSI_LIGHT, Rgb8};

pub const DEFAULT_DARK_THEME_ID: &str = "rsterm-dark";
pub const DEFAULT_LIGHT_THEME_ID: &str = "rsterm-light";
pub const EXPORTED_THEME_SCHEMA_VERSION: u32 = 1;
pub const MAX_THEME_JSON_BYTES: usize = 64 * 1024;
pub const MAX_CUSTOM_THEMES: usize = 32;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeAppearance {
    #[default]
    Dark,
    Light,
}

/// 14 semantic UI chrome color tokens mirroring the Figma `Theme` collection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChromePalette {
    #[serde(with = "hex_rgb")]
    pub bg_window: u32,
    #[serde(with = "hex_rgb")]
    pub bg_sidebar: u32,
    #[serde(with = "hex_rgb")]
    pub bg_surface: u32,
    #[serde(with = "hex_rgb")]
    pub bg_elevated: u32,
    #[serde(with = "hex_rgb")]
    pub bg_terminal: u32,
    #[serde(with = "hex_rgb")]
    pub border_subtle: u32,
    #[serde(with = "hex_rgb")]
    pub border_focus: u32,
    #[serde(with = "hex_rgb")]
    pub text_primary: u32,
    #[serde(with = "hex_rgb")]
    pub text_secondary: u32,
    #[serde(with = "hex_rgb")]
    pub text_muted: u32,
    #[serde(with = "hex_rgb")]
    pub accent_primary: u32,
    #[serde(with = "hex_rgb")]
    pub status_connected: u32,
    #[serde(with = "hex_rgb")]
    pub status_warning: u32,
    #[serde(with = "hex_rgb")]
    pub status_error: u32,
}

/// Terminal canvas colors + 16-color ANSI palette.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalPalette {
    #[serde(with = "hex_rgb")]
    pub background: u32,
    #[serde(with = "hex_rgb")]
    pub foreground: u32,
    #[serde(with = "hex_rgb")]
    pub cursor: u32,
    #[serde(with = "hex_rgb")]
    pub selection: u32,
    #[serde(with = "hex_rgb_array16")]
    pub ansi: [u32; 16],
}

impl TerminalPalette {
    /// Resolve an xterm-256 index (`0..=255`) using this theme's ANSI 16 base.
    pub fn resolve_indexed_rgb(&self, index: usize) -> Rgb8 {
        if let Some(&hex) = self.ansi.get(index) {
            return Rgb8::from_hex(hex);
        }
        if index < 232 {
            let cube = index - 16;
            let step = |component: usize| {
                if component == 0 {
                    0
                } else {
                    (55 + component * 40) as u8
                }
            };
            return Rgb8::new(step(cube / 36), step((cube / 6) % 6), step(cube % 6));
        }
        let gray = (8 + (index.min(255) - 232) * 10) as u8;
        Rgb8::new(gray, gray, gray)
    }
}

/// Complete theme definition separating UI chrome tokens from the terminal ANSI 16 palette.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ThemeDefinition {
    pub id: String,
    pub name: String,
    pub appearance: ThemeAppearance,
    pub chrome: ChromePalette,
    pub terminal: TerminalPalette,
}

impl ThemeDefinition {
    pub fn sanitized(mut self) -> Option<Self> {
        let id = self
            .id
            .trim()
            .to_lowercase()
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
            .take(48)
            .collect::<String>();
        let name: String = self
            .name
            .chars()
            .filter(|ch| !ch.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(64)
            .collect();
        if id.is_empty() || name.is_empty() {
            return None;
        }
        self.id = id;
        self.name = name;
        Some(self)
    }
}

pub const RSTERM_DARK_CHROME: ChromePalette = ChromePalette {
    bg_window: 0x0e1014,
    bg_sidebar: 0x13161c,
    bg_surface: 0x171b22,
    bg_elevated: 0x1f242e,
    bg_terminal: 0x0b0d11,
    border_subtle: 0x242a35,
    border_focus: 0x5e9bff,
    text_primary: 0xe6eaf2,
    text_secondary: 0x8e98a8,
    text_muted: 0x5b6475,
    accent_primary: 0x5e9bff,
    status_connected: 0x34d399,
    status_warning: 0xfbbf24,
    status_error: 0xf87171,
};

pub const RSTERM_LIGHT_CHROME: ChromePalette = ChromePalette {
    bg_window: 0xf6f7f9,
    bg_sidebar: 0xeceef2,
    bg_surface: 0xffffff,
    bg_elevated: 0xf1f3f7,
    bg_terminal: 0x0e1014,
    border_subtle: 0xdde1e9,
    border_focus: 0x2563eb,
    text_primary: 0x111827,
    text_secondary: 0x4b5563,
    text_muted: 0x9ca3af,
    accent_primary: 0x2563eb,
    status_connected: 0x34d399,
    status_warning: 0xfbbf24,
    status_error: 0xf87171,
};

pub fn builtin_themes() -> Vec<ThemeDefinition> {
    vec![
        ThemeDefinition {
            id: DEFAULT_DARK_THEME_ID.into(),
            name: "Rsterm Dark".into(),
            appearance: ThemeAppearance::Dark,
            chrome: RSTERM_DARK_CHROME,
            terminal: TerminalPalette {
                background: 0x0b0d11,
                foreground: 0xe6eaf2,
                cursor: 0x5e9bff,
                selection: 0x5e9bff,
                ansi: ANSI_DARK,
            },
        },
        ThemeDefinition {
            id: DEFAULT_LIGHT_THEME_ID.into(),
            name: "Rsterm Light".into(),
            appearance: ThemeAppearance::Light,
            chrome: RSTERM_LIGHT_CHROME,
            terminal: TerminalPalette {
                background: 0xffffff,
                foreground: 0x111827,
                cursor: 0x2563eb,
                selection: 0x2563eb,
                ansi: ANSI_LIGHT,
            },
        },
        ThemeDefinition {
            id: "catppuccin-mocha".into(),
            name: "Catppuccin Mocha".into(),
            appearance: ThemeAppearance::Dark,
            chrome: ChromePalette {
                bg_window: 0x1e1e2e,
                bg_sidebar: 0x181825,
                bg_surface: 0x242437,
                bg_elevated: 0x313244,
                bg_terminal: 0x11111b,
                border_subtle: 0x313244,
                border_focus: 0x89b4fa,
                text_primary: 0xcdd6f4,
                text_secondary: 0xa6adc8,
                text_muted: 0x7f849c,
                accent_primary: 0x89b4fa,
                status_connected: 0xa6e3a1,
                status_warning: 0xf9e2af,
                status_error: 0xf38ba8,
            },
            terminal: TerminalPalette {
                background: 0x11111b,
                foreground: 0xcdd6f4,
                cursor: 0xf5e0dc,
                selection: 0x89b4fa,
                ansi: [
                    0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
                    0x7f849c, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xedf2ff,
                ],
            },
        },
        ThemeDefinition {
            id: "catppuccin-latte".into(),
            name: "Catppuccin Latte".into(),
            appearance: ThemeAppearance::Light,
            chrome: ChromePalette {
                bg_window: 0xeff1f5,
                bg_sidebar: 0xe6e9ef,
                bg_surface: 0xf9fafc,
                bg_elevated: 0xdce0e8,
                bg_terminal: 0x1e1e2e,
                border_subtle: 0xccd0da,
                border_focus: 0x1e66f5,
                text_primary: 0x4c4f69,
                text_secondary: 0x5c5f77,
                text_muted: 0x7c7f93,
                accent_primary: 0x1e66f5,
                status_connected: 0x40a02b,
                status_warning: 0xdf8e1d,
                status_error: 0xd20f39,
            },
            terminal: TerminalPalette {
                background: 0xeff1f5,
                foreground: 0x4c4f69,
                cursor: 0xdc8a78,
                selection: 0x1e66f5,
                ansi: [
                    0x4c4f69, 0xd20f39, 0x2f7d20, 0xa86408, 0x1e66f5, 0xb53294, 0x13747c, 0x5c5f77,
                    0x63677f, 0xe64553, 0x2f7d20, 0xa86408, 0x1e66f5, 0x8839ef, 0x04788c, 0x3b3e52,
                ],
            },
        },
        ThemeDefinition {
            id: "tokyo-night".into(),
            name: "Tokyo Night".into(),
            appearance: ThemeAppearance::Dark,
            chrome: ChromePalette {
                bg_window: 0x1a1b26,
                bg_sidebar: 0x16161e,
                bg_surface: 0x1f2335,
                bg_elevated: 0x292e42,
                bg_terminal: 0x15161e,
                border_subtle: 0x292e42,
                border_focus: 0x7aa2f7,
                text_primary: 0xc0caf5,
                text_secondary: 0x9aa5ce,
                text_muted: 0x6b7499,
                accent_primary: 0x7aa2f7,
                status_connected: 0x9ece6a,
                status_warning: 0xe0af68,
                status_error: 0xf7768e,
            },
            terminal: TerminalPalette {
                background: 0x15161e,
                foreground: 0xc0caf5,
                cursor: 0x7aa2f7,
                selection: 0x7aa2f7,
                ansi: [
                    0x24283b, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                    0x7580a8, 0xff899d, 0xafd67a, 0xf0c078, 0x8db0ff, 0xc7a9ff, 0x94daff, 0xd8e1ff,
                ],
            },
        },
        ThemeDefinition {
            id: "gruvbox-dark".into(),
            name: "Gruvbox Dark".into(),
            appearance: ThemeAppearance::Dark,
            chrome: ChromePalette {
                bg_window: 0x282828,
                bg_sidebar: 0x1d2021,
                bg_surface: 0x32302f,
                bg_elevated: 0x3c3836,
                bg_terminal: 0x1d2021,
                border_subtle: 0x3c3836,
                border_focus: 0x83a598,
                text_primary: 0xebdbb2,
                text_secondary: 0xbdae93,
                text_muted: 0x928374,
                accent_primary: 0x83a598,
                status_connected: 0xb8bb26,
                status_warning: 0xfabd2f,
                status_error: 0xfb4934,
            },
            terminal: TerminalPalette {
                background: 0x1d2021,
                foreground: 0xebdbb2,
                cursor: 0xfabd2f,
                selection: 0x83a598,
                ansi: [
                    0x32302f, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xd5c4a1,
                    0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xfbf1c7,
                ],
            },
        },
        ThemeDefinition {
            id: "nord".into(),
            name: "Nord".into(),
            appearance: ThemeAppearance::Dark,
            chrome: ChromePalette {
                bg_window: 0x2e3440,
                bg_sidebar: 0x272c36,
                bg_surface: 0x353c4a,
                bg_elevated: 0x434c5e,
                bg_terminal: 0x242933,
                border_subtle: 0x434c5e,
                border_focus: 0x88c0d0,
                text_primary: 0xeceff4,
                text_secondary: 0xd8dee9,
                text_muted: 0x8191ad,
                accent_primary: 0x88c0d0,
                status_connected: 0xa3be8c,
                status_warning: 0xebcb8b,
                status_error: 0xbf616a,
            },
            terminal: TerminalPalette {
                background: 0x242933,
                foreground: 0xeceff4,
                cursor: 0x88c0d0,
                selection: 0x88c0d0,
                ansi: [
                    0x3b4252, 0xd9737d, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                    0x8898b3, 0xe58790, 0xb4cf9e, 0xf2d7a0, 0x93b4d4, 0xc7a2c0, 0x99d1e0, 0xf8fafc,
                ],
            },
        },
        ThemeDefinition {
            id: "one-dark".into(),
            name: "One Dark".into(),
            appearance: ThemeAppearance::Dark,
            chrome: ChromePalette {
                bg_window: 0x282c34,
                bg_sidebar: 0x21252b,
                bg_surface: 0x2c313a,
                bg_elevated: 0x353b45,
                bg_terminal: 0x1e222a,
                border_subtle: 0x383e4a,
                border_focus: 0x61afef,
                text_primary: 0xd7dae0,
                text_secondary: 0xabb2bf,
                text_muted: 0x7f8799,
                accent_primary: 0x61afef,
                status_connected: 0x98c379,
                status_warning: 0xe5c07b,
                status_error: 0xe06c75,
            },
            terminal: TerminalPalette {
                background: 0x1e222a,
                foreground: 0xd7dae0,
                cursor: 0x61afef,
                selection: 0x61afef,
                ansi: [
                    0x2c323c, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xc8ccd4,
                    0x848d9e, 0xe8838b, 0xadd48e, 0xedd092, 0x7bc0f7, 0xd491e8, 0x6dc7d2, 0xf0f3f8,
                ],
            },
        },
    ]
}

/// Returns all built-in themes followed by unique user custom themes.
pub fn all_themes(custom: &[ThemeDefinition]) -> Vec<ThemeDefinition> {
    let mut themes = builtin_themes();
    for entry in custom {
        if let Some(clean) = entry.clone().sanitized() {
            if let Some(existing) = themes.iter_mut().find(|t| t.id == clean.id) {
                *existing = clean;
            } else {
                themes.push(clean);
            }
        }
    }
    themes
}

/// Returns `true` if `id` matches one of the built-in shipped themes.
pub fn is_builtin_theme_id(id: &str) -> bool {
    let target = id.trim().to_lowercase();
    builtin_themes().iter().any(|theme| theme.id == target)
}

/// Resolves a theme by ID (case-insensitive), checking custom themes first, then built-ins,
/// and falling back safely to `Rsterm Dark`.
pub fn resolve_theme(id: &str, custom: &[ThemeDefinition]) -> ThemeDefinition {
    let target = id.trim().to_lowercase();
    if let Some(found) = custom
        .iter()
        .find(|theme| theme.id.eq_ignore_ascii_case(&target))
        .cloned()
        .and_then(ThemeDefinition::sanitized)
    {
        return found;
    }
    let builtins = builtin_themes();
    builtins
        .iter()
        .find(|theme| theme.id == target)
        .cloned()
        .unwrap_or_else(|| builtins.into_iter().next().expect("builtin dark theme"))
}

/// Resolves the effective terminal theme following precedence:
/// `host_override` -> `global_terminal_override` -> `ui_theme_id`.
pub fn resolve_terminal_theme(
    ui_theme_id: &str,
    global_terminal_override: Option<&str>,
    host_override: Option<&str>,
    custom: &[ThemeDefinition],
) -> ThemeDefinition {
    let chosen = host_override
        .filter(|s| !s.trim().is_empty())
        .or_else(|| global_terminal_override.filter(|s| !s.trim().is_empty()))
        .unwrap_or(ui_theme_id);
    resolve_theme(chosen, custom)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportedTheme {
    pub schema_version: u32,
    pub theme: ThemeDefinition,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ThemeImportError {
    #[error("Theme file exceeds the 64 KiB safety limit.")]
    TooLarge,
    #[error("Invalid theme JSON: {0}")]
    MalformedJson(String),
    #[error(
        "Unsupported theme schema version {0} (supported: 1..={EXPORTED_THEME_SCHEMA_VERSION})."
    )]
    UnsupportedSchema(u32),
    #[error("Theme must have a non-empty alphanumeric id and display name.")]
    InvalidIdentity,
}

pub fn export_theme_json(theme: &ThemeDefinition) -> Result<String, serde_json::Error> {
    let envelope = ExportedTheme {
        schema_version: EXPORTED_THEME_SCHEMA_VERSION,
        theme: theme.clone(),
    };
    serde_json::to_string_pretty(&envelope)
}

pub fn import_theme_json(raw: &str) -> Result<ThemeDefinition, ThemeImportError> {
    if raw.len() > MAX_THEME_JSON_BYTES {
        return Err(ThemeImportError::TooLarge);
    }
    let value: serde_json::Value = serde_json::from_str(raw)
        .map_err(|err| ThemeImportError::MalformedJson(err.to_string()))?;
    let theme = if let Some(version_val) = value.get("schema_version") {
        let version = version_val
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| {
                ThemeImportError::MalformedJson("schema_version must be an integer".into())
            })?;
        if version == 0 || version > EXPORTED_THEME_SCHEMA_VERSION {
            return Err(ThemeImportError::UnsupportedSchema(version));
        }
        serde_json::from_value::<ExportedTheme>(value)
            .map_err(|err| ThemeImportError::MalformedJson(err.to_string()))?
            .theme
    } else {
        // Also accept a standalone `ThemeDefinition` JSON object if valid.
        serde_json::from_value::<ThemeDefinition>(value)
            .map_err(|err| ThemeImportError::MalformedJson(err.to_string()))?
    };
    theme.sanitized().ok_or(ThemeImportError::InvalidIdentity)
}

mod hex_rgb {
    use super::*;

    pub fn serialize<S>(value: &u32, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&format!("#{:06x}", value & 0x00ff_ffff))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<u32, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        parse_hex_rgb(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid hex color: {raw}")))
    }
}

mod hex_rgb_array16 {
    use super::*;

    pub fn serialize<S>(values: &[u32; 16], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let strings: Vec<String> = values
            .iter()
            .map(|value| format!("#{:06x}", value & 0x00ff_ffff))
            .collect();
        strings.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<[u32; 16], D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = Vec::<String>::deserialize(deserializer)?;
        if raw.len() != 16 {
            return Err(serde::de::Error::custom(format!(
                "expected 16 ANSI colors, got {}",
                raw.len()
            )));
        }
        let mut out = [0u32; 16];
        for (slot, item) in out.iter_mut().zip(raw.iter()) {
            *slot = parse_hex_rgb(item)
                .ok_or_else(|| serde::de::Error::custom(format!("invalid hex color: {item}")))?;
        }
        Ok(out)
    }
}

pub fn parse_hex_rgb(raw: &str) -> Option<u32> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_themes_have_valid_contrast_and_unique_ids() {
        let themes = builtin_themes();
        assert_eq!(themes.len(), 8);
        let mut ids = std::collections::HashSet::new();
        for theme in &themes {
            assert!(ids.insert(theme.id.clone()), "duplicate id {}", theme.id);
            let bg = Rgb8::from_hex(theme.terminal.background);
            let fg = Rgb8::from_hex(theme.terminal.foreground);
            assert!(
                fg.contrast_ratio(bg) >= 6.0,
                "theme {} fg/bg contrast {:.2} < 6.0",
                theme.id,
                fg.contrast_ratio(bg)
            );
            // Verify key ANSI colors (green 2, blue 4, cyan 6, bright black 8) stay legible
            for index in [2usize, 4, 6, 8] {
                let color = theme.terminal.resolve_indexed_rgb(index);
                assert!(
                    color.contrast_ratio(bg) >= 4.2,
                    "theme {} ANSI {index} (#{:06x}) contrast {:.2} < 4.2",
                    theme.id,
                    color.to_hex(),
                    color.contrast_ratio(bg)
                );
            }
        }
    }

    #[test]
    fn custom_theme_resolution_import_export_and_precedence() {
        let mut custom = resolve_theme("tokyo-night", &[]);
        custom.id = "solar-custom".into();
        custom.name = "Solar Custom".into();
        custom.terminal.background = 0x101418;

        let json = export_theme_json(&custom).expect("export theme json");
        assert!(json.contains("\"bg_window\": \"#1a1b26\""));
        let imported = import_theme_json(&json).expect("import theme json");
        assert_eq!(imported, custom);

        // Precedence: host override > global terminal override > UI theme
        let host_win = resolve_terminal_theme(
            "rsterm-dark",
            Some("nord"),
            Some("solar-custom"),
            std::slice::from_ref(&imported),
        );
        assert_eq!(host_win.id, "solar-custom");

        let global_win = resolve_terminal_theme(
            "rsterm-dark",
            Some("nord"),
            None,
            std::slice::from_ref(&imported),
        );
        assert_eq!(global_win.id, "nord");

        // Unknown theme falls back gracefully to Rsterm Dark
        assert_eq!(resolve_theme("nonexistent", &[]).id, DEFAULT_DARK_THEME_ID);

        // Invalid / future schema rejection
        assert_eq!(
            import_theme_json(r#"{"schema_version":99,"theme":{}}"#),
            Err(ThemeImportError::UnsupportedSchema(99))
        );
        assert!(matches!(
            import_theme_json("{bad json"),
            Err(ThemeImportError::MalformedJson(_))
        ));
    }
}
