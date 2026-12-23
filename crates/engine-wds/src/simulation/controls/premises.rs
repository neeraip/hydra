use crate::model::units::{make_ucf, premise_factor};
use crate::{
    LinkState, LinkStatus, LogicOp, Network, NodeKind, NodeState, Premise, PremiseAttribute,
    PremiseObject, PremiseOperator,
};

/// How close a value must be to a threshold to equal it, in the unit the
/// model file states the threshold in (§4.2.2).
const PREMISE_TOL: f64 = 1.0e-3;

/// Specific weight of water at standard conditions (N/m³).
const GAMMA_WATER: f64 = 9810.0;

/// FILLTIME/DRAINTIME premises are expressed in HOURS (§4.2.2, EPANET
/// convention); the volume/flow quotient below is in seconds.
const SECONDS_PER_HOUR: f64 = 3600.0;

/// Power unit conversion: 1 kW = 1000 W.
const KW_PER_W: f64 = 1.0e-3;

/// Evaluates the premise list for a single rule (§4.2.2).
///
/// `AND` binds more tightly than `OR`: the premises form a disjunction of
/// conjunctive clauses. Each premise's `connective` is the operator that
/// *precedes* it — `None` for the first premise, then `And`/`Or` taken from the
/// keyword that begins each subsequent premise line (matching the parser and
/// INP writer). Premises combine left to right with a single accumulated
/// boolean and no operator precedence — the predecessor's evaluation, so
/// "A OR B AND C" is (A OR B) AND C (§4.2.2). Micropolis's night schedule
/// is written exactly that way and means exactly that.
///
/// `t` is the time of this check and `since` that of the one before it.
pub(crate) fn evaluate_premises(
    premises: &[Premise],
    network: &Network,
    node_states: &[NodeState],
    link_states: &[LinkState],
    since: f64,
    t: f64,
) -> bool {
    if premises.is_empty() {
        return false;
    }

    let mut acc = true;
    for premise in premises {
        let truth = eval_single_premise(premise, network, node_states, link_states, since, t);
        match premise.connective {
            Some(LogicOp::Or) => acc = acc || truth,
            Some(LogicOp::And) | None => acc = acc && truth,
        }
    }
    acc
}

fn eval_single_premise(
    premise: &Premise,
    network: &Network,
    node_states: &[NodeState],
    link_states: &[LinkState],
    since: f64,
    t: f64,
) -> bool {
    let lhs = premise_lhs(premise, network, node_states, link_states, t);
    if lhs.is_nan() {
        return false;
    }

    if matches!(
        premise.attribute,
        PremiseAttribute::Time | PremiseAttribute::ClockTime
    ) {
        // An equality asks whether the clock read the threshold since the
        // last check, not whether it reads it now (§4.2.2).
        let equality = matches!(premise.operator, PremiseOperator::Eq | PremiseOperator::Neq);
        let reading = if equality && clock_passed(premise, network, since, t) {
            premise.value
        } else {
            lhs
        };
        apply_operator_exact(reading, premise.operator, premise.value)
    } else {
        let options = &network.options;
        let ucf = make_ucf(options.flow_units, options.specific_gravity);
        let tol = PREMISE_TOL / premise_factor(premise, &network.links, &ucf);
        apply_operator(lhs, premise.operator, premise.value, tol)
    }
}

/// Whether the clock read a time premise's threshold at an instant in
/// `(since, t]` (§4.2.2).
fn clock_passed(premise: &Premise, network: &Network, since: f64, t: f64) -> bool {
    const DAY: f64 = 86_400.0;
    // The latest instant, no later than `t`, at which it did.
    let latest = if premise.attribute == PremiseAttribute::ClockTime {
        let first = premise.value - network.options.start_clocktime;
        first + ((t - first) / DAY).floor() * DAY
    } else {
        premise.value
    };
    since < latest && latest <= t
}

fn premise_lhs(
    premise: &Premise,
    network: &Network,
    node_states: &[NodeState],
    link_states: &[LinkState],
    t: f64,
) -> f64 {
    match premise.object {
        PremiseObject::Clock => match premise.attribute {
            PremiseAttribute::Time => t,
            PremiseAttribute::ClockTime => {
                (t + network.options.start_clocktime).rem_euclid(86400.0)
            }
            // SYSTEM DEMAND: total demand delivered at all junctions (m³/s),
            // the analogue of EPANET's Dsystem.
            PremiseAttribute::Demand => node_states
                .iter()
                .zip(network.nodes.iter())
                .filter(|(_, n)| matches!(n.kind, NodeKind::Junction(_)))
                .map(|(s, _)| s.demand_flow)
                .sum(),
            _ => f64::NAN,
        },

        PremiseObject::Node(idx) => {
            if idx < 1 || idx > node_states.len() {
                return f64::NAN;
            }
            let node_state = &node_states[idx - 1];
            let node = &network.nodes[idx - 1];

            match premise.attribute {
                PremiseAttribute::Head => node_state.head,
                PremiseAttribute::Pressure => node_state.head - node.base.elevation,
                PremiseAttribute::Demand => node_state.demand_flow,
                PremiseAttribute::Level => node_state.level,
                PremiseAttribute::FillTime => {
                    // Hours, not seconds: the premise threshold is stored in
                    // hours (EPANET convention, §4.2.2).
                    if let NodeKind::Tank(tank) = &node.kind {
                        let v_max = tank.volume_from_level(tank.max_level, &network.curves);
                        let q_net = node_state.net_flow;
                        if q_net > 0.0 {
                            (v_max - node_state.volume) / (SECONDS_PER_HOUR * q_net)
                        } else {
                            f64::INFINITY
                        }
                    } else {
                        f64::INFINITY
                    }
                }
                PremiseAttribute::DrainTime => {
                    // Hours, not seconds (§4.2.2).
                    if let NodeKind::Tank(tank) = &node.kind {
                        let v_min = tank.volume_from_level(tank.min_level, &network.curves);
                        let q_net = node_state.net_flow;
                        if q_net < 0.0 {
                            (node_state.volume - v_min) / (SECONDS_PER_HOUR * -q_net)
                        } else {
                            f64::INFINITY
                        }
                    } else {
                        f64::INFINITY
                    }
                }
                _ => f64::NAN,
            }
        }

        PremiseObject::Link(idx) => {
            if idx < 1 || idx > link_states.len() {
                return f64::NAN;
            }
            let link_state = &link_states[idx - 1];
            let link = &network.links[idx - 1];

            match premise.attribute {
                PremiseAttribute::Flow => link_state.flow.abs(),
                PremiseAttribute::Status => link_status_as_f64(link_state.status),
                PremiseAttribute::Setting => link_state.setting,
                PremiseAttribute::Power => {
                    let flow = link_state.flow;
                    if flow <= 0.0 {
                        return 0.0;
                    }
                    let from = link.base.from_node;
                    let to = link.base.to_node;
                    if from < 1 || from > node_states.len() || to < 1 || to > node_states.len() {
                        return f64::NAN;
                    }
                    let head_gain = node_states[to - 1].head - node_states[from - 1].head;
                    if head_gain <= 0.0 {
                        return 0.0;
                    }
                    GAMMA_WATER * network.options.specific_gravity * flow * head_gain * KW_PER_W
                }
                _ => f64::NAN,
            }
        }
    }
}

fn apply_operator(lhs: f64, op: PremiseOperator, rhs: f64, tol: f64) -> bool {
    match op {
        PremiseOperator::Eq => (lhs - rhs).abs() <= tol,
        PremiseOperator::Neq => (lhs - rhs).abs() >= tol,
        PremiseOperator::Lt => lhs <= rhs + tol,
        PremiseOperator::Le => lhs <= rhs - tol,
        PremiseOperator::Gt => lhs >= rhs - tol,
        PremiseOperator::Ge => lhs >= rhs + tol,
    }
}

fn apply_operator_exact(lhs: f64, op: PremiseOperator, rhs: f64) -> bool {
    match op {
        PremiseOperator::Eq => (lhs - rhs).abs() < f64::EPSILON,
        PremiseOperator::Neq => (lhs - rhs).abs() >= f64::EPSILON,
        PremiseOperator::Lt => lhs < rhs,
        PremiseOperator::Gt => lhs > rhs,
        PremiseOperator::Le => lhs <= rhs,
        PremiseOperator::Ge => lhs >= rhs,
    }
}

fn link_status_as_f64(s: LinkStatus) -> f64 {
    match s {
        LinkStatus::Open => 1.0,
        LinkStatus::Closed
        | LinkStatus::XPressure
        | LinkStatus::XFcv
        | LinkStatus::XHead
        | LinkStatus::TempClosed => 0.0,
        LinkStatus::Active => 2.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MixModel, Node, NodeBase, SimulationOptions, Tank};
    use std::collections::HashMap;

    /// A single-tank network with a 1 m² cross-section (levels 0–10 m, so the
    /// full volume is 10 m³) for FILLTIME/DRAINTIME evaluation tests.
    fn tank_network() -> Network {
        let unit_area_diameter = (4.0 / std::f64::consts::PI).sqrt(); // A = 1 m²
        Network {
            title: vec![],
            options: SimulationOptions::default(),
            patterns: vec![],
            curves: vec![],
            nodes: vec![Node {
                base: NodeBase {
                    id: "T1".to_string(),
                    index: 1,
                    elevation: 10.0,
                    initial_quality: 0.0,
                },
                kind: NodeKind::Tank(Tank {
                    min_level: 0.0,
                    max_level: 10.0,
                    initial_level: 5.0,
                    diameter: unit_area_diameter,
                    min_volume: 0.0,
                    volume_curve: None,
                    mix_model: MixModel::Cstr,
                    mix_fraction: 1.0,
                    bulk_coeff: 0.0,
                    overflow: false,
                }),
                source: None,
            }],
            links: vec![],
            controls: vec![],
            rules: vec![],
            pattern_index: HashMap::new(),
            report: crate::ReportOptions::default(),
            coordinates: HashMap::new(),
            vertices: HashMap::new(),
            node_tags: HashMap::new(),
            link_tags: HashMap::new(),
        }
    }

    fn tank_premise(attribute: PremiseAttribute, operator: PremiseOperator, value: f64) -> Premise {
        Premise {
            object: PremiseObject::Node(1),
            attribute,
            operator,
            value,
            connective: None,
        }
    }

    fn eval_with_state(premise: Premise, volume: f64, net_flow: f64) -> bool {
        let network = tank_network();
        let node_states = vec![NodeState {
            volume,
            net_flow,
            ..NodeState::default()
        }];
        evaluate_premises(&[premise], &network, &node_states, &[], 0.0, 0.0)
    }

    /// §4.2.2: premises combine left to right with one accumulated
    /// boolean and no precedence, as the predecessor combines them. The
    /// discriminating case is "A OR B AND C" with A true and C false:
    /// grouped precedence reads A OR (B AND C) and fires on A alone —
    /// which is exactly how Micropolis's night rules ran all night
    /// regardless of tank level. The accumulator reads (A OR B) AND C
    /// and lets C veto.
    #[test]
    fn premises_combine_as_the_predecessors_accumulator() {
        let network = tank_network();
        let states = vec![NodeState::default()];
        // Premises on SYSTEM TIME at t = 100: truth is chosen per premise.
        let clock = |truth: bool, conn: Option<LogicOp>| Premise {
            object: PremiseObject::Clock,
            attribute: PremiseAttribute::Time,
            operator: if truth {
                PremiseOperator::Gt
            } else {
                PremiseOperator::Lt
            },
            value: 50.0,
            connective: conn,
        };
        let eval = |premises: &[Premise]| {
            evaluate_premises(premises, &network, &states, &[], 100.0, 100.0)
        };
        // A(true) OR B(false) AND C(false) => (T or F) and F => false.
        assert!(!eval(&[
            clock(true, None),
            clock(false, Some(LogicOp::Or)),
            clock(false, Some(LogicOp::And)),
        ]));
        // A(false) OR B(true) AND C(true) => (F or T) and T => true.
        assert!(eval(&[
            clock(false, None),
            clock(true, Some(LogicOp::Or)),
            clock(true, Some(LogicOp::And)),
        ]));
        // A(false) AND B(true) OR C(true) => (F and T) or T => true, the
        // case where both readings happen to agree.
        assert!(eval(&[
            clock(false, None),
            clock(true, Some(LogicOp::And)),
            clock(true, Some(LogicOp::Or)),
        ]));
    }

    /// FILLTIME compares in HOURS (§4.2.2): a tank 1.8 m³ from full filling at
    /// 0.001 m³/s needs 1800 s = 0.5 h. `FILLTIME > 2` must NOT fire — the
    /// old seconds-valued comparison (1800 > 2) fired the moment fill time
    /// crossed 2 *seconds*.
    #[test]
    fn filltime_premise_compares_in_hours_not_seconds() {
        let premise = tank_premise(PremiseAttribute::FillTime, PremiseOperator::Gt, 2.0);
        assert!(
            !eval_with_state(premise, 8.2, 0.001),
            "0.5 h fill time must not satisfy FILLTIME > 2 (hours)"
        );
    }

    /// The same threshold fires once the fill time genuinely exceeds 2 hours
    /// (1.8 m³ remaining at 1e-4 m³/s = 5 h).
    #[test]
    fn filltime_premise_fires_when_fill_time_exceeds_threshold_hours() {
        let premise = tank_premise(PremiseAttribute::FillTime, PremiseOperator::Gt, 2.0);
        assert!(eval_with_state(premise, 8.2, 1.0e-4));
    }

    /// DRAINTIME mirrors FILLTIME: 7.2 m³ draining at 0.001 m³/s is 2 h, so
    /// `DRAINTIME < 1` is false; 1.8 m³ (0.5 h) satisfies it.
    #[test]
    fn draintime_premise_compares_in_hours_not_seconds() {
        let premise = tank_premise(PremiseAttribute::DrainTime, PremiseOperator::Lt, 1.0);
        assert!(!eval_with_state(premise, 7.2, -0.001));

        let premise = tank_premise(PremiseAttribute::DrainTime, PremiseOperator::Lt, 1.0);
        assert!(eval_with_state(premise, 1.8, -0.001));
    }

    /// A non-filling tank still reports an infinite fill time.
    #[test]
    fn filltime_premise_is_infinite_when_not_filling() {
        let premise = tank_premise(PremiseAttribute::FillTime, PremiseOperator::Gt, 2.0);
        assert!(eval_with_state(premise, 5.0, -0.001), "∞ > 2 h");
        let premise = tank_premise(PremiseAttribute::FillTime, PremiseOperator::Lt, 2.0);
        assert!(!eval_with_state(premise, 5.0, -0.001), "∞ < 2 h is false");
    }

    /// §4.2.2: 0.001 in the unit the file states the threshold in. Each
    /// premise asks for 10 in that unit and is offered a value just inside
    /// and just outside the tolerance.
    #[test]
    fn a_premise_compares_in_the_models_own_units() {
        use crate::test_support::TestNetworkBuilder;
        use crate::{FlowUnits, ValveType};
        use PremiseAttribute as A;
        let (mut net, ns, ls) = TestNetworkBuilder::new()
            .reservoir("R1", 100.0)
            .junction("J1", 0.0, 0.0)
            .hw_pipe("P1", "R1", "J1", 1000.0, 12.0, 100.0)
            .valve("PRV", "R1", "J1", ValveType::Prv, 12.0, 35.0)
            .valve("FCV", "R1", "J1", ValveType::Fcv, 12.0, 35.0)
            .valve("TCV", "R1", "J1", ValveType::Tcv, 12.0, 35.0)
            .build();
        net.nodes[1].base.elevation = 0.0;
        net.options.specific_gravity = 0.8;
        let (gpm, foot, psi) = (1.0 / 15_850.3, 1.0 / 3.2808, 1.0 / (1.4219 * 0.8));
        let (node, link) = (PremiseObject::Node, PremiseObject::Link);
        for (units, object, attribute, unit) in [
            (FlowUnits::Gpm, link(1), A::Flow, gpm),
            (FlowUnits::Lps, link(1), A::Flow, 0.001),
            (FlowUnits::Gpm, node(2), A::Demand, gpm),
            (FlowUnits::Gpm, PremiseObject::Clock, A::Demand, gpm),
            (FlowUnits::Gpm, node(2), A::Head, foot),
            (FlowUnits::Lps, node(2), A::Head, 1.0),
            (FlowUnits::Gpm, node(2), A::Level, foot),
            (FlowUnits::Gpm, node(2), A::Pressure, psi),
            (FlowUnits::Gpm, link(2), A::Setting, psi),
            (FlowUnits::Gpm, link(3), A::Setting, gpm),
            (FlowUnits::Gpm, link(4), A::Setting, 1.0),
        ] {
            net.options.flow_units = units;
            let holds = |operator, value_in_file_units: f64| {
                let (mut ns, mut ls) = (ns.clone(), ls.clone());
                let value = value_in_file_units * unit;
                (ns[1].demand_flow, ns[1].head, ns[1].level) = (value, value, value);
                for state in &mut ls {
                    (state.flow, state.setting) = (value, value);
                }
                let premise = Premise {
                    object,
                    attribute,
                    operator,
                    value: 10.0 * unit,
                    connective: None,
                };
                evaluate_premises(&[premise], &net, &ns, &ls, 0.0, 0.0)
            };
            let what = format!("{units:?} {object:?} {attribute:?}");
            for (operator, inside, outside) in [
                (PremiseOperator::Eq, 10.0009, 10.0011),
                (PremiseOperator::Eq, 9.9991, 9.9989),
                (PremiseOperator::Neq, 10.0011, 10.0009),
                (PremiseOperator::Lt, 10.0009, 10.0011),
                (PremiseOperator::Gt, 9.9991, 9.9989),
                (PremiseOperator::Le, 9.9989, 9.9991),
                (PremiseOperator::Ge, 10.0011, 10.0009),
            ] {
                assert!(holds(operator, inside), "{what} {operator:?} {inside}");
                assert!(!holds(operator, outside), "{what} {operator:?} {outside}");
            }
        }
    }

    /// §4.2.2: an equality on time holds at the one check whose interval
    /// `(since, t]` contains the threshold.
    #[test]
    fn a_time_equality_holds_once_the_clock_has_passed_it() {
        const H: f64 = 3600.0;
        let mut network = tank_network();
        network.options.start_clocktime = 6.0 * H;
        let states = [NodeState::default()];
        let time = PremiseAttribute::Time;
        let clock = PremiseAttribute::ClockTime;
        for (attribute, value, since, t, expected) in [
            (time, 2.5, 2.0, 3.0, true),
            (time, 3.0, 2.0, 3.0, true),
            (time, 2.0, 2.0, 3.0, false),
            (time, 3.5, 2.0, 3.0, false),
            (time, 1.5, 2.0, 3.0, false),
            // Elapsed time does not recur.
            (time, 2.5, 26.0, 27.0, false),
            // The clock starts at 6:00, so 8:30 is 2.5 h into the run.
            (clock, 8.5, 2.0, 3.0, true),
            (clock, 9.0, 2.0, 3.0, true),
            (clock, 8.0, 2.0, 3.0, false),
            (clock, 2.5, 2.0, 3.0, false),
            (clock, 8.5, 26.0, 27.0, true),
            // Across midnight, 18 h in, and up to it.
            (clock, 23.5, 17.0, 19.0, true),
            (clock, 0.5, 17.0, 19.0, true),
            (clock, 0.0, 17.0, 19.0, true),
            (clock, 0.0, 17.0, 18.0, true),
            (clock, 24.0, 17.0, 18.0, true),
            (clock, 12.0, 17.0, 19.0, false),
            // A day holds every clock time, its own start included.
            (clock, 12.0, 17.0, 41.0, true),
            (clock, 23.0, 17.0, 41.0, true),
            (clock, 6.0, 0.0, 1.0, false),
        ] {
            let holds = |operator| {
                let premise = Premise {
                    object: PremiseObject::Clock,
                    attribute,
                    operator,
                    value: value * H,
                    connective: None,
                };
                evaluate_premises(&[premise], &network, &states, &[], since * H, t * H)
            };
            let what = format!("{attribute:?} {value} in ({since}, {t}]");
            assert_eq!(holds(PremiseOperator::Eq), expected, "= {what}");
            assert_eq!(holds(PremiseOperator::Neq), !expected, "<> {what}");
        }
    }

    /// §4.2.2: an inequality reads the clock at the check, whatever it read
    /// on the way there.
    #[test]
    fn a_time_inequality_ignores_the_interval() {
        let network = tank_network();
        let states = [NodeState::default()];
        let holds = |operator| {
            let premise = Premise {
                object: PremiseObject::Clock,
                attribute: PremiseAttribute::Time,
                operator,
                value: 50.0,
                connective: None,
            };
            evaluate_premises(&[premise], &network, &states, &[], 0.0, 100.0)
        };
        assert!(holds(PremiseOperator::Gt) && holds(PremiseOperator::Ge));
        assert!(!holds(PremiseOperator::Lt) && !holds(PremiseOperator::Le));
    }

    #[test]
    fn apply_operator_uses_tolerance_by_relation() {
        assert!(apply_operator(
            10.0,
            PremiseOperator::Eq,
            10.0005,
            PREMISE_TOL
        ));
        assert!(apply_operator(10.0, PremiseOperator::Lt, 10.0, PREMISE_TOL));
        assert!(!apply_operator(
            10.0,
            PremiseOperator::Le,
            10.0,
            PREMISE_TOL
        ));
        assert!(apply_operator(10.0, PremiseOperator::Gt, 10.0, PREMISE_TOL));
        assert!(!apply_operator(
            10.0,
            PremiseOperator::Ge,
            10.0,
            PREMISE_TOL
        ));
    }

    #[test]
    fn apply_operator_exact_requires_true_clock_equality() {
        assert!(apply_operator_exact(5.0, PremiseOperator::Eq, 5.0));
        assert!(!apply_operator_exact(
            5.0,
            PremiseOperator::Eq,
            5.0 + 1.0e-9
        ));
        assert!(apply_operator_exact(5.0, PremiseOperator::Le, 5.0));
        assert!(!apply_operator_exact(5.0, PremiseOperator::Lt, 5.0));
    }

    #[test]
    fn link_status_mapping_matches_rule_encoding() {
        assert_eq!(link_status_as_f64(LinkStatus::Open), 1.0);
        assert_eq!(link_status_as_f64(LinkStatus::Active), 2.0);
        assert_eq!(link_status_as_f64(LinkStatus::Closed), 0.0);
        assert_eq!(link_status_as_f64(LinkStatus::TempClosed), 0.0);
    }

    #[test]
    fn system_demand_premise_sums_junction_demands() {
        // SYSTEM DEMAND (EPANET Dsystem): total demand over junctions only —
        // previously this attribute evaluated to NaN (silently always-false).
        use crate::test_support::TestNetworkBuilder;
        let (net, mut ns, ls) = TestNetworkBuilder::new()
            .reservoir("R1", 100.0)
            .junction("J1", 0.0, 10.0)
            .junction("J2", 0.0, 5.0)
            .hw_pipe("P1", "R1", "J1", 1000.0, 12.0, 100.0)
            .hw_pipe("P2", "J1", "J2", 1000.0, 12.0, 100.0)
            .build();
        ns[0].demand_flow = -0.015; // reservoir supply — must be excluded
        ns[1].demand_flow = 0.010;
        ns[2].demand_flow = 0.005;

        let premise = Premise {
            object: PremiseObject::Clock,
            attribute: PremiseAttribute::Demand,
            operator: PremiseOperator::Ge,
            value: 0.0,
            connective: None,
        };
        let lhs = premise_lhs(&premise, &net, &ns, &ls, 0.0);
        approx::assert_abs_diff_eq!(lhs, 0.015, epsilon = 1e-12);
    }
}
