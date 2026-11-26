#!/usr/bin/env python3
"""Merge a translation list into locales/ui/<code>.json.

Usage: tools/merge-ui-translations.py <english.jsonl> <translations.json> <code>

english.jsonl has one English text per line (as tools/ui-texts.py prints); translations.json is a JSON list of the same length
in the same order. Placeholders ({name}) must match; existing entries for other texts are kept."""
import json, os, re, sys

def names(text): return sorted(set(re.findall(r"\{([^{}]*)\}", text.replace("{{", "").replace("}}", ""))))
english = [json.loads(line) for line in open(sys.argv[1], encoding="utf-8") if line.strip()]
translated = json.load(open(sys.argv[2], encoding="utf-8"))
if len(english) != len(translated): sys.exit(f"{len(english)} English texts but {len(translated)} translations")
bad = [(e, t) for e, t in zip(english, translated) if names(e) != names(t)]
if bad: sys.exit("placeholders differ:\n" + "\n".join(f"  {e!r} -> {t!r}" for e, t in bad))
here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
path = os.path.join(here, "locales", "ui", sys.argv[3] + ".json")
catalog = json.load(open(path, encoding="utf-8")) if os.path.exists(path) else {}
catalog.update(dict(zip(english, translated)))
with open(path, "w", encoding="utf-8") as out: json.dump(catalog, out, ensure_ascii=False, indent=1, sort_keys=True); out.write("\n")
print(f"{path}: {len(catalog)} texts")
