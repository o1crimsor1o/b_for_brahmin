//! Pip-Boy configuration fields, defaults, and allowed values.

use super::{Definition, Kind};

const MAX_DELAY: i64 = i32::MAX as i64;
const ACTIONS: &[&str] = &["findForRepair", "itemLocking", "consume", "drop"];
const OVERRIDES: &[&str] = &["FORCE_ON", "FORCE_OFF", "INVERT"];

const ITEM_TYPES: &[&str] = &[
    "WEAPON",
    "ARMOR",
    "APPAREL",
    "FOOD_WATER",
    "AID",
    "NOTES",
    "MISC",
    "MODS",
    "AMMO",
    "HOLO",
    "JUNK",
];
const APPAREL: &[&str] = &[
    "UNDERARMOR",
    "LEFT_LEG",
    "RIGHT_LEG",
    "LEFT_ARM",
    "RIGHT_ARM",
    "CHEST",
    "HAT",
    "EYEWEAR",
    "MASK",
];
const MATCH_MODES: &[&str] = &["EXACT", "CONTAINS", "STARTS", "ALL"];

pub(super) const FIELDS: &[Definition] = &[
    ("debug", "Show debug output", Kind::Toggle(false)),
    ("debugKeys", "Log key presses", Kind::Toggle(false)),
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
        "disableScrollWrap",
        "Disable scroll wrap",
        Kind::Toggle(false),
    ),
    (
        "delayTabSwitching",
        "Delay before switching tabs (ms)",
        Kind::Integer(250, 250, MAX_DELAY),
    ),
    (
        "delayCloseMenu",
        "Delay before closing the menu (ms)",
        Kind::Integer(500, 500, MAX_DELAY),
    ),
    (
        "orderButtons",
        "Order of action buttons",
        Kind::ChoiceList(ACTIONS, ACTIONS),
    ),
    (
        "cancelCloseMenuHotkey",
        "Cancel menu close hotkey",
        Kind::Hotkey("ALT"),
    ),
    (
        "testRunOverride.enabled",
        "Enable the test-run override",
        Kind::Toggle(true),
    ),
    (
        "testRunOverride.overrideMode",
        "Override mode",
        Kind::Choice("FORCE_ON", OVERRIDES),
    ),
    (
        "testRunOverride.hotkey",
        "Override hotkey",
        Kind::Hotkey("CTRL"),
    ),
    (
        "testRunOverride.showText",
        "Show the test-run status",
        Kind::Toggle(true),
    ),
    (
        "testRunOverride.x",
        "Status label X position",
        Kind::Number(0.0, i32::MIN as f64, i32::MAX as f64),
    ),
    (
        "testRunOverride.y",
        "Status label Y position",
        Kind::Number(0.0, i32::MIN as f64, i32::MAX as f64),
    ),
    (
        "testRunOverride.textSize",
        "Status text size",
        Kind::Number(18.0, 1.0, i32::MAX as f64),
    ),
    (
        "testRunOverride.textFont",
        "Status text font",
        Kind::Text("$MAIN_Font_Bold"),
    ),
    (
        "testRunOverride.textAlign",
        "Status text alignment",
        Kind::Alignment("left"),
    ),
    (
        "testRunOverride.textDisabled",
        "Inactive status text",
        Kind::Text("Hold {hotkey}) TestRun"),
    ),
    (
        "testRunOverride.textEnabled",
        "Active status text",
        Kind::Text("TestRun Override ON"),
    ),
    (
        "testRunOverride.colorDisabled",
        "Inactive text color",
        Kind::Color("0xffffcb"),
    ),
    (
        "testRunOverride.colorEnabled",
        "Active text color",
        Kind::Color("0xf5cb5b"),
    ),
    (
        "itemNamesGroupConfig",
        "Reusable item-name groups",
        Kind::Map(true),
    ),
    (
        "protectionConfig.debug",
        "Log protection checks",
        Kind::Toggle(false),
    ),
    (
        "protectionConfig.checkOnSelectionChange",
        "Check protection on selection changes",
        Kind::Toggle(true),
    ),
    (
        "protectionConfig.itemLocking.enabled",
        "Enable item locking",
        Kind::Toggle(true),
    ),
    (
        "protectionConfig.itemLocking.debug",
        "Log item locking",
        Kind::Toggle(true),
    ),
    (
        "protectionConfig.itemLocking.showButton",
        "Show the lock button",
        Kind::Toggle(true),
    ),
    (
        "protectionConfig.itemLocking.showMessage",
        "Show locking messages",
        Kind::Toggle(true),
    ),
    (
        "protectionConfig.itemLocking.name",
        "Lock action name",
        Kind::Text("Lock All"),
    ),
    (
        "protectionConfig.itemLocking.hotkey",
        "Lock action hotkey",
        Kind::Hotkey("K"),
    ),
    (
        "protectionConfig.itemLocking.delay",
        "Delay between locks (ms)",
        Kind::Integer(50, 20, MAX_DELAY),
    ),
    (
        "protectionConfig.itemLocking.types",
        "Item types to lock",
        Kind::ChoiceList(
            &["WEAPON", "ARMOR", "APPAREL", "FOOD_WATER", "AID", "JUNK"],
            ITEM_TYPES,
        ),
    ),
    (
        "protectionConfig.dropProtection.enabled",
        "Enable drop protection",
        Kind::Toggle(true),
    ),
    (
        "protectionConfig.dropProtection.favorite",
        "Protect favorite items",
        Kind::Toggle(true),
    ),
    (
        "protectionConfig.dropProtection.equipped",
        "Protect equipped items",
        Kind::Toggle(true),
    ),
    (
        "protectionConfig.dropProtection.unique",
        "Protect unique items",
        Kind::Toggle(false),
    ),
    (
        "protectionConfig.dropProtection.named",
        "Protect named items",
        Kind::Toggle(false),
    ),
    (
        "protectionConfig.dropProtection.matchMode",
        "Protected name match mode",
        Kind::Choice("CONTAINS", MATCH_MODES),
    ),
    (
        "protectionConfig.dropProtection.itemNames",
        "Protected names and groups",
        Kind::OptionalList,
    ),
    (
        "protectionConfig.equipProtection.enabled",
        "Enable equip protection",
        Kind::Toggle(false),
    ),
    (
        "protectionConfig.equipProtection.apparel",
        "Protect apparel",
        Kind::Toggle(false),
    ),
    (
        "protectionConfig.equipProtection.parts",
        "Protected apparel parts",
        Kind::ChoiceList(&["UNDERARMOR", "HAT"], APPAREL),
    ),
    (
        "findForRepair.testRun",
        "Test run only",
        Kind::Toggle(false),
    ),
    (
        "findForRepair.enabled",
        "Enable Find for repair",
        Kind::Toggle(false),
    ),
    (
        "findForRepair.name",
        "Repair action name",
        Kind::Text("Fnd4Rep"),
    ),
    (
        "findForRepair.showButton",
        "Show the repair button",
        Kind::Toggle(true),
    ),
    (
        "findForRepair.showMessage",
        "Show repair messages",
        Kind::Toggle(false),
    ),
    (
        "findForRepair.closeMenu",
        "Close the menu after repair",
        Kind::Toggle(false),
    ),
    (
        "findForRepair.hotkey",
        "Repair action hotkey",
        Kind::Hotkey("J"),
    ),
    (
        "findForRepair.types",
        "Repairable item types",
        Kind::ChoiceList(&["WEAPON", "ARMOR"], ITEM_TYPES),
    ),
    (
        "findForRepair.onlyIfEquipped",
        "Only check equipped items",
        Kind::Toggle(true),
    ),
    (
        "findForRepair.onlyIfFavorite",
        "Only check favorite items",
        Kind::Toggle(true),
    ),
    (
        "findForRepair.conditionUnder",
        "Durability threshold (%)",
        Kind::Number(10.0, 0.0, 100.0),
    ),
    (
        "findForRepair.repeatAfter",
        "Repeat delay (ms, 0 disables)",
        Kind::Integer(0, 0, MAX_DELAY),
    ),
    ("drop.configs", "Drop rules", Kind::Profiles),
    ("consume.configs", "Consume rules", Kind::Profiles),
    ("drop.enabled", "Enable dropping items", Kind::Toggle(false)),
    (
        "drop.delay",
        "Delay between drop rules (ms)",
        Kind::Integer(100, 100, MAX_DELAY),
    ),
    (
        "consume.enabled",
        "Enable consume and equip actions",
        Kind::Toggle(true),
    ),
    (
        "consume.delay",
        "Delay between consume rules (ms)",
        Kind::Integer(100, 100, MAX_DELAY),
    ),
];

pub fn valid_hotkey(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    if value.len() == 1 {
        let byte = value.as_bytes()[0];
        return byte.is_ascii_alphanumeric() || b";=,-./`\\'".contains(&byte);
    }
    if let Some(number) = value.strip_prefix('f') {
        return matches!(
            number,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10" | "11" | "12"
        );
    }
    if let Some(key) = value.strip_prefix('n') {
        if key.len() == 1 {
            let byte = key.as_bytes()[0];
            return byte.is_ascii_digit() || b"*+-./".contains(&byte);
        }
    }
    matches!(
        value.as_str(),
        "bksp"
            | "tab"
            | "enter"
            | "shift"
            | "ctrl"
            | "alt"
            | "pause"
            | "caps"
            | "esc"
            | "pgup"
            | "pgdn"
            | "end"
            | "home"
            | "left"
            | "up"
            | "right"
            | "down"
            | "ins"
            | "del"
            | "sel"
            | "numlk"
            | "scrlk"
    )
}
