---
name: cf-ui
description: The shared look, parts and page templates of CodeFlow, Agent Fleet, Lore, the Workstation Kit, the account switcher and every repository that uses them. Load it before you build or change any page, report, plan, decision, status page, board, documentation page or terminal output for one of these tools, and before you review one. It gives you a working template for each kind of page, the parts with their states, the settings gear, the themes and a check that must pass. Not for the look of a product you build for customers.
---

# cf-ui

This repository keeps one shared copy of the `cf-ui` skill and its look under `.codeflow/ui/`.

1. Open `.codeflow/ui/cf-ui/SKILL.md` and follow its steps, templates, and rules.
2. Read references under `.codeflow/ui/cf-ui/references/` and templates under `.codeflow/ui/cf-ui/templates/`.
3. Run the scripts from `.codeflow/ui/cf-ui/scripts/`:
   - `python3 -I .codeflow/ui/cf-ui/scripts/new.py <template> <your-page>.html`
   - `python3 -I .codeflow/ui/cf-ui/scripts/check.py <page>`
   - `python3 -I .codeflow/ui/cf-ui/scripts/bundle.py <page> <out.html>`
   - `python3 -I .codeflow/ui/cf-ui/scripts/theme_css.py <theme.json> --out theme.css`
4. The shared look files (CSS, scripts, themes, marks, icons, fonts, and licences) lie once at `.codeflow/ui/look/`. The scripts find `.codeflow/ui/look/` automatically.
