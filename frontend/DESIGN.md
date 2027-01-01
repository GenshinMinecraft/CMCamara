# CMCamara Console — NSH Design Standards

The console is an NSH TSX app (Web target for production, packaged by
`nsh package --target web` and served by the Rust backend from its own origin).
Its visual language follows the NSH gallery: a quiet sidebar workspace, token-only
color, one card surface, one popup treatment, restrained motion.

## Foundations

- **Theme.** shadcn semantic tokens from the default NSH theme; the app adds
  `success` / `warning` (with `-foreground` pairs) in `nsh.json` `theme.cssVars`.
  No raw hex outside the theme; data colors come from badges driven by state.
- **Type.** System font; steps `text-xs` (11–12pt metadata), `text-sm` (body),
  `text-base` (page title). Weights: medium for labels, semibold for titles.
  Monospace never appears in interface copy.
- **Spacing.** Tailwind steps only (`gap-1` parts, `gap-2` related controls,
  `gap-3` groups, `gap-4` sections, `p-4` card padding).
- **Radius.** `rounded-(--radius)` for controls and rows, `rounded-lg` for cards
  and dialogs, `rounded-full` only for badges and status dots.
- **Density.** Desktop/web idiom: controls 28–32pt (`h-7` sm, `h-8` md), rows
  36–44pt, icon buttons square of their height.
- **Icons.** Lucide only, through `ui/icon.tsx` (SVG data URIs tinted with
  `token()`); never text glyphs or emoji.
- **Targets.** Web (desktop idiom) is the production target; `nsh run` on
  Windows previews natively. No mobile-only chrome; layouts collapse to one
  column below `lg`.

## The `ui` layer (`src/ui/`)

| Component | Wraps | Notes |
|---|---|---|
| `Icon` | Lucide SVG | `tone` maps to semantic tokens |
| `Button` / `IconButton` | `nsh/base` Button | variants: primary, secondary, outline, ghost, danger; sizes sm/md; focus-visible ring outside |
| `Field` | `nsh/base` Input | label above, error/help below; masked and multiline variants |
| `Surface` / `SectionTitle` / `Badge` / `Separator` | View | the one card look (`bg-card`, hairline border, `rounded-lg`) |
| `Dialog` | `nsh/base` Dialog | title + description + footer; desktop keeps no scrim |
| `Toaster` | timed cards | `role="status"`, auto-dismiss 3.2s |

Feature screens (`src/screens/`) compose `ui` only; they never import controls
from `nsh/base` except `Slider` and `Input` inside `ui`-owned compositions, and
never write colors or radii.

## State inventory

Every screen covers: empty (no accounts / no cameras / no selection), loading
(登录中, 正在加载), error (login error, load banner with retry, gateway lastError),
disabled (offline camera, no-PTZ model, muted volume), and destructive
confirmation (`AlertDialog` for account deletion).

## Motion inventory (verified on `--target windows` where noted)

| Change | Motion | Reduced motion |
|---|---|---|
| Button / row hover | background wash, `duration-150` ease-out, no layout change | `motion-reduce:transition-none` → instant |
| Button press | deepen wash (`active:bg-accent` / `bg-primary/80`); rows deepen, never scale | instant |
| Login error appears | text appears in place; field border switches to destructive instantly (validation is about correctness, not choreography) | instant |
| Dialog open / close | `animation="fade"` on `nsh/base` Dialog; focus moves in, returns to trigger | instant |
| Toast appear / leave | card fixed in stack, auto-dismiss; no slide (web target keeps overlays quiet) | instant |
| Selected camera | row background switches to `bg-accent` with 150ms wash; selection is persistent state, not motion | instant |
| Player phase change | badge text + tone swap; no per-tick animation (phase updates arrive many times a second) | n/a |
| PTZ press and hold | border + wash switch to primary while held (`active` state); release returns | instant |
| Gateway start / stop | button `busy` state dims and keeps size; badge follows phase | instant |
| Sidebar theme toggle | whole palette switches via `setColorScheme`; tokens resolve natively | instant |

Nothing moves without a reason; no ambient animation, no shaders.

## Verification

- `nsh check`, `nsh build` (no unknown-class warnings), `nsh test` headless, and
  `nsh test --target windows` with screenshots (`login-light.png`,
  `login-dark.png`) for the login surface in both appearances.
- The workspace surface needs a live backend for real data; visual review there
  is pending integration (see README-integration notes in the final report).
