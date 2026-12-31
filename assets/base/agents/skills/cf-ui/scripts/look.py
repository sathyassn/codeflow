"""Where the look of cf-ui lies in this repository. The skill has no copy of it."""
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
