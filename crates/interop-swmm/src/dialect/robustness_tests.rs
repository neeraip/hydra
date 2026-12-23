//! The readers over damaged and rearranged text (§14.2): files that reopen
//! sections, files that open with a byte-order mark, and a fixed set of
//! small edits to every fixture. No edit may panic, and none may part an
//! identifier from its object.

use crate::dialect::objects::parse_network;
use crate::dialect::survey::{survey, ObjectKind};
use crate::engine_api::model::{FileTempUnits, Network};
use std::panic::catch_unwind;

const BOM: &str = "\u{feff}";

fn fixtures(dir: &str, extension: &str) -> Vec<(String, String)> {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/uds")
        .join(dir);
    let mut files: Vec<_> = std::fs::read_dir(root)
        .expect("fixture directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == extension))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read_to_string(&p).expect("fixture readable"))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no fixtures under {dir}");
    files
}

/// Every registered vertex and link index names the object of that
/// identifier, and there is no object the registry does not know.
fn assert_ids_name_their_objects(input: &str, net: &Network) {
    let s = survey(input);
    let check = |kind: ObjectKind, held: Vec<&str>| {
        assert_eq!(s.count(kind), held.len(), "{kind:?} count");
        for (i, id) in held.iter().enumerate() {
            assert_eq!(Some(&i), s.resolve(kind, id), "{kind:?} {id}");
        }
    };
    check(ObjectKind::Vertex, vertex_ids(net));
    check(ObjectKind::Link, link_ids(net));
}

fn assert_accepted(input: &str) -> Network {
    let (net, diags) = parse_network(input);
    let errors: Vec<_> = diags.iter().filter(|d| d.kind.is_error()).collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert_ids_name_their_objects(input, &net);
    net
}

fn vertex_ids(net: &Network) -> Vec<&str> {
    net.vertices.iter().map(|v| v.id.as_str()).collect()
}

fn link_ids(net: &Network) -> Vec<&str> {
    net.links.iter().map(|l| l.id.as_str()).collect()
}

const SPLIT: &str = "\
[JUNCTIONS]
J1  10  4
[STORAGE]
S1  8  10  1  FUNCTIONAL  20  1.5  100
[JUNCTIONS]
J2  9  5
[OUTFALLS]
O1  5  FREE
[CONDUITS]
C1  J1  J2  100  0.013  0  0
[WEIRS]
W1  S1  O1  TRANSVERSE  1  3.33
[CONDUITS]
C2  J2  S1  200  0.013  0  0
[XSECTIONS]
C1  CIRCULAR  1  0  0  0
[LOSSES]
C2  0.1  0.2  0.3
[XSECTIONS]
W1  RECT_OPEN  2  4  0  0
C2  CIRCULAR  2  0  0  0
[INFLOWS]
J2  FLOW  \"\"  FLOW  1  1  0.1
S1  FLOW  \"\"  FLOW  1  1  0.2
";

const JOINED: &str = "\
[JUNCTIONS]
J1  10  4
J2  9  5
[STORAGE]
S1  8  10  1  FUNCTIONAL  20  1.5  100
[OUTFALLS]
O1  5  FREE
[CONDUITS]
C1  J1  J2  100  0.013  0  0
C2  J2  S1  200  0.013  0  0
[WEIRS]
W1  S1  O1  TRANSVERSE  1  3.33
[XSECTIONS]
C1  CIRCULAR  1  0  0  0
W1  RECT_OPEN  2  4  0  0
C2  CIRCULAR  2  0  0  0
[LOSSES]
C2  0.1  0.2  0.3
[INFLOWS]
J2  FLOW  \"\"  FLOW  1  1  0.1
S1  FLOW  \"\"  FLOW  1  1  0.2
";

#[test]
fn a_file_that_reopens_sections_is_the_model_that_states_them_whole() {
    let split = assert_accepted(SPLIT);
    let joined = assert_accepted(JOINED);
    assert_eq!(vertex_ids(&joined), ["J1", "J2", "S1", "O1"]);
    assert_eq!(link_ids(&joined), ["C1", "C2", "W1"]);
    let ends = |net: &Network, id: &str| {
        let l = net.links.iter().find(|l| l.id == id).unwrap();
        [l.from, l.to].map(|v| net.vertices[v].id.clone())
    };
    assert_eq!(ends(&split, "C1"), ["J1", "J2"]);
    assert_eq!(ends(&split, "C2"), ["J2", "S1"]);
    assert_eq!(ends(&split, "W1"), ["S1", "O1"]);
    assert_eq!(split.vertices, joined.vertices);
    assert_eq!(split.links, joined.links);
    assert_eq!(split.inflows, joined.inflows);
}

#[test]
fn a_file_that_repeats_no_section_is_numbered_in_file_order() {
    let net = assert_accepted(
        "[STORAGE]\nS1 8 10 1 FUNCTIONAL 20 1.5 100\n\
         [OUTFALLS]\nO1 5 FREE\n\
         [JUNCTIONS]\nJ2 9 5\nJ1 10 4\n\
         [WEIRS]\nW1 S1 O1 TRANSVERSE 1 3.33\n\
         [CONDUITS]\nC2 J2 S1 200 0.013 0 0\nC1 J1 J2 100 0.013 0 0\n\
         [XSECTIONS]\nW1 RECT_OPEN 2 4 0 0\nC1 CIRCULAR 1 0 0 0\nC2 CIRCULAR 1 0 0 0\n",
    );
    assert_eq!(vertex_ids(&net), ["S1", "O1", "J2", "J1"]);
    assert_eq!(link_ids(&net), ["W1", "C2", "C1"]);
}

/// A duplicate is refused, but the parse still finishes: the second line
/// must not take a slot, or every object after it is off by one and a
/// later section reaches the wrong one.
#[test]
fn a_duplicate_object_takes_no_slot() {
    let input = "[JUNCTIONS]\nJ1 10 4\nJ1 11 4\nJ2 9 4\n\
         [CONDUITS]\nC1 J1 J2 100 0.013 0 0\nC1 J1 J2 100 0.013 0 0\nC2 J2 J1 100 0.013 0 0\n\
         [XSECTIONS]\nC2 CIRCULAR 1 0 0 0\n";
    let (net, diags) = parse_network(input);
    assert_eq!(diags.iter().filter(|d| d.kind.is_error()).count(), 2);
    assert_ids_name_their_objects(input, &net);
    assert!(net.links[1].cross_section.is_some());
}

/// The mark hides a header, a comment and the mesh-units declaration in
/// turn: each is what a file may open with.
#[test]
fn a_leading_byte_order_mark_changes_nothing() {
    for plain in [
        SPLIT.to_string(),
        format!("; a comment\n{SPLIT}"),
        format!(";; UNITS: SI\n{SPLIT}[2D_VERTICES]\n0 0 0\n"),
    ] {
        let marked = format!("{BOM}{plain}");
        let (a, da) = parse_network(&plain);
        let (b, db) = parse_network(&marked);
        assert_eq!(da, db);
        assert_eq!(a.vertices, b.vertices);
        assert_eq!(a.links, b.links);
        assert_eq!(format!("{:?}", a.overland), format!("{:?}", b.overland));
        assert_eq!(
            crate::dialect::recognize(plain.as_bytes()),
            crate::dialect::recognize(marked.as_bytes())
        );
        assert!(crate::dialect::recognize(marked.as_bytes()).claims());
    }
    let (si, _) = parse_network(&format!("{BOM};; UNITS: SI\n[2D_VERTICES]\n0 0 0\n"));
    assert!(si.overland.expect("mesh").units_si);
}

/// The section a mark hides may be the only one that says whose file it is.
#[test]
fn the_section_after_a_mark_still_counts_as_evidence() {
    let ours = format!("{BOM}[CONDUITS]\nC1 J1 J2 100 0.01 0 0\n");
    assert_eq!(
        crate::dialect::recognize(ours.as_bytes()),
        hydra_common::Recognition::Definite
    );
}

#[test]
fn only_one_mark_and_only_at_the_start_is_dropped() {
    let twice = format!("{BOM}{BOM}{SPLIT}");
    assert!(!crate::dialect::recognize(twice.as_bytes()).claims());
    assert_eq!(survey(&twice).count(ObjectKind::Vertex), 3, "J1 is lost");
    assert_eq!(parse_network(&twice).0.vertices.len(), 3, "J1 is lost");
    let net = assert_accepted(&format!("[JUNCTIONS]\n{BOM}J1 10 4\n"));
    assert_eq!(vertex_ids(&net), [format!("{BOM}J1")]);
}

/// The external mesh file is a file of its own, so it may carry its own
/// mark, and its units declaration may be the line the mark sits on.
#[test]
fn an_external_mesh_file_may_open_with_a_mark() {
    let read = |inp: &str, mesh: &str| {
        let (net, _) = parse_network(inp);
        crate::dialect::overland::reparse_with_external(inp, mesh, &net.options, &mut Vec::new())
            .expect("a mesh")
    };
    let inp = "[2D_VERTICES]\n0 0 0\n[2D_MESH_FILE]\nFILE m.2dm\n";
    let mesh = ";; UNITS: SI\n[2D_VERTICES]\n1 2 3\n";
    let plain = read(inp, mesh);
    assert!(plain.units_si);
    assert_eq!(plain.verts.len(), 2);
    let marked = read(&format!("{BOM}{inp}"), &format!("{BOM}{mesh}"));
    assert_eq!(format!("{plain:?}"), format!("{marked:?}"));
}

/// S1 is refused for naming a gage the file does not have, so its runoff
/// row names a subcatchment the survey numbered and the model never got.
#[test]
fn a_runoff_row_may_name_a_subcatchment_that_was_refused() {
    let (net, diags) = parse_network(
        "[SUBCATCHMENTS]\nS1 G1 S1 1 25 100 0.5 0\n\
         [2D_VERTICES]\n0 0 0\n1 0 0\n0 1 0\n\
         [2D_TRIANGLES]\n0 1 2 0.03\n\
         [2D_RUNOFF_MAP]\nS1 TRIANGLE 0\n",
    );
    assert!(net.parcels.is_empty());
    assert_eq!(net.overland.expect("mesh").runoff_map.len(), 1);
    let errors: Vec<_> = diags.iter().filter(|d| d.kind.is_error()).collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].line, 2);
}

/// The small edits a hand or a bad transfer makes to one line.
fn damaged(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for i in 0..lines.len() {
        let mut edit = |what: &str, f: &dyn Fn(&mut Vec<String>)| {
            let mut copy: Vec<String> = lines.iter().map(|l| (*l).to_string()).collect();
            f(&mut copy);
            out.push((format!("{what} line {}", i + 1), copy.join("\n")));
        };
        edit("without the last token of", &|l| {
            let cut = l[i].trim_end().rfind([' ', '\t']).unwrap_or(0);
            l[i].truncate(cut);
        });
        edit("halving", &|l| {
            let half = l[i].chars().count() / 2;
            l[i] = l[i].chars().take(half).collect();
        });
        edit("without", &|l| {
            l.remove(i);
        });
        edit("ending after", &|l| l.truncate(i + 1));
        edit("repeating", &|l| l.insert(i, l[i].clone()));
        edit("swapping on from", &|l| {
            let j = (i + 1) % l.len();
            l.swap(i, j);
        });
        edit("rotating to", &|l| l.rotate_left(i));
        edit("reopening the section at the end for", &|l| {
            let header = l[..i].iter().rposition(|h| h.starts_with('['));
            if let Some(header) = header.map(|h| l[h].clone()) {
                let moved = l.remove(i);
                l.extend([header, moved]);
            }
        });
        edit("splicing on from", &|l| {
            let next = l[(i + 1) % l.len()].clone();
            l[i].push(' ');
            l[i].push_str(&next);
        });
        edit("accenting", &|l| l[i] = l[i].replace(['0', 'e', 'E'], "é"));
    }
    out
}

fn assert_none_failed(failures: &[String]) {
    assert!(
        failures.is_empty(),
        "{} edits failed, the first of them: {:#?}",
        failures.len(),
        &failures[..failures.len().min(10)]
    );
}

#[test]
fn no_edit_to_a_model_panics_or_parts_an_id_from_its_object() {
    let mut failures = Vec::new();
    for (name, text) in fixtures("", "inp") {
        for (what, edited) in damaged(&text) {
            let ran = catch_unwind(|| {
                let (net, _) = parse_network(&edited);
                assert_ids_name_their_objects(&edited, &net);
                let _ = crate::dialect::recognize(edited.as_bytes());
            });
            if ran.is_err() {
                failures.push(format!("{name}: {what}"));
            }
        }
    }
    assert_none_failed(&failures);
}

/// Fixed-width records are read by column, so what matters is where a
/// character of more than one byte falls: every column of the opening
/// lines is tried, with the line's length kept and with it grown.
#[test]
fn no_edit_to_a_rain_or_climate_record_panics() {
    let read = |text: &str| {
        let _ = crate::dialect::rain::parse_any_rain_file(text);
        let _ = crate::dialect::rain::parse_archive_file(text);
        for units in [FileTempUnits::Fahrenheit, FileTempUnits::TenthsCelsius] {
            let _ = crate::dialect::climate::parse_any_climate_file(text, true, units);
        }
    };
    let mut failures = Vec::new();
    for dir in ["archive", "climate"] {
        for (name, text) in fixtures(dir, "dat") {
            let mut edits = damaged(&text);
            let lines: Vec<&str> = text.lines().collect();
            for (i, line) in lines.iter().enumerate().take(4) {
                for at in 0..line.len().min(400) {
                    for wide in [1, 2] {
                        let (Some(head), Some(tail)) = (line.get(..at), line.get(at + wide..))
                        else {
                            continue;
                        };
                        let edited = format!("{head}é{tail}");
                        let mut copy = lines.clone();
                        copy[i] = &edited;
                        edits.push((
                            format!("é over {wide} at line {} column {at}", i + 1),
                            copy.join("\n"),
                        ));
                    }
                }
            }
            for (what, edited) in edits {
                if catch_unwind(|| read(&edited)).is_err() {
                    failures.push(format!("{name}: {what}"));
                }
            }
        }
    }
    assert_none_failed(&failures);
}
