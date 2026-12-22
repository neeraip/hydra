//! End-to-end demand reliability (analysis spec §3.2): solve a model, write
//! its `.out`, read the file back, and check the report against figures
//! worked out by hand.
//!
//! These go through the real writer and the real reader because the defect
//! they guard against lived between the two: the reader took the pressure-unit
//! code for the flow-unit code, so every file not in CFS had its delivered
//! demand scaled by the wrong unit, and pressure-deficient networks were
//! reported as fully supplied.

use hydra_common::FragmentItem;
use hydra_engine_wds::analysis::source::ResultsSource;
use hydra_engine_wds::{
    compute_demand_reliability_from_out, produce_report_block, DemandModel,
    DemandReliabilityReport, FlowUnits, Network, NodeKind, Simulation,
};
use hydra_interop_epanet as io;
use hydra_interop_epanet::out_reader::{read_flow_units_code, OutFileSource};
use hydra_interop_epanet::out_writer::OutStreamWriter;
use std::sync::atomic::{AtomicU64, Ordering};

/// Every flow unit with its code in the file (model spec §3.1 table order).
const FLOW_UNIT_CODES: [(FlowUnits, i32); 11] = [
    (FlowUnits::Cfs, 0),
    (FlowUnits::Gpm, 1),
    (FlowUnits::Mgd, 2),
    (FlowUnits::Imgd, 3),
    (FlowUnits::Afd, 4),
    (FlowUnits::Lps, 5),
    (FlowUnits::Lpm, 6),
    (FlowUnits::Mld, 7),
    (FlowUnits::Cmh, 8),
    (FlowUnits::Cmd, 9),
    (FlowUnits::Cms, 10),
];

/// Two junctions at datum, fed through pipes short and wide enough that
/// their head loss is negligible, so junction pressure is the reservoir head.
///
/// With a minimum pressure of zero, delivery is
/// `demand * sqrt(pressure / required pressure)`. Each caller asks for four
/// times the pressure the reservoir gives, so exactly half is delivered.
fn pda_model(units: &str, head: f64, required_pressure: f64, diameter: f64) -> Network {
    let inp = format!(
        "
[JUNCTIONS]
 J1  0  10
 J2  0  20

[RESERVOIRS]
 R1  {head}

[PIPES]
 P1  R1  J1  1  {diameter}  140  0  Open
 P2  J1  J2  1  {diameter}  140  0  Open

[TIMES]
 DURATION            2:00
 HYDRAULIC TIMESTEP  1:00
 REPORT TIMESTEP     1:00

[OPTIONS]
 UNITS              {units}
 HEADLOSS           H-W
 DEMAND MODEL       PDA
 MINIMUM PRESSURE   0
 REQUIRED PRESSURE  {required_pressure}

[END]
"
    );
    io::parse(inp.as_bytes()).expect("fixture parses")
}

/// Run `network`, persist its results in `output_units`, and hand the file to
/// `check`. The file is removed afterwards.
fn with_results<T>(
    network: &Network,
    output_units: FlowUnits,
    check: impl FnOnce(&std::path::Path) -> T,
) -> T {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "hydra-demand-reliability-{}-{}.out",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));

    let mut sim = Simulation::from_network(network.clone()).expect("loads");
    let file = std::fs::File::create(&path).expect("create .out");
    let mut out = OutStreamWriter::begin(file, &sim, "model.inp", "", output_units).expect("begin");
    out.append_available(&sim).expect("append");
    loop {
        let dt = sim.step_hydraulics().expect("step");
        out.append_available(&sim).expect("append");
        if dt == 0.0 {
            break;
        }
    }
    drop(out.finish(&sim).expect("finish"));

    let result = check(&path);
    let _ = std::fs::remove_file(&path);
    result
}

fn reliability(network: &Network, output_units: FlowUnits) -> DemandReliabilityReport {
    with_results(network, output_units, |path| {
        let source = OutFileSource::open(path).expect("open .out");
        compute_demand_reliability_from_out(&source, network).expect("reliability")
    })
}

/// Half of a 30-unit demand is met in each of the three reporting periods
/// (0, 1 and 2 h). `cubic_metres_per_second` is one flow unit in SI.
fn assert_half_delivered(report: &DemandReliabilityReport, cubic_metres_per_second: f64) {
    let close = |what: &str, actual: f64, expected: f64| {
        assert!(
            (actual - expected).abs() < 1e-3 * expected,
            "{what}: got {actual}, expected {expected}"
        );
    };
    let summary = &report.summary;
    let required = 30.0 * cubic_metres_per_second * 3.0 * 3600.0;
    assert_eq!(summary.period_count, 3);
    close("required volume", summary.required_volume, required);
    close("delivered volume", summary.delivered_volume, required / 2.0);
    close("unmet volume", summary.unmet_volume, required / 2.0);
    close("network reliability", summary.reliability_ratio(), 0.5);
    assert_eq!(summary.surplus_volume, 0.0);
    // Both junctions, all three periods.
    assert_eq!(summary.deficit_periods, 6);
    for node in &report.nodes {
        close(&node.node_id, node.reliability_ratio(), 0.5);
    }
}

#[test]
fn partial_delivery_is_reported_in_lps() {
    let network = pda_model("LPS", 20.0, 80.0, 1000.0);
    assert_half_delivered(&reliability(&network, FlowUnits::Lps), 1.0e-3);
}

#[test]
fn partial_delivery_is_reported_in_gpm() {
    // 10 psi at the junctions: 1.4219 psi per metre of head, 3.2808 ft per
    // metre (model spec §3).
    let head_ft = 10.0 / 1.4219 * 3.2808;
    let network = pda_model("GPM", head_ft, 40.0, 40.0);
    // A US gallon is 3.785411784 L.
    assert_half_delivered(
        &reliability(&network, FlowUnits::Gpm),
        3.785_411_784e-3 / 60.0,
    );
}

/// The unit a file is written in must not change what the report says: the
/// writer converts out of SI and the analysis converts back.
#[test]
fn reliability_does_not_depend_on_the_unit_the_file_is_written_in() {
    let network = pda_model("LPS", 20.0, 80.0, 1000.0);
    for (units, _) in FLOW_UNIT_CODES {
        assert_half_delivered(&reliability(&network, units), 1.0e-3);
    }
}

/// A fully served network has no deficit periods, whatever unit its file is
/// written in. Delivered demand is read back from 32-bit values, so a demand
/// this large comes back short by more than the absolute tolerance in some
/// units, and that is rounding rather than a shortfall.
#[test]
fn full_delivery_is_not_a_deficit_in_any_flow_unit() {
    let mut network = pda_model("LPS", 80.0, 20.0, 1000.0);
    network.options.demand_model = DemandModel::DemandDriven;
    for base in [100.0, 123.4, 333.3, 777.7] {
        // Litres per second, held in SI.
        for node in &mut network.nodes {
            if let NodeKind::Junction(junction) = &mut node.kind {
                junction.demands[0].base_demand = base * 1.0e-3;
            }
        }
        for (units, _) in FLOW_UNIT_CODES {
            let report = reliability(&network, units);
            assert_eq!(
                report.summary.deficit_periods, 0,
                "{base} L/s written in {units:?}: worst deficit {} m³/s",
                report.summary.max_node_deficit_rate
            );
        }
    }
}

/// The report's worst-junctions table follows the same rule: it lists the
/// junctions that were short of water and nothing else.
#[test]
fn the_worst_junctions_table_leaves_out_fully_served_junctions() {
    let listed = |network: &Network, units: FlowUnits| {
        with_results(network, units, |path| {
            let source = OutFileSource::open(path).expect("open .out");
            let fragment =
                produce_report_block("wds.demand-reliability", &source, network, None, None)
                    .expect("block");
            fragment
                .items
                .iter()
                .find_map(|item| match item {
                    FragmentItem::Table { table } => Some(table.rows.len()),
                    _ => None,
                })
                .unwrap_or(0)
        })
    };
    let mut served = pda_model("LPS", 80.0, 20.0, 1000.0);
    served.options.demand_model = DemandModel::DemandDriven;
    let short = pda_model("LPS", 20.0, 80.0, 1000.0);
    for (units, _) in FLOW_UNIT_CODES {
        assert_eq!(listed(&served, units), 0, "fully served, {units:?}");
        assert_eq!(listed(&short, units), 2, "half served, {units:?}");
    }
}

#[test]
fn every_flow_unit_code_round_trips_through_the_file() {
    let network = pda_model("LPS", 20.0, 80.0, 1000.0);
    for (units, code) in FLOW_UNIT_CODES {
        with_results(&network, units, |path| {
            assert_eq!(
                read_flow_units_code(path).expect("read code"),
                code,
                "{units:?}"
            );
            let source = OutFileSource::open(path).expect("open .out");
            assert_eq!(
                source.flow_units_code().expect("source code"),
                code,
                "{units:?} via source"
            );
        });
    }
}
