use std::collections::hash_map::Entry;
use std::collections::HashMap;

use crate::{ActionValue, LinkKind, LinkState, LinkStatus, Network, NodeState};

use super::premises::evaluate_premises;
use super::simple::{resolve_control_action, CONST_HP_INIT_FLOW_M3S};

/// Evaluates §4.2 rules against the current hydraulic state at time `t`,
/// the rules having last been checked at `since`.
///
/// Every rule contributes its THEN actions (premise true) or its ELSE actions
/// (premise false) to one pending set. The set is resolved to one winner per
/// link, and only then are the winners that change nothing dropped (§4.2.3).
/// What is left is ready for [`apply_link_actions`], at most one action per
/// link.
///
/// Returns `None` when no action is left. The boolean says whether any
/// remaining action came from a THEN clause.
pub(crate) fn eval_rules(
    network: &Network,
    node_states: &[NodeState],
    link_states: &[LinkState],
    since: f64,
    t: f64,
) -> Option<(Vec<(usize, ActionValue)>, bool)> {
    struct Pending<'a> {
        link: usize,
        value: &'a ActionValue,
        priority: f64,
        is_then: bool,
    }

    // One entry per link, and where each link's entry sits.
    let mut winners: Vec<Pending> = Vec::new();
    let mut slot_of: HashMap<usize, usize> = HashMap::new();

    for rule in network.rules.iter().filter(|rule| rule.enabled) {
        let premise_true =
            evaluate_premises(&rule.premises, network, node_states, link_states, since, t);
        let actions = if premise_true {
            &rule.then_actions
        } else {
            &rule.else_actions
        };

        for action in actions {
            if action.link < 1 || action.link > link_states.len() {
                continue;
            }
            let candidate = Pending {
                link: action.link - 1,
                value: &action.value,
                priority: rule.priority,
                is_then: premise_true,
            };
            match slot_of.entry(candidate.link) {
                Entry::Vacant(slot) => {
                    slot.insert(winners.len());
                    winners.push(candidate);
                }
                Entry::Occupied(slot) => {
                    let holder = &mut winners[*slot.get()];
                    // Strictly higher: a tie stays with the first listed.
                    if candidate.priority > holder.priority {
                        *holder = candidate;
                    }
                }
            }
        }
    }

    winners.retain(|w| {
        action_changes_link(w.value, &network.links[w.link].kind, &link_states[w.link])
    });
    if winners.is_empty() {
        return None;
    }
    let any_then = winners.iter().any(|w| w.is_then);
    let actions = winners
        .into_iter()
        .map(|w| (w.link, w.value.clone()))
        .collect();
    Some((actions, any_then))
}

/// Whether a winning rule action would change the link it names (§4.2.3).
///
/// A pipe's setting only means closed (zero) or open, and a status action
/// leaves the stored setting alone, so for a pipe the status is compared too.
/// An `ACTIVE` action never changes a link: it only holds it as it is.
fn action_changes_link(value: &ActionValue, kind: &LinkKind, state: &LinkState) -> bool {
    match value {
        ActionValue::Status(s) => *s != LinkStatus::Active && *s != state.status,
        ActionValue::Setting(v) => {
            let implied = if *v == 0.0 {
                LinkStatus::Closed
            } else {
                LinkStatus::Open
            };
            *v != state.setting || (matches!(kind, LinkKind::Pipe(_)) && implied != state.status)
        }
    }
}

/// Applies a conflict-resolved set of link actions to `link_states`.
pub(crate) fn apply_link_actions(
    link_states: &mut [LinkState],
    actions: &[(usize, ActionValue)],
    network: &Network,
) -> bool {
    let mut any_changed = false;
    for (link_0, value) in actions {
        let link_0 = *link_0;
        if link_0 >= link_states.len() {
            continue;
        }
        let is_pump = matches!(network.links[link_0].kind, crate::LinkKind::Pump(_));
        let is_pump_or_pipe =
            is_pump || matches!(network.links[link_0].kind, crate::LinkKind::Pipe(_));
        let is_valve = matches!(network.links[link_0].kind, crate::LinkKind::Valve(_));
        let link_state = &mut link_states[link_0];
        match value {
            ActionValue::Status(s) => {
                let (eff_status, eff_setting) =
                    resolve_control_action(Some(*s), None, is_pump_or_pipe, is_pump, is_valve);
                // EPANET takeactions → setlinkstatus(): a status-only rule
                // action on a valve voids its numeric setting (NaN sentinel),
                // matching the simple-controls path.
                let eff_setting = if is_valve {
                    Some(eff_setting.unwrap_or(f64::NAN))
                } else {
                    eff_setting
                };
                if let Some(st) = eff_status {
                    if st != link_state.status {
                        let was_closed = matches!(
                            link_state.status,
                            crate::LinkStatus::Closed
                                | crate::LinkStatus::TempClosed
                                | crate::LinkStatus::XHead
                        );
                        link_state.status = st;
                        any_changed = true;
                        // §4.1 / EPANET resetpumpflow(): reopened const-HP pump
                        // restarts from its design flow.
                        if was_closed && st == crate::LinkStatus::Open {
                            if let crate::LinkKind::Pump(ref p) = network.links[link_0].kind {
                                if p.curve_type == crate::PumpCurveType::ConstHp {
                                    link_state.flow = CONST_HP_INIT_FLOW_M3S;
                                }
                            }
                        }
                    }
                }
                if let Some(sv) = eff_setting {
                    // NaN-aware comparison: NaN == NaN should not be a change.
                    let changed = if sv.is_nan() {
                        !link_state.setting.is_nan()
                    } else {
                        sv != link_state.setting
                    };
                    if changed {
                        link_state.setting = sv;
                        any_changed = true;
                    }
                }
            }
            ActionValue::Setting(v) => {
                let (eff_status, eff_setting) =
                    resolve_control_action(None, Some(*v), is_pump_or_pipe, is_pump, is_valve);
                if let Some(st) = eff_status {
                    if st != link_state.status {
                        link_state.status = st;
                        any_changed = true;
                    }
                }
                if let Some(sv) = eff_setting {
                    if sv != link_state.setting {
                        link_state.setting = sv;
                        any_changed = true;
                    }
                }
            }
        }
    }
    any_changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ActionValue, DemandCategory, Junction, Link, LinkBase, LinkKind, LinkStatus, Network, Node,
        NodeBase, NodeKind, NodeState, Premise, PremiseAttribute, PremiseObject, PremiseOperator,
        Pump, PumpCurveType, Rule, RuleAction, SimulationOptions,
    };
    use std::collections::HashMap;

    fn pump_network_with_rules(rules: Vec<Rule>) -> Network {
        Network {
            title: vec![],
            options: SimulationOptions::default(),
            patterns: vec![],
            curves: vec![],
            nodes: vec![Node {
                base: NodeBase {
                    id: "J1".to_string(),
                    index: 1,
                    elevation: 0.0,
                    initial_quality: 0.0,
                },
                kind: NodeKind::Junction(Junction {
                    demands: vec![DemandCategory {
                        base_demand: 0.0,
                        pattern: None,
                        name: None,
                    }],
                    emitter_coeff: 0.0,
                    emitter_exp: 0.5,
                }),
                source: None,
            }],
            links: vec![Link {
                base: LinkBase {
                    id: "PU1".to_string(),
                    index: 1,
                    from_node: 1,
                    to_node: 1,
                    initial_status: LinkStatus::Open,
                    initial_setting: Some(1.0),
                },
                kind: LinkKind::Pump(Pump {
                    curve_type: PumpCurveType::PowerFunction,
                    head_curve: None,
                    power: None,
                    efficiency_curve: None,
                    default_efficiency: 0.75,
                    speed_pattern: None,
                    energy_price: None,
                    price_pattern: None,
                }),
            }],
            controls: vec![],
            rules,
            pattern_index: HashMap::new(),
            report: crate::ReportOptions::default(),
            coordinates: HashMap::new(),
            vertices: HashMap::new(),
            node_tags: HashMap::new(),
            link_tags: HashMap::new(),
        }
    }

    #[test]
    fn eval_rules_returns_else_actions_when_no_then_rule_fires() {
        let network = pump_network_with_rules(vec![Rule {
            priority: 1.0,
            premises: vec![],
            then_actions: vec![RuleAction {
                link: 1,
                value: ActionValue::Status(LinkStatus::Closed),
            }],
            else_actions: vec![RuleAction {
                link: 1,
                value: ActionValue::Setting(2.0),
            }],
            enabled: true,
        }]);
        let node_states = vec![NodeState::default()];
        let link_states = vec![LinkState::default()];

        let (actions, any_then) = eval_rules(&network, &node_states, &link_states, 0.0, 0.0)
            .expect("else actions expected");

        assert!(!any_then);
        assert_eq!(actions.len(), 1);
        match &actions[0].1 {
            ActionValue::Setting(value) => assert_eq!(*value, 2.0),
            _ => panic!("expected setting action"),
        }
    }

    #[test]
    fn a_disabled_rule_contributes_nothing() {
        // §4.2.3: neither its THEN nor its ELSE actions, and it does not hold
        // a link against a lower-priority rule.
        let act = |value| {
            vec![RuleAction {
                link: 1,
                value: ActionValue::Setting(value),
            }]
        };
        let rule = |priority, then, otherwise, enabled| Rule {
            priority,
            // Always true: a junction's level is never above this.
            premises: vec![Premise {
                object: PremiseObject::Node(1),
                attribute: PremiseAttribute::Level,
                operator: PremiseOperator::Lt,
                value: 1.0,
                connective: None,
            }],
            then_actions: act(then),
            else_actions: act(otherwise),
            enabled,
        };
        let run = |rules: Vec<Rule>| {
            let network = pump_network_with_rules(rules);
            let fired = eval_rules(
                &network,
                &[NodeState::default()],
                &[LinkState::default()],
                0.0,
                0.0,
            );
            match fired?.0.as_slice() {
                [(0, ActionValue::Setting(v))] => Some(*v),
                other => panic!("one setting expected, got {other:?}"),
            }
        };
        let mut never_true = rule(5.0, 2.0, 3.0, false);
        never_true.premises.clear();
        assert_eq!(run(vec![rule(5.0, 2.0, 3.0, true)]), Some(2.0));
        assert_eq!(run(vec![rule(5.0, 2.0, 3.0, false)]), None);
        assert_eq!(run(vec![never_true]), None);
        assert_eq!(
            run(vec![rule(5.0, 2.0, 3.0, false), rule(1.0, 4.0, 5.0, true)]),
            Some(4.0)
        );
    }

    #[test]
    fn actions_naming_no_link_are_skipped() {
        // Link indices are 1-based: 0 and one past the end name nothing, and
        // must not stop the rule's other action from standing.
        let close = |link| RuleAction {
            link,
            value: ActionValue::Status(LinkStatus::Closed),
        };
        let network = pump_network_with_rules(vec![Rule {
            priority: 1.0,
            premises: vec![],
            then_actions: vec![],
            else_actions: vec![close(0), close(2), close(1)],
            enabled: true,
        }]);
        let open = LinkState {
            status: LinkStatus::Open,
            ..LinkState::default()
        };
        let (actions, _) = eval_rules(&network, &[NodeState::default()], &[open], 0.0, 0.0)
            .expect("the valid action stands");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].0, 0);
    }

    #[test]
    fn pump_already_at_the_ordered_speed_is_left_alone() {
        // §4.2.3: only a pipe's setting stands for its status. A pump the
        // solver has shut for want of head is already at the speed ordered,
        // so the action changes nothing and must not shorten the period.
        let network = pump_network_with_rules(vec![Rule {
            priority: 1.0,
            premises: vec![],
            then_actions: vec![],
            else_actions: vec![RuleAction {
                link: 1,
                value: ActionValue::Setting(1.2),
            }],
            enabled: true,
        }]);
        let state = |setting| LinkState {
            status: LinkStatus::XHead,
            setting,
            ..LinkState::default()
        };
        let nodes = [NodeState::default()];
        assert!(eval_rules(&network, &nodes, &[state(1.2)], 0.0, 0.0).is_none());
        assert!(eval_rules(&network, &nodes, &[state(1.0)], 0.0, 0.0).is_some());
    }

    #[test]
    fn apply_link_actions_maps_pump_status_to_setting() {
        let network = pump_network_with_rules(vec![]);
        let mut link_states = vec![LinkState::default()];
        let actions = vec![(0usize, ActionValue::Status(LinkStatus::Closed))];

        let changed = apply_link_actions(&mut link_states, &actions, &network);

        assert!(changed);
        assert_eq!(link_states[0].status, LinkStatus::Closed);
        assert_eq!(link_states[0].setting, 0.0);
    }

    #[test]
    fn rule_status_action_voids_valve_setting() {
        // EPANET takeactions → setlinkstatus(): a status-only rule action on a
        // valve discards its numeric setting (NaN sentinel), disarming the
        // automatic PRV/PSV/FCV status logic — matching the simple-controls path.
        use crate::test_support::TestNetworkBuilder;
        use crate::ValveType;
        let (net, _ns, mut ls) = TestNetworkBuilder::new()
            .reservoir("R1", 100.0)
            .junction("J1", 0.0, 10.0)
            .valve("V1", "R1", "J1", ValveType::Prv, 12.0, 35.0)
            .build();
        assert!(
            ls[0].setting.is_finite(),
            "valve starts with a numeric setting"
        );

        let actions = vec![(0usize, ActionValue::Status(LinkStatus::Open))];
        assert!(apply_link_actions(&mut ls, &actions, &net));
        assert_eq!(ls[0].status, LinkStatus::Open);
        assert!(ls[0].setting.is_nan(), "setting must be voided");

        // Re-applying the identical action is a no-op: NaN == NaN must not
        // register as a change (else the rule loop would fire every sub-step).
        assert!(!apply_link_actions(&mut ls, &actions, &net));
    }

    #[test]
    fn rule_reopen_restores_const_hp_pump_design_flow() {
        // §4.1 / EPANET resetpumpflow(): a constant-power pump reopened by a
        // rule restarts from its 1 ft³/s design flow so the r/Q linearisation
        // is well-posed (prevents wedging TEMPCLOSED).
        use crate::test_support::TestNetworkBuilder;
        let (net, _ns, mut ls) = TestNetworkBuilder::new()
            .reservoir("R1", 100.0)
            .junction("J1", 0.0, 10.0)
            .const_hp_pump("PU1", "R1", "J1", 50.0)
            .build();
        ls[0].status = LinkStatus::TempClosed;
        ls[0].flow = 0.0;

        let actions = vec![(0usize, ActionValue::Status(LinkStatus::Open))];
        assert!(apply_link_actions(&mut ls, &actions, &net));
        assert_eq!(ls[0].status, LinkStatus::Open);
        approx::assert_abs_diff_eq!(ls[0].flow, 0.028317, epsilon = 1e-12);
    }
}
