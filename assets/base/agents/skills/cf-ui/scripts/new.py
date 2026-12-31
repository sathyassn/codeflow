#!/usr/bin/env python3
"""Starts a page from a template and points it at the assets.

usage: python3 -I new.py <template> <your-page.html> [--assets <folder>]
       python3 -I new.py --list
Without --assets the page uses the look in this repository, .codeflow/ui/look.
"""
import os, re, sys

if __name__ == '__main__':  # piped output on Windows is cp1252, which has no ✓
    for s in (sys.stdout, sys.stderr):
        s.reconfigure(encoding='utf-8', errors='replace')

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
import look  # noqa: E402


def main(a):
    names = sorted(f for f in os.listdir(os.path.join(ROOT, 'templates')))
    if a[:1] == ['--list']:
        for f in names:
            s = open(os.path.join(ROOT, 'templates', f), encoding='utf8').read()
            m = re.search(r'It answers: (.*)', s)
            print(f'{f.removesuffix(".html"):18}{m.group(1) if m else "What does this command say?"}')
        return 0
    assets = '' if '--assets' in a else look.folder()
    if '--assets' in a:
        i = a.index('--assets')
        assets = a[i + 1]
        a = a[:i] + a[i + 2:]
    if len(a) != 2:
        print(__doc__)
        return 2
    name = next((f for f in (a[0], a[0] + '.html', a[0] + '.txt') if f in names), a[0])
    if name not in names:
        print(f'✕ No template "{a[0]}". There are: ' + ', '.join(f.removesuffix('.html') for f in names))
        return 1
    if os.path.exists(a[1]):
        print(f'✕ {a[1]} exists already. Take another name, nothing was written.')
        return 1
    if not name.endswith('.txt') and not os.path.exists(os.path.join(assets, 'cf-ui.css')):
        print(f'✕ No cf-ui.css in {assets}')
        return 1
    s = open(os.path.join(ROOT, 'templates', name), encoding='utf8').read()
    here = os.path.dirname(os.path.abspath(a[1]))
    os.makedirs(here, exist_ok=True)
    s = s.replace('../assets/', os.path.relpath(os.path.abspath(assets), here).replace(os.sep, '/') + '/')
    open(a[1], 'w', encoding='utf8').write(s)
    print(f'✓ {a[1]}, {len(re.findall(r"{{", s))} slots to fill')
    if not name.endswith('.txt'):
        tool = os.path.join(HERE, 'check.py')
        try:
            tool = os.path.relpath(tool)
        except ValueError:  # on Windows there is no relative path to another drive
            pass
        print(f'Next  python3 -I {tool} {a[1]}')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
