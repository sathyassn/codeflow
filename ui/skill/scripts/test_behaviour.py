#!/usr/bin/env python3
"""Proves cf-ui.js and settings.js in a real browser: filters, groups, date blocks, views and answers of the examples,
and that a storage which comes late loses nothing (late.js).

usage: python3 -I test_behaviour.py [--browser <path>] [--no-sandbox] [page.html ...]
Without a page it takes every example that has a list, a view or a question. Any Chromium will do, also one without a window.
Some Linux machines let no browser start without --no-sandbox. Use that word only for pages you made yourself: this script says so when it is needed.
Ends with 0 when all holds, 1 when something does not, 2 when no browser was found: then nothing was tested.
"""
import glob, html, json, os, re, shutil, subprocess, sys, tempfile

if __name__ == '__main__':  # piped output on Windows is cp1252, which has no ✓
    for s in (sys.stdout, sys.stderr):
        s.reconfigure(encoding='utf-8', errors='replace')

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
NAMES = ('chrome-headless-shell', 'chromium', 'chromium-browser', 'google-chrome', 'google-chrome-stable', 'msedge')
LATE = ('fl-home.html', 'fl-repo.html')  # pages with settings and several groups
END = '''<script src="behaviour.js" defer></script><script>addEventListener('load', () => { let l; try { l = cfProof(); } catch (e) { l = [{ ok: false, words: String(e) }]; } const p = document.createElement('pre'); p.id = 'cf-proof'; p.textContent = JSON.stringify(l); document.body.append(p); });</script></body>'''


def main(a):
    browser, free = None, ['--no-sandbox'] if '--no-sandbox' in a else []
    a = [x for x in a if x != '--no-sandbox']
    if '--browser' in a:
        i = a.index('--browser')
        browser = a[i + 1] if i + 1 < len(a) else ''
        a = a[:i] + a[i + 2:]
    browser = browser or next(filter(None, map(shutil.which, NAMES)), None)
    if not browser or not os.path.exists(browser):
        print('No browser found, nothing was tested. Name one with --browser <path>.')
        return 2
    pages = a or [p for p in sorted(glob.glob(os.path.join(ROOT, 'examples', '*.html'))) if re.search('data-cf-(?:filter|view|group|answer)=', open(p, encoding='utf8').read())]
    bad = n = 0
    runs = [(p, os.path.basename(p), lambda s: s.replace('</body>', END)) for p in pages]
    for p in [] if a else [os.path.join(ROOT, 'examples', x) for x in LATE]:
        tags = re.findall(r'<details class="cfc-fold"[^>]*>', open(p, encoding='utf8').read())
        shut = next(re.search(r'\bid="([^"]+)"', x)[1] for x in tags if re.search(r'\sid=.*\sopen|\sopen.*\sid=', x))
        press = next(m[1] for m in (re.search(r'\bid="([^"]+)"', x) for x in tags) if m and m[1] != shut)
        for visit in ('open', 'press', 'new'):
            tag = f'<script src="late.js" data-visit="{visit}" data-shut="{shut}" data-press="{press}"></script>\n'
            runs.append((p, visit + '-' + os.path.basename(p), lambda s, tag=tag: s.replace('<script src="../assets/settings.js">', tag + '<script src="../assets/settings.js">', 1)))
    with tempfile.TemporaryDirectory() as t:
        shutil.copytree(os.path.join(ROOT, 'assets'), os.path.join(t, 'assets'))
        os.mkdir(os.path.join(t, 'examples'))
        for x in ('behaviour.js', 'late.js'):
            shutil.copy(os.path.join(HERE, x), os.path.join(t, 'examples'))
        for p, name, change in runs:
            q = os.path.join(t, 'examples', name)
            open(q, 'w', encoding='utf8').write(change(open(p, encoding='utf8').read()))
            r = subprocess.run([browser, *free, '--headless', '--disable-gpu', '--no-first-run', '--user-data-dir=' + os.path.join(t, 'profile'), '--virtual-time-budget=4000', '--window-size=1440,900', '--dump-dom', 'file://' + q], capture_output=True, text=True, timeout=120)
            if not r.stdout and 'No usable sandbox' in r.stderr:
                print('The browser cannot build its sandbox on this machine, nothing was tested. For pages of your own add --no-sandbox.')
                return 2
            m = re.search(r'<pre id="cf-proof">(.*?)</pre>', r.stdout, re.S)
            for x in json.loads(html.unescape(m.group(1))) if m else [{'ok': False, 'words': 'the page did not answer'}]:
                n += 1
                bad += not x['ok']
                print(('✓ ' if x['ok'] else '✕ ') + name + ', ' + x['words'])
    print(f'\n{"All proven" if not bad else str(bad) + " not as expected"}: {n} checks on {len(runs)} pages')
    return int(bool(bad))


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
