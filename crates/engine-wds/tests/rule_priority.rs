//! Rule priority over a whole run (simulation spec §4.2.3).
//!
//! One pump lifting from a low reservoir to a high one under two rules that
//! disagree about it. The unit tests in `simulation/controls` settle which
//! action wins; these check that the run obeys it, in flow and in pump
//! running time. The hourly results alone hid one of the defects guarded
//! here: the pump was cycling between them.

use hydra_engine_wds::{LinkQuantity, Simulation};
use hydra_interop_epanet as io;

fn run_with_rules(rules: &str) -> Simulation {
    let inp = format!(
        "
[JUNCTIONS]
 J1 0 0
 J2 0 20
[RESERVOIRS]
 R1 10
 R2 40
[PIPES]
 P1 J1 J2 500 300 120 0 Open
 P2 J2 R2 500 300 120 0 Open
[PUMPS]
 PU1 R1 J1 HEAD C1
[CURVES]
 C1 50 60
[RULES]
{rules}
[TIMES]
 Duration 6:00
 Hydraulic Timestep 1:00
 Report Timestep 1:00
[OPTIONS]
 Units LPS
 Headloss H-W
[END]
"
    );
    let network = io::parse(inp.as_bytes()).expect("model parses");
    let mut sim = Simulation::from_network(network).expect("loads");
    sim.run().expect("runs");
    sim
}

fn final_flow_lps(sim: &Simulation) -> f64 {
    1000.0
        * sim
            .get_link_result("PU1", LinkQuantity::Flow)
            .expect("pump flow")
}

fn hours_online(sim: &Simulation) -> f64 {
    sim.get_pump_energy("PU1").expect("energy").time_online / 3600.0
}

#[test]
fn high_priority_close_beats_low_priority_speed() {
    let sim = run_with_rules(
        "RULE HI
IF SYSTEM TIME >= 2
THEN PUMP PU1 STATUS = CLOSED
PRIORITY 5
RULE LO
IF SYSTEM TIME >= 2
THEN PUMP PU1 SETTING = 1.1
PRIORITY 1",
    );
    let flow = final_flow_lps(&sim);
    assert!(flow.abs() < 1e-2, "pump must be off, got {flow} L/s");
    // The rules act at the first sub-step at or after 2:00, never later
    // than one six-minute rule step.
    let online = hours_online(&sim);
    assert!((2.0..=2.1 + 1e-9).contains(&online), "online {online} h");
}

#[test]
fn high_priority_then_holds_the_pump_on_against_a_low_priority_else() {
    let sim = run_with_rules(
        "RULE HI
IF SYSTEM TIME >= 0
THEN PUMP PU1 STATUS = OPEN
PRIORITY 5
RULE LO
IF SYSTEM TIME < 0
THEN PUMP PU1 STATUS = OPEN
ELSE PUMP PU1 STATUS = CLOSED
PRIORITY 1",
    );
    assert!(final_flow_lps(&sim) > 50.0, "pump must be running");
    let online = hours_online(&sim);
    assert!(
        (online - 6.0).abs() < 1e-9,
        "pump must never cycle off, online {online} h of 6"
    );
}

/// §4.2.2: a rule for a time the rule steps straddle acts at the end of the
/// step that contains it, and only then.
#[test]
fn a_rule_for_an_exact_time_acts_between_rule_steps() {
    // Off at 1:06, in the first rule step of an hour; on again at 3:42.
    let sim = run_with_rules(
        "RULE OFF
IF SYSTEM CLOCKTIME = 1:03 AM
THEN PUMP PU1 STATUS = CLOSED
RULE ON
IF SYSTEM TIME = 3:38
THEN PUMP PU1 STATUS = OPEN",
    );
    let online = hours_online(&sim);
    assert!((online - 3.4).abs() < 1e-9, "online {online} h");

    // HOLD wins the 2:36 check and no other, so OFF acts at 2:48.
    let sim = run_with_rules(
        "RULE HOLD
IF SYSTEM TIME = 2:35
THEN PUMP PU1 STATUS = OPEN
PRIORITY 5
RULE OFF
IF SYSTEM TIME >= 2:45
THEN PUMP PU1 STATUS = CLOSED",
    );
    let online = hours_online(&sim);
    assert!((online - 2.8).abs() < 1e-9, "online {online} h");
}
