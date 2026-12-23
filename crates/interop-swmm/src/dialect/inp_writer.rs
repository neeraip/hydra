//! Model export (§14.13): a §2 model written as predecessor input text.
//!
//! The columns written here are the columns [`crate::dialect::objects`] and its
//! siblings read, so this module defines only what the direction itself
//! decides. Three properties define correctness, in ascending strength
//! (§14.13.2): import-export-import yields an identical model; the
//! second export is byte-identical to the first; and re-importing an
//! exported file raises none of §14.7's mutation warnings.
//!
//! **What is written is the post-validation model.** Import refuses,
//! rewrites and derives, so a model in memory has already been through
//! all three, and export writes the results of those rewrites as plain
//! values. Export is not a round trip through the original file.

use std::fmt::Write as _;

use crate::dialect::options::{AnalysisOptions, Date, FlowUnits};
use crate::engine_api::model::Network;

/// ft → m, the same exact factor import uses (§14.13.3 inverts it).
const FT: f64 = 0.3048;

/// Everything export needs to invert a §14.6 conversion.
///
/// The fields mirror the importer's converter one for one, and every
/// method here is a single division by the same constant import
/// multiplied by. That is not fussiness: §14.13.3 requires the *exact*
/// inverse, and a factor decomposed into two operations is not one.
/// Writing an infiltration rate as `depth(v) * 3600` rather than
/// `v / conductivity` rounds differently each cycle, so the second
/// export of a model differs from the first — which is exactly how
/// idempotence caught it.
///
/// Dividing once by the factor import multiplied by always lands on a
/// number that re-reads as the value held. Undoing two such factors, or
/// one import wrote as another number, does not always, so those
/// conversions state the importer's own arithmetic and [`exact`] settles
/// on the neighbour that does.
pub(crate) struct Units {
    /// True when the file's unit system is US customary.
    us: bool,
    /// m per file length unit.
    len: f64,
    /// m³/s per file flow unit.
    flow: f64,
    /// m per file suction-head unit.
    suction: f64,
    /// m/s per file conductivity unit.
    conductivity: f64,
    /// m² per file land-area unit.
    land_area: f64,
    /// m per file surface-depth unit.
    rain_depth: f64,
    /// The weir-coefficient factor: every weir form's coefficient shares
    /// the dimension, so one factor serves them all.
    weir_coeff: f64,
}

impl Units {
    fn of(options: &AnalysisOptions) -> Units {
        let us = options.flow_units.is_us();
        Units {
            us,
            len: if us { FT } else { 1.0 },
            flow: match options.flow_units {
                FlowUnits::Cfs => 0.028_316_846_592,
                FlowUnits::Gpm => 6.309_019_64e-5,
                FlowUnits::Mgd => 0.043_812_636_4,
                FlowUnits::Cms => 1.0,
                FlowUnits::Lps => 1.0e-3,
                FlowUnits::Mld => 1.0 / 86.4,
            },
            suction: if us { 0.0254 } else { 1.0e-3 },
            conductivity: if us { 0.0254 / 3600.0 } else { 1.0e-3 / 3600.0 },
            land_area: if us { 4_046.856_422_4 } else { 10_000.0 },
            rain_depth: if us { 0.0254 } else { 1.0e-3 },
            weir_coeff: if us { 0.3048_f64.sqrt() } else { 1.0 },
        }
    }
    /// m → the file's length unit.
    fn len(&self, v: f64) -> f64 {
        v / self.len
    }
    /// m² → the file's length unit squared. Import multiplies by the
    /// length factor twice, so the inverse divides by it twice.
    fn area(&self, v: f64) -> f64 {
        exact(v / self.len / self.len, v, |x| x * self.len * self.len)
    }
    /// m³ → the file's length unit cubed, as a Pump1 curve is indexed.
    fn vol(&self, v: f64) -> f64 {
        v / self.len.powi(3)
    }
    /// m³/s → the file's flow unit.
    fn flow(&self, v: f64) -> f64 {
        v / self.flow
    }
    /// m → the file's surface-depth unit (inches or millimetres).
    fn depth(&self, v: f64) -> f64 {
        v / self.rain_depth
    }
    /// m → the file's suction-head unit, which is the same measure the
    /// predecessor happens to convert through its own constant.
    fn suction(&self, v: f64) -> f64 {
        v / self.suction
    }
    /// m/s → the file's conductivity unit.
    fn rate(&self, v: f64) -> f64 {
        v / self.conductivity
    }
    /// m² → the file's land-area unit (acres or hectares).
    fn land(&self, v: f64) -> f64 {
        v / self.land_area
    }
    /// The groundwater lateral relation's flow-per-area factor: the
    /// file states these coefficients as flow per area against heads in
    /// the file's length unit, so the conversion is that factor over the
    /// length raised to the relation's own exponent (§14.6).
    fn gw_flow(&self) -> f64 {
        if self.us {
            0.028_316_846_592 / 4_046.856_422_4
        } else {
            1.0e-4
        }
    }
    /// The inverse of that conversion for one coefficient, undone in the
    /// order import applied it: import scaled then divided by the head
    /// power, so this multiplies by the power then unscales.
    fn gw_coeff(&self, v: f64, head_power: f64) -> f64 {
        let (power, scale) = (self.len.powf(head_power), self.gw_flow());
        exact(v * power / scale, v, |x| x * scale / power)
    }
    /// m/s per °C → the file's melt coefficient (depth per hour per
    /// degree on the file's own temperature scale).
    fn melt(&self, v: f64) -> f64 {
        v / (self.conductivity * if self.us { 9.0 / 5.0 } else { 1.0 })
    }
    /// °C → the file's temperature scale. A temperature is a reading
    /// rather than a quantity, so the inverse is affine.
    fn temperature(&self, v: f64) -> f64 {
        if self.us {
            v * 9.0 / 5.0 + 32.0
        } else {
            v
        }
    }
    /// The file's temperature *difference* in °C: the scale's factor
    /// without its zero, because an adjustment is added to a reading
    /// rather than being one.
    fn temperature_step(&self) -> f64 {
        if self.us {
            5.0 / 9.0
        } else {
            1.0
        }
    }
    /// The file's evaporation rate (depth per day) in m/s.
    fn evap_factor(&self) -> f64 {
        (if self.us { 0.0254 } else { 0.001 }) / 86_400.0
    }
    /// m/s → the file's evaporation rate (depth per day).
    fn evap(&self, v: f64) -> f64 {
        v / self.evap_factor()
    }
    /// m/s → the file's wind speed.
    fn wind(&self, v: f64) -> f64 {
        v / (if self.us { 0.447_04 } else { 1.0 / 3.6 })
    }
    /// m/s → the file's velocity unit.
    fn vel(&self, v: f64) -> f64 {
        self.len(v)
    }
    /// The conductivity constant itself, for the two relations that
    /// divide by it as part of a compound conversion.
    fn conductivity_of(&self) -> f64 {
        self.conductivity
    }
    /// The file's surface-depth unit raised to a relation's exponent.
    fn head_power(&self, exponent: f64) -> f64 {
        self.rain_depth.powf(exponent)
    }
    /// m^½/s → the file's weir-coefficient unit.
    fn weir(&self, v: f64) -> f64 {
        v / self.weir_coeff
    }
}

/// `computed`, or the nearest number to it that import turns back into
/// exactly `target` (§14.13.3).
///
/// Undoing a conversion of several steps rounds at each one, so it can
/// land a unit in the last place off, and the model that comes back then
/// differs from the one that was saved. A value that was
/// read from a file has such a number within a step or two. One that was
/// computed may have none, and is written as closely as it can be.
fn exact(computed: f64, target: f64, forward: impl Fn(f64) -> f64) -> f64 {
    if forward(computed) == target {
        return computed;
    }
    let (mut below, mut above) = (computed, computed);
    for _ in 0..4 {
        below = below.next_down();
        above = above.next_up();
        for candidate in [below, above] {
            if forward(candidate) == target {
                return candidate;
            }
        }
    }
    computed
}

/// A fraction as the percentage the file states.
fn pct(fraction: f64) -> f64 {
    fraction * 100.0
}

/// m → the millimetres a surface initial loss is stated in, whatever the
/// model's own units (§14.15).
fn loss_depth(v: f64) -> f64 {
    v / 1e-3
}

/// m/s → the millimetres per hour a surface continuing loss is stated in.
fn loss_rate(v: f64) -> f64 {
    v / (1e-3 / 3600.0)
}

// ── Formatting primitives ───────────────────────────────────────────────

/// A number in shortest round-trip decimal form (§14.13.3).
///
/// Rust's own `f64` display is already the shortest form that re-reads as
/// the same value, which is exactly the contract: fixed precision would
/// serialise a programmatically-set tolerance as zero.
fn num(v: f64) -> String {
    if v == 0.0 {
        // Negative zero re-reads identically but writes as `-0`, which
        // makes a second export differ from the first for no reason.
        return "0".into();
    }
    format!("{v}")
}

/// An identifier, quoted when it holds anything §14.2's lexer would split
/// on, so it survives a cycle whatever it contains.
fn id(s: &str) -> String {
    if s.is_empty() || s.chars().any(|c| c.is_whitespace() || c == '"' || c == ';') {
        format!("\"{}\"", s.replace('"', ""))
    } else {
        s.to_string()
    }
}

/// The predecessor's placeholder for an omitted value in a positional
/// column: an empty quoted string, which its lexer reads as a token
/// present and blank rather than as the next column shifted left.
const BLANK: &str = "\"\"";

/// A duration or clock time as `HH:MM:SS` (§14.13.3): a bare number
/// re-reads as decimal hours and would multiply by 3600 each cycle.
fn hms(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

/// A calendar date as `MM/DD/YYYY`.
fn date(d: Date) -> String {
    format!("{:02}/{:02}/{:04}", d.month, d.day, d.year)
}

/// A section body under construction: rows of pre-formatted fields, so
/// the section can be dropped whole when it turns out to be empty
/// (§14.13.5) and its columns aligned once at the end.
struct Rows {
    header: &'static str,
    columns: &'static [&'static str],
    rows: Vec<Vec<String>>,
}

impl Rows {
    fn new(header: &'static str, columns: &'static [&'static str]) -> Rows {
        Rows {
            header,
            columns,
            rows: Vec::new(),
        }
    }

    fn push<const N: usize>(&mut self, fields: [String; N]) {
        self.rows.push(fields.to_vec());
    }

    /// Emit the section, or nothing when it has no rows. Columns are
    /// padded to the widest entry so a written file reads like a
    /// hand-authored one; the padding is derived from the content, so a
    /// second export of the same model reproduces it exactly.
    fn write(self, out: &mut String) {
        if self.rows.is_empty() {
            return;
        }
        let n = self.rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut width = vec![0usize; n];
        for (i, w) in width.iter_mut().enumerate() {
            *w = self
                .rows
                .iter()
                .filter_map(|r| r.get(i))
                .map(|f| f.chars().count())
                .chain(self.columns.get(i).map(|c| c.chars().count() + 1))
                .max()
                .unwrap_or(0);
        }
        let _ = writeln!(out, "\n{}", self.header);
        if !self.columns.is_empty() {
            let mut line = String::from(";;");
            for (i, c) in self.columns.iter().enumerate() {
                let pad = width.get(i).copied().unwrap_or(0);
                let _ = write!(line, "{c:<pad$} ");
            }
            let _ = writeln!(out, "{}", line.trim_end());
        }
        for row in &self.rows {
            let mut line = String::new();
            for (i, f) in row.iter().enumerate() {
                let pad = width.get(i).copied().unwrap_or(0);
                let _ = write!(line, "{f:<pad$} ");
            }
            let _ = writeln!(out, "{}", line.trim_end());
        }
    }
}

/// Something in the model with no spelling in the format (§14.13.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportRefusal {
    /// The element the offending state belongs to.
    pub element: String,
    /// What about it cannot be written.
    pub reason: String,
}

impl std::fmt::Display for ExportRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.element, self.reason)
    }
}

impl std::error::Error for ExportRefusal {}

/// Write `network` as predecessor input text (§14.13).
///
/// Refuses rather than writing state the grammar has no form for: a file
/// that imports cleanly and means something else is the one outcome
/// worse than failing to write.
pub fn write_inp(network: &Network) -> Result<String, ExportRefusal> {
    check_writable(network)?;
    let u = Units::of(&network.options);
    let mut out = String::new();

    write_title(network, &mut out);
    write_options(network, &u, &mut out);
    write_vertices(network, &u, &mut out);
    write_links(network, &u, &mut out);
    write_hydrology(network, &u, &mut out);
    write_groundwater(network, &u, &mut out);
    write_lid(network, &u, &mut out);
    write_snow_rdii(network, &u, &mut out);
    write_climate(network, &u, &mut out);
    write_inlets(network, &u, &mut out);
    write_quality(network, &mut out);
    write_inflows(network, &u, &mut out);
    write_transects(network, &u, &mut out);
    write_streets(network, &u, &mut out);
    write_xsections(network, &mut out);
    write_losses(network, &u, &mut out);
    write_curves(network, &u, &mut out);
    write_tables(network, &u, &mut out);
    write_timeseries(network, &mut out);
    write_admin(network, &mut out);
    write_overland(network, &u, &mut out);
    write_display(network, &mut out);
    out.trim_start_matches('\n')
        .to_string()
        .clone_into(&mut out);
    check_finite(&out)?;
    Ok(out)
}

/// Refuse the states §14.13.6 names before writing anything, so a
/// refusal never leaves a half-written file behind.
fn check_writable(network: &Network) -> Result<(), ExportRefusal> {
    // Every collection whose members are named in the file. A line break
    // is the one thing §14.2's quoting cannot carry, so an identifier
    // holding one has no spelling at all.
    let named: [(&str, Vec<&str>); 12] = [
        (
            "node",
            network.vertices.iter().map(|v| v.id.as_str()).collect(),
        ),
        (
            "link",
            network.links.iter().map(|l| l.id.as_str()).collect(),
        ),
        (
            "subcatchment",
            network.parcels.iter().map(|p| p.id.as_str()).collect(),
        ),
        (
            "curve",
            network.curves.iter().map(|c| c.id.as_str()).collect(),
        ),
        (
            "time series",
            network.timeseries.iter().map(|t| t.id.as_str()).collect(),
        ),
        (
            "pattern",
            network.patterns.iter().map(|p| p.id.as_str()).collect(),
        ),
        (
            "rain gage",
            network.gages.iter().map(|g| g.id.as_str()).collect(),
        ),
        (
            "pollutant",
            network.constituents.iter().map(|c| c.id.as_str()).collect(),
        ),
        (
            "land use",
            network.land_uses.iter().map(|l| l.id.as_str()).collect(),
        ),
        (
            "transect",
            network.transects.iter().map(|t| t.id.as_str()).collect(),
        ),
        (
            "street",
            network.streets.iter().map(|s| s.id.as_str()).collect(),
        ),
        (
            "aquifer",
            network.aquifers.iter().map(|a| a.id.as_str()).collect(),
        ),
    ];
    for (kind, ids) in &named {
        for id in ids {
            if id.contains('\n') || id.contains('\r') {
                return Err(ExportRefusal {
                    element: format!("{kind} {}", id.replace(['\n', '\r'], "⏎")),
                    reason: "identifier contains a line break, which no quoting survives".into(),
                });
            }
        }
    }
    Ok(())
}

/// Refuse a finished export carrying a value that has no numeric
/// spelling (§14.13.6).
///
/// Checked on the output rather than on the model because [`num`] is the
/// only thing that writes a number, and it writes a non-finite one as
/// `NaN` or `inf` — spellings §14.2 refuses on the way back in. Scanning
/// what was produced is therefore complete, where a field-by-field
/// sweep of the model would be a list someone has to remember to extend.
/// The cost is that the refusal names a line rather than an element,
/// which it says plainly rather than guessing.
fn check_finite(text: &str) -> Result<(), ExportRefusal> {
    for (i, line) in text.lines().enumerate() {
        for token in line.split_whitespace() {
            let t = token.trim_start_matches('-');
            if t == "NaN" || t == "inf" {
                return Err(ExportRefusal {
                    element: format!("line {} of the export", i + 1),
                    reason: format!(
                        "a value has no numeric spelling ({token}); the line reads: {}",
                        line.trim()
                    ),
                });
            }
        }
    }
    Ok(())
}

// ── Title and options ───────────────────────────────────────────────────

fn write_title(network: &Network, out: &mut String) {
    if network.title.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n[TITLE]");
    for line in &network.title {
        let _ = writeln!(out, "{line}");
    }
}

fn write_options(network: &Network, u: &Units, out: &mut String) {
    let o = &network.options;
    let d = AnalysisOptions::default();
    let mut rows = Rows::new("[OPTIONS]", &["Option", "Value"]);
    let mut put = |k: &str, v: String| rows.push([k.to_string(), v]);

    put("FLOW_UNITS", format!("{:?}", o.flow_units).to_uppercase());
    put(
        "INFILTRATION",
        match o.infiltration {
            crate::dialect::options::InfiltrationModel::Horton => "HORTON",
            crate::dialect::options::InfiltrationModel::ModifiedHorton => "MODIFIED_HORTON",
            crate::dialect::options::InfiltrationModel::GreenAmpt => "GREEN_AMPT",
            crate::dialect::options::InfiltrationModel::ModifiedGreenAmpt => "MODIFIED_GREEN_AMPT",
            crate::dialect::options::InfiltrationModel::CurveNumber => "CURVE_NUMBER",
        }
        .to_string(),
    );
    // §14.4 substitutes every reduced form onto the one solver, and the
    // model records what was asked for; export writes that request back
    // so a cycle does not silently promote the file to dynamic wave.
    put(
        "FLOW_ROUTING",
        match o.routing_request {
            crate::dialect::options::RoutingRequest::Steady => "STEADY",
            crate::dialect::options::RoutingRequest::KinematicWave => "KINWAVE",
            crate::dialect::options::RoutingRequest::DynamicWave => "DYNWAVE",
        }
        .to_string(),
    );
    put("START_DATE", date(o.start_date));
    put("START_TIME", hms(o.start_time));
    put("END_DATE", date(o.end_date));
    put("END_TIME", hms(o.end_time));
    if let Some((rd, rt)) = o.report_start {
        put("REPORT_START_DATE", date(rd));
        put("REPORT_START_TIME", hms(rt));
    }
    if o.sweep_start != d.sweep_start || o.sweep_end != d.sweep_end {
        put("SWEEP_START", month_day(o.sweep_start));
        put("SWEEP_END", month_day(o.sweep_end));
    }
    if o.dry_days != d.dry_days {
        put("DRY_DAYS", num(o.dry_days));
    }
    put("WET_STEP", hms(o.wet_step));
    put("DRY_STEP", hms(o.dry_step));
    put("REPORT_STEP", hms(o.report_step));
    // Written always: the routing step's own default is derived from the
    // wet step by §14.4's interlocks, so omitting it makes the re-read
    // value depend on a neighbour (§14.13.4).
    put("ROUTING_STEP", num(o.routing_step));
    if o.rule_step > 0.0 {
        put("RULE_STEP", hms(o.rule_step));
    }
    put("ALLOW_PONDING", yes_no(o.allow_ponding));
    put(
        "LINK_OFFSETS",
        match o.link_offsets {
            crate::dialect::options::LinkOffsets::Depth => "DEPTH",
            crate::dialect::options::LinkOffsets::Elevation => "ELEVATION",
        }
        .to_string(),
    );
    if o.normal_flow != d.normal_flow {
        put(
            "NORMAL_FLOW_LIMITED",
            match o.normal_flow {
                crate::dialect::options::NormalFlowCriteria::Slope => "SLOPE",
                crate::dialect::options::NormalFlowCriteria::Froude => "FROUDE",
                crate::dialect::options::NormalFlowCriteria::Both => "BOTH",
                crate::dialect::options::NormalFlowCriteria::None => "NONE",
            }
            .to_string(),
        );
    }
    if o.force_main != d.force_main {
        put(
            "FORCE_MAIN_EQUATION",
            match o.force_main {
                crate::dialect::options::ForceMainEquation::HazenWilliams => "H-W",
                crate::dialect::options::ForceMainEquation::DarcyWeisbach => "D-W",
            }
            .to_string(),
        );
    }
    if o.min_slope != d.min_slope {
        put(
            "MIN_SLOPE",
            stable_inverse(o.min_slope * 100.0, o.min_slope, |v| v / 100.0),
        );
    }
    put("VARIABLE_STEP", num(o.courant_factor));
    if o.min_routing_step != d.min_routing_step {
        put("MINIMUM_STEP", num(o.min_routing_step));
    }
    if o.max_trials != d.max_trials {
        put("MAX_TRIALS", o.max_trials.to_string());
    }
    if o.head_tol != d.head_tol {
        put("HEAD_TOLERANCE", num(u.len(o.head_tol)));
    }
    if o.min_surface_area != d.min_surface_area {
        put("MIN_SURFAREA", num(u.area(o.min_surface_area)));
    }
    if o.threads != d.threads {
        put("THREADS", o.threads.to_string());
    }
    for (flag, word) in [
        (o.ignore_rainfall, "IGNORE_RAINFALL"),
        (o.ignore_snowmelt, "IGNORE_SNOWMELT"),
        (o.ignore_groundwater, "IGNORE_GROUNDWATER"),
        (o.ignore_rdii, "IGNORE_RDII"),
        (o.ignore_routing, "IGNORE_ROUTING"),
        (o.ignore_quality, "IGNORE_QUALITY"),
        (o.ignore_overland, "IGNORE_2D"),
    ] {
        if flag {
            put(word, "YES".into());
        }
    }
    if let Some(dir) = &o.temp_dir {
        put("TEMPDIR", id(dir));
    }
    rows.write(out);
}

/// A day of the year as the `MM/DD` the file states it in.
///
/// The sweeping window is stored as a day number, so writing it back
/// needs the calendar import used to read it — a common year, with no
/// leap day, because a sweeping season is a date in the year rather
/// than a date in a particular year.
fn month_day(day_of_year: u32) -> String {
    const LENGTHS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut remaining = day_of_year.max(1);
    for (i, len) in LENGTHS.iter().enumerate() {
        if remaining <= *len {
            return format!("{:02}/{:02}", i + 1, remaining);
        }
        remaining -= len;
    }
    "12/31".into()
}

fn yes_no(b: bool) -> String {
    if b { "YES" } else { "NO" }.to_string()
}

// ── Vertices ────────────────────────────────────────────────────────────

fn write_vertices(network: &Network, u: &Units, out: &mut String) {
    use crate::engine_api::model::VertexKind as K;
    let mut junctions = Rows::new(
        "[JUNCTIONS]",
        &[
            "Name",
            "Elevation",
            "MaxDepth",
            "InitDepth",
            "SurDepth",
            "Aponded",
        ],
    );
    let mut outfalls = Rows::new(
        "[OUTFALLS]",
        &["Name", "Elevation", "Type", "StageData", "Gated", "RouteTo"],
    );
    let mut storage = Rows::new(
        "[STORAGE]",
        &[
            "Name",
            "Elev",
            "MaxDepth",
            "InitDepth",
            "Shape",
            "CurveName/Params",
            "",
            "",
            "SurDepth",
            "Fevap",
            "Psi",
            "Ksat",
            "IMD",
        ],
    );
    let mut dividers = Rows::new(
        "[DIVIDERS]",
        &[
            "Name",
            "Elevation",
            "DivLink",
            "Type",
            "Parameters",
            "",
            "",
            "MaxDepth",
            "InitDepth",
            "SurDepth",
            "Aponded",
        ],
    );

    for v in &network.vertices {
        let e = num(u.len(v.invert));
        match &v.kind {
            K::Junction {
                max_depth,
                init_depth,
                surcharge_depth,
                ponded_area,
            } => junctions.push([
                id(&v.id),
                e,
                num(u.len(*max_depth)),
                num(u.len(*init_depth)),
                num(u.len(*surcharge_depth)),
                num(u.area(*ponded_area)),
            ]),
            K::Outfall {
                stage,
                flap_gate,
                route_to_parcel,
            } => {
                let (kind, data) = outfall_stage(stage, network, u);
                outfalls.push([
                    id(&v.id),
                    e,
                    kind,
                    data,
                    yes_no(*flap_gate),
                    route_to_parcel.map_or(String::new(), |p| id(&network.parcels[p].id)),
                ]);
            }
            K::Storage {
                max_depth,
                init_depth,
                geometry,
                surcharge_depth,
                evap_fraction,
                seepage,
            } => {
                let (shape, a, b, c) = storage_shape(geometry, network, u);
                let (psi, ksat, imd) = match seepage {
                    Some(s) => (
                        num(u.depth(s.suction)),
                        num(u.rate(s.conductivity)),
                        num(s.initial_deficit),
                    ),
                    None => (String::new(), String::new(), String::new()),
                };
                storage.push([
                    id(&v.id),
                    e,
                    num(u.len(*max_depth)),
                    num(u.len(*init_depth)),
                    shape,
                    a,
                    b,
                    c,
                    num(u.len(*surcharge_depth)),
                    num(*evap_fraction),
                    psi,
                    ksat,
                    imd,
                ]);
            }
            K::Divider {
                diverted_link,
                rule,
                max_depth,
                init_depth,
                surcharge_depth,
                ponded_area,
            } => {
                let (kind, p1, p2, p3) = divider_rule(rule, network, u);
                dividers.push([
                    id(&v.id),
                    e,
                    diverted_link.map_or("*".into(), |l| id(&network.links[l].id)),
                    kind,
                    p1,
                    p2,
                    p3,
                    num(u.len(*max_depth)),
                    num(u.len(*init_depth)),
                    num(u.len(*surcharge_depth)),
                    num(u.area(*ponded_area)),
                ]);
            }
        }
    }
    junctions.write(out);
    outfalls.write(out);
    storage.write(out);
    dividers.write(out);
}

fn outfall_stage(
    stage: &crate::engine_api::model::OutfallStage,
    network: &Network,
    u: &Units,
) -> (String, String) {
    use crate::engine_api::model::OutfallStage as S;
    match stage {
        S::Free => ("FREE".into(), String::new()),
        S::Normal => ("NORMAL".into(), String::new()),
        S::Fixed(elevation) => ("FIXED".into(), num(u.len(*elevation))),
        S::Tidal { curve } => ("TIDAL".into(), id(&network.curves[*curve].id)),
        S::Series { series } => ("TIMESERIES".into(), id(&network.timeseries[*series].id)),
    }
}

/// The storage geometry's file form.
///
/// The analytical shapes compile at import to $A = a_0 + a_1 y + a_2
/// y^2$, keeping only the shape's name, so the author's axes and side
/// slope are no longer in the model. They do not need to be: behaviour
/// depends on $A(y)$ alone, and re-import recompiles whatever is
/// written. Export therefore solves for **a** parameter set reproducing
/// the stored coefficients rather than *the* one the author wrote.
///
/// For the pyramid that set is unique up to swapping the two axes. For
/// the cone it is not — its coefficients satisfy $a_1^2 = 4a_0a_2$
/// identically, leaving two independent equations in three unknowns, so
/// an infinite family of cones shares one area relation. Export picks
/// the symmetric member: the circular cone. Every member is the same
/// storage unit as far as the engine is concerned, and the round trip is
/// exact because the coefficients recompile unchanged (§14.13.2).
fn storage_shape(
    geometry: &crate::engine_api::model::StorageGeometry,
    network: &Network,
    u: &Units,
) -> (String, String, String, String) {
    use crate::engine_api::model::StorageGeometry as G;
    use crate::engine_api::model::StorageShapeKind as K;
    use std::f64::consts::PI;
    match geometry {
        G::Tabular { curve } => (
            "TABULAR".into(),
            id(&network.curves[*curve].id),
            String::new(),
            String::new(),
        ),
        G::Functional {
            coeff,
            exponent,
            constant,
        } => (
            "FUNCTIONAL".into(),
            num(functional_area_coeff(*coeff, *exponent, u)),
            num(*exponent),
            num(u.area(*constant)),
        ),
        G::Shape { kind, a0, a1, a2 } => {
            let (word, la, wb, third) = match kind {
                // A = pi·a·b with a = b: one circle, no slope.
                K::Cylindrical => {
                    let a = (a0 / PI).max(0.0).sqrt();
                    ("CYLINDRICAL", 2.0 * a, 2.0 * a, 0.0)
                }
                // The circular member of the family sharing this A(y).
                K::Conical => {
                    let a = (a0 / PI).max(0.0).sqrt();
                    let z = if *a0 > 0.0 { a1 * a / (2.0 * a0) } else { 0.0 };
                    ("CONICAL", 2.0 * a, 2.0 * a, z)
                }
                // A = pi·a·b·y/h, so the height is free; taking it as one
                // metre fixes the axes and keeps the written value finite
                // whatever the coefficient's magnitude.
                K::Paraboloid => {
                    let a = (a1 / PI).max(0.0).sqrt();
                    ("PARABOLIC", 2.0 * a, 2.0 * a, 1.0)
                }
                // Uniquely invertible: the side slope comes from a2, the
                // axes are the roots of t^2 - (la+wb)t + la·wb.
                K::Pyramidal => {
                    let z = a2.max(0.0).sqrt() / 2.0;
                    let (la, wb) = if z > 0.0 {
                        let sum = a1 / (2.0 * z);
                        // Non-negative for any real pyramid, by AM-GM on
                        // the two axes; clamped against rounding alone.
                        let root = (sum * sum - 4.0 * a0).max(0.0).sqrt();
                        (0.5 * (sum + root), 0.5 * (sum - root))
                    } else {
                        let side = a0.max(0.0).sqrt();
                        (side, side)
                    };
                    ("PYRAMIDAL", la, wb, z)
                }
            };
            // The third column is a length for the paraboloid and a
            // dimensionless side slope for the other two.
            let third = if matches!(kind, K::Paraboloid) {
                u.len(third)
            } else {
                third
            };
            (word.into(), num(u.len(la)), num(u.len(wb)), num(third))
        }
    }
}

/// The §14.6 inverse for a storage area relation $A = c + a\,y^{b}$: the
/// coefficient carries an area over a length raised to the exponent.
fn functional_area_coeff(coeff: f64, exponent: f64, u: &Units) -> f64 {
    if u.us {
        exact(u.area(coeff) * FT.powf(exponent), coeff, |x| {
            x * FT.powf(2.0 - exponent)
        })
    } else {
        coeff
    }
}

fn divider_rule(
    rule: &crate::engine_api::model::DividerRule,
    network: &Network,
    u: &Units,
) -> (String, String, String, String) {
    use crate::engine_api::model::DividerRule as R;
    match rule {
        R::Overflow => (
            "OVERFLOW".into(),
            String::new(),
            String::new(),
            String::new(),
        ),
        R::Cutoff { min_flow } => (
            "CUTOFF".into(),
            num(u.flow(*min_flow)),
            String::new(),
            String::new(),
        ),
        R::Tabular { curve } => (
            "TABULAR".into(),
            id(&network.curves[*curve].id),
            String::new(),
            String::new(),
        ),
        R::Weir {
            min_flow,
            max_depth,
            coeff,
        } => (
            "WEIR".into(),
            num(u.flow(*min_flow)),
            num(u.len(*max_depth)),
            num(*coeff),
        ),
    }
}

// ── Links ───────────────────────────────────────────────────────────────

fn write_links(network: &Network, u: &Units, out: &mut String) {
    use crate::engine_api::model::LinkKind as K;
    let mut conduits = Rows::new(
        "[CONDUITS]",
        &[
            "Name",
            "FromNode",
            "ToNode",
            "Length",
            "Roughness",
            "InOffset",
            "OutOffset",
            "InitFlow",
            "MaxFlow",
        ],
    );
    let mut pumps = Rows::new(
        "[PUMPS]",
        &[
            "Name",
            "FromNode",
            "ToNode",
            "PumpCurve",
            "Status",
            "Startup",
            "Shutoff",
        ],
    );
    let mut orifices = Rows::new(
        "[ORIFICES]",
        &[
            "Name",
            "FromNode",
            "ToNode",
            "Type",
            "Offset",
            "Cd",
            "Gated",
            "CloseTime",
        ],
    );
    let mut weirs = Rows::new(
        "[WEIRS]",
        &[
            "Name",
            "FromNode",
            "ToNode",
            "Type",
            "CrestHt",
            "Cd",
            "Gated",
            "EndCon",
            "EndCoeff",
            "Surcharge",
            "RoadWidth",
            "RoadSurf",
            "CoeffCurve",
        ],
    );
    let mut outlets = Rows::new(
        "[OUTLETS]",
        &[
            "Name",
            "FromNode",
            "ToNode",
            "Offset",
            "Type",
            "QCoeff/QTable",
            "QExpon",
            "Gated",
        ],
    );

    let vid = |i: usize| id(&network.vertices[i].id);
    for l in &network.links {
        match &l.kind {
            K::Channel {
                length,
                roughness,
                offset1,
                offset2,
                init_flow,
                max_flow,
                reversed,
                ..
            } => {
                // §14.13.1: a reversed adverse-slope channel is written
                // in the user's orientation, ends and offsets together.
                let ends = [(l.from, *offset1), (l.to, *offset2)];
                let [(from, off1), (to, off2)] = if *reversed { [ends[1], ends[0]] } else { ends };
                conduits.push([
                    id(&l.id),
                    vid(from),
                    vid(to),
                    num(u.len(*length)),
                    num(*roughness),
                    offset(off1, from, network, u),
                    offset(off2, to, network, u),
                    num(u.flow(*init_flow)),
                    num(u.flow(*max_flow)),
                ]);
            }
            K::Pump {
                curve,
                initial_on,
                startup_depth,
                shutoff_depth,
                ..
            } => pumps.push([
                id(&l.id),
                vid(l.from),
                vid(l.to),
                curve.map_or("*".into(), |c| id(&network.curves[c].id)),
                if *initial_on { "ON" } else { "OFF" }.to_string(),
                num(u.len(*startup_depth)),
                num(u.len(*shutoff_depth)),
            ]),
            K::Orifice {
                orientation,
                offset: off,
                discharge_coeff,
                flap_gate,
                open_close_time,
            } => orifices.push([
                id(&l.id),
                vid(l.from),
                vid(l.to),
                match orientation {
                    crate::engine_api::model::OrificeOrientation::Bottom => "BOTTOM",
                    crate::engine_api::model::OrificeOrientation::Side => "SIDE",
                }
                .to_string(),
                offset(*off, l.from, network, u),
                num(*discharge_coeff),
                yes_no(*flap_gate),
                num(*open_close_time / 3600.0),
            ]),
            K::Weir {
                form,
                offset: off,
                discharge_coeff,
                flap_gate,
                end_contractions,
                end_coeff,
                can_surcharge,
                road_width,
                road_surface,
                coeff_curve,
            } => weirs.push([
                id(&l.id),
                vid(l.from),
                vid(l.to),
                weir_form(*form),
                offset(*off, l.from, network, u),
                num(u.weir(*discharge_coeff)),
                yes_no(*flap_gate),
                num(*end_contractions),
                num(u.weir(*end_coeff)),
                yes_no(*can_surcharge),
                num(u.len(*road_width)),
                match road_surface {
                    crate::engine_api::model::RoadSurface::Paved => "PAVED",
                    crate::engine_api::model::RoadSurface::Gravel => "GRAVEL",
                    // Positional: a coefficient curve after an absent
                    // surface would shift into its column.
                    crate::engine_api::model::RoadSurface::Unspecified => {
                        if coeff_curve.is_some() {
                            "*"
                        } else {
                            ""
                        }
                    }
                }
                .to_string(),
                coeff_curve.map_or(String::new(), |c| id(&network.curves[c].id)),
            ]),
            K::Outlet {
                offset: off,
                rating,
                head_basis,
                flap_gate,
            } => {
                let (kind, a, b) = outlet_rating(rating, *head_basis, network);
                outlets.push([
                    id(&l.id),
                    vid(l.from),
                    vid(l.to),
                    offset(*off, l.from, network, u),
                    kind,
                    a,
                    b,
                    yes_no(*flap_gate),
                ]);
            }
        }
    }
    conduits.write(out);
    pumps.write(out);
    orifices.write(out);
    weirs.write(out);
    outlets.write(out);
}

/// The offset of a link's end at `vertex`, in the convention the model
/// declares (§14.13.1).
///
/// §14.7 resolves every offset to a height above the vertex's invert, so
/// a model that declares elevations needs that invert added back. A model
/// that has not been validated still holds the elevation as read.
fn offset(
    o: crate::engine_api::model::Offset,
    vertex: usize,
    network: &Network,
    u: &Units,
) -> String {
    use crate::dialect::options::LinkOffsets;
    use crate::engine_api::model::Offset as O;
    match o {
        O::Depth(height) if network.options.link_offsets == LinkOffsets::Elevation => {
            let invert = network.vertices[vertex].invert;
            stable_inverse(u.len(height + invert), height, |x| x * u.len - invert)
        }
        O::Depth(v) | O::Elevation(v) => num(u.len(v)),
        O::Missing => "*".into(),
    }
}

fn weir_form(shape: crate::engine_api::model::WeirForm) -> String {
    use crate::engine_api::model::WeirForm as W;
    match shape {
        W::Transverse => "TRANSVERSE",
        W::SideFlow => "SIDEFLOW",
        W::VNotch => "V-NOTCH",
        W::Trapezoidal => "TRAPEZOIDAL",
        W::Roadway => "ROADWAY",
    }
    .to_string()
}

fn outlet_rating(
    rating: &crate::engine_api::model::OutletRating,
    basis: crate::engine_api::model::OutletHeadBasis,
    network: &Network,
) -> (String, String, String) {
    use crate::engine_api::model::OutletHeadBasis as B;
    use crate::engine_api::model::OutletRating as R;
    let arg = match basis {
        B::Depth => "DEPTH",
        B::Head => "HEAD",
    };
    match rating {
        // Stored as written: import applies no conversion here, so
        // neither does export (§14.13.3 inverts exactly, including by
        // doing nothing).
        R::Functional { coeff, exponent } => {
            (format!("FUNCTIONAL/{arg}"), num(*coeff), num(*exponent))
        }
        R::Tabular { curve } => (
            format!("TABULAR/{arg}"),
            id(&network.curves[*curve].id),
            String::new(),
        ),
    }
}

// ── Curves, series and patterns ─────────────────────────────────────────

/// `[INLETS]` and `[INLET_USAGE]`: the inlet designs and their
/// placements on street channels.
///
/// A design is line-oriented — a combination inlet is one design
/// carrying both a grate and a curb opening, so it writes two lines
/// under one name.
fn write_inlets(network: &Network, u: &Units, out: &mut String) {
    use crate::engine_api::model::{GrateKind as G, InletPlacement as P, ThroatAngle as A};
    if !network.inlets.is_empty() {
        let _ = writeln!(out, "\n[INLETS]");
        for d in &network.inlets {
            let name = id(&d.id);
            if let Some(g) = &d.grate {
                let _ = writeln!(
                    out,
                    "{name} {} {} {} {} {} {}",
                    if d.drop_grate { "DROP_GRATE" } else { "GRATE" },
                    num(u.len(g.length)),
                    num(u.len(g.width)),
                    match g.grate {
                        G::PBar50 => "P_BAR-50",
                        G::PBar50x100 => "P_BAR-50X100",
                        G::PBar30 => "P_BAR-30",
                        G::CurvedVane => "CURVED_VANE",
                        G::TiltBar45 => "TILT_BAR-45",
                        G::TiltBar30 => "TILT_BAR-30",
                        G::Reticuline => "RETICULINE",
                        G::Generic => "GENERIC",
                    },
                    num(g.area_ratio),
                    num(u.vel(g.splash_velocity))
                );
            }
            if let Some(c) = &d.curb {
                let _ = writeln!(
                    out,
                    "{name} {} {} {} {}",
                    if d.drop_curb { "DROP_CURB" } else { "CURB" },
                    num(u.len(c.length)),
                    num(u.len(c.height)),
                    match c.throat {
                        A::Horizontal => "HORIZONTAL",
                        A::Inclined => "INCLINED",
                        A::Vertical => "VERTICAL",
                    }
                );
            }
            if let Some(sl) = &d.slotted {
                let _ = writeln!(
                    out,
                    "{name} SLOTTED {} {}",
                    num(u.len(sl.length)),
                    num(u.len(sl.width))
                );
            }
            if let Some(curve) = d.custom_curve {
                let _ = writeln!(out, "{name} CUSTOM {}", id(&network.curves[curve].id));
            }
        }
    }

    let mut usage = Rows::new(
        "[INLET_USAGE]",
        &[
            "Conduit",
            "Inlet",
            "Node",
            "Number",
            "%Clogged",
            "MaxFlow",
            "hDStore",
            "wDStore",
            "Placement",
        ],
    );
    for p in &network.inlet_usage {
        usage.push([
            id(&network.links[p.link].id),
            id(&network.inlets[p.design].id),
            id(&network.vertices[p.capture_vertex].id),
            p.count.to_string(),
            num(p.pct_clogged),
            num(u.flow(p.flow_limit)),
            num(u.len(p.local_depression)),
            num(u.len(p.local_width)),
            match p.placement {
                P::Automatic => "AUTOMATIC",
                P::OnGrade => "ON_GRADE",
                P::OnSag => "ON_SAG",
            }
            .to_string(),
        ]);
    }
    usage.write(out);
}

/// The climate sections: `[TEMPERATURE]`, `[EVAPORATION]` and
/// `[ADJUSTMENTS]`.
///
/// `[TEMPERATURE]` is a bag of directives rather than a table — the
/// temperature source, wind, snowmelt constants and the two areal-
/// depletion curves all live under one header — so each writes its own
/// line and the section appears only if something is in it.
fn write_climate(network: &Network, u: &Units, out: &mut String) {
    use crate::engine_api::model::{
        EvaporationSource as E, FileTempUnits, TemperatureSource as T, WindSource as W,
    };
    let c = &network.climate;

    let mut lines: Vec<String> = Vec::new();
    match &c.temperature {
        Some(T::Series(ts)) => {
            lines.push(format!("TIMESERIES {}", id(&network.timeseries[*ts].id)));
        }
        Some(T::File { name, start, units }) => {
            let mut line = format!("FILE {}", id(name));
            // The start date is positional, so its absence is written
            // out or the unit word is read as the date.
            let _ = write!(line, " {}", start.map_or("*".into(), date));
            // The unit word is part of the declaration, not a default
            // the model can reconstruct, so it is always written.
            let _ = write!(
                line,
                " {}",
                match units {
                    FileTempUnits::TenthsCelsius => "C10",
                    FileTempUnits::Celsius => "C",
                    FileTempUnits::Fahrenheit => "F",
                }
            );
            lines.push(line);
        }
        None => {}
    }
    match &c.wind {
        W::File => lines.push("WINDSPEED FILE".into()),
        W::Monthly(v) => {
            let mut line = String::from("WINDSPEED MONTHLY");
            for x in v {
                let _ = write!(line, " {}", num(u.wind(*x)));
            }
            lines.push(line);
        }
    }
    if let Some(m) = &c.snowmelt {
        lines.push(format!(
            "SNOWMELT {} {} {} {} {} {}",
            num(u.temperature(m.snow_temp)),
            num(m.ati_weight),
            num(m.negative_melt_ratio),
            num(u.len(m.elevation)),
            num(m.latitude),
            // Stated in minutes, held in seconds.
            stable_inverse(m.longitude_correction / 60.0, m.longitude_correction, |x| {
                x * 60.0
            })
        ));
    }
    for (curve, word) in [(&c.adc_impervious, "IMPERV"), (&c.adc_pervious, "PERV")] {
        if let Some(v) = curve {
            let mut line = format!("ADC {word}");
            for x in v {
                let _ = write!(line, " {}", num(*x));
            }
            lines.push(line);
        }
    }
    if !lines.is_empty() {
        let _ = writeln!(out, "\n[TEMPERATURE]");
        for l in &lines {
            let _ = writeln!(out, "{l}");
        }
    }

    let mut evap: Vec<String> = Vec::new();
    match &c.evaporation {
        E::Constant(v) => evap.push(format!("CONSTANT {}", num(u.evap(*v)))),
        E::Monthly(v) => {
            let mut line = String::from("MONTHLY");
            for x in v {
                let _ = write!(line, " {}", num(u.evap(*x)));
            }
            evap.push(line);
        }
        E::Series(ts) => evap.push(format!("TIMESERIES {}", id(&network.timeseries[*ts].id))),
        E::Temperature => evap.push("TEMPERATURE".into()),
        E::File { pan } => {
            let mut line = String::from("FILE");
            for x in pan {
                let _ = write!(line, " {}", num(*x));
            }
            evap.push(line);
        }
    }
    if let Some(p) = c.recovery_pattern {
        evap.push(format!("RECOVERY {}", id(&network.patterns[p].id)));
    }
    if c.evaporate_dry_only {
        evap.push("DRY_ONLY YES".into());
    }
    let _ = writeln!(out, "\n[EVAPORATION]");
    for l in &evap {
        let _ = writeln!(out, "{l}");
    }

    // Adjustments default to no adjustment, which for the multiplicative
    // pair is one and for the additive pair is zero, so a section is
    // written only where something differs from that. The additive pair
    // carries a unit and converts; the multiplicative pair does not.
    let mut adjust: Vec<String> = Vec::new();
    for (word, values, neutral, factor) in [
        (
            "TEMPERATURE",
            &c.adjust_temperature,
            0.0,
            u.temperature_step(),
        ),
        ("EVAPORATION", &c.adjust_evaporation, 0.0, u.evap_factor()),
        ("RAINFALL", &c.adjust_rainfall, 1.0, 1.0),
        ("CONDUCTIVITY", &c.adjust_conductivity, 1.0, 1.0),
    ] {
        if values.iter().all(|v| *v == neutral) {
            continue;
        }
        let mut line = word.to_string();
        for v in values.iter() {
            let _ = write!(line, " {}", stable_inverse(*v / factor, *v, |x| x * factor));
        }
        adjust.push(line);
    }
    // A subcatchment's own monthly patterns live in this section too.
    for p in &network.parcels {
        for (word, pattern) in [
            ("N-PERV", p.n_perv_pattern),
            ("DSTORE", p.dstore_pattern),
            ("INFIL", p.infil_pattern),
        ] {
            if let Some(i) = pattern {
                adjust.push(format!(
                    "{word} {} {}",
                    id(&p.id),
                    id(&network.patterns[i].id)
                ));
            }
        }
    }
    if !adjust.is_empty() {
        let _ = writeln!(out, "\n[ADJUSTMENTS]");
        for l in &adjust {
            let _ = writeln!(out, "{l}");
        }
    }
}

/// `[SNOWPACKS]`, `[HYDROGRAPHS]` and `[RDII]`.
///
/// Melt coefficients carry a depth per hour per degree, so they invert
/// through the conductivity constant *and* a temperature scale; a base
/// temperature is a reading on a scale rather than a quantity, so it
/// inverts through the affine conversion rather than a factor.
fn write_snow_rdii(network: &Network, u: &Units, out: &mut String) {
    if !network.snowpacks.is_empty() {
        let _ = writeln!(out, "\n[SNOWPACKS]");
        for sp in &network.snowpacks {
            let name = id(&sp.id);
            // The plowable line's last column is the plowable fraction
            // of the impervious area; the other two carry their own
            // full-cover depth there instead.
            for (word, surface, last) in [
                ("PLOWABLE", &sp.plowable, Some(sp.plow_fraction)),
                ("IMPERVIOUS", &sp.impervious, None),
                ("PERVIOUS", &sp.pervious, None),
            ] {
                let Some(sf) = surface else { continue };
                let tail = last.unwrap_or_else(|| u.depth(sf.full_cover_depth.unwrap_or(0.0)));
                let _ = writeln!(
                    out,
                    "{name} {word} {} {} {} {} {} {} {}",
                    num(u.melt(sf.dh_min)),
                    num(u.melt(sf.dh_max)),
                    num(u.temperature(sf.t_base)),
                    num(sf.fw_frac),
                    num(u.depth(sf.init_depth)),
                    num(u.depth(sf.init_free_water)),
                    num(tail)
                );
            }
            if let Some(r) = &sp.removal {
                let mut line = format!("{name} REMOVAL {}", num(u.depth(r.trigger_depth)));
                for f in &r.fractions {
                    let _ = write!(line, " {}", num(*f));
                }
                if let Some(p) = r.to_parcel {
                    let _ = write!(line, " {}", id(&network.parcels[p].id));
                }
                let _ = writeln!(out, "{line}");
            }
        }
    }

    if !network.unit_hydrographs.is_empty() {
        let _ = writeln!(out, "\n[HYDROGRAPHS]");
        const MONTHS: [&str; 12] = [
            "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
        ];
        const CLASSES: [&str; 3] = ["SHORT", "MEDIUM", "LONG"];
        for g in &network.unit_hydrographs {
            let name = id(&g.id);
            if let Some(gage) = g.gage {
                let _ = writeln!(out, "{name} {}", id(&network.gages[gage].id));
            }
            for (m, classes) in g.months.iter().enumerate() {
                for (k, response) in classes.iter().enumerate() {
                    let Some(r) = response else { continue };
                    // Field order is the predecessor's: the three
                    // initial-abstraction columns are max, recovery,
                    // initial — not the order the model names them in.
                    let _ = writeln!(
                        out,
                        "{name} {} {} {} {} {} {} {} {}",
                        MONTHS[m],
                        CLASSES[k],
                        num(r.r),
                        num(r.t_peak / 3600.0),
                        num(r.k),
                        num(u.depth(r.ia_max)),
                        num(u.depth(r.ia_recovery)),
                        num(u.depth(r.ia_init))
                    );
                }
            }
        }
    }

    let mut rdii = Rows::new("[RDII]", &["Node", "UnitHydrograph", "SewerArea"]);
    for r in &network.rdii {
        rdii.push([
            id(&network.vertices[r.vertex].id),
            id(&network.unit_hydrographs[r.group].id),
            num(u.land(r.area)),
        ]);
    }
    rdii.write(out);
}

/// `[LID_CONTROLS]` and `[LID_USAGE]`: the control-measure designs and
/// where they are deployed.
///
/// The designs are line-oriented — one line per layer, each naming the
/// design again — rather than columnar, so they are written directly.
/// Three of the layer conversions are not scalings and invert
/// algebraically: a surface's void fraction is stated in the file as the
/// *vegetation* fraction that fills it, and a pavement's and a storage
/// layer's as a void *ratio* against solids rather than a fraction of
/// the whole.
fn write_lid(network: &Network, u: &Units, out: &mut String) {
    use crate::engine_api::model::{LidKind as K, ParcelOutlet};
    if !network.lid_controls.is_empty() {
        let _ = writeln!(out, "\n[LID_CONTROLS]");
        for c in &network.lid_controls {
            let name = id(&c.id);
            if let Some(kind) = c.kind {
                let _ = writeln!(
                    out,
                    "{name} {}",
                    match kind {
                        K::BioRetention => "BC",
                        K::RainGarden => "RG",
                        K::GreenRoof => "GR",
                        K::InfiltrationTrench => "IT",
                        K::PermeablePavement => "PP",
                        K::RainBarrel => "RB",
                        K::RooftopDisconnection => "RD",
                        K::VegetativeSwale => "VS",
                    }
                );
            }
            if let Some(l) = &c.surface {
                let _ = writeln!(
                    out,
                    "{name} SURFACE {} {} {} {} {}",
                    num(u.depth(l.thickness)),
                    // Stated as the fraction vegetation occupies.
                    num(exact(1.0 - l.void_frac, l.void_frac, |x| 1.0 - x)),
                    num(l.roughness),
                    num(pct(l.slope)),
                    num(l.side_slope)
                );
            }
            if let Some(l) = &c.soil {
                let _ = writeln!(
                    out,
                    "{name} SOIL {} {} {} {} {} {} {}",
                    num(u.depth(l.thickness)),
                    num(l.porosity),
                    num(l.field_capacity),
                    num(l.wilting_point),
                    num(u.rate(l.k_sat)),
                    num(l.k_slope),
                    num(u.depth(l.suction))
                );
            }
            if let Some(l) = &c.pavement {
                let _ = writeln!(
                    out,
                    "{name} PAVEMENT {} {} {} {} {} {} {}",
                    num(u.depth(l.thickness)),
                    void_ratio(l.void_frac),
                    num(l.imperv_frac),
                    num(u.rate(l.k_sat)),
                    num(l.clog_factor),
                    num(l.regen_days),
                    num(l.regen_degree)
                );
            }
            if let Some(l) = &c.storage {
                let _ = writeln!(
                    out,
                    "{name} STORAGE {} {} {} {} {}",
                    num(u.depth(l.thickness)),
                    void_ratio(l.void_frac),
                    num(u.rate(l.k_sat)),
                    num(l.clog_factor),
                    if l.covered { "YES" } else { "NO" }
                );
            }
            if let Some(l) = &c.drain {
                let _ = writeln!(
                    out,
                    "{name} DRAIN {} {} {} {} {} {} {}",
                    // Undone in the order import applied it: it scaled
                    // by conductivity then divided by the head power.
                    num(exact(
                        l.coeff * u.head_power(l.exponent) / u.conductivity_of(),
                        l.coeff,
                        |x| x * u.conductivity_of() / u.head_power(l.exponent),
                    )),
                    num(l.exponent),
                    num(u.depth(l.offset)),
                    num(l.delay / 3600.0),
                    num(u.depth(l.h_open)),
                    num(u.depth(l.h_close)),
                    l.curve.map_or(String::new(), |c| id(&network.curves[c].id))
                );
            }
            if let Some(l) = &c.drain_mat {
                let _ = writeln!(
                    out,
                    "{name} DRAINMAT {} {} {}",
                    num(u.depth(l.thickness)),
                    num(l.void_frac),
                    num(l.roughness)
                );
            }
            if !c.removals.is_empty() {
                let mut line = format!("{name} REMOVALS");
                for (ci, frac) in &c.removals {
                    let _ = write!(
                        line,
                        " {} {}",
                        id(&network.constituents[*ci].id),
                        num(pct(*frac))
                    );
                }
                let _ = writeln!(out, "{line}");
            }
        }
    }

    let mut usage = Rows::new(
        "[LID_USAGE]",
        &[
            "Subcatch",
            "LIDProcess",
            "Number",
            "Area",
            "Width",
            "InitSat",
            "FromImp",
            "ToPerv",
            "RptFile",
            "DrainTo",
            "FromPerv",
        ],
    );
    for lu in &network.lid_usage {
        usage.push([
            id(&network.parcels[lu.parcel].id),
            id(&network.lid_controls[lu.control].id),
            lu.count.to_string(),
            num(u.area(lu.area)),
            num(u.len(lu.width)),
            num(pct(lu.init_saturation)),
            num(pct(lu.from_impervious)),
            u8::from(lu.to_pervious).to_string(),
            // Positional again: a drain target after an absent report
            // file would shift into its column.
            lu.report_file.as_deref().map_or("*".into(), id),
            match lu.drain_to {
                Some(ParcelOutlet::Vertex(v)) => id(&network.vertices[v].id),
                Some(ParcelOutlet::Parcel(p)) => id(&network.parcels[p].id),
                // Refused before writing (§14.15); the arm keeps the
                // match whole.
                None | Some(ParcelOutlet::Surface) => "*".into(),
            },
            num(pct(lu.from_pervious)),
        ]);
    }
    usage.write(out);
}

/// A void fraction stated as the file's void *ratio*: voids against
/// solids rather than against the whole, so `f = r/(r+1)` inverts as
/// `r = f/(1-f)`.
fn void_ratio(void_frac: f64) -> String {
    if void_frac >= 1.0 {
        return "0".into();
    }
    stable_inverse(void_frac / (1.0 - void_frac), void_frac, |r| r / (r + 1.0))
}

/// The shortest decimal that re-imports to exactly `target`.
///
/// An algebraic inverse is not always a numerical one. A void ratio of
/// 0.4 imports to a fraction whose inverse computes as
/// 0.40000000000000013, which imports to a slightly different fraction
/// again — so the model is not a fixed point of the round trip and the
/// file is not idempotent, however exact the algebra.
///
/// Searching the decimal representations shortest-first fixes both at
/// once: it lands on the value the author wrote, because a clean value
/// is short and reproduces the target exactly, and what it returns is
/// by construction a value that re-reads as the model already holds. It
/// falls back to the computed inverse, or the neighbour of it that
/// re-reads exactly ([`exact`]), when no rounding of it round-trips.
fn stable_inverse(computed: f64, target: f64, forward: impl Fn(f64) -> f64) -> String {
    for digits in 1..=17 {
        let text = format!("{computed:.*}", digits);
        if let Ok(candidate) = text.parse::<f64>() {
            if forward(candidate) == target {
                // Re-format through `num` so the result carries the same
                // shortest-form spelling every other number does.
                return num(candidate);
            }
        }
    }
    num(exact(computed, target, forward))
}

/// The subsurface sections: aquifers, the parcels connected to them,
/// and any custom relations those connections carry.
fn write_groundwater(network: &Network, u: &Units, out: &mut String) {
    let mut aquifers = Rows::new(
        "[AQUIFERS]",
        &[
            "Name", "Por", "WP", "FC", "Ksat", "Kslope", "Tslope", "ETu", "ETs", "Seep", "Ebot",
            "Egw", "Umc", "ETupat",
        ],
    );
    for a in &network.aquifers {
        aquifers.push([
            id(&a.id),
            num(a.porosity),
            num(a.wilting_point),
            num(a.field_capacity),
            num(u.rate(a.conductivity)),
            num(a.conductivity_slope),
            num(u.len(a.tension_slope)),
            num(a.upper_evap_frac),
            num(u.len(a.lower_evap_depth)),
            num(u.rate(a.lower_loss_coeff)),
            num(u.len(a.bottom_elev)),
            num(u.len(a.water_table_elev)),
            num(a.upper_moisture),
            a.evap_pattern
                .map_or(String::new(), |p| id(&network.patterns[p].id)),
        ]);
    }
    aquifers.write(out);

    let mut links = Rows::new(
        "[GROUNDWATER]",
        &[
            "Subcatch", "Aquifer", "Node", "Esurf", "A1", "B1", "A2", "B2", "A3", "Dsw", "Egwt",
            "Ebot", "Egw", "Umc",
        ],
    );
    let mut custom = Rows::new("[GWF]", &["Subcatch", "Type", "Expression"]);
    for p in &network.parcels {
        let Some(g) = &p.groundwater else { continue };
        // The four trailing overrides are positional, and an absent one
        // means "take the aquifer's value" — which the predecessor
        // spells with a star, not with a blank.
        let over = |v: Option<f64>| v.map_or("*".into(), |x| num(u.len(x)));
        links.push([
            id(&p.id),
            id(&network.aquifers[g.aquifer].id),
            id(&network.vertices[g.vertex].id),
            num(u.len(g.surface_elev)),
            num(u.gw_coeff(g.a1, g.b1)),
            num(g.b1),
            num(u.gw_coeff(g.a2, g.b2)),
            num(g.b2),
            num(u.gw_coeff(g.a3, 2.0)),
            num(u.len(g.fixed_surface_depth)),
            over(g.threshold_elev),
            over(g.bottom_elev),
            over(g.water_table_elev),
            // The moisture override is a fraction, not a length.
            g.upper_moisture.map_or("*".into(), num),
        ]);
        // Expressions are written as authored (§14.6).
        for (kind, expr) in [
            ("LATERAL", &g.lateral_expression),
            ("DEEP", &g.deep_expression),
        ] {
            if let Some(e) = expr {
                custom
                    .rows
                    .push(vec![id(&p.id), kind.to_string(), e.clone()]);
            }
        }
    }
    links.write(out);
    custom.write(out);
}

/// The administrative sections: control rules, the report selection,
/// interface-file declarations, and routing event windows.
fn write_admin(network: &Network, out: &mut String) {
    use crate::engine_api::model::{FileMode, ReportSelection as Sel};

    // Rules are held as the lines their author wrote — §9.1 compiles
    // them from text — so they are written back unparsed. Round-tripping
    // a rule through a compiled form and out again would rewrite a
    // language this engine deliberately does not reformat.
    let c = &network.controls;
    if !c.variables.is_empty() || !c.expressions.is_empty() || !c.rules.is_empty() {
        let _ = writeln!(out, "\n[CONTROLS]");
        for v in &c.variables {
            let _ = writeln!(out, "{v}");
        }
        for e in &c.expressions {
            let _ = writeln!(out, "{e}");
        }
        for r in &c.rules {
            let _ = writeln!(out, "RULE {}", id(&r.name));
            for line in &r.lines {
                let _ = writeln!(out, "{line}");
            }
        }
    }

    let mut files = Rows::new("[FILES]", &["Usage", "Type", "Fname"]);
    let mode_word = |m: FileMode| match m {
        FileMode::No => "NO",
        FileMode::Scratch => "SCRATCH",
        FileMode::Use => "USE",
        FileMode::Save => "SAVE",
    };
    let f = &network.interface_files;
    for (slot, kind) in [
        (&f.rainfall, "RAINFALL"),
        (&f.runoff, "RUNOFF"),
        (&f.rdii, "RDII"),
    ] {
        if let Some((mode, name)) = slot {
            files.push([mode_word(*mode).to_string(), kind.to_string(), id(name)]);
        }
    }
    // Hotstart holds its two directions in separate slots so one run may
    // both load and save (§14.8); each writes its own line.
    if let Some(name) = &f.hotstart_use {
        files.push(["USE".into(), "HOTSTART".into(), id(name)]);
    }
    if let Some(name) = &f.hotstart_save {
        files.push(["SAVE".into(), "HOTSTART".into(), id(name)]);
    }
    if let Some(name) = &f.inflows {
        files.push(["USE".into(), "INFLOWS".into(), id(name)]);
    }
    if let Some(name) = &f.outflows {
        files.push(["SAVE".into(), "OUTFLOWS".into(), id(name)]);
    }
    files.write(out);

    let mut events = Rows::new("[EVENTS]", &["Start", "", "End", ""]);
    for e in &network.events {
        events.push([
            date(e.start_date),
            hms(e.start_time),
            date(e.end_date),
            hms(e.end_time),
        ]);
    }
    events.write(out);

    // §14.5: the selection lists round-trip as authored, `ALL` and
    // `NONE` included. Rewriting `ALL` as an enumeration would freeze a
    // selection that was written to follow the model.
    let r = &network.report;
    let d = crate::engine_api::model::ReportOptions::default();
    let mut report = Rows::new("[REPORT]", &["Directive", "Value"]);
    for (flag, default, word) in [
        (r.disabled, d.disabled, "DISABLED"),
        (r.input, d.input, "INPUT"),
        (r.continuity, d.continuity, "CONTINUITY"),
        (r.flow_stats, d.flow_stats, "FLOWSTATS"),
        (r.control_actions, d.control_actions, "CONTROLS"),
        (r.averages, d.averages, "AVERAGES"),
    ] {
        if flag != default {
            report.push([word.to_string(), yes_no(flag)]);
        }
    }
    let parcels = network.parcels.iter().map(|p| id(&p.id)).collect();
    let vertices = network.vertices.iter().map(|v| id(&v.id)).collect();
    let links = network.links.iter().map(|l| id(&l.id)).collect();
    let selections = [
        ("SUBCATCHMENTS", &r.parcels, parcels),
        ("NODES", &r.vertices, vertices),
        ("LINKS", &r.links, links),
    ]
    .map(|(word, sel, names): (_, _, Vec<String>)| {
        let listed: Vec<String> = match sel {
            Sel::None => Vec::new(),
            Sel::All => vec!["ALL".into()],
            Sel::Ids(ids) => ids.iter().filter_map(|i| names.get(*i).cloned()).collect(),
        };
        (word, listed)
    });
    // The lists share the section's columns, so the widest name in any of
    // them sets how many each of them fits on a line.
    let listed = selections.iter().flat_map(|(_, listed)| listed);
    let per_line = names_per_report_line(listed.map(String::len).max().unwrap_or(0));
    for (word, listed) in &selections {
        for line in listed.chunks(per_line) {
            let mut row = vec![word.to_string()];
            row.extend_from_slice(line);
            report.rows.push(row);
        }
    }
    report.write(out);
}

/// How many names one `[REPORT]` line takes when the widest name listed
/// anywhere in the section is `widest` long.
///
/// A line past §14.2's token or length limit is not read whole, and the
/// reader accumulates the lines of one directive, so a long list continues
/// on further ones. Every column is padded to the section's widest entry,
/// so the length allowed for is that of the widest.
fn names_per_report_line(widest: usize) -> usize {
    const PER_LINE: usize = 20;
    // The directive's own column, wider than the longest directive.
    const DIRECTIVE: usize = 16;
    let fit = (crate::dialect::lex::MAX_LINE - DIRECTIVE) / (widest + 1);
    fit.clamp(1, PER_LINE)
}

/// `[INFLOWS]` and `[DWF]`: what enters the network at its boundaries.
///
/// A flow inflow's baseline and its series scale both carry the flow
/// dimension, so both invert; a constituent inflow's baseline is a
/// concentration or a mass rate as written, and does not.
fn write_inflows(network: &Network, u: &Units, out: &mut String) {
    use crate::engine_api::model::InflowKind as K;

    let mut inflows = Rows::new(
        "[INFLOWS]",
        &[
            "Node",
            "Constituent",
            "TimeSeries",
            "Type",
            "Mfactor",
            "Sfactor",
            "Baseline",
            "Pattern",
        ],
    );
    for f in &network.inflows {
        let is_flow = f.kind == K::Flow;
        inflows.push([
            id(&network.vertices[f.vertex].id),
            f.constituent
                .map_or("FLOW".into(), |c| id(&network.constituents[c].id)),
            // The series column is positional and the columns after it
            // are meaningful, so an inflow with no series writes the
            // predecessor's placeholder rather than an empty field.
            f.series
                .map_or(BLANK.to_string(), |ts| id(&network.timeseries[ts].id)),
            match f.kind {
                K::Flow => "FLOW",
                K::Concentration => "CONCEN",
                K::Mass => "MASS",
            }
            .to_string(),
            num(f.units_factor),
            num(if is_flow { u.flow(f.scale) } else { f.scale }),
            num(if is_flow {
                u.flow(f.baseline)
            } else {
                f.baseline
            }),
            f.base_pattern
                .map_or(String::new(), |p| id(&network.patterns[p].id)),
        ]);
    }
    inflows.write(out);

    let mut dwf = Rows::new("[DWF]", &["Node", "Constituent", "Average", "Patterns"]);
    for d in &network.dry_weather {
        let mut row = vec![
            id(&network.vertices[d.vertex].id),
            d.constituent
                .map_or("FLOW".into(), |c| id(&network.constituents[c].id)),
            num(if d.constituent.is_none() {
                u.flow(d.average)
            } else {
                d.average
            }),
        ];
        // The four slots are positional — monthly, daily, hourly,
        // weekend — and a pattern's declared type does not have to match
        // the slot it sits in (§14.7 warns about that rather than moving
        // it), so they are written where the model holds them.
        let last = d.patterns.iter().rposition(Option::is_some);
        if let Some(last) = last {
            for slot in &d.patterns[..=last] {
                row.push(slot.map_or(BLANK.to_string(), |p| id(&network.patterns[p].id)));
            }
        }
        dwf.rows.push(row);
    }
    dwf.write(out);
}

/// The quality sections: what the constituents are, how each land use
/// accumulates and mobilises them, which parcels are covered by which
/// use, what is standing there at the start, and what any vertex does to
/// what passes through it.
///
/// Every value here is written as the file carried it. The buildup and
/// wash-off coefficients are dimensioned by their own form rather than
/// by the unit system — the model stores them in the file's column order
/// for exactly that reason — so §14.13.3's exact inverse is the identity.
fn write_quality(network: &Network, out: &mut String) {
    use crate::engine_api::model::{
        BuildupForm as B, BuildupNormalizer as N, ConcentrationUnits as Cu, TreatmentKind,
        WashoffForm as W,
    };

    let mut pollutants = Rows::new(
        "[POLLUTANTS]",
        &[
            "Name", "Units", "Crain", "Cgw", "Crdii", "Kdecay", "SnowOnly", "CoPollut", "CoFrac",
            "Cdwf", "Cinit",
        ],
    );
    for c in &network.constituents {
        pollutants.push([
            id(&c.id),
            match c.units {
                Cu::MgPerL => "MG/L",
                Cu::UgPerL => "UG/L",
                Cu::CountPerL => "#/L",
            }
            .to_string(),
            num(c.c_rain),
            num(c.c_groundwater),
            num(c.c_rdii),
            num(c.decay * 86_400.0),
            yes_no(c.snow_only),
            // The co-pollutant columns are positional, so a constituent
            // with none writes the predecessor's placeholder rather than
            // an empty field that would shift everything after it.
            c.co_constituent
                .map_or("*".into(), |i| id(&network.constituents[i].id)),
            num(c.co_fraction),
            num(c.c_dwf),
            num(c.c_init),
        ]);
    }
    pollutants.write(out);

    let mut uses = Rows::new(
        "[LANDUSES]",
        &["Name", "SweepInterval", "Availability", "LastSweep"],
    );
    let mut buildup = Rows::new(
        "[BUILDUP]",
        &[
            "LandUse",
            "Pollutant",
            "FuncType",
            "C1",
            "C2",
            "C3",
            "PerUnit",
        ],
    );
    let mut washoff = Rows::new(
        "[WASHOFF]",
        &[
            "LandUse",
            "Pollutant",
            "FuncType",
            "C1",
            "C2",
            "SweepRmvl",
            "BmpRmvl",
        ],
    );
    for lu in &network.land_uses {
        uses.push([
            id(&lu.id),
            num(lu.sweep_interval),
            num(lu.sweep_removal),
            num(lu.sweep_days_since),
        ]);
        for (ci, b) in lu.buildup.iter().enumerate() {
            let Some(b) = b else { continue };
            let word = match b.form {
                B::None => "NONE",
                B::Power => "POW",
                B::Exponential => "EXP",
                B::Saturation => "SAT",
                B::External => "EXT",
            };
            // The external form reads a series name where the others
            // read their third coefficient.
            let c3 = match (b.form, b.series) {
                (B::External, Some(ts)) => id(&network.timeseries[ts].id),
                _ => num(b.coeffs[2]),
            };
            buildup.push([
                id(&lu.id),
                id(&network.constituents[ci].id),
                word.to_string(),
                num(b.coeffs[0]),
                num(b.coeffs[1]),
                c3,
                match b.normalizer {
                    N::PerArea => "AREA",
                    N::PerCurb => "CURB",
                }
                .to_string(),
            ]);
        }
        for (ci, w) in lu.washoff.iter().enumerate() {
            let Some(w) = w else { continue };
            washoff.push([
                id(&lu.id),
                id(&network.constituents[ci].id),
                match w.form {
                    W::None => "NONE",
                    W::Exponential => "EXP",
                    W::RatingCurve => "RC",
                    W::Emc => "EMC",
                }
                .to_string(),
                num(w.coeff),
                num(w.exponent),
                num(w.sweep_efficiency),
                num(w.bmp_efficiency),
            ]);
        }
    }
    uses.write(out);
    buildup.write(out);
    washoff.write(out);

    let mut coverages = Rows::new("[COVERAGES]", &["Subcatch", "LandUse", "Percent"]);
    let mut loadings = Rows::new("[LOADINGS]", &["Subcatch", "Pollutant", "InitBuildup"]);
    for p in &network.parcels {
        for (lu, frac) in &p.land_cover {
            coverages.push([id(&p.id), id(&network.land_uses[*lu].id), num(pct(*frac))]);
        }
        for (ci, load) in &p.init_buildup {
            loadings.push([id(&p.id), id(&network.constituents[*ci].id), num(*load)]);
        }
    }
    coverages.write(out);
    loadings.write(out);

    let mut treatment = Rows::new("[TREATMENT]", &["Node", "Pollutant", "Result"]);
    for t in &network.treatments {
        // The expression is written as its author wrote it: §14.6 keeps
        // expressions unconverted precisely because a formula cannot be
        // dimensionally converted, so there is nothing to invert.
        treatment.rows.push(vec![
            id(&network.vertices[t.vertex].id),
            id(&network.constituents[t.constituent].id),
            format!(
                "{} = {}",
                match t.kind {
                    TreatmentKind::Removal => "R",
                    TreatmentKind::Concentration => "C",
                },
                t.expression
            ),
        ]);
    }
    treatment.write(out);
}

/// The hydrology sections that describe a surface: its gages, its
/// parcels, their sub-areas and their infiltration.
fn write_hydrology(network: &Network, u: &Units, out: &mut String) {
    use crate::dialect::options::InfiltrationModel as Im;
    use crate::engine_api::model::{
        GageSource, Infiltration as I, ParcelOutlet, RainFileUnit, RainForm,
    };

    let mut gages = Rows::new(
        "[RAINGAGES]",
        &["Name", "Format", "Interval", "SCF", "Source"],
    );
    for g in &network.gages {
        let mut row = vec![
            id(&g.id),
            match g.form {
                RainForm::Intensity => "INTENSITY",
                RainForm::Volume => "VOLUME",
                RainForm::Cumulative => "CUMULATIVE",
            }
            .to_string(),
            // Written as a clock, not as decimal hours: the reader takes
            // either, and a bare number is the form §14.13.3 keeps out.
            hms(g.interval),
            num(g.catch_factor),
        ];
        match &g.source {
            GageSource::Series { series } => {
                row.push("TIMESERIES".into());
                row.push(id(&network.timeseries[*series].id));
            }
            GageSource::File {
                file,
                station,
                unit,
            } => {
                row.push("FILE".into());
                row.push(id(file));
                row.push(id(station));
                // The record's own unit is optional and defaults to the
                // model's, so it is written only when the file declared
                // one (§14.13.4).
                if let Some(unit) = unit {
                    row.push(
                        match unit {
                            RainFileUnit::Inches => "IN",
                            RainFileUnit::Millimetres => "MM",
                        }
                        .to_string(),
                    );
                }
            }
        }
        gages.rows.push(row);
    }
    gages.write(out);

    let mut parcels = Rows::new(
        "[SUBCATCHMENTS]",
        &[
            "Name", "RainGage", "Outlet", "Area", "%Imperv", "Width", "%Slope", "CurbLen",
            "SnowPack",
        ],
    );
    let mut subareas = Rows::new(
        "[SUBAREAS]",
        &[
            "Subcatch",
            "N-Imperv",
            "N-Perv",
            "S-Imperv",
            "S-Perv",
            "PctZero",
            "RouteTo",
            "PctRouted",
        ],
    );
    let mut infiltration = Rows::new(
        "[INFILTRATION]",
        &["Subcatch", "Param1", "Param2", "Param3", "Param4", "Param5"],
    );
    for p in &network.parcels {
        parcels.push([
            id(&p.id),
            id(&network.gages[p.gage].id),
            match p.outlet {
                ParcelOutlet::Vertex(v) => id(&network.vertices[v].id),
                ParcelOutlet::Parcel(q) => id(&network.parcels[q].id),
                // §14.15: a surface-outlet parcel names itself — the
                // predecessor's spelling for runoff that reaches no node
                // — and `[2D_RUNOFF_MAP]` says where on the mesh it lands.
                ParcelOutlet::Surface => id(&p.id),
            },
            num(u.land(p.area)),
            num(pct(p.frac_imperv)),
            num(u.len(p.width)),
            num(pct(p.slope)),
            num(u.len(p.curb_length)),
            p.snowpack
                .map_or(String::new(), |s| id(&network.snowpacks[s].id)),
        ]);
        if let Some(sa) = &p.subareas {
            subareas.push([
                id(&p.id),
                num(sa.n_imperv),
                num(sa.n_perv),
                num(u.depth(sa.dstore_imperv)),
                num(u.depth(sa.dstore_perv)),
                num(pct(sa.frac_zero_store)),
                match sa.routing {
                    crate::engine_api::model::SubareaRouting::Outlet => "OUTLET",
                    crate::engine_api::model::SubareaRouting::Impervious => "IMPERVIOUS",
                    crate::engine_api::model::SubareaRouting::Pervious => "PERVIOUS",
                }
                .to_string(),
                num(pct(sa.frac_routed)),
            ]);
        }
        // The relation's own parameters, and, where a parcel overrides
        // the global selection, the word naming which relation they
        // belong to (§14.13.4).
        if let Some(infil) = &p.infiltration {
            let row = match infil {
                I::Horton {
                    f0,
                    f_min,
                    decay,
                    dry_time,
                    f_max,
                } => [
                    num(u.rate(*f0)),
                    num(u.rate(*f_min)),
                    num(decay * 3600.0),
                    num(dry_time / 86_400.0),
                    num(u.depth(*f_max)),
                ],
                I::GreenAmpt {
                    suction,
                    conductivity,
                    initial_deficit,
                } => [
                    num(u.suction(*suction)),
                    num(u.rate(*conductivity)),
                    num(*initial_deficit),
                    String::new(),
                    String::new(),
                ],
                // The middle column is read past rather than read: the
                // relation takes a curve number and a drying time, and
                // the reader still expects three.
                I::CurveNumber {
                    curve_number,
                    dry_time,
                } => [
                    num(*curve_number),
                    "0".into(),
                    num(dry_time / 86_400.0),
                    String::new(),
                    String::new(),
                ],
            };
            let mut fields = vec![id(&p.id)];
            fields.extend(row.into_iter().filter(|f| !f.is_empty()));
            let (word, selected) = match (infil, network.options.infiltration) {
                (I::Horton { .. }, Im::Horton | Im::ModifiedHorton) => ("HORTON", true),
                (I::Horton { .. }, _) => ("HORTON", false),
                (I::GreenAmpt { .. }, Im::GreenAmpt | Im::ModifiedGreenAmpt) => {
                    ("GREEN_AMPT", true)
                }
                (I::GreenAmpt { .. }, _) => ("GREEN_AMPT", false),
                (I::CurveNumber { .. }, Im::CurveNumber) => ("CURVE_NUMBER", true),
                (I::CurveNumber { .. }, _) => ("CURVE_NUMBER", false),
            };
            if !selected {
                fields.push(word.into());
            }
            infiltration.rows.push(fields);
        }
    }
    parcels.write(out);
    subareas.write(out);
    infiltration.write(out);
}

/// `[TRANSECTS]`, whose survey the model holds with the file's station
/// multiplier and elevation offset already applied.
///
/// Those two are written back as identity rather than recovered: the
/// stations they scaled are what the model has, and a multiplier is a
/// convenience for entering a survey, not a property of one. Writing
/// them as 1 and 0 against the scaled stations reproduces the same
/// survey, which is §14.13.2's contract.
///
/// The section is line-oriented rather than columnar — an `NC` roughness
/// line, an `X1` header, then `GR` elevation-station pairs — so it is
/// written directly instead of through the column builder.
fn write_transects(network: &Network, u: &Units, out: &mut String) {
    if network.transects.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n[TRANSECTS]");
    for t in &network.transects {
        let _ = writeln!(
            out,
            "NC {} {} {}",
            num(t.n_left),
            num(t.n_right),
            num(t.n_channel)
        );
        // Station count, bank stations, two unused columns, the meander
        // factor, then the identity multiplier and offset.
        let _ = writeln!(
            out,
            "X1 {} {} {} {} 0 0 {} 1 0",
            id(&t.id),
            t.stations.len(),
            num(u.len(t.x_left)),
            num(u.len(t.x_right)),
            num(t.meander_factor)
        );
        // Elevation first, then station — the predecessor's order, and
        // the order the model stores the pair in.
        for chunk in t.stations.chunks(3) {
            let mut line = String::from("GR");
            for (elev, station) in chunk {
                let _ = write!(line, " {} {}", num(u.len(*elev)), num(u.len(*station)));
            }
            let _ = writeln!(out, "{line}");
        }
    }
}

/// `[STREETS]`, whose two slopes the model holds as fractions and the
/// file carries as percentages.
fn write_streets(network: &Network, u: &Units, out: &mut String) {
    let mut rows = Rows::new(
        "[STREETS]",
        &[
            "Name", "Tcrown", "Hcurb", "Sx", "nRoad", "a", "W", "Sides", "Tback", "Sback", "nBack",
        ],
    );
    for st in &network.streets {
        rows.push([
            id(&st.id),
            num(u.len(st.crown_width)),
            num(u.len(st.curb_height)),
            num(pct(st.cross_slope)),
            num(st.roughness),
            num(u.len(st.gutter_depression)),
            num(u.len(st.gutter_width)),
            st.sides.to_string(),
            num(u.len(st.backing_width)),
            num(pct(st.backing_slope)),
            num(st.backing_roughness),
        ]);
    }
    rows.write(out);
}

/// `[LOSSES]`, which carries a conduit's local-loss coefficients, its
/// flap gate and its bed seepage — properties of a channel that live in
/// their own section rather than beside its geometry.
///
/// A conduit with none of them is omitted: every field defaults to zero
/// or off, so a row of zeroes says exactly what silence says (§14.13.4).
fn write_losses(network: &Network, u: &Units, out: &mut String) {
    use crate::engine_api::model::LinkKind as K;
    let mut rows = Rows::new(
        "[LOSSES]",
        &["Link", "Kentry", "Kexit", "Kavg", "FlapGate", "Seepage"],
    );
    for l in &network.links {
        let K::Channel {
            loss_inlet,
            loss_outlet,
            loss_avg,
            flap_gate,
            seepage_rate,
            ..
        } = &l.kind
        else {
            continue;
        };
        if *loss_inlet == 0.0
            && *loss_outlet == 0.0
            && *loss_avg == 0.0
            && !*flap_gate
            && *seepage_rate == 0.0
        {
            continue;
        }
        rows.push([
            id(&l.id),
            num(*loss_inlet),
            num(*loss_outlet),
            num(*loss_avg),
            yes_no(*flap_gate),
            num(u.rate(*seepage_rate)),
        ]);
    }
    rows.write(out);
}

/// A link kind's position in the export's section order, so anything
/// listing links across kinds can match it.
fn link_kind_rank(kind: &crate::engine_api::model::LinkKind) -> u8 {
    use crate::engine_api::model::LinkKind as K;
    match kind {
        K::Channel { .. } => 0,
        K::Pump { .. } => 1,
        K::Orifice { .. } => 2,
        K::Weir { .. } => 3,
        K::Outlet { .. } => 4,
    }
}

/// `[XSECTIONS]`, whose four geometry values the model keeps in the
/// file's own units (§2.7), so they are written back unconverted.
fn write_xsections(network: &Network, out: &mut String) {
    use crate::engine_api::model::{XsectReferent as R, XsectShape};
    let mut rows = Rows::new(
        "[XSECTIONS]",
        &[
            "Link", "Shape", "Geom1", "Geom2", "Geom3", "Geom4", "Barrels", "Culvert",
        ],
    );
    // Ordered by the kind grouping the link sections use, not by
    // registration order. Export groups links by kind (§14.13.5), so an
    // xsection list following registration order would come out in one
    // order on the first export and another on the second — the model is
    // the same either way, but idempotence is not, and a file that
    // differs from its own re-export hides which of the two is canonical.
    let mut ordered: Vec<&crate::engine_api::model::Link> = network.links.iter().collect();
    ordered.sort_by_key(|l| link_kind_rank(&l.kind));
    for l in ordered {
        let Some(x) = &l.cross_section else { continue };
        // A referent-carrying shape names its referent in the first
        // geometry column, where import reads it.
        // Where a referent goes is the shape's own question. A transect
        // or a street replaces the first geometry column; a custom
        // section keeps its full height there and names its curve in the
        // second. Putting them all in the first wrote a curve name into
        // a column the reader reads as a number.
        let (geom1, geom2) = match (&x.referent, x.shape) {
            (Some(R::Transect(t)), _) => (id(&network.transects[*t].id), String::new()),
            (Some(R::Street(st)), _) => (id(&network.streets[*st].id), String::new()),
            (Some(R::Curve(c)), _) => (num(x.geom_user[0]), id(&network.curves[*c].id)),
            (None, XsectShape::Irregular | XsectShape::Street | XsectShape::Custom) => {
                (String::new(), String::new())
            }
            (None, _) => (num(x.geom_user[0]), num(x.geom_user[1])),
        };
        rows.push([
            id(&l.id),
            crate::dialect::objects::xsect_word(x.shape).to_string(),
            geom1,
            geom2,
            num(x.geom_user[2]),
            num(x.geom_user[3]),
            x.barrels.to_string(),
            if x.culvert_code == 0 {
                String::new()
            } else {
                x.culvert_code.to_string()
            },
        ]);
    }
    rows.write(out);
}

/// A series time as a clock, or as decimal hours when no clock states it
/// (§14.13.3): import rounds a clock to the whole second and takes decimal
/// hours as given.
fn series_time(seconds: f64) -> String {
    if seconds >= 0.0 && seconds.fract() == 0.0 {
        hms(seconds)
    } else {
        stable_inverse(seconds / 3600.0, seconds, |h| h * 3600.0)
    }
}

/// `[TIMESERIES]`, whose values the model keeps in the consumer's own
/// units as written (§2.5), so they too are written back unconverted.
fn write_timeseries(network: &Network, out: &mut String) {
    use crate::engine_api::model::{SeriesTime, TimeSeriesSource};
    let mut rows = Rows::new("[TIMESERIES]", &["Name", "Date", "Time", "Value"]);
    for s in &network.timeseries {
        match &s.source {
            TimeSeriesSource::External { file } => {
                rows.push([id(&s.id), "FILE".into(), id(file), String::new()]);
            }
            TimeSeriesSource::Points(points) => {
                // A date anchors every later time until the next date,
                // so one is written only where it changes — repeating it
                // would re-read identically but is not what the reader's
                // own writer emits.
                let mut current: Option<Date> = None;
                for p in points {
                    let (d, t) = match p.time {
                        SeriesTime::Elapsed(sec) => (None, series_time(sec)),
                        SeriesTime::Absolute { date: dt, seconds } => {
                            (Some(dt), series_time(seconds))
                        }
                    };
                    let stamp = match d {
                        Some(dt) if current != Some(dt) => {
                            current = Some(dt);
                            date(dt)
                        }
                        _ => String::new(),
                    };
                    rows.push([id(&s.id), stamp, t, num(p.value)]);
                }
            }
        }
    }
    rows.write(out);
}

/// `[CURVES]`, each role's points inverted by the conversion
/// `io::tables` applied to them — the roles convert differently, so the
/// inverse is chosen per role rather than per column.
fn write_curves(network: &Network, u: &Units, out: &mut String) {
    use crate::engine_api::model::CurveKind as C;
    let mut rows = Rows::new("[CURVES]", &["Name", "Type", "X-Value", "Y-Value"]);
    for c in &network.curves {
        let word = match c.kind {
            C::Storage => "STORAGE",
            C::Diversion => "DIVERSION",
            C::Tidal => "TIDAL",
            C::Rating => "RATING",
            C::Control => "CONTROL",
            C::Shape => "SHAPE",
            C::WeirCoeff => "WEIR",
            C::Pump1 => "PUMP1",
            C::Pump2 => "PUMP2",
            C::Pump3 => "PUMP3",
            C::Pump4 => "PUMP4",
            C::Pump5 => "PUMP5",
        };
        for (i, (x, y)) in c.points.iter().enumerate() {
            let (fx, fy) = match c.kind {
                C::Storage => (u.len(*x), u.area(*y)),
                C::Diversion => (u.flow(*x), u.flow(*y)),
                // A tidal curve's abscissa is an hour of the day, held
                // in seconds.
                C::Tidal => (*x / 3600.0, u.len(*y)),
                C::Rating => (u.len(*x), u.flow(*y)),
                // Control and shape curves are dimensionless, or in the
                // units their consumer reads them in; either way import
                // left them alone.
                C::Control | C::Shape => (*x, *y),
                C::WeirCoeff => (u.len(*x), u.weir(*y)),
                C::Pump1 => (u.vol(*x), u.flow(*y)),
                C::Pump2 | C::Pump3 | C::Pump4 | C::Pump5 => (u.len(*x), u.flow(*y)),
            };
            // The type word rides the first line only, as the reader's
            // own writer emits it; repeating it re-reads identically but
            // is not the form the ecosystem produces.
            rows.push([
                id(&c.id),
                if i == 0 {
                    word.to_string()
                } else {
                    String::new()
                },
                num(fx),
                num(fy),
            ]);
        }
    }
    rows.write(out);
}

fn write_tables(network: &Network, u: &Units, out: &mut String) {
    let _ = u;
    let mut patterns = Rows::new("[PATTERNS]", &["Name", "Type", "Multipliers"]);
    for p in &network.patterns {
        let kind = match p.kind {
            crate::engine_api::model::PatternKind::Monthly => "MONTHLY",
            crate::engine_api::model::PatternKind::Daily => "DAILY",
            crate::engine_api::model::PatternKind::Hourly => "HOURLY",
            crate::engine_api::model::PatternKind::Weekend => "WEEKEND",
        };
        // The predecessor's reader accumulates a pattern's factors over
        // however many lines carry them; one line per pattern is the
        // form its own writer emits and re-reads identically.
        let mut row = vec![id(&p.id), kind.to_string()];
        row.extend(p.factors.iter().map(|f| num(*f)));
        patterns.rows.push(row);
    }
    patterns.write(out);
}

// ── Display metadata ────────────────────────────────────────────────────

/// The nine display-metadata sections, written from what import
/// preserved (§14.5): verbatim, in their original order, neither
/// validated nor normalised.
/// §14.15 export: every 2D section the model holds, always in SI under
/// the `;; UNITS: SI (m)` header — the one representation that
/// round-trips losslessly whatever units the model was authored in. An
/// external mesh file is inlined, never re-created.
fn write_overland(network: &Network, u: &Units, out: &mut String) {
    use crate::engine_api::overland::{
        BoundaryCondition, CellClosure, FaceReconstruction, OverlandOptions, RainfallMode,
        SeriesOrValue,
    };
    let Some(mesh) = &network.overland else {
        return;
    };
    let defaults = OverlandOptions::default();
    let o = &mesh.options;
    let _ = writeln!(out, "\n[2D_OPTIONS]\n;; UNITS: SI (m)");
    let mut opt = |key: &str, val: String| {
        let _ = writeln!(out, "{key:<20} {val}");
    };
    if o.cfl_number != defaults.cfl_number {
        opt("CFL_NUMBER", format!("{}", o.cfl_number));
    }
    if o.max_timestep != defaults.max_timestep {
        opt("MAX_TIMESTEP", format!("{}", o.max_timestep));
    }
    if o.theta != defaults.theta {
        opt("THETA", format!("{}", o.theta));
    }
    if o.froude_max != defaults.froude_max {
        opt("FROUDE_MAX", format!("{}", o.froude_max));
    }
    if o.lts_tiers != defaults.lts_tiers {
        opt("LTS_TIERS", format!("{}", o.lts_tiers));
    }
    if o.h_move != defaults.h_move {
        opt("H_MOVE", format!("{}", o.h_move));
    }
    if o.dry_depth != defaults.dry_depth {
        opt("DRY_DEPTH", format!("{}", o.dry_depth));
    }
    if o.cell_closure != defaults.cell_closure {
        opt(
            "CELL_CLOSURE",
            match o.cell_closure {
                CellClosure::Flat => "FLAT".into(),
                CellClosure::Vfr => "VFR".into(),
            },
        );
    }
    if o.face_reconstruction != defaults.face_reconstruction {
        opt(
            "FACE_RECONSTRUCTION",
            match o.face_reconstruction {
                FaceReconstruction::Mean => "MEAN".into(),
                FaceReconstruction::VfrFace => "VFR_FACE".into(),
            },
        );
    }
    if o.vfr_min_wet_frac != defaults.vfr_min_wet_frac {
        opt("VFR_MIN_WET_FRAC", format!("{}", o.vfr_min_wet_frac));
    }
    if o.advection != defaults.advection {
        opt(
            "ADVECTION",
            if o.advection {
                "YES".into()
            } else {
                "NO".into()
            },
        );
    }
    if o.rainfall_mode != defaults.rainfall_mode {
        opt(
            "RAINFALL_MODE",
            match o.rainfall_mode {
                RainfallMode::NaturalNeighbour => "NATURAL_NEIGHBOUR".into(),
                RainfallMode::System => "SYSTEM".into(),
                RainfallMode::None => "NONE".into(),
            },
        );
    }
    if o.coupling_area_auto != defaults.coupling_area_auto {
        opt("COUPLING_AREA", "AUTO".into());
    }
    if o.coupling_cd != defaults.coupling_cd {
        opt("COUPLING_CD", format!("{}", o.coupling_cd));
    }
    if o.coupling_sync != defaults.coupling_sync {
        opt("COUPLING_SYNC", format!("{}", o.coupling_sync));
    }
    if o.report_2d != defaults.report_2d {
        opt(
            "REPORT_2D",
            if o.report_2d {
                "YES".into()
            } else {
                "NO".into()
            },
        );
    }
    if let Some(file) = &o.output_file {
        opt("OUTPUT_FILE", id(file));
    }

    let _ = writeln!(out, "\n[2D_VERTICES]");
    for v in &mesh.verts {
        match &v.tag {
            Some(tag) => {
                let _ = writeln!(out, "{} {} {} {}", v.x, v.y, v.z, id(tag));
            }
            None => {
                let _ = writeln!(out, "{} {} {}", v.x, v.y, v.z);
            }
        }
    }

    let _ = writeln!(out, "\n[2D_TRIANGLES]");
    for c in &mesh.cells {
        // §14.15: the depth always writes when a tag follows it, so the
        // fifth column stays unambiguous.
        match (&c.tag, c.h0 != 0.0) {
            (Some(tag), _) => {
                let _ = writeln!(
                    out,
                    "{} {} {} {} {} {}",
                    c.v[0],
                    c.v[1],
                    c.v[2],
                    c.n,
                    c.h0,
                    id(tag)
                );
            }
            (None, true) => {
                let _ = writeln!(out, "{} {} {} {} {}", c.v[0], c.v[1], c.v[2], c.n, c.h0);
            }
            (None, false) => {
                let _ = writeln!(out, "{} {} {} {}", c.v[0], c.v[1], c.v[2], c.n);
            }
        }
    }

    if !mesh.init_velocity.is_empty() {
        let _ = writeln!(out, "\n[2D_INITIAL_VELOCITY]");
        for r in &mesh.init_velocity {
            let _ = writeln!(out, "{} {} {}", r.cell, r.u, r.v);
        }
    }
    // An unauthored exchange area stays unwritten: baking the default in
    // would pin a row that COUPLING_AREA AUTO is entitled to derive
    // (§15.6), and the grammar carries a coefficient without an area.
    let coupling_line = |out: &mut String, r: &crate::engine_api::overland::CouplingRow| {
        let (address, node) = (id(&r.address), id(&r.node));
        if r.area_authored {
            let _ = writeln!(out, "{address} {node} {} {}", r.cd, r.area);
        } else {
            let _ = writeln!(out, "{address} {node} {}", r.cd);
        }
    };
    if !mesh.vertex_couplings.is_empty() {
        let _ = writeln!(out, "\n[2D_VERTEX_NODE_MAP]");
        for r in &mesh.vertex_couplings {
            coupling_line(out, r);
        }
    }
    if !mesh.cell_couplings.is_empty() {
        let _ = writeln!(out, "\n[2D_TRIANGLE_NODE_MAP]");
        for r in &mesh.cell_couplings {
            coupling_line(out, r);
        }
    }
    // §14.15 `[2D_INLETS]`: one row per map row carrying an inlet,
    // spelt with that row's own address. Lengths are SI under the
    // header; the cap is a flow, in the model's flow units.
    let inlet_rows: Vec<(&str, &crate::engine_api::overland::CouplingRow)> = mesh
        .vertex_couplings
        .iter()
        .map(|r| ("VERTEX", r))
        .chain(mesh.cell_couplings.iter().map(|r| ("TRIANGLE", r)))
        .filter(|(_, r)| r.inlet.is_some())
        .collect();
    if !mesh.runoff_map.is_empty() {
        let _ = writeln!(out, "\n[2D_RUNOFF_MAP]");
        for r in &mesh.runoff_map {
            let kind = match r.kind {
                crate::engine_api::overland::SurfaceKind::Vertex => "VERTEX",
                crate::engine_api::overland::SurfaceKind::Cell => "TRIANGLE",
            };
            let _ = writeln!(out, "{} {kind} {}", id(&r.parcel), id(&r.address));
        }
    }
    if !inlet_rows.is_empty() {
        let _ = writeln!(out, "\n[2D_INLETS]");
        for (kind, r) in inlet_rows {
            let Some(i) = &r.inlet else { continue };
            let _ = writeln!(
                out,
                "{kind} {} {} {} {} {} {} {}",
                id(&r.address),
                id(&i.design),
                i.count,
                i.pct_clogged,
                num(u.flow(i.flow_limit)),
                i.local_depression,
                i.local_width
            );
        }
    }
    if !mesh.boundaries.is_empty() {
        let _ = writeln!(out, "\n[2D_BOUNDARY_CONDITIONS]");
        for b in &mesh.boundaries {
            let (ty, p1) = match &b.condition {
                BoundaryCondition::Wall => ("WALL", "*".to_string()),
                BoundaryCondition::NormalFlow { slope } => ("NORMAL_FLOW", format!("{slope}")),
                BoundaryCondition::Stage(SeriesOrValue::Value(v)) => {
                    ("SPECIFIED_STAGE", format!("{v}"))
                }
                BoundaryCondition::Stage(SeriesOrValue::Series(name)) => ("TS_STAGE", id(name)),
                // A flow is not a length: the header does not cover it,
                // and import converts it by the model's flow unit, so
                // that is the unit it must be written in (§14.15).
                BoundaryCondition::Flow(SeriesOrValue::Value(v)) => {
                    ("SPECIFIED_FLOW", format!("{}", u.flow(*v)))
                }
                BoundaryCondition::Flow(SeriesOrValue::Series(name)) => ("TS_FLOW", id(name)),
                BoundaryCondition::RatingCurve { curve } => ("RATING_CURVE", id(curve)),
            };
            let group = b.group.as_deref().map_or("*".into(), id);
            let _ = writeln!(out, "{} {} {ty} {p1} * {group}", b.cell, b.edge);
        }
    }
    if !mesh.conveyance.is_empty() {
        let _ = writeln!(out, "\n[2D_EDGE_CONVEYANCE]");
        for r in &mesh.conveyance {
            let _ = writeln!(out, "{} {} {}", r.from, r.to, r.factor);
        }
    }
    if !mesh.infiltration.is_empty() {
        // §14.15: SI export writes losses in millimetres and
        // millimetres per hour, the SI rain conventions.
        let _ = writeln!(out, "\n[2D_INFILTRATION]");
        for r in &mesh.infiltration {
            let (il, cl) = (loss_depth(r.il), loss_rate(r.cl));
            let _ = writeln!(out, "{} {il} {cl}", id(&r.address));
        }
    }
}

fn write_display(network: &Network, out: &mut String) {
    for section in &network.display {
        if section.lines.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n{}", section.header);
        for line in &section.lines {
            let _ = writeln!(out, "{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine_api::model::{StorageGeometry, StorageShapeKind};
    use std::f64::consts::PI;

    /// Recompile written parameters the way import does (`objects.rs`),
    /// so the assertion below tests the inversion against the compilation
    /// rather than against itself.
    fn recompile(kind: StorageShapeKind, la: f64, wb: f64, third: f64) -> (f64, f64, f64) {
        let (a, b) = (la / 2.0, wb / 2.0);
        let z = third;
        match kind {
            StorageShapeKind::Cylindrical => (PI * a * b, 0.0, 0.0),
            StorageShapeKind::Conical => (PI * a * b, 2.0 * PI * b * z, PI * b / a * z * z),
            StorageShapeKind::Paraboloid => (0.0, PI * a * b / third, 0.0),
            StorageShapeKind::Pyramidal => (la * wb, 2.0 * (la + wb) * z, 4.0 * z * z),
        }
    }

    /// §14.13.2's semantic round trip for the shapes whose parameters
    /// import discards. The written numbers need not be the author's —
    /// for a cone they cannot be, since its coefficients satisfy
    /// `a1² = 4·a0·a2` identically and leave one degree of freedom — but
    /// they must recompile to the very same area relation, because that
    /// relation is the whole of what the engine solves.
    #[test]
    fn analytical_storage_shapes_recompile_to_their_own_area_relation() {
        // SI, so the shape algebra is read without a length conversion
        // sitting between the assertion and what it is asserting about.
        let u = Units::of(&AnalysisOptions {
            flow_units: FlowUnits::Cms,
            ..AnalysisOptions::default()
        });
        // Authored parameters, chosen asymmetric so a symmetric answer
        // cannot pass by luck.
        let cases = [
            (StorageShapeKind::Cylindrical, 30.0, 12.0, 0.0),
            (StorageShapeKind::Conical, 30.0, 12.0, 2.5),
            (StorageShapeKind::Paraboloid, 30.0, 12.0, 4.0),
            (StorageShapeKind::Pyramidal, 30.0, 12.0, 2.5),
            // Degenerate side slopes: a cone and a pyramid with vertical
            // walls, where the axes are underdetermined.
            (StorageShapeKind::Conical, 30.0, 12.0, 0.0),
            (StorageShapeKind::Pyramidal, 30.0, 12.0, 0.0),
        ];
        for (kind, la, wb, third) in cases {
            let (a0, a1, a2) = recompile(kind, la, wb, third);
            let geom = StorageGeometry::Shape { kind, a0, a1, a2 };
            let network = Network::default();
            let (word, fa, fb, fc) = storage_shape(&geom, &network, &u);
            let (pa, pb, pc): (f64, f64, f64) = (
                fa.parse().expect("major"),
                fb.parse().expect("minor"),
                fc.parse().expect("third"),
            );
            // Import refuses non-positive axes, so a written shape that
            // could not be re-read is a defect however well it inverts.
            assert!(pa > 0.0 && pb > 0.0, "{word} wrote a non-positive axis");
            assert!(pc >= 0.0, "{word} wrote a negative third parameter");
            let (b0, b1, b2) = recompile(kind, pa, pb, pc);
            let close = |x: f64, y: f64| (x - y).abs() <= 1e-9 * x.abs().max(1.0);
            assert!(
                close(a0, b0) && close(a1, b1) && close(a2, b2),
                "{word} {la}x{wb}x{third}: ({a0}, {a1}, {a2}) recompiled as ({b0}, {b1}, {b2})"
            );
        }
    }

    /// Whether two vertices agree to floating-point rounding.
    fn vertex_agrees(
        x: &crate::engine_api::model::Vertex,
        y: &crate::engine_api::model::Vertex,
    ) -> bool {
        use crate::engine_api::model::{StorageGeometry as G, VertexKind as K};
        if x.invert != y.invert {
            return false;
        }
        let close = |p: f64, q: f64| (p - q).abs() <= 1e-12 * p.abs().max(1.0);
        match (&x.kind, &y.kind) {
            (
                K::Storage {
                    geometry:
                        G::Shape {
                            kind: ka,
                            a0,
                            a1,
                            a2,
                        },
                    max_depth: da,
                    init_depth: ia,
                    ..
                },
                K::Storage {
                    geometry:
                        G::Shape {
                            kind: kb,
                            a0: b0,
                            a1: b1,
                            a2: b2,
                        },
                    max_depth: db,
                    init_depth: ib,
                    ..
                },
            ) => {
                ka == kb
                    && da == db
                    && ia == ib
                    && close(*a0, *b0)
                    && close(*a1, *b1)
                    && close(*a2, *b2)
            }
            _ => x.kind == y.kind,
        }
    }

    /// §14.13.2's first property on a model exercising every node kind,
    /// every link kind and a cross-section: import, export, import again,
    /// and the two models must agree.
    ///
    /// The comparison is on the *models*, never on the two files: export
    /// is not a round trip through the original text (§14.13.1), so a
    /// text diff would fail on models that are correctly identical.
    #[test]
    fn a_model_survives_export_and_re_import() {
        let inp = "\
[OPTIONS]
FLOW_UNITS    CFS
START_DATE    06/01/2024
END_DATE      06/01/2024
END_TIME      04:00
ROUTING_STEP  10
REPORT_STEP   0:15:00

[JUNCTIONS]
J1  100.4  3  0.5  1  200
J2  100.2  3  0    0  0

[OUTFALLS]
O1  100.0  FREE  YES

[STORAGE]
S1  99.0  10  0  CONICAL  30  12  2.5
S2  98.0  8   0  TABULAR  SC1

[WEIRS]
W1  S1  S2  TRANSVERSE  0.5  3.33  NO  2  1.5

[CONDUITS]
C1  J1  J2  200  0.013  0.1  0.2  0.5  9
C2  J2  S1  150  0.015  0    0    0    0
C3  S2  O1  120  0.014  0    0    0    0
C4  J1  J2  90   0.02   0    0    0    0

[PUMPS]
P1  S1  S2  PC1  OFF  1.2  0.4

[RAINGAGES]
G1  INTENSITY  0:15  1.0  TIMESERIES  RS1

[SUBCATCHMENTS]
SUB1  G1  J1  4.5  35  400  1.2  120
SUB2  G1  SUB1  2.0  80  250  0.8  0

[SUBAREAS]
SUB1  0.015  0.24  0.06  0.2  20  PERVIOUS  40
SUB2  0.012  0.10  0.05  0.1  100  OUTLET

[INFILTRATION]
SUB1  3.5  0.6  4.14  6  1.2
SUB2  3.0  0.5  4.14  7

[POLLUTANTS]
TSS   MG/L  0.2  0.1  0.05  0.4  NO   *     0    1.5  0.3
LEAD  UG/L  0    0    0     0    YES  TSS   0.2  0    0

[LANDUSES]
RES  7  0.6  3

[BUILDUP]
RES  TSS   POW  50  0.6  0.9  AREA
RES  LEAD  EXP  20  0.4  0    CURB

[WASHOFF]
RES  TSS   EMC  50  0    30  10
RES  LEAD  RC   0.1  1.8  0   0

[COVERAGES]
SUB1  RES  75

[LOADINGS]
SUB1  TSS  12.5

[TREATMENT]
J2  TSS  R = 0.4*exp(-1.2*HRT)

[INFLOWS]
J1  FLOW  QIN   FLOW    1.0  1.5  0.02  DPAT
J1  TSS   \"\"    CONCEN  1.0  1.0  25    DPAT
J2  LEAD  \"\"    MASS    2.5  1.0  0.5

[DWF]
J2  FLOW  0.04  DPAT  \"\"  HPAT
J2  TSS   30

[PATTERNS]
DPAT  DAILY   1  1.1  1.2  1  0.9  0.8  1
HPAT  HOURLY  1  1  1  1  1  1  1  1  1.2  1.4  1.3  1.1  1  1  1  1  1  1  1  1  1  1  1  1

[LOSSES]
C1  0.5  0.8  0.1  YES  0.25

[TRANSECTS]
NC 0.03 0.04 0.02
X1 T1 5 12 28 0 0 1.4 2 1
GR 10 0  8 8  6 16  8 24  10 32

[STREETS]
ST1  20  0.5  2  0.016  2  4  1  10  4  0.02

[XSECTIONS]
C1  CIRCULAR   1.5  0  0  0  2
C2  RECT_OPEN  2    3  0  0  1
C3  CIRCULAR   1    0  0  0  1
W1  RECT_OPEN  2    4  0  0  1
C4  IRREGULAR  T1

[CURVES]
SC1  STORAGE  0  100  2  400  6  900
PC1  PUMP3    0  8    5  6    10 2
RC1  RATING   0  0    1  3.5  2  9

[TIMESERIES]
RS1  0:00  0.4
RS1  1:00  0.9
RS1  2:00  0
QIN  0:00  0.1
QIN  4:00  0.1
";
        let (a, da) = crate::dialect::objects::parse_network(inp);
        assert!(da.iter().all(|d| !d.kind.is_error()), "{da:?}");
        let text = write_inp(&a).expect("export");
        let (b, db) = crate::dialect::objects::parse_network(&text);
        assert!(
            db.iter().all(|d| !d.kind.is_error()),
            "re-import failed: {db:?}\n--- written ---\n{text}"
        );

        // Compared with a rounding tolerance, not for equality: a
        // canonical shape inversion (§14.13.5) passes through a square
        // root, so a cone's coefficients return agreeing to the last
        // ULP rather than bit-identically. Every other quantity is a
        // pure multiply and does come back exact — which is why the
        // tolerance is relative and tight rather than generous.
        assert_eq!(a.vertices.len(), b.vertices.len(), "vertex count\n{text}");
        for (x, y) in a.vertices.iter().zip(&b.vertices) {
            assert_eq!(x.id, y.id, "vertex identity\n{text}");
            assert!(
                vertex_agrees(x, y),
                "vertex {} differs\n  {:?}\n  {:?}\n{text}",
                x.id,
                x.kind,
                y.kind
            );
        }
        // Matched by identity, not by position. Export groups objects by
        // kind (§14.13.5) while a file may interleave them, so a model
        // whose author wrote weirs above conduits comes back with the
        // same links registered in a different order. The predecessor's
        // own interface does the same, and every reference between
        // objects resolves by identifier — but registration order is
        // what the results file orders elements by, so this is a
        // difference worth naming rather than hiding behind a sort.
        assert_eq!(a.links.len(), b.links.len(), "link count\n{text}");
        for x in &a.links {
            let y = b
                .links
                .iter()
                .find(|y| y.id == x.id)
                .unwrap_or_else(|| panic!("link {} missing after export\n{text}", x.id));
            assert_eq!(
                a.vertices[x.from].id, b.vertices[y.from].id,
                "link {} upstream end\n{text}",
                x.id
            );
            assert_eq!(
                a.vertices[x.to].id, b.vertices[y.to].id,
                "link {} downstream end\n{text}",
                x.id
            );
            assert_eq!(x.cross_section, y.cross_section, "link {}\n{text}", x.id);
            // Kinds carry curve indices, which the reordering also
            // shifts, so they are compared with those resolved to names.
            assert_eq!(
                format!("{:?}", x.kind).replace(char::is_numeric, ""),
                format!("{:?}", y.kind).replace(char::is_numeric, ""),
                "link {} kind\n{text}",
                x.id
            );
        }
        // Curves carry a different conversion per role, so they are
        // compared as a body rather than trusted to the link and node
        // comparisons that merely reference them.
        assert_eq!(a.inflows, b.inflows, "inflows\n{text}");
        assert_eq!(a.dry_weather, b.dry_weather, "dry weather\n{text}");
        assert_eq!(a.patterns, b.patterns, "patterns\n{text}");
        assert_eq!(a.constituents, b.constituents, "pollutants\n{text}");
        assert_eq!(a.land_uses, b.land_uses, "land uses\n{text}");
        assert_eq!(a.treatments, b.treatments, "treatment\n{text}");
        assert_eq!(a.gages, b.gages, "gages\n{text}");
        assert_eq!(a.parcels, b.parcels, "parcels\n{text}");
        assert_eq!(a.transects, b.transects, "transects\n{text}");
        assert_eq!(a.streets, b.streets, "streets\n{text}");
        assert_eq!(a.curves.len(), b.curves.len(), "curve count\n{text}");
        for x in &a.curves {
            let y = b
                .curves
                .iter()
                .find(|y| y.id == x.id)
                .unwrap_or_else(|| panic!("curve {} missing\n{text}", x.id));
            assert_eq!(x.kind, y.kind, "curve {} role\n{text}", x.id);
            assert_eq!(x.points, y.points, "curve {} points\n{text}", x.id);
        }
        assert_eq!(a.options.flow_units, b.options.flow_units);
        assert_eq!(a.options.routing_step, b.options.routing_step);
        assert_eq!(a.options.report_step, b.options.report_step);

        // §14.13.2's second property: a second export is byte-identical,
        // so no value survives one cycle and drifts on the next.
        let again = write_inp(&b).expect("second export");
        assert_eq!(text, again, "second export differs");
    }

    /// §14.13.6 refuses rather than writing state the grammar has no
    /// form for. Both refusals are asserted because a file that imports
    /// cleanly and means something else is the outcome the refusal
    /// exists to prevent — and an untested refusal is a claim, not a
    /// guarantee.
    #[test]
    fn a_value_with_no_numeric_spelling_is_refused() {
        let inp = "\
[OPTIONS]
FLOW_UNITS    CMS

[JUNCTIONS]
J1  10  3  0  0  0

[OUTFALLS]
O1  9  FREE  NO

[CONDUITS]
C1  J1  O1  100  0.01  0  0  0  0

[XSECTIONS]
C1  CIRCULAR  1  0  0  0  1
";
        let (mut net, _) = crate::dialect::objects::parse_network(inp);
        // Reachable only programmatically: §14.2 refuses `nan` on the way
        // in, so a model can hold one only if a caller put it there.
        net.vertices[0].invert = f64::NAN;
        let err = write_inp(&net).expect_err("a NaN invert must not be written");
        assert!(
            err.reason.contains("no numeric spelling"),
            "unexpected reason: {err}"
        );

        net.vertices[0].invert = f64::INFINITY;
        assert!(
            write_inp(&net).is_err(),
            "an infinite invert must not be written either"
        );

        // And the same model with the value repaired writes fine, so the
        // refusal is about the value rather than about the model.
        net.vertices[0].invert = 10.0;
        assert!(write_inp(&net).is_ok());
    }

    #[test]
    fn an_identifier_holding_a_line_break_is_refused() {
        let inp = "\
[OPTIONS]
FLOW_UNITS    CMS

[JUNCTIONS]
J1  10  3  0  0  0

[OUTFALLS]
O1  9  FREE  NO
";
        let (mut net, _) = crate::dialect::objects::parse_network(inp);
        net.vertices[0].id = "J\n1".into();
        let err = write_inp(&net).expect_err("a line break in an identifier must not be written");
        assert!(
            err.reason.contains("line break"),
            "unexpected reason: {err}"
        );
        // The element is named with the break made visible, since an
        // error message carrying a raw newline is a message in two parts.
        assert!(err.element.contains('⏎'), "unexpected element: {err}");
    }

    /// The one shape whose parameters survive: a pyramid's are unique up
    /// to swapping its axes, so export recovers what the author wrote.
    #[test]
    fn a_pyramids_own_axes_come_back() {
        // SI, so the shape algebra is read without a length conversion
        // sitting between the assertion and what it is asserting about.
        let u = Units::of(&AnalysisOptions {
            flow_units: FlowUnits::Cms,
            ..AnalysisOptions::default()
        });
        let (a0, a1, a2) = recompile(StorageShapeKind::Pyramidal, 30.0, 12.0, 2.5);
        let geom = StorageGeometry::Shape {
            kind: StorageShapeKind::Pyramidal,
            a0,
            a1,
            a2,
        };
        let (_, fa, fb, fc) = storage_shape(&geom, &Network::default(), &u);
        let (pa, pb, pc): (f64, f64, f64) = (
            fa.parse().unwrap(),
            fb.parse().unwrap(),
            fc.parse().unwrap(),
        );
        assert!((pa - 30.0).abs() < 1e-9, "major {pa}");
        assert!((pb - 12.0).abs() < 1e-9, "minor {pb}");
        assert!((pc - 2.5).abs() < 1e-9, "slope {pc}");
    }

    /// §14.13.3: every inverse lands on a number that re-reads as exactly
    /// the value held, whatever number the file stated.
    ///
    /// The forward column restates the reader's own arithmetic in
    /// literals, factor by factor and in its order, so an inverse is
    /// tested against the reader rather than against itself. The sweep is
    /// long because undoing a compound conversion step by step is right for
    /// most numbers: a single value per quantity says nothing about the
    /// ones it misses.
    #[test]
    fn every_unit_inverse_re_reads_as_the_value_held() {
        type Map<'a> = Box<dyn Fn(f64) -> f64 + 'a>;
        for flow_units in [
            FlowUnits::Cfs,
            FlowUnits::Gpm,
            FlowUnits::Mgd,
            FlowUnits::Cms,
            FlowUnits::Lps,
            FlowUnits::Mld,
        ] {
            let u = Units::of(&AnalysisOptions {
                flow_units,
                ..AnalysisOptions::default()
            });
            let us = flow_units.is_us();
            let pick = |a: f64, b: f64| if us { a } else { b };
            let len = pick(0.3048, 1.0);
            let depth = pick(0.0254, 0.001);
            let rate = pick(0.0254 / 3600.0, 0.001 / 3600.0);
            let flow = match flow_units {
                FlowUnits::Cfs => 0.028_316_846_592,
                FlowUnits::Gpm => 6.309_019_64e-5,
                FlowUnits::Mgd => 0.043_812_636_4,
                FlowUnits::Cms => 1.0,
                FlowUnits::Lps => 0.001,
                FlowUnits::Mld => 1.0 / 86.4,
            };
            let gw = pick(0.028_316_846_592 / 4_046.856_422_4, 1.0e-4);
            let evap = pick(0.0254, 0.001) / 86_400.0;
            let land = pick(4_046.856_422_4, 10_000.0);
            let weir = pick(0.3048_f64.sqrt(), 1.0);
            let wind = pick(0.447_04, 1.0 / 3.6);
            let melt = rate * pick(9.0 / 5.0, 1.0);
            let relation = pick(0.3048_f64.powf(2.0 - 0.7), 1.0);
            let table: Vec<(&str, Map, Map)> = vec![
                ("len", Box::new(|v| u.len(v)), Box::new(|x| x * len)),
                ("area", Box::new(|v| u.area(v)), Box::new(|x| x * len * len)),
                ("vol", Box::new(|v| u.vol(v)), Box::new(|x| x * len.powi(3))),
                ("flow", Box::new(|v| u.flow(v)), Box::new(|x| x * flow)),
                ("depth", Box::new(|v| u.depth(v)), Box::new(|x| x * depth)),
                (
                    "suction",
                    Box::new(|v| u.suction(v)),
                    Box::new(|x| x * depth),
                ),
                ("rate", Box::new(|v| u.rate(v)), Box::new(|x| x * rate)),
                ("land", Box::new(|v| u.land(v)), Box::new(|x| x * land)),
                (
                    "gw_coeff",
                    Box::new(|v| u.gw_coeff(v, 1.7)),
                    Box::new(|x| x * gw / len.powf(1.7)),
                ),
                ("melt", Box::new(|v| u.melt(v)), Box::new(|x| x * melt)),
                (
                    "temperature",
                    Box::new(|v| u.temperature(v)),
                    Box::new(|x| if us { (x - 32.0) * 5.0 / 9.0 } else { x }),
                ),
                ("evap", Box::new(|v| u.evap(v)), Box::new(|x| x * evap)),
                ("wind", Box::new(|v| u.wind(v)), Box::new(|x| x * wind)),
                ("weir", Box::new(|v| u.weir(v)), Box::new(|x| x * weir)),
                (
                    "functional area",
                    Box::new(|v| functional_area_coeff(v, 0.7, &u)),
                    Box::new(|x| x * relation),
                ),
                ("percent", Box::new(pct), Box::new(|x| x / 100.0)),
                (
                    "surface initial loss",
                    Box::new(loss_depth),
                    Box::new(|x| x * 1e-3),
                ),
                (
                    "surface continuing loss",
                    Box::new(loss_rate),
                    Box::new(|x| x * (1e-3 / 3600.0)),
                ),
                (
                    "per day",
                    Box::new(|v| v * 86_400.0),
                    Box::new(|x| x / 86_400.0),
                ),
                ("hours", Box::new(|v| v / 3600.0), Box::new(|x| x * 3600.0)),
            ];
            for (what, inverse, forward) in &table {
                for i in 0..=5000_i32 {
                    let stated = f64::from(i) / 100.0;
                    let held = forward(stated);
                    let written = inverse(held);
                    assert_eq!(
                        forward(written),
                        held,
                        "{what} of {stated} in {flow_units:?}, written {written}"
                    );
                    assert!(
                        (written - stated).abs() <= 1e-12 * stated.max(1.0),
                        "{what} of {stated} in {flow_units:?} moved to {written}"
                    );
                }
            }
        }
    }

    /// §14.13.3: a value a file stated in a few digits is written back in
    /// those digits, not as the longer number the arithmetic leaves.
    #[test]
    fn a_stated_number_is_written_back_in_its_own_digits() {
        use crate::engine_api::model::Offset;
        let (mut network, _) = crate::dialect::objects::parse_network(
            "[OPTIONS]\nFLOW_UNITS CFS\nLINK_OFFSETS ELEVATION\n\n[JUNCTIONS]\nJ1 101.37\n",
        );
        let u = Units::of(&network.options);
        let invert = network.vertices[0].invert;
        for i in 1..=500_i32 {
            let stated = f64::from(i) / 100.0;

            network.options.min_slope = stated / 100.0;
            let text = write_inp(&network).expect("export");
            let slope = text
                .lines()
                .find_map(|l| l.strip_prefix("MIN_SLOPE"))
                .expect("a MIN_SLOPE line");
            assert_eq!(slope.trim(), num(stated), "minimum slope");

            let elevation = f64::from(10_137 + i) / 100.0;
            let held = Offset::Depth(elevation * 0.3048 - invert);
            assert_eq!(offset(held, 0, &network, &u), num(elevation), "elevation");

            // Hours no clock states: a part of a second is left over.
            let hours = f64::from(i) + 0.0001;
            assert_eq!(series_time(hours * 3600.0), num(hours), "series time");
        }
    }

    /// §14.13.3: a series time is a clock when a whole second states it. A
    /// clock has no sign, so a time before the start is written in hours.
    #[test]
    fn a_series_time_is_a_clock_only_when_a_clock_can_state_it() {
        assert_eq!(series_time(0.0), "00:00:00");
        assert_eq!(series_time(5_400.0), "01:30:00");
        assert_eq!(series_time(5_400.5), num(5_400.5 / 3600.0));
        assert_eq!(series_time(-1_800.0), "-0.5");
    }

    /// A row is as full as the limits allow: 20 short names, fewer as the
    /// names widen, and always at least one.
    #[test]
    fn a_report_row_holds_as_many_names_as_fit() {
        assert_eq!(names_per_report_line(3), 20);
        assert_eq!(names_per_report_line(62), 16);
        assert_eq!(names_per_report_line(500), 2);
        assert_eq!(names_per_report_line(2000), 1);
    }

    /// §14.13.5: a selection too long for one line continues on further
    /// ones, and none of them is past §14.2's limits. The two selections
    /// share the section's columns, so long names in one list widen the
    /// rows of the other.
    #[test]
    fn long_report_selections_come_back_whole_whatever_their_neighbours() {
        use crate::dialect::objects::parse_network;
        use crate::engine_api::model::ReportSelection as Sel;
        for width in [3, 40, 62, 63, 64, 200, 500] {
            let mut inp = String::from("[OPTIONS]\nFLOW_UNITS LPS\n\n[JUNCTIONS]\n");
            for i in 0..45 {
                let _ = writeln!(inp, "J{i} {i}");
            }
            inp.push_str("\n[CONDUITS]\n");
            let link = |i: usize| format!("C{i:0>w$}", w = width - 1);
            for i in 0..44 {
                let _ = writeln!(inp, "{} J{i} J{} 100 0.013", link(i), i + 1);
            }
            inp.push_str("\n[REPORT]\n");
            for i in 0..45 {
                let _ = writeln!(inp, "NODES J{i}");
            }
            for i in 0..44 {
                let _ = writeln!(inp, "LINKS {}", link(i));
            }
            let (a, _) = parse_network(&inp);
            assert!(matches!(&a.report.vertices, Sel::Ids(v) if v.len() == 45));
            assert!(matches!(&a.report.links, Sel::Ids(v) if v.len() == 44));
            let text = write_inp(&a).expect("export");
            for line in text.lines() {
                assert!(
                    crate::dialect::lex::check_line_length(line).is_ok(),
                    "names of {width}: a line of {} characters",
                    line.len()
                );
            }
            let (b, _) = parse_network(&text);
            assert_eq!(a.report, b.report, "names of {width}");
        }
    }
}
