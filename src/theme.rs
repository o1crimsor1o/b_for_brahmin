//! Themes shared by the TUI and the GUI: a fixed set of twelve color roles, built-in themes (the six original ones plus the four from
//! the original F76Manager), user themes stored as JSON files, and import of the original app's `.f76theme` packages.

use crate::tr;
use crate::{shared_config::EnvLookup, ThemeId};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::{Path, PathBuf}};

/// An RGBA color. Text form is `#RRGGBB` or `#RRGGBBAA`; `rgb()`/`rgba()` and `#RGB` are also accepted on input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    /// Red intensity.
    pub r: u8,
    /// Green intensity.
    pub g: u8,
    /// Blue intensity.
    pub b: u8,
    /// Opacity from transparent at zero to opaque at 255.
    pub a: u8,
}

impl Color {
    /// Construct an opaque color.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self { Self { r, g, b, a: 255 } }
    /// Construct a color with an explicit opacity.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self { Self { r, g, b, a } }

    /// Format uppercase RGB hex, appending the alpha channel when it is translucent.
    pub fn to_hex(self) -> String { if self.a == 255 { format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b) } else { format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a) } }

    /// Parse a hexadecimal color or an RGB/RGBA function, returning an error for invalid input.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if let Some(hex) = text.strip_prefix('#') {
            let digits = match hex.len() { 3 => hex.chars().flat_map(|c| [c, c]).collect::<String>(), 6 | 8 => hex.to_string(), _ => anyhow::bail!("'{text}' is not a hex color (use #RRGGBB)") };
            anyhow::ensure!(digits.is_ascii(), "'{text}' is not a hex color");
            let byte = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).with_context(|| format!("'{text}' is not a hex color"));
            return Ok(Self { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: if digits.len() == 8 { byte(6)? } else { 255 } });
        }
        let lower = text.to_ascii_lowercase();
        let inner = lower.strip_prefix("rgba(").or_else(|| lower.strip_prefix("rgb(")).and_then(|rest| rest.strip_suffix(')')).with_context(|| format!("'{text}' is not a color"))?;
        let parts = inner.split(',').map(str::trim).collect::<Vec<_>>();
        anyhow::ensure!(parts.len() == 3 || parts.len() == 4, "'{text}' needs 3 or 4 numbers");
        let channel = |part: &str| part.parse::<f64>().ok().filter(|v| (0.0..=255.0).contains(v)).map(|v| v.round() as u8).with_context(|| format!("'{text}' has a channel outside 0 to 255"));
        let alpha = match parts.get(3) { Some(part) => part.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)).map(|v| (v * 255.0).round() as u8).with_context(|| format!("'{text}' has an alpha outside 0 to 1"))?, None => 255 };
        Ok(Self { r: channel(parts[0])?, g: channel(parts[1])?, b: channel(parts[2])?, a: alpha })
    }

    /// Composite over an opaque background (how a translucent border or muted text really looks).
    pub fn over(self, background: Color) -> Color {
        let mix = |front: u8, back: u8| ((u16::from(front) * u16::from(self.a) + u16::from(back) * (255 - u16::from(self.a))) / 255) as u8;
        Color::rgb(mix(self.r, background.r), mix(self.g, background.g), mix(self.b, background.b))
    }
    fn luminance(self) -> f64 {
        let linear = |v: u8| { let c = f64::from(v) / 255.0; if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } };
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }
    /// WCAG contrast ratio, 1.0 (identical) to 21.0 (black on white).
    pub fn contrast(self, other: Color) -> f64 { let (a, b) = (self.luminance(), other.luminance()); (a.max(b) + 0.05) / (a.min(b) + 0.05) }
}

impl Serialize for Color { fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> { serializer.serialize_str(&self.to_hex()) } }
impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> { let text = String::deserialize(deserializer)?; Color::parse(&text).map_err(serde::de::Error::custom) }
}

/// Semantic use of a palette color in the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Background behind the main interface.
    BackgroundDark,
    /// Default panel and control surface.
    Surface,
    /// Raised or highlighted surface.
    SurfaceLight,
    /// Primary selection and action color.
    Primary,
    /// Secondary accent.
    Accent,
    /// Standard foreground text.
    Text,
    /// De-emphasized text.
    TextMuted,
    /// Panel and control outline.
    Border,
    /// Destructive action or error.
    Danger,
    /// Successful status.
    Success,
    /// Caution status.
    Warning,
    /// Foreground drawn on the primary color.
    OnPrimary,
}
impl Role {
    /// Palette roles in editor order.
    pub const ALL: [Role; 12] = [Role::BackgroundDark, Role::Surface, Role::SurfaceLight, Role::Primary, Role::Accent, Role::Text, Role::TextMuted, Role::Border, Role::Danger, Role::Success, Role::Warning, Role::OnPrimary];
    /// Return the localized name of the color role.
    pub fn label(self) -> &'static str {
        match self { Self::BackgroundDark => tr!("Background"), Self::Surface => tr!("Panels"), Self::SurfaceLight => tr!("Raised panels"), Self::Primary => tr!("Primary"), Self::Accent => tr!("Accent"), Self::Text => tr!("Text"), Self::TextMuted => tr!("Muted text"), Self::Border => tr!("Borders"), Self::Danger => tr!("Errors"), Self::Success => tr!("Success"), Self::Warning => tr!("Warnings"), Self::OnPrimary => tr!("Text on primary") }
    }
    /// Short key used by the TUI's `name=#hex` editor.
    pub fn key(self) -> &'static str {
        match self { Self::BackgroundDark => "background", Self::Surface => "surface", Self::SurfaceLight => "raised", Self::Primary => "primary", Self::Accent => "accent", Self::Text => "text", Self::TextMuted => "muted", Self::Border => "border", Self::Danger => "danger", Self::Success => "success", Self::Warning => "warning", Self::OnPrimary => "onprimary" }
    }
    /// Resolve a color role from its case-insensitive key.
    pub fn from_key(key: &str) -> Option<Role> { Role::ALL.into_iter().find(|role| role.key().eq_ignore_ascii_case(key.trim())) }
}

/// Named palette shared by the terminal and desktop interfaces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    /// Stable identifier used to select and load the palette.
    pub id: String,
    /// Display name of the theme.
    pub name: String,
    /// Main interface background.
    pub background: Color,
    /// Default panel and control background.
    pub surface: Color,
    /// Raised or highlighted surface background.
    pub surface_light: Color,
    /// Primary action and selection color.
    pub primary: Color,
    /// Secondary highlight color.
    pub accent: Color,
    /// Default text color.
    pub text: Color,
    /// Color for secondary text.
    pub text_muted: Color,
    /// Outline color.
    pub border: Color,
    /// Error or destructive action color.
    pub danger: Color,
    /// Success status color.
    pub success: Color,
    /// Warning status color.
    pub warning: Color,
    /// Foreground used against the primary color.
    pub on_primary: Color,
}

impl Theme {
    /// Read the color assigned to a semantic role.
    pub fn color(&self, role: Role) -> Color {
        match role {
            Role::BackgroundDark => self.background, Role::Surface => self.surface, Role::SurfaceLight => self.surface_light, Role::Primary => self.primary, Role::Accent => self.accent, Role::Text => self.text,
            Role::TextMuted => self.text_muted, Role::Border => self.border, Role::Danger => self.danger, Role::Success => self.success, Role::Warning => self.warning, Role::OnPrimary => self.on_primary,
        }
    }
    /// Replace the color assigned to a semantic role in memory.
    pub fn set_color(&mut self, role: Role, color: Color) {
        match role {
            Role::BackgroundDark => self.background = color, Role::Surface => self.surface = color, Role::SurfaceLight => self.surface_light = color, Role::Primary => self.primary = color, Role::Accent => self.accent = color, Role::Text => self.text = color,
            Role::TextMuted => self.text_muted = color, Role::Border => self.border = color, Role::Danger => self.danger = color, Role::Success => self.success = color, Role::Warning => self.warning = color, Role::OnPrimary => self.on_primary = color,
        }
    }
    /// True for themes with a dark background (decides egui's base visuals).
    pub fn is_dark(&self) -> bool { self.background.luminance() < 0.4 }

    /// This theme with every color used for text made readable where it is drawn: a foreground that would not stand out from its
    /// background enough becomes black or white, whichever reads better. Fills (backgrounds, primary, border) are kept, so a
    /// theme still looks like itself; only text that would vanish changes. The TUI draws with this.
    pub fn with_readable_text(&self) -> Theme {
        let mut out = self.clone();
        let darkest_back = [self.background, self.surface, self.surface_light].into_iter().min_by(|a, b| self.text.over(*a).contrast(*a).total_cmp(&self.text.over(*b).contrast(*b))).unwrap_or(self.surface);
        out.text = legible(self.text, darkest_back, 4.5);
        out.text_muted = legible(self.text_muted, self.surface, 3.0);
        out.on_primary = legible(self.on_primary, self.primary, 4.5);
        out.accent = legible(self.accent, self.surface, 3.0);
        out.warning = legible(self.warning, self.surface, 3.0);
        out.success = legible(self.success, self.surface, 3.0);
        out.danger = legible(self.danger, self.surface, 3.0);
        out
    }
    /// The primary color for text (titles, highlights), which is a fill everywhere else.
    pub fn primary_as_text(&self) -> Color { legible(self.primary, self.surface, 3.0) }

    /// Readability problems worth warning about (never blocking): text that is hard to read against the panels it sits on.
    pub fn problems(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut check = |what: &str, front: Color, back: Color, minimum: f64| {
            let ratio = front.over(back).contrast(back);
            if ratio < minimum { found.push(format!("{what} is hard to read (contrast {ratio:.1}:1, aim for {minimum:.0}:1 or more)")); }
        };
        check(tr!("Text on the background"), self.text, self.background, 4.5);
        check(tr!("Text on panels"), self.text, self.surface, 4.5);
        check(tr!("Muted text"), self.text_muted, self.surface, 3.0);
        check(tr!("Text on the primary color"), self.on_primary, self.primary, 4.5);
        check(tr!("Error color"), self.danger, self.surface, 3.0);
        found
    }
}

/// Black or white, whichever is easier to read on `back`.
pub fn readable_on(back: Color) -> Color { let (black, white) = (Color::rgb(0, 0, 0), Color::rgb(255, 255, 255)); if back.contrast(black) >= back.contrast(white) { black } else { white } }
/// `front` (blended over `back`) when it reads with at least `minimum` contrast, otherwise black or white.
pub fn legible(front: Color, back: Color, minimum: f64) -> Color { let flat = front.over(back); if flat.contrast(back) >= minimum { flat } else { readable_on(back) } }

fn theme(id: &str, name: &str, colors: [Color; 12]) -> Theme {
    let [background, surface, surface_light, primary, accent, text, text_muted, border, danger, success, warning, on_primary] = colors;
    Theme { id: id.into(), name: name.into(), background, surface, surface_light, primary, accent, text, text_muted, border, danger, success, warning, on_primary }
}
fn c(r: u8, g: u8, b: u8) -> Color { Color::rgb(r, g, b) }
fn blend(from: Color, toward: Color, percent: u16) -> Color { Color::rgba(from.r, from.g, from.b, 255).over_mix(toward, percent) }
impl Color { fn over_mix(self, toward: Color, percent: u16) -> Color { let mix = |a: u8, b: u8| ((u16::from(a) * (100 - percent) + u16::from(b) * percent) / 100) as u8; Color::rgb(mix(self.r, toward.r), mix(self.g, toward.g), mix(self.b, toward.b)) } }

/// The six themes the TUI always had, expressed in the shared twelve roles so both frontends can use them.
fn classic_style(id: &str, name: &str, background: Color, panel: Color, accent: Color, border: Color, on_primary: Color) -> Theme {
    let text = c(0xE6, 0xE6, 0xE6);
    theme(id, name, [background, panel, blend(panel, text, 8), accent, accent, text, blend(panel, text, 55), border, c(0xFF, 0x52, 0x52), c(0x4C, 0xAF, 0x50), c(0xFF, 0xB7, 0x4D), on_primary])
}

/// The Brahmin family look shared with B for Brahmin Bot (its `src/theme.py` is the reference), the mod downloader and
/// B for Brahmin Item Search: aubergine panels, bone text, a brahmin-pink selection bar with dark ink text, and box outlines that
/// stand out at least 3:1 from every panel they sit on.
pub const DEFAULT_THEME_ID: &str = "brahmin";

/// Return the palettes shipped with the application.
pub fn builtin_themes() -> Vec<Theme> {
    vec![
        theme("brahmin", "Brahmin", [c(0x19, 0x12, 0x16), c(0x22, 0x1A, 0x1E), c(0x2C, 0x22, 0x28), c(0xF4, 0xA3, 0xBE), c(0xF4, 0xA3, 0xBE), c(0xF7, 0xE8, 0xEC), c(0xBD, 0xA3, 0xAD), c(0x9A, 0x5C, 0x72), c(0xFF, 0x7A, 0x4D), c(0xA6, 0xDB, 0x7E), c(0xFF, 0xC4, 0x6B), c(0x2B, 0x0F, 0x1C)]),
        classic_style("classic", "Classic", c(12, 18, 24), c(20, 31, 38), c(63, 220, 176), c(90, 123, 132), c(0, 0, 0)),
        classic_style("amber", "Amber", c(25, 17, 8), c(42, 28, 13), c(255, 184, 77), c(151, 104, 47), c(0, 0, 0)),
        classic_style("ocean", "Ocean", c(7, 17, 31), c(12, 32, 55), c(80, 190, 255), c(59, 112, 155), c(0, 0, 0)),
        classic_style("forest", "Forest", c(8, 22, 15), c(17, 40, 27), c(120, 220, 122), c(75, 135, 81), c(0, 0, 0)),
        classic_style("rose", "Rose", c(27, 12, 22), c(48, 19, 38), c(255, 125, 186), c(147, 75, 114), c(0, 0, 0)),
        classic_style("mono", "Mono", c(0, 0, 0), c(28, 28, 28), c(255, 255, 255), c(128, 128, 128), c(0, 0, 0)),
        // From the original F76Manager's bundled themes.
        theme("fallout", "Fallout", [c(0x12, 0x12, 0x12), c(0x1E, 0x1E, 0x1E), c(0x2D, 0x2D, 0x2D), c(0xB8, 0xC5, 0xA4), c(0xFF, 0xB6, 0x42), c(0xE0, 0xE0, 0xE0), c(0xA0, 0xA0, 0xA0), c(0x33, 0x33, 0x33), c(0xFF, 0x52, 0x52), c(0x4C, 0xAF, 0x50), c(0xFF, 0xEB, 0x3B), c(0x12, 0x12, 0x12)]),
        theme("vault-tec", "Vault-Tec Blue", [c(0x0A, 0x16, 0x28), c(0x12, 0x20, 0x3A), c(0x1C, 0x30, 0x50), c(0x4F, 0xC3, 0xF7), c(0xFF, 0xD5, 0x4F), c(0xE3, 0xF2, 0xFD), c(0x90, 0xCA, 0xF9), c(0x1E, 0x3A, 0x5F), c(0xEF, 0x53, 0x50), c(0x66, 0xBB, 0x6A), c(0xFF, 0xCA, 0x28), c(0x0A, 0x16, 0x28)]),
        theme("red-black", "Red and Black", [c(0, 0, 0), c(0, 0, 0), c(0, 0, 0), c(0xC6, 0x28, 0x28), c(0xFF, 0x8A, 0x65), c(0xF5, 0xF5, 0xF5), Color::rgba(0xF5, 0xF5, 0xF5, 140), Color::rgba(0xC6, 0x28, 0x28, 56), c(0xEF, 0x53, 0x50), c(0x66, 0xBB, 0x6A), c(0xFF, 0xCA, 0x28), c(0xFF, 0xFF, 0xFF)]),
        theme("black-white", "Enclave", [c(0, 0, 0), c(0, 0, 0), c(0x0A, 0x0A, 0x0A), c(0xFF, 0xFF, 0xFF), c(0xE0, 0xE0, 0xE0), c(0xFF, 0xFF, 0xFF), Color::rgba(255, 255, 255, 140), Color::rgba(255, 255, 255, 56), c(0xF4, 0x43, 0x36), c(0xBD, 0xBD, 0xBD), c(0xEE, 0xEE, 0xEE), c(0, 0, 0)]),
    ]
}

/// The id of the theme the old per-TUI `ThemeId` setting stands for.
pub fn legacy_id(theme: ThemeId) -> &'static str { match theme { ThemeId::Classic => "classic", ThemeId::Amber => "amber", ThemeId::Ocean => "ocean", ThemeId::Forest => "forest", ThemeId::Rose => "rose", ThemeId::Mono => "mono" } }

/// Lower-case ascii id made from a display name ("My Theme!" becomes "my-theme").
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() { if ch.is_ascii_alphanumeric() { out.push(ch.to_ascii_lowercase()); } else if !out.ends_with('-') && !out.is_empty() { out.push('-'); } }
    let trimmed = out.trim_end_matches('-').to_string();
    if trimmed.is_empty() { "theme".to_string() } else { trimmed }
}

/// Return the user palette directory beside the state file.
pub fn themes_dir(state_file: &Path) -> PathBuf { state_file.parent().unwrap_or(Path::new(".")).join("themes") }

/// Built-in themes followed by the user's, plus a warning for each theme file that could not be read.
pub fn load_all(dir: &Path) -> (Vec<Theme>, Vec<String>) {
    let mut themes = builtin_themes();
    let mut warnings = Vec::new();
    let mut files = fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"))).collect::<Vec<_>>()).unwrap_or_default();
    files.sort();
    for path in files {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        match fs::read_to_string(&path).map_err(anyhow::Error::from).and_then(|text| serde_json::from_str::<Theme>(&text).map_err(anyhow::Error::from)) {
            Ok(theme) if themes.iter().any(|existing| existing.id == theme.id) => warnings.push(tr!("{name}: id '{id}' is already taken, skipped", name, id = theme.id)),
            Ok(theme) => themes.push(theme),
            Err(error) => warnings.push(format!("{name}: {error}")),
        }
    }
    (themes, warnings)
}

/// Whether the ID belongs to a shipped theme.
pub fn is_builtin(id: &str) -> bool { builtin_themes().iter().any(|theme| theme.id == id) }

/// The theme with this id, else the default one.
pub fn find_or_default<'a>(themes: &'a [Theme], id: &str) -> &'a Theme {
    themes.iter().find(|theme| theme.id == id).or_else(|| themes.iter().find(|theme| theme.id == DEFAULT_THEME_ID)).unwrap_or(&themes[0])
}

/// Save a user theme as `<dir>/<id>.json`. A built-in id cannot be overwritten; the id is made unique by the caller via [`unique_id`].
pub fn save_user_theme(dir: &Path, theme: &Theme) -> Result<PathBuf> {
    anyhow::ensure!(!is_builtin(&theme.id), "'{}' is a built-in theme and cannot be overwritten; save a copy under a new name", theme.name);
    anyhow::ensure!(theme.id == slug(&theme.id), "{}", tr!("theme id must be lower-case letters, digits and dashes"));
    fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.json", theme.id));
    crate::atomic_write(&path, serde_json::to_string_pretty(theme)?.as_bytes())?;
    Ok(path)
}

/// Delete the user theme file for the ID after checking that the theme can be removed.
pub fn delete_user_theme(dir: &Path, id: &str) -> Result<()> {
    anyhow::ensure!(!is_builtin(id), "{}", tr!("built-in themes cannot be deleted"));
    let path = dir.join(format!("{}.json", slug(id)));
    anyhow::ensure!(path.is_file(), "no user theme '{id}'");
    fs::remove_file(path)?;
    Ok(())
}

/// `base`, or `base-2`, `base-3`... when that id is already used by a built-in or user theme.
pub fn unique_id(dir: &Path, base: &str) -> String {
    let (themes, _) = load_all(dir);
    let base = slug(base);
    if !themes.iter().any(|theme| theme.id == base) { return base; }
    (2..).map(|n| format!("{base}-{n}")).find(|candidate| !themes.iter().any(|theme| &theme.id == candidate)).expect("unbounded range")
}

const MAX_THEME_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Import a theme file (see [`import_theme`]) into the user themes in `dir`.
pub fn import_into(dir: &Path, path: &Path) -> Result<Theme> { let imported = import_theme(path, dir)?; save_user_theme(dir, &imported)?; Ok(imported) }
/// Save `source` as a new user theme named `name` (blank: `<name> copy`) with an id of its own.
pub fn copy_as(dir: &Path, source: &Theme, name: &str) -> Result<Theme> {
    let name = if name.trim().is_empty() { tr!("{name} copy", name = source.name) } else { name.trim().to_string() };
    let copy = Theme { id: unique_id(dir, &name), name, ..source.clone() };
    save_user_theme(dir, &copy)?;
    Ok(copy)
}
/// Read a theme from a `.f76theme` package (the original app's zip with a manifest.json) or from one of this app's `.json` theme files.
/// The returned theme has a fresh id (derived from its name) so it never collides with an existing one.
pub fn import_theme(path: &Path, dir: &Path) -> Result<Theme> {
    anyhow::ensure!(path.is_file(), "{} is not a file", path.display());
    anyhow::ensure!(fs::metadata(path)?.len() <= MAX_THEME_FILE_BYTES, "{}", tr!("theme file is larger than 2 MiB"));
    let extension = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let mut theme = match extension.as_str() {
        "f76theme" | "zip" => parse_package(path)?,
        "json" => serde_json::from_str::<Theme>(&fs::read_to_string(path)?).context(tr!("not a valid theme file"))?,
        _ => anyhow::bail!("{}", tr!("themes are .f76theme or .json files")),
    };
    anyhow::ensure!(!theme.name.trim().is_empty(), "{}", tr!("the theme has no name"));
    theme.name = theme.name.trim().to_string();
    theme.id = unique_id(dir, &theme.name);
    Ok(theme)
}

fn parse_package(path: &Path) -> Result<Theme> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Manifest { display_name: Option<String>, id: Option<String>, tokens: std::collections::BTreeMap<String, String> }
    let mut zip = zip::ZipArchive::new(fs::File::open(path)?).context(tr!("not a valid .f76theme package"))?;
    let mut manifest = String::new();
    zip.by_name("manifest.json").context(tr!("package has no manifest.json"))?.take(MAX_THEME_FILE_BYTES).read_to_string(&mut manifest)?;
    let manifest: Manifest = serde_json::from_str(&manifest).context(tr!("manifest.json is not valid"))?;
    let token = |name: &str| -> Result<Color> { Color::parse(manifest.tokens.get(name).with_context(|| format!("manifest is missing the '{name}' color"))?).with_context(|| format!("bad '{name}' color")) };
    Ok(Theme {
        id: manifest.id.clone().unwrap_or_default(),
        name: manifest.display_name.or(manifest.id).unwrap_or_else(|| "Imported theme".into()),
        background: token("bg-dark")?, surface: token("bg-surface")?, surface_light: token("bg-surface-light")?, primary: token("primary-green")?, accent: token("accent-amber")?,
        text: token("text-main")?, text_muted: token("text-muted")?, border: token("border-color")?, danger: token("danger-red")?, success: token("success-green")?,
        warning: token("warning-yellow")?, on_primary: token("on-primary")?,
    })
}

/// The xterm 256-color palette index closest to an RGB color, for terminals without 24-bit color.
pub fn nearest_ansi256(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let level = |value: u8| (0..6usize).min_by_key(|&index| (LEVELS[index] - i32::from(value)).abs()).unwrap_or(0);
    let (ri, gi, bi) = (level(r), level(g), level(b));
    let distance = |(cr, cg, cb): (i32, i32, i32)| (cr - i32::from(r)).pow(2) + (cg - i32::from(g)).pow(2) + (cb - i32::from(b)).pow(2);
    let cube_distance = distance((LEVELS[ri], LEVELS[gi], LEVELS[bi]));
    let average = (i32::from(r) + i32::from(g) + i32::from(b)) / 3;
    let gray_step = ((average - 8 + 5) / 10).clamp(0, 23);
    let gray = 8 + 10 * gray_step;
    if distance((gray, gray, gray)) < cube_distance { 232 + gray_step as u8 } else { (16 + 36 * ri + 6 * gi + bi) as u8 }
}
impl Color {
    /// Find the nearest xterm 256-color index using the RGB channels.
    pub fn ansi256(self) -> u8 { nearest_ansi256(self.r, self.g, self.b) }
}

/// Whether the terminal advertises 24-bit color (`COLORTERM=truecolor` or `24bit`).
pub fn truecolor_supported(var: EnvLookup) -> bool {
    var("COLORTERM").is_some_and(|value| { let value = value.to_string_lossy().to_ascii_lowercase(); value.contains("truecolor") || value.contains("24bit") })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::io::Write;

    fn package(dir: &TempDir, name: &str, manifest: &str) -> PathBuf {
        let path = dir.path().join(name);
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        zip.start_file("manifest.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(manifest.as_bytes()).unwrap();
        zip.start_file("logo.png", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&[0x89, b'P', b'N', b'G']).unwrap();
        zip.finish().unwrap();
        path
    }
    const MANIFEST: &str = r##"{"formatVersion":1,"id":"sunset","displayName":"Sunset Drive","logoLayout":{},"tokens":{"bg-dark":"#101018","bg-surface":"#1a1a26","bg-surface-light":"#26263a","primary-green":"#ff8c42","primary-rgb":"255, 140, 66","accent-amber":"#ffd166","text-main":"#f2f2f2","text-muted":"rgba(242, 242, 242, 0.6)","border-color":"rgba(255, 140, 66, 0.25)","danger-red":"#ff5c5c","success-green":"#6fcf97","warning-yellow":"#f2c94c","on-primary":"#101018"}}"##;

    #[test]
    fn readable_text_holds_for_every_built_in_theme_and_rescues_a_broken_one() {
        let mut broken = builtin_themes()[0].clone();
        for role in [Role::Text, Role::TextMuted, Role::Warning, Role::Danger, Role::Success, Role::Accent, Role::Primary, Role::OnPrimary] { broken.set_color(role, broken.background); }
        for theme in builtin_themes().iter().chain([&broken]) {
            let safe = theme.with_readable_text();
            for back in [theme.background, theme.surface, theme.surface_light] { assert!(safe.text.contrast(back) >= 4.5, "{}: text", theme.name); }
            for (what, front, back, minimum) in [("muted", safe.text_muted, theme.surface, 3.0), ("on primary", safe.on_primary, theme.primary, 4.5), ("accent", safe.accent, theme.surface, 3.0),
                ("warning", safe.warning, theme.surface, 3.0), ("success", safe.success, theme.surface, 3.0), ("danger", safe.danger, theme.surface, 3.0), ("primary text", safe.primary_as_text(), theme.surface, 3.0)] {
                assert!(front.contrast(back) >= minimum, "{}: {what} is {:.1}:1", theme.name, front.contrast(back));
            }
            assert_eq!((safe.background, safe.surface, safe.primary), (theme.background, theme.surface, theme.primary), "fills are kept");
        }
    }

    #[test]
    fn colors_parse_from_hex_and_css_forms_and_round_trip() {
        assert_eq!(Color::parse("#1EFF00").unwrap(), Color::rgb(30, 255, 0));
        assert_eq!(Color::parse("#0f8").unwrap(), Color::rgb(0, 255, 136));
        assert_eq!(Color::parse("#11223380").unwrap(), Color::rgba(0x11, 0x22, 0x33, 0x80));
        assert_eq!(Color::parse("rgba(255, 255, 255, 0.55)").unwrap(), Color::rgba(255, 255, 255, 140));
        assert_eq!(Color::parse(" RGB(1,2,3) ").unwrap(), Color::rgb(1, 2, 3));
        for bad in ["", "#12", "#GGGGGG", "red", "rgb(1,2)", "rgb(300,0,0)", "rgba(0,0,0,2)", "#12345é"] { assert!(Color::parse(bad).is_err(), "{bad}"); }
        for color in [Color::rgb(0, 0, 0), Color::rgb(30, 255, 0), Color::rgba(1, 2, 3, 4)] { assert_eq!(Color::parse(&color.to_hex()).unwrap(), color); }
    }

    #[test]
    fn contrast_and_translucent_compositing() {
        assert!((Color::rgb(0, 0, 0).contrast(Color::rgb(255, 255, 255)) - 21.0).abs() < 0.01);
        assert!((Color::rgb(10, 10, 10).contrast(Color::rgb(10, 10, 10)) - 1.0).abs() < 0.001);
        assert_eq!(Color::rgba(255, 255, 255, 0).over(Color::rgb(10, 20, 30)), Color::rgb(10, 20, 30));
        assert_eq!(Color::rgba(255, 255, 255, 255).over(Color::rgb(10, 20, 30)), Color::rgb(255, 255, 255));
    }

    #[test]
    fn built_in_themes_are_unique_complete_and_readable() {
        let themes = builtin_themes();
        let mut ids = themes.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), themes.len());
        assert_eq!(themes.len(), 11);
        for id in ["brahmin", "classic", "amber", "ocean", "forest", "rose", "mono", "fallout", "vault-tec", "red-black", "black-white"] { assert!(themes.iter().any(|t| t.id == id), "{id}"); }
        for theme in &themes { assert_eq!(theme.problems(), Vec::<String>::new(), "{} has readability problems", theme.name); assert_eq!(theme.id, slug(&theme.id)); }
    }

    #[test]
    fn the_original_tui_colors_are_preserved() {
        let classic = find_or_default(&builtin_themes(), "classic").clone();
        assert_eq!((classic.background, classic.surface, classic.primary, classic.border, classic.on_primary), (c(12, 18, 24), c(20, 31, 38), c(63, 220, 176), c(90, 123, 132), c(0, 0, 0)));
        assert_eq!(legacy_id(ThemeId::Rose), "rose");
        for legacy in [ThemeId::Classic, ThemeId::Amber, ThemeId::Ocean, ThemeId::Forest, ThemeId::Rose, ThemeId::Mono] { assert!(is_builtin(legacy_id(legacy))); }
    }

    #[test]
    fn roles_cover_every_field_and_keys_resolve() {
        let mut theme = builtin_themes().remove(0);
        for (index, role) in Role::ALL.into_iter().enumerate() {
            let marker = Color::rgb(index as u8, 1, 2);
            theme.set_color(role, marker);
            assert_eq!(theme.color(role), marker, "{role:?}");
            assert_eq!(Role::from_key(role.key()), Some(role));
        }
        assert_eq!(Role::from_key(" Primary "), Some(Role::Primary));
        assert_eq!(Role::from_key("nope"), None);
        let mut colors = Role::ALL.map(|role| theme.color(role));
        colors.sort_by_key(|c| (c.r, c.g, c.b));
        colors.windows(2).for_each(|pair| assert_ne!(pair[0], pair[1], "two roles share a field"));
    }

    #[test]
    fn problems_flags_unreadable_combinations() {
        let mut theme = builtin_themes().remove(0);
        theme.text = theme.background;
        theme.on_primary = theme.primary;
        let problems = theme.problems();
        assert!(problems.iter().any(|p| p.contains("Text on the background")) && problems.iter().any(|p| p.contains("primary color")), "{problems:?}");
    }

    #[test]
    fn user_themes_save_load_delete_and_never_shadow_built_ins() {
        let dir = TempDir::new("themes-user");
        let themes_dir = dir.path().join("themes");
        let mut mine = find_or_default(&builtin_themes(), "ocean").clone();
        mine.id = unique_id(&themes_dir, "My Ocean");
        mine.name = "My Ocean".into();
        mine.primary = c(1, 2, 3);
        assert_eq!(mine.id, "my-ocean");
        save_user_theme(&themes_dir, &mine).unwrap();
        let (all, warnings) = load_all(&themes_dir);
        assert!(warnings.is_empty());
        assert_eq!(all.len(), 12);
        assert_eq!(find_or_default(&all, "my-ocean").primary, c(1, 2, 3));
        assert_eq!(unique_id(&themes_dir, "My Ocean"), "my-ocean-2");
        assert_eq!(unique_id(&themes_dir, "Classic"), "classic-2", "built-in ids are reserved");
        let mut clash = mine.clone();
        clash.id = "classic".into();
        assert!(save_user_theme(&themes_dir, &clash).is_err());
        assert!(delete_user_theme(&themes_dir, "classic").is_err());
        delete_user_theme(&themes_dir, "my-ocean").unwrap();
        assert_eq!(load_all(&themes_dir).0.len(), 11);
        assert!(delete_user_theme(&themes_dir, "my-ocean").is_err());
    }

    #[test]
    fn broken_or_clashing_theme_files_are_skipped_with_a_warning() {
        let dir = TempDir::new("themes-broken");
        let themes_dir = dir.path().join("themes");
        dir.write("themes/garbage.json", b"{ nope");
        dir.write("themes/badcolor.json", br##"{"id":"x","name":"X","background":"red"}"##);
        let mut clash = builtin_themes().remove(0);
        clash.name = "Dup".into();
        dir.write("themes/dup.json", serde_json::to_string(&clash).unwrap().as_bytes());
        let (all, warnings) = load_all(&themes_dir);
        assert_eq!(all.len(), 11);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("already taken")));
    }

    #[test]
    fn f76theme_packages_import_with_a_fresh_id() {
        let dir = TempDir::new("themes-import");
        let package = package(&dir, "Sunset.f76theme", MANIFEST);
        let theme = import_theme(&package, &dir.path().join("themes")).unwrap();
        assert_eq!((theme.name.as_str(), theme.id.as_str()), ("Sunset Drive", "sunset-drive"));
        assert_eq!((theme.primary, theme.on_primary), (c(0xFF, 0x8C, 0x42), c(0x10, 0x10, 0x18)));
        assert_eq!(theme.text_muted, Color::rgba(242, 242, 242, 153));
        assert!(theme.problems().is_empty(), "{:?}", theme.problems());
        save_user_theme(&dir.path().join("themes"), &theme).unwrap();
        assert_eq!(import_theme(&package, &dir.path().join("themes")).unwrap().id, "sunset-drive-2", "importing twice does not overwrite");
    }

    #[test]
    fn the_original_apps_bundled_themes_import_correctly() {
        // keep in step with the tokens of the .f76theme files shipped with F76Manager
        let dir = TempDir::new("themes-bundled");
        let manifest = r##"{"id":"fallout","displayName":"Fallout (default)","tokens":{"bg-dark":"#121212","bg-surface":"#1e1e1e","bg-surface-light":"#2d2d2d","primary-green":"#b8c5a4","primary-rgb":"184, 197, 164","accent-amber":"#ffb642","text-main":"#e0e0e0","text-muted":"#a0a0a0","border-color":"#333333","danger-red":"#ff5252","success-green":"#4caf50","warning-yellow":"#ffeb3b","on-primary":"#121212"}}"##;
        let imported = import_theme(&package(&dir, "f.f76theme", manifest), &dir.path().join("t")).unwrap();
        let built_in = find_or_default(&builtin_themes(), "fallout").clone();
        assert_eq!(Role::ALL.map(|r| imported.color(r)), Role::ALL.map(|r| built_in.color(r)), "the built-in Fallout theme matches the original's tokens");
    }

    #[test]
    fn bad_packages_and_files_are_rejected_with_clear_errors() {
        let dir = TempDir::new("themes-bad");
        let themes_dir = dir.path().join("t");
        let missing = package(&dir, "missing.f76theme", r##"{"id":"x","displayName":"X","tokens":{"bg-dark":"#000000"}}"##);
        assert!(import_theme(&missing, &themes_dir).unwrap_err().to_string().contains("missing"));
        let bad_color = package(&dir, "badcolor.f76theme", &MANIFEST.replace("#ff8c42", "orange"));
        assert!(import_theme(&bad_color, &themes_dir).is_err());
        assert!(import_theme(&dir.write("junk.f76theme", b"not a zip"), &themes_dir).is_err());
        assert!(import_theme(&dir.write("theme.txt", b"{}"), &themes_dir).unwrap_err().to_string().contains(".f76theme or .json"));
        assert!(import_theme(&dir.path().join("nope.json"), &themes_dir).is_err());
        let no_manifest = dir.path().join("nomanifest.f76theme");
        let mut zip = zip::ZipWriter::new(fs::File::create(&no_manifest).unwrap());
        zip.start_file("logo.png", zip::write::SimpleFileOptions::default()).unwrap();
        zip.finish().unwrap();
        assert!(import_theme(&no_manifest, &themes_dir).unwrap_err().to_string().contains("manifest.json"));
    }

    #[test]
    fn json_theme_files_round_trip_through_import() {
        let dir = TempDir::new("themes-json");
        let mut theme = builtin_themes().remove(2);
        theme.name = "Shared Ocean".into();
        let file = dir.write("shared.json", serde_json::to_string_pretty(&theme).unwrap().as_bytes());
        let imported = import_theme(&file, &dir.path().join("t")).unwrap();
        assert_eq!((imported.id.as_str(), imported.primary), ("shared-ocean", theme.primary));
    }

    #[test]
    fn slugs_and_truecolor_detection() {
        assert_eq!(slug("My Theme!"), "my-theme");
        assert_eq!(slug("  --  "), "theme");
        assert_eq!(slug("Vault-Tec Blue"), "vault-tec-blue");
        let env = |pairs: &'static [(&'static str, &'static str)]| move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| std::ffi::OsString::from(v));
        assert!(truecolor_supported(&env(&[("COLORTERM", "truecolor")])));
        assert!(truecolor_supported(&env(&[("COLORTERM", "24bit")])));
        assert!(!truecolor_supported(&env(&[("TERM", "xterm-256color")])));
        assert!(!truecolor_supported(&env(&[("COLORTERM", "yes")])));
    }

    #[test]
    fn nearest_256_color_picks_the_cube_or_the_gray_ramp() {
        assert_eq!(nearest_ansi256(255, 0, 0), 196);
        assert_eq!(nearest_ansi256(0, 0, 0), 16);
        assert_eq!(nearest_ansi256(255, 255, 255), 231);
        assert_eq!(nearest_ansi256(128, 128, 128), 244, "a mid gray lands on the gray ramp, not the cube");
        assert_eq!(nearest_ansi256(30, 255, 0), 46);
        assert_eq!(Color::rgb(95, 135, 175).ansi256(), 67, "exact cube colors map to themselves");
    }
}
