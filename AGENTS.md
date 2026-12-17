# OpenStageRGB UI & Architecture Governance

## Stack & Scope
- **Frontend:** Dependency-free vanilla HTML/CSS/JS (`ui/index.html`, `ui/styles.css`, `ui/app.js`, `ui/stage.js`, `ui/timeline.js`) served via Tauri v2 (`src-tauri/tauri.conf.json`).
- **Backend:** Rust / Tauri v2 (`src-tauri/src/`). Do not alter IPC command names or payload contracts without updating both sides.
- Do not introduce frontend bundlers, Tailwind, or framework dependencies unless explicitly requested.

## Visual Identity ("Hardware DMX Console")
- Use the two-tier W3C DTCG design tokens defined in `ui/tokens.json` and mirrored in `ui/styles.css` (`:root`).
- **No raw colors:** All CSS rules outside the Tier 1 primitive block in `ui/styles.css` MUST consume semantic CSS custom properties (`var(--...)`). Inline `style=` attributes in `ui/index.html` are forbidden.
- **No AI-slop aesthetics:** Avoid decorative purple/indigo gradients, unrequested neon box-shadow halos, and multi-variant component drift ("one component per job"). Reserve bright colors strictly for hardware telemetry, cues, and stage/LED zone previews.
- **Strict spacing & radii:** Use the `--space-*` (4/8 px) and `--radius-*` tokens consistently. Use tabular numerals (`font-variant-numeric: tabular-nums`) for telemetry, BPM, timers, and offsets.

## Accessibility & Internationalization (WCAG 2.1/2.2 AA)
- **Contrast:** Every semantic text/surface token pair must achieve `>= 4.5:1` (`>= 3.0:1` for UI control borders and focus rings).
- **Non-color cues (SC 1.4.1):** Never encode connection state, errors, or beat hits by color alone — pair dots/LEDs with text badges (`LIVE`/`OFFLINE`, `HIT`/`BOOM`/`IDLE`).
- **Semantics & Keyboard:** Keep exactly one `<main>` landmark, valid `<h1>` -> `<h2>` -> `<h3>` headings, WAI-ARIA tablists (`ArrowLeft`/`ArrowRight`/`Home`/`End`), accessible modal focus traps + Escape + focus restoration, and visible `:focus-visible` outlines everywhere. Never call `.blur()` to strip keyboard focus.
- **Logical CSS & Reduced Motion:** Use CSS logical properties (`margin-inline-*`, `padding-inline-*`, `border-inline-*`, `text-align: start/end`) exclusively and keep `@media (prefers-reduced-motion: reduce)` intact.

## 5-State UI Matrix & Reliability
- Every data view and async action must cleanly handle **Ideal**, **Loading** (`aria-busy` + disabled button / skeleton), **Empty** (actionable CTA), **Error** (actionable message / Retry, zero silent `.catch(() => {})`), and **Overflow** states.
- Validate user input inline (`aria-invalid` + `.field-error`) before dispatching IPC writes, and guard destructive deletions (shows, devices, timeline clips) behind the confirmation modal (`confirmAction`).

## Mandatory Verification Gate
Before finishing any frontend or Rust change, run both:
```powershell
node scripts/ui-quality-gate.mjs
Set-Location src-tauri; cargo test --lib; cargo check
```
Both must exit `0` with zero errors.
