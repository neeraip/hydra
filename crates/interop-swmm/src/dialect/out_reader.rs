//! Binary results reader (§14.9): the writer's other half, and the one
//! filesystem carve-out inside this engine.
//!
//! Results files can dwarf the model that produced them, so the reader
//! operates on an explicitly supplied path and seeks — metadata, one
//! period, one element's series, or a sequential scan visiting every
//! period once — rather than requiring the whole file in memory. Opening validates before serving: both magic numbers, the
//! version, the epilog's section positions against the actual file length,
//! and the stored error code. Values are served as stored, in the file's
//! declared unit system; the metadata carries everything a consumer needs
//! to interpret them.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use crate::dialect::options::FlowUnits;

/// §14.9: the predecessor's leading and trailing magic number.
///
/// Defined once, here, and imported by the writer. Each held its own copy,
/// and a change to either would have had this engine writing files its own
/// reader refuses, with nothing checking the two agreed.
pub(crate) const MAGIC: i32 = 516_114_522;
/// §14.9: the pinned predecessor's 5.2.4, encoded major·10⁴ + minor·10³ + patch.
pub(crate) const VERSION: i32 = 52_004;
/// Days between the predecessor's epoch (1899-12-30) and the civil epoch
/// (1970-01-01).
pub(crate) const EPOCH_OFFSET_DAYS: f64 = 25_569.0;
/// Identifier-length sanity bound: no real model carries kilobyte ids, and
/// the cap turns a corrupt length prefix into a refusal instead of an
/// attempted gigabyte allocation.
const MAX_ID_LEN: i32 = 1024;

/// Which record family an element's values live in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    Subcatchment,
    Node,
    Link,
}

/// Everything needed to locate and interpret the file's records, read once
/// at open (§14.9).
#[derive(Debug, Clone)]
pub struct OutMetadata {
    /// The file's declared flow-unit system; all stored values are in the
    /// user units this implies.
    pub flow_units: FlowUnits,
    /// Reported subcatchment identifiers, in record order.
    pub subcatchment_ids: Vec<String>,
    /// Reported node identifiers, in record order.
    pub node_ids: Vec<String>,
    /// Reported link identifiers, in record order.
    pub link_ids: Vec<String>,
    /// Pollutant identifiers, in stored order.
    pub pollutant_ids: Vec<String>,
    /// Per-pollutant concentration-unit codes (0 mg/L, 1 µg/L, 2 counts/L).
    pub pollutant_units: Vec<i32>,
    /// True instant of the first period record (Unix seconds) — the
    /// header's backdated start undone (§14.9).
    pub start_epoch_s: f64,
    /// Reporting interval (s).
    pub report_step_s: i32,
    /// Number of period records.
    pub n_periods: usize,
    /// Result variables per subcatchment (8 + pollutants).
    pub n_subcatch_vars: usize,
    /// Result variables per node (6 + pollutants).
    pub n_node_vars: usize,
    /// Result variables per link (5 + pollutants).
    pub n_link_vars: usize,
    /// Byte offset of the first period record.
    output_start: u64,
    /// Bytes per period record.
    record_bytes: u64,
}

impl OutMetadata {
    /// True instant of period `p` (Unix seconds).
    pub fn period_epoch_s(&self, p: usize) -> f64 {
        self.start_epoch_s + p as f64 * self.report_step_s as f64
    }

    /// System-series variables per period (fixed by the format).
    pub const N_SYSTEM_VARS: usize = 15;
}

/// One period's stored values, exactly as written (§14.9): element-major —
/// each element's variables are consecutive.
#[derive(Debug, Clone)]
pub struct PeriodRecord {
    /// The record's own timestamp (Unix seconds).
    pub epoch_s: f64,
    /// `n_subcatchments × n_subcatch_vars`, element-major.
    pub subcatchments: Vec<f32>,
    /// `n_nodes × n_node_vars`, element-major.
    pub nodes: Vec<f32>,
    /// `n_links × n_link_vars`, element-major.
    pub links: Vec<f32>,
    /// The fifteen system series.
    pub system: [f32; OutMetadata::N_SYSTEM_VARS],
}

/// One element's full time series: `vars[v][p]` is variable `v` at period
/// `p`, in the element kind's variable order.
#[derive(Debug, Clone)]
pub struct ElementSeries {
    /// Record timestamps (Unix seconds), one per period.
    pub epochs_s: Vec<f64>,
    /// Variable-major series values.
    pub vars: Vec<Vec<f32>>,
}

fn read_i32(f: &mut impl Read) -> Result<i32, String> {
    let mut b = [0u8; 4];
    f.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(i32::from_le_bytes(b))
}

fn read_f64(f: &mut impl Read) -> Result<f64, String> {
    let mut b = [0u8; 8];
    f.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(f64::from_le_bytes(b))
}

fn read_f32_vec(f: &mut File, n: usize) -> Result<Vec<f32>, String> {
    let mut bytes = vec![0u8; n * 4];
    f.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect())
}

fn read_id(f: &mut impl Read) -> Result<String, String> {
    let len = read_i32(f)?;
    if !(0..=MAX_ID_LEN).contains(&len) {
        return Err(format!("implausible identifier length {len}"));
    }
    let mut bytes = vec![0u8; len as usize];
    f.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| "identifier is not valid UTF-8".to_string())
}

/// Open and validate a results file, returning its metadata (§14.9).
///
/// Refuses — with a message naming what failed — a file whose magic
/// numbers, version, or error code are wrong, or whose epilog geometry
/// does not tile the actual file length.
pub fn read_metadata(path: &Path) -> Result<OutMetadata, String> {
    let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    metadata_from(f, len)
}

/// [`read_metadata`] over any source `len` bytes long.
///
/// Buffered: the identifier tables are two short reads per element, and a
/// system call for each took 56 ms on a 46,000-node file.
fn metadata_from(source: impl Read + Seek, len: u64) -> Result<OutMetadata, String> {
    let mut f = BufReader::new(source);
    if len < 24 + 28 {
        return Err(format!(
            "file is too short ({len} bytes) to be a results file"
        ));
    }

    // ── Epilog: six ints, located from the end ──────────────────────────
    f.seek(SeekFrom::End(-24)).map_err(|e| e.to_string())?;
    let id_start = read_i32(&mut f)?;
    let input_start = read_i32(&mut f)?;
    let output_start = read_i32(&mut f)?;
    let n_periods = read_i32(&mut f)?;
    let error_code = read_i32(&mut f)?;
    let tail_magic = read_i32(&mut f)?;
    if tail_magic != MAGIC {
        return Err(format!(
            "trailing magic number is {tail_magic}, not {MAGIC}"
        ));
    }
    if error_code != 0 {
        return Err(format!(
            "the run that wrote this file recorded error code {error_code}"
        ));
    }
    if n_periods < 0
        || id_start < 28
        || input_start < id_start
        || output_start < input_start
        || output_start as u64 > len
    {
        return Err("epilog section positions do not fit the file".to_string());
    }

    // ── Header ──────────────────────────────────────────────────────────
    f.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let magic = read_i32(&mut f)?;
    if magic != MAGIC {
        return Err(format!("leading magic number is {magic}, not {MAGIC}"));
    }
    let version = read_i32(&mut f)?;
    if version != VERSION {
        return Err(format!(
            "results version {version} is not the supported {VERSION}"
        ));
    }
    let flow_units_code = read_i32(&mut f)?;
    let flow_units = FlowUnits::from_code(flow_units_code)
        .ok_or_else(|| format!("unknown flow-units code {flow_units_code}"))?;
    let n_subcatch = read_count(&mut f, "subcatchment")?;
    let n_nodes = read_count(&mut f, "node")?;
    let n_links = read_count(&mut f, "link")?;
    let n_pollut = read_count(&mut f, "pollutant")?;

    // ── Identifier tables ───────────────────────────────────────────────
    let subcatchment_ids = read_ids(&mut f, n_subcatch)?;
    let node_ids = read_ids(&mut f, n_nodes)?;
    let link_ids = read_ids(&mut f, n_links)?;
    let pollutant_ids = read_ids(&mut f, n_pollut)?;
    let mut pollutant_units = Vec::with_capacity(n_pollut);
    for _ in 0..n_pollut {
        pollutant_units.push(read_i32(&mut f)?);
    }

    // ── Reporting clock: fixed distance back from the records ───────────
    let n_subcatch_vars = 8 + n_pollut;
    let n_node_vars = 6 + n_pollut;
    let n_link_vars = 5 + n_pollut;
    f.seek(SeekFrom::Start(output_start as u64 - 12))
        .map_err(|e| e.to_string())?;
    let stored_start_days = read_f64(&mut f)?;
    let report_step_s = read_i32(&mut f)?;
    if report_step_s <= 0 {
        return Err(format!("implausible report step {report_step_s} s"));
    }

    // ── Geometry: records must tile the file exactly ────────────────────
    let record_bytes = 8 + 4
        * (n_subcatch * n_subcatch_vars
            + n_nodes * n_node_vars
            + n_links * n_link_vars
            + OutMetadata::N_SYSTEM_VARS) as u64;
    let expected = output_start as u64 + n_periods as u64 * record_bytes + 24;
    if expected != len {
        return Err(format!(
            "file length {len} does not match {n_periods} period records of \
             {record_bytes} bytes (expected {expected})"
        ));
    }

    // The header start is backdated one period (§14.9): undo it so served
    // times are true record instants.
    let start_epoch_s = (stored_start_days - EPOCH_OFFSET_DAYS) * 86_400.0 + report_step_s as f64;

    Ok(OutMetadata {
        flow_units,
        subcatchment_ids,
        node_ids,
        link_ids,
        pollutant_ids,
        pollutant_units,
        start_epoch_s,
        report_step_s,
        n_periods: n_periods as usize,
        n_subcatch_vars,
        n_node_vars,
        n_link_vars,
        output_start: output_start as u64,
        record_bytes,
    })
}

fn read_count(f: &mut impl Read, what: &str) -> Result<usize, String> {
    let n = read_i32(f)?;
    if !(0..=10_000_000).contains(&n) {
        return Err(format!("implausible {what} count {n}"));
    }
    Ok(n as usize)
}

fn read_ids(f: &mut impl Read, n: usize) -> Result<Vec<String>, String> {
    let mut ids = Vec::with_capacity(n);
    for _ in 0..n {
        ids.push(read_id(f)?);
    }
    Ok(ids)
}

/// Read one period record from the current file position.
fn read_record(f: &mut File, meta: &OutMetadata) -> Result<PeriodRecord, String> {
    let date_days = read_f64(f)?;
    let subcatchments = read_f32_vec(f, meta.subcatchment_ids.len() * meta.n_subcatch_vars)?;
    let nodes = read_f32_vec(f, meta.node_ids.len() * meta.n_node_vars)?;
    let links = read_f32_vec(f, meta.link_ids.len() * meta.n_link_vars)?;
    let sys = read_f32_vec(f, OutMetadata::N_SYSTEM_VARS)?;
    let mut system = [0f32; OutMetadata::N_SYSTEM_VARS];
    system.copy_from_slice(&sys);
    Ok(PeriodRecord {
        epoch_s: (date_days - EPOCH_OFFSET_DAYS) * 86_400.0,
        subcatchments,
        nodes,
        links,
        system,
    })
}

/// Read one period record (§14.9). `period` is 0-based.
pub fn read_period(path: &Path, meta: &OutMetadata, period: usize) -> Result<PeriodRecord, String> {
    if period >= meta.n_periods {
        return Err(format!(
            "period {period} is out of range (file has {})",
            meta.n_periods
        ));
    }
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.seek(SeekFrom::Start(
        meta.output_start + period as u64 * meta.record_bytes,
    ))
    .map_err(|e| e.to_string())?;
    read_record(&mut f, meta)
}

/// Fold every period record through `f` in order — one sequential pass
/// over the file with a single handle (§14.9). Period records tile the
/// output section exactly (validated at open), so the scan reads them
/// back to back without reseeking.
pub fn scan_periods(
    path: &Path,
    meta: &OutMetadata,
    mut f: impl FnMut(usize, &PeriodRecord),
) -> Result<(), String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    file.seek(SeekFrom::Start(meta.output_start))
        .map_err(|e| e.to_string())?;
    for p in 0..meta.n_periods {
        let rec = read_record(&mut file, meta)?;
        f(p, &rec);
    }
    Ok(())
}

/// Read one element's full time series with one seek per period (§14.9).
/// `index` addresses the metadata's id list for `kind`.
pub fn read_element_series(
    path: &Path,
    meta: &OutMetadata,
    kind: ElementKind,
    index: usize,
) -> Result<ElementSeries, String> {
    let n_sub = meta.subcatchment_ids.len();
    let n_nodes = meta.node_ids.len();
    let n_links = meta.link_ids.len();
    let (count, n_vars, base) = match kind {
        ElementKind::Subcatchment => (n_sub, meta.n_subcatch_vars, 0),
        ElementKind::Node => (n_nodes, meta.n_node_vars, n_sub * meta.n_subcatch_vars),
        ElementKind::Link => (
            n_links,
            meta.n_link_vars,
            n_sub * meta.n_subcatch_vars + n_nodes * meta.n_node_vars,
        ),
    };
    if index >= count {
        return Err(format!("element index {index} is out of range ({count})"));
    }
    let offset_in_record = 8 + 4 * (base + index * n_vars) as u64;

    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut epochs_s = Vec::with_capacity(meta.n_periods);
    let mut vars: Vec<Vec<f32>> = vec![Vec::with_capacity(meta.n_periods); n_vars];
    for p in 0..meta.n_periods {
        let record = meta.output_start + p as u64 * meta.record_bytes;
        f.seek(SeekFrom::Start(record)).map_err(|e| e.to_string())?;
        let date_days = read_f64(&mut f)?;
        epochs_s.push((date_days - EPOCH_OFFSET_DAYS) * 86_400.0);
        f.seek(SeekFrom::Start(record + offset_in_record))
            .map_err(|e| e.to_string())?;
        let values = read_f32_vec(&mut f, n_vars)?;
        for (v, value) in values.into_iter().enumerate() {
            vars[v].push(value);
        }
    }
    Ok(ElementSeries { epochs_s, vars })
}

// ═══════════════════════════════════════════════════════════════════
// §14.16: the overland results stream's reader — the same carve-out,
// for the same reason: a mesh run's results dwarf everything else the
// run owns, so this reader seeks an explicitly supplied path.
// ═══════════════════════════════════════════════════════════════════

use crate::dialect::overland_out::{
    header_has_constituents, header_len, ledger_terms, record_len, LedgerRow, MAGIC as OV_MAGIC,
    VERSION as OV_VERSION,
};

fn ov_read_u32(f: &mut File) -> Result<u32, String> {
    let mut b = [0u8; 4];
    f.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(b))
}

fn ov_read_f64(f: &mut File) -> Result<f64, String> {
    let mut b = [0u8; 8];
    f.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(f64::from_le_bytes(b))
}

fn ov_read_f32(f: &mut File) -> Result<f32, String> {
    let mut b = [0u8; 4];
    f.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(f32::from_le_bytes(b))
}

/// `n` bytes in one read, for the two places that consume a whole
/// section: the header's geometry and a record.
///
/// The scalar readers above cost a syscall each, which is nothing for
/// the dozen fields of a header and everything for a mesh: at 7,500
/// cells, reading the geometry a field at a time took 12.7 ms and a
/// record 11.0 ms, and the canvas asks for a record on every timeline
/// step. Same shape as `read_f32_vec`, which the §14.9 reader has
/// always used for the same reason.
fn ov_read_block(f: &mut File, n: usize) -> Result<Vec<u8>, String> {
    let mut b = vec![0u8; n];
    f.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

/// The `i`th little-endian f32 of a block.
fn le_f32(b: &[u8], i: usize) -> f32 {
    let at = 4 * i;
    f32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The `i`th little-endian u32 of a block.
fn le_u32(b: &[u8], i: usize) -> u32 {
    let at = 4 * i;
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The `i`th little-endian f64 of a block.
fn le_f64(b: &[u8], i: usize) -> f64 {
    let at = 8 * i;
    f64::from_le_bytes([
        b[at],
        b[at + 1],
        b[at + 2],
        b[at + 3],
        b[at + 4],
        b[at + 5],
        b[at + 6],
        b[at + 7],
    ])
}

/// One §14.16 record: an instant's whole surface.
#[derive(Debug, Clone)]
pub struct OverlandRecord {
    /// Run time (s).
    pub t: f64,
    /// Per cell: depth (m), surface elevation (m), velocity u, v (m/s).
    pub cells: Vec<[f32; 4]>,
    /// Per coupling point: exchange rate (m³/s, positive draining).
    pub exchange: Vec<f32>,
    /// The §15.8 ledger, cumulative (m³).
    pub ledger: LedgerRow,
    /// §15.11 per constituent: each cell's concentration, and the mesh
    /// mass ledger row (initial, runoff in, junction spill in, outfall
    /// injection in, junction drainage out, outfall withdrawal out,
    /// boundary out, infiltration out, reacted, final, error).
    pub constituents: Vec<(Vec<f32>, [f64; 11])>,
}

/// An open §14.16 overland results file: header held, records served
/// by seeking.
#[derive(Debug)]
pub struct OverlandResults {
    path: std::path::PathBuf,
    /// Vertex positions and elevations (m).
    pub verts: Vec<(f64, f64, f64)>,
    /// Cell vertex triples.
    pub cells: Vec<[u32; 3]>,
    /// Each coupling point's cell.
    pub point_cells: Vec<u32>,
    /// The reporting clock: start epoch (s), report step (s), first
    /// instant's run time (s).
    pub start_epoch: f64,
    pub report_step: f64,
    pub first_report_t: f64,
    /// Record count from the epilog.
    pub periods: usize,
    /// The ledger width the file's version carries (§14.16).
    ledger_terms: usize,
    /// §15.11: constituents carried per record (version 3).
    pub constituents: usize,
    records_at: u64,
}

impl OverlandResults {
    /// Open and validate: both magic numbers, the version, and that
    /// header, fixed-size records and epilog tile the file exactly. A
    /// file without its epilog is a run that did not finish, refused
    /// as such rather than served as complete.
    pub fn open(path: &Path) -> Result<OverlandResults, String> {
        let ctx = |e: String| format!("{}: {e}", path.display());
        let mut f = File::open(path).map_err(|e| ctx(e.to_string()))?;
        let len = f.metadata().map_err(|e| ctx(e.to_string()))?.len();
        if ov_read_u32(&mut f).map_err(ctx)? != OV_MAGIC {
            return Err(format!("{}: not an overland results file", path.display()));
        }
        let version = ov_read_u32(&mut f).map_err(ctx)?;
        let Some(terms) = ledger_terms(version) else {
            return Err(format!(
                "{}: overland results version {version}, this reader serves up to {OV_VERSION}",
                path.display()
            ));
        };
        let nv = ov_read_u32(&mut f).map_err(ctx)? as usize;
        let nc = ov_read_u32(&mut f).map_err(ctx)? as usize;
        let np = ov_read_u32(&mut f).map_err(ctx)? as usize;
        let nq = if header_has_constituents(version) {
            ov_read_u32(&mut f).map_err(ctx)? as usize
        } else {
            0
        };
        let start_epoch = ov_read_f64(&mut f).map_err(ctx)?;
        let report_step = ov_read_f64(&mut f).map_err(ctx)?;
        let first_report_t = ov_read_f64(&mut f).map_err(ctx)?;
        let head = header_len(nv, nc, np, header_has_constituents(version));
        let rec = record_len(nc, np, terms, nq);
        if len < head + 8 {
            return Err(format!(
                "{}: the run this file records did not finish (no epilog)",
                path.display()
            ));
        }
        // Epilog: record count then the closing magic.
        f.seek(SeekFrom::End(-8)).map_err(|e| ctx(e.to_string()))?;
        let mut b = [0u8; 4];
        f.read_exact(&mut b).map_err(|e| ctx(e.to_string()))?;
        let periods = i32::from_le_bytes(b);
        if ov_read_u32(&mut f).map_err(ctx)? != OV_MAGIC {
            return Err(format!(
                "{}: the run this file records did not finish (no epilog)",
                path.display()
            ));
        }
        if periods < 0 || head + rec * periods as u64 + 8 != len {
            return Err(format!(
                "{}: header, records and epilog do not tile the file",
                path.display()
            ));
        }
        // The geometry, read once — and in one read: it is the bulk of
        // the header, and a mesh has as many fields as it has cells.
        // The fixed prefix: magic, version, the counts (four of them
        // since version 3), and the clock.
        let prefix = 4 * 5
            + if header_has_constituents(version) {
                4
            } else {
                0
            }
            + 8 * 3;
        f.seek(SeekFrom::Start(prefix as u64))
            .map_err(|e| ctx(e.to_string()))?;
        let geom = ov_read_block(&mut f, 24 * nv + 12 * nc + 4 * np).map_err(ctx)?;
        let verts = (0..nv)
            .map(|i| {
                (
                    le_f64(&geom, 3 * i),
                    le_f64(&geom, 3 * i + 1),
                    le_f64(&geom, 3 * i + 2),
                )
            })
            .collect();
        let tris = &geom[24 * nv..];
        let cells = (0..nc)
            .map(|i| {
                [
                    le_u32(tris, 3 * i),
                    le_u32(tris, 3 * i + 1),
                    le_u32(tris, 3 * i + 2),
                ]
            })
            .collect();
        let points = &tris[12 * nc..];
        let point_cells = (0..np).map(|i| le_u32(points, i)).collect();
        Ok(OverlandResults {
            ledger_terms: terms,
            constituents: nq,
            path: path.to_path_buf(),
            verts,
            cells,
            point_cells,
            start_epoch,
            report_step,
            first_report_t,
            periods: periods as usize,
            records_at: head,
        })
    }

    /// One record, by index.
    pub fn record(&self, i: usize) -> Result<OverlandRecord, String> {
        if i >= self.periods {
            return Err(format!(
                "{}: record {i} of {}",
                self.path.display(),
                self.periods
            ));
        }
        let ctx = |e: String| format!("{}: {e}", self.path.display());
        let mut f = File::open(&self.path).map_err(|e| ctx(e.to_string()))?;
        let (nc, np) = (self.cells.len(), self.point_cells.len());
        f.seek(SeekFrom::Start(
            self.records_at + record_len(nc, np, self.ledger_terms, self.constituents) * i as u64,
        ))
        .map_err(|e| ctx(e.to_string()))?;
        // One read, then decode: a record is one f64 and four f32 per
        // cell, and the canvas asks for a whole one on every step.
        let block = ov_read_block(
            &mut f,
            record_len(nc, np, self.ledger_terms, self.constituents) as usize,
        )
        .map_err(ctx)?;
        let t = le_f64(&block, 0);
        let vals = &block[8..];
        let cells = (0..nc)
            .map(|i| {
                [
                    le_f32(vals, 4 * i),
                    le_f32(vals, 4 * i + 1),
                    le_f32(vals, 4 * i + 2),
                    le_f32(vals, 4 * i + 3),
                ]
            })
            .collect();
        let ex = &vals[16 * nc..];
        let exchange = (0..np).map(|i| le_f32(ex, i)).collect();
        let led = &ex[4 * np..];
        let mut ledger = [0.0f64; LedgerRow::TERMS];
        for (i, v) in ledger.iter_mut().enumerate().take(self.ledger_terms) {
            *v = le_f64(led, i);
        }
        let mut rest = &led[8 * self.ledger_terms..];
        let mut constituents = Vec::with_capacity(self.constituents);
        for _ in 0..self.constituents {
            let conc = (0..nc).map(|i| le_f32(rest, i)).collect();
            let ml = &rest[4 * nc..];
            let mut row = [0.0f64; 11];
            for (i, v) in row.iter_mut().enumerate() {
                *v = le_f64(ml, i);
            }
            constituents.push((conc, row));
            rest = &ml[8 * 11..];
        }
        Ok(OverlandRecord {
            t,
            cells,
            exchange,
            ledger: LedgerRow::from_array(ledger),
            constituents,
        })
    }

    /// One cell's series across every record: (t, depth, surface
    /// elevation, u, v).
    pub fn cell_series(&self, ci: usize) -> Result<Vec<(f64, [f32; 4])>, String> {
        let (nc, np) = (self.cells.len(), self.point_cells.len());
        if ci >= nc {
            return Err(format!("{}: cell {ci} of {nc}", self.path.display()));
        }
        let ctx = |e: String| format!("{}: {e}", self.path.display());
        let mut f = File::open(&self.path).map_err(|e| ctx(e.to_string()))?;
        let rec = record_len(nc, np, self.ledger_terms, self.constituents);
        let mut out = Vec::with_capacity(self.periods);
        for i in 0..self.periods {
            let at = self.records_at + rec * i as u64;
            f.seek(SeekFrom::Start(at))
                .map_err(|e| ctx(e.to_string()))?;
            let t = ov_read_f64(&mut f).map_err(ctx)?;
            f.seek(SeekFrom::Start(at + 8 + 16 * ci as u64))
                .map_err(|e| ctx(e.to_string()))?;
            let mut c = [0.0f32; 4];
            for v in &mut c {
                *v = ov_read_f32(&mut f).map_err(ctx)?;
            }
            out.push((t, c));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod format_identifier_tests {
    use super::*;

    /// §14.9 states the magic and the version; the version is the pinned
    /// predecessor's 5.2.4 under its own encoding, so it is asserted as that
    /// arithmetic rather than as a number copied from itself.
    #[test]
    fn the_results_file_identifiers_are_the_ones_the_spec_states() {
        assert_eq!(516_114_522, MAGIC);
        assert_eq!(5 * 10_000 + 2 * 1_000 + 4, VERSION);
    }

    /// The epoch offset is a fact about two dates, and is checked as one:
    /// days from 1899-12-30 to 1970-01-01, counted through the civil
    /// calendar rather than written down.
    #[test]
    fn the_epoch_offset_is_the_distance_between_the_two_epochs() {
        fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
            let y = if m <= 2 { y - 1 } else { y };
            let era = y.div_euclid(400);
            let yoe = y - era * 400;
            let mp = (m + 9) % 12;
            let doy = (153 * mp + 2) / 5 + d - 1;
            let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
            era * 146_097 + doe - 719_468
        }
        let offset = days_from_civil(1970, 1, 1) - days_from_civil(1899, 12, 30);
        assert_eq!(offset as f64, EPOCH_OFFSET_DAYS);
    }
}

#[cfg(test)]
mod metadata_read_tests {
    use super::*;
    use std::io::Cursor;

    /// A source that counts the reads made of it.
    struct Counting<'a> {
        inner: Cursor<&'a [u8]>,
        reads: &'a mut usize,
    }

    impl Read for Counting<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            *self.reads += 1;
            self.inner.read(buf)
        }
    }

    impl Seek for Counting<'_> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    /// §14.9: reading the metadata does not cost a file read per
    /// identifier, and what it returns is what the file holds.
    #[test]
    fn metadata_is_not_read_one_field_at_a_time() {
        let ids: Vec<String> = (0..5_000).map(|i| format!("N{i}")).collect();
        let mut b: Vec<u8> = Vec::new();
        for v in [MAGIC, VERSION, 0, 0, ids.len() as i32, 0, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for id in &ids {
            b.extend_from_slice(&(id.len() as i32).to_le_bytes());
            b.extend_from_slice(id.as_bytes());
        }
        let input_start = b.len() as i32;
        b.extend_from_slice(&EPOCH_OFFSET_DAYS.to_le_bytes());
        b.extend_from_slice(&300i32.to_le_bytes());
        let output_start = b.len() as i32;
        for v in [28, input_start, output_start, 0, 0, MAGIC] {
            b.extend_from_slice(&v.to_le_bytes());
        }

        let mut reads = 0;
        let source = Counting {
            inner: Cursor::new(&b),
            reads: &mut reads,
        };
        let meta = metadata_from(source, b.len() as u64).expect("a valid file");
        assert_eq!(meta.node_ids, ids);
        assert_eq!(meta.report_step_s, 300);
        assert_eq!(meta.start_epoch_s, 300.0);
        assert!(reads < 100, "{reads} reads for {} bytes", b.len());
    }
}

#[cfg(test)]
mod sidecar_version_tests {
    use super::*;

    /// A §14.16 file with no geometry and one record, in the version
    /// given, its ledger terms 1.0, 2.0, …, and — from version 3 — `nq`
    /// constituents whose mass ledgers are 100.0, 101.0, ….
    fn sidecar(version: u32, terms: usize, nq: usize) -> std::path::PathBuf {
        let mut b: Vec<u8> = Vec::new();
        b.extend_from_slice(&OV_MAGIC.to_le_bytes());
        b.extend_from_slice(&version.to_le_bytes());
        for n in [0u32, 0, 0] {
            b.extend_from_slice(&n.to_le_bytes());
        }
        if header_has_constituents(version) {
            b.extend_from_slice(&(nq as u32).to_le_bytes());
        }
        for f in [0.0f64, 300.0, 0.0] {
            b.extend_from_slice(&f.to_le_bytes());
        }
        b.extend_from_slice(&0.0f64.to_le_bytes());
        for i in 0..terms {
            b.extend_from_slice(&((i + 1) as f64).to_le_bytes());
        }
        for _ in 0..nq {
            for i in 0..11 {
                b.extend_from_slice(&((100 + i) as f64).to_le_bytes());
            }
        }
        b.extend_from_slice(&1i32.to_le_bytes());
        b.extend_from_slice(&OV_MAGIC.to_le_bytes());
        // Unique per process and per call; the wall clock is off limits
        // to the engine build these sources are mounted into.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut path = std::env::temp_dir();
        path.push(format!(
            "hydra-sidecar-v{version}-{}-{n}.2d.out",
            std::process::id()
        ));
        std::fs::write(&path, b).expect("write");
        path
    }

    /// §14.16: a version-1 file (eleven ledger terms) still opens, its
    /// twelfth term read as zero and no constituents; version 2 carries
    /// all twelve; version 3 adds the constituent count and blocks; a
    /// version this reader does not know is refused.
    #[test]
    fn every_written_sidecar_version_reads_and_an_unknown_one_is_refused() {
        let v1 = sidecar(1, 11, 0);
        let r = OverlandResults::open(&v1).expect("v1 opens");
        let rec = r.record(0).expect("record");
        assert_eq!(rec.ledger.storage, 1.0);
        assert_eq!(rec.ledger.error, 11.0);
        assert_eq!(rec.ledger.runoff_in, 0.0, "version 1 had no runoff term");
        assert!(rec.constituents.is_empty());
        let _ = std::fs::remove_file(v1);

        let v2 = sidecar(2, 12, 0);
        let r = OverlandResults::open(&v2).expect("v2 opens");
        assert_eq!(r.record(0).expect("record").ledger.runoff_in, 12.0);
        assert_eq!(r.constituents, 0);
        let _ = std::fs::remove_file(v2);

        let v3 = sidecar(3, 12, 2);
        let r = OverlandResults::open(&v3).expect("v3 opens");
        assert_eq!(r.constituents, 2);
        let rec = r.record(0).expect("record");
        assert_eq!(rec.ledger.runoff_in, 12.0);
        assert_eq!(rec.constituents.len(), 2);
        assert_eq!(rec.constituents[1].1[0], 100.0, "initial mass");
        assert_eq!(rec.constituents[1].1[10], 110.0, "error term");
        let _ = std::fs::remove_file(v3);

        let v4 = sidecar(4, 12, 0);
        let err = OverlandResults::open(&v4).expect_err("unknown version");
        assert!(err.contains("version 4"), "{err}");
        let _ = std::fs::remove_file(v4);
    }
}
