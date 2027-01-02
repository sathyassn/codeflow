#!/usr/bin/env python3
"""Turns theme files into CSS, and refuses a theme that is hard to read.

usage: python3 -I theme_css.py <theme.json> [more.json] [--out theme.css]
A theme file holds only what it changes. Everything else comes from .codeflow/ui/look/themes/clear.json.
"""
import json, os, re, sys

if __name__ == '__main__':  # piped output on Windows is cp1252, which has no ✓
    for s in (sys.stdout, sys.stderr):
        s.reconfigure(encoding='utf-8', errors='replace')

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
import look  # noqa: E402
BASE = os.path.join(look.folder(), 'themes', 'clear.json')
# These roles are the raw values of a theme. depth.css derives the final --cf- roles from them.
RAW = {'canvas', 'surface-subtle', 'surface', 'surface-raised', 'surface-overlay', 'text-muted', 'accent-ink', 'positive', 'warning', 'danger', 'info', 'press', 'border', 'border-strong', 'border-control', 'shadow', 'shadow-sheet', 'shadow-tile', 'shadow-pop', 'scrim', 'fig-ground', 'fig-rule'}
# text or line, ground, lowest contrast
PAIRS = [('text', 'canvas', 7), ('text', 'surface', 7), ('text', 'surface-raised', 7), ('text', 'surface-subtle', 7),
         ('text-muted', 'canvas', 4.5), ('text-muted', 'surface', 4.5), ('text-muted', 'surface-raised', 4.5),
         ('accent-ink', 'canvas', 4.5), ('accent-ink', 'surface-raised', 4.5), ('on-accent', 'accent', 4.5),
         ('positive', 'surface-raised', 4.5), ('warning', 'surface-raised', 4.5), ('danger', 'surface-raised', 4.5), ('info', 'surface-raised', 4.5),
         ('positive', 'positive-soft', 4.5), ('warning', 'warning-soft', 4.5), ('danger', 'danger-soft', 4.5), ('info', 'info-soft', 4.5),
         ('border-control', 'surface-raised', 3), ('focus', 'canvas', 3), ('focus', 'surface-raised', 3)]
HUES = {'danger': (330, 45), 'warning': (15, 70), 'positive': (80, 185), 'info': (185, 260)}


def rgb(v):
    m = re.fullmatch(r'#([0-9a-fA-F]{6})', str(v).strip())
    return tuple(int(m.group(1)[i:i + 2], 16) / 255 for i in (0, 2, 4)) if m else None


def lum(c):
    f = [x / 12.92 if x <= .04045 else ((x + .055) / 1.055) ** 2.4 for x in c]
    return .2126 * f[0] + .7152 * f[1] + .0722 * f[2]


def contrast(a, b):
    x, y = sorted((lum(a), lum(b)), reverse=True)
    return (x + .05) / (y + .05)


def hue(c):
    hi, lo = max(c), min(c)
    if hi - lo < .02:
        return None
    r, g, b = c
    d = hi - lo
    return 60 * (((g - b) / d) % 6 if hi == r else (b - r) / d + 2 if hi == g else (r - g) / d + 4)


def faults(roles, where):
    """roles: name without prefix -> value. Returns sentences."""
    out = []
    for a, b, low in PAIRS:
        x, y = rgb(roles.get(a, '')), rgb(roles.get(b, ''))
        if not x or not y:
            out.append(f'{where}: {a if not x else b} is missing or is not a colour like #1c5bd0')
        elif contrast(x, y) < low:
            out.append(f'{where}: {a} on {b} has contrast {contrast(x, y):.1f}, it needs {low}')
    for k, (lo, hi) in HUES.items():
        c = rgb(roles.get(k, ''))
        h = hue(c) if c else None
        if c and (h is None or not (lo <= h <= hi if lo < hi else h >= lo or h <= hi)):
            out.append(f'{where}: {k} must stay {dict(danger="red", warning="amber", positive="green", info="blue")[k]}')
    return list(dict.fromkeys(out))


def load(path):
    base, own = json.load(open(BASE, encoding='utf8')), json.load(open(path, encoding='utf8'))
    bad = [f'{path}: "{k}" is missing' for k in ('key', 'name') if not own.get(k)]
    if own.get('key') and not re.fullmatch(r'[a-z][a-z0-9-]*', own['key']):
        bad.append(f'{path}: key may hold small letters, digits and "-" only')
    t = {'key': own.get('key'), 'name': own.get('name')}
    for part in ('typefaces', 'corners', 'light', 'dark'):
        extra = set(own.get(part, {})) - set(base[part])
        if extra:
            bad.append(f'{path}: {part} has names nobody reads: {", ".join(sorted(extra))}')
        t[part] = {**base[part], **own.get(part, {})}
        for k, v in t[part].items():
            if re.search(r'[;{}<>\\]|/\*|url\(|expression', str(v)):
                bad.append(f'{path}: {part}.{k} holds a sign that is not allowed')
    if len({'light', 'dark'} & set(own)) == 1:
        bad.append(f'{path}: change light and dark together, one alone was never looked at')
    if not bad:
        bad += faults(t['light'], f'{path}, light') + faults(t['dark'], f'{path}, dark')
    return t, bad


def css(t):
    face = ';'.join(f'--cf-{k}:{v}' for k, v in t['typefaces'].items())
    rad = ';'.join(f'--cf-radius-{k}:{v}px' for k, v in t['corners'].items()) + f';--cf-radius-chip:{t["corners"]["pill"]}px'
    return ''.join('[data-cf-look="%s"][data-cf-theme="%s"]{%s;%s;%s;color-scheme:%s}\n' % (
        t['key'], m, face, rad, ';'.join(f'--{"r" if k in RAW else "cf"}-{k}:{v}' for k, v in t[m].items()), m) for m in ('light', 'dark'))


def main(argv):
    out = None
    if '--out' in argv:
        i = argv.index('--out')
        out = argv[i + 1]
        argv = argv[:i] + argv[i + 2:]
    if not argv or argv[0] in ('-h', '--help'):
        print(__doc__)
        return 2
    bad, text = [], '/* Made by theme_css.py. Change the theme file, not this one. */\n'
    for p in argv:
        t, b = load(p)
        bad += b
        if not b:
            text += css(t)
    if bad:
        print('\n'.join('✕ ' + b for b in bad))
        print(f'\n{len(bad)} faults. No CSS was written.')
        return 1
    if out:
        open(out, 'w', encoding='utf8').write(text)
        print(f'✓ {len(argv)} themes, {out}')
    else:
        sys.stdout.write(text)
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
