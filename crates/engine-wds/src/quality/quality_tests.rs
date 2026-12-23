// Physics-based quality engine tests.
//
// Each test constructs a network programmatically via TestNetworkBuilder,
// initialises quality state, and checks results against values derived
// from the spec equations — not EPANET output.
//
// Unlike hydraulics tests, quality tests set link flows *manually* to isolate
// quality physics from the hydraulic solver.

use crate::test_support::TestNetworkBuilder;
use crate::{MixModel, QualityMode, QualitySource, SimulationOptions, SourceType};
use approx::{assert_abs_diff_eq, assert_relative_eq};

use crate::quality::{advance_quality, init_quality};

// ═══════════════════════════════════════════════════════════════════════════════
// Chemical transport — concentration front through a pipe
// ═══════════════════════════════════════════════════════════════════════════════

/// A reservoir at concentration C=10 feeds a pipe to a junction (C=0).
/// After the pipe is fully flushed (dt ≥ V_pipe / Q), the junction should
/// reach the reservoir concentration.
///
/// Pipe volume = π r² L (in internal units: m, m³).
/// Flow ≈ 0.028317 m³/s (= 1.0 ft³/s, constant).
/// Travel time = V / Q.
///
/// We advance quality for dt_h > travel_time and verify the downstream node
/// picks up the source concentration.
#[test]
fn chemical_front_reaches_downstream() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 10.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", 10.0)
        .junction("J1", 0.0, 0.0) // no demand, quality starts at 0
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0);

    let (net, ns, mut ls, _favad) = builder.build_with_favad();

    // Set a constant flow of 1.0 CFS = 0.028317 m³/s through the pipe (from R1 → J1).
    ls[0].flow = 0.028317_f64;

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Pipe volume in SI: D=12in=0.3048m, L=100ft=30.48m
    // V = π × (0.1524)² × 30.48 ≈ 2.224 m³
    let d_m = 0.3048_f64;
    let l_m = 30.48_f64;
    let pipe_vol = std::f64::consts::PI * (d_m / 2.0).powi(2) * l_m;
    let travel_time = pipe_vol / 0.028317_f64; // ≈ 78.5 s

    // Advance for 3× travel time to ensure complete flushing.
    let dt_h = travel_time * 3.0;
    advance_quality(&mut state, &net, &ns, &ls, dt_h, 0.0);

    // Junction (index 1) should now have the reservoir concentration.
    assert_abs_diff_eq!(state.node_conc[1], 10.0, epsilon = 0.1);

    // Reservoir (index 0) should still be at 10.0.
    assert_abs_diff_eq!(state.node_conc[0], 10.0, epsilon = 0.01);
}

// ═══════════════════════════════════════════════════════════════════════════════
// Chemical transport — zero flow means no transport
// ═══════════════════════════════════════════════════════════════════════════════

/// With zero flow, the concentration front does not move. The downstream node
/// remains at its initial concentration.
#[test]
fn zero_flow_no_transport() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 60.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", 10.0)
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 1000.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 0.0; // stagnant

    let mut state = init_quality(&net, &ns, &ls).unwrap();
    advance_quality(&mut state, &net, &ns, &ls, 3600.0, 0.0);

    // Junction should still be at 0 (no transport with zero flow).
    // (EPANET noflowqual: uses upstream seg concentration but with zero flow
    //  the segments don't advance, so downstream gets its initial value.)
    assert_abs_diff_eq!(state.node_conc[1], 0.0, epsilon = 0.1);
}

// ═══════════════════════════════════════════════════════════════════════════════
// Water age — increases by dt/3600 per period
// ═══════════════════════════════════════════════════════════════════════════════

/// In AGE mode with zero flow, every segment and node ages by dt_h/3600 hours
/// per hydraulic period.
#[test]
fn age_increases_uniformly_no_flow() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Age,
            qual_step: 3600.0,
            hyd_step: 3600.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0) // reservoirs inject age=0 water
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 0.0; // stagnant

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Advance one 3600-s period with one 3600-s quality sub-step.
    advance_quality(&mut state, &net, &ns, &ls, 3600.0, 0.0);

    // Pipe segments should have aged by exactly 1.0 hour.
    if let Some(pq) = &state.pipe_quality[0] {
        for seg in &pq.segments {
            assert_abs_diff_eq!(seg.concentration, 1.0, epsilon = 1e-12);
        }
    }

    // Advance another period.
    advance_quality(&mut state, &net, &ns, &ls, 3600.0, 3600.0);

    // Segments should now be at 2.0 hours.
    if let Some(pq) = &state.pipe_quality[0] {
        for seg in &pq.segments {
            assert_abs_diff_eq!(seg.concentration, 2.0, epsilon = 1e-12);
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// First-order bulk decay — C(t) ≈ C₀ × e^(kb × t)
// ═══════════════════════════════════════════════════════════════════════════════

/// First-order bulk decay in a pipe segment: after many small quality steps,
/// concentration should approximate C₀ × e^(kb × t).
///
/// Uses stagnant flow so only reactions act (no transport).
/// Global bulk coefficient = −0.5 /day → converted to /second in build.
#[test]
fn first_order_bulk_decay() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 60.0, // fine sub-steps for accuracy
            hyd_step: 3600.0,
            duration: 7200.0,
            bulk_coeff: -0.5, // /day (will be converted to /s)
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", 10.0)
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 0.0; // stagnant — reactions only

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Set all pipe segments to initial concentration C₀ = 10.0
    if let Some(pq) = &mut state.pipe_quality[0] {
        for seg in &mut pq.segments {
            seg.concentration = 10.0;
        }
    }
    state.mass_balance.init = crate::quality::shared::total_mass(&state);

    // Advance one hydraulic period (1 hour = 3600 s).
    let dt_h = 3600.0;
    advance_quality(&mut state, &net, &ns, &ls, dt_h, 0.0);

    // Expected: C(t) = C₀ × e^(kb_per_sec × t)
    // kb_per_sec = −0.5 / 86400 = −5.787e-6
    let kb_per_sec: f64 = -0.5 / 86400.0;
    let c_expected = 10.0 * (kb_per_sec * dt_h).exp();

    // Check pipe segment concentrations
    if let Some(pq) = &state.pipe_quality[0] {
        for seg in &pq.segments {
            // Euler method with 60-second steps gives close approximation
            // to the analytical exponential. Allow ~1%.
            assert_relative_eq!(seg.concentration, c_expected, max_relative = 0.01);
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Mass conservation — inert system
// ═══════════════════════════════════════════════════════════════════════════════

/// In a system with no reactions and zero flow, the total mass of constituent
/// (Σ V_segment × C_segment) should be perfectly conserved (no mass enters
/// or leaves, no decay).
#[test]
fn mass_conserved_no_reactions() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 30.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", 5.0)
        .junction("J1", 0.0, 0.0)
        .junction("J2", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 200.0, 12.0, 100.0)
        .hw_pipe("P2", "J1", "J2", 200.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    // Zero flow → no mass transport, no sinks/sources active.
    ls[0].flow = 0.0;
    ls[1].flow = 0.0;

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Set different initial concentrations in pipe segments
    if let Some(pq) = &mut state.pipe_quality[0] {
        for seg in &mut pq.segments {
            seg.concentration = 8.0;
        }
    }
    if let Some(pq) = &mut state.pipe_quality[1] {
        for seg in &mut pq.segments {
            seg.concentration = 3.0;
        }
    }
    state.mass_balance.init = crate::quality::shared::total_mass(&state);

    // Advance a hydraulic period (no flow, no reactions).
    advance_quality(&mut state, &net, &ns, &ls, 600.0, 0.0);

    // Mass should be perfectly conserved: init == final.
    let ratio = state.mass_balance.ratio();
    assert_abs_diff_eq!(ratio, 1.0, epsilon = 1e-10);
}

/// Mass carried out of the network into a fixed-grade reservoir sink must be
/// charged to the outflow ledger (§6.9). Water flows R1 → J1 → R2; the mass
/// initially in pipe P2 sweeps into the R2 sink. With a zero-quality supply and
/// no reactions the balance must still close — before the fix the reservoir-sink
/// mass was dropped and ρ_m fell below 1.
#[test]
fn mass_balance_charges_reservoir_sink_outflow() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 60.0,
            duration: 3600.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", 0.0)
        .junction("J1", 0.0, 0.0)
        .reservoir("R2", 50.0)
        .node_quality("R2", 0.0)
        .hw_pipe("P1", "R1", "J1", 200.0, 12.0, 100.0)
        .hw_pipe("P2", "J1", "R2", 200.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    // Positive flow R1 → J1 → R2 (both pipes carry flow into the R2 sink).
    ls[0].flow = 0.02;
    ls[1].flow = 0.02;

    let mut state = init_quality(&net, &ns, &ls).unwrap();
    // Pre-fill pipe P2 with constituent so real mass sweeps into the sink.
    if let Some(pq) = &mut state.pipe_quality[1] {
        for seg in &mut pq.segments {
            seg.concentration = 10.0;
        }
    }
    state.mass_balance.init = crate::quality::shared::total_mass(&state);

    advance_quality(&mut state, &net, &ns, &ls, 3600.0, 0.0);

    // The mass that left into R2 is charged to the outflow ledger, so the
    // balance closes despite the network losing mass through the reservoir.
    assert!(
        state.mass_balance.demand > 0.0,
        "reservoir-sink mass should be charged to the outflow ledger"
    );
    assert_abs_diff_eq!(state.mass_balance.ratio(), 1.0, epsilon = 1e-9);
}

/// Shared setup: reservoir (quality 0) → pipe → a full tank that overflows under
/// sustained inflow. Returns the quality state after one hydraulic period and the
/// tank's v_max. `mix` selects the tank mixing model.
fn overflowing_tank_state(mix: MixModel, frac: f64) -> (crate::quality::QualityState, f64) {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 60.0,
            duration: 3600.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", 0.0)
        .tank_with_mixing("T1", 0.0, 10.0, 0.0, 10.0, 20.0, mix, frac)
        .node_quality("T1", 10.0)
        .hw_pipe("P1", "R1", "T1", 100.0, 12.0, 100.0);

    let (mut net, mut ns, mut ls, _) = builder.build_with_favad();
    let t_idx = 1;
    let v_max = match &net.nodes[t_idx].kind {
        crate::NodeKind::Tank(t) => t.volume_from_level(t.max_level, &net.curves),
        _ => unreachable!(),
    };
    if let crate::NodeKind::Tank(t) = &mut net.nodes[t_idx].kind {
        t.overflow = true;
    }
    ns[t_idx].volume = v_max; // start full
    ns[t_idx].net_flow = 0.02; // sustained net inflow → overflow
    ls[0].flow = 0.02; // R1 → T1

    let mut state = init_quality(&net, &ns, &ls).unwrap();
    state.mass_balance.init = crate::quality::shared::total_mass(&state);
    advance_quality(&mut state, &net, &ns, &ls, 3600.0, 0.0);
    (state, v_max)
}

/// A full CSTR tank with `overflow = true` and sustained net inflow must keep its
/// stored volume clamped at v_max — before the fix the quality volume grew
/// unbounded (retaining the spilled water and wrongly diluting the tank). Mass
/// stays conserved with the spill charged to the outflow ledger.
#[test]
fn cstr_tank_overflow_clamps_volume_and_conserves_mass() {
    let (state, v_max) = overflowing_tank_state(MixModel::Cstr, 1.0);
    match &state.tank_quality[1] {
        Some(crate::quality::shared::TankQuality::Cstr { volume, .. }) => assert!(
            *volume <= v_max + 1e-9,
            "CSTR volume {volume} must stay clamped at v_max {v_max}"
        ),
        _ => panic!("expected a CSTR tank"),
    }
    assert!(
        state.mass_balance.demand > 0.0,
        "spill must be charged to the outflow ledger"
    );
    assert_abs_diff_eq!(state.mass_balance.ratio(), 1.0, epsilon = 1e-6);
}

/// A full two-compartment tank with `overflow = true` leaked its stagnant-zone
/// surplus before the fix (ρ_m < 1). Charging the spill closes the balance.
#[test]
fn two_compartment_tank_overflow_conserves_mass() {
    let (state, _v_max) = overflowing_tank_state(MixModel::TwoCompartment, 0.5);
    assert!(
        state.mass_balance.demand > 0.0,
        "spill must be charged to the outflow ledger"
    );
    assert_abs_diff_eq!(state.mass_balance.ratio(), 1.0, epsilon = 1e-6);
}

/// Volume of water in a FIFO or LIFO tank's segments.
fn stored_volume(state: &crate::quality::QualityState, node: usize) -> f64 {
    use crate::quality::shared::TankQuality;
    match state.tank_quality[node].as_ref() {
        Some(TankQuality::Fifo { segments }) => segments.iter().map(|s| s.volume).sum(),
        Some(TankQuality::Lifo { segments }) => segments.iter().map(|s| s.volume).sum(),
        _ => panic!("expected a segment tank"),
    }
}

/// §6.7.3, §6.7.4: a segment tank spills over its rim as the others do.
#[test]
fn a_segment_tank_spills_only_what_is_over_its_rim() {
    // The tank holds 10 and takes in 72 m³, all of it at 0 but the 2.2 m³ that
    // stood in the pipe at 10. FIFO spills the old water, LIFO the new.
    for (mix, spilled) in [(MixModel::Fifo, 720.0), (MixModel::Lifo, 22.24)] {
        let (state, v_max) = overflowing_tank_state(mix, 1.0);
        assert_abs_diff_eq!(stored_volume(&state, 1), v_max, epsilon = 1e-9);
        let ratio = state.mass_balance.ratio();
        assert!((ratio - 1.0).abs() < 1e-9, "{mix:?}: ratio {ratio}");
        assert_abs_diff_eq!(state.mass_balance.demand, spilled, epsilon = 0.01);
    }
}

/// §6.7: a tank that fills to its rim within a period keeps all it took in,
/// and one that then runs dry still reports the water it last held.
#[test]
fn a_segment_tank_that_fills_and_empties_keeps_its_water() {
    for mix in [MixModel::Fifo, MixModel::Lifo] {
        let builder = TestNetworkBuilder::new()
            .with_options(SimulationOptions {
                quality_mode: QualityMode::Chemical,
                qual_step: 300.0,
                ..SimulationOptions::default()
            })
            .reservoir("R1", 100.0)
            .node_quality("R1", 1.0)
            .tank_with_mixing("T1", 0.0, 5.0, 0.0, 10.0, 20.0, mix, 1.0)
            .node_quality("T1", 1.0)
            .hw_pipe("P1", "R1", "T1", 100.0, 12.0, 100.0);
        let (net, mut ns, mut ls, _) = builder.build_with_favad();
        let crate::NodeKind::Tank(tank) = &net.nodes[1].kind else {
            unreachable!()
        };
        let v_max = tank.volume_from_level(tank.max_level, &net.curves);
        let v0 = ns[1].volume;
        let mut state = init_quality(&net, &ns, &ls).unwrap();
        state.mass_balance.init = crate::quality::shared::total_mass(&state);

        let mut period = |from: f64, to: f64, t: f64| {
            let flow = (to - from) / 3600.0;
            (ns[1].volume, ns[1].net_flow, ls[0].flow) = (from, flow, flow);
            advance_quality(&mut state, &net, &ns, &ls, 3600.0, t);
            assert_abs_diff_eq!(stored_volume(&state, 1), to, epsilon = 1e-9);
            assert_abs_diff_eq!(state.node_conc[1], 1.0, epsilon = 1e-9);
        };
        period(v0, v_max, 0.0);
        period(v_max, 0.0, 3600.0);
        period(0.0, v0, 7200.0);
        let ratio = state.mass_balance.ratio();
        assert!((ratio - 1.0).abs() < 1e-9, "{mix:?}: ratio {ratio}");
    }
}

/// §6.7: water entering an empty tank does not mix with what it last held.
#[test]
fn an_empty_segment_tank_takes_the_quality_of_its_inflow() {
    for mix in [MixModel::Fifo, MixModel::Lifo] {
        let builder = TestNetworkBuilder::new()
            .with_options(SimulationOptions {
                quality_mode: QualityMode::Chemical,
                qual_step: 300.0,
                // Wide enough to merge anything with anything.
                quality_tolerance: 10.0,
                ..SimulationOptions::default()
            })
            .reservoir("R1", 100.0)
            .node_quality("R1", 1.0)
            .tank_with_mixing("T1", 0.0, 0.0, 0.0, 10.0, 20.0, mix, 1.0)
            .node_quality("T1", 5.0)
            .hw_pipe("P1", "R1", "T1", 1.0, 12.0, 100.0);
        let (net, mut ns, mut ls, _) = builder.build_with_favad();
        let mut state = init_quality(&net, &ns, &ls).unwrap();
        (ns[1].net_flow, ls[0].flow) = (0.01, 0.01);
        advance_quality(&mut state, &net, &ns, &ls, 3600.0, 0.0);
        // The pipe's own 0.02 m³ arrives first, at 5.
        let c = state.node_conc[1];
        assert!((1.0..1.1).contains(&c), "{mix:?}: {c}");
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Trace mode — source node propagation
// ═══════════════════════════════════════════════════════════════════════════════

/// In TRACE mode, the trace node starts at 100% and others at 0%.
/// After transporting through a pipe, the downstream node should reach 100%.
#[test]
fn trace_propagates_from_source() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Trace,
            trace_node: Some("R1".to_string()),
            qual_step: 10.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 1.0; // 1 m³/s — fast flow to flush pipe quickly

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Trace node R1 should start at 100%
    assert_abs_diff_eq!(state.node_conc[0], 100.0, epsilon = 1e-10);

    // Pipe volume in SI: D=12in=0.3048m, L=100ft=30.48m → V ≈ 2.224 m³
    // Travel time at 1 m³/s: ≈ 2.2 s. Advance 500 s (well beyond travel time).
    advance_quality(&mut state, &net, &ns, &ls, 500.0, 0.0);

    // J1 should now be ~100% trace from R1.
    assert_abs_diff_eq!(state.node_conc[1], 100.0, epsilon = 1.0);
}

// ═══════════════════════════════════════════════════════════════════════════════
// CSTR tank mixing — fully mixed concentration
// ═══════════════════════════════════════════════════════════════════════════════

/// A CSTR tank receiving inflow at concentration C_in mixes perfectly:
///
/// C_new = (V_old × C_old + Q_in × dt × C_in) / V_new
///
/// This test verifies the tank concentration converges toward the inflow
/// concentration.
#[test]
fn cstr_tank_mixing_approaches_inflow_concentration() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 60.0,
            duration: 86400.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 200.0)
        .node_quality("R1", 10.0)
        // Tank: elev=100, init_level=10, min=0, max=30, diameter=20 ft
        .tank("T1", 100.0, 10.0, 0.0, 30.0, 20.0)
        .node_quality("T1", 0.0) // tank starts at C=0
        .hw_pipe("P1", "R1", "T1", 100.0, 12.0, 100.0);

    let (net, mut ns, mut ls, _) = builder.build_with_favad();

    // Set inflow to tank: 0.5 m³/s
    ls[0].flow = 0.5;
    // Tank net_flow must be set for quality mixing
    ns[1].net_flow = 0.5;

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Set pipe segments to source concentration (10.0)
    if let Some(pq) = &mut state.pipe_quality[0] {
        for seg in &mut pq.segments {
            seg.concentration = 10.0;
        }
    }

    // Advance several hours - tank should gradually approach inflow conc
    for step in 0..10 {
        advance_quality(&mut state, &net, &ns, &ls, 3600.0, step as f64 * 3600.0);
    }

    // After many hours of inflow at C=10, tank should approach 10.0
    // (not exactly 10 because the tank volume increases with inflow)
    if let Some(tq) = &state.tank_quality[1] {
        match tq {
            crate::quality::shared::TankQuality::Cstr { conc, .. } => {
                assert!(*conc > 5.0, "tank conc should approach inflow: got {conc}");
                assert!(*conc <= 10.0, "tank conc should not exceed inflow conc");
            }
            _ => panic!("expected CSTR tank"),
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Per-pipe bulk coefficient overrides global
// ═══════════════════════════════════════════════════════════════════════════════

/// When a pipe has a per-pipe bulk_coeff, it should override the global coefficient.
/// A pipe with kb=0 (no decay) next to the global kb<0 should retain concentration.
#[test]
fn per_pipe_bulk_coeff_overrides_global() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 60.0,
            hyd_step: 3600.0,
            duration: 7200.0,
            bulk_coeff: -1.0, // aggressive global decay /day
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", 10.0)
        .junction("J1", 0.0, 0.0)
        .junction("J2", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0) // uses global kb
        .hw_pipe_with_bulk("P2", "J1", "J2", 100.0, 12.0, 100.0, 0.0); // kb=0, no decay

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 0.0; // stagnant
    ls[1].flow = 0.0;

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Set both pipes to same initial concentration
    for k in 0..2 {
        if let Some(pq) = &mut state.pipe_quality[k] {
            for seg in &mut pq.segments {
                seg.concentration = 10.0;
            }
        }
    }

    advance_quality(&mut state, &net, &ns, &ls, 3600.0, 0.0);

    // P1 (global kb=-1/day) should have decayed
    let c_p1 = state.pipe_quality[0].as_ref().unwrap().segments[0].concentration;

    // P2 (per-pipe kb=0) should retain original concentration
    let c_p2 = state.pipe_quality[1].as_ref().unwrap().segments[0].concentration;

    assert!(c_p1 < 10.0, "P1 should decay with global kb: got {c_p1}");
    assert_abs_diff_eq!(c_p2, 10.0, epsilon = 1e-10,);
}

// ═══════════════════════════════════════════════════════════════════════════════
// Series pipes — concentration propagates sequentially
// ═══════════════════════════════════════════════════════════════════════════════

/// R1(C=10) → P1 → J1 → P2 → J2. After flushing both pipes, J2 should reach
/// C=10.
#[test]
fn chemical_propagates_through_series_pipes() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 10.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", 10.0)
        .junction("J1", 0.0, 0.0)
        .junction("J2", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0)
        .hw_pipe("P2", "J1", "J2", 100.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 1.0;
    ls[1].flow = 1.0;

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Pipe volume in SI (each): D=12in=0.3048m, L=100ft=30.48m → V ≈ 2.224 m³
    // Total: 4.45 m³. Travel time at 1 m³/s: ≈ 4.4 s.
    // Advance 600 s (well beyond travel time).
    advance_quality(&mut state, &net, &ns, &ls, 600.0, 0.0);

    // Both J1 and J2 should be ≈10 mg/L.
    assert_abs_diff_eq!(state.node_conc[1], 10.0, epsilon = 0.5);
    assert_abs_diff_eq!(state.node_conc[2], 10.0, epsilon = 0.5);
}

// ═══════════════════════════════════════════════════════════════════════════════
// §6.7.3 — FIFO plug-flow tank mixing
// ═══════════════════════════════════════════════════════════════════════════════

/// FIFO mixing: oldest water exits first. When a slug of concentration C1 is
/// pushed into a tank followed by C2, the tank should discharge C1 first,
/// then C2.
///
/// R1 (C=10) → P1 → T1 (FIFO, C=0) → P2 → J1
///
/// After flushing the initial tank volume with C=10 water, the tank outflow
/// should approach 10 mg/L.
#[test]
fn fifo_tank_preserves_slug_order() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 10.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 200.0)
        .node_quality("R1", 10.0)
        .tank_with_mixing("T1", 100.0, 10.0, 0.0, 20.0, 10.0, MixModel::Fifo, 1.0)
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "T1", 10.0, 12.0, 100.0)
        .hw_pipe("P2", "T1", "J1", 10.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 1.0; // 1 m³/s inflow to tank
    ls[1].flow = 1.0; // 1 m³/s outflow from tank

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Tank starts at C=0. Inflow is C=10. After enough time, the FIFO
    // should discharge the initial C=0 water, then produce C=10.
    // Tank in SI: diam=10ft=3.048m, level=10ft=3.048m
    // V = π × (1.524)² × 3.048 ≈ 22.3 m³
    // At 1 m³/s, flush time ≈ 22 s. Advance 2000 s to fully flush.
    advance_quality(&mut state, &net, &ns, &ls, 2000.0, 0.0);

    // By now the earliest (C=0) segments should have been pushed out.
    // The outflow concentration should be close to 10.
    assert_abs_diff_eq!(state.node_conc[1], 10.0, epsilon = 1.0);
}

// ═══════════════════════════════════════════════════════════════════════════════
// §6.7.4 — LIFO stacked-layer tank mixing
// ═══════════════════════════════════════════════════════════════════════════════

/// LIFO mixing: newest water exits first. When inflow at C=10 enters a tank
/// initially at C=0, the outflow should immediately show C near 10 (newest
/// water exits first), even though old C=0 water remains at the bottom.
#[test]
fn lifo_tank_newest_exits_first() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 10.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 200.0)
        .node_quality("R1", 10.0)
        .tank_with_mixing("T1", 100.0, 10.0, 0.0, 20.0, 10.0, MixModel::Lifo, 1.0)
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "T1", 10.0, 12.0, 100.0)
        .hw_pipe("P2", "T1", "J1", 10.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 1.0;
    ls[1].flow = 1.0;

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // After a moderate advance, the LIFO outflow should be close to 10
    // because the newest water (C=10) exits first.
    advance_quality(&mut state, &net, &ns, &ls, 200.0, 0.0);

    // LIFO outflow should approach the inflow concentration quickly
    assert!(
        state.node_conc[1] > 5.0,
        "LIFO should discharge newest water first: got {}",
        state.node_conc[1]
    );
}

// ═══════════════════════════════════════════════════════════════════════════════
// §6.7.2 — Two-compartment tank mixing
// ═══════════════════════════════════════════════════════════════════════════════

/// Two-compartment mixing: a mixing zone and a stagnant zone. Inflow mixes
/// into the active zone first; stagnant zone exchanges slowly.
///
/// After extended flushing, both zones should approach inflow concentration.
#[test]
fn two_comp_mixing_approaches_inflow() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 10.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 200.0)
        .node_quality("R1", 10.0)
        .tank_with_mixing(
            "T1",
            100.0,
            10.0,
            0.0,
            20.0,
            10.0,
            MixModel::TwoCompartment,
            0.5, // 50% mixing zone
        )
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "T1", 10.0, 12.0, 100.0)
        .hw_pipe("P2", "T1", "J1", 10.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 1.0;
    ls[1].flow = 1.0;

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // After extensive flushing (10× tank volume), both zones converge.
    advance_quality(&mut state, &net, &ns, &ls, 5000.0, 0.0);

    // Tank outflow (mixing zone concentration) should approach 10.
    assert_abs_diff_eq!(state.node_conc[1], 10.0, epsilon = 1.5);
}

// ═══════════════════════════════════════════════════════════════════════════════
// Water age increases over time
// ═══════════════════════════════════════════════════════════════════════════════

/// In a pipe with flow, water age at the downstream end should equal the
/// travel time through the pipe.
///
/// R1 (age=0) → P1 (L=100ft=30.48m, D=12in=0.3048m) → J1 (no demand)
/// Flow = 1 CFS = 0.028317 m³/s
/// Pipe volume: V = π × (0.1524)² × 30.48 ≈ 2.224 m³
/// Travel time: 2.224 / 0.028317 ≈ 78.5 s
#[test]
fn water_age_equals_travel_time() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Age,
            qual_step: 10.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    // 1 CFS = 0.028317 m³/s — same physical scenario as the original test
    ls[0].flow = 0.028317_f64;

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // Pipe volume in SI: D=12in=0.3048m, L=100ft=30.48m
    // V = π × (0.1524)² × 30.48 ≈ 2.224 m³
    let d_m = 0.3048_f64;
    let l_m = 30.48_f64;
    let pipe_vol = std::f64::consts::PI * (d_m / 2.0).powi(2) * l_m;
    let travel_time = pipe_vol / 0.028317_f64; // ≈ 78.5 s

    // Advance well past travel time
    advance_quality(&mut state, &net, &ns, &ls, 600.0, 0.0);

    // Reservoir age = 0; J1 age ≈ travel_time / 3600 hours
    let age_hours = travel_time / 3600.0;
    assert_abs_diff_eq!(state.node_conc[0], 0.0, epsilon = 0.01); // reservoir always 0
    assert_abs_diff_eq!(state.node_conc[1], age_hours, epsilon = 0.01);
}

// ═══════════════════════════════════════════════════════════════════════════════
// Source trace — 100% at source, propagates downstream
// ═══════════════════════════════════════════════════════════════════════════════

/// Trace mode sets the source node to 100%, and all downstream nodes
/// should approach 100% once the pipe is fully flushed.
#[test]
fn trace_source_reaches_100_downstream() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Trace,
            trace_node: Some("R1".to_string()),
            qual_step: 10.0,
            duration: 7200.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 1.0; // 1 m³/s

    let mut state = init_quality(&net, &ns, &ls).unwrap();

    // After flushing (pipe V≈2.224 m³ at 1 m³/s → travel time ≈2.2 s; we advance 600 s)
    advance_quality(&mut state, &net, &ns, &ls, 600.0, 0.0);

    // R1 = 100% (source)
    assert_abs_diff_eq!(state.node_conc[0], 100.0, epsilon = 1.0);
    // J1 should be at 100% (fully flushed from R1)
    assert_abs_diff_eq!(state.node_conc[1], 100.0, epsilon = 1.0);
}

/// §6.1: R1 → J1 → J2, both junctions drawing, traced from `trace`. Runs ten
/// one-hour periods, asserting after each that the trace node still reads 100 %.
/// `source` puts a quality source on J1.
fn run_junction_trace(
    trace: &str,
    source: Option<(SourceType, f64)>,
) -> crate::quality::QualityState {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Trace,
            trace_node: Some(trace.to_string()),
            qual_step: 10.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .junction("J1", 0.0, 0.0)
        .junction("J2", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0)
        .hw_pipe("P2", "J1", "J2", 100.0, 12.0, 100.0);
    let (mut net, mut ns, mut ls, _) = builder.build_with_favad();
    net.nodes[1].source = source.map(|(kind, base_value)| QualitySource {
        node: 2,
        kind,
        base_value,
        pattern: None,
    });
    ls[0].flow = 0.015;
    ls[1].flow = 0.005;
    ns[1].demand_flow = 0.010;
    ns[2].demand_flow = 0.005;

    let mut state = init_quality(&net, &ns, &ls).unwrap();
    let held = net.nodes.iter().position(|n| n.base.id == trace).unwrap();
    for period in 0..10 {
        let t = f64::from(period) * 3600.0;
        advance_quality(&mut state, &net, &ns, &ls, 3600.0, t);
        assert_eq!(state.node_conc[held], 100.0, "{trace}, period {period}");
    }
    state
}

/// A junction trace node holds 100 % with no [SOURCES] entry. It used to fade
/// to zero as soon as its initial pipe contents had passed.
#[test]
fn trace_from_junction_holds_100() {
    let state = run_junction_trace("J1", None);
    assert_eq!(state.node_conc[0], 0.0, "R1 is not traced");
    assert_abs_diff_eq!(state.node_conc[2], 100.0, epsilon = 1e-9);
    // Tracer added at J1 leaves through both demands: the ledger closes.
    assert!(state.mass_balance.added > 0.0);
    assert_abs_diff_eq!(state.mass_balance.ratio(), 1.0, epsilon = 1e-9);
}

/// A reservoir trace node holds 100 % and feeds it to the whole network.
#[test]
fn trace_from_reservoir_holds_100() {
    let state = run_junction_trace("R1", None);
    assert_abs_diff_eq!(state.node_conc[1], 100.0, epsilon = 1e-9);
    assert_abs_diff_eq!(state.node_conc[2], 100.0, epsilon = 1e-9);
}

/// §6.6: quality sources are chemical-mode data. In TRACE mode one changes
/// neither the trace, whether it sits on the trace node or elsewhere, nor the
/// ledger.
#[test]
fn trace_ignores_quality_sources() {
    for trace in ["J1", "J2", "R1"] {
        let plain = run_junction_trace(trace, None);
        for kind in [
            SourceType::Concentration,
            SourceType::Mass,
            SourceType::Setpoint,
            SourceType::FlowPaced,
        ] {
            let sourced = run_junction_trace(trace, Some((kind, 30.0)));
            assert_eq!(sourced.node_conc, plain.node_conc, "{trace} {kind:?}");
            assert_eq!(
                sourced.mass_balance.added, plain.mass_balance.added,
                "{trace} {kind:?}"
            );
            assert_eq!(sourced.mass_balance.source, 0.0, "{trace} {kind:?}");
        }
    }
}

/// §6.6: nor does a quality source change water age.
#[test]
fn age_ignores_quality_sources() {
    let run = |source: Option<QualitySource>| {
        let builder = TestNetworkBuilder::new()
            .with_options(SimulationOptions {
                quality_mode: QualityMode::Age,
                qual_step: 10.0,
                ..SimulationOptions::default()
            })
            .reservoir("R1", 100.0)
            .junction("J1", 0.0, 0.0)
            .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0);
        let (mut net, mut ns, mut ls, _) = builder.build_with_favad();
        net.nodes[0].source = source;
        ls[0].flow = 0.015;
        ns[1].demand_flow = 0.015;
        let mut state = init_quality(&net, &ns, &ls).unwrap();
        advance_quality(&mut state, &net, &ns, &ls, 3600.0, 0.0);
        state.node_conc
    };
    let plain = run(None);
    assert!(plain[1] > 0.0, "water ages in the pipe");
    let sourced = run(Some(QualitySource {
        node: 1,
        kind: SourceType::Concentration,
        base_value: 30.0,
        pattern: None,
    }));
    assert_eq!(sourced, plain);
}

/// §6.1: a tank trace node holds 100 %, and delivers 100 %, whatever its mixing
/// model and however much untraced water it has taken in. The stored contents
/// are left to the mixing model, so the ledger still closes.
#[test]
fn trace_from_tank_holds_100() {
    for mix in [
        MixModel::Cstr,
        MixModel::TwoCompartment,
        MixModel::Fifo,
        MixModel::Lifo,
    ] {
        let builder = TestNetworkBuilder::new()
            .with_options(SimulationOptions {
                quality_mode: QualityMode::Trace,
                trace_node: Some("T1".to_string()),
                qual_step: 60.0,
                ..SimulationOptions::default()
            })
            .reservoir("R1", 100.0)
            .tank_with_mixing("T1", 0.0, 10.0, 0.0, 30.0, 20.0, mix, 0.2)
            .junction("J1", 0.0, 0.0)
            .hw_pipe("P1", "R1", "T1", 100.0, 12.0, 100.0)
            .hw_pipe("P2", "T1", "J1", 100.0, 12.0, 100.0);
        let (net, mut ns, mut ls, _) = builder.build_with_favad();
        ls[0].flow = 0.021;
        ls[1].flow = 0.020;
        ns[1].net_flow = 0.001;
        ns[2].demand_flow = 0.020;

        let mut state = init_quality(&net, &ns, &ls).unwrap();
        for period in 0..24 {
            let t = f64::from(period) * 3600.0;
            advance_quality(&mut state, &net, &ns, &ls, 3600.0, t);
            assert_eq!(state.node_conc[1], 100.0, "{mix:?}, period {period}");
        }
        assert_abs_diff_eq!(state.node_conc[2], 100.0, epsilon = 1e-9);
        let stored =
            crate::quality::shared::tank_outflow_conc(state.tank_quality[1].as_ref().unwrap());
        assert!(
            stored < 50.0,
            "{mix:?}: contents are not held, got {stored}"
        );
        // LIFO is left out: it withdraws the old top layer but delivers the new
        // one (§6.7.4), so its ledger is a little open in every mode.
        if mix != MixModel::Lifo {
            let ratio = state.mass_balance.ratio();
            assert!((ratio - 1.0).abs() < 1e-9, "{mix:?}: ratio {ratio}");
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Regression — Q_STAG SI threshold
// ═══════════════════════════════════════════════════════════════════════════════

/// A pipe carrying flow = 1e-6 m³/s must advect mass.
///
/// This flow is above the correct SI threshold Q_STAG = 3.154e-7 m³/s but
/// below the old incorrect value of 1.114e-5 m³/s (EPANET's QZERO constant
/// used without converting from ft³/s to m³/s). With the wrong threshold the
/// pipe is treated as stagnant and J1 stays at 0; with the correct threshold
/// the pipe is active and J1 reaches the reservoir concentration.
///
/// Pipe dimensions (user units, GPM): L = 1 ft, D = 1 in.
/// In SI: L ≈ 0.3048 m, D ≈ 0.02540 m, V ≈ 1.54e-4 m³.
/// Travel time at 1e-6 m³/s ≈ 154 s — well within the 400 s window.
#[test]
fn q_stag_threshold_allows_low_flow_transport() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 10.0,
            duration: 400.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", 10.0)
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 1.0, 1.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    // 1e-6 m³/s: above new Q_STAG (3.154e-7) but below old Q_STAG (1.114e-5).
    ls[0].flow = 1e-6;

    let mut state = init_quality(&net, &ns, &ls).unwrap();
    // Advance 400 s — pipe fully flushed after ≈154 s.
    advance_quality(&mut state, &net, &ns, &ls, 400.0, 0.0);

    // Reservoir concentration must have reached J1 (transport was active).
    assert_relative_eq!(state.node_conc[1], 10.0, max_relative = 0.05);
}

// ═══════════════════════════════════════════════════════════════════════════════
// Regression — MASS source injection formula (SI denominator)
// ═══════════════════════════════════════════════════════════════════════════════

/// A MASS source at J1 adds r_s = 60 mg/min.  With qual_step = 60 s and
/// outflow = 1e-3 m³/s × 60 s = 0.06 m³ = 60 L, the expected concentration
/// increment is:
///
///   Δc = (60 mg/min ÷ 60 s/min) × 60 s / (0.06 m³ × 1000 L/m³)
///      = 1 mg / 60 L = 1/60 mg/L × 60 = 1.0 mg/L
///
/// The old code divided by `volout × 28.317` (treating m³ as ft³), which
/// would give ≈ 35.3 mg/L — off by the ft³-to-L factor.
#[test]
fn mass_source_injection_formula() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 60.0,
            duration: 60.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        // initial_quality = 0 so reservoir supplies c = 0, isolating the source
        .junction("J1", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0);

    let (mut net, mut ns, mut ls, _) = builder.build_with_favad();

    // Attach MASS source to J1 (node index 1 in 0-based array).
    net.nodes[1].source = Some(QualitySource {
        node: 2, // 1-based
        kind: SourceType::Mass,
        base_value: 60.0, // 60 mg/min
        pattern: None,
    });

    // Give J1 a demand of 1e-3 m³/s so volout = 1e-3 × 60 s = 0.06 m³.
    ns[1].demand_flow = 1e-3;
    // Pipe carries the same flow into J1 (continuity).
    ls[0].flow = 1e-3;

    let mut state = init_quality(&net, &ns, &ls).unwrap();
    // One quality sub-step (60 s).
    advance_quality(&mut state, &net, &ns, &ls, 60.0, 0.0);

    // R1 supplies c = 0 → J1 mixed = 0 before source.
    // After source: Δc = (60/60) × 60 / (0.06 × 1000) = 1.0 mg/L.
    assert_abs_diff_eq!(state.node_conc[1], 1.0, epsilon = 1e-9);
}

// ═══════════════════════════════════════════════════════════════════════════════
// Regression — bulk reaction accumulator uses SI unit conversion (×1000, not
// ×28.317)
// ═══════════════════════════════════════════════════════════════════════════════

/// Verifies that `reacted_bulk` (accumulated as mg/L × m³) converts correctly
/// to mg/hr via the factor 1000 L/m³.
///
/// Setup: stagnant pipe (flow = 0) pre-loaded at c₀ = 10.0 mg/L, global
/// bulk coefficient k_b = −1/day.  One quality sub-step of 3600 s (1 hour).
///
/// Forward-Euler step:
///   Δc_b = k_b × c₀ × dt = (−1/86400) × 10 × 3600 = −5/12 mg/L
///
/// Pipe dimensions (user units, GPM): L = 100 ft, D = 12 in.
/// In SI: L = 100/3.2808 m, D = 12/39.370 m.
///   V = π × (D/2)² × L
///
/// Accumulator: |Δc_b| × V (mg/L × m³).
/// Output rate expected: accumulator × 1000 / 1.0 hr (mg/hr).
///
/// With the old factor 28.317 the rate would be ≈ 35× smaller.
#[test]
fn bulk_reaction_accumulator_uses_si_conversion() {
    let builder = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: QualityMode::Chemical,
            qual_step: 3600.0,
            hyd_step: 3600.0,
            duration: 3600.0,
            bulk_coeff: -1.0, // /day; converted to /s during build
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .junction("J1", 0.0, 0.0)
        .node_quality("J1", 10.0) // used as initial segment concentration
        .hw_pipe("P1", "R1", "J1", 100.0, 12.0, 100.0);

    let (net, ns, mut ls, _) = builder.build_with_favad();
    ls[0].flow = 0.0; // stagnant — reactions only, no transport

    let mut state = init_quality(&net, &ns, &ls).unwrap();
    // One hydraulic step = one quality sub-step of 3600 s.
    advance_quality(&mut state, &net, &ns, &ls, 3600.0, 0.0);

    // Compute expected accumulator value from first principles.
    let ucf_elev = 3.2808_f64; // ft → m
    let ucf_diam = 39.370_f64; // in → m
    let l_m = 100.0 / ucf_elev;
    let d_m = 12.0 / ucf_diam;
    let v_pipe = std::f64::consts::PI * (d_m / 2.0).powi(2) * l_m;

    let kb_per_s = -1.0_f64 / 86400.0;
    let c0 = 10.0_f64;
    let dt = 3600.0_f64;
    let delta_c_bulk = (kb_per_s * c0 * dt).abs(); // forward-Euler magnitude
    let expected_accumulator = delta_c_bulk * v_pipe; // mg/L × m³

    // reacted_bulk must equal the analytical prediction.
    assert_relative_eq!(
        state.mass_balance.reacted_bulk,
        expected_accumulator,
        max_relative = 1e-6
    );

    // The binary output conversion: accumulator × 1000 L/m³ / duration_hours.
    // With the old factor 28.317 this would be ≈ 35× smaller.
    let duration_hours = 1.0_f64;
    let expected_rate_mg_hr = expected_accumulator * 1000.0 / duration_hours;
    assert_relative_eq!(
        state.mass_balance.reacted_bulk * 1000.0 / duration_hours,
        expected_rate_mg_hr,
        max_relative = 1e-6
    );
}

// ═══════════════════════════════════════════════════════════════════════════════
// Mass balance: what enters and leaves (§6.9)
// ═══════════════════════════════════════════════════════════════════════════════

/// Runs R1 → J1 → T1 → J2 for two hours at a steady 20 L/s, with 5 L/s drawn
/// at J1 and 15 L/s at J2, so the tank neither fills nor empties.
fn run_ledger(
    supply_quality: f64,
    source: Option<(&str, SourceType, f64)>,
    j1_demand: f64,
    trace_node: Option<&str>,
) -> crate::quality::MassBalance {
    let (mut net, mut ns, mut ls, _) = TestNetworkBuilder::new()
        .with_options(SimulationOptions {
            quality_mode: if trace_node.is_some() {
                QualityMode::Trace
            } else {
                QualityMode::Chemical
            },
            trace_node: trace_node.map(str::to_string),
            bulk_coeff: if trace_node.is_some() { 0.0 } else { -1e-5 },
            qual_step: 60.0,
            duration: 7200.0,
            quality_tolerance: 0.0,
            ..SimulationOptions::default()
        })
        .reservoir("R1", 100.0)
        .node_quality("R1", supply_quality)
        .junction("J1", 0.0, 0.0)
        .tank("T1", 0.0, 10.0, 0.0, 20.0, 20.0)
        .node_quality("T1", 4.0)
        .junction("J2", 0.0, 0.0)
        .hw_pipe("P1", "R1", "J1", 200.0, 12.0, 100.0)
        .hw_pipe("P2", "J1", "T1", 200.0, 12.0, 100.0)
        .hw_pipe("P3", "T1", "J2", 200.0, 12.0, 100.0)
        .build_with_favad();
    if let Some((id, kind, base_value)) = source {
        let node = net.nodes.iter_mut().find(|n| n.base.id == id).unwrap();
        node.source = Some(QualitySource {
            node: node.base.index,
            kind,
            base_value,
            pattern: None,
        });
    }
    ns[1].demand_flow = j1_demand;
    ns[3].demand_flow = 0.015;
    ls[0].flow = 0.015 + j1_demand;
    ls[1].flow = 0.015;
    ls[2].flow = 0.015;

    let mut state = init_quality(&net, &ns, &ls).unwrap();
    advance_quality(&mut state, &net, &ns, &ls, 7200.0, 0.0);
    state.mass_balance.final_mass = crate::quality::shared::total_mass(&state);
    state.mass_balance
}

/// A reservoir's supply enters the network whatever sets its quality, and
/// only a source's supply counts towards the source rate.
#[test]
fn mass_balance_counts_reservoir_supply() {
    let mb = run_ledger(2.0, None, 0.005, None);
    assert_relative_eq!(mb.added, 2.0 * 0.020 * 7200.0, max_relative = 1e-9);
    assert_eq!(mb.source, 0.0);
    assert_abs_diff_eq!(mb.ratio(), 1.0, epsilon = 1e-9);

    let mb = run_ledger(
        2.0,
        Some(("R1", SourceType::Concentration, 3.0)),
        0.005,
        None,
    );
    assert_relative_eq!(mb.added, 3.0 * 0.020 * 7200.0, max_relative = 1e-9);
    assert_relative_eq!(mb.source, mb.added, max_relative = 1e-9);
    assert_abs_diff_eq!(mb.ratio(), 1.0, epsilon = 1e-9);

    // A booster on top of the initial quality is the source's part of it.
    let mb = run_ledger(2.0, Some(("R1", SourceType::FlowPaced, 0.5)), 0.005, None);
    assert_relative_eq!(mb.added, 2.5 * 0.020 * 7200.0, max_relative = 1e-9);
    assert_relative_eq!(mb.source, 0.5 * 0.020 * 7200.0, max_relative = 1e-9);
    assert_abs_diff_eq!(mb.ratio(), 1.0, epsilon = 1e-9);
}

/// A source is counted by what it injects: nothing for a concentration at a
/// junction that takes no external water in.
#[test]
fn mass_balance_counts_what_a_junction_source_injects() {
    let concentration = Some(("J1", SourceType::Concentration, 3.0));
    let mb = run_ledger(0.0, concentration, 0.005, None);
    assert_eq!((mb.added, mb.source), (0.0, 0.0));
    assert_abs_diff_eq!(mb.ratio(), 1.0, epsilon = 1e-9);

    // 5 L/s enters at J1 carrying 3 mg/L.
    let mb = run_ledger(0.0, concentration, -0.005, None);
    assert_relative_eq!(mb.added, 3.0 * 0.005 * 7200.0, max_relative = 1e-9);
    assert_relative_eq!(mb.source, mb.added, max_relative = 1e-9);
    assert_abs_diff_eq!(mb.ratio(), 1.0, epsilon = 1e-9);

    // The demand at a boosted junction is drawn at the boosted quality.
    let mb = run_ledger(0.0, Some(("J1", SourceType::Setpoint, 3.0)), 0.005, None);
    assert_relative_eq!(mb.added, 3.0 * 0.020 * 7200.0, max_relative = 1e-9);
    assert_relative_eq!(mb.source, mb.added, max_relative = 1e-9);
    assert_abs_diff_eq!(mb.ratio(), 1.0, epsilon = 1e-9);
}

/// A concentration source replaces a tank's outflow quality. Raising it adds
/// mass and lowering it takes mass out.
#[test]
fn mass_balance_counts_a_tank_source_both_ways() {
    let raised = run_ledger(
        0.0,
        Some(("T1", SourceType::Concentration, 9.0)),
        0.005,
        None,
    );
    assert!(raised.added > 0.0);
    assert_relative_eq!(raised.source, raised.added, max_relative = 1e-9);
    assert_abs_diff_eq!(raised.ratio(), 1.0, epsilon = 1e-9);

    let lowered = run_ledger(
        0.0,
        Some(("T1", SourceType::Concentration, 1.0)),
        0.005,
        None,
    );
    assert_eq!((lowered.added, lowered.source), (0.0, 0.0));
    assert_abs_diff_eq!(lowered.ratio(), 1.0, epsilon = 1e-9);
}

/// The tracer balance closes wherever the trace node is.
#[test]
fn mass_balance_closes_for_a_trace_at_any_node() {
    for id in ["R1", "J1", "T1"] {
        let mb = run_ledger(0.0, None, 0.005, Some(id));
        assert!(mb.added > 0.0, "{id}");
        assert_abs_diff_eq!(mb.ratio(), 1.0, epsilon = 1e-9);
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Pipes that stop, then reverse (§6.3)
// ═══════════════════════════════════════════════════════════════════════════════

/// A pipe holds quality 1 in its upstream half and 0 in its downstream half
/// when it stops. While it stands, each end reads the water next to it. When
/// it reverses, the water that entered last leaves first.
#[test]
fn a_pipe_that_pauses_then_reverses_returns_the_last_water_first() {
    for first_flow in [0.02, -0.02] {
        let (net, ns, mut ls, _) = TestNetworkBuilder::new()
            .with_options(SimulationOptions {
                quality_mode: QualityMode::Chemical,
                qual_step: 5.0,
                quality_tolerance: 0.0,
                ..SimulationOptions::default()
            })
            .junction("J1", 0.0, 0.0)
            .junction("J2", 0.0, 0.0)
            .hw_pipe("P1", "J1", "J2", 200.0, 12.0, 100.0)
            .build_with_favad();
        let (upstream, downstream) = if first_flow > 0.0 { (0, 1) } else { (1, 0) };

        ls[0].flow = first_flow;
        let mut state = init_quality(&net, &ns, &ls).unwrap();
        let pipe = state.pipe_quality[0].as_mut().unwrap();
        let volume = pipe.segments[0].volume;
        pipe.segments = [0.0, 1.0]
            .map(|concentration| crate::quality::Segment {
                volume: 0.5 * volume,
                concentration,
            })
            .into();

        ls[0].flow = 0.0;
        advance_quality(&mut state, &net, &ns, &ls, 600.0, 0.0);
        assert_eq!(
            (state.node_conc[upstream], state.node_conc[downstream]),
            (1.0, 0.0),
            "stagnant after {first_flow} m3/s"
        );

        // A quarter of the pipe comes back.
        ls[0].flow = -first_flow;
        advance_quality(&mut state, &net, &ns, &ls, 0.25 * volume / 0.02, 600.0);
        assert_relative_eq!(state.node_conc[upstream], 1.0, max_relative = 1e-12);
    }
}
