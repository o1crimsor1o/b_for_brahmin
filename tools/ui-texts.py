#!/usr/bin/env python3
"""List every tr!("...") text in src/ (except i18n.rs), one JSON string per line, or with --missing <catalog.json> only those a
catalog lacks. Helps keep locales/ui/*.json complete; the test in src/i18n.rs is the real check."""
import json, os, re, sys

def texts(root):
    found = []
    for folder, _, files in os.walk(root):
        for name in sorted(files):
            if not name.endswith(".rs") or name == "i18n.rs": continue
            for m in re.finditer(r'(?<![A-Za-z0-9_])tr!\("((?:[^"\\]|\\.)*)"', open(os.path.join(folder, name), encoding="utf-8").read()):
                text = json.loads('"' + m.group(1) + '"')
                if text not in found: found.append(text)
    return found

if __name__ == "__main__":
    here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    all_texts = texts(os.path.join(here, "src"))
    if "--missing" in sys.argv:
        catalog = json.load(open(sys.argv[sys.argv.index("--missing") + 1], encoding="utf-8"))
        all_texts = [t for t in all_texts if t not in catalog]
    for text in all_texts: print(json.dumps(text, ensure_ascii=False))
