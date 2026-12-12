//! Shared and action-specific fields for Pip-Boy drop and consume rules.

use super::{Definition, Kind};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Drop,
    Consume,
}

const TYPES: &[&str] = &[
    "POWER_ARMOR",
    "WEAPON",
    "ARMOR",
    "APPAREL",
    "FOOD_WATER",
    "AID",
    "NOTES",
    "HOLO",
    "AMMO",
    "MISC",
    "MODS",
    "JUNK",
];
const MODES: &[&str] = &["EXACT", "CONTAINS", "STARTS", "ALL"];

const COMMON: &[Definition] = &[
    ("name", "Rule name", Kind::Text("")),
    ("enabled", "Enable rule", Kind::Toggle(false)),
    ("testRun", "Test run", Kind::Toggle(true)),
    (
        "delay",
        "Delay between items (ms)",
        Kind::Integer(20, 20, i32::MAX as i64),
    ),
    (
        "matchMode",
        "Name match mode",
        Kind::Choice("CONTAINS", MODES),
    ),
    ("types", "Item types", Kind::ChoiceList(&[], TYPES)),
    (
        "itemNames",
        "Item names and alternatives",
        Kind::Alternatives,
    ),
    (
        "checkCharacterName",
        "Check character name",
        Kind::Toggle(false),
    ),
    ("characterName", "Character name", Kind::Text("")),
    (
        "checkAccountName",
        "Check account name",
        Kind::Toggle(false),
    ),
    ("accountName", "Account name", Kind::Text("")),
];
const TOP: &[Definition] = &[
    ("hotkey", "Action hotkey", Kind::Hotkey("0")),
    ("showButton", "Show action button", Kind::Toggle(false)),
    ("showMessage", "Show action message", Kind::Toggle(false)),
    ("closeMenu", "Close menu after action", Kind::Toggle(false)),
];
const DROP: &[Definition] = &[
    (
        "amount",
        "Drop quantity (0 drops all, negative leaves that many)",
        Kind::Integer(0, i32::MIN as i64, i32::MAX as i64),
    ),
    ("ignoreItemNames", "Ignored item names", Kind::List),
    ("dropFavorite", "Allow favorite items", Kind::Toggle(false)),
    ("dropEquipped", "Allow equipped items", Kind::Toggle(false)),
    (
        "dropLegendaries",
        "Allow legendary items",
        Kind::Toggle(false),
    ),
    ("dropUniques", "Allow unique items", Kind::Toggle(false)),
    (
        "dropNonTradable",
        "Allow non-tradable items",
        Kind::Toggle(false),
    ),
    (
        "dropTaggedForSearch",
        "Allow items tagged for search",
        Kind::Toggle(false),
    ),
    (
        "teenoodleTragedyProtection.excluded",
        "Legacy protection exclusions",
        Kind::List,
    ),
    (
        "teenoodleTragedyProtection.ignoreLegendaries",
        "Legacy legendary protection",
        Kind::Toggle(true),
    ),
    (
        "teenoodleTragedyProtection.ignoreUniques",
        "Legacy unique protection",
        Kind::Toggle(true),
    ),
    (
        "teenoodleTragedyProtection.ignoreNonTradable",
        "Legacy non-tradable protection",
        Kind::Toggle(true),
    ),
];
const CONSUME: &[Definition] = &[
    (
        "onlyInactiveEffects",
        "Require an inactive effect",
        Kind::Toggle(false),
    ),
    (
        "onlyIfNotEquipped",
        "Only unequipped items",
        Kind::Toggle(false),
    ),
    ("onlyIfEquipped", "Only equipped items", Kind::Toggle(false)),
    (
        "matchModeEffects",
        "Effect match mode",
        Kind::Choice("CONTAINS", MODES),
    ),
    (
        "altItemNames",
        "Additional item alternatives",
        Kind::Alternatives,
    ),
];

pub(super) fn definitions(action: Action, nested: bool) -> impl Iterator<Item = Definition> {
    COMMON
        .iter()
        .chain(if nested { &[] } else { TOP })
        .chain(match action {
            Action::Drop => DROP,
            Action::Consume => CONSUME,
        })
        .copied()
}
