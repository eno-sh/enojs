# `eno:tui` (Ratatui Widgets & Interactive Screen)

Terminal UI rendering and interactive full-screen / inline TUI applications backed by Rust's `ratatui` (`crates/eno-api/src/tui_api.rs`).

```ts
import { table, panel, render, createScreen, run, BorderType, KeyCode } from "eno:tui";
```

---

## 1. Inline Widget Functions (return `string`)

Common options supported across inline widgets: `{ colors?: boolean, color?: boolean | string, width?: number, height?: number, title?, border?, borderColor? }`.

| Function | Signature / Input | Description |
|---|---|---|
| `table` | `table(data, opts?)` | `opts`: `string[]` (columns) or `{ columns?, title?, border?, borderColor?, headerColor?, showIndex? (true), selected?, showHeader? (true) }`. |
| `panel` / `box` / `paragraph` | `(content, opts?)` | Rounded bordered box (`content` can be `string`, `string[]`, or `{ title?, lines?, content?, text?, body? }`). `opts`: `{ title?, color?, borderColor?, align?, padding?, paddingX?, paddingY?, border? }`. |
| `text` | `text(content, opts?)` | Same as `paragraph`, default borderless. |
| `block` | `block(opts, child?)` | Wraps `child` with borders, titles (`title`, `titleBottom`), and padding. |
| `gauge` / `lineGauge` | `(valOrOpts, opts?)` | Progress bar (`number` `0..1` or `0..100`, or `{ percent? | ratio? | value?, title?, label?, filledColor?, unfilledColor?, thick? }`). |
| `sparkline` | `sparkline(data: number[], opts?)` | Inline sparkline (`opts`: `{ title?, max?, color? }`). |
| `barChart` | `barChart(items, opts?)` | `items`: `Array<[label, val, color?] | { label?, value, color? } | number>` or `Record<string, number>`. |
| `tabs` | `tabs(titles: string[], selectedOrOpts?, opts?)` | Tab header row. |
| `chart` | `chart(datasetsOrOpts, opts?)` | Line/scatter/bar/area chart (`xAxis`, `yAxis`, `marker`, `graphType`, `legendPosition`). |
| `canvas` | `canvas(shapesOrOpts, opts?)` | Vector canvas (`"line"`, `"rect"`/`"rectangle"`, `"circle"`, `"points"`, `"map"`, `"label"`/`"text"`/`"print"`). |
| `calendar` / `monthly` | `(year?, month?, opts?)` | Monthly calendar (`highlightToday`, `events`, `showMonthHeader`, `showWeekdaysHeader`). |
| `scrollbar` | `scrollbar(opts?)` | `{ contentLength, position, viewportLength, orientation, ... }`. |
| `fill` / `clear` | `(opts?)` | Pattern fill or clear block. |
| `logo` / `ratatuiLogo` | `(sizeOrOpts?, opts?)` | Ratatui ASCII/Braille logo (`"small"`, etc.). |
| `mascot` / `ratatuiMascot` | `(optsOrEye?)` | Ratatui mascot (`"red"`, `{ redEyes }`). |

---

## 2. Declarative Layout Tree (`render(tree, opts?)`)

Composes full multi-pane UI trees into a rendered string (or screen frame):
- Layout nodes: `"vstack"`/`"column"`/`"col"`, `"hstack"`/`"row"` (`children`, `gap`, `constraints` using numbers, `"50%"`, `"fill"`, `"min:10"`, `"max:10"`, `"length:10"`, `{ percentage, min, max, fill }`), `"zstack"`/`"overlay"`/`"layers"`.
- Leaf nodes: `"block"`, `"table"`, `"list"`, `"gauge"`, `"lineGauge"`, `"sparkline"`, `"barChart"`, `"chart"`, `"canvas"`, `"calendar"`, `"scrollbar"`, `"fill"`, `"clear"`, `"logo"`, `"mascot"`, `"tabs"`, `"text"`, `"panel"`.

---

## 3. Interactive Terminal Control (`createScreen` & `run`)

- `terminalSize(): { width: number, height: number }`
- `stripAnsi(s: string): string`
- `createScreen(opts?): Screen` (`opts`: `{ inlineHeight?: number, alternateScreen?: boolean, rawMode?: boolean, hideCursor?: boolean }`):
  - `screen.size(): { width, height }`
  - `screen.draw(node)`
  - `screen.clear()`
  - `screen.pollEvent(timeoutMs = 50): Event | null`
  - `screen.nextEvent(timeoutMs?): Event | null`
  - `screen.close()`, `screen.isOpen(): boolean`
- `run(optsOrCallback, callback?)`: runs callback with `screen` and automatically restores raw mode / alternate screen afterwards.

### `Event` Shapes
- `{ type: "key", code: string, char?: string, kind: "press" | "repeat" | "release", ctrl: boolean, alt: boolean, shift: boolean }`
- `{ type: "resize", width: number, height: number }`
- `{ type: "focusGained" }` | `{ type: "focusLost" }`
- `{ type: "mouse", column: number, row: number }`
- `{ type: "other" }`

---

## 4. Constants

- `BorderType`: `{ Rounded, Plain, Double, Thick }`
- `Borders`: `{ All, None, Top, Bottom, Left, Right }`
- `Marker`: `{ Braille, Dot, Block, Bar, HalfBlock, Quadrant, Sextant, Octant }`
- `GraphType`: `{ Line, Scatter, Bar, Area }`
- `LegendPosition`: `{ TopRight, TopLeft, Top, BottomRight, BottomLeft, Bottom, Left, Right, None }`
- `ScrollbarOrientation`: `{ VerticalRight, VerticalLeft, HorizontalBottom, HorizontalTop }`
- `KeyCode`: `{ Enter, Esc, Tab, BackTab, Backspace, Up, Down, Left, Right, Home, End, PageUp, PageDown, Delete, Insert, Space }`
