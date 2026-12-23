//! §14.13.2: a model survives export and re-import.
//!
//! Two bodies of models, asked two different questions.
//!
//! The fixtures in `tests/fixtures/uds` are compared **whole**: every
//! field the model holds, in US and SI units, before and after the §14.7
//! pass. The comparison is over the model's own `Debug` output, so a
//! field added to the model tomorrow is compared without anyone
//! remembering to list it here. What it cannot do is notice a field no
//! fixture sets, so a new input field needs a fixture setting it to
//! something other than its default.
//!
//! Whatever real files the caller has to hand are compared by population
//! and idempotence, which is where a section nobody thought about turns
//! up. They come from a directory named by `HYDRA_UDS_CORPUS`, and that
//! test is inert without it: the repository vendors no models.

use std::path::PathBuf;

use hydra_engine_uds::model::validate::{ValidationDiagnostic, ValidationKind};
use hydra_engine_uds::model::{
    LinkKind, Network, Offset, ParcelOutlet, ReportSelection, VertexKind, XsectShape,
};
use hydra_interop_swmm::inp_writer::write_inp;
use hydra_interop_swmm::objects::parse_network;
use hydra_interop_swmm::survey::DiagnosticKind;
use hydra_interop_swmm::validate::validate;

fn corpus() -> Vec<PathBuf> {
    let Ok(dir) = std::env::var("HYDRA_UDS_CORPUS") else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("inp")))
        .collect();
    out.sort();
    out
}

#[test]
fn every_corpus_model_survives_export_and_re_import() {
    let models = corpus();
    if models.is_empty() {
        return;
    }
    let mut failures = Vec::new();
    for path in &models {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let (a, da) = parse_network(&text);
        // A model this engine already refuses is not this test's
        // business: export is defined on models that imported.
        if da.iter().any(|d| d.kind.is_error()) {
            continue;
        }
        let written = match write_inp(&a) {
            Ok(w) => w,
            Err(e) => {
                failures.push(format!("{name}: export refused: {e}"));
                continue;
            }
        };
        let (b, db) = parse_network(&written);
        let errors: Vec<_> = db.iter().filter(|d| d.kind.is_error()).collect();
        if !errors.is_empty() {
            failures.push(format!("{name}: re-import failed: {errors:?}"));
            continue;
        }
        // Counts first: a section the writer forgets shows up here as a
        // population that shrank, and says which one without a diff of
        // two whole models.
        for (what, x, y) in [
            ("vertices", a.vertices.len(), b.vertices.len()),
            ("links", a.links.len(), b.links.len()),
            ("parcels", a.parcels.len(), b.parcels.len()),
            ("curves", a.curves.len(), b.curves.len()),
            ("series", a.timeseries.len(), b.timeseries.len()),
            ("patterns", a.patterns.len(), b.patterns.len()),
            ("gages", a.gages.len(), b.gages.len()),
            ("constituents", a.constituents.len(), b.constituents.len()),
            ("land uses", a.land_uses.len(), b.land_uses.len()),
            ("transects", a.transects.len(), b.transects.len()),
            ("streets", a.streets.len(), b.streets.len()),
            ("aquifers", a.aquifers.len(), b.aquifers.len()),
            ("snowpacks", a.snowpacks.len(), b.snowpacks.len()),
            (
                "control measures",
                a.lid_controls.len(),
                b.lid_controls.len(),
            ),
            ("inflows", a.inflows.len(), b.inflows.len()),
            ("sanitary inflows", a.dry_weather.len(), b.dry_weather.len()),
            ("sewer inflows", a.rdii.len(), b.rdii.len()),
            ("treatments", a.treatments.len(), b.treatments.len()),
        ] {
            if x != y {
                failures.push(format!("{name}: {what} {x} -> {y}"));
            }
        }
        // Then idempotence, which catches an ordering that is stable in
        // the model and not in the file.
        if let Ok(again) = write_inp(&b) {
            if again != written {
                failures.push(format!("{name}: second export differs"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} models did not survive:\n{}",
        failures.len(),
        models.len(),
        failures.join("\n")
    );
}

// ── The whole model, over the fixtures ──────────────────────────────────

/// Every fixture model, by name.
fn fixtures() -> Vec<(String, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/uds");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("fixtures dir")
        .map(|e| e.expect("fixture entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "inp"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no fixtures found");
    paths
        .into_iter()
        .map(|p| {
            let name = p.file_name().expect("name").to_string_lossy().into_owned();
            (name, std::fs::read_to_string(&p).expect("read fixture"))
        })
        .collect()
}

/// The same file text declaring another flow unit, which re-reads every
/// number in that unit system. The model it describes is a different one;
/// it has to survive a save all the same.
fn in_flow_units(name: &str, text: &str, units: &str) -> String {
    let mut found = false;
    let out: Vec<String> = text
        .lines()
        .map(|l| {
            if l.split_whitespace().next() == Some("FLOW_UNITS") {
                found = true;
                format!("FLOW_UNITS {units}")
            } else {
                l.to_string()
            }
        })
        .collect();
    assert!(found, "{name}: a fixture must declare FLOW_UNITS");
    out.join("\n") + "\n"
}

/// **Exemption 1, §14.13.5: objects come back grouped by kind.** Each
/// kind has one section, so nodes and links that a file interleaved
/// re-import in the writer's order. This applies that order to the
/// original and renumbers what refers to them, so the comparison still
/// covers every object and every reference. A reference missed here fails
/// the comparison rather than passing it.
fn grouped_by_kind(mut n: Network) -> Network {
    /// Sort by rank, returning old index to new index.
    fn regroup<T: Clone>(items: &mut Vec<T>, rank: impl Fn(&T) -> u8) -> Vec<usize> {
        let mut order: Vec<usize> = (0..items.len()).collect();
        order.sort_by_key(|&i| rank(&items[i]));
        let mut to = vec![0; items.len()];
        for (new, &old) in order.iter().enumerate() {
            to[old] = new;
        }
        *items = order.iter().map(|&i| items[i].clone()).collect();
        to
    }
    let v = regroup(&mut n.vertices, |x| match x.kind {
        VertexKind::Junction { .. } => 0,
        VertexKind::Outfall { .. } => 1,
        VertexKind::Storage { .. } => 2,
        VertexKind::Divider { .. } => 3,
    });
    let l = regroup(&mut n.links, |x| match x.kind {
        LinkKind::Channel { .. } => 0,
        LinkKind::Pump { .. } => 1,
        LinkKind::Orifice { .. } => 2,
        LinkKind::Weir { .. } => 3,
        LinkKind::Outlet { .. } => 4,
    });
    let outlet = |o: &mut ParcelOutlet| {
        if let ParcelOutlet::Vertex(i) = o {
            *i = v[*i];
        }
    };
    let listed = |s: &mut ReportSelection, to: &[usize]| {
        if let ReportSelection::Ids(ids) = s {
            ids.iter_mut().for_each(|i| *i = to[*i]);
        }
    };
    for x in &mut n.links {
        x.from = v[x.from];
        x.to = v[x.to];
    }
    for x in &mut n.vertices {
        if let VertexKind::Divider {
            diverted_link: Some(i),
            ..
        } = &mut x.kind
        {
            *i = l[*i];
        }
    }
    for p in &mut n.parcels {
        outlet(&mut p.outlet);
        if let Some(g) = &mut p.groundwater {
            g.vertex = v[g.vertex];
        }
    }
    for x in &mut n.lid_usage {
        if let Some(o) = &mut x.drain_to {
            outlet(o);
        }
    }
    n.inflows.iter_mut().for_each(|x| x.vertex = v[x.vertex]);
    n.dry_weather
        .iter_mut()
        .for_each(|x| x.vertex = v[x.vertex]);
    n.rdii.iter_mut().for_each(|x| x.vertex = v[x.vertex]);
    n.treatments.iter_mut().for_each(|x| x.vertex = v[x.vertex]);
    for x in &mut n.inlet_usage {
        x.capture_vertex = v[x.capture_vertex];
        x.link = l[x.link];
    }
    listed(&mut n.report.vertices, &v);
    listed(&mut n.report.links, &l);
    n
}

/// Where two models first differ, or nothing.
///
/// `Debug` prints a float in its shortest exact form, so two models that
/// print alike are alike to the bit.
fn first_difference(a: &Network, b: &Network) -> Option<String> {
    let (a, b) = (format!("{a:#?}"), format!("{b:#?}"));
    if a == b {
        return None;
    }
    let (la, lb): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let at = la
        .iter()
        .zip(&lb)
        .position(|(x, y)| x != y)
        .unwrap_or(la.len().min(lb.len()));
    // The enclosing fields, outermost first, so the difference is named
    // rather than only quoted.
    let mut path = Vec::new();
    let mut depth = la
        .get(at)
        .map_or(usize::MAX, |l| l.len() - l.trim_start().len());
    for line in la[..at.min(la.len())].iter().rev() {
        let indent = line.len() - line.trim_start().len();
        if indent < depth {
            path.push(line.trim().trim_end_matches(['{', '[', '(', ' ']));
            depth = indent;
        }
    }
    path.reverse();
    Some(format!(
        "{}\n    before: {}\n    after:  {}",
        path.join(" / "),
        la.get(at).map_or("(nothing)", |l| l.trim()),
        lb.get(at).map_or("(nothing)", |l| l.trim()),
    ))
}

/// Whether a finding reports a rewrite of the model (§14.7's mutations)
/// rather than an advisory about it.
fn is_mutation(kind: &ValidationKind) -> bool {
    matches!(
        kind,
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
    )
}

/// **Exemption 2, §14.13.2: advisories survive export.** A file asking for
/// a reduced routing form is told it gets dynamic wave, and export writes
/// the request back as it was made, so the reload says the same thing
/// again. Every other diagnostic on a reload is a defect of the writer.
fn is_routing_advisory(kind: &DiagnosticKind) -> bool {
    matches!(
        kind,
        DiagnosticKind::SubstitutedOption {
            keyword: "FLOW_ROUTING",
            ..
        }
    )
}

/// **Exemption 3, §14.13.1: a reversed channel is written as its author
/// drew it.** Export undoes that one rewrite on purpose, so a reload
/// reverses the channel again and says so. Only a channel the saved model
/// already held reversed is allowed this.
fn is_undone_reversal(f: &ValidationDiagnostic, saved: &Network) -> bool {
    f.kind == ValidationKind::ChannelReversed
        && saved.links.iter().any(|l| {
            l.id == f.element && matches!(l.kind, LinkKind::Channel { reversed: true, .. })
        })
}

/// **Exemption 4, §14.13.2's open defect: the fill of a sediment-filled
/// conduit.**
/// Validation raises both offsets of a filled circular conduit by the fill
/// depth and the model keeps no mark that it has, so saving a validated
/// model and validating it again raises them twice. The writer cannot tell
/// the two apart, and taking the fill off would lower the offsets of a
/// model that was never validated. This puts the second raise into the
/// expectation, so an offset that moves by anything else still fails.
fn has_filled_conduit(n: &Network) -> bool {
    n.links.iter().any(|l| {
        l.cross_section
            .as_ref()
            .is_some_and(|x| x.shape == XsectShape::FilledCircular)
    })
}

/// The other half of exemption 4: what a second validation makes of it.
fn with_fill_raised_again(mut n: Network) -> Network {
    let len = if n.options.flow_units.is_us() {
        0.3048
    } else {
        1.0
    };
    for l in &mut n.links {
        let fill = match &l.cross_section {
            Some(x) if x.shape == XsectShape::FilledCircular => x.geom_user[1] * len,
            _ => continue,
        };
        if let LinkKind::Channel {
            offset1: Offset::Depth(a),
            offset2: Offset::Depth(b),
            ..
        } = &mut l.kind
        {
            *a += fill;
            *b += fill;
        }
    }
    n
}

/// What a save and a reload did to `model`, or nothing.
fn save_and_reload(model: &Network, validated: bool) -> Option<String> {
    let written = match write_inp(model) {
        Ok(w) => w,
        Err(e) => return Some(format!("export refused: {e}")),
    };
    let (mut back, diags) = parse_network(&written);
    let noisy: Vec<_> = diags
        .iter()
        .filter(|d| !is_routing_advisory(&d.kind))
        .map(|d| (written.lines().nth(d.line.saturating_sub(1)), &d.kind))
        .collect();
    if !noisy.is_empty() {
        return Some(format!("re-import complained: {noisy:?}"));
    }
    if validated {
        let again: Vec<_> = validate(&mut back)
            .into_iter()
            .filter(|f| is_mutation(&f.kind) && !is_undone_reversal(f, model))
            .collect();
        if !again.is_empty() {
            return Some(format!("re-import rewrote the model again: {again:?}"));
        }
    }
    let mut before = grouped_by_kind(model.clone());
    let mut expected = written;
    if validated && has_filled_conduit(model) {
        before = with_fill_raised_again(before);
        expected = match write_inp(&before) {
            Ok(w) => w,
            Err(e) => return Some(format!("export refused: {e}")),
        };
    }
    if let Some(d) = first_difference(&before, &back) {
        return Some(d);
    }
    match write_inp(&back) {
        Ok(again) if again == expected => None,
        Ok(_) => Some("the second export differs from the first".into()),
        Err(e) => Some(format!("second export refused: {e}")),
    }
}

#[test]
fn every_fixture_survives_export_and_re_import_whole() {
    let mut failures = Vec::new();
    for (name, text) in fixtures() {
        // The file as written, then the same numbers read in a US and an
        // SI unit system, each away from its default flow unit so the
        // flow factor is never one.
        let variants = [
            ("as written", text.clone()),
            ("US", in_flow_units(&name, &text, "GPM")),
            ("SI", in_flow_units(&name, &text, "LPS")),
        ];
        for (units, text) in variants {
            let (mut model, diags) = parse_network(&text);
            let errors: Vec<_> = diags.iter().filter(|d| d.kind.is_error()).collect();
            assert!(errors.is_empty(), "{name} ({units}) refused: {errors:?}");
            if let Some(d) = save_and_reload(&model, false) {
                failures.push(format!("{name} ({units}, as parsed): {d}"));
            }
            validate(&mut model);
            if let Some(d) = save_and_reload(&model, true) {
                failures.push(format!("{name} ({units}, validated): {d}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} saves lost something:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// A fixture sets one word of a choice, so a writer that spelled another
/// one wrongly would pass over it. These are the choices whose words the
/// writer states itself, one save per word.
#[test]
fn every_word_of_a_choice_survives_export_and_re_import() {
    let choices: [(&str, &str, &[&str]); 4] = [
        (
            "hydraulic_options.inp",
            "NORMAL_FLOW_LIMITED  FROUDE",
            &[
                "NORMAL_FLOW_LIMITED SLOPE",
                "NORMAL_FLOW_LIMITED BOTH",
                "NORMAL_FLOW_LIMITED NONE",
            ],
        ),
        (
            "hydraulic_options.inp",
            "FORCE_MAIN_EQUATION  D-W",
            &["FORCE_MAIN_EQUATION H-W"],
        ),
        (
            "infiltration_overrides.inp",
            "INFILTRATION  CURVE_NUMBER",
            &[
                "INFILTRATION HORTON",
                "INFILTRATION MODIFIED_HORTON",
                "INFILTRATION GREEN_AMPT",
                "INFILTRATION MODIFIED_GREEN_AMPT",
            ],
        ),
        // The one name in the overland sections no fixture sets: a flow
        // read from a series, whose name holds a space here.
        (
            "surface_mesh.inp",
            "SPECIFIED_FLOW  0.17   ",
            &["TS_FLOW \"Tide 1\""],
        ),
    ];
    let fixtures = fixtures();
    for (name, line, words) in choices {
        let (_, text) = fixtures.iter().find(|(n, _)| n == name).expect(name);
        // The parcel that takes the selected relation names it here, so
        // its numbers keep their meaning whatever the option selects.
        let text = text.replace("S1  83.7  0.5   6.3", "S1  83.7  0.5  6.3  CURVE_NUMBER");
        assert_eq!(text.matches(line).count(), 1, "{name}: {line}");
        for word in words {
            let (model, diags) = parse_network(&text.replace(line, word));
            assert!(diags.is_empty(), "{name}, {word}: {diags:?}");
            assert_eq!(save_and_reload(&model, false), None, "{name}, {word}");
        }
    }
}
