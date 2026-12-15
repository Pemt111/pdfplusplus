//! Measure objects: page-space clicks, live readings and persistent drawing scales.
use crate::{LeftPanel, PdfCraftApp, QuickTool, comments::PageMap};
use craft::behavior::{CancelReason, Cursor, CursorIcon, DisplayOrder, ItemSource, Selection, geometry::turn_to_45, kurbo};
use craft::host::{
    Host, PickRequest, Picked, Wake, WriteIntent,
    queue::{JobQueue, Priority, QueueOptions},
};
use craft::theme::variant::Tone;
use craft::ui::{
    buttons::Button,
    canvas::{CanvasTool, ToolAction, ToolClaims, ToolContext, ToolKey, ToolPath, ToolPointer},
    choice::{Checkbox, Segmented},
    contract::{Bind, CollectionEvent, Entry, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing},
    form::{Field, SliderField},
    list::{List, ListRow},
    notices::Notice,
    pickers::{Select, UnitSelect},
    primitives::{DataWidth, DocRun, DocText, Draw, PaintShape, StrokeWidth, TextRun, glyph},
    runtime::{env::UnitKind, requests::ColorRequest},
    fonts::FontRef,
    style::DataColor,
    text::{NumberField, TextField},
};
use pdfcraft_engine::{
    Document, Edit, Style,
    measure::{self, DimensionEnding, Kind, MeasurementAppearance, NewMeasurement, PageUnit, Point, Reading, Scale},
};
// PLAN: assumed `pdfcraft_render::DocInfo` as the type of `Document::info` (pdf-canvas-w9 passes `cx.info`)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Distance,
    Perimeter,
    Area,
    Calibrate,
}
impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Distance => "distance",
            Self::Perimeter => "perimeter",
            Self::Area => "area",
            Self::Calibrate => "calibrate",
        }
    }
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "distance" => Some(Self::Distance),
            "perimeter" => Some(Self::Perimeter),
            "area" => Some(Self::Area),
            "calibrate" => Some(Self::Calibrate),
            _ => None,
        }
    }
    fn kind(self) -> Kind {
        match self {
            Self::Area => Kind::Area,
            Self::Perimeter => Kind::Perimeter,
            _ => Kind::Distance,
        }
    }
}
/// The snapping geometry of one page read by a queued job: (page, edit generation, geometry or why not).
type PathsRead = (usize, u64, Result<measure::snap::Geometry, String>);

struct Calibration {
    ends: [Point; 2],
    page: usize,
    input: String,
    focus: bool,
}

struct RestyleDraft {
    page: usize,
    index: usize,
    generation: u64,
    kind: Kind,
    appearance: MeasurementAppearance,
    advanced: bool,
}

pub struct MeasureView {
    pub points: Vec<Point>,
    // Retain the last valid preview point across canvas tool instances / repaint passes.
    hover: Option<(usize, Point, Option<measure::snap::SnapKind>)>,
    pub page: Option<usize>,
    pub tool: Option<Tool>,
    pub reading: Option<Reading>,
    pub scale: Option<Scale>,
    pub error: Option<String>,
    pub prefs: crate::settings::MeasurementPrefs,
    calibration: Option<Calibration>,
    resume: Tool,
    scale_open: bool,
    appearance_open: bool,
    appearance_advanced: bool,
    restyle: Option<RestyleDraft>,
    scope: Option<bool>,
    replace_regions: bool,
    scale_status: String,
    inline_scale: Option<String>,
    inline_scale_focus: bool,
    /// The page side of the drawing scale, in its page unit ([`page_unit_of`]).
    pub drawing_points: f64,
    pub real_distance: f64,
    pub unit: String,
    /// The unit picked for the page side of the scale; `None` follows `unit`.
    pub page_unit: Option<PageUnit>,
    /// The "1:N" field of the drawing scale, as typed.
    pub ratio_text: String,
    /// The "1:N" field was edited and not yet applied.
    ratio_dirty: bool,
    pub precision: u8,
    pub name: String,
    pub whole_page: bool,
    pub rect: [f64; 4],
    pub label: String,
    seeded_page: Option<(usize, u64)>,
    /// Snapping geometry (or why it failed) per (page, edit generation): extraction is not
    /// repeated on every hover frame.
    paths: Option<PathsRead>,
    /// The queue that reads snapping geometry away from the window: a heavy drawing takes
    /// seconds, which would freeze it. The tool builds it from the host on first use.
    reads: Option<JobQueue<(), PathsRead>>,
    /// The (page, edit generation) whose snapping geometry `reads` is reading.
    pending_read: Option<(usize, u64)>,
    /// Saved measurements per edit generation, for the panel.
    listing: Option<(u64, Result<measure::Listing, String>)>,
}
impl Default for MeasureView {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            hover: None,
            page: None,
            tool: None,
            reading: None,
            scale: None,
            error: None,
            prefs: Default::default(),
            calibration: None,
            resume: Tool::Distance,
            scale_open: false,
            appearance_open: false,
            appearance_advanced: false,
            restyle: None,
            scope: None,
            replace_regions: false,
            scale_status: String::new(),
            inline_scale: None,
            inline_scale_focus: false,
            drawing_points: 1.0,
            real_distance: 1.0,
            unit: "mm".into(),
            page_unit: None,
            ratio_text: String::new(),
            ratio_dirty: false,
            precision: 0,
            name: "Drawing scale".into(),
            whole_page: true,
            rect: [0.0, 0.0, 100.0, 100.0],
            label: String::new(),
            seeded_page: None,
            paths: None,
            reads: None,
            pending_read: None,
            listing: None,
        }
    }
}
/// The unit of the page side of a drawing scale: the one picked, else the real-world unit when it
/// is pt, in, mm or cm (a plan at 1:50 in millimetres is 1 mm = 50 mm), else the display unit.
pub(crate) fn page_unit_of(picked: Option<PageUnit>, unit: &str, display: crate::units::Unit) -> PageUnit {
    picked.or_else(|| PageUnit::from_label(unit)).or_else(|| PageUnit::from_label(display.label())).unwrap_or(PageUnit::Pt)
}
/// Drawing scales an architect's rule offers, as the N of 1:N.
pub(crate) const RATIOS: [f64; 10] = [1.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 500.0, 1000.0];
/// "1:200", "1/200", "1 : 200" or a bare "200" (a comma works as the decimal mark), as the N of 1:N.
/// `None` for anything else, for zero, negative or absurd values.
pub(crate) fn parse_ratio(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    let n = match text.split_once([':', '/']) {
        Some((one, n)) => n.trim().parse::<f64>().ok()? / one.trim().parse::<f64>().ok()?,
        None => text.parse::<f64>().ok()?,
    };
    RATIO_RANGE.contains(&n).then_some(n)
}
/// The N of 1:N this panel accepts. The lower bound keeps the real distance (N / 1000 m) within the
/// minimum of its field.
const RATIO_RANGE: std::ops::RangeInclusive<f64> = 1e-3..=1e9;
/// "1:200", or "1:2.5" for a ratio that isn't a whole number: the number as it is, so the field shows exactly what applies.
pub(crate) fn format_ratio(n: f64) -> String {
    format!("1:{n}")
}
/// The N of 1:N the scale fields stand for, when they are a plain drawing scale (real distance in m or mm).
fn ratio_of_fields(state: &MeasureView, display: crate::units::Unit) -> Option<f64> {
    let real_mm = match state.unit.trim() {
        "m" => state.real_distance * 1000.0,
        "mm" => state.real_distance,
        _ => return None,
    };
    let paper_mm = state.drawing_points * page_unit_of(state.page_unit, &state.unit, display).points() * 25.4 / 72.0;
    let n = real_mm / paper_mm;
    // Every finite, supported metric calibration has a ratio, not just standard scales.
    if !RATIO_RANGE.contains(&n) {
        return None;
    }
    // Remove insignificant conversion noise, but retain arbitrary calibrated ratios.
    let clean = (n * 1e6).round() / 1e6;
    Some(if RATIO_RANGE.contains(&clean) && (clean - n).abs() <= 1e-12 * n { clean } else { n })
}
/// A compact label only; the editable field retains the full calibrated ratio.
fn ratio_label(n: f64) -> String {
    let value = format!("{n:.6}");
    format!("1:{}", value.trim_end_matches('0').trim_end_matches('.'))
}
/// Make the "1:N" field and the common scale picked in its list say what the scale fields now hold: the ratio, or nothing.
fn sync_ratio_text(state: &mut MeasureView, display: crate::units::Unit) {
    state.ratio_text = ratio_of_fields(state, display).map(format_ratio).unwrap_or_default();
    state.ratio_dirty = false;
}
/// What the scale fields hold, to notice a hand edit.
fn scale_fields(state: &MeasureView) -> (f64, f64, String, Option<PageUnit>) {
    (state.drawing_points, state.real_distance, state.unit.clone(), state.page_unit)
}
/// Fill the scale fields for 1:N: 1 mm on the page is N mm, in the selected unit. Returns `false`, changing nothing, when `n` is not a usable ratio.
pub(crate) fn set_ratio(state: &mut MeasureView, n: f64) -> bool {
    if !RATIO_RANGE.contains(&n) {
        return false;
    }
    state.unit = if state.prefs.metres { "m" } else { "mm" }.into();
    state.page_unit = Some(PageUnit::Mm);
    state.drawing_points = 1.0;
    state.real_distance = if state.prefs.metres { n / 1000.0 } else { n };
    state.ratio_text = format_ratio(n);
    state.ratio_dirty = false;
    true
}
impl MeasureView {
    fn preview_vertices(&self, with_hover: bool) -> Vec<Point> {
        let mut points = self.points.clone();
        if with_hover
            && let Some((page, point, _)) = self.hover
            && self.page == Some(page)
            && points.last().is_none_or(|last| measure::distance(*last, point) > 1e-6)
        {
            points.push(point);
        }
        points
    }

    pub fn cancel(&mut self) {
        self.calibration = None;
        self.points.clear();
        self.hover = None;
        self.page = None;
        self.reading = None;
        self.scale = None;
    }
}
/// Snaps `point` to the page's drawn geometry (endpoints, midpoints, intersections, paths),
/// recording in `state` why it couldn't when the content is too complex or unreadable.
fn snap_to_content(
    state: &mut MeasureView,
    doc: &Document,
    page: usize,
    view_xy: [f32; 2],
    pixels_per_unit: f32,
    point: Point,
) -> Option<(Point, measure::snap::SnapKind)> {
    let reading = tl!("Reading the drawing for snapping…");
    if !load_paths(state, doc, page) {
        state.error = Some(reading.into());
        return None;
    }
    if state.error.as_deref() == Some(reading) {
        state.error = None;
    }
    if let Some((_, _, Err(e))) = &state.paths {
        state.error = Some(e.clone());
    }
    if let Some((_, _, Ok(paths))) = &state.paths {
        if paths.segment_count() == 0 {
            state.error = Some(tl!("No vector lines found. Pick points manually.").into());
        } else if paths.truncated {
            state.error = Some(tl!("This drawing exceeds the snapping limit; only the first paths are used.").into());
        } else if paths.unreadable > 0 {
            state.error = Some(tl!("Some page content couldn't be read; snapping uses the rest.").into());
        }
        let tolerance = doc
            .measurement_to_user(page, [f64::from(view_xy[0]) + state.prefs.sensitivity / f64::from(pixels_per_unit), f64::from(view_xy[1])])
            .map(|p| measure::distance(point, p))
            .unwrap_or(state.prefs.sensitivity / f64::from(pixels_per_unit));
        if state.prefs.snaps.intersections && paths.intersection_limited(point, tolerance) {
            state.error = Some(tl!("This area has too many overlapping paths; intersection snapping is limited.").into());
        }
        if let Ok(Some(hit)) = paths.snap(point, tolerance, state.prefs.snaps) {
            return Some((hit.point, hit.kind));
        }
    }
    None
}

/// A file smaller than this may have its snapping geometry read on the spot.
const SNAP_SMALL_FILE: usize = 8 * 1024 * 1024;

/// Whether the snapping geometry of `page` as it is now is at hand, starting (on the queue) or
/// collecting the read when it isn't.
fn load_paths(state: &mut MeasureView, doc: &Document, page: usize) -> bool {
    let generation = doc.edit_generation();
    let current = |p: usize, g: u64| p == page && g == generation;
    if state.paths.as_ref().is_some_and(|(p, g, _)| current(*p, *g)) {
        return true;
    }
    // One read at a time, each being a whole page: one of another page or edit is let finish, and
    // its answer dropped.
    if state.pending_read.is_some() {
        let Some(done) = state.reads.as_ref().and_then(|queue| queue.try_recv()) else { return false };
        let (read_page, read_generation, answer) = done.result;
        state.pending_read = None;
        if current(read_page, read_generation) {
            state.paths = Some((read_page, read_generation, answer));
            return true;
        }
    }
    start_read(state, doc, page, generation)
}

/// What the window itself reads of `page`: a small file's page, if it is within what a frame can
/// afford. A small file can still hold millions of segments.
fn read_on_the_spot(doc: &Document, page: usize) -> Option<Result<measure::snap::Geometry, String>> {
    if doc.bytes.len() >= SNAP_SMALL_FILE {
        return None;
    }
    let read = doc.measurement_paths_within(page, measure::snap::Limits::WITHIN_A_FRAME);
    (!read.as_ref().is_ok_and(|g| g.truncated)).then_some(read)
}

/// Read `page`'s geometry, on the queue unless it is little. Whether it is at hand already.
fn start_read(state: &mut MeasureView, doc: &Document, page: usize, generation: u64) -> bool {
    if let Some(read) = read_on_the_spot(doc, page) {
        state.paths = Some((page, generation, read));
        return true;
    }
    let Some(queue) = state.reads.as_ref() else {
        state.paths = Some((page, generation, Err("the snapping read has no queue".into())));
        return true;
    };
    let job = doc.measurement_paths_job(page);
    queue.submit((), Priority::VISIBLE, move |_cancel| {
        // The queue delivers nothing for a panicked job, so the guard reports the stop.
        let read = pdfcraft_engine::guard(job).unwrap_or_else(|_| Err("the snapping read stopped unexpectedly".into()));
        (page, generation, read)
    });
    // Without lanes (the web) the owner runs the job.
    #[cfg(target_arch = "wasm32")]
    queue.run_inline(1);
    state.pending_read = Some((page, generation));
    false
}

/// Whether a click may place a point: with snapping on, not while the drawing is being read, as
/// the point would land unsnapped.
fn takes_clicks(state: &MeasureView) -> bool {
    !state.prefs.snap_enabled || state.pending_read.is_none()
}

/// The Measure tools on a page: a click places a vertex, Enter or a double click finishes a
/// perimeter or area, Shift turns the next vertex onto a 45-degree ray.
pub(crate) struct MeasureTool<'a> {
    view: &'a mut MeasureView,
    doc: &'a Document,
    pages: &'a PageMap<'a>,
    tool: Tool,
    author: String,
    edit: Option<Edit>,
}

impl<'a> MeasureTool<'a> {
    /// The tool for `tool` over `view`. A different tool than the last drops the measurement in
    /// progress. `host` and `wake` build the snapping read queue on first use.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        view: &'a mut MeasureView,
        doc: &'a Document,
        pages: &'a PageMap<'a>,
        tool: Tool,
        author: &str,
        host: &Host,
        wake: Wake,
    ) -> Self {
        if tool != Tool::Calibrate {
            view.resume = tool;
        }
        if view.tool != Some(tool) {
            view.cancel();
            view.tool = Some(tool);
        }
        view.reads
            .get_or_insert_with(|| JobQueue::new(host.jobs_shared().clone(), wake, QueueOptions { name: "measure-snap", ..QueueOptions::default() }));
        Self { view, doc, pages, tool, author: author.into(), edit: None }
    }

    /// The measurement the tool finished this pass, for the page body to apply.
    pub(crate) fn take_edit(&mut self) -> Option<Edit> {
        self.edit.take()
    }

    /// The page, user-space point and snap kind under `pos`, snapped to the drawing and turned
    /// onto a 45-degree ray from the last vertex while Shift is held.
    fn locate(&mut self, pos: egui::Pos2, cx: &ToolContext<'_>) -> Option<(usize, Point, Option<measure::snap::SnapKind>)> {
        let space = cx.space()?;
        let screen = kurbo::Point::new(f64::from(pos.x), f64::from(pos.y));
        let page = self.pages.page_at(screen)?;
        let displayed = self.pages.to_page(page, screen)?;
        let mut point = self.pages.to_user(page, displayed);
        let mut snap = None;
        if self.view.prefs.snap_enabled {
            let [vx, vy] = self.doc.measurement_to_view(page, point).ok()?;
            if let Some((snapped, kind)) =
                snap_to_content(self.view, self.doc, page, [vx as f32, vy as f32], (space.view.zoom as f32).max(1e-6), point)
            {
                point = snapped;
                snap = Some(kind);
            }
        }
        if cx.mods.shift
            && self.view.page == Some(page)
            && let Some(last) = self.view.points.last()
        {
            let turned = turn_to_45(kurbo::Point::new(last[0], last[1]), kurbo::Point::new(point[0], point[1]));
            if measure::distance(point, [turned.x, turned.y]) > 1e-6 {
                snap = None;
            }
            point = [turned.x, turned.y];
        }
        Some((page, point, snap))
    }

    /// The vertices placed, and the pointer's point as the next one when `with_hover`.
    fn vertices(&self, with_hover: bool) -> Vec<Point> {
        self.view.preview_vertices(with_hover)
    }

    /// The live reading of the vertices with the pointer's point as the next one.
    fn refresh_reading(&mut self) {
        if self.tool == Tool::Calibrate || self.view.page.is_none() || self.view.points.is_empty() {
            return;
        }
        let points = self.vertices(true);
        if let Some(scale) = &self.view.scale {
            match measure::reading(self.tool.kind(), &points, scale) {
                Ok(reading) => self.view.reading = Some(reading),
                Err(e) => self.view.error = Some(e.to_string()),
            }
        }
    }

    fn finish(&mut self, page: usize) {
        finish(self.view, &mut self.edit, page, self.tool, &self.author);
    }
}

impl CanvasTool for MeasureTool<'_> {
    fn press(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) -> ToolAction {
        if self.view.calibration.is_some() || !self.doc.allows_annotation() {
            return ToolAction::Ignored;
        }
        let Some((page, point, snap)) = self.locate(pointer.pos, cx) else { return ToolAction::Done };
        if !takes_clicks(self.view) {
            return ToolAction::Done;
        }
        if self.view.page.is_some_and(|p| p != page) && !self.view.points.is_empty() {
            self.view.error = Some(tl!("Pick both points on the same page.").into());
            return ToolAction::Done;
        }
        if self.view.page != Some(page) {
            self.view.cancel();
            self.view.page = Some(page);
        }
        self.view.hover = Some((page, point, snap));
        if self.view.points.is_empty() && self.tool != Tool::Calibrate {
            match self.doc.measurement_scale_or(page, point, 25.4 / 72.0, "mm") {
                Ok(scale) => {
                    self.view.scale = Some(display_scale(scale, self.tool.kind(), self.view.prefs));
                    self.view.error = None;
                }
                Err(e) => {
                    self.view.error = Some(e);
                    return ToolAction::Done;
                }
            }
        }
        // A press within the click distance of the first vertex closes an area.
        let closes = self.tool == Tool::Area
            && self.view.points.len() >= 3
            && self
                .view
                .points
                .first()
                .and_then(|first| self.pages.to_screen(page, self.pages.to_doc(page, *first)))
                .is_some_and(|first| first.distance(pointer.pos) <= cx.slop);
        let repeats = self.view.points.last().is_some_and(|last| measure::distance(*last, point) < 1e-6);
        if repeats && self.tool == Tool::Calibrate {
            self.view.error = Some(tl!("Choose two distinct points.").into());
        }
        if !closes && !repeats && self.view.points.len() < measure::MAX_POINTS {
            self.view.points.push(point);
        }
        let finishes = closes || matches!(self.tool, Tool::Distance | Tool::Calibrate) && self.view.points.len() == 2;
        if finishes || pointer.clicks == 2 && matches!(self.tool, Tool::Perimeter | Tool::Area) && !self.view.points.is_empty() {
            self.finish(page);
        }
        self.refresh_reading();
        ToolAction::Done
    }

    fn drag(&mut self, _pointer: &ToolPointer, _cx: &mut ToolContext<'_>) {}

    fn release(&mut self, _pointer: &ToolPointer, _cx: &mut ToolContext<'_>) {}

    fn hover(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        if self.view.calibration.is_some() {
            return;
        }
        if let Some(hit) = self.locate(pointer.pos, cx)
            && (self.view.page.is_none() || self.view.page == Some(hit.0))
        {
            self.view.hover = Some(hit);
            self.refresh_reading();
        }
    }

    fn cancel(&mut self, _reason: CancelReason, _cx: &mut ToolContext<'_>) {
        self.view.cancel();
    }

    fn claims(&self) -> ToolClaims {
        // Backspace removes a vertex only while there is one; otherwise it stays the app's.
        if self.view.points.is_empty() { ToolClaims::NONE } else { ToolClaims::NONE.deletes() }
    }

    fn key(&mut self, key: &ToolKey, _cx: &mut ToolContext<'_>) -> bool {
        match key {
            ToolKey::Submit => match self.view.page {
                Some(page) if matches!(self.tool, Tool::Perimeter | Tool::Area) && !self.view.points.is_empty() => {
                    self.finish(page);
                    true
                }
                _ => false,
            },
            ToolKey::Delete { forward: false, .. } => {
                let popped = self.view.points.pop().is_some();
                self.refresh_reading();
                popped
            }
            ToolKey::Cancel => {
                self.view.cancel();
                true
            }
            _ => false,
        }
    }

    fn paint(&self, draw: &Draw<'_>, cx: &ToolContext<'_>) {
        let (Some(style), Some(page)) = (cx.style(), self.view.page.or_else(|| self.view.hover.map(|h| h.0))) else { return };
        let accent = style.color(style.tokens.color.accent.solid);
        let good = style.color(style.tokens.color.status.good.solid);
        let screen = |p: Point| self.pages.to_screen(page, self.pages.to_doc(page, p));
        let side = draw.width(StrokeWidth::Heavy);
        let vertices = self.vertices(self.view.calibration.is_none());
        let positions: Vec<egui::Pos2> = vertices.iter().filter_map(|&p| screen(p)).collect();
        let appearance = self.view.prefs.appearance;
        let [r, g, b] = appearance.color.map(|v| (v * 255.0).round() as u8);
        let colour = DataColor::new(egui::Color32::from_rgb(r, g, b));
        let units = self.doc.measurement_to_user(page, [0.0, 0.0]).ok().and_then(|a| {
            let b = self.doc.measurement_to_user(page, [1.0, 0.0]).ok()?;
            let paper = measure::distance(a, b);
            let zoom = screen(a)?.distance(screen(b)?);
            (paper.is_finite() && paper > 0.0 && zoom.is_finite() && zoom > 0.0).then_some((paper.clamp(1.0 / 75_000.0, 1.0), zoom))
        });
        let paint_caption = |text: &str, base: egui::Pos2, along: egui::Pos2, zoom: f32| -> bool {
            let axis = (along - base).normalized();
            let normal = egui::vec2(-axis.y, axis.x);
            let size = (appearance.caption_size as f32 * zoom).clamp(1.0, 512.0);
            if size < 11.0 || axis.length_sq() < 0.5 {
                return false;
            }
            let runs = [DocRun::new(text, FontRef::proportional(), size, colour)];
            let mut layout = DocText::new(&runs).layout(style.frame_ctx(), style.tokens, style.direction);
            layout.rotation = axis.angle();
            let origin = base - normal * layout.first_baseline;
            let size = layout.size();
            let corners = [origin, origin + axis * size.x, origin + normal * size.y, origin + axis * size.x + normal * size.y];
            if !corners.iter().all(|p| cx.rect.contains(*p)) {
                return false;
            }
            draw.galley(origin, &layout);
            true
        };
        let mut caption_drawn = false;
        if self.tool == Tool::Distance
            && let [a, b] = vertices.as_slice()
            && let Some(reading) = &self.view.reading
            && let Some((paper, zoom)) = units
            && let Some(geometry) = measure::distance_appearance(appearance, [*a, *b], &reading.label, paper)
        {
            let stroke = DataWidth::points((appearance.width as f32 * zoom).max(0.1));
            for [s, e] in geometry.strokes {
                if let (Some(s), Some(e)) = (screen(s), screen(e)) {
                    draw.stroke(&PaintShape::Path(vec![s, e]), stroke, colour);
                }
            }
            for mark in geometry.marks {
                let points: Vec<_> = mark.points.iter().filter_map(|&p| screen(p)).collect();
                if points.len() == mark.points.len() {
                    if mark.filled {
                        let shape = PaintShape::Polygon(points);
                        draw.data_fill(&shape, colour);
                        draw.stroke(&shape, stroke, colour);
                    } else {
                        draw.stroke(&PaintShape::Path(points), stroke, colour);
                    }
                }
            }
            if let Some((text, m)) = geometry.caption
                && let (Some(base), Some(along)) = (screen([m[4], m[5]]), screen([m[4] + m[0], m[5] + m[1]]))
            {
                caption_drawn = paint_caption(&text, base, along, zoom);
            }
        } else if positions.len() >= 2 {
            if self.tool == Tool::Calibrate {
                draw.stroke(&PaintShape::Path(positions.clone()), StrokeWidth::Medium, accent);
            } else {
                let zoom = units.map_or(1.0, |(_, zoom)| zoom);
                let stroke = DataWidth::points((appearance.width as f32 * zoom).max(0.1));
                draw.stroke(&PaintShape::Path(positions.clone()), stroke, colour);
                if self.tool == Tool::Area
                    && let (Some(a), Some(b)) = (positions.first(), positions.last())
                {
                    draw.stroke(&PaintShape::Path(vec![*b, *a]), stroke, colour);
                }
                if let Some((paper, zoom)) = units
                    && let Some(reading) = &self.view.reading
                    && let Some(origin) = measure::path_caption(appearance, self.tool.kind(), &vertices, &reading.label, paper)
                    && let (Some(base), Some(along)) = (screen(origin), screen([origin[0] + 1.0, origin[1]]))
                {
                    caption_drawn = paint_caption(&reading.label, base, along, zoom);
                }
            }
        }

        for &p in &positions {
            draw.fill(&glyph::dot(p, side), accent);
        }
        // Keep the live value readable even if the inline caption is too small, off the canvas,
        // or has no valid line yet (e.g. the pointer is exactly on the first point).
        if self.tool != Tool::Calibrate
            && !self.view.points.is_empty()
            && !caption_drawn
            && let Some(reading) = &self.view.reading
        {
            let anchor = match (positions.first(), positions.last()) {
                (Some(a), Some(b)) => *a + (*b - *a) * 0.5,
                _ => cx.rect.center(),
            };
            let ink = egui::Color32::BLACK;
            let text_colour = DataColor::new(ink);
            let runs = [DocRun::new(reading.label.as_str(), FontRef::proportional(), 12.0, text_colour)];
            let layout = DocText::new(&runs).layout(style.frame_ctx(), style.tokens, style.direction);
            let bounds = preview_label_rect(cx.rect, anchor, layout.size());
            draw.data_fill(&PaintShape::Rect(bounds, egui::CornerRadius::same(3)), DataColor::new(egui::Color32::WHITE));
            draw.galley(bounds.min + egui::vec2(4.0, 3.0), &layout);
        }
        let Some((hover_page, hover_point, snap)) = self.view.hover.filter(|(p, ..)| *p == page && cx.pointer.is_some()) else { return };
        let _ = hover_page;
        let Some(at) = screen(hover_point) else { return };
        let label = |text: String, at: egui::Pos2, color| {
            let rect = egui::Rect::from_min_size(at, egui::vec2((cx.rect.right() - at.x).max(0.0), cx.slop * 2.0));
            draw.text(rect, &TextRun::new(text).color(color));
        };
        if let Some(kind) = snap {
            draw.stroke(&PaintShape::Circle(at, cx.slop), StrokeWidth::Thin, good);
            let name = tl!(match kind {
                measure::snap::SnapKind::Endpoint => "Endpoint",
                measure::snap::SnapKind::Midpoint => "Midpoint",
                measure::snap::SnapKind::Intersection => "Intersection",
                measure::snap::SnapKind::Path => "Path",
            });
            label(name.to_string(), at + egui::vec2(cx.slop, -cx.slop * 3.0), good);
        }
        if self.tool == Tool::Calibrate
            && let Some(reading) = &self.view.reading
        {
            label(reading.label.clone(), at + egui::vec2(cx.slop, cx.slop), accent);
        }
    }

    fn cursor(&self, _cx: &ToolContext<'_>) -> Cursor {
        Cursor::System(CursorIcon::Crosshair)
    }

    fn command_form(&self) -> ToolPath {
        ToolPath::Command("the Measure panel's Apply scale and Export commands")
    }
}

/// Keep the temporary fallback label inside the visible canvas, above the span if possible.
fn preview_label_rect(canvas: egui::Rect, anchor: egui::Pos2, text_size: egui::Vec2) -> egui::Rect {
    let size = text_size + egui::vec2(8.0, 6.0);
    let left = (anchor.x - size.x / 2.0).clamp(canvas.left(), (canvas.right() - size.x).max(canvas.left()));
    let above = anchor.y - size.y - 6.0;
    let top = if above >= canvas.top() { above } else { anchor.y + 6.0 };
    let top = top.clamp(canvas.top(), (canvas.bottom() - size.y).max(canvas.top()));
    egui::Rect::from_min_size(egui::pos2(left, top), size)
}

fn finish(state: &mut MeasureView, pending: &mut Option<Edit>, page: usize, tool: Tool, author: &str) {
    if tool == Tool::Calibrate {
        if let [a, b] = state.points.as_slice() {
            state.error = None;
            state.calibration = Some(Calibration { ends: [*a, *b], page, input: String::new(), focus: true });
        }
        return;
    }
    let minimum = if tool == Tool::Area { 3 } else { 2 };
    if state.points.len() < minimum {
        state.error = Some(crate::i18n::fmt(tl!("This measurement needs at least {n} points."), &[("n", &minimum.to_string())]));
        return;
    }
    if let Some(scale) = state.scale.clone() {
        *pending = Some(Edit::AddStyledMeasurement(NewMeasurement {
            page,
            kind: tool.kind(),
            points: state.points.clone(),
            scale,
            style: Style { color: [0.0, 0.47, 0.84], ..Style::default() },
            label: state.label.clone(),
            author: author.into(),
        }, state.prefs.appearance));
        state.cancel();
    }
}

/// The unit select's entry for a page unit.
fn unit_kind(unit: PageUnit) -> UnitKind {
    match unit {
        PageUnit::Pt => UnitKind::Points,
        PageUnit::In => UnitKind::Inches,
        PageUnit::Mm => UnitKind::Millimetres,
        PageUnit::Cm => UnitKind::Centimetres,
    }
}

/// The page unit a unit select entry stands for.
fn page_unit_of_kind(kind: UnitKind) -> Option<PageUnit> {
    PageUnit::ALL.into_iter().find(|u| unit_kind(*u) == kind)
}

/// Only the new annotation receives display preferences. Keep imported compound
/// formats, unfamiliar units and existing annotations intact.
fn display_scale(mut scale: Scale, kind: Kind, prefs: crate::settings::MeasurementPrefs) -> Scale {
    if scale.formats.is_some() {
        return scale;
    }
    let mm = match scale.unit.as_str() {
        "mm" => 1.0,
        "m" => 1000.0,
        "cm" => 10.0,
        "in" => 25.4,
        "ft" => 304.8,
        "pt" => 25.4 / 72.0,
        _ => return scale,
    };
    let target = if prefs.metres { 1000.0 } else { 1.0 };
    let factor = mm * scale.distance_factor / target;
    scale.x *= factor;
    scale.y *= factor;
    scale.unit = if prefs.metres { "m" } else { "mm" }.into();
    scale.distance_factor = 1.0;
    scale.area_factor = (target / 1000.0_f64).powi(2);
    scale.area_unit = "m²".into();
    scale.precision = if kind == Kind::Area { prefs.area_precision } else { prefs.precision };
    scale
}

fn calibrated_scale(draft: &Calibration, prefs: crate::settings::MeasurementPrefs) -> Result<Scale, String> {
    let length = measure::length::parse_length(&draft.input).map_err(|_| tl!("Enter a positive length in mm, for example 6000.").to_string())?;
    use measure::length::LengthUnit;
    let mm = length.value
        * match length.unit {
            None | Some(LengthUnit::Millimeter) => 1.0,
            Some(LengthUnit::Meter) => 1000.0,
            Some(LengthUnit::Centimeter) => 10.0,
            _ => return Err(tl!("Use mm, cm or m for calibration.").to_string()),
        };
    let [a, b] = draft.ends;
    Scale::calibrate(a, b, if prefs.metres { mm / 1000.0 } else { mm }, if prefs.metres { "m" } else { "mm" }, prefs.precision)
        .map_err(|e| e.to_string())
}

fn decimals(ui: &mut egui::Ui, label: &str, digits: &mut u8) {
    let mut value = Some(f64::from(*digits));
    Field::new(label.to_owned()).show(ui, |ui, _| {
        NumberField::new(label.to_owned(), Bind::bound(&mut value)).range(0.0..=6.0).step(1.0).show(ui);
    });
    if let Some(n) = value {
        *digits = n.round().clamp(0.0, 6.0) as u8;
    }
}

/// Draw the measurement panel: tool selection, scale calibration, snapping and the current reading.
pub(crate) fn panel(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
    let Some((index, id)) = app.active_ids() else {
        Notice::new(Tone::Info, tl!("Open a PDF to measure it.")).show(ui);
        return;
    };
    let current = match app.quick_tool {
        QuickTool::Measure(t) => Some(t),
        _ => None,
    };
    let mut tool = None;
    let tools = [Entry::new(Tool::Distance, tl!("Distance")), Entry::new(Tool::Perimeter, tl!("Perimeter")), Entry::new(Tool::Area, tl!("Area"))];
    let picked = Segmented::new(tl!("Measure"), Bind::given(current.unwrap_or(Tool::Distance)), &tools).show(ui);
    if let Some(t) = picked.value().copied()
        && Some(t) != current
    {
        tool = Some(t);
    }
    let Some(doc) = app.session.get(id) else { return };
    let units = app.units;
    let recent = app.recent_colours.clone();
    let page = app.views[index].current();
    let info = doc.info.pages.get(page).cloned();
    let state = &mut app.views[index].session.measure;
    if state.listing.as_ref().is_none_or(|(g, _)| *g != doc.edit_generation()) {
        state.listing = Some((doc.edit_generation(), doc.measurements()));
    }
    state.prefs = app.measurement;
    if state.restyle.as_ref().is_some_and(|draft| draft.generation != doc.edit_generation()) {
        state.restyle = None;
    }
    let seed = (page, doc.edit_generation());
    if state.seeded_page != Some(seed) {
        if state.seeded_page.is_some() {
            state.cancel();
        }
        if state.seeded_page.is_none_or(|(old, _)| old != page) {
            state.whole_page = true;
        }
        state.seeded_page = Some(seed);
        state.inline_scale = None;
        state.inline_scale_focus = false;
        state.replace_regions = false;
        state.scope = None;
        state.scale_status = tl!("Paper size only · Calibrate").into();
        if let Some(info) = &info {
            let a = info.view_to_user(0.0, 0.0);
            let b = info.view_to_user(info.width, info.height);
            let bounds = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])].map(f64::from);
            match doc.whole_page_scale(page, bounds) {
                Ok(scope) => state.scope = scope,
                Err(e) => {
                    state.error = Some(e);
                    state.scope = Some(false);
                }
            }
        }
        if let Ok(a) = doc.measurement_to_user(page, [0.0, 0.0])
            && let Ok(scale) = doc.measurement_scale_or(page, a, 25.4 / 72.0, "mm")
            && let Ok(b) = doc.measurement_to_user(page, [PageUnit::Mm.points(), 0.0])
            && let Ok(reading) = measure::reading(Kind::Distance, &[a, b], &display_scale(scale.clone(), Kind::Distance, state.prefs))
        {
            state.drawing_points = 1.0;
            state.real_distance = reading.value;
            state.unit = reading.unit;
            state.page_unit = Some(PageUnit::Mm);
            state.precision = state.prefs.precision;
            sync_ratio_text(state, units);
            state.scale_status = match state.scope {
                None => state.scale_status.clone(),
                Some(false) => tl!("Regional scales · first point sets the scale").to_string(),
                Some(true) if state.ratio_text.is_empty() => scale.ratio,
                Some(true) => parse_ratio(&state.ratio_text).map(ratio_label).unwrap_or_else(|| scale.ratio.clone()),
            };
        }
    }
    let calibrating = current == Some(Tool::Calibrate);
    let mut inline_ratio = None;
    // Regional or non-editable documents retain the existing explicit scale settings workflow.
    if calibrating || state.scope == Some(false) || (state.scope == Some(true) && state.ratio_text.is_empty()) || !doc.allows_annotation() {
        state.inline_scale = None;
        state.inline_scale_focus = false;
        Notice::new(Tone::Neutral, state.scale_status.clone()).show(ui);
    } else if let Some(draft) = &mut state.inline_scale {
        let field = TextField::new(tl!("Drawing scale"), Bind::bound(draft)).select_on_focus().submits();
        let field = if state.inline_scale_focus && !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            field.request_focus(craft::ui::runtime::focus::FocusRequest::Take)
        } else {
            field
        };
        let edit = field.show(ui);
        if state.inline_scale_focus {
            state.inline_scale_focus = !craft::ui::runtime::focus::is_focused(ui.ctx(), edit.response.id);
            if state.inline_scale_focus {
                ui.ctx().request_repaint();
            }
        }
        if edit.escaped {
            state.inline_scale = None;
            state.inline_scale_focus = false;
            state.error = None;
        } else if edit.submitted {
            match parse_ratio(draft) {
                Some(n) if state.scope == Some(true) && parse_ratio(&state.ratio_text) == Some(n) => {
                    // Merely opening and confirming a calibration must not change it.
                    state.inline_scale = None;
                    state.inline_scale_focus = false;
                    state.error = None;
                }
                Some(n) => inline_ratio = Some(n),
                None => state.error = Some(tl!("Enter a scale such as 1:50.").into()),
            }
        }
    } else {
        let response = ui.add(egui::Label::new(&state.scale_status).sense(egui::Sense::click()))
            .on_hover_text(tl!("Double-click to edit drawing scale"));
        if response.double_clicked() || (response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
            state.inline_scale = Some(if state.scope.is_none() {
                "1:1".to_owned()
            } else {
                state.ratio_text.clone()
            });
            state.inline_scale_focus = true;
            ui.ctx().request_repaint();
        }
    }
    if !calibrating {
        state.calibration = None;
    }
    let mut calibrated = None;
    if calibrating {
        if let Some(draft) = &mut state.calibration {
            let field = Field::new(tl!("Known length (mm)")).id_salt("calibration-length").show(ui, |ui, _| {
                let input = TextField::new(tl!("Known length (mm)"), Bind::bound(&mut draft.input)).select_on_focus().submits();
                // Let the canvas finish the second click before transferring keyboard focus.
                let input = if draft.focus && !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
                    input.request_focus(craft::ui::runtime::focus::FocusRequest::Take)
                } else {
                    input
                };
                let edit = input.show(ui);
                if draft.focus {
                    draft.focus = !craft::ui::runtime::focus::is_focused(ui.ctx(), edit.response.id);
                    ui.ctx().request_repaint();
                }
                edit
            });
            if field.inner.as_ref().is_some_and(|f| f.escaped) {
                tool = Some(state.resume);
            }
            let submit = field.inner.as_ref().is_some_and(|f| f.submitted);
            let apply = Button::new(tl!("Confirm calibration")).enabled(doc.allows_annotation()).show(ui).clicked();
            if (submit || apply) && draft.page == page && doc.allows_annotation() {
                match calibrated_scale(draft, state.prefs) {
                    Ok(scale) => calibrated = Some(scale),
                    Err(e) => {
                        state.error = Some(e);
                        draft.focus = true;
                    }
                }
            }
        } else {
            let prompt =
                if state.points.is_empty() { tl!("Pick the start of a known dimension.") } else { tl!("Pick the other end of the dimension.") };
            Notice::new(Tone::Info, prompt).show(ui);
        }
        if Button::new(tl!("Cancel calibration")).show(ui).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            tool = Some(state.resume);
            calibrated = None;
        }
    } else if Button::new(tl!("Calibrate")).enabled(doc.allows_annotation()).show(ui).clicked() {
        tool = Some(Tool::Calibrate);
    }
    if !doc.allows_annotation() {
        Notice::new(Tone::Info, tl!("This PDF does not allow annotations.")).show(ui);
    }
    if !calibrating && matches!(current, Some(Tool::Perimeter | Tool::Area)) {
        Notice::new(Tone::Neutral, tl!("Enter or double-click finishes. Backspace removes a vertex. Escape cancels.")).show(ui);
    }
    if let Some(reading) = &state.reading {
        let mut lines = vec![format!("X: {:.3}   Y: {:.3}", reading.delta_x, reading.delta_y), format!("{}: {:.2}°", tl!("Angle"), reading.angle)];
        if let Some(scale) = &state.scale {
            lines.push(scale.ratio.clone());
        }
        Notice::new(Tone::Neutral, reading.label.clone()).lines(lines).show(ui);
    } else if !calibrating {
        Notice::new(Tone::Neutral, tl!("Click the first point to begin.")).show(ui);
    }
    Field::new(tl!("Label")).id_salt("measure-label").show(ui, |ui, _| {
        TextField::new(tl!("Label"), Bind::bound(&mut state.label)).show(ui);
    });
    Checkbox::new(Bind::bound(&mut state.prefs.snap_enabled)).label(tl!("Snap to drawing")).show(ui);
    if app.measurement.snap_enabled && !state.prefs.snap_enabled {
        state.error = None;
    }
    if state.prefs.snap_enabled {
        Checkbox::new(Bind::bound(&mut state.prefs.snaps.endpoints)).label(tl!("Endpoints")).show(ui);
        Checkbox::new(Bind::bound(&mut state.prefs.snaps.midpoints)).label(tl!("Midpoints")).show(ui);
        Checkbox::new(Bind::bound(&mut state.prefs.snaps.intersections)).label(tl!("Intersections")).show(ui);
        Checkbox::new(Bind::bound(&mut state.prefs.snaps.paths)).label(tl!("Paths")).show(ui);
        SliderField::new(tl!("Sensitivity"), Bind::bound(&mut state.prefs.sensitivity), 1.0..=20.0).show(ui);
    }
    let lengths = [Entry::new(false, "mm"), Entry::new(true, "m")];
    let old_metres = state.prefs.metres;
    Segmented::new(tl!("Length unit"), Bind::bound(&mut state.prefs.metres), &lengths).show(ui);
    if old_metres != state.prefs.metres {
        state.prefs.precision = if state.prefs.metres { 3 } else { 0 };
        if matches!(state.unit.as_str(), "mm" | "m") {
            state.real_distance *= if state.prefs.metres { 0.001 } else { 1000.0 };
            state.unit = if state.prefs.metres { "m" } else { "mm" }.into();
        }
    }
    decimals(ui, tl!("Length decimals"), &mut state.prefs.precision);
    decimals(ui, tl!("Area decimals (m²)"), &mut state.prefs.area_precision);
    state.precision = state.prefs.precision;
    let mut colour_request = None;
    if !calibrating {
        if Button::new(tl!("Appearance")).show(ui).clicked() {
            state.appearance_open = !state.appearance_open;
        }
        if state.appearance_open {
            colour_request = appearance_controls(
                ui,
                &mut state.prefs.appearance,
                current.unwrap_or(Tool::Distance) == Tool::Distance,
                &mut state.appearance_advanced,
                &recent,
                "measurement.appearance.colour",
            );
        }
    }
    if app.measurement != state.prefs {
        app.measurement = state.prefs;
        if !state.points.is_empty()
            && !calibrating
            && let Some(scale) = state.scale.take()
        {
            state.scale = Some(display_scale(scale, current.unwrap_or(Tool::Distance).kind(), state.prefs));
        }
    }
    if Button::new(tl!("Scale settings")).show(ui).clicked() {
        state.scale_open = !state.scale_open;
    }
    let mut chosen = inline_ratio;
    let mut apply = inline_ratio.is_some();
    if inline_ratio.is_some() {
        state.whole_page = true;
    }
    if state.scale_open && !calibrating && inline_ratio.is_none() {
        let fields = scale_fields(state);
        let before = state.ratio_text.clone();
        let ratio_text = &mut state.ratio_text;
        let typed = Field::new(tl!("Drawing scale"))
            .id_salt("measure-ratio")
            .show(ui, |ui, _| TextField::new(tl!("Scale"), Bind::bound(ratio_text)).submits().show(ui));
        state.ratio_dirty |= state.ratio_text != before;
        if typed.inner.as_ref().is_some_and(|t| t.submitted) && state.ratio_dirty {
            match parse_ratio(&state.ratio_text) {
                Some(n) => {
                    chosen = Some(n);
                    apply = true;
                }
                None => state.error = Some(tl!("Enter a scale such as 1:50.").into()),
            }
        }
        let ratios: Vec<Entry<String>> = RATIOS.iter().map(|&n| Entry::new(format_ratio(n), format_ratio(n))).collect();
        let common = Field::new(tl!("Common scales"))
            .id_salt("measure-common")
            .show(ui, |ui, _| Select::new(tl!("Common scales"), Bind::given(state.ratio_text.clone()), &ratios).show(ui));
        if let Some(text) = common.inner.as_ref().and_then(|c| c.value())
            && let Some(n) = parse_ratio(text)
            && *text != state.ratio_text
        {
            chosen = Some(n);
        }
        let page_unit = page_unit_of(state.page_unit, &state.unit, units);
        let unit_entries: Vec<Entry<UnitKind>> = PageUnit::ALL.iter().map(|&u| Entry::new(unit_kind(u), u.label())).collect();
        let mut drawing = Some(state.drawing_points);
        let mut picked_unit = unit_kind(page_unit);
        Field::new(tl!("Page length")).id_salt("measure-page-length").show(ui, |ui, _| {
            UnitSelect::new(tl!("Page length"), Bind::bound(&mut drawing), Bind::bound(&mut picked_unit), &unit_entries)
                .sizing(Sizing::Content)
                .range(0.000001..=1e9)
                .show(ui);
        });
        state.drawing_points = drawing.unwrap_or(state.drawing_points);
        if picked_unit != unit_kind(page_unit) {
            state.page_unit = page_unit_of_kind(picked_unit);
        }
        let mut real = Some(state.real_distance);
        Field::new(tl!("Real distance")).id_salt("measure-real").show(ui, |ui, _| {
            NumberField::new(tl!("Real distance"), Bind::bound(&mut real)).range(0.000001..=1e9).show(ui);
        });
        state.real_distance = real.unwrap_or(state.real_distance);
        Field::new(tl!("Unit")).id_salt("measure-unit").show(ui, |ui, _| {
            TextField::new(tl!("Unit"), Bind::bound(&mut state.unit)).show(ui);
        });
        if scale_fields(state) != fields {
            sync_ratio_text(state, units);
        }
    }
    if state.scale_open || calibrating {
        Checkbox::new(Bind::bound(&mut state.whole_page)).label(tl!("Entire page")).show(ui);
        if !state.whole_page {
            Notice::new(Tone::Neutral, tl!("Viewport rectangle in page points (x, y, width, height)")).show(ui);
            for (i, name) in [tl!("X"), tl!("Y"), tl!("Width"), tl!("Height")].into_iter().enumerate() {
                if let Some(v) = state.rect.get_mut(i) {
                    let mut value = Some(*v);
                    NumberField::new(name, Bind::bound(&mut value)).range(0.0..=1e9).show(ui);
                    *v = value.unwrap_or(*v);
                }
            }
        }
        Field::new(tl!("Viewport")).id_salt("measure-viewport").show(ui, |ui, _| {
            TextField::new(tl!("Viewport"), Bind::bound(&mut state.name)).show(ui);
        });
    }
    if state.scope == Some(false) && state.whole_page && (state.scale_open || calibrating) {
        Checkbox::new(Bind::bound(&mut state.replace_regions)).label(tl!("Override regional scales on this page")).show(ui);
    }
    if state.scale_open && !calibrating && inline_ratio.is_none() && Button::new(tl!("Apply scale")).enabled(doc.allows_annotation()).show(ui).clicked() {
        apply = true;
        if state.ratio_dirty {
            chosen = parse_ratio(&state.ratio_text);
            if chosen.is_none() {
                apply = false;
                state.error = Some(tl!("Enter a scale such as 1:50.").into());
            }
        }
    }
    if let Some(error) = &state.error {
        Notice::new(Tone::Bad, error.clone()).show(ui);
    }
    let mut select = None;
    match state.listing.as_ref().map(|(_, l)| l) {
        None => {}
        Some(Ok(listing)) => {
            Notice::new(Tone::Neutral, crate::i18n::fmt(tl!("Saved measurements: {n}"), &[("n", &listing.measurements.len().to_string())])).show(ui);
            if !listing.unsupported.is_empty() {
                let reasons: Vec<String> = listing
                    .unsupported
                    .iter()
                    .map(|u| {
                        crate::i18n::fmt(tl!("Page {page}: {reason}"), &[("page", &u.page.saturating_add(1).to_string()), ("reason", &u.reason)])
                    })
                    .collect();
                Notice::new(Tone::Warn, crate::i18n::fmt(tl!("Unsupported measurements: {n}"), &[("n", &listing.unsupported.len().to_string())]))
                    .lines(reasons)
                    .show(ui);
            }
            if !listing.measurements.is_empty() {
                let source = MeasurementRows(listing.measurements.len());
                let mut selection = Selection::default();
                let out = List::new(tl!("Saved measurements"))
                    .select(SelectMode::Single)
                    .natural_height(true)
                    .selection(Bind::bound(&mut selection))
                    .show_items(ui, &source, &mut |&at, icx| {
                        let text = listing
                            .measurements
                            .get(at)
                            .map(|m| {
                                crate::i18n::fmt(
                                    tl!("Page {page}: {reading} {label}"),
                                    &[("page", &m.page.saturating_add(1).to_string()), ("reading", &m.reading.label), ("label", &m.label)],
                                )
                            })
                            .unwrap_or_default();
                        ListRow::new(text).striped(icx.at % 2 == 1)
                    });
                // Only the pass's own pick selects; a drained event list is empty on a second pass.
                if out.events.iter().any(|e| !matches!(e, CollectionEvent::Column(_)))
                    && let Some(m) = selection.lead.and_then(|at| listing.measurements.get(at))
                {
                    select = Some((m.page, m.index, m.reading.clone(), m.scale.clone()));
                    match doc.measurement_appearance(m.page, m.index) {
                        Ok((kind, appearance)) => {
                            state.restyle = Some(RestyleDraft {
                                page: m.page,
                                index: m.index,
                                generation: doc.edit_generation(),
                                kind,
                                appearance,
                                advanced: false,
                            });
                            state.error = None;
                        }
                        Err(error) => {
                            state.restyle = None;
                            state.error = Some(error);
                        }
                    }
                }
            }
        }
        Some(Err(e)) => {
            Notice::new(Tone::Bad, e.clone()).show(ui);
        }
    }
    let mut restyle_request = None;
    let mut restyle_edit = None;
    let mut close_restyle = false;
    if let Some(draft) = &mut state.restyle {
        Notice::new(Tone::Neutral, tl!("Selected measurement appearance")).show(ui);
        let request = ui.push_id("measurement-restyle", |ui| {
            appearance_controls(ui, &mut draft.appearance, draft.kind == Kind::Distance, &mut draft.advanced, &recent, "measurement.restyle.colour")
        }).inner;
        if let Some(request) = request {
            restyle_request = Some((request, draft.page, draft.index, draft.generation));
        }
        if Button::new(tl!("Apply appearance to selected measurement")).enabled(doc.allows_annotation()).show(ui).clicked() {
            restyle_edit = Some(Edit::RestyleMeasurement { page: draft.page, index: draft.index, appearance: draft.appearance });
            close_restyle = true;
        }
        if Button::new(tl!("Cancel appearance edit")).show(ui).clicked() {
            close_restyle = true;
        }
    }
    if close_restyle {
        state.restyle = None;
    }
    let export = Button::new(tl!("Export measurements as CSV")).show(ui).clicked();
    if let Some(n) = chosen
        && set_ratio(state, n)
    {
        state.error = None;
    }
    if (apply || calibrated.is_some())
        && doc.allows_annotation()
        && let Some(info) = info
    {
        let result = if state.scope == Some(false) && state.whole_page && !state.replace_regions {
            Err(tl!("Choose a region or confirm overriding existing regional scales.").to_string())
        } else if let Some(scale) = calibrated {
            Ok(scale)
        } else {
            doc.measurement_to_user(page, [0.0, 0.0]).and_then(|a| doc.measurement_to_user(page, [1.0, 0.0]).map(|b| (a, b))).and_then(|(a, b)| {
                let page_unit = page_unit_of(state.page_unit, &state.unit, units);
                Scale::ratio(a, b, state.drawing_points, page_unit, state.real_distance, &state.unit, state.precision).map_err(|e| e.to_string())
            })
        };
        match result {
            Ok(scale) => {
                state.error = None;
                state.inline_scale = None;
                state.inline_scale_focus = false;
                if calibrating {
                    tool = Some(state.resume);
                }
                let [x, y, w, h] = if state.whole_page { [0.0, 0.0, f64::from(info.width), f64::from(info.height)] } else { state.rect };
                let a = info.view_to_user(x as f32, y as f32);
                let b = info.view_to_user((x + w) as f32, (y + h) as f32);
                app.views[index].session.pending_edit = Some(Edit::SetMeasurementScale {
                    page,
                    bbox: [f64::from(a[0].min(b[0])), f64::from(a[1].min(b[1])), f64::from(a[0].max(b[0])), f64::from(a[1].max(b[1]))],
                    name: state.name.clone(),
                    scale,
                });
            }
            Err(e) => state.error = Some(e.to_string()),
        }
    }
    if let Some(edit) = restyle_edit {
        app.views[index].session.pending_edit = Some(edit);
    }
    if let Some((page, annotation, reading, scale)) = select {
        app.views[index].go_to_page(page);
        app.views[index].session.comments.select_only((page, annotation));
        app.views[index].session.measure.reading = Some(reading);
        app.views[index].session.measure.scale = Some(scale);
        app.quick_tool = QuickTool::Select;
    }
    if let Some(tool) = tool {
        let state = &mut app.views[index].session.measure;
        state.cancel();
        state.error = None;
        app.quick_tool = QuickTool::Measure(tool);
    }
    if export {
        export_csv(app);
    }
    if let Some(request) = colour_request {
        app.open_colour_picker(crate::colour_picker::PickerHost::App, request, |app, _, color| {
            app.measurement.appearance.color = crate::comments::to_rgb(color);
        });
    }
    if let Some((request, page, annotation, generation)) = restyle_request {
        app.open_colour_picker(crate::colour_picker::PickerHost::App, request, move |app, _, color| {
            if let Some(view) = app.views.iter_mut().find(|view| view.id == id)
                && let Some(draft) = &mut view.session.measure.restyle
                && (draft.page, draft.index, draft.generation) == (page, annotation, generation)
            {
                draft.appearance.color = crate::comments::to_rgb(color);
            }
        });
    }
}

/// Use the existing number field and swatch palette, not another set of annotation controls.
fn appearance_number(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, step: f64) {
    let mut number = Some(*value);
    Field::new(label.to_owned()).show(ui, |ui, _| {
        NumberField::new(label.to_owned(), Bind::bound(&mut number)).range(range.clone()).step(step).show(ui);
    });
    if let Some(n) = number.filter(|n| range.contains(n)) {
        *value = n;
    }
}

fn appearance_controls(
    ui: &mut egui::Ui,
    appearance: &mut MeasurementAppearance,
    distance: bool,
    advanced: &mut bool,
    recent: &crate::comments::RecentColours,
    colour_key: &str,
) -> Option<ColorRequest> {
    let pick = crate::comments::palette(ui, tl!("Colour"), Some(appearance.color), colour_key, recent);
    if let Some(color) = pick.picked {
        appearance.color = color;
    }
    appearance_number(ui, tl!("Line thickness (pt)"), &mut appearance.width, 0.25..=3.0, 0.25);
    appearance_number(ui, tl!("Text size (pt)"), &mut appearance.caption_size, 6.0..=24.0, 1.0);
    if distance {
        let endings = [
            Entry::new(DimensionEnding::Tick, tl!("Architectural tick")),
            Entry::new(DimensionEnding::OpenArrow, tl!("Open arrow")),
            Entry::new(DimensionEnding::ClosedArrow, tl!("Closed arrow")),
            Entry::new(DimensionEnding::None, tl!("None")),
        ];
        Field::new(tl!("Line endings")).show(ui, |ui, _| {
            Select::new(tl!("Line endings"), Bind::bound(&mut appearance.ending), &endings).show(ui);
        });
        if Button::new(tl!("Dimension layout")).show(ui).clicked() {
            *advanced = !*advanced;
        }
        if *advanced {
            let placement = [Entry::new(false, tl!("Inline")), Entry::new(true, tl!("Above"))];
            Segmented::new(tl!("Caption position"), Bind::bound(&mut appearance.above), &placement).show(ui);
            appearance_number(ui, tl!("Dimension offset (pt)"), &mut appearance.offset, -72.0..=72.0, 1.0);
            if appearance.offset != 0.0 {
                appearance_number(ui, tl!("Extension (pt)"), &mut appearance.extension, 0.0..=12.0, 1.0);
                appearance_number(ui, tl!("Gap (pt)"), &mut appearance.gap, 0.0..=6.0, 1.0);
            }
        }
    }
    if Button::new(tl!("Reset appearance")).show(ui).clicked() {
        *appearance = MeasurementAppearance::default();
    }
    *appearance = appearance.sanitized();
    pick.request
}

/// The saved measurements as the list's item source, keyed by position.
struct MeasurementRows(usize);

impl DisplayOrder<usize> for MeasurementRows {
    fn len(&self) -> usize {
        self.0
    }

    fn key(&self, at: usize) -> usize {
        at
    }
}

impl ItemSource<usize> for MeasurementRows {}

pub(crate) fn command(app: &mut PdfCraftApp, id: &str) {
    app.left = LeftPanel::Tool("measure");
    app.set_left_open(true);
    if let Some((index, _)) = app.active_ids()
        && let Some(tool) = id.strip_prefix("measure.").and_then(Tool::from_name)
    {
        let state = &mut app.views[index].session.measure;
        state.cancel();
        state.error = None;
        app.quick_tool = QuickTool::Measure(tool);
    }
    if id == "measure.scale"
        && let Some((index, _)) = app.active_ids()
    {
        let state = &mut app.views[index].session.measure;
        state.scale_open = true;
        if matches!(app.quick_tool, QuickTool::Measure(Tool::Calibrate)) {
            state.cancel();
            app.quick_tool = QuickTool::Measure(state.resume);
        }
    }
    if id == "measure.export" {
        export_csv(app);
    }
}
fn export_csv(app: &mut PdfCraftApp) {
    let Some((_, id)) = app.active_ids() else { return };
    let result = app.session.get(id).ok_or_else(|| "no such document".to_string()).and_then(|d| d.measurements());
    match result {
        Err(e) => app.notify(&e),
        Ok(listing) => {
            let csv = measure::csv(&listing.measurements);
            if !listing.unsupported.is_empty() {
                app.notify(crate::i18n::fmt(
                    tl!("{n} measurements use an unsupported format and are left out."),
                    &[("n", &listing.unsupported.len().to_string())],
                ));
            }
            let request = PickRequest::save("measurements").file_name("measurements.csv").filter("CSV", &["csv"]);
            app.pick_file(request, None, move |app: &mut PdfCraftApp, _: &egui::Context, picked: Picked| {
                let Some(path) = picked.first_path() else { return };
                // A browser answers with a name, not a path to write: the files service hands the bytes over as a download.
                let written = match picked {
                    Picked::Paths(_) => {
                        craft::atomic::atomic_write(&path, csv.as_bytes()).map(|()| tl!("Saved measurements.")).map_err(|e| e.to_string())
                    }
                    _ => app
                        .host
                        .files()
                        .write(&path, csv.as_bytes(), WriteIntent::SaveAs)
                        .map(|_| tl!("Downloaded measurements."))
                        .map_err(|e| e.to_string()),
                };
                match written {
                    Ok(done) => app.notify(done),
                    Err(e) => app.notify(e),
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::host::{Jobs, ManualJobs};
    use std::sync::Arc;
    #[test]
    fn preview_point_survives_repaints_until_cancel() {
        let mut state = MeasureView {
            page: Some(0),
            points: vec![[10.0, 20.0]],
            hover: Some((0, [40.0, 60.0], None)),
            ..MeasureView::default()
        };
        assert_eq!(state.preview_vertices(true), vec![[10.0, 20.0], [40.0, 60.0]]);
        assert_eq!(state.preview_vertices(true), vec![[10.0, 20.0], [40.0, 60.0]]);
        assert_eq!(state.preview_vertices(false), vec![[10.0, 20.0]]);
        state.cancel();
        assert!(state.hover.is_none());
        assert!(state.preview_vertices(true).is_empty());
    }

    #[test]
    fn fallback_label_stays_inside_canvas() {
        let canvas = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(320.0, 200.0));
        for anchor in [canvas.min, canvas.max, egui::pos2(-40.0, 100.0), egui::pos2(400.0, 250.0)] {
            let bounds = preview_label_rect(canvas, anchor, egui::vec2(60.0, 14.0));
            assert!(canvas.contains(bounds.min) && canvas.contains(bounds.max));
        }
    }

    #[test]
    fn metric_calibration_and_display() {
        let prefs = crate::settings::MeasurementPrefs::default();
        let mm = PageUnit::Mm.points();
        let mut draft = Calibration { ends: [[0., 0.], [60. * mm, 0.]], page: 0, input: "0".into(), focus: false };
        assert!(calibrated_scale(&draft, prefs).is_err());
        draft.input = "6000".into();
        let scale = calibrated_scale(&draft, prefs).unwrap();
        let label = |kind, points: &[Point]| measure::reading(kind, points, &display_scale(scale.clone(), kind, prefs)).unwrap().label;
        assert_eq!(label(Kind::Distance, &[[0., 0.], [42.5 * mm, 0.]]), "4250 mm");
        let rect = [[0., 0.], [60. * mm, 0.], [60. * mm, 40. * mm], [0., 40. * mm], [0., 0.]];
        assert_eq!(label(Kind::Perimeter, &rect), "20000 mm");
        assert_eq!(label(Kind::Area, &rect[..4]), "24.00 m²");
    }

    /// A snapping read queue that runs a job only when the test says so.
    fn manual_reads() -> JobQueue<(), PathsRead> {
        let jobs: Arc<dyn Jobs> = Arc::new(ManualJobs::new());
        JobQueue::new(jobs, Wake::none(), QueueOptions { lanes: 0, name: "measure-snap", ..QueueOptions::default() })
    }

    /// What Apply scale builds from the panel's fields, then a distance read with it.
    fn measured(state: &MeasureView, from: Point, to: Point) -> f64 {
        let page_unit = page_unit_of(state.page_unit, &state.unit, crate::units::Unit::Points);
        let scale = Scale::ratio([0.0, 0.0], [1.0, 0.0], state.drawing_points, page_unit, state.real_distance, &state.unit, 4).expect("scale");
        measure::reading(Kind::Distance, &[from, to], &scale).expect("reading").value
    }

    /// A one-page PDF of `lines` short lines, written out uncompressed.
    fn lined_pdf(lines: usize) -> Vec<u8> {
        padded_lined_pdf(lines, 0)
    }

    /// [`lined_pdf`], with `padding` more bytes in the file that aren't on the page.
    fn padded_lined_pdf(lines: usize, padding: usize) -> Vec<u8> {
        let content = "10 10 m 200 200 l S\n".repeat(lines);
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        pdf.extend_from_slice(format!("%{}\n", "x".repeat(padding)).as_bytes());
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
        pdf
    }

    /// A big file's geometry is read on the queue, which the window doesn't wait for; a small
    /// file's is there at once.
    #[test]
    fn only_a_small_file_is_read_for_snapping_on_the_window_thread() {
        let mut session = pdfcraft_engine::Session::new();

        let small = session.open_new("small.pdf", Arc::new(lined_pdf(10))).unwrap();
        let mut state = MeasureView { reads: Some(manual_reads()), ..MeasureView::default() };
        assert!(load_paths(&mut state, session.get(small).unwrap(), 0), "there at once");
        assert!(state.pending_read.is_none());

        // However little is on its page.
        let big = padded_lined_pdf(10, SNAP_SMALL_FILE);
        assert!(big.len() >= SNAP_SMALL_FILE);
        let big = session.open_new("big.pdf", Arc::new(big)).unwrap();
        let doc = session.get(big).unwrap();
        let mut state = MeasureView { reads: Some(manual_reads()), ..MeasureView::default() };
        assert!(!load_paths(&mut state, doc, 0), "started, and not waited for");
        assert_eq!(state.pending_read.map(|(p, _)| p), Some(0));
        assert_eq!(state.reads.as_ref().map(|q| q.run_inline(1)), Some(1));
        assert!(load_paths(&mut state, doc, 0));
        assert!(state.pending_read.is_none());
        let geometry = state.paths.as_ref().and_then(|(_, _, g)| g.as_ref().ok()).expect("read");
        assert!(geometry.segment_count() > 0);
    }

    /// A small file can hold more than a frame can read: it goes to the queue, and comes whole.
    #[test]
    fn a_small_file_past_a_frames_limits_is_read_on_a_thread() {
        let lines = measure::snap::Limits::WITHIN_A_FRAME.segments + 1;
        let pdf = lined_pdf(lines);
        assert!(pdf.len() < SNAP_SMALL_FILE);
        let mut session = pdfcraft_engine::Session::new();
        let id = session.open_new("small.pdf", Arc::new(pdf)).unwrap();
        let doc = session.get(id).unwrap();
        let mut state = MeasureView { reads: Some(manual_reads()), ..MeasureView::default() };
        assert!(!load_paths(&mut state, doc, 0), "not read on the window's thread");
        assert_eq!(state.reads.as_ref().map(|q| q.run_inline(1)), Some(1));
        assert!(load_paths(&mut state, doc, 0));
        let geometry = state.paths.as_ref().and_then(|(_, _, g)| g.as_ref().ok()).expect("read");
        assert_eq!(geometry.segment_count(), lines);
        assert!(!geometry.truncated);
    }

    /// A read of another page is let finish before the next starts, and only then is it dropped.
    #[test]
    fn only_one_snapping_read_runs_at_a_time() {
        let mut session = pdfcraft_engine::Session::new();
        let id = session.open_new("big.pdf", Arc::new(lined_pdf(SNAP_SMALL_FILE / 20 + 1))).unwrap();
        let doc = session.get(id).unwrap();
        let reads = manual_reads();
        reads.submit((), Priority::VISIBLE, |_| (9, 9, Ok(measure::snap::Geometry::default())));
        let mut state = MeasureView { reads: Some(reads), pending_read: Some((9, 9)), ..MeasureView::default() };
        assert!(!load_paths(&mut state, doc, 0));
        assert_eq!(state.pending_read.map(|(p, _)| p), Some(9), "waits for it");
        assert_eq!(state.reads.as_ref().map(|q| q.run_inline(1)), Some(1));
        assert!(!load_paths(&mut state, doc, 0));
        assert_eq!(state.pending_read.map(|(p, _)| p), Some(0), "then reads this page");
        assert!(state.paths.is_none(), "the other page's answer is dropped");
    }

    #[test]
    fn the_reading_message_goes_when_the_drawing_is_read() {
        let mut session = pdfcraft_engine::Session::new();
        let id = session.open_new("small.pdf", Arc::new(lined_pdf(10))).unwrap();
        let doc = session.get(id).unwrap();
        let mut state = MeasureView { error: Some(tl!("Reading the drawing for snapping…").into()), ..MeasureView::default() };
        let _ = snap_to_content(&mut state, doc, 0, [5.0, 5.0], 1.0, [5.0, 5.0]);
        assert_eq!(state.error, None);
    }

    #[test]
    fn clicks_wait_for_the_drawing_only_with_snapping_on() {
        let mut state = MeasureView { pending_read: Some((0, 0)), ..MeasureView::default() };
        assert!(takes_clicks(&state));
        state.prefs.snap_enabled = true;
        assert!(!takes_clicks(&state));
        state.prefs.snap_enabled = false;
        assert!(takes_clicks(&state));
        state.prefs.snap_enabled = true;
        state.pending_read = None;
        assert!(takes_clicks(&state));
    }

    #[test]
    fn typed_ratios_are_read_leniently() {
        assert_eq!(parse_ratio("1:200"), Some(200.0));
        assert_eq!(parse_ratio(" 1 : 50 "), Some(50.0));
        assert_eq!(parse_ratio("1/20"), Some(20.0));
        assert_eq!(parse_ratio("250"), Some(250.0));
        assert_eq!(parse_ratio("1:2,5"), Some(2.5));
        assert_eq!(parse_ratio("2:1"), Some(0.5));
        assert_eq!(parse_ratio("1:0.001"), Some(1e-3));
    }

    #[test]
    fn invalid_ratios_are_refused() {
        for bad in [
            "", " ", ":", "1:", ":50", "1:0", "0", "-5", "1:-5", "0:5", "abc", "1:abc", "1:50:2", "1:inf", "NaN", "1e12", "1:1e12", "1:0.0001",
            "1:1e-6",
        ] {
            assert_eq!(parse_ratio(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn ratios_are_written_as_people_say_them() {
        // Nothing is rounded away: the field reads the ratio that applies.
        for n in RATIOS.into_iter().chain([2.5, 0.5, 1.234, 0.001, 333.333333]) {
            assert_eq!(parse_ratio(&format_ratio(n)), Some(n), "1:{n}");
        }
    }

    #[test]
    fn arbitrary_calibration_has_an_editable_drawing_ratio() {
        let scale = Scale::new(2.1185788547220152, "mm", 0).unwrap();
        let reading = measure::reading(Kind::Distance, &[[0.0, 0.0], [PageUnit::Mm.points(), 0.0]], &scale).unwrap();
        let mut state = MeasureView {
            drawing_points: 1.0,
            real_distance: reading.value,
            unit: reading.unit,
            page_unit: Some(PageUnit::Mm),
            ..Default::default()
        };
        sync_ratio_text(&mut state, crate::units::Unit::Points);
        let n = parse_ratio(&state.ratio_text).unwrap();
        assert!((n - 2.1185788547220152 * 72.0 / 25.4).abs() < 1e-12);
        assert!(ratio_label(n).starts_with("1:6."));
        assert_eq!(ratio_label(150.0), "1:150");
    }

    #[test]
    fn every_offered_ratio_reads_paper_length_times_n_in_metres_whatever_the_unit_was() {
        for unit in ["mm", "cm", "m", "km", "in", "ft"] {
            for n in RATIOS {
                let mut state = MeasureView { unit: unit.into(), ..Default::default() };
                state.prefs.metres = true;
                assert!(set_ratio(&mut state, n));
                assert_eq!(state.unit, "m");
                // 72 pt is one inch of paper: 25.4 mm x N, in the selected unit.
                let v = measured(&state, [0.0, 0.0], [0.0, 72.0]);
                let expected = 25.4 * n / 1000.0;
                assert!((v - expected).abs() < 1e-9 * expected.max(1.0), "1:{n} in {unit} gave {v}, wanted {expected}");
            }
        }
    }

    #[test]
    fn the_smallest_ratio_keeps_the_real_distance_within_its_field() {
        let mut state = MeasureView::default();
        assert!(set_ratio(&mut state, parse_ratio("1:0.001").expect("ratio")));
        // The real-distance field accepts 0.000001 and no less.
        assert!(state.real_distance >= 0.000001, "{}", state.real_distance);
        assert!(!set_ratio(&mut state, 1e-4));
    }

    #[test]
    fn the_ratio_field_follows_the_scale_fields() {
        let display = crate::units::Unit::Points;
        let mut state = MeasureView::default();
        state.prefs.metres = true;
        for n in [50.0, 2.5, 1.234, 0.001, 1e9] {
            assert!(set_ratio(&mut state, n));
            sync_ratio_text(&mut state, display);
            assert_eq!(state.ratio_text, format_ratio(n), "1:{n}");
        }
        // A hand edit that is still a drawing scale reads as its ratio, in another page unit too.
        assert!(set_ratio(&mut state, 50.0));
        state.page_unit = Some(PageUnit::Cm);
        sync_ratio_text(&mut state, display);
        assert_eq!(state.ratio_text, "1:5");
        state.page_unit = Some(PageUnit::Mm);
        state.real_distance = 0.1;
        sync_ratio_text(&mut state, display);
        assert_eq!(state.ratio_text, "1:100");
        // An unsupported unit or invalid paper length empties the field.
        state.unit = "ft".into();
        sync_ratio_text(&mut state, display);
        assert_eq!(state.ratio_text, "");
        state.unit = if state.prefs.metres { "m" } else { "mm" }.into();
        state.real_distance = 0.1 / 3.0;
        sync_ratio_text(&mut state, display);
        assert!((parse_ratio(&state.ratio_text).unwrap() - 100.0 / 3.0).abs() < 1e-10);
        state.drawing_points = 0.0;
        sync_ratio_text(&mut state, display);
        assert_eq!(state.ratio_text, "");
    }
}
