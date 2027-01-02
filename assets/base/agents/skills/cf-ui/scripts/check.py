#!/usr/bin/env python3
"""Tests pages made with cf-ui. Passing is needed, looking at the page is still yours.

usage: python3 -I check.py <page.html> [more.html] [--json]
       python3 -I check.py --rules
Ends with 0 when all pages pass, 1 when one does not, 2 on a wrong call.
"""
import hashlib, html, json, os, re, sys
from html.parser import HTMLParser

if __name__ == '__main__':  # piped output on Windows is cp1252, which has no ✓
    for s in (sys.stdout, sys.stderr):
        s.reconfigure(encoding='utf-8', errors='replace')

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
import bundle, look, theme_css  # noqa: E402

ASSETS = look.folder()
RULES = {
    'gear': 'The page has one settings gear, and settings.js in <head> without defer',
    'outside': 'Nothing loads from another address, and every local file is there',
    'colour': 'No literal colour, shadow, corner or font size: roles only',
    'text': 'No running text over two lines: 160 letters, 240 inside cfc-doc',
    'points': 'A point has 14 words at most, a list of points 5 entries at most, 3 beside Status, Waiting for, Upcoming',
    'table': 'Every chart has its table, a cfc-twin in the same card',
    'theme': 'The page names its look and its light or dark side, uses known roles only, and every theme reads well',
    'module': 'The copied files are unchanged, and only known parts, marks and icons are used',
    'name': 'Every button, link and field has a name, no id is used twice',
    'raised': 'One raised part on a page, and "Collapse all" only from three groups on',
    'act': 'No button permits a merge, a release, a deletion or access to a secret',
    'sample': 'No button that does nothing: a page that takes answers says that it sends nothing, or carries data-cf-live',
    'control': 'Date blocks, filters and menus work: each names a list on the page, a menu button has its menu, a choice of views has its views',
    'head': 'One h1, and no heading level left out',
    'numbers': 'A bar, a day and a row of cells show the numbers that their table or label says',
    'slot': 'No slot of a template is left',
    'dash': 'No long dash, and no dash as punctuation',
}
FIX = {
    'gear': 'copy both lines from references/settings.md', 'outside': 'put the file beside the page', 'colour': 'use var(--cf-...), see references/layout-depth.md',
    'text': 'make points of it or fold it, see references/writing.md', 'points': 'move the day, person or number into a chip', 'table': 'see references/charts.md',
    'theme': 'see references/settings.md', 'module': 'see references/components.md and marks-words.md', 'name': 'see references/accessibility.md',
    'raised': 'keep data-level="up" for what needs the reader', 'act': 'say where it is done instead, see references/answers.md', 'sample': 'wire it, delete it, or say that it is a sample, see references/answers.md',
    'control': 'see Date strip, Filter, Group by and One of a few in references/components.md',
    'head': 'change the level, the look comes from the class', 'numbers': 'correct --v, the cells or the table',
    'slot': 'fill it or delete the part', 'dash': 'write two sentences, a comma or a colon',
}
# lines that often read like advertising. They are shown, they do not stop the page
SLOP = [(r'\b(?:at a glance|seamless\w*|effortless\w*|robust|leverag\w+|unlock\w*|journey|game.chang\w+|cutting.edge|empower\w*|elevat\w+|in one minute|supercharg\w+)\b', 'a figurative or filler word'),
        (r'\bnot (?:just |only )?[\w ]{2,40}, but\b|\b\w+, not [\w ]{2,30}[.]$|, never \w+', 'a contrast for effect'),
        (r'\b[Oo]ne \w+, one \w+', 'a group for effect'),
        (r'\b[Tt]his (?:page|report|document) (?:tells|shows|explains|gives|is about)', 'text about the page itself')]


VOID = {'area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'source', 'track', 'wbr', 'path', 'rect', 'circle', 'line', 'use', 'polyline', 'polygon', 'ellipse', 'stop'}
SILENT = {'script', 'style', 'template', 'title'}
BLOCK = {'p', 'li', 'dd', 'dt', 'div', 'section', 'td', 'th', 'figcaption', 'h1', 'h2', 'h3', 'h4', 'small', 'span', 'label', 'legend', 'caption', 'b', 'strong', 'em', 'summary', 'blockquote', 'q'}
COLOUR = re.compile(r'#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})\b|\b(?:rgba?|hsla?|oklch|oklab|lch|lab|hwb)\(\s*[\d.]|(?<=[:\s,(])(?:white|black|red|green|blue|gr[ae]y|orange|yellow|purple|pink|navy|teal|gold|silver|brown)(?=\s*(?:[;,)}!"]|$))')
LOADS = re.compile(r'(?:url\(\s*["\']?|@import\s+["\'])(?:[a-z]+:)?//', re.I)
SHAPE = re.compile(r'(?<![\w-])(box-shadow|text-shadow|border-radius|font-size|font-family)\s*:\s*(?!\s*(?:var\(--cf-|none|inherit|0\s*[;}]|0$))[^;}]+')


class Node:
    def __init__(s, tag, attrs, up, line):
        s.tag, s.a, s.up, s.line, s.kids = tag, {k: v if v is not None else '' for k, v in attrs}, up, line, []
        s.cls = set(s.a.get('class', '').split())

    def walk(s):
        yield s
        for k in s.kids:
            if isinstance(k, Node):
                yield from k.walk()

    def find(s, f):
        return [n for n in s.walk() if n is not s and f(n)]

    def ups(s):
        while s.up:
            s = s.up
            yield s

    def text(s, skip=lambda n: False):
        return re.sub(r'\s+', ' ', ''.join(k if isinstance(k, str) else '' if k.tag in SILENT or skip(k) else (' ' if k.tag in BLOCK else '') + k.text(skip) + (' ' if k.tag in BLOCK else '') for k in s.kids)).strip()


class Tree(HTMLParser):
    def __init__(s, t):
        super().__init__(convert_charrefs=True)
        s.root = s.at = Node('#', [], None, 0)
        s.feed(t)
        s.close()

    def handle_starttag(s, tag, attrs):
        n = Node(tag, attrs, s.at, s.getpos()[0])
        s.at.kids.append(n)
        if tag not in VOID:
            s.at = n

    def handle_startendtag(s, tag, attrs):
        s.at.kids.append(Node(tag, attrs, s.at, s.getpos()[0]))

    def handle_endtag(s, tag):
        n = s.at
        while n.up and n.tag != tag:
            n = n.up
        if n.up:
            s.at = n.up

    def handle_data(s, d):
        s.at.kids.append(d)


def read(p):
    return open(p, encoding='utf8').read()


def known():
    parts = read(os.path.join(ASSETS, 'parts.css')) + read(os.path.join(ASSETS, 'settings.js')) + read(os.path.join(ASSETS, 'cf-ui.js'))
    depth = read(os.path.join(ASSETS, 'scale.css')) + read(os.path.join(ASSETS, 'depth.css')) + read(os.path.join(ASSETS, 'themes.css')) + parts
    return dict(cls=set(re.findall(r'cfc-[a-z0-9-]+', parts)), roles=set(re.findall(r'(--(?:cf|r)-[a-z0-9-]+)\s*:', depth)) | {'--cf-tx'},
                marks=set(json.loads(read(os.path.join(ASSETS, 'marks.json')))), icons=set(json.loads(read(os.path.join(ASSETS, 'icons.json')))),
                states=set(json.loads(read(os.path.join(ASSETS, 'terminal.json')))['signs']), looks=set(re.findall(r'data-cf-look="([a-z0-9-]+)"', depth)))


def check(path):
    out = []
    say = lambda rule, line, words: out.append((rule, line, words))
    src = read(path)
    root, here, K = Tree(src).root, os.path.dirname(os.path.abspath(path)), known()
    allof = list(root.walk())
    by = lambda c: [n for n in allof if c in n.cls]
    where = lambda n: n.line
    short = lambda t: '"' + (t[:60] + '...' if len(t) > 63 else t) + '"'
    html_, sheets, themes, looks = next((n for n in allof if n.tag == 'html'), None), [], [], set(K['looks'])
    local = lambda u: os.path.normpath(os.path.join(here, html.unescape(u).split('?')[0].split('#')[0]))
    module_file = lambda p, name: os.path.exists(p) and read(p) == read(os.path.join(ASSETS, name))

    # what loads
    found = {'cf-ui.css': 0, 'settings.js': 0, 'cf-ui.js': 0}
    for n in allof:
        for k in ('src', 'href', 'srcset', 'poster', 'data', 'action', 'xlink:href'):
            u = n.a.get(k, '')
            if not u or u.startswith(('data:', '#', 'mailto:')) or (n.tag == 'a' and k == 'href'):
                continue
            if n.a.get('rel') == 'canonical':
                continue
            if re.match(r'(?:[a-z]+:)?//', u, re.I):
                say('outside', where(n), f'<{n.tag}> loads {u[:60]}')
            elif u.startswith(('/', 'file:')) and n.tag != 'form':
                say('outside', where(n), f'<{n.tag}> names a place on one computer: {u[:60]}')
            elif not os.path.exists(local(u)):
                say('outside', where(n), f'{u[:60]} is not there')
        if n.tag == 'link' and 'stylesheet' in n.a.get('rel', '') and not re.match(r'(?:[a-z]+:)?//|data:', n.a.get('href', '')) and os.path.exists(local(n.a.get('href', ''))):
            p = local(n.a['href'])
            if os.path.basename(p) == 'cf-ui.css':
                found['cf-ui.css'] = n.line
                folder = os.path.dirname(p)
                for f, h in json.loads(read(os.path.join(ASSETS, 'MANIFEST.json')))['files'].items():
                    q = os.path.join(folder, f)
                    if not os.path.exists(q):
                        say('module', where(n), f'{f} is missing in the copied assets')
                    elif hashlib.sha256(open(q, 'rb').read()).hexdigest() != h:
                        say('module', where(n), f'{f} was changed. Take it again from the module, make a theme for other colours')
            else:
                (themes if 'Made by theme_css.py' in read(p) else sheets).append((where(n), os.path.basename(p), read(p)))
        if n.tag == 'script':
            name = os.path.basename(n.a.get('src', '')) or (n.a.get('data-cf-ui', '') + '.js' if 'data-cf-ui' in n.a else '')
            code = ''.join(k for k in n.kids if isinstance(k, str))
            if name in found:
                good = module_file(local(n.a['src']), name) if 'src' in n.a else code.strip() == read(os.path.join(ASSETS, name)).replace('</script', '<\\/script').strip()
                if good:
                    found[name] = n.line
                    if name == 'settings.js' and ('defer' in n.a or 'async' in n.a or not any(u.tag == 'head' for u in n.ups())):
                        say('gear', where(n), 'settings.js must stand in <head> without defer, or the page flashes in the wrong colours')
                elif 'src' not in n.a or os.path.exists(local(n.a['src'])):
                    say('module', where(n), f'{name} is not the one of this version')
            elif re.search(r'''(?:fetch|import|Worker|WebSocket|EventSource|open)\s*\(\s*["'`](?:[a-z]+:)?//''', code):
                say('outside', where(n), 'a script reads from another address')
        if n.tag == 'style':
            code = ''.join(k for k in n.kids if isinstance(k, str))
            kind = n.a.get('data-cf-ui', '')
            if kind == 'sheet' and code.strip() == bundle.sheet(os.path.join(ASSETS, 'cf-ui.css'), ('icons.css',)).strip():
                found['cf-ui.css'] = n.line
            elif kind == 'icons' and not set(l for l in code.split('\n') if l) - set(read(os.path.join(ASSETS, 'icons.css')).split('\n')):
                pass
            elif kind in ('sheet', 'icons'):
                say('module', where(n), f'the {kind} inside the page was changed. Make the file again with bundle.py')
            else:
                (themes if 'Made by theme_css.py' in code else sheets).append((where(n), '<style>', code))
    if not found['cf-ui.css']:
        say('module', 1, 'the page does not load cf-ui.css')
    if not found['cf-ui.js']:
        say('module', 1, 'the page does not load cf-ui.js, so folds, filters and answers do nothing')

    for n in allof:
        if 'data-cf-foldall' in n.a:
            box = next((u for u in n.ups() if 'cfc-folds' in u.cls), None)
            many = len(box.find(lambda k: 'cfc-fold' in k.cls)) if box else 3
            if many < 3 and not (html_ is not None and 'data-cf-sample' in html_.a) and '{{' not in src:
                say('raised', where(n), f'"Collapse all" stands over {many} groups, it starts at three')

    # gear
    gears = [n for n in allof if 'data-cf-settings' in n.a]
    if not found['settings.js']:
        say('gear', 1, 'settings.js is missing')
    if len(gears) != 1:
        say('gear', gears[1].line if gears else 1, f'{len(gears)} gears, the page needs one')

    # own css, inline styles, svg colours
    for line, name, code in sheets:
        clean = re.sub(r'/\*.*?\*/', '', code, flags=re.S)
        if LOADS.search(clean):
            say('outside', line, f'{name} loads from another address')
        for m in list(COLOUR.finditer(clean))[:3]:
            say('colour', line, f'{name}: {m.group(0).strip()}')
        for m in list(SHAPE.finditer(clean))[:3]:
            say('colour', line, f'{name}: {m.group(0).strip()[:50]}')
        for m in sorted(set(re.findall(r'(--(?:cf|r)-[a-z0-9-]+)\s*:', clean))):
            say('theme', line, f'{name} sets {m} itself. Only a theme may do that')
    for n in allof:
        st = n.a.get('style', '')
        if LOADS.search(re.sub(r'/\*.*?\*/', '', st, flags=re.S)):
            say('outside', where(n), f'the style of <{n.tag}> loads from another address')
        for m in list(COLOUR.finditer(st))[:1] + list(SHAPE.finditer(st))[:1]:
            say('colour', where(n), f'<{n.tag}> {m.group(0).strip()[:50]}')
        if re.search(r'--(?:cf|r)-[a-z0-9-]+\s*:', st):
            say('theme', where(n), f'<{n.tag}> sets a role of the theme itself')
        for k in ('fill', 'stroke', 'color', 'bgcolor', 'stop-color'):
            if n.a.get(k) and not re.match(r'var\(--cf-|none$|currentColor$|url\(#', n.a[k]):
                say('colour', where(n), f'<{n.tag}> {k}="{n.a[k]}"')
        if n.tag == 'font':
            say('colour', where(n), '<font> is not used here')

    # theme
    own = ''.join(c for _, _, c in sheets) + ' '.join(n.a.get('style', '') + n.a.get('fill', '') + n.a.get('stroke', '') for n in allof)
    for r in sorted(set(re.findall(r'var\((--(?:cf|r)-[a-z0-9-]+)', own)) - K['roles']):
        say('theme', 1, f'{r} is not a role. See references/layout-depth.md')
    for line, name, code in themes:
        for look, mode, body in re.findall(r'\[data-cf-look="([^"]+)"\]\[data-cf-theme="([^"]+)"\]\{([^}]*)\}', code):
            looks.add(look)
            roles = {re.sub(r'^--(?:cf|r)-', '', k.strip()): v.strip() for k, _, v in (d.partition(':') for d in body.split(';')) if k.strip().startswith('--')}
            for f in theme_css.faults(roles, f'theme {look}, {mode}'):
                say('theme', line, f)
    if html_ is None or html_.a.get('data-cf-look', '') not in looks or html_.a.get('data-cf-theme') not in ('light', 'dark'):
        say('theme', html_.line if html_ else 1, '<html> needs data-cf-look with a known look and data-cf-theme="light" or "dark"')
    for n in allof:
        if n.tag == 'meta' and n.a.get('name') == 'cf-looks':
            for k in n.a.get('content', '').split(','):
                if k.split('=')[0].strip() not in looks:
                    say('theme', where(n), f'the panel offers "{k.strip()}", but no css for it is loaded')
    if html_ is not None and not html_.a.get('lang'):
        say('name', html_.line, '<html> needs lang')

    # parts, marks, icons
    for n in allof:
        for c in sorted(n.cls):
            if c.startswith('cfc-') and c not in K['cls']:
                say('module', where(n), f'{c} is not a part')
        if 'cfc-icon' in n.cls and n.a.get('data-icon') not in K['icons']:
            say('module', where(n), f'no icon "{n.a.get("data-icon")}"')
        if 'cfc-tool' in n.cls and n.a.get('data-mark') not in K['marks']:
            say('module', where(n), f'no mark "{n.a.get("data-mark")}"')
        if n.cls & {'cfc-mark', 'cfc-chip'} and n.a.get('data-state') and n.a['data-state'] not in K['states']:
            say('module', where(n), f'no state "{n.a["data-state"]}"')
        if 'cfc-basis' in n.cls:
            kind, words = n.a.get('data-basis'), ' '.join(n.text().split())
            if kind not in ('verified', 'reported', 'unknown'):
                say('module', where(n), f'no source mark "{kind}", there are verified, reported, unknown')
            elif not words.lower().startswith(kind):
                say('module', where(n), f'the mark needs the word "{kind.capitalize()}" beside it')
            elif len(words) == len(kind) and not n.a.get('title'):
                say('module', where(n), f'"{words}" does not say its source and time')

    # names
    ids, labels = {}, {n.a.get('for') for n in allof if n.tag == 'label'}
    for n in allof:
        if n.a.get('id'):
            if n.a['id'] in ids:
                say('name', where(n), f'id "{n.a["id"]}" stands in line {ids[n.a["id"]]} already')
            ids[n.a['id']] = n.line
        named = n.a.get('aria-label') or n.a.get('aria-labelledby') or n.a.get('title')
        if n.tag in ('button', 'a', 'summary') and not named and not n.text() and not n.find(lambda k: k.a.get('aria-label') or k.a.get('alt')):
            say('name', where(n), f'<{n.tag}> has no name')
        if n.tag in ('input', 'select', 'textarea') and n.a.get('type') != 'hidden' and not named and n.a.get('id', 0) not in labels and not any(u.tag == 'label' for u in n.ups()):
            say('name', where(n), f'<{n.tag}> has no label')
        if n.tag == 'img' and 'alt' not in n.a:
            say('name', where(n), '<img> needs alt')
        if n.tag == 'svg' and n.a.get('aria-hidden') != 'true' and not named and not any(u.a.get('aria-hidden') == 'true' for u in n.ups()):
            say('name', where(n), '<svg> needs role="img" and aria-label')

    # text
    quiet = {'pre', 'code', 'script', 'style', 'svg', 'textarea', 'template'}
    said = {'cfc-talk', 'cfc-diff', 'cfc-term', 'cfc-quote'}
    for n in allof:
        if n.tag not in BLOCK or n.tag in quiet or n.cls & said or any(u.tag in quiet or u.cls & said for u in n.ups()):
            continue
        inline = lambda k: isinstance(k, str) or k.tag in ('a', 'b', 'strong', 'em', 'i', 'code', 'q', 'time', 'br', 'abbr', 'kbd') or (k.tag == 'span' and not k.cls)
        runs, run = [], ''
        for k in n.kids:
            if inline(k):
                run += k if isinstance(k, str) else ' ' + k.text() + ' ' if k.tag != 'br' else '\n'
            else:
                runs.append(run)
                run = ''
        t = max((re.sub(r'\s+', ' ', r).strip() for r in runs + [run]), key=len)
        if not any(isinstance(k, str) and k.strip() for k in n.kids):
            continue
        low = 240 if any('cfc-doc' in u.cls for u in n.ups()) else 160
        if len(t) > low:
            say('text', where(n), f'{len(t)} letters, {low} at most: {short(t)}')
    chips = lambda n: bool(n.cls & {'cfc-row', 'cfc-chip', 'cfc-date', 'cfc-quiet', 'cfc-num', 'cfc-fresh', 'cfc-pri', 'cfc-who'}) or n.tag == 'code'
    for n in by('cfc-points'):
        li = [k for k in n.kids if isinstance(k, Node) and k.tag == 'li']
        most = 3 if any('cfc-say' in u.cls for u in n.ups()) else 5
        if len(li) > most:
            say('points', where(n), f'{len(li)} points in one list, {most} at most')
        for k in li:
            w = re.findall(r'[^\s.,:;?!()]+', k.text(chips))
            if len(w) > 14:
                say('points', where(k), f'{len(w)} words: {short(k.text(chips))}')

    for n in [b for p in by('cfc-plan') for b in p.find(lambda k: k.tag == 'b')]:
        w = re.findall(r'[^\s.,:;?!()]+', n.text(lambda k: k.tag == 'small'))
        if len(w) > 14:
            say('points', where(n), f'the name of a step has {len(w)} words: {short(n.text())}')

    # charts
    for n in allof:
        chart = n.cls & {'cfc-prog', 'cfc-days', 'cfc-fig'} or (n.tag == 'svg' and n.a.get('role') == 'img')
        if not chart or any(u.cls & {'cfc-prog', 'cfc-days', 'cfc-fig'} for u in n.ups()):
            continue
        box = next((u for u in n.ups() if u.cls & {'cfc-card', 'cfc-fold', 'cfc-option', 'cfc-prog', 'cfc-fig'}), n.up)
        if not [k for k in box.walk() if 'cfc-twin' in k.cls and k.find(lambda t: t.tag == 'table')]:
            say('table', where(n), f'<{n.tag}{" class=" + sorted(n.cls)[0] if n.cls else ""}> has no "Show as table" beside it')

    # the picture and its words agree
    num = lambda t: [float(x) for x in re.findall(r'\d+(?:\.\d+)?', re.sub(r'(?<=\d),(?=\d{3})', '', t))]
    for n in by('cfc-cells'):
        cells, said_ = len([k for k in n.kids if isinstance(k, Node)]), num(n.a.get('aria-label', ''))
        if said_ and said_[0] != cells:
            say('numbers', where(n), f'{cells} cells, but the label says {said_[0]:g}')
        most = next((re.search(r'--most\s*:\s*(\d+)', u.a['style']) for u in n.ups() if 'cfc-plan' in u.cls and 'style' in u.a), None)
        if most and cells > int(most.group(1)):
            say('numbers', where(n), f'{cells} cells, but --most is {most.group(1)}')
        done = re.search(r'(\d+|all) done', n.a.get('aria-label', ''))
        full = len([k for k in n.kids if isinstance(k, Node) and k.a.get('data-k') == 'done'])
        if done and full != (cells if done.group(1) == 'all' else int(done.group(1))):
            say('numbers', where(n), f'{full} cells are done, the label says {done.group(1)}')
    KEYS = {'done': 'done', 'merged': 'merged', 'ready-to-merge': 'ready to merge', 'needs-review': 'needs review', 'in-progress': 'in progress', 'to-do': 'to do', 'on-hold': 'on hold'}
    for n in by('cfc-stackbar'):
        box = next((u for u in n.ups() if 'cfc-prog' in u.cls), None)
        rows = [r for t in (box.find(lambda k: 'cfc-twin' in k.cls) if box else []) for r in t.find(lambda k: k.tag == 'tr')]
        name = n.a.get('aria-label', '').split(':')[0]
        cellsof = lambda r: [k.text() for k in r.kids if isinstance(k, Node)]
        row = next((cellsof(r) for r in rows if name and cellsof(r)[:1] == [name]), None)
        head = [h.lower() for h in cellsof(rows[0])] if rows else []
        for k in n.kids:
            m = isinstance(k, Node) and re.search(r'--v\s*:\s*([\d.]+)', k.a.get('style', ''))
            at = next((i for i, h in enumerate(head) if k.a.get('data-k') in KEYS and h.startswith(KEYS[k.a['data-k']])), None) if m else None
            if row and at is not None and at < len(row) and num(row[at])[:1] != [float(m.group(1))]:
                say('numbers', where(n), f'"{name}", {head[at]}: the bar shows {m.group(1)}, the table {row[at]}')
        if rows and not row and name:
            say('numbers', where(n), f'the table has no row "{name}"')
    for n in by('cfc-days'):
        days = [(num(next((x for x in k.kids if isinstance(x, str) and x.strip()), '')), float(m.group(1))) for k in n.kids if isinstance(k, Node) and (v := next((i for i in k.kids if isinstance(i, Node) and i.tag == 'i'), None)) and (m := re.search(r'--v\s*:\s*([\d.]+)', v.a.get('style', '')))]
        box = next((u for u in n.ups() if u.cls & {'cfc-fig', 'cfc-card'}), n.up)
        rows = [r for t in box.find(lambda k: 'cfc-twin' in k.cls) for r in t.find(lambda k: k.tag == 'tr')][1:]
        top = max((d[0][0] for d in days if d[0]), default=0)
        high = max((d[1] for d in days), default=0)
        for i, (words, v) in enumerate(days):
            if not words:
                continue
            if top and abs(v / high - words[0] / top if high else 1) > .06:
                say('numbers', where(n), f'the bar of {words[0]:g} has the height of {v / high * top if high else 0:.0f}')
            if len(rows) == len(days) and words[0] not in num(rows[i].text())[-1:]:
                say('numbers', where(n), f'a bar says {words[0]:g}, the table: {rows[i].text()}')

    # headings
    heads = [n for n in allof if re.fullmatch('h[1-6]', n.tag)]
    if sum(n.tag == 'h1' for n in heads) != 1:
        say('head', heads[0].line if heads else 1, f'{sum(n.tag == "h1" for n in heads)} h1, the page needs one')
    for a, b in zip(heads, heads[1:]):
        if int(b.tag[1]) > int(a.tag[1]) + 1:
            say('head', where(b), f'{b.tag} follows {a.tag}: {short(b.text())}')

    # order and answers
    sheet = any(n.tag == 'body' and 'data-cf-parts' in n.a for n in allof)
    up = [n for n in allof if n.a.get('data-level') == 'up' and not any(u.a.get('data-level') == 'up' for u in n.ups())]
    if len(up) > 1 and not sheet:
        say('raised', up[1].line, f'{len(up)} raised parts, one at most')
    for n in allof:
        if n.tag in ('button', 'input') and not n.a.get('data-cf-filter'):
            t = n.text() or n.a.get('value', '') or n.a.get('aria-label', '')
            if re.match(r'(?:yes, |approve(?: the)? |allow(?: the)? |permit(?: the)? |start(?: the)? )?(?:merge|release|publish|deploy|delete|force push|show the (?:key|secret|password))\b', t, re.I):
                say('act', where(n), f'the button {short(t)}')
    if any(n.a.get(k) is not None for n in allof for k in ('data-cf-answer', 'data-cf-ask')) and not [n for n in by('cfc-sample') if re.search('sample|nothing is sent', n.text(), re.I)] and not (html_ is not None and 'data-cf-live' in html_.a):
        say('sample', next(n.line for n in allof if 'data-cf-answer' in n.a or 'data-cf-ask' in n.a), 'answers go nowhere, and the page does not say so')

    calm = {'data-cf-sample', 'data-cf-live'}
    ownjs = any(n.tag == 'script' and not n.a.get('src') and 'data-cf-ui' not in n.a and 'json' not in n.a.get('type', '') and n.kids or n.a.get('src') and os.path.basename(n.a['src']) not in found for n in allof if n.tag == 'script')
    # controls: a sample page is no excuse here, only a page with its own script is
    dead = set()
    if not ownjs and not (html_ is not None and 'data-cf-live' in html_.a):
        name = lambda n: short(n.text() or n.a.get('aria-label', ''))
        inside = lambda i, key: [k for k in (ids_.get(i).walk() if i in ids_ else []) if key in k.a]
        ids_ = {n.a['id']: n for n in allof if n.a.get('id')}

        def faulty(n, words):
            dead.add(id(n))
            say('control', where(n), words)
        for n in allof:
            up1 = n.up if isinstance(n.up, Node) else None
            if up1 is not None and 'cfc-strip' in up1.cls and n.tag == 'button' and not n.a.get('data-cf-filter'):
                faulty(n, f'the date block {name(n)} filters nothing')
            elif 'data-cf-filter' in n.a:
                lines = inside(n.a['data-cf-filter'], 'data-cf-row')
                if not lines:
                    faulty(n, f'the filter {name(n)} names the list "{n.a["data-cf-filter"]}", and no such list with rows is here')
                elif not any('data-' + n.a.get('data-by', '') in k.a for k in lines):
                    faulty(n, f'the filter {name(n)} looks for data-{n.a.get("data-by", "")}, and no row has it')
            elif 'data-cf-group' in n.a:
                lines = inside(n.a['data-cf-group'], 'data-cf-row')
                if not any('data-' + n.a.get('data-v', '') in k.a for k in lines):
                    faulty(n, f'{name(n)} groups by data-{n.a.get("data-v", "")}, and no row of "{n.a["data-cf-group"]}" has it')
            elif n.tag == 'button' and any(k.a.get('data-icon') == 'chevron-down' for k in n.walk()) and not any(k in n.a for k in ('popovertarget', 'aria-controls')):
                faulty(n, f'the menu button {name(n)} has no menu')
            if 'cfc-pop' in n.cls and not [k for m in n.find(lambda k: 'cfc-menu' in k.cls) for k in m.kids if isinstance(k, Node)]:
                faulty(n, f'the menu button {name(n)} has no menu')
            if 'cfc-seg' in n.cls or 'data-cf-view' in n.a:
                kids = [k for k in n.kids if isinstance(k, Node) and k.tag == 'button']
                if not all(any(a.startswith(('data-cf-', 'on')) for a in k.a) for k in kids):
                    key = 'data-in' + ('-' + n.a['data-set'] if n.a.get('data-set') else '')
                    there = {v for k in inside(n.a.get('data-cf-view', ''), key) for v in k.a[key].split()}
                    lost = [k for k in kids if k.a.get('data-v') not in there]
                    if lost:
                        dead.update(id(k) for k in kids)
                        faulty(n, f'the view {name(lost[0])} is not on the page')
    if not (html_ is not None and calm & set(html_.a)) and not by('cfc-sample') and not ownjs:
        for n in allof:
            if n.tag == 'button' and id(n) not in dead and not any(k.startswith(('data-cf-', 'on')) or k in ('popovertarget', 'command') for k in n.a) and not any('data-cf-view' in u.a for u in n.ups()):
                say('sample', where(n), f'the button {short(n.text() or n.a.get("aria-label", ""))} does nothing')
    # slots and dashes, in all that a reader sees or hears
    for n in allof:
        if n.tag in ('script', 'style') or n.tag == '#':
            continue
        mono = n.tag in ('pre', 'code') or any(u.tag in ('pre', 'code') for u in n.ups()) or 'cfc-diff' in n.cls or any('cfc-diff' in u.cls for u in n.ups())
        for t in [k for k in n.kids if isinstance(k, str)] + [v for k, v in n.a.items() if k in ('aria-label', 'title', 'alt', 'placeholder', 'value', 'data-tip', 'data-cf-answer', 'content')]:
            if '{{' in t:
                say('slot', where(n), short(re.search(r'\{\{.*?(?:\}\}|$)', t).group(0)))
            if re.search('[\u2013\u2014]', t) or (not mono and re.search(r'\w -{1,2} \w', t)):
                say('dash', where(n), short(t.strip()))
    return sorted(set(out), key=lambda x: (list(RULES).index(x[0]), x[1]))


def hints(path):
    root, out = Tree(read(path)).root, []
    for n in root.walk():
        if n.tag not in BLOCK or n.cls & {'cfc-talk', 'cfc-diff', 'cfc-quote'} or any(u.tag in ('pre', 'code') or u.cls & {'cfc-talk', 'cfc-diff', 'cfc-asks', 'cfc-ask'} for u in n.ups()):
            continue
        t = re.sub(r'\s+', ' ', ''.join(k if isinstance(k, str) else k.text() if k.tag in ('b', 'i', 'em', 'strong', 'a') else '' for k in n.kids)).strip()
        if not t or '{{' in t:
            continue
        if re.fullmatch('h[1-6]', n.tag) and t.count(',') >= 2:
            out.append((n.line, 'a heading in three parts', t))
        out += [(n.line, w, t) for p, w in SLOP if re.search(p, t, re.I)]
    return sorted(set(out))


def main(a):
    if '--rules' in a:
        for k, v in RULES.items():
            print(f'{k:8} {v}')
        return 0
    js = '--json' in a
    a = [x for x in a if x != '--json']
    if not a or a[0].startswith('-'):
        print(__doc__)
        return 2
    miss = [p for p in a if not os.path.isfile(p)]
    if miss:
        print('✕ Not there: ' + ', '.join(miss))
        return 2
    all_ = {p: check(p) for p in a}
    if js:
        print(json.dumps({p: [dict(rule=r, line=l, fault=w) for r, l, w in f] for p, f in all_.items()}, ensure_ascii=False, indent=1))
        return int(any(all_.values()))
    soft = 0
    for p, f in all_.items():
        print(f'✓ {p}' if not f else f'✕ {p}  {len(f)} fault{"s" if len(f) > 1 else ""}')
        for r in dict.fromkeys(x[0] for x in f):
            print(f'    {r}: {FIX[r]}')
            for _, l, w in [x for x in f if x[0] == r][:8]:
                print(f'      line {l}  {w}')
            if sum(x[0] == r for x in f) > 8:
                print(f'      and {sum(x[0] == r for x in f) - 8} more')
        for l, w, t in hints(p):
            soft += 1
            print(f'    look at line {l}  {w}: "{t[:90]}"')
    bad = sum(bool(f) for f in all_.values())
    if soft:
        print(f'\n{soft} lines to read again, see references/copy.md. They do not stop the page.')
    print(f'\n{len(all_) - bad} of {len(all_)} pages pass' + ('' if bad else '\nNext  open them at 1440 and 390 wide, light and dark, and look'))
    return int(bool(bad))


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
