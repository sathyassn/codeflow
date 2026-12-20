#!/usr/bin/env python3
"""Validator for Design Systems v7.2 (item 2274).

It proves four things from the files beside it, with the Python standard
library only:

  1. Contrast. Every ink and ground pair of every look meets its floor
     (WCAG 2.x contrast ratio: text 4.5 to 1, marks and large text 3 to 1),
     in light and in dark, for the default look and the four optional themes.
  2. Brand distance. The darkest green of the default look is clear of the
     five product brand colours (OKLab distance at or above the floor), and
     every default-look value that still sits inside the band is declared.
  3. Theme contract. A theme file (a consuming project's theme or a fleet
     theme) sets only the tokens the contract allows, sets the same roles in
     light and in dark, leaves the fixed tokens alone, and still meets every
     contrast floor once it is laid over the default look.
  4. Page. When index.html is present: its token values match the token
     file, the one settings gear holds width, theme and zoom, the opening
     spacing rule is the version 7.2 one, the fixed tokens match the
     contract, and VERSION.json records the page's SHA-256.

Usage:
  python3 validate_theme_and_contrast.py
  python3 validate_theme_and_contrast.py --theme my-theme.json
  python3 validate_theme_and_contrast.py --json report.json

Exit status 0 means every check passed. Any failure exits 1.
"""
import argparse
import hashlib
import json
import math
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
HEX = re.compile(r"^#[0-9a-f]{6}$")
GENERIC_FAMILIES = ("serif", "sans-serif", "monospace", "system-ui", "ui-serif", "ui-sans-serif", "ui-monospace")
EXPECTED_CONTRACT = "theme-contract-v7.2.json"
UNSAFE_CSS_HTML_DELIMITERS = ("/*", "*/", ";", "{", "}", "<", ">", "\r", "\n", "\0", "\\")


def has_unsafe_delimiter(value):
    return any(token in value for token in UNSAFE_CSS_HTML_DELIMITERS)


# ---------------------------------------------------------------- colour maths
def hex_rgb(h):
    h = h.lstrip("#")
    return tuple(int(h[i:i + 2], 16) for i in (0, 2, 4))


def rgb_hex(rgb):
    return "#%02x%02x%02x" % tuple(max(0, min(255, int(math.floor(c + 0.5)))) for c in rgb)


def _linear(c):
    c = c / 255.0
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def luminance(h):
    r, g, b = (_linear(c) for c in hex_rgb(h))
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def contrast(a, b):
    """WCAG 2.x contrast ratio of two sRGB colours."""
    la, lb = luminance(a), luminance(b)
    if la < lb:
        la, lb = lb, la
    return (la + 0.05) / (lb + 0.05)


def oklab(h):
    r, g, b = (_linear(c) for c in hex_rgb(h))
    l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b) ** (1 / 3)
    m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b) ** (1 / 3)
    s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b) ** (1 / 3)
    return (
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    )


def oklch(h):
    L, a, b = oklab(h)
    return L, math.hypot(a, b), math.degrees(math.atan2(b, a)) % 360


def d_oklab(x, y):
    return math.dist(oklab(x), oklab(y))


def d_rgb(x, y):
    return math.dist(hex_rgb(x), hex_rgb(y))


def cielab(h):
    r, g, b = (_linear(c) for c in hex_rgb(h))
    x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047
    y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b
    z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883

    def f(t):
        return t ** (1 / 3) if t > 216 / 24389 else (24389 / 27 * t + 16) / 116

    fx, fy, fz = f(x), f(y), f(z)
    return 116 * fy - 16, 500 * (fx - fy), 200 * (fy - fz)


def ciede2000(h1, h2):
    """CIEDE2000 colour difference (Delta E 00) of two sRGB colours, D65."""
    L1, a1, b1 = cielab(h1)
    L2, a2, b2 = cielab(h2)
    C1, C2 = math.hypot(a1, b1), math.hypot(a2, b2)
    Cb = (C1 + C2) / 2
    G = 0.5 * (1 - math.sqrt(Cb ** 7 / (Cb ** 7 + 25 ** 7)))
    a1p, a2p = (1 + G) * a1, (1 + G) * a2
    C1p, C2p = math.hypot(a1p, b1), math.hypot(a2p, b2)
    h1p = math.degrees(math.atan2(b1, a1p)) % 360 if C1p else 0.0
    h2p = math.degrees(math.atan2(b2, a2p)) % 360 if C2p else 0.0
    dLp, dCp = L2 - L1, C2p - C1p
    if C1p * C2p == 0:
        dhp = 0.0
    elif abs(h2p - h1p) <= 180:
        dhp = h2p - h1p
    elif h2p - h1p > 180:
        dhp = h2p - h1p - 360
    else:
        dhp = h2p - h1p + 360
    dHp = 2 * math.sqrt(C1p * C2p) * math.sin(math.radians(dhp / 2))
    Lbp, Cbp = (L1 + L2) / 2, (C1p + C2p) / 2
    if C1p * C2p == 0:
        hbp = h1p + h2p
    elif abs(h1p - h2p) <= 180:
        hbp = (h1p + h2p) / 2
    elif h1p + h2p < 360:
        hbp = (h1p + h2p + 360) / 2
    else:
        hbp = (h1p + h2p - 360) / 2
    T = (1 - 0.17 * math.cos(math.radians(hbp - 30)) + 0.24 * math.cos(math.radians(2 * hbp))
         + 0.32 * math.cos(math.radians(3 * hbp + 6)) - 0.20 * math.cos(math.radians(4 * hbp - 63)))
    dth = 30 * math.exp(-(((hbp - 275) / 25) ** 2))
    Rc = 2 * math.sqrt(Cbp ** 7 / (Cbp ** 7 + 25 ** 7))
    Sl = 1 + 0.015 * (Lbp - 50) ** 2 / math.sqrt(20 + (Lbp - 50) ** 2)
    Sc = 1 + 0.045 * Cbp
    Sh = 1 + 0.015 * Cbp * T
    Rt = -math.sin(math.radians(2 * dth)) * Rc
    return math.sqrt((dLp / Sl) ** 2 + (dCp / Sc) ** 2 + (dHp / Sh) ** 2 + Rt * (dCp / Sc) * (dHp / Sh))


def mix_srgb(a, p, b):
    """color-mix(in srgb, a p, b): channel-wise mix of the encoded values."""
    return rgb_hex(tuple(p * x + (1 - p) * y for x, y in zip(hex_rgb(a), hex_rgb(b))))


# ---------------------------------------------------------------- reporting
class Report:
    def __init__(self):
        self.sections = []
        self.failures = []
        self.data = {}

    def section(self, title):
        self.sections.append((title, []))

    def line(self, text=""):
        self.sections[-1][1].append(text)

    def check(self, ok, text):
        self.sections[-1][1].append(("PASS  " if ok else "FAIL  ") + text)
        if not ok:
            self.failures.append("%s: %s" % (self.sections[-1][0], text))
        return ok

    def render(self):
        out = []
        for title, lines in self.sections:
            out.append("")
            out.append(title)
            out.append("-" * len(title))
            out.extend(lines)
        return "\n".join(out)


def load(path):
    with open(path, encoding="utf-8") as fh:
        return json.load(fh)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for block in iter(lambda: fh.read(1 << 16), b""):
            h.update(block)
    return h.hexdigest()


# ---------------------------------------------------------------- contrast
def with_derived(values, derived):
    """Add the values a look derives from its roles, such as the chip washes."""
    out = dict(values)
    for name, spec in derived.items():
        ink, share, ground = spec["mix"]
        out[name] = mix_srgb(out[ink], share, out[ground])
    return out


def run_pairs(values, pairs):
    """Return (checked, fails, lowest_by_kind). A pair fails when its unrounded ratio is below its floor."""
    fails, lowest = [], {}
    for ink, ground, floor, kind in pairs:
        ratio = contrast(values[ink], values[ground])
        group = "text" if kind == "text" else "mark"
        if group not in lowest or ratio < lowest[group][0]:
            lowest[group] = (ratio, ink, ground)
        if ratio < floor:
            fails.append((ratio, ink, ground, floor, kind))
    return len(pairs), fails, lowest


def check_contrast(rep, tokens):
    c = tokens["contract"]
    pairs, added, derived = c["pairs"], c["added_pairs"], c["derived"]
    rep.section("1. Contrast: every pair of every look")
    rep.line("Floors: text %.1f to 1, marks %.1f to 1, large text %.1f to 1 (WCAG 2.x contrast ratio)."
             % (c["floors"]["text"], c["floors"]["mark"], c["floors"]["large text"]))
    total = total_fail = 0
    data = {"looks": {}}

    base_n = base_f = add_n = add_f = 0
    low = {}
    for mode in ("light", "dark"):
        values = with_derived(tokens["default_look"][mode], derived)
        n1, f1, l1 = run_pairs(values, pairs)
        n2, f2, l2 = run_pairs(values, added)
        base_n, base_f, add_n, add_f = base_n + n1, base_f + len(f1), add_n + n2, add_f + len(f2)
        for src in (l1, l2):
            for k, v in src.items():
                if k not in low or v[0] < low[k][0]:
                    low[k] = v + (mode,)
        for ratio, ink, ground, floor, kind in f1 + f2:
            rep.line("      below floor: %s on %s, %s, %.2f to 1 (floor %.1f, %s)" % (ink, ground, mode, ratio, floor, kind))
    rep.check(base_f == 0, "Default look, the %d contract pairs in light and dark: %d of %d below floor" % (len(pairs), base_f, base_n))
    rep.check(add_f == 0, "Default look, the %d added pairs (chip washes, code string ink) in light and dark: %d of %d below floor"
              % (len(added), add_f, add_n))
    rep.line("      lowest text pair: %s on %s, %s, %.2f to 1" % (low["text"][1], low["text"][2], low["text"][3], low["text"][0]))
    rep.line("      lowest mark pair: %s on %s, %s, %.2f to 1" % (low["mark"][1], low["mark"][2], low["mark"][3], low["mark"][0]))
    data["looks"]["default"] = {
        "contract_checks": base_n, "contract_fails": base_f, "added_checks": add_n, "added_fails": add_f,
        "lowest_text": [round(low["text"][0], 2), low["text"][1], low["text"][2], low["text"][3]],
        "lowest_mark": [round(low["mark"][0], 2), low["mark"][1], low["mark"][2], low["mark"][3]],
    }
    total += base_n + add_n
    total_fail += base_f + add_f

    opt_n = opt_f = 0
    for name, look in tokens["optional_themes"]["resolved"].items():
        n = f = 0
        low = {}
        for warmth, modes in look.items():
            for mode, values in modes.items():
                n1, f1, l1 = run_pairs(values, pairs)
                n, f = n + n1, f + len(f1)
                for k, v in l1.items():
                    if k not in low or v[0] < low[k][0]:
                        low[k] = v + (warmth + " " + mode,)
                for ratio, ink, ground, floor, kind in f1:
                    rep.line("      below floor: %s on %s, %s %s, %.2f to 1 (floor %.1f)" % (ink, ground, warmth, mode, ratio, floor))
        rep.check(f == 0, "%s, %d pairs in each of %d ground sets: %d of %d below floor (lowest text %.2f, lowest mark %.2f)"
                  % (tokens["optional_themes"]["names"][name], len(pairs), n // len(pairs), f, n, low["text"][0], low["mark"][0]))
        data["looks"][name] = {
            "checks": n, "fails": f,
            "lowest_text": [round(low["text"][0], 2), low["text"][1], low["text"][2], low["text"][3]],
            "lowest_mark": [round(low["mark"][0], 2), low["mark"][1], low["mark"][2], low["mark"][3]],
        }
        opt_n, opt_f = opt_n + n, opt_f + f
    total += opt_n
    total_fail += opt_f
    rep.check(total_fail == 0, "ALL LOOKS: %d of %d contrast checks below floor" % (total_fail, total))
    data.update({"default_contract": [base_f, base_n], "default_added": [add_f, add_n], "optional": [opt_f, opt_n], "all": [total_fail, total]})
    rep.data["contrast"] = data


# ---------------------------------------------------------------- brand
def nearest_brand(value, reference):
    name, ref = min(reference.items(), key=lambda kv: d_oklab(value, kv[1]))
    return name, ref, d_oklab(value, ref)


def brand_row(value, reference):
    return {name: {"oklab": round(d_oklab(value, ref), 3), "delta_e_2000": round(ciede2000(value, ref), 1),
                   "rgb": round(d_rgb(value, ref), 1)} for name, ref in reference.items()}


def check_brand(rep, tokens):
    b = tokens["brand_separation"]
    ref, floor, chroma_from = b["reference"], b["floor"], b["chromatic_from"]
    rep.section("2. Brand distance: the darkest green and the product brand colours")
    rep.line("Reference: " + ", ".join("%s %s" % (k, v) for k, v in ref.items()))
    rep.line("Floor: OKLab distance %.3f. Delta E 2000 and RGB distance are reported beside it." % floor)

    # which green of the default look is darkest: hue in the green band, chromatic, lowest lightness
    lo, hi = b["green_hue_band"]
    greens = []
    for mode in ("light", "dark"):
        for role, value in tokens["default_look"][mode].items():
            L, C, H = oklch(value)
            if C >= chroma_from and lo <= H <= hi:
                greens.append((L, role, mode, value))
    darkest = min(greens)
    want = b["darkest_green"]
    rep.check((darkest[1], darkest[2]) == (want["role"], want["mode"]) and darkest[3] == want["value"],
              "The darkest green of the default look is %s, %s: %s (OKLCH lightness %.3f)" % (darkest[1], darkest[2], darkest[3], darkest[0]))

    after, before = want["value"], want["was"]
    data = {"darkest_green": {"role": want["role"], "mode": want["mode"], "before": before, "after": after,
                              "before_distances": brand_row(before, ref), "after_distances": brand_row(after, ref)}}
    rep.line("      %-12s %-8s  before %s: OKLab / dE00 / RGB      after %s: OKLab / dE00 / RGB" % ("brand colour", "", before, after))
    for name, value in ref.items():
        rep.line("      %-12s %-8s  %.3f / %5.1f / %5.1f                  %.3f / %5.1f / %5.1f" % (
            name, value, d_oklab(before, value), ciede2000(before, value), d_rgb(before, value),
            d_oklab(after, value), ciede2000(after, value), d_rgb(after, value)))
    n0, r0, d0 = nearest_brand(before, ref)
    n1, r1, d1 = nearest_brand(after, ref)
    rep.line("      nearest before: %s, OKLab %.3f, dE00 %.1f, RGB %.1f" % (n0, d0, ciede2000(before, r0), d_rgb(before, r0)))
    rep.line("      nearest after:  %s, OKLab %.3f, dE00 %.1f, RGB %.1f" % (n1, d1, ciede2000(after, r1), d_rgb(after, r1)))
    rep.check(d1 >= floor, "Darkest green is clear of every brand colour: nearest %.3f, floor %.3f (was %.3f)" % (d1, floor, d0))
    margin = b["clear_margin"]
    rep.check(d1 >= floor + margin, "Darkest green is clear by a margin: %.3f is at or above %.3f (floor plus %.3f)" % (d1, floor + margin, margin))
    data["darkest_green"].update({"nearest_before": [n0, round(d0, 3), round(ciede2000(before, r0), 1), round(d_rgb(before, r0), 1)],
                                  "nearest_after": [n1, round(d1, 3), round(ciede2000(after, r1), 1), round(d_rgb(after, r1), 1)]})

    # every chromatic value of the default look, and the declared list of those kept inside the band
    inside, rows, seen = [], [], set()
    for mode in ("light", "dark"):
        for role, value in tokens["default_look"][mode].items():
            L, C, H = oklch(value)
            if C < chroma_from or (mode, value) in seen:
                continue
            seen.add((mode, value))
            name, r, d = nearest_brand(value, ref)
            rows.append({"role": role, "mode": mode, "value": value, "nearest": name, "oklab": round(d, 3),
                         "delta_e_2000": round(ciede2000(value, r), 1), "rgb": round(d_rgb(value, r), 1), "inside": d < floor})
            if d < floor:
                inside.append((role, mode, value))
    declared = [(k["role"], k["mode"], k["value"]) for k in b["kept_inside_band"]]
    rep.line("Chromatic values of the default look: %d. Inside the %.3f band: %d." % (len(rows), floor, len(inside)))
    for row in rows:
        if row["inside"]:
            rep.line("      inside the band, declared: %s, %s %s, %.3f from %s (dE00 %.1f, RGB %.1f)"
                     % (row["role"], row["mode"], row["value"], row["oklab"], row["nearest"], row["delta_e_2000"], row["rgb"]))
    rep.check(sorted(inside) == sorted(declared),
              "Every value still inside the band is declared in the token file, and nothing else is (%d declared, %d measured)"
              % (len(declared), len(inside)))
    rep.check(all(r != want["role"] or m != want["mode"] for r, m, _ in inside), "The darkest green is not on the inside-the-band list")
    data["chromatic_values"] = rows
    data["inside_band"] = [list(x) for x in inside]
    rep.data["brand"] = data


# ---------------------------------------------------------------- theme contract
def check_theme(rep, tokens, contract, theme, label):
    rep.section("3. Theme contract: %s" % label)
    may = contract["may_override"]
    roles = may["colour_roles"]["tokens"]
    data = {"name": theme.get("name"), "kind": theme.get("kind")}
    ok_shape = rep.check(theme.get("schema") == contract["theme_file"]["schema"], "Theme file declares schema %s" % contract["theme_file"]["schema"])
    contract_val = theme.get("contract")
    rep.check(
        isinstance(contract_val, str) and contract_val == EXPECTED_CONTRACT,
        "Theme file declares contract %s (got %r)" % (EXPECTED_CONTRACT, contract_val),
    )
    name_val = theme.get("name")
    rep.check(
        isinstance(name_val, str) and bool(name_val.strip()) and not has_unsafe_delimiter(name_val),
        "Theme name is a non-empty string free of CSS/HTML delimiters (got %r)" % (name_val,),
    )
    if "id" in theme:
        id_val = theme.get("id")
        rep.check(
            isinstance(id_val, str) and bool(id_val.strip()) and not has_unsafe_delimiter(id_val),
            "Theme id is a non-empty string free of CSS/HTML delimiters (got %r)" % (id_val,),
        )
    rep.check(theme.get("kind") in contract["scope"]["theme_kinds"], "Theme kind is one of: %s (got %r)"
              % (", ".join(contract["scope"]["theme_kinds"]), theme.get("kind")))
    allowed_top = set(contract["theme_file"]["required"]) | set(contract["theme_file"]["optional"])
    unknown = sorted(set(theme) - allowed_top)
    rep.check(not unknown, "No unknown top-level key (%s)" % (", ".join(unknown) or "none"))
    missing = sorted(k for k in contract["theme_file"]["required"] if k not in theme)
    rep.check(not missing, "Every required key is present (%s missing)" % (", ".join(missing) or "none"))
    if missing or not ok_shape:
        rep.data["theme"] = data
        return

    light, dark = theme["light"], theme["dark"]
    if not isinstance(light, dict) or not isinstance(dark, dict):
        rep.check(False, "Theme light and dark maps must be JSON objects")
        rep.data["theme"] = data
        return
    # parity: the same roles in light and in dark
    only_l, only_d = sorted(set(light) - set(dark)), sorted(set(dark) - set(light))
    rep.check(not only_l and not only_d, "Parity: the same %d roles are set in light and in dark (light only: %s; dark only: %s)"
              % (len(set(light) & set(dark)), ", ".join(only_l) or "none", ", ".join(only_d) or "none"))
    # only overridable colour roles
    bad = sorted(k for k in set(light) | set(dark) if k not in roles)
    rep.check(not bad, "Every colour key is an overridable role (%s)" % (", ".join(bad) or "none outside the list"))
    badhex = sorted("%s.%s" % (m, k) for m, d in (("light", light), ("dark", dark)) for k, v in d.items() if not (isinstance(v, str) and HEX.match(v)))
    rep.check(not badhex, "Every colour value is a six-digit lowercase hex (%s)" % (", ".join(badhex) or "all valid"))
    # typefaces and radii
    faces = theme.get("typefaces", {})
    if not isinstance(faces, dict):
        rep.check(False, "Theme typefaces must be a JSON object")
        faces = {}
    badface = sorted(k for k in faces if k not in may["typefaces"]["tokens"])
    rep.check(not badface, "Typeface keys are within %s (%s)" % (", ".join(may["typefaces"]["tokens"]), ", ".join(badface) or "ok"))
    badface_delims = sorted(
        k for k, v in faces.items()
        if not isinstance(v, str) or not v.strip() or has_unsafe_delimiter(v)
    )
    rep.check(
        not badface_delims,
        "Every typeface value is free of CSS/HTML delimiters (%s)" % (", ".join(badface_delims) or "ok"),
    )
    nogeneric = sorted(
        k for k, v in faces.items()
        if not isinstance(v, str) or str(v).split(",")[-1].strip().strip("\"'") not in GENERIC_FAMILIES
    )
    rep.check(not nogeneric, "Every typeface list ends in a generic family (%s)" % (", ".join(nogeneric) or "ok"))
    radii = theme.get("radii", {})
    if not isinstance(radii, dict):
        rep.check(False, "Theme radii must be a JSON object")
        radii = {}
    badr = sorted(k for k in radii if k not in may["radii"]["tokens"])
    rep.check(not badr, "Radius keys are within %s (%s)" % (", ".join(may["radii"]["tokens"]), ", ".join(badr) or "ok"))
    lo, hi = may["radii"]["min_px"], may["radii"]["max_px"]
    outr = []
    for k, v in radii.items():
        m = re.match(r"^(\d+(?:\.\d+)?)px$", str(v))
        if not m or not lo <= float(m.group(1)) <= hi:
            outr.append("%s=%s" % (k, v))
    rep.check(not outr, "Every radius is %d px to %d px (%s)" % (lo, hi, ", ".join(outr) or "ok"))
    # fixed tokens stay fixed: no fixed token name appears anywhere in the theme file
    fixed_names = set(contract["fixed_token_names"])

    def keys(o):
        if isinstance(o, dict):
            for k, v in o.items():
                yield k
                yield from keys(v)
        elif isinstance(o, list):
            for v in o:
                yield from keys(v)

    touched = sorted(set(keys(theme)) & fixed_names)
    rep.check(not touched, "No fixed token is set: contrast floors, layout geometry, type scale, spacing rhythm (%s)" % (", ".join(touched) or "none touched"))
    if bad or badhex:
        rep.data["theme"] = data
        return

    # the theme laid over the default look must still meet every floor
    c = tokens["contract"]
    n = f = 0
    low = {}
    for mode, over in (("light", light), ("dark", dark)):
        values = dict(tokens["default_look"][mode])
        values.update(over)
        values = with_derived(values, c["derived"])
        for group in (c["pairs"], c["added_pairs"]):
            n1, f1, l1 = run_pairs(values, group)
            n, f = n + n1, f + len(f1)
            for k, v in l1.items():
                if k not in low or v[0] < low[k][0]:
                    low[k] = v + (mode,)
            for ratio, ink, ground, floor, kind in f1:
                rep.line("      below floor: %s on %s, %s, %.2f to 1 (floor %.1f, %s)" % (ink, ground, mode, ratio, floor, kind))
    rep.check(f == 0, "Contrast with the theme applied: %d of %d checks below floor (lowest text %.2f, lowest mark %.2f)"
              % (f, n, low["text"][0], low["mark"][0]))
    data.update({"roles_set": sorted(light), "checks": n, "fails": f,
                 "lowest_text": [round(low["text"][0], 2), low["text"][1], low["text"][2], low["text"][3]],
                 "lowest_mark": [round(low["mark"][0], 2), low["mark"][1], low["mark"][2], low["mark"][3]]})

    # brand distance of the theme's own colours: gated for a fleet theme, reported for a project theme
    b = tokens["brand_separation"]
    close = []
    for mode, over in (("light", light), ("dark", dark)):
        for role, value in over.items():
            if oklch(value)[1] >= b["chromatic_from"]:
                name, r, d = nearest_brand(value, b["reference"])
                if d < b["floor"]:
                    close.append("%s %s %s %.3f from %s" % (role, mode, value, d, name))
    if theme["kind"] == "fleet":
        rep.check(not close, "Fleet theme: each colour it sets is %.3f or more from the product brand colours (%s)" % (b["floor"], "; ".join(close) or "all clear"))
    else:
        rep.line("INFO  Project theme: distance to the product brand colours is reported, not gated (%s)" % ("; ".join(close) or "all %.3f or more" % b["floor"]))
    data["inside_brand_band"] = close
    rep.data["theme"] = data


# ---------------------------------------------------------------- page
def css_block(css, selector):
    m = re.search(re.escape(selector) + r"\{([^}]*)\}", css)
    return m.group(1) if m else None


def css_props(block):
    props = {}
    for part in re.split(r";(?![^(]*\))", block or ""):
        if ":" in part:
            k, v = part.split(":", 1)
            props[k.strip()] = v.strip()
    return props


def check_page(rep, tokens, contract, theme, page_path, version_path):
    rep.section("4. Page: index.html against the token file and the contract")
    with open(page_path, encoding="utf-8") as fh:
        page = fh.read()
    data = {}
    # 4a. token values in the page are the token file's values
    wrong = []
    for mode, prefix in (("light", "--v4l-"), ("dark", "--v4d-")):
        for role, value in tokens["default_look"][mode].items():
            m = re.search(re.escape(prefix + role) + r":(#[0-9a-f]{6})[;}]", page)
            if not m or m.group(1) != value:
                wrong.append("%s%s page %s, tokens %s" % (prefix, role, m.group(1) if m else "missing", value))
    rep.check(not wrong, "Default look: the page's %d role values equal the token file (%s)"
              % (2 * len(tokens["default_look"]["light"]), "; ".join(wrong) or "all equal"))
    wrong = []
    for name, ramps in tokens["optional_themes"]["ramps"].items():
        for ramp, steps in ramps.items():
            for step, value in steps.items():
                key = "--p-%s-%s-%s" % (name, ramp, step)
                m = re.search(re.escape(key) + r":(#[0-9a-f]{6})[;}]", page)
                if not m or m.group(1) != value:
                    wrong.append(key)
    n_ramp = sum(len(s) for r in tokens["optional_themes"]["ramps"].values() for s in r.values())
    rep.check(not wrong, "Optional themes: the page's %d ramp values equal the token file (%s)" % (n_ramp, ", ".join(wrong[:6]) or "all equal"))

    # 4b. one gear holds width, theme and zoom
    s = tokens["added_in_v7"]["settings"]
    rep.check(len(re.findall(r'<button[^>]*\bid="gear"', page)) == 1 and len(re.findall(r'class="gear"', page)) == 1,
              "The header has exactly one settings gear")
    panel = page[page.find('id="settings"'):page.find('class="set-foot"')]
    widths = re.findall(r'data-set-width="([a-z]+)"', panel)
    themes = re.findall(r'data-set-theme="([a-z]+)"', panel)
    looks = re.findall(r'data-set-look="([a-z]+)"', panel)
    zooms = [int(z) for z in re.findall(r'data-set-zoom="(\d+)"', panel)]
    rep.check(widths == s["width"], "The gear holds page width: %s" % ", ".join(widths))
    rep.check(themes == s["theme"], "The gear holds theme: %s" % ", ".join(themes))
    rep.check(looks == s["look"], "The gear holds the default look and the optional themes: %s" % ", ".join(looks))
    rep.check(zooms == s["zoom"], "The gear holds interface zoom: %s percent" % ", ".join(str(z) for z in zooms))
    defaults = re.search(r"var DEFAULTS = \{ theme: '(\w+)', look: '(\w+)', width: '(\w+)', zoom: '(\d+)' \}", page)
    rep.check(bool(defaults) and defaults.groups() == (s["theme_default"], s["look_default"], s["width_default"], str(s["zoom_default"])),
              "Defaults: theme %s, look %s, width %s, zoom %s" % (defaults.groups() if defaults else ("missing",) * 4))
    rep.check(re.search(r"pick\(p\.width \|\| stored\('cf\.width'\), \['centered', 'full'\], 'full'\)", page) is not None
              and '<b id="lab-width">Page width</b><span>Full width is the default</span>' in page,
              "Full width is the default before first paint and is labelled so")

    # 4c. the opening spacing
    h = contract["fixed"]["layout_geometry"]["hero"]
    hero, grid = css_block(page, ".hero"), css_block(page, ".hero-grid")
    rep.check(hero is not None and ("padding-top:" + h["padding-top"]) in hero, "Opening section top padding is %s" % h["padding-top"])
    rep.check(grid is not None and ("align-items:" + h["align-items"]) in grid, "Opening grid aligns its columns to the %s" % h["align-items"])
    rep.check(h["two-columns"] in page and h["figure-two-groups"] in page,
              "Opening lays out in two columns only when it has the room, and the figure sets its groups side by side")
    lo, vw, hi = h["padding-top-px"]
    lo0, vw0, hi0 = h["was-padding-top-px"]
    rows = []
    for w in h["sample_widths_px"]:
        rows.append((w, min(max(lo0, vw0 * w / 100), hi0), min(max(lo, vw * w / 100), hi)))
    rep.line("      top padding by screen width (px), from the rule: " + "; ".join("%d: %.1f to %.1f" % r for r in rows))
    data["hero_padding_px"] = [{"width": r[0], "before": round(r[1], 1), "after": round(r[2], 1)} for r in rows]

    # 4d. the fixed tokens in the page equal the contract
    v4 = css_props(css_block(page, 'html[data-sys="v4"]'))
    wrong = []
    for name, spec in contract["fixed"]["type_scale"]["scale"].items():
        for prop, key in (("fs", "size"), ("lh", "line"), ("fw", "weight"), ("ls", "tracking")):
            got = v4.get("--cf-%s-%s" % (prop, name))
            if got != spec[key]:
                wrong.append("--cf-%s-%s page %s, contract %s" % (prop, name, got, spec[key]))
    rep.check(not wrong, "Type scale: the page's %d values equal the contract (%s)"
              % (4 * len(contract["fixed"]["type_scale"]["scale"]), "; ".join(wrong) or "all equal"))
    root = {}
    for block in re.findall(r":root\{([^}]*)\}", page):
        root.update(css_props(block))
    wrong = []
    for name, value in contract["fixed"]["spacing_rhythm"]["tokens"].items():
        got = v4.get("--cf-" + name, root.get("--cf-" + name))
        if got != value:
            wrong.append("--cf-%s page %s, contract %s" % (name, got, value))
    rep.check(not wrong, "Spacing rhythm: the page's %d values equal the contract (%s)"
              % (len(contract["fixed"]["spacing_rhythm"]["tokens"]), "; ".join(wrong) or "all equal"))
    wrong = []
    for name, value in contract["fixed"]["layout_geometry"]["tokens"].items():
        got = v4.get(name, root.get(name))
        if got != value:
            wrong.append("%s page %s, contract %s" % (name, got, value))
    rep.check(not wrong, "Layout geometry: the page's %d values equal the contract (%s)"
              % (len(contract["fixed"]["layout_geometry"]["tokens"]), "; ".join(wrong) or "all equal"))

    # 4e. the contract section and its scope note
    sec = re.search(r'<section[^>]*id="contract".*?</section>', page, re.S)
    rep.check(sec is not None, "The page has the custom theme contract section")
    text = re.sub(r"<[^>]+>", " ", sec.group(0)) if sec else ""
    named = [x for prod in contract["scope"]["applies_to"] for x in prod["surfaces"]]
    missing = [x for x in named if x not in text]
    rep.check(not missing, "The scope note names %s (%s)" % (", ".join(named), ", ".join(missing) or "all present"))
    rep.check(re.search(r"not\s+(?:cover\s+|for\s+)?<code>cf-design</code>|not\s+(?:cover\s+|for\s+)?cf-design", sec.group(0) if sec else "") is not None,
              "The scope note says the contract is not for cf-design")
    # 4f. the worked example in the page is the example theme file
    if theme is not None:
        wrong = []
        for mode in ("light", "dark"):
            block = css_props(css_block(page, '[data-cf-theme="%s"] .xtheme' % mode))
            for role, value in theme[mode].items():
                if block.get("--cf-" + role) != value:
                    wrong.append("%s %s" % (mode, role))
        rep.check(not wrong, "The worked example on the page uses the example theme file's %d values (%s)"
                  % (len(theme["light"]) + len(theme["dark"]), ", ".join(wrong) or "all equal"))
    # 4g. version record
    title = re.search(r"<title>([^<]*)</title>", page)
    rep.check(title is not None and tokens["version"] in title.group(1), "The page title names %s" % tokens["version"])
    data["page_sha256"] = sha256(page_path)
    if version_path and os.path.exists(version_path):
        ver = load(version_path)
        rep.check(ver.get("page_sha256") == data["page_sha256"], "VERSION.json records this page's SHA-256 (%s)" % data["page_sha256"])
        rep.check(ver.get("version") == tokens["version"] and ver.get("base_version") == "v7.1",
                  "VERSION.json records version %s on base %s" % (ver.get("version"), ver.get("base_version")))
        for key, name in (("tokens_sha256", "tokens-v7.2.json"), ("theme_contract_sha256", "theme-contract-v7.2.json"),
                          ("example_theme_sha256", "example-project-theme.json"), ("validator_sha256", "validate_theme_and_contrast.py")):
            path = os.path.join(os.path.dirname(version_path), name)
            if key in ver and os.path.exists(path):
                rep.check(ver[key] == sha256(path), "VERSION.json records the SHA-256 of %s" % name)
    else:
        rep.line("INFO  VERSION.json is not present; the page hash is %s" % data["page_sha256"])
    rep.data["page"] = data


# ---------------------------------------------------------------- main
def main(argv=None):
    ap = argparse.ArgumentParser(description="Validate Design Systems v7.2 tokens, the theme contract and a theme file.")
    ap.add_argument("--tokens", default=os.path.join(HERE, "tokens-v7.2.json"))
    ap.add_argument("--contract", default=os.path.join(HERE, "theme-contract-v7.2.json"))
    ap.add_argument("--theme", default=os.path.join(HERE, "example-project-theme.json"), help="theme file to validate")
    ap.add_argument("--page", default=os.path.join(HERE, "index.html"), help="page to check; skipped when the file is absent")
    ap.add_argument("--version-file", default=os.path.join(HERE, "VERSION.json"))
    ap.add_argument("--json", dest="json_out", help="also write the measured numbers to this JSON file")
    args = ap.parse_args(argv)

    tokens, contract, theme = load(args.tokens), load(args.contract), load(args.theme)
    rep = Report()
    check_contrast(rep, tokens)
    check_brand(rep, tokens)
    check_theme(rep, tokens, contract, theme, os.path.basename(args.theme))
    is_example = os.path.abspath(args.theme) == os.path.join(HERE, "example-project-theme.json")
    if os.path.exists(args.page):
        check_page(rep, tokens, contract, theme if is_example else None, args.page, args.version_file)
    print("Design Systems %s validation" % tokens["version"])
    print(rep.render())
    c = rep.data["contrast"]
    print("")
    print("Summary")
    print("-------")
    print("Contrast, default look contract pairs: %d of %d below floor" % tuple(c["default_contract"]))
    print("Contrast, default look added pairs:    %d of %d below floor" % tuple(c["default_added"]))
    print("Contrast, optional themes:             %d of %d below floor" % tuple(c["optional"]))
    print("Contrast, all looks:                   %d of %d below floor" % tuple(c["all"]))
    if "checks" in rep.data.get("theme", {}):
        print("Contrast, theme file applied:          %d of %d below floor" % (rep.data["theme"]["fails"], rep.data["theme"]["checks"]))
    g = rep.data["brand"]["darkest_green"]
    print("Darkest green to nearest brand colour: %.3f OKLab before, %.3f after (floor %.3f)"
          % (g["nearest_before"][1], g["nearest_after"][1], tokens["brand_separation"]["floor"]))
    print("RESULT: %s (%d failed checks)" % ("PASS" if not rep.failures else "FAIL", len(rep.failures)))
    for f in rep.failures:
        print("  failed: " + f)
    if args.json_out:
        rep.data["result"] = "PASS" if not rep.failures else "FAIL"
        rep.data["failures"] = rep.failures
        with open(args.json_out, "w", encoding="utf-8") as fh:
            json.dump(rep.data, fh, indent=1)
            fh.write("\n")
    return 0 if not rep.failures else 1


if __name__ == "__main__":
    sys.exit(main())
