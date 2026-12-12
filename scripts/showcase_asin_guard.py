#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Guard against dead / hardcoded ASINs in the showcase cases.

Why
---
The showcase used to hardcode a single ASIN as "the product" (B0D1XNGKWE). Amazon
ASINs are not stable identities: they get delisted, re-versioned, or start pointing
at a different product. When that happened, every showcase run based on the prompt
failed outright (issue #671).

The fix is a self-healing protocol inside the prompts: resolve the product by name
each run, validate the landing page by title, keep fallback candidates, and degrade
to an explicit ``not_listed`` / ``expired`` state instead of writing empty prices.

This script keeps that protocol from silently regressing: it fails when a case
hardcodes an ASIN without any resolution / validation / fallback wording, or when a
blocklisted dead ASIN reappears, or when the .md and .json copies drift apart.

Usage
-----
    python3 scripts/showcase_asin_guard.py
    python3 scripts/showcase_asin_guard.py --static-dir <dir> [--json]

Exit codes: 0 = clean, 1 = violations, 2 = files unreadable.
"""

import argparse
import io
import json
import os
import re
import sys

ASIN_RE = re.compile(r"\bB0[A-Z0-9]{8}\b")

# ASINs proven dead (404 / wrong product) — they must never come back.
DEAD_ASINS = {"B0D1XNGKWE": "404 on all four marketplaces, replaced by a resolved ASIN (issue #671)"}

# A case that names an ASIN must carry at least one of these markers.
MARKERS = (
    "Page Not Found",      # dead-ASIN detection
    "/dp/<ASIN>",          # placeholder, not a hardcoded id
    "resolved_asin",       # resolution recorded in the output
    "兜底", "候选", "解析", "校验", "失效", "过期",
    "fallback", "candidate", "resolve", "resolve", "expired", "not_listed",
)


def load(static_dir):
    json_path = os.path.join(static_dir, "showcase-cases.json")
    md_path = os.path.join(static_dir, "showcase-cases.md")
    with io.open(json_path, encoding="utf-8") as fh:
        data = json.load(fh)
    with io.open(md_path, encoding="utf-8") as fh:
        md = fh.read()
    return data, md


def iter_prompts(node, path="", lang=None):
    """Yield (path, lang, text) for every localized prompt string."""
    if isinstance(node, dict):
        for key, value in node.items():
            if key == "prompt" and isinstance(value, dict):
                for lg, text in value.items():
                    if isinstance(text, str):
                        yield path + "/prompt", lg, text
            else:
                for item in iter_prompts(value, path + "/" + str(key), lang):
                    yield item
    elif isinstance(node, list):
        for idx, value in enumerate(node):
            for item in iter_prompts(value, "%s[%d]" % (path, idx), lang):
                yield item


def check(static_dir):
    data, md = load(static_dir)
    violations = []
    seen = set()

    for path, lang, text in iter_prompts(data):
        asins = set(ASIN_RE.findall(text))
        if not asins:
            continue
        seen.update(asins)
        for asin in sorted(asins):
            if asin in DEAD_ASINS:
                violations.append({
                    "rule": "dead-asin",
                    "path": "%s/%s" % (path, lang),
                    "asin": asin,
                    "detail": DEAD_ASINS[asin],
                })
        if not any(marker in text for marker in MARKERS):
            violations.append({
                "rule": "hardcoded-without-protocol",
                "path": "%s/%s" % (path, lang),
                "asin": sorted(asins),
                "detail": "prompt names an ASIN but has no resolution / validation / fallback wording",
            })
        # the .md showcase must carry the same zh prompt, or the two docs drift
        if lang == "zh" and text.strip() not in md:
            violations.append({
                "rule": "md-json-drift",
                "path": "%s/%s" % (path, lang),
                "asin": sorted(asins),
                "detail": "zh prompt missing from showcase-cases.md (verbatim match)",
            })

    for asin in sorted(DEAD_ASINS):
        if ASIN_RE.findall(md) and asin in md:
            violations.append({"rule": "dead-asin", "path": "showcase-cases.md", "asin": asin,
                               "detail": DEAD_ASINS[asin]})

    return {
        "static_dir": static_dir,
        "asins_referenced": sorted(seen),
        "violations": violations,
        "ok": not violations,
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description="Guard against dead/hardcoded ASINs in the showcase cases")
    ap.add_argument("--static-dir", default=os.path.join(
        "browser4-rest", "src", "main", "resources", "static"))
    ap.add_argument("--json", action="store_true", help="machine-readable report")
    args = ap.parse_args(argv)

    try:
        report = check(args.static_dir)
    except (IOError, OSError, ValueError) as exc:
        print("cannot read showcase files under %s: %s" % (args.static_dir, exc), file=sys.stderr)
        return 2

    if args.json:
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        print("showcase ASIN guard — %s" % args.static_dir)
        print("  ASINs referenced: %s" % (", ".join(report["asins_referenced"]) or "(none)"))
        if report["ok"]:
            print("  OK — every ASIN-carrying prompt resolves/validates the product, no dead ASIN, "
                  "md and json agree")
        for v in report["violations"]:
            print("  FAIL [%s] %s: %s" % (v["rule"], v["path"], v["detail"]))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
