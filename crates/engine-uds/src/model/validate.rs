//! The §14.7 validation and mutation pass: the post-validation model is
//! what a predecessor file *means*, so validation both refuses and
//! rewrites — and every rewrite of a user-authored value is reported with
//! the element's name.
//!
//! Covered here: curve and series monotonicity; parcel-outlet ambiguity;
//! groundwater elevation ordering; aquifer parameter ranges; gage consistency (co-gage formats,
//! shared series, recording intervals, the wet-step reduction); unit
//! hydrograph bounds; cyclic treatment dependencies; link offset
//! conversion and zeroing; regulator shape rules and crest raising; crown
//! raising with its exemption ladder; channel slopes (floors, the
//! drop-exceeds-length fallback, adverse reversal); storage volume;
//! divider and pump rules; and the user-dimensioned-ellipse advisory.

use crate::hydraulics::section::{
    build_section, build_street_section, build_transect_section, BuildError, Section, SectionBuild,
};
use crate::model::{
    Aquifer, GroundwaterLink, LinkKind, Network, Offset, OrificeOrientation, OutfallStage,
    PatternKind, SeriesTime, StorageGeometry, TimeSeriesSource, TreatmentKind, VertexKind,
    WeirForm, XsectReferent, XsectShape,
};

use crate::model::options::LinkOffsets;

/// The predecessor's minimum elevation change for a channel (0.001 ft).
const MIN_DELTA_Z: f64 = 0.001 * 0.3048;

/// A validation finding, named for the element it concerns.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationDiagnostic {
    /// The element's identifier as written.
    pub element: String,
    /// What was found.
    pub kind: ValidationKind,
}

/// The §14.7 findings: fatal refusals, reported mutations, and advisories.
#[derive(Debug, Clone, PartialEq)]
pub enum ValidationKind {
    // ── Fatal ────────────────────────────────────────────────────────────
    /// Curve abscissae or series timestamps fail to increase.
    NonIncreasingCurve,
    /// See [`ValidationKind::NonIncreasingCurve`].
    NonIncreasingSeries,
    /// A parcel outlet name naming both a vertex and a parcel.
    AmbiguousParcelOutlet,
    /// Ground surface below the initial water table.
    GroundBelowWaterTable,
    /// An aquifer parameter outside its physical range, naming the rule
    /// broken. Reported against the aquifer, or against the parcel whose
    /// groundwater overrides break it.
    BadAquiferParameters(&'static str),
    /// Two gages share a series but declare different record forms.
    CoGageFormatConflict,
    /// A gage series also feeding temperature or evaporation.
    GageSeriesShared,
    /// A recording interval coarser than the series it reads.
    GageIntervalCoarserThanSeries,
    /// A unit-hydrograph response with a negative time to peak.
    NegativeTimeToPeak,
    /// A month's unit-hydrograph fractions summing above 1.01.
    ResponseFractionsAboveUnity,
    /// Treatment expressions that depend on each other's removals.
    CyclicTreatment,
    /// A channel or regulator with no cross-section.
    MissingCrossSection,
    /// Refused section geometry, with the §5 reason.
    BadSectionGeometry(&'static str),
    /// An orifice or weir whose section shape its form forbids.
    RegulatorShape,
    /// A non-positive channel length.
    BadLength,
    /// A non-positive channel roughness.
    BadRoughness,
    /// An initial depth above the maximum plus surcharge.
    InitDepthAboveMax,
    /// Negative integrated storage volume at full depth.
    NegativeStorageVolume,
    /// A pump curve that is not a pump curve, or missing.
    BadPumpCurve,
    /// A startup depth at or below the shutoff depth.
    BadPumpDepths,
    /// A divider whose diverted link is absent or unattached.
    DividerLinkDetached,
    /// Weir-divider parameters that cannot form a rating.
    BadWeirDivider,
    // ── Mutations, each applied and reported ─────────────────────────────
    /// A vertex's maximum depth raised to the crown of its highest
    /// connecting link (m).
    MaxDepthRaised {
        /// The new depth (m).
        to: f64,
    },
    /// A regulator crest below its downstream vertex's invert raised to
    /// that invert — unconditionally, where the predecessor applies it
    /// under dynamic wave only (§14.7).
    CrestRaised {
        /// The new offset above the upstream invert (m).
        to: f64,
    },
    /// A negative invert offset zeroed.
    NegativeOffsetZeroed,
    /// An elevation drop below the minimum treated as the minimum.
    NegligibleDrop,
    /// An elevation drop at or beyond the length: slope falls back to
    /// drop over length.
    DropExceedsLength,
    /// A slope floored at the minimum-slope option.
    SlopeFloored {
        /// The floor applied.
        to: f64,
    },
    /// An adverse-slope channel reversed internally; reported flows carry
    /// the direction multiplier.
    ChannelReversed,
    /// An infeasible bottom radius enlarged to its geometric minimum (m).
    RadiusRaised {
        /// The new radius (m).
        to: f64,
    },
    /// The wet-weather hydrology step reduced to a gage's finer recording
    /// interval (s).
    WetStepReduced {
        /// The new step (s).
        to: f64,
    },
    /// An inlet placed on a channel its design cannot serve, removed
    /// (§7.8): custom inlets need a diversion or rating curve, drop
    /// inlets a trapezoidal or open-rectangular channel, all others a
    /// street section.
    InletPlacementRemoved,
    // ── Advisories ───────────────────────────────────────────────────────
    /// A gage recording interval finer than its series' spacing.
    GageIntervalFinerThanSeries,
    /// A user-dimensioned ellipse, which the predecessor evaluated at
    /// fixed proportions regardless of the entered width (§5.4).
    UserDimensionedEllipse,
    /// A channel short enough to Courant-limit the run at full flow
    /// (§6.5): its cost is small steps, visible rather than hidden in
    /// the retired lengthening transform.
    StubChannel,
    /// A storage vertex draining through a zero-geometry channel, which
    /// conveys nothing (§7.9): the vessel fills, seeps, and floods, and
    /// the notice says so rather than leaving the author to think the
    /// connector is a pipe.
    StorageDummyOutflow,
    /// A rule mixing `AND` and `OR` premises: firing may depend on the
    /// §9.1 precedence correction.
    RuleMixesAndOr,
    /// A sanitary-inflow line listing two patterns of the same declared
    /// type: sorting the slots by type keeps the later one and discards
    /// the earlier, as the predecessor does (§14.7).
    DwfPatternDiscarded,
    /// A tidal outfall under a non-midnight start: this engine indexes
    /// the tide by clock time where the predecessor used elapsed time,
    /// so results differ (§14.7).
    TidalCurveClockIndexed,
    /// A power accumulation form whose zeroed rate or exponent jumps to
    /// its maximum after the first dry step — a line written to mean "no
    /// buildup" produces the opposite (§8.2).
    BuildupJumpsToMax,
    /// The file declares no conveyance vertices at all — likely not a
    /// drainage model.
    EmptyModel,
}

impl ValidationKind {
    /// Whether this finding refuses the model rather than reporting on it.
    pub fn is_error(&self) -> bool {
        !matches!(
            self,
            ValidationKind::MaxDepthRaised { .. }
                | ValidationKind::CrestRaised { .. }
                | ValidationKind::NegativeOffsetZeroed
                | ValidationKind::NegligibleDrop
                | ValidationKind::DropExceedsLength
                | ValidationKind::SlopeFloored { .. }
                | ValidationKind::ChannelReversed
                | ValidationKind::RadiusRaised { .. }
                | ValidationKind::WetStepReduced { .. }
                | ValidationKind::InletPlacementRemoved
                | ValidationKind::GageIntervalFinerThanSeries
                | ValidationKind::UserDimensionedEllipse
                | ValidationKind::StubChannel
                | ValidationKind::StorageDummyOutflow
                | ValidationKind::RuleMixesAndOr
                | ValidationKind::DwfPatternDiscarded
                | ValidationKind::TidalCurveClockIndexed
                | ValidationKind::BuildupJumpsToMax
                | ValidationKind::EmptyModel
        )
    }
}

impl std::fmt::Display for ValidationDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.element.is_empty() {
            write!(f, "{}", self.kind)
        } else {
            write!(f, "{}: {}", self.element, self.kind)
        }
    }
}

impl std::fmt::Display for ValidationKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ValidationKind::NonIncreasingCurve => write!(f, "curve abscissae fail to increase"),
            ValidationKind::NonIncreasingSeries => {
                write!(f, "series timestamps fail to increase")
            }
            ValidationKind::AmbiguousParcelOutlet => {
                write!(f, "outlet name matches both a node and a subcatchment")
            }
            ValidationKind::GroundBelowWaterTable => {
                write!(f, "ground surface below the initial water table")
            }
            ValidationKind::CoGageFormatConflict => {
                write!(f, "gages sharing a series declare different record forms")
            }
            ValidationKind::GageSeriesShared => {
                write!(f, "gage series also feeds temperature or evaporation")
            }
            ValidationKind::GageIntervalCoarserThanSeries => {
                write!(f, "recording interval coarser than the series it reads")
            }
            ValidationKind::NegativeTimeToPeak => {
                write!(f, "unit-hydrograph response with a negative time to peak")
            }
            ValidationKind::ResponseFractionsAboveUnity => {
                write!(f, "unit-hydrograph fractions sum above 1.01")
            }
            ValidationKind::CyclicTreatment => {
                write!(f, "treatment expressions depend on each other's removals")
            }
            ValidationKind::MissingCrossSection => write!(f, "no cross-section"),
            ValidationKind::BadAquiferParameters(reason) => {
                write!(f, "invalid aquifer parameters: {reason}")
            }
            ValidationKind::BadSectionGeometry(reason) => {
                write!(f, "refused section geometry: {reason}")
            }
            ValidationKind::RegulatorShape => {
                write!(f, "section shape not accepted for this regulator form")
            }
            ValidationKind::StorageDummyOutflow => {
                write!(
                    f,
                    "storage node drains through a zero-geometry channel, which conveys nothing: the node fills, seeps, and floods at capacity"
                )
            }
            ValidationKind::BadLength => write!(f, "non-positive length"),
            ValidationKind::BadRoughness => write!(f, "non-positive roughness"),
            ValidationKind::InitDepthAboveMax => {
                write!(f, "initial depth above maximum plus surcharge")
            }
            ValidationKind::NegativeStorageVolume => {
                write!(f, "negative integrated storage volume at full depth")
            }
            ValidationKind::BadPumpCurve => write!(f, "missing or invalid pump curve"),
            ValidationKind::BadPumpDepths => {
                write!(f, "startup depth at or below the shutoff depth")
            }
            ValidationKind::DividerLinkDetached => {
                write!(f, "diverted link absent or unattached to this divider")
            }
            ValidationKind::BadWeirDivider => {
                write!(f, "weir-divider parameters cannot form a rating")
            }
            ValidationKind::MaxDepthRaised { to } => {
                write!(f, "maximum depth raised to {to:.3} m (highest link crown)")
            }
            ValidationKind::CrestRaised { to } => {
                write!(f, "crest raised to {to:.3} m above the upstream invert")
            }
            ValidationKind::NegativeOffsetZeroed => write!(f, "negative invert offset zeroed"),
            ValidationKind::NegligibleDrop => {
                write!(f, "negligible elevation drop treated as the minimum")
            }
            ValidationKind::DropExceedsLength => {
                write!(
                    f,
                    "elevation drop exceeds length; slope is drop over length"
                )
            }
            ValidationKind::SlopeFloored { to } => write!(f, "slope floored at {to}"),
            ValidationKind::ChannelReversed => {
                write!(f, "adverse slope: channel reversed internally")
            }
            ValidationKind::RadiusRaised { to } => {
                write!(f, "bottom radius enlarged to {to:.3} m (geometric minimum)")
            }
            ValidationKind::WetStepReduced { to } => {
                write!(f, "wet-weather step reduced to {to} s (gage interval)")
            }
            ValidationKind::InletPlacementRemoved => {
                write!(
                    f,
                    "inlet removed: placed on a channel its design cannot serve"
                )
            }
            ValidationKind::GageIntervalFinerThanSeries => {
                write!(f, "recording interval finer than the series' spacing")
            }
            ValidationKind::UserDimensionedEllipse => {
                write!(f, "user-dimensioned ellipse evaluates at fixed proportions")
            }
            ValidationKind::StubChannel => {
                write!(f, "channel short enough to Courant-limit the run")
            }
            ValidationKind::RuleMixesAndOr => {
                write!(f, "rule mixes AND and OR; firing depends on precedence")
            }
            ValidationKind::DwfPatternDiscarded => {
                write!(
                    f,
                    "two sanitary-inflow patterns of one type; only the later applies"
                )
            }
            ValidationKind::TidalCurveClockIndexed => {
                write!(
                    f,
                    "tidal curve indexed by clock time under a non-midnight start"
                )
            }
            ValidationKind::BuildupJumpsToMax => {
                write!(
                    f,
                    "power buildup with zero rate or exponent jumps to maximum"
                )
            }
            ValidationKind::EmptyModel => {
                write!(
                    f,
                    "no conveyance nodes declared, so this is likely not a drainage model"
                )
            }
        }
    }
}

fn push(d: &mut Vec<ValidationDiagnostic>, element: &str, kind: ValidationKind) {
    d.push(ValidationDiagnostic {
        element: element.to_string(),
        kind,
    });
}

/// Run the §14.7 pass over a parsed network, applying its mutations and
/// returning every finding — exhaustively; the predecessor's 100-error
/// reporting cap is not carried.
pub fn validate(net: &mut Network) -> Vec<ValidationDiagnostic> {
    let mut d = Vec::new();
    validate_tables(net, &mut d);
    validate_aquifers(net, &mut d);
    validate_parcels(net, &mut d);
    validate_gages(net, &mut d);
    validate_hydrographs(net, &mut d);
    validate_treatment(net, &mut d);
    // Links before vertices: crown raising rewrites vertex depths that
    // the vertex checks then judge.
    let originals = vertex_depths(net);
    validate_links(net, &mut d);
    validate_vertices(net, &originals, &mut d);
    validate_inlets(net, &mut d);
    validate_rules(net, &mut d);
    validate_buildup(net, &mut d);
    if net.vertices.is_empty() && net.parcels.is_empty() {
        push(&mut d, "", ValidationKind::EmptyModel);
    }
    validate_dwf(net, &mut d);
    validate_tidal(net, &mut d);
    d
}

/// Inlet placements against their channels (§7.8): invalid placements
/// are removed, each with a notice naming the channel.
fn validate_inlets(net: &mut Network, d: &mut Vec<ValidationDiagnostic>) {
    let mut removed = Vec::new();
    net.inlet_usage.retain(|u| {
        let design = &net.inlets[u.design];
        let shape = net.links[u.link].cross_section.as_ref().map(|x| x.shape);
        let ok = if let Some(c) = design.custom_curve {
            matches!(
                net.curves[c].kind,
                crate::model::CurveKind::Diversion | crate::model::CurveKind::Rating
            )
        } else if design.drop_grate || design.drop_curb {
            matches!(shape, Some(XsectShape::Trapezoidal | XsectShape::RectOpen))
        } else {
            shape == Some(XsectShape::Street)
        };
        if !ok {
            removed.push(net.links[u.link].id.clone());
        }
        ok
    });
    for id in removed {
        push(d, &id, ValidationKind::InletPlacementRemoved);
    }
}

/// Rules mixing `AND` and `OR` among their premises (§9.1 advisory).
fn validate_rules(net: &Network, d: &mut Vec<ValidationDiagnostic>) {
    for rule in &net.controls.rules {
        let (mut in_premises, mut has_and, mut has_or) = (false, false, false);
        for line in &rule.lines {
            let first = line
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_uppercase();
            if first.starts_with("IF") {
                in_premises = true;
            } else if first.starts_with("THEN") || first.starts_with("ELSE") {
                in_premises = false;
            } else if in_premises {
                if first.starts_with("AND") {
                    has_and = true;
                }
                if first.starts_with("OR") {
                    has_or = true;
                }
            }
        }
        if has_and && has_or {
            push(d, &rule.name, ValidationKind::RuleMixesAndOr);
        }
    }
}

/// The §8.2 power-form trap: zeroed coefficients pin buildup at its
/// maximum after the first dry step.
fn validate_buildup(net: &Network, d: &mut Vec<ValidationDiagnostic>) {
    for lu in &net.land_uses {
        for b in lu.buildup.iter().flatten() {
            if b.form == crate::model::BuildupForm::Power
                && b.coeffs[0] > 0.0
                && b.coeffs[1] * b.coeffs[2] == 0.0
            {
                push(d, &lu.id, ValidationKind::BuildupJumpsToMax);
            }
        }
    }
}

/// Sanitary-inflow pattern slots sorted into declared-type order (§14.7).
///
/// The slot a pattern was written in never meant anything: evaluation
/// dispatches on the pattern's own type. What the sort decides is what
/// becomes of a second pattern of the same type, and the answer is that the
/// later one wins and the earlier is dropped. Multiplying the two instead
/// compounds factors the author wrote as alternatives, without limit — two
/// hourly patterns peaking together multiply their peaks.
fn validate_dwf(net: &mut Network, d: &mut Vec<ValidationDiagnostic>) {
    const ORDER: [PatternKind; 4] = [
        PatternKind::Monthly,
        PatternKind::Daily,
        PatternKind::Hourly,
        PatternKind::Weekend,
    ];
    for i in 0..net.dry_weather.len() {
        let mut sorted: [Option<usize>; 4] = [None; 4];
        let mut discarded = false;
        for p in net.dry_weather[i].patterns.iter().flatten() {
            let slot = ORDER
                .iter()
                .position(|k| *k == net.patterns[*p].kind)
                .unwrap_or(0);
            discarded |= sorted[slot].is_some();
            sorted[slot] = Some(*p);
        }
        net.dry_weather[i].patterns = sorted;
        if discarded {
            let id = net.vertices[net.dry_weather[i].vertex].id.clone();
            push(d, &id, ValidationKind::DwfPatternDiscarded);
        }
    }
}

/// Tidal outfalls under a non-midnight start (§14.7).
fn validate_tidal(net: &Network, d: &mut Vec<ValidationDiagnostic>) {
    if net.options.start_time == 0.0 {
        return;
    }
    for v in &net.vertices {
        if let VertexKind::Outfall {
            stage: OutfallStage::Tidal { .. },
            ..
        } = v.kind
        {
            push(d, &v.id, ValidationKind::TidalCurveClockIndexed);
        }
    }
}

/// A comparable scalar for a series timestamp (s).
fn series_instant(t: &SeriesTime) -> f64 {
    match t {
        SeriesTime::Elapsed(s) => *s,
        SeriesTime::Absolute { date, seconds } => {
            // Days from civil epoch, Howard Hinnant's algorithm.
            let y = i64::from(date.year) - i64::from(date.month <= 2);
            let era = if y >= 0 { y } else { y - 399 } / 400;
            let yoe = (y - era * 400) as f64;
            let m = f64::from(date.month);
            let doy = (153.0 * (m + if m > 2.0 { -3.0 } else { 9.0 }) + 2.0) / 5.0
                + f64::from(date.day)
                - 1.0;
            let doe = yoe * 365.0 + (yoe / 4.0).floor() - (yoe / 100.0).floor() + doy.floor();
            (era as f64 * 146_097.0 + doe) * 86_400.0 + seconds
        }
    }
}

fn validate_tables(net: &Network, d: &mut Vec<ValidationDiagnostic>) {
    for c in &net.curves {
        if c.points.windows(2).any(|w| w[1].0 <= w[0].0) {
            push(d, &c.id, ValidationKind::NonIncreasingCurve);
        }
    }
    for ts in &net.timeseries {
        if let TimeSeriesSource::Points(points) = &ts.source {
            let mut prev: Option<f64> = None;
            for p in points {
                let now = series_instant(&p.time);
                if let Some(p) = prev {
                    if now <= p {
                        push(d, &ts.id, ValidationKind::NonIncreasingSeries);
                        break;
                    }
                }
                prev = Some(now);
            }
        }
    }
}

/// §14.7: the initial state an aquifer or a parcel's overrides of one
/// starts from. Each pair is whether the rule holds and what to say when it
/// does not, so a value that is not a number fails its rule.
fn water_table_rule(bottom_elev: f64, water_table_elev: f64) -> (bool, &'static str) {
    (
        water_table_elev >= bottom_elev,
        "initial water table must not be below the aquifer bottom",
    )
}

/// See [`water_table_rule`].
fn moisture_rules(aq: &Aquifer, upper_moisture: f64) -> [(bool, &'static str); 2] {
    [
        (
            upper_moisture >= aq.wilting_point,
            "initial moisture must not be below the wilting point",
        ),
        (
            upper_moisture <= aq.porosity,
            "initial moisture must not be above the porosity",
        ),
    ]
}

fn push_broken_rules(d: &mut Vec<ValidationDiagnostic>, id: &str, rules: &[(bool, &'static str)]) {
    for &(holds, why) in rules {
        if !holds {
            push(d, id, ValidationKind::BadAquiferParameters(why));
        }
    }
}

/// §14.7: every aquifer's parameter ranges, whether or not a parcel
/// subscribes to it.
fn validate_aquifers(net: &Network, d: &mut Vec<ValidationDiagnostic>) {
    for aq in &net.aquifers {
        push_broken_rules(
            d,
            &aq.id,
            &[
                (aq.porosity > 0.0, "porosity must be greater than zero"),
                (
                    aq.field_capacity < aq.porosity,
                    "field capacity must be below the porosity",
                ),
                (
                    aq.wilting_point < aq.field_capacity,
                    "wilting point must be below the field capacity",
                ),
                (
                    aq.conductivity > 0.0,
                    "saturated conductivity must be greater than zero",
                ),
                (
                    aq.conductivity_slope >= 0.0,
                    "conductivity slope must not be negative",
                ),
                (
                    aq.tension_slope >= 0.0,
                    "tension slope must not be negative",
                ),
                (
                    aq.upper_evap_frac >= 0.0,
                    "upper evaporation fraction must not be negative",
                ),
                (
                    aq.lower_evap_depth >= 0.0,
                    "lower evaporation depth must not be negative",
                ),
                (
                    aq.evap_pattern
                        .is_none_or(|p| net.patterns[p].kind == PatternKind::Monthly),
                    "upper evaporation pattern must be monthly",
                ),
                water_table_rule(aq.bottom_elev, aq.water_table_elev),
            ],
        );
        push_broken_rules(d, &aq.id, &moisture_rules(aq, aq.upper_moisture));
    }
}

/// §14.7: the aquifer rules again, over the values a parcel ends up with,
/// for the rules its overrides touch. A rule they leave alone is the
/// aquifer's to answer for.
fn validate_groundwater_overrides(
    id: &str,
    gw: &GroundwaterLink,
    aq: &Aquifer,
    d: &mut Vec<ValidationDiagnostic>,
) {
    if gw.bottom_elev.is_some() || gw.water_table_elev.is_some() {
        let rule = water_table_rule(
            gw.bottom_elev.unwrap_or(aq.bottom_elev),
            gw.water_table_elev.unwrap_or(aq.water_table_elev),
        );
        push_broken_rules(d, id, &[rule]);
    }
    if let Some(moisture) = gw.upper_moisture {
        push_broken_rules(d, id, &moisture_rules(aq, moisture));
    }
}

fn validate_parcels(net: &Network, d: &mut Vec<ValidationDiagnostic>) {
    for p in &net.parcels {
        // An outlet name naming both a vertex and a parcel is ambiguous:
        // the parse resolved the vertex, but the file meant neither.
        if let crate::model::ParcelOutlet::Vertex(v) = p.outlet {
            let name = &net.vertices[v].id;
            if net.parcels.iter().any(|q| &q.id == name) {
                push(d, &p.id, ValidationKind::AmbiguousParcelOutlet);
            }
        }
        if let Some(gw) = &p.groundwater {
            let aq = &net.aquifers[gw.aquifer];
            if gw.surface_elev < gw.water_table_elev.unwrap_or(aq.water_table_elev) {
                push(d, &p.id, ValidationKind::GroundBelowWaterTable);
            }
            validate_groundwater_overrides(&p.id, gw, aq, d);
        }
    }
}

/// The minimum positive spacing of a series (s), if it has one.
fn series_min_interval(net: &Network, ts: usize) -> Option<f64> {
    let TimeSeriesSource::Points(points) = &net.timeseries[ts].source else {
        return None;
    };
    let mut min: Option<f64> = None;
    for w in points.windows(2) {
        let dt = series_instant(&w[1].time) - series_instant(&w[0].time);
        if dt > 0.0 && min.is_none_or(|m| dt < m) {
            min = Some(dt);
        }
    }
    min
}

fn validate_gages(net: &mut Network, d: &mut Vec<ValidationDiagnostic>) {
    use crate::model::{EvaporationSource, GageSource, TemperatureSource};
    let mut findings = Vec::new();
    for (j, g) in net.gages.iter().enumerate() {
        let GageSource::Series { series: ts } = g.source else {
            continue;
        };
        // A gage sharing a series with an earlier gage is its co-gage:
        // both must record the same form.
        if let Some(first) = net.gages[..j]
            .iter()
            .find(|h| matches!(h.source, GageSource::Series { series } if series == ts))
        {
            if first.form != g.form {
                findings.push((g.id.clone(), ValidationKind::CoGageFormatConflict));
            }
            continue;
        }
        // The series may serve no other consumer.
        let shared = matches!(net.climate.temperature, Some(TemperatureSource::Series(t)) if t == ts)
            || matches!(net.climate.evaporation, EvaporationSource::Series(t) if t == ts);
        if shared {
            findings.push((g.id.clone(), ValidationKind::GageSeriesShared));
        }
        if let Some(dt) = series_min_interval(net, ts) {
            let dt = dt.round();
            if dt > 0.0 && g.interval > dt {
                findings.push((g.id.clone(), ValidationKind::GageIntervalCoarserThanSeries));
            }
            if g.interval < dt {
                findings.push((g.id.clone(), ValidationKind::GageIntervalFinerThanSeries));
            }
        }
        // A gage finer than the wet step pulls the wet step down (§14.7).
        if g.interval < net.options.wet_step {
            net.options.wet_step = g.interval;
            findings.push((
                g.id.clone(),
                ValidationKind::WetStepReduced { to: g.interval },
            ));
        }
    }
    for (id, kind) in findings {
        push(d, &id, kind);
    }
}

fn validate_hydrographs(net: &Network, d: &mut Vec<ValidationDiagnostic>) {
    for uh in &net.unit_hydrographs {
        for month in uh.months.iter() {
            let mut r_sum = 0.0;
            for resp in month.iter().flatten() {
                if resp.t_peak < 0.0 {
                    push(d, &uh.id, ValidationKind::NegativeTimeToPeak);
                }
                r_sum += resp.r;
            }
            if r_sum > 1.01 {
                push(d, &uh.id, ValidationKind::ResponseFractionsAboveUnity);
                break;
            }
        }
    }
}

fn validate_treatment(net: &Network, d: &mut Vec<ValidationDiagnostic>) {
    // Per vertex: an edge from constituent p to q where p's expression
    // reads q's removal (`R_<name>`); a cycle is fatal.
    let n = net.constituents.len();
    let vertices: std::collections::BTreeSet<usize> =
        net.treatments.iter().map(|t| t.vertex).collect();
    for v in vertices {
        let mut edges: Vec<Vec<usize>> = vec![Vec::new(); n];
        for t in net.treatments.iter().filter(|t| t.vertex == v) {
            if t.kind != TreatmentKind::Removal {
                continue;
            }
            let upper = t.expression.to_ascii_uppercase();
            for (q, c) in net.constituents.iter().enumerate() {
                if q != t.constituent && upper.contains(&format!("R_{}", c.id.to_ascii_uppercase()))
                {
                    edges[t.constituent].push(q);
                }
            }
        }
        // Depth-first cycle detection.
        let mut state = vec![0_u8; n]; // 0 new, 1 open, 2 done
        fn dfs(p: usize, edges: &[Vec<usize>], state: &mut [u8]) -> bool {
            state[p] = 1;
            for &q in &edges[p] {
                if state[q] == 1 || (state[q] == 0 && dfs(q, edges, state)) {
                    return true;
                }
            }
            state[p] = 2;
            false
        }
        for p in 0..n {
            if state[p] == 0 && dfs(p, &edges, &mut state) {
                push(d, &net.vertices[v].id, ValidationKind::CyclicTreatment);
                break;
            }
        }
    }
}

fn vertex_depths(net: &Network) -> Vec<f64> {
    net.vertices
        .iter()
        .map(|v| match &v.kind {
            VertexKind::Junction { max_depth, .. } | VertexKind::Storage { max_depth, .. } => {
                *max_depth
            }
            _ => 0.0,
        })
        .collect()
}

/// The mutable full-depth slot of a vertex, where one exists.
fn full_depth_mut(kind: &mut VertexKind) -> Option<&mut f64> {
    match kind {
        // Dividers included: the predecessor exempts storage without a
        // surcharge allowance and nothing else.
        VertexKind::Junction { max_depth, .. }
        | VertexKind::Storage { max_depth, .. }
        | VertexKind::Divider { max_depth, .. } => Some(max_depth),
        // An outfall has no depth to raise — its stage imposes one — so
        // it is not raised but *derived on demand* by
        // [`outfall_crown`], which the §14.9 property table asks for.
        VertexKind::Outfall { .. } => None,
    }
}

/// The crown an outfall would be raised to, had it a depth to raise
/// (§14.7).
///
/// The predecessor stores a full depth on every node and raises this one
/// like any other; here an outfall carries no depth, because nothing
/// routes against it. §14.9's property table still publishes one, so it
/// is computed from the same rule rather than written as zero — the
/// downstream vertex of a channel is raised by that channel, and the
/// upstream vertex of anything but a pump or a bottom orifice by that
/// link.
pub fn outfall_crown(net: &Network, vi: usize, len_cv: f64) -> f64 {
    let mut crown: f64 = 0.0;
    for li in 0..net.links.len() {
        let l = &net.links[li];
        if l.from != vi && l.to != vi {
            continue;
        }
        let exempt = matches!(l.kind, LinkKind::Pump { .. })
            || matches!(
                l.kind,
                LinkKind::Orifice {
                    orientation: OrificeOrientation::Bottom,
                    ..
                }
            );
        let is_channel = matches!(l.kind, LinkKind::Channel { .. });
        if l.to == vi && !is_channel {
            continue;
        }
        if l.from == vi && exempt {
            continue;
        }
        let Some(Ok(b)) = build_for_link(net, li, len_cv) else {
            continue;
        };
        let y_full = b.section.y_full();
        let offset = if l.to == vi {
            match &l.kind {
                LinkKind::Channel { offset2, .. } => match offset2 {
                    Offset::Depth(h) => *h,
                    Offset::Elevation(e) => (e - net.vertices[vi].invert).max(0.0),
                    Offset::Missing => 0.0,
                },
                _ => 0.0,
            }
        } else {
            link_offset1(&l.kind)
        };
        crown = crown.max(offset + y_full);
    }
    crown
}

fn surcharge_of(kind: &VertexKind) -> f64 {
    match kind {
        VertexKind::Junction {
            surcharge_depth, ..
        }
        | VertexKind::Storage {
            surcharge_depth, ..
        } => *surcharge_depth,
        _ => 0.0,
    }
}

/// Resolve one offset to a height above the vertex invert, per the file's
/// convention, warning on a zeroed negative (§14.7).
fn resolve_offset(
    offset: Offset,
    convention: LinkOffsets,
    invert: f64,
    is_pump: bool,
    id: &str,
    d: &mut Vec<ValidationDiagnostic>,
) -> f64 {
    if is_pump {
        return 0.0;
    }
    match (convention, offset) {
        (_, Offset::Missing) => 0.0,
        (LinkOffsets::Depth, Offset::Depth(h)) | (LinkOffsets::Depth, Offset::Elevation(h)) => {
            if h < 0.0 {
                push(d, id, ValidationKind::NegativeOffsetZeroed);
                0.0
            } else {
                h
            }
        }
        (LinkOffsets::Elevation, Offset::Elevation(e))
        | (LinkOffsets::Elevation, Offset::Depth(e)) => {
            let h = e - invert;
            if h >= 0.0 {
                h
            } else if h >= -MIN_DELTA_Z {
                // Within the minimum drop: zeroed without comment, as the
                // predecessor does.
                0.0
            } else {
                push(d, id, ValidationKind::NegativeOffsetZeroed);
                0.0
            }
        }
    }
}

/// Build the §5 section for a link, routing referents. Public because
/// the §6 router assembles the same geometry.
pub fn build_for_link(
    net: &Network,
    li: usize,
    len: f64,
) -> Option<Result<SectionBuild, BuildError>> {
    let xs = net.links[li].cross_section.as_ref()?;
    Some(match (xs.shape, xs.referent) {
        (XsectShape::Irregular, Some(XsectReferent::Transect(t))) => {
            build_transect_section(&net.transects[t])
        }
        (XsectShape::Street, Some(XsectReferent::Street(st))) => {
            build_street_section(&net.streets[st])
        }
        _ => {
            let curve = match xs.referent {
                Some(XsectReferent::Curve(c)) => Some(net.curves[c].points.as_slice()),
                _ => None,
            };
            build_section(xs.shape, xs.geom_user, len, curve)
        }
    })
}

fn validate_links(net: &mut Network, d: &mut Vec<ValidationDiagnostic>) {
    let convention = net.options.link_offsets;
    let len = if net.options.flow_units.is_us() {
        0.3048
    } else {
        1.0
    };
    let min_slope = net.options.min_slope;

    for li in 0..net.links.len() {
        let id = net.links[li].id.clone();
        let from = net.links[li].from;
        let to = net.links[li].to;
        let invert1 = net.vertices[from].invert;
        let invert2 = net.vertices[to].invert;

        // ── Section ─────────────────────────────────────────────────────
        let needs_section = matches!(
            net.links[li].kind,
            LinkKind::Channel { .. } | LinkKind::Orifice { .. } | LinkKind::Weir { .. }
        );
        let built = build_for_link(net, li, len);
        let section: Option<Section> = match built {
            Some(Ok(b)) => {
                if let Some(r) = b.radius_raised {
                    push(d, &id, ValidationKind::RadiusRaised { to: r });
                }
                Some(b.section)
            }
            Some(Err(BuildError::BadGeometry(why))) => {
                push(d, &id, ValidationKind::BadSectionGeometry(why));
                None
            }
            Some(Err(BuildError::Unsupported(why))) => {
                push(d, &id, ValidationKind::BadSectionGeometry(why));
                None
            }
            None => {
                if needs_section {
                    push(d, &id, ValidationKind::MissingCrossSection);
                }
                None
            }
        };
        let shape = net.links[li].cross_section.as_ref().map(|x| x.shape);

        // The user-dimensioned ellipse advisory (§5.4).
        if let Some(xs) = &net.links[li].cross_section {
            if matches!(xs.shape, XsectShape::HorizEllipse | XsectShape::VertEllipse)
                && xs.geom_user[1] > 0.0
                && xs.geom_user[2] == 0.0
            {
                push(d, &id, ValidationKind::UserDimensionedEllipse);
            }
        }

        // ── Regulator shape rules ───────────────────────────────────────
        match &net.links[li].kind {
            LinkKind::Orifice { .. }
                if !matches!(shape, Some(XsectShape::Circular | XsectShape::RectClosed)) =>
            {
                push(d, &id, ValidationKind::RegulatorShape);
            }
            LinkKind::Weir { form, .. } => {
                let ok = match form {
                    WeirForm::Transverse | WeirForm::SideFlow | WeirForm::Roadway => {
                        matches!(shape, Some(XsectShape::RectOpen))
                    }
                    WeirForm::VNotch => matches!(shape, Some(XsectShape::Triangular)),
                    WeirForm::Trapezoidal => matches!(shape, Some(XsectShape::Trapezoidal)),
                };
                if !ok {
                    push(d, &id, ValidationKind::RegulatorShape);
                }
            }
            _ => {}
        }

        // ── Offsets to heights above inverts ────────────────────────────
        let is_pump = matches!(net.links[li].kind, LinkKind::Pump { .. });
        match &mut net.links[li].kind {
            LinkKind::Channel {
                offset1, offset2, ..
            } => {
                let mut h1 = resolve_offset(*offset1, convention, invert1, false, &id, d);
                let mut h2 = resolve_offset(*offset2, convention, invert2, false, &id, d);
                // A sediment-filled invert sits above the pipe invert.
                if shape == Some(XsectShape::FilledCircular) {
                    if let Some(xs) = &net.links[li].cross_section {
                        h1 += xs.geom_user[1] * len;
                        h2 += xs.geom_user[1] * len;
                    }
                }
                let LinkKind::Channel {
                    offset1, offset2, ..
                } = &mut net.links[li].kind
                else {
                    unreachable!()
                };
                *offset1 = Offset::Depth(h1);
                *offset2 = Offset::Depth(h2);
            }
            LinkKind::Orifice { offset, .. }
            | LinkKind::Weir { offset, .. }
            | LinkKind::Outlet { offset, .. } => {
                let h = resolve_offset(*offset, convention, invert1, false, &id, d);
                set_link_offset1(&mut net.links[li].kind, h);
            }
            LinkKind::Pump { .. } => {
                let _ = is_pump;
            }
        }

        // ── Per-kind rules ──────────────────────────────────────────────
        match &net.links[li].kind {
            LinkKind::Channel {
                length, roughness, ..
            } => {
                if shape == Some(XsectShape::Dummy)
                    && matches!(net.vertices[from].kind, VertexKind::Storage { .. })
                {
                    push(
                        d,
                        &net.vertices[from].id.clone(),
                        ValidationKind::StorageDummyOutflow,
                    );
                }
                if *length <= 0.0 {
                    push(d, &id, ValidationKind::BadLength);
                }
                // Transect and street channels take the survey's roughness.
                let uses_survey_n =
                    matches!(shape, Some(XsectShape::Irregular | XsectShape::Street));
                if *roughness <= 0.0 && !uses_survey_n {
                    push(d, &id, ValidationKind::BadRoughness);
                }
            }
            LinkKind::Pump {
                curve,
                startup_depth,
                shutoff_depth,
                ..
            } => {
                if let Some(c) = curve {
                    if !matches!(
                        net.curves[*c].kind,
                        crate::model::CurveKind::Pump1
                            | crate::model::CurveKind::Pump2
                            | crate::model::CurveKind::Pump3
                            | crate::model::CurveKind::Pump4
                            | crate::model::CurveKind::Pump5
                    ) {
                        push(d, &id, ValidationKind::BadPumpCurve);
                    }
                }
                if *startup_depth > 0.0 && *startup_depth <= *shutoff_depth {
                    push(d, &id, ValidationKind::BadPumpDepths);
                }
            }
            _ => {}
        }

        // ── Regulator crest raising, unconditional (§14.7) ──────────────
        if matches!(
            net.links[li].kind,
            LinkKind::Orifice { .. } | LinkKind::Weir { .. } | LinkKind::Outlet { .. }
        ) {
            let h = link_offset1(&net.links[li].kind);
            if invert1 + h < invert2 {
                let new = invert2 - invert1;
                set_link_offset1(&mut net.links[li].kind, new);
                push(d, &id, ValidationKind::CrestRaised { to: new });
            }
        }

        // ── Crown raising with the exemption ladder ─────────────────────
        let exempt = matches!(net.links[li].kind, LinkKind::Pump { .. })
            || matches!(
                net.links[li].kind,
                LinkKind::Orifice {
                    orientation: OrificeOrientation::Bottom,
                    ..
                }
            );
        if !exempt {
            if let Some(sec) = &section {
                let y_full = sec.y_full();
                let h1 = link_offset1(&net.links[li].kind);
                raise_crown(net, from, h1 + y_full);
                if let LinkKind::Channel { offset2, .. } = &net.links[li].kind {
                    let Offset::Depth(h2) = offset2 else {
                        unreachable!()
                    };
                    let target = h2 + y_full;
                    raise_crown(net, to, target);
                }
            }
        }

        // ── Channel slope and adverse reversal ──────────────────────────
        if let LinkKind::Channel { length, .. } = &net.links[li].kind {
            let length = *length;
            if length > 0.0 && section.is_some() {
                let h1 = link_offset1(&net.links[li].kind);
                let LinkKind::Channel { offset2, .. } = &net.links[li].kind else {
                    unreachable!()
                };
                let Offset::Depth(h2) = *offset2 else {
                    unreachable!()
                };
                let elev1 = invert1 + h1;
                let elev2 = invert2 + h2;
                // Meander: the effective length is the shorter valley
                // length (§5.6).
                let eff_len = match (shape, &net.links[li].cross_section) {
                    (Some(XsectShape::Irregular), Some(xs)) => match xs.referent {
                        Some(XsectReferent::Transect(t)) => {
                            let m = net.transects[t].meander_factor;
                            if m > 0.0 {
                                length / m
                            } else {
                                length
                            }
                        }
                        _ => length,
                    },
                    _ => length,
                };
                let mut delta = (elev1 - elev2).abs();
                if delta < MIN_DELTA_Z {
                    push(d, &id, ValidationKind::NegligibleDrop);
                    delta = MIN_DELTA_Z;
                }
                let mut slope = if delta >= eff_len {
                    push(d, &id, ValidationKind::DropExceedsLength);
                    delta / eff_len
                } else {
                    delta / (eff_len * eff_len - delta * delta).sqrt()
                };
                if min_slope > 0.0 && slope < min_slope {
                    push(d, &id, ValidationKind::SlopeFloored { to: min_slope });
                    slope = min_slope;
                }
                // A stub channel: its full-flow Courant length exceeds
                // its own length, so it will limit the accuracy-driven
                // step (§6.5) at the configured routing step.
                if let Some(sec) = &section {
                    if sec.y_full() > 0.0 && sec.a_full() > 0.0 {
                        let LinkKind::Channel { roughness, .. } = &net.links[li].kind else {
                            unreachable!()
                        };
                        let n = if *roughness > 0.0 { *roughness } else { 0.013 };
                        let y_eff = if sec.is_closed() {
                            sec.y_full()
                        } else {
                            let w = sec.top_width(sec.y_full());
                            if w > 0.0 {
                                sec.a_full() / w
                            } else {
                                sec.y_full()
                            }
                        };
                        let v_full = sec.psi(sec.y_full()) * slope.sqrt() / (n * sec.a_full());
                        let courant_len = ((crate::hydraulics::GRAVITY * y_eff).sqrt() + v_full)
                            * net.options.routing_step;
                        if courant_len > eff_len {
                            push(d, &id, ValidationKind::StubChannel);
                        }
                    }
                }
                // Adverse: reverse the channel internally (§14.7).
                if elev1 < elev2 && shape != Some(XsectShape::Dummy) {
                    let link = &mut net.links[li];
                    std::mem::swap(&mut link.from, &mut link.to);
                    if let LinkKind::Channel {
                        offset1,
                        offset2,
                        reversed,
                        ..
                    } = &mut link.kind
                    {
                        std::mem::swap(offset1, offset2);
                        *reversed = !*reversed;
                    }
                    push(d, &id, ValidationKind::ChannelReversed);
                }
            }
        }
    }
}

fn link_offset1(kind: &LinkKind) -> f64 {
    let off = match kind {
        LinkKind::Channel { offset1, .. } => offset1,
        LinkKind::Orifice { offset, .. }
        | LinkKind::Weir { offset, .. }
        | LinkKind::Outlet { offset, .. } => offset,
        LinkKind::Pump { .. } => return 0.0,
    };
    match off {
        Offset::Depth(h) => *h,
        _ => 0.0,
    }
}

fn set_link_offset1(kind: &mut LinkKind, h: f64) {
    match kind {
        LinkKind::Channel { offset1, .. } => *offset1 = Offset::Depth(h),
        LinkKind::Orifice { offset, .. }
        | LinkKind::Weir { offset, .. }
        | LinkKind::Outlet { offset, .. } => *offset = Offset::Depth(h),
        LinkKind::Pump { .. } => {}
    }
}

/// Raise a vertex's full depth to a connecting link's crown, unless the
/// vertex is storage without a surcharge allowance (§14.7).
fn raise_crown(net: &mut Network, v: usize, crown: f64) {
    let kind = &mut net.vertices[v].kind;
    if matches!(kind, VertexKind::Storage { .. }) && surcharge_of(kind) <= 0.0 {
        return;
    }
    if let Some(depth) = full_depth_mut(kind) {
        if crown > *depth {
            *depth = crown;
        }
    }
}

/// Integrated storage volume at a given depth (m³).
fn storage_volume(net: &Network, geometry: &StorageGeometry, y: f64) -> f64 {
    match geometry {
        StorageGeometry::Functional {
            coeff,
            exponent,
            constant,
        } => constant * y + coeff * y.powf(exponent + 1.0) / (exponent + 1.0),
        StorageGeometry::Shape { a0, a1, a2, .. } => {
            a0 * y + a1 * y * y / 2.0 + a2 * y * y * y / 3.0
        }
        StorageGeometry::Tabular { curve } => {
            // Trapezoidal integration of the area curve, extended flat.
            let pts = &net.curves[*curve].points;
            let mut vol = 0.0;
            let mut y0 = 0.0;
            let mut a0 = pts.first().map_or(0.0, |p| p.1);
            for &(yy, aa) in pts {
                if yy <= 0.0 {
                    a0 = aa;
                    continue;
                }
                let y1 = yy.min(y);
                if y1 > y0 {
                    let a1 = a0 + (aa - a0) * (y1 - y0) / (yy - y0);
                    vol += 0.5 * (a0 + a1) * (y1 - y0);
                    y0 = y1;
                }
                a0 = aa;
                if y0 >= y {
                    break;
                }
            }
            if y > y0 {
                vol += a0 * (y - y0);
            }
            vol
        }
    }
}

fn validate_vertices(net: &Network, originals: &[f64], d: &mut Vec<ValidationDiagnostic>) {
    for (vi, v) in net.vertices.iter().enumerate() {
        match &v.kind {
            VertexKind::Junction {
                max_depth,
                init_depth,
                surcharge_depth,
                ..
            } => {
                // Warn only when a user-authored depth was overridden.
                if *max_depth > originals[vi] && originals[vi] > 0.0 {
                    push(d, &v.id, ValidationKind::MaxDepthRaised { to: *max_depth });
                }
                if *init_depth > max_depth + surcharge_depth {
                    push(d, &v.id, ValidationKind::InitDepthAboveMax);
                }
            }
            VertexKind::Storage {
                max_depth,
                init_depth,
                surcharge_depth,
                geometry,
                ..
            } => {
                if *max_depth > originals[vi] && originals[vi] > 0.0 {
                    push(d, &v.id, ValidationKind::MaxDepthRaised { to: *max_depth });
                }
                if *init_depth > max_depth + surcharge_depth {
                    push(d, &v.id, ValidationKind::InitDepthAboveMax);
                }
                if storage_volume(net, geometry, *max_depth) < 0.0 {
                    push(d, &v.id, ValidationKind::NegativeStorageVolume);
                }
            }
            VertexKind::Divider {
                diverted_link,
                rule,
                ..
            } => {
                match diverted_link {
                    Some(l) => {
                        if net.links[*l].from != vi && net.links[*l].to != vi {
                            push(d, &v.id, ValidationKind::DividerLinkDetached);
                        }
                    }
                    None => push(d, &v.id, ValidationKind::DividerLinkDetached),
                }
                if let crate::model::DividerRule::Weir {
                    min_flow,
                    max_depth,
                    coeff,
                } = rule
                {
                    if *max_depth <= 0.0 || *coeff <= 0.0 {
                        push(d, &v.id, ValidationKind::BadWeirDivider);
                    } else {
                        let q_max = coeff * max_depth.powf(1.5);
                        if *min_flow > q_max {
                            push(d, &v.id, ValidationKind::BadWeirDivider);
                        }
                    }
                }
            }
            VertexKind::Outfall { stage, .. } => {
                let _ = stage;
                let _: &OutfallStage = stage;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect::objects::parse_network;

    fn validated(input: &str) -> (Network, Vec<ValidationDiagnostic>) {
        let (mut net, diags) = parse_network(input);
        assert!(
            !diags.iter().any(|d| d.kind.is_error()),
            "parse refused: {:?}",
            diags
                .iter()
                .filter(|d| d.kind.is_error())
                .collect::<Vec<_>>()
        );
        let v = validate(&mut net);
        (net, v)
    }

    fn has(
        v: &[ValidationDiagnostic],
        element: &str,
        pred: impl Fn(&ValidationKind) -> bool,
    ) -> bool {
        v.iter().any(|d| d.element == element && pred(&d.kind))
    }

    const BASE: &str = "\
[OPTIONS]
FLOW_UNITS  CFS

[JUNCTIONS]
J1  100  4
J2  98   4

[OUTFALLS]
O1  95  FREE

[CONDUITS]
C1  J1  J2  400  0.013  0  0
C2  J2  O1  400  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.5  0  0  0
C2  CIRCULAR  1.5  0  0  0
";

    #[test]
    fn a_clean_network_validates_clean() {
        let (_, v) = validated(BASE);
        assert!(
            v.iter().all(|d| !d.kind.is_error()),
            "{:?}",
            v.iter().filter(|d| d.kind.is_error()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn crown_raising_respects_the_exemption_ladder() {
        // J1's rim is 4 ft = 1.2192 m but C1's crown is offset 3 ft +
        // diameter 1.5 ft = 4.5 ft: raised, and warned by name.
        let inp = BASE.replace(
            "C1  J1  J2  400  0.013  0  0",
            "C1  J1  J2  400  0.013  3  0",
        );
        let (net, v) = validated(&inp);
        let j1 = &net.vertices[0];
        let VertexKind::Junction { max_depth, .. } = j1.kind else {
            panic!()
        };
        assert!((max_depth - 4.5 * 0.3048).abs() < 1e-12);
        assert!(has(&v, "J1", |k| matches!(
            k,
            ValidationKind::MaxDepthRaised { .. }
        )));
        // A zero-depth vertex is sized silently: O1 has no user depth.
        assert!(!has(&v, "O1", |k| matches!(
            k,
            ValidationKind::MaxDepthRaised { .. }
        )));
    }

    #[test]
    fn a_crown_exactly_at_the_declared_depth_does_not_raise_it() {
        // The boundary of the raising test, and the one place the two
        // engines answer differently: the predecessor works in feet, so
        // dividing both sides by 0.3048 leaves the crown a femtometre
        // clear and it raises and warns. In the model's own unit they are
        // equal, and equal is not greater.
        //
        // `>` against `>=` in `raise_crown` is an equivalent mutation and
        // no test can catch it: at equality the assignment writes the
        // value already there, and the warning asks whether the depth
        // moved. What this pins is that the depth does not move and
        // nothing is reported — which is the behaviour that differs.
        let inp = "\
[OPTIONS]
FLOW_UNITS  CMS

[JUNCTIONS]
J1  100  3.75

[OUTFALLS]
O1  95  FREE

[CONDUITS]
C1  J1  O1  400  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  0.5  0  0  0

[WEIRS]
W1  J1  O1  TRANSVERSE  0.54  1.77  NO  0  0  NO

[XSECTIONS]
W1  RECT_OPEN  3.21  4  0  0
";
        let (net, v) = validated(inp);
        let VertexKind::Junction { max_depth, .. } = net.vertices[0].kind else {
            panic!()
        };
        assert!(
            (max_depth - 3.75).abs() < 1e-12,
            "depth moved to {max_depth}"
        );
        assert!(!has(&v, "J1", |k| matches!(
            k,
            ValidationKind::MaxDepthRaised { .. }
        )));
    }

    #[test]
    fn a_divider_is_raised_to_its_crown_like_any_other_vertex() {
        // The predecessor exempts storage without a surcharge allowance
        // and nothing else, so a divider is raised. It was skipped here
        // because the accessor that finds a vertex's depth had no arm
        // for one, and nothing said so.
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS

[JUNCTIONS]
J1  100  8

[DIVIDERS]
D1  100  C2  CUTOFF  1  0  0  0  1  0  0

[OUTFALLS]
O1  90  FREE

[CONDUITS]
C1  J1  D1  400  0.013  0  0
C2  D1  O1  400  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  6  0  0  0
C2  CIRCULAR  2  0  0  0
";
        let (net, _) = validated(inp);
        let d1 = net
            .vertices
            .iter()
            .find(|v| v.id == "D1")
            .expect("the divider");
        let VertexKind::Divider { max_depth, .. } = d1.kind else {
            panic!("D1 is not a divider")
        };
        // C1 arrives with a 6 ft crown at zero offset; the divider's own
        // declared depth is 1 ft.
        assert!(
            (max_depth - 6.0 * 0.3048).abs() < 1e-9,
            "divider depth {max_depth} m, expected C1's crown"
        );
    }

    #[test]
    fn bottom_orifices_are_exempt_from_crown_raising() {
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS

[JUNCTIONS]
J1  100  1

[OUTFALLS]
O1  95  FREE

[ORIFICES]
R1  J1  O1  BOTTOM  0  0.65  NO  0

[XSECTIONS]
R1  CIRCULAR  4  0  0  0
";
        let (net, v) = validated(inp);
        let VertexKind::Junction { max_depth, .. } = net.vertices[0].kind else {
            panic!()
        };
        // A 4 ft opening would out-top the 1 ft rim, but bottom orifices
        // are exempt.
        assert!((max_depth - 1.0 * 0.3048).abs() < 1e-12);
        assert!(v.iter().all(|d| !d.kind.is_error()), "{v:?}");
        // A side orifice raises it.
        let side = inp.replace("BOTTOM", "SIDE");
        let (net, v) = validated(&side);
        let VertexKind::Junction { max_depth, .. } = net.vertices[0].kind else {
            panic!()
        };
        assert!((max_depth - 4.0 * 0.3048).abs() < 1e-12);
        assert!(has(&v, "J1", |k| matches!(
            k,
            ValidationKind::MaxDepthRaised { .. }
        )));
    }

    #[test]
    fn regulator_crest_below_downstream_invert_is_raised() {
        // O1's invert (95) is above J2's crest at J2 invert 98 + 0 offset?
        // Use a weir from J2 (98) down to a junction at 99: crest below
        // downstream invert by 1 ft.
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS

[JUNCTIONS]
J1  98  6
J2  99  6

[OUTFALLS]
O1  95  FREE

[CONDUITS]
C2  J2  O1  400  0.013  0  0

[XSECTIONS]
C2  CIRCULAR  1.5  0  0  0
W1  RECT_OPEN  2  4  0  0

[WEIRS]
W1  J1  J2  TRANSVERSE  0  3.3  NO  0  0  YES
";
        let (net, v) = validated(inp);
        let w1 = net.links.iter().find(|l| l.id == "W1").unwrap();
        let LinkKind::Weir { offset, .. } = &w1.kind else {
            panic!()
        };
        let Offset::Depth(h) = offset else { panic!() };
        assert!((h - 1.0 * 0.3048).abs() < 1e-12, "{h}");
        assert!(has(&v, "W1", |k| matches!(
            k,
            ValidationKind::CrestRaised { .. }
        )));
    }

    #[test]
    fn slopes_floor_fall_back_and_reverse() {
        // C1 runs uphill (J1 98 → J2 100): reversed, with the swap.
        let inp = BASE
            .replace("J1  100  4", "J1  98  4")
            .replace("J2  98   4", "J2  100  4");
        let (net, v) = validated(&inp);
        let c1 = net.links.iter().find(|l| l.id == "C1").unwrap();
        assert_eq!(net.vertices[c1.from].id, "J2");
        assert_eq!(net.vertices[c1.to].id, "J1");
        let LinkKind::Channel { reversed, .. } = c1.kind else {
            panic!()
        };
        assert!(reversed);
        assert!(has(&v, "C1", |k| matches!(
            k,
            ValidationKind::ChannelReversed
        )));

        // A flat channel gets the negligible-drop notice.
        let flat = BASE.replace("J2  98   4", "J2  100  4");
        let (_, v) = validated(&flat);
        assert!(has(&v, "C1", |k| matches!(
            k,
            ValidationKind::NegligibleDrop
        )));

        // A drop beyond the length falls back to Δz/L.
        let steep = BASE.replace(
            "C1  J1  J2  400  0.013  0  0",
            "C1  J1  J2  1  0.013  50  0",
        );
        let (_, v) = validated(&steep);
        assert!(has(&v, "C1", |k| matches!(
            k,
            ValidationKind::DropExceedsLength
        )));

        // MIN_SLOPE floors a mild grade, by name.
        let mild = BASE.replace(
            "[OPTIONS]\nFLOW_UNITS  CFS",
            "[OPTIONS]\nFLOW_UNITS  CFS\nMIN_SLOPE  2",
        );
        let (_, v) = validated(&mild);
        assert!(
            has(&v, "C1", |k| matches!(
                k,
                ValidationKind::SlopeFloored { .. }
            )),
            "{v:?}"
        );
    }

    #[test]
    fn negative_offsets_zero_with_a_notice() {
        let inp = BASE.replace(
            "C1  J1  J2  400  0.013  0  0",
            "C1  J1  J2  400  0.013  -1  0",
        );
        let (net, v) = validated(&inp);
        let c1 = net.links.iter().find(|l| l.id == "C1").unwrap();
        let LinkKind::Channel { offset1, .. } = c1.kind else {
            panic!()
        };
        assert_eq!(offset1, Offset::Depth(0.0));
        assert!(has(&v, "C1", |k| matches!(
            k,
            ValidationKind::NegativeOffsetZeroed
        )));
    }

    #[test]
    fn elevation_offsets_convert_per_the_option() {
        let inp = BASE
            .replace(
                "[OPTIONS]\nFLOW_UNITS  CFS",
                "[OPTIONS]\nFLOW_UNITS  CFS\nLINK_OFFSETS  ELEVATION",
            )
            .replace(
                "C1  J1  J2  400  0.013  0  0",
                "C1  J1  J2  400  0.013  101  *",
            );
        let (net, v) = validated(&inp);
        let c1 = net.links.iter().find(|l| l.id == "C1").unwrap();
        let LinkKind::Channel {
            offset1, offset2, ..
        } = c1.kind
        else {
            panic!()
        };
        // 101 ft elevation over a 100 ft invert = 1 ft height.
        let Offset::Depth(h1) = offset1 else { panic!() };
        assert!((h1 - 0.3048).abs() < 1e-9);
        // '*' resolves to the invert.
        assert_eq!(offset2, Offset::Depth(0.0));
        assert!(v.iter().all(|d| !d.kind.is_error()));
    }

    #[test]
    fn init_depth_above_max_is_fatal_after_raising() {
        let inp = BASE.replace("J1  100  4", "J1  100  4  6");
        let (_, v) = validated(&inp);
        assert!(has(&v, "J1", |k| matches!(
            k,
            ValidationKind::InitDepthAboveMax
        )));
    }

    #[test]
    fn storage_and_divider_rules() {
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS
FLOW_ROUTING KINWAVE

[JUNCTIONS]
J1  100  4

[STORAGE]
SU1  90  10  0  FUNCTIONAL  -100  1  200

[DIVIDERS]
D1  95  C1  WEIR  2  0  3.3  4

[OUTFALLS]
O1  85  FREE

[CONDUITS]
C1  J1  SU1  300  0.013  0  0
C2  SU1  D1  300  0.013  0  0
C3  D1  O1  300  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.5  0  0  0
C2  CIRCULAR  1.5  0  0  0
C3  CIRCULAR  1.5  0  0  0
";
        let (_, v) = validated(inp);
        // Storage: ∫(200 − 100·y) dy goes negative by 10 ft — the
        // predecessor refuses a negative constant at read but accepts a
        // negative coefficient, leaving the integral to validation.
        assert!(has(&v, "SU1", |k| matches!(
            k,
            ValidationKind::NegativeStorageVolume
        )));
        // Divider: C1 does not touch D1; weir dhMax = 0.
        assert!(has(&v, "D1", |k| matches!(
            k,
            ValidationKind::DividerLinkDetached
        )));
        assert!(has(&v, "D1", |k| matches!(
            k,
            ValidationKind::BadWeirDivider
        )));
    }

    #[test]
    fn gage_rules_and_wet_step_reduction() {
        let inp = "\
[OPTIONS]
FLOW_UNITS    CFS
INFILTRATION  HORTON
WET_STEP      0:05:00

[RAINGAGES]
G1  INTENSITY  0:01  1.0  TIMESERIES  TS1
G2  VOLUME     1:00  1.0  TIMESERIES  TS1

[SUBCATCHMENTS]
S1  G1  O1  10  25  500  0.5  0
S2  G2  O1  10  25  500  0.5  0

[SUBAREAS]
S1  0.012  0.1  0.05  0.05  25  OUTLET
S2  0.012  0.1  0.05  0.05  25  OUTLET

[INFILTRATION]
S1  3.0  0.5  4  7  0
S2  3.0  0.5  4  7  0

[OUTFALLS]
O1  95  FREE

[TIMESERIES]
TS1  0:00  1.0
TS1  0:10  2.0
TS1  0:20  0.0
";
        let (net, v) = validated(inp);
        // G2 shares TS1 with G1 but records a different form.
        assert!(has(&v, "G2", |k| matches!(
            k,
            ValidationKind::CoGageFormatConflict
        )));
        // G1 records at 1 min against a 10 min series: finer (advisory),
        // and pulls the 5 min wet step down to 60 s.
        assert!(has(&v, "G1", |k| matches!(
            k,
            ValidationKind::GageIntervalFinerThanSeries
        )));
        assert!(has(&v, "G1", |k| matches!(
            k,
            ValidationKind::WetStepReduced { .. }
        )));
        assert!((net.options.wet_step - 60.0).abs() < 1e-9);
        // A gage coarser than its series is fatal.
        let coarse = inp.replace("G1  INTENSITY  0:01", "G1  INTENSITY  1:00");
        let (_, v) = validated(&coarse);
        assert!(has(&v, "G1", |k| matches!(
            k,
            ValidationKind::GageIntervalCoarserThanSeries
        )));
    }

    /// One valid aquifer line, and the model around it. Columns: porosity,
    /// wilting point, field capacity, conductivity, conductivity slope,
    /// tension slope, upper evaporation fraction, lower evaporation depth,
    /// seepage, bottom, water table, moisture.
    const AQUIFER: [&str; 12] = [
        "0.5", "0.15", "0.30", "0.10", "10", "2.0", "0.35", "14", "0.002", "80", "85", "0.30",
    ];

    fn aquifer_model(aquifer: [&str; 12], overrides: &str) -> String {
        format!(
            "\
[OPTIONS]
FLOW_UNITS    CFS
INFILTRATION  HORTON

[RAINGAGES]
G1  INTENSITY  0:10  1.0  TIMESERIES  TS1

[SUBCATCHMENTS]
S1  G1  J1  10  25  500  0.5  0

[SUBAREAS]
S1  0.012  0.1  0.05  0.05  25  OUTLET

[INFILTRATION]
S1  3.0  0.5  4  7  0

[AQUIFERS]
AQ1  {}

[GROUNDWATER]
S1  AQ1  J1  95  0.01  1.5  0  0  0  0  {overrides}

[PATTERNS]
MON  MONTHLY  1 1 1 1 1 1 1 1 1 1 1 1
DAY  DAILY    1 1 1 1 1 1 1
HRS  HOURLY   1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1
WKD  WEEKEND  1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1

[JUNCTIONS]
J1  90  4

[OUTFALLS]
O1  88  FREE

[CONDUITS]
C1  J1  O1  400  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.5  0  0  0

[TIMESERIES]
TS1  0:00  1.0
TS1  0:10  0.0
",
            aquifer.join("  ")
        )
    }

    /// The §14.7 aquifer findings of a model, as (element, reason).
    fn aquifer_findings(inp: &str) -> Vec<(String, &'static str)> {
        validated(inp)
            .1
            .into_iter()
            .filter_map(|v| match v.kind {
                ValidationKind::BadAquiferParameters(why) => Some((v.element, why)),
                _ => None,
            })
            .collect()
    }

    /// Every rule on both sides of its limit: each case changes the valid
    /// aquifer, and names the reasons it must be refused for.
    #[test]
    fn aquifer_parameters_are_refused_outside_their_physical_range() {
        const POR: &str = "porosity must be greater than zero";
        const FC: &str = "field capacity must be below the porosity";
        const WP: &str = "wilting point must be below the field capacity";
        const KSAT: &str = "saturated conductivity must be greater than zero";
        const KSLOPE: &str = "conductivity slope must not be negative";
        const TSLOPE: &str = "tension slope must not be negative";
        const UPPER_EVAP: &str = "upper evaporation fraction must not be negative";
        const LOWER_EVAP: &str = "lower evaporation depth must not be negative";
        const PATTERN: &str = "upper evaporation pattern must be monthly";
        const TABLE: &str = "initial water table must not be below the aquifer bottom";
        const DRY: &str = "initial moisture must not be below the wilting point";
        const WET: &str = "initial moisture must not be above the porosity";

        type Case = (&'static [(usize, &'static str)], &'static [&'static str]);
        let cases: &[Case] = &[
            (&[], &[]),
            (&[(0, "0"), (1, "-0.3"), (2, "-0.2"), (11, "-0.1")], &[POR]),
            (&[(0, "0")], &[POR, FC, WET]),
            (&[(0, "0.30")], &[FC]),
            (&[(0, "0.31")], &[]),
            (&[(1, "0.30")], &[WP]),
            (&[(1, "0.29")], &[]),
            (&[(3, "0")], &[KSAT]),
            (&[(3, "0.0001")], &[]),
            (&[(4, "-0.1")], &[KSLOPE]),
            (&[(4, "0")], &[]),
            (&[(5, "-0.1")], &[TSLOPE]),
            (&[(5, "0")], &[]),
            (&[(6, "-0.01")], &[UPPER_EVAP]),
            (&[(6, "0")], &[]),
            // A fraction above one is not refused, here or by the
            // predecessor.
            (&[(6, "1.5")], &[]),
            (&[(7, "-0.1")], &[LOWER_EVAP]),
            (&[(7, "0")], &[]),
            (&[(10, "79.9")], &[TABLE]),
            (&[(10, "80")], &[]),
            (&[(11, "0.14")], &[DRY]),
            (&[(11, "0.15")], &[]),
            (&[(11, "0.51")], &[WET]),
            (&[(11, "0.5")], &[]),
            // The optional pattern follows the moisture on the line.
            (&[(11, "0.30  MON")], &[]),
            (&[(11, "0.30  DAY")], &[PATTERN]),
            (&[(11, "0.30  HRS")], &[PATTERN]),
            (&[(11, "0.30  WKD")], &[PATTERN]),
        ];
        for (changes, reasons) in cases {
            let mut aquifer = AQUIFER;
            for (column, value) in *changes {
                aquifer[*column] = value;
            }
            let found = aquifer_findings(&aquifer_model(aquifer, "*"));
            assert!(
                found.iter().all(|(element, _)| element == "AQ1"),
                "{changes:?}: {found:?}"
            );
            let found: Vec<_> = found.into_iter().map(|(_, why)| why).collect();
            assert_eq!(&found, reasons, "{changes:?}");
        }
        // The findings refuse the run.
        assert!(ValidationKind::BadAquiferParameters(DRY).is_error());
    }

    /// A parcel's overrides are held to the same rules over the values it
    /// ends up with, and the finding names the parcel.
    #[test]
    fn groundwater_overrides_are_held_to_the_aquifer_rules() {
        // Overrides: threshold elevation, bottom, water table, moisture.
        let cases: &[(&str, &[&str])] = &[
            ("*  *  *  *", &[]),
            ("*  84  86  0.4", &[]),
            // A bottom raised above the aquifer's own water table, and a
            // water table lowered under the aquifer's own bottom.
            (
                "*  86  *  *",
                &["initial water table must not be below the aquifer bottom"],
            ),
            (
                "*  *  79  *",
                &["initial water table must not be below the aquifer bottom"],
            ),
            // The pair moved together is a deeper aquifer, not a fault.
            ("*  70  75  *", &[]),
            (
                "*  *  *  0.1",
                &["initial moisture must not be below the wilting point"],
            ),
            (
                "*  *  *  0.6",
                &["initial moisture must not be above the porosity"],
            ),
        ];
        for (overrides, reasons) in cases {
            let expected: Vec<_> = reasons.iter().map(|r| ("S1".to_string(), *r)).collect();
            let found = aquifer_findings(&aquifer_model(AQUIFER, overrides));
            assert_eq!(found, expected, "{overrides}");
        }
        // An aquifer already at fault is reported once, not again for each
        // parcel that takes its values.
        let mut dry = AQUIFER;
        dry[11] = "0.1";
        let found = aquifer_findings(&aquifer_model(dry, "*"));
        assert_eq!(found.len(), 1, "{found:?}");
        // A parcel that supplies a usable value does not excuse the aquifer.
        let found = aquifer_findings(&aquifer_model(dry, "*  *  *  0.3"));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, "AQ1");
        // Nor does it take the blame for a rule its overrides do not touch.
        let mut drowned = AQUIFER;
        drowned[10] = "79";
        let found = aquifer_findings(&aquifer_model(drowned, "*  *  *  0.3"));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, "AQ1");
    }

    /// The ground is compared with the water table the parcel starts from:
    /// its own where given, the aquifer's otherwise.
    #[test]
    fn ground_is_checked_against_the_water_table_the_parcel_ends_up_with() {
        // The parcel's ground is at 95; the aquifer's bottom is at 80.
        let refused = |aquifer_table: &'static str, overrides: &str| {
            let mut aquifer = AQUIFER;
            aquifer[10] = aquifer_table;
            let (_, v) = validated(&aquifer_model(aquifer, overrides));
            has(&v, "S1", |k| {
                matches!(k, ValidationKind::GroundBelowWaterTable)
            })
        };
        assert!(!refused("85", "*"));
        assert!(refused("96", "*"));
        assert!(!refused("96", "*  *  85  *"), "the override lowers it");
        assert!(refused("85", "*  *  97  *"), "the override raises it");
        assert!(!refused("85", "*  *  95  *"), "level with the ground");
    }

    #[test]
    fn shared_series_ambiguous_outlet_and_ground_water_table() {
        let inp = "\
[OPTIONS]
FLOW_UNITS    CFS
INFILTRATION  HORTON

[RAINGAGES]
G1  INTENSITY  0:10  1.0  TIMESERIES  TS1

[TEMPERATURE]
TIMESERIES  TS1

[SUBCATCHMENTS]
S1  G1  S2  10  25  500  0.5  0
S2  G1  J1  10  25  500  0.5  0

[SUBAREAS]
S1  0.012  0.1  0.05  0.05  25  OUTLET
S2  0.012  0.1  0.05  0.05  25  OUTLET

[INFILTRATION]
S1  3.0  0.5  4  7  0
S2  3.0  0.5  4  7  0

[AQUIFERS]
AQ1  0.5  0.35  0.20  0.10  10  2.0  1.5  14  3.5  80  96  0.30

[GROUNDWATER]
S2  AQ1  J1  95  0.01  1.5  0  0  0  0  0

[JUNCTIONS]
J1  90  4

[OUTFALLS]
O1  88  FREE

[CONDUITS]
C1  J1  O1  400  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.5  0  0  0

[TIMESERIES]
TS1  0:00  1.0
TS1  1:00  0.0
";
        // Rename J1 to S1 upstream? Instead: make an outlet name ambiguous
        // by giving a junction the same name as a parcel.
        let ambiguous = inp.replace(
            "[JUNCTIONS]\nJ1  90  4",
            "[JUNCTIONS]\nJ1  90  4\nS2  89  4",
        );
        let (_, v) = validated(&ambiguous);
        // S1 drains to \"S2\", which is now both a vertex and a parcel.
        assert!(has(&v, "S1", |k| matches!(
            k,
            ValidationKind::AmbiguousParcelOutlet
        )));
        let (_, v) = validated(inp);
        // TS1 feeds both G1 and temperature.
        assert!(has(&v, "G1", |k| matches!(
            k,
            ValidationKind::GageSeriesShared
        )));
        // Ground 95 sits below the water table 96.
        assert!(has(&v, "S2", |k| matches!(
            k,
            ValidationKind::GroundBelowWaterTable
        )));
    }

    #[test]
    fn cyclic_treatment_and_bad_tables_are_fatal() {
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS

[JUNCTIONS]
J1  100  4

[OUTFALLS]
O1  95  FREE

[CONDUITS]
C1  J1  O1  400  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.5  0  0  0

[POLLUTANTS]
TSS   MG/L  0  0  0  0
LEAD  MG/L  0  0  0  0

[TREATMENT]
J1  TSS   R = 0.2 * R_LEAD
J1  LEAD  R = 0.5 * R_TSS

[CURVES]
BAD1  STORAGE  5  100  5  200

[TIMESERIES]
TS2  1:00  1.0
TS2  0:30  2.0
";
        let (_, v) = validated(inp);
        assert!(has(&v, "J1", |k| matches!(
            k,
            ValidationKind::CyclicTreatment
        )));
        assert!(has(&v, "BAD1", |k| matches!(
            k,
            ValidationKind::NonIncreasingCurve
        )));
        assert!(has(&v, "TS2", |k| matches!(
            k,
            ValidationKind::NonIncreasingSeries
        )));
    }

    #[test]
    fn hydrograph_bounds_are_fatal() {
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS

[RAINGAGES]
G1  INTENSITY  1:00  1.0  TIMESERIES  TS1

[JUNCTIONS]
J1  100  4

[OUTFALLS]
O1  95  FREE

[CONDUITS]
C1  J1  O1  400  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.5  0  0  0

[HYDROGRAPHS]
UH1  G1
UH1  ALL  SHORT   0.5  1.0  2.0
UH1  ALL  MEDIUM  0.4  3.0  2.0
UH1  ALL  LONG    0.2  5.0  2.0

[RDII]
J1  UH1  12.5

[TIMESERIES]
TS1  0:00  1.0
TS1  1:00  0.0
";
        let (_, v) = validated(inp);
        // 0.5 + 0.4 + 0.2 = 1.1 > 1.01.
        assert!(has(&v, "UH1", |k| matches!(
            k,
            ValidationKind::ResponseFractionsAboveUnity
        )));
    }

    #[test]
    fn invalid_inlet_placements_are_removed_with_notice() {
        // CB1 rides a street (valid); moving it to a circular sewer is
        // not, and the placement goes away.
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS

[JUNCTIONS]
J1   100  4
SEW  90   8

[OUTFALLS]
O1  95  FREE
O2  85  FREE

[CONDUITS]
GUT1  J1   O1  300  0.016  0  0
SEW1  SEW  O2  300  0.013  0  0

[XSECTIONS]
GUT1  STREET    ST1
SEW1  CIRCULAR  1.5  0  0  0

[STREETS]
ST1  20  0.5  2  0.016  0  0  1

[INLETS]
CB1  GRATE  2  2  P_BAR-50

[INLET_USAGE]
GUT1  CB1  SEW
";
        let (net, v) = validated(inp);
        assert_eq!(net.inlet_usage.len(), 1);
        assert!(v
            .iter()
            .all(|d| !matches!(d.kind, ValidationKind::InletPlacementRemoved)));
        let moved = inp.replace("GUT1  CB1  SEW", "SEW1  CB1  SEW");
        let (net, v) = validated(&moved);
        assert!(net.inlet_usage.is_empty());
        assert!(has(&v, "SEW1", |k| matches!(
            k,
            ValidationKind::InletPlacementRemoved
        )));
    }

    #[test]
    fn a_storage_vertex_behind_a_plug_is_noticed_not_refused() {
        // §7.9 / §14.7: the stormwater-calculator class attaches a
        // cistern to its outfall through a zero-geometry channel that
        // conveys nothing. The predecessor's dynamic-wave branch refuses
        // this; this engine notices it and runs the model.
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS

[STORAGE]
SU1  0  4  0  FUNCTIONAL  0  0  277

[OUTFALLS]
O1  0  FREE

[CONDUITS]
D1  SU1  O1  400  0.01  0  0

[XSECTIONS]
D1  DUMMY  0  0  0  0
";
        let (_, v) = validated(inp);
        let finding = v
            .iter()
            .find(|d| matches!(d.kind, ValidationKind::StorageDummyOutflow))
            .expect("the configuration is noticed");
        assert!(!finding.kind.is_error(), "noticed, never refused");
        // And on a junction the same channel is an ordinary pass-through,
        // with nothing to notice.
        let inp2 = inp.replace(
            "[STORAGE]\nSU1  0  4  0  FUNCTIONAL  0  0  277",
            "[JUNCTIONS]\nSU1  0  4",
        );
        let (_, v2) = validated(&inp2);
        assert!(!has(&v2, "SU1", |k| matches!(
            k,
            ValidationKind::StorageDummyOutflow
        )));
    }

    #[test]
    fn remaining_advisories_fire() {
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS
START_TIME  06:00

[JUNCTIONS]
J1  100  4

[OUTFALLS]
O1  95  TIDAL  TC1

[CONDUITS]
C1  J1  O1  1  0.013  4  0

[XSECTIONS]
C1  CIRCULAR  1.5  0  0  0

[CURVES]
TC1  TIDAL  0  2  6  3  12  2

[PATTERNS]
HR1  HOURLY  1 1 1 1 1 1 1 1 1 1 1 1
HR1          1 1 1 1 1 1 1 1 1 1 1 1

[DWF]
J1  FLOW  0.02  HR1

[CONTROLS]
RULE  MIXED
IF    NODE J1 DEPTH > 2
AND   NODE J1 DEPTH < 4
OR    SIMULATION TIME > 1:00
THEN  CONDUIT C1 STATUS = CLOSED
";
        let (_, v) = validated(inp);
        // A 1 ft channel with a 20 s routing step is a stub.
        assert!(has(&v, "C1", |k| matches!(k, ValidationKind::StubChannel)));
        // One hourly pattern written first is what almost every model
        // does, and is not a finding.
        assert!(!has(&v, "J1", |k| matches!(
            k,
            ValidationKind::DwfPatternDiscarded
        )));
        // AND and OR mix among the premises.
        assert!(has(&v, "MIXED", |k| matches!(
            k,
            ValidationKind::RuleMixesAndOr
        )));
        // A tidal outfall under an 06:00 start.
        assert!(has(&v, "O1", |k| matches!(
            k,
            ValidationKind::TidalCurveClockIndexed
        )));
        // All of these are advisories, none fatal.
        assert!(v.iter().all(|d| !d.kind.is_error()), "{v:?}");
        // A long channel is no stub, and a midnight start quiets the tide.
        let quiet = inp
            .replace(
                "C1  J1  O1  1  0.013  4  0",
                "C1  J1  O1  1000  0.013  4  0",
            )
            .replace("START_TIME  06:00", "START_TIME  00:00");
        let (_, v) = validated(&quiet);
        assert!(!has(&v, "C1", |k| matches!(k, ValidationKind::StubChannel)));
        assert!(!has(&v, "O1", |k| matches!(
            k,
            ValidationKind::TidalCurveClockIndexed
        )));
    }

    #[test]
    fn regulator_shape_rules_are_fatal() {
        let inp = "\
[OPTIONS]
FLOW_UNITS  CFS

[JUNCTIONS]
J1  100  6

[OUTFALLS]
O1  95  FREE

[ORIFICES]
R1  J1  O1  SIDE  0.5  0.65  NO  0

[XSECTIONS]
R1  TRAPEZOIDAL  2  3  1  1
";
        let (_, v) = validated(inp);
        assert!(has(&v, "R1", |k| matches!(
            k,
            ValidationKind::RegulatorShape
        )));
    }

    /// A sanitary-inflow model with `patterns` written after the average.
    fn dwf_model(patterns: &str, extra_patterns: &str) -> String {
        format!(
            "\
[OPTIONS]
FLOW_UNITS  CMS

[JUNCTIONS]
J1  100  4

[OUTFALLS]
O1  95  FREE

[CONDUITS]
C1  J1  O1  100  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.5  0  0  0

[PATTERNS]
MON  MONTHLY  1 2 3 4 5 6 7 8 9 10 11 12
HR1  HOURLY  1 1 1 1 1 1 1 1 1 1 1 1
HR1          1 1 1 1 1 1 1 1 1 1 1 1
{extra_patterns}

[DWF]
J1  FLOW  0.02  {patterns}
"
        )
    }

    #[test]
    fn sanitary_pattern_slots_are_sorted_by_declared_type() {
        // §14.7: the written order carries no meaning. An hourly pattern
        // listed first belongs in the hourly slot, whatever position the
        // line put it in, so evaluation can index slots directly.
        let (net, v) = validated(&dwf_model("HR1  MON", ""));
        let slots = net.dry_weather[0].patterns;
        let kind = |slot: usize| slots[slot].map(|p| net.patterns[p].kind);
        assert_eq!(kind(0), Some(crate::model::PatternKind::Monthly));
        assert_eq!(kind(2), Some(crate::model::PatternKind::Hourly));
        assert_eq!(kind(1), None);
        assert_eq!(kind(3), None);
        // Nothing was lost, so nothing is reported.
        assert!(!has(&v, "J1", |k| matches!(
            k,
            ValidationKind::DwfPatternDiscarded
        )));
    }

    #[test]
    fn a_repeated_pattern_type_keeps_the_later_and_says_so() {
        // The predecessor fills one slot per type, so a second hourly
        // pattern overwrites the first and the first never applies.
        // Multiplying them instead compounds two peaks into one.
        let extra = "HR2  HOURLY  9 9 9 9 9 9 9 9 9 9 9 9
HR2          9 9 9 9 9 9 9 9 9 9 9 9";
        let (net, v) = validated(&dwf_model("HR1  HR2", extra));
        let slots = net.dry_weather[0].patterns;
        let surviving = slots[2].expect("an hourly pattern survives");
        assert_eq!(
            net.patterns[surviving].factors[0], 9.0,
            "the later pattern must be the one that survives"
        );
        assert_eq!(
            slots.iter().flatten().count(),
            1,
            "the discarded pattern must not sit in another slot: {slots:?}"
        );
        assert!(has(&v, "J1", |k| matches!(
            k,
            ValidationKind::DwfPatternDiscarded
        )));
    }
}

#[cfg(test)]
mod spec_constant_tests {
    /// The predecessor's minimum channel elevation change, 0.001 ft,
    /// adopted as file semantics and checked as the conversion rather
    /// than the decimal it produces.
    #[test]
    fn the_minimum_channel_drop_is_a_thousandth_of_a_foot() {
        assert_eq!(0.001 * 0.3048, super::MIN_DELTA_Z);
    }
}
