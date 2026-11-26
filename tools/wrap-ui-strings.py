#!/usr/bin/env python3
"""Wrap interface text in tr!() in one Rust source file (a helper for translating the port; review the diff after running).

Usage: tools/wrap-ui-strings.py <file.rs> [--dry-run]

Only the part before `#[cfg(test)]` is touched. A string literal is wrapped when it reads like English interface text and does
not sit in a place that needs the exact bytes (ids, paths, keys, comparisons). `format!("...")` with interface text becomes
`tr!("...", names)`: implicit `{name}` captures become arguments and positional `{}` get a name taken from the expression.
Format specs such as `{:<31}` or `{x:?}` are left alone and reported, to be handled by hand.
"""
import re, sys

SKIP_BEFORE = ("id_salt(", "Id::new(", "load_texture(", "env::var", "var_os(", "join(", ".find(", "contains(", "starts_with(", "ends_with(", "split(", "replace(",
               "include_str!(", "include_bytes!(", "Command::new(", ".arg(", ".args(", "eq_ignore_ascii_case(", "assert", "concat!(", "matches!(", "tr!(", "strip_prefix(",
               "strip_suffix(", "with_app_id(", "run_native(", "add_filter(", "context(\"", "ProjectDirs::from(", "position(", "lines(", "trim_matches(", "set_extension(",
               "with_extension(", "extension(", "file_name(", "fc-match", "logged(", "activity::", "rfind(", "split_once(", "parse::<", "\"$", "key(", ".get(",
               "ensure!(", "bail!(", "anyhow!(", "context(", "with_context(", "panic!(", "expect(", "unreachable!(")
MACROS = ("ensure!(", "bail!(", "anyhow!(", "panic!(", "unreachable!(", "expect(")
WIDGET_BEFORE = ("button(", "small_button(", "label(", "heading(", "strong(", "small(", "selectable_label(", "selectable_value(", "RichText::new(", "from_label(",
                 "checkbox(", "colored_label(", "on_hover_text(", ".text(", "Span::styled(", "Span::raw(", "Line::from(", "Line::raw(", "Line::styled(", "ListItem::new(",
                 ".title(", "Paragraph::new(", "selected_text(", "hint_text(", "monospace(", "Button::new(", "weak(")
WORD = re.compile(r"[A-Za-z]{2,}")

def literal_end(src, start):
    i = start + 1
    while i < len(src):
        if src[i] == "\\": i += 2; continue
        if src[i] == '"': return i
        i += 1
    return -1

def is_text(body):
    if "{:" in body or re.search(r"\{[A-Za-z_][A-Za-z0-9_]*:[^#}][^}]*\}", body): return False
    words = WORD.findall(re.sub(r"\{[^}]*\}", "", body))
    if not words: return False
    if re.fullmatch(r"[a-z0-9_./\\-]+", body): return False          # ids, file names, keys
    if re.fullmatch(r"[A-Za-z0-9_]+(\.[a-z0-9]+)+", body): return False # file names
    if body.startswith(("s", "b", "f", "i", "u")) and re.fullmatch(r"[a-z][A-Za-z0-9]+", body): return False  # INI keys like sResourceIndexFileList
    if " " in body.strip(): return True
    return body[:1].isupper() and len(words) >= 1

def arg_name(expr, used):
    expr = expr.strip().lstrip("&*")
    ignore = {"to_string", "display", "unwrap_or", "unwrap_or_default", "len", "as_str", "clone", "unwrap", "join", "to_uppercase", "to_lowercase", "map_or", "map",
              "unwrap_or_else", "self", "as_deref", "iter", "collect", "count", "trim", "name_or", "to_hex", "label", "get"}
    keywords = {"if", "else", "match", "let", "in", "for", "move", "as", "ref", "mut", "true", "false", "fn", "return", "loop", "while", "type", "where", "use", "mod", "impl", "format"}
    names = [n for n in re.findall(r"[A-Za-z_][A-Za-z0-9_]*", re.sub(r'"[^"]*"', "", expr)) if n not in ignore and n not in keywords and not n[0].isupper() and not n.startswith("_")]
    name = names[-1] if names else "value"
    if expr.endswith(".len()") and names: name = names[-1] if names[-1] != "len" else "count"
    base, n = name, 2
    while name in used: name = f"{base}{n}"; n += 1
    used.add(name)
    return name

def split_args(text):
    """Split the comma-separated arguments that follow a format string, up to the closing parenthesis."""
    args, depth, cur, i, in_str = [], 0, "", 0, False
    while i < len(text):
        c = text[i]
        if in_str:
            cur += c
            if c == "\\": cur += text[i + 1]; i += 2; continue
            if c == '"': in_str = False
        elif c == '"': in_str = True; cur += c
        elif c in "([{": depth += 1; cur += c
        elif c in ")]}":
            if depth == 0:
                if cur.strip(): args.append(cur)
                return args, i
            depth -= 1; cur += c
        elif c == "," and depth == 0: args.append(cur); cur = ""
        else: cur += c
        i += 1
    return None, -1

def convert(path, dry):
    src = open(path, encoding="utf-8").read()
    cut = src.find("#[cfg(test)]")
    head, tail = (src, "") if cut < 0 else (src[:cut], src[cut:])
    out, i, report, count = [], 0, [], 0
    while i < len(head):
        if head.startswith("//", i):
            j = head.find("\n", i); j = len(head) if j < 0 else j
            out.append(head[i:j]); i = j; continue
        if head[i] == "'" and i + 2 < len(head) and (head[i + 2] == "'" or (head[i + 1] == "\\" and head[i + 3] == "'")):
            j = head.index("'", i + 2 if head[i + 1] != "\\" else i + 3) + 1; out.append(head[i:j]); i = j; continue
        if head[i] == '"' and (i == 0 or head[i - 1] not in "rb#"):
            end = literal_end(head, i)
            if end < 0: out.append(head[i:]); break  # an unterminated quote (inside a char literal or raw string): stop here
            body = head[i + 1:end]
            before = "".join(out)[-60:]
            fmt = before.rstrip().endswith("format!(")
            if fmt and is_text(body) and not any(s in before for s in SKIP_BEFORE if s not in ("format!(",)):
                args, close = split_args(head[end + 1:])
                rest = head[end + 1:]
                if args is None: out.append(head[i:end + 1]); i = end + 1; continue
                args = [a for a in args if a.strip()]
                # `{name:#}` (anyhow's full error chain) becomes `{name}` filled with format!("{name:#}")
                alt = list(dict.fromkeys(re.findall(r"\{([A-Za-z_][A-Za-z0-9_]*):#\}", body)))
                body = re.sub(r"\{([A-Za-z_][A-Za-z0-9_]*):#\}", r"{\1}", body)
                if re.search(r"\{[^}]*:[^}]*\}", body) or re.search(r"\{\d+\}", body):
                    report.append(("spec", body)); out.append(head[i:end + 1]); i = end + 1; continue
                named = [a for a in args if re.match(r"\s*[A-Za-z_][A-Za-z0-9_]*\s*=[^=]", a)]
                positional = [a for a in args if a not in named]
                used = set(re.findall(r"\{([A-Za-z_][A-Za-z0-9_]*)\}", body)) | {a.split("=")[0].strip() for a in named}
                new_body, extra, k = "", [], 0
                for part in re.split(r"(\{\{|\}\}|\{[^}]*\})", body):
                    if part == "{}":
                        if k >= len(positional): new_body = None; break
                        name = arg_name(positional[k], used); extra.append(f"{name} = {positional[k].strip()}"); new_body += "{" + name + "}"; k += 1
                    else: new_body += part
                if new_body is None or k != len(positional): report.append(("args", body)); out.append(head[i:end + 1]); i = end + 1; continue
                implicit = [n if n not in alt else f'{n} = format!("{{{n}:#}}")' for n in dict.fromkeys(re.findall(r"\{([A-Za-z_][A-Za-z0-9_]*)\}", body)) if n not in {a.split("=")[0].strip() for a in named}]
                all_args = implicit + [a.strip() for a in named] + extra
                # drop the `format!(` already emitted and write tr!
                joined = "".join(out); idx = joined.rstrip().rfind("format!(")
                out = [joined[:idx] + "tr!("]
                out.append('"' + new_body + '"' + ((", " + ", ".join(all_args)) if all_args else "") + ")")
                i = end + 1 + close + 1; count += 1
                continue
            widget = any(before.rstrip().endswith(w) or re.search(re.escape(w) + r"[^()]*,\s*$", before) for w in WIDGET_BEFORE)
            notice = re.search(r"(notice|message)\s*=\s*$", before) is not None
            if not fmt and is_text(body) and (" " in body.strip() or widget or notice) and not any(s in before[-30:] for s in SKIP_BEFORE) and not any(m in before for m in MACROS) and not re.search(r"=>\s*$|==\s*$|!=\s*$|\bcase\b", before):
                out.append(f'tr!("{body}")'); i = end + 1; count += 1; continue
            out.append(head[i:end + 1]); i = end + 1; continue
        out.append(head[i]); i += 1
    result = "".join(out) + tail
    if not dry: open(path, "w", encoding="utf-8").write(result)
    print(f"{path}: wrapped {count}")
    for kind, body in report: print(f"  left ({kind}): {body[:110]}")

if __name__ == "__main__":
    convert(sys.argv[1], "--dry-run" in sys.argv)
