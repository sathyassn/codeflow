#!/usr/bin/env python3
"""Proves check.py: the right page passes, and every rule refuses its wrong page.

usage: python3 -I test_check.py
A case is a small change to one right page, see cases/cases.json. Each must be refused by its own rule and by no other.
"""
import json, os, shutil, sys, tempfile

if __name__ == '__main__':  # piped output on Windows is cp1252, which has no ✓
    for s in (sys.stdout, sys.stderr):
        s.reconfigure(encoding='utf-8', errors='replace')

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
import bundle, check, theme_css  # noqa: E402


def main():
    d = os.path.join(HERE, 'cases')
    right = open(os.path.join(d, 'right.html'), encoding='utf8').read()
    cases = json.load(open(os.path.join(d, 'cases.json'), encoding='utf8'))
    bad = 0

    def tell(ok, words):
        nonlocal bad
        bad += not ok
        print(('✓ ' if ok else '✕ ') + words)

    with tempfile.TemporaryDirectory() as t:
        shutil.copytree(check.ASSETS, os.path.join(t, 'assets'))
        page = os.path.join(t, 'page.html')
        write = lambda s: open(page, 'w', encoding='utf8').write(s)
        write(right)
        f = check.check(page)
        tell(not f, 'the right page passes' + (f': {f}' if f else ''))
        one = os.path.join(t, 'one.html')
        open(one, 'w', encoding='utf8').write(bundle.bundle(page))
        os.rename(os.path.join(t, 'assets'), os.path.join(t, 'gone'))
        f = check.check(one)
        tell(not f, 'the same page as one file passes, without its folder' + (f': {f}' if f else ''))
        os.rename(os.path.join(t, 'gone'), os.path.join(t, 'assets'))
        for c in cases:
            if 'file' in c:
                p = os.path.join(t, 'assets', c['file'])
                was = open(p, encoding='utf8', newline='').read()  # the same bytes must go back, the check compares them
                open(p, 'w', encoding='utf8', newline='').write(was + c['add'])
            s = right
            for a, b in c.get('change', []):
                if a not in s:
                    tell(False, f'{c["rule"]}: the case does not fit the page any more: {a[:40]}')
                s = s.replace(a, b, 1)
            write(s)
            got = {r for r, _, _ in check.check(page)}
            tell(got == {c['rule']}, f'{c["rule"]:8} refuses: {c["why"]}' + ('' if got == {c['rule']} else f'  (said: {sorted(got) or "nothing"})'))
            if 'file' in c:
                open(p, 'w', encoding='utf8', newline='').write(was)
        # a theme that cannot be read
        clear = json.load(open(os.path.join(check.ASSETS, 'themes', 'clear.json'), encoding='utf8'))
        for why, change in [('grey text on a grey ground', {'text-muted': '#a0a0a0'}), ('a state colour that is no longer red', {'danger': '#1c5bd0'}), ('a role nobody reads', {'headline': '#111111'}), ('css smuggled into a value', {'text': '#111111;} body{display:none'})]:
            p = os.path.join(t, 'theme.json')
            json.dump({'key': 'own', 'name': 'Own', 'light': {**clear['light'], **change}, 'dark': clear['dark']}, open(p, 'w', encoding='utf8'))
            tell(bool(theme_css.load(p)[1]), f'theme file refused: {why}')
    with tempfile.TemporaryDirectory() as d2:
        p = os.path.join(d2, 'a.html')
        for line in ('<h2>One contract, one kit, one map</h2>', '<p>See the state at a glance.</p>', '<p>A seamless way to work.</p>', '<p>It is not a report, but a tool.</p>', '<p>This page tells the whole plan once.</p>'):
            open(p, 'w', encoding='utf8').write(line)
            tell(bool(check.hints(p)), 'warns about: ' + line)
        open(p, 'w', encoding='utf8').write('<h2>Failed checks</h2><p>The writer repairs finding 1 by 27 December.</p>')
        tell(not check.hints(p), 'says nothing about plain lines')
    # one file holds nothing from outside the folder of the page and the folder of the look
    with tempfile.TemporaryDirectory() as t:
        shutil.copytree(check.ASSETS, os.path.join(t, 'look'))
        for f in ('page', 'private'):
            os.mkdir(os.path.join(t, f))
        outside, page = os.path.join(t, 'private', 'outside.png'), os.path.join(t, 'page', 'page.html')
        for p in (outside, os.path.join(t, 'page', 'own.png'), os.path.join(t, 'look', 'own.png')):
            open(p, 'wb').write(p.encode())
        open(os.path.join(t, 'page', 'own.css'), 'w', encoding='utf8').write('.own { background: url(link.png) }')
        wrong = {'a picture beside the folder of the page': '<img src="../private/outside.png" alt="A boat">'}
        try:
            os.symlink(outside, os.path.join(t, 'page', 'link.png'))
            os.symlink(os.path.join(t, 'private'), os.path.join(t, 'page', 'folder'))
            wrong |= {'a picture that is a link to a file outside': '<img src="link.png" alt="A boat">', 'a picture in a linked folder': '<img src="folder/outside.png" alt="A boat">', 'a linked picture in a stylesheet': '<link rel="stylesheet" href="own.css">'}
        except OSError:
            print('  links cannot be made here, so they are not tested')

        # the page names another look folder: that alone opens it to nobody
        write_page = lambda add: open(page, 'w', encoding='utf8').write(right.replace('"assets/', '"../look/').replace('</main>', add + '</main>'))
        write_page('<img src="../look/own.png" alt="A boat">')
        try:
            got, said = bundle.bundle(page), ''
        except SystemExit as e:
            got, said = '', str(e)
        tell(not got and 'outside' in said, 'one file refuses: a look folder that only the page names')

        def one_file(add):
            write_page(add)
            try:
                return bundle.bundle(page, os.path.join(t, 'look')), ''
            except SystemExit as e:
                return '', str(e)
        out = os.path.join(t, 'out.html')
        tell(bundle.main([page, out, '--look', os.path.join(t, 'look')]) == 0 and os.path.exists(out), 'one file takes the look that --look names')
        got, said = one_file('<img src="own.png" alt="A boat"><img src="../look/own.png" alt="A boat">')
        tell(got.count('data:image/png') == 2, 'one file takes pictures of the page and of the look' + (f': {said}' if said else ''))
        for why, add in wrong.items():
            got, said = one_file(add)
            tell(not got and 'outside' in said, f'one file refuses: {why}')
    missing = set(check.RULES) - {c['rule'] for c in cases}
    tell(not missing, 'every rule has a wrong page' + (f', missing: {sorted(missing)}' if missing else ''))
    print(f'\n{"All proven" if not bad else str(bad) + " not as expected"}: {len(cases)} wrong pages, {len(check.RULES)} rules')
    return int(bool(bad))


if __name__ == '__main__':
    sys.exit(main())
