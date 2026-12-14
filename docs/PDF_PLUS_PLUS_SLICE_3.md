# PDF++ · Slice 3 — Professional measurement annotations

**Build plan** · Start from main after Slice 2 and the release-launcher fix. No separate Slice 1 dependency. Follow AGENTS.md and Ponytail: reuse existing annotation primitives and settings; no new dependencies.

## Objective

Produce clean, legible architectural measurements that look like dimensions rather than generic comments. Set a preferred style once, measure repeatedly, and get the same appearance after saving, reopening, printing or viewing the PDF elsewhere. Never change the measured geometry, scale or numerical reading merely to alter its appearance.

## Proposed defaults and controls

| Setting | Default | Range / choices |
|---|---|---|
| Stroke colour | Existing blue (#0078D6, approximately) | Existing colour picker |
| Stroke width | 0.75 pt | 0.25–3 pt, step 0.25 |
| Caption size | 10 pt | 6–24 pt, step 1 |
| Distance line endings | Architectural ticks | Tick (Slash), open arrow, closed arrow, none |
| Caption position | Inline, upright | Inline or above |
| Signed distance line offset | 0 pt | -72 to +72 pt, step 1 |
| Extension beyond dimension line | 3 pt when offset is nonzero | 0–12 pt |
| Gap from measured points | 0 pt | 0–6 pt; must be less than absolute offset when offset is nonzero |

These are proposed product defaults, not PDF format limits. All sizes are physical paper points (1/72 inch), not screen pixels or real-world scaled lengths. Convert to PDF user-space units respecting the page's UserUnit and then to screen coordinates for the preview. Retain Slice 2's metric units, decimal precision, snapping and calibration. Hide distance-only controls for perimeter and area. Preserve inherited area/perimeter caption placement and polygon fill behaviour for now.

## Current implementation on main

- `crates/ui-egui/src/tools/measure_ui.rs`: `finish` creates an `Edit::AddMeasurement(NewMeasurement)` using a hardcoded blue generic Style; `paint` uses an independent theme-coloured preview and inline caption gap. The panel already has saved measurements and scale controls.
- `crates/measure/src/lib.rs`: `NewMeasurement` already carries a generic Style; `add` writes standard measurement annotations, `/Measure`, `PCMeasureValue`, and a distance `/Line` with two open arrows, `/Cap true`, `/CP /Inline`. Its geometry is the source of the numerical reading.
- `crates/annot/src/types.rs`: existing Style and LineEnding (including Slash).
- `crates/annot/src/appearance/symbols.rs`: existing line_layout handles `/LL`, `/LLO`, `/LLE`, `/CP` and `/CO`, inline gaps and short dimensions, with a fixed 10 pt caption.
- `crates/annot/src/appearance.rs`: draw_line, point_reach and finish_appearance handle saved appearance and bounds; the latter also uses a fixed 10 pt measurement caption. Imported measurements with unsupported appearance semantics are deliberately preserved.
- `crates/ui-egui/src/app/settings.rs`: MeasurementPrefs already persists display and snapping preferences. Extend this existing mechanism, not a second settings store.

## Build order

### 3A · Measurement-specific style and persistence

Add a compact validated appearance model, reusing generic Style for colour and width and existing LineEnding for end markers. Add optional measurement-specific appearance data to creation/restyling inputs; update all constructors and command/automation adapters together. Preserve existing callers' behaviour when appearance is omitted, including radius, diameter and angle tools. Keep serialization backwards-compatible and avoid changing generic annotation limits.

Store one active measurement appearance preference with existing settings. Missing settings default individually; reject non-finite/out-of-range values on commands and sanitize malformed stored values. Provide Reset to defaults. Changes to default style apply to subsequent measurements across tabs and survive restart; they never dirty or restyle existing PDFs. A named preset library is not needed.

### 3B · Saved PDF appearance

Reuse existing PDF line ending values (`/LE`, including `/Slash`), `/C`, `/BS /W`, `/Cap`, `/CP`, `/LL`, `/LLO` and `/LLE`. Define offset as the perpendicular distance from the original measured line to the dimension line, positive to the left of the first-to-second point direction in PDF space. Map it to existing line_layout semantics: signed LL magnitude = abs(offset) minus the gap, LLO = gap; for zero offset suppress leaders and ignore extension settings. Do not shift `/L` or `/Vertices`. Keep the measured endpoints and `/Measure` unchanged.

Reuse existing caption text sizing/encoding machinery; add one bounded optional private measurement caption-size key if no suitable interoperable property exists. Use it for the text matrix, inline gap, fallback placement and bounds, with 10 pt legacy fallback. Cover distance, perimeter and area caption size, without applying distance-only geometry to other tools. Standard line captions and imported annotations must retain their behaviour.

Extend existing appearance geometry to include stroke, end markers, extension lines and caption reach in `/Rect` and `/AP /N` BBox. Ensure small and diagonal dimensions remain legible, do not produce reversed text or clipped ticks, and use the existing short-span above-line fallback. Render/save native PDF annotations rather than flattened marks, overlay-only UI or separate text annotations. Preserve existing measured-value metadata, annotation intent and comments.

### 3C · Appearance UI and matching preview

Add a compact collapsible Appearance section to the Measure panel. Common controls: colour, width, text size and distance end style. Put offset, gap, extension and caption placement behind a small advanced disclosure. Use existing UI components and theme tokens; preview uses the selected annotation colour. Display pt explicitly. Keep the panel usable at its minimum width and keep calibration and saved measurements accessible without horizontal clipping.

Reuse the existing point-resolution, page transforms and line-layout logic. Where necessary expose a small pure geometry helper from the lower annotation layer for the preview; no dependency from annotation to egui and no parallel geometry engine. Use the same text metrics or equivalent measured label extents in both preview and PDF, with consistent stroke, markers, offset and short-span fallback. Keep snap markers distinguishable from the annotation style. Calibration continues to use its temporary overlay, independent of saved style.

A style change during measurement updates preview only. Committing produces one existing document edit. Escape discards the unfinished measurement; style preference changes alone do not create PDF edits. Reversing point order must keep text upright, with documented signed offset behaviour. Zoom never changes paper size.

### 3D · Restyle selected measurements

Reuse the saved-measurement list and existing annotation selection/properties flow. Provide an explicit Apply appearance to selected measurement action; do not apply changes automatically to existing marks. Load the selected annotation's actual appearance before editing it, rather than replacing it with current preferences. Changing appearance is one undoable command; use existing edit queue and permissions. Apply only to supported PDF++/PdfCraft-authored distance, perimeter and area measurements. Preserve unsupported/imported annotation appearance streams and explain if restyling is unavailable. Keep numeric labels, points, calibration, comments, author and measurement IDs unchanged. Existing measurements lacking new metadata remain valid; no migration on open. Keep normal annotation editing unaffected.

## Acceptance tests

| Scenario | Required result |
|---|---|
| 1:100 plan, 60 mm span | Reads 6000 mm before and after restyling; area/perimeter readings and CSV unaffected. |
| 0.5 and 2 pt lines, 8 and 18 pt captions | Stroke width and text size change independently, including inline gap and saved appearance. |
| Ticks, arrows and none | Both distance ends match selected style; generic line annotations and circular measurements remain unchanged. |
| +12 and -12 pt offsets | Dimension lies on intended side, extension gap and overrun correct, measured endpoints unchanged. |
| Zero offset | No phantom leaders; no displacement. |
| Very short, vertical, diagonal and reversed spans | Upright readable caption, no negative stroke, no clipping. |
| Zoom, rotated/cropped pages and non-default UserUnit | Physical annotation sizes remain stable; preview and saved geometry agree. |
| Area and perimeter | Colour, width and caption size work; no irrelevant distance-only settings. |
| Save, close, reopen, independent viewer / print | Annotation appearance, numerical value and style survive; no dependency on PDF++ UI overlay. |
| Change default, open another document, restart | New marks use saved preference; existing marks retain their style and no scale leaks. |
| Restyle, Undo, Redo; restricted or imported PDF | One reversible edit; denied/unsupported requests leave annotation unchanged. |
| Invalid settings and extreme input | No NaN/Inf in PDF, no unbounded geometry, no loss of existing appearance. |
| Narrow measurement panel and keyboard navigation | Controls reflow or scroll vertically, no clipped inputs or keyboard trap. |

## Checks and local workflow

Extend existing `crates/measure/src/tests.rs`, annotation appearance tests, engine edit tests and the measure UI/control integration tests. Test geometry and invariants rather than arbitrary exact implementation constants. Run formatting, focused tests and clippy for changed crates as specified in AGENTS.md; run layering/parity/i18n checks if touched. Inspect saved PDFs with an independent viewer during Windows acceptance. Report anything not run. Build locally with the existing release launcher:

```powershell
git pull
.\run.ps1
```

Do not clean Cargo, change profiles, update dependencies or rerun OCR downloads for this slice.

## Out of scope

No new PDF engine, snapping rewrite, scale redesign, geometry export, quantity grouping, annotation template library, custom fonts, drag handles for dimension offsets or unrelated generic markup redesign. Slice 4 owns construction takeoff quantities. Finish Slice 3 when professional saved annotations, the live preview, reusable preferences and explicit restyling agree.
