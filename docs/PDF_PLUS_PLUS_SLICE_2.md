# PDF++ · Slice 2 — Measurement workflow

**Build plan** · Starts from Slice 0 on main. No Slice 1 dependency.

## The workflow to optimise

Open a roof plan. Click **Calibrate**, pick the ends of a dimension marked 6000, type **6000** and press **Enter**. The line disappears. The scale stays visible. Pick two more points and read **4250 mm**. Keep measuring without returning to the panel.

The app remembers how Peter likes to measure. The drawing owns its scale. Opening a different job must never inherit the previous job's calibration.

## Defaults

Preserve the existing measurement tools and keep the common path short.

| Setting | First run | Scope |
|---|---|---|
| Distance and perimeter | mm, 0 decimal places | User preference |
| Area | m², 2 decimal places | User preference |
| Known length entry | mm, explicit unit beside the field | Calibration only |
| Snapping | Off, existing target types, 6 screen pixels | User preference |
| Calibration extent | Current page, with an advanced region option | PDF viewport |
| After calibration | Resume the last measurement tool, otherwise Distance | Current session |

Keep **mm** and **m** readily available. Preserve access to other supported units. Changing length units must convert the value. A 6000 mm span becomes 6 m. Do not change print settings, page sizes or unrelated app units. A drawing's scale factor is independent of display precision.

## Starting point before Slice 2

- `crates/ui-egui/src/tools/measure_ui.rs` already owns the panel, pointer handling, snapping, scale fields and pending edits. The two-point tool fills the paper distance and cancels. The user still has to navigate the other fields. Ratio selection applies immediately and forces metres. The initial view starts in inches with two decimals.
- `crates/measure/src/lib.rs` already has `Scale::calibrate`, `Scale::ratio`, reading calculations and viewport lookup. The fallback uses two decimals. The last matching viewport wins, so a new full-page scale can mask an existing detail scale.
- `crates/measure/src/snap.rs` and the UI already extract vector geometry with bounded work. Reuse the existing background path for large plans.
- Use the existing settings store, document edit queue, Undo and PDF save path. No new service, dependency, sidecar or measurement engine.

## Build order

### 2A · Separate measuring from setting the scale

Keep **Distance**, **Perimeter** and **Area** together. Above them show the active scale and a **Calibrate** action. Place manual ratios, region bounds, naming and less-used options behind **Scale settings**. Keep the live reading prominent and the saved list and CSV export accessible.

Resolve the scale at the first picked point. Before picking, indicate when a page has multiple scales. Never imply a single ratio applies to every detail. Distinguish actual paper size from an explicitly calibrated 1:1 drawing. On an unscaled page show **Paper size only · Calibrate**. Allow deliberate paper measurements without presenting them as real-world dimensions.

**Check** · Selecting a tool, opening settings or browsing presets makes no PDF edit. Changing tabs or pages cannot carry a temporary line or stale scale across drawings.

### 2B · Two clicks, one number, Enter

1. Calibrate clears the unfinished preview and prompts for the first point, then the second. Show a temporary line and use the same targeting as Distance.
2. After the second point, focus and select the known-length field automatically. Accept positive finite decimal values. Show the unit beside the number. Enter confirms once, even if the canvas also handles Enter.
3. Calculate from both original PDF user-space points using the existing calibration maths. Never derive scale from screen pixels or rounded text. Show the resulting ratio where meaningful. Keep a separate direct 1:N option for known scales with explicit confirmation.
4. Commit one `Edit::SetMeasurementScale` through the existing edit path. Never create a measurement annotation for the calibration line. Refresh the scale display after successful commit, Undo and Redo. Resume measuring.
5. Escape at any stage discards the draft and restores the previous tool and scale. Zero-length baselines, invalid numbers and cross-page picks cannot commit. Disable writes when annotation permissions prohibit them and explain why.

**Guardrail** · If applying to the entire page would mask existing regional scales, warn before committing and offer the existing region controls. Never change another page or rewrite old measurements automatically. Saving and reopening the PDF should restore the committed scale. Closing without saving must respect the existing unsaved-changes workflow.

### 2C · Metric output and preferences

Add a small set of optional measurement fields to the existing settings structure in `crates/ui-egui/src/app/settings.rs`. Follow `app/prefs.rs` for loading and saving. Validate restored values, default missing or malformed fields individually and initialise new document views from the preferences. Changes take effect for subsequent measurements across open tabs and survive a restart without making PDFs dirty.

Use the existing scale for geometry, then convert for presentation. Apply precision once at the display boundary. For area, square the conversion factor. Keep the live reading, saved annotation label and measurement list consistent for newly created measurements. Verify CSV values and unit labels remain paired and preserve export precision. Existing PDF annotations retain their own values and units.

Never persist a global drawing ratio, calibration points, pending input, selected viewport, hover state or geometry cache. Test the uncalibrated fallback and the ratio picker explicitly. Changing only `MeasureView::default` would miss both.

### 2D · Snap reliability and regression checks

Use one point-resolution path for calibration and measurement. The marker, preview and committed point must agree. Preserve Shift constraints, Backspace, Escape and polygon completion. If Shift moves a point away from a snap target, remove the misleading marker. Keep the hit radius consistent on screen across zoom levels.

While geometry is loading, show the existing busy state and prevent a silent unsnapped click. Allow snapping to be switched off immediately. With a scan or no usable paths, allow manual picks and explain that no vector targets are available. Invalidate stale geometry on page or document changes.

## Acceptance tests

| Scenario | Expected result |
|---|---|
| Calibrate a 60 mm paper line as 6000 mm | 1:100. A separate 42.5 mm paper span reads 4250 mm. |
| Same drawing, 60 × 40 mm rectangle on paper | Perimeter 20000 mm and area 24.00 m². |
| Direct 1:100 versus two-point calibration | Same readings at 25%, 100% and 400% zoom, on rotated and cropped pages and with non-default PDF UserUnit. |
| Escape, invalid entry, duplicate points, restricted PDF | No scale change, annotation or Undo entry. |
| Apply, Undo, Redo, save and reopen | Exactly one calibration edit. Previous scale restored on Undo. Saved scale survives reopening. |
| Two tabs, two pages and a regional detail | No scale leakage. No silent override of detail scales. |
| Restart after changing units, precision and snap options | Preferences return. A fresh unscaled file still shows paper size only. |
| Large CAD sheet and image-only scan | Responsive pointer, accurate visible snap targets where available, usable manual fallback. |

Extend existing measurement tests in `crates/measure/src/tests.rs`, the UI module and `crates/ui-egui/tests/it/control.rs`. Replace the old metre-only preset expectation with equivalence checks in both mm and m. Run focused Cargo tests and formatting checks after each step. Finish with a Windows smoke test using a dimensioned vector plan and a scan.

## Scope boundary

New distance labels sit upright at the midpoint of the leader in preview and saved PDFs, with a gap in the stroke. Slice 2 ends when calibration, repeated measurements and preference restoration work together. Leave leader controls, ticks, independent text size, offsets and saved appearance presets for Slice 3. No batch calibration across sheets or changes to the general annotation editor.
