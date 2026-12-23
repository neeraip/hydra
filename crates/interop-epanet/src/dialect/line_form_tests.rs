//! Every line form §4.3 accepts in `[STATUS]`, `[CONTROLS]`, `[RULES]`,
//! `[TIMES]`, `[OPTIONS]` and `[REPORT]`, the quotes it accepts everywhere, and
//! the refusals beside them. The accepted forms are the ones EPANET 2.3 opens;
//! the refused ones used to be skipped or read as a default.

use super::{parse, ParseError, ReadError};
use crate::engine_api::{
    ActionValue, LinkBase, LinkKind, LinkStatus, Network, NodeKind, Premise, PremiseAttribute,
    PremiseOperator, ReportSelection, ReportStatus, StatisticType, TriggerType,
};

fn model(extra: &str) -> String {
    format!(
        "[JUNCTIONS]\nJ1 0 0.5\nJ2 0 0.1\nJ3 0 0.1\n\n[RESERVOIRS]\nR1 100\n\n\
         [TANKS]\nT1 40 50 10 120 50 0\n\n\
         [PIPES]\nP1 R1 J1 1000 300 100 0 Open\nP2 J1 T1 1000 300 100 0 Open\n\
         10 J1 J2 1000 300 100 0 Open\n20 J1 J3 1000 300 100 0 Open\n\
         C1 J1 J2 1000 300 100 0 CV\n\n\
         [PUMPS]\nPU1 R1 J1 HEAD PC1\n\n\
         [VALVES]\nV1 J1 J2 300 TCV 5 0\nG1 J1 J3 300 GPV GC 0\n\n\
         [CURVES]\nPC1 100 60\nGC 0 0\nGC 100 10\n\n\
         [OPTIONS]\nUnits CMS\nHeadloss H-W\n\n{extra}\n"
    )
}

fn read(section: &str, body: &str) -> Network {
    parse(model(&format!("[{section}]\n{body}")).as_bytes())
        .unwrap_or_else(|e| panic!("[{section}] {body:?} must open: {e}"))
}

/// Refused, naming the section and the last line of `body`.
fn refused(section: &str, body: &str) {
    let text = model(&format!("[{section}]\n{body}"));
    let expected = text.trim_end().lines().count();
    match parse(text.as_bytes()) {
        Err(ParseError::Read(ReadError::AtLine {
            section: s, line, ..
        })) => {
            assert_eq!((s.as_str(), line), (section, expected), "{body:?}");
        }
        Err(other) => panic!("[{section}] {body:?} refused without a line: {other}"),
        Ok(_) => panic!("[{section}] {body:?} must be refused"),
    }
}

fn link<'a>(net: &'a Network, id: &str) -> &'a LinkBase {
    &net.links.iter().find(|l| l.base.id == id).unwrap().base
}

fn state(net: &Network, id: &str) -> (LinkStatus, Option<f64>) {
    let base = link(net, id);
    (base.initial_status, base.initial_setting)
}

// ── Times ────────────────────────────────────────────────────────────────────

const TIME_FORMS: &[(&str, f64)] = &[
    ("5", 18000.0),
    ("0.5", 1800.0),
    ("5:30", 19800.0),
    ("5:30:15", 19815.0),
    ("90 SEC", 90.0),
    ("90 seconds", 90.0),
    ("90 MIN", 5400.0),
    ("90 minutes", 5400.0),
    ("5 HOU", 18000.0),
    ("5 hours", 18000.0),
    ("1 DAY", 86400.0),
    ("1 days", 86400.0),
    ("6 AM", 21600.0),
    ("6 pm", 64800.0),
    ("12 AM", 0.0),
    ("12 PM", 43200.0),
    ("12:30 AM", 1800.0),
    ("12:30 PM", 45000.0),
    ("6:30:15 PM", 66615.0),
    ("24:", 86400.0),
    (":30", 108000.0),
    (":", 0.0),
    (": PM", 43200.0),
];

const BAD_TIMES: &[&str] = &[
    "banana",
    "5 banana",
    "5:xx",
    "5:30 HOURS",
    "1:2:3:4",
    "13 AM",
    "13:00 PM",
    "nan",
    "inf",
    "1e999",
    "1e300",
    "5:inf",
];

#[test]
fn every_time_form_reads_the_same_everywhere() {
    for &(form, secs) in TIME_FORMS {
        let net = read("TIMES", &format!("Duration {form}"));
        assert_eq!(net.options.duration, secs, "Duration {form}");
        let net = read("TIMES", &format!("Start ClockTime {form}"));
        assert_eq!(net.options.start_clocktime, secs % 86400.0, "Start {form}");
        let net = read("CONTROLS", &format!("LINK P1 CLOSED AT TIME {form}"));
        assert_eq!(net.controls[0].trigger_time, Some(secs), "AT TIME {form}");
        assert_eq!(net.controls[0].trigger_type, TriggerType::Timer);
        let net = read("CONTROLS", &format!("LINK P1 CLOSED AT CLOCKTIME {form}"));
        let wrapped = Some(secs % 86400.0);
        assert_eq!(net.controls[0].trigger_time, wrapped, "AT CLOCKTIME {form}");
        assert_eq!(net.controls[0].trigger_type, TriggerType::TimeOfDay);
        for (word, attr) in [
            ("TIME", PremiseAttribute::Time),
            ("CLOCKTIME", PremiseAttribute::ClockTime),
        ] {
            let p = premise(&format!("SYSTEM {word} >= {form}"));
            assert_eq!((p.value, p.attribute), (secs, attr), "{word} {form}");
        }
    }
}

#[test]
fn an_unreadable_time_is_refused_everywhere() {
    for bad in BAD_TIMES {
        for key in [
            "Duration",
            "Hydraulic Timestep",
            "Quality Timestep",
            "Rule Timestep",
            "Pattern Timestep",
            "Pattern Start",
            "Report Timestep",
            "Report Start",
            "Start ClockTime",
        ] {
            refused("TIMES", &format!("{key} {bad}"));
        }
        refused("CONTROLS", &format!("LINK P1 CLOSED AT TIME {bad}"));
        refused("CONTROLS", &format!("LINK P1 CLOSED AT CLOCKTIME {bad}"));
        refused("RULES", &format!("RULE 1\nIF SYSTEM TIME >= {bad}"));
        refused("RULES", &format!("RULE 1\nIF SYSTEM CLOCKTIME >= {bad}"));
    }
    refused("CONTROLS", "LINK P1 CLOSED AT TIME -1");
    refused("CONTROLS", "LINK P1 CLOSED AT CLOCKTIME -1");
    refused("RULES", "RULE 1\nIF SYSTEM TIME >= -1");
    refused("TIMES", "Start ClockTime");
}

#[test]
fn a_times_line_is_read_from_its_end() {
    let net = read("TIMES", "Duration is 24");
    assert_eq!(net.options.duration, 86400.0);
    let net = read("TIMES", "Duration is 90 MIN");
    assert_eq!(net.options.duration, 5400.0);
}

#[test]
fn a_clock_time_wraps_at_a_day() {
    let net = read("CONTROLS", "LINK P1 CLOSED AT CLOCKTIME 25");
    assert_eq!(net.controls[0].trigger_time, Some(3600.0));
    let net = read("TIMES", "Start ClockTime 25:30");
    assert_eq!(net.options.start_clocktime, 5400.0);
}

// ── Numbers ──────────────────────────────────────────────────────────────────

#[test]
fn a_number_that_is_not_finite_is_refused_everywhere() {
    for bad in ["nan", "NaN", "inf", "-inf", "+Infinity", "1e999", "-1e999"] {
        for (section, line) in [
            ("JUNCTIONS", "J9 0 @"),
            ("JUNCTIONS", "J9 @ 0"),
            ("RESERVOIRS", "R9 @"),
            ("TANKS", "T9 0 @ 0 20 50 0"),
            ("PIPES", "P9 J1 J2 @ 300 100 0 Open"),
            ("PUMPS", "U9 J1 J2 POWER @"),
            ("PUMPS", "U9 J1 J2 HEAD PC1 SPEED @"),
            ("VALVES", "V9 J1 J2 300 TCV @ 0"),
            ("DEMANDS", "J1 @"),
            ("EMITTERS", "J1 @"),
            ("QUALITY", "J1 @"),
            ("SOURCES", "J1 CONCEN @"),
            ("SOURCES", "J1 @"),
            ("MIXING", "T1 2COMP @"),
            ("STATUS", "PU1 @"),
            ("LEAKAGE", "P1 @ 0"),
            ("PATTERNS", "Z 1 @"),
            ("CURVES", "Z 1 @"),
            ("CONTROLS", "LINK PU1 @ AT TIME 5"),
            ("CONTROLS", "LINK P1 OPEN IF NODE T1 ABOVE @"),
            ("RULES", "RULE 1\nIF TANK T1 LEVEL > @"),
            (
                "RULES",
                "RULE 1\nIF TANK T1 LEVEL > 5\nTHEN PUMP PU1 SETTING = @",
            ),
            (
                "RULES",
                "RULE 1\nIF TANK T1 LEVEL > 5\nTHEN PUMP PU1 SETTING = 1\nPRIORITY @",
            ),
            ("REACTIONS", "Global Bulk @"),
            ("REACTIONS", "Bulk P1 @"),
            ("ENERGY", "Global Price @"),
            ("ENERGY", "Pump PU1 Price @"),
            ("OPTIONS", "Accuracy @"),
            ("OPTIONS", "Viscosity @"),
            ("OPTIONS", "Trials @"),
            ("OPTIONS", "Emitter Exponent @"),
            ("REPORT", "Pagesize @"),
            ("REPORT", "Flow Precision @"),
            ("REPORT", "Flow Above @"),
            ("REPORT", "Flow Below @"),
            ("COORDINATES", "J1 @ 0"),
            ("VERTICES", "P1 0 @"),
        ] {
            refused(section, &line.replace('@', bad));
        }
    }
}

#[test]
fn an_unreadable_exponent_or_report_number_is_refused() {
    for bad in ["banana", "0", "-1"] {
        refused("OPTIONS", &format!("Emitter Exponent {bad}"));
    }
    read("OPTIONS", "Emitter Exponent");
    for line in [
        "Pagesize banana",
        "Pagesize -1",
        "Flow Precision banana",
        "Flow Above banana",
        "Flow Below banana",
    ] {
        refused("REPORT", line);
    }
    let net = read(
        "REPORT",
        "Pagesize 55.0\nFlow Precision 2.6\nFlow Above 1.5",
    );
    assert_eq!(net.report.page_size, 55);
    assert_eq!(net.report.fields["FLOW"].precision, Some(3));
    assert_eq!(net.report.fields["FLOW"].above, Some(1.5));
}

// ── [STATUS] ─────────────────────────────────────────────────────────────────

#[test]
fn a_status_line_sets_what_epanet_sets() {
    let pipe = link(&read("TITLE", ""), "P1").initial_setting;
    for (line, id, status, setting) in [
        ("P1 CLOSED", "P1", LinkStatus::Closed, pipe),
        ("P1 closed", "P1", LinkStatus::Closed, pipe),
        ("P1 CLOSE", "P1", LinkStatus::Closed, pipe),
        ("P1 CLOSED\nP1 OPENED", "P1", LinkStatus::Open, pipe),
        ("P1 3", "P1", LinkStatus::Open, pipe),
        ("PU1 CLOSED", "PU1", LinkStatus::Closed, Some(0.0)),
        ("PU1 CLOSED\nPU1 OPEN", "PU1", LinkStatus::Open, Some(1.0)),
        ("PU1 1.5", "PU1", LinkStatus::Open, Some(1.5)),
        ("PU1 0", "PU1", LinkStatus::Closed, Some(0.0)),
        ("V1 7", "V1", LinkStatus::Active, Some(7.0)),
        ("V1 OPEN", "V1", LinkStatus::Open, Some(5.0)),
        ("V1 OPEN\nV1 7", "V1", LinkStatus::Active, Some(7.0)),
        ("G1 CLOSED", "G1", LinkStatus::Closed, Some(0.0)),
        ("C1 OPEN", "C1", LinkStatus::Open, pipe),
    ] {
        let net = read("STATUS", line);
        assert_eq!(state(&net, id), (status, setting), "{line}");
    }
}

#[test]
fn a_status_range_reaches_every_link_in_it() {
    // Both ends numeric: by leading number, so P1 and C1 are outside.
    let net = read("STATUS", "5 15 CLOSED");
    assert_eq!(link(&net, "10").initial_status, LinkStatus::Closed);
    assert_eq!(link(&net, "20").initial_status, LinkStatus::Open);
    assert_eq!(link(&net, "P1").initial_status, LinkStatus::Open);
    // Otherwise by character order: C1, G1 and P1 lie between C and P1.
    let plain = read("TITLE", "");
    let net = read("STATUS", "C P1 CLOSED");
    assert_eq!(link(&net, "P1").initial_status, LinkStatus::Closed);
    assert_eq!(link(&net, "G1").initial_status, LinkStatus::Closed);
    assert_eq!(link(&net, "P2").initial_status, LinkStatus::Open);
    assert_eq!(state(&net, "C1"), state(&plain, "C1"), "a check valve");
    let net = read("STATUS", "G V9 3");
    assert_eq!(state(&net, "G1"), state(&plain, "G1"), "a GPV");
    assert_eq!(link(&net, "V1").initial_setting, Some(3.0));
    assert_eq!(link(&net, "PU1").initial_setting, Some(3.0));
}

#[test]
fn an_unreadable_status_is_refused() {
    for line in [
        "P1",
        "P1 banana",
        "P1 ACTIVE",
        "PU1 -1",
        "V1 -1",
        "NOPE OPEN",
        "G1 5",
        "P1 OPEN banana",
        "P1 P2 -1",
    ] {
        refused("STATUS", line);
    }
}

// ── [CONTROLS] ───────────────────────────────────────────────────────────────

#[test]
fn every_control_form_epanet_opens_is_kept() {
    let open = Some(LinkStatus::Open);
    let closed = Some(LinkStatus::Closed);
    for (line, status, setting) in [
        ("LINK P1 OPEN AT TIME 5", open, None),
        ("link P1 opened at time 5", open, None),
        ("LINK P1 CLOSED AT TIME 5", closed, None),
        ("LINK P1 CLOSE AT TIME 5", closed, None),
        ("PIPE P1 OPEN AT TIME 5", open, None),
        ("PUMP PU1 1.5 AT TIME 5", None, Some(1.5)),
        ("VALVE V1 -3 AT TIME 5", None, Some(-3.0)),
        ("LINK P1 0 AT TIME 5", None, Some(0.0)),
        ("LINK P1 OPEN ON TIME 5", open, None),
        ("LINK P1 OPEN AT TIME 5 HOURS extra", open, None),
        ("LINK P1 OPEN IF NODE T1 ABOVE 5 extra", open, None),
        ("LINK P1 OPEN IF TANK T1 below 5", open, None),
        ("LINK P1 OPEN WHEN NODE T1 ABOVE 5", open, None),
        // Deviations: an edited pipe or valve must not stop a file opening.
        ("LINK C1 OPEN AT TIME 5", open, None),
        ("LINK G1 5 AT TIME 5", None, Some(5.0)),
    ] {
        let net = read("CONTROLS", line);
        assert_eq!(net.controls.len(), 1, "{line}");
        let c = &net.controls[0];
        assert_eq!(
            (c.action_status, c.action_setting),
            (status, setting),
            "{line}"
        );
        assert!(c.enabled, "{line}");
        let net = read("CONTROLS", &format!("{line} disabled"));
        assert!(!net.controls[0].enabled, "{line} disabled");
    }
    let net = read(
        "CONTROLS",
        "LINK P1 OPEN IF NODE T1 ABOVE 5\nLINK P1 OPEN IF NODE T1 BELOW 5",
    );
    assert_eq!(net.controls[0].trigger_type, TriggerType::HiLevel);
    assert_eq!(net.controls[1].trigger_type, TriggerType::LowLevel);
    // Six fields only because DISABLED is one of them.
    let net = read("CONTROLS", "LINK P1 OPEN AT TIME DISABLED");
    assert_eq!(net.controls[0].trigger_time, Some(0.0));
    assert!(!net.controls[0].enabled);
}

#[test]
fn an_unreadable_control_is_refused() {
    for line in [
        "LINK P1",
        "LINK P1 OPEN AT TIME",
        "LINK P1 DISABLED",
        "LINK P1 banana AT TIME 5",
        "LINK P1 ACTIVE AT TIME 5",
        "LINK NOPE OPEN AT TIME 5",
        "LINK P1 -1 AT TIME 5",
        "LINK PU1 -1 AT TIME 5",
        "LINK P1 OPEN AT NOON 5",
        "LINK P1 OPEN IF NODE T1 ABOVE",
        "LINK P1 OPEN IF NODE T1 OVER 5",
        "LINK P1 OPEN IF NODE NOPE ABOVE 5",
        "LINK P1 OPEN IF NODE T1 ABOVE banana",
    ] {
        refused("CONTROLS", line);
    }
}

// ── [RULES] ──────────────────────────────────────────────────────────────────

fn premise(text: &str) -> Premise {
    let net = read(
        "RULES",
        &format!("RULE 1\nIF {text}\nTHEN PIPE P1 STATUS IS CLOSED"),
    );
    net.rules[0].premises[0].clone()
}

#[test]
fn every_premise_form_epanet_opens_is_kept() {
    use PremiseAttribute as A;
    for (text, attr) in [
        ("SYSTEM DEMAND > 5", A::Demand),
        ("NODE J1 DEMAND > 5", A::Demand),
        ("JUNC J1 HEAD > 5", A::Head),
        ("JUNCTION J1 GRADE > 5", A::Head),
        ("RESER R1 LEVEL > 5", A::Level),
        ("RESERVOIR R1 PRESSURE > 5", A::Pressure),
        ("TANK T1 FILLTIME > 5", A::FillTime),
        ("tank T1 draintime > 5", A::DrainTime),
        ("TANK T1 FILL_TIME > 5", A::FillTime),
        ("LINK P1 FLOW > 5", A::Flow),
        ("PIPE P1 FLOWS > 5", A::Flow),
        ("PUMP PU1 SETTING > 5", A::Setting),
        ("PUMP PU1 POWER > 5", A::Power),
        ("VALVE V1 STATUS = 1", A::Status),
        ("LINK P1 STATUS IS OPEN", A::Status),
        ("LINK P1 SETTING IS CLOSED", A::Status),
        ("LINK P1 FLOW IS OPEN", A::Status),
    ] {
        assert_eq!(premise(text).attribute, attr, "{text}");
    }
    for (word, value) in [
        ("OPENED", 1.0),
        ("CLOSED", 0.0),
        ("CLOSE", 0.0),
        ("active", 2.0),
    ] {
        assert_eq!(premise(&format!("VALVE V1 STATUS IS {word}")).value, value);
    }
    use PremiseOperator as O;
    for (op, expected) in [
        ("=", O::Eq),
        ("==", O::Eq),
        ("IS", O::Eq),
        ("equals", O::Eq),
        ("<>", O::Neq),
        ("!=", O::Neq),
        ("NOT", O::Neq),
        ("<", O::Lt),
        ("BELOW", O::Lt),
        (">", O::Gt),
        ("above", O::Gt),
        ("<=", O::Le),
        (">=", O::Ge),
    ] {
        let got = premise(&format!("TANK T1 LEVEL {op} 5")).operator;
        assert_eq!(got, expected, "{op}");
    }
}

#[test]
fn an_unreadable_premise_is_refused() {
    for text in [
        "",
        "TANK T1 LEVEL >",
        "TANK T1 LEVEL",
        "TANK T1 LEVEL > 5 6",
        "TANK T1 LEVEL > banana",
        "TANK T1 LEVEL OVER 5",
        "TANK T1 STATUS IS OPEN",
        "TANK T1 LEVEL IS OPEN",
        "TANK NOPE LEVEL > 5",
        "TANK T1 FLOW > 5",
        "JUNC J1 FILLTIME > 5",
        "LINK P1 HEAD > 5",
        "LINK NOPE FLOW > 5",
        "LINK P1 STATUS IS banana",
        "SYSTEM FLOW > 5",
        "SYSTEM DEMAND > banana",
        "SYSTEM TIME >",
        "THING T1 LEVEL > 5",
    ] {
        refused("RULES", &format!("RULE 1\nIF {text}"));
    }
}

#[test]
fn a_rule_action_is_read_from_its_link_and_value() {
    let open = Some(ActionValue::Status(LinkStatus::Open));
    let closed = Some(ActionValue::Status(LinkStatus::Closed));
    let set = |v| Some(ActionValue::Setting(v));
    for (text, value) in [
        ("LINK P1 STATUS IS OPEN", open.clone()),
        ("PIPE P1 STATUS = closed", closed.clone()),
        ("PIPE P1 STATUS = CLOSE", closed),
        ("PUMP PU1 SETTING = OPEN", open.clone()),
        ("PUMP PU1 STATUS = 1.5", set(1.5)),
        ("PUMP PU1 SPEED = 1.5", set(1.5)),
        ("VALVE V1 SETTING IS 5", set(5.0)),
        (
            "VALVE V1 STATUS IS ACTIVE",
            Some(ActionValue::Status(LinkStatus::Active)),
        ),
        ("LINK C1 STATUS IS OPEN", open),
        ("LINK G1 SETTING IS 5", set(5.0)),
    ] {
        let net = read(
            "RULES",
            &format!("RULE 1\nIF TANK T1 LEVEL > 5\nTHEN {text}"),
        );
        let got = net.rules[0].then_actions.first().map(|a| a.value.clone());
        assert_eq!(format!("{got:?}"), format!("{value:?}"), "{text}");
    }
    for text in [
        "",
        "PIPE P1 STATUS OPEN",
        "PIPE P1 STATUS IS OPEN now",
        "PIPE NOPE STATUS IS OPEN",
        "PIPE P1 STATUS IS banana",
        "PUMP PU1 SETTING IS -1",
    ] {
        refused(
            "RULES",
            &format!("RULE 1\nIF TANK T1 LEVEL > 5\nTHEN {text}"),
        );
    }
}

#[test]
fn rule_clauses_follow_epanets_order() {
    let head = "RULE 1\nIF TANK T1 LEVEL > 5";
    let act = "PIPE P1 STATUS IS OPEN";
    for body in [
        format!(
            "rule 1\nif TANK T1 LEVEL > 5\nand TANK T1 LEVEL < 9\nor TANK T1 LEVEL < 9\n\
             then {act}\nand {act}\nelse {act}\nand {act}\nprio 3\ndisabled"
        ),
        format!("RULE \"my rule\"\nIF TANK T1 LEVEL > 5\nTHEN {act}\nPRIORITY 3"),
        format!("{head}\nTHEN {act}\nPRIORITY 3"),
        format!("{head}\nTHEN {act}\nDISABLED\nPRIORITY 3"),
        format!("{head}\nTHEN {act}\nTHEN {act}\nELSE {act}\nELSE {act}\nPRIORITY 3"),
        format!("{head}\nELSE {act}\nPRIORITY 3"),
        format!("{head}\nPRIORITY 3"),
    ] {
        let net = read("RULES", &body);
        assert_eq!(net.rules.len(), 1, "{body}");
        assert_eq!(net.rules[0].priority, 3.0, "{body}");
    }
    let net = read("RULES", &format!("{head}\nTHEN {act}\nPRIORITY"));
    assert_eq!(net.rules[0].priority, 0.0);
    // DISABLED switches the rule off wherever it stands, and only that rule.
    for (body, enabled) in [
        (format!("{head}\nTHEN {act}"), true),
        (format!("{head}\nTHEN {act}\ndisabled"), false),
        (format!("{head}\nTHEN {act}\nDISABLED\nELSE {act}"), false),
        (format!("{head}\nTHEN {act}\nPRIORITY 3\nDISABLED"), false),
    ] {
        let net = read("RULES", &format!("{body}\n{head}\nTHEN {act}"));
        let read: Vec<bool> = net.rules.iter().map(|r| r.enabled).collect();
        assert_eq!(read, [enabled, true], "{body}");
    }
    for body in [
        "IF TANK T1 LEVEL > 5".to_string(),
        "banana".to_string(),
        "RULE".to_string(),
        "RULE my rule".to_string(),
        "RULE 1\nAND TANK T1 LEVEL > 5".to_string(),
        format!("RULE 1\nTHEN {act}"),
        format!("{head}\nIF TANK T1 LEVEL > 5"),
        format!("{head}\nWHEN TANK T1 LEVEL > 5"),
        format!("{head}\nDISABLED"),
        format!("{head}\nTHEN {act}\nOR {act}"),
        format!("{head}\nTHEN {act}\nIF TANK T1 LEVEL > 5"),
        format!("{head}\nTHEN {act}\nELSE {act}\nTHEN {act}"),
        format!("{head}\nTHEN {act}\nPRIORITY high"),
        format!("{head}\nTHEN {act}\nPRIORITY 1\nELSE {act}"),
    ] {
        refused("RULES", &body);
    }
}

// ── [REACTIONS] ──────────────────────────────────────────────────────────────

/// The ID and coefficient (per day) of every pipe and tank the line sets.
fn reactions(line: &str) -> Vec<(String, f64)> {
    let elements = "[TANKS]\n2 40 50 10 120 50 0\n7 40 50 10 120 50 0\n\
                    [PIPES]\n2 J1 2 10 300 100 0 Open\n15b J1 7 10 300 100 0 Open\n\
                    \"K 1\" J1 J2 10 300 100 0 Open";
    let net = read("TITLE", &format!("{elements}\n[REACTIONS]\n{line}"));
    let bulk = line.to_ascii_uppercase().starts_with("BULK");
    let pipes = net.links.iter().filter_map(|l| match &l.kind {
        LinkKind::Pipe(p) => Some((&l.base.id, if bulk { p.bulk_coeff } else { p.wall_coeff }?)),
        _ => None,
    });
    let tanks = net.nodes.iter().filter_map(|n| match &n.kind {
        NodeKind::Tank(t) if t.bulk_coeff != 0.0 => Some((&n.base.id, t.bulk_coeff)),
        _ => None,
    });
    let mut set: Vec<(String, f64)> = pipes
        .chain(tanks)
        .map(|(id, k)| {
            (
                id.trim_matches('"').to_string(),
                (k * 86400.0 * 1e6).round() / 1e6,
            )
        })
        .collect();
    set.sort_by(|a, b| a.0.cmp(&b.0));
    set
}

#[test]
fn a_reaction_range_sets_every_element_within_it() {
    for (line, ids) in [
        ("Bulk 10 -0.5", &["10"][..]),
        ("Bulk 10 20 -0.5", &["10", "15b", "20"]),
        // The ends are whole numbers, so 2 is not between them.
        ("Bulk 9 20x -0.5", &["10", "15b", "20"]),
        ("Bulk 20 10 -0.5", &[]),
        // Character order: the check valve pipe is a pipe, the valve is not.
        ("Bulk C Q -0.5", &["C1", "K 1", "P1", "P2"]),
        ("Bulk 0 2 -0.5", &["10", "15b", "2"]),
        ("Bulk 10 20 ignored -0.5", &["10", "15b", "20"]),
        ("Tank 2 -0.5", &["2"]),
        ("Tank 1 6 -0.5", &["2"]),
        ("Tank 2 7 -0.5", &["2", "7"]),
        ("Tank R T9 -0.5", &["T1"]),
        ("Bulk NOPE -0.5", &[]),
        ("Bulk PU1 -0.5", &[]),
        ("Bulk 10", &[]),
    ] {
        let expected: Vec<_> = ids.iter().map(|id| (id.to_string(), -0.5)).collect();
        assert_eq!(reactions(line), expected, "{line}");
    }
    let wall = |line| -> Vec<String> { reactions(line).into_iter().map(|(id, _)| id).collect() };
    assert_eq!(wall("Wall 10 -0.5"), ["10"]);
    assert_eq!(wall("Wall 10 20 -0.5"), ["10", "15b", "20"]);
    refused("REACTIONS", "Bulk 10 20 banana");
    refused("REACTIONS", "Wall 10 20 banana");
    refused("REACTIONS", "Tank 2 7 banana");
}

// ── [PUMPS] ──────────────────────────────────────────────────────────────────

#[test]
fn pump_parameters_are_pairs_and_a_lone_last_field_is_ignored() {
    for line in [
        "U9 R1 J1 HEAD PC1",
        "U9 R1 J1 head PC1 SPEE 1.2",
        "U9 R1 J1 HEAD PC1 PATT PAT",
        "U9 R1 J1 HEAD PC1 SPEED",
        "U9 R1 J1 HEAD PC1 banana",
        "U9 R1 J1 HEADS PC1",
    ] {
        read("PATTERNS", &format!("PAT 1 1\n[PUMPS]\n{line}"));
    }
    for line in ["U9 R1 J1 HEAD PC1 COLOUR red", "U9 R1 J1 3 HEAD PC1"] {
        refused("PUMPS", line);
    }
}

// ── Keywords of several words ────────────────────────────────────────────────

#[test]
fn a_report_value_is_the_last_field() {
    let report = |body: &str| read("REPORT", body).report;
    for line in ["Page 30", "Pagesize 30", "Page Size 30", "Page Size is 30"] {
        assert_eq!(report(line).page_size, 30, "{line}");
    }
    refused("REPORT", "Page Size banana");

    assert_eq!(report("Status Report Full").status, ReportStatus::Full);
    assert_eq!(report("Status = Yes").status, ReportStatus::Yes);
    let kept = report("Status Full\nStatus banana").status;
    assert_eq!(kept, ReportStatus::Full);
    assert_eq!(report("Status Full\nStatus None").status, ReportStatus::No);

    for (word, on) in [("Yes", true), ("No", false), ("None", false)] {
        let r = report(&format!(
            "Summary Table {word}\nMessages Shown {word}\nEnergy Table {word}\n\
             Summary banana\nMessages banana\nEnergy banana"
        ));
        assert_eq!((r.summary, r.messages, r.energy), (on, on, on), "{word}");
    }

    assert_eq!(report("Nodes = All").nodes, ReportSelection::All);
    assert_eq!(report("Links = None").links, ReportSelection::None);
    let ids = ReportSelection::Some(vec!["J1".into(), "J2".into()]);
    assert_eq!(report("Nodes J1 \"J2\"").nodes, ids);
    let flow = report("Flow Prec 4\nFlow No\nFlow").fields["FLOW"].clone();
    assert_eq!((flow.precision, flow.enabled), (Some(4), true));
}

#[test]
fn a_times_keyword_is_known_by_how_it_begins() {
    let two = 7200.0;
    // Long pattern, report and hydraulic steps, so that no step is capped.
    let times = |line: &str| {
        let base = "Pattern Timestep 4\nReport Timestep 4\nHydraulic Timestep 3\nDuration 24";
        read("TIMES", &format!("{base}\n{line}")).options
    };
    for line in ["Hydraulic Time Step 2:00", "Hydraulics 2:00", "HYDR 2:00"] {
        assert_eq!(times(line).hyd_step, two, "{line}");
    }
    assert_eq!(times("Hyd Step 2:00").hyd_step, 10800.0, "not a keyword");
    assert_eq!(times("Quality Time Step 2:00").qual_step, two);
    assert_eq!(times("Rule Time Step 2:00").rule_timestep, two);
    assert_eq!(times("Pattern Time Step 2:00").pattern_step, two);
    assert_eq!(times("Pattern Start Time 2:00").pattern_start, two);
    assert_eq!(times("Report Time Step 3:00").report_step, 10800.0);
    assert_eq!(times("Report Start Time 2:00").report_start, two);
    assert_eq!(times("Report 2:00").report_step, 14400.0, "not a keyword");
    assert_eq!(
        times("Pattern Step 2:00").pattern_step,
        14400.0,
        "not a keyword"
    );
    refused("TIMES", "Duration");
    assert_eq!(times("Start Clock Time 6 AM").start_clocktime, 21600.0);
    assert_eq!(times("Durations 2:00").duration, two);
    for line in ["Statistic Maximum", "Statistic is Max", "Stat = MAXIMUM"] {
        assert_eq!(times(line).statistic, StatisticType::Maximum, "{line}");
    }
}

#[test]
fn an_option_keyword_is_known_by_how_it_begins() {
    let plain = read("TITLE", "").options;
    let net = read(
        "OPTIONS",
        "Specific Grav 0.9\nDemand Mult 2\nMinimum Press 3\nRequired Press 30\n\
         Pressure Exp 0.7\nEmitter Exp 0.6\nBackflow Allow No\nUnbal Cont 10\nTrial 77",
    );
    let exponent = net.nodes.iter().find_map(|n| match &n.kind {
        NodeKind::Junction(j) => Some(j.emitter_exp),
        _ => None,
    });
    assert_eq!(exponent, Some(0.6));
    let o = net.options;
    assert_eq!(o.specific_gravity, 0.9);
    assert_eq!(o.demand_multiplier, 2.0);
    assert!(o.pda_min_pressure > plain.pda_min_pressure);
    assert!(o.pda_required_pressure > o.pda_min_pressure);
    assert_eq!(o.pda_pressure_exponent, 0.7);
    assert!(!o.emitter_backflow);
    assert_eq!((o.extra_iter, o.max_iter), (10, 77));
    // Pressure units are not an exponent, and a lone word sets nothing.
    let o = read("OPTIONS", "Pressure Meters\nDemand\nSpecific\nBackflow").options;
    assert_eq!(o.pda_pressure_exponent, plain.pda_pressure_exponent);
    assert_eq!(o.demand_multiplier, plain.demand_multiplier);
    let o = read("OPTIONS", "Pressure Meters 5\nBackflow Shown No").options;
    assert_eq!(o.pda_pressure_exponent, plain.pda_pressure_exponent);
    assert!(o.emitter_backflow, "not a keyword");
    refused("OPTIONS", "Specific Grav banana");
}

#[test]
fn an_unbalanced_count_is_the_whole_number_it_begins_with() {
    for (count, extra) in [
        ("", 0),
        ("10", 10),
        ("10.5", 10),
        ("+7", 7),
        ("-5", -5),
        ("-5.9", -5),
        ("inf", 0),
        ("nan", 0),
        ("banana", 0),
        ("99999999999", i32::MAX),
    ] {
        let net = read("OPTIONS", &format!("Unbalanced Continue {count}"));
        assert_eq!(net.options.extra_iter, extra, "{count:?}");
    }
}

#[test]
fn a_plain_number_of_hours_may_be_negative_in_times() {
    assert_eq!(read("TIMES", "Duration -1").options.duration, -3600.0);
    refused("TIMES", "Duration -1 HOURS");
    refused("TIMES", "Duration -1:30");
}

// ── Quotes ───────────────────────────────────────────────────────────────────

#[test]
fn quoted_pump_values_open() {
    for (line, speed) in [
        ("U9 R1 J1 HEAD \"PC1\"", 1.0),
        ("U9 R1 J1 HEAD PC1 SPEED \"1.2\"", 1.2),
        (
            "\"U9\" \"R1\" \"J1\" \"HEAD\" \"PC1\" \"SPEED\" \"1.2\"",
            1.2,
        ),
    ] {
        let net = read("PUMPS", line);
        assert_eq!(link(&net, "U9").initial_setting, Some(speed), "{line}");
        let curve = net.links.iter().find_map(|l| match &l.kind {
            LinkKind::Pump(p) if l.base.id == "U9" => p.head_curve.clone(),
            _ => None,
        });
        assert_eq!(curve.as_deref(), Some("PC1"), "{line}");
    }
}

/// The model as saved. Tolerant, so a node may stand unconnected.
fn saved(section: &str, line: &str) -> String {
    let shared = "[PATTERNS]\nPAT 1 1\n[CURVES]\nVC 0 1\nVC 100 9";
    let text = model(&format!("{shared}\n[{section}]\n{line}"));
    let (net, _) = super::parse_tolerant(text.as_bytes())
        .unwrap_or_else(|e| panic!("[{section}] {line} must open: {e}"));
    String::from_utf8(super::write_inp(&net)).unwrap()
}

#[test]
fn a_quoted_field_reads_as_the_same_field_unquoted() {
    for (section, line) in [
        ("JUNCTIONS", "J9 1 2 PAT"),
        ("RESERVOIRS", "R9 1 PAT"),
        ("TANKS", "T9 0 5 0 20 50 0 VC YES"),
        ("PIPES", "P9 J1 J2 100 300 100 0 Closed"),
        ("PIPES", "P9 J1 J2 100 300 100 CV"),
        ("VALVES", "V9 J2 J3 300 GPV GC 1"),
        ("VALVES", "V9 J2 J3 300 PCV 50 1 VC"),
        ("DEMANDS", "J1 3 PAT"),
        ("EMITTERS", "J1 3"),
        ("QUALITY", "J1 3"),
        ("QUALITY", "J1 J3 3"),
        ("MIXING", "T1 2COMP 0.5"),
        ("SOURCES", "J1 MASS 3 PAT"),
        ("LEAKAGE", "P1 3 4"),
        ("PATTERNS", "Z 1 2"),
        ("CURVES", "Z 1 2"),
        ("ENERGY", "Pump PU1 Effic VC"),
        ("ENERGY", "Pump PU1 Pattern PAT"),
        ("ENERGY", "Global Pattern PAT"),
        ("REACTIONS", "Global Bulk 3"),
        ("REACTIONS", "Bulk P1 3"),
        ("REACTIONS", "Tank T1 3"),
        ("OPTIONS", "Pattern PAT"),
        ("OPTIONS", "Quality Trace J1"),
        ("OPTIONS", "Emitter Exponent 0.7"),
        ("COORDINATES", "J1 3 4"),
        ("VERTICES", "P1 3 4"),
        ("TAGS", "NODE J1 zone"),
        ("TAGS", "LINK P1 zone"),
        ("REPORT", "Nodes J1 J2"),
        ("REPORT", "Links P1 P2"),
    ] {
        let plain = saved(section, line);
        assert_ne!(plain, saved("TITLE", ""), "[{section}] {line} says nothing");
        let quoted = format!("\"{}\"", line.replace(' ', "\" \""));
        assert_eq!(saved(section, &quoted), plain, "[{section}] {quoted}");
    }
}

#[test]
fn an_id_is_found_however_either_side_quotes_it() {
    for (defined, used) in [
        ("\"K1\"", "K1"),
        ("K1", "\"K1\""),
        ("\"K1\"", "\"K1\""),
        ("\"K 1\"", "\"K 1\""),
    ] {
        let net = read(
            "PIPES",
            &format!(
                "{defined} J1 J2 10 300 100 0 Open\n[STATUS]\n{used} CLOSED\n\
                 [CONTROLS]\nLINK {used} OPEN AT TIME 5\n\
                 [RULES]\nRULE 1\nIF LINK {used} FLOW > 1\nTHEN LINK {used} STATUS IS OPEN"
            ),
        );
        let index = net.controls[0].link;
        let base = &net.links[index - 1].base;
        assert_eq!(base.id.trim_matches('"'), defined.trim_matches('"'));
        assert_eq!(base.initial_status, LinkStatus::Closed, "{defined} {used}");
        assert_eq!(net.rules[0].then_actions[0].link, index);
    }
    refused(
        "PIPES",
        "K1 J1 J2 10 300 100 0 Open\n\"K1\" J1 J2 10 300 100 0 Open",
    );
}

#[test]
fn text_that_needs_its_quotes_survives_a_save() {
    let first = saved(
        "JUNCTIONS",
        "\"J 9\" 1 2 \"my pat\"\n\"[x\" 1 0\n[PATTERNS]\n\"my pat\" 1 2\n\
         [PIPES]\n\"P 9\" J1 \"J 9\" 10 300 100 0 Open\n\
         [COORDINATES]\n\"J 9\" 3 4\n[TAGS]\nNODE \"J 9\" \"north zone\"\n\
         [REPORT]\nNodes \"J 9\"",
    );
    for text in [
        "\"J 9\"",
        "\"[x\"",
        "\"my pat\"",
        "\"P 9\"",
        "\"north zone\"",
    ] {
        assert!(first.contains(text), "{text} is missing from:\n{first}");
    }
    let (net, _) = super::parse_tolerant(first.as_bytes()).unwrap();
    let again = String::from_utf8(super::write_inp(&net)).unwrap();
    assert_eq!(again, first);
}

#[test]
fn an_empty_field_keeps_its_quotes_and_an_unclosed_one_runs_to_the_end() {
    let empty = saved("TAGS", "NODE J1 \"\"");
    assert!(empty.contains("\"\""), "{empty}");
    let closed = saved("TAGS", "NODE J1 \"north zone\"");
    assert_eq!(saved("TAGS", "NODE J1 \"north zone"), closed);
}

/// A range compares the ID itself. Kept, the quote of `"K 1"` would sort it
/// before every letter and hide the number `"7 a"` begins with.
#[test]
fn a_status_range_ignores_the_quotes_of_an_id() {
    let pipes = "\"K 1\" J1 J2 10 300 100 0 Open\n\"7 a\" J1 J2 10 300 100 0 Open";
    let net = read("PIPES", &format!("{pipes}\n[STATUS]\nK L CLOSED"));
    assert_eq!(link(&net, "\"K 1\"").initial_status, LinkStatus::Closed);
    let net = read("PIPES", &format!("{pipes}\n[STATUS]\n5 8 CLOSED"));
    assert_eq!(link(&net, "\"7 a\"").initial_status, LinkStatus::Closed);
    assert_eq!(link(&net, "\"K 1\"").initial_status, LinkStatus::Open);
}

#[test]
fn a_quality_range_ignores_the_quotes_of_an_id() {
    let line = "\"K 1\" 1 2\n[PIPES]\nP9 J1 \"K 1\" 10 300 100 0 Open\n[QUALITY]\nK L 3";
    let net = read("JUNCTIONS", line);
    let node = net.nodes.iter().find(|n| n.base.id == "\"K 1\"").unwrap();
    assert!(node.base.initial_quality > 0.0);
}

#[test]
fn a_disabled_rule_stays_disabled_through_a_save() {
    let act = "THEN PIPE P1 STATUS IS OPEN";
    for body in [
        format!("{act}\nDISABLED"),
        format!("{act}\nPRIORITY 3\nDISABLED"),
        act.to_string(),
    ] {
        let mut first = read("RULES", &format!("RULE 1\nIF TANK T1 LEVEL > 5\n{body}"));
        for with_action in [true, false] {
            if !with_action {
                // Not a rule a file can state, but one an edit can leave.
                first.rules[0].then_actions.clear();
            }
            let text = super::write_inp(&first);
            // A zero priority is stated only where DISABLED needs it.
            let stated = !with_action && body == format!("{act}\nDISABLED");
            assert_eq!(
                String::from_utf8_lossy(&text).contains("PRIORITY 0"),
                stated,
                "{body}"
            );
            let again = parse(&text).unwrap();
            assert_eq!(again.rules[0].enabled, body == act, "{body}");
            assert_eq!(again.rules[0].priority, first.rules[0].priority, "{body}");
        }
    }
}

#[test]
fn an_active_action_survives_a_save() {
    let rule = "RULE 1\nIF TANK T1 LEVEL > 5\nTHEN VALVE V1 STATUS IS ACTIVE\nPRIORITY 5";
    let first = read("RULES", rule);
    let again = parse(&super::write_inp(&first)).unwrap();
    let value = &again.rules[0].then_actions[0].value;
    assert!(matches!(value, ActionValue::Status(LinkStatus::Active)));
}
