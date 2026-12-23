// inp_writer — Serialize a `Network` back to EPANET 2.3 INP format.
//
// Internal values are stored in SI units (m, m³/s, W).
// The writer converts them back to the user-declared unit system using `make_ucf`
// (the inverse of what `units::apply_unit_conversion` does on load).
//
// Conversion summary (internal → user):
//   elevation / length  :  internal_m    * ucf.elev        (m → ft/m)
//   pipe diameter       :  internal_m    * ucf.diam        (m → inches/mm)
//   tank/valve diameter :  internal_m    * ucf.elev        (m → ft/m; tank diam uses elev conv)
//   flow / demand       :  internal_m3s  * ucf.flow        (m³/s → gpm/lps/…)
//   pump power          :  internal_W    * ucf.power       (W → HP/kW)
//   bulk/wall coeff     :  internal_per_s * 86400           (per-s → per-day)
//   DW roughness        :  internal_m     * 1000 * ucf.elev (m → mm / milli-ft)
//   minor loss K        :  reverse of K_m = 0.08262*K_v/D⁴ → K_v = K_m*D⁴/0.08262
//   pressure head       :  internal_m    * ucf.pressure    (m → psi/m)
//   valve setting       :  pressure or flow conv (type-dependent)
//   tank elevation INP  :  node.base.elevation - tank.min_level (bottom elevation)
//
// No number is written at a fixed precision. Every converted value goes through
// `num` / `scaled`, which choose the text by reading it back (spec §4.3); a
// value stored without conversion is written with `{}`, which is already the
// shortest text that reads back to the same double.

use std::fmt::Write as _;

use crate::engine_api::model::units::{make_ucf, Ucf};
use crate::engine_api::{
    ActionValue, CurveKind, HeadLossFormula, Link, LinkKind, LinkStatus, LogicOp, MixModel,
    Network, Node, NodeKind, PremiseAttribute, PremiseObject, PremiseOperator, QualityMode,
    ReportSelection, ReportStatus, SimulationOptions, SourceType, StatisticType, TriggerType,
    ValveType, WallOrder,
};

/// Write `network` to EPANET 2.3 INP bytes.
///
/// All values are converted from the internal unit system back to the user unit
/// system declared by `network.options.flow_units`.
pub fn write_inp(network: &Network) -> Vec<u8> {
    let mut out = String::with_capacity(64 * 1024);
    let ucf = make_ucf(network.options.flow_units, network.options.specific_gravity);
    let is_dw = network.options.head_loss_formula == HeadLossFormula::DarcyWeisbach;

    // Build fast lookup tables for 1-based indices → IDs.
    let node_id: Vec<&str> = {
        let mut v = vec![""; network.nodes.len() + 1]; // index 0 unused
        for n in &network.nodes {
            if n.base.index < v.len() {
                v[n.base.index] = &n.base.id;
            }
        }
        v
    };
    // The link table that stood beside it is built by `id_tables` now,
    // for the two sections that were the only things reading it.

    // ── [TITLE] ──────────────────────────────────────────────────────────────
    if !network.title.is_empty() {
        out.push_str("[TITLE]\n");
        for line in &network.title {
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
    }

    // ── [JUNCTIONS] ──────────────────────────────────────────────────────────
    {
        let junctions: Vec<_> = network
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Junction(_)))
            .collect();
        if !junctions.is_empty() {
            out.push_str("[JUNCTIONS]\n");
            out.push_str(";ID               Elev          Demand        Pattern\n");
            for n in &junctions {
                if let NodeKind::Junction(ref j) = n.kind {
                    let elev = scaled(n.base.elevation, ucf.elev);
                    let base_demand =
                        scaled(j.demands.first().map_or(0.0, |d| d.base_demand), ucf.flow);
                    let pattern = j
                        .demands
                        .first()
                        .and_then(|d| d.pattern.as_deref())
                        .unwrap_or("");
                    let _ = writeln!(
                        out,
                        " {:<16} {:>12} {:>12}   {}",
                        n.base.id, elev, base_demand, pattern
                    );
                }
            }
            out.push('\n');
        }
    }

    // ── [RESERVOIRS] ─────────────────────────────────────────────────────────
    {
        let reservoirs: Vec<_> = network
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Reservoir(_)))
            .collect();
        if !reservoirs.is_empty() {
            out.push_str("[RESERVOIRS]\n");
            out.push_str(";ID               Head          Pattern\n");
            for n in &reservoirs {
                if let NodeKind::Reservoir(ref r) = n.kind {
                    let head = scaled(n.base.elevation, ucf.elev);
                    let pattern = r.head_pattern.as_deref().unwrap_or("");
                    let _ = writeln!(out, " {:<16} {:>12}   {}", n.base.id, head, pattern);
                }
            }
            out.push('\n');
        }
    }

    // ── [TANKS] ──────────────────────────────────────────────────────────────
    {
        let tanks: Vec<_> = network
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Tank(_)))
            .collect();
        if !tanks.is_empty() {
            out.push_str("[TANKS]\n");
            out.push_str(";ID               Elevation     InitLevel     MinLevel      MaxLevel      Diameter      MinVol        VolCurve      Overflow\n");
            for n in &tanks {
                if let NodeKind::Tank(ref t) = n.kind {
                    // INP bottom elevation = node elevation (m) − min_level (m)
                    let bottom = tank_bottom(n.base.elevation, t.min_level, &ucf);
                    let init = scaled(t.initial_level, ucf.elev);
                    let min_l = scaled(t.min_level, ucf.elev);
                    let max_l = scaled(t.max_level, ucf.elev);
                    // Tank diameter uses length conversion, not pipe-diameter conv.
                    let diam = scaled(t.diameter, ucf.elev);
                    let min_v = scaled(t.min_volume, ucf.vol);
                    // When the overflow flag must be emitted but there is no
                    // volume curve, fill the VolCurve column with the `*`
                    // placeholder (spec §4.3) so whitespace splitting keeps
                    // YES in the 9th (Overflow) field on re-parse.
                    let vol_curve =
                        t.volume_curve
                            .as_deref()
                            .unwrap_or(if t.overflow { "*" } else { "" });
                    let overflow = if t.overflow { "YES" } else { "" };
                    let _ = writeln!(
                        out,
                        " {:<16} {:>12} {:>12} {:>12} {:>12} {:>12} {:>12}   {:<13} {}",
                        n.base.id, bottom, init, min_l, max_l, diam, min_v, vol_curve, overflow
                    );
                }
            }
            out.push('\n');
        }
    }

    // ── [PIPES] ──────────────────────────────────────────────────────────────
    {
        let pipes: Vec<_> = network
            .links
            .iter()
            .filter(|l| matches!(l.kind, LinkKind::Pipe(_)))
            .collect();
        if !pipes.is_empty() {
            out.push_str("[PIPES]\n");
            out.push_str(";ID               Node1         Node2         Length        Diameter      Roughness     MinorLoss     Status\n");
            for l in &pipes {
                if let LinkKind::Pipe(ref p) = l.kind {
                    let from = node_id.get(l.base.from_node).copied().unwrap_or("");
                    let to = node_id.get(l.base.to_node).copied().unwrap_or("");
                    let len = scaled(p.length, ucf.elev);
                    // Pipe diameter uses pipe-diameter conversion (inches/mm).
                    let diam = scaled(p.diameter, ucf.diam);
                    // DW roughness is in mm (SI) or milli-ft (US); HW is dimensionless.
                    let rough = if is_dw {
                        scaled(p.roughness, 1000.0 * ucf.elev)
                    } else {
                        scaled(p.roughness, 1.0)
                    };
                    let minor = minor_loss(p.minor_loss, diam.read);
                    // Check-valve pipes are always CV status.
                    let status = if p.check_valve {
                        "CV"
                    } else {
                        link_status_str(l.base.initial_status)
                    };
                    let _ = writeln!(
                        out,
                        " {:<16} {:<14} {:<14} {:>12} {:>12} {:>12} {:>12}  {}",
                        l.base.id, from, to, len, diam, rough, minor, status
                    );
                }
            }
            out.push('\n');
        }
    }

    // ── [PUMPS] ──────────────────────────────────────────────────────────────
    {
        let pumps: Vec<_> = network
            .links
            .iter()
            .filter(|l| matches!(l.kind, LinkKind::Pump(_)))
            .collect();
        if !pumps.is_empty() {
            out.push_str("[PUMPS]\n");
            out.push_str(";ID               Node1         Node2         Parameters\n");
            for l in &pumps {
                if let LinkKind::Pump(ref p) = l.kind {
                    let from = node_id.get(l.base.from_node).copied().unwrap_or("");
                    let to = node_id.get(l.base.to_node).copied().unwrap_or("");
                    // Build keyword-value pairs.
                    let mut params = String::new();
                    if let Some(ref curve_id) = p.head_curve {
                        let _ = write!(params, " HEAD {}", curve_id);
                    }
                    if let Some(pw) = p.power {
                        let _ = write!(params, " POWER {}", scaled(pw, ucf.power));
                    }
                    if let Some(speed) = l.base.initial_setting {
                        if speed != 1.0 {
                            let _ = write!(params, " SPEED {}", speed);
                        }
                    }
                    if let Some(ref pat) = p.speed_pattern {
                        let _ = write!(params, " PATTERN {}", pat);
                    }
                    // A pump not yet defined has nothing to say here, and the
                    // reader refuses a line without parameters. State its
                    // speed, which is true of it already (spec §4.3).
                    if params.is_empty() {
                        params.push_str(" SPEED 1");
                    }
                    let _ = writeln!(out, " {:<16} {:<14} {:<14}{}", l.base.id, from, to, params);
                }
            }
            out.push('\n');
        }
    }

    // ── [VALVES] ─────────────────────────────────────────────────────────────
    {
        let valves: Vec<_> = network
            .links
            .iter()
            .filter(|l| matches!(l.kind, LinkKind::Valve(_)))
            .collect();
        if !valves.is_empty() {
            out.push_str("[VALVES]\n");
            out.push_str(";ID               Node1         Node2         Diameter      Type      Setting       MinorLoss\n");
            for l in &valves {
                if let LinkKind::Valve(ref v) = l.kind {
                    let from = node_id.get(l.base.from_node).copied().unwrap_or("");
                    let to = node_id.get(l.base.to_node).copied().unwrap_or("");
                    let diam = scaled(v.diameter, ucf.diam);
                    let vtype = valve_type_str(v.valve_type);
                    // Setting: convert back to user units depending on type.
                    let setting = scaled(
                        l.base.initial_setting.unwrap_or(0.0),
                        setting_factor(Some(l), &ucf),
                    );
                    // GPV: the Setting column holds the head-loss curve ID, not
                    // a number (spec §4.3); the reader parses it as a curve ref.
                    let setting_str = match (v.valve_type, v.curve.as_deref()) {
                        (ValveType::Gpv, Some(curve_id)) => curve_id.to_string(),
                        _ => setting.to_string(),
                    };
                    let minor = minor_loss(v.minor_loss, diam.read);
                    // PCV: the loss-ratio curve ID is the optional 8th column.
                    let pcv_curve = match (v.valve_type, v.curve.as_deref()) {
                        (ValveType::Pcv, Some(curve_id)) => format!("  {}", curve_id),
                        _ => String::new(),
                    };
                    let _ = writeln!(
                        out,
                        " {:<16} {:<14} {:<14} {:>12} {:<8} {:>12} {:>12}{}",
                        l.base.id, from, to, diam, vtype, setting_str, minor, pcv_curve
                    );
                }
            }
            out.push('\n');
        }
    }

    // ── [TAGS] ───────────────────────────────────────────────────────────────
    if !network.node_tags.is_empty() || !network.link_tags.is_empty() {
        out.push_str("[TAGS]\n");
        for n in &network.nodes {
            if let Some(tag) = network.node_tags.get(&n.base.id) {
                let _ = writeln!(out, " NODE  {:<16} {}", n.base.id, tag);
            }
        }
        for l in &network.links {
            if let Some(tag) = network.link_tags.get(&l.base.id) {
                let _ = writeln!(out, " LINK  {:<16} {}", l.base.id, tag);
            }
        }
        out.push('\n');
    }

    // ── [DEMANDS] ────────────────────────────────────────────────────────────
    // Junctions with ≥ 2 demand categories emit ALL categories here, including
    // the first (which also lives in [JUNCTIONS]). The reader's EPANET
    // semantics make the first [DEMANDS] line REPLACE the [JUNCTIONS]-derived
    // category and subsequent lines APPEND, so the same category list is
    // reconstructed (spec §4.3). Single-category junctions stay
    // [JUNCTIONS]-only.
    {
        let mut any = false;
        for n in &network.nodes {
            if let NodeKind::Junction(ref j) = n.kind {
                if j.demands.len() > 1 {
                    any = true;
                    break;
                }
            }
        }
        if any {
            out.push_str("[DEMANDS]\n");
            out.push_str(";Junction        Demand        Pattern       Category\n");
            for n in &network.nodes {
                if let NodeKind::Junction(ref j) = n.kind {
                    if j.demands.len() < 2 {
                        continue;
                    }
                    for d in &j.demands {
                        let demand = scaled(d.base_demand, ucf.flow);
                        let pattern = d.pattern.as_deref().unwrap_or("");
                        // The category name is the 4th whitespace-delimited
                        // field; with an empty Pattern column it would shift
                        // into the pattern position, so it is only written
                        // when a pattern is present (spec §4.3).
                        let name = if pattern.is_empty() {
                            ""
                        } else {
                            d.name.as_deref().unwrap_or("")
                        };
                        let _ = writeln!(
                            out,
                            " {:<16} {:>12}   {:<13} {}",
                            n.base.id, demand, pattern, name
                        );
                    }
                }
            }
            out.push('\n');
        }
    }

    // ── [STATUS] ─────────────────────────────────────────────────────────────
    // Only emit links that are explicitly Closed (pipes) or have a pump/valve
    // that differs from the default Open status.
    {
        let mut status_lines: Vec<String> = Vec::new();
        for l in &network.links {
            match &l.kind {
                LinkKind::Pipe(_) => {
                    if l.base.initial_status == LinkStatus::Closed {
                        status_lines.push(format!(" {:<16} Closed", l.base.id));
                    }
                }
                LinkKind::Pump(_) => {
                    if l.base.initial_status == LinkStatus::Closed {
                        status_lines.push(format!(" {:<16} Closed", l.base.id));
                    }
                }
                LinkKind::Valve(_) => {
                    // Valves default to Active; only emit if explicitly Open/Closed.
                    match l.base.initial_status {
                        LinkStatus::Open => status_lines.push(format!(" {:<16} Open", l.base.id)),
                        LinkStatus::Closed => {
                            status_lines.push(format!(" {:<16} Closed", l.base.id))
                        }
                        _ => {}
                    }
                }
            }
        }
        if !status_lines.is_empty() {
            out.push_str("[STATUS]\n");
            out.push_str(";ID               Status\n");
            for line in status_lines {
                out.push_str(&line);
                out.push('\n');
            }
            out.push('\n');
        }
    }

    // ── [PATTERNS] ───────────────────────────────────────────────────────────
    if !network.patterns.is_empty() {
        out.push_str("[PATTERNS]\n");
        out.push_str(";ID               Multipliers\n");
        for pat in &network.patterns {
            // Write 6 factors per line.
            let chunks: Vec<_> = pat.factors.chunks(6).collect();
            for chunk in chunks.iter() {
                let vals: Vec<String> = chunk.iter().map(f64::to_string).collect();
                let _ = writeln!(out, " {:<16} {}", pat.id, vals.join("   "));
            }
        }
        out.push('\n');
    }

    // ── [CURVES] ─────────────────────────────────────────────────────────────
    if !network.curves.is_empty() {
        out.push_str("[CURVES]\n");
        out.push_str(";ID               X-Value       Y-Value\n");
        for curve in &network.curves {
            // Emit a type comment for known curve kinds.
            let kind_comment = match curve.kind {
                CurveKind::PumpHead => Some(";PUMP"),
                CurveKind::PumpEfficiency => Some(";EFFICIENCY"),
                CurveKind::TankVolume => Some(";VOLUME"),
                CurveKind::GpvHeadloss => Some(";HEADLOSS"),
                _ => None,
            };
            if let Some(cmt) = kind_comment {
                let _ = writeln!(out, "{}", cmt);
            }
            for pt in &curve.points {
                // Convert back from internal to user units per curve kind.
                let (kx, ky) = match curve.kind {
                    CurveKind::PumpHead => (ucf.flow, ucf.elev),
                    CurveKind::PumpEfficiency => (ucf.flow, 1.0),
                    CurveKind::TankVolume => (ucf.elev, ucf.vol),
                    CurveKind::GpvHeadloss => (ucf.flow, ucf.elev),
                    _ => (1.0, 1.0),
                };
                let (xu, yu) = (scaled(pt.x, kx), scaled(pt.y, ky));
                let _ = writeln!(out, " {:<16} {:>12} {:>12}", curve.id, xu, yu);
            }
        }
        out.push('\n');
    }

    // ── [CONTROLS] ───────────────────────────────────────────────────────────
    if !network.controls.is_empty() {
        out.push_str("[CONTROLS]\n");
        for statement in control_statements(network) {
            // Empty means the section has no grammar for that control,
            // which is a control to leave out rather than one to write
            // blank. `control_statements` keeps the slot so its caller
            // can still say *which* control that was.
            if !statement.is_empty() {
                let _ = writeln!(out, " {statement}");
            }
        }
        out.push('\n');
    }

    // ── [RULES] ──────────────────────────────────────────────────────────────
    if !network.rules.is_empty() {
        out.push_str("[RULES]\n");
        for (ri, clauses) in rule_statements(network).into_iter().enumerate() {
            // The header is the writer's own: the reader keeps no name
            // for a rule, so one is numbered from its position here and
            // is not part of the rule itself.
            let _ = writeln!(out, " RULE R{}", ri + 1);
            for clause in clauses {
                let _ = writeln!(out, " {clause}");
            }
            out.push('\n');
        }
        out.push('\n');
    }

    // ── [ENERGY] ─────────────────────────────────────────────────────────────
    {
        let opts = &network.options;
        let mut energy_lines: Vec<String> = Vec::new();
        let default_eff = scaled(opts.energy_efficiency, 100.0); // fraction → %
        let engine_default = SimulationOptions::default().energy_efficiency;
        if !default_eff.is_default(opts.energy_efficiency, engine_default) {
            energy_lines.push(format!(" Global Efficiency   {}", default_eff));
        }
        if opts.energy_price > 0.0 {
            energy_lines.push(format!(" Global Price        {}", opts.energy_price));
        }
        if let Some(ref pat) = opts.energy_price_pattern {
            energy_lines.push(format!(" Global Pattern      {}", pat));
        }
        if opts.peak_demand_charge > 0.0 {
            energy_lines.push(format!(" Demand Charge       {}", opts.peak_demand_charge));
        }
        // Per-pump energy parameters.
        for l in &network.links {
            if let LinkKind::Pump(ref p) = l.kind {
                if let Some(price) = p.energy_price {
                    energy_lines.push(format!(" Pump  {}  Price  {}", l.base.id, price));
                }
                if let Some(ref pat) = p.price_pattern {
                    energy_lines.push(format!(" Pump  {}  Pattern  {}", l.base.id, pat));
                }
                if let Some(ref eff) = p.efficiency_curve {
                    energy_lines.push(format!(" Pump  {}  Efficiency  {}", l.base.id, eff));
                }
            }
        }
        if !energy_lines.is_empty() {
            out.push_str("[ENERGY]\n");
            for line in energy_lines {
                out.push_str(&line);
                out.push('\n');
            }
            out.push('\n');
        }
    }

    // ── [REACTIONS] ──────────────────────────────────────────────────────────
    {
        let opts = &network.options;
        let mut rxn_lines: Vec<String> = Vec::new();
        // Wall-type coefficients carry a wall-order-dependent length factor on
        // disk (quality spec §6.5.2). Apply the exact inverse of the read
        // conversion in units.rs (order 1: /86400/ucf.elev; order 0:
        // /86400*ucf.elev²) so values are stable across save/load cycles.
        let wall_to_user = |kw: f64| match opts.wall_order {
            WallOrder::One => scaled(kw, 86400.0 * ucf.elev),
            WallOrder::Zero => num(
                kw,
                |kw| kw * 86400.0 / ucf.elev.powi(2),
                |kw| kw / 86400.0 * ucf.elev.powi(2),
            ),
        };
        if opts.bulk_order != 1.0 {
            rxn_lines.push(format!(" Order Bulk   {}", opts.bulk_order));
        }
        if opts.tank_order != 1.0 {
            rxn_lines.push(format!(" Order Tank   {}", opts.tank_order));
        }
        if opts.wall_order != WallOrder::One {
            rxn_lines.push(format!(
                " Order Wall   {}",
                match opts.wall_order {
                    WallOrder::Zero => 0,
                    WallOrder::One => 1,
                }
            ));
        }
        if opts.bulk_coeff != 0.0 {
            rxn_lines.push(format!(
                " Global Bulk  {}",
                scaled(opts.bulk_coeff, 86400.0)
            ));
        }
        if opts.wall_coeff != 0.0 {
            rxn_lines.push(format!(" Global Wall  {}", wall_to_user(opts.wall_coeff)));
        }
        if opts.conc_limit != 0.0 {
            rxn_lines.push(format!(" Limiting Potential  {}", opts.conc_limit));
        }
        if opts.roughness_reaction_factor != 0.0 {
            // Shares kw's dimensions, so the same inverse conversion applies.
            rxn_lines.push(format!(
                " Roughness Correlation  {}",
                wall_to_user(opts.roughness_reaction_factor)
            ));
        }
        // Per-pipe reactions.
        for l in &network.links {
            if let LinkKind::Pipe(ref p) = l.kind {
                if let Some(kb) = p.bulk_coeff {
                    rxn_lines.push(format!(" Bulk  {:<16} {}", l.base.id, scaled(kb, 86400.0)));
                }
                if let Some(kw) = p.wall_coeff {
                    rxn_lines.push(format!(" Wall  {:<16} {}", l.base.id, wall_to_user(kw)));
                }
            }
        }
        // Per-tank reactions.
        for n in &network.nodes {
            if let NodeKind::Tank(ref t) = n.kind {
                if t.bulk_coeff != 0.0 {
                    rxn_lines.push(format!(
                        " Tank  {:<16} {}",
                        n.base.id,
                        scaled(t.bulk_coeff, 86400.0)
                    ));
                }
            }
        }
        if !rxn_lines.is_empty() {
            out.push_str("[REACTIONS]\n");
            for line in rxn_lines {
                out.push_str(&line);
                out.push('\n');
            }
            out.push('\n');
        }
    }

    // ── [SOURCES] ────────────────────────────────────────────────────────────
    {
        let sources: Vec<_> = network
            .nodes
            .iter()
            .filter(|n| n.source.is_some())
            .collect();
        if !sources.is_empty() {
            out.push_str("[SOURCES]\n");
            out.push_str(";Node             Type          Quality       Pattern\n");
            for n in &sources {
                if let Some(ref src) = n.source {
                    let src_type = match src.kind {
                        SourceType::Concentration => "CONCEN",
                        SourceType::Mass => "MASS",
                        SourceType::Setpoint => "SETPOINT",
                        SourceType::FlowPaced => "FLOWPACED",
                    };
                    let pattern = src.pattern.as_deref().unwrap_or("");
                    let _ = writeln!(
                        out,
                        " {:<16} {:<14} {:>12}   {}",
                        n.base.id, src_type, src.base_value, pattern
                    );
                }
            }
            out.push('\n');
        }
    }

    // ── [MIXING] ─────────────────────────────────────────────────────────────
    {
        // Only non-default entries are written (spec §4.3): the default is
        // CSTR with mix_fraction 1.0 — the PARSER's default fraction when the
        // column is absent (not 0.0, which made this filter match every tank).
        let non_default: Vec<_> = network
            .nodes
            .iter()
            .filter(|n| {
                if let NodeKind::Tank(ref t) = n.kind {
                    t.mix_model != MixModel::Cstr || t.mix_fraction != 1.0
                } else {
                    false
                }
            })
            .collect();
        if !non_default.is_empty() {
            out.push_str("[MIXING]\n");
            out.push_str(";Tank             Model         Fraction\n");
            for n in &non_default {
                if let NodeKind::Tank(ref t) = n.kind {
                    let model_str = match t.mix_model {
                        MixModel::Cstr => "MIXED",
                        MixModel::TwoCompartment => "2COMP",
                        MixModel::Fifo => "FIFO",
                        MixModel::Lifo => "LIFO",
                    };
                    // Fraction column: always for 2COMP, and for any other
                    // model whenever it differs from the parser default 1.0
                    // so an explicitly-parsed fraction survives (spec §4.3).
                    if t.mix_model == MixModel::TwoCompartment || t.mix_fraction != 1.0 {
                        let _ = writeln!(
                            out,
                            " {:<16} {:<14} {}",
                            n.base.id, model_str, t.mix_fraction
                        );
                    } else {
                        let _ = writeln!(out, " {:<16} {}", n.base.id, model_str);
                    }
                }
            }
            out.push('\n');
        }
    }

    // ── [EMITTERS] ───────────────────────────────────────────────────────────
    {
        let emitters: Vec<_> = network
            .nodes
            .iter()
            .filter(|n| {
                if let NodeKind::Junction(ref j) = n.kind {
                    j.emitter_coeff > 0.0
                } else {
                    false
                }
            })
            .collect();
        if !emitters.is_empty() {
            out.push_str("[EMITTERS]\n");
            out.push_str(";Junction        Flow Coefficient\n");
            for n in &emitters {
                if let NodeKind::Junction(ref j) = n.kind {
                    // Reverse the emitter conversion:
                    // internal = ucf_emit / C^qexp  →  C = (ucf_emit / internal)^emitter_exp
                    let qexp = 1.0 / j.emitter_exp;
                    let ucf_emit = ucf.flow.powf(qexp) / ucf.pressure;
                    let coeff = num(
                        j.emitter_coeff,
                        |k| (ucf_emit / k).powf(j.emitter_exp),
                        |c| ucf_emit / c.powf(qexp),
                    );
                    let _ = writeln!(out, " {:<16} {:>12}", n.base.id, coeff);
                }
            }
            out.push('\n');
        }
    }

    // ── [LEAKAGE] ────────────────────────────────────────────────────────────
    // FAVAD coefficients are stored internally as per-pipe discharge
    // coefficients K1/K2; write back the on-disk C1/C2 values (mm² per 100 ft
    // of pipe) by inverting the load conversion (spec §4.3, units.rs):
    //   K1 = Cd·sqrt(2g) · 1e-6 · C1 · (L/30.48)
    //   K2 = Cd·sqrt(2g) · 1e-6 · C2 · (L/30.48)
    {
        let mut leak_lines: Vec<String> = Vec::new();
        for l in &network.links {
            if let LinkKind::Pipe(ref p) = l.kind {
                if (p.leak_coeff_1 > 0.0 || p.leak_coeff_2 > 0.0) && p.length > 0.0 {
                    const CD_SQRT2G: f64 = 2.65734; // Cd·sqrt(2g), Cd = 0.6 (SI)

                    // The length the reader will have, in metres.
                    let len_100ft = scaled(p.length, ucf.elev).read / 30.48;
                    let coeff = |k: f64| {
                        num(
                            k,
                            |k| k / (CD_SQRT2G * 1e-6 * len_100ft),
                            |c| CD_SQRT2G * 1e-6 * c * len_100ft,
                        )
                    };
                    let (c1, c2) = (coeff(p.leak_coeff_1), coeff(p.leak_coeff_2));
                    leak_lines.push(format!(" {:<16} {:>12} {:>12}", l.base.id, c1, c2));
                }
            }
        }
        if !leak_lines.is_empty() {
            out.push_str("[LEAKAGE]\n");
            out.push_str(";Pipe             Coeff1        Coeff2\n");
            for line in leak_lines {
                out.push_str(&line);
                out.push('\n');
            }
            out.push('\n');
        }
    }

    // ── [QUALITY] ────────────────────────────────────────────────────────────
    {
        let non_zero: Vec<_> = network
            .nodes
            .iter()
            .filter(|n| n.base.initial_quality != 0.0)
            .collect();
        if !non_zero.is_empty() {
            out.push_str("[QUALITY]\n");
            out.push_str(";Node             InitQuality\n");
            for n in &non_zero {
                let _ = writeln!(out, " {:<16} {:>12}", n.base.id, n.base.initial_quality);
            }
            out.push('\n');
        }
    }

    // ── [OPTIONS] ────────────────────────────────────────────────────────────
    {
        out.push_str("[OPTIONS]\n");
        let opts = &network.options;
        let _ = writeln!(out, " Units           {}", flow_units_str(opts.flow_units));
        let _ = writeln!(
            out,
            " Headloss        {}",
            match opts.head_loss_formula {
                HeadLossFormula::HazenWilliams => "H-W",
                HeadLossFormula::DarcyWeisbach => "D-W",
                HeadLossFormula::ChezyManning => "C-M",
            }
        );
        if opts.specific_gravity != 1.0 {
            let _ = writeln!(out, " Specific Gravity {}", opts.specific_gravity);
        }
        // Viscosity / diffusivity: written as EPANET relative multipliers of
        // the reference constants when non-default (spec §4.3). The reader
        // treats values above its magnitude thresholds as multipliers of
        // these same constants.
        const VISCOS: f64 = 1.022e-6; // m²/s (reader reference, units.rs)
        const DIFFUS: f64 = 1.208e-9; // m²/s (reader reference, units.rs)
        let viscosity = num(opts.viscosity, |v| v / VISCOS, |m| m * VISCOS);
        if !viscosity.is_default(opts.viscosity, VISCOS) {
            let _ = writeln!(out, " Viscosity       {}", viscosity);
        }
        let diffusivity = num(opts.diffusivity, |d| d / DIFFUS, |m| m * DIFFUS);
        if !diffusivity.is_default(opts.diffusivity, DIFFUS) {
            let _ = writeln!(out, " Diffusivity     {}", diffusivity);
        }
        let _ = writeln!(out, " Trials          {}", opts.max_iter);
        let _ = writeln!(out, " Accuracy        {}", opts.flow_tol);
        // Status-transition tolerances: written when non-default with the
        // exact inverse of the reader's unit conversion (HTOL/QTOL are divided
        // by the elevation/flow factor at load; RQTOL is stored raw).
        //
        // "Non-default" is asked of the engine rather than of three literals
        // repeated here. Held as literals, the same numbers lived in two
        // crates with nothing checking they agreed, and a default changed in
        // one place would have silently altered every file written by the
        // other: emitting HTOL for a model that had never set it, or omitting
        // it for one that had.
        let defaults = SimulationOptions::default();
        let head_tol = scaled(opts.head_tol, ucf.elev);
        if !head_tol.is_default(opts.head_tol, defaults.head_tol) {
            let _ = writeln!(out, " HTOL            {}", head_tol);
        }
        let flow_change_tol = scaled(opts.flow_change_tol, ucf.flow);
        if !flow_change_tol.is_default(opts.flow_change_tol, defaults.flow_change_tol) {
            let _ = writeln!(out, " QTOL            {}", flow_change_tol);
        }
        if opts.rq_tol != defaults.rq_tol {
            let _ = writeln!(out, " RQTOL           {}", opts.rq_tol);
        }
        if opts.head_error_limit > 0.0 {
            let _ = writeln!(
                out,
                " HEADERROR       {}",
                scaled(opts.head_error_limit, ucf.elev)
            );
        }
        if opts.flow_change_limit > 0.0 {
            let _ = writeln!(
                out,
                " FLOWCHANGE      {}",
                scaled(opts.flow_change_limit, ucf.flow)
            );
        }
        if opts.damp_limit > 0.0 {
            let _ = writeln!(out, " DAMPLIMIT       {}", opts.damp_limit);
        }
        let _ = writeln!(
            out,
            " Unbalanced      {}",
            if opts.extra_iter < 0 {
                "STOP".to_string()
            } else {
                format!("CONTINUE {}", opts.extra_iter)
            }
        );
        let demand_model_str = match opts.demand_model {
            crate::engine_api::DemandModel::DemandDriven => "DDA",
            crate::engine_api::DemandModel::PressureDriven => "PDA",
        };
        let _ = writeln!(out, " Demand Model    {}", demand_model_str);
        if opts.demand_multiplier != 1.0 {
            let _ = writeln!(out, " Demand Multiplier {}", opts.demand_multiplier);
        }
        if let Some(ref pat) = opts.default_pattern {
            // EPANET keyword is `PATTERN <id>` (spec §4.3); the reader does not
            // recognise a "Default Pattern" spelling.
            let _ = writeln!(out, " Pattern         {}", pat);
        }
        if opts.demand_model == crate::engine_api::DemandModel::PressureDriven {
            let _ = writeln!(
                out,
                " Minimum Pressure {}",
                scaled(opts.pda_min_pressure, ucf.pressure)
            );
            let _ = writeln!(
                out,
                " Required Pressure {}",
                scaled(opts.pda_required_pressure, ucf.pressure)
            );
            let _ = writeln!(out, " Pressure Exponent {}", opts.pda_pressure_exponent);
        }
        // Quality.
        match opts.quality_mode {
            QualityMode::None => {
                let _ = writeln!(out, " Quality         None");
            }
            QualityMode::Chemical => {
                if opts.chem_name.is_empty() {
                    let _ = writeln!(out, " Quality         Chemical");
                } else {
                    let _ = writeln!(
                        out,
                        " Quality         {} {}",
                        opts.chem_name, opts.chem_units
                    );
                }
            }
            QualityMode::Age => {
                let _ = writeln!(out, " Quality         Age");
            }
            QualityMode::Trace => {
                let trace = opts.trace_node.as_deref().unwrap_or("");
                let _ = writeln!(out, " Quality         Trace {}", trace);
            }
        }
        if opts.quality_tolerance != 0.01 {
            let _ = writeln!(out, " Tolerance       {}", opts.quality_tolerance);
        }
        // Emitter exponent: a single global value in INP, applied to every
        // junction at load time. Emit it (from the junctions' shared value)
        // when it differs from the default 0.5.
        let emitter_exp = network.nodes.iter().find_map(|n| match &n.kind {
            NodeKind::Junction(j) => Some(j.emitter_exp),
            _ => None,
        });
        if let Some(exp) = emitter_exp {
            if exp != 0.5 {
                let _ = writeln!(out, " Emitter Exponent {}", exp);
            }
        }
        // Emitter backflow: reader default is YES; only NO needs writing.
        if !opts.emitter_backflow {
            let _ = writeln!(out, " BACKFLOW ALLOWED NO");
        }
        if opts.check_freq != 2 {
            let _ = writeln!(out, " CHECKFREQ       {}", opts.check_freq);
        }
        if opts.max_check != 10 {
            let _ = writeln!(out, " MAXCHECK        {}", opts.max_check);
        }
        out.push('\n');
    }

    // ── [TIMES] ──────────────────────────────────────────────────────────────
    {
        out.push_str("[TIMES]\n");
        let opts = &network.options;
        let _ = writeln!(
            out,
            " Duration           {}",
            fmt_duration_hm(opts.duration)
        );
        let _ = writeln!(
            out,
            " Hydraulic Timestep {}",
            fmt_duration_hm(opts.hyd_step)
        );
        let _ = writeln!(
            out,
            " Quality Timestep   {}",
            fmt_duration_hm(opts.qual_step)
        );
        let _ = writeln!(
            out,
            " Report Timestep    {}",
            fmt_duration_hm(opts.report_step)
        );
        if opts.report_start > 0.0 {
            let _ = writeln!(
                out,
                " Report Start       {}",
                fmt_duration_hm(opts.report_start)
            );
        }
        // Compare against the READER default (3600 s), not the hydraulic
        // step: a non-default pattern step equal to the hydraulic step would
        // otherwise be dropped and revert to 3600 s on re-parse (spec §4.3).
        if opts.pattern_step != 3600.0 {
            let _ = writeln!(
                out,
                " Pattern Timestep   {}",
                fmt_duration_hm(opts.pattern_step)
            );
        }
        if opts.pattern_start > 0.0 {
            let _ = writeln!(
                out,
                " Pattern Start      {}",
                fmt_duration_hm(opts.pattern_start)
            );
        }
        // Always written: the reader default is derived from the hydraulic
        // timestep and cannot be reconstructed reliably (spec §4.3).
        let _ = writeln!(
            out,
            " Rule Timestep      {}",
            fmt_duration_hm(opts.rule_timestep)
        );
        if clock_seconds(opts.start_clocktime) != 0 {
            let _ = writeln!(
                out,
                " Start Clocktime    {}",
                fmt_clocktime(opts.start_clocktime)
            );
        }
        if opts.statistic != StatisticType::Series {
            let stat_str = match opts.statistic {
                StatisticType::Average => "AVERAGE",
                StatisticType::Minimum => "MINIMUM",
                StatisticType::Maximum => "MAXIMUM",
                StatisticType::Range => "RANGE",
                StatisticType::Series => "NONE",
            };
            let _ = writeln!(out, " Statistic          {}", stat_str);
        }
        out.push('\n');
    }

    // ── [REPORT] ─────────────────────────────────────────────────────────────
    {
        let rep = &network.report;
        let mut rep_lines: Vec<String> = Vec::new();
        if rep.page_size > 0 {
            rep_lines.push(format!(" Pagesize   {}", rep.page_size));
        }
        let status_str = match rep.status {
            ReportStatus::No => None,
            ReportStatus::Yes => Some("Yes"),
            ReportStatus::Full => Some("Full"),
        };
        if let Some(s) = status_str {
            rep_lines.push(format!(" Status     {}", s));
        }
        if !rep.summary {
            rep_lines.push(" Summary    No".to_string());
        }
        if !rep.messages {
            rep_lines.push(" Messages   No".to_string());
        }
        if rep.energy {
            rep_lines.push(" Energy     Yes".to_string());
        }
        let nodes_str = match &rep.nodes {
            ReportSelection::None => None,
            ReportSelection::All => Some("ALL".to_string()),
            ReportSelection::Some(ids) => Some(ids.join(" ")),
        };
        if let Some(s) = nodes_str {
            rep_lines.push(format!(" Nodes      {}", s));
        }
        let links_str = match &rep.links {
            ReportSelection::None => None,
            ReportSelection::All => Some("ALL".to_string()),
            ReportSelection::Some(ids) => Some(ids.join(" ")),
        };
        if let Some(s) = links_str {
            rep_lines.push(format!(" Links      {}", s));
        }
        if let Some(ref file) = rep.file {
            rep_lines.push(format!(" File       {}", file));
        }
        // Per-field options (spec §4.3), in sorted field-name order so the
        // output is deterministic (the map has no iteration order).
        let mut field_names: Vec<&String> = rep.fields.keys().collect();
        field_names.sort();
        for fname in field_names {
            let f = &rep.fields[fname];
            rep_lines.push(format!(
                " {:<10} {}",
                fname,
                if f.enabled { "Yes" } else { "No" }
            ));
            if let Some(p) = f.precision {
                rep_lines.push(format!(" {:<10} Precision {}", fname, p));
            }
            if let Some(v) = f.below {
                rep_lines.push(format!(" {:<10} Below {}", fname, v));
            }
            if let Some(v) = f.above {
                rep_lines.push(format!(" {:<10} Above {}", fname, v));
            }
        }
        if !rep_lines.is_empty() {
            out.push_str("[REPORT]\n");
            for line in rep_lines {
                out.push_str(&line);
                out.push('\n');
            }
            out.push('\n');
        }
    }

    // ── [COORDINATES] ────────────────────────────────────────────────────────
    if !network.coordinates.is_empty() {
        out.push_str("[COORDINATES]\n");
        out.push_str(";Node             X-Coord       Y-Coord\n");
        for n in &network.nodes {
            if let Some(&(x, y)) = network.coordinates.get(&n.base.id) {
                let _ = writeln!(out, " {:<16} {:>16} {:>16}", n.base.id, x, y);
            }
        }
        out.push('\n');
    }

    // ── [VERTICES] ───────────────────────────────────────────────────────────
    if !network.vertices.is_empty() {
        out.push_str("[VERTICES]\n");
        out.push_str(";Link             X-Coord       Y-Coord\n");
        for l in &network.links {
            if let Some(pts) = network.vertices.get(&l.base.id) {
                for &(x, y) in pts {
                    let _ = writeln!(out, " {:<16} {:>16} {:>16}", l.base.id, x, y);
                }
            }
        }
        out.push('\n');
    }

    out.push_str("[END]\n");
    out.into_bytes()
}

// ── Controls and rules, as statements ─────────────────────────────────────────
//
// Both sections are language rather than columns, so the only faithful
// rendering of one is the one the writer emits. They are published here
// so a caller that wants to *show* a control has the writer's answer
// instead of a second one: a display that formatted its own would be a
// second implementation of the valve-setting and grade conversions, and
// those are exactly where the mistakes live.

/// The 1-based index → id lookup the two sections need.
///
/// Built once per call rather than per statement: a model may hold
/// thousands of controls, and rebuilding the table inside the loop would
/// make writing them quadratic in the size of the network.
fn id_tables(network: &Network) -> (Vec<&str>, Vec<&str>) {
    let mut nodes = vec![""; network.nodes.len() + 1]; // index 0 unused
    for n in &network.nodes {
        if n.base.index < nodes.len() {
            nodes[n.base.index] = &n.base.id;
        }
    }
    let mut links = vec![""; network.links.len() + 1];
    for l in &network.links {
        if l.base.index < links.len() {
            links[l.base.index] = &l.base.id;
        }
    }
    (nodes, links)
}

/// Every simple control as its `[CONTROLS]` statement, without the
/// leading space the section indents by.
///
/// **Aligned with `network.controls` by position.** A control naming
/// neither a status nor a setting is a statement the section has no
/// grammar for, and yields an empty string rather than being dropped —
/// so index `i` is control `i` whatever the model holds. The writer
/// skips the empties; a caller showing one control needs to know which
/// control it is looking at.
pub fn control_statements(network: &Network) -> Vec<String> {
    let ucf = make_ucf(network.options.flow_units, network.options.specific_gravity);
    let (node_id, link_id) = id_tables(network);
    network
        .controls
        .iter()
        .map(|ctrl| {
            let link_id_str = link_id.get(ctrl.link).copied().unwrap_or("?");
            // Action part.
            let action_str = match (ctrl.action_status, ctrl.action_setting) {
                (Some(LinkStatus::Open), _) => "OPEN".to_string(),
                (Some(LinkStatus::Closed), _) => "CLOSED".to_string(),
                (_, Some(s)) => {
                    let link = network.links.get(ctrl.link.saturating_sub(1));
                    scaled(s, setting_factor(link, &ucf)).to_string()
                }
                _ => return String::new(),
            };

            let trigger_str = match ctrl.trigger_type {
                TriggerType::Timer => {
                    let secs = ctrl.trigger_time.unwrap_or(0.0);
                    format!("AT TIME {}", fmt_duration_hm(secs))
                }
                TriggerType::TimeOfDay => {
                    let secs = ctrl.trigger_time.unwrap_or(0.0);
                    format!("AT CLOCKTIME {}", fmt_clocktime(secs))
                }
                TriggerType::HiLevel | TriggerType::LowLevel => {
                    let node_idx = ctrl.trigger_node.unwrap_or(0);
                    let node_id_str = node_id.get(node_idx).copied().unwrap_or("?");
                    let dir = if ctrl.trigger_type == TriggerType::HiLevel {
                        "ABOVE"
                    } else {
                        "BELOW"
                    };
                    let grade = trigger_grade(
                        ctrl.trigger_grade.unwrap_or(0.0),
                        network.nodes.get(node_idx.saturating_sub(1)),
                        &ucf,
                    );
                    format!("IF NODE {} {} {}", node_id_str, dir, grade)
                }
            };

            let suffix = if ctrl.enabled { "" } else { " DISABLED" };
            format!("LINK {link_id_str} {action_str} {trigger_str}{suffix}")
        })
        .collect()
}

/// Every rule as its `[RULES]` clause lines, without the `RULE` header
/// and without the leading space the section indents by.
///
/// Aligned with `network.rules` by position. The header is left out
/// because it is not part of the rule: the reader keeps no name, so the
/// writer numbers one from its position and a display is free to say
/// where it sits in its own words.
pub fn rule_statements(network: &Network) -> Vec<Vec<String>> {
    let ucf = make_ucf(network.options.flow_units, network.options.specific_gravity);
    let (node_id, link_id) = id_tables(network);
    network
        .rules
        .iter()
        .map(|rule| {
            let mut clauses = Vec::new();
            for (pi, prem) in rule.premises.iter().enumerate() {
                let connective = if pi == 0 {
                    "IF"
                } else {
                    match prem.connective {
                        Some(LogicOp::And) | None => "AND",
                        Some(LogicOp::Or) => "OR",
                    }
                };
                let obj_str = match prem.object {
                    PremiseObject::Node(idx) => {
                        let nid = node_id.get(idx).copied().unwrap_or("?");
                        format!("NODE {}", nid)
                    }
                    PremiseObject::Link(idx) => {
                        let lid = link_id.get(idx).copied().unwrap_or("?");
                        format!("LINK {}", lid)
                    }
                    PremiseObject::Clock => "SYSTEM".to_string(),
                };
                let attr_str = premise_attr_str(prem.attribute);
                let op_str = premise_op_str(prem.operator);
                // TIME/CLOCKTIME premise values are stored in seconds and must
                // be written as H:MM(:SS) literals — the reader parses a bare
                // number as HOURS, which would multiply the value by 3600 on
                // every save/load cycle (spec §4.3).
                let value_str = match prem.attribute {
                    PremiseAttribute::Time | PremiseAttribute::ClockTime => {
                        fmt_duration_hm(prem.value)
                    }
                    _ => convert_premise_value(prem, &network.links, &ucf).to_string(),
                };
                clauses.push(format!(
                    "{} {} {} {} {}",
                    connective, obj_str, attr_str, op_str, value_str
                ));
            }
            for action in &rule.then_actions {
                let lid = link_id.get(action.link).copied().unwrap_or("?");
                let val = rule_action_str(&action.value, action.link, &network.links, &ucf);
                clauses.push(format!("THEN LINK {} {}", lid, val));
            }
            for action in &rule.else_actions {
                let lid = link_id.get(action.link).copied().unwrap_or("?");
                let val = rule_action_str(&action.value, action.link, &network.links, &ucf);
                clauses.push(format!("ELSE LINK {} {}", lid, val));
            }
            // DISABLED may not follow a premise (spec §4.3), so a disabled
            // rule with no action states even a zero priority.
            let no_action = rule.then_actions.is_empty() && rule.else_actions.is_empty();
            if rule.priority != 0.0 || (!rule.enabled && no_action) {
                clauses.push(format!("PRIORITY {}", rule.priority));
            }
            if !rule.enabled {
                clauses.push("DISABLED".to_string());
            }
            clauses
        })
        .collect()
}

// ── Formatting helpers ────────────────────────────────────────────────────────

/// Format seconds as `H:MM`, or `H:MM:SS` when the value does not fall on a
/// whole minute (spec §4.3: whole-minute rounding would destroy sub-minute
/// timesteps, and the reader accepts both forms).
fn fmt_duration_hm(secs: f64) -> String {
    if secs == 0.0 {
        return "0:00".to_string();
    }
    let total = secs.round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if s == 0 {
        format!("{}:{:02}", h, m)
    } else {
        format!("{}:{:02}:{:02}", h, m, s)
    }
}

/// A clock time as the file can hold it: whole seconds from midnight,
/// wrapped to one day (spec §4.3).
fn clock_seconds(secs: f64) -> u32 {
    secs.round() as u32 % 86_400
}

/// Format clock-time seconds-from-midnight as `H AM/PM`, with minutes and
/// seconds only when the time needs them (spec §4.3).
fn fmt_clocktime(secs: f64) -> String {
    let total = clock_seconds(secs);
    let (h24, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    let ampm = if h24 < 12 { "AM" } else { "PM" };
    let h12 = if h24 % 12 == 0 { 12 } else { h24 % 12 };
    match (m, s) {
        (0, 0) => format!("{h12} {ampm}"),
        (_, 0) => format!("{h12}:{m:02} {ampm}"),
        _ => format!("{h12}:{m:02}:{s:02} {ampm}"),
    }
}

fn link_status_str(status: LinkStatus) -> &'static str {
    match status {
        LinkStatus::Open => "Open",
        LinkStatus::Closed => "Closed",
        _ => "Open",
    }
}

fn valve_type_str(vtype: ValveType) -> &'static str {
    match vtype {
        ValveType::Prv => "PRV",
        ValveType::Psv => "PSV",
        ValveType::Pbv => "PBV",
        ValveType::Fcv => "FCV",
        ValveType::Tcv => "TCV",
        ValveType::Gpv => "GPV",
        ValveType::Pcv => "PCV",
    }
}

fn flow_units_str(units: crate::engine_api::FlowUnits) -> &'static str {
    match units {
        crate::engine_api::FlowUnits::Cfs => "CFS",
        crate::engine_api::FlowUnits::Gpm => "GPM",
        crate::engine_api::FlowUnits::Mgd => "MGD",
        crate::engine_api::FlowUnits::Imgd => "IMGD",
        crate::engine_api::FlowUnits::Afd => "AFD",
        crate::engine_api::FlowUnits::Lps => "LPS",
        crate::engine_api::FlowUnits::Lpm => "LPM",
        crate::engine_api::FlowUnits::Mld => "MLD",
        crate::engine_api::FlowUnits::Cmh => "CMH",
        crate::engine_api::FlowUnits::Cmd => "CMD",
        crate::engine_api::FlowUnits::Cms => "CMS",
    }
}

fn premise_attr_str(attr: PremiseAttribute) -> &'static str {
    match attr {
        PremiseAttribute::Head => "HEAD",
        PremiseAttribute::Pressure => "PRESSURE",
        PremiseAttribute::Demand => "DEMAND",
        PremiseAttribute::Level => "LEVEL",
        PremiseAttribute::Flow => "FLOW",
        PremiseAttribute::Status => "STATUS",
        PremiseAttribute::Setting => "SETTING",
        PremiseAttribute::Power => "POWER",
        PremiseAttribute::FillTime => "FILLTIME",
        PremiseAttribute::DrainTime => "DRAINTIME",
        PremiseAttribute::ClockTime => "CLOCKTIME",
        PremiseAttribute::Time => "TIME",
    }
}

fn premise_op_str(op: PremiseOperator) -> &'static str {
    match op {
        PremiseOperator::Eq => "=",
        PremiseOperator::Neq => "<>",
        PremiseOperator::Lt => "<",
        PremiseOperator::Gt => ">",
        PremiseOperator::Le => "<=",
        PremiseOperator::Ge => ">=",
    }
}

fn convert_premise_value(prem: &crate::engine_api::Premise, links: &[Link], ucf: &Ucf) -> Num {
    let factor = match (prem.attribute, prem.object) {
        (PremiseAttribute::Demand | PremiseAttribute::Flow, _) => ucf.flow,
        (PremiseAttribute::Head | PremiseAttribute::Level, _) => ucf.elev,
        (PremiseAttribute::Pressure, _) => ucf.pressure,
        (PremiseAttribute::Setting, PremiseObject::Link(idx)) => {
            setting_factor(links.get(idx.wrapping_sub(1)), ucf)
        }
        // All others (Status, Power, time-related) need no unit conversion.
        _ => 1.0,
    };
    scaled(prem.value, factor)
}

fn rule_action_str(value: &ActionValue, link_1based: usize, links: &[Link], ucf: &Ucf) -> String {
    match value {
        ActionValue::Status(LinkStatus::Open) => "STATUS IS OPEN".to_string(),
        ActionValue::Status(LinkStatus::Closed) => "STATUS IS CLOSED".to_string(),
        ActionValue::Status(LinkStatus::Active) => "STATUS IS ACTIVE".to_string(),
        ActionValue::Status(_) => "STATUS IS OPEN".to_string(),
        ActionValue::Setting(s) => {
            let link = links.get(link_1based.saturating_sub(1));
            format!("SETTING IS {}", scaled(*s, setting_factor(link, ucf)))
        }
    }
}

/// User units per internal unit of a link's setting: a pressure or a flow for
/// the valves that hold one, and 1 for everything unconverted (pump speed, a
/// `TCV` loss coefficient, a `PCV` opening).
fn setting_factor(link: Option<&Link>, ucf: &Ucf) -> f64 {
    match link.map(|l| &l.kind) {
        Some(LinkKind::Valve(v)) => match v.valve_type {
            ValveType::Prv | ValveType::Psv | ValveType::Pbv => ucf.pressure,
            ValveType::Fcv => ucf.flow,
            _ => 1.0,
        },
        _ => 1.0,
    }
}

// ── Numbers ───────────────────────────────────────────────────────────────────
//
// The one place that decides how a converted number is spelled (spec §4.3).

/// How far, in units in the last place, a stored value may move to be written
/// with its clean spelling (spec §4.3).
const SNAP_ULPS: u64 = 4;

/// Significant digits of the clean spelling. Enough for anything a person
/// types, few enough to leave conversion noise behind.
const CLEAN_DIGITS: usize = 12;

/// A number as the file will hold it.
struct Num {
    /// The value in the file's units. `{}` prints it as the shortest decimal
    /// that reads back to it, so this and the text are the same thing.
    user: f64,
    /// The stored value the reader will make of it. Whatever the reader
    /// derives from this number has to be written against this, not against
    /// the value the model holds now.
    read: f64,
}

impl Num {
    /// Whether an option holding `stored` can be left out of the file. Both
    /// halves are needed: a default may itself read back a digit off, and a
    /// value a digit off the default would be the default on the next read.
    fn is_default(&self, stored: f64, default: f64) -> bool {
        stored == default || self.read == default
    }
}

impl std::fmt::Display for Num {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.user.fmt(f)
    }
}

/// A stored value the reader obtains by dividing by `factor`.
fn scaled(stored: f64, factor: f64) -> Num {
    if factor == 1.0 {
        return Num {
            user: stored,
            read: stored,
        };
    }
    num(stored, |s| s * factor, |u| u / factor)
}

/// Spell `stored`, where `to_user` undoes the reader's conversion and
/// `to_stored` **is** the reader's conversion, operation for operation.
fn num(stored: f64, to_user: impl Fn(f64) -> f64, to_stored: impl Fn(f64) -> f64) -> Num {
    settle(stored, |s| spell(s, to_user(s), &to_stored, false))
}

/// [`num`] for a conversion that adds another value in.
///
/// Subtracting that value again leaves noise far above the last place of the
/// small number that remains: a level of 5 above a bottom at 1000 comes back
/// as 5.00000000000011. So the shortest decimal that reads back is searched
/// for, instead of trusting the leading digits.
fn num_offset(stored: f64, to_user: impl Fn(f64) -> f64, to_stored: impl Fn(f64) -> f64) -> Num {
    settle(stored, |s| spell(s, to_user(s), &to_stored, true))
}

/// Repeat `spell` until the value written is the value that reads back.
///
/// A stored value may be given up for a neighbour, because its clean spelling
/// lies next to it or because no decimal reads back to it at all. What is
/// written then has to be the spelling of that *neighbour*, or the next save
/// would spell it differently and the file would never settle.
fn settle(stored: f64, spell: impl Fn(f64) -> Num) -> Num {
    let mut target = stored;
    let mut found = spell(target);
    for _ in 0..8 {
        if found.read == target || found.read.is_nan() {
            break;
        }
        target = found.read;
        found = spell(target);
    }
    found
}

/// Choose the decimal for one stored value, given its conversion `user`.
fn spell(stored: f64, user: f64, to_stored: &impl Fn(f64) -> f64, shortest: bool) -> Num {
    let as_read = |user: f64| Num {
        user,
        read: to_stored(user),
    };
    if !user.is_finite() || user == 0.0 {
        return as_read(user);
    }
    // Rust's parser accepts everything its formatter emits.
    let rounded = |text: String| text.parse::<f64>().unwrap_or(user);
    let significant = |digits: usize| rounded(format!("{:.*e}", digits - 1, user));

    if shortest {
        for decimals in 0..=CLEAN_DIGITS {
            // Adding zero turns a rounded "-0" into a plain 0.
            let candidate = as_read(rounded(format!("{user:.decimals$}")) + 0.0);
            if candidate.read == stored {
                return candidate;
            }
        }
    }
    let clean = as_read(significant(CLEAN_DIGITS));
    if ulps_apart(clean.read, stored) <= SNAP_ULPS {
        return clean;
    }
    for digits in CLEAN_DIGITS + 1..=17 {
        let candidate = as_read(significant(digits));
        if candidate.read == stored {
            return candidate;
        }
    }
    // `user` itself does not read back: undoing the conversion rounded away
    // from it. One of its neighbours may still.
    for step in 1..=SNAP_ULPS {
        for bits in [
            user.to_bits().wrapping_add(step),
            user.to_bits().wrapping_sub(step),
        ] {
            let candidate = as_read(f64::from_bits(bits));
            if candidate.read == stored {
                return candidate;
            }
        }
    }
    as_read(user)
}

/// Distance between two doubles in units in the last place.
fn ulps_apart(a: f64, b: f64) -> u64 {
    if a == b {
        0
    } else if a.is_nan() || b.is_nan() || a.is_sign_negative() != b.is_sign_negative() {
        u64::MAX
    } else {
        a.to_bits().abs_diff(b.to_bits())
    }
}

/// Minor-loss coefficient, reversing K_m = 0.08262 · K_v / D⁴ against the
/// diameter as it will read back.
fn minor_loss(stored: f64, diameter_read: f64) -> Num {
    if stored <= 0.0 {
        return scaled(0.0, 1.0);
    }
    let d4 = diameter_read.powi(4);
    num(stored, |k| k * d4 / 0.08262, |k| 0.08262 * k / d4)
}

/// A tank's elevation as the file holds it: that of its bottom, where the
/// model stores the elevation of its minimum level (spec §2.4.4).
fn tank_bottom(elevation: f64, min_level: f64, ucf: &Ucf) -> Num {
    let min_read = scaled(min_level, ucf.elev).read;
    num_offset(
        elevation,
        |e| (e - min_read) * ucf.elev,
        |bottom| bottom / ucf.elev + min_read,
    )
}

/// A control's trigger grade as the file holds it: a level above a tank's
/// bottom, or a pressure above any other node's elevation. Both are measured
/// from the node as it will read back.
fn trigger_grade(stored: f64, node: Option<&Node>, ucf: &Ucf) -> Num {
    let Some(node) = node else {
        return scaled(stored, 1.0);
    };
    let elevation = node.base.elevation;
    let (datum, factor) = match &node.kind {
        NodeKind::Tank(t) => (
            tank_bottom(elevation, t.min_level, ucf).read - scaled(t.min_level, ucf.elev).read,
            ucf.elev,
        ),
        _ => (scaled(elevation, ucf.elev).read, ucf.pressure),
    };
    num_offset(
        stored,
        |g| (g - datum) * factor,
        |level| datum + level / factor,
    )
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect::parse;
    use crate::engine_api::FlowUnits;

    // Resolve a fixture path relative to the workspace root.
    fn fixture(name: &str) -> std::path::PathBuf {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        // crates/engine-wds  →  workspace root
        let root = manifest.parent().unwrap().parent().unwrap();
        root.join("tests/fixtures/wds").join(name)
    }

    const TINY_INP: &str = "[JUNCTIONS]\nJ1  0  10\n\n        [RESERVOIRS]\nR1  100\n\n        [PIPES]\nP1  R1  J1  1000  300  100  0  Open\n\n        [OPTIONS]\nUnits  LPS\nHeadloss  H-W\n\n[END]\n";

    /// The three status-transition tolerances are written only when they
    /// differ from the engine's own defaults, and the writer must ask the
    /// engine what those are.
    ///
    /// This is the test that was missing when the writer held its own literal
    /// copies of `1.524e-4`, `2.832e-6` and `1.0e-7`. Changing a default in
    /// either crate then silently changed what every exported file contained,
    /// in both directions: a model that had never set HTOL would start
    /// carrying one, or a model that had would stop. Nothing failed. Now a
    /// disagreement between the two makes this fail, whichever side moved.
    #[test]
    fn default_tolerances_are_not_written_and_the_defaults_come_from_the_engine() {
        let net = parse(TINY_INP.as_bytes()).expect("parse");
        // Guard the premise: this model sets none of the three, so they hold
        // whatever the engine defaults to.
        let defaults = SimulationOptions::default();
        assert_eq!(defaults.head_tol, net.options.head_tol);
        assert_eq!(defaults.flow_change_tol, net.options.flow_change_tol);
        assert_eq!(defaults.rq_tol, net.options.rq_tol);

        let written = String::from_utf8(write_inp(&net)).expect("utf-8");
        for key in ["HTOL", "QTOL", "RQTOL"] {
            assert!(
                !written.contains(key),
                "{key} written for a model that never set it:\n{written}"
            );
        }
    }

    #[test]
    fn a_tolerance_that_differs_from_the_default_is_written() {
        for (key, set) in [
            (
                "HTOL",
                (|o: &mut SimulationOptions| o.head_tol *= 2.0) as fn(&mut SimulationOptions),
            ),
            ("QTOL", |o: &mut SimulationOptions| o.flow_change_tol *= 2.0),
            ("RQTOL", |o: &mut SimulationOptions| o.rq_tol *= 2.0),
        ] {
            let mut net = parse(TINY_INP.as_bytes()).expect("parse");
            set(&mut net.options);
            let written = String::from_utf8(write_inp(&net)).expect("utf-8");
            assert!(
                written.contains(key),
                "{key} not written for a model that set it:\n{written}"
            );
        }
    }

    /// The fields of the first data line for `id` in `[section]`.
    fn written_line(net: &Network, section: &str, id: &str) -> Vec<String> {
        let text = String::from_utf8(write_inp(net)).expect("utf-8");
        text.lines()
            .skip_while(|l| *l != format!("[{section}]"))
            .skip(1)
            .take_while(|l| !l.starts_with('['))
            .map(|l| l.split_whitespace().map(str::to_string).collect::<Vec<_>>())
            .find(|f| f.first().is_some_and(|x| x == id))
            .unwrap_or_else(|| panic!("no line for {id} in [{section}]:\n{text}"))
    }

    /// In CMS a household demand is a few hundred-thousandths. Four decimals
    /// wrote one of these as zero and the other 27% too large.
    #[test]
    fn small_demands_survive_in_cubic_metres_per_second() {
        let inp = "[JUNCTIONS]\nJ1  0  0.00004\nJ2  0  0.000158\n\n\
                   [RESERVOIRS]\nR1  100\n\n\
                   [PIPES]\nP1 R1 J1 1000 300 100 0 Open\nP2 J1 J2 1000 300 100 0 Open\n\n\
                   [OPTIONS]\nUnits CMS\nHeadloss H-W\n\n[END]\n";
        let net = parse(inp.as_bytes()).expect("parse");
        assert_eq!(written_line(&net, "JUNCTIONS", "J1")[2], "0.00004");
        assert_eq!(written_line(&net, "JUNCTIONS", "J2")[2], "0.000158");
    }

    /// Longitudes and latitudes: four decimals of a degree is about 11 m, so
    /// two nodes on one street landed on the same point.
    #[test]
    fn geographic_coordinates_keep_every_digit() {
        let mut net = parse(TINY_INP.as_bytes()).expect("parse");
        net.coordinates
            .insert("J1".into(), (-73.985664, 40.748_440_123_456_7));
        net.vertices
            .insert("P1".into(), vec![(-73.985634, 40.748441)]);
        let again = parse(&write_inp(&net)).expect("reparse");
        assert_eq!(net.coordinates, again.coordinates);
        assert_eq!(net.vertices, again.vertices);
        assert_eq!(
            written_line(&net, "COORDINATES", "J1")[1..],
            ["-73.985664", "40.7484401234567"]
        );
    }

    /// The formatter alone, over values no fixture holds: whatever the stored
    /// value, the value read back is spelled the same way again, and it is at
    /// most five places away: one if no decimal reads back to it, and then the
    /// snapping distance.
    #[test]
    fn any_stored_value_is_kept_and_its_spelling_settles() {
        let ucfs = [
            FlowUnits::Gpm,
            FlowUnits::Cfs,
            FlowUnits::Lps,
            FlowUnits::Cmd,
        ]
        .map(|units| make_ucf(units, 1.0));
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        for i in 0..40_000_u32 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let mantissa = (state >> 11) as f64 / (1_u64 << 53) as f64 + 0.1;
            let stored = mantissa * 10f64.powi((i % 13) as i32 - 7);
            let ucf = &ucfs[i as usize % ucfs.len()];
            for k in [
                ucf.flow,
                ucf.elev,
                ucf.diam,
                ucf.pressure,
                ucf.vol,
                ucf.power,
            ] {
                let first = scaled(stored, k);
                let second = scaled(first.read, k);
                assert!(
                    ulps_apart(first.read, stored) <= SNAP_ULPS + 1,
                    "{stored} by {k} became {}",
                    first.read
                );
                assert_eq!(first.to_string(), second.to_string(), "{stored} by {k}");
                let read: f64 = first.to_string().parse().expect("a number");
                assert_eq!(read / k, first.read, "the text is not what was promised");
            }
            let min_level = mantissa * 7.0;
            let first = tank_bottom(stored, min_level, ucf);
            assert!((first.read - stored).abs() <= 1e-15 * (stored + min_level));
            let second = tank_bottom(first.read, scaled(min_level, ucf.elev).read, ucf);
            assert_eq!(
                first.to_string(),
                second.to_string(),
                "{stored} over {min_level}"
            );
        }
    }

    /// A diameter worked out by an editor rather than read from a file is a
    /// few places away from the one a person would type. It is written as
    /// typed; one further off is a different number and is not.
    #[test]
    fn a_value_a_few_places_off_a_clean_one_is_written_clean() {
        let k = make_ucf(FlowUnits::Gpm, 1.0).diam;
        for typed in [100.0, 1_234.567_891, 0.7] {
            let stored: f64 = typed / k;
            for step in 0..=4 {
                for bits in [stored.to_bits() + step, stored.to_bits() - step] {
                    let text = scaled(f64::from_bits(bits), k).to_string();
                    assert_eq!(text, typed.to_string(), "{step} places off");
                }
            }
            let further = f64::from_bits(stored.to_bits() + 12);
            assert_ne!(scaled(further, k).to_string(), typed.to_string());
        }
    }

    /// Numbers typed with every digit a double holds come back to the same
    /// stored value, and no longer than they were typed.
    #[test]
    fn long_typed_numbers_read_back_exactly_and_do_not_grow() {
        let ucf = make_ucf(FlowUnits::Gpm, 1.0);
        for i in 0..5_000 {
            let typed = format!("{:.14e}", (f64::from(i) * 0.618_033_988_75).fract() + 1.0);
            for k in [ucf.flow, ucf.elev, ucf.diam, ucf.pressure] {
                let user: f64 = typed.parse().expect("a number");
                let written = scaled(user / k, k);
                assert!(written.to_string().len() <= user.to_string().len());
                if written.to_string().len() > 13 {
                    assert_eq!(written.read, user / k, "{typed} by {k}");
                }
            }
            // A minor loss is several operations away from what was typed, so
            // undoing them can miss a value that one of its neighbours hits.
            let typed = (f64::from(i) * 0.618_033_988_75).fract() + 1.0;
            let diameter = f64::from(i + 100) / ucf.diam;
            let stored = 0.082_62 * typed / diameter.powi(4);
            let written = minor_loss(stored, diameter);
            if written.to_string().len() > 13 {
                assert_eq!(written.read, stored, "{typed} at {diameter}");
            }
        }
    }

    /// A tank's bottom is the small difference of two large numbers here, and
    /// what subtracting leaves behind shows well above the twelfth digit.
    #[test]
    fn a_small_bottom_under_a_large_level_is_written_as_typed() {
        let ucf = make_ucf(FlowUnits::Gpm, 1.0);
        for hundredths in 1..100 {
            let typed = f64::from(hundredths) / 100.0;
            let min_level = scaled(8_621.977 / ucf.elev, ucf.elev).read;
            let stored = typed / ucf.elev + min_level;
            let written = tank_bottom(stored, min_level, &ucf);
            assert_eq!(written.to_string(), typed.to_string());
            assert_eq!(written.read, stored);
        }
    }

    /// Four numbers are read against another number of the same object. When
    /// that other one moves to its clean spelling, they have to be written
    /// against where it moved to, or they pick up its noise.
    #[test]
    fn a_dependent_number_is_written_against_the_value_that_reads_back() {
        let inp = "[JUNCTIONS]\nJ1 -900.3 10\nJ2 12 10\n\n[RESERVOIRS]\nR1 100\n\n\
                   [TANKS]\nT1 -910 912 900.3 930 40 0\n\n\
                   [PIPES]\nP1 R1 J1 845 12 100 2.5 Open\nP2 J2 T1 845 12 100 0 Open\n\n\
                   [VALVES]\nV1 J1 J2 8 TCV 3 1.9\n\n[LEAKAGE]\nP1 1.3 0\n\n\
                   [CONTROLS]\nLINK P2 CLOSED IF NODE T1 ABOVE 910.7\n\
                   LINK P2 OPEN IF NODE J1 BELOW 300.7\n\n\
                   [OPTIONS]\nUnits GPM\nHeadloss H-W\n\n[END]\n";
        let clean = parse(inp.as_bytes()).expect("parse");
        let nudge = |x: &mut f64| *x = f64::from_bits(x.to_bits() + SNAP_ULPS);
        let mut net = clean.clone();
        for node in &mut net.nodes {
            match &mut node.kind {
                NodeKind::Junction(_) => nudge(&mut node.base.elevation),
                NodeKind::Tank(t) => nudge(&mut t.min_level),
                NodeKind::Reservoir(_) => {}
            }
        }
        for link in &mut net.links {
            match &mut link.kind {
                LinkKind::Pipe(p) => {
                    nudge(&mut p.diameter);
                    nudge(&mut p.length);
                }
                LinkKind::Valve(v) => nudge(&mut v.diameter),
                LinkKind::Pump(_) => {}
            }
        }
        let text = |n: &Network| String::from_utf8(write_inp(n)).expect("utf-8");
        assert_eq!(text(&net), text(&clean));
        assert_eq!(
            written_line(&net, "TANKS", "T1")[1..4],
            ["-910", "912", "900.3"]
        );
        assert_eq!(written_line(&net, "PIPES", "P1")[6], "2.5");
        assert_eq!(written_line(&net, "VALVES", "V1")[6], "1.9");
        assert_eq!(written_line(&net, "LEAKAGE", "P1")[1], "1.3");
        assert_eq!(
            control_statements(&net),
            [
                "LINK P2 CLOSED IF NODE T1 ABOVE 910.7",
                "LINK P2 OPEN IF NODE J1 BELOW 300.7"
            ]
        );
    }

    /// An option that would read back as its default is left out now, or it
    /// would vanish on the next save instead.
    #[test]
    fn an_option_that_reads_back_as_its_default_is_omitted() {
        let mut net = parse(TINY_INP.as_bytes()).expect("parse");
        net.options.viscosity = f64::from_bits(net.options.viscosity.to_bits() + 2);
        net.options.energy_efficiency = f64::from_bits(net.options.energy_efficiency.to_bits() + 2);
        let text = String::from_utf8(write_inp(&net)).expect("utf-8");
        assert!(!text.contains("Viscosity"), "{text}");
        assert!(!text.contains("Global Efficiency"), "{text}");
        // A real difference is still written, however small.
        net.options.viscosity *= 1.0 + 1e-9;
        let text = String::from_utf8(write_inp(&net)).expect("utf-8");
        assert!(text.contains("Viscosity       1.000000001"), "{text}");
    }

    /// Options at their default are left out, and any other value is written
    /// as typed. No fixture sets the last two, so either half could have been
    /// wrong unseen.
    #[test]
    fn optional_numbers_are_written_only_when_set() {
        let options = [
            ("ENERGY", "Global Price", "0.0375"),
            ("ENERGY", "Demand Charge", "12.25"),
            ("OPTIONS", "DAMPLIMIT", "0.015"),
            ("OPTIONS", "Tolerance", "0.0025"),
        ];
        let written = |inp: &str| {
            let net = parse(inp.as_bytes()).expect("parse");
            let text = String::from_utf8(write_inp(&net)).expect("utf-8");
            text.lines()
                .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                .collect::<Vec<_>>()
        };
        let untouched = written(TINY_INP);
        for (section, key, value) in options {
            assert!(
                !untouched.iter().any(|l| l.starts_with(key)),
                "{key} written for a model that never set it: {untouched:?}"
            );
            let line = format!("{key} {value}");
            let inp = TINY_INP.replace("[END]", &format!("[{section}]\n{line}\n\n[END]"));
            let lines = written(&inp);
            assert!(lines.contains(&line), "no `{line}` in {lines:?}");
        }
    }

    /// An emitter coefficient is raised to a power each way, which leaves
    /// noise behind. It is checked against the reader's own conversion, so
    /// the typed value comes back out.
    #[test]
    fn emitter_coefficients_are_written_as_typed() {
        for units in ["GPM", "LPS", "CMH"] {
            for tenths in 1..60 {
                let typed = f64::from(tenths) / 10.0;
                let inp = format!(
                    "[JUNCTIONS]\nJ1 0 10\n\n[RESERVOIRS]\nR1 100\n\n\
                     [PIPES]\nP1 R1 J1 1000 12 100 0 Open\n\n[EMITTERS]\nJ1 {typed}\n\n\
                     [OPTIONS]\nUnits {units}\nHeadloss H-W\n\n[END]\n"
                );
                let net = parse(inp.as_bytes()).expect("parse");
                assert_eq!(
                    written_line(&net, "EMITTERS", "J1")[1],
                    typed.to_string(),
                    "{units}"
                );
            }
        }
    }

    /// A speed is not converted, so it is either 1 or it is not.
    #[test]
    fn a_pump_speed_close_to_one_is_not_dropped() {
        let inp = "[JUNCTIONS]\nJ1 0 10\n\n[RESERVOIRS]\nR1 100\n\n\
                   [PUMPS]\nPMP1 R1 J1 POWER 5 SPEED 1.0000000001\n\n\
                   [OPTIONS]\nUnits GPM\n\n[END]\n";
        let net = parse(inp.as_bytes()).expect("parse");
        assert_eq!(written_line(&net, "PUMPS", "PMP1")[6], "1.0000000001");
    }

    /// Values with no short decimal are still written in full, not rounded to
    /// the clean spelling's twelve digits.
    #[test]
    fn a_value_with_no_short_spelling_keeps_all_its_digits() {
        for stored in [
            1.0 / 3.0,
            std::f64::consts::PI * 1e-6,
            12_345.678_901_234_567,
        ] {
            let k = make_ucf(FlowUnits::Gpm, 1.0).elev;
            assert!(ulps_apart(scaled(stored, k).read, stored) <= 1, "{stored}");
        }
        assert_eq!(scaled(0.0, 3.28).to_string(), "0");
        assert_eq!(scaled(0.1 + 0.2, 1.0).to_string(), "0.30000000000000004");
    }

    /// The other half of the rule: exactness must not cost readability. These
    /// go through conversions that do not divide out cleanly in binary.
    #[test]
    fn typed_values_are_written_as_typed_without_conversion_noise() {
        for units in ["GPM", "CFS", "MGD", "IMGD", "AFD", "LPS", "CMH", "CMD"] {
            let inp = format!(
                "[JUNCTIONS]\nJ1  57.3  100\n\n[RESERVOIRS]\nR1  212.7\n\n\
                 [TANKS]\nT1  131.9  15.3  5.1  25.7  120  0\n\n\
                 [PIPES]\nP1 R1 J1 1000 99.9 0.7 2.5 Open\nP2 J1 T1 330.1 8 0.7 0.3 Open\n\n\
                 [CONTROLS]\nLINK P2 CLOSED IF NODE T1 ABOVE 20.1\n\
                 LINK P2 OPEN IF NODE J1 BELOW 33.3\n\n\
                 [EMITTERS]\nJ1 1.7\n\n[REACTIONS]\nGlobal Wall -0.3\n\n\
                 [OPTIONS]\nUnits {units}\nHeadloss D-W\n\n[END]\n"
            );
            let net = parse(inp.as_bytes()).expect("parse");
            let check = |section: &str, id: &str, want: &[&str]| {
                let line = written_line(&net, section, id);
                for w in want {
                    assert!(
                        line.iter().any(|f| f == w),
                        "{units}: {id} should hold {w}, got {line:?}"
                    );
                }
            };
            check("JUNCTIONS", "J1", &["57.3", "100"]);
            check("RESERVOIRS", "R1", &["212.7"]);
            check("TANKS", "T1", &["131.9", "15.3", "5.1", "25.7", "120"]);
            check("PIPES", "P1", &["1000", "99.9", "0.7", "2.5"]);
            check("PIPES", "P2", &["330.1", "8", "0.7", "0.3"]);
            check("EMITTERS", "J1", &["1.7"]);
            check("REACTIONS", "Global", &["-0.3"]);
            assert_eq!(
                control_statements(&net),
                [
                    "LINK P2 CLOSED IF NODE T1 ABOVE 20.1",
                    "LINK P2 OPEN IF NODE J1 BELOW 33.3"
                ],
                "{units}"
            );
        }
    }

    /// A premise on a valve's setting is converted at load by the valve's
    /// type. The writer passed it through, so each save in US units divided
    /// a pressure threshold by 1.42 again.
    #[test]
    fn a_valve_setting_premise_is_converted_back() {
        let inp = "[JUNCTIONS]\nJ1 0 10\nJ2 0 10\nJ3 0 10\nJ4 0 10\n\n[RESERVOIRS]\nR1 100\n\n\
                   [PIPES]\nP1 R1 J1 1000 12 100 0 Open\nP2 J2 J3 1000 12 100 0 Open\n\n\
                   [VALVES]\nV1 J1 J2 12 PRV 60 0\nV2 J3 J4 12 FCV 500 0\n\n\
                   [RULES]\nRULE A\nIF LINK V1 SETTING > 55\nAND LINK V2 SETTING < 450\n\
                   THEN PIPE P1 STATUS IS CLOSED\n\n\
                   [OPTIONS]\nUnits GPM\nHeadloss H-W\n\n[END]\n";
        let (n1, n2, n3) = two_cycles(inp);
        assert_eq!(
            rule_statements(&n1)[0][..2],
            ["IF LINK V1 SETTING > 55", "AND LINK V2 SETTING < 450"]
        );
        for n in [&n2, &n3] {
            assert_eq!(n1.rules[0].premises[0].value, n.rules[0].premises[0].value);
            assert_eq!(n1.rules[0].premises[1].value, n.rules[0].premises[1].value);
        }
    }

    /// A pump drawn but not yet defined has nothing to say about itself, and
    /// a line that stops after its nodes is one the reader refuses.
    #[test]
    fn an_unfinished_pump_is_written_as_a_line_that_reads_back() {
        let inp = "[JUNCTIONS]\nJ1 0 10\n\n[RESERVOIRS]\nR1 100\n\n\
                   [PUMPS]\nPMP1 R1 J1 SPEED 1\n\n[OPTIONS]\nUnits GPM\n\n[END]\n";
        let (net, _) = crate::dialect::parse_tolerant(inp.as_bytes()).expect("recoverable");
        assert_eq!(
            written_line(&net, "PUMPS", "PMP1"),
            ["PMP1", "R1", "J1", "SPEED", "1"]
        );
        let written = write_inp(&net);
        let (again, errors) = crate::dialect::parse_tolerant(&written).expect("reopens");
        assert_eq!(again.links.len(), 1);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(written, write_inp(&again));
    }

    /// A pump that has anything else to say does not also say `SPEED 1`.
    #[test]
    fn a_finished_pump_does_not_state_its_default_speed() {
        for params in ["POWER 5", "SPEED 1.2", "PATTERN X"] {
            let inp = format!(
                "[JUNCTIONS]\nJ1 0 10\n\n[RESERVOIRS]\nR1 100\n\n\
                 [PUMPS]\nPMP1 R1 J1 {params}\n\n[PATTERNS]\nX 1\n\n\
                 [OPTIONS]\nUnits GPM\n\n[END]\n"
            );
            let (net, _) = crate::dialect::parse_tolerant(inp.as_bytes()).expect("recoverable");
            assert_eq!(written_line(&net, "PUMPS", "PMP1")[3..].join(" "), params);
        }
    }

    /// Parse a fixture, write it back to INP bytes, parse again, and assert
    /// that the key network properties are preserved within a tight tolerance.
    fn round_trip_fixture(name: &str) {
        let path = fixture(name);
        let original_bytes =
            std::fs::read(&path).unwrap_or_else(|e| panic!("could not read {name}: {e}"));

        let net1 = parse(&original_bytes)
            .unwrap_or_else(|e| panic!("first parse of {name} failed: {e:?}"));
        let written = write_inp(&net1);
        let net2 = parse(&written).unwrap_or_else(|e| {
            let s = String::from_utf8_lossy(&written);
            panic!("second parse of {name} failed: {e:?}\n\nwritten INP:\n{s}");
        });

        // Node count, link count, and IDs must be identical.
        assert_eq!(
            net1.nodes.len(),
            net2.nodes.len(),
            "{name}: node count changed after round-trip"
        );
        assert_eq!(
            net1.links.len(),
            net2.links.len(),
            "{name}: link count changed after round-trip"
        );

        // Every node ID present in net1 must still be present in net2.
        for n1 in &net1.nodes {
            let n2 = net2
                .nodes
                .iter()
                .find(|n| n.base.id == n1.base.id)
                .unwrap_or_else(|| {
                    panic!("{name}: node '{}' missing after round-trip", n1.base.id)
                });

            // Elevation round-trips to within 0.1 ft (conversion noise).
            assert!(
                (n1.base.elevation - n2.base.elevation).abs() < 0.1,
                "{name}: node '{}' elevation drifted: {} → {}",
                n1.base.id,
                n1.base.elevation,
                n2.base.elevation
            );

            // Node kind must be preserved.
            assert_eq!(
                std::mem::discriminant(&n1.kind),
                std::mem::discriminant(&n2.kind),
                "{name}: node '{}' kind changed after round-trip",
                n1.base.id
            );
        }

        // Every link ID present in net1 must still be present in net2.
        for l1 in &net1.links {
            let l2 = net2
                .links
                .iter()
                .find(|l| l.base.id == l1.base.id)
                .unwrap_or_else(|| {
                    panic!("{name}: link '{}' missing after round-trip", l1.base.id)
                });

            assert_eq!(
                std::mem::discriminant(&l1.kind),
                std::mem::discriminant(&l2.kind),
                "{name}: link '{}' kind changed after round-trip",
                l1.base.id
            );
        }
    }

    // ── Universal round-trip harness ─────────────────────────────────────────

    /// Relative-or-absolute closeness for values that pass through a
    /// user-unit conversion and a `{:.4}` text format.
    fn close(a: f64, b: f64) -> bool {
        let diff = (a - b).abs();
        diff <= 1e-4 || diff <= 1e-3 * a.abs().max(b.abs())
    }

    /// Relative closeness for small-magnitude internal coefficients (reaction
    /// and leakage coefficients are O(1e-6) internally, so the 1e-4 absolute
    /// floor of `close` would hide even large relative drift).
    fn close_rel(a: f64, b: f64) -> bool {
        let diff = (a - b).abs();
        diff <= 1e-12 || diff <= 1e-3 * a.abs().max(b.abs())
    }

    /// Stricter structural equivalence between an original parse and its
    /// re-parse after `write_inp`. Extends `round_trip_fixture` with checks
    /// on topology, patterns, curves, controls, rules, title, and key options.
    fn assert_round_trip_equivalent(name: &str, net1: &Network, net2: &Network) {
        // ID → node-ID lookup helpers (1-based indices).
        let node_id_of = |net: &Network, idx: usize| -> String {
            net.nodes
                .iter()
                .find(|n| n.base.index == idx)
                .map(|n| n.base.id.clone())
                .unwrap_or_default()
        };

        // Title must be preserved verbatim.
        assert_eq!(net1.title, net2.title, "{name}: title changed");

        // Links: endpoints (by node ID), status, and setting must survive.
        for l1 in &net1.links {
            let l2 = net2
                .links
                .iter()
                .find(|l| l.base.id == l1.base.id)
                .unwrap_or_else(|| panic!("{name}: link '{}' missing", l1.base.id));
            assert_eq!(
                node_id_of(net1, l1.base.from_node),
                node_id_of(net2, l2.base.from_node),
                "{name}: link '{}' from-node changed",
                l1.base.id
            );
            assert_eq!(
                node_id_of(net1, l1.base.to_node),
                node_id_of(net2, l2.base.to_node),
                "{name}: link '{}' to-node changed",
                l1.base.id
            );
            assert_eq!(
                l1.base.initial_status, l2.base.initial_status,
                "{name}: link '{}' initial status changed",
                l1.base.id
            );
            if let (Some(s1), Some(s2)) = (l1.base.initial_setting, l2.base.initial_setting) {
                assert!(
                    close(s1, s2),
                    "{name}: link '{}' setting drifted: {s1} → {s2}",
                    l1.base.id
                );
            }
            // Pump-specific references and values must survive.
            if let (LinkKind::Pump(p1), LinkKind::Pump(p2)) = (&l1.kind, &l2.kind) {
                assert_eq!(
                    p1.head_curve, p2.head_curve,
                    "{name}: pump '{}' head curve changed",
                    l1.base.id
                );
                assert_eq!(
                    p1.efficiency_curve, p2.efficiency_curve,
                    "{name}: pump '{}' efficiency curve changed",
                    l1.base.id
                );
                assert_eq!(
                    p1.speed_pattern, p2.speed_pattern,
                    "{name}: pump '{}' speed pattern changed",
                    l1.base.id
                );
                assert_eq!(
                    p1.price_pattern, p2.price_pattern,
                    "{name}: pump '{}' price pattern changed",
                    l1.base.id
                );
                match (p1.energy_price, p2.energy_price) {
                    (Some(e1), Some(e2)) => assert!(
                        close(e1, e2),
                        "{name}: pump '{}' energy price drifted",
                        l1.base.id
                    ),
                    (e1, e2) => assert_eq!(
                        e1.is_some(),
                        e2.is_some(),
                        "{name}: pump '{}' energy price presence changed",
                        l1.base.id
                    ),
                }
                match (p1.power, p2.power) {
                    (Some(w1), Some(w2)) => assert!(
                        close(w1, w2),
                        "{name}: pump '{}' rated power drifted",
                        l1.base.id
                    ),
                    (w1, w2) => assert_eq!(
                        w1.is_some(),
                        w2.is_some(),
                        "{name}: pump '{}' rated power presence changed",
                        l1.base.id
                    ),
                }
            }
            // Valve type and curve reference (GPV headloss / PCV loss ratio)
            // must survive.
            if let (LinkKind::Valve(v1), LinkKind::Valve(v2)) = (&l1.kind, &l2.kind) {
                assert_eq!(
                    v1.valve_type, v2.valve_type,
                    "{name}: valve '{}' type changed",
                    l1.base.id
                );
                assert_eq!(
                    v1.curve, v2.curve,
                    "{name}: valve '{}' curve reference changed",
                    l1.base.id
                );
            }
            // Pipe reaction and FAVAD leakage coefficients must survive.
            if let (LinkKind::Pipe(p1), LinkKind::Pipe(p2)) = (&l1.kind, &l2.kind) {
                match (p1.bulk_coeff, p2.bulk_coeff) {
                    (Some(k1), Some(k2)) => assert!(
                        close_rel(k1, k2),
                        "{name}: pipe '{}' bulk coeff drifted: {k1} → {k2}",
                        l1.base.id
                    ),
                    (k1, k2) => assert_eq!(
                        k1.is_some(),
                        k2.is_some(),
                        "{name}: pipe '{}' bulk coeff presence changed",
                        l1.base.id
                    ),
                }
                match (p1.wall_coeff, p2.wall_coeff) {
                    (Some(k1), Some(k2)) => assert!(
                        close_rel(k1, k2),
                        "{name}: pipe '{}' wall coeff drifted: {k1} → {k2}",
                        l1.base.id
                    ),
                    (k1, k2) => assert_eq!(
                        k1.is_some(),
                        k2.is_some(),
                        "{name}: pipe '{}' wall coeff presence changed",
                        l1.base.id
                    ),
                }
                assert!(
                    close_rel(p1.leak_coeff_1, p2.leak_coeff_1)
                        && close_rel(p1.leak_coeff_2, p2.leak_coeff_2),
                    "{name}: pipe '{}' FAVAD leak coefficients drifted: ({}, {}) → ({}, {})",
                    l1.base.id,
                    p1.leak_coeff_1,
                    p1.leak_coeff_2,
                    p2.leak_coeff_1,
                    p2.leak_coeff_2
                );
            }
        }

        // Patterns: identical ID sets with equivalent factors.
        assert_eq!(
            net1.patterns.len(),
            net2.patterns.len(),
            "{name}: pattern count changed"
        );
        for p1 in &net1.patterns {
            let p2 = net2
                .patterns
                .iter()
                .find(|p| p.id == p1.id)
                .unwrap_or_else(|| panic!("{name}: pattern '{}' missing", p1.id));
            assert_eq!(
                p1.factors.len(),
                p2.factors.len(),
                "{name}: pattern '{}' length changed",
                p1.id
            );
            for (f1, f2) in p1.factors.iter().zip(&p2.factors) {
                assert!(
                    close(*f1, *f2),
                    "{name}: pattern '{}' factor drifted: {f1} → {f2}",
                    p1.id
                );
            }
        }

        // Curves: identical ID sets with equivalent points.
        assert_eq!(
            net1.curves.len(),
            net2.curves.len(),
            "{name}: curve count changed"
        );
        for c1 in &net1.curves {
            let c2 = net2
                .curves
                .iter()
                .find(|c| c.id == c1.id)
                .unwrap_or_else(|| panic!("{name}: curve '{}' missing", c1.id));
            assert_eq!(
                c1.points.len(),
                c2.points.len(),
                "{name}: curve '{}' point count changed",
                c1.id
            );
            for (pt1, pt2) in c1.points.iter().zip(&c2.points) {
                assert!(
                    close(pt1.x, pt2.x) && close(pt1.y, pt2.y),
                    "{name}: curve '{}' point drifted: ({}, {}) → ({}, {})",
                    c1.id,
                    pt1.x,
                    pt1.y,
                    pt2.x,
                    pt2.y
                );
            }
        }

        // Controls and rules survive with the same shape.
        assert_eq!(
            net1.controls.len(),
            net2.controls.len(),
            "{name}: control count changed"
        );
        assert_eq!(
            net1.rules.len(),
            net2.rules.len(),
            "{name}: rule count changed"
        );
        for (r1, r2) in net1.rules.iter().zip(&net2.rules) {
            assert_eq!(
                r1.premises.len(),
                r2.premises.len(),
                "{name}: rule premise count changed"
            );
            assert_eq!(
                r1.then_actions.len(),
                r2.then_actions.len(),
                "{name}: rule THEN action count changed"
            );
            assert_eq!(
                r1.else_actions.len(),
                r2.else_actions.len(),
                "{name}: rule ELSE action count changed"
            );
        }

        // Junction demand totals (per node) survive.
        for n1 in &net1.nodes {
            if let crate::engine_api::NodeKind::Junction(ref j1) = n1.kind {
                let n2 = net2
                    .nodes
                    .iter()
                    .find(|n| n.base.id == n1.base.id)
                    .expect("node checked above");
                if let crate::engine_api::NodeKind::Junction(ref j2) = n2.kind {
                    assert_eq!(
                        j1.demands.len(),
                        j2.demands.len(),
                        "{name}: junction '{}' demand category count changed",
                        n1.base.id
                    );
                    let d1: f64 = j1.demands.iter().map(|d| d.base_demand).sum();
                    let d2: f64 = j2.demands.iter().map(|d| d.base_demand).sum();
                    assert!(
                        close(d1, d2),
                        "{name}: junction '{}' total demand drifted: {d1} → {d2}",
                        n1.base.id
                    );
                    // Per-category base demand, pattern, and name must survive
                    // in order.
                    for (ci, (c1, c2)) in j1.demands.iter().zip(&j2.demands).enumerate() {
                        assert!(
                            close(c1.base_demand, c2.base_demand),
                            "{name}: junction '{}' demand category {ci} drifted: {} → {}",
                            n1.base.id,
                            c1.base_demand,
                            c2.base_demand
                        );
                        assert_eq!(
                            c1.pattern, c2.pattern,
                            "{name}: junction '{}' demand category {ci} pattern changed",
                            n1.base.id
                        );
                        assert_eq!(
                            c1.name, c2.name,
                            "{name}: junction '{}' demand category {ci} name changed",
                            n1.base.id
                        );
                    }
                    assert!(
                        close(j1.emitter_coeff, j2.emitter_coeff),
                        "{name}: junction '{}' emitter coefficient drifted: {} → {}",
                        n1.base.id,
                        j1.emitter_coeff,
                        j2.emitter_coeff
                    );
                    assert!(
                        close(j1.emitter_exp, j2.emitter_exp),
                        "{name}: junction '{}' emitter exponent drifted: {} → {}",
                        n1.base.id,
                        j1.emitter_exp,
                        j2.emitter_exp
                    );
                }
            }
            // Tank overflow flag and volume-curve reference must survive.
            if let crate::engine_api::NodeKind::Tank(ref t1) = n1.kind {
                let n2 = net2
                    .nodes
                    .iter()
                    .find(|n| n.base.id == n1.base.id)
                    .expect("node checked above");
                if let crate::engine_api::NodeKind::Tank(ref t2) = n2.kind {
                    assert_eq!(
                        t1.overflow, t2.overflow,
                        "{name}: tank '{}' overflow flag changed",
                        n1.base.id
                    );
                    assert_eq!(
                        t1.volume_curve, t2.volume_curve,
                        "{name}: tank '{}' volume curve changed",
                        n1.base.id
                    );
                }
            }
            // Initial quality survives.
            let n2 = net2
                .nodes
                .iter()
                .find(|n| n.base.id == n1.base.id)
                .expect("node checked above");
            assert!(
                close(n1.base.initial_quality, n2.base.initial_quality),
                "{name}: node '{}' initial quality drifted",
                n1.base.id
            );
        }

        // Key simulation options survive. Durations are written at 1-minute
        // granularity (fmt_duration_hm), so allow up to 60 s of rounding.
        let o1 = &net1.options;
        let o2 = &net2.options;
        assert_eq!(o1.flow_units, o2.flow_units, "{name}: flow units changed");
        assert_eq!(
            o1.head_loss_formula, o2.head_loss_formula,
            "{name}: headloss formula changed"
        );
        assert_eq!(
            o1.demand_model, o2.demand_model,
            "{name}: demand model changed"
        );
        assert_eq!(
            o1.quality_mode, o2.quality_mode,
            "{name}: quality mode changed"
        );
        assert_eq!(o1.trace_node, o2.trace_node, "{name}: trace node changed");
        assert!(
            (o1.duration - o2.duration).abs() <= 60.0,
            "{name}: duration drifted: {} → {}",
            o1.duration,
            o2.duration
        );
        assert!(
            (o1.hyd_step - o2.hyd_step).abs() <= 60.0,
            "{name}: hydraulic timestep drifted: {} → {}",
            o1.hyd_step,
            o2.hyd_step
        );
        assert!(
            close(o1.specific_gravity, o2.specific_gravity),
            "{name}: specific gravity drifted"
        );
        assert!(
            close(o1.demand_multiplier, o2.demand_multiplier),
            "{name}: demand multiplier drifted"
        );
        assert_eq!(
            o1.default_pattern, o2.default_pattern,
            "{name}: default pattern changed"
        );
        assert_eq!(
            o1.emitter_backflow, o2.emitter_backflow,
            "{name}: emitter backflow flag changed"
        );
        assert!(
            close_rel(o1.bulk_coeff, o2.bulk_coeff),
            "{name}: global bulk coeff drifted: {} → {}",
            o1.bulk_coeff,
            o2.bulk_coeff
        );
        assert!(
            close_rel(o1.wall_coeff, o2.wall_coeff),
            "{name}: global wall coeff drifted: {} → {}",
            o1.wall_coeff,
            o2.wall_coeff
        );
        assert!(
            close_rel(o1.roughness_reaction_factor, o2.roughness_reaction_factor),
            "{name}: roughness correlation factor drifted: {} → {}",
            o1.roughness_reaction_factor,
            o2.roughness_reaction_factor
        );
        assert_eq!(o1.wall_order, o2.wall_order, "{name}: wall order changed");

        // [REPORT] options survive verbatim.
        assert_eq!(net1.report, net2.report, "{name}: report options changed");

        // Display metadata survives.
        assert_eq!(
            net1.coordinates.len(),
            net2.coordinates.len(),
            "{name}: coordinate count changed"
        );
        assert_eq!(net1.node_tags, net2.node_tags, "{name}: node tags changed");
        assert_eq!(net1.link_tags, net2.link_tags, "{name}: link tags changed");
        assert_eq!(net1.vertices, net2.vertices, "{name}: vertices changed");
    }

    /// Parse a fixture, write, re-parse, and apply both the baseline and the
    /// strict equivalence checks.
    fn round_trip_fixture_strict(name: &str) {
        let path = fixture(name);
        let original_bytes =
            std::fs::read(&path).unwrap_or_else(|e| panic!("could not read {name}: {e}"));
        let net1 = parse(&original_bytes)
            .unwrap_or_else(|e| panic!("first parse of {name} failed: {e:?}"));
        let written = write_inp(&net1);
        let net2 = parse(&written).unwrap_or_else(|e| {
            let s = String::from_utf8_lossy(&written);
            panic!("second parse of {name} failed: {e:?}\n\nwritten INP:\n{s}");
        });

        round_trip_fixture(name); // baseline checks (counts, IDs, kinds, elevations)
        assert_round_trip_equivalent(name, &net1, &net2);

        // Writer idempotence: a second write of the re-parsed network must be
        // byte-identical to the first write. Any drift here means repeated
        // open/save cycles would keep mutating the file.
        let net2_written = write_inp(&net2);
        assert_eq!(
            String::from_utf8_lossy(&written),
            String::from_utf8_lossy(&net2_written),
            "{name}: write → parse → write is not idempotent"
        );
    }

    /// Fixtures whose `write_inp` output currently fails to re-parse at all.
    /// For a listed fixture the harness only asserts that the fixture itself
    /// parses. Add an entry (with a comment naming the writer defect) only to
    /// quarantine a known defect; remove it once the defect is fixed.
    /// Currently empty: every fixture's written form re-parses.
    const ROUND_TRIP_REPARSE_SKIP: &[(&str, &str)] = &[];

    /// Fixtures whose written form re-parses but loses or mutates data, so
    /// only the baseline (counts / IDs / kinds / elevations) checks run.
    /// Add an entry (with a comment naming the writer defect) only to
    /// quarantine a known defect; remove it once the defect is fixed.
    /// Currently empty: every fixture passes the strict checks.
    const ROUND_TRIP_STRICT_SKIP: &[(&str, &str)] = &[];

    /// Every fixture in tests/fixtures/wds/ must survive parse → write → parse
    /// with structure intact, and the writer must be idempotent. Fixtures on
    /// the two skip lists run reduced checks (see the list docs above).
    #[test]
    fn round_trip_every_fixture() {
        let dir = fixture("");
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .expect("fixtures dir")
            .filter_map(|e| {
                let e = e.ok()?;
                if !e.file_type().ok()?.is_file() {
                    return None;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                name.ends_with(".inp").then_some(name)
            })
            .collect();
        names.sort();
        assert!(
            names.len() >= 90,
            "expected the full fixture corpus, found {} files",
            names.len()
        );

        let mut failures: Vec<String> = Vec::new();
        for name in &names {
            let reparse_skipped = ROUND_TRIP_REPARSE_SKIP.iter().any(|(skip, _)| skip == name);
            let strict_skipped = ROUND_TRIP_STRICT_SKIP.iter().any(|(skip, _)| skip == name);
            let check = std::panic::AssertUnwindSafe(|| {
                if reparse_skipped {
                    // Writer output is known not to re-parse: only require
                    // that the fixture itself parses.
                    let bytes = std::fs::read(fixture(name)).expect("read fixture");
                    parse(&bytes).expect("fixture must parse");
                } else if strict_skipped {
                    round_trip_fixture(name);
                } else {
                    round_trip_fixture_strict(name);
                }
            });
            if let Err(panic) = std::panic::catch_unwind(check) {
                let msg = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "unknown panic".to_string());
                // Keep only the first line of long messages (written INP dumps).
                let first_line = msg.lines().next().unwrap_or("").to_string();
                failures.push(format!("{name}: {first_line}"));
            }
        }
        assert!(
            failures.is_empty(),
            "{} fixture(s) failed the round-trip harness:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    // ── Round-trip fixtures ──────────────────────────────────────────────────

    #[test]
    fn round_trip_four_node_loop() {
        round_trip_fixture("four_node_loop.inp");
    }

    #[test]
    fn round_trip_dual_reservoir() {
        round_trip_fixture("dual_reservoir.inp");
    }

    #[test]
    fn round_trip_multi_tank() {
        round_trip_fixture("multi_tank.inp");
    }

    #[test]
    fn round_trip_parallel_pumps() {
        round_trip_fixture("parallel_pumps.inp");
    }

    #[test]
    fn round_trip_multi_control() {
        round_trip_fixture("multi_control.inp");
    }

    #[test]
    fn round_trip_pipe_reactions() {
        round_trip_fixture("pipe_reactions.inp");
    }

    #[test]
    fn round_trip_demand_pattern() {
        round_trip_fixture("demand_pattern.inp");
    }

    #[test]
    fn round_trip_multiple_demands() {
        round_trip_fixture("multiple_demands.inp");
    }

    #[test]
    fn round_trip_emitter() {
        round_trip_fixture("emitter.inp");
    }

    #[test]
    fn round_trip_initial_quality() {
        round_trip_fixture("initial_quality.inp");
    }

    #[test]
    fn round_trip_parallel_pipes() {
        round_trip_fixture("parallel_pipes.inp");
    }

    #[test]
    fn round_trip_dead_end() {
        round_trip_fixture("dead_end.inp");
    }

    #[test]
    fn round_trip_pump_energy_full() {
        round_trip_fixture_strict("pump_energy_full.inp");
    }

    #[test]
    fn round_trip_metadata_display() {
        round_trip_fixture_strict("metadata_display.inp");
    }

    // ── Writer defect regressions ────────────────────────────────────────────

    /// Parse `inp`, then run two write→parse cycles, returning the three
    /// parsed networks (original, after one cycle, after two cycles).
    fn two_cycles(inp: &str) -> (Network, Network, Network) {
        let n1 = parse(inp.as_bytes()).expect("initial parse");
        let n2 = parse(&write_inp(&n1)).unwrap_or_else(|e| {
            panic!(
                "re-parse after first write failed: {e:?}\n{}",
                String::from_utf8_lossy(&write_inp(&n1))
            )
        });
        let n3 = parse(&write_inp(&n2)).expect("re-parse after second write");
        (n1, n2, n3)
    }

    /// Assert `a` and `b` are equal to within 1e-9 relative tolerance.
    fn assert_rel_eq(a: f64, b: f64, what: &str) {
        let tol = 1e-9 * a.abs().max(b.abs()).max(1e-30);
        assert!(
            (a - b).abs() <= tol,
            "{what}: {a} != {b} (diff {})",
            (a - b).abs()
        );
    }

    fn reaction_stability_inp(units: &str, order_wall: u32) -> String {
        format!(
            "[TITLE]\nreaction coefficient stability\n\n\
             [JUNCTIONS]\nJ1  0  10\nJ2  0  10\n\n\
             [RESERVOIRS]\nR1  100\n\n\
             [PIPES]\nP1  R1  J1  1000  12  100  0  Open\nP2  J1  J2  800  10  100  0  Open\n\n\
             [REACTIONS]\n\
             Order Wall  {order_wall}\n\
             Global Bulk  -0.5\n\
             Global Wall  -1.25\n\
             Roughness Correlation  0.75\n\
             Bulk  P1  -0.3\n\
             Wall  P1  -0.8\n\n\
             [OPTIONS]\nUnits  {units}\nHeadloss  H-W\nQuality  Chemical mg/L\n\n[END]\n"
        )
    }

    /// Reaction coefficients (bulk, first-order wall, roughness correlation,
    /// per-pipe overrides) must be numerically unchanged (~1e-9) across two
    /// save/load cycles. Exercises the length-dimension inverse (quality spec
    /// §6.5.2) that the writer previously omitted, scaling wall values by
    /// ~0.3048 per cycle in US units.
    fn assert_reaction_coeffs_stable(units: &str, order_wall: u32) {
        let inp = reaction_stability_inp(units, order_wall);
        let (n1, n2, n3) = two_cycles(&inp);
        for (label, net) in [("one cycle", &n2), ("two cycles", &n3)] {
            let o1 = &n1.options;
            let o = &net.options;
            assert_rel_eq(
                o1.bulk_coeff,
                o.bulk_coeff,
                &format!("{units} global bulk after {label}"),
            );
            assert_rel_eq(
                o1.wall_coeff,
                o.wall_coeff,
                &format!("{units} global wall after {label}"),
            );
            assert_rel_eq(
                o1.roughness_reaction_factor,
                o.roughness_reaction_factor,
                &format!("{units} roughness correlation after {label}"),
            );
            let pipe = |n: &Network| {
                n.links
                    .iter()
                    .find(|l| l.base.id == "P1")
                    .map(|l| match &l.kind {
                        LinkKind::Pipe(p) => (p.bulk_coeff.unwrap(), p.wall_coeff.unwrap()),
                        _ => unreachable!(),
                    })
                    .unwrap()
            };
            let (kb1, kw1) = pipe(&n1);
            let (kb, kw) = pipe(net);
            assert_rel_eq(kb1, kb, &format!("{units} pipe bulk after {label}"));
            assert_rel_eq(kw1, kw, &format!("{units} pipe wall after {label}"));
        }
    }

    #[test]
    fn reaction_coeffs_stable_us_units_first_order_wall() {
        assert_reaction_coeffs_stable("GPM", 1);
    }

    #[test]
    fn reaction_coeffs_stable_us_units_zero_order_wall() {
        assert_reaction_coeffs_stable("GPM", 0);
    }

    #[test]
    fn reaction_coeffs_stable_si_units_first_order_wall() {
        assert_reaction_coeffs_stable("LPS", 1);
    }

    #[test]
    fn reaction_coeffs_stable_si_units_zero_order_wall() {
        assert_reaction_coeffs_stable("LPS", 0);
    }

    /// `BACKFLOW ALLOWED NO` must be serialised as itself — not as the
    /// unrelated `Emitter Exponent` option — and survive a round-trip.
    #[test]
    fn backflow_allowed_no_round_trips() {
        let inp = "[JUNCTIONS]\nJ1  0  0\nJ2  0  0\n\n\
                   [RESERVOIRS]\nR1  100\n\n\
                   [PIPES]\nP1  R1  J1  500  12  100  0  Open\nP2  J1  J2  500  12  100  0  Open\n\n\
                   [EMITTERS]\nJ2  5.0\n\n\
                   [OPTIONS]\nUnits  GPM\nHeadloss  H-W\nBackflow Allowed  NO\n\n[END]\n";
        let n1 = parse(inp.as_bytes()).expect("parse");
        assert!(
            !n1.options.emitter_backflow,
            "fixture sets BACKFLOW ALLOWED NO"
        );
        let written = write_inp(&n1);
        let text = String::from_utf8_lossy(&written);
        assert!(
            text.contains("BACKFLOW ALLOWED NO"),
            "writer must emit BACKFLOW ALLOWED NO:\n{text}"
        );
        assert!(
            !text.contains("Emitter Exponent"),
            "default emitter exponent must not be emitted for the backflow option:\n{text}"
        );
        let n2 = parse(&written).expect("re-parse");
        assert!(
            !n2.options.emitter_backflow,
            "backflow flag lost on round-trip"
        );
    }

    /// A non-default global emitter exponent must be written (as the
    /// `EMITTER EXPONENT` option) so emitter coefficients survive re-parse.
    #[test]
    fn emitter_exponent_round_trips() {
        let inp = "[JUNCTIONS]\nJ1  0  0\nJ2  0  0\n\n\
                   [RESERVOIRS]\nR1  100\n\n\
                   [PIPES]\nP1  R1  J1  500  12  100  0  Open\nP2  J1  J2  500  12  100  0  Open\n\n\
                   [EMITTERS]\nJ2  5.0\n\n\
                   [OPTIONS]\nUnits  GPM\nHeadloss  H-W\nEmitter Exponent  0.8\n\n[END]\n";
        let (n1, _n2, n3) = two_cycles(inp);
        let emitter = |n: &Network| {
            n.nodes
                .iter()
                .find(|nd| nd.base.id == "J2")
                .map(|nd| match &nd.kind {
                    NodeKind::Junction(j) => (j.emitter_exp, j.emitter_coeff),
                    _ => unreachable!(),
                })
                .unwrap()
        };
        let (exp1, coeff1) = emitter(&n1);
        let (exp3, coeff3) = emitter(&n3);
        assert!((exp1 - 0.8).abs() < 1e-12, "exponent parsed");
        assert!((exp3 - 0.8).abs() < 1e-12, "exponent survived round-trips");
        assert_rel_eq(coeff1, coeff3, "emitter coefficient over two cycles");
    }

    /// [REPORT] per-field options (YES/NO, PRECISION, ABOVE, BELOW) and the
    /// MESSAGES flag must be serialised and re-parsed verbatim.
    #[test]
    fn report_field_options_round_trip() {
        let inp = "[JUNCTIONS]\nJ1  0  10\n\n\
                   [RESERVOIRS]\nR1  100\n\n\
                   [PIPES]\nP1  R1  J1  1000  12  100  0  Open\n\n\
                   [REPORT]\n\
                   Messages  No\n\
                   Pressure  Precision  4\n\
                   Flow  No\n\
                   Velocity  Below  0.1\n\
                   Head  Above  10\n\n\
                   [OPTIONS]\nUnits  GPM\nHeadloss  H-W\n\n[END]\n";
        let n1 = parse(inp.as_bytes()).expect("parse");
        assert!(!n1.report.messages);
        assert_eq!(n1.report.fields.len(), 4);
        let n2 = parse(&write_inp(&n1)).expect("re-parse");
        assert_eq!(n1.report, n2.report, "report options changed on round-trip");
        // A second write must be byte-identical (deterministic field order).
        assert_eq!(
            String::from_utf8_lossy(&write_inp(&n1)),
            String::from_utf8_lossy(&write_inp(&n2)),
            "report serialisation not idempotent"
        );
    }

    /// [LEAKAGE] coefficients must be written back (inverting the FAVAD load
    /// conversion) and survive two save/load cycles.
    #[test]
    fn leakage_coefficients_round_trip() {
        let inp = std::fs::read(fixture("leakage_favad.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        let written = write_inp(&n1);
        let text = String::from_utf8_lossy(&written);
        assert!(
            text.contains("[LEAKAGE]"),
            "writer must emit [LEAKAGE]:\n{text}"
        );
        let n3 = parse(&write_inp(&parse(&written).expect("re-parse"))).expect("second cycle");
        let leak = |n: &Network| {
            n.links
                .iter()
                .find(|l| l.base.id == "P1")
                .map(|l| match &l.kind {
                    LinkKind::Pipe(p) => (p.leak_coeff_1, p.leak_coeff_2),
                    _ => unreachable!(),
                })
                .unwrap()
        };
        let (k1a, k2a) = leak(&n1);
        let (k1b, k2b) = leak(&n3);
        assert!(
            k1a > 0.0 && k2a > 0.0,
            "fixture has non-zero FAVAD coefficients"
        );
        // First cycle rounds pipe length to 4 decimals in user units; the
        // internal coefficients must still match to formatting noise, and be
        // exactly stable afterwards.
        assert_rel_eq(k1a, k1b, "leak_coeff_1 over two cycles");
        assert_rel_eq(k2a, k2b, "leak_coeff_2 over two cycles");
    }

    /// The default pattern must be written with the EPANET `PATTERN` keyword
    /// (the reader does not recognise `Default Pattern`).
    #[test]
    fn default_pattern_written_with_epanet_keyword() {
        let inp = std::fs::read(fixture("demand_categories.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        assert_eq!(n1.options.default_pattern.as_deref(), Some("PAT1"));
        let written = write_inp(&n1);
        let text = String::from_utf8_lossy(&written);
        assert!(
            !text.contains("Default Pattern"),
            "non-EPANET keyword:\n{text}"
        );
        let n2 = parse(&written).expect("re-parse");
        assert_eq!(n2.options.default_pattern.as_deref(), Some("PAT1"));
        assert_eq!(n1.patterns.len(), n2.patterns.len());
    }

    /// GPV: the [VALVES] Setting column must hold the head-loss curve ID.
    #[test]
    fn gpv_setting_written_as_curve_id() {
        let inp = std::fs::read(fixture("gpv_valve.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        let n2 = parse(&write_inp(&n1)).expect("re-parse");
        let valve = n2
            .links
            .iter()
            .find_map(|l| match &l.kind {
                LinkKind::Valve(v) => Some(v),
                _ => None,
            })
            .expect("valve present");
        assert_eq!(valve.valve_type, ValveType::Gpv);
        assert_eq!(valve.curve.as_deref(), Some("HC1"));
    }

    /// PCV: the optional 8th [VALVES] field must carry the loss-ratio curve.
    #[test]
    fn pcv_loss_ratio_curve_written() {
        let inp = std::fs::read(fixture("pcv_valve.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        let n2 = parse(&write_inp(&n1)).expect("re-parse");
        let (setting, valve) = n2
            .links
            .iter()
            .find_map(|l| match &l.kind {
                LinkKind::Valve(v) => Some((l.base.initial_setting, v)),
                _ => None,
            })
            .expect("valve present");
        assert_eq!(valve.valve_type, ValveType::Pcv);
        assert_eq!(valve.curve.as_deref(), Some("LC1"));
        assert!(
            (setting.unwrap() - 50.0).abs() < 1e-6,
            "percent-open setting kept"
        );
    }

    /// Overflow tank without a volume curve: the VolCurve column must hold
    /// the `*` placeholder so YES stays in the Overflow field.
    #[test]
    fn tank_overflow_written_with_star_placeholder() {
        let inp = std::fs::read(fixture("tank_overflow.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        let n2 = parse(&write_inp(&n1)).expect("re-parse");
        let tank = n2
            .nodes
            .iter()
            .find_map(|n| match &n.kind {
                NodeKind::Tank(t) => Some(t),
                _ => None,
            })
            .expect("tank present");
        assert!(tank.overflow, "overflow flag survived");
        assert!(tank.volume_curve.is_none(), "no spurious volume curve");
    }

    /// A junction with three named demand categories keeps all of them —
    /// including the first — through a save/load cycle.
    #[test]
    fn multi_category_named_demands_round_trip() {
        let inp = std::fs::read(fixture("demand_categories_named.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        let n2 = parse(&write_inp(&n1)).expect("re-parse");
        for net in [&n1, &n2] {
            let j = net
                .nodes
                .iter()
                .find(|n| n.base.id == "J1")
                .map(|n| match &n.kind {
                    NodeKind::Junction(j) => j,
                    _ => unreachable!(),
                })
                .expect("J1 present");
            assert_eq!(j.demands.len(), 3, "three categories expected");
            let names: Vec<_> = j.demands.iter().map(|d| d.name.as_deref()).collect();
            assert_eq!(
                names,
                vec![Some("Residential"), Some("Commercial"), Some("Irrigation")]
            );
            let patterns: Vec<_> = j.demands.iter().map(|d| d.pattern.as_deref()).collect();
            assert_eq!(patterns, vec![Some("PAT1"), Some("PAT2"), Some("PAT1")]);
        }
        round_trip_fixture_strict("demand_categories_named.inp");
    }

    /// Rule TIME/CLOCKTIME premise values must be written as H:MM(:SS) — a
    /// bare number is re-parsed as HOURS, multiplying the stored seconds by
    /// 3600 on every save/load cycle.
    #[test]
    fn rule_clocktime_premises_stable_across_cycles() {
        let inp = std::fs::read(fixture("rules_clocktime.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        let premise_values = |n: &Network| -> Vec<f64> {
            n.rules
                .iter()
                .flat_map(|r| r.premises.iter().map(|p| p.value))
                .collect()
        };
        // 6:30:00 = 23 400 s, 22:00 = 79 200 s, 2:00 = 7 200 s.
        assert_eq!(premise_values(&n1), vec![23_400.0, 79_200.0, 7_200.0]);

        let n2 = parse(&write_inp(&n1)).expect("re-parse");
        let n3 = parse(&write_inp(&n2)).expect("second cycle");
        assert_eq!(
            premise_values(&n1),
            premise_values(&n3),
            "TIME/CLOCKTIME premise values corrupted across save/load cycles"
        );
    }

    /// Viscosity/diffusivity must be written in relative-multiplier form:
    /// the absolute form (~1e-9 m²/s) collapses to 0.000000 under {:.6},
    /// silently disabling wall-reaction mass transfer on reload.
    #[test]
    fn viscosity_diffusivity_stable_across_cycles() {
        let inp = std::fs::read(fixture("viscosity_diffusivity.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        assert_rel_eq(n1.options.viscosity, 1.5 * 1.022e-6, "parsed viscosity");
        assert_rel_eq(n1.options.diffusivity, 2.0 * 1.208e-9, "parsed diffusivity");

        let written = write_inp(&n1);
        let text = String::from_utf8_lossy(&written);
        assert!(
            !text.contains("Diffusivity     0.000000"),
            "diffusivity collapsed to zero:\n{text}"
        );

        let n2 = parse(&written).expect("re-parse");
        let n3 = parse(&write_inp(&n2)).expect("second cycle");
        assert_rel_eq(
            n1.options.viscosity,
            n3.options.viscosity,
            "viscosity over two cycles",
        );
        assert_rel_eq(
            n1.options.diffusivity,
            n3.options.diffusivity,
            "diffusivity over two cycles",
        );
    }

    /// HTOL/QTOL/RQTOL are parsed but were never written; they must now
    /// survive two save/load cycles with the exact inverse unit conversion.
    #[test]
    fn solver_tolerances_stable_across_cycles() {
        let inp = std::fs::read(fixture("solver_tolerances.inp")).expect("read fixture");
        let (n1, n2, n3) = two_cycles(std::str::from_utf8(&inp).expect("utf8"));
        assert_rel_eq(n1.options.head_tol, 0.005 / 3.2808, "parsed HTOL (GPM)");
        assert_rel_eq(
            n1.options.flow_change_tol,
            0.002 / 15850.3,
            "parsed QTOL (GPM)",
        );
        assert_rel_eq(n1.options.rq_tol, 1e-5, "parsed RQTOL");
        for (label, net) in [("one cycle", &n2), ("two cycles", &n3)] {
            assert_rel_eq(
                n1.options.head_tol,
                net.options.head_tol,
                &format!("HTOL after {label}"),
            );
            assert_rel_eq(
                n1.options.flow_change_tol,
                net.options.flow_change_tol,
                &format!("QTOL after {label}"),
            );
            assert_rel_eq(
                n1.options.rq_tol,
                net.options.rq_tol,
                &format!("RQTOL after {label}"),
            );
        }
    }

    /// A non-default rule timestep must be written back (H:MM:SS).
    #[test]
    fn rule_timestep_round_trips() {
        let inp = std::fs::read(fixture("rule_timestep.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        assert_eq!(n1.options.rule_timestep, 150.0, "2 min 30 s parsed");
        let written = write_inp(&n1);
        let text = String::from_utf8_lossy(&written);
        assert!(
            text.contains("Rule Timestep      0:02:30"),
            "rule timestep must be serialised:\n{text}"
        );
        let n2 = parse(&written).expect("re-parse");
        assert_eq!(n2.options.rule_timestep, 150.0, "survived round-trip");
    }

    /// Pattern timestep equal to the hydraulic timestep (but ≠ the 3600 s
    /// reader default) must still be written — the old writer compared
    /// against the hydraulic step and silently dropped it.
    #[test]
    fn pattern_timestep_equal_to_hydraulic_round_trips() {
        let inp = std::fs::read(fixture("pattern_equals_hydraulic.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        assert_eq!(n1.options.pattern_step, 1800.0);
        assert_eq!(n1.options.hyd_step, 1800.0);
        let n2 = parse(&write_inp(&n1)).expect("re-parse");
        assert_eq!(
            n2.options.pattern_step, 1800.0,
            "pattern timestep reverted to the 3600 s default"
        );
    }

    /// Sub-minute timesteps (20 s quality step) must survive via H:MM:SS.
    #[test]
    fn sub_minute_quality_timestep_round_trips() {
        let inp = std::fs::read(fixture("sub_minute_times.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        assert_eq!(n1.options.qual_step, 20.0);
        let n2 = parse(&write_inp(&n1)).expect("re-parse");
        assert_eq!(
            n2.options.qual_step, 20.0,
            "20 s quality timestep destroyed by whole-minute rounding"
        );
    }

    /// FILLTIME/DRAINTIME premise thresholds are stored in hours and must be
    /// written back unchanged (no unit conversion in either direction).
    #[test]
    fn filltime_premise_values_round_trip_unchanged() {
        let inp = std::fs::read(fixture("rules_filltime.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        let values = |n: &Network| -> Vec<f64> {
            n.rules
                .iter()
                .flat_map(|r| r.premises.iter().map(|p| p.value))
                .collect()
        };
        assert_eq!(values(&n1), vec![2.0, 0.5], "hours thresholds parsed raw");
        let n2 = parse(&write_inp(&n1)).expect("re-parse");
        assert_eq!(values(&n2), vec![2.0, 0.5], "hours thresholds survive");
    }

    /// Default-mixing tanks (CSTR, fraction 1.0) must not produce a [MIXING]
    /// section — the old filter compared the fraction against 0.0, which is
    /// always true, and re-emitted every tank.
    #[test]
    fn default_mixing_not_written() {
        let inp = std::fs::read(fixture("mixing_cstr.inp")).expect("read fixture");
        let n1 = parse(&inp).expect("parse");
        let text = String::from_utf8_lossy(&write_inp(&n1)).into_owned();
        assert!(
            !text.contains("[MIXING]"),
            "default CSTR mixing must not be serialised:\n{text}"
        );
    }

    /// Non-default mixing still round-trips: model and fraction survive, and
    /// an explicit CSTR fraction is preserved rather than dropped.
    #[test]
    fn non_default_mixing_round_trips() {
        let inp = "[JUNCTIONS]\nJ1  0  10\n\n\
                   [RESERVOIRS]\nR1  100\n\n\
                   [TANKS]\nT1  50  10  0  20  30  0\nT2  50  10  0  20  30  0\n\n\
                   [PIPES]\nP1  R1  J1  1000  12  100  0  Open\n\
                   P2  J1  T1  500  12  100  0  Open\nP3  J1  T2  500  12  100  0  Open\n\n\
                   [MIXING]\nT1  2COMP  0.35\nT2  MIXED  0.5\n\n\
                   [OPTIONS]\nUnits  GPM\nHeadloss  H-W\n\n[END]\n";
        let (n1, _n2, n3) = two_cycles(inp);
        let mixing = |n: &Network, id: &str| {
            n.nodes
                .iter()
                .find(|nd| nd.base.id == id)
                .map(|nd| match &nd.kind {
                    NodeKind::Tank(t) => (t.mix_model, t.mix_fraction),
                    _ => unreachable!(),
                })
                .unwrap()
        };
        assert_eq!(mixing(&n1, "T1"), (MixModel::TwoCompartment, 0.35));
        assert_eq!(mixing(&n3, "T1"), (MixModel::TwoCompartment, 0.35));
        // Explicit CSTR fraction 0.5 (non-default) is preserved verbatim.
        assert_eq!(mixing(&n1, "T2"), (MixModel::Cstr, 0.5));
        assert_eq!(mixing(&n3, "T2"), (MixModel::Cstr, 0.5));
    }

    // ── Unit conversion spot-checks ──────────────────────────────────────────

    /// Pipe diameter (ft → mm) and back (mm → ft) must cancel exactly.
    #[test]
    fn pipe_diameter_unit_conversion_round_trips() {
        use crate::engine_api::model::units::make_ucf;
        use crate::engine_api::FlowUnits;

        let ucf = make_ucf(FlowUnits::Lps, 1.0);
        // 0.5 ft diameter pipe.
        let d_ft = 0.5_f64;
        let d_mm = d_ft * ucf.diam; // ft → mm
        let d_ft2 = d_mm / ucf.diam; // mm → ft
        assert!((d_ft - d_ft2).abs() < 1e-12);
    }

    /// Elevation (ft → m) and back must cancel exactly.
    #[test]
    fn elevation_unit_conversion_round_trips() {
        use crate::engine_api::model::units::make_ucf;
        use crate::engine_api::FlowUnits;

        let ucf = make_ucf(FlowUnits::Lps, 1.0);
        let elev_ft = 100.0_f64;
        let elev_m = elev_ft * ucf.elev;
        let elev_ft2 = elev_m / ucf.elev;
        assert!((elev_ft - elev_ft2).abs() < 1e-12);
    }

    /// Minor-loss round-trip: K_m → K_v → K_m must recover the original.
    #[test]
    fn minor_loss_round_trip() {
        // K_m = 0.02517 * K_v / D^4
        // K_v = K_m * D^4 / 0.02517
        let d_ft = 0.5_f64; // 6-inch pipe
        let kv_original = 0.25_f64;
        let km = 0.02517 * kv_original / d_ft.powi(4);
        let kv_recovered = km * d_ft.powi(4) / 0.02517;
        assert!((kv_original - kv_recovered).abs() < 1e-12);
    }

    /// Tank bottom-elevation invariant:
    ///   node.base.elevation = bottom_ft + min_level
    /// The writer emits bottom_ft; on re-parse the reader must reconstruct the same value.
    #[test]
    fn tank_elevation_invariant() {
        round_trip_fixture("multi_tank.inp");
        // Additionally verify the arithmetic directly.
        let bottom_ft = 10.0_f64;
        let min_level = 2.0_f64;
        let node_elev = bottom_ft + min_level;
        let bottom_recovered = node_elev - min_level;
        assert!((bottom_ft - bottom_recovered).abs() < 1e-12);
    }

    /// Reaction coefficients (per-s → per-day → per-s) must cancel exactly.
    #[test]
    fn reaction_coeff_unit_conversion() {
        let kb_per_s = -1.157e-5_f64; // representative bulk coefficient
        let kb_per_day = kb_per_s * 86400.0;
        let kb_per_s2 = kb_per_day / 86400.0;
        assert!((kb_per_s - kb_per_s2).abs() < 1e-20);
    }

    // ── fmt helpers ──────────────────────────────────────────────────────────

    #[test]
    fn fmt_duration_hm_zero() {
        assert_eq!(fmt_duration_hm(0.0), "0:00");
    }

    #[test]
    fn fmt_duration_hm_one_hour() {
        assert_eq!(fmt_duration_hm(3600.0), "1:00");
    }

    #[test]
    fn fmt_duration_hm_90_min() {
        assert_eq!(fmt_duration_hm(5400.0), "1:30");
    }

    #[test]
    fn fmt_duration_hm_24_hours() {
        assert_eq!(fmt_duration_hm(86400.0), "24:00");
    }

    #[test]
    fn fmt_duration_hm_emits_seconds_when_sub_minute() {
        assert_eq!(fmt_duration_hm(20.0), "0:00:20");
        assert_eq!(fmt_duration_hm(150.0), "0:02:30");
        assert_eq!(fmt_duration_hm(5430.0), "1:30:30");
        assert_eq!(fmt_duration_hm(23_400.0), "6:30");
    }

    #[test]
    fn fmt_clocktime_midnight() {
        assert_eq!(fmt_clocktime(0.0), "12 AM");
    }

    #[test]
    fn fmt_clocktime_noon() {
        assert_eq!(fmt_clocktime(43200.0), "12 PM");
    }

    #[test]
    fn fmt_clocktime_1pm() {
        assert_eq!(fmt_clocktime(46800.0), "1 PM");
    }

    #[test]
    fn fmt_clocktime_6_30_am() {
        assert_eq!(fmt_clocktime(6.0 * 3600.0 + 30.0 * 60.0), "6:30 AM");
    }

    /// Seconds are kept on both halves of the clock, including the two hours
    /// written as 12, and a fraction goes to the nearest whole second.
    #[test]
    fn fmt_clocktime_keeps_seconds() {
        for (secs, text) in [
            (20.0, "12:00:20 AM"),
            (23_420.0, "6:30:20 AM"),
            (43_199.0, "11:59:59 AM"),
            (43_205.0, "12:00:05 PM"),
            (72_061.0, "8:01:01 PM"),
            (23_400.4, "6:30 AM"),
            (23_400.6, "6:30:01 AM"),
            (86_399.0, "11:59:59 PM"),
            (86_399.6, "12 AM"),
            (86_400.0, "12 AM"),
        ] {
            assert_eq!(fmt_clocktime(secs), text, "{secs} s");
        }
    }

    /// Clock times were written to the whole minute, so a control or a start
    /// time with seconds in it moved by up to 30 s on every export.
    #[test]
    fn clock_times_with_seconds_read_back() {
        for (typed, secs) in [
            ("6:30:20 AM", 23_420.0),
            ("12:00:20 AM", 20.0),
            ("12:00:05 PM", 43_205.0),
            ("11:59:59 PM", 86_399.0),
        ] {
            let inp = TINY_INP.replace(
                "[END]",
                &format!(
                    "[TIMES]\nStart Clocktime  {typed}\n\n\
                     [CONTROLS]\nLINK P1 CLOSED AT CLOCKTIME {typed}\n\n[END]"
                ),
            );
            let n1 = parse(inp.as_bytes()).expect("parse");
            let written = write_inp(&n1);
            let n2 = parse(&written).expect("re-parse");
            for net in [&n1, &n2] {
                assert_eq!(net.options.start_clocktime, secs, "start, {typed}");
                assert_eq!(net.controls[0].trigger_time, Some(secs), "control, {typed}");
            }
            assert_eq!(written, write_inp(&n2), "second write, {typed}");
        }
    }

    /// A start time that reads back as midnight is the default and is left
    /// out, or the first write would state it and the second would not.
    #[test]
    fn a_start_clocktime_that_reads_back_as_midnight_is_omitted() {
        for (secs, stated) in [
            (0.0, false),
            (0.4, false),
            (86_399.6, false),
            (86_400.0, false),
            (1.0, true),
            (86_399.0, true),
        ] {
            let mut net = parse(TINY_INP.as_bytes()).expect("parse");
            net.options.start_clocktime = secs;
            let written = write_inp(&net);
            let text = String::from_utf8_lossy(&written);
            assert_eq!(text.contains("Start Clocktime"), stated, "{secs} s");
            let reread = parse(&written).expect("re-parse");
            assert_eq!(written, write_inp(&reread), "second write, {secs} s");
        }
    }

    /// A curve or pattern id as long as its column ran into the next field:
    /// the tank lost its overflow flag, and the demand named a pattern that
    /// does not exist. EPANET allows 31 characters.
    #[test]
    fn long_ids_stay_apart_from_the_next_field() {
        for len in [13, 14, 15, 31] {
            let id = "X".repeat(len);
            let inp = format!(
                "[JUNCTIONS]\nJ1  0\n\n[TANKS]\nT1  0  5  0  10  20  0  {id}  YES\n\n\
                 [PIPES]\nP1  T1  J1  1000  300  100  0  Open\n\n\
                 [DEMANDS]\nJ1  5  {id}  domestic\nJ1  2  {id}  fire\n\n\
                 [PATTERNS]\n{id}  1.0  0.5\n\n\
                 [CURVES]\n;VOLUME:\n{id}  0  0\n{id}  10  3000\n\n\
                 [OPTIONS]\nUnits  LPS\nHeadloss  H-W\n\n[END]\n"
            );
            let net = parse(inp.as_bytes()).expect("parse");
            let tank = written_line(&net, "TANKS", "T1");
            assert_eq!(tank[7..], [id.as_str(), "YES"], "{len} characters");
            let demand = written_line(&net, "DEMANDS", "J1");
            assert_eq!(demand[2..], [id.as_str(), "domestic"], "{len} characters");
            let written = write_inp(&net);
            let reread = parse(&written).expect("re-parse");
            assert_eq!(written, write_inp(&reread), "{len} characters");
        }
    }

    #[test]
    fn disabled_control_round_trips() {
        // EPANET 2.3 DISABLED controls: previously the token was silently
        // ignored on read (the control ran anyway) and disabled controls were
        // dropped entirely on write. Both directions must now be lossless.
        let inp = b"[TITLE]\nt\n\
            [JUNCTIONS]\nJ1  0  10\n\
            [RESERVOIRS]\nR1  100\n\
            [PIPES]\nP1  R1  J1  1000  12  100  0\n\
            [CONTROLS]\n\
            LINK P1 CLOSED AT TIME 2:00 DISABLED\n\
            LINK P1 OPEN AT TIME 4:00\n\
            [END]\n";

        let net1 = parse(inp).expect("parse with DISABLED control");
        assert_eq!(net1.controls.len(), 2);
        assert!(!net1.controls[0].enabled, "DISABLED must parse as inactive");
        assert!(net1.controls[1].enabled);

        let written = write_inp(&net1);
        let text = String::from_utf8_lossy(&written);
        assert_eq!(
            text.matches("DISABLED").count(),
            1,
            "writer must emit exactly the one disabled control"
        );

        let net2 = parse(&written).expect("re-parse written INP");
        assert_eq!(net2.controls.len(), 2);
        assert!(!net2.controls[0].enabled, "enabled flag lost on round-trip");
        assert!(net2.controls[1].enabled);
    }
}
