//! Workbench configuration fields and numeric bounds used by the editor.

use super::{Definition, Kind};

const MIN_COORDINATE: f64 = i32::MIN as f64;
const MAX_COORDINATE: f64 = i32::MAX as f64;

pub(super) const FIELDS: &[Definition] = &[
    (
        "hideLoadMessage",
        "Hide the configuration loaded message",
        Kind::Toggle(false),
    ),
    (
        "showDurabilityValue",
        "Show durability value",
        Kind::Toggle(true),
    ),
    (
        "enableExamineRepairAll",
        "Enable repair all",
        Kind::Toggle(true),
    ),
    (
        "enableQuickRepairButton",
        "Enable quick repair",
        Kind::Toggle(true),
    ),
    (
        "enableImprovedQuantityMenu",
        "Enable improved quantity menu",
        Kind::Toggle(true),
    ),
    (
        "defaultCraftAmount",
        "Default craft quantity",
        Kind::Integer(1, 1, 255),
    ),
    (
        "showInventoryItemCount",
        "Show inventory item counts",
        Kind::Toggle(true),
    ),
    (
        "showInventoryComponentsCount",
        "Show inventory component counts",
        Kind::Toggle(true),
    ),
    (
        "customRepairKitRepairHotkey",
        "Repair kit hotkey code",
        Kind::Integer(0, 0, i32::MAX as i64),
    ),
    (
        "customWorkbenchRepairHotkey",
        "Workbench repair hotkey code",
        Kind::Integer(0, 0, i32::MAX as i64),
    ),
    (
        "customCraftAmount.enabled",
        "Enable custom craft quantities",
        Kind::Toggle(false),
    ),
    (
        "customCraftAmount.itemNames",
        "Item patterns and quantities",
        Kind::QuantityMap,
    ),
    (
        "customCraftAmount.categoryNames",
        "Category patterns and quantities",
        Kind::QuantityMap,
    ),
    (
        "legendaryModTrackingConfig.enabled",
        "Enable legendary mod tracking",
        Kind::Toggle(true),
    ),
    (
        "legendaryModTrackingConfig.keepList",
        "Legendary mods to keep",
        Kind::OptionalList,
    ),
    (
        "legendaryModTrackingConfig.blockList",
        "Legendary mods to block",
        Kind::OptionalList,
    ),
    (
        "autoUseRepairKit.enabled",
        "Use a repair kit automatically",
        Kind::Toggle(false),
    ),
    (
        "autoUseRepairKit.exitAfterRepair",
        "Close the screen after repair",
        Kind::Toggle(true),
    ),
    (
        "autoUseRepairKit.conditionUnder",
        "Repair at or below durability (%)",
        Kind::Number(15.0, 0.0, 100.0),
    ),
    (
        "autoUseRepairKit.exitDelay",
        "Delay before closing (ms)",
        Kind::Integer(250, 0, i32::MAX as i64),
    ),
    (
        "perkCardsConfig.enabled",
        "Show perk cards",
        Kind::Toggle(false),
    ),
    (
        "perkCardsConfig.textField.x",
        "Text X position",
        Kind::Number(670.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "perkCardsConfig.textField.y",
        "Text Y position",
        Kind::Number(590.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "perkCardsConfig.textField.textSize",
        "Text size",
        Kind::Number(24.0, 1.0, MAX_COORDINATE),
    ),
    (
        "perkCardsConfig.textField.textFont",
        "Font",
        Kind::Text("$MAIN_Font_Bold"),
    ),
    (
        "perkCardsConfig.textField.textAlign",
        "Text alignment",
        Kind::Alignment("left"),
    ),
    (
        "perkCardsConfig.textField.textColor",
        "Text color",
        Kind::Color("0xf4ca5b"),
    ),
    (
        "perkCardsConfig.textField.textShadow",
        "Show text shadow",
        Kind::Toggle(true),
    ),
    ("perkCardsConfig.headerText", "Heading", Kind::Text("")),
    (
        "perkCardsConfig.showOnlyEquipped",
        "Only show equipped perks",
        Kind::Toggle(false),
    ),
    (
        "perkCardsConfig.showOnlyUnequipped",
        "Only show unequipped perks",
        Kind::Toggle(false),
    ),
    (
        "perkCardsConfig.colorEquipped",
        "Equipped perk color",
        Kind::Color("0xf4ca5b"),
    ),
    (
        "perkCardsConfig.colorUnequipped",
        "Unequipped perk color",
        Kind::Color("0xff0000"),
    ),
    (
        "perkCardsConfig.formatEquipped",
        "Equipped format",
        Kind::Text("[{rank}] {name}"),
    ),
    (
        "perkCardsConfig.formatUnequipped",
        "Unequipped format",
        Kind::Text("[N/A] {name}"),
    ),
    (
        "perkCardsConfig.perkCards",
        "Perk card names",
        Kind::OptionalList,
    ),
    (
        "perkCardsConfig.legendaryPerkCards",
        "Legendary perk card names",
        Kind::OptionalList,
    ),
    (
        "uiConfig.enabled",
        "Enable layout adjustments",
        Kind::Toggle(false),
    ),
    ("uiConfig.hideVignette", "Hide vignette", Kind::Toggle(true)),
    (
        "uiConfig.hideBackground",
        "Hide background",
        Kind::Toggle(true),
    ),
    ("uiConfig.hideHeader", "Hide header", Kind::Toggle(true)),
    (
        "uiConfig.ItemName.x",
        "Item name X offset",
        Kind::Number(-490.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.ItemName.y",
        "Item name Y offset",
        Kind::Number(0.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.ItemName.width",
        "Item name width adjustment",
        Kind::Number(0.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.ItemName.align",
        "Item name alignment",
        Kind::Alignment("left"),
    ),
    (
        "uiConfig.ItemDescription.x",
        "Item description X offset",
        Kind::Number(-400.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.ItemDescription.y",
        "Item description Y offset",
        Kind::Number(0.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.ItemDescription.width",
        "Item description width adjustment",
        Kind::Number(0.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.ItemDescription.align",
        "Item description alignment",
        Kind::Alignment("left"),
    ),
    (
        "uiConfig.ItemCard.x",
        "Item card X offset",
        Kind::Number(1300.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.ItemCard.y",
        "Item card Y offset",
        Kind::Number(70.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.Inventory.x",
        "Inventory X offset",
        Kind::Number(-600.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.Inventory.y",
        "Inventory Y offset",
        Kind::Number(30.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.CraftingHierarchy.x",
        "Crafting hierarchy X offset",
        Kind::Number(-600.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.CraftingHierarchy.y",
        "Crafting hierarchy Y offset",
        Kind::Number(30.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.KnownMods.x",
        "Known mods X offset",
        Kind::Number(-700.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.KnownMods.y",
        "Known mods Y offset",
        Kind::Number(74.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.ModDescription.x",
        "Mod description X offset",
        Kind::Number(0.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.ModDescription.y",
        "Mod description Y offset",
        Kind::Number(20.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.Mods.x",
        "Mods X offset",
        Kind::Number(287.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.Mods.y",
        "Mods Y offset",
        Kind::Number(-500.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.PerksLabel.x",
        "Perks label X offset",
        Kind::Number(-1590.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.PerksLabel.y",
        "Perks label Y offset",
        Kind::Number(-200.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.PerksPanel1.x",
        "Perks panel 1 X offset",
        Kind::Number(-1590.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.PerksPanel1.y",
        "Perks panel 1 Y offset",
        Kind::Number(-200.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.PerksPanel2.x",
        "Perks panel 2 X offset",
        Kind::Number(-1375.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
    (
        "uiConfig.PerksPanel2.y",
        "Perks panel 2 Y offset",
        Kind::Number(-382.0, MIN_COORDINATE, MAX_COORDINATE),
    ),
];
