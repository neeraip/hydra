//! What a saved EPANET file gives back, value by value (model spec §4.3).
//!
//! The writer's own tests check structure with tolerances wide enough to
//! have accepted a writer that rounded every number to four decimals. These
//! compare **every** number the model holds, over every fixture and every
//! benchmark network, in the file's own units and with the units switched.

use std::path::{Path, PathBuf};

use hydra_engine_wds::{FlowUnits, Network, NodeKind};
use hydra_interop_epanet::{parse, write_inp};

/// How far a stored value may move when its clean spelling is chosen over
/// its exact one, in units in the last place (spec §4.3).
const SNAP_ULPS: u64 = 4;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every model in `tests/fixtures/wds` and `tests/benchmarks/wds`.
fn models() -> Vec<(String, Network)> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for (dir, at_least) in [("tests/fixtures/wds", 90), ("tests/benchmarks/wds", 11)] {
        let found: Vec<PathBuf> = std::fs::read_dir(workspace_root().join(dir))
            .expect("model directory")
            .map(|e| e.expect("directory entry").path())
            .filter(|p| p.extension().is_some_and(|x| x == "inp"))
            .collect();
        assert!(
            found.len() >= at_least,
            "{dir}: expected at least {at_least} models, found {}",
            found.len()
        );
        paths.extend(found);
    }
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let bytes = std::fs::read(&p).expect("read model");
            let net = parse(&bytes).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            (name, net)
        })
        .collect()
}

/// Distance between two doubles in units in the last place.
fn ulps(a: f64, b: f64) -> u64 {
    if a == b {
        return 0;
    }
    if a.is_nan() || b.is_nan() || a.is_sign_negative() != b.is_sign_negative() {
        return u64::MAX;
    }
    a.to_bits().abs_diff(b.to_bits())
}

/// The parts of a `Debug` rendering, split so each number stands alone.
fn tokens(text: &str) -> Vec<&str> {
    text.split([' ', ',', '(', ')', '[', ']', '{', '}', ':', '\n'])
        .filter(|t| !t.is_empty())
        .collect()
}

/// Compare two values through their `Debug` form, which prints every field
/// there is and prints a double exactly. A field added to the model later is
/// compared without anyone remembering to add it here.
fn compare<T: std::fmt::Debug>(
    what: &str,
    before: &T,
    after: &T,
    allowed: u64,
    failures: &mut Vec<String>,
) {
    let (a, b) = (format!("{before:?}"), format!("{after:?}"));
    if a == b {
        return;
    }
    let (ta, tb) = (tokens(&a), tokens(&b));
    if ta.len() != tb.len() {
        failures.push(format!("{what}: shape changed\n  {a}\n  {b}"));
        return;
    }
    let mut field = "";
    for (x, y) in ta.iter().zip(&tb) {
        if x == y {
            if x.starts_with(|c: char| c.is_ascii_lowercase()) {
                field = x;
            }
            continue;
        }
        let within = match (x.parse::<f64>(), y.parse::<f64>()) {
            (Ok(p), Ok(q)) => ulps(p, q) <= allowed,
            _ => false,
        };
        if !within {
            failures.push(format!("{what}: {field} {x} became {y}"));
        }
    }
}

/// Compare two lists item by item, naming each by its position and id.
fn compare_all<T: std::fmt::Debug>(
    what: &str,
    before: &[T],
    after: &[T],
    id: impl Fn(&T) -> &str,
    allowed: u64,
    failures: &mut Vec<String>,
) {
    if before.len() != after.len() {
        failures.push(format!("{} {what} became {}", before.len(), after.len()));
        return;
    }
    for (i, (a, b)) in before.iter().zip(after).enumerate() {
        compare(
            &format!("{what} {} ({})", i + 1, id(a)),
            a,
            b,
            allowed,
            failures,
        );
    }
}

/// A lone zero demand with no pattern reads back as no demand (spec §4.3).
/// The two describe the same junction, so compare them as the same.
fn without_empty_demands(net: &Network) -> Network {
    let mut net = net.clone();
    for node in &mut net.nodes {
        if let NodeKind::Junction(j) = &mut node.kind {
            if let [d] = j.demands.as_slice() {
                if d.base_demand == 0.0 && d.pattern.is_none() {
                    j.demands.clear();
                }
            }
        }
    }
    net
}

fn compare_networks(before: &Network, after: &Network, allowed: u64) -> Vec<String> {
    let mut f = Vec::new();
    compare("title", &before.title, &after.title, 0, &mut f);
    compare("options", &before.options, &after.options, allowed, &mut f);
    // Pattern multipliers are never converted, so they get no allowance.
    let (a, b) = (&before.patterns, &after.patterns);
    compare_all("pattern", a, b, |p| &p.id, 0, &mut f);
    let (a, b) = (&before.nodes, &after.nodes);
    compare_all("node", a, b, |n| &n.base.id, allowed, &mut f);
    let (a, b) = (&before.links, &after.links);
    compare_all("link", a, b, |l| &l.base.id, allowed, &mut f);
    let (a, b) = (&before.curves, &after.curves);
    compare_all("curve", a, b, |c| &c.id, allowed, &mut f);
    let (a, b) = (&before.controls, &after.controls);
    compare_all("control", a, b, |_| "", allowed, &mut f);
    let (a, b) = (&before.rules, &after.rules);
    compare_all("rule", a, b, |_| "", allowed, &mut f);
    // Maps have no order to print in, and their numbers are never converted.
    for (what, same) in [
        ("coordinates", before.coordinates == after.coordinates),
        ("vertices", before.vertices == after.vertices),
        ("node tags", before.node_tags == after.node_tags),
        ("link tags", before.link_tags == after.link_tags),
        ("report options", before.report == after.report),
    ] {
        if !same {
            f.push(format!("{what} changed"));
        }
    }
    f
}

/// Write, read, compare every value, and write again.
fn check(name: &str, net: &Network, allowed: u64, failures: &mut Vec<String>) {
    let written = write_inp(net);
    let reread = match parse(&written) {
        Ok(n) => n,
        Err(e) => {
            failures.push(format!("{name}: written file does not read: {e:?}"));
            return;
        }
    };
    let found = compare_networks(&without_empty_demands(net), &reread, allowed);
    if let Some(first) = found.first() {
        failures.push(format!(
            "{name}: {} differences, first: {first}",
            found.len()
        ));
    }
    let again = write_inp(&reread);
    if written != again {
        let (a, b) = (
            String::from_utf8_lossy(&written),
            String::from_utf8_lossy(&again),
        );
        let line = a.lines().zip(b.lines()).find(|(x, y)| x != y);
        failures.push(format!("{name}: second write differs, first: {line:?}"));
    }
}

fn assert_none(failures: &[String]) {
    assert!(
        failures.is_empty(),
        "{} failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// A file's own numbers come back bit for bit.
///
/// One file is allowed the snapping distance. `bwsn2.inp` was itself written
/// by a tool that left conversion noise in it (`62.503856999999996`), and the
/// rule is to write such a number clean (`62.503857`).
#[test]
fn every_model_reads_back_exactly_in_its_own_units() {
    let mut failures = Vec::new();
    for (name, net) in models() {
        let allowed = if name == "bwsn2.inp" { SNAP_ULPS } else { 0 };
        check(&name, &net, allowed, &mut failures);
    }
    assert_none(&failures);
}

/// Switching units leaves stored values no one would have typed, so this is
/// the hard case: each value must survive to within the snapping allowance,
/// and the second write must match the first byte for byte.
#[test]
fn every_model_reads_back_with_its_units_switched() {
    let mut failures = Vec::new();
    for (name, mut net) in models() {
        net.options.flow_units = match net.options.flow_units {
            FlowUnits::Cfs | FlowUnits::Gpm | FlowUnits::Mgd | FlowUnits::Imgd | FlowUnits::Afd => {
                FlowUnits::Lps
            }
            _ => FlowUnits::Gpm,
        };
        check(&name, &net, SNAP_ULPS, &mut failures);
    }
    assert_none(&failures);
}
