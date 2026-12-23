//! §12.2 and §12.3 for a mesh run's two results streams: the network
//! results outlive a failure of the surface results, and a resumed run's
//! sidecar says truthfully which instant it begins at.

use std::io::{BufWriter, Error, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use hydra_engine_uds::simulation::engine::Simulation;
use hydra_interop_swmm::out_reader::{read_metadata, OverlandResults};
use hydra_interop_swmm::session;

/// Rain on a two-cell mesh over a coupled junction, reporting every five
/// minutes for half an hour: six instants in each stream.
const MODEL: &str = "\
[OPTIONS]
FLOW_UNITS    CMS
START_DATE    06/01/2024
START_TIME    00:00
END_DATE      06/01/2024
END_TIME      00:30
ROUTING_STEP  5
REPORT_STEP   0:05:00

[RAINGAGES]
RG1  INTENSITY  0:05  1.0  TIMESERIES  TS1

[TIMESERIES]
TS1  0:00  50.0
TS1  0:30  50.0

[JUNCTIONS]
J1  100.0  2.0

[OUTFALLS]
O1  99.0  FREE

[CONDUITS]
C1  J1  O1  100  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  0.5  0  0  0

[2D_OPTIONS]
RAINFALL_MODE  SYSTEM

[2D_VERTICES]
0  0  102.0
1  0  102.0
1  1  102.0
0  1  102.0

[2D_TRIANGLES]
0  1  2  0.05
0  2  3  0.05

[2D_VERTEX_NODE_MAP]
0  J1  0.65  0.05
";

const STEP: f64 = 300.0;

fn open() -> Simulation {
    session::open(MODEL).expect("open").0
}

/// A destination a test can read back, which refuses every write once it
/// holds `room` bytes.
#[derive(Clone)]
struct Disk {
    held: Arc<Mutex<Vec<u8>>>,
    room: usize,
    why: &'static str,
}

impl Disk {
    fn with_room(room: usize, why: &'static str) -> Self {
        Disk {
            held: Arc::default(),
            room,
            why,
        }
    }

    fn endless() -> Self {
        Self::with_room(usize::MAX, "")
    }

    fn bytes(&self) -> Vec<u8> {
        self.held.lock().expect("lock").clone()
    }
}

impl Write for Disk {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let mut held = self.held.lock().expect("lock");
        if b.len() > self.room - held.len() {
            return Err(Error::other(self.why));
        }
        held.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A file under the system's temporary directory, removed on drop.
struct Temp(PathBuf);

impl Temp {
    fn new(kind: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        Temp(std::env::temp_dir().join(format!(
            "hydra-surface-results-{}-{n}.{kind}",
            std::process::id()
        )))
    }

    fn create(&self) -> Box<std::fs::File> {
        Box::new(std::fs::File::create(&self.0).expect("create"))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Run to the end with both streams attached.
fn run_into(net: Box<dyn Write + Send>, surface: Box<dyn Write + Send>) -> Simulation {
    let mut sim = open();
    session::begin_results(&mut sim, net, false).expect("begin");
    session::begin_overland_results(&mut sim, surface).expect("begin surface");
    sim.run();
    sim
}

/// The network results of a run that met no failure at all.
fn sound_network_results() -> Vec<u8> {
    let net = Disk::endless();
    run_into(Box::new(net.clone()), Box::new(std::io::sink()))
        .finish_results()
        .expect("finish");
    net.bytes()
}

/// The two moments a surface write can fail: while the run is going, and
/// when a buffered destination is flushed at the end.
fn failing_surfaces() -> [(&'static str, Box<dyn Write + Send>); 2] {
    // Room for the header and nothing after it.
    let header = Disk::endless();
    session::begin_overland_results(&mut open(), Box::new(header.clone())).expect("begin");
    let why = "surface disk full";
    [
        (
            "append",
            Box::new(Disk::with_room(header.bytes().len(), why)),
        ),
        (
            "finish",
            Box::new(BufWriter::with_capacity(1 << 20, Disk::with_room(0, why))),
        ),
    ]
}

/// §12.2: a caller that asks only whether the results were written is
/// still told they were not, and the network results are complete.
#[test]
fn a_surface_write_failure_leaves_the_network_results_finished() {
    let want = sound_network_results();
    for (when, surface) in failing_surfaces() {
        let net = Disk::endless();
        let mut sim = run_into(Box::new(net.clone()), surface);
        let err = sim.finish_results().expect_err(when);
        assert!(
            err.to_string().contains("surface disk full"),
            "{when}: {err}"
        );
        assert!(
            net.bytes() == want,
            "{when}: the network results were not finished"
        );
    }
}

/// §12.2: a caller that asks about each stream learns which one failed.
#[test]
fn each_stream_reports_its_own_failure() {
    let want = sound_network_results();
    for (when, surface) in failing_surfaces() {
        let net = Disk::endless();
        let ended = run_into(Box::new(net.clone()), surface).finish_results_each();
        assert!(ended.network.is_ok(), "{when}: {:?}", ended.network);
        assert!(ended.surface.is_err(), "{when}: the failure went unsaid");
        assert!(net.bytes() == want, "{when}: network results unfinished");
    }

    // The other way round, a network failure costs the surface nothing.
    let net = || BufWriter::with_capacity(1 << 20, Disk::with_room(0, "network disk full"));
    let surface = Temp::new("2d.out");
    let ended = run_into(Box::new(net()), surface.create()).finish_results_each();
    assert!(ended.network.is_err() && ended.surface.is_ok(), "{ended:?}");
    let s = OverlandResults::open(&surface.0).expect("surface results");
    assert_eq!(s.periods, 6);

    // Both: neither hides the other, and the single answer is the network's.
    for (when, surface) in failing_surfaces() {
        let ended = run_into(Box::new(net()), surface).finish_results_each();
        assert!(ended.network.is_err() && ended.surface.is_err(), "{when}");
    }
    for (when, surface) in failing_surfaces() {
        let err = run_into(Box::new(net()), surface)
            .finish_results()
            .expect_err(when);
        assert!(
            err.to_string().contains("network disk full"),
            "{when}: {err}"
        );
    }
}

/// §12.3: a resumed run's sidecar begins at the resume's first reporting
/// instant and its header says so, while the network results hold every
/// instant from the start of the run.
#[test]
fn a_resumed_sidecar_states_the_instant_it_begins_at() {
    let mut first = open();
    while first.snapshots.len() < 3 {
        assert!(first.step(), "the run ended early");
    }
    let mut cp = Vec::new();
    first.save_checkpoint(&mut cp).expect("checkpoint");

    let (net, surface) = (Temp::new("out"), Temp::new("2d.out"));
    let mut resumed = open();
    resumed.load_checkpoint(&cp).expect("restore");
    session::begin_results(&mut resumed, net.create(), true).expect("begin");
    session::begin_overland_results(&mut resumed, surface.create()).expect("begin surface");
    resumed.run();
    resumed.finish_results().expect("finish");

    let n = read_metadata(&net.0).expect("network results");
    let s = OverlandResults::open(&surface.0).expect("surface results");
    assert_eq!(n.n_periods, 6, "the network results hold the whole run");
    assert_eq!(s.periods, 3, "the sidecar holds the resumed part");
    assert_eq!(s.record(0).expect("record").t, 4.0 * STEP);
    assert_eq!(s.first_report_t, 4.0 * STEP, "the header's first instant");

    // What the header is for: the two files line up by time, whatever
    // index each gives the instant.
    for i in 0..s.periods {
        let t = s.first_report_t + i as f64 * s.report_step;
        assert_eq!(s.record(i).expect("record").t, t);
        let p = ((s.start_epoch + t - n.period_epoch_s(0)) / s.report_step).round() as usize;
        assert_eq!(p, i + 3, "the network period showing the same instant");
    }
}

/// An uninterrupted run's two files begin together.
#[test]
fn an_uninterrupted_sidecar_begins_with_the_network_results() {
    let surface = Temp::new("2d.out");
    run_into(Box::new(std::io::sink()), surface.create())
        .finish_results()
        .expect("finish");
    let s = OverlandResults::open(&surface.0).expect("surface results");
    assert_eq!(s.periods, 6);
    assert_eq!(s.first_report_t, STEP);
    assert_eq!(s.record(0).expect("record").t, STEP);
}

/// §12.3: a run resumed after its last reporting instant has nothing left
/// to record, and its sidecar is finished and empty rather than refused.
#[test]
fn a_run_resumed_after_its_last_instant_leaves_an_empty_sidecar() {
    let mut first = open();
    while first.snapshots.len() < 6 {
        assert!(first.step(), "the run ended early");
    }
    let mut cp = Vec::new();
    first.save_checkpoint(&mut cp).expect("checkpoint");

    let (net, surface) = (Temp::new("out"), Temp::new("2d.out"));
    let mut resumed = open();
    resumed.load_checkpoint(&cp).expect("restore");
    session::begin_results(&mut resumed, net.create(), true).expect("begin");
    session::begin_overland_results(&mut resumed, surface.create()).expect("begin surface");
    resumed.run();
    resumed.finish_results().expect("finish");

    assert_eq!(read_metadata(&net.0).expect("network results").n_periods, 6);
    let s = OverlandResults::open(&surface.0).expect("surface results");
    assert_eq!(s.periods, 0);
    assert!(s.record(0).is_err(), "there is no first record to read");
}
