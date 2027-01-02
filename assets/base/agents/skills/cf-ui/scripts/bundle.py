#!/usr/bin/env python3
"""Puts a page and everything it uses into one file that opens anywhere, without a network.

usage: python3 -I bundle.py <page.html> <out.html> [--look <folder>]
It takes files from the folder of the page and from the look in this repository. A page with another copy of the look needs --look.
"""
import base64, html, os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
import look  # noqa: E402

if __name__ == '__main__':  # piped output on Windows is cp1252, which has no ✓
    for s in (sys.stdout, sys.stderr):
        s.reconfigure(encoding='utf-8', errors='replace')

TYPES = {'.svg': 'image/svg+xml', '.png': 'image/png', '.jpg': 'image/jpeg', '.jpeg': 'image/jpeg', '.webp': 'image/webp', '.gif': 'image/gif', '.woff2': 'font/woff2'}


def own_look():
    return look.folder()


def read(p, roots=None):
    return open(inside(p, roots) if roots else p, encoding='utf8').read()


def inside(p, roots):
    """The real place of a file, after every link. It must lie in one of the folders."""
    real = os.path.realpath(p)
    if not any(os.path.normcase(real).startswith(os.path.join(os.path.normcase(os.path.realpath(r)), '')) for r in roots):
        raise SystemExit(f'✕ {p} is, or is a link to, a file outside the folder of the page and the folder of the look, so no file was written')
    return real


def data(p, roots):
    ext = os.path.splitext(p)[1].lower()
    if ext not in TYPES:
        raise SystemExit(f'✕ Do not know how to put {p} into the page')
    return f'data:{TYPES[ext]};base64,' + base64.b64encode(open(inside(p, roots), 'rb').read()).decode()


def sheet(p, skip=(), roots=None):
    """The css of a file with its imports and pictures inside."""
    d = os.path.dirname(p)
    roots = roots or [d]
    s = read(p, roots)
    s = re.sub(r'@import\s+"([^"]+)";\n?', lambda m: '' if m.group(1) in skip else sheet(os.path.join(d, m.group(1)), (), roots), s)
    return re.sub(r'url\((["\']?)(?!data:|#|["\'])([^"\')]+)\1\)', lambda m: f'url("{data(os.path.join(d, m.group(2)), roots)}")', s)


def icons(folder, page, roots):
    """Only the icons and marks this page and the two scripts use."""
    js = read(os.path.join(folder, 'settings.js'), roots) + read(os.path.join(folder, 'cf-ui.js'), roots)
    used = set(re.findall(r'data-(?:icon|mark)="([a-z0-9-]+)"', page)) | set(re.findall(r"icon\s*=\s*'([a-z0-9-]+)'", js)) | set(re.findall(r"'([a-z0-9]+(?:-[a-z0-9]+)*)'", js))
    return ''.join(l + '\n' for l in read(os.path.join(folder, 'icons.css'), roots).splitlines() if (m := re.search(r'data-(?:icon|mark)="([^"]+)"', l)) and m.group(1) in used)


def bundle(path, look_at=None):
    s, d = read(path), os.path.dirname(os.path.abspath(path))
    at = lambda u: os.path.normpath(os.path.join(d, html.unescape(u).split('?')[0].split('#')[0]))

    def link(m):
        tag = m.group(0)
        u = re.search(r'href="([^"]+)"', tag)
        if not u or u.group(1).startswith(('data:', '#')):
            return tag
        p = at(u.group(1))
        if 'stylesheet' in tag:
            if os.path.basename(p) == 'cf-ui.css':
                f = os.path.dirname(p)
                return f'<style data-cf-ui="sheet">\n{sheet(p, ("icons.css",), roots)}</style>\n<style data-cf-ui="icons">\n{icons(f, s, roots)}</style>'
            own = sheet(p, (), roots)
            return f'<style{" data-cf-ui=" + chr(34) + "theme" + chr(34) if "Made by theme_css.py" in own else ""}>\n{own}</style>'
        return tag.replace(u.group(1), data(p, roots)) if 'icon' in tag else tag

    def script(m):
        n = os.path.basename(m.group(1)).removesuffix('.js')
        code = read(at(m.group(1)), roots).replace('</script', '<\\/script')
        # defer has no effect on an inline script, so a deferred one moves to the end of the page
        if ' defer' in m.group(0):
            late.append(f'<script data-cf-ui="{n}">\n{code}</script>\n')
            return ''
        return f'<script data-cf-ui="{n}">\n{code}</script>'

    # what the page itself names never widens this
    roots = [d, look_at or own_look()]
    late = []
    s = re.sub(r'<link\b[^>]*>', link, s)
    s = re.sub(r'<script\b[^>]*\bsrc="([^"]+)"[^>]*>\s*</script>\n?', script, s)
    s = re.sub(r'(<img\b[^>]*\bsrc=")(?!data:)([^"]+)"', lambda m: m.group(1) + data(at(m.group(2)), roots) + '"', s)
    return s.replace('</body>', ''.join(late) + '</body>')


def main(a):
    look_at = None
    if len(a) == 4 and a[2] == '--look':
        a, look_at = a[:2], a[3]
    if len(a) != 2 or a[0].startswith('-'):
        print(__doc__)
        return 2
    if re.search(r'(?:src|href)="(?:https?:)?//', re.sub(r'<a\b[^>]*>', '', read(a[0]))):
        print('✕ The page loads something from outside. Run check.py first.')
        return 1
    out = bundle(a[0], look_at)
    open(a[1], 'w', encoding='utf8').write(out)
    print(f'✓ {a[1]}, {len(out.encode()) // 1024} kB, one file\nNext  open it once and look at it')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
