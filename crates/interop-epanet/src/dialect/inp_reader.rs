// inp — EPANET 2.3 INP file parser (spec.md §4.4).
//
// Two-pass strategy (spec.md §4.2):
//   Pass 1: Split file into sections, collecting raw line buffers.
//   Pass 2: Process sections in dependency order — nodes first, then links,
//           then controls/rules that reference both.

use std::collections::{HashMap, HashSet};

use hydra_common::Recognition;

use crate::dialect::{strip_bom, units::make_ucf, ParseError, ReadError};
use crate::engine_api::{
    ActionValue, Curve, CurveKind, CurvePoint, DemandCategory, DemandModel, FlowUnits,
    HeadLossFormula, Junction, Link, LinkBase, LinkKind, LinkStatus, LogicOp, MixModel, Network,
    Node, NodeBase, NodeKind, Pattern, Pipe, Premise, PremiseAttribute, PremiseObject,
    PremiseOperator, Pump, PumpCurveType, QualityMode, QualitySource, ReportFieldOption,
    ReportOptions, ReportSelection, ReportStatus, Reservoir, Rule, RuleAction, SimpleControl,
    SimulationOptions, SourceType, StatisticType, Tank, TriggerType, ValidationError, Valve,
    ValveType, WallOrder,
};

/// EPANET shutoff head factor for single-point pump curve expansion.
/// A 1-point curve (Q1, H1) expands to: (0, FACTOR*H1), (Q1, H1), (2*Q1, 0).
const PUMP_SHUTOFF_HEAD_FACTOR: f64 = 1.33334;

/// Return type for `parse_tags`: `(node_tags, link_tags)` maps.
type TagMaps = (HashMap<String, String>, HashMap<String, String>);

/// A section data line paired with its 1-based line number in the source file.
type SecLine<'a> = (usize, &'a str);

// ═══════════════════════════════════════════════════════════════════════════════
// Pass 1 — split file into named sections
// ═══════════════════════════════════════════════════════════════════════════════

/// The upper-cased name of a section header line, or `None` if the
/// (already trimmed) line is not one. Shared by [`split_sections`] and
/// [`section_names`] so recognition and parsing agree on what a header is.
fn section_header(trimmed: &str) -> Option<String> {
    let rest = trimmed.strip_prefix('[')?;
    let end = rest.find(']')?;
    Some(rest[..end].to_ascii_uppercase())
}

/// Collect section name → Vec of `(line_number, data_line)` pairs (comments
/// and blanks stripped).  Line numbers are 1-based positions in the input
/// text, retained so parse errors can point at the offending line.
fn split_sections(text: &str) -> HashMap<String, Vec<SecLine<'_>>> {
    // Lines accumulate per section by index, so a data line costs a push and
    // nothing else; the name map is consulted only at headers. A section that
    // appears twice continues its first occurrence's list.
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut lists: Vec<(String, Vec<SecLine<'_>>)> = Vec::new();
    let mut current: Option<usize> = None;

    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();
        if let Some(name) = section_header(trimmed) {
            if name == "END" {
                break;
            }
            let next = lists.len();
            let slot = *index.entry(name.clone()).or_insert(next);
            if slot == next {
                lists.push((name, Vec::new()));
            }
            current = Some(slot);
            continue;
        }
        let Some(slot) = current else {
            continue;
        };
        // Skip comment lines and blank lines.
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }
        let (name, list) = &mut lists[slot];
        // TITLE section: preserve raw lines (EPANET copies the full
        // line including any `;` characters as literal title text).
        if name == "TITLE" {
            list.push((line_no, trimmed));
            continue;
        }
        // Strip trailing comments (after `;`).
        let data = if let Some(pos) = trimmed.find(';') {
            trimmed[..pos].trim()
        } else {
            trimmed
        };
        if !data.is_empty() {
            list.push((line_no, data));
        }
    }
    lists.into_iter().collect()
}

/// The set of section names [`split_sections`] would produce, without
/// collecting any data line. Recognition needs only this.
fn section_names(text: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    for line in text.lines() {
        if let Some(name) = section_header(line.trim()) {
            if name == "END" {
                break;
            }
            names.insert(name);
        }
    }
    names
}

/// Sections that exist in SWMM's input format and in no EPANET 2.3 file
/// (spec §4.1.1).
///
/// Both tools write `.inp`, both open with a `[` header, and both name a
/// section `[JUNCTIONS]` — with different columns. Without this list a SWMM
/// model parses "successfully" into junctions whose max depths have become
/// demands, joined by no links, because §4.3's forward-compatibility
/// leniency skips every section it does not recognise.
///
/// Kept sorted so a reader can scan it; membership is by exact match on the
/// upper-cased section name.
const SWMM_ONLY_SECTIONS: &[&str] = &[
    "ADJUSTMENTS",
    "AQUIFERS",
    "CONDUITS",
    "COVERAGES",
    "DIVIDERS",
    "DWF",
    "EVAPORATION",
    "GWF",
    "HYDROGRAPHS",
    "INFILTRATION",
    "INFLOWS",
    "LANDUSES",
    "LID_CONTROLS",
    "LID_USAGE",
    "LOADINGS",
    "LOSSES",
    "ORIFICES",
    "OUTFALLS",
    "OUTLETS",
    "POLLUTANTS",
    "POLYGONS",
    "PROFILES",
    "RAINGAGES",
    "SNOWPACKS",
    "STORAGE",
    "SUBAREAS",
    "SUBCATCHMENTS",
    "TEMPERATURE",
    "TRANSECTS",
    "TREATMENT",
    "WEIRS",
    "XSECTIONS",
];

/// Reject an INP file that belongs to a different modelling tool (spec §4.1.1).
///
/// Positive test only: it fires on the presence of a foreign section, never
/// on the absence of an expected one — an EPANET model is not required to
/// contain any particular section, so an absence test would reject
/// legitimate sparse networks.
fn check_dialect(sections: &HashMap<String, Vec<SecLine<'_>>>) -> Result<(), ReadError> {
    // Iterate the constant, not the parsed sections, so the reported section
    // is the same for a given file regardless of HashMap ordering.
    for &name in SWMM_ONLY_SECTIONS {
        if sections.contains_key(name) {
            return Err(ReadError::ForeignDialect {
                tool: "SWMM",
                section: name,
            });
        }
    }
    Ok(())
}

/// Sections EPANET defines that SWMM's input format does not (spec §4.1.3).
///
/// Presence of any one of these is positive evidence that the file is an
/// EPANET model. The list is deliberately narrower than "every section
/// §4.3 supports": `[TITLE]`, `[OPTIONS]`, `[JUNCTIONS]`, `[PUMPS]`,
/// `[CURVES]`, `[PATTERNS]`, `[CONTROLS]`, `[REPORT]`, `[TAGS]`,
/// `[COORDINATES]`, `[VERTICES]`, `[LABELS]` and `[BACKDROP]` are omitted
/// because SWMM declares them too, so they carry no evidence either way.
///
/// Kept sorted so a reader can scan it; membership is by exact match on the
/// upper-cased section name.
const EPANET_ONLY_SECTIONS: &[&str] = &[
    "DEMANDS",
    "EMITTERS",
    "ENERGY",
    "LEAKAGE",
    "MIXING",
    "PIPES",
    "QUALITY",
    "REACTIONS",
    "RESERVOIRS",
    "ROUGHNESS",
    "SOURCES",
    "STATUS",
    "TANKS",
    "TIMES",
    "VALVES",
];

/// Judge whether these bytes are an EPANET model (spec §4.1.3).
///
/// Section names only — no field is parsed, so this stays cheap enough to
/// run against every registered engine before any model is read. Callers
/// reach it through [`crate::dialect::recognize`], which applies the §4.1 shape test
/// first.
pub(super) fn recognize_dialect(bytes: &[u8]) -> Recognition {
    let text = String::from_utf8_lossy(strip_bom(bytes));
    let sections = section_names(&text);

    // A foreign marker settles it, and outranks any shared section that
    // might otherwise look like evidence for us. Name what we think it is:
    // §2.5's optional reason turns a bare refusal into something an
    // application can actually report.
    if let Some(section) = SWMM_ONLY_SECTIONS.iter().find(|s| sections.contains(**s)) {
        return Recognition::No {
            reason: Some(format!(
                "this looks like a SWMM model, not an EPANET one \
                 (it declares a [{section}] section, which EPANET has no concept of)"
            )),
        };
    }
    if EPANET_ONLY_SECTIONS.iter().any(|s| sections.contains(*s)) {
        return Recognition::Definite;
    }
    // INP-shaped, nothing foreign, nothing exclusive: genuinely
    // indistinguishable from a stormwater model by section vocabulary.
    Recognition::Plausible
}

/// Iterate a section's data lines, attaching the section name and the line's
/// 1-based source line number to any error produced by `f`.
fn for_each_line<F>(lines: &[SecLine<'_>], section: &'static str, mut f: F) -> Result<(), ReadError>
where
    F: FnMut(&str) -> Result<(), ReadError>,
{
    for &(line_no, line) in lines {
        f(line).map_err(|e| e.at_line(section, line_no))?;
    }
    Ok(())
}

// ═══════════════════════════════════════════════════════════════════════════════
// Pass 2 — process sections in dependency order
// ═══════════════════════════════════════════════════════════════════════════════

/// Parse a raw EPANET INP file into a validated [`Network`].
///
/// This is the low-level byte-slice entry point; callers in `hydra-cli` and
/// `hydra-gui` typically use the higher-level [`crate::dialect::parse`] wrapper
/// which handles format detection.
pub fn parse_inp(bytes: &[u8]) -> Result<Network, ParseError> {
    let network = build_network(bytes, ReadMode::Strict)?;
    network.validate().map_err(ParseError::NotSimulable)?;
    Ok(network)
}

/// Which of the two parse modes (spec §4.1.2) a read is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadMode {
    Strict,
    Tolerant,
}

/// Read an INP file into a `Network` without applying the §2.9 validation
/// pass. Shared by both parse modes (spec §4.1.2) so they cannot drift: they
/// differ in what each does with `Network::validate`, and in the one line
/// shape `parse_pumps` accepts for an unfinished pump.
fn build_network(bytes: &[u8], mode: ReadMode) -> Result<Network, ReadError> {
    let text = String::from_utf8_lossy(strip_bom(bytes));

    let sections = split_sections(&text);

    // Reject another tool's INP before reading a single value out of it
    // (spec §4.1.1) — misreading it is silent, so the check must come first.
    check_dialect(&sections)?;

    // ── 0. Title lines (up to 3, preserving original text) ───────────────────
    let title: Vec<String> = sections
        .get("TITLE")
        .map(|v| v.iter().take(3).map(|&(_, s)| s.to_string()).collect())
        .unwrap_or_default();

    // ── 1. Patterns (no dependencies) ─────────────────────────────────────────
    let mut patterns = parse_patterns(
        sections
            .get("PATTERNS")
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
    )?;

    // ── 2. Curves (no dependencies) ───────────────────────────────────────────
    let mut curves = parse_curves(sections.get("CURVES").map(|v| v.as_slice()).unwrap_or(&[]))?;

    // ── 3. Options (no dependencies) ──────────────────────────────────────────
    let mut options = parse_options(sections.get("OPTIONS").map(|v| v.as_slice()).unwrap_or(&[]))?;

    // Reset qual_step and rule_timestep to sentinel 0.0 so that
    // adjust_timesteps() can default them to hyd_step/10 if the INP
    // doesn't explicitly set them via [TIMES].  (The struct default
    // is non-zero for direct API users, but during parsing EPANET
    // treats 0 as "not set, compute from hyd_step".)
    options.qual_step = 0.0;
    options.rule_timestep = 0.0;

    // ── 3a. TIMES section ─────────────────────────────────────────────────────
    apply_times(
        &mut options,
        sections.get("TIMES").map(|v| v.as_slice()).unwrap_or(&[]),
    )?;

    // ── 3b. REACTIONS section ─────────────────────────────────────────────────
    apply_reactions(
        &mut options,
        sections
            .get("REACTIONS")
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
    )?;

    // ── 3c. ENERGY section ────────────────────────────────────────────────────
    apply_energy(
        &mut options,
        sections.get("ENERGY").map(|v| v.as_slice()).unwrap_or(&[]),
    )?;

    // ── 4. Nodes (depend on nothing except node_id_to_idx building) ───────────
    let mut nodes: Vec<Node> = Vec::new();
    let mut node_id_to_idx: HashMap<String, usize> = HashMap::new();

    parse_junctions(
        sections
            .get("JUNCTIONS")
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
        &mut nodes,
        &mut node_id_to_idx,
    )?;
    parse_reservoirs(
        sections
            .get("RESERVOIRS")
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
        &mut nodes,
        &mut node_id_to_idx,
    )?;
    parse_tanks(
        sections.get("TANKS").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut nodes,
        &mut node_id_to_idx,
    )?;

    // ── 4a. Additional demands ────────────────────────────────────────────────
    apply_demands(
        sections.get("DEMANDS").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut nodes,
        &node_id_to_idx,
    )?;

    // ── 4b. Emitters ──────────────────────────────────────────────────────────
    apply_emitters(
        sections
            .get("EMITTERS")
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
        &mut nodes,
        &node_id_to_idx,
    )?;

    // ── 4c. Initial quality ───────────────────────────────────────────────────
    apply_quality(
        sections.get("QUALITY").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut nodes,
        &node_id_to_idx,
    )?;

    // ── 4d. Mixing ────────────────────────────────────────────────────────────
    apply_mixing(
        sections.get("MIXING").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut nodes,
        &node_id_to_idx,
    )?;

    // ── 4e. Sources ───────────────────────────────────────────────────────────
    apply_sources(
        sections.get("SOURCES").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut nodes,
        &node_id_to_idx,
    )?;

    // ── 5. Links (depend on node_id_to_idx) ───────────────────────────────────
    let mut links: Vec<Link> = Vec::new();
    let mut link_id_to_idx: HashMap<String, usize> = HashMap::new();

    parse_pipes(
        sections.get("PIPES").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut links,
        &mut link_id_to_idx,
        &node_id_to_idx,
    )?;
    parse_pumps(
        sections.get("PUMPS").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut links,
        &mut link_id_to_idx,
        &node_id_to_idx,
        mode,
    )?;
    parse_valves(
        sections.get("VALVES").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut links,
        &mut link_id_to_idx,
        &node_id_to_idx,
    )?;

    // ── 5a. Status overrides ──────────────────────────────────────────────────
    apply_status(
        sections.get("STATUS").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut links,
        &link_id_to_idx,
    )?;

    // ── 5b. Leakage coefficients ──────────────────────────────────────────────
    apply_leakage(
        sections.get("LEAKAGE").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut links,
        &link_id_to_idx,
    )?;

    // ── 6. Controls (depend on nodes and links) ───────────────────────────────
    let mut controls = parse_controls(
        sections
            .get("CONTROLS")
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
        &node_id_to_idx,
        &links,
        &link_id_to_idx,
    )?;

    // ── 7. Rules (depend on nodes and links) ──────────────────────────────────
    let mut rules = parse_rules(
        sections.get("RULES").map(|v| v.as_slice()).unwrap_or(&[]),
        &nodes,
        &node_id_to_idx,
        &link_id_to_idx,
    )?;

    // ── Post-processing: per-pump ENERGY settings (PUMP <id> EFFIC/PRICE/PATTERN) ──
    // These lines reference pump IDs that only exist after link parsing.
    apply_pump_energy(
        sections.get("ENERGY").map(|v| v.as_slice()).unwrap_or(&[]),
        &mut links,
        &link_id_to_idx,
        &mut curves,
    )?;

    // ── Post-processing: expand single-point pump head curves ────────────────
    // EPANET allows a 1-point pump curve (Q1, H1) and internally expands to
    // three points: (0, 1.33334·H1), (Q1, H1), (2·Q1, 0).  Our validation
    // requires ≥ 2 points, so do the expansion here.
    let pump_head_curve_ids: HashSet<String> = links
        .iter()
        .filter_map(|l| match &l.kind {
            LinkKind::Pump(p) => p.head_curve.clone(),
            _ => None,
        })
        .collect();
    let pump_effic_curve_ids: HashSet<String> = links
        .iter()
        .filter_map(|l| match &l.kind {
            LinkKind::Pump(p) => p.efficiency_curve.clone(),
            _ => None,
        })
        .collect();
    for c in &mut curves {
        if pump_head_curve_ids.contains(&c.id) && c.points.len() == 1 {
            let q1 = c.points[0].x;
            let h1 = c.points[0].y;
            c.points = vec![
                CurvePoint {
                    x: 0.0,
                    y: PUMP_SHUTOFF_HEAD_FACTOR * h1,
                },
                CurvePoint { x: q1, y: h1 },
                CurvePoint {
                    x: 2.0 * q1,
                    y: 0.0,
                },
            ];
        }
        // Tag curves referenced by pumps as PumpHead kind.
        if pump_head_curve_ids.contains(&c.id) {
            c.kind = CurveKind::PumpHead;
        }
        // Tag curves referenced as efficiency curves.
        if pump_effic_curve_ids.contains(&c.id) {
            c.kind = CurveKind::PumpEfficiency;
        }
    }

    // ── Post-processing: tag valve and tank curves ─────────────────────────────
    // Curve IDs are unique, so a one-time id → index map avoids a linear scan
    // of `curves` for every link/node that references a curve.
    let curve_index: HashMap<String, usize> = curves
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.clone(), i))
        .collect();
    for link in &links {
        if let LinkKind::Valve(v) = &link.kind {
            if let Some(ref curve_id) = v.curve {
                let target_kind = match v.valve_type {
                    ValveType::Gpv => Some(CurveKind::GpvHeadloss),
                    ValveType::Pcv => Some(CurveKind::PcvLossRatio),
                    _ => None,
                };
                if let Some(kind) = target_kind {
                    if let Some(&ci) = curve_index.get(curve_id) {
                        curves[ci].kind = kind;
                    }
                }
            }
        }
    }
    for node in &nodes {
        if let NodeKind::Tank(t) = &node.kind {
            if let Some(ref curve_id) = t.volume_curve {
                if let Some(&ci) = curve_index.get(curve_id) {
                    curves[ci].kind = CurveKind::TankVolume;
                }
            }
        }
    }

    // ── Post-processing: reclassify pump curve types ─────────────────────────
    // EPANET only uses POWER_FUNC for: 1-point curves (already expanded to 3)
    // or 3-point curves with X[0]==0. Everything else is CUSTOM (piecewise
    // linear interpolation). The initial classification set PowerFunction for
    // all pumps with a head curve; correct it here using the actual curve data.
    for link in &mut links {
        if let LinkKind::Pump(pump) = &mut link.kind {
            if pump.curve_type == PumpCurveType::PowerFunction {
                if let Some(ref curve_id) = pump.head_curve {
                    if let Some(&ci) = curve_index.get(curve_id) {
                        let curve = &curves[ci];
                        let npts = curve.points.len();
                        let is_power = npts == 3 && curve.points[0].x == 0.0;
                        if !is_power {
                            pump.curve_type = PumpCurveType::Custom;
                        }
                    }
                }
            }
        }
    }

    // ── Post-processing: implicit default pattern ────────────────────────────
    // EPANET defaults to pattern "1" when no PATTERN option is specified
    // (DEFPATID = "1" in input1.c).  Apply the same default.
    if options.default_pattern.is_none() {
        options.default_pattern = Some("1".to_string());
    }
    // EPANET treats the PATTERN option as a reference to an existing pattern ID.
    // Many INP files set `PATTERN 1` without explicitly defining pattern "1";
    // EPANET implicitly creates an all-1.0 pattern.  We do the same.
    if let Some(ref pat_id) = options.default_pattern {
        let exists = patterns.iter().any(|p| p.id == *pat_id);
        if !exists {
            patterns.push(Pattern {
                id: pat_id.clone(),
                factors: vec![1.0],
            });
        }
    }

    // ── Global emitter exponent (from OPTIONS) ────────────────────────────────
    // EPANET stores a single global exponent; Hydra stores per-junction.
    // Apply the global value to all junctions before unit conversion.
    {
        let option_lines = sections.get("OPTIONS").map(|v| v.as_slice()).unwrap_or(&[]);
        let mut global_emit_exp: f64 = 0.5; // default
        for &(_, line) in option_lines {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() >= 3
                && fields[0].eq_ignore_ascii_case("EMITTER")
                && fields[1].eq_ignore_ascii_case("EXPONENT")
            {
                if let Ok(v) = fields[2].parse::<f64>() {
                    if v > 0.0 {
                        global_emit_exp = v;
                    }
                }
            }
        }
        for node in &mut nodes {
            if let NodeKind::Junction(ref mut j) = node.kind {
                j.emitter_exp = global_emit_exp;
            }
        }
    }

    // ── Post-processing: per-element reaction coefficients ───────────────────
    apply_per_element_reactions(
        sections
            .get("REACTIONS")
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
        &mut nodes,
        &node_id_to_idx,
        &mut links,
        &link_id_to_idx,
    )?;

    // ── Unit conversion (spec.md §3): convert all values from user units
    // to internal representation (CFS, ft) ────────────────────────────────────
    crate::engine_api::model::units::apply_unit_conversion(
        &mut options,
        &mut nodes,
        &mut links,
        &mut curves,
        &mut controls,
        &mut rules,
    );

    // ── Timestep adjustment (EPANET adjustdata equivalent) ───────────────────
    // These caps mirror EPANET's adjustdata() function in input1.c.
    adjust_timesteps(&mut options);

    // ── 8. Report options ─────────────────────────────────────────────────────
    let report = parse_report(sections.get("REPORT").map(|v| v.as_slice()).unwrap_or(&[]))?;

    // ── 9. Coordinates (visual metadata, no unit conversion) ──────────────────
    let coordinates = parse_coordinates(
        sections
            .get("COORDINATES")
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
        &node_id_to_idx,
    )?;

    // ── 10. Vertices (visual metadata) ────────────────────────────────────────
    let vertices = parse_vertices(
        sections
            .get("VERTICES")
            .map(|v| v.as_slice())
            .unwrap_or(&[]),
        &link_id_to_idx,
    )?;

    // ── 11. Tags (metadata) ──────────────────────────────────────────────────
    let (node_tags, link_tags) = parse_tags(
        sections.get("TAGS").map(|v| v.as_slice()).unwrap_or(&[]),
        &node_id_to_idx,
        &link_id_to_idx,
    )?;

    let mut network = Network {
        title,
        options,
        patterns,
        curves,
        nodes,
        links,
        controls,
        rules,
        pattern_index: std::collections::HashMap::new(),
        report,
        coordinates,
        vertices,
        node_tags,
        link_tags,
    };
    network.build_pattern_index();
    Ok(network)
}

/// Parse an INP file tolerantly (spec §4.1.2): return the recovered network
/// together with its §2.9 validation errors instead of failing on them.
///
/// Fails only where nothing can be recovered — an unreadable format, another
/// tool's dialect, a malformed line, a duplicate id. A network that merely
/// violates §2.9 is returned, because that is the normal resting state of one
/// under construction: a junction exists for some interval before anything
/// connects it to a source.
///
/// The caller owns the consequence. The returned network **must not be
/// simulated** when the error list is non-empty, and those errors must be
/// surfaced rather than dropped.
pub fn parse_inp_tolerant(bytes: &[u8]) -> Result<(Network, Vec<ValidationError>), ReadError> {
    let network = build_network(bytes, ReadMode::Tolerant)?;
    let errors = network.validate().err().unwrap_or_default();
    Ok((network, errors))
}

// ═══════════════════════════════════════════════════════════════════════════════
// Section parsers
// ═══════════════════════════════════════════════════════════════════════════════

// ── Patterns ──────────────────────────────────────────────────────────────────

fn parse_patterns(lines: &[SecLine<'_>]) -> Result<Vec<Pattern>, ReadError> {
    // INP patterns: continuation lines with the same ID are concatenated.
    let mut map: HashMap<String, Vec<f64>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for_each_line(lines, "PATTERNS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Ok(());
        }
        let id = fields[0].to_string();
        if !map.contains_key(&id) {
            order.push(id.clone());
            map.insert(id.clone(), Vec::new());
        }
        for &f in &fields[1..] {
            let v = parse_f64(f, "pattern multiplier")?;
            map.entry(id.clone()).or_default().push(v);
        }
        Ok(())
    })?;

    order
        .into_iter()
        .map(|id| {
            let factors = map.remove(&id).unwrap_or_default();
            Ok(Pattern { id, factors })
        })
        .collect()
}

// ── Curves ────────────────────────────────────────────────────────────────────

fn parse_curves(lines: &[SecLine<'_>]) -> Result<Vec<Curve>, ReadError> {
    // Curves: continuation lines with the same ID add more points.
    // Curve type is inferred later based on usage context.
    let mut map: HashMap<String, Vec<CurvePoint>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for_each_line(lines, "CURVES", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 {
            return Ok(());
        }
        let id = fields[0].to_string();
        if !map.contains_key(&id) {
            order.push(id.clone());
            map.insert(id.clone(), Vec::new());
        }
        let x = parse_f64(fields[1], "curve x")?;
        let y = parse_f64(fields[2], "curve y")?;
        map.entry(id).or_default().push(CurvePoint { x, y });
        Ok(())
    })?;

    order
        .into_iter()
        .map(|id| {
            let points = map.remove(&id).unwrap_or_default();
            // Default kind; will be re-assigned when pumps/tanks/GPVs reference it.
            Ok(Curve {
                id,
                kind: CurveKind::Generic,
                points,
            })
        })
        .collect()
}

// ── Options ───────────────────────────────────────────────────────────────────

fn parse_options(lines: &[SecLine<'_>]) -> Result<SimulationOptions, ReadError> {
    let mut opts = SimulationOptions::default();
    // Track whether HTOL/QTOL were explicitly set so we can convert them
    // from user units to internal (SI) units. Default values are
    // already in internal units and must not be converted.
    let mut htol: Option<f64> = None;
    let mut qtol: Option<f64> = None;

    for_each_line(lines, "OPTIONS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.is_empty() {
            return Ok(());
        }
        let key = fields[0].to_ascii_uppercase();
        match key.as_str() {
            "UNITS" => {
                if let Some(&val) = fields.get(1) {
                    opts.flow_units = parse_flow_units(val)?;
                }
            }
            "HEADLOSS" => {
                if let Some(&val) = fields.get(1) {
                    opts.head_loss_formula = match val.to_ascii_uppercase().as_str() {
                        "H-W" => HeadLossFormula::HazenWilliams,
                        "D-W" => HeadLossFormula::DarcyWeisbach,
                        "C-M" => HeadLossFormula::ChezyManning,
                        _ => {
                            return Err(ReadError::InvalidField {
                                field: "OPTIONS.Headloss".into(),
                                reason: format!("unknown formula '{val}'"),
                            });
                        }
                    };
                }
            }
            "VISCOSITY" => {
                opts.viscosity = opt_f64(&fields, 1, "OPTIONS.Viscosity")?;
            }
            "DIFFUSIVITY" => {
                opts.diffusivity = opt_f64(&fields, 1, "OPTIONS.Diffusivity")?;
            }
            "SPECIFIC" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "GRAVITY") =>
            {
                opts.specific_gravity = opt_f64(&fields, 2, "OPTIONS.Specific Gravity")?;
            }
            "TRIALS" => {
                // Spec §2.1: max_iter ≥ 1.  A bare `as u32` cast would turn
                // 0/negative/NaN into 0, silently disabling the solver loop.
                let v = opt_f64(&fields, 1, "OPTIONS.Trials")?;
                if v.is_nan() || v < 1.0 {
                    return Err(ReadError::InvalidField {
                        field: "OPTIONS.Trials".into(),
                        reason: format!("must be >= 1, got '{v}'"),
                    });
                }
                opts.max_iter = v as u32;
            }
            "ACCURACY" => {
                // Spec §2.1: EPANET silently clamps Accuracy to [1e-5, 0.1] at
                // the file boundary (input3.c) rather than rejecting it, so a
                // file carrying an out-of-range value loads and runs. Matched
                // here for exact behavioural parity; the programmatic path is
                // bounded more permissively (spec §2.1).
                let v = opt_f64(&fields, 1, "OPTIONS.Accuracy")?;
                opts.flow_tol = v.clamp(1e-5, 0.1);
            }
            "UNBALANCED" => {
                // "Continue N" where N is extra iterations.
                if let Some(&val) = fields.get(1) {
                    match val.to_ascii_uppercase().as_str() {
                        "STOP" => {
                            opts.extra_iter = -1;
                        }
                        "CONTINUE" => {
                            opts.extra_iter = fields
                                .get(2)
                                .and_then(|s| s.parse::<i32>().ok())
                                .unwrap_or(0);
                        }
                        _ => {}
                    }
                }
            }
            "PATTERN" => {
                if let Some(&val) = fields.get(1) {
                    opts.default_pattern = Some(val.to_string());
                }
            }
            "DEMAND" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "MULTIPLIER") =>
            {
                opts.demand_multiplier = opt_f64(&fields, 2, "OPTIONS.Demand Multiplier")?;
            }
            "DEMAND" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "MODEL") => {
                if let Some(&val) = fields.get(2) {
                    opts.demand_model = match val.to_ascii_uppercase().as_str() {
                        "DDA" => DemandModel::DemandDriven,
                        "PDA" => DemandModel::PressureDriven,
                        _ => {
                            return Err(ReadError::InvalidField {
                                field: "OPTIONS.Demand Model".into(),
                                reason: format!("unknown demand model '{val}'"),
                            });
                        }
                    };
                }
            }
            "MINIMUM" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "PRESSURE") =>
            {
                opts.pda_min_pressure = opt_f64(&fields, 2, "OPTIONS.Minimum Pressure")?;
            }
            "REQUIRED" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "PRESSURE") =>
            {
                opts.pda_required_pressure = opt_f64(&fields, 2, "OPTIONS.Required Pressure")?;
            }
            "PRESSURE" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "EXPONENT") =>
            {
                opts.pda_pressure_exponent = opt_f64(&fields, 2, "OPTIONS.Pressure Exponent")?;
            }
            "EMITTER" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "EXPONENT") =>
            {
                // Applied to the junctions in build_network; checked here so a
                // bad value names its line.
                let Some(value) = fields.get(2) else {
                    return Ok(());
                };
                let v = parse_f64(value, "OPTIONS.Emitter Exponent")?;
                if v <= 0.0 {
                    return Err(invalid(
                        "OPTIONS.Emitter Exponent",
                        format!("must be greater than 0, got '{v}'"),
                    ));
                }
            }
            "QUALITY" => {
                // "Quality Chemical mg/L" or "Quality Age" or "Quality Trace <node>"
                if let Some(&val) = fields.get(1) {
                    match val.to_ascii_uppercase().as_str() {
                        "NONE" | "NO" => {
                            opts.quality_mode = QualityMode::None;
                        }
                        "AGE" => {
                            opts.quality_mode = QualityMode::Age;
                        }
                        "TRACE" => {
                            opts.quality_mode = QualityMode::Trace;
                            opts.trace_node = fields.get(2).map(|s| s.to_string());
                        }
                        _ => {
                            // Named chemical: "Chlorine mg/L" → Chemical mode.
                            opts.quality_mode = QualityMode::Chemical;
                            opts.chem_name = val.to_string();
                            if let Some(&u) = fields.get(2) {
                                opts.chem_units = u.to_string();
                            }
                        }
                    }
                }
            }
            "TOLERANCE" => {
                opts.quality_tolerance = opt_f64(&fields, 1, "OPTIONS.Tolerance")?;
            }
            "CHECKFREQ" => {
                // Spec §2.1: check_freq ≥ 1 (see TRIALS note above).
                let v = opt_f64(&fields, 1, "OPTIONS.CHECKFREQ")?;
                if v.is_nan() || v < 1.0 {
                    return Err(ReadError::InvalidField {
                        field: "OPTIONS.CHECKFREQ".into(),
                        reason: format!("must be >= 1, got '{v}'"),
                    });
                }
                opts.check_freq = v as u32;
            }
            "MAXCHECK" => {
                // Spec §2.1: max_check ≥ check_freq ≥ 1.
                let v = opt_f64(&fields, 1, "OPTIONS.MAXCHECK")?;
                if v.is_nan() || v < 1.0 {
                    return Err(ReadError::InvalidField {
                        field: "OPTIONS.MAXCHECK".into(),
                        reason: format!("must be >= 1, got '{v}'"),
                    });
                }
                opts.max_check = v as u32;
            }
            "DAMPLIMIT" => {
                opts.damp_limit = opt_f64(&fields, 1, "OPTIONS.DAMPLIMIT")?;
            }
            "FLOWCHANGE" => {
                opts.flow_change_limit = opt_f64(&fields, 1, "OPTIONS.FLOWCHANGE")?;
            }
            "HEADERROR" => {
                opts.head_error_limit = opt_f64(&fields, 1, "OPTIONS.HEADERROR")?;
            }
            "HTOL" => {
                htol = Some(opt_f64(&fields, 1, "OPTIONS.HTOL")?);
            }
            "QTOL" => {
                qtol = Some(opt_f64(&fields, 1, "OPTIONS.QTOL")?);
            }
            "RQTOL" => {
                opts.rq_tol = opt_f64(&fields, 1, "OPTIONS.RQTOL")?;
            }
            "BACKFLOW" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "ALLOWED") => {
                if let Some(&val) = fields.get(2) {
                    match val.to_ascii_uppercase().as_str() {
                        "YES" => opts.emitter_backflow = true,
                        "NO" => opts.emitter_backflow = false,
                        _ => {
                            return Err(ReadError::InvalidField {
                                field: "OPTIONS.BACKFLOW ALLOWED".into(),
                                reason: format!("expected YES or NO, got '{val}'"),
                            });
                        }
                    }
                }
            }
            _ => {
                // Unknown option — ignore silently for forward compat
                // (deliberate leniency; see spec.md §4.3 DEVIATION note).
            }
        }
        Ok(())
    })?;

    // Convert user-specified HTOL/QTOL from user units to internal (SI)
    // units. Default values are already in internal units and are not touched
    // here.
    {
        let ucf = make_ucf(opts.flow_units, opts.specific_gravity);
        if let Some(v) = htol {
            opts.head_tol = v / ucf.elev;
        }
        if let Some(v) = qtol {
            opts.flow_change_tol = v / ucf.flow;
        }
    }

    Ok(opts)
}

// ── Times ─────────────────────────────────────────────────────────────────────

fn apply_times(opts: &mut SimulationOptions, lines: &[SecLine<'_>]) -> Result<(), ReadError> {
    for_each_line(lines, "TIMES", |line| {
        let fields = quoted_fields(line);
        if fields.is_empty() {
            return Ok(());
        }
        let key = fields[0].to_ascii_uppercase();
        match key.as_str() {
            "DURATION" => {
                opts.duration = parse_time_setting(&fields[1..], "TIMES.Duration")?;
            }
            "HYDRAULIC" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "TIMESTEP") =>
            {
                opts.hyd_step = parse_time_setting(&fields[2..], "TIMES.Hydraulic Timestep")?;
            }
            "QUALITY" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "TIMESTEP") =>
            {
                opts.qual_step = parse_time_setting(&fields[2..], "TIMES.Quality Timestep")?;
            }
            "PATTERN" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "TIMESTEP") =>
            {
                opts.pattern_step = parse_time_setting(&fields[2..], "TIMES.Pattern Timestep")?;
            }
            "PATTERN" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "START") =>
            {
                opts.pattern_start = parse_time_setting(&fields[2..], "TIMES.Pattern Start")?;
            }
            "REPORT" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "TIMESTEP") =>
            {
                opts.report_step = parse_time_setting(&fields[2..], "TIMES.Report Timestep")?;
            }
            "REPORT" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "START") =>
            {
                opts.report_start = parse_time_setting(&fields[2..], "TIMES.Report Start")?;
            }
            "START" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "CLOCKTIME") =>
            {
                let t = parse_time_setting(&fields[2..], "TIMES.Start ClockTime")?;
                opts.start_clocktime = t.rem_euclid(SECONDS_PER_DAY);
            }
            "STATISTIC" | "STATISTICS" => {
                if let Some(mode) = fields.get(1) {
                    opts.statistic = match mode.to_ascii_uppercase().as_str() {
                        "NONE" => StatisticType::Series,
                        "AVERAGE" | "AVG" => StatisticType::Average,
                        "MINIMUM" | "MIN" => StatisticType::Minimum,
                        "MAXIMUM" | "MAX" => StatisticType::Maximum,
                        "RANGE" => StatisticType::Range,
                        _ => StatisticType::Series,
                    };
                }
            }
            "RULE" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "TIMESTEP") =>
            {
                opts.rule_timestep = parse_time_setting(&fields[2..], "TIMES.Rule Timestep")?;
            }
            _ => {}
        }
        Ok(())
    })
}

// ── Reactions ─────────────────────────────────────────────────────────────────

fn apply_reactions(opts: &mut SimulationOptions, lines: &[SecLine<'_>]) -> Result<(), ReadError> {
    for_each_line(lines, "REACTIONS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Ok(());
        }
        let key = fields[0].to_ascii_uppercase();
        match key.as_str() {
            "ORDER" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "BULK") =>
            {
                opts.bulk_order = opt_f64(&fields, 2, "REACTIONS.Order Bulk")?;
            }
            "ORDER" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "WALL") =>
            {
                let v = opt_f64(&fields, 2, "REACTIONS.Order Wall")?;
                opts.wall_order = if v == 0.0 {
                    WallOrder::Zero
                } else {
                    WallOrder::One
                };
            }
            "ORDER" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "TANK") =>
            {
                opts.tank_order = opt_f64(&fields, 2, "REACTIONS.Order Tank")?;
            }
            "GLOBAL" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "BULK") =>
            {
                opts.bulk_coeff = opt_f64(&fields, 2, "REACTIONS.Global Bulk")?;
            }
            "GLOBAL" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "WALL") =>
            {
                opts.wall_coeff = opt_f64(&fields, 2, "REACTIONS.Global Wall")?;
            }
            "LIMITING" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "POTENTIAL") =>
            {
                opts.conc_limit = opt_f64(&fields, 2, "REACTIONS.Limiting Potential")?;
            }
            "ROUGHNESS" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "CORRELATION") =>
            {
                opts.roughness_reaction_factor =
                    opt_f64(&fields, 2, "REACTIONS.Roughness Correlation")?;
            }
            "BULK" | "WALL" | "TANK" => {
                // Per-pipe/per-tank reaction coefficients — collected for post-processing.
            }
            _ => {}
        }
        Ok(())
    })
}

// ── Per-element reaction coefficients (post-processing) ───────────────────────
// Format:  BULK  <pipe_id>  <value>
//          WALL  <pipe_id>  <value>
//          TANK  <tank_id>  <value>

fn apply_per_element_reactions(
    lines: &[SecLine<'_>],
    nodes: &mut [Node],
    node_map: &HashMap<String, usize>,
    links: &mut [Link],
    link_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "REACTIONS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 {
            return Ok(());
        }
        let key = fields[0].to_ascii_uppercase();
        match key.as_str() {
            "BULK" => {
                if let Some(&idx) = link_map.get(fields[1]) {
                    let val = parse_f64(fields[2], "REACTIONS.Bulk")?;
                    if let LinkKind::Pipe(ref mut p) = links[idx].kind {
                        p.bulk_coeff = Some(val);
                    }
                }
            }
            "WALL" => {
                if let Some(&idx) = link_map.get(fields[1]) {
                    let val = parse_f64(fields[2], "REACTIONS.Wall")?;
                    if let LinkKind::Pipe(ref mut p) = links[idx].kind {
                        p.wall_coeff = Some(val);
                    }
                }
            }
            "TANK" => {
                if let Some(&idx) = node_map.get(fields[1]) {
                    let val = parse_f64(fields[2], "REACTIONS.Tank")?;
                    if let NodeKind::Tank(ref mut t) = nodes[idx].kind {
                        t.bulk_coeff = val;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    })
}

// ── Energy ────────────────────────────────────────────────────────────────────

fn apply_energy(opts: &mut SimulationOptions, lines: &[SecLine<'_>]) -> Result<(), ReadError> {
    for_each_line(lines, "ENERGY", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Ok(());
        }
        let key = fields[0].to_ascii_uppercase();
        match key.as_str() {
            "GLOBAL" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "EFFICIENCY") =>
            {
                let v = opt_f64(&fields, 2, "ENERGY.Global Efficiency")?;
                opts.energy_efficiency = v / 100.0; // INP uses percent, core uses fraction.
            }
            "GLOBAL" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "PRICE") =>
            {
                opts.energy_price = opt_f64(&fields, 2, "ENERGY.Global Price")?;
            }
            "DEMAND" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "CHARGE") =>
            {
                opts.peak_demand_charge = opt_f64(&fields, 2, "ENERGY.Demand Charge")?;
            }
            "GLOBAL" if matches!(fields.get(1).map(|s| s.to_ascii_uppercase()), Some(ref s) if s == "PATTERN") =>
            {
                opts.energy_price_pattern = fields.get(2).map(|s| s.to_string());
            }
            "PUMP" => {
                // Per-pump energy settings — pump ID, field, value.
                // Handled in a second pass after links are built. Skip for now.
            }
            _ => {}
        }
        Ok(())
    })
}

/// Second-pass ENERGY parsing: apply per-pump settings (PUMP <id> EFFIC/PRICE/PATTERN).
/// Must be called after links are parsed.
fn apply_pump_energy(
    lines: &[SecLine<'_>],
    links: &mut [Link],
    link_id_to_idx: &HashMap<String, usize>,
    curves: &mut [Curve],
) -> Result<(), ReadError> {
    // One-time curve id → index map to avoid a linear scan per PUMP line.
    let curve_index: HashMap<String, usize> = curves
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.clone(), i))
        .collect();

    for_each_line(lines, "ENERGY", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 4 {
            return Ok(());
        }
        let key = fields[0].to_ascii_uppercase();
        if key != "PUMP" {
            return Ok(());
        }
        let pump_id = fields[1];
        let idx = match link_id_to_idx.get(pump_id) {
            Some(&i) => i,
            None => return Ok(()), // unknown pump ID — skip silently (EPANET does)
        };
        let field_name = fields[2].to_ascii_uppercase();
        let value = fields[3];

        if let LinkKind::Pump(ref mut pump) = links[idx].kind {
            match field_name.as_str() {
                s if s.starts_with("EFFIC") => {
                    pump.efficiency_curve = Some(value.to_string());
                    // Tag this curve as PumpEfficiency if it exists.
                    if let Some(&ci) = curve_index.get(value) {
                        curves[ci].kind = CurveKind::PumpEfficiency;
                    }
                }
                "PRICE" => {
                    pump.energy_price = Some(parse_f64(value, "ENERGY.Pump Price")?);
                }
                "PATTERN" => {
                    pump.price_pattern = Some(value.to_string());
                }
                _ => {}
            }
        }
        Ok(())
    })
}

// ── Junctions ─────────────────────────────────────────────────────────────────
// Format: ID  Elev  Demand  Pattern

fn parse_junctions(
    lines: &[SecLine<'_>],
    nodes: &mut Vec<Node>,
    id_map: &mut HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "JUNCTIONS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Err(ReadError::InvalidField {
                field: "JUNCTIONS".into(),
                reason: format!("need at least 2 fields (ID Elev), got {}", fields.len()),
            });
        }
        let id = fields[0].to_string();
        if id_map.contains_key(&id) {
            return Err(ReadError::DuplicateId { object: "node", id });
        }
        let elevation = parse_f64(fields[1], "JUNCTIONS.Elev")?;
        let base_demand = if fields.len() > 2 {
            parse_f64(fields[2], "JUNCTIONS.Demand")?
        } else {
            0.0
        };
        let pattern = if fields.len() > 3 && !fields[3].is_empty() {
            Some(fields[3].to_string())
        } else {
            None
        };

        let demands = if base_demand != 0.0 || pattern.is_some() {
            vec![DemandCategory {
                base_demand,
                pattern,
                name: None,
            }]
        } else {
            vec![]
        };

        let idx = nodes.len();
        id_map.insert(id.clone(), idx);
        nodes.push(Node {
            base: NodeBase {
                id,
                index: idx + 1,
                elevation,
                initial_quality: 0.0,
            },
            kind: NodeKind::Junction(Junction {
                demands,
                emitter_coeff: 0.0,
                emitter_exp: 0.5,
            }),
            source: None,
        });
        Ok(())
    })
}

// ── Reservoirs ────────────────────────────────────────────────────────────────
// Format: ID  Head  Pattern

fn parse_reservoirs(
    lines: &[SecLine<'_>],
    nodes: &mut Vec<Node>,
    id_map: &mut HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "RESERVOIRS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Err(ReadError::InvalidField {
                field: "RESERVOIRS".into(),
                reason: format!("need at least 2 fields (ID Head), got {}", fields.len()),
            });
        }
        let id = fields[0].to_string();
        if id_map.contains_key(&id) {
            return Err(ReadError::DuplicateId { object: "node", id });
        }
        let head = parse_f64(fields[1], "RESERVOIRS.Head")?;
        let pattern = if fields.len() > 2 && !fields[2].is_empty() {
            Some(fields[2].to_string())
        } else {
            None
        };

        let idx = nodes.len();
        id_map.insert(id.clone(), idx);
        nodes.push(Node {
            base: NodeBase {
                id,
                index: idx + 1,
                elevation: head,
                initial_quality: 0.0,
            },
            kind: NodeKind::Reservoir(Reservoir {
                head_pattern: pattern,
            }),
            source: None,
        });
        Ok(())
    })
}

// ── Tanks ─────────────────────────────────────────────────────────────────────
// Format: ID  Elevation  InitLevel  MinLevel  MaxLevel  Diameter  MinVol  VolCurve  Overflow

fn parse_tanks(
    lines: &[SecLine<'_>],
    nodes: &mut Vec<Node>,
    id_map: &mut HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "TANKS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Err(ReadError::InvalidField {
                field: "TANKS".into(),
                reason: format!("need at least 2 fields (ID Elev), got {}", fields.len()),
            });
        }
        let id = fields[0].to_string();
        if id_map.contains_key(&id) {
            return Err(ReadError::DuplicateId { object: "node", id });
        }
        let elevation = parse_f64(fields[1], "TANKS.Elevation")?;
        // Fields beyond ID and Elev default to 0 when omitted (EPANET compat).
        let init_level = if fields.len() > 2 {
            parse_f64(fields[2], "TANKS.InitLevel")?
        } else {
            0.0
        };
        let min_level = if fields.len() > 3 {
            parse_f64(fields[3], "TANKS.MinLevel")?
        } else {
            0.0
        };
        let max_level = if fields.len() > 4 {
            parse_f64(fields[4], "TANKS.MaxLevel")?
        } else {
            0.0
        };
        let diameter = if fields.len() > 5 {
            parse_f64(fields[5], "TANKS.Diameter")?
        } else {
            0.0
        };
        // MinVol (field 6): explicit minimum volume; overrides area*min_level
        // when > 0.  EPANET stores this directly.
        let min_volume = if fields.len() > 6 {
            let v = parse_f64(fields[6], "TANKS.MinVol")?;
            if v > 0.0 {
                v
            } else {
                0.0
            }
        } else {
            0.0
        };
        let vol_curve = if fields.len() > 7 && !fields[7].is_empty() && fields[7] != "*" {
            Some(fields[7].to_string())
        } else {
            None
        };

        // Field 8: Overflow (YES/NO). Default is NO.
        let overflow = if fields.len() > 8 {
            fields[8].eq_ignore_ascii_case("YES")
        } else {
            false
        };

        let idx = nodes.len();
        id_map.insert(id.clone(), idx);
        nodes.push(Node {
            base: NodeBase {
                id,
                index: idx + 1,
                elevation,
                initial_quality: 0.0,
            },
            kind: NodeKind::Tank(Tank {
                min_level,
                max_level,
                initial_level: init_level,
                diameter,
                min_volume,
                volume_curve: vol_curve,
                mix_model: MixModel::Cstr,
                mix_fraction: 1.0,
                bulk_coeff: 0.0,
                overflow,
            }),
            source: None,
        });
        Ok(())
    })
}

// ── Demands (additional categories) ───────────────────────────────────────────
// Format: Junction  Demand  Pattern  Category

fn apply_demands(
    lines: &[SecLine<'_>],
    nodes: &mut [Node],
    id_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    // Track which junctions have had their first DEMANDS entry processed.
    // EPANET behaviour: the first [DEMANDS] entry for a junction REPLACES
    // the demand category created in [JUNCTIONS]; subsequent entries append.
    let mut first_replaced: HashSet<usize> = HashSet::new();

    for_each_line(lines, "DEMANDS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Err(ReadError::InvalidField {
                field: "DEMANDS".into(),
                reason: format!(
                    "need at least 2 fields (Junction Demand), got {}",
                    fields.len()
                ),
            });
        }
        let idx = resolve_node(id_map, fields[0])?;
        let demand = parse_f64(fields[1], "DEMANDS.Demand")?;
        let pattern = if fields.len() > 2 && !fields[2].is_empty() {
            Some(fields[2].to_string())
        } else {
            None
        };
        let name = if fields.len() > 3 {
            Some(fields[3..].join(" "))
        } else {
            None
        };

        if let NodeKind::Junction(ref mut j) = nodes[idx].kind {
            if !first_replaced.contains(&idx) && !j.demands.is_empty() {
                // Replace the demand category created in [JUNCTIONS]
                j.demands[0] = DemandCategory {
                    base_demand: demand,
                    pattern,
                    name,
                };
            } else {
                j.demands.push(DemandCategory {
                    base_demand: demand,
                    pattern,
                    name,
                });
            }
            first_replaced.insert(idx);
        }
        Ok(())
    })
}

// ── Emitters ──────────────────────────────────────────────────────────────────
// Format: Junction  Coefficient

fn apply_emitters(
    lines: &[SecLine<'_>],
    nodes: &mut [Node],
    id_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "EMITTERS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Err(ReadError::InvalidField {
                field: "EMITTERS".into(),
                reason: format!(
                    "need at least 2 fields (Junction Coefficient), got {}",
                    fields.len()
                ),
            });
        }
        let idx = resolve_node(id_map, fields[0])?;
        let coeff = parse_f64(fields[1], "EMITTERS.Coefficient")?;
        if let NodeKind::Junction(ref mut j) = nodes[idx].kind {
            j.emitter_coeff = coeff;
        }
        Ok(())
    })
}

// ── Quality (initial concentrations) ──────────────────────────────────────────
// Format: Node  InitQual

fn apply_quality(
    lines: &[SecLine<'_>],
    nodes: &mut [Node],
    id_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    // Pre-parse each node ID as a number once, instead of re-parsing every
    // node ID for every range-format line.
    let numeric_ids: Vec<(usize, i64)> = nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| n.base.id.parse::<i64>().ok().map(|v| (i, v)))
        .collect();

    for_each_line(lines, "QUALITY", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Err(ReadError::InvalidField {
                field: "QUALITY".into(),
                reason: format!(
                    "need at least 2 fields (Node InitQual), got {}",
                    fields.len()
                ),
            });
        }

        if fields.len() == 2 {
            // Single node format: node initqual
            // Skip unknown node IDs (some legacy INP files reference removed nodes).
            let idx = match resolve_node(id_map, fields[0]) {
                Ok(i) => i,
                Err(_) => return Ok(()),
            };
            let qual = parse_f64(fields[1], "QUALITY.InitQual")?;
            nodes[idx].base.initial_quality = qual;
        } else {
            // Range format: node1 node2 initqual
            // EPANET assigns quality to all nodes with IDs in range [node1, node2].
            let qual = parse_f64(fields[2], "QUALITY.InitQual")?;
            let i1_opt: Option<i64> = fields[0].parse().ok();
            let i2_opt: Option<i64> = fields[1].parse().ok();

            if let (Some(i1), Some(i2)) = (i1_opt, i2_opt) {
                // Numeric range: assign to all nodes whose ID parses as a number in [i1, i2].
                for &(idx, nid) in &numeric_ids {
                    if nid >= i1 && nid <= i2 {
                        nodes[idx].base.initial_quality = qual;
                    }
                }
            } else {
                // Lexicographic range: assign to all nodes whose ID is in [tok0, tok1].
                for node in nodes.iter_mut() {
                    if node.base.id.as_str() >= fields[0] && node.base.id.as_str() <= fields[1] {
                        node.base.initial_quality = qual;
                    }
                }
            }
        }
        Ok(())
    })
}

// ── Mixing ────────────────────────────────────────────────────────────────────
// Format: Tank  Model  [Fraction]

fn apply_mixing(
    lines: &[SecLine<'_>],
    nodes: &mut [Node],
    id_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "MIXING", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Err(ReadError::InvalidField {
                field: "MIXING".into(),
                reason: format!("need at least 2 fields (Tank Model), got {}", fields.len()),
            });
        }
        let idx = resolve_node(id_map, fields[0])?;
        let model = match fields[1].to_ascii_uppercase().as_str() {
            "MIXED" => MixModel::Cstr,
            "2COMP" => MixModel::TwoCompartment,
            "FIFO" => MixModel::Fifo,
            "LIFO" => MixModel::Lifo,
            other => {
                return Err(ReadError::InvalidField {
                    field: "MIXING.Model".into(),
                    reason: format!("unknown mix model '{other}'"),
                });
            }
        };
        let fraction = if fields.len() > 2 {
            parse_f64(fields[2], "MIXING.Fraction")?
        } else {
            1.0
        };

        if let NodeKind::Tank(ref mut t) = nodes[idx].kind {
            t.mix_model = model;
            t.mix_fraction = fraction;
        }
        Ok(())
    })
}

// ── Sources ───────────────────────────────────────────────────────────────────
// Format: Node  Type  Quality  Pattern

fn apply_sources(
    lines: &[SecLine<'_>],
    nodes: &mut [Node],
    id_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "SOURCES", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            return Err(ReadError::InvalidField {
                field: "SOURCES".into(),
                reason: format!(
                    "need at least 2 fields (Node Type/Quality), got {}",
                    fields.len()
                ),
            });
        }
        let idx = resolve_node(id_map, fields[0])?;

        // EPANET allows omitting the type field: `Node Quality [Pattern]`.
        // Detect by trying to parse fields[1] as a source type; if it's a
        // number, assume CONCEN and shift field indices.
        let (kind, quality_idx) = match fields[1].to_ascii_uppercase().as_str() {
            "CONCEN" | "CONCENTRATION" => (SourceType::Concentration, 2),
            "MASS" => (SourceType::Mass, 2),
            "SETPOINT" => (SourceType::Setpoint, 2),
            "FLOWPACED" | "FLOW_PACED" => (SourceType::FlowPaced, 2),
            _ => {
                // Not a recognized type — treat as quality value (type=CONCEN)
                if fields[1].parse::<f64>().is_ok() {
                    (SourceType::Concentration, 1)
                } else {
                    return Err(ReadError::InvalidField {
                        field: "SOURCES.Type".into(),
                        reason: format!("unknown source type '{}'", fields[1]),
                    });
                }
            }
        };
        if fields.len() <= quality_idx {
            return Ok(());
        }
        let base_value = parse_f64(fields[quality_idx], "SOURCES.Quality")?;
        let pattern_idx = quality_idx + 1;
        let pattern = if fields.len() > pattern_idx && !fields[pattern_idx].is_empty() {
            Some(fields[pattern_idx].to_string())
        } else {
            None
        };
        let node_index = idx + 1; // 1-based
        nodes[idx].source = Some(QualitySource {
            node: node_index,
            kind,
            base_value,
            pattern,
        });
        Ok(())
    })
}

// ── Pipes ─────────────────────────────────────────────────────────────────────
// Format: ID  Node1  Node2  Length  Diameter  Roughness  MinorLoss  Status

fn parse_pipes(
    lines: &[SecLine<'_>],
    links: &mut Vec<Link>,
    link_map: &mut HashMap<String, usize>,
    node_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "PIPES", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 6 {
            return Err(ReadError::InvalidField {
                field: "PIPES".into(),
                reason: format!(
                    "need at least 6 fields (ID Node1 Node2 Length Diameter Roughness), got {}",
                    fields.len()
                ),
            });
        }
        let id = fields[0].to_string();
        if link_map.contains_key(&id) {
            return Err(ReadError::DuplicateId { object: "link", id });
        }
        let from_node = resolve_node(node_map, fields[1])? + 1;
        let to_node = resolve_node(node_map, fields[2])? + 1;
        let length = parse_f64(fields[3], "PIPES.Length")?;
        let diameter = parse_f64(fields[4], "PIPES.Diameter")?;
        let roughness = parse_f64(fields[5], "PIPES.Roughness")?;
        // EPANET allows field[6] to be either a numeric minor loss OR a status
        // keyword (CV/OPEN/CLOSED).  If there are 8+ fields, field[6] is always
        // minor loss and field[7] is status.  With exactly 7 fields, try to
        // parse field[6] as a keyword first; fall back to numeric.
        let (minor_loss, status) = if fields.len() > 7 {
            // 8+ fields: field[6] = minor loss, field[7] = status
            let ml = parse_f64(fields[6], "PIPES.MinorLoss")?;
            let st = parse_link_status_inp(fields[7])?;
            (ml, st)
        } else if fields.len() > 6 {
            // 7 fields: field[6] is keyword OR numeric
            match fields[6].to_ascii_uppercase().as_str() {
                "CV" => (0.0, LinkStatus::Active),
                "OPEN" | "" => (0.0, LinkStatus::Open),
                "CLOSED" | "CLOSE" => (0.0, LinkStatus::Closed),
                _ => {
                    let ml = parse_f64(fields[6], "PIPES.MinorLoss")?;
                    (ml, LinkStatus::Open)
                }
            }
        } else {
            (0.0, LinkStatus::Open)
        };
        let check_valve = matches!(status, LinkStatus::Active);

        let idx = links.len();
        link_map.insert(id.clone(), idx);
        links.push(Link {
            base: LinkBase {
                id,
                index: idx + 1,
                from_node,
                to_node,
                initial_status: if check_valve {
                    LinkStatus::Open
                } else {
                    status
                },
                initial_setting: Some(1.0),
            },
            kind: LinkKind::Pipe(Pipe {
                length,
                diameter,
                roughness,
                minor_loss,
                check_valve,
                bulk_coeff: None,
                wall_coeff: None,
                leak_coeff_1: 0.0,
                leak_coeff_2: 0.0,
            }),
        });
        Ok(())
    })
}

// ── Pumps ─────────────────────────────────────────────────────────────────────
// Format: ID  Node1  Node2  Parameters...
// Parameters:  HEAD <curve_id>  |  POWER <value>  |  SPEED <value>  |  PATTERN <id>
//
// A tolerant read also accepts a line with no parameters at all: earlier
// versions saved an unfinished pump that way (spec §4.3). It is read as a pump
// at speed 1, and §2.9 reports the curve it lacks.

fn parse_pumps(
    lines: &[SecLine<'_>],
    links: &mut Vec<Link>,
    link_map: &mut HashMap<String, usize>,
    node_map: &HashMap<String, usize>,
    mode: ReadMode,
) -> Result<(), ReadError> {
    for_each_line(lines, "PUMPS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let unfinished = mode == ReadMode::Tolerant && fields.len() == 3;
        if fields.len() < 4 && !unfinished {
            return Err(ReadError::InvalidField {
                field: "PUMPS".into(),
                reason: format!(
                    "need at least 4 fields (ID Node1 Node2 Parameters...), got {}",
                    fields.len()
                ),
            });
        }
        let id = fields[0].to_string();
        if link_map.contains_key(&id) {
            return Err(ReadError::DuplicateId { object: "link", id });
        }
        let from_node = resolve_node(node_map, fields[1])? + 1;
        let to_node = resolve_node(node_map, fields[2])? + 1;

        let mut head_curve = None;
        let mut power = None;
        let mut speed_pattern = None;
        let mut init_setting = 1.0;

        // Keyword and value pairs. A final field with no value after it is
        // ignored, as EPANET ignores it (spec §4.3).
        for pair in fields.get(3..).unwrap_or(&[]).chunks_exact(2) {
            let (kw, value) = (pair[0], pair[1]);
            if is_word(kw, "POWER") {
                power = Some(parse_f64(value, "PUMPS.POWER")?);
            } else if is_word(kw, "HEAD") {
                head_curve = Some(value.to_string());
            } else if is_word(kw, "PATT") {
                speed_pattern = Some(value.to_string());
            } else if is_word(kw, "SPEE") {
                init_setting = parse_f64(value, "PUMPS.SPEED")?;
            } else {
                return Err(invalid(
                    "PUMPS",
                    format!("expected HEAD, POWER, SPEED or PATTERN, got '{kw}'"),
                ));
            }
        }

        let curve_type = if head_curve.is_some() {
            PumpCurveType::PowerFunction
        } else if power.is_some() {
            PumpCurveType::ConstHp
        } else {
            PumpCurveType::Custom
        };

        let idx = links.len();
        link_map.insert(id.clone(), idx);
        links.push(Link {
            base: LinkBase {
                id,
                index: idx + 1,
                from_node,
                to_node,
                initial_status: LinkStatus::Open,
                initial_setting: Some(init_setting),
            },
            kind: LinkKind::Pump(Pump {
                curve_type,
                head_curve,
                power,
                efficiency_curve: None,
                default_efficiency: 0.0,
                speed_pattern,
                energy_price: None,
                price_pattern: None,
            }),
        });
        Ok(())
    })
}

// ── Valves ────────────────────────────────────────────────────────────────────
// Format: ID  Node1  Node2  Diameter  Type  Setting  MinorLoss

fn parse_valves(
    lines: &[SecLine<'_>],
    links: &mut Vec<Link>,
    link_map: &mut HashMap<String, usize>,
    node_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "VALVES", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 6 {
            return Err(ReadError::InvalidField {
                field: "VALVES".into(),
                reason: format!(
                    "need at least 6 fields (ID Node1 Node2 Diameter Type Setting), got {}",
                    fields.len()
                ),
            });
        }
        let id = fields[0].to_string();
        if link_map.contains_key(&id) {
            return Err(ReadError::DuplicateId { object: "link", id });
        }
        let from_node = resolve_node(node_map, fields[1])? + 1;
        let to_node = resolve_node(node_map, fields[2])? + 1;
        let diameter = parse_f64(fields[3], "VALVES.Diameter")?;
        let valve_type = parse_valve_type_inp(fields[4])?;

        // GPV: setting field is a curve ID reference (string), not a number.
        let (mut curve, setting) = if valve_type == ValveType::Gpv {
            (Some(fields[5].to_string()), 0.0)
        } else {
            (None, parse_f64(fields[5], "VALVES.Setting")?)
        };
        let minor_loss = if fields.len() > 6 {
            parse_f64(fields[6], "VALVES.MinorLoss")?
        } else {
            0.0
        };
        // PCV: optional 8th field is a loss-ratio curve ID.
        if valve_type == ValveType::Pcv && fields.len() > 7 {
            curve = Some(fields[7].to_string());
        }

        // EPANET convention: valve InitStatus is always ACTIVE; the raw
        // setting (including any negative sign) is preserved.  Negative
        // settings have a physical meaning during solving (the sign
        // causes the head setpoint to fall below the elevation, which
        // drives the valve closed during status checks).
        let init_status = LinkStatus::Active;
        let init_setting = setting;

        let idx = links.len();
        link_map.insert(id.clone(), idx);
        links.push(Link {
            base: LinkBase {
                id,
                index: idx + 1,
                from_node,
                to_node,
                initial_status: init_status,
                initial_setting: Some(init_setting),
            },
            kind: LinkKind::Valve(Valve {
                valve_type,
                diameter,
                minor_loss,
                curve,
            }),
        });
        Ok(())
    })
}

// ── Status overrides ──────────────────────────────────────────────────────────
// Format: ID  Status/Setting   |   FirstID  LastID  Status/Setting

/// What a `[STATUS]` value, a control action or a rule action says.
#[derive(Clone, Copy)]
enum LinkValue {
    Status(LinkStatus),
    Setting(f64),
}

/// `OPEN…`, `CLOSED…` (or `CLOSE`), or a number (spec §4.3).
fn parse_link_value(s: &str, ctx: &str) -> Result<LinkValue, ReadError> {
    if is_word(s, "OPEN") {
        Ok(LinkValue::Status(LinkStatus::Open))
    } else if is_closed(s) {
        Ok(LinkValue::Status(LinkStatus::Closed))
    } else if let Some(v) = finite(s) {
        Ok(LinkValue::Setting(v))
    } else {
        Err(invalid(
            ctx,
            format!("expected OPEN, CLOSED or a number, got '{s}'"),
        ))
    }
}

/// Refuse a setting below 0 (spec §4.3).
fn require_non_negative(v: f64, ctx: &str) -> Result<(), ReadError> {
    if v < 0.0 {
        return Err(invalid(ctx, format!("must be at least 0, got '{v}'")));
    }
    Ok(())
}

fn is_gpv(link: &Link) -> bool {
    matches!(&link.kind, LinkKind::Valve(v) if v.valve_type == ValveType::Gpv)
}

/// The positive whole number an ID begins with, for `[STATUS]` ranges.
fn leading_number(id: &str) -> Option<u64> {
    let digits = id.strip_prefix('+').unwrap_or(id);
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse().ok().filter(|&n| n > 0)
}

fn apply_status(
    lines: &[SecLine<'_>],
    links: &mut [Link],
    link_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "STATUS", |line| {
        let fields = quoted_fields(line);
        let [first, rest @ .., last] = fields.as_slice() else {
            return Err(invalid(
                "STATUS",
                format!(
                    "need at least 2 fields (ID Status/Setting), got {}",
                    fields.len()
                ),
            ));
        };
        let value = parse_link_value(last, "STATUS")?;
        if let LinkValue::Setting(v) = value {
            require_non_negative(v, "STATUS")?;
        }

        let Some(end) = rest.first() else {
            let link = &mut links[resolve_link(link_map, first)?];
            if is_gpv(link) && matches!(value, LinkValue::Setting(_)) {
                return Err(invalid(
                    "STATUS",
                    "a GPV takes OPEN or CLOSED, not a number",
                ));
            }
            set_initial_status(link, value);
            return Ok(());
        };

        let numbers = leading_number(first).zip(leading_number(end));
        for link in links.iter_mut() {
            if matches!(&link.kind, LinkKind::Pipe(p) if p.check_valve) {
                continue;
            }
            let id = link.base.id.trim_matches('"');
            let within = match numbers {
                Some((lo, hi)) => leading_number(id).is_some_and(|n| lo <= n && n <= hi),
                None => *first <= id && id <= *end,
            };
            if within {
                set_initial_status(link, value);
            }
        }
        Ok(())
    })
}

/// Apply one `[STATUS]` value to one link, by the link's kind (spec §4.3).
fn set_initial_status(link: &mut Link, value: LinkValue) {
    let gpv = is_gpv(link);
    let base = &mut link.base;
    match (&link.kind, value) {
        // EPANET keeps a pump's speed in step with its status.
        (LinkKind::Pump(_), LinkValue::Status(status)) => {
            base.initial_status = status;
            base.initial_setting = Some(if status == LinkStatus::Closed {
                0.0
            } else {
                1.0
            });
        }
        (LinkKind::Pump(_), LinkValue::Setting(v)) => {
            base.initial_status = if v == 0.0 {
                LinkStatus::Closed
            } else {
                LinkStatus::Open
            };
            base.initial_setting = Some(v);
        }
        (_, LinkValue::Status(status)) => base.initial_status = status,
        (LinkKind::Valve(_), LinkValue::Setting(v)) if !gpv => {
            base.initial_status = LinkStatus::Active;
            base.initial_setting = Some(v);
        }
        (_, LinkValue::Setting(_)) => {}
    }
}

// ── Leakage ───────────────────────────────────────────────────────────────────
// Format: PipeID  Coeff1  Coeff2
// [LEAKAGE] section — assigns FAVAD leak coefficients to pipes (spec.md §4.3).

fn apply_leakage(
    lines: &[SecLine<'_>],
    links: &mut [Link],
    link_map: &HashMap<String, usize>,
) -> Result<(), ReadError> {
    for_each_line(lines, "LEAKAGE", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 {
            return Err(ReadError::InvalidField {
                field: "LEAKAGE".into(),
                reason: format!(
                    "need at least 3 fields (PipeID Coeff1 Coeff2), got {}",
                    fields.len()
                ),
            });
        }
        let idx = resolve_link(link_map, fields[0])?;
        // Only pipes have leakage — silently skip non-pipe links (matches EPANET).
        if let LinkKind::Pipe(ref mut pipe) = links[idx].kind {
            pipe.leak_coeff_1 = parse_f64(fields[1], "LEAKAGE.Coeff1")?;
            pipe.leak_coeff_2 = parse_f64(fields[2], "LEAKAGE.Coeff2")?;
        }
        Ok(())
    })
}

// ── Controls ──────────────────────────────────────────────────────────────────
// LINK <id> <status/setting> IF NODE <id> ABOVE/BELOW <value>
// LINK <id> <status/setting> AT TIME <time>
// LINK <id> <status/setting> AT CLOCKTIME <time>
//
// The words LINK, AT, IF and NODE are not checked (spec §4.3).

fn parse_controls(
    lines: &[SecLine<'_>],
    node_map: &HashMap<String, usize>,
    links: &[Link],
    link_map: &HashMap<String, usize>,
) -> Result<Vec<SimpleControl>, ReadError> {
    let mut controls = Vec::new();

    for_each_line(lines, "CONTROLS", |line| {
        let mut fields = quoted_fields(line);
        // DISABLED counts towards the minimum, as it does in EPANET.
        if fields.len() < 6 {
            return Err(invalid(
                "CONTROLS",
                format!(
                    "need at least 6 fields (LINK id action AT TIME t, or \
                     LINK id action IF NODE id ABOVE value), got {}",
                    fields.len()
                ),
            ));
        }
        // EPANET 2.3: a control line may end in DISABLED, parsing the control
        // but leaving it inactive until enabled (e.g. via the API).
        let enabled = !fields.last().is_some_and(|f| is_word(f, "DISABLED"));
        if !enabled {
            fields.pop();
        }

        let link_idx = resolve_link(link_map, fields[1])?;
        let (action_status, action_setting) = match parse_link_value(fields[2], "CONTROLS.action")?
        {
            LinkValue::Status(status) => (Some(status), None),
            LinkValue::Setting(v) => {
                if !matches!(links[link_idx].kind, LinkKind::Valve(_)) {
                    require_non_negative(v, "CONTROLS.action")?;
                }
                (None, Some(v))
            }
        };
        let mut control = SimpleControl {
            link: link_idx + 1, // 1-based
            trigger_type: TriggerType::Timer,
            trigger_time: None,
            trigger_node: None,
            trigger_grade: None,
            action_status,
            action_setting,
            enabled,
        };

        let clock = is_word(fields[4], "CLOCKTIME");
        if clock || is_word(fields[4], "TIME") {
            // Only a removed DISABLED leaves no time here; EPANET fires at 0.
            let t = match fields.get(5) {
                Some(value) => parse_time(value, fields.get(6).copied(), "CONTROLS.time")?,
                None => 0.0,
            };
            if clock {
                control.trigger_type = TriggerType::TimeOfDay;
                control.trigger_time = Some(t.rem_euclid(SECONDS_PER_DAY));
            } else {
                control.trigger_time = Some(t);
            }
        } else {
            let (Some(node), Some(direction)) = (fields.get(5), fields.get(6)) else {
                return Err(invalid(
                    "CONTROLS",
                    "expected AT TIME, AT CLOCKTIME, or IF NODE id ABOVE|BELOW value",
                ));
            };
            control.trigger_node = Some(resolve_node(node_map, node)? + 1);
            control.trigger_type = if is_word(direction, "BELOW") {
                TriggerType::LowLevel
            } else if is_word(direction, "ABOVE") {
                TriggerType::HiLevel
            } else {
                return Err(invalid(
                    "CONTROLS",
                    format!("expected ABOVE or BELOW, got '{direction}'"),
                ));
            };
            let Some(value) = fields.get(7) else {
                return Err(invalid(
                    "CONTROLS.grade",
                    format!("no value after {}", direction.to_ascii_uppercase()),
                ));
            };
            control.trigger_grade = Some(parse_f64(value, "CONTROLS.grade")?);
        }
        controls.push(control);
        Ok(())
    })?;

    Ok(controls)
}

// ── Rules ─────────────────────────────────────────────────────────────────────
// RULE <id>
// IF/AND/OR <premise>
// THEN <action>
// ELSE <action>
// PRIORITY <value>
// DISABLED

/// The clause a rule was last given, which decides what may follow it.
///
/// §2.8.2: a continuation line belongs to the clause it continues. An `AND`
/// after THEN is another action, never a premise; misreading it turns "open A
/// and B" into "open A only if B is already open", which deadlocks every
/// multi-action schedule.
#[derive(Clone, Copy, PartialEq)]
enum RulePhase {
    NoRule,
    Header,
    Premises,
    Then,
    Else,
    Priority,
}

fn parse_rules(
    lines: &[SecLine<'_>],
    nodes: &[Node],
    node_map: &HashMap<String, usize>,
    link_map: &HashMap<String, usize>,
) -> Result<Vec<Rule>, ReadError> {
    use RulePhase as P;
    let new_rule = || Rule {
        priority: 0.0,
        premises: Vec::new(),
        then_actions: Vec::new(),
        else_actions: Vec::new(),
    };
    let mut rules = Vec::new();
    let mut rule = new_rule();
    let mut phase = P::NoRule;

    for_each_line(lines, "RULES", |line| {
        let fields = quoted_fields(line);
        let Some((&word, body)) = fields.split_first() else {
            return Ok(());
        };
        let misplaced = |rest: &str| Err(invalid("RULES", format!("misplaced {word}: {rest}")));

        if is_word(word, "RULE") {
            if body.len() != 1 {
                return Err(invalid(
                    "RULES",
                    format!("RULE needs one ID, got {} fields after it", body.len()),
                ));
            }
            // A rule with no premises can never act, so it is not kept.
            let finished = std::mem::replace(&mut rule, new_rule());
            if !finished.premises.is_empty() {
                rules.push(finished);
            }
            phase = P::Header;
            return Ok(());
        }
        if phase == P::NoRule {
            return misplaced("the section must begin with RULE");
        }

        let premise = |connective| parse_rule_premise(body, connective, nodes, node_map, link_map);
        let action = || parse_rule_action(body, link_map);
        if is_word(word, "IF") {
            if phase != P::Header {
                return misplaced("it must follow RULE");
            }
            phase = P::Premises;
            rule.premises.push(premise(None)?);
        } else if is_word(word, "AND") {
            match phase {
                P::Premises => rule.premises.push(premise(Some(LogicOp::And))?),
                P::Then => rule.then_actions.extend(action()?),
                P::Else => rule.else_actions.extend(action()?),
                _ => return misplaced("it must follow a premise or an action"),
            }
        } else if is_word(word, "OR") {
            if phase != P::Premises {
                // §2.8.2: `OR` is a premise connective only.
                return misplaced("OR cannot join actions; only AND may follow THEN or ELSE");
            }
            rule.premises.push(premise(Some(LogicOp::Or))?);
        } else if is_word(word, "THEN") {
            if !matches!(phase, P::Premises | P::Then) {
                return misplaced("it must follow a premise");
            }
            phase = P::Then;
            rule.then_actions.extend(action()?);
        } else if is_word(word, "ELSE") {
            if !matches!(phase, P::Premises | P::Then | P::Else) {
                return misplaced("it must follow a THEN action");
            }
            phase = P::Else;
            rule.else_actions.extend(action()?);
        } else if is_word(word, "PRIO") {
            if !matches!(phase, P::Premises | P::Then | P::Else) {
                return misplaced("it must follow an action");
            }
            phase = P::Priority;
            rule.priority = match body.first() {
                Some(value) => parse_f64(value, "RULES.PRIORITY")?,
                None => 0.0,
            };
        } else if is_word(word, "DISABLED") {
            // Read but not acted on; see the DEVIATION note in spec §4.3.
            if !matches!(phase, P::Then | P::Else | P::Priority) {
                return misplaced("it must follow an action or a priority");
            }
        } else {
            return Err(invalid(
                "RULES",
                format!("'{word}' does not begin a rule clause"),
            ));
        }
        Ok(())
    })?;

    if !rule.premises.is_empty() {
        rules.push(rule);
    }
    Ok(rules)
}

/// Read a premise from the fields after its clause word:
///   `NODE|LINK <id> <attribute> <op> <value>`
///   `SYSTEM DEMAND|TIME|CLOCKTIME <op> <value> [unit]`
fn parse_rule_premise(
    fields: &[&str],
    connective: Option<LogicOp>,
    nodes: &[Node],
    node_map: &HashMap<String, usize>,
    link_map: &HashMap<String, usize>,
) -> Result<Premise, ReadError> {
    const CTX: &str = "RULES premise";
    use PremiseAttribute as A;

    if !matches!(fields.len(), 4 | 5) {
        return Err(invalid(
            CTX,
            "need NODE|LINK id attribute operator value, or SYSTEM attribute operator value",
        ));
    }
    let word = fields[0];
    let one_of = |names: &[&str]| names.iter().any(|name| is_word(word, name));

    let (object, attribute, rest) = if is_word(word, "SYSTEM") {
        (
            PremiseObject::Clock,
            parse_premise_attr(fields[1])?,
            &fields[2..],
        )
    } else if one_of(&["NODE", "JUNC", "RESER", "TANK"]) {
        let idx = resolve_node(node_map, fields[1])?;
        (
            PremiseObject::Node(idx + 1),
            parse_premise_attr(fields[2])?,
            &fields[3..],
        )
    } else if one_of(&["LINK", "PIPE", "PUMP", "VALVE"]) {
        let idx = resolve_link(link_map, fields[1])?;
        (
            PremiseObject::Link(idx + 1),
            parse_premise_attr(fields[2])?,
            &fields[3..],
        )
    } else {
        return Err(invalid(CTX, format!("unknown object type '{word}'")));
    };
    let on_link = matches!(object, PremiseObject::Link(_));
    let readable = match object {
        PremiseObject::Clock => matches!(attribute, A::Demand | A::Time | A::ClockTime),
        PremiseObject::Node(idx) => match attribute {
            A::Demand | A::Head | A::Level | A::Pressure => true,
            A::FillTime | A::DrainTime => !matches!(nodes[idx - 1].kind, NodeKind::Junction(_)),
            _ => false,
        },
        PremiseObject::Link(_) => {
            matches!(attribute, A::Flow | A::Status | A::Setting | A::Power)
        }
    };
    if !readable {
        return Err(invalid(
            CTX,
            format!(
                "{word} has no such attribute to compare: {}",
                fields.join(" ")
            ),
        ));
    }

    let [op, values @ ..] = rest else {
        return Err(invalid(CTX, "missing operator"));
    };
    let operator = parse_premise_op(op)?;
    let (Some(first), Some(last)) = (values.first(), values.last()) else {
        return Err(invalid(CTX, "missing value"));
    };
    let link_status = if !on_link {
        None
    } else if is_word(last, "OPEN") {
        Some(1.0)
    } else if is_closed(last) {
        Some(0.0)
    } else if is_word(last, "ACTIVE") {
        Some(2.0)
    } else {
        None
    };
    let (attribute, value) = match (attribute, link_status) {
        (A::Time | A::ClockTime, _) => {
            let unit = values.get(1).copied();
            (attribute, parse_time(first, unit, "premise time value")?)
        }
        // A status word compares the status, whatever attribute was named.
        (_, Some(code)) => (A::Status, code),
        _ => (attribute, parse_f64(last, "premise value")?),
    };
    Ok(Premise {
        object,
        attribute,
        operator,
        value,
        connective,
    })
}

/// Read an action from the fields after its clause word:
/// `LINK <id> STATUS|SETTING = <value>`. Only the ID and the value are read
/// (spec §4.3). `None` is an `ACTIVE` action, which has no effect.
fn parse_rule_action(
    fields: &[&str],
    link_map: &HashMap<String, usize>,
) -> Result<Option<RuleAction>, ReadError> {
    const CTX: &str = "RULES action";
    let &[_, id, _, _, value] = fields else {
        return Err(invalid(
            CTX,
            format!(
                "need 5 fields after the clause word (LINK id STATUS = value), got {}",
                fields.len()
            ),
        ));
    };
    let link = resolve_link(link_map, id)? + 1;
    if is_word(value, "ACTIVE") {
        return Ok(None);
    }
    let value = match parse_link_value(value, CTX)? {
        LinkValue::Status(status) => ActionValue::Status(status),
        LinkValue::Setting(v) => {
            require_non_negative(v, CTX)?;
            ActionValue::Setting(v)
        }
    };
    Ok(Some(RuleAction { link, value }))
}

// ═══════════════════════════════════════════════════════════════════════════════
// Helpers
// ═══════════════════════════════════════════════════════════════════════════════

fn invalid(field: &str, reason: impl Into<String>) -> ReadError {
    ReadError::InvalidField {
        field: field.to_string(),
        reason: reason.into(),
    }
}

/// Whether `field` matches a keyword as EPANET matches one: ignoring case, and
/// by beginning with it (spec §4.3).
fn is_word(field: &str, keyword: &str) -> bool {
    field
        .get(..keyword.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(keyword))
}

/// `CLOSED…`, or the `CLOSE` this reader also accepts.
fn is_closed(field: &str) -> bool {
    is_word(field, "CLOSED") || field.eq_ignore_ascii_case("CLOSE")
}

/// Split a line into fields, taking text in double quotes as one field
/// without its quotes (spec §4.3).
fn quoted_fields(line: &str) -> Vec<&str> {
    let mut fields = Vec::new();
    let mut rest = line.trim_start();
    while !rest.is_empty() {
        let (field, after) = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        fields.push(field);
        rest = after.trim_start();
    }
    fields
}

/// A finite number, or `None`. Not-a-number, infinities and decimals too
/// large for a double are not numbers a model can hold (spec §4.3).
fn finite(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_f64(s: &str, ctx: &str) -> Result<f64, ReadError> {
    finite(s).ok_or_else(|| invalid(ctx, format!("cannot parse '{s}' as a finite number")))
}

// ── Timestep adjustment (EPANET adjustdata equivalent) ────────────────────────
// Mirrors the timestep capping and defaulting logic in EPANET's adjustdata()
// (input1.c).  Must be called after parsing and unit conversion.
fn adjust_timesteps(opts: &mut SimulationOptions) {
    // Pattern step must be positive.
    if opts.pattern_step <= 0.0 {
        opts.pattern_step = 3600.0;
    }
    // Report step defaults to pattern step if zero.
    if opts.report_step == 0.0 {
        opts.report_step = opts.pattern_step;
    }
    // Hydraulic step must be positive.
    if opts.hyd_step <= 0.0 {
        opts.hyd_step = 3600.0;
    }
    // Cap hydraulic step to min(pattern_step, report_step).
    if opts.hyd_step > opts.pattern_step {
        opts.hyd_step = opts.pattern_step;
    }
    if opts.hyd_step > opts.report_step {
        opts.hyd_step = opts.report_step;
    }
    // Report start capped to duration.
    if opts.report_start > opts.duration {
        opts.report_start = 0.0;
    }
    // Quality step defaults to hyd_step / 10 if zero.
    if opts.qual_step == 0.0 {
        opts.qual_step = opts.hyd_step / 10.0;
    }
    // Quality step cannot exceed hydraulic step.
    if opts.qual_step > opts.hyd_step {
        opts.qual_step = opts.hyd_step;
    }
    // Rule timestep defaults to hyd_step / 10 if zero.
    if opts.rule_timestep == 0.0 {
        opts.rule_timestep = opts.hyd_step / 10.0;
    }
    // Rule timestep cannot exceed hydraulic step.
    if opts.rule_timestep > opts.hyd_step {
        opts.rule_timestep = opts.hyd_step;
    }
}

fn opt_f64(fields: &[&str], idx: usize, ctx: &str) -> Result<f64, ReadError> {
    fields
        .get(idx)
        .ok_or_else(|| ReadError::InvalidField {
            field: ctx.to_string(),
            reason: "missing value".into(),
        })
        .and_then(|s| parse_f64(s, ctx))
}

/// Look an ID up. The object sections keep the quotes of a quoted ID while
/// [`quoted_fields`] drops them, so a miss is retried with them.
fn lookup(map: &HashMap<String, usize>, id: &str) -> Option<usize> {
    map.get(id)
        .or_else(|| map.get(&format!("\"{id}\"")))
        .copied()
}

fn resolve_node(map: &HashMap<String, usize>, id: &str) -> Result<usize, ReadError> {
    lookup(map, id).ok_or_else(|| ReadError::InvalidField {
        field: "node reference".into(),
        reason: format!("unknown node ID '{id}'"),
    })
}

fn resolve_link(map: &HashMap<String, usize>, id: &str) -> Result<usize, ReadError> {
    lookup(map, id).ok_or_else(|| ReadError::InvalidField {
        field: "link reference".into(),
        reason: format!("unknown link ID '{id}'"),
    })
}

fn parse_flow_units(s: &str) -> Result<FlowUnits, ReadError> {
    match s.to_ascii_uppercase().as_str() {
        "CFS" => Ok(FlowUnits::Cfs),
        "GPM" => Ok(FlowUnits::Gpm),
        "MGD" => Ok(FlowUnits::Mgd),
        "IMGD" => Ok(FlowUnits::Imgd),
        "AFD" => Ok(FlowUnits::Afd),
        "LPS" | "SI" => Ok(FlowUnits::Lps),
        "LPM" => Ok(FlowUnits::Lpm),
        "MLD" => Ok(FlowUnits::Mld),
        "CMH" => Ok(FlowUnits::Cmh),
        "CMD" => Ok(FlowUnits::Cmd),
        "CMS" => Ok(FlowUnits::Cms),
        _ => Err(ReadError::InvalidField {
            field: "OPTIONS.Units".into(),
            reason: format!("unknown flow unit '{s}'"),
        }),
    }
}

fn parse_link_status_inp(s: &str) -> Result<LinkStatus, ReadError> {
    match s.to_ascii_uppercase().as_str() {
        "OPEN" | "" => Ok(LinkStatus::Open),
        "CLOSED" | "CLOSE" => Ok(LinkStatus::Closed),
        "CV" => Ok(LinkStatus::Active), // Check valve sentinel.
        _ => Err(ReadError::InvalidField {
            field: "status".into(),
            reason: format!("unknown status '{s}'"),
        }),
    }
}

fn parse_valve_type_inp(s: &str) -> Result<ValveType, ReadError> {
    match s.to_ascii_uppercase().as_str() {
        "PRV" => Ok(ValveType::Prv),
        "PSV" => Ok(ValveType::Psv),
        "FCV" => Ok(ValveType::Fcv),
        "TCV" => Ok(ValveType::Tcv),
        "GPV" => Ok(ValveType::Gpv),
        "PCV" => Ok(ValveType::Pcv),
        "PBV" => Ok(ValveType::Pbv),
        _ => Err(ReadError::InvalidField {
            field: "VALVES.Type".into(),
            reason: format!("unknown valve type '{s}'"),
        }),
    }
}

const SECONDS_PER_DAY: f64 = 86400.0;

/// The first count of seconds a signed 64-bit integer cannot hold.
const MAX_SECONDS: f64 = 9_223_372_036_854_775_808.0;

/// Read a time as seconds (spec §4.3): a number of hours or of a named unit,
/// or `H:MM[:SS]`, either with an optional AM or PM.
fn parse_time(value: &str, word: Option<&str>, ctx: &str) -> Result<f64, ReadError> {
    let unreadable = |reason: &str| {
        let text = word.map_or_else(|| value.to_string(), |w| format!("{value} {w}"));
        invalid(ctx, format!("cannot read '{text}' as a time: {reason}"))
    };
    let mut parts = [0.0; 3];
    let mut count = 0;
    for part in value.split(':').filter(|p| !p.is_empty()) {
        let slot = parts
            .get_mut(count)
            .ok_or_else(|| unreadable("more than hours, minutes and seconds"))?;
        *slot = finite(part).ok_or_else(|| unreadable("not a finite number"))?;
        count += 1;
    }

    let clock = parts[0] * 3600.0 + parts[1] * 60.0 + parts[2];
    let noon = 12.0 * 3600.0;
    let seconds = match word {
        None => clock,
        Some(w) if count == 1 && is_word(w, "SEC") => parts[0],
        Some(w) if count == 1 && is_word(w, "MIN") => parts[0] * 60.0,
        Some(w) if count == 1 && is_word(w, "HOU") => clock,
        Some(w) if count == 1 && is_word(w, "DAY") => parts[0] * SECONDS_PER_DAY,
        Some(w) if is_word(w, "AM") || is_word(w, "PM") => {
            if clock >= noon + 3600.0 {
                return Err(unreadable("AM and PM need a time before 13:00"));
            }
            match (is_word(w, "AM"), clock >= noon) {
                (true, true) => clock - noon,
                (false, false) => clock + noon,
                _ => clock,
            }
        }
        Some(_) => return Err(unreadable("unknown unit")),
    };
    if seconds < 0.0 {
        return Err(unreadable("it is negative"));
    }
    if seconds >= MAX_SECONDS {
        return Err(unreadable("it is too large"));
    }
    Ok(seconds)
}

/// Read a `[TIMES]` value from the end of its line, as EPANET does: the last
/// field when it is a time by itself, otherwise the last two (spec §4.3).
fn parse_time_setting(fields: &[&str], ctx: &str) -> Result<f64, ReadError> {
    let Some((&last, before)) = fields.split_last() else {
        return Err(invalid(ctx, "missing time value"));
    };
    // Only a plain number of hours may be negative.
    if let Some(hours) = finite(last).filter(|h| (h * 3600.0).abs() < MAX_SECONDS) {
        return Ok(hours * 3600.0);
    }
    match (parse_time(last, None, ctx), before.last()) {
        (Err(_), Some(value)) => parse_time(value, Some(last), ctx),
        (alone, _) => alone,
    }
}

/// An attribute by EPANET's prefix match, plus the spellings kept in §4.3.
fn parse_premise_attr(s: &str) -> Result<PremiseAttribute, ReadError> {
    use PremiseAttribute as A;
    const WORDS: &[(&str, PremiseAttribute)] = &[
        ("DEMAND", A::Demand),
        ("HEAD", A::Head),
        ("GRADE", A::Head),
        ("LEVEL", A::Level),
        ("PRESSURE", A::Pressure),
        ("FLOW", A::Flow),
        ("STATUS", A::Status),
        ("SETTING", A::Setting),
        ("POWER", A::Power),
        ("TIME", A::Time),
        ("CLOCKTIME", A::ClockTime),
        ("CLOCK_TIME", A::ClockTime),
        ("FILLTIME", A::FillTime),
        ("FILL_TIME", A::FillTime),
        ("DRAINTIME", A::DrainTime),
        ("DRAIN_TIME", A::DrainTime),
    ];
    WORDS
        .iter()
        .find(|(word, _)| is_word(s, word))
        .map(|&(_, attribute)| attribute)
        .ok_or_else(|| invalid("premise attribute", format!("unknown attribute '{s}'")))
}

/// An operator by EPANET's prefix match, plus the spellings kept in §4.3. The
/// two-character forms come first so that `<` cannot claim them.
fn parse_premise_op(s: &str) -> Result<PremiseOperator, ReadError> {
    use PremiseOperator as O;
    const WORDS: &[(&str, PremiseOperator)] = &[
        ("=", O::Eq),
        ("<>", O::Neq),
        ("!=", O::Neq),
        ("<=", O::Le),
        (">=", O::Ge),
        ("<", O::Lt),
        (">", O::Gt),
        ("IS", O::Eq),
        ("EQUALS", O::Eq),
        ("NOT", O::Neq),
        ("BELOW", O::Lt),
        ("ABOVE", O::Gt),
    ];
    WORDS
        .iter()
        .find(|(word, _)| is_word(s, word))
        .map(|&(_, operator)| operator)
        .ok_or_else(|| invalid("premise operator", format!("unknown operator '{s}'")))
}

// ── Coordinates ───────────────────────────────────────────────────────────────

/// Parses the [COORDINATES] section: `NodeID  X  Y`.
fn parse_coordinates(
    lines: &[SecLine<'_>],
    node_id_to_idx: &HashMap<String, usize>,
) -> Result<HashMap<String, (f64, f64)>, ReadError> {
    let mut coords = HashMap::new();
    for_each_line(lines, "COORDINATES", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 {
            return Ok(());
        }
        let id = fields[0];
        // Only store coordinates for known nodes (silently skip unknown IDs,
        // matching EPANET behaviour).
        if !node_id_to_idx.contains_key(id) {
            return Ok(());
        }
        let x = parse_f64(fields[1], "COORDINATES X")?;
        let y = parse_f64(fields[2], "COORDINATES Y")?;
        coords.insert(id.to_string(), (x, y));
        Ok(())
    })?;
    Ok(coords)
}

// ── Vertices ──────────────────────────────────────────────────────────────────

/// Parses the [VERTICES] section: `LinkID  X  Y`.
/// Multiple lines with the same LinkID append successive bend-points.
fn parse_vertices(
    lines: &[SecLine<'_>],
    link_id_to_idx: &HashMap<String, usize>,
) -> Result<HashMap<String, Vec<(f64, f64)>>, ReadError> {
    let mut verts: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
    for_each_line(lines, "VERTICES", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 {
            return Ok(());
        }
        let id = fields[0];
        if !link_id_to_idx.contains_key(id) {
            return Ok(());
        }
        let x = parse_f64(fields[1], "VERTICES X")?;
        let y = parse_f64(fields[2], "VERTICES Y")?;
        verts.entry(id.to_string()).or_default().push((x, y));
        Ok(())
    })?;
    Ok(verts)
}

// ── Tags ──────────────────────────────────────────────────────────────────────

/// Parses the [TAGS] section: `NODE  <nodeid>  <tag>` or `LINK  <linkid>  <tag>`.
fn parse_tags(
    lines: &[SecLine<'_>],
    node_id_to_idx: &HashMap<String, usize>,
    link_id_to_idx: &HashMap<String, usize>,
) -> Result<TagMaps, ReadError> {
    let mut node_tags = HashMap::new();
    let mut link_tags = HashMap::new();
    for_each_line(lines, "TAGS", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 {
            return Ok(());
        }
        let kind = fields[0].to_ascii_uppercase();
        let id = fields[1];
        let tag = fields[2];
        match kind.as_str() {
            "NODE" if node_id_to_idx.contains_key(id) => {
                node_tags.insert(id.to_string(), tag.to_string());
            }
            "NODE" => {}
            "LINK" if link_id_to_idx.contains_key(id) => {
                link_tags.insert(id.to_string(), tag.to_string());
            }
            "LINK" => {}
            _ => {} // silently skip unknown prefixes
        }
        Ok(())
    })?;
    Ok((node_tags, link_tags))
}

// ── Report ────────────────────────────────────────────────────────────────────

/// Known report field names (node + link fields from EPANET).
const REPORT_FIELD_NAMES: &[&str] = &[
    "ELEVATION",
    "DEMAND",
    "HEAD",
    "PRESSURE",
    "QUALITY",
    "LENGTH",
    "DIAMETER",
    "FLOW",
    "VELOCITY",
    "HEADLOSS",
    "LINKQUAL",
    "LINKSTATUS",
    "SETTING",
    "REACTRATE",
    "FRICTION",
];

/// Parses the [REPORT] section.
///
/// NOTE: the parsed options are stored in `Network::report` for API
/// completeness, but `rpt_writer` does not yet consult them — node/link
/// report tables and field filtering are not implemented.
fn parse_report(lines: &[SecLine<'_>]) -> Result<ReportOptions, ReadError> {
    let mut report = ReportOptions::default();
    for_each_line(lines, "REPORT", |line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.is_empty() {
            return Ok(());
        }
        let key = fields[0].to_ascii_uppercase();
        match key.as_str() {
            "PAGE" | "PAGESIZE" => {
                if let Some(val) = fields.get(1) {
                    let n = parse_f64(val, "REPORT.Pagesize")?;
                    require_non_negative(n, "REPORT.Pagesize")?;
                    report.page_size = n as u32;
                }
            }
            "STATUS" => {
                if let Some(val) = fields.get(1) {
                    report.status = match val.to_ascii_uppercase().as_str() {
                        "FULL" => ReportStatus::Full,
                        "YES" => ReportStatus::Yes,
                        _ => ReportStatus::No,
                    };
                }
            }
            "SUMMARY" => {
                if let Some(val) = fields.get(1) {
                    report.summary = !val.eq_ignore_ascii_case("NO");
                }
            }
            "MESSAGES" => {
                if let Some(val) = fields.get(1) {
                    report.messages = !val.eq_ignore_ascii_case("NO");
                }
            }
            "ENERGY" => {
                if let Some(val) = fields.get(1) {
                    report.energy = val.eq_ignore_ascii_case("YES");
                }
            }
            "NODES" => {
                if let Some(val) = fields.get(1) {
                    let upper = val.to_ascii_uppercase();
                    match upper.as_str() {
                        "NONE" => report.nodes = ReportSelection::None,
                        "ALL" => report.nodes = ReportSelection::All,
                        _ => {
                            // Collect all IDs from this line.
                            let ids: Vec<String> =
                                fields[1..].iter().map(|s| s.to_string()).collect();
                            match &mut report.nodes {
                                ReportSelection::Some(v) => v.extend(ids),
                                _ => report.nodes = ReportSelection::Some(ids),
                            }
                        }
                    }
                }
            }
            "LINKS" => {
                if let Some(val) = fields.get(1) {
                    let upper = val.to_ascii_uppercase();
                    match upper.as_str() {
                        "NONE" => report.links = ReportSelection::None,
                        "ALL" => report.links = ReportSelection::All,
                        _ => {
                            let ids: Vec<String> =
                                fields[1..].iter().map(|s| s.to_string()).collect();
                            match &mut report.links {
                                ReportSelection::Some(v) => v.extend(ids),
                                _ => report.links = ReportSelection::Some(ids),
                            }
                        }
                    }
                }
            }
            "FILE" => {
                if fields.len() > 1 {
                    report.file = Some(fields[1..].join(" "));
                }
            }
            _ => {
                // Check if this is a field-level option (e.g. "FLOW YES", "PRESSURE PRECISION 4").
                if REPORT_FIELD_NAMES.contains(&key.as_str()) {
                    let entry = report
                        .fields
                        .entry(key.clone())
                        .or_insert(ReportFieldOption {
                            enabled: true,
                            precision: None,
                            above: None,
                            below: None,
                        });
                    if let Some(val) = fields.get(1) {
                        let upper = val.to_ascii_uppercase();
                        match upper.as_str() {
                            "YES" => entry.enabled = true,
                            "NO" => entry.enabled = false,
                            "PRECISION" => {
                                if let Some(val) = fields.get(2) {
                                    let n = parse_f64(val, "REPORT.Precision")?;
                                    entry.precision = Some(n.round().max(0.0) as u32);
                                }
                            }
                            "BELOW" => {
                                if let Some(val) = fields.get(2) {
                                    entry.below = Some(parse_f64(val, "REPORT.Below")?);
                                }
                            }
                            "ABOVE" => {
                                if let Some(val) = fields.get(2) {
                                    entry.above = Some(parse_f64(val, "REPORT.Above")?);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(())
    })?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Attach synthetic 1-based line numbers to raw data lines, mirroring the
    /// `SecLine` shape produced by `split_sections`.
    fn secs<'a>(lines: &[&'a str]) -> Vec<SecLine<'a>> {
        lines.iter().enumerate().map(|(i, &l)| (i + 1, l)).collect()
    }

    // ── Tolerant parsing (spec §4.1.2) ───────────────────────────────────────

    /// A network under construction: a junction placed before anything
    /// connects it to the reservoir. Strict parsing rejects it; an editor
    /// must still be able to read it back.
    const UNFINISHED_INP: &str = "\
[JUNCTIONS]
J1  10  5

[RESERVOIRS]
R1  100

[OPTIONS]
Units  LPS
";

    #[test]
    fn tolerant_parse_recovers_a_network_strict_parse_rejects() {
        assert!(
            matches!(
                parse_inp(UNFINISHED_INP.as_bytes()),
                Err(ParseError::NotSimulable(_))
            ),
            "strict parse must still refuse an unsimulable network"
        );

        let (network, errors) = parse_inp_tolerant(UNFINISHED_INP.as_bytes()).expect("recoverable");
        // The network is fully built, not a partial husk — the editor has to
        // be able to show and fix it.
        assert_eq!(network.nodes.len(), 2);
        assert!(!errors.is_empty(), "the reason must come back with it");
    }

    #[test]
    fn tolerant_parse_reports_no_errors_for_a_valid_model() {
        let inp = "\
[JUNCTIONS]
J1  0  10
[RESERVOIRS]
R1  100
[PIPES]
P1  R1  J1  1000  12  100  0  Open
[OPTIONS]
Units  LPS
";
        let (network, errors) = parse_inp_tolerant(inp.as_bytes()).unwrap();
        assert!(errors.is_empty());
        // Indistinguishable from a strict parse of the same bytes.
        let strict = parse_inp(inp.as_bytes()).unwrap();
        assert_eq!(network.nodes.len(), strict.nodes.len());
        assert_eq!(network.links.len(), strict.links.len());
    }

    #[test]
    fn tolerance_does_not_extend_to_unreadable_input() {
        // Only §2.9 violations are recoverable. Anything that leaves no
        // network to hand back must still fail in both modes.
        for bad in [
            "[JUNCTIONS]\nJ1  not-a-number  10\n",
            "[JUNCTIONS]\nJ1  0  10\nJ1  0  20\n",
            "[CONDUITS]\nC1  J1  J2  400  0.01  0  0  0\n",
        ] {
            assert!(
                parse_inp_tolerant(bad.as_bytes()).is_err(),
                "must not recover from: {bad:?}"
            );
        }
    }

    // ── Dialect rejection (spec §4.1.1) ──────────────────────────────────────

    /// A SWMM model reduced to the parts that matter here: it opens with `[`,
    /// it has a `[JUNCTIONS]` section, and that section's columns mean
    /// something entirely different (name, invert elev, max depth, init
    /// depth, surcharge depth, ponded area).
    const SWMM_INP: &str = "\
[TITLE]
Example stormwater model

[OPTIONS]
FLOW_UNITS           CFS
INFILTRATION         HORTON

[JUNCTIONS]
J1   12.0   3.0   0   0   0
J2   10.5   3.0   0   0   0

[OUTFALLS]
O1   8.0    FREE              NO

[CONDUITS]
C1   J1   J2   400   0.01   0   0   0

[XSECTIONS]
C1   CIRCULAR   1.5   0   0   0

[COORDINATES]
J1   0.0   0.0
J2   400.0 0.0
";

    #[test]
    fn swmm_input_is_rejected_rather_than_silently_misread() {
        let err = parse_inp_tolerant(SWMM_INP.as_bytes())
            .expect_err("SWMM input must not parse, even tolerantly");
        match err {
            ReadError::ForeignDialect { tool, section } => {
                assert_eq!(tool, "SWMM");
                // CONDUITS sorts first among the foreign sections present.
                assert_eq!(section, "CONDUITS");
            }
            other => panic!("expected ForeignDialect, got {other:?}"),
        }
    }

    #[test]
    fn the_rejection_message_names_the_tool_and_the_offending_section() {
        let msg = parse_inp(SWMM_INP.as_bytes()).unwrap_err().to_string();
        assert!(msg.contains("SWMM"), "message must name the tool: {msg}");
        assert!(
            msg.contains("[CONDUITS]"),
            "message must name the section: {msg}"
        );
    }

    /// The regression this whole check exists for: without it the file above
    /// parses, yielding junctions carrying max depth as demand and no links
    /// at all — a wrong answer that looks like a right one.
    #[test]
    fn without_the_check_a_swmm_file_would_look_like_a_valid_network() {
        let sections = split_sections(SWMM_INP);
        assert!(check_dialect(&sections).is_err());
        // Every EPANET section this parser would go on to read is either
        // absent or means something else — proving the misread is silent,
        // not something a later validation step would have caught.
        assert!(!sections.contains_key("PIPES"));
        assert!(!sections.contains_key("RESERVOIRS"));
        assert!(!sections.contains_key("TANKS"));
        assert_eq!(sections.get("JUNCTIONS").map(Vec::len), Some(2));
    }

    #[test]
    fn every_listed_foreign_section_triggers_rejection_on_its_own() {
        for &name in SWMM_ONLY_SECTIONS {
            let inp = format!("[JUNCTIONS]\nJ1  0  10\n[{name}]\n");
            match parse_inp_tolerant(inp.as_bytes()) {
                Err(ReadError::ForeignDialect { section, .. }) => assert_eq!(section, name),
                Err(other) => panic!("[{name}] produced {other:?}"),
                Ok(_) => panic!("[{name}] must be rejected on its own"),
            }
        }
    }

    #[test]
    fn the_foreign_section_list_shares_no_name_with_epanet() {
        // A name in both lists would reject valid EPANET files outright.
        const EPANET_SECTIONS: &[&str] = &[
            "TITLE",
            "JUNCTIONS",
            "RESERVOIRS",
            "TANKS",
            "PIPES",
            "PUMPS",
            "VALVES",
            "TAGS",
            "DEMANDS",
            "STATUS",
            "PATTERNS",
            "CURVES",
            "CONTROLS",
            "RULES",
            "ENERGY",
            "EMITTERS",
            "QUALITY",
            "REACTIONS",
            "SOURCES",
            "LEAKAGE",
            "MIXING",
            "OPTIONS",
            "TIMES",
            "REPORT",
            "COORDINATES",
            "VERTICES",
            "LABELS",
            "BACKDROP",
            "END",
        ];
        for &foreign in SWMM_ONLY_SECTIONS {
            assert!(
                !EPANET_SECTIONS.contains(&foreign),
                "[{foreign}] is a valid EPANET 2.3 section and must not be treated as foreign",
            );
        }
    }

    #[test]
    fn an_unrecognised_section_is_still_ignored_leniently() {
        // The dialect check must not erode the forward-compatibility
        // deviation in spec §4.3 — an unknown section is not a foreign one.
        let inp = "\
[JUNCTIONS]
J1  0  10
[RESERVOIRS]
R1  100
[PIPES]
P1  R1  J1  1000  12  100  0  Open
[SOMETHING_NEW]
whatever  1  2
";
        let net = parse_inp(inp.as_bytes()).expect("unknown sections stay lenient");
        assert_eq!(net.nodes.len(), 2);
        assert_eq!(net.links.len(), 1);
    }

    // ── split_sections comment handling ──────────────────────────────────────

    #[test]
    fn full_line_comment_is_skipped() {
        let inp = "[JUNCTIONS]\n; this is a comment\nJ1  0  10\n";
        let sections = split_sections(inp);
        let lines = sections.get("JUNCTIONS").unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0], (3, "J1  0  10"));
    }

    #[test]
    fn inline_comment_is_stripped() {
        let inp = "[JUNCTIONS]\nJ1  0  10  ; demand node\n";
        let sections = split_sections(inp);
        let lines = sections.get("JUNCTIONS").unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0], (2, "J1  0  10"));
    }

    #[test]
    fn blank_lines_are_skipped() {
        let inp = "[JUNCTIONS]\n\n  \nJ1  0  10\n";
        let sections = split_sections(inp);
        let lines = sections.get("JUNCTIONS").unwrap();
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn title_preserves_semicolons() {
        let inp = "[TITLE]\nMy Network ; version 2\nSecond line\n";
        let sections = split_sections(inp);
        let lines = sections.get("TITLE").unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], (2, "My Network ; version 2"));
        assert_eq!(lines[1], (3, "Second line"));
    }

    #[test]
    fn title_skips_comment_only_and_blank_lines() {
        let inp = "[TITLE]\n; this is a comment\n\nActual title\n";
        let sections = split_sections(inp);
        let lines = sections.get("TITLE").unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0], (4, "Actual title"));
    }

    #[test]
    fn parse_inp_preserves_title() {
        let inp = b"\
[TITLE]
EPANET Example Network 2
Example of modeling a 55-hour fluoride tracer study.
Measured fluoride data is in Net2-FL.dat

[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.title.len(), 3);
        assert_eq!(network.title[0], "EPANET Example Network 2");
        assert_eq!(
            network.title[1],
            "Example of modeling a 55-hour fluoride tracer study."
        );
        assert_eq!(network.title[2], "Measured fluoride data is in Net2-FL.dat");
    }

    #[test]
    fn parse_inp_extracts_chemical_name_and_units() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[OPTIONS]
Units    GPM
Headloss    H-W
Quality    Fluoride mg/L
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.options.chem_name, "Fluoride");
        assert_eq!(network.options.chem_units, "mg/L");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Duplicate ID detection (EPANET error 215)
    // ═══════════════════════════════════════════════════════════════════════════

    /// Unwrap an `AtLine` error, returning `(section, line, inner)`.
    fn unwrap_at_line(err: ParseError) -> (String, usize, ReadError) {
        match err {
            ParseError::Read(ReadError::AtLine {
                section,
                line,
                source,
            }) => (section, line, *source),
            other => panic!("expected AtLine error, got: {other}"),
        }
    }

    #[test]
    fn duplicate_junction_id_is_a_parse_error() {
        let inp = b"\
[JUNCTIONS]
J1    0    10
J1    5    20

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let err = parse_inp(inp).expect_err("duplicate junction ID should fail");
        let (section, line, inner) = unwrap_at_line(err);
        assert_eq!(section, "JUNCTIONS");
        assert_eq!(line, 3);
        assert!(
            matches!(inner, ReadError::DuplicateId { object: "node", ref id } if id == "J1"),
            "unexpected inner error: {inner}"
        );
    }

    #[test]
    fn duplicate_node_id_across_sections_is_a_parse_error() {
        // Same ID used for a junction and a tank.
        let inp = b"\
[JUNCTIONS]
N1    0    10

[RESERVOIRS]
R1    100

[TANKS]
N1    50    5    0    10    20    0

[PIPES]
P1    R1    N1    1000    12    100    0    Open

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let err = parse_inp(inp).expect_err("duplicate node ID across sections should fail");
        let (section, _line, inner) = unwrap_at_line(err);
        assert_eq!(section, "TANKS");
        assert!(
            matches!(inner, ReadError::DuplicateId { object: "node", ref id } if id == "N1"),
            "unexpected inner error: {inner}"
        );
    }

    #[test]
    fn duplicate_link_id_is_a_parse_error() {
        let inp = b"\
[JUNCTIONS]
J1    0    10
J2    0    5

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open
P1    J1    J2    500     12    100    0    Open

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let err = parse_inp(inp).expect_err("duplicate pipe ID should fail");
        let (section, _line, inner) = unwrap_at_line(err);
        assert_eq!(section, "PIPES");
        assert!(
            matches!(inner, ReadError::DuplicateId { object: "link", ref id } if id == "P1"),
            "unexpected inner error: {inner}"
        );
    }

    #[test]
    fn duplicate_link_id_across_sections_is_a_parse_error() {
        // Same ID used for a pipe and a valve.
        let inp = b"\
[JUNCTIONS]
J1    0    10
J2    0    5

[RESERVOIRS]
R1    100

[PIPES]
L1    R1    J1    1000    12    100    0    Open

[VALVES]
L1    J1    J2    12    PRV    50    0

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let err = parse_inp(inp).expect_err("duplicate link ID across sections should fail");
        let (section, _line, inner) = unwrap_at_line(err);
        assert_eq!(section, "VALVES");
        assert!(
            matches!(inner, ReadError::DuplicateId { object: "link", ref id } if id == "L1"),
            "unexpected inner error: {inner}"
        );
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Malformed data lines produce parse errors (spec §4.3)
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn junction_line_with_too_few_fields_is_a_parse_error() {
        let inp = b"\
[JUNCTIONS]
J1

[OPTIONS]
Units    GPM
";
        let err = parse_inp(inp).expect_err("1-field junction line should fail");
        let msg = err.to_string();
        assert!(
            msg.contains("[JUNCTIONS] line 2"),
            "error should locate the malformed line, got: {msg}"
        );
    }

    #[test]
    fn pipe_line_with_too_few_fields_is_a_parse_error() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000

[OPTIONS]
Units    GPM
";
        let err = parse_inp(inp).expect_err("4-field pipe line should fail");
        let msg = err.to_string();
        assert!(
            msg.contains("[PIPES]"),
            "expected PIPES context, got: {msg}"
        );
        assert!(msg.contains("at least 6"), "got: {msg}");
    }

    #[test]
    fn pump_line_with_too_few_fields_is_a_parse_error() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PUMPS]
PMP1    R1    J1

[OPTIONS]
Units    GPM
";
        let err = parse_inp(inp).expect_err("3-field pump line should fail");
        assert!(err.to_string().contains("[PUMPS]"), "got: {err}");
    }

    /// Hydra once saved a pump with no curve, power or speed as a line of its
    /// id and nodes alone. Those files exist, and an editor must reopen what
    /// it saved (spec §4.3). What is missing is still said, by §2.9.
    #[test]
    fn a_pump_line_without_parameters_opens_tolerantly_as_an_unfinished_pump() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PUMPS]
PMP1    R1    J1

[OPTIONS]
Units    GPM
";
        let (net, errors) = parse_inp_tolerant(inp).expect("must open");
        assert_eq!(net.links.len(), 1);
        assert_eq!(net.links[0].base.id, "PMP1");
        assert_eq!(net.links[0].base.initial_setting, Some(1.0));
        assert!(
            matches!(
                errors.as_slice(),
                [ValidationError::MissingRequiredCurve { object_id, .. }] if object_id == "PMP1"
            ),
            "got: {errors:?}"
        );
    }

    /// The exception is one shape wide: a pump that does not say what it
    /// joins cannot be placed in a network, finished or not.
    #[test]
    fn a_pump_line_without_both_nodes_is_refused_even_tolerantly() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PUMPS]
PMP1    R1
";
        let err = parse_inp_tolerant(inp).expect_err("2-field pump line");
        assert!(err.to_string().contains("[PUMPS]"), "got: {err}");
    }

    #[test]
    fn valve_line_with_too_few_fields_is_a_parse_error() {
        let inp = b"\
[JUNCTIONS]
J1    0    10
J2    0    5

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[VALVES]
V1    J1    J2    12    PRV

[OPTIONS]
Units    GPM
";
        let err = parse_inp(inp).expect_err("5-field valve line should fail");
        assert!(err.to_string().contains("[VALVES]"), "got: {err}");
    }

    #[test]
    fn parse_error_display_includes_section_and_line_number() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    twelve    100    0    Open

[OPTIONS]
Units    GPM
";
        let err = parse_inp(inp).expect_err("non-numeric diameter should fail");
        let msg = err.to_string();
        assert!(
            msg.contains("[PIPES] line 8"),
            "expected section+line context, got: {msg}"
        );
        assert!(msg.contains("twelve"), "got: {msg}");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // [OPTIONS] TRIALS / CHECKFREQ / MAXCHECK validation (spec §2.1)
    // ═══════════════════════════════════════════════════════════════════════════

    fn minimal_net_with_options(options: &str) -> Vec<u8> {
        format!(
            "[JUNCTIONS]\nJ1    0    10\n\n[RESERVOIRS]\nR1    100\n\n\
             [PIPES]\nP1    R1    J1    1000    12    100    0    Open\n\n\
             [OPTIONS]\nUnits    GPM\nHeadloss    H-W\n{options}\n"
        )
        .into_bytes()
    }

    #[test]
    fn trials_below_one_is_a_parse_error() {
        for bad in ["Trials 0", "Trials -3", "Trials NaN"] {
            let err = parse_inp(&minimal_net_with_options(bad))
                .expect_err("TRIALS < 1 should be rejected");
            assert!(err.to_string().contains("Trials"), "for '{bad}': {err}");
        }
        // Valid value still accepted.
        let network = parse_inp(&minimal_net_with_options("Trials 40")).unwrap();
        assert_eq!(network.options.max_iter, 40);
    }

    #[test]
    fn checkfreq_and_maxcheck_below_one_are_parse_errors() {
        let err = parse_inp(&minimal_net_with_options("CHECKFREQ 0"))
            .expect_err("CHECKFREQ 0 should be rejected");
        assert!(err.to_string().contains("CHECKFREQ"), "got: {err}");

        let err = parse_inp(&minimal_net_with_options("MAXCHECK -1"))
            .expect_err("MAXCHECK -1 should be rejected");
        assert!(err.to_string().contains("MAXCHECK"), "got: {err}");

        let network = parse_inp(&minimal_net_with_options("CHECKFREQ 4\nMAXCHECK 12")).unwrap();
        assert_eq!(network.options.check_freq, 4);
        assert_eq!(network.options.max_check, 12);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // [COORDINATES] section
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn parse_coordinates_basic() {
        let mut node_id_to_idx = HashMap::new();
        node_id_to_idx.insert("J1".to_string(), 1);
        node_id_to_idx.insert("J2".to_string(), 2);
        let lines = vec!["J1  100.0  200.0", "J2  300.0  400.0"];
        let coords = parse_coordinates(&secs(&lines), &node_id_to_idx).unwrap();
        assert_eq!(coords.len(), 2);
        assert_eq!(coords["J1"], (100.0, 200.0));
        assert_eq!(coords["J2"], (300.0, 400.0));
    }

    #[test]
    fn parse_coordinates_skips_unknown_nodes() {
        let mut node_id_to_idx = HashMap::new();
        node_id_to_idx.insert("J1".to_string(), 1);
        let lines = vec!["J1  10.0  20.0", "UNKNOWN  30.0  40.0"];
        let coords = parse_coordinates(&secs(&lines), &node_id_to_idx).unwrap();
        assert_eq!(coords.len(), 1);
        assert!(coords.contains_key("J1"));
        assert!(!coords.contains_key("UNKNOWN"));
    }

    #[test]
    fn parse_coordinates_skips_short_lines() {
        let node_id_to_idx = HashMap::new();
        let lines = vec!["J1  10.0"]; // only 2 fields, need 3
        let coords = parse_coordinates(&secs(&lines), &node_id_to_idx).unwrap();
        assert!(coords.is_empty());
    }

    #[test]
    fn parse_coordinates_negative_values() {
        let mut node_id_to_idx = HashMap::new();
        node_id_to_idx.insert("N1".to_string(), 1);
        let lines = vec!["N1  -50.5  -100.25"];
        let coords = parse_coordinates(&secs(&lines), &node_id_to_idx).unwrap();
        assert_eq!(coords["N1"], (-50.5, -100.25));
    }

    #[test]
    fn parse_coordinates_last_value_wins_for_duplicate() {
        let mut node_id_to_idx = HashMap::new();
        node_id_to_idx.insert("J1".to_string(), 1);
        let lines = vec!["J1  10.0  20.0", "J1  30.0  40.0"];
        let coords = parse_coordinates(&secs(&lines), &node_id_to_idx).unwrap();
        // Last line overwrites.
        assert_eq!(coords["J1"], (30.0, 40.0));
    }

    #[test]
    fn parse_inp_coordinates_section() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[COORDINATES]
J1   1000.00   2000.00
R1   500.00    3000.00

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.coordinates.len(), 2);
        assert_eq!(network.coordinates["J1"], (1000.0, 2000.0));
        assert_eq!(network.coordinates["R1"], (500.0, 3000.0));
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // [VERTICES] section
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn parse_vertices_basic() {
        let mut link_id_to_idx = HashMap::new();
        link_id_to_idx.insert("P1".to_string(), 1);
        let lines = vec!["P1  100.0  200.0", "P1  300.0  400.0"];
        let verts = parse_vertices(&secs(&lines), &link_id_to_idx).unwrap();
        assert_eq!(verts.len(), 1);
        assert_eq!(verts["P1"], vec![(100.0, 200.0), (300.0, 400.0)]);
    }

    #[test]
    fn parse_vertices_multiple_links() {
        let mut link_id_to_idx = HashMap::new();
        link_id_to_idx.insert("P1".to_string(), 1);
        link_id_to_idx.insert("P2".to_string(), 2);
        let lines = vec!["P1  10.0  20.0", "P2  30.0  40.0", "P1  50.0  60.0"];
        let verts = parse_vertices(&secs(&lines), &link_id_to_idx).unwrap();
        assert_eq!(verts["P1"], vec![(10.0, 20.0), (50.0, 60.0)]);
        assert_eq!(verts["P2"], vec![(30.0, 40.0)]);
    }

    #[test]
    fn parse_vertices_skips_unknown_links() {
        let link_id_to_idx = HashMap::new();
        let lines = vec!["NOPE  10.0  20.0"];
        let verts = parse_vertices(&secs(&lines), &link_id_to_idx).unwrap();
        assert!(verts.is_empty());
    }

    #[test]
    fn parse_vertices_skips_short_lines() {
        let mut link_id_to_idx = HashMap::new();
        link_id_to_idx.insert("P1".to_string(), 1);
        let lines = vec!["P1  10.0"]; // only 2 fields, need 3
        let verts = parse_vertices(&secs(&lines), &link_id_to_idx).unwrap();
        assert!(verts.is_empty());
    }

    #[test]
    fn parse_inp_vertices_section() {
        let inp = b"\
[JUNCTIONS]
J1    0    10
J2    0    5

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open
P2    J1    J2    500     12    100    0    Open

[VERTICES]
P1  100.0  200.0
P1  150.0  250.0
P2  300.0  400.0

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.vertices.len(), 2);
        assert_eq!(network.vertices["P1"], vec![(100.0, 200.0), (150.0, 250.0)]);
        assert_eq!(network.vertices["P2"], vec![(300.0, 400.0)]);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // [TAGS] section
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn parse_tags_node_and_link() {
        let mut node_id_to_idx = HashMap::new();
        node_id_to_idx.insert("J1".to_string(), 1);
        let mut link_id_to_idx = HashMap::new();
        link_id_to_idx.insert("P1".to_string(), 1);
        let lines = vec!["NODE  J1  residential", "LINK  P1  main"];
        let (nt, lt) = parse_tags(&secs(&lines), &node_id_to_idx, &link_id_to_idx).unwrap();
        assert_eq!(nt["J1"], "residential");
        assert_eq!(lt["P1"], "main");
    }

    #[test]
    fn parse_tags_case_insensitive_prefix() {
        let mut node_id_to_idx = HashMap::new();
        node_id_to_idx.insert("J1".to_string(), 1);
        let link_id_to_idx = HashMap::new();
        let lines = vec!["node  J1  zone_A", "Node  J1  zone_B"]; // last wins
        let (nt, _lt) = parse_tags(&secs(&lines), &node_id_to_idx, &link_id_to_idx).unwrap();
        assert_eq!(nt["J1"], "zone_B");
    }

    #[test]
    fn parse_tags_skips_unknown_ids() {
        let node_id_to_idx = HashMap::new();
        let link_id_to_idx = HashMap::new();
        let lines = vec!["NODE  UNKNOWN  tag1", "LINK  UNKNOWN  tag2"];
        let (nt, lt) = parse_tags(&secs(&lines), &node_id_to_idx, &link_id_to_idx).unwrap();
        assert!(nt.is_empty());
        assert!(lt.is_empty());
    }

    #[test]
    fn parse_tags_skips_short_lines() {
        let node_id_to_idx = HashMap::new();
        let link_id_to_idx = HashMap::new();
        let lines = vec!["NODE  J1"]; // only 2 fields, need 3
        let (nt, lt) = parse_tags(&secs(&lines), &node_id_to_idx, &link_id_to_idx).unwrap();
        assert!(nt.is_empty());
        assert!(lt.is_empty());
    }

    #[test]
    fn parse_tags_skips_unknown_prefix() {
        let node_id_to_idx = HashMap::new();
        let link_id_to_idx = HashMap::new();
        let lines = vec!["BOGUS  J1  tag"];
        let (nt, lt) = parse_tags(&secs(&lines), &node_id_to_idx, &link_id_to_idx).unwrap();
        assert!(nt.is_empty());
        assert!(lt.is_empty());
    }

    #[test]
    fn parse_inp_tags_section() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[TAGS]
NODE  J1    residential
NODE  R1    source
LINK  P1    main_trunk

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.node_tags.len(), 2);
        assert_eq!(network.node_tags["J1"], "residential");
        assert_eq!(network.node_tags["R1"], "source");
        assert_eq!(network.link_tags.len(), 1);
        assert_eq!(network.link_tags["P1"], "main_trunk");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // [REPORT] section
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn parse_report_defaults() {
        let report = parse_report(&[]).unwrap();
        assert_eq!(report.page_size, 0);
        assert_eq!(report.status, ReportStatus::No);
        assert!(report.summary);
        assert!(report.messages);
        assert!(!report.energy);
        assert_eq!(report.nodes, ReportSelection::None);
        assert_eq!(report.links, ReportSelection::None);
        assert!(report.file.is_none());
        assert!(report.fields.is_empty());
    }

    #[test]
    fn parse_report_page_size() {
        let lines = vec!["PAGE  55"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.page_size, 55);
    }

    #[test]
    fn parse_report_status_yes() {
        let lines = vec!["STATUS  YES"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.status, ReportStatus::Yes);
    }

    #[test]
    fn parse_report_status_full() {
        let lines = vec!["STATUS  FULL"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.status, ReportStatus::Full);
    }

    #[test]
    fn parse_report_status_no() {
        let lines = vec!["STATUS  NO"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.status, ReportStatus::No);
    }

    #[test]
    fn parse_report_summary_no() {
        let lines = vec!["SUMMARY  NO"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert!(!report.summary);
    }

    #[test]
    fn parse_report_summary_yes() {
        let lines = vec!["SUMMARY  YES"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert!(report.summary);
    }

    #[test]
    fn parse_report_messages_no() {
        let lines = vec!["MESSAGES  NO"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert!(!report.messages);
    }

    #[test]
    fn parse_report_energy_yes() {
        let lines = vec!["ENERGY  YES"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert!(report.energy);
    }

    #[test]
    fn parse_report_energy_no() {
        let lines = vec!["ENERGY  NO"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert!(!report.energy);
    }

    #[test]
    fn parse_report_nodes_all() {
        let lines = vec!["NODES  ALL"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.nodes, ReportSelection::All);
    }

    #[test]
    fn parse_report_nodes_none() {
        let lines = vec!["NODES  NONE"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.nodes, ReportSelection::None);
    }

    #[test]
    fn parse_report_nodes_specific() {
        let lines = vec!["NODES  J1  J2  J3"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(
            report.nodes,
            ReportSelection::Some(vec!["J1".to_string(), "J2".to_string(), "J3".to_string()])
        );
    }

    #[test]
    fn parse_report_nodes_accumulate_across_lines() {
        let lines = vec!["NODES  J1  J2", "NODES  J3"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(
            report.nodes,
            ReportSelection::Some(vec!["J1".to_string(), "J2".to_string(), "J3".to_string()])
        );
    }

    #[test]
    fn parse_report_links_all() {
        let lines = vec!["LINKS  ALL"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.links, ReportSelection::All);
    }

    #[test]
    fn parse_report_links_specific() {
        let lines = vec!["LINKS  P1  P2"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(
            report.links,
            ReportSelection::Some(vec!["P1".to_string(), "P2".to_string()])
        );
    }

    #[test]
    fn parse_report_file() {
        let lines = vec!["FILE  output.rpt"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.file, Some("output.rpt".to_string()));
    }

    #[test]
    fn parse_report_file_with_spaces() {
        let lines = vec!["FILE  my output file.rpt"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.file, Some("my output file.rpt".to_string()));
    }

    #[test]
    fn parse_report_field_yes_no() {
        let lines = vec!["FLOW  YES", "PRESSURE  NO"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert!(report.fields["FLOW"].enabled);
        assert!(!report.fields["PRESSURE"].enabled);
    }

    #[test]
    fn parse_report_field_precision() {
        let lines = vec!["FLOW  PRECISION  4"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.fields["FLOW"].precision, Some(4));
    }

    #[test]
    fn parse_report_field_above_below() {
        let lines = vec!["PRESSURE  ABOVE  20.0", "VELOCITY  BELOW  0.5"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert_eq!(report.fields["PRESSURE"].above, Some(20.0));
        assert_eq!(report.fields["VELOCITY"].below, Some(0.5));
    }

    #[test]
    fn parse_report_all_field_names_recognized() {
        // Ensure all EPANET-defined field names are accepted.
        let lines: Vec<String> = REPORT_FIELD_NAMES
            .iter()
            .map(|name| format!("{}  YES", name))
            .collect();
        let line_refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let report = parse_report(&secs(&line_refs)).unwrap();
        assert_eq!(report.fields.len(), REPORT_FIELD_NAMES.len());
        for name in REPORT_FIELD_NAMES {
            assert!(report.fields.contains_key(*name), "Missing field: {}", name);
            assert!(report.fields[*name].enabled);
        }
    }

    #[test]
    fn parse_report_unknown_keyword_ignored() {
        let lines = vec!["BOGUS  VALUE"];
        let report = parse_report(&secs(&lines)).unwrap();
        assert!(report.fields.is_empty());
    }

    #[test]
    fn parse_inp_report_section() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[REPORT]
PAGE  55
STATUS  FULL
SUMMARY  NO
ENERGY  YES
NODES  ALL
LINKS  P1
FLOW  PRECISION  3
PRESSURE  ABOVE  10.0

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.report.page_size, 55);
        assert_eq!(network.report.status, ReportStatus::Full);
        assert!(!network.report.summary);
        assert!(network.report.energy);
        assert_eq!(network.report.nodes, ReportSelection::All);
        assert_eq!(
            network.report.links,
            ReportSelection::Some(vec!["P1".to_string()])
        );
        assert_eq!(network.report.fields["FLOW"].precision, Some(3));
        assert_eq!(network.report.fields["PRESSURE"].above, Some(10.0));
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // [TIMES] STATISTIC
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn parse_statistic_average() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[TIMES]
STATISTIC  AVERAGE

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.options.statistic, StatisticType::Average);
    }

    #[test]
    fn parse_statistic_minimum() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[TIMES]
STATISTICS  MINIMUM

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.options.statistic, StatisticType::Minimum);
    }

    #[test]
    fn parse_statistic_maximum() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[TIMES]
STATISTIC  MAXIMUM

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.options.statistic, StatisticType::Maximum);
    }

    #[test]
    fn parse_statistic_range() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[TIMES]
STATISTIC  RANGE

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.options.statistic, StatisticType::Range);
    }

    #[test]
    fn parse_statistic_none_is_series() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[TIMES]
STATISTIC  NONE

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.options.statistic, StatisticType::Series);
    }

    #[test]
    fn parse_statistic_default_is_series() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.options.statistic, StatisticType::Series);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // [ROUGHNESS] / [LABELS] / [BACKDROP] — graceful no-op handling
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn parse_inp_roughness_section_ignored() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[ROUGHNESS]
P1    120

[OPTIONS]
Units    GPM
Headloss    H-W
";
        // Should parse without error — [ROUGHNESS] is collected but not consumed.
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.nodes.len(), 2);
    }

    #[test]
    fn parse_inp_labels_section_ignored() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[LABELS]
100  200  \"Junction J1\"

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.nodes.len(), 2);
    }

    #[test]
    fn parse_inp_backdrop_section_ignored() {
        let inp = b"\
[JUNCTIONS]
J1    0    10

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    12    100    0    Open

[BACKDROP]
DIMENSIONS  0  0  10000  10000
FILE  background.bmp

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();
        assert_eq!(network.nodes.len(), 2);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Combined integration test — all new sections in one file
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn parse_inp_all_new_sections_combined() {
        let inp = b"\
[TITLE]
Integration Test Network

[JUNCTIONS]
J1    100    10
J2    90     5

[RESERVOIRS]
R1    200

[TANKS]
T1    150    7    5    10    20    0

[PIPES]
P1    R1    J1    1000    12    100    0    Open
P2    J1    J2    500     8     100    0    Open
P3    J2    T1    300     10    100    0    Open

[COORDINATES]
J1    1000.00    2000.00
J2    1500.00    2500.00
R1    500.00     1000.00
T1    2000.00    3000.00

[VERTICES]
P2    1200.00    2200.00
P2    1400.00    2400.00

[TAGS]
NODE  J1    residential
NODE  J2    commercial
NODE  R1    source
LINK  P1    main
LINK  P2    branch

[REPORT]
STATUS  YES
SUMMARY  NO
NODES  ALL
LINKS  ALL
FLOW  PRECISION  2
PRESSURE  ABOVE  5.0

[TIMES]
Duration    24:00
STATISTIC  AVERAGE

[LABELS]
100  200  \"Label 1\"

[BACKDROP]
DIMENSIONS  0  0  5000  5000

[ROUGHNESS]
P1    110

[OPTIONS]
Units    GPM
Headloss    H-W
";
        let network = parse_inp(inp).unwrap();

        // Coordinates
        assert_eq!(network.coordinates.len(), 4);
        assert_eq!(network.coordinates["J1"], (1000.0, 2000.0));
        assert_eq!(network.coordinates["T1"], (2000.0, 3000.0));

        // Vertices
        assert_eq!(network.vertices.len(), 1);
        assert_eq!(
            network.vertices["P2"],
            vec![(1200.0, 2200.0), (1400.0, 2400.0)]
        );

        // Tags
        assert_eq!(network.node_tags["J1"], "residential");
        assert_eq!(network.node_tags["J2"], "commercial");
        assert_eq!(network.node_tags["R1"], "source");
        assert_eq!(network.link_tags["P1"], "main");
        assert_eq!(network.link_tags["P2"], "branch");

        // Report
        assert_eq!(network.report.status, ReportStatus::Yes);
        assert!(!network.report.summary);
        assert_eq!(network.report.nodes, ReportSelection::All);
        assert_eq!(network.report.links, ReportSelection::All);
        assert_eq!(network.report.fields["FLOW"].precision, Some(2));
        assert_eq!(network.report.fields["PRESSURE"].above, Some(5.0));

        // Statistic
        assert_eq!(network.options.statistic, StatisticType::Average);

        // [ROUGHNESS], [LABELS], [BACKDROP] — no error, no side effects
        assert_eq!(network.nodes.len(), 4);
        assert_eq!(network.links.len(), 3);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Syntactic robustness — separators, casing, ordering, line endings
    // ═══════════════════════════════════════════════════════════════════════════

    /// A minimal valid network in SI (CMS) units so that most internal values
    /// equal their user-facing values (all length/flow factors are 1.0).
    const MINIMAL_CMS: &str = "\
[JUNCTIONS]
J1    0    0.5

[RESERVOIRS]
R1    100

[PIPES]
P1    R1    J1    1000    300    100    0    Open

[OPTIONS]
Units    CMS
Headloss    H-W
";

    #[test]
    fn crlf_line_endings_parse_identically() {
        let unix = MINIMAL_CMS.as_bytes().to_vec();
        let dos = MINIMAL_CMS.replace('\n', "\r\n").into_bytes();

        let net_unix = parse_inp(&unix).expect("LF input parses");
        let net_dos = parse_inp(&dos).expect("CRLF input parses");

        assert_eq!(net_unix.nodes.len(), net_dos.nodes.len());
        assert_eq!(net_unix.links.len(), net_dos.links.len());
        assert_eq!(
            net_unix.nodes[0].base.elevation,
            net_dos.nodes[0].base.elevation
        );
    }

    #[test]
    fn crlf_error_line_numbers_match_lf_input() {
        // The same malformed junction line must be reported at the same
        // 1-based line number regardless of the line-ending convention.
        let bad = "[JUNCTIONS]\nJ1    zero    10\n";
        let err_lf = parse_inp(bad.as_bytes()).expect_err("bad elev");
        let err_crlf =
            parse_inp(bad.replace('\n', "\r\n").as_bytes()).expect_err("bad elev (CRLF)");
        let (sec_lf, line_lf, _) = unwrap_at_line(err_lf);
        let (sec_crlf, line_crlf, _) = unwrap_at_line(err_crlf);
        assert_eq!((sec_lf.as_str(), line_lf), ("JUNCTIONS", 2));
        assert_eq!((sec_crlf.as_str(), line_crlf), ("JUNCTIONS", 2));
    }

    #[test]
    fn tab_separated_fields_parse() {
        let inp = "[JUNCTIONS]\nJ1\t0\t0.25\n\n[RESERVOIRS]\nR1\t100\n\n\
                   [PIPES]\nP1\tR1\tJ1\t1000\t300\t100\t0\tOpen\n\n\
                   [OPTIONS]\nUnits\tCMS\nHeadloss\tH-W\n";
        let network = parse_inp(inp.as_bytes()).expect("tab-separated input parses");
        assert_eq!(network.nodes.len(), 2);
        assert_eq!(network.links.len(), 1);
    }

    #[test]
    fn mixed_case_section_headers_and_keywords_parse() {
        let inp = "[Junctions]\nJ1    0    0.5\n\n[reservoirs]\nR1    100\n\n\
                   [PiPeS]\nP1    R1    J1    1000    300    100    0    open\n\n\
                   [options]\nunits    cms\nheadloss    h-w\n";
        let network = parse_inp(inp.as_bytes()).expect("mixed-case input parses");
        assert_eq!(network.nodes.len(), 2);
        assert_eq!(network.options.flow_units, FlowUnits::Cms);
        assert_eq!(
            network.options.head_loss_formula,
            HeadLossFormula::HazenWilliams
        );
    }

    #[test]
    fn indented_section_headers_and_data_lines_parse() {
        let inp = "   [JUNCTIONS]\n   J1    0    0.5   \n\n\t[RESERVOIRS]\n\tR1    100\n\n\
                   [PIPES]\n  P1    R1    J1    1000    300    100    0    Open  \n\n\
                   [OPTIONS]\n  Units    CMS\n  Headloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).expect("indented input parses");
        assert_eq!(network.nodes.len(), 2);
        assert_eq!(network.links.len(), 1);
    }

    #[test]
    fn duplicated_section_headers_merge_contents() {
        // EPANET files sometimes repeat a section; lines accumulate.
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [JUNCTIONS]\nJ2    0    0.25\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [PIPES]\nP2    J1    J2    500    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).expect("duplicated sections parse");
        assert_eq!(network.nodes.len(), 3);
        assert_eq!(network.links.len(), 2);
    }

    // ── Recognition (spec §4.1.3) ────────────────────────────────────────────

    #[test]
    fn recognizes_an_epanet_model_definitely() {
        // [PIPES] is EPANET-exclusive, so this is positive identification
        // rather than "INP-shaped and not obviously SWMM".
        let inp = "[JUNCTIONS]\nJ1 100\n\n[PIPES]\nP1 J1 J2 100 300 100 0 Open\n";
        assert_eq!(
            crate::dialect::recognize(inp.as_bytes()),
            Recognition::Definite
        );
    }

    #[test]
    fn declines_a_swmm_model() {
        let inp = "[JUNCTIONS]\nJ1 100 3\n\n[SUBCATCHMENTS]\nS1 RG1 J1 10 50 500 0.5 0\n";
        let verdict = crate::dialect::recognize(inp.as_bytes());
        assert!(!verdict.claims());
        // The optional reason (§2.5) is what lets an application report
        // something better than a bare refusal.
        let Recognition::No { reason: Some(why) } = verdict else {
            panic!("a foreign dialect must name what it thinks the file is");
        };
        assert!(why.contains("SWMM"), "{why}");
        assert!(why.contains("SUBCATCHMENTS"), "{why}");
    }

    #[test]
    fn a_foreign_marker_outranks_a_shared_section() {
        // [PUMPS] exists in both formats, so it must not be read as evidence
        // for us when a SWMM-exclusive section is also present.
        let inp = "[PUMPS]\nP1 A B\n\n[CONDUITS]\nC1 J1 J2 400 0.01\n";
        assert!(!crate::dialect::recognize(inp.as_bytes()).claims());
    }

    #[test]
    fn shared_sections_alone_are_only_plausible() {
        // Every section here is declared by SWMM too, so nothing in the file
        // distinguishes the two formats. Guessing would be the silent-default
        // failure §2.5.1 exists to prevent.
        let inp = "[TITLE]\nA network\n\n[JUNCTIONS]\nJ1 100\n\n[COORDINATES]\nJ1 0 0\n";
        assert_eq!(
            crate::dialect::recognize(inp.as_bytes()),
            Recognition::Plausible
        );
    }

    #[test]
    fn declines_bytes_that_are_not_inp_shaped() {
        assert_eq!(
            crate::dialect::recognize(b"PK\x03\x04binary"),
            Recognition::no()
        );
        assert_eq!(crate::dialect::recognize(b""), Recognition::no());
    }

    #[test]
    fn recognition_is_looser_than_it_looks_parsing_still_accepts_plausible() {
        // Spec §4.1.3: recognition is stricter than parsing. A `plausible`
        // file must still parse when this engine is told to read it —
        // otherwise the explicit --engine escape hatch would not work.
        let inp = "[TITLE]\nA network\n\n[JUNCTIONS]\nJ1 100\n";
        assert_eq!(
            crate::dialect::recognize(inp.as_bytes()),
            Recognition::Plausible
        );
        assert!(parse_inp_tolerant(inp.as_bytes()).is_ok());
    }

    #[test]
    fn no_section_is_claimed_by_both_lists() {
        // A section in both lists would make recognition order-dependent and
        // the verdict meaningless.
        for e in EPANET_ONLY_SECTIONS {
            assert!(
                !SWMM_ONLY_SECTIONS.contains(e),
                "section {e:?} is claimed as exclusive by both formats"
            );
        }
    }

    #[test]
    fn sections_in_unusual_order_parse() {
        // Links physically before the nodes they reference; OPTIONS first.
        let inp = "[OPTIONS]\nUnits    CMS\nHeadloss    H-W\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n";
        let network = parse_inp(inp.as_bytes()).expect("out-of-order sections parse");
        assert_eq!(network.nodes.len(), 2);
        assert_eq!(network.links.len(), 1);
    }

    #[test]
    fn blank_sections_are_ok() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [TANKS]\n\n[PUMPS]\n\n[VALVES]\n\n[DEMANDS]\n\n[STATUS]\n\n\
                   [PATTERNS]\n\n[CURVES]\n\n[CONTROLS]\n\n[RULES]\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).expect("blank sections parse");
        assert_eq!(network.nodes.len(), 2);
        assert!(network.controls.is_empty());
        assert!(network.rules.is_empty());
    }

    #[test]
    fn content_after_end_marker_is_ignored() {
        let inp = format!("{MINIMAL_CMS}\n[END]\nthis is not INP data ]][[\nJ9 xx yy\n");
        let network = parse_inp(inp.as_bytes()).expect("content after [END] ignored");
        assert_eq!(network.nodes.len(), 2);
    }

    #[test]
    fn ids_with_special_characters_parse() {
        let inp = "[JUNCTIONS]\nJ-1.a_b/2    0    0.5\n\n[RESERVOIRS]\nR&1    100\n\n\
                   [PIPES]\nP#1@x    R&1    J-1.a_b/2    1000    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).expect("special-char IDs parse");
        assert!(network.nodes.iter().any(|n| n.base.id == "J-1.a_b/2"));
        assert!(network.nodes.iter().any(|n| n.base.id == "R&1"));
        assert!(network.links.iter().any(|l| l.base.id == "P#1@x"));
    }

    #[test]
    fn very_long_pattern_line_parses() {
        let factors: Vec<String> = (0..120).map(|i| format!("{}.5", i % 3)).collect();
        let inp = format!(
            "[JUNCTIONS]\nJ1    0    0.5    PAT1\n\n[RESERVOIRS]\nR1    100\n\n\
             [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
             [PATTERNS]\nPAT1    {}\n\n[OPTIONS]\nUnits    CMS\nHeadloss    H-W\n",
            factors.join("    ")
        );
        let network = parse_inp(inp.as_bytes()).expect("long pattern line parses");
        let pat = network
            .patterns
            .iter()
            .find(|p| p.id == "PAT1")
            .expect("PAT1 present");
        assert_eq!(pat.factors.len(), 120);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Section semantics — [DEMANDS], [SOURCES], [QUALITY], valves, tanks, pumps
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn first_demands_entry_replaces_junction_demand_then_appends() {
        // EPANET semantics: the first [DEMANDS] entry for a junction REPLACES
        // the [JUNCTIONS] demand; subsequent entries append.
        let inp = "[JUNCTIONS]\nJ1    0    10\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [DEMANDS]\nJ1    5\nJ1    3\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let junction = network
            .nodes
            .iter()
            .find_map(|n| match &n.kind {
                NodeKind::Junction(j) if n.base.id == "J1" => Some(j),
                _ => None,
            })
            .expect("J1 exists");
        assert_eq!(junction.demands.len(), 2, "replace-then-append semantics");
        assert!((junction.demands[0].base_demand - 5.0).abs() < 1e-12);
        assert!((junction.demands[1].base_demand - 3.0).abs() < 1e-12);
    }

    #[test]
    fn demand_category_name_is_captured() {
        let inp = "[JUNCTIONS]\nJ1    0    10\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [PATTERNS]\nPAT1    1.0    0.5\n\n\
                   [DEMANDS]\nJ1    5    PAT1    Domestic use\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let junction = network
            .nodes
            .iter()
            .find_map(|n| match &n.kind {
                NodeKind::Junction(j) if n.base.id == "J1" => Some(j),
                _ => None,
            })
            .expect("J1 exists");
        assert_eq!(junction.demands.len(), 1);
        assert_eq!(junction.demands[0].pattern.as_deref(), Some("PAT1"));
        assert_eq!(junction.demands[0].name.as_deref(), Some("Domestic use"));
    }

    #[test]
    fn source_type_omitted_defaults_to_concentration() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [SOURCES]\nR1    2.5\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\nQuality    Chlorine mg/L\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let src = network
            .nodes
            .iter()
            .find(|n| n.base.id == "R1")
            .and_then(|n| n.source.as_ref())
            .expect("R1 has a source");
        assert_eq!(src.kind, SourceType::Concentration);
        assert!((src.base_value - 2.5).abs() < 1e-12);
        assert!(src.pattern.is_none());
    }

    #[test]
    fn source_unknown_type_is_a_parse_error() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [SOURCES]\nR1    BOGUS    2.5\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("unknown source type rejected");
        let (section, _line, inner) = unwrap_at_line(err);
        assert_eq!(section, "SOURCES");
        assert!(
            inner.to_string().contains("unknown source type"),
            "got: {inner}"
        );
    }

    #[test]
    fn quality_numeric_range_assigns_nodes_in_range() {
        let inp = "[JUNCTIONS]\n1    0    0.5\n2    0    0.25\n\n[RESERVOIRS]\n7    100\n\n\
                   [PIPES]\nP1    7    1    1000    300    100    0    Open\n\
                   P2    1    2    500    300    100    0    Open\n\n\
                   [QUALITY]\n1    2    0.8\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\nQuality    Chlorine mg/L\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let quality_of = |id: &str| {
            network
                .nodes
                .iter()
                .find(|n| n.base.id == id)
                .map(|n| n.base.initial_quality)
                .unwrap()
        };
        assert_eq!(quality_of("1"), 0.8);
        assert_eq!(quality_of("2"), 0.8);
        assert_eq!(quality_of("7"), 0.0, "node outside the range is untouched");
    }

    #[test]
    fn quality_lexicographic_range_assigns_nodes_in_range() {
        let inp = "[JUNCTIONS]\nNA    0    0.5\nNB    0    0.25\n\n[RESERVOIRS]\nNZ    100\n\n\
                   [PIPES]\nP1    NZ    NA    1000    300    100    0    Open\n\
                   P2    NA    NB    500    300    100    0    Open\n\n\
                   [QUALITY]\nNA    NB    0.6\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\nQuality    Chlorine mg/L\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let quality_of = |id: &str| {
            network
                .nodes
                .iter()
                .find(|n| n.base.id == id)
                .map(|n| n.base.initial_quality)
                .unwrap()
        };
        assert_eq!(quality_of("NA"), 0.6);
        assert_eq!(quality_of("NB"), 0.6);
        assert_eq!(quality_of("NZ"), 0.0);
    }

    #[test]
    fn gpv_setting_field_is_a_curve_id() {
        let inp = "[JUNCTIONS]\nJ1    0    0\nJ2    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    300    300    100    0    Open\n\
                   P2    J2    R1    300    300    100    0    Open\n\n\
                   [VALVES]\nV1    J1    J2    300    GPV    HC1    0\n\n\
                   [CURVES]\nHC1    0    0\nHC1    0.5    5\nHC1    1.0    5\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let (base, valve) = network
            .links
            .iter()
            .find_map(|l| match &l.kind {
                LinkKind::Valve(v) if l.base.id == "V1" => Some((&l.base, v)),
                _ => None,
            })
            .expect("V1 exists");
        assert_eq!(valve.valve_type, ValveType::Gpv);
        assert_eq!(valve.curve.as_deref(), Some("HC1"));
        assert_eq!(base.initial_status, LinkStatus::Active);
        let curve = network.curves.iter().find(|c| c.id == "HC1").unwrap();
        assert_eq!(curve.kind, CurveKind::GpvHeadloss);
    }

    #[test]
    fn pcv_eighth_field_is_a_loss_ratio_curve_id() {
        let inp = "[JUNCTIONS]\nJ1    0    0.2\nJ2    0    0.2\n\n\
                   [RESERVOIRS]\nR1    200\nR2    50\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\
                   P2    J2    R2    1000    300    100    0    Open\n\n\
                   [VALVES]\nV1    J1    J2    300    PCV    50    5    LC1\n\n\
                   [CURVES]\nLC1    0    0\nLC1    50    40\nLC1    100    100\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let (base, valve) = network
            .links
            .iter()
            .find_map(|l| match &l.kind {
                LinkKind::Valve(v) if l.base.id == "V1" => Some((&l.base, v)),
                _ => None,
            })
            .expect("V1 exists");
        assert_eq!(valve.valve_type, ValveType::Pcv);
        assert_eq!(valve.curve.as_deref(), Some("LC1"));
        assert_eq!(base.initial_setting, Some(50.0), "percent-open setting");
        let curve = network.curves.iter().find(|c| c.id == "LC1").unwrap();
        assert_eq!(curve.kind, CurveKind::PcvLossRatio);
    }

    #[test]
    fn pipe_seven_field_form_status_keyword_or_minor_loss() {
        // With exactly 7 fields, field 7 may be a status keyword (CV/OPEN/
        // CLOSED) or a numeric minor-loss value.
        let inp = "[JUNCTIONS]\nJ1    0    0.2\nJ2    0    0.2\nJ3    0    0.1\n\n\
                   [RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\n\
                   PCV1    R1    J1    1000    300    100    CV\n\
                   PCLS    J1    J2    1000    300    100    Closed\n\
                   PNUM    J2    J3    1000    300    100    2.5\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let pipe = |id: &str| {
            network
                .links
                .iter()
                .find_map(|l| match &l.kind {
                    LinkKind::Pipe(p) if l.base.id == id => Some((&l.base, p)),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{id} exists"))
        };
        let (cv_base, cv) = pipe("PCV1");
        assert!(cv.check_valve);
        assert_eq!(cv_base.initial_status, LinkStatus::Open);
        assert_eq!(cv.minor_loss, 0.0);

        let (cls_base, cls) = pipe("PCLS");
        assert!(!cls.check_valve);
        assert_eq!(cls_base.initial_status, LinkStatus::Closed);
        assert_eq!(cls.minor_loss, 0.0);

        let (num_base, num) = pipe("PNUM");
        assert!(!num.check_valve);
        assert_eq!(num_base.initial_status, LinkStatus::Open);
        assert!(num.minor_loss > 0.0, "numeric field is a minor loss");
    }

    #[test]
    fn tank_star_volume_curve_placeholder_means_no_curve() {
        let inp = "[RESERVOIRS]\nR1    200\n\n\
                   [TANKS]\nT1    50    5    0    10    20    0    *    YES\n\n\
                   [PIPES]\nP1    R1    T1    500    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let tank = network
            .nodes
            .iter()
            .find_map(|n| match &n.kind {
                NodeKind::Tank(t) if n.base.id == "T1" => Some(t),
                _ => None,
            })
            .expect("T1 exists");
        assert!(tank.volume_curve.is_none(), "'*' is an empty placeholder");
        assert!(tank.overflow, "9th field YES enables overflow");
    }

    #[test]
    fn pump_head_speed_and_pattern_keywords_combine() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    10\n\n\
                   [PUMPS]\nPU1    R1    J1    HEAD    C1    SPEED    0.8    PATTERN    SPAT\n\n\
                   [PATTERNS]\nSPAT    1.0    0.5    0.0\n\n\
                   [CURVES]\nC1    0    30\nC1    0.5    20\nC1    1.0    5\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let (base, pump) = network
            .links
            .iter()
            .find_map(|l| match &l.kind {
                LinkKind::Pump(p) if l.base.id == "PU1" => Some((&l.base, p)),
                _ => None,
            })
            .expect("PU1 exists");
        assert_eq!(pump.head_curve.as_deref(), Some("C1"));
        assert_eq!(pump.speed_pattern.as_deref(), Some("SPAT"));
        assert_eq!(base.initial_setting, Some(0.8));
        assert_eq!(pump.curve_type, PumpCurveType::PowerFunction);
    }

    #[test]
    fn single_point_pump_curve_expands_to_three_points() {
        // EPANET expands (Q1, H1) to (0, 1.33334·H1), (Q1, H1), (2·Q1, 0).
        let inp = "[JUNCTIONS]\nJ1    0    0.3\n\n[RESERVOIRS]\nR1    10\n\n\
                   [PUMPS]\nPU1    R1    J1    HEAD    C1\n\n\
                   [CURVES]\nC1    0.5    20\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let curve = network.curves.iter().find(|c| c.id == "C1").unwrap();
        assert_eq!(curve.points.len(), 3);
        assert!((curve.points[0].x - 0.0).abs() < 1e-12);
        assert!((curve.points[0].y - PUMP_SHUTOFF_HEAD_FACTOR * 20.0).abs() < 1e-9);
        assert!((curve.points[1].x - 0.5).abs() < 1e-12);
        assert!((curve.points[1].y - 20.0).abs() < 1e-12);
        assert!((curve.points[2].x - 1.0).abs() < 1e-12);
        assert!((curve.points[2].y - 0.0).abs() < 1e-12);
    }

    #[test]
    fn status_section_sets_pump_speed_and_valve_status() {
        let inp = "[JUNCTIONS]\nJ1    0    0.2\nJ2    0    0.2\n\n\
                   [RESERVOIRS]\nR1    10\nR2    50\n\n\
                   [PUMPS]\nPU1    R1    J1    HEAD    C1\n\n\
                   [VALVES]\nV1    J1    J2    300    TCV    4    0\n\n\
                   [PIPES]\nP2    J2    R2    500    300    100    0    Open\n\n\
                   [CURVES]\nC1    0    60\nC1    0.5    40\nC1    1.0    10\n\n\
                   [STATUS]\nPU1    0.5\nV1    CLOSED\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let network = parse_inp(inp.as_bytes()).unwrap();
        let link = |id: &str| {
            network
                .links
                .iter()
                .find(|l| l.base.id == id)
                .unwrap_or_else(|| panic!("{id} exists"))
        };
        assert_eq!(link("PU1").base.initial_setting, Some(0.5));
        assert_eq!(link("V1").base.initial_status, LinkStatus::Closed);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // [OPTIONS] / [TIMES] matrix
    // ═══════════════════════════════════════════════════════════════════════════

    /// Minimal CMS-units network with extra [OPTIONS] lines, so option values
    /// that pass through unit conversion keep their user-facing magnitudes.
    fn minimal_cms_with_options(options: &str) -> Vec<u8> {
        format!(
            "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
             [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
             [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n{options}\n"
        )
        .into_bytes()
    }

    /// Same, but with a tank, a pump, and a [RULES] section.
    fn minimal_cms_with_rules(rules: &str) -> Vec<u8> {
        format!(
            "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
             [TANKS]\nT1    40    50    10    120    50    0\n\n\
             [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\
             P2    J1    T1    1000    300    100    0    Open\n\n\
             [PUMPS]\nPU1    R1    J1    HEAD    PC1\n\n\
             [CURVES]\nPC1    100    60\n\n\
             [RULES]\n{rules}\n\
             [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n"
        )
        .into_bytes()
    }

    /// Same, but with extra [TIMES] lines.
    fn minimal_cms_with_times(times: &str) -> Vec<u8> {
        format!(
            "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
             [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
             [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n\n[TIMES]\n{times}\n"
        )
        .into_bytes()
    }

    #[test]
    fn multi_action_then_lines_are_actions_not_premises() {
        // §2.8.2: an AND line after THEN continues the actions. Misread
        // as a premise, "open A and B" becomes "open A only if B is
        // already open" — micropolis's pump schedule deadlocked closed
        // for ten days exactly this way.
        let inp = minimal_cms_with_rules(
            "RULE 1\nIF SYSTEM CLOCKTIME >= 6 AM\nAND TANK T1 LEVEL BELOW 97\nTHEN PUMP PU1 STATUS IS OPEN\nAND PIPE P1 STATUS IS CLOSED\nELSE PUMP PU1 STATUS IS CLOSED\nAND PIPE P1 STATUS IS OPEN\n",
        );
        let net = parse_inp(&inp).unwrap();
        assert_eq!(net.rules.len(), 1);
        let r = &net.rules[0];
        assert_eq!(r.premises.len(), 2, "premises: {:?}", r.premises);
        assert_eq!(r.then_actions.len(), 2, "then: {:?}", r.then_actions);
        assert_eq!(r.else_actions.len(), 2, "else: {:?}", r.else_actions);
    }

    #[test]
    fn or_cannot_join_actions() {
        // §2.8.2: OR is a premise connective only, as it is for EPANET.
        let inp = minimal_cms_with_rules(
            "RULE 1\nIF SYSTEM CLOCKTIME >= 6 AM\nTHEN PUMP PU1 STATUS IS OPEN\nOR PIPE P1 STATUS IS CLOSED\n",
        );
        assert!(parse_inp(&inp).is_err());
    }

    #[test]
    fn unbalanced_stop_and_continue_forms() {
        let net = parse_inp(&minimal_cms_with_options("Unbalanced    STOP")).unwrap();
        assert_eq!(net.options.extra_iter, -1);

        let net = parse_inp(&minimal_cms_with_options("Unbalanced    CONTINUE    5")).unwrap();
        assert_eq!(net.options.extra_iter, 5);

        let net = parse_inp(&minimal_cms_with_options("Unbalanced    CONTINUE")).unwrap();
        assert_eq!(net.options.extra_iter, 0);
    }

    #[test]
    fn htol_and_qtol_are_stored_in_internal_units() {
        // CMS: elevation and flow factors are 1.0, so values pass through.
        let net = parse_inp(&minimal_cms_with_options("HTOL    0.005\nQTOL    0.002")).unwrap();
        assert!((net.options.head_tol - 0.005).abs() < 1e-12);
        assert!((net.options.flow_change_tol - 0.002).abs() < 1e-12);
    }

    #[test]
    fn solver_tuning_options_parse() {
        let net = parse_inp(&minimal_cms_with_options(
            "RQTOL    1e-5\nDAMPLIMIT    0.01\nFLOWCHANGE    0.001\nHEADERROR    0.002\nAccuracy    0.005",
        ))
        .unwrap();
        assert!((net.options.rq_tol - 1e-5).abs() < 1e-18);
        assert!((net.options.damp_limit - 0.01).abs() < 1e-12);
        assert!((net.options.flow_change_limit - 0.001).abs() < 1e-12);
        assert!((net.options.head_error_limit - 0.002).abs() < 1e-12);
        assert!((net.options.flow_tol - 0.005).abs() < 1e-12);
    }

    #[test]
    fn tolerance_option_sets_quality_tolerance() {
        let net = parse_inp(&minimal_cms_with_options("Tolerance    0.05")).unwrap();
        assert!((net.options.quality_tolerance - 0.05).abs() < 1e-12);
    }

    #[test]
    fn backflow_allowed_yes_no_and_invalid() {
        let net = parse_inp(&minimal_cms_with_options("Backflow Allowed    YES")).unwrap();
        assert!(net.options.emitter_backflow);

        let net = parse_inp(&minimal_cms_with_options("Backflow Allowed    NO")).unwrap();
        assert!(!net.options.emitter_backflow);

        let err = parse_inp(&minimal_cms_with_options("Backflow Allowed    MAYBE"))
            .expect_err("invalid BACKFLOW ALLOWED value rejected");
        assert!(err.to_string().contains("BACKFLOW ALLOWED"), "got: {err}");
    }

    #[test]
    fn demand_multiplier_and_specific_gravity_options_parse() {
        let net = parse_inp(&minimal_cms_with_options(
            "Demand Multiplier    1.5\nSpecific Gravity    0.9",
        ))
        .unwrap();
        assert!((net.options.demand_multiplier - 1.5).abs() < 1e-12);
        assert!((net.options.specific_gravity - 0.9).abs() < 1e-12);
    }

    #[test]
    fn emitter_exponent_option_applies_to_all_junctions() {
        let net = parse_inp(&minimal_cms_with_options("Emitter Exponent    0.75")).unwrap();
        for node in &net.nodes {
            if let NodeKind::Junction(ref j) = node.kind {
                assert!((j.emitter_exp - 0.75).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn default_pattern_option_and_implicit_pattern_one() {
        // With an explicit PATTERN option referencing a defined pattern, no
        // implicit pattern "1" is created.
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [PATTERNS]\nPAT1    1.0    0.5\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\nPattern    PAT1\n";
        let net = parse_inp(inp.as_bytes()).unwrap();
        assert_eq!(net.options.default_pattern.as_deref(), Some("PAT1"));
        assert!(!net.patterns.iter().any(|p| p.id == "1"));

        // Without a PATTERN option, EPANET defaults to pattern "1" and
        // implicitly creates an all-1.0 pattern of that name.
        let net = parse_inp(MINIMAL_CMS.as_bytes()).unwrap();
        assert_eq!(net.options.default_pattern.as_deref(), Some("1"));
        let implicit = net.patterns.iter().find(|p| p.id == "1").unwrap();
        assert_eq!(implicit.factors, vec![1.0]);
    }

    #[test]
    fn unknown_option_keyword_is_ignored() {
        // Deliberate deviation (spec.md §4.3): unknown [OPTIONS] keywords are
        // skipped for forward compatibility.
        let net = parse_inp(&minimal_cms_with_options(
            "FROBNICATE    42\nMAP    city.map",
        ))
        .unwrap();
        assert_eq!(net.nodes.len(), 2);
    }

    #[test]
    fn times_plain_numbers_and_unit_suffixes() {
        let net = parse_inp(&minimal_cms_with_times(
            "Duration    30    MINUTES\nHydraulic Timestep    600    SECONDS",
        ))
        .unwrap();
        assert_eq!(net.options.duration, 1800.0);
        assert_eq!(net.options.hyd_step, 600.0);

        // A bare number is hours.
        let net = parse_inp(&minimal_cms_with_times("Duration    2")).unwrap();
        assert_eq!(net.options.duration, 7200.0);

        let net = parse_inp(&minimal_cms_with_times("Duration    1    DAYS")).unwrap();
        assert_eq!(net.options.duration, 86400.0);
    }

    #[test]
    fn times_hms_form_parses_seconds() {
        let net = parse_inp(&minimal_cms_with_times("Duration    1:30:30")).unwrap();
        assert_eq!(net.options.duration, 5430.0);
    }

    #[test]
    fn times_start_clocktime_am_pm() {
        let net = parse_inp(&minimal_cms_with_times("Start Clocktime    2:30 PM")).unwrap();
        assert_eq!(net.options.start_clocktime, 14.5 * 3600.0);

        let net = parse_inp(&minimal_cms_with_times("Start Clocktime    12 AM")).unwrap();
        assert_eq!(net.options.start_clocktime, 0.0);

        let net = parse_inp(&minimal_cms_with_times("Start Clocktime    12 PM")).unwrap();
        assert_eq!(net.options.start_clocktime, 12.0 * 3600.0);
    }

    /// A [RULES] CLOCKTIME premise written with an AM/PM suffix must apply the
    /// 12-hour adjustment. Regression: the suffix was silently dropped and the
    /// value routed through the suffix-unaware time parser, so `8 PM` parsed as
    /// 08:00 (28800 s) instead of 20:00 (72000 s).
    fn minimal_cms_with_rule(rule_body: &str) -> Vec<u8> {
        format!(
            "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
             [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
             [RULES]\nRULE 1\n{rule_body}\nTHEN LINK P1 STATUS IS CLOSED\n\n\
             [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n"
        )
        .into_bytes()
    }

    #[test]
    fn rule_premise_clocktime_am_pm() {
        let net = parse_inp(&minimal_cms_with_rule("IF SYSTEM CLOCKTIME >= 8 PM")).unwrap();
        assert_eq!(net.rules.len(), 1);
        assert_eq!(net.rules[0].premises[0].value, 20.0 * 3600.0);

        let net = parse_inp(&minimal_cms_with_rule("IF SYSTEM CLOCKTIME >= 8 AM")).unwrap();
        assert_eq!(net.rules[0].premises[0].value, 8.0 * 3600.0);

        // 24-hour and H:MM forms are unaffected by the fix.
        let net = parse_inp(&minimal_cms_with_rule("IF SYSTEM CLOCKTIME >= 20:00")).unwrap();
        assert_eq!(net.rules[0].premises[0].value, 20.0 * 3600.0);

        let net = parse_inp(&minimal_cms_with_rule("IF SYSTEM CLOCKTIME >= 2:30 PM")).unwrap();
        assert_eq!(net.rules[0].premises[0].value, 14.5 * 3600.0);
    }

    #[test]
    fn times_pattern_and_report_start_parse() {
        let net = parse_inp(&minimal_cms_with_times(
            "Duration    24:00\nPattern Start    2:00\nReport Start    1:00\nRule Timestep    0:05",
        ))
        .unwrap();
        assert_eq!(net.options.pattern_start, 7200.0);
        assert_eq!(net.options.report_start, 3600.0);
        assert_eq!(net.options.rule_timestep, 300.0);
    }

    #[test]
    fn hydraulic_step_is_capped_to_pattern_and_report_steps() {
        // Mirrors EPANET adjustdata(): Hstep = min(Hstep, Pstep, Rstep).
        let net = parse_inp(&minimal_cms_with_times(
            "Duration    24:00\nHydraulic Timestep    2:00\nPattern Timestep    1:00\nReport Timestep    1:00",
        ))
        .unwrap();
        assert_eq!(net.options.hyd_step, 3600.0);
    }

    #[test]
    fn quality_and_rule_timesteps_default_to_tenth_of_hydraulic_step() {
        let net = parse_inp(&minimal_cms_with_times(
            "Duration    24:00\nHydraulic Timestep    1:00\nPattern Timestep    1:00\nReport Timestep    1:00",
        ))
        .unwrap();
        assert_eq!(net.options.qual_step, 360.0);
        assert_eq!(net.options.rule_timestep, 360.0);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Error paths — undefined references, malformed values, validation failures
    // ═══════════════════════════════════════════════════════════════════════════

    #[test]
    fn pipe_referencing_unknown_node_is_a_parse_error() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    NOPE    1000    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("unknown node ref rejected");
        let (section, _line, inner) = unwrap_at_line(err);
        assert_eq!(section, "PIPES");
        assert!(
            inner.to_string().contains("unknown node ID 'NOPE'"),
            "got: {inner}"
        );
    }

    #[test]
    fn status_referencing_unknown_link_is_a_parse_error() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [STATUS]\nNOPE    CLOSED\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("unknown link ref rejected");
        let (section, _line, inner) = unwrap_at_line(err);
        assert_eq!(section, "STATUS");
        assert!(
            inner.to_string().contains("unknown link ID 'NOPE'"),
            "got: {inner}"
        );
    }

    #[test]
    fn demands_referencing_unknown_junction_is_a_parse_error() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [DEMANDS]\nNOPE    5\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("unknown junction ref rejected");
        let (section, _line, inner) = unwrap_at_line(err);
        assert_eq!(section, "DEMANDS");
        assert!(
            inner.to_string().contains("unknown node ID 'NOPE'"),
            "got: {inner}"
        );
    }

    #[test]
    fn junction_elevation_not_numeric_is_a_parse_error() {
        let inp = "[JUNCTIONS]\nJ1    zero    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("non-numeric elevation rejected");
        let (section, line, inner) = unwrap_at_line(err);
        assert_eq!(section, "JUNCTIONS");
        assert_eq!(line, 2);
        let msg = inner.to_string();
        assert!(
            msg.contains("JUNCTIONS.Elev") && msg.contains("'zero'"),
            "got: {msg}"
        );
    }

    #[test]
    fn unknown_valve_type_is_a_parse_error() {
        let inp = "[JUNCTIONS]\nJ1    0    0.2\nJ2    0    0.2\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [VALVES]\nV1    J1    J2    300    XYZ    50    0\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("unknown valve type rejected");
        let (section, _line, inner) = unwrap_at_line(err);
        assert_eq!(section, "VALVES");
        assert!(
            inner.to_string().contains("unknown valve type 'XYZ'"),
            "got: {inner}"
        );
    }

    #[test]
    fn unknown_flow_units_is_a_parse_error() {
        let err = parse_inp(&minimal_net_with_options("Units    FURLONGS"))
            .expect_err("unknown units rejected");
        assert!(
            err.to_string().contains("unknown flow unit 'FURLONGS'"),
            "got: {err}"
        );
    }

    #[test]
    fn unknown_headloss_formula_is_a_parse_error() {
        let err = parse_inp(&minimal_net_with_options("Headloss    X-Y"))
            .expect_err("unknown headloss formula rejected");
        assert!(
            err.to_string().contains("unknown formula 'X-Y'"),
            "got: {err}"
        );
    }

    #[test]
    fn junction_only_network_fails_validation_with_no_reservoir() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5\nJ2    0    0.25\n\n\
                   [PIPES]\nP1    J1    J2    1000    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("no fixed-grade node rejected");
        match err {
            ParseError::NotSimulable(errors) => {
                assert!(
                    errors
                        .iter()
                        .any(|e| matches!(e, crate::engine_api::ValidationError::NoReservoir)),
                    "expected NoReservoir, got: {errors:?}"
                );
            }
            other => panic!("expected NotSimulable, got: {other}"),
        }
    }

    #[test]
    fn self_loop_pipe_fails_validation() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\
                   P2    J1    J1    500    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("self-loop rejected");
        match err {
            ParseError::NotSimulable(errors) => {
                assert!(
                    errors.iter().any(|e| matches!(
                        e,
                        crate::engine_api::ValidationError::LinkSelfLoop { .. }
                    )),
                    "expected LinkSelfLoop, got: {errors:?}"
                );
            }
            other => panic!("expected NotSimulable, got: {other}"),
        }
    }

    #[test]
    fn undefined_demand_pattern_fails_validation() {
        let inp = "[JUNCTIONS]\nJ1    0    0.5    PAT9\n\n[RESERVOIRS]\nR1    100\n\n\
                   [PIPES]\nP1    R1    J1    1000    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("undefined pattern rejected");
        match err {
            ParseError::NotSimulable(errors) => {
                assert!(
                    errors.iter().any(|e| matches!(
                        e,
                        crate::engine_api::ValidationError::UnknownPatternRef { pattern_id, .. }
                            if pattern_id == "PAT9"
                    )),
                    "expected UnknownPatternRef for PAT9, got: {errors:?}"
                );
            }
            other => panic!("expected NotSimulable, got: {other}"),
        }
    }

    #[test]
    fn undefined_tank_volume_curve_fails_validation() {
        let inp = "[RESERVOIRS]\nR1    200\n\n\
                   [TANKS]\nT1    50    5    0    10    20    0    VC9\n\n\
                   [PIPES]\nP1    R1    T1    500    300    100    0    Open\n\n\
                   [OPTIONS]\nUnits    CMS\nHeadloss    H-W\n";
        let err = parse_inp(inp.as_bytes()).expect_err("undefined volume curve rejected");
        match err {
            ParseError::NotSimulable(errors) => {
                assert!(
                    errors.iter().any(|e| matches!(
                        e,
                        crate::engine_api::ValidationError::UnknownCurveRef { curve_id, .. }
                            if curve_id == "VC9"
                    )),
                    "expected UnknownCurveRef for VC9, got: {errors:?}"
                );
            }
            other => panic!("expected NotSimulable, got: {other}"),
        }
    }
}

#[cfg(test)]
mod expansion_tests {
    /// Hydraulics §3.2.5: a one-point pump curve $(q_1, h_1)$ expands to
    /// $(0, 1.33334\,h_1)$, $(q_1, h_1)$, $(2q_1, 0)$ before fitting. The
    /// factor is file semantics adopted from the predecessor and could be
    /// changed with the suite green: the fixtures with pumps all carry
    /// three-point curves.
    #[test]
    fn the_single_point_shutoff_factor_is_the_one_the_spec_states() {
        assert_eq!(1.33334, super::PUMP_SHUTOFF_HEAD_FACTOR);
    }
}
