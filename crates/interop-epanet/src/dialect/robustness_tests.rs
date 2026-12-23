//! The reader over damaged text (§4.1, §4.3): a byte-order mark at the
//! start, a control without its value, and a fixed set of small edits to
//! every fixture. No edit may panic.

use super::{parse, parse_tolerant, recognize, ParseError, ReadError};
use std::panic::catch_unwind;

const BOM: &[u8] = b"\xef\xbb\xbf";

fn fixtures() -> Vec<(String, String)> {
    let root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/wds");
    let mut files: Vec<_> = std::fs::read_dir(root)
        .expect("fixture directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "inp"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read_to_string(&p).expect("fixture readable"))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no fixtures");
    files
}

fn level_control() -> String {
    let (_, text) = fixtures()
        .into_iter()
        .find(|(n, _)| n == "tank_level_control.inp")
        .expect("fixture");
    text
}

fn marked(text: &str) -> Vec<u8> {
    [BOM, text.as_bytes()].concat()
}

#[test]
fn a_level_control_without_its_value_is_refused_by_line() {
    let whole = level_control();
    for (from, to) in [
        ("ABOVE 15", "ABOVE"),
        ("BELOW 3", "BELOW"),
        ("ABOVE 15", "ABOVE DISABLED"),
    ] {
        let text = whole.replace(from, to);
        let expected = 1 + text
            .lines()
            .position(|l| l.ends_with(to))
            .expect("the edited line");
        let err = parse(text.as_bytes()).expect_err("a control with no value");
        let ParseError::Read(ReadError::AtLine {
            section,
            line,
            source,
        }) = err
        else {
            panic!("expected a located read error");
        };
        assert_eq!(section, "CONTROLS");
        assert_eq!(line, expected);
        let ReadError::InvalidField { field, reason } = *source else {
            panic!("expected an invalid field");
        };
        assert_eq!(field, "CONTROLS.grade");
        assert!(reason.contains(&to[..5]), "{reason}");
    }
}

#[test]
fn a_leading_byte_order_mark_changes_nothing() {
    let whole = level_control();
    // A title header, a comment or a header with data may be the line the
    // mark sits on.
    for plain in [
        whole.clone(),
        format!("; a comment\n{whole}"),
        whole[whole.find("[JUNCTIONS]").unwrap()..].to_string(),
    ] {
        let a = parse(plain.as_bytes()).expect("the fixture parses");
        let b = parse(&marked(&plain)).expect("and with a mark");
        assert_eq!(a.title, b.title);
        assert_eq!(format!("{:?}", a.nodes), format!("{:?}", b.nodes));
        assert_eq!(format!("{:?}", a.links), format!("{:?}", b.links));
        let (c, errors) = parse_tolerant(&marked(&plain)).expect("tolerantly too");
        assert!(errors.is_empty());
        assert_eq!(a.nodes.len(), c.nodes.len());
        assert_eq!(recognize(plain.as_bytes()), recognize(&marked(&plain)));
        assert!(recognize(&marked(&plain)).claims());
    }
}

/// The section a mark hides may be the only one that says whose file it is.
#[test]
fn the_section_after_a_mark_still_counts_as_evidence() {
    let ours = "[PIPES]\nP1 J1 J2 100 300 100 0 Open\n[JUNCTIONS]\nJ1 100\n";
    assert_eq!(
        recognize(&marked(ours)),
        hydra_common::Recognition::Definite
    );
    let theirs = "[CONDUITS]\nC1 J1 J2 100 0.01 0 0\n[JUNCTIONS]\nJ1 100 3\n";
    assert!(!recognize(&marked(theirs)).claims());
    // Both the public entry and the one under it, which skips detection.
    for result in [
        parse(&marked(theirs)),
        super::inp_reader::parse_inp(&marked(theirs)),
    ] {
        assert!(matches!(
            result,
            Err(ParseError::Read(ReadError::ForeignDialect { .. }))
        ));
    }
}

#[test]
fn only_one_mark_and_only_at_the_start_is_dropped() {
    let whole = level_control();
    let twice = [BOM, &marked(&whole)].concat();
    assert!(!recognize(&twice).claims());
    let later = [b"\n".as_slice(), &marked(&whole)].concat();
    assert!(!recognize(&later).claims());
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
        edit("splicing on from", &|l| {
            let next = l[(i + 1) % l.len()].clone();
            l[i].push(' ');
            l[i].push_str(&next);
        });
        edit("accenting", &|l| l[i] = l[i].replace(['0', 'e', 'E'], "é"));
    }
    out
}

#[test]
fn no_edit_to_a_model_panics() {
    let mut failures = Vec::new();
    for (name, text) in fixtures() {
        for (what, edited) in damaged(&text) {
            let ran = catch_unwind(|| {
                let _ = parse(edited.as_bytes());
                let _ = parse_tolerant(edited.as_bytes());
                let _ = recognize(edited.as_bytes());
            });
            if ran.is_err() {
                failures.push(format!("{name}: {what}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} edits failed, the first of them: {:#?}",
        failures.len(),
        &failures[..failures.len().min(10)]
    );
}
