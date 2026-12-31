#!/usr/bin/env python3
"""Makes the edition of the skill cf-ui for a repository that holds the module: python3 -I small.py <full skill> <out>.
No look, no fonts, no icons, no examples and no tests of the skill itself: the look is read from the module's folder."""
import os, re, shutil, sys
for s in (sys.stdout, sys.stderr): s.reconfigure(encoding='utf-8', errors='replace')  # piped output on Windows is cp1252, which has no ✕
S, O = map(os.path.abspath, sys.argv[1:3]); assert not os.path.exists(O), O + ' exists'
rd = lambda p: open(os.path.join(O, p), encoding='utf8').read()
def wr(p, t): open(os.path.join(O, p), 'w', encoding='utf8', newline='\n').write(t)
def sub(p, *pairs):
    t = rd(p)
    for a, b in pairs:
        assert t.count(a) == 1, (p, a[:70], t.count(a)); t = t.replace(a, b)
    wr(p, t)
for d in ('references', 'templates'): shutil.copytree(os.path.join(S, d), os.path.join(O, d))
os.makedirs(os.path.join(O, 'scripts'))
for f in ('SKILL.md', 'VERSION', *('scripts/' + x + '.py' for x in ('new', 'check', 'bundle', 'theme_css'))): shutil.copy(os.path.join(S, f), os.path.join(O, f))
wr('scripts/look.py', '''"""Where the look of cf-ui lies in this repository. The skill has no copy of it."""
import os


def folder():
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    note = os.path.join(root, 'look.txt')
    if os.path.exists(note):
        p = os.path.normpath(os.path.join(root, open(note, encoding='utf8').read().strip()))
        if os.path.exists(os.path.join(p, 'cf-ui.css')):
            return p
        raise SystemExit(f'✕ look.txt names {p}, and there is no cf-ui.css in it')
    d = root
    while os.path.dirname(d) != d:
        d = os.path.dirname(d)
        p = os.path.join(d, 'ui', 'look')
        if os.path.exists(os.path.join(p, 'cf-ui.css')):
            return p
        if os.path.exists(os.path.join(d, '.git')):
            break
    raise SystemExit('✕ The look of cf-ui is not in this repository. Its folder is .codeflow/ui/look, or the one look.txt beside SKILL.md names.')
''')
P = "sys.path.insert(0, HERE)\nsys.dont_write_bytecode = True\nimport look  # noqa: E402\n"
sub('scripts/check.py', ('import bundle, theme_css  # noqa: E402', 'import bundle, look, theme_css  # noqa: E402'), ("ASSETS = os.path.join(os.path.dirname(HERE), 'assets')", 'ASSETS = look.folder()'),
    ("read(os.path.join(ASSETS, 'depth.css')) + ", "read(os.path.join(ASSETS, 'scale.css')) + read(os.path.join(ASSETS, 'depth.css')) + "))
sub('scripts/new.py', ('ROOT = os.path.dirname(HERE)\n', 'ROOT = os.path.dirname(HERE)\n' + P), ("assets = os.path.join(ROOT, 'assets')", "assets = '' if '--assets' in a else look.folder()"), ('Without --assets the page uses the assets of this skill. In a repository name your own copy.', 'Without --assets the page uses the look in this repository, .codeflow/ui/look.'))
sub('scripts/theme_css.py', ("BASE = os.path.join(HERE, '..', 'assets', 'themes', 'clear.json')", P + "BASE = os.path.join(look.folder(), 'themes', 'clear.json')"), ('assets/themes/clear.json', '.codeflow/ui/look/themes/clear.json'))
sub('scripts/bundle.py', ('HERE = os.path.dirname(os.path.abspath(__file__))\n', 'HERE = os.path.dirname(os.path.abspath(__file__))\n' + P), ("return os.path.join(os.path.dirname(HERE), 'assets')", 'return look.folder()'), ('from the look of this skill.', 'from the look in this repository.'))
# -- the texts: no way to a file that is not here
fix_look = lambda s: re.sub(r'(?<![.\w/-])ui/look(?![\w-])', '.codeflow/ui/look', s)
t = rd('SKILL.md'); t, n = re.subn(r'(?m)^(\| .* \| `[a-z.-]+` \|) `examples/[^|]*\|$', r'\1', t); assert n == 29, n; wr('SKILL.md', t)
sub('SKILL.md', ('| The reader asks | Template | Example |\n|---|---|---|', '| The reader asks | Template |\n|---|---|'), (' Look at the example of the same kind first.', ' The finished examples are in the full edition of this skill.'),
    ('`assets/` the sheet, scripts, themes, marks, icons and fonts. ', 'The sheet, scripts, themes, marks, icons and fonts are in `ui/look`, once for the whole repository. Another folder stands in `look.txt`, one line beside this file. '), (' `examples/` finished ones, all with an invented ferry line.', ''))
t = rd('SKILL.md'); t, n = re.subn(r' `test_check\.py` proves the check,.*?`NOTES\.md` says what changed in the shared files\.', '', t); assert n == 1; wr('SKILL.md', fix_look(t))
for f in sorted(os.listdir(os.path.join(O, 'references'))):
    p = 'references/' + f; t = rd(p)
    t = re.sub(r'(?m)^(\| .* \| .* \| .* \|) (?:`examples/[^|]*)?\|$', r'\1', t) if f.startswith('tool-') else t
    t = t.replace('| Case | What the reader needs | Template | Example |\n|---|---|---|---|', '| Case | What the reader needs | Template |\n|---|---|---|')
    t = t.replace(' All of them at once: `examples/parts.html`.', '').replace('See `examples/parts.html`, People.\n', '').replace('see `examples/parts.html`, People', '')
    t = re.sub(r'(?m)^See `examples/[a-z-]+\.html`\.\n', '', t); t = re.sub(r'see `examples/([a-z-]+)\.html`', r'the full skill has a drawn one, `\1`', t)
    t = t.replace('"../assets/', '"ui/look/').replace('your copy of `assets/`', 'the look in `ui/look`').replace('`assets/', '`ui/look/'); wr(p, fix_look(t))
for f in os.listdir(os.path.join(O, 'templates')):
    p = 'templates/' + f; wr(p, fix_look(re.sub(r' Finished example: \.\./examples/\S+', '', rd(p))))
left = [(os.path.join(r, f)[len(O) + 1:], l.strip()[:120]) for r, _, fs in os.walk(O) for f in fs for l in open(os.path.join(r, f), encoding='utf8') if 'examples/' in l or ('assets' in l and '../assets/' not in l)]
n = [os.path.join(r, f) for r, _, fs in os.walk(O) for f in fs]; print(len(n), 'files,', sum(map(os.path.getsize, n)) // 1000, 'kB'); print(*left, sep='\n')
