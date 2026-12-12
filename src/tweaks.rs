//! Game tweaks: the performance, graphics and network options from the original F76Manager, as data plus the exact INI writes and
//! reads behind each one. Both frontends render this catalog and drive a [`TweakSession`], so they cannot disagree about what an
//! option is, what it writes, or how it is detected.

use crate::{i18n, ini_docs::{DiskSync, IniDocs, IniTarget}, ArchiveList, ModEntry};
use anyhow::{Context, Result};
use std::{collections::BTreeMap, path::{Path, PathBuf}};

/// Group of related game INI tweaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    /// Performance settings.
    Performance,
    /// Graphics settings.
    Graphics,
    /// Network settings.
    Network,
    /// Mod and archive settings.
    Mods,
}
impl Category {
    /// Categories in display order.
    pub const ALL: [Category; 4] = [Category::Performance, Category::Graphics, Category::Network, Category::Mods];
    /// Return the English category label.
    pub fn label(self) -> &'static str { match self { Self::Performance => "Performance", Self::Graphics => "Graphics", Self::Network => "Network", Self::Mods => "Mods and archives" } }
    /// [`Category::label`] in the interface language.
    pub fn name(self) -> &'static str { match self { Self::Performance => i18n::text("cat_performance", self.label()), Self::Graphics => i18n::text("cat_graphics", self.label()), Self::Network => i18n::text("cat_network", self.label()), Self::Mods => self.label() } }
}

/// A value staged by the tweak editor or stored in a profile.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Value {
    /// On or off value.
    Bool(bool),
    /// Selected option stored as its text value.
    Choice(String),
    /// Integer value in the tweak's editor units.
    Number(i64),
}
impl Value {
    /// Create an owned option from its text value.
    pub fn choice(text: &str) -> Self { Self::Choice(text.to_string()) }
    /// Whether the value is the enabled boolean.
    pub fn as_bool(&self) -> bool { matches!(self, Self::Bool(true)) }
    /// Return the numeric value, or zero for other kinds.
    pub fn as_number(&self) -> i64 { if let Self::Number(n) = self { *n } else { 0 } }
    /// Return the option text, or an empty string for other kinds.
    pub fn as_text(&self) -> &str { if let Self::Choice(t) = self { t } else { "" } }
}

/// Editor control and accepted value shape for a tweak.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// Boolean switch.
    Toggle,
    /// Select one of the supplied option strings.
    Choice(&'static [&'static str]),
    /// Whole-number slider. `divisor` is only for display (gamma is stored as tenths, shown as 0.8 to 1.4). `step` is how far one
    /// keypress moves the value in the TUI (sliders in the GUI move freely).
    Range {
        /// Minimum editor value.
        min: i64,
        /// Maximum editor value.
        max: i64,
        /// Scale factor used to convert editor units to INI units.
        divisor: i64,
        /// Increment used by the editor control.
        step: i64,
    },
}

#[derive(Clone, Copy, Debug)]
enum Def { Bool(bool), Text(&'static str), Num(i64) }

/// Definition of a game setting that can be read and written by the tweak editor.
#[derive(Clone, Copy, Debug)]
pub struct Tweak {
    /// Stable key used for lookup and profile storage.
    pub id: &'static str,
    /// Grouping used in the editor.
    pub category: Category,
    /// English setting name.
    pub label: &'static str,
    /// English explanation of the setting.
    pub description: &'static str,
    /// English caution shown when applicable.
    pub warning: Option<&'static str>,
    /// Control and value type.
    pub kind: Kind,
    default: Def,
}
impl Tweak {
    /// The label, description and warning in the interface language.
    pub fn name(&self) -> &'static str { i18n::text(&format!("tweak_{}", self.id), self.label) }
    /// Return the localized explanation of the setting.
    pub fn about(&self) -> &'static str { i18n::text(&format!("tweak_{}_desc", self.id), self.description) }
    /// Return the localized warning when the tweak has one.
    pub fn caution(&self) -> Option<&'static str> { self.warning.map(|warning| i18n::text(&format!("tweak_{}_warning", self.id), warning)) }
    /// Return the value used when the INIs do not supply one.
    pub fn default_value(&self) -> Value { match self.default { Def::Bool(b) => Value::Bool(b), Def::Text(t) => Value::choice(t), Def::Num(n) => Value::Number(n) } }
    const fn warn(mut self, warning: &'static str) -> Self { self.warning = Some(warning); self }
    const fn stepped(mut self, amount: i64) -> Self { if let Kind::Range { min, max, divisor, .. } = self.kind { self.kind = Kind::Range { min, max, divisor, step: amount }; } self }

    /// The value one keypress away: toggles flip, choices move through their options and wrap around, ranges move by their step
    /// (ten steps when `big`) and stop at the ends. `direction` is -1 or 1. A current value outside the options (for example "Off" in
    /// a decals INI) moves to the first or last option.
    pub fn step_value(&self, current: &Value, direction: i32, big: bool) -> Value {
        let direction = if direction < 0 { -1 } else { 1 };
        match (&self.kind, current) {
            (Kind::Toggle, value) => Value::Bool(!value.as_bool()),
            (Kind::Choice(options), value) => {
                let position = options.iter().position(|option| *option == value.as_text());
                let next = match position { Some(index) => (index as i32 + direction).rem_euclid(options.len() as i32) as usize, None => if direction > 0 { 0 } else { options.len() - 1 } };
                Value::choice(options[next])
            }
            (Kind::Range { min, max, step, .. }, value) => Value::Number((value.as_number() + i64::from(direction) * step * if big { 10 } else { 1 }).clamp(*min, *max)),
        }
    }
    /// Text for a value as shown to the user (gamma in tenths becomes a decimal).
    pub fn display(&self, value: &Value) -> String {
        match (&self.kind, value) {
            (_, Value::Bool(b)) => if *b { "On".into() } else { i18n::option("Off").into() },
            (Kind::Range { divisor, .. }, Value::Number(n)) if *divisor > 1 => format!("{:.1}", *n as f64 / *divisor as f64),
            (_, Value::Number(n)) => n.to_string(),
            (_, Value::Choice(t)) => i18n::option(t).into(),
        }
    }
    /// Whether `value` has the right shape for this tweak and, for choices, is one of the offered options.
    pub fn accepts(&self, value: &Value) -> bool {
        match (&self.kind, value) {
            (Kind::Toggle, Value::Bool(_)) => true,
            (Kind::Choice(options), Value::Choice(t)) => options.contains(&t.as_str()),
            (Kind::Range { min, max, .. }, Value::Number(n)) => n >= min && n <= max,
            _ => false,
        }
    }
}

const fn toggle(id: &'static str, category: Category, label: &'static str, description: &'static str, default: bool) -> Tweak {
    Tweak { id, category, label, description, warning: None, kind: Kind::Toggle, default: Def::Bool(default) }
}
const fn choice(id: &'static str, category: Category, label: &'static str, description: &'static str, options: &'static [&'static str], default: &'static str) -> Tweak {
    Tweak { id, category, label, description, warning: None, kind: Kind::Choice(options), default: Def::Text(default) }
}
const fn range(id: &'static str, category: Category, label: &'static str, description: &'static str, min: i64, max: i64, default: i64) -> Tweak {
    Tweak { id, category, label, description, warning: None, kind: Kind::Range { min, max, divisor: 1, step: 1 }, default: Def::Num(default) }
}

use Category::{Graphics as G, Mods as M, Network as N, Performance as P};
const LMH: &[&str] = &["Low", "Medium", "High"];
const LMHU: &[&str] = &["Low", "Medium", "High", "Ultra"];

/// Supported tweak definitions in display order.
pub const CATALOG: &[Tweak] = &[
    // ---- Performance
    toggle("godrays", P, "Godrays", "Volumetric lighting from the sun. Turn off for a small FPS boost.", true),
    toggle("grass", P, "Grass", "Ground grass and foliage. Turn off to improve visibility and performance in forest areas.", true),
    toggle("rendergrass", P, "Grass Rendering", "Renders grass in the world. Turn off for a large FPS boost in wooded areas; the world will look barren.", true)
        .warn("Turning grass rendering off makes forests and fields look empty. Re-enable if you dislike the look."),
    range("grassfade", P, "Grass Fade Distance", "How far from the camera grass remains visible before fading out.", 0, 15000, 7000).stepped(500),
    choice("shadows", P, "Shadow Quality", "Adjust the distance and resolution of shadows.", LMHU, "High"),
    choice("shadowres", P, "Shadow Map Resolution", "Lower resolutions improve GPU performance at the cost of shadow sharpness.", &["512", "1024", "2048", "4096"], "2048"),
    choice("shadowfilter", P, "Shadow Filtering", "Adjusts PCF shadow filter quality.", LMH, "High"),
    toggle("focusshadows", P, "Focus Shadows", "Dynamic focus shadows on nearby objects. Turn off for better performance.", true),
    choice("volumquality", P, "Volumetric Lighting Quality", "Controls volumetric lighting quality separate from the godrays toggle.", LMH, "High"),
    toggle("fastload", P, "Faster Loading", "Reduces fade-in times, skips intro splash, and loads into worlds faster.", false)
        .warn("May freeze on startup. If that happens, close the game completely and launch again."),
    choice("texturequality", P, "Texture Quality", "Global texture quality level. Low may reduce VRAM usage.", LMHU, "High"),
    range("treedist", P, "Tree Load Distance", "How far trees and terrain blocks load. Also scales related terrain distances.", 5000, 100000, 25000).stepped(1000),
    range("lod", P, "Draw Distance (LOD)", "Controls how far away items and characters appear before popping in.", 10, 100, 50),
    choice("decals", P, "Decal Quantity", "Controls the number of bullet holes, scorch marks, and blood splatters.", LMHU, "High"),
    choice("decalsperframe", P, "Decals Per Frame", "Limits how many decals the game draws each frame.", LMH, "High"),
    toggle("ssr", P, "Screen Space Reflections", "Reflections on water and shiny surfaces. Disable for a noticeable FPS gain.", true),
    toggle("rainocclusion", P, "Rain Occlusion", "Wet-surface rain occlusion maps. Disable to save GPU time in weather.", true),
    toggle("npcshadowlights", P, "NPC Shadow Lights", "Allow NPCs to cast shadows from their lights.", true),
    toggle("tiledlighting", P, "Deferred Tiled Lighting", "Compute-shader deferred tiled lighting path.", true),
    toggle("ao", P, "Ambient Occlusion", "Adds contact shadows where surfaces meet. Turn off for a performance gain at the cost of depth detail.", true),
    toggle("blood", P, "Blood Splatter", "Blood splatter decals on surfaces. Turn off for a small performance boost and clearer visuals.", true),
    choice("gridload", P, "Cell Load Radius", "How many world cells load around you. Lower values can greatly improve FPS.", &["3", "5", "7", "9"], "5")
        .warn("Too few cells may cause pop-in or instability. Increase if the world loads incorrectly."),
    toggle("cellloads", P, "Background Cell Loading", "Allow the game to load cells in the background while playing.", true),
    toggle("vsync", P, "VSync", "Synchronizes frame rate with your monitor refresh rate to reduce screen tearing.", true)
        .warn("When turning VSync off, set your FPS cap below via Frame Rate Cap, and match it in your GPU driver or compositor."),
    choice("fpscap", P, "Frame Rate Cap", "60 enables VSync. Higher values disable VSync. This sets the game's own limit; on Linux you can also cap with MangoHud or gamescope.", &["60", "90", "120", "144", "Unlimited"], "144"),
    // ---- Graphics
    range("fov", G, "World / Third-Person FOV", "Third-person / world camera FOV as shown in game on 16:9. Saved to Fallout76Custom.ini [Display] fDefaultWorldFOV as the engine value (in-game x 3/4, e.g. 135 becomes 101.25).", 70, 120, 90),
    range("fov1st", G, "First-Person FOV", "Fallout76Custom.ini [Display] fDefault1stPersonFOV, the first-person view (default in-game often 70).", 70, 120, 90),
    toggle("motionblur", G, "Motion Blur", "Enable or disable background blur, radial blur, lens flare, and bokeh effects.", true),
    toggle("dof", G, "Depth of Field", "Blurs distant objects for a cinematic look. Turn off to keep the image sharp and improve clarity.", true),
    toggle("lensflare", G, "Lens Flares", "Lens flares from bright light sources. Turn off to remove the effect.", true),
    toggle("extrablur", G, "Extra Blur Effects", "Radial blur and bokeh-style post effects. Turn off for a crisper image.", true),
    toggle("vatsblur", G, "VATS Blur", "Enable or disable background blur while VATS targeting is active.", true),
    choice("taa", G, "Anti-Aliasing", "Choose between TAA, FXAA, or None.", &["None", "FXAA", "TAA"], "TAA"),
    choice("aniso", G, "Anisotropic Filtering", "Improves clarity of textures viewed at an angle.", &["None", "4x", "8x", "16x"], "16x"),
    choice("water", G, "Water Quality", "Adjust reflections and displacement of water surfaces.", LMH, "High"),
    range("lodsky", G, "Sky LOD Fade", "Sky cell LOD fade multiplier (higher = farther sky detail).", 1, 20, 10),
    range("leafanim", G, "Leaf Animation Distance", "Distance at which foliage animation dampens.", 1000, 8000, 3600).stepped(100),
    Tweak { id: "gamma", category: G, label: "Gamma", description: "Display gamma brightness. Adjust to taste on your monitor.", warning: Some("Looks different on every monitor, so verify in game."), kind: Kind::Range { min: 8, max: 14, divisor: 10, step: 1 }, default: Def::Num(10) },
    toggle("glassshader", G, "Glass Shader", "Enables glass refraction shader effects.", true),
    toggle("pbrshadows", G, "PBR Effect Shadows", "Allows PBR shadows on effect shaders.", true),
    choice("corpsehighlight", G, "Corpse Highlighting", "How strongly dead enemies are highlighted.", &["Off", "Low", "High"], "Low"),
    toggle("playernames", G, "Show Player Names", "Display other players' names in the world.", true),
    toggle("playerpings", G, "Show Player Pings", "Display other players' map pings.", true),
    range("conversationhistory", G, "Conversation History Size", "How much dialogue history is kept on screen.", 1, 10, 4),
    toggle("pipboyfx", G, "Pip-Boy CRT Effect", "Scanlines and screen curve on the Pip-Boy display. Turn off for a flat, crisp screen.", true)
        .warn("Turning the CRT effect off may make your Pip-Boy difficult or impossible to see and use. Turn this setting back on if that happens."),
    // ---- Network
    toggle("ping", N, "Network Optimization", "Attempts to reduce latency and jitter.", false),
    toggle("bandwidth", N, "Bandwidth Uncap", "Allow the game to use more available bandwidth.", false),
    // ---- Mods and archives (not in the original app; carried over from this port's INI presets)
    toggle("loosefiles", M, "Loose File Mod Support", "Lets the game load loose mod files from the Data folder by ignoring archive file dates (bInvalidateOlderFiles) and clearing sResourceDataDirsFinal.", false),
];

/// Look up a tweak by its exact ID.
pub fn find(id: &str) -> Option<&'static Tweak> { CATALOG.iter().find(|tweak| tweak.id == id) }
/// Iterate over tweaks in a category in catalog order.
pub fn in_category(category: Category) -> impl Iterator<Item = &'static Tweak> { CATALOG.iter().filter(move |tweak| tweak.category == category) }

// ---------------------------------------------------------------------------------------------------------------------------
// Presets
// ---------------------------------------------------------------------------------------------------------------------------

/// Named combination of default and overridden tweak values.
#[derive(Clone, Copy, Debug)]
pub struct Preset {
    /// Stable ID used to select the preset.
    pub id: &'static str,
    /// English preset name.
    pub name: &'static str, overrides: &'static [(&'static str, Def)],
}

/// The "Vanilla+" baseline every preset starts from (FOV and the mod options are never touched by presets).
const BASELINE: &[(&str, Def)] = &[
    ("godrays", Def::Bool(true)), ("grass", Def::Bool(true)), ("rendergrass", Def::Bool(true)), ("grassfade", Def::Num(7000)),
    ("shadows", Def::Text("High")), ("shadowres", Def::Text("2048")), ("shadowfilter", Def::Text("High")), ("focusshadows", Def::Bool(true)),
    ("volumquality", Def::Text("High")), ("texturequality", Def::Text("High")), ("treedist", Def::Num(25000)), ("lod", Def::Num(50)),
    ("decals", Def::Text("High")), ("decalsperframe", Def::Text("High")), ("ssr", Def::Bool(true)), ("rainocclusion", Def::Bool(true)),
    ("npcshadowlights", Def::Bool(true)), ("tiledlighting", Def::Bool(true)), ("ao", Def::Bool(true)), ("blood", Def::Bool(true)),
    ("gridload", Def::Text("5")), ("cellloads", Def::Bool(true)), ("fastload", Def::Bool(false)), ("vsync", Def::Bool(true)), ("fpscap", Def::Text("144")),
    ("motionblur", Def::Bool(true)), ("dof", Def::Bool(true)), ("lensflare", Def::Bool(true)), ("extrablur", Def::Bool(true)), ("vatsblur", Def::Bool(true)),
    ("taa", Def::Text("TAA")), ("aniso", Def::Text("16x")), ("water", Def::Text("High")), ("lodsky", Def::Num(10)), ("leafanim", Def::Num(3600)),
    ("gamma", Def::Num(10)), ("glassshader", Def::Bool(true)), ("pbrshadows", Def::Bool(true)), ("corpsehighlight", Def::Text("Low")),
    ("playernames", Def::Bool(true)), ("playerpings", Def::Bool(true)), ("conversationhistory", Def::Num(4)), ("pipboyfx", Def::Bool(true)),
    ("ping", Def::Bool(false)), ("bandwidth", Def::Bool(false)),
];

/// Presets offered in the tweak editor.
pub const PRESETS: &[Preset] = &[
    Preset { id: "vanilla", name: "Vanilla+", overrides: &[] },
    Preset { id: "performance", name: "Performance", overrides: &[
        ("godrays", Def::Bool(false)), ("grass", Def::Bool(false)), ("shadows", Def::Text("Low")), ("shadowres", Def::Text("1024")), ("shadowfilter", Def::Text("Medium")),
        ("focusshadows", Def::Bool(false)), ("volumquality", Def::Text("Medium")), ("texturequality", Def::Text("Medium")), ("treedist", Def::Num(15000)),
        ("lod", Def::Num(20)), ("decals", Def::Text("Low")), ("decalsperframe", Def::Text("Medium")), ("ssr", Def::Bool(false)), ("rendergrass", Def::Bool(true)),
        ("grassfade", Def::Num(4000)), ("fastload", Def::Bool(true)), ("vsync", Def::Bool(false)), ("fpscap", Def::Text("120")), ("motionblur", Def::Bool(false)),
        ("dof", Def::Bool(false)), ("lensflare", Def::Bool(false)), ("extrablur", Def::Bool(false)), ("vatsblur", Def::Bool(false)), ("taa", Def::Text("FXAA")),
        ("aniso", Def::Text("4x")), ("water", Def::Text("Low")), ("pipboyfx", Def::Bool(true)), ("ping", Def::Bool(true)), ("bandwidth", Def::Bool(true)), ("gridload", Def::Text("5")),
    ] },
    Preset { id: "ultra", name: "Ultra", overrides: &[
        ("shadows", Def::Text("Ultra")), ("shadowres", Def::Text("4096")), ("shadowfilter", Def::Text("High")), ("volumquality", Def::Text("High")),
        ("texturequality", Def::Text("Ultra")), ("treedist", Def::Num(50000)), ("lod", Def::Num(100)), ("decals", Def::Text("Ultra")),
        ("decalsperframe", Def::Text("High")), ("lodsky", Def::Num(20)), ("ping", Def::Bool(true)), ("bandwidth", Def::Bool(true)), ("fpscap", Def::Text("144")),
    ] },
    Preset { id: "potato", name: "Potato PC", overrides: &[
        ("godrays", Def::Bool(false)), ("grass", Def::Bool(false)), ("rendergrass", Def::Bool(false)), ("grassfade", Def::Num(2000)), ("shadows", Def::Text("Low")),
        ("shadowres", Def::Text("512")), ("shadowfilter", Def::Text("Low")), ("focusshadows", Def::Bool(false)), ("volumquality", Def::Text("Low")),
        ("texturequality", Def::Text("Low")), ("treedist", Def::Num(8000)), ("lod", Def::Num(10)), ("decals", Def::Text("Low")), ("decalsperframe", Def::Text("Low")),
        ("ssr", Def::Bool(false)), ("rainocclusion", Def::Bool(false)), ("npcshadowlights", Def::Bool(false)), ("tiledlighting", Def::Bool(false)),
        ("ao", Def::Bool(true)), ("blood", Def::Bool(false)), ("gridload", Def::Text("3")), ("cellloads", Def::Bool(false)), ("fastload", Def::Bool(true)),
        ("vsync", Def::Bool(false)), ("fpscap", Def::Text("60")), ("motionblur", Def::Bool(false)), ("dof", Def::Bool(false)), ("lensflare", Def::Bool(false)),
        ("extrablur", Def::Bool(false)), ("vatsblur", Def::Bool(false)), ("taa", Def::Text("None")), ("aniso", Def::Text("None")), ("water", Def::Text("Low")),
        ("lodsky", Def::Num(5)), ("leafanim", Def::Num(2000)), ("gamma", Def::Num(10)), ("glassshader", Def::Bool(false)), ("pbrshadows", Def::Bool(false)),
        ("pipboyfx", Def::Bool(true)), ("ping", Def::Bool(true)), ("bandwidth", Def::Bool(true)),
    ] },
];

/// Look up an available preset by its exact ID.
pub fn preset(id: &str) -> Option<&'static Preset> { PRESETS.iter().find(|preset| preset.id == id) }

impl Preset {
    /// The name in the interface language.
    pub fn display_name(&self) -> &'static str { i18n::text(&format!("tweak_preset_{}", self.id), self.name) }
    /// Every value this preset sets: the baseline with the preset's own overrides on top.
    pub fn values(&self) -> Vec<(&'static str, Value)> {
        BASELINE.iter().map(|(id, base)| {
            let def = self.overrides.iter().find(|(over, _)| over == id).map_or(*base, |(_, def)| *def);
            (*id, match def { Def::Bool(b) => Value::Bool(b), Def::Text(t) => Value::choice(t), Def::Num(n) => Value::Number(n) })
        }).collect()
    }
}

// ---------------------------------------------------------------------------------------------------------------------------
// Writing: what each option puts in the INI files
// ---------------------------------------------------------------------------------------------------------------------------

fn flag(on: bool) -> &'static str { if on { "1" } else { "0" } }
fn f4(value: f64) -> String { format!("{value:.4}") }
fn trimmed4(value: f64) -> String { let text = format!("{value:.4}"); text.trim_end_matches('0').trim_end_matches('.').to_string() }
const CUSTOM: IniTarget = IniTarget::Custom;
const PREFS: IniTarget = IniTarget::Prefs;

fn zero_dof_radii(docs: &mut IniDocs) { for key in ["fDOFMaxBlurRadius", "fDOFMinBlurRadius", "fDOFFarBlur", "fDOFNearBlur"] { docs.set_both("Display", key, "0.0000"); } }

/// Write one tweak into the in-memory INI documents. Fails for an unknown id or a value of the wrong shape for that tweak.
pub fn apply(docs: &mut IniDocs, id: &str, value: &Value) -> Result<()> {
    let tweak = find(id).with_context(|| format!("unknown tweak '{id}'"))?;
    anyhow::ensure!(tweak.accepts(value), "'{}' is not a valid value for {}", tweak.display(value), tweak.label);
    let on = value.as_bool();
    let text = value.as_text();
    let n = value.as_number();
    match id {
        "godrays" => docs.set(PREFS, "Display", "bVolumetricLightingEnable", flag(on)),
        "grass" => docs.set_both("Grass", "bAllowCreateGrass", flag(on)),
        "rendergrass" => docs.set(PREFS, "Grass", "bRenderGrass", flag(on)),
        "grassfade" => { docs.set(PREFS, "Grass", "fGrassStartFadeDistance", &f4(n as f64)); docs.set(PREFS, "Grass", "fGrassMaxStartFadeDistance", &f4(n as f64)); }
        "motionblur" => {
            docs.set_both("ImageSpace", "bMBEnable", flag(on));
            docs.set_both("ImageSpace", "bMBForce", flag(on));
            if !on {
                for key in ["bDoDepthOfField", "bDynamicDepthOfField", "bLensFlare", "bDoRadialBlur", "bScreenSpaceBokeh", "iRadialBlurLevel"] { docs.set_both("ImageSpace", key, "0"); }
                zero_dof_radii(docs);
            }
        }
        "dof" => {
            docs.set_both("ImageSpace", "bDynamicDepthOfField", flag(on));
            docs.set_both("ImageSpace", "bDoDepthOfField", flag(on));
            if on {
                // The original only cleaned Custom.ini here, which left the zeroed values in Prefs.ini and kept DOF effectively off.
                for key in ["fDOFMaxBlurRadius", "fDOFMinBlurRadius", "fDOFFarBlur", "fDOFNearBlur", "fDOFBlendRatio", "fDOFMinFocalCoefDist", "fDOFMaxFocalCoefDist", "fDOFDynamicFarRange", "fDOFCenterWeightInt", "fDOFFarDistance"] { docs.remove_both("Display", key); }
                docs.remove_both("ImageSpace", "iRadialBlurLevel");
            } else {
                zero_dof_radii(docs);
                docs.set_both("ImageSpace", "bScreenSpaceBokeh", "0");
                docs.set_both("ImageSpace", "iRadialBlurLevel", "0");
                docs.set_both("Display", "fDOFBlendRatio", "0.0000");
                for key in ["fDOFMinFocalCoefDist", "fDOFMaxFocalCoefDist", "fDOFFarDistance"] { docs.set_both("Display", key, "999999.0"); }
                docs.set_both("Display", "fDOFDynamicFarRange", "9999.0");
                docs.set_both("Display", "fDOFCenterWeightInt", "0.0");
            }
        }
        "lensflare" => docs.set_both("ImageSpace", "bLensFlare", flag(on)),
        "extrablur" => { docs.set_both("ImageSpace", "bDoRadialBlur", flag(on)); docs.set_both("ImageSpace", "bScreenSpaceBokeh", flag(on)); }
        "vatsblur" => docs.set_both("VATS", "bVATSBlur", flag(on)),
        "fov" => { docs.set(CUSTOM, "Display", "fDefaultWorldFOV", &trimmed4(n as f64 * 3.0 / 4.0)); ensure_fov_stable(docs); }
        "fov1st" => { docs.set(CUSTOM, "Display", "fDefault1stPersonFOV", &n.to_string()); ensure_fov_stable(docs); }
        "shadows" => {
            let distance = match text { "Low" => "6000", "High" => "14000", "Ultra" => "20000", _ => "9000" };
            docs.set(PREFS, "Display", "fShadowDistance", distance);
            docs.set(PREFS, "Display", "fDirShadowDistance", distance);
        }
        "shadowres" => docs.set(PREFS, "Display", "iShadowMapResolution", text),
        "shadowfilter" => {
            let level = match text { "Low" => "0", "Medium" => "1", _ => "3" };
            docs.set(PREFS, "Display", "uiShadowFilter", level);
            docs.set(PREFS, "Display", "uiOrthoShadowFilter", level);
        }
        "focusshadows" => { let count = if on { "4" } else { "0" }; docs.set(PREFS, "Display", "iMaxFocusShadows", count); docs.set(PREFS, "Display", "iMaxFocusShadowsDialogue", count); }
        "volumquality" => {
            let level = match text { "Low" => "0", "Medium" => "1", _ => "2" };
            docs.set(PREFS, "Display", "iVolumetricLightingQuality", level);
            docs.set(PREFS, "Display", "iVolumetricLightingTextureQuality", level);
        }
        "taa" => docs.set(PREFS, "Display", "sAntiAliasing", text),
        "fastload" => {
            const WRITES: &[(&str, &str, &str)] = &[
                ("Interface", "fFadeToBlack time", "0.2"), ("Login", "fFirstLoginFadeOutTime", "0.0"), ("Login", "fLoginFadeOutTime", "0.0"),
                ("Interface", "fFadeToBlackFadeSeconds", "0.2000"), ("Interface", "fMinSecondsForLoadFadeIn", "0.0000"), ("Display", "fLoadingFadeOutTime", "0.0000"),
                ("Display", "fLoadingFadeInTime", "0.0000"), ("General", "bAlwaysAnimateTightLoop", "1"), ("General", "sIntroSequence", "0"),
                ("General", "uMainMenuDelayBeforeAllowSkip", "0"), ("General", "bSkipSplash", "1"),
            ];
            for (section, key, value) in WRITES { if on { docs.set_both(section, key, value); } else { docs.remove_both(section, key); } }
        }
        "ping" => docs.set_both("General", "bCheckPing", flag(!on)),
        "bandwidth" => {
            if on { docs.set_both("General", "fMaxProjectedBytesPerFrame", "30000000.0"); docs.set_both("General", "fLoadingKVMBuSize", "4096"); }
            else { docs.remove_both("General", "fMaxProjectedBytesPerFrame"); docs.remove_both("General", "fLoadingKVMBuSize"); }
        }
        "vsync" => docs.set_both("Display", "iPresentInterval", flag(on)),
        "ao" => docs.set_both("Display", "bSAOEnable", flag(on)),
        "blood" => docs.set_both("Decals", "bBloodSplatterEnabled", flag(on)),
        "fpscap" => match text {
            "60" => { docs.set_both("Display", "iPresentInterval", "1"); docs.set_both("Display", "iFPSClamp", "60"); }
            "Unlimited" => { docs.set_both("Display", "iPresentInterval", "0"); docs.set_both("Display", "iFPSClamp", "0"); docs.set_both("Display", "bLockFramerate", "0"); }
            cap => { docs.set_both("Display", "iPresentInterval", "0"); docs.set_both("Display", "iFPSClamp", cap); docs.set_both("Display", "bLockFramerate", "0"); }
        },
        "aniso" => docs.set(PREFS, "Display", "iMaxAnisotropy", &text.replace('x', "").replace("None", "0")),
        "water" => {
            let (hires, displacements, rest) = match text { "Low" => ("0", "0", "0"), "Medium" => ("0", "0", "1"), _ => ("1", "1", "1") };
            docs.set(PREFS, "Water", "bUseWaterHiRes", hires);
            docs.set(PREFS, "Water", "bUseWaterDisplacements", displacements);
            for key in ["bUseWaterRefractions", "bUseWaterReflections", "bUseWaterDepth"] { docs.set(PREFS, "Water", key, rest); }
        }
        "lod" => { let multiplier = f4(n as f64 / 10.0); for key in ["fLODFadeOutMultObjects", "fLODFadeOutMultItems", "fLODFadeOutMultActors"] { docs.set(PREFS, "LOD", key, &multiplier); } }
        "decals" => {
            let (enabled, skinned, max, max_skin) = match text { "Off" | "None" => ("0", "0", "0", "0"), "Low" => ("1", "0", "100", "0"), "Medium" => ("1", "1", "250", "35"), "High" => ("1", "1", "500", "50"), _ => ("1", "1", "1000", "100") };
            docs.set(PREFS, "Decals", "bDecals", enabled);
            docs.set(PREFS, "Decals", "bSkinnedDecals", skinned);
            docs.set(PREFS, "Decals", "uMaxDecals", max);
            docs.set(PREFS, "Decals", "uMaxSkinDecals", max_skin);
        }
        "pipboyfx" => {
            if !on {
                docs.set(CUSTOM, "Pipboy", "bPipboyDisableFX", "1");
                docs.set(CUSTOM, "Pipboy", "fPipboyScreenEmitIntensity", "1.25");
                docs.set(CUSTOM, "Pipboy", "fPipboyScreenDiffuseIntensity", "0.15");
                docs.set(CUSTOM, "Pipboy", "bPipboyEffectColorOnly", "1");
            } else {
                docs.set(CUSTOM, "Pipboy", "bPipboyDisableFX", "0");
                for key in ["fPipboyScreenEmitIntensity", "fPipboyScreenDiffuseIntensity", "bPipboyEffectColorOnly"] { docs.remove_both("Pipboy", key); }
            }
            for key in ["bPipboyDisableFX", "fPipboyScreenEmitIntensity", "fPipboyScreenDiffuseIntensity", "bPipboyEffectColorOnly"] { docs.remove(PREFS, "Pipboy", key); }
        }
        "treedist" => {
            let distance = n as f64;
            docs.set(PREFS, "TerrainManager", "fTreeLoadDistance", &f4(distance));
            docs.set(PREFS, "TerrainManager", "fBlockLevel0Distance", &f4(distance * 2.4));
            docs.set(PREFS, "TerrainManager", "fBlockLevel1Distance", &f4(distance * 3.6));
            docs.set(PREFS, "TerrainManager", "fBlockLevel2Distance", &f4(distance * 4.4));
            docs.set(PREFS, "TerrainManager", "fBlockMaximumDistance", &f4(distance * 10.0));
        }
        "texturequality" => {
            let level = match text { "Low" => "0", "Medium" => "1", "High" => "2", _ => "3" };
            docs.set(PREFS, "Texture", "iTextureQualityLevel", level);
            if text == "Low" { docs.set(PREFS, "Texture", "iTextureMipSkipMinDimension", "512"); docs.set(PREFS, "Texture", "iLargeTextureArrayMipSkip", "1"); }
            else { docs.remove_both("Texture", "iTextureMipSkipMinDimension"); docs.set(PREFS, "Texture", "iLargeTextureArrayMipSkip", "0"); }
        }
        "ssr" => docs.set(PREFS, "LightingShader", "bScreenSpaceReflections", flag(on)),
        "rainocclusion" => docs.set(PREFS, "Weather", "iRainOcclusionMapResolution", if on { "512" } else { "0" }),
        "npcshadowlights" => docs.set(PREFS, "Display", "bAllowShadowcasterNPCLights", flag(on)),
        "decalsperframe" => {
            let (max, skin) = match text { "Low" => ("50", "10"), "Medium" => ("250", "35"), _ => ("500", "50") };
            docs.set(PREFS, "Display", "iMaxDecalsPerFrame", max);
            docs.set(PREFS, "Display", "iMaxSkinDecalsPerFrame", skin);
        }
        "gridload" => docs.set_both("General", "uGridsToLoad", text),
        "cellloads" => docs.set_both("General", "bBackgroundCellLoads", flag(on)),
        "tiledlighting" => docs.set(PREFS, "Display", "bComputeShaderDeferredTiledLighting", flag(on)),
        "gamma" => docs.set_both("Display", "fGamma", &f4((n as f64 / 10.0).max(0.1))),
        "glassshader" => docs.set(PREFS, "Display", "bEnableGlassShader", flag(on)),
        "pbrshadows" => docs.set(PREFS, "Display", "bEffectShaderAllowPBRShadows", flag(on)),
        "lodsky" => docs.set(PREFS, "LOD", "fLODFadeOutMultSkyCell", &f4(n as f64 / 10.0)),
        "leafanim" => { docs.set(PREFS, "Display", "fLeafAnimDampenDistStart", &f4(n as f64)); docs.set(PREFS, "Display", "fLeafAnimDampenDistEnd", &f4(n as f64 + 1000.0)); }
        "corpsehighlight" => docs.set(PREFS, "Display", "uiShowCorpseHighlighting", match text { "Off" => "0", "Low" => "1", _ => "2" }),
        "playernames" => docs.set(PREFS, "Display", "bShowOtherPlayersNames", flag(on)),
        "playerpings" => docs.set(PREFS, "Display", "bShowOtherPlayersPings", flag(on)),
        "conversationhistory" => docs.set(PREFS, "Display", "fConversationHistorySize", &f4(n as f64)),
        "loosefiles" => {
            if on { docs.set(CUSTOM, "Archive", "bInvalidateOlderFiles", "1"); docs.set(CUSTOM, "Archive", "sResourceDataDirsFinal", ""); }
            else { docs.remove(CUSTOM, "Archive", "bInvalidateOlderFiles"); docs.remove(CUSTOM, "Archive", "sResourceDataDirsFinal"); }
        }
        other => anyhow::bail!("tweak '{other}' has no writer"),
    }
    Ok(())
}

/// Keep the FOV settings coherent: raise `fWorldFOVMax` for values above 120 and mirror the camera FOV into Prefs.ini.
fn ensure_fov_stable(docs: &mut IniDocs) {
    let non_blank = |value: Option<String>| value.filter(|text| !text.trim().is_empty());
    let world = non_blank(docs.get(CUSTOM, "Display", "fDefaultWorldFOV"));
    let first = non_blank(docs.get(CUSTOM, "Display", "fDefault1stPersonFOV"));
    let default = non_blank(docs.get(CUSTOM, "Display", "fDefaultFOV"));
    if world.is_none() && first.is_none() && default.is_none() { return; }
    let third_person = world.or_else(|| default.clone());
    let first_person = first.or(default);
    let parse = |text: &Option<String>| text.as_deref().and_then(|raw| raw.trim().parse::<f64>().ok());
    let ceiling = parse(&third_person).unwrap_or(0.0).max(parse(&first_person).unwrap_or(0.0));
    if ceiling > 120.0 {
        let existing = docs.get(CUSTOM, "Display", "fWorldFOVMax").and_then(|raw| raw.trim().parse::<f64>().ok());
        if !existing.is_some_and(|max| max + 0.01 >= ceiling) { docs.set(CUSTOM, "Display", "fWorldFOVMax", &f4(ceiling)); }
    }
    for (key, source) in [("fTPWorldFOV", &third_person), ("fFPWorldFOV", &first_person)] {
        let Some(raw) = source else { continue };
        let formatted = raw.trim().parse::<f64>().map(f4).unwrap_or_else(|_| raw.trim().to_string());
        let unchanged = docs.get(PREFS, "Camera", key).and_then(|existing| existing.trim().parse::<f64>().ok())
            .zip(formatted.parse::<f64>().ok()).is_some_and(|(old, new)| (old - new).abs() < 0.01);
        if !unchanged { docs.set(PREFS, "Camera", key, &formatted); }
    }
}

// ---------------------------------------------------------------------------------------------------------------------------
// Reading: what the INI files currently say
// ---------------------------------------------------------------------------------------------------------------------------

fn is_on(value: &str) -> bool { value == "1" || value.eq_ignore_ascii_case("true") }

/// The value an option currently has according to the INI files, or `None` when the game's default applies.
pub fn read(docs: &IniDocs, id: &str) -> Option<Value> {
    let prefs = |section: &str, key: &str| docs.get(PREFS, section, key);
    let merged = |section: &str, key: &str| docs.merged(section, key);
    let float = |text: Option<String>| text.and_then(|raw| raw.trim().parse::<f64>().ok());
    let flag_prefs = |section: &str, key: &str| prefs(section, key).map(|v| Value::Bool(is_on(&v)));
    let flag_merged = |section: &str, key: &str| merged(section, key).map(|v| Value::Bool(is_on(&v)));
    let level = |text: Option<String>, names: &[&str]| text.and_then(|raw| raw.trim().parse::<usize>().ok()).and_then(|index| names.get(index).map(|name| Value::choice(name)));
    match id {
        "godrays" => flag_prefs("Display", "bVolumetricLightingEnable"),
        "grass" => flag_merged("Grass", "bAllowCreateGrass"),
        "rendergrass" => prefs("Grass", "bRenderGrass").map(|v| Value::Bool(v == "1")),
        "grassfade" => float(prefs("Grass", "fGrassStartFadeDistance")).map(|v| Value::Number(v.max(0.0) as i64)),
        "shadows" => float(prefs("Display", "fShadowDistance")).map(|v| Value::choice(if v <= 6500.0 { "Low" } else if v <= 10000.0 { "Medium" } else if v <= 17000.0 { "High" } else { "Ultra" })),
        "shadowres" => prefs("Display", "iShadowMapResolution").filter(|v| ["512", "1024", "2048", "4096"].contains(&v.as_str())).map(Value::Choice),
        "shadowfilter" => prefs("Display", "uiShadowFilter").and_then(|v| match v.as_str() { "0" => Some("Low"), "1" => Some("Medium"), "2" | "3" => Some("High"), _ => None }).map(Value::choice),
        "focusshadows" => prefs("Display", "iMaxFocusShadows").and_then(|v| v.trim().parse::<i64>().ok()).map(|count| Value::Bool(count != 0)),
        "volumquality" => level(prefs("Display", "iVolumetricLightingQuality"), &["Low", "Medium", "High"]),
        "texturequality" => level(prefs("Texture", "iTextureQualityLevel"), &["Low", "Medium", "High", "Ultra"]),
        "treedist" => float(prefs("TerrainManager", "fTreeLoadDistance")).map(|v| Value::Number(v.max(0.0) as i64)),
        "lod" => float(prefs("LOD", "fLODFadeOutMultObjects")).map(|v| Value::Number((v * 10.0).round().max(0.0) as i64)),
        "lodsky" => float(prefs("LOD", "fLODFadeOutMultSkyCell")).map(|v| Value::Number((v * 10.0).round().max(0.0) as i64)),
        "leafanim" => float(prefs("Display", "fLeafAnimDampenDistStart")).map(|v| Value::Number(v.max(0.0) as i64)),
        "decals" => {
            let enabled = prefs("Decals", "bDecals");
            let max = prefs("Decals", "uMaxDecals");
            if enabled.as_deref() == Some("0") || max.as_deref() == Some("0") { return Some(Value::choice("Off")); }
            match max.as_deref() { Some("100") => Some(Value::choice("Low")), Some("250") => Some(Value::choice("Medium")), Some("500") => Some(Value::choice("High")), Some("1000") => Some(Value::choice("Ultra")), _ => None }
        }
        "decalsperframe" => prefs("Display", "iMaxDecalsPerFrame").and_then(|v| match v.as_str() { "50" | "100" => Some("Low"), "250" => Some("Medium"), "500" | "1000" => Some("High"), _ => None }).map(Value::choice),
        "ssr" => flag_prefs("LightingShader", "bScreenSpaceReflections"),
        "rainocclusion" => prefs("Weather", "iRainOcclusionMapResolution").map(|v| Value::Bool(v != "0")),
        "npcshadowlights" => flag_prefs("Display", "bAllowShadowcasterNPCLights"),
        "tiledlighting" => flag_prefs("Display", "bComputeShaderDeferredTiledLighting"),
        "ao" => flag_merged("Display", "bSAOEnable"),
        "blood" => merged("Decals", "bBloodSplatterEnabled").map(|v| Value::Bool(v != "0")),
        "gridload" => merged("General", "uGridsToLoad").filter(|v| ["3", "5", "7", "9"].contains(&v.as_str())).map(Value::Choice),
        "cellloads" => flag_merged("General", "bBackgroundCellLoads"),
        "water" => {
            // The original app told Low from Medium by HiRes and Displacements alone, but both levels write 0 for those, so a saved
            // Medium read back as Low. Refractions is the key that actually differs.
            let refractions = prefs("Water", "bUseWaterRefractions");
            let displacements = prefs("Water", "bUseWaterDisplacements");
            match prefs("Water", "bUseWaterHiRes").as_deref() {
                Some("1") => Some(Value::choice("High")),
                Some("0") => Some(Value::choice(if refractions.as_deref() == Some("1") || displacements.as_deref() == Some("1") { "Medium" } else { "Low" })),
                _ => None,
            }
        }
        "fastload" => {
            let skip = merged("General", "bSkipSplash").is_some_and(|v| is_on(&v));
            let fast_fade = float(merged("Interface", "fFadeToBlackFadeSeconds")).is_some_and(|seconds| seconds <= 0.25);
            Some(Value::Bool(skip || fast_fade))
        }
        "fpscap" => float(merged("Display", "iFPSClamp")).map(|cap| Value::Choice(if cap as i64 == 0 { "Unlimited".to_string() } else { (cap as i64).to_string() })),
        "vsync" => match merged("Display", "iPresentInterval") { Some(interval) => Some(Value::Bool(interval != "0")), None => (merged("Display", "iFPSClamp").as_deref() == Some("60")).then_some(Value::Bool(true)) },
        "fov" => float(merged("Display", "fDefaultWorldFOV")).filter(|engine| *engine > 0.0).or_else(|| float(merged("Display", "fDefaultFOV")).filter(|engine| *engine > 0.0)).map(|engine| Value::Number((engine * 4.0 / 3.0).round() as i64)),
        "fov1st" => float(merged("Display", "fDefault1stPersonFOV")).filter(|v| *v >= 70.0).or_else(|| float(merged("Display", "fDefaultFOV")).filter(|v| *v >= 70.0)).map(|v| Value::Number(v.round() as i64)),
        "motionblur" => flag_merged("ImageSpace", "bMBEnable"),
        "dof" => flag_merged("ImageSpace", "bDynamicDepthOfField"),
        "lensflare" => flag_merged("ImageSpace", "bLensFlare"),
        "extrablur" => flag_merged("ImageSpace", "bDoRadialBlur"),
        "vatsblur" => flag_merged("VATS", "bVATSBlur"),
        "taa" => prefs("Display", "sAntiAliasing").filter(|v| !v.is_empty()).map(Value::Choice),
        "aniso" => prefs("Display", "iMaxAnisotropy").map(|raw| Value::Choice(match raw.as_str() { "0" => "None".to_string(), "4" => "4x".to_string(), "8" => "8x".to_string(), "16" => "16x".to_string(), other => format!("{other}x") })),
        "glassshader" => flag_prefs("Display", "bEnableGlassShader"),
        "pbrshadows" => flag_prefs("Display", "bEffectShaderAllowPBRShadows"),
        "playernames" => flag_prefs("Display", "bShowOtherPlayersNames"),
        "playerpings" => flag_prefs("Display", "bShowOtherPlayersPings"),
        "conversationhistory" => float(prefs("Display", "fConversationHistorySize")).map(|v| Value::Number(v.round().max(0.0) as i64)),
        "pipboyfx" => merged("Pipboy", "bPipboyDisableFX").map(|v| Value::Bool(!is_on(&v))),
        "ping" => merged("General", "bCheckPing").map(|v| Value::Bool(v == "0")),
        "bandwidth" => Some(Value::Bool(merged("General", "fMaxProjectedBytesPerFrame").as_deref() == Some("30000000.0") && merged("General", "fLoadingKVMBuSize").as_deref() == Some("4096"))),
        "gamma" => float(merged("Display", "fGamma")).map(|v| Value::Number((v.max(0.1) * 10.0).round() as i64)),
        "corpsehighlight" => prefs("Display", "uiShowCorpseHighlighting").and_then(|v| match v.as_str() { "0" => Some("Off"), "1" => Some("Low"), "2" => Some("High"), _ => None }).map(Value::choice),
        "loosefiles" => Some(Value::Bool(docs.get(CUSTOM, "Archive", "bInvalidateOlderFiles").as_deref() == Some("1"))),
        _ => None,
    }
}

/// Add every enabled BA2 alias of one archive list to `[Archive]` in Custom.ini, keeping what is already listed.
/// Returns how many aliases were not yet registered.
pub fn register_ba2_aliases(docs: &mut IniDocs, mods: &[ModEntry], list: ArchiveList) -> Result<usize> {
    let names = crate::ordered_ba2_aliases(mods, list);
    anyhow::ensure!(!names.is_empty(), "no enabled BA2 mods are available to register");
    let key = crate::archive_list_key(list);
    let mut values = docs.get(CUSTOM, "Archive", key).map(|value| value.split(',').map(str::trim).filter(|value| !value.is_empty()).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
    let mut added = 0;
    for name in names { if !values.iter().any(|value| value.eq_ignore_ascii_case(&name)) { values.push(name); added += 1; } }
    docs.set(CUSTOM, "Archive", key, &values.join(","));
    Ok(added)
}

// ---------------------------------------------------------------------------------------------------------------------------
// Session: what the UI drives
// ---------------------------------------------------------------------------------------------------------------------------

/// What a frontend edits: the INI files as they are, plus the changes the user has made but not saved yet.
pub struct TweakSession {
    docs: IniDocs,
    /// The INI text was edited directly through [`docs_mut`](Self::docs_mut) and not saved yet. Such edits cannot be re-applied to
    /// files that changed outside the manager, unlike staged tweak values.
    direct_edits: bool,
    /// A [`DiskSync::Conflict`] was already reported for the files as they are now.
    conflict_reported: bool,
    current: BTreeMap<&'static str, Value>,
    pending: BTreeMap<&'static str, Value>,
    active_preset: Option<&'static str>,
}

/// Result of saving changes to the game INI pair.
#[derive(Debug, Default)]
pub struct SaveSummary {
    /// Number of applied edits reported by the session.
    pub applied: usize,
    /// Backup paths created for the changed INIs.
    pub backups: Vec<PathBuf>,
}
impl SaveSummary {
    /// `Saved 3 option(s); 1 backup(s) made`, with `what` naming the things saved.
    pub fn message(&self, what: &str) -> String { format!("Saved {} {what}; {} backup(s) made", self.applied, self.backups.len()) }
}

impl TweakSession {
    /// Load both game INIs and start an editing session.
    pub fn load(prefix: &Path) -> Self { Self::from_docs(IniDocs::load(prefix)) }
    /// Start an editing session over an already loaded INI pair.
    pub fn from_docs(docs: IniDocs) -> Self {
        let mut session = Self { docs, direct_edits: false, conflict_reported: false, current: BTreeMap::new(), pending: BTreeMap::new(), active_preset: None };
        session.refresh_current();
        session
    }
    fn refresh_current(&mut self) {
        self.current = CATALOG.iter().filter_map(|tweak| read(&self.docs, tweak.id).map(|value| (tweak.id, value))).collect();
    }
    /// Re-read the INI files from disk and drop unsaved changes.
    pub fn reload(&mut self, prefix: &Path) { *self = Self::load(prefix); }
    /// Borrow the current INI pair.
    pub fn docs(&self) -> &IniDocs { &self.docs }
    /// Borrow the INI pair mutably and mark that the session may contain direct edits.
    pub fn docs_mut(&mut self) -> &mut IniDocs { self.direct_edits = true; &mut self.docs }

    /// The INI's value, if the INI sets one.
    pub fn current(&self, id: &str) -> Option<&Value> { self.current.get(id) }
    /// What the UI should show: the unsaved change, else the INI's value, else the catalog default.
    pub fn value(&self, id: &str) -> Value {
        self.pending.get(id).or_else(|| self.current.get(id)).cloned().or_else(|| find(id).map(|tweak| tweak.default_value())).unwrap_or(Value::Bool(false))
    }
    /// Whether the specified tweak has a staged edit.
    pub fn is_pending(&self, id: &str) -> bool { self.pending.contains_key(id) }
    /// Number of staged tweak edits.
    pub fn pending_count(&self) -> usize { self.pending.len() }
    /// Anything not yet on disk: staged tweaks, or INI edits made directly through [`docs_mut`](Self::docs_mut).
    pub fn is_dirty(&self) -> bool { !self.pending.is_empty() || self.docs.is_dirty() }
    /// ID of the selected preset, if one is active.
    pub fn active_preset(&self) -> Option<&'static str> { self.active_preset }

    /// Stage a change. Choosing the value the INI already has simply clears the staged change.
    pub fn set(&mut self, id: &str, value: Value) -> Result<()> {
        let tweak = find(id).with_context(|| format!("unknown tweak '{id}'"))?;
        anyhow::ensure!(tweak.accepts(&value), "'{}' is not a valid value for {}", tweak.display(&value), tweak.label);
        self.active_preset = None;
        if self.current.get(tweak.id) == Some(&value) { self.pending.remove(tweak.id); } else { self.pending.insert(tweak.id, value); }
        Ok(())
    }
    /// Stage every value of a preset. Returns how many differ from what the INI has now.
    pub fn apply_preset(&mut self, id: &str) -> Result<usize> {
        let preset = preset(id).with_context(|| format!("unknown preset '{id}'"))?;
        for (tweak_id, value) in preset.values() { self.set(tweak_id, value)?; }
        self.active_preset = Some(preset.id);
        Ok(self.pending.len())
    }
    /// Clear staged tweaks and the active preset selection.
    pub fn discard(&mut self) { self.pending.clear(); self.active_preset = None; }

    /// Notice INI edits made outside the manager. When the files changed, they are read again and the staged choices are kept on top
    /// (a choice that now matches the file is dropped). Direct INI edits that are not saved yet cannot be carried over, so then the
    /// files are left alone and a conflict is reported once.
    pub fn sync_with_disk(&mut self) -> DiskSync {
        if !self.docs.disk_changed() { return DiskSync::Unchanged; }
        let Some(fresh) = self.docs.reread() else { return DiskSync::Unchanged };
        if self.docs.same_base(&fresh) { self.docs.adopt_stamps(&fresh); return DiskSync::Unchanged; }
        if self.direct_edits && self.docs.is_dirty() {
            if std::mem::replace(&mut self.conflict_reported, true) { return DiskSync::Unchanged; }
            return DiskSync::Conflict;
        }
        self.docs = fresh;
        self.conflict_reported = false;
        self.refresh_current();
        let current = &self.current;
        self.pending.retain(|id, value| current.get(id) != Some(value));
        if self.pending.is_empty() { self.active_preset = None; }
        DiskSync::Reloaded { kept: self.pending.len() }
    }

    /// Write the staged changes (in catalog order) to the INI files, with backups, then re-read the result. Edits made outside the
    /// manager since the files were read are picked up first, so they are kept rather than overwritten.
    pub fn save(&mut self, backups_dir: &Path) -> Result<SaveSummary> {
        self.sync_with_disk();
        let staged = CATALOG.iter().filter_map(|tweak| self.pending.get(tweak.id).map(|value| (tweak.id, value.clone()))).collect::<Vec<_>>();
        for (id, value) in &staged { apply(&mut self.docs, id, value)?; }
        let backups = self.docs.save(backups_dir)?;
        self.pending.clear();
        self.direct_edits = false;
        self.conflict_reported = false;
        self.refresh_current();
        Ok(SaveSummary { applied: staged.len(), backups })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::fs;

    fn empty() -> IniDocs { IniDocs::from_text("", "") }
    fn every_value(tweak: &Tweak) -> Vec<Value> {
        match tweak.kind {
            Kind::Toggle => vec![Value::Bool(true), Value::Bool(false)],
            Kind::Choice(options) => options.iter().map(|o| Value::choice(o)).collect(),
            Kind::Range { min, max, .. } => { let mut values = vec![min, max, (min + max) / 2, tweak.default_value().as_number()]; values.dedup(); values.into_iter().map(Value::Number).collect() }
        }
    }

    #[test]
    fn names_descriptions_options_and_presets_follow_the_language_with_english_fallback() {
        let fps = find("fpscap").unwrap();
        crate::i18n::set(crate::i18n::Language::French);
        let godrays = find("godrays").unwrap();
        assert_ne!(godrays.name(), godrays.label);
        assert_ne!(godrays.about(), godrays.description);
        assert_eq!(fps.about(), fps.description, "the original's text is Windows advice, so ours stays");
        assert_eq!(find("loosefiles").unwrap().name(), "Loose File Mod Support", "not in the original, so English");
        assert_ne!(find("shadows").unwrap().display(&Value::choice("High")), "High");
        assert_ne!(preset("potato").unwrap().display_name(), "Potato PC");
        assert_ne!(Category::Graphics.name(), "Graphics");
        assert_eq!(Category::Mods.name(), "Mods and archives");
        crate::i18n::set(crate::i18n::Language::English);
        assert_eq!(godrays.name(), "Godrays");
    }

    #[test]
    fn catalog_is_well_formed() {
        let mut ids = std::collections::HashSet::new();
        for tweak in CATALOG {
            assert!(ids.insert(tweak.id), "duplicate id {}", tweak.id);
            assert!(tweak.accepts(&tweak.default_value()), "{} has an invalid default", tweak.id);
            assert!(!tweak.label.is_empty() && !tweak.description.is_empty());
            for text in [tweak.label, tweak.description, tweak.warning.unwrap_or("")] { assert!(text.is_ascii(), "{}: only plain ASCII text is allowed: {text}", tweak.id); }
            if let Kind::Choice(options) = tweak.kind { assert!(options.len() >= 2 && options.contains(&tweak.default_value().as_text())); }
            if let Kind::Range { min, max, divisor, step } = tweak.kind { assert!(min < max && divisor >= 1 && step >= 1 && step <= (max - min)); }
        }
        assert_eq!(CATALOG.len(), 48);
        for category in Category::ALL { assert!(in_category(category).count() > 0, "{category:?} is empty"); }
        assert_eq!(in_category(Category::Performance).count() + in_category(Category::Graphics).count() + in_category(Category::Network).count(), 47, "the original app's 47 options");
    }

    #[test]
    fn every_value_of_every_tweak_writes_something_and_reads_back_identically() {
        for tweak in CATALOG {
            for value in every_value(tweak) {
                let mut docs = empty();
                apply(&mut docs, tweak.id, &value).unwrap_or_else(|e| panic!("{} = {value:?}: {e}", tweak.id));
                let back = read(&docs, tweak.id);
                assert_eq!(back, Some(value.clone()), "{} = {value:?} did not read back", tweak.id);
            }
        }
    }

    #[test]
    fn apply_rejects_unknown_ids_wrong_shapes_and_out_of_range_values() {
        let mut docs = empty();
        assert!(apply(&mut docs, "nope", &Value::Bool(true)).is_err());
        assert!(apply(&mut docs, "godrays", &Value::Number(1)).is_err());
        assert!(apply(&mut docs, "shadows", &Value::choice("Insane")).is_err());
        assert!(apply(&mut docs, "treedist", &Value::Number(1)).is_err());
        assert!(!docs.is_dirty(), "a rejected value writes nothing");
    }

    #[test]
    fn reading_an_empty_ini_reports_nothing_except_the_two_derived_booleans() {
        let docs = empty();
        for tweak in CATALOG {
            let value = read(&docs, tweak.id);
            match tweak.id { "fastload" | "bandwidth" | "loosefiles" => assert_eq!(value, Some(Value::Bool(false)), "{}", tweak.id), _ => assert_eq!(value, None, "{}", tweak.id) }
        }
    }

    #[test]
    fn tweaks_write_the_same_keys_and_values_as_the_original_app() {
        let mut docs = empty();
        apply(&mut docs, "treedist", &Value::Number(25000)).unwrap();
        let prefs = |docs: &IniDocs, section: &str, key: &str| docs.get(IniTarget::Prefs, section, key).unwrap();
        assert_eq!(prefs(&docs, "TerrainManager", "fTreeLoadDistance"), "25000.0000");
        assert_eq!(prefs(&docs, "TerrainManager", "fBlockLevel0Distance"), "60000.0000");
        assert_eq!(prefs(&docs, "TerrainManager", "fBlockLevel1Distance"), "90000.0000");
        assert_eq!(prefs(&docs, "TerrainManager", "fBlockLevel2Distance"), "110000.0000");
        assert_eq!(prefs(&docs, "TerrainManager", "fBlockMaximumDistance"), "250000.0000");

        apply(&mut docs, "shadows", &Value::choice("Ultra")).unwrap();
        assert_eq!((prefs(&docs, "Display", "fShadowDistance"), prefs(&docs, "Display", "fDirShadowDistance")), ("20000".into(), "20000".into()));
        apply(&mut docs, "lod", &Value::Number(35)).unwrap();
        assert_eq!(prefs(&docs, "LOD", "fLODFadeOutMultActors"), "3.5000");
        apply(&mut docs, "leafanim", &Value::Number(3600)).unwrap();
        assert_eq!((prefs(&docs, "Display", "fLeafAnimDampenDistStart"), prefs(&docs, "Display", "fLeafAnimDampenDistEnd")), ("3600.0000".into(), "4600.0000".into()));
        apply(&mut docs, "gamma", &Value::Number(11)).unwrap();
        assert_eq!(docs.get(IniTarget::Custom, "Display", "fGamma").as_deref(), Some("1.1000"));
        assert_eq!(docs.get(IniTarget::Prefs, "Display", "fGamma").as_deref(), Some("1.1000"), "gamma goes to both files");
        apply(&mut docs, "aniso", &Value::choice("None")).unwrap();
        assert_eq!(prefs(&docs, "Display", "iMaxAnisotropy"), "0");
        apply(&mut docs, "corpsehighlight", &Value::choice("High")).unwrap();
        assert_eq!(prefs(&docs, "Display", "uiShowCorpseHighlighting"), "2");
    }

    #[test]
    fn prefs_only_tweaks_leave_custom_ini_alone_and_both_file_tweaks_write_both() {
        let mut docs = empty();
        apply(&mut docs, "godrays", &Value::Bool(false)).unwrap();
        assert!(docs.is_changed(IniTarget::Prefs) && !docs.is_changed(IniTarget::Custom));
        apply(&mut docs, "vsync", &Value::Bool(false)).unwrap();
        assert_eq!(docs.get(IniTarget::Custom, "Display", "iPresentInterval").as_deref(), Some("0"));
        assert_eq!(docs.get(IniTarget::Prefs, "Display", "iPresentInterval").as_deref(), Some("0"));
    }

    #[test]
    fn fps_cap_sets_vsync_the_way_the_original_does() {
        let mut docs = empty();
        apply(&mut docs, "fpscap", &Value::choice("60")).unwrap();
        assert_eq!((docs.merged("Display", "iPresentInterval").as_deref(), docs.merged("Display", "iFPSClamp").as_deref()), (Some("1"), Some("60")));
        apply(&mut docs, "fpscap", &Value::choice("144")).unwrap();
        assert_eq!((docs.merged("Display", "iPresentInterval").as_deref(), docs.merged("Display", "iFPSClamp").as_deref(), docs.merged("Display", "bLockFramerate").as_deref()), (Some("0"), Some("144"), Some("0")));
        assert_eq!(read(&docs, "vsync"), Some(Value::Bool(false)));
        apply(&mut docs, "fpscap", &Value::choice("Unlimited")).unwrap();
        assert_eq!(docs.merged("Display", "iFPSClamp").as_deref(), Some("0"));
        assert_eq!(read(&docs, "fpscap"), Some(Value::choice("Unlimited")));
    }

    #[test]
    fn water_medium_is_told_apart_from_low() {
        let mut docs = empty();
        for level in ["Low", "Medium", "High"] {
            apply(&mut docs, "water", &Value::choice(level)).unwrap();
            assert_eq!(read(&docs, "water"), Some(Value::choice(level)), "{level}");
        }
    }

    #[test]
    fn depth_of_field_off_then_on_leaves_no_zeroed_values_behind_in_either_file() {
        let mut docs = empty();
        apply(&mut docs, "dof", &Value::Bool(false)).unwrap();
        assert_eq!(docs.get(IniTarget::Prefs, "Display", "fDOFMaxBlurRadius").as_deref(), Some("0.0000"));
        assert_eq!(docs.get(IniTarget::Custom, "Display", "fDOFFarDistance").as_deref(), Some("999999.0"));
        apply(&mut docs, "dof", &Value::Bool(true)).unwrap();
        for target in [IniTarget::Custom, IniTarget::Prefs] {
            for key in ["fDOFMaxBlurRadius", "fDOFMinBlurRadius", "fDOFFarBlur", "fDOFNearBlur", "fDOFBlendRatio", "fDOFFarDistance", "fDOFDynamicFarRange"] { assert_eq!(docs.get(target, "Display", key), None, "{key} left in {target:?}"); }
        }
        assert_eq!(read(&docs, "dof"), Some(Value::Bool(true)));
    }

    #[test]
    fn motion_blur_off_also_turns_off_the_related_image_effects() {
        let mut docs = empty();
        apply(&mut docs, "motionblur", &Value::Bool(false)).unwrap();
        for key in ["bDoDepthOfField", "bDynamicDepthOfField", "bLensFlare", "bDoRadialBlur", "bScreenSpaceBokeh"] { assert_eq!(docs.merged("ImageSpace", key).as_deref(), Some("0"), "{key}"); }
        assert_eq!((read(&docs, "dof"), read(&docs, "lensflare"), read(&docs, "extrablur")), (Some(Value::Bool(false)), Some(Value::Bool(false)), Some(Value::Bool(false))));
    }

    #[test]
    fn faster_loading_writes_and_then_removes_its_keys_in_both_files() {
        let mut docs = IniDocs::from_text("[General]\nkeep=1\n", "");
        apply(&mut docs, "fastload", &Value::Bool(true)).unwrap();
        assert_eq!(docs.merged("Interface", "fFadeToBlack time").as_deref(), Some("0.2"), "the key really contains a space");
        assert_eq!(docs.get(IniTarget::Prefs, "General", "bSkipSplash").as_deref(), Some("1"));
        apply(&mut docs, "fastload", &Value::Bool(false)).unwrap();
        assert_eq!(docs.get(IniTarget::Custom, "General", "bSkipSplash"), None);
        assert_eq!(docs.get(IniTarget::Custom, "General", "keep").as_deref(), Some("1"), "unrelated keys survive");
    }

    #[test]
    fn pipboy_crt_effect_lives_in_custom_ini_only() {
        let mut docs = IniDocs::from_text("", "[Pipboy]\nbPipboyDisableFX=1\n");
        apply(&mut docs, "pipboyfx", &Value::Bool(false)).unwrap();
        assert_eq!(docs.get(IniTarget::Custom, "Pipboy", "bPipboyDisableFX").as_deref(), Some("1"));
        assert_eq!(docs.get(IniTarget::Custom, "Pipboy", "fPipboyScreenEmitIntensity").as_deref(), Some("1.25"));
        assert_eq!(docs.get(IniTarget::Prefs, "Pipboy", "bPipboyDisableFX"), None, "stale copies are scrubbed from Prefs.ini");
        apply(&mut docs, "pipboyfx", &Value::Bool(true)).unwrap();
        assert_eq!(docs.get(IniTarget::Custom, "Pipboy", "fPipboyScreenEmitIntensity"), None);
        assert_eq!(read(&docs, "pipboyfx"), Some(Value::Bool(true)));
    }

    #[test]
    fn fov_is_stored_as_the_engine_value_and_mirrored_into_prefs() {
        let mut docs = empty();
        apply(&mut docs, "fov", &Value::Number(90)).unwrap();
        assert_eq!(docs.get(IniTarget::Custom, "Display", "fDefaultWorldFOV").as_deref(), Some("67.5"));
        assert_eq!(docs.get(IniTarget::Prefs, "Camera", "fTPWorldFOV").as_deref(), Some("67.5000"));
        assert_eq!(read(&docs, "fov"), Some(Value::Number(90)));
        apply(&mut docs, "fov1st", &Value::Number(110)).unwrap();
        assert_eq!(docs.get(IniTarget::Prefs, "Camera", "fFPWorldFOV").as_deref(), Some("110.0000"));
        assert_eq!(docs.get(IniTarget::Custom, "Display", "fWorldFOVMax"), None, "110 is under the 120 ceiling");
    }

    #[test]
    fn fov_above_120_raises_the_world_fov_ceiling_once() {
        let mut docs = empty();
        apply(&mut docs, "fov1st", &Value::Number(120)).unwrap();
        docs.set(IniTarget::Custom, "Display", "fDefault1stPersonFOV", "135");
        ensure_fov_stable(&mut docs);
        assert_eq!(docs.get(IniTarget::Custom, "Display", "fWorldFOVMax").as_deref(), Some("135.0000"));
        docs.set(IniTarget::Custom, "Display", "fWorldFOVMax", "200.0000");
        ensure_fov_stable(&mut docs);
        assert_eq!(docs.get(IniTarget::Custom, "Display", "fWorldFOVMax").as_deref(), Some("200.0000"), "a higher existing ceiling is kept");
    }

    #[test]
    fn display_text_formats_gamma_and_values() {
        let gamma = find("gamma").unwrap();
        assert_eq!(gamma.display(&Value::Number(10)), "1.0");
        assert_eq!(gamma.display(&Value::Number(14)), "1.4");
        assert_eq!(find("godrays").unwrap().display(&Value::Bool(true)), "On");
        assert_eq!(find("lod").unwrap().display(&Value::Number(50)), "50");
        assert_eq!(find("shadows").unwrap().display(&Value::choice("High")), "High");
    }

    #[test]
    fn loose_file_support_toggles_the_two_archive_keys() {
        let mut docs = empty();
        apply(&mut docs, "loosefiles", &Value::Bool(true)).unwrap();
        assert_eq!(docs.get(IniTarget::Custom, "Archive", "bInvalidateOlderFiles").as_deref(), Some("1"));
        assert_eq!(docs.get(IniTarget::Custom, "Archive", "sResourceDataDirsFinal").as_deref(), Some(""));
        apply(&mut docs, "loosefiles", &Value::Bool(false)).unwrap();
        assert_eq!(docs.get(IniTarget::Custom, "Archive", "bInvalidateOlderFiles"), None);
    }

    #[test]
    fn registering_aliases_keeps_existing_entries_and_skips_duplicates() {
        let dir = TempDir::new("register-aliases");
        let mod_entry = |name: &str, order: usize, list: ArchiveList| ModEntry { name: name.into(), source: dir.write(name, b"x"), enabled: true, load_order: order, group: None, deploy_name: None, archive_list: list };
        let mods = vec![mod_entry("a.ba2", 1, ArchiveList::Index), mod_entry("b.ba2", 2, ArchiveList::Index)];
        let mut docs = IniDocs::from_text("[Archive]\nsResourceIndexFileList=Vanilla.ba2,f76i1.ba2\n", "");
        assert_eq!(register_ba2_aliases(&mut docs, &mods, ArchiveList::Index).unwrap(), 1);
        assert_eq!(docs.get(IniTarget::Custom, "Archive", "sResourceIndexFileList").as_deref(), Some("Vanilla.ba2,f76i1.ba2,f76i2.ba2"));
        assert_eq!(register_ba2_aliases(&mut docs, &mods, ArchiveList::Index).unwrap(), 0);
        assert!(register_ba2_aliases(&mut docs, &mods, ArchiveList::Archive2).is_err(), "nothing enabled in that list");
    }

    // ---- presets

    #[test]
    fn presets_only_use_known_tweaks_and_valid_values_and_never_touch_fov_or_mod_options() {
        assert_eq!(PRESETS.iter().map(|p| p.id).collect::<Vec<_>>(), vec!["vanilla", "performance", "ultra", "potato"]);
        for preset in PRESETS {
            let values = preset.values();
            assert_eq!(values.len(), BASELINE.len());
            for (id, value) in &values {
                let tweak = find(id).unwrap_or_else(|| panic!("{} names unknown tweak {id}", preset.id));
                assert!(tweak.accepts(value), "{}: {id} = {value:?}", preset.id);
                assert!(!matches!(*id, "fov" | "fov1st" | "loosefiles"), "{} must not touch {id}", preset.id);
            }
            for (id, _) in preset.overrides { assert!(BASELINE.iter().any(|(base, _)| base == id), "{}: override {id} is not in the baseline", preset.id); }
        }
    }

    #[test]
    fn preset_values_match_the_original_apps_numbers() {
        let value = |preset: &str, id: &str| self::preset(preset).unwrap().values().into_iter().find(|(i, _)| *i == id).unwrap().1;
        assert_eq!(value("potato", "treedist"), Value::Number(8000));
        assert_eq!(value("potato", "gridload"), Value::choice("3"));
        assert_eq!(value("performance", "taa"), Value::choice("FXAA"));
        assert_eq!(value("ultra", "shadowres"), Value::choice("4096"));
        assert_eq!(value("ultra", "lod"), Value::Number(100));
        assert_eq!(value("vanilla", "lod"), Value::Number(50));
    }

    // ---- session

    fn session_with(custom: &str, prefs: &str) -> TweakSession { TweakSession::from_docs(IniDocs::from_text(custom, prefs)) }

    #[test]
    fn session_shows_pending_then_ini_then_default() {
        let mut session = session_with("", "[Display]\nbVolumetricLightingEnable=0\n");
        assert_eq!(session.value("godrays"), Value::Bool(false), "from the INI");
        assert_eq!(session.value("grass"), Value::Bool(true), "catalog default when the INI is silent");
        session.set("godrays", Value::Bool(true)).unwrap();
        assert_eq!(session.value("godrays"), Value::Bool(true), "pending wins");
        assert!(session.is_pending("godrays") && session.pending_count() == 1);
        session.set("godrays", Value::Bool(false)).unwrap();
        assert_eq!(session.pending_count(), 0, "choosing the INI's own value clears the change");
        assert!(session.set("godrays", Value::choice("x")).is_err() && session.set("nope", Value::Bool(true)).is_err());
    }

    #[test]
    fn applying_a_preset_stages_only_the_values_that_differ_and_editing_clears_the_preset_mark() {
        let mut session = session_with("", "");
        let staged = session.apply_preset("potato").unwrap();
        assert!(staged > 20, "an empty INI differs from the preset almost everywhere: {staged}");
        assert_eq!(session.active_preset(), Some("potato"));
        assert_eq!(session.value("treedist"), Value::Number(8000));
        session.set("treedist", Value::Number(9000)).unwrap();
        assert_eq!(session.active_preset(), None);
        session.discard();
        assert_eq!(session.pending_count(), 0);
        assert!(session.apply_preset("nope").is_err());
    }

    #[test]
    fn saving_writes_only_the_staged_tweaks_and_the_result_reads_back_clean() {
        let dir = TempDir::new("session-save");
        let prefix = dir.path().join("prefix");
        dir.write("prefix/Documents/My Games/Fallout 76/Fallout76Prefs.ini", b"[Display]\r\nkeep=me\r\n");
        let mut session = TweakSession::load(&prefix);
        session.set("godrays", Value::Bool(false)).unwrap();
        session.set("treedist", Value::Number(30000)).unwrap();
        let summary = session.save(&dir.path().join("Backups")).unwrap();
        assert_eq!(summary.applied, 2);
        assert_eq!(summary.backups.len(), 1, "the existing Prefs.ini was backed up");
        assert_eq!(session.pending_count(), 0);
        assert_eq!(session.current("godrays"), Some(&Value::Bool(false)));
        let reloaded = TweakSession::load(&prefix);
        assert_eq!((reloaded.value("godrays"), reloaded.value("treedist")), (Value::Bool(false), Value::Number(30000)));
        assert_eq!(reloaded.docs().get(IniTarget::Prefs, "Display", "keep").as_deref(), Some("me"));
        assert!(!reloaded.docs().path(IniTarget::Custom).exists(), "Custom.ini is not created when nothing needed it");
    }

    const PREFS: &str = "prefix/Documents/My Games/Fallout 76/Fallout76Prefs.ini";

    #[test]
    fn an_edit_made_outside_is_read_again_and_the_staged_choices_are_kept_on_top() {
        let dir = TempDir::new("session-watch");
        let prefix = dir.path().join("prefix");
        dir.write(PREFS, b"[Display]\r\nkeep=me\r\n");
        let mut ours = TweakSession::load(&prefix);
        assert_eq!(ours.sync_with_disk(), DiskSync::Unchanged);
        ours.set("godrays", Value::Bool(false)).unwrap();
        let mut outside = TweakSession::load(&prefix);
        outside.set("treedist", Value::Number(20000)).unwrap();
        outside.save(&dir.path().join("Backups")).unwrap();
        assert_eq!(ours.sync_with_disk(), DiskSync::Reloaded { kept: 1 });
        assert_eq!(ours.current("treedist"), Some(&Value::Number(20000)), "the page shows what is in the file now");
        assert_eq!(ours.sync_with_disk(), DiskSync::Unchanged);
        ours.save(&dir.path().join("Backups")).unwrap();
        let both = TweakSession::load(&prefix);
        assert_eq!((both.value("godrays"), both.value("treedist")), (Value::Bool(false), Value::Number(20000)), "saving keeps the outside edit");
    }

    #[test]
    fn saving_picks_up_an_outside_edit_even_before_the_watcher_saw_it_and_a_touch_is_not_a_change() {
        let dir = TempDir::new("session-watch-save");
        let prefix = dir.path().join("prefix");
        dir.write(PREFS, b"[Display]\r\nkeep=me\r\n");
        let mut ours = TweakSession::load(&prefix);
        ours.set("godrays", Value::Bool(false)).unwrap();
        dir.write(PREFS, b"[Display]\r\nkeep=me\r\nadded=outside\r\n");
        ours.save(&dir.path().join("Backups")).unwrap();
        assert!(fs::read_to_string(dir.path().join(PREFS)).unwrap().contains("added=outside"));
        let text = fs::read(dir.path().join(PREFS)).unwrap();
        fs::write(dir.path().join(PREFS), &text).unwrap();
        assert_eq!(ours.sync_with_disk(), DiskSync::Unchanged, "the same text written again is not reported");
    }

    #[test]
    fn direct_ini_edits_are_never_saved_over_an_outside_edit() {
        let dir = TempDir::new("session-watch-conflict");
        let prefix = dir.path().join("prefix");
        dir.write(PREFS, b"[Display]\r\nkeep=me\r\n");
        let mut ours = TweakSession::load(&prefix);
        ours.docs_mut().set(IniTarget::Prefs, "Archive", "sResourceArchive2List", "f76a1.ba2");
        dir.write(PREFS, b"[Display]\r\nkeep=changed outside\r\n");
        assert_eq!(ours.sync_with_disk(), DiskSync::Conflict);
        assert_eq!(ours.sync_with_disk(), DiskSync::Unchanged, "a conflict is reported once");
        assert!(ours.save(&dir.path().join("Backups")).unwrap_err().to_string().contains("changed outside"));
        assert!(fs::read_to_string(dir.path().join(PREFS)).unwrap().contains("keep=changed outside"));
        ours.reload(&prefix);
        assert_eq!(ours.docs().get(IniTarget::Prefs, "Display", "keep").as_deref(), Some("changed outside"));
    }

    #[test]
    fn untouched_options_are_never_rewritten_so_an_unusual_ini_value_survives_a_save() {
        let mut session = session_with("[Display]\nfDefaultWorldFOV=101.25\nfDefault1stPersonFOV=135\n", "");
        assert_eq!(session.value("fov"), Value::Number(135), "an in-game 135 degree FOV is above the slider range but is still shown");
        session.set("godrays", Value::Bool(false)).unwrap();
        let before = session.docs().text(IniTarget::Custom).to_string();
        session.docs_mut().set(IniTarget::Prefs, "X", "y", "z"); // stand-in for the file write; apply() below must leave Custom alone
        apply(session.docs_mut(), "godrays", &Value::Bool(false)).unwrap();
        assert_eq!(session.docs().text(IniTarget::Custom), before);
    }

    #[test]
    fn stepping_flips_toggles_wraps_choices_and_clamps_ranges() {
        let toggle = find("godrays").unwrap();
        assert_eq!(toggle.step_value(&Value::Bool(true), 1, false), Value::Bool(false));
        assert_eq!(toggle.step_value(&Value::Bool(false), -1, false), Value::Bool(true));
        let shadows = find("shadows").unwrap();
        assert_eq!(shadows.step_value(&Value::choice("Low"), 1, false), Value::choice("Medium"));
        assert_eq!(shadows.step_value(&Value::choice("Ultra"), 1, false), Value::choice("Low"), "wraps forward");
        assert_eq!(shadows.step_value(&Value::choice("Low"), -1, false), Value::choice("Ultra"), "wraps backward");
        let decals = find("decals").unwrap();
        assert_eq!(decals.step_value(&Value::choice("Off"), 1, false), Value::choice("Low"), "an unlisted current value starts at the first option");
        assert_eq!(decals.step_value(&Value::choice("Off"), -1, false), Value::choice("Ultra"));
        let tree = find("treedist").unwrap();
        assert_eq!(tree.step_value(&Value::Number(25000), 1, false), Value::Number(26000));
        assert_eq!(tree.step_value(&Value::Number(25000), -1, true), Value::Number(15000));
        assert_eq!(tree.step_value(&Value::Number(99500), 1, true), Value::Number(100000), "stops at the maximum");
        assert_eq!(tree.step_value(&Value::Number(5500), -1, true), Value::Number(5000), "stops at the minimum");
        assert_eq!(find("gamma").unwrap().step_value(&Value::Number(10), 1, false), Value::Number(11));
    }

    #[test]
    fn stepping_any_option_always_produces_a_value_it_accepts() {
        for tweak in CATALOG {
            for direction in [-1, 1] {
                for big in [false, true] {
                    let mut value = tweak.default_value();
                    for _ in 0..30 { value = tweak.step_value(&value, direction, big); assert!(tweak.accepts(&value), "{}: {value:?}", tweak.id); }
                }
            }
        }
    }
}
