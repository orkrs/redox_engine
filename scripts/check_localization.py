#!/usr/bin/env python3
"""Localization dictionary gate (F11-04).

Discovers the in-repo dictionaries (every ``localization()`` owner under
``crates/redox_core/examples/`` — flat demo files and per-demo `ui.rs`), parses their ``EN``/``RU``-style
``key = value`` tables exactly like ``redox_ui::game::Localization`` does, and
fails when:

* a plain (non-plural) key exists in one language but not another;
* a plural family (``key.one`` / ``key.few`` / ``key.many`` / ``key.other``)
  exists in one language but not another, or lacks the categories its
  language family requires (en-style: one+other; ru/uk/be-style:
  one+few+many);
* the ``{placeholder}`` set of a shared key differs between languages
  (a translator dropped ``{t}`` and the UI would show it literally).

Exit 0 = all dictionaries consistent, 1 = violations, 2 = discovery/parse
errors. Optional file arguments restrict the check to those owner files.
CI runs this with no arguments (see .github/workflows/ci.yml).
"""

import glob
import re
import sys
from pathlib import Path

PLURAL_SUFFIXES = ("one", "few", "many", "other")
THREE_FORM_BASES = {"ru", "uk", "be"}


def parse_table(text, source):
    """Parse one dictionary literal the way Localization::add_language does."""
    entries = {}
    errors = []
    for number, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if "=" not in line:
            errors.append(f"{source}:{number}: expected `key = value`: {line!r}")
            continue
        key, value = line.split("=", 1)
        key = key.strip()
        if not key:
            errors.append(f"{source}:{number}: empty key")
            continue
        entries[key] = value.strip().replace("\\n", "\n")
    return entries, errors


def string_literal(source_text, const_name):
    """Return the body of `const NAME: &str = "...";` (multiline aware)."""
    match = re.search(
        r"const\s+" + re.escape(const_name) + r"\s*:\s*&str\s*=\s*\"(.*?)\";",
        source_text,
        re.DOTALL,
    )
    if not match:
        return None
    body = match.group(1)
    if body.startswith("\\\n"):  # Rust line continuation eats the first newline
        body = body[2:]
    return body.replace('\\"', '"').replace("\\\\", "\\")


def discover_owners(paths):
    """Yield (file, {language: (entries, errors)}) for each dictionary owner."""
    owners = []
    errors = []
    for path in paths:
        text = path.read_text(encoding="utf-8")
        pairs = re.findall(r'add_language\("([^"]+)",\s*([A-Z_][A-Z0-9_]*)\)', text)
        if not pairs:
            continue
        tables = {}
        for language, const_name in pairs:
            body = string_literal(text, const_name)
            if body is None:
                errors.append(f"{path}: const {const_name} not found")
                continue
            tables[language] = parse_table(body, f"{path}:{const_name}")
        if tables:
            owners.append((path, tables))
    return owners, errors


def split_family(key):
    """(base, category) for plural variant keys, else None."""
    for suffix in PLURAL_SUFFIXES:
        marker = "." + suffix
        if key.endswith(marker) and len(key) > len(marker):
            return key[: -len(marker)], suffix
    return None


def required_categories(language):
    base = language.split("-", 1)[0]
    if base in THREE_FORM_BASES:
        return {"one", "few", "many"}
    return {"one", "other"}


def placeholders(value):
    return set(re.findall(r"\{([^{}]+)\}", value))


def check_owner(path, tables):
    problems = []
    languages = sorted(tables)
    reference = "en" if "en" in tables else languages[0]

    def analyse(language):
        entries, _ = tables[language]
        plain = set()
        families = {}
        for key in entries:
            split = split_family(key)
            if split is None:
                plain.add(key)
            else:
                base, category = split
                families.setdefault(base, set()).add(category)
        return entries, plain, families

    ref_entries, ref_plain, ref_families = analyse(reference)
    for language in languages:
        entries, plain, families = analyse(language)
        for key in sorted(ref_plain - plain):
            problems.append(f"{path.name}: key {key!r} missing in {language}")
        for key in sorted(plain - ref_plain):
            problems.append(
                f"{path.name}: key {key!r} in {language} but not in {reference}"
            )
        for base in sorted(set(ref_families) - set(families)):
            problems.append(
                f"{path.name}: plural family {base!r} missing in {language}"
            )
        for base in sorted(set(families) - set(ref_families)):
            problems.append(
                f"{path.name}: plural family {base!r} in {language} but not in {reference}"
            )
        for base, categories in sorted(families.items()):
            missing = required_categories(language) - categories
            if missing:
                problems.append(
                    f"{path.name}: plural {base!r} in {language} lacks "
                    f"{sorted(missing)} (has {sorted(categories)})"
                )
        if language != reference:
            for key in sorted(set(ref_entries) & set(entries)):
                want = placeholders(ref_entries[key])
                have = placeholders(entries[key])
                if want != have:
                    problems.append(
                        f"{path.name}: {key!r} placeholders differ: "
                        f"{reference} has {sorted(want)}, {language} has {sorted(have)}"
                    )
    return problems


def main(argv):
    if len(argv) > 1:
        paths = [Path(arg) for arg in argv[1:]]
    else:
        paths = sorted(
            {Path(p) for p in glob.glob("crates/redox_core/examples/*/ui.rs")}
            | {Path(p) for p in glob.glob("crates/redox_core/examples/*.rs")}
        )
    owners, errors = discover_owners(paths)
    if not owners:
        errors.append("no localization dictionary owners discovered")
    problems = []
    for path, tables in owners:
        for _language, (_entries, parse_errors) in tables.items():
            errors.extend(parse_errors)
        problems.extend(check_owner(path, tables))
    for line in sorted(errors):
        print(f"ERROR {line}")
    for line in sorted(problems):
        print(f"FAIL {line}")
    if errors:
        return 2
    if problems:
        return 1
    summary = ", ".join(
        f"{path.parent.name}({','.join(sorted(tables))})" for path, tables in owners
    )
    print(f"localization ok: {summary}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
