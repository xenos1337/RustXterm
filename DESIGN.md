# RustXterm design language

Structure and features follow MobaXterm (session tree, SFTP side panel, tabs,
MultiExec, monitoring bar, session settings window). The *look* is modern and
minimal, in the spirit of Ghostty, Windows Terminal, Termius and Warp:
the terminal is the hero, chrome recedes.

## Principles
- Flat surfaces separated by tone, not by borders. Use a 1px subtle border only
  where two surfaces of the same tone meet.
- Terminal background == window background: the terminal blends into the app.
- Generous but compact spacing on an 8px grid (4px for tight spots).
- One accent color, used sparingly (focus, active tab, primary button, selection).
- Line icons, monochrome, tinted with the text color; accent on hover/active.
  Session types get a small colored tint so they stay distinguishable.
- No gradients, no glossy/3D icons, no heavy shadows (one soft shadow for
  popovers/menus only).
- Native OS windows for dialogs, styled with the same tokens.

## Tokens (implemented in `src/theme.rs`; always use the constants, never literals)
| Token | Value | Use |
|---|---|---|
| `BG_BASE` | `#16161C` | window + terminal background |
| `BG_SURFACE` | `#1C1C23` | sidebar, tab bar, status bar |
| `BG_ELEVATED` | `#24242D` | menus, popovers, dialogs, cards |
| `BG_HOVER` | `#2A2A34` | hovered rows/buttons |
| `BG_ACTIVE` | `#2D3550` | selected row / active tab fill |
| `BORDER` | `#2B2B35` | hairline separators (1px) |
| `TEXT` | `#E4E4EA` | primary text |
| `TEXT_DIM` | `#A0A0AD` | secondary text |
| `TEXT_MUTED` | `#6C6C78` | hints, placeholders, disabled |
| `ACCENT` | `#7AA2F7` | focus ring, active indicators, primary buttons |
| `GOOD` | `#9ECE6A` | connected, success |
| `WARN` | `#E0AF68` | warnings, MultiExec banner |
| `BAD` | `#F7768E` | errors, disconnected, destructive |

Radii: controls 6px, cards/panels 8px, dialogs 10px, pills/tabs 6px.
Heights (compact, Discord Phoenix / Zed density): top bar 36px, tab 28px,
tree/list row 24px, status bar 24px, buttons and inputs 26px, icon buttons 24px.

## Typography
- UI: Segoe UI Variable / Segoe UI, 12px regular (small 11px); section titles 11px
  semibold uppercase with letter spacing in `TEXT_MUTED`; headings 16–24px semibold.
- Icons: 14px in rows/tabs/status bar, 16px in toolbars.
- Terminal: default font Cascadia Mono (fallback JetBrains Mono, Consolas, Hack),
  13px, with 8px padding around the grid.

## Icons (`src/icons.rs`)
- Lucide-style outline icons on a 24×24 grid, 1.75px stroke, round caps/joins,
  drawn in `TEXT_DIM` by default; `ACCENT`/`TEXT` when hovered or active.
- Session-type tints: SSH `#9ECE6A`, Telnet `#7DCFFF`, RDP `#7AA2F7`, VNC `#BB9AF7`,
  FTP/SFTP/S3 `#E0AF68`, Serial `#FF9E64`, Shell `#A0A0AD`, WSL `#FF9E64`, File `#E0AF68`.

## Components
- **Top bar** (36px, `BG_SURFACE`): left = ☰ menu and search/quick-connect field
  with a search icon and `Ctrl+K` hint; middle = tabs; right = icon buttons
  (new session, split, MultiExec, tunnels, settings) with tooltips.
- **Tabs**: rounded 6px pills; inactive = transparent with `TEXT_DIM`; hover =
  `BG_HOVER`; active = `BG_ACTIVE` + `TEXT` + 2px accent underline; status dot
  (green/amber/red) + session icon + title; close button appears on hover.
- **Sidebar** (`BG_SURFACE`): slim icon rail (Sessions, Files) + panel. Tree rows
  24px, folder chevrons, session-type tinted icon, name, muted host on hover.
- **Home**: centered, airy: app mark, "Start local terminal" (primary) and
  "Recover previous sessions" (secondary) buttons, a large search field, recent
  sessions as compact cards in a 3-column grid.
- **Status/monitoring bar** (26px, `BG_SURFACE`): segments separated by space
  (not boxes): icon + value in `TEXT_DIM`; CPU sparkline in `ACCENT`; values turn
  `WARN`/`BAD` past thresholds.
- **Buttons**: primary = `ACCENT` fill with dark text; secondary = `BG_ELEVATED`
  fill; ghost = transparent with hover fill. All 26px high, 6px radius.
- **Inputs**: `BG_BASE` fill, 1px `BORDER`, accent border on focus, 6px radius.
- **MultiExec**: thin `WARN`-tinted banner with icon, message and two buttons;
  panes with a small header and the exclude checkbox.

## Motion (`src/motion.rs`; never hand-roll timings)
Quiet and quick, like Discord Phoenix / Zed: motion confirms what happened, it
never performs. If you notice an animation, it is too big.
- Durations: `motion::FAST` 100ms (hover/press colour), `motion::NORMAL` 160ms
  (fades, popups, toasts, indicators), `motion::MODAL` 200ms (dialogs).
- Easing: ONE curve for everything, `motion::ease` (sine ease-in-out, like CSS
  `ease-in-out`). No overshoot, bounces, springs, spins or blur.
- Only opacity, colour, small translations (<= 8px) and small scales (>= 0.97)
  animate. Layout never jumps: animate positions with `motion::follow`.
- **Dialogs** (every modal): backdrop fades to `from_black_alpha(160)` on its own
  layer; the card slides up 8px while scaling 0.97 -> 1.0 and fading in
  (`motion::pop_in`). Closing is instant.
- **Popups** (menus, context menus, dropdowns, suggestion lists): slide down 4px
  while scaling 0.98 -> 1.0 from their top edge (`motion::animate_popups`, run once
  per frame after all UI); egui fades them in. Layers that animate themselves
  call `motion::claim`.
- **Hover/selection**: fills and text colours fade with `motion::fade_color` (90ms).
- **Tabs**: the active underline slides between tabs (`motion::follow`); a new tab
  fades in. **Sidebar**: panel content fades in place when opened or switched (its
  width never animates); the rail indicator slides; tree chevrons rotate.
- **Never animate sizes that resize a terminal** (sidebar width, bars, banners): each
  frame would send a PTY resize to the server.
- **Toasts**: rise `motion::rise` (6px) + fade in; fade out.
- **Terminal** (`terminal/smooth.rs`, settings "Smooth cursor" / "Smooth scrolling",
  both on by default): the cursor glides to its new cell (`motion::CURSOR`, 80ms,
  shorter for back-to-back moves) along a row or to an adjacent row, and snaps on
  anything bigger, when the screen scrolled or was redrawn, or under heavy output;
  a blinking cursor fades (`motion::NORMAL`, repaints capped at ~30 fps). Mouse-wheel
  scrolling eases by sub-line offsets (`motion::FAST`) and always rests on whole
  lines; wheel input sent to the application never animates. The find bar slides in
  like a popup; the visual bell is a faint flash that fades out.
- **Never animate**: terminal cell contents, text input, or numbers.
- Idle = no repaints: only request repaints while an animation is running (the
  helpers do this). `Settings.reduce_motion` turns everything off (helpers return
  end values).