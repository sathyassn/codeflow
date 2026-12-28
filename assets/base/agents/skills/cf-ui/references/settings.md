# Settings and themes

## The gear, on every page

Two lines. The script goes into `<head>` **without** `defer`, so a page never flashes in the wrong colours.

```html
<script src=".codeflow/ui/look/settings.js"></script>
...
<button type="button" class="cfc-ib" data-cf-settings aria-label="Settings" data-tip="Settings" data-tip-side="end"><i class="cfc-icon" data-icon="settings" aria-hidden="true"></i></button>
```

- **Place:** top right on a page, at the foot of the menu in an app. Nowhere else, and only one.
- **Rows:** theme, appearance (Light, System, Dark), text size, zoom, density (Compact, Comfortable, Spacious), page width (Narrow, Full width), top bar, animation (System, Off). If a row has no effect on your page, name the rows that have: `data-cf-settings="theme mode text zoom motion"`.
- Without script the gear does not show and the page is light and complete.

## The file

The choice is kept under `cf.appearance` in the browser and can be saved as `appearance.json`. All tools read the same form.

```json
{ "schema": "appearance/1", "theme": "clear", "mode": "system", "text": "normal", "zoom": 100,
  "density": "comfortable", "width": "full", "topBar": "plain", "motion": "system" }
```

A value a page does not know falls back to its default. Files written before 8.0 still work: `auto` is read as `system`, `normal` and `large` density as `comfortable` and `spacious`, `reading` and `wide` as `narrow` and `full`, `less` motion as `off`. A field it does not know is kept for the next tool.

**What is written, and when.** Opening a page writes nothing. Only a choice of the person is written, and only the field that changed. Right after a reload a browser can hand out an empty storage for a moment. So a missing value is read again for one second. A choice made in that second is added to what was stored. Code of your own that keeps something in the browser follows the same rule.

For your own code: `cfSettings.get()`, `cfSettings.set({theme: 'ember'})`, and the event `cf:appearance` on `document`.

## Themes

Five come with it: Clear (the default), Mulberry, Almanac, Console, Ember. Each has a light and a dark side. Every page must read well in all of them, so test at least Clear and one more. To see a page once in another way, without changing your choice, add it to the address: `page.html?cf-theme=ember&cf-mode=dark&cf-text=large`.

## A theme of your own

1. Copy `.codeflow/ui/look/themes/clear.json` to `codeflow-theme.json` in your repository. Give it a `key` and a `name`. Keep only what you change; the rest comes from Clear.
2. `python3 -I scripts/theme_css.py codeflow-theme.json --out theme.css`. It refuses a pair that is hard to read and names it.
3. Load `theme.css` after `cf-ui.css` and add it to the panel:

```html
<meta name="cf-looks" content="clear=Clear,harvest=Harvest">
```

State colours stay red, amber, green and blue in every theme. A private theme stays in its private repository.
