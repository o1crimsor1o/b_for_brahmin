#!/usr/bin/env python3
"""Wrap user-facing error texts in tr!(): `.context("...")`, `ensure!(cond, "...")` and `bail!("...")` without format arguments.
Usage: tools/wrap-ui-errors.py <file.rs>... (only the part before #[cfg(test)] is touched)."""
import re, sys

TEXT = r'"((?:[^"\\{}]|\\.)*[A-Za-z]{3,}(?:[^"\\{}]|\\.)* (?:[^"\\{}]|\\.)*)"'
for path in sys.argv[1:]:
    src = open(path, encoding="utf-8").read()
    cut = src.find("#[cfg(test)]"); head, tail = (src, "") if cut < 0 else (src[:cut], src[cut:])
    count = 0
    def sub(pattern, repl):
        global head, count
        head, n = re.subn(pattern, repl, head); count += n
    sub(r'\.context\(' + TEXT + r'\)', r'.context(tr!("\1"))')
    sub(r'(ensure!\((?:[^;]|\n)*?),\s*' + TEXT + r'\)', r'\1, "{}", tr!("\2"))')
    sub(r'bail!\(' + TEXT + r'\)', r'bail!("{}", tr!("\1"))')
    open(path, "w", encoding="utf-8").write(head + tail)
    print(f"{path}: wrapped {count}")
