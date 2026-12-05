# clank@home hub style reference

Every colour, font and shape the hub uses, and the one place each is defined. Change a value there and here together.

The conventions (two daisyUI themes switched by `data-theme`, warm surfaces, custom `--surface-*` tokens, tight radii, 14px body) follow the owner's house style. The identity is clank's own.

---

## Brand reference

### Wordmark

The text `clank@home`. `clank` wears the brand gradient; `@home` is the text colour. Monospace, bold. There is no logo, mascot or icon beyond this, and no emoji in the interface.

- Component: `Layouts.wordmark/1` in `lib/clank_hub_web/components/layouts.ex`
- Styles: `.wordmark`, `.wordmark-clank` in `assets/css/app.css`
- Favicon: `priv/static/favicon.svg`, a gradient bar on the dark page colour

### Palette

**Brand gradient, ember → rose.** Used for the wordmark, the 1px ring around the navigation bar, which flows slowly along it and holds still under `prefers-reduced-motion`, and the page-load bar (`assets/js/app.js`). Nowhere else: a gradient that appears everywhere stops meaning anything.

| Hex | Name | Token |
|-----|------|-------|
| `#FFB048` | Ember | `--brand-ember`, `primary`, `accent` |
| `#F45494` | Rose | `--brand-rose`, `secondary` |

**Semantic.**

| Hex | Role | daisyUI token |
|-----|------|---------------|
| `#65D193` | Success | `success` |
| `#F2CC63` | Warning | `warning` |
| `#EB6272` | Error | `error` |
| `#74A4FF` | Info | `info` |
| `#40D0C4` | Teal | (work kind only) |

**Work kinds.** A kind is always shown as a coloured dot beside its name, never by colour alone.

| Kind | Dark | Light | Token |
|------|------|-------|-------|
| fix | `#F45494` rose | `#C2185B` | `--kind-fix` |
| triage | `#40D0C4` teal | `#14A89C` | `--kind-triage` |
| review | `#74A4FF` blue | `#3B6FD9` | `--kind-review` |

The light steps are deeper so the three stay distinct on cream, including for colour-blind readers.

### Typography

System font stacks only. No font files, no remote fonts.

| Token | Stack | Use |
|-------|-------|-----|
| `--font-sans` | `ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif` | Everything not listed below |
| `--font-mono` | `ui-monospace, "SF Mono", SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace` | Wordmark, `owner/name#7` references, branches, paths, time windows, code, the patch |

| Level | Size | Line height | Use |
|-------|------|-------------|-----|
| Page title | 18px (`text-lg`), 600 | 1.5 | One `h1` per page |
| Body | 14px | 1.714 (24px) | Content, labels, buttons |
| Caption | 12px | 1.5 | Timestamps, helper text |
| Label | 11–12px, uppercase, tracked | — | `.section-label`, `.detail-label`, table headers |
| Stat | 20px (`text-xl`), 600, tabular | — | Totals |

Numbers that change or line up use `.tabular` (`font-variant-numeric: tabular-nums`).

### Voice

Plain, short, sentence case. Say what happened and what the reader can do. No exclamation marks.

> Nothing waiting. Finished work lands here for you to read before it is posted.

Button labels are verbs: Submit, Discard, Save, Resume. A confirm step says what will happen in a full sentence, then asks.

---

## Implementation

Everything below is in `assets/css/app.css` unless a file is named.

### Themes

Two daisyUI themes, `dark` and `light`, defined with `@plugin "daisyui/packages/bundle/daisyui-theme"`. Built-in daisyUI themes are disabled (`themes: false`). `data-theme` on `<html>` selects one. Dark is the default.

Brand and semantic tokens are identical in both themes:

| Token | Hex | Content token | Hex |
|-------|-----|---------------|-----|
| `primary` | `#ffb048` | `primary-content` | `#1c1306` |
| `secondary` | `#f45494` | `secondary-content` | `#1f0a12` |
| `accent` | `#ffb048` | `accent-content` | `#1c1306` |
| `neutral` | `#6e6657` | `neutral-content` | `#ece6d8` dark / `#fffbf0` light |
| `info` | `#74a4ff` | `info-content` | `#0a1226` |
| `success` | `#65d193` | `success-content` | `#07190f` |
| `warning` | `#f2cc63` | `warning-content` | `#1e1704` |
| `error` | `#eb6272` | `error-content` | `#22070b` |

Every brand colour is light, so its content colour is always dark.

Surfaces. Warm in both themes: no cool greys, no blue-tinted whites.

| Token | Dark | Light | Role |
|-------|------|-------|------|
| `base-100` | `#100e08` | `#fffbf0` | Page |
| `base-200` | `#0b0a08` | `#f6f1e4` | Chrome: the navigation bar |
| `base-300` | `#2e2a21` | `#ddd5c2` | Borders |
| `base-content` | `#ece6d8` | `#1c1810` | Text |

Geometry, both themes:

| Token | Value | Use |
|-------|-------|-----|
| `--radius-selector` | `0.25rem` | Radios, toggles |
| `--radius-field` | `0.25rem` | Inputs, buttons |
| `--radius-box` | `0.5rem` | Cards |
| `--size-selector`, `--size-field` | `0.21875rem` | daisyUI control sizing |
| `--border` | `1px` | Border width |
| `--depth`, `--noise` | `0` | Flat: no bevels, no texture |

### Custom tokens

Defined on `:root` with dark values, because dark is the default, and overridden under `[data-theme="light"]`. The theme script always sets an explicit `data-theme`, so there is no `prefers-color-scheme` rule in the CSS.

| Token | Dark | Light | Use |
|-------|------|-------|-----|
| `--surface-card` | `#17140d` | `#f8f3e6` | `.panel` |
| `--surface-field` | `#1e1a12` | `#ffffff` | Inputs, selects, textareas |
| `--surface-chrome` | `#0b0a08` | `#f1ebdb` | Table headers, code blocks, the patch |
| `--ink-accent` | `#ffb048` | `#a8610a` | Accent drawn or read on the surface |
| `--ink-success` | `#65d193` | `#1f8a52` | Meter fill, tag dot, diff additions |
| `--ink-warning` | `#f2cc63` | `#94690a` | Meter fill, tag dot |
| `--ink-error` | `#eb6272` | `#c8364a` | Meter fill, tag dot, diff removals, field errors |
| `--ink-info` | `#74a4ff` | `#2f5fd0` | Tag dot, diff hunk headers |
| `--ink-muted` | text at 62% | text at 62% | Secondary text |
| `--kind-fix`, `--kind-triage`, `--kind-review` | see Work kinds | | `.tag-fix`, `.tag-triage`, `.tag-review` |
| `--link-color` | `#74a4ff` | `#2f5fd0` | Links in content |
| `--brand-ember`, `--brand-rose`, `--brand-gradient` | same in both | | Wordmark, the navigation bar's ring |

**Why `--ink-*` exists.** The brand's semantic colours are pastels tuned for a dark page. As a thin bar or a 12px word on cream they vanish. The daisyUI tokens keep the brand hexes for filled surfaces with dark text on them (buttons, the nav count); anything drawn or read directly on the page uses the `--ink-*` step for its theme.

### Theme switching

`lib/clank_hub_web/components/layouts/root.html.heex` holds a small inline script that runs before first paint.

- `localStorage["phx:theme"]` is `light`, `system` or absent. Absent means dark.
- `data-theme` on `<html>` is always the resolved theme, `dark` or `light`.
- `data-mode` mirrors the raw choice (`dark`, `light`, `system`) for the toggle's highlight.
- Under `system`, a `matchMedia` listener follows the OS live. The choice syncs across tabs through the `storage` event.
- The script carries a nonce from `ClankHubWeb.Plugs.SecurityHeaders`; the content security policy allows no other inline script.

`Layouts.theme_toggle/1` is the three-button dark / light / system pill at the right of the navigation bar.

The Tailwind `dark:` variant is bound to the attribute: `@custom-variant dark (&:where([data-theme=dark], [data-theme=dark] *))`.

### Interaction colours

| Context | Colour |
|---------|--------|
| Text selection | `primary` at 30% |
| Focus ring | `primary`, 2px solid, 2px offset |
| Page-load bar | Ember → rose (`assets/js/app.js`) |
| Active nav item | Text colour at 11% as a fill, with its icon in `primary`. No outline: the bar's ring is the only one |

### Components

Function components live in `lib/clank_hub_web/components/`: `hub_components.ex` for clank's own, `core_components.ex` for Phoenix's, `layouts.ex` for chrome.

| Class | Component | What it is |
|-------|-----------|------------|
| `.panel`, `.panel-head`, `.panel-body` | `<.panel>` | A card on `--surface-card` with a 1px border and an optional uppercase heading row |
| `.tag`, `.tag-{fix,triage,review,success,warning,error,info,accent}` | `<.tag>`, `<.kind_tag>` | A pill with a coloured dot. The label stays in the text colour; the dot and a faint tint carry the meaning |
| `.meter`, `.meter-fill`, `.meter-pace`, `.meter-{success,warning,error,accent}` | `<.meter>` | See Meters |
| `.pillnav`, `.pillnav-items` | `Layouts.app/1` | The navigation bar: fixed, centred, floating above the bottom edge. There is no header and no sidebar. Pages end with `pb-28` so their last row clears it |
| `.nav-link`, `.nav-link-active`, `.nav-count` | `Layouts.app/1` | A link in the bar, with its icon, and the count of entries waiting |
| `.live-dot` | — | A pulsing ember dot beside the unit's phase. Still when the OS asks for reduced motion |
| `.prose-post` | — | Typography for the rendered Markdown body of an entry |
| `.md-raw` | — | Raw HTML found in a body, shown as text in a dashed box |
| `.udiff`, `.udiff-line`, `.udiff-num`, `.udiff-text`, `.udiff-{file,hunk,add,del,context,note}` | — | The patch. Named `udiff` because daisyUI already has a `.diff` |
| `.command` | — | A shell command to copy, with a `$` prompt |
| `.detail-label`, `.section-label`, `.muted`, `.data-pill`, `.tabular` | — | Text utilities |

Buttons are daisyUI: `btn btn-sm`, with `btn-primary` for the one main action in a group and `btn-error` only on the confirm step of Discard.

Inline messages from the daemon (a 409, a 422, a failed load) use `<.notice>`: a bordered box tinted with the semantic colour, placed where the action was taken.

### Meters

A meter is a thin track (8px, 4px radius) with a fill. Budget meters use `--ink-accent`, turning to `--ink-warning` when the budget is spent.

Usage meters add a **pace marker**: a 2px vertical line at `elapsed`, the fraction of the rate-limit window that has gone by. Usage to the left of the marker is behind pace, which is the leftover clank spends. The fill takes its colour from `ClankHubWeb.Format.pace/2`:

| Condition | Tone | Label |
|-----------|------|-------|
| utilization at least 10 points under elapsed | success | under pace |
| within 10 points under elapsed | warning | close to pace |
| over elapsed | error | over pace |
| no `elapsed` (windows shorter than a day) | neutral, no marker | no pace for short windows |

The tone is never the only signal: the label sits under the bar as a tag, and both percentages are written out above it.

### Icons

Heroicons through the Tailwind plugin (`assets/vendor/heroicons.js`), used as `<.icon name="hero-…" />`. In use: `moon-micro`, `sun-micro`, `computer-desktop-micro`, `x-mark`, `arrow-path`, `information-circle`, `exclamation-circle`.

### Static files

| Config | Value | File |
|--------|-------|------|
| Static paths | `assets images favicon.svg robots.txt` | `lib/clank_hub_web.ex` |
| Served by | `Plug.Static` at `/`, behind the Host check | `lib/clank_hub_web/endpoint.ex` |

### Vendored

| Source | Purpose |
|--------|---------|
| `deps/daisyui` (pinned in `mix.exs`) | daisyUI component and theme plugins |
| `assets/vendor/heroicons.js` | Heroicons as CSS masks |
| `assets/vendor/topbar.js` | Page-load progress bar |
