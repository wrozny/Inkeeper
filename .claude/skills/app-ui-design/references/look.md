# Look: tokens, colour, type, motion

If the project has a theme or a design system, use it and skip the values below. They are a quiet default for working tools, taken from Shive, in which the content is the only thing with colour. A few greys and signal colours are slightly stronger than in Shive, so that they also pass on selected surfaces.

![Shive in light](images/board-light.png)
![Shive in dark](images/board-dark.png)

## Tokens

| Token | Light | Dark | Use |
| --- | --- | --- | --- |
| `board` | `#eff0f3` | `#141518` | Background of the main area |
| `panel` | `#f8f8fa` | `#1b1c20` | Bars, panels, dialogs |
| `card` | `#ffffff` | `#232529` | Objects, menus, toasts |
| `field` | `#ffffff` | `#111215` | Text input, select |
| `border` | `#dcdde3` | `#303238` | Lines of 1 px |
| `text` | `#1b1c20` | `#ececf0` | Text, main button, focus ring |
| `muted` | `#5a5c67` | `#a6a8b3` | Names of sections, counts, icons |
| `error` | `#b0272f` | `#f58a8d` | Errors, questions to the user, destroying data |
| `warning` | `#8f6b00` | `#f2cf4a` | Icons for what needs a second look |
| `info` | `#2466c2` | `#78aef5` | Icon of neutral messages |
| `hover`, `selected`, `pressed` | `text` at 7, 12, 18 % | the same | Overlays on any surface |
| `scrim` | black at 50 % | the same | Behind dialogs |

Sizes: text 13 px, small 12 px, title 18 px, radius 8 px (6 px for fields and what lies inside of something, 4 px for tooltips and check marks), control 32 px, menu row 28 px, bar 52 px. Durations: 120 ms for states, 160 ms for things that move.

For the web, the same as CSS:

```css
:root {
  color-scheme: light dark;
  --board: light-dark(#eff0f3, #141518);
  --panel: light-dark(#f8f8fa, #1b1c20);
  --card: light-dark(#ffffff, #232529);
  --field: light-dark(#ffffff, #111215);
  --border: light-dark(#dcdde3, #303238);
  --text: light-dark(#1b1c20, #ececf0);
  --muted: light-dark(#5a5c67, #a6a8b3);
  --error: light-dark(#b0272f, #f58a8d);
  --warning: light-dark(#8f6b00, #f2cf4a);
  --info: light-dark(#2466c2, #78aef5);
  --hover: color-mix(in srgb, var(--text) 7%, transparent);
  --selected: color-mix(in srgb, var(--text) 12%, transparent);
  --pressed: color-mix(in srgb, var(--text) 18%, transparent);
  --radius: 8px; --control: 32px; --quick: 120ms; --glide: 160ms;
  font: 13px/1.4 system-ui, sans-serif;
}
button, input, select, textarea { font: inherit; color: inherit; }
::placeholder { color: var(--muted); opacity: 1; }
/* The choice of the user; without it the system decides. */
:root[data-theme="light"] { color-scheme: light; }
:root[data-theme="dark"] { color-scheme: dark; }
/* A state is laid over whatever surface the control has. */
.press { position: relative; }
.press::after { content: ""; position: absolute; inset: 0; border-radius: inherit;
  pointer-events: none; transition: background var(--quick); }
.press:hover::after { background: var(--hover); }
.press[aria-selected="true"]::after, .press[aria-pressed="true"]::after { background: var(--selected); }
.press:active::after { background: var(--pressed); }
:focus-visible { outline: 2px solid var(--text); outline-offset: 0; }
@media (prefers-reduced-motion: reduce) { * { transition: none !important; animation: none !important; } }
```

On the web use 14 px for text if people mostly read, and 16 px in fields on phones, because smaller ones make the browser zoom in.

## Colour

- **The frame is monochrome, the content may be colourful.** Colour then always means something. The main button is the text colour inverted: the strongest contrast on the screen without a brand colour.
- **Each signal colour has one job.** If red means *an agent waits for you* and also marks a category, neither is seen any more.
- **Colour never stands alone.** A dot has a name beside it, a signal has an icon with a name.
- **Categories** get hues of the same lightness and strength, for example `oklch(0.6 0.13 <hue>)` in light and `oklch(0.76 0.13 <hue>)` in dark, as a small dot rather than as the background of the card. The hue follows the thing, not its place in the list, so nothing changes its colour when the list does. About a dozen hues are the most people can tell apart; the name does the rest.
- **A product with a brand** can use its colour for the main button and the selection. Keep it to these two.

## Depth

Surfaces get lighter towards the user, in both themes: board, panel, card. Lines of 1 px separate, and shadows are only for what really floats above the content: toasts, a floating button, dragged objects. In dark mode the step in lightness does the work, because shadows are hardly visible there.

## Type

- The system font of the platform, in two weights: 400, and 600 for headings.
- Three sizes are enough for a working tool: small for names and counts, body, title. Another level of hierarchy comes from weight or `muted`, not from another size.
- The name of a section is small and muted, its content is normal. The content is what people read; the name only helps to find it.
- Sentence case. Capitals with wide spacing read slowly and look like decoration.
- Numbers that are compared below each other use tabular figures.

## Icons

- One set with one stroke width, 16 px, in `muted`, in `text` where they are the only label.
- An icon stands in front of a text if it helps to find the row again. A menu in which every row has an icon because the others have one is only noisier.
- Icons without text only where everybody knows them, always with a tooltip.

## Motion

- States change in 120 ms, things move in 160 ms with ease-out. Slower feels heavy in a tool that is used all day.
- Motion shows where something came from or went to: a new card rises into its place, the others glide down. It never delays the next action and never plays for its own sake.
- Nothing moves while the app is idle.

## Dark theme

- It has its own values. Inverting the light ones gives grey text on black and glaring colours.
- Follow the system, and let the user choose otherwise.
- Look at every screen in both. Usually forgotten: icons, borders of fields, selection in text, scroll bars, images with a white background.

## Checking contrast

```
python scripts/contrast.py 5a5c67/ffffff 5a5c67/ffffff+1b1c20@12
python scripts/contrast.py --min 3 8f6b00/ffffff+1b1c20@12
```

A pair is foreground/surface; `+colour@percent` adds the overlay of a state. Check muted text and signal colours on *selected* surfaces first. That is where a palette that looks fine usually fails.

## Making it its own

The defaults give a calm tool, not a character. If the product should be recognisable, choose one element that carries it – the logo, one accent, the way the main object is drawn – and leave the rest quiet. Take that element from the world of the product, not from fashion.
