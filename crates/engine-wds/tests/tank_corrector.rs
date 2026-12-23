//! Integration tests for the §5.3 tank predictor–corrector.
//!
//! One filling-tank network, exercised through the public session API under
//! different `level_err_tol` settings. The reference trajectory is the same
//! model integrated at a 5 s hydraulic step with the corrector disabled —
//! fine enough that first-order error is negligible against the differences
//! the assertions measure.

use hydra_engine_wds::{NodeQuantity, Simulation, WarningKind};
use hydra_interop_epanet as io;

/// Reservoir at 150 ft filling a 40 ft-diameter tank through a long 8-inch
/// pipe: a smooth exponential-approach trajectory with visibly curving net
/// flow over a 1 h step, so a single Euler step carries measurable error.
/// The tank band (5–100 ft) is wide enough that no boundary clamp fires.
const TANK_INP: &str = "
[TITLE]
tank corrector fixture

[RESERVOIRS]
;ID    Head
 R1    150

[TANKS]
;ID  Elev  InitLvl  MinLvl  MaxLvl  Diam  MinVol
 T1  0     20       5       100     40    0

[PIPES]
;ID  Node1  Node2  Length  Diam  Rough
 P1  R1     T1     2000    8     100

[TIMES]
 DURATION            4:00
 HYDRAULIC TIMESTEP  1:00
 REPORT TIMESTEP     1:00

[OPTIONS]
 UNITS     GPM
 HEADLOSS  H-W

[END]
";

/// Tank level (head, m internal) at the end of the run.
fn final_tank_head(sim: &Simulation) -> f64 {
    sim.get_node_result("T1", NodeQuantity::Head)
        .expect("tank head")
}

fn run_with(level_err_tol: f64, hyd_step: Option<f64>) -> Simulation {
    let mut network = io::parse(TANK_INP.as_bytes()).expect("fixture parses");
    network.options.level_err_tol = level_err_tol;
    if let Some(step) = hyd_step {
        network.options.hyd_step = step;
    }
    let mut sim = Simulation::from_network(network).expect("loads");
    sim.run().expect("runs");
    sim
}

#[test]
fn the_corrector_beats_euler_against_a_fine_step_reference() {
    // Reference: 5 s Euler — first-order error at this step is ~µm scale.
    let reference = final_tank_head(&run_with(0.0, Some(5.0)));
    // Coarse Euler (corrector disabled) vs coarse corrected, both at 1 h.
    let euler = final_tank_head(&run_with(0.0, None));
    let corrected = final_tank_head(&run_with(1.0e-3, None));

    let euler_err = (euler - reference).abs();
    let corrected_err = (corrected - reference).abs();
    assert!(
        euler_err > 1.0e-4,
        "fixture too easy: coarse Euler error {euler_err:.3e} m is below \
         measurable range, so the comparison below would prove nothing"
    );
    assert!(
        corrected_err < euler_err / 5.0,
        "corrector error {corrected_err:.3e} m is not clearly better than \
         Euler error {euler_err:.3e} m against the fine-step reference"
    );
}

#[test]
fn disabling_error_control_reproduces_first_order_euler_exactly() {
    // level_err_tol = 0 must be the predecessor path: a single Euler step
    // V1 = V0 + Q0·Δt, verifiable by hand from the t=0 solve.
    let mut network = io::parse(TANK_INP.as_bytes()).expect("fixture parses");
    network.options.level_err_tol = 0.0;
    let mut sim = Simulation::from_network(network).expect("loads");

    // One step, then read t = 0. A session holds one instant (spec §8.2), so
    // both readings are taken while the run stands on the instant they belong
    // to rather than afterwards.
    sim.step_hydraulics().expect("step 1");
    // A tank's Demand result is its net inflow — the exact quantity the Euler
    // update integrates, not the pipe flow, which matches it only to solver
    // tolerance.
    let q0 = sim
        .get_node_result("T1", NodeQuantity::Demand)
        .expect("tank net inflow at t=0");
    let h0 = sim
        .get_node_result("T1", NodeQuantity::Head)
        .expect("tank head at t=0");
    assert_eq!(sim.current_time(), Some(0.0), "the first instant is t = 0");

    // The second step records t = 3600, which is where the Euler update lands.
    sim.step_hydraulics().expect("step 2");
    assert_eq!(
        sim.current_time(),
        Some(3600.0),
        "the second instant is 1 h"
    );
    let h1 = sim
        .get_node_result("T1", NodeQuantity::Head)
        .expect("tank head at 1 h");

    // Cylindrical tank: Δh = Q·Δt / A, A = π(D/2)². The 40 ft diameter is
    // converted with the engine's own elevation factor (tank diameters share
    // it — they are not pipe diameters), so the hand model uses exactly the
    // geometry the engine integrates.
    let ucf = io::units::make_ucf(hydra_engine_wds::FlowUnits::Gpm, 1.0);
    let d_m = 40.0 / ucf.elev;
    let area = std::f64::consts::PI * (d_m / 2.0) * (d_m / 2.0);
    let expected = h0 + q0 * 3600.0 / area;
    assert!(
        (h1 - expected).abs() < 1.0e-9,
        "disabled path is not plain Euler: got {h1}, hand-computed {expected}"
    );
}

#[test]
fn a_network_without_tanks_is_untouched_by_the_error_control() {
    const TANKLESS: &str = "
[TITLE]
no tanks

[RESERVOIRS]
 R1    150
 R2    100

[JUNCTIONS]
;ID  Elev  Demand
 J1  50    100

[PIPES]
 P1  R1  J1  2000  8  100
 P2  J1  R2  2000  8  100

[TIMES]
 DURATION            2:00
 HYDRAULIC TIMESTEP  1:00

[OPTIONS]
 UNITS     GPM
 HEADLOSS  H-W

[END]
";
    let run = |tol: f64| {
        let mut network = io::parse(TANKLESS.as_bytes()).expect("parses");
        network.options.level_err_tol = tol;
        let mut sim = Simulation::from_network(network).expect("loads");
        sim.run().expect("runs");
        sim.get_node_result("J1", NodeQuantity::Head).expect("head")
    };
    // Bit-identical, not approximately equal: with no differential state the
    // corrector must not run at all.
    assert_eq!(run(1.0e-3), run(0.0));
}

#[test]
fn an_unachievable_tolerance_bottoms_out_at_the_floor_and_says_so() {
    // 1 fm of level accuracy is unachievable at any step this network can
    // take: every period collapses to the 1 s floor, is accepted anyway, and
    // carries the degraded-accuracy warning naming the tank.
    let mut network = io::parse(TANK_INP.as_bytes()).expect("fixture parses");
    network.options.level_err_tol = 1.0e-15;
    // Short duration: at a 1 s floor a full run is 14 400 steps; 60 s keeps
    // the test fast while still crossing several rejected periods.
    network.options.duration = 60.0;
    let mut sim = Simulation::from_network(network).expect("loads");

    // First period: rejection halves 3600 s down to the floor.
    let dt1 = sim.step_hydraulics().expect("step");
    assert!(
        (dt1 - 1.0).abs() < 1.0e-12,
        "expected the 1 s floor, got {dt1}"
    );
    // §5.2: the period after a rejection-laden one is capped at twice the
    // accepted interval, not re-attempted at the full nominal step.
    let dt2 = sim.step_hydraulics().expect("step");
    assert!(
        dt2 <= 2.0 + 1.0e-12,
        "post-rejection cap not applied: {dt2}"
    );

    sim.run_hydraulics().expect("rest of run");
    assert!(
        sim.warnings()
            .iter()
            .any(|w| matches!(w.kind, WarningKind::TankLevelAccuracy { .. })),
        "no degraded-accuracy warning despite an unachievable tolerance"
    );
}

/// Two pipes fill the tank until a rule closes one of them when the tank
/// passes 27 ft. That happens at the 0:24 rule sub-step, inside the first
/// 1 h hydraulic step, so the rule ends that period at 0:24 (§4.2.1). A
/// level premise, unlike a time one, cannot be scheduled ahead: only the
/// sub-step loop sees it.
const RULE_ENDED_INP: &str = "
[RESERVOIRS]
 R1    150

[TANKS]
 T1  0     20       5       100     40    0

[PIPES]
 P1  R1     T1     2000    8     100
 P2  R1     T1     2000    8     100

[RULES]
RULE CLOSE_P2
IF TANK T1 LEVEL ABOVE 27
THEN PIPE P2 STATUS IS CLOSED

[TIMES]
 DURATION            2:00
 HYDRAULIC TIMESTEP  1:00
 RULE TIMESTEP       0:06
 REPORT TIMESTEP     0:24

[OPTIONS]
 UNITS     GPM
 HEADLOSS  H-W

[END]
";

/// The first hydraulic step's length, and the tank head recorded at its
/// end, 0:24. A session reports the instant it last recorded, and the 0:24
/// instant is recorded by the second step's opening solve, which leaves
/// tank heads as the first step's corrector set them.
fn first_step(inp: &str) -> (f64, f64) {
    let mut network = io::parse(inp.as_bytes()).expect("fixture parses");
    // Corrector on, but loose enough that no step is halved: the rule alone
    // must set the step length.
    network.options.level_err_tol = 1.0;
    let mut sim = Simulation::from_network(network).expect("loads");
    let dt = sim.step_hydraulics().expect("steps");
    sim.step_hydraulics().expect("steps");
    assert_eq!(sim.current_time(), Some(1440.0), "reading the 0:24 instant");
    (dt, final_tank_head(&sim))
}

#[test]
fn a_rule_that_ends_the_period_does_not_reach_back_into_its_corrector() {
    // §5.3: the rule's action takes effect at 0:24 and held at no instant
    // before it, so the interval it ends integrates exactly as the same
    // interval does with no rule at all. The twin drops the rule and takes
    // a 0:24 step instead.
    let twin_inp = RULE_ENDED_INP
        .replace(
            "RULE CLOSE_P2\nIF TANK T1 LEVEL ABOVE 27\nTHEN PIPE P2 STATUS IS CLOSED\n",
            "",
        )
        .replace("HYDRAULIC TIMESTEP  1:00", "HYDRAULIC TIMESTEP  0:24");
    assert!(
        !twin_inp.contains("CLOSE_P2"),
        "the twin must actually drop the rule"
    );

    let (dt_rule, with_rule) = first_step(RULE_ENDED_INP);
    let (dt_twin, twin) = first_step(&twin_inp);
    assert_eq!(
        dt_rule, 1440.0,
        "the rule must end the first period at 0:24"
    );
    assert_eq!(dt_twin, 1440.0);
    assert!(
        (with_rule - twin).abs() < 1.0e-9,
        "the rule's action leaked into the interval it ended: tank head \
         {with_rule:.9} m with the rule against {twin:.9} m without it"
    );
}

/// How far a run's §7.2 balance is from closing.
fn balance_error(inp: &str, level_err_tol: f64) -> f64 {
    let mut network = io::parse(inp.as_bytes()).expect("fixture parses");
    network.options.level_err_tol = level_err_tol;
    let mut sim = Simulation::from_network(network).expect("loads");
    sim.run().expect("runs");
    let fb = sim.flow_balance_summary().expect("balance");
    (fb.ratio - 1.0).abs()
}

#[test]
fn the_flow_balance_closes_over_a_corrected_step() {
    // §7.2: the tank fills by the mean of the opening and closing flows, so
    // the reservoir's supply has to be integrated the same way.
    let err = balance_error(TANK_INP, 1.0);
    assert!(err < 1.0e-6, "balance is out by {err:.3e}");
}

/// A tank draining through a junction whose emitter discharge falls with it.
/// Continuity is the only source for the emitter's closing rate.
const EMITTER_INP: &str = "
[JUNCTIONS]
 J1  0  50

[RESERVOIRS]
 R1  60

[TANKS]
 T1  0     80       5       100     40    0

[PIPES]
 P1  T1  J1  1000  12  100
 P2  R1  J1  1000  6   100

[EMITTERS]
 J1  60

[TIMES]
 DURATION            4:00
 HYDRAULIC TIMESTEP  1:00

[OPTIONS]
 UNITS     GPM
 HEADLOSS  H-W

[END]
";

#[test]
fn the_flow_balance_follows_emitters_over_a_corrected_step() {
    let err = balance_error(EMITTER_INP, 10.0);
    assert!(err < 1.0e-3, "balance is out by {err:.3e}");
}

#[test]
fn a_regime_switch_balances_at_the_opening_rates() {
    // The check valve shuts as the tank passes the reservoir, so the
    // corrector samples another regime and the tank keeps its predictor
    // value (§5.3). Its flows must not reach the balance.
    let inp = TANK_INP
        .replace(" R1    150", " R1    40")
        .replace(
            " P1  R1     T1     2000    8     100",
            " P1  R1  T1  1000  14  100  0  CV",
        )
        .replace("DURATION            4:00", "DURATION            1:00");
    let err = balance_error(&inp, 1.0);
    assert!(err < 1.0e-6, "balance is out by {err:.3e}");
}

#[test]
fn a_clamped_tank_balances_at_the_opening_rates() {
    // The tank spills at its rim, so its predictor is clamped and no tank
    // takes a corrected volume (§5.3). The step integrates at the opening
    // rates, and what left over the rim is counted as outflow.
    let inp = TANK_INP.replace(
        " T1  0     20       5       100     40    0",
        " T1  0     20       5       28      40    0  *  YES",
    );
    // A tank within a second of its rim is taken to be full, so up to one
    // second of the four hours' inflow has no matching supply.
    let err = balance_error(&inp, 1.0);
    assert!(err < 1.0 / 14_400.0, "balance is out by {err:.3e}");
}
