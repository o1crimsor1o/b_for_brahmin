//! Shared definitions for the Fallout 76 mod editors.
//! Better Inventory, Improved Pipboy Stats, Improved Workbench and Invent-O-Matic
//! Pipboy metadata adapted from b_for_item_search (MIT, see LICENSE.item-search).

mod pipboy;
mod pipboy_rules;
mod workbench;

use super::Config;
use serde_json::Value;
use std::{borrow::Cow, collections::HashMap, sync::OnceLock};

/// Return the supported top-level fields for a mod configuration.
pub fn definitions(config: Config) -> &'static [Definition] {
    match config.file {
        "BetterInventoryConfig.json" => &[
            ("debug", "Show mod debug output", Kind::Toggle(false)),
            (
                "disableScrollWrap",
                "Disable scroll wrap",
                Kind::Toggle(false),
            ),
            (
                "disableShiftHotkeys",
                "Disable Shift hotkeys",
                Kind::Toggle(false),
            ),
            (
                "disableNumericalHotkeys",
                "Disable number hotkeys",
                Kind::Toggle(false),
            ),
            (
                "disableCategoryWeight",
                "Hide category weight",
                Kind::Toggle(false),
            ),
        ],
        "ImprovedWorkbenchConfig.json" => workbench::FIELDS,
        "inventOmaticPipboyConfig.json" => pipboy::FIELDS,
        "ImprovedPipboyStatsConfig.json" => &[
            (
                "EnableHotkeyTabChanges",
                "Enable number-key tab changes",
                Kind::Toggle(true),
            ),
            (
                "CurrentlyText",
                "Current effects heading",
                Kind::Text("\nCurrently:"),
            ),
            (
                "HideOtherFromEffectsTab",
                "Hide effects matching these names",
                Kind::List,
            ),
            ("HidePerks", "Hide perks matching these names", Kind::List),
            ("MapPerkNames", "Effect-to-perk names", Kind::Map(false)),
            ("CurveDataHeaders", "Curve table headings", Kind::Map(false)),
            ("CurveDataDirectories", "Curve table paths", Kind::Map(true)),
        ],
        "inventOmaticStashConfig.json" => STASH,
        "VATSPriorityConfig.json" => VATS,
        _ => &[],
    }
}

/// Field name, UI description, and accepted value kind.
pub type Definition = (&'static str, &'static str, Kind);

/// A configuration field's data shape and default settings.
#[derive(Clone, Copy)]
pub enum Kind {
    /// Boolean with the specified default.
    Toggle(bool),
    /// JSON object.
    Object,
    /// JSON array.
    Array,
    /// Optional boolean condition on a perk.
    PerkCondition,
    /// VATS limb selection or structured priority rules.
    LimbPriority,
    /// Boolean or the special hasTormentor condition.
    Recheck,
    /// Bounded text with the specified default.
    Text(&'static str),
    /// List of strings.
    List,
    /// Object whose values are strings, or lists of strings when the flag is true.
    Map(bool),
    /// Integer with a default and inclusive minimum and maximum.
    Integer(i64, i64, i64),
    /// Number with a default and inclusive minimum and maximum.
    Number(f64, f64, f64),
    /// Left, center, or right alignment with the specified default.
    Alignment(&'static str),
    /// Packed RGB color with a configured default.
    Color(&'static str),
    /// Object mapping names to quantities.
    QuantityMap,
    /// Optional list of items.
    OptionalList,
    /// Keyboard shortcut with a numeric or named default.
    Hotkey(&'static str),
    /// Single selection with a default and the list of allowed values.
    Choice(&'static str, &'static [&'static str]),
    /// List of selections with initial values and the list of allowed values.
    ChoiceList(&'static [&'static str], &'static [&'static str]),
    /// Array of individual names or groups of alternatives.
    Alternatives,
    /// Array of profile objects.
    Profiles,
}

impl Kind {
    /// Construct the JSON value used when inserting a field of this kind.
    pub fn default(self) -> Value {
        match self {
            Self::Toggle(value) => value.into(),
            Self::Recheck => Value::Bool(false),
            Self::Text(value) | Self::Choice(value, _) => value.into(),
            Self::Hotkey(value) => value
                .parse::<u32>()
                .map_or_else(|_| value.into(), Value::from),
            Self::ChoiceList(defaults, _) => {
                Value::Array(defaults.iter().map(|value| Value::from(*value)).collect())
            }
            Self::PerkCondition => Value::Null,
            Self::LimbPriority => Value::from("HEAD"),
            Self::Array | Self::List | Self::OptionalList | Self::Alternatives | Self::Profiles => {
                Value::Array(Vec::new())
            }
            Self::Integer(value, _, _) => value.into(),
            Self::Number(value, _, _) => value.into(),
            Self::Alignment(value) | Self::Color(value) => value.into(),
            Self::Map(_) | Self::QuantityMap | Self::Object => Value::Object(Default::default()),
        }
    }

    /// Whether a parsed JSON value conforms to the field's rules.
    pub fn accepts(self, value: &Value) -> bool {
        match self {
            Self::Toggle(_) => value.is_boolean(),
            Self::Object => value.is_object(),
            Self::Array => value.is_array(),
            Self::PerkCondition => value.is_boolean() || value.is_null(),
            Self::LimbPriority => {
                let is_rule = |rule: &Value| rule.is_string() || rule.is_object();
                is_rule(value)
                    || value
                        .as_array()
                        .is_some_and(|rules| rules.iter().all(is_rule))
            }
            Self::Recheck => value.is_boolean() || value.as_str() == Some("hasTormentor"),
            Self::Hotkey(_) => {
                value
                    .as_u64()
                    .is_some_and(|code| code <= u64::from(u32::MAX))
                    || value.as_str().is_some_and(pipboy::valid_hotkey)
            }
            Self::Choice(_, choices) => {
                value.as_str().is_some_and(|value| choices.contains(&value))
            }
            Self::ChoiceList(_, choices) => value.as_array().is_some_and(|entries| {
                entries
                    .iter()
                    .all(|entry| entry.as_str().is_some_and(|value| choices.contains(&value)))
            }),
            Self::Profiles => value
                .as_array()
                .is_some_and(|entries| entries.iter().all(Value::is_object)),
            Self::Alternatives => value.as_array().is_some_and(|entries| {
                entries.iter().all(|entry| {
                    Self::Text("").accepts(entry)
                        || entry.as_array().is_some_and(|items| {
                            items.iter().all(|item| Self::Text("").accepts(item))
                        })
                })
            }),
            Self::Text(_) => value.as_str().is_some_and(|text| text.len() <= 16 * 1024),
            Self::Integer(_, minimum, maximum) => value
                .as_i64()
                .is_some_and(|number| (minimum..=maximum).contains(&number)),
            Self::Number(_, minimum, maximum) => value
                .as_f64()
                .is_some_and(|number| (minimum..=maximum).contains(&number)),
            Self::Alignment(_) => matches!(value.as_str(), Some("left" | "center" | "right")),
            Self::Color(_) => {
                let number = value.as_u64().or_else(|| {
                    let text = value.as_str()?;
                    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                        Some(hex) => u64::from_str_radix(hex, 16).ok(),
                        None => text.parse().ok(),
                    }
                });
                number.is_some_and(|rgb| rgb <= 0xffffff)
            }
            Self::QuantityMap => value.as_object().is_some_and(|entries| {
                entries.iter().all(|(key, value)| {
                    !key.trim().is_empty()
                        && key.len() <= 16 * 1024
                        && Self::Integer(1, 1, 255).accepts(value)
                })
            }),
            Self::List | Self::OptionalList => value.as_array().is_some_and(|entries| {
                entries.iter().all(|entry| {
                    entry
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty() && text.len() <= 16 * 1024)
                })
            }),
            Self::Map(list) => value.as_object().is_some_and(|entries| {
                let content = if list { Self::List } else { Self::Text("") };
                entries.iter().all(|(key, value)| {
                    !key.trim().is_empty() && key.len() <= 16 * 1024 && content.accepts(value)
                })
            }),
        }
    }
}

const STASH: &[Definition] = &[
    ("debug", "Show mod debug output", Kind::Toggle(false)),
    ("debugKeys", "Log key presses", Kind::Toggle(false)),
    (
        "debugX",
        "Debug text horizontal position",
        Kind::Number(0.0, -1280.0, 1280.0),
    ),
    (
        "debugY",
        "Debug text vertical position",
        Kind::Number(0.0, -720.0, 720.0),
    ),
    (
        "toggleDebugHotkey",
        "Toggle debug hotkey",
        Kind::Hotkey("192"),
    ),
    (
        "hideLoadMessage",
        "Hide the configuration loaded message",
        Kind::Toggle(false),
    ),
    (
        "showCategoryItemCount",
        "Show item counts in categories",
        Kind::Toggle(false),
    ),
    (
        "showDurabilityValue",
        "Show durability value",
        Kind::Toggle(true),
    ),
    (
        "maintainScrollPosition",
        "Maintain scroll position",
        Kind::Toggle(false),
    ),
    (
        "notifyLegendaryModLearnedOnScrap",
        "Notify when a legendary mod is learned",
        Kind::Toggle(true),
    ),
    (
        "swapToPlayerInventoryHotkey",
        "Switch to player inventory hotkey",
        Kind::Hotkey("0"),
    ),
    (
        "swapToContainerInventoryHotkey",
        "Switch to container inventory hotkey",
        Kind::Hotkey("0"),
    ),
    (
        "hideUnknownGamepadButtonIcons",
        "Hide unknown controller icons",
        Kind::Toggle(true),
    ),
    (
        "defaultSelectedTab",
        "Default selected tab",
        Kind::Text("-"),
    ),
    (
        "scrapItemCountThresholdPopup",
        "Scrap confirmation quantity",
        Kind::Integer(5, 0, i32::MAX as i64),
    ),
    (
        "transferItemCountThresholdPopup",
        "Transfer confirmation quantity",
        Kind::Integer(4, 0, i32::MAX as i64),
    ),
    (
        "hideTakeAllConfirm",
        "Hide take-all confirmation",
        Kind::Toggle(true),
    ),
    (
        "hideScrapAllConfirm",
        "Hide scrap-all confirmation",
        Kind::Toggle(true),
    ),
    (
        "hideScrapBoxConfirm",
        "Hide scrap box confirmation",
        Kind::Toggle(true),
    ),
    (
        "cancelCloseMenuHotkey",
        "Cancel menu close hotkey",
        Kind::Hotkey("ALT"),
    ),
    ("testRunOverride", "Test run override", Kind::Object),
    ("uiConfig", "Interface settings", Kind::Object),
    (
        "defaultVendorItemPrice",
        "Default vendor prices",
        Kind::Object,
    ),
    (
        "additionalColumnsConfig",
        "Additional columns",
        Kind::Object,
    ),
    ("itemNamesGroupConfig", "Item name groups", Kind::Object),
    ("legendaryModsConfig", "Legendary mods", Kind::Object),
    ("categoryWeightConfig", "Category weight", Kind::Object),
    ("protectionConfig", "Item protection", Kind::Object),
    ("tabsConfig", "Inventory tabs", Kind::Object),
    ("currencyLimitConfig", "Currency limits", Kind::Object),
    ("campAssignConfig", "Camp assignment rules", Kind::Object),
    ("buyConfig", "Buying rules", Kind::Object),
    ("npcSellConfig", "Selling rules", Kind::Object),
    ("lootConfig", "Loot rules", Kind::Object),
    ("scrapConfig", "Scrap rules", Kind::Object),
    ("transferConfig", "Transfer rules", Kind::Array),
    ("extractConfig", "Inventory export", Kind::Object),
    ("localizationConfig", "Localized item names", Kind::Object),
];

const VATS: &[Definition] = &[
    ("debug", "Debug level", Kind::Integer(0, 0, 3)),
    (
        "hideResistances",
        "Hide enemy level and resistances",
        Kind::Toggle(false),
    ),
    ("hideButtons", "Hide buttons", Kind::Toggle(false)),
    ("disabled", "Disable mod", Kind::Toggle(false)),
    (
        "disableForTargets",
        "Targets excluded from prioritization",
        Kind::List,
    ),
    (
        "lockPriorityTarget",
        "Lock onto priority limbs",
        Kind::Toggle(false),
    ),
    (
        "lockPriorityTargetExcluded",
        "Targets with inverted locking behavior",
        Kind::List,
    ),
    (
        "useTargetSoundIndicator",
        "Play matching target sounds",
        Kind::Toggle(false),
    ),
    ("targetSoundIndicator", "Target sound IDs", Kind::Map(false)),
    (
        "useTargetNames",
        "Use HUDTools target names",
        Kind::Toggle(false),
    ),
    (
        "delayPriorityChecking",
        "Priority check delay (ms)",
        Kind::Integer(50, 0, i32::MAX as i64),
    ),
    (
        "defaultPriority",
        "Default priority limb",
        Kind::LimbPriority,
    ),
    (
        "recheckPrioritiesOnLimbCripple",
        "Recheck when a limb is crippled",
        Kind::Recheck,
    ),
    ("priorities", "Target limb rules", Kind::Object),
    ("uiConfig", "VATS debug display", Kind::Object),
    (
        "uiConfig.x",
        "Horizontal position",
        Kind::Number(20.0, 0.0, 1280.0),
    ),
    (
        "uiConfig.y",
        "Vertical position",
        Kind::Number(20.0, 0.0, 720.0),
    ),
    (
        "uiConfig.textSize",
        "Debug text size",
        Kind::Number(12.0, 0.0, 256.0),
    ),
    (
        "uiConfig.textFont",
        "Debug text font",
        Kind::Choice(
            "$MAIN_Font",
            &[
                "$76HandwrittenNeat_Font",
                "$76HandwrittenIlliterate",
                "$Adventure_Font",
                "$BerlinDemi",
                "$BRODY",
                "$Brush_Script_Std",
                "$ChowderHead",
                "$ConsoleFont",
                "$DebugTextFont",
                "$DotMatrix_Font",
                "$evaScript_Font",
                "$Futura_Bold",
                "$Futura_Bold_Oblique",
                "$Futura_Medium_Oblique",
                "$HandwrittenFont",
                "$KiddieCocktails",
                "$Leiascript_Font",
                "$MAIN_Font",
                "$MAIN_Font_Bold",
                "$NixieTube_Font",
                "$Portico_Font_Regular",
                "$Slate_Mobile",
                "$Terminal_Font",
                "$Typewriter_Font",
            ],
        ),
    ),
    (
        "uiConfig.textAlign",
        "Debug text alignment",
        Kind::Alignment("left"),
    ),
    (
        "uiConfig.textColor",
        "Debug text color",
        Kind::Color("0xffffff"),
    ),
    (
        "uiConfig.textShadow",
        "Show debug text shadow",
        Kind::Toggle(false),
    ),
    (
        "uiConfig.tieToHUDOpacity",
        "Use the game HUD opacity",
        Kind::Toggle(false),
    ),
];

/// Fields allowed inside a VATS target priority rule.
pub const VATS_RULE: &[Definition] = &[
    ("partName", "Limb name", Kind::Text("HEAD")),
    ("notCrippled", "Skip crippled limbs", Kind::Toggle(false)),
    (
        "minHitChance",
        "Minimum chance to hit (%)",
        Kind::Number(-1.0, -1.0, 100.0),
    ),
    (
        "hasCenterMasochist",
        "Center Masochist equipped",
        Kind::PerkCondition,
    ),
    ("hasTormentor", "Tormentor equipped", Kind::PerkCondition),
];

fn pipboy_profile(
    config: Config,
    path: &[String],
) -> Option<(pipboy_rules::Action, bool, &[String])> {
    if config.file != "inventOmaticPipboyConfig.json" {
        return None;
    }
    let (action, rest) = path.split_first()?;
    let action = match action.as_str() {
        "drop" => pipboy_rules::Action::Drop,
        "consume" => pipboy_rules::Action::Consume,
        _ => return None,
    };
    let [configs, index, tail @ ..] = rest else {
        return None;
    };
    if configs != "configs" || !index.starts_with('[') {
        return None;
    }
    if let [subconfigs, index, nested @ ..] = tail {
        if subconfigs == "subconfigs" && index.starts_with('[') {
            return Some((action, true, nested));
        }
    }
    Some((action, false, tail))
}

fn definition_scope(config: Config, path: &[String]) -> (Cow<'static, [Definition]>, &[String]) {
    if let Some((action, nested, tail)) = pipboy_profile(config, path) {
        return (
            Cow::Owned(pipboy_rules::definitions(action, nested).collect()),
            tail,
        );
    }
    if config.is_vats() {
        let tail = match path {
            [key, tail @ ..] if key == "defaultPriority" => Some(tail),
            [key, _, tail @ ..] if key == "priorities" => Some(tail),
            _ => None,
        };
        if let Some(tail) = tail {
            let tail = if tail.first().is_some_and(|index| index.starts_with('[')) {
                &tail[1..]
            } else {
                tail
            };
            return (Cow::Borrowed(VATS_RULE), tail);
        }
    }
    (Cow::Borrowed(definitions(config)), path)
}

/// Look up the field definition at a path within the configuration.
pub fn definition(config: Config, path: &[String]) -> Option<Definition> {
    if config.is_vats() && path == ["defaultPriority"] {
        return VATS
            .iter()
            .copied()
            .find(|(key, _, _)| *key == "defaultPriority");
    }
    let (definitions, path) = definition_scope(config, path);
    definitions
        .iter()
        .copied()
        .find(|(field, _, _)| field.split('.').eq(path.iter().map(String::as_str)))
}

/// Return the permitted strings for an array item when the schema defines a choice list.
pub fn choices_for_array_value(config: Config, path: &[String]) -> Option<&'static [&'static str]> {
    let (index, parent) = path.split_last()?;
    if !index.starts_with('[') {
        return None;
    }
    match definition(config, parent)?.2 {
        Kind::ChoiceList(_, options) => Some(options),
        _ => None,
    }
}

/// List the field definitions that the editor can offer at the selected path.
pub fn additions(config: Config, path: &[String]) -> Vec<Definition> {
    let (definitions, path) = definition_scope(config, path);
    let mut known: Vec<_> = definitions
        .iter()
        .copied()
        .filter_map(|(key, label, kind)| {
            let mut components = key.split('.');
            for parent in path {
                if components.next()? != parent {
                    return None;
                }
            }
            let name = components.next()?;
            components.next().is_none().then_some((name, label, kind))
        })
        .collect();
    if config.file == "inventOmaticStashConfig.json" {
        let prefix = stash_path(path);
        for (&full, &shape) in stash_shapes() {
            let Some(name) = full.strip_prefix(&prefix).and_then(|name| {
                if prefix.is_empty() {
                    Some(name)
                } else {
                    name.strip_prefix('/')
                }
            }) else {
                continue;
            };
            if name.contains('/')
                || matches!(name, "*" | "[]")
                || known.iter().any(|(key, _, _)| *key == name)
            {
                continue;
            }
            let kind = match shape {
                "a" => Kind::Array,
                "b" => Kind::Toggle(false),
                "n" => Kind::Number(0.0, i32::MIN as f64, i32::MAX as f64),
                "o" => Kind::Object,
                "ns" => Kind::Hotkey("0"),
                "s" => Kind::Text(""),
                _ => continue,
            };
            known.push((name, name, kind));
        }
        known.sort_unstable_by_key(|(name, _, _)| *name);
    }
    known
}

/// Validate the value and its descendants, appending issues with their paths.
pub fn validate(
    config: Config,
    value: &Value,
    path: &mut Vec<String>,
    issues: &mut Vec<(Vec<String>, String)>,
) {
    let kind = if config.is_vats() && matches!(path.as_slice(), [key, _] if key == "priorities") {
        Some(Kind::LimbPriority)
    } else {
        definition(config, path).map(|(_, _, kind)| kind)
    };
    if let Some(kind) = kind {
        if !kind.accepts(value) {
            issues.push((path.clone(), kind.expected()));
            return;
        }
    }
    if config.file == "inventOmaticStashConfig.json" {
        let path_key = stash_path(path);
        if let Some(shape) = stash_shapes().get(path_key.as_str()) {
            let actual = match value {
                Value::Array(_) => 'a',
                Value::Bool(_) => 'b',
                Value::Number(_) => 'n',
                Value::Object(_) => 'o',
                Value::String(_) => 's',
                Value::Null => '0',
            };
            if !shape.contains(actual) {
                let permitted = shape
                    .chars()
                    .map(|code| match code {
                        'a' => "list",
                        'b' => "boolean",
                        'n' => "number",
                        'o' => "object",
                        's' => "text",
                        _ => "null",
                    })
                    .collect::<Vec<_>>()
                    .join(" or ");
                issues.push((path.clone(), format!("expected {permitted}")));
                return;
            }
        }
    }
    if pipboy_profile(config, path).is_some_and(|(_, _, tail)| tail.is_empty()) {
        if let Some(rule) = value.as_object() {
            let names = rule.get("itemNames").is_some_and(Value::is_array);
            let children = rule.get("subconfigs").is_some_and(Value::is_array);
            if names == children {
                issues.push((path.clone(), "use either itemNames or subconfigs".into()));
            }
        }
    }
    if let Some(object) = value.as_object() {
        for (name, child) in object {
            path.push(name.clone());
            validate(config, child, path, issues);
            path.pop();
        }
    } else if let Some(array) = value.as_array() {
        for (index, child) in array.iter().enumerate() {
            path.push(format!("[{}]", index + 1));
            validate(config, child, path, issues);
            path.pop();
        }
    }
}

impl Kind {
    /// Describe the value or range accepted by this field.
    pub fn expected(self) -> String {
        match self {
            Self::Toggle(_) => "expected true or false".into(),
            Self::Text(_) => "expected text".into(),
            Self::List | Self::OptionalList => "expected a list of names".into(),
            Self::Map(true) => "expected names mapped to lists".into(),
            Self::Map(false) => "expected names mapped to text".into(),
            Self::QuantityMap => "expected names mapped to quantities from 1 to 255".into(),
            Self::Array => "expected a list".into(),
            Self::Profiles => "expected a list of rules".into(),
            Self::Object => "expected an object".into(),
            Self::Integer(_, min, max) => format!("expected a whole number from {min} to {max}"),
            Self::Number(_, min, max) => format!("expected a number from {min} to {max}"),
            Self::Alignment(_) => "expected left, center or right".into(),
            Self::Color(_) => "expected a 24-bit RGB color".into(),
            Self::Hotkey(_) => "expected a key code or key combination".into(),
            Self::Choice(_, choices) | Self::ChoiceList(_, choices) => {
                format!("choose from {}", choices.join(", "))
            }
            Self::Alternatives => "expected names or lists of alternative names".into(),
            Self::PerkCondition => "expected true, false or null".into(),
            Self::LimbPriority => {
                "expected a limb name, a conditional limb rule, or a list of those rules".into()
            }
            Self::Recheck => "expected true, false or hasTormentor".into(),
        }
    }
}

fn stash_shapes() -> &'static HashMap<&'static str, &'static str> {
    static SHAPES: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    SHAPES.get_or_init(|| {
        include_str!("../../share/data/stash-types.tsv")
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .collect()
    })
}

fn stash_path(path: &[String]) -> String {
    let mut key = String::new();
    for name in path {
        if !key.is_empty() {
            key.push('/');
        }
        let prior = key.trim_end_matches('/');
        let part = if matches!(
            prior,
            "itemNamesGroupConfig"
                | "localizationConfig/ARMOR_PREFIXES"
                | "localizationConfig/ARMOR_GRADES"
                | "localizationConfig/ARMOR_PIECES"
                | "localizationConfig/ARMOR_TYPES"
                | "defaultVendorItemPrice/itemNames"
                | "defaultVendorItemPrice/categoryNames"
        ) {
            "*"
        } else if name
            .strip_prefix('[')
            .and_then(|index| index.strip_suffix(']'))
            .is_some_and(|index| index.parse::<usize>().is_ok())
        {
            "[]"
        } else {
            name
        };
        key.push_str(part);
    }
    key
}
