#!/usr/bin/env python3
"""Copy the translations this port uses out of the original F76Manager's locale files.

Usage: tools/import-locales.py <path to a ModdedWolf/F76Manager checkout>

Writes locales/<code>.json with only the keys src/i18n.rs looks up (tweak names, descriptions and warnings, option values,
categories, presets, page titles, Pip-Boy screens and a few buttons). The original is MIT licensed (see LICENSE.upstream).
A key is left out when the original's English says something different from this port (Windows-only advice), so the port's own
English is shown instead of a translation of the wrong text.
"""
import json, os, re, sys

# Upstream keys whose English differs in meaning from ours.
EXCLUDED = {"tweak_fpscap_desc", "tweak_vsync_warning"}
FIXED = ["dashboard", "mods", "profiles", "tweaks", "pip_boy", "ini_editor_title", "stat_conflicts", "activity_log", "settings", "mod_bundles",
         "cat_performance", "cat_graphics", "cat_network", "interface_tab_pipboy", "interface_tab_quickboy", "interface_tab_pa",
         "preset_classic", "preset_amber", "preset_blue", "preset_white", "ui_language_label",
         "save", "cancel", "refresh", "close", "edit", "preview", "rename", "create", "remove", "switch", "save_changes", "preview_audio_play"]
PREFIXES = ("tweak_", "opt_")

def main():
    root = os.path.join(sys.argv[1], "WebSrc", "locales")
    here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    ids = re.findall(r'(?:toggle|choice|range)\("([a-z0-9_]+)"|Tweak \{ id: "([a-z0-9_]+)"', open(os.path.join(here, "src", "tweaks.rs")).read())
    tweak_ids = {a or b for a, b in ids}
    def wanted(key):
        if key in EXCLUDED: return False
        if key in FIXED or key.startswith("opt_"): return True
        match = re.fullmatch(r"tweak_(?:preset_)?([a-z0-9]+?)(?:_desc|_warning)?", key)
        return bool(match) and (match.group(1) in tweak_ids or key.startswith("tweak_preset_"))
    english = json.load(open(os.path.join(root, "en-US.json"), encoding="utf-8"))
    for name in sorted(os.listdir(root)):
        if not re.fullmatch(r"[a-z]{2}-[A-Z]{2}\.json", name) or name == "en-US.json": continue
        table = json.load(open(os.path.join(root, name), encoding="utf-8"))
        supplement = os.path.join(root, "supplements", name)
        if os.path.exists(supplement): table.update(json.load(open(supplement, encoding="utf-8")))
        kept = {key: value for key, value in sorted(table.items()) if wanted(key) and isinstance(value, str) and value.strip() and value != english.get(key)}
        with open(os.path.join(here, "locales", name), "w", encoding="utf-8") as out:
            json.dump(kept, out, ensure_ascii=False, indent=1, sort_keys=True); out.write("\n")
        print(f"{name}: {len(kept)} keys")

if __name__ == "__main__": main()
