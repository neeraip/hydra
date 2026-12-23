//! Black-box tests for the compiled `hydra` binary.
//!
//! These exercise the CLI end-to-end: argument handling, file I/O, report and
//! binary output writing, and the exit-code contract documented in
//! `src/main.rs`:
//!
//! - 0 — simulation completed (also `--help` / `--version`)
//! - 1 — usage/input error (bad arguments, bad INP, missing input file)
//! - 2 — solver error
//! - 3 — I/O error
//! - 4 — internal error (unexpected engine state; not cheaply triggerable
//!   end-to-end, so the mapping is pinned by unit tests in `src/main.rs`)
//!
//! The HTTP input path is tested against a one-shot localhost server spun up
//! inside the test itself — no external network access is required.

use assert_cmd::Command;
use predicates::prelude::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;

/// Magic number that opens and closes every Hydra binary `.out` file.
const OUT_MAGIC: i32 = 516114521;

/// Path to a small, stable fixture INP in the workspace-root `tests/fixtures/wds`.
fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("tests/fixtures/wds")
        .join(name)
}

fn hydra() -> Command {
    Command::cargo_bin("hydra").expect("hydra binary builds")
}

/// `hydra run` — the simulation entry point since 3.0.
fn hydra_run() -> Command {
    let mut c = hydra();
    c.arg("run");
    c
}

// ── Happy path ───────────────────────────────────────────────────────────────

#[test]
fn valid_inp_writes_report_to_stdout_with_exit_0() {
    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .assert()
        .success()
        .stdout(predicate::str::contains("H Y D R A"))
        .stdout(predicate::str::contains("Number of Junctions"));
}

#[test]
fn valid_inp_writes_rpt_and_out_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rpt = dir.path().join("net.rpt");
    let out = dir.path().join("net.out");

    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--summary")
        .arg(&rpt)
        .arg("--results")
        .arg(&out)
        .assert()
        .success();

    let rpt_text = std::fs::read_to_string(&rpt).expect("report file written");
    assert!(
        rpt_text.contains("H Y D R A"),
        "report missing banner:\n{rpt_text}"
    );

    let out_bytes = std::fs::read(&out).expect("output file written");
    assert!(out_bytes.len() > 8, "output file too small");
    let prolog = i32::from_le_bytes(out_bytes[0..4].try_into().expect("4 bytes"));
    let epilog = i32::from_le_bytes(
        out_bytes[out_bytes.len() - 4..]
            .try_into()
            .expect("4 bytes"),
    );
    assert_eq!(prolog, OUT_MAGIC, "prolog magic mismatch");
    assert_eq!(epilog, OUT_MAGIC, "epilog magic mismatch");
}

#[test]
fn json_report_is_valid_json() {
    let dir = tempfile::tempdir().expect("tempdir");
    let json_path = dir.path().join("net.json");

    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--summary")
        .arg(&json_path)
        .assert()
        .success();

    let text = std::fs::read_to_string(&json_path).expect("json report written");
    let value: serde_json::Value = serde_json::from_str(&text).expect("report is valid JSON");
    assert!(value.is_object(), "JSON report root must be an object");
}

#[test]
fn summary_json_suffix_selects_json() {
    // The `.json` suffix selects JSON output for the run summary.
    let dir = tempfile::tempdir().expect("tempdir");
    let json_path = dir.path().join("net.json");

    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--summary")
        .arg(&json_path)
        .assert()
        .success();

    let text = std::fs::read_to_string(&json_path).expect("json report written");
    let value: serde_json::Value = serde_json::from_str(&text).expect("report is valid JSON");
    assert!(value.is_object(), "JSON report root must be an object");
}

#[test]
fn quiet_flag_is_accepted() {
    hydra()
        .arg("-q")
        .arg("run")
        .arg(fixture_path("four_node_loop.inp"))
        .assert()
        .success()
        .stdout(predicate::str::contains("H Y D R A"));
}

#[test]
fn help_exits_0() {
    hydra()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Usage:"));
}

#[test]
fn version_exits_0() {
    hydra()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("Hydra version"))
        .stdout(predicate::str::contains("CLI version"));
}

#[test]
fn short_upper_v_prints_version_and_exits_0() {
    hydra()
        .arg("-V")
        .assert()
        .success()
        .stdout(predicate::str::contains("Hydra version"))
        .stdout(predicate::str::contains("CLI version"));
}

#[test]
fn short_lower_v_is_verbosity_and_names_the_engine() {
    // -v was reclaimed at the 3.0 boundary: it is verbosity now, not the
    // removed version alias. -V remains version.
    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("-v")
        .assert()
        .success()
        .stdout(predicate::str::contains("Hydra version").not())
        .stderr(predicate::str::contains("Water Distribution"));
}

#[test]
fn a_bare_model_path_gets_a_migration_hint() {
    // The pre-3.0 grammar. Every existing script hits this on first run, so
    // it must name the replacement rather than say "unknown subcommand".
    hydra()
        .arg(fixture_path("four_node_loop.inp"))
        .assert()
        .code(1)
        .stderr(predicate::str::contains("hydra run"))
        .stderr(predicate::str::contains("--summary"));
}

#[test]
fn engines_lists_the_registry_with_status() {
    hydra()
        .arg("engines")
        .assert()
        .success()
        .stdout(predicate::str::contains("wds"))
        .stdout(predicate::str::contains("uds"))
        .stdout(predicate::str::contains("available"));
}

#[test]
fn a_withdrawn_engine_key_is_refused_as_unknown() {
    // `och` was withdrawn from the registry (2D overland flow is planned
    // as future uds functionality instead); the key must refuse cleanly
    // rather than run anything.
    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--engine")
        .arg("och")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("unknown engine"));
}

#[test]
fn a_swmm_model_routes_to_uds_and_runs() {
    // No --engine: the model's own sections identify it (common spec
    // §2.5.1), and the uds engine runs it end to end. The fixture has no
    // END_DATE, so this is a zero-length run — recognition, parsing, and
    // the output writers are what is under test here.
    let uds_fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("tests/fixtures/uds/buildup_washoff_treatment.inp");
    let dir = tempfile::tempdir().expect("tempdir");
    let rpt = dir.path().join("net.rpt");
    let out = dir.path().join("net.out");

    hydra_run()
        .arg(&uds_fixture)
        .arg("--summary")
        .arg(&rpt)
        .arg("--results")
        .arg(&out)
        .assert()
        .success();

    let report = std::fs::read_to_string(&rpt).expect("report written");
    // The banner names the engine that produced the report, never the
    // predecessor's — a report is evidence of what ran.
    assert!(report.contains("HYDRA URBAN DRAINAGE ENGINE"), "{report}");
    assert!(out.metadata().expect("results written").len() > 0);
}

#[test]
fn forcing_uds_on_an_epanet_model_is_refused_at_parse() {
    // Naming an engine skips recognition, not parsing: the uds reader sees
    // only foreign sections and refuses the file rather than running an
    // empty model to a confident zero answer.
    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--engine")
        .arg("uds")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("input/parse"));
}

#[test]
fn an_unknown_engine_is_refused() {
    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--engine")
        .arg("nope")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("input/engine"));
}

// ── Usage/input errors (exit 1) ──────────────────────────────────────────────

#[test]
fn missing_input_file_exits_1() {
    hydra_run()
        .arg("definitely/not/a/real/file.inp")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("io/fetch"));
}

#[test]
fn unknown_flag_exits_1() {
    // Usage errors are remapped from clap's default exit 2 (reserved here for
    // solver errors) to exit 1.
    hydra()
        .arg("--no-such-flag")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("--no-such-flag"));
}

#[test]
fn no_subcommand_prints_help_and_exits_1() {
    hydra()
        .assert()
        .code(1)
        .stdout(predicate::str::contains("Usage:"));
}

#[test]
fn the_legacy_positional_triple_is_rejected() {
    // `hydra run net.inp net.rpt net.out` was the pre-3.0 shape; run now
    // takes exactly one positional, so the extras are a usage error.
    hydra_run()
        .args(["a.inp", "b.rpt", "c.out"])
        .assert()
        .code(1);
}

#[test]
fn validation_failing_inp_exits_1() {
    // Syntactically valid INP whose network fails §2.9 validation (no
    // reservoir or tank) must be reported as an input/parse error (exit 1).
    let dir = tempfile::tempdir().expect("tempdir");
    let bad = dir.path().join("junctions_only.inp");
    std::fs::write(
        &bad,
        b"[JUNCTIONS]\nJ1    0    10\nJ2    0    5\n\n\
          [PIPES]\nP1    J1    J2    1000    12    100    0    Open\n\n\
          [OPTIONS]\nUnits    GPM\nHeadloss    H-W\n",
    )
    .expect("write INP");

    hydra_run()
        .arg(&bad)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"level\":\"error\""))
        .stderr(predicate::str::contains("validation/network"))
        .stderr(predicate::str::contains("network has no reservoir"));
}

#[test]
fn duplicate_id_inp_exits_1_and_names_the_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bad = dir.path().join("dup_id.inp");
    std::fs::write(
        &bad,
        b"[JUNCTIONS]\nJ1    0    10\nJ1    0    5\n\n\
          [RESERVOIRS]\nR1    100\n\n\
          [PIPES]\nP1    R1    J1    1000    12    100    0    Open\n\n\
          [OPTIONS]\nUnits    GPM\nHeadloss    H-W\n",
    )
    .expect("write INP");

    hydra_run()
        .arg(&bad)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("input/parse"))
        .stderr(predicate::str::contains("duplicate node ID 'J1'"));
}

#[test]
fn unparseable_inp_exits_1() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bad = dir.path().join("garbage.inp");
    std::fs::write(&bad, b"\x00\x01\x02 this is not an INP file").expect("write garbage");

    hydra_run()
        .arg(&bad)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"level\":\"error\""));
}

// ── I/O errors (exit 3) ──────────────────────────────────────────────────────

#[test]
fn report_to_missing_directory_exits_3() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rpt = dir.path().join("no/such/dir/net.rpt");

    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--summary")
        .arg(&rpt)
        .assert()
        .code(3)
        .stderr(predicate::str::contains("io/report"));
}

#[test]
fn output_to_missing_directory_exits_3() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("no/such/dir/net.out");

    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--results")
        .arg(&out)
        .assert()
        .code(3)
        .stderr(predicate::str::contains("io/output"));
}

// ── HTTP input path (localhost only) ─────────────────────────────────────────

/// Spawn a one-shot HTTP server on an ephemeral localhost port that answers
/// the first request with `status` and `body`, then shuts down.
fn one_shot_http_server(
    status: &'static str,
    body: Vec<u8>,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        // Read until the end of the request headers.
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let n = stream.read(&mut chunk).expect("read request");
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream
            .write_all(response.as_bytes())
            .expect("write headers");
        stream.write_all(&body).expect("write body");
        stream.flush().expect("flush");
    });
    (format!("http://{addr}/model.inp"), handle)
}

#[test]
fn http_input_from_localhost_server_succeeds() {
    let inp = std::fs::read(fixture_path("four_node_loop.inp")).expect("read fixture");
    let (url, server) = one_shot_http_server("200 OK", inp);

    hydra_run()
        .arg(&url)
        .assert()
        .success()
        .stdout(predicate::str::contains("H Y D R A"));

    server.join().expect("server thread");
}

#[test]
fn http_404_exits_1() {
    let (url, server) = one_shot_http_server("404 Not Found", Vec::new());

    hydra_run()
        .arg(&url)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("HTTP 404"));

    server.join().expect("server thread");
}

#[test]
fn http_500_exits_3() {
    // 5xx is a server-side failure, classified as I/O (exit 3), not input.
    let (url, server) = one_shot_http_server("500 Internal Server Error", Vec::new());

    hydra_run()
        .arg(&url)
        .assert()
        .code(3)
        .stderr(predicate::str::contains("HTTP 500"));

    server.join().expect("server thread");
}

// ── `hydra report` input validation ──────────────────────────────────────────

/// Run the fixture and return `(tempdir, results path)`.
fn run_for_results() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("net.out");
    hydra_run()
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--summary")
        .arg(dir.path().join("net.rpt"))
        .arg("--results")
        .arg(&out)
        .assert()
        .success();
    (dir, out)
}

#[test]
fn unreadable_results_are_refused_instead_of_reported_as_failed_sections() {
    // Every block reads the same .out, so an unreadable one used to yield a
    // document of thirteen identical failures written with exit 0 — which a
    // `hydra report && publish` pipeline would ship as a real report.
    let (dir, out) = run_for_results();
    let good = std::fs::read(&out).expect("results written");
    std::fs::write(&out, &good[..good.len() / 4]).expect("truncate");

    let doc = dir.path().join("report.txt");
    hydra()
        .args(["report", "--model"])
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--results")
        .arg(&out)
        .arg("-o")
        .arg(&doc)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("input/results"));

    assert!(
        !doc.exists(),
        "a refused run must not leave a report behind"
    );
}

#[test]
fn a_20013_results_file_is_refused_by_name() {
    // 5.1-and-earlier results: the version gate must reach the user as one
    // actionable message, not as text buried in every section.
    let (dir, out) = run_for_results();
    let mut bytes = std::fs::read(&out).expect("results written");
    bytes[4..8].copy_from_slice(&20_013i32.to_le_bytes());
    std::fs::write(&out, &bytes).expect("rewrite version");

    hydra()
        .args(["report", "--model"])
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--results")
        .arg(&out)
        .arg("-o")
        .arg(dir.path().join("report.txt"))
        .assert()
        .code(1)
        .stderr(predicate::str::contains("20013"))
        .stderr(predicate::str::contains("Re-run the simulation"));
}

#[test]
fn readable_results_still_produce_a_report_with_real_sections() {
    // Guards the check above from over-reaching: the good path must be
    // untouched, and must carry content rather than failure placeholders.
    let (dir, out) = run_for_results();
    let doc = dir.path().join("report.txt");

    hydra()
        .args(["report", "--model"])
        .arg(fixture_path("four_node_loop.inp"))
        .arg("--results")
        .arg(&out)
        .arg("--no-timestamp")
        .arg("-o")
        .arg(&doc)
        .assert()
        .success();

    let text = std::fs::read_to_string(&doc).expect("report written");
    assert!(text.contains("Run Summary"), "missing section:\n{text}");
    assert!(
        !text.contains("[failed:"),
        "good results must not yield failed sections:\n{text}"
    );
}

// ── `hydra report` refuses another model's results ──────────────────────

/// A model with one element of every kind a results file tells apart.
const MATCH_MODEL: &str = "[JUNCTIONS]
J1 10 1
J2 11 2
J3 12 0
[RESERVOIRS]
R1 70
[TANKS]
T1 60 5 0 9 20
[PIPES]
P1 J1 J2 100 200 100
P2 J3 T1 100 200 100
[PUMPS]
U1 R1 J1 POWER 5
[VALVES]
V1 J2 J3 200 TCV 1
[OPTIONS]
UNITS LPS
[END]
";

/// Run `ran`, let `edit` change the results, then report them against
/// `reported`. Returns stderr of a refusal, or `None` for a report.
fn report_against(
    ran: &str,
    edit: impl FnOnce(&mut Vec<u8>),
    reported: impl AsRef<[u8]>,
) -> Option<String> {
    let dir = tempfile::tempdir().expect("tempdir");
    let [ran_inp, model, out, doc] =
        ["ran.inp", "model.inp", "net.out", "report.txt"].map(|n| dir.path().join(n));
    std::fs::write(&ran_inp, ran).expect("write model");
    std::fs::write(&model, reported).expect("write model");
    hydra_run()
        .arg(&ran_inp)
        .arg("--summary")
        .arg(dir.path().join("net.rpt"))
        .arg("--results")
        .arg(&out)
        .assert()
        .success();
    let mut bytes = std::fs::read(&out).expect("results written");
    edit(&mut bytes);
    std::fs::write(&out, bytes).expect("rewrite results");

    let answer = hydra()
        .args(["report", "--model"])
        .arg(&model)
        .arg("--results")
        .arg(&out)
        .arg("-o")
        .arg(&doc)
        .output()
        .expect("hydra runs");
    let stderr = String::from_utf8_lossy(&answer.stderr).into_owned();
    if answer.status.success() {
        assert!(doc.exists(), "a report was promised and not written");
        return None;
    }
    assert_eq!(answer.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("input/results"), "{stderr}");
    assert!(!doc.exists(), "a refusal must not leave a report behind");
    Some(stderr)
}

/// `MATCH_MODEL` with one edit, which must apply.
fn edited(from: &str, to: &str) -> String {
    let text = MATCH_MODEL.replacen(from, to, 1);
    assert_ne!(text, MATCH_MODEL, "{from:?} is not in the model");
    text
}

/// Another model's results used to be labelled with this model's names and
/// written out as its report, with exit code 0.
#[test]
fn results_of_a_different_model_are_refused_by_the_first_difference() {
    let cases = [
        (
            edited("J3 12 0", "J3 12 0\nJ4 12 0").replacen(
                "[PUMPS]",
                "P3 J3 J4 1 200 100\n[PUMPS]",
                1,
            ),
            "the model has 6 nodes and the results have 5",
        ),
        (
            edited("[PUMPS]", "P3 J1 J3 100 200 100\n[PUMPS]"),
            "the model has 5 links and the results have 4",
        ),
        (
            MATCH_MODEL.replace("J3", "A3"),
            "node 'A3' is in the model but not in the results",
        ),
        (
            MATCH_MODEL.replace("J3", "Z3"),
            "node 'J3' is in the results but not in the model",
        ),
        (
            edited("P1 J1", "P9 J1"),
            "link 'P1' is in the results but not in the model",
        ),
        // The same names in the same number, on other elements.
        (
            edited("J1 10 1\nJ2 11 2\nJ3 12 0", "J1 10 1\nJ2 11 2\nT1 12 0")
                .replacen("T1 60 5", "J3 60 5", 1),
            "node 'J3' is a tank or reservoir in the model and a junction in the results",
        ),
        (
            edited("P1 J1 J2", "P1 J1 J3"),
            "link 'P1' is a pipe from 'J1' to 'J3' in the model and \
             a pipe from 'J1' to 'J2' in the results",
        ),
        (
            edited("P2 J3 T1", "P2 J2 T1"),
            "link 'P2' is a pipe from 'J2' to 'T1' in the model and \
             a pipe from 'J3' to 'T1' in the results",
        ),
        (
            edited("P1 J1 J2 100 200 100\n", "").replacen(
                "[VALVES]",
                "[VALVES]\nP1 J1 J2 200 TCV 1",
                1,
            ),
            "link 'P1' is a valve from 'J1' to 'J2' in the model and \
             a pipe from 'J1' to 'J2' in the results",
        ),
        (
            edited("P1 J1 J2 100 200 100\n", "").replacen(
                "[PUMPS]",
                "[PUMPS]\nP1 J1 J2 POWER 5",
                1,
            ),
            "link 'P1' is a pump from 'J1' to 'J2' in the model and \
             a pipe from 'J1' to 'J2' in the results",
        ),
    ];
    for (model, reason) in cases {
        let said = report_against(MATCH_MODEL, |_| {}, &model)
            .unwrap_or_else(|| panic!("accepted, though {reason}"));
        assert!(said.contains(reason), "expected {reason:?}, got {said}");
    }
}

/// Every fixture's results are its own.
#[test]
fn every_fixture_accepts_its_own_results() {
    let mut seen = 0;
    for entry in std::fs::read_dir(fixture_path("")).expect("fixtures") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "inp") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read fixture");
        let refusal = report_against(&text, |_| {}, &text);
        assert_eq!(refusal, None, "{}", path.display());
        seen += 1;
    }
    assert!(seen > 0, "no fixtures found");
}

/// What a valid file may differ in without belonging to another model.
#[test]
fn results_that_belong_to_the_model_are_never_refused() {
    // An edit that leaves every element where it was.
    let resized = edited("P1 J1 J2 100 200", "P1 J1 J2 100 300");
    assert_eq!(report_against(MATCH_MODEL, |_| {}, resized), None);

    // EPANET lists tanks and links in the input file's order, so its files
    // hold a model's elements in another order than Hydra's.
    let reordered = edited("J1 10 1\nJ2 11 2\nJ3 12 0", "J3 12 0\nJ1 10 1\nJ2 11 2").replacen(
        "P1 J1 J2 100 200 100\nP2 J3 T1 100 200 100",
        "P2 J3 T1 100 200 100\nP1 J1 J2 100 200 100",
        1,
    );
    assert_eq!(report_against(&reordered, |_| {}, MATCH_MODEL), None);

    // Bytes after an identifier's terminating zero mean nothing.
    let leftovers = |out: &mut Vec<u8>| {
        assert_eq!(&out[884..887], b"J1\0");
        out[887..915].fill(b'x');
    };
    assert_eq!(report_against(MATCH_MODEL, leftovers, MATCH_MODEL), None);

    // Identifiers longer than the field are cut to fit: here to the same 31
    // bytes, and then inside a character.
    let long = MATCH_MODEL
        .replace("J1", &format!("{}A", "J".repeat(31)))
        .replace("J2", &format!("{}B", "J".repeat(31)))
        .replace("J3", &format!("{}\u{e9}", "K".repeat(30)))
        .replace("P1", &format!("{}\u{20ac}", "P".repeat(29)));
    assert_eq!(report_against(&long, |_| {}, &long), None);
}

/// Releases before 2.0.0 stored a PCV with a pipe's code. The same code on
/// any other valve is still a pipe.
#[test]
fn an_older_files_pcv_is_not_mistaken_for_a_pipe() {
    // Past the names of 5 nodes and 4 links and both columns of link ends;
    // the valve is the last link.
    let as_pipe = |out: &mut Vec<u8>| {
        let at = 884 + 32 * 9 + 4 * (2 * 4 + 3);
        assert!(out[at] > 2, "not a valve");
        out[at..at + 4].copy_from_slice(&1_i32.to_le_bytes());
    };
    let pcv = edited("200 TCV 1", "200 PCV 50 5 C1\n[CURVES]\nC1 0 0\nC1 100 1");
    assert_eq!(report_against(&pcv, as_pipe, &pcv), None);
    assert!(report_against(MATCH_MODEL, as_pipe, MATCH_MODEL).is_some());
}

/// A name in an older text encoding. EPANET stores its bytes as they are,
/// and reading the model turns each into a replacement character three
/// bytes long, which no longer fits the field.
#[test]
fn a_name_that_is_not_utf8_is_still_the_same_name() {
    let raw: Vec<u8> = [b"J".as_slice(), &[0xe9; 20]].concat();
    let mut model = Vec::new();
    for (i, part) in MATCH_MODEL.split("J1").enumerate() {
        if i > 0 {
            model.extend_from_slice(&raw);
        }
        model.extend_from_slice(part.as_bytes());
    }
    let as_epanet = |out: &mut Vec<u8>| {
        out[884..916].fill(0);
        out[884..884 + raw.len()].copy_from_slice(&raw);
    };
    assert_eq!(report_against(MATCH_MODEL, as_epanet, &model), None);
}

/// A link that ends nowhere is a damaged file, not another model's.
#[test]
fn results_with_a_link_that_ends_nowhere_are_refused_as_damaged() {
    let from = 884 + 32 * (5 + 4);
    let damage = |out: &mut Vec<u8>| out[from..from + 4].copy_from_slice(&0i32.to_le_bytes());
    let said = report_against(MATCH_MODEL, damage, MATCH_MODEL).expect("refused");
    assert!(said.contains("link 'P1' ends at node 0"), "{said}");
    assert!(!said.contains("do not match the model"), "{said}");
}

// ── Checkpointing (uds §12.3) ───────────────────────────────────────────

/// The drainage fixture with an explicit clock, so the run can be cut in
/// half and resumed.
fn uds_fixture(end_time: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("tests/fixtures/uds/runoff_interface.inp");
    std::fs::read_to_string(path)
        .expect("fixture readable")
        .replace(
            "END_TIME      03:00:00",
            &format!("END_TIME      {end_time}"),
        )
}

/// A run resumed from a checkpoint produces the same results file as a run
/// that was never interrupted.
///
/// The engine's own tests establish this through its API. This one
/// establishes that the CLI reaches it: the flags, the order the
/// checkpoint is loaded in relative to the auxiliary files, and the
/// writing of it after the run.
#[test]
fn a_resumed_run_matches_an_uninterrupted_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let whole_inp = dir.path().join("whole.inp");
    let half_inp = dir.path().join("half.inp");
    std::fs::write(&whole_inp, uds_fixture("03:00:00")).expect("write");
    std::fs::write(&half_inp, uds_fixture("01:30:00")).expect("write");

    let whole_out = dir.path().join("whole.out");
    hydra()
        .args(["run", whole_inp.to_str().expect("path")])
        .args(["--results", whole_out.to_str().expect("path")])
        .args([
            "--summary",
            dir.path().join("whole.rpt").to_str().expect("path"),
        ])
        .assert()
        .success();

    let cp = dir.path().join("run.hcp");
    hydra()
        .args(["run", half_inp.to_str().expect("path")])
        .args(["--checkpoint", cp.to_str().expect("path")])
        .args([
            "--summary",
            dir.path().join("half.rpt").to_str().expect("path"),
        ])
        .assert()
        .success();
    assert!(cp.exists(), "no checkpoint was written");

    let resumed_out = dir.path().join("resumed.out");
    hydra()
        .args(["run", whole_inp.to_str().expect("path")])
        .args(["--resume", cp.to_str().expect("path")])
        .args(["--results", resumed_out.to_str().expect("path")])
        .args([
            "--summary",
            dir.path().join("resumed.rpt").to_str().expect("path"),
        ])
        .assert()
        .success();

    let want = std::fs::read(&whole_out).expect("whole results");
    let got = std::fs::read(&resumed_out).expect("resumed results");
    assert!(!want.is_empty(), "the uninterrupted run wrote nothing");
    assert_eq!(
        want.len(),
        got.len(),
        "the two results files differ in length"
    );
    assert!(want == got, "the resumed run's results differ");
}

/// A checkpoint from another model is refused with a usable message and
/// the input exit code, rather than restored onto whatever lines up.
#[test]
fn resuming_another_models_checkpoint_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let inp = dir.path().join("m.inp");
    std::fs::write(&inp, uds_fixture("01:30:00")).expect("write");
    let cp = dir.path().join("run.hcp");
    hydra()
        .args(["run", inp.to_str().expect("path")])
        .args(["--checkpoint", cp.to_str().expect("path")])
        .args([
            "--summary",
            dir.path().join("a.rpt").to_str().expect("path"),
        ])
        .assert()
        .success();

    let other = dir.path().join("other.inp");
    std::fs::write(&other, uds_fixture("01:30:00").replace("J1", "JX")).expect("write");
    hydra()
        .args(["run", other.to_str().expect("path")])
        .args(["--resume", cp.to_str().expect("path")])
        .args([
            "--summary",
            dir.path().join("b.rpt").to_str().expect("path"),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("different model"));
}

/// The distribution engine does not checkpoint, and says so rather than
/// writing no file and letting a script believe it has one.
#[test]
fn checkpointing_a_distribution_model_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    hydra()
        .args([
            "run",
            fixture_path("check_valve.inp").to_str().expect("path"),
        ])
        .args([
            "--checkpoint",
            dir.path().join("x.hcp").to_str().expect("path"),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("does not checkpoint"));
}

// ── Surface results (uds §12.2) ─────────────────────────────────────────

/// Rain on a square mesh of `side` by `side` quads, coupled to one
/// junction, reporting every minute: a sidecar whose records far outgrow
/// both its own header and the network results.
#[cfg(unix)]
fn square_mesh_model(side: usize) -> String {
    use std::fmt::Write as _;
    let mut m = String::from(
        "[OPTIONS]\nFLOW_UNITS CMS\nSTART_DATE 06/01/2024\nSTART_TIME 00:00\n\
         END_DATE 06/01/2024\nEND_TIME 00:30\nROUTING_STEP 5\nREPORT_STEP 0:01:00\n\
         [RAINGAGES]\nRG1 INTENSITY 0:05 1.0 TIMESERIES TS1\n\
         [TIMESERIES]\nTS1 0:00 50.0\nTS1 0:30 50.0\n\
         [JUNCTIONS]\nJ1 100.0 2.0\n[OUTFALLS]\nO1 99.0 FREE\n\
         [CONDUITS]\nC1 J1 O1 100 0.013 0 0\n[XSECTIONS]\nC1 CIRCULAR 0.5 0 0 0\n\
         [2D_OPTIONS]\nRAINFALL_MODE SYSTEM\n\
         [2D_VERTEX_NODE_MAP]\n0 J1 0.65 0.05\n[2D_VERTICES]\n",
    );
    for y in 0..=side {
        for x in 0..=side {
            writeln!(m, "{} {} 102.0", x * 10, y * 10).expect("write");
        }
    }
    m.push_str("[2D_TRIANGLES]\n");
    for y in 0..side {
        for x in 0..side {
            let a = y * (side + 1) + x;
            let (b, d) = (a + 1, a + side + 1);
            writeln!(m, "{a} {b} {} 0.05\n{a} {} {d} 0.05", d + 1, d + 1).expect("write");
        }
    }
    m
}

/// Losing the surface results costs the run neither its network results
/// nor its report, and the exit code still says an output was lost.
///
/// The disk "fills" through the shell's file-size limit, which only the
/// sidecar is big enough to reach.
#[cfg(unix)]
#[test]
fn a_failed_surface_write_keeps_the_network_results_and_exits_3() {
    let dir = tempfile::tempdir().expect("temp dir");
    let at = |name: &str| dir.path().join(name);
    std::fs::write(at("mesh.inp"), square_mesh_model(30)).expect("write");

    let run = |stem: &str, limit: &str| {
        Command::new("sh")
            .args(["-c", &format!("trap '' XFSZ; {limit} exec \"$@\""), "sh"])
            .arg(assert_cmd::cargo::cargo_bin("hydra"))
            .arg("run")
            .arg(at("mesh.inp"))
            .arg("--results")
            .arg(at(&format!("{stem}.out")))
            .arg("--summary")
            .arg(at(&format!("{stem}.rpt")))
            .assert()
    };
    run("whole", "").success();
    // Units are 512 or 1024 bytes depending on the shell; both are far
    // above the network results and far below the sidecar.
    let size = |name: &str| std::fs::metadata(at(name)).expect("written").len();
    assert!(size("whole.out") < 40_000 && size("whole.rpt") < 40_000);
    assert!(size("whole.2d.out") > 250_000, "{}", size("whole.2d.out"));

    run("cut", "ulimit -f 100;")
        .code(3)
        .stderr(predicate::str::contains("2D surface results"))
        .stderr(predicate::str::contains("cut.2d.out"));
    let read = |name: &str| std::fs::read(at(name)).expect("written");
    assert!(
        read("cut.out") == read("whole.out"),
        "the network results were not kept"
    );
    assert!(size("cut.rpt") > 0, "the report was not written");
    assert!(at("cut.out.warnings.json").exists() == at("whole.out.warnings.json").exists());
}

// ── Output paths that name another file the command needs ───────────────

/// Every file directly inside `dir`, with its contents.
fn files_in(dir: &std::path::Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .expect("read dir")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.is_file())
        .map(|p| (p.clone(), std::fs::read(&p).expect("read")))
        .collect();
    files.sort();
    files
}

/// Run `args` in `dir` and require a refusal: exit 1, one input error naming
/// both files by the words in `labels`, and the directory left as it was.
fn assert_collision_refused(dir: &std::path::Path, args: &[&str], labels: [&str; 2]) {
    let before = files_in(dir);
    hydra()
        .args(args)
        .current_dir(dir)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("input/arguments"))
        .stderr(predicate::str::contains("names the same file as"))
        .stderr(predicate::str::contains(labels[0]))
        .stderr(predicate::str::contains(labels[1]));
    let changed = before != files_in(dir);
    assert!(!changed, "a refused command touched a file: {args:?}");
}

/// A directory holding a water model `w.inp` and a drainage model `u.inp`,
/// the second with `extra` appended.
fn collision_dir(extra: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::copy(fixture_path("four_node_loop.inp"), dir.path().join("w.inp")).expect("copy");
    std::fs::write(
        dir.path().join("u.inp"),
        uds_fixture("00:30:00") + "\n" + extra,
    )
    .expect("write");
    dir
}

/// `hydra run w.inp --summary w.inp` replaced the model with a report and
/// exited 0. So did every other output flag, on both engines.
#[test]
fn a_run_refuses_to_overwrite_its_model() {
    let dir = collision_dir("");
    for (model, respelled) in [("w.inp", "./w.inp"), ("u.inp", "./u.inp")] {
        for flag in ["--results", "--summary"] {
            for output in [model, respelled] {
                assert_collision_refused(
                    dir.path(),
                    &["run", model, flag, output],
                    [flag, "the model"],
                );
            }
        }
    }
    assert_collision_refused(
        dir.path(),
        &["run", "u.inp", "--checkpoint", "u.inp"],
        ["--checkpoint", "the model"],
    );
}

#[test]
fn a_run_refuses_two_outputs_in_one_file() {
    let dir = collision_dir("");
    for model in ["w.inp", "u.inp"] {
        assert_collision_refused(
            dir.path(),
            &["run", model, "--results", "a.out", "--summary", "a.out"],
            ["--results", "--summary"],
        );
    }
    // The warnings beside the results are an output too.
    assert_collision_refused(
        dir.path(),
        &[
            "run",
            "w.inp",
            "--results",
            "a",
            "--summary",
            "a.warnings.json",
        ],
        ["warnings file written beside --results", "--summary"],
    );
    assert_collision_refused(
        dir.path(),
        &[
            "run",
            "u.inp",
            "--results",
            "a",
            "--checkpoint",
            "a.warnings.json",
        ],
        ["warnings file written beside --results", "--checkpoint"],
    );
    assert_collision_refused(
        dir.path(),
        &["run", "u.inp", "--checkpoint", "a", "--summary", "a"],
        ["--checkpoint", "--summary"],
    );
}

#[test]
fn a_run_refuses_to_overwrite_the_checkpoint_it_resumes_from() {
    let dir = collision_dir("");
    hydra()
        .args(["run", "u.inp", "--checkpoint", "a.hcp"])
        .current_dir(dir.path())
        .assert()
        .success();
    assert_collision_refused(
        dir.path(),
        &["run", "u.inp", "--resume", "a.hcp", "--results", "a.hcp"],
        ["--resume", "--results"],
    );
}

/// The files a drainage model declares are the user's as much as the model
/// is: neither a flag nor the model's own SAVE may land on one.
#[test]
fn a_run_refuses_to_overwrite_the_files_its_model_declares() {
    let dir = collision_dir("[FILES]\nSAVE HOTSTART end.hsf\n");
    assert_collision_refused(
        dir.path(),
        &["run", "u.inp", "--summary", "end.hsf"],
        ["--summary", "SAVE HOTSTART"],
    );
    hydra()
        .args(["run", "u.inp"])
        .current_dir(dir.path())
        .assert()
        .success();
    assert!(dir.path().join("end.hsf").exists(), "no hotstart written");

    let reading = uds_fixture("00:30:00") + "\n[FILES]\nUSE HOTSTART end.hsf\n";
    std::fs::write(dir.path().join("u.inp"), reading).expect("write");
    assert_collision_refused(
        dir.path(),
        &["run", "u.inp", "--results", "end.hsf"],
        ["--results", "USE HOTSTART"],
    );

    // The path was authored on another machine. Only its last part exists
    // here, which is how it comes to mean the model itself.
    let saving = uds_fixture("00:30:00") + "\n[FILES]\nSAVE RUNOFF site\\u.inp\n";
    std::fs::write(dir.path().join("u.inp"), saving).expect("write");
    assert_collision_refused(dir.path(), &["run", "u.inp"], ["SAVE RUNOFF", "the model"]);
}

/// No run reads a time series kept in its own file, but the file is still
/// the user's data and an output would destroy it.
#[test]
fn a_run_refuses_to_overwrite_a_time_series_file() {
    let dir = collision_dir("[TIMESERIES]\nEXT FILE \"series.dat\"\n");
    std::fs::write(dir.path().join("series.dat"), "0:00 0.1\n1:00 0.1\n").expect("write");
    // The declaration alone is no reason to stop.
    hydra()
        .args(["run", "u.inp", "--summary", "u.rpt"])
        .current_dir(dir.path())
        .assert()
        .success();
    for flag in ["--results", "--summary", "--checkpoint"] {
        assert_collision_refused(
            dir.path(),
            &["run", "u.inp", flag, "series.dat"],
            [flag, "[TIMESERIES]"],
        );
    }

    // The name is relative to the model's folder, wherever the run starts.
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).expect("create dir");
    for name in ["u.inp", "series.dat"] {
        std::fs::rename(dir.path().join(name), sub.join(name)).expect("move");
    }
    let before = files_in(&sub);
    assert_collision_refused(
        dir.path(),
        &["run", "sub/u.inp", "--summary", "sub/series.dat"],
        ["--summary", "[TIMESERIES]"],
    );
    assert!(before == files_in(&sub), "a refused command touched a file");
}

/// A run that takes its rain from an interface file never opens the gages'
/// own records, but they are still the user's data.
#[test]
fn a_run_refuses_to_overwrite_a_rain_record_it_does_not_read() {
    let model = |files: &str| {
        let gage = "TIMESERIES  RAIN1";
        let inp = uds_fixture("00:30:00");
        assert!(inp.contains(gage), "the fixture's gage has changed");
        inp.replace(gage, "FILE  rain.dat  STA1  IN") + "\n[FILES]\n" + files + "\n"
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let write = |name: &str, text: &str| {
        std::fs::write(dir.path().join(name), text).expect("write");
    };
    let run = || {
        hydra()
            .args(["run", "u.inp", "--summary", "u.rpt"])
            .current_dir(dir.path())
            .assert()
            .success();
    };
    write(
        "rain.dat",
        "STA1 2020 1 1 0 0 0.5\nSTA1 2020 1 1 0 15 0.5\n",
    );
    write("u.inp", &model("SAVE RAINFALL cache.rff"));
    run();
    write("u.inp", &model("USE RAINFALL cache.rff"));
    // The declaration alone is no reason to stop.
    run();
    for flag in ["--results", "--summary", "--checkpoint"] {
        assert_collision_refused(
            dir.path(),
            &["run", "u.inp", flag, "rain.dat"],
            [flag, "[RAINGAGES]"],
        );
    }
}

/// A model fetched over HTTP has no directory to look for the file in, and
/// a run needs nothing from it, so the declaration must not stop the run.
#[test]
fn a_remote_model_may_declare_a_time_series_file() {
    let model = uds_fixture("00:30:00") + "\n[TIMESERIES]\nEXT FILE \"series.dat\"\n";
    let (url, server) = one_shot_http_server("200 OK", model.into_bytes());
    hydra_run().arg(&url).assert().success();
    server.join().expect("server thread");
}

/// Loading a hotstart and saving the end state over it is how a rolling
/// series of runs is written. The predecessor runs it, and so does this.
#[test]
fn a_model_may_save_its_hotstart_over_the_one_it_used() {
    let dir = collision_dir("[FILES]\nSAVE HOTSTART roll.hsf\n");
    let run = || {
        hydra()
            .args(["run", "u.inp"])
            .current_dir(dir.path())
            .assert()
            .success();
    };
    run();
    let rolling =
        uds_fixture("00:30:00") + "\n[FILES]\nUSE HOTSTART roll.hsf\nSAVE HOTSTART roll.hsf\n";
    std::fs::write(dir.path().join("u.inp"), rolling).expect("write");
    run();
}

/// A mesh model writes a second results file nobody named on the command
/// line, so nobody would think to keep clear of it.
#[test]
fn a_run_refuses_an_output_that_lands_on_the_surface_results() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("mesh.inp"),
        "[OPTIONS]\nFLOW_UNITS CMS\nROUTING_STEP 5\nEND_TIME 00:10:00\n\
         [JUNCTIONS]\nJ1 10 4 0 0 0\n[OUTFALLS]\nO1 9 FREE NO\n\
         [CONDUITS]\nC1 J1 O1 100 0.013 0 0 0 0\n\
         [XSECTIONS]\nC1 CIRCULAR 1 0 0 0 1\n\
         [2D_VERTICES]\n0 0 10\n1 0 10\n0 1 10\n[2D_TRIANGLES]\n0 1 2 0.02\n",
    )
    .expect("write");
    assert_collision_refused(
        dir.path(),
        &[
            "run",
            "mesh.inp",
            "--results",
            "a.out",
            "--summary",
            "a.2d.out",
        ],
        ["surface results written beside --results", "--summary"],
    );
}

#[test]
fn a_report_refuses_to_overwrite_what_it_reads() {
    let (dir, _out) = run_for_results();
    std::fs::copy(fixture_path("four_node_loop.inp"), dir.path().join("w.inp")).expect("copy");
    std::fs::write(dir.path().join("t.json"), "{}").expect("write");
    std::fs::write(dir.path().join("mine.json"), "[]").expect("write");
    let base = ["report", "--model", "w.inp", "--results", "net.out", "-o"];
    for (extra, output, label) in [
        (&[][..], "w.inp", "--model"),
        (&[][..], "net.out", "--results"),
        (&["--template", "t.json"][..], "t.json", "--template"),
        (&["--warnings", "mine.json"][..], "mine.json", "--warnings"),
        (
            &[][..],
            "net.out.warnings.json",
            "warnings file beside --results",
        ),
    ] {
        let mut args = base.to_vec();
        args.push(output);
        args.extend_from_slice(extra);
        assert_collision_refused(dir.path(), &args, ["--out", label]);
    }
}

/// The guard is about files. Throwing output away, or sending it to the
/// terminal, stays an ordinary thing to do with every flag at once.
#[cfg(unix)]
#[test]
fn outputs_may_share_a_device() {
    let dir = collision_dir("");
    for model in ["w.inp", "u.inp"] {
        hydra()
            .args(["run", model, "--results", "/dev/null"])
            .args(["--summary", "/dev/null"])
            .current_dir(dir.path())
            .assert()
            .success();
        hydra()
            .args(["run", model, "--summary", "/dev/stdout"])
            .current_dir(dir.path())
            .assert()
            .success()
            .stdout(predicate::str::is_empty().not());
    }
}

/// Redirecting a stream to a file makes it a regular file on some platforms.
/// Naming the stream for two outputs is still allowed.
#[cfg(unix)]
#[test]
fn a_redirected_stream_may_take_two_outputs() {
    let dir = collision_dir("");
    let captured = std::fs::File::create(dir.path().join("captured")).expect("create");
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_hydra"))
        .args(["run", "u.inp", "--checkpoint", "/dev/stdout"])
        .args(["--summary", "/dev/stdout"])
        .current_dir(dir.path())
        .stdout(captured)
        .stderr(std::process::Stdio::null())
        .status()
        .expect("run");
    assert!(status.success(), "{status}");
}

// ── External 2D mesh beside other auxiliary files (uds §14.15) ───────────

const MESH: &str = ";; UNITS: SI (m)\n\
    [2D_VERTICES]\n0 0 10\n1 0 10 VA\n0 1 10\n\
    [2D_TRIANGLES]\n0 1 2 0.02\n";

/// A small drainage model coupled to a mesh. `gage` is where the rain gage
/// reads from; `rest` is any further sections, the mesh among them.
fn mesh_model(gage: &str, rest: &str) -> String {
    format!(
        "[OPTIONS]\nFLOW_UNITS CMS\nINFILTRATION HORTON\n\
         START_DATE 01/01/2024\nEND_DATE 01/01/2024\nEND_TIME 06:00:00\n\
         WET_STEP 00:05:00\nREPORT_STEP 00:15:00\nROUTING_STEP 30\n\
         [RAINGAGES]\nG1 INTENSITY 1:00 1.0 {gage}\n\
         [SUBCATCHMENTS]\nS1 G1 J1 1 50 100 0.5 0\n\
         [SUBAREAS]\nS1 0.01 0.1 0.05 0.05 25 OUTLET\n\
         [INFILTRATION]\nS1 75 5 4 7 0\n\
         [JUNCTIONS]\nJ1 10 4 0 0 0\n\
         [OUTFALLS]\nO1 9 FREE NO\n\
         [CONDUITS]\nC1 J1 O1 100 0.013 0 0 0 0\n\
         [XSECTIONS]\nC1 CIRCULAR 1 0 0 0 1\n\
         [TIMESERIES]\nT 0:00 20\nT 5:00 0\n\
         [2D_VERTEX_NODE_MAP]\nVA J1\n\
         {rest}"
    )
}

/// Run that meshed drainage model twice, once with the mesh inline and
/// once with it in `terrain.2dm`, and return both results files.
///
/// `files` are the auxiliary files to write beside the models.
fn run_mesh_inline_and_external(
    gage: &str,
    extra: &str,
    files: &[(&str, &[u8])],
) -> (Vec<u8>, Vec<u8>) {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("terrain.2dm"), MESH).expect("write");
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).expect("write");
    }
    let run = |name: &str, mesh: &str| {
        let model = mesh_model(gage, &format!("{extra}{mesh}"));
        let inp = dir.path().join(format!("{name}.inp"));
        let out = dir.path().join(format!("{name}.out"));
        std::fs::write(&inp, model).expect("write");
        hydra_run()
            .arg(&inp)
            .arg("--results")
            .arg(&out)
            .arg("--summary")
            .arg(dir.path().join(format!("{name}.rpt")))
            .assert()
            .success();
        assert!(
            dir.path().join(format!("{name}.2d.out")).exists(),
            "the mesh was not in the {name} run"
        );
        std::fs::read(&out).expect("results")
    };
    (
        run("inline", MESH),
        run("external", "[2D_MESH_FILE]\nFILE terrain.2dm\n"),
    )
}

/// A rain file beside an external mesh used to be read and then dropped,
/// so the run stopped with a message that the file was not supplied.
#[test]
fn an_external_mesh_runs_with_a_rain_file() {
    let run = |depth: &str| {
        run_mesh_inline_and_external(
            "FILE rain.dat STA1 MM",
            "",
            &[(
                "rain.dat",
                format!("STA1 2024 1 1 0 0 {depth}\nSTA1 2024 1 1 1 0 {depth}\n").as_bytes(),
            )],
        )
    };
    let (inline, external) = run("20");
    assert!(inline == external, "the external mesh changed the results");
    // A different record gives different results, so the match above is not
    // two runs with no rain.
    assert!(external != run("30").1, "the rain file reaches the results");
}

/// A climate file beside an external mesh was dropped without a word when
/// only the temperature came from it: the run succeeded on the built-in
/// default temperature.
#[test]
fn an_external_mesh_runs_with_a_climate_file() {
    let run = |extra: &str, tmax: &str| {
        run_mesh_inline_and_external(
            "TIMESERIES T",
            &format!("[TEMPERATURE]\nFILE clim.dat\n{extra}"),
            &[(
                "clim.dat",
                format!("STA 2024 1 1 {tmax} 20 5 0\n").as_bytes(),
            )],
        )
    };
    let (inline, external) = run("", "35");
    assert!(inline == external, "the external mesh changed the results");
    assert!(
        external != run("", "45").1,
        "the climate file reaches the results"
    );

    // Evaporation from the same file used to stop the run instead.
    let (inline, external) = run("[EVAPORATION]\nTEMPERATURE\n", "35");
    assert!(inline == external, "the external mesh changed the results");
}

/// A rainfall interface file beside an external mesh was dropped too.
#[test]
fn an_external_mesh_runs_with_a_rainfall_interface_file() {
    let gage = "FILE rain.dat STA1 MM";
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        dir.path().join("rain.dat"),
        "STA1 2024 1 1 0 0 20\nSTA1 2024 1 1 1 0 20\n",
    )
    .expect("write");
    let inp = dir.path().join("save.inp");
    let saving = mesh_model(gage, &format!("[FILES]\nSAVE RAINFALL rain.rff\n{MESH}"));
    std::fs::write(&inp, saving).expect("write");
    hydra_run().arg(&inp).assert().success();
    let cache = std::fs::read(dir.path().join("rain.rff")).expect("the cache was saved");

    let (inline, external) = run_mesh_inline_and_external(
        gage,
        "[FILES]\nUSE RAINFALL rain.rff\n",
        &[("rain.rff", &cache)],
    );
    assert!(inline == external, "the external mesh changed the results");
}
