//! Opening, feeding and draining a session through the SWMM dialect
//! (§12.1, §14.8, §14.9): the text-taking surface the engine no longer
//! has, recomposed over its public data API.
//!
//! Everything here parses text into engine data or renders engine data
//! into the predecessor's formats. Callers own reading and writing
//! bytes; the engine owns meaning.

use crate::engine_api::model::validate::ValidationDiagnostic;
use crate::engine_api::model::DailyClimate;
use crate::engine_api::simulation::engine::{OpenError as BuildError, Simulation};
use crate::engine_api::simulation::records::{RainReading, RainRecords};

use crate::dialect::survey::{Diagnostic, DiagnosticKind};

/// Why a model failed to open: refused by this dialect's parsing, or by
/// the engine building the session from the parsed model.
#[derive(Debug)]
pub enum OpenError {
    /// The file was refused by parsing; the diagnostics say where.
    Parse(Vec<Diagnostic>),
    /// The engine refused the parsed model; §14.7 validation, the
    /// router, the surface, controls, transport, or the overland mesh
    /// say why.
    Build(BuildError),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Parse(diags) => {
                let shown = diags
                    .iter()
                    .find(|d| d.kind.is_error())
                    .or(diags.first())
                    .map(|d| d.to_string())
                    .unwrap_or_default();
                let errors = diags.iter().filter(|d| d.kind.is_error()).count();
                if errors > 1 {
                    write!(
                        f,
                        "the model was refused by parsing: {shown} (and {} more findings)",
                        errors - 1
                    )
                } else {
                    write!(f, "the model was refused by parsing: {shown}")
                }
            }
            OpenError::Build(e) => write!(f, "{e}"),
        }
    }
}

impl From<BuildError> for OpenError {
    fn from(e: BuildError) -> OpenError {
        OpenError::Build(e)
    }
}

type Opened = (Simulation, Vec<Diagnostic>, Vec<ValidationDiagnostic>);

/// The contents of every auxiliary file a model may need at load
/// (§12.1), for [`open_with_auxiliaries`]. The caller owns reading them.
///
/// Fill in what the model declares and leave the rest to
/// `..Auxiliaries::default()`, which supplies nothing.
#[derive(Debug, Clone, Default)]
pub struct Auxiliaries<'a> {
    /// Daily climate records (§3.1).
    pub climate_records: Vec<DailyClimate>,
    /// Rain files as `(file name, records)` (§14.12), in whichever layout
    /// each was written in.
    pub rain_files: Vec<(String, RainRecords)>,
    /// The bytes of a rainfall interface file (§14.8.3), which
    /// file-sourced gages read instead of their own records.
    pub rain_interface: Option<&'a [u8]>,
    /// The text of the external mesh file `[2D_MESH_FILE]` declares
    /// (§14.15).
    pub overland_mesh: Option<&'a str>,
}

/// Load a model from its text alone (§12.1).
pub fn open(input: &str) -> Result<Opened, OpenError> {
    open_with_files(input, Vec::new(), Vec::new())
}

/// Load a model together with daily climate records (§3.1).
pub fn open_with_climate(
    input: &str,
    climate_records: Vec<DailyClimate>,
) -> Result<Opened, OpenError> {
    open_with_files(input, climate_records, Vec::new())
}

/// Load a model together with every auxiliary record the caller read
/// for it (§12.1): daily climate records (§3.1) and external rain
/// records (§14.12) as `(file name, parsed readings)`.
pub fn open_with_files(
    input: &str,
    climate_records: Vec<DailyClimate>,
    rain_files: Vec<(String, Vec<RainReading>)>,
) -> Result<Opened, OpenError> {
    let records = rain_files
        .into_iter()
        .map(|(name, readings)| (name, RainRecords::Station(readings)))
        .collect();
    open_with_rain_records(input, climate_records, records)
}

/// Load a model together with rain files in whichever layout each was
/// written in (§14.12, §14.12.1) — [`crate::dialect::rain::parse_any_rain_file`]
/// recognises them.
pub fn open_with_rain_records(
    input: &str,
    climate_records: Vec<DailyClimate>,
    rain_files: Vec<(String, RainRecords)>,
) -> Result<Opened, OpenError> {
    open_with_auxiliaries(
        input,
        Auxiliaries {
            climate_records,
            rain_files,
            ..Auxiliaries::default()
        },
    )
}

/// Load a model whose file-sourced gages read a rainfall interface file
/// (§14.8.3) rather than their own records.
pub fn open_with_rain_interface(
    input: &str,
    climate_records: Vec<DailyClimate>,
    rain_interface: &[u8],
) -> Result<Opened, OpenError> {
    open_with_auxiliaries(
        input,
        Auxiliaries {
            climate_records,
            rain_interface: Some(rain_interface),
            ..Auxiliaries::default()
        },
    )
}

/// Load a model together with the external mesh file its
/// `[2D_MESH_FILE]` declares (§14.15) — the caller owns reading it.
pub fn open_with_overland_mesh(input: &str, mesh_text: &str) -> Result<Opened, OpenError> {
    open_with_auxiliaries(
        input,
        Auxiliaries {
            overland_mesh: Some(mesh_text),
            ..Auxiliaries::default()
        },
    )
}

/// Load a model together with any combination of the auxiliary files it
/// declares (§12.1, §14.15). The other openers are shorthands for this
/// one, each supplying some of [`Auxiliaries`] and leaving the rest out.
pub fn open_with_auxiliaries(
    input: &str,
    auxiliaries: Auxiliaries<'_>,
) -> Result<Opened, OpenError> {
    let Auxiliaries {
        climate_records,
        rain_files,
        rain_interface,
        overland_mesh,
    } = auxiliaries;
    let rain_interface = rain_interface
        .map(crate::dialect::iface::parse_rain_iface)
        .transpose()
        .map_err(|e| BuildError::Transport(format!("rainfall interface file: {e}")))?;
    let (mut net, mut diags) = crate::dialect::objects::parse_network(input);
    if diags.iter().any(|d| d.kind.is_error()) {
        return Err(OpenError::Parse(diags));
    }
    // §14.15: a declared external mesh file carries the mesh's own
    // sections; supplied, they continue the inline ones — indices,
    // units header and all — through one combined parse. Declared and
    // not supplied, the mesh cannot be read: under IGNORE_2D the run
    // warns and proceeds without it, and otherwise the engine refuses
    // with the file named.
    let mesh_file = net.overland.as_ref().and_then(|m| m.mesh_file.clone());
    match (&mesh_file, overland_mesh) {
        (Some(_), Some(external)) => {
            net.overland = crate::dialect::overland::reparse_with_external(
                input,
                external,
                &net.options,
                &mut diags,
            );
            // Combined: the declaration is consumed, and the engine's
            // "never combined" refusal must not see it.
            if let Some(m) = net.overland.as_mut() {
                m.mesh_file = None;
            }
        }
        (Some(name), None) if net.options.ignore_overland => {
            // The 1D half runs, but the author should hear that the
            // unreadable mesh was dropped, file named.
            diags.push(Diagnostic {
                line: 0,
                kind: DiagnosticKind::UnknownOverlandOption {
                    key: format!("mesh file {name:?} not supplied; mesh ignored"),
                },
            });
            net.overland = None;
        }
        // Declared, not supplied, not ignored: the engine's own
        // refusal names the file (from_network sees mesh_file set).
        (Some(_), None) | (None, _) => {}
    }
    let (sim, findings) =
        Simulation::from_network(net, climate_records, rain_files, rain_interface)?;
    Ok((sim, diags, findings))
}

// ── Feeding a running session (§14.8) ─────────────────────────────────

/// Supply the routing interface inflow file's text (§14.8).
pub fn supply_routing_inflows(sim: &mut Simulation, text: &str) -> Result<(), String> {
    let data = crate::dialect::iface::parse_routing_file(text, sim.network())?;
    sim.supply_routing_data(data, text.as_bytes());
    Ok(())
}

/// Supply the runoff interface file's bytes (§14.8.2).
pub fn supply_runoff(sim: &mut Simulation, bytes: &[u8]) -> Result<(), String> {
    let data = crate::dialect::iface::parse_runoff_file(bytes, sim.network())?;
    sim.supply_runoff_data(data, bytes)
}

/// Supply the RDII interface file's bytes (§14.8.1).
pub fn supply_rdii(sim: &mut Simulation, bytes: &[u8]) -> Result<(), String> {
    let cv = crate::engine_api::simulation::records::flow_cv_of(sim.network().options.flow_units);
    let data = crate::dialect::iface::parse_rdii_file(bytes, sim.network(), cv)?;
    sim.supply_rdii_data(data, bytes);
    Ok(())
}

// ── Results (§14.9, §14.16) ───────────────────────────────────────────

/// Stream the §14.9 results to `sink` as the run produces them.
pub fn begin_results(
    sim: &mut Simulation,
    sink: Box<dyn std::io::Write + Send>,
    may_checkpoint: bool,
) -> std::io::Result<()> {
    let out = crate::dialect::out_writer::OutStream::begin(
        sink,
        sim.network(),
        sim.start_epoch(),
        sim.report_step(),
        sim.first_report_instant(),
    )?;
    sim.attach_results(Box::new(out), may_checkpoint)
}

/// Stream the §14.16 overland sidecar to `sink` alongside the §14.9
/// stream. Refused for a model with no mesh.
pub fn begin_overland_results(
    sim: &mut Simulation,
    sink: Box<dyn std::io::Write + Send>,
) -> std::io::Result<()> {
    let (Some(mesh), Some(marcher)) = (sim.network().overland.as_ref(), sim.overland_marcher())
    else {
        return Err(std::io::Error::other(
            "this run has no overland mesh to record",
        ));
    };
    let out = crate::dialect::overland_out::OverlandStream::begin(
        sink,
        mesh,
        marcher,
        sim.start_epoch(),
        sim.report_step(),
        sim.first_overland_report_instant(),
    )?;
    sim.attach_overland_results(Box::new(out))
}

/// Write the §14.9 binary results to `w` from the gathered instants.
pub fn write_out(sim: &Simulation, w: &mut impl std::io::Write) -> std::io::Result<()> {
    // A run that disclaimed checkpointing kept no instants (§12.3), so
    // there is nothing here to write. An empty file would be a wrong
    // answer rather than a failure, which is worse.
    if !sim.retains_snapshots() {
        return Err(std::io::Error::other(
            "this run was opened without checkpointing, so the reporting instants \
             this file is built from were not kept",
        ));
    }
    crate::dialect::out_writer::write_out(
        sim.network(),
        &sim.snapshots,
        sim.start_epoch(),
        sim.report_step(),
        w,
    )
}

/// Write the §14.9 text report to `w`.
pub fn write_report(sim: &Simulation, w: &mut impl std::io::Write) -> std::io::Result<()> {
    crate::dialect::rpt_writer::write_rpt(&sim.report_inputs(), w)
}

// ── Interface files a run records (§14.8) ─────────────────────────────

/// Write the rainfall interface file for this model's gages, if it
/// asked for one (§14.8.3). `false` when it did not.
pub fn write_rain(sim: &Simulation, w: &mut impl std::io::Write) -> std::io::Result<bool> {
    let Some(gages) = sim.rain_interface_records() else {
        return Ok(false);
    };
    crate::dialect::iface::write_rain_iface(gages, w)?;
    Ok(true)
}

/// Write the runoff interface file this run recorded, if it recorded
/// one (§14.8.2). `false` when the model asked for no such file.
pub fn write_runoff(sim: &Simulation, w: &mut impl std::io::Write) -> std::io::Result<bool> {
    let Some(rows) = sim.runoff_records() else {
        return Ok(false);
    };
    crate::dialect::iface::write_runoff_file(sim.network(), rows, w)?;
    Ok(true)
}

/// Write the RDII interface file (§14.8.1), if the model asked for one.
/// `false` when it did not.
pub fn write_rdii(sim: &Simulation, w: &mut impl std::io::Write) -> std::io::Result<bool> {
    let Some((vertices, step, rows)) = sim.rdii_records() else {
        return Ok(false);
    };
    crate::dialect::iface::write_rdii_file(sim.network(), &vertices, step, rows, w)?;
    Ok(true)
}

/// Write the routing interface outflow file (§14.8): outlet vertices'
/// inflows and concentrations per reporting period.
pub fn write_routing_outflows(
    sim: &Simulation,
    w: &mut impl std::io::Write,
) -> std::io::Result<()> {
    if !sim.retains_snapshots() {
        return Err(std::io::Error::other(
            "this run was opened without checkpointing, so the reporting instants \
             this file is built from were not kept",
        ));
    }
    crate::dialect::iface::write_routing_file(
        sim.network(),
        &sim.snapshots,
        sim.start_epoch(),
        sim.report_step(),
        w,
    )
}

// ── Report blocks over a persisted results file (§13, §14.9) ──────────

/// A §14.9 results file as a
/// [`PeriodSource`](crate::engine_api::report_blocks::source::PeriodSource):
/// metadata read at open, periods scanned from the path on demand — the
/// filesystem carve-out, for the same reason as ever.
pub struct OutFileSource {
    path: std::path::PathBuf,
    file_meta: crate::dialect::out_reader::OutMetadata,
    meta: crate::engine_api::report_blocks::source::ResultsMeta,
}

impl OutFileSource {
    /// Open and validate the results file at `path`.
    pub fn open(path: &std::path::Path) -> Result<OutFileSource, String> {
        let file_meta = crate::dialect::out_reader::read_metadata(path)?;
        let meta = crate::engine_api::report_blocks::source::ResultsMeta {
            subcatchment_ids: file_meta.subcatchment_ids.clone(),
            node_ids: file_meta.node_ids.clone(),
            link_ids: file_meta.link_ids.clone(),
            pollutant_ids: file_meta.pollutant_ids.clone(),
            n_subcatch_vars: file_meta.n_subcatch_vars,
            n_node_vars: file_meta.n_node_vars,
            n_link_vars: file_meta.n_link_vars,
            n_periods: file_meta.n_periods,
            report_step_s: file_meta.report_step_s,
            flow_units: file_meta.flow_units,
        };
        Ok(OutFileSource {
            path: path.to_path_buf(),
            file_meta,
            meta,
        })
    }
}

impl crate::engine_api::report_blocks::source::PeriodSource for OutFileSource {
    fn meta(&self) -> &crate::engine_api::report_blocks::source::ResultsMeta {
        &self.meta
    }

    fn scan(
        &self,
        f: &mut dyn FnMut(usize, &crate::engine_api::report_blocks::source::PeriodValues),
    ) -> Result<(), String> {
        crate::dialect::out_reader::scan_periods(&self.path, &self.file_meta, |i, rec| {
            let values = crate::engine_api::report_blocks::source::PeriodValues {
                epoch_s: rec.epoch_s,
                subcatchments: rec.subcatchments.clone(),
                nodes: rec.nodes.clone(),
                links: rec.links.clone(),
                system: rec.system,
            };
            f(i, &values);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A parse refusal reads as prose, never as a debug dump.
    #[test]
    fn a_parse_refusal_displays_as_prose() {
        let (_, diags) = crate::dialect::objects::parse_network("not a model at all");
        let e = OpenError::Parse(diags);
        let line = e.to_string();
        assert!(
            line.starts_with("the model was refused by parsing"),
            "{line}"
        );
        assert!(
            !line.contains("Diagnostic") && !line.contains('{'),
            "{line}"
        );
    }

    /// A meshed model with a file-sourced gage and a climate file its
    /// temperature and evaporation both come from. `rest` says where the
    /// mesh is and names any interface file.
    fn meshed_model(rest: &str) -> String {
        format!(
            "[OPTIONS]\nFLOW_UNITS CMS\nINFILTRATION HORTON\n\
             START_DATE 01/01/2024\nEND_DATE 01/02/2024\nEND_TIME 06:00:00\n\
             WET_STEP 00:05:00\nREPORT_STEP 00:15:00\nROUTING_STEP 30\n\
             [RAINGAGES]\nG1 INTENSITY 1:00 1.0 FILE rain.dat STA1 MM\n\
             [SUBCATCHMENTS]\nS1 G1 J1 1 50 100 0.5 0\n\
             [SUBAREAS]\nS1 0.01 0.1 0.05 0.05 25 OUTLET\n\
             [INFILTRATION]\nS1 75 5 4 7 0\n\
             [JUNCTIONS]\nJ1 10 4 0 0 0\n\
             [OUTFALLS]\nO1 9 FREE NO\n\
             [CONDUITS]\nC1 J1 O1 100 0.013 0 0 0 0\n\
             [XSECTIONS]\nC1 CIRCULAR 1 0 0 0 1\n\
             [TEMPERATURE]\nFILE clim.dat\n\
             [EVAPORATION]\nTEMPERATURE\n\
             [2D_VERTEX_NODE_MAP]\nVA J1\n\
             {rest}"
        )
    }

    const MESH: &str = ";; UNITS: SI (m)\n\
        [2D_VERTICES]\n0 0 10\n1 0 10 VA\n0 1 10\n\
        [2D_TRIANGLES]\n0 1 2 0.02\n";
    const MESH_ELSEWHERE: &str = "[2D_MESH_FILE]\nFILE terrain.2dm\n";

    fn climate() -> Vec<DailyClimate> {
        let text = "STA 2024 1 1 35 20 5 0\nSTA 2024 1 2 33 18 5 0\n";
        crate::dialect::climate::parse_climate_file(text).expect("climate parses")
    }

    fn rain() -> Vec<(String, RainRecords)> {
        let text = "STA1 2024 1 1 0 0 20\nSTA1 2024 1 1 1 0 10\nSTA1 2024 1 1 2 0 30\n";
        let (records, _) = crate::dialect::rain::parse_any_rain_file(text).expect("rain parses");
        vec![("rain.dat".to_string(), records)]
    }

    fn results_of(input: &str, auxiliaries: Auxiliaries<'_>) -> (Simulation, Vec<u8>) {
        run_to_results(open_with_auxiliaries(input, auxiliaries))
    }

    fn run_to_results(opened: Result<Opened, OpenError>) -> (Simulation, Vec<u8>) {
        let (mut sim, _, _) = opened.unwrap_or_else(|e| panic!("opens: {e}"));
        sim.run();
        let mut out = Vec::new();
        write_out(&sim, &mut out).expect("writes");
        (sim, out)
    }

    fn it_rained(sim: &Simulation) -> bool {
        sim.snapshots.iter().any(|s| s.subcatch[0].rain > 0.0)
    }

    /// §14.15: moving the mesh to its own file changes no result. The
    /// climate and rain records used to be dropped with it.
    #[test]
    fn an_external_mesh_keeps_the_climate_and_rain_records() {
        let (inline, want) = results_of(
            &meshed_model(MESH),
            Auxiliaries {
                climate_records: climate(),
                rain_files: rain(),
                ..Auxiliaries::default()
            },
        );
        let external = |climate_records| {
            results_of(
                &meshed_model(MESH_ELSEWHERE),
                Auxiliaries {
                    climate_records,
                    rain_files: rain(),
                    overland_mesh: Some(MESH),
                    ..Auxiliaries::default()
                },
            )
        };
        let (sim, got) = external(climate());
        assert!(it_rained(&inline));
        assert!(sim.network().overland.is_some(), "the mesh is in the run");
        assert!(want == got, "the external mesh changed the results");

        // Other climate records give other results, so the equality above
        // does say they arrived.
        let mut warmer = climate();
        for day in &mut warmer {
            day.tmax = day.tmax.map(|t| t + 20.0);
        }
        let (_, other) = external(warmer);
        assert!(want != other, "the climate records reach the results");
    }

    /// §14.8.3 with §14.15: the rainfall interface file survives an
    /// external mesh too.
    #[test]
    fn an_external_mesh_keeps_the_rain_interface() {
        let saving = meshed_model(&format!("{MESH}[FILES]\nSAVE RAINFALL rain.rff\n"));
        let (saved, _) = results_of(
            &saving,
            Auxiliaries {
                climate_records: climate(),
                rain_files: rain(),
                ..Auxiliaries::default()
            },
        );
        let mut cache = Vec::new();
        assert!(write_rain(&saved, &mut cache).expect("writes"));

        let using = "[FILES]\nUSE RAINFALL rain.rff\n";
        let (inline, want) = results_of(
            &meshed_model(&format!("{MESH}{using}")),
            Auxiliaries {
                climate_records: climate(),
                rain_interface: Some(&cache),
                ..Auxiliaries::default()
            },
        );
        let (_, got) = results_of(
            &meshed_model(&format!("{MESH_ELSEWHERE}{using}")),
            Auxiliaries {
                climate_records: climate(),
                rain_interface: Some(&cache),
                overland_mesh: Some(MESH),
                ..Auxiliaries::default()
            },
        );
        assert!(it_rained(&inline));
        assert!(want == got, "the external mesh changed the results");
    }

    /// The older openers are shorthands: each passes on every record it is
    /// given, so it gives the results of the opener they all share.
    #[test]
    fn the_shorthand_openers_pass_on_what_they_are_given() {
        let model = meshed_model(MESH);
        let (sim, want) = results_of(
            &model,
            Auxiliaries {
                climate_records: climate(),
                rain_files: rain(),
                ..Auxiliaries::default()
            },
        );
        assert!(it_rained(&sim));
        let (_, got) = run_to_results(open_with_rain_records(&model, climate(), rain()));
        assert!(want == got, "open_with_rain_records dropped a record");

        let saving = format!("{model}[FILES]\nSAVE RAINFALL rain.rff\n");
        let (saved, _) = run_to_results(open_with_rain_records(&saving, climate(), rain()));
        let mut cache = Vec::new();
        assert!(write_rain(&saved, &mut cache).expect("writes"));
        let using = format!("{model}[FILES]\nUSE RAINFALL rain.rff\n");
        let (sim, want) = results_of(
            &using,
            Auxiliaries {
                climate_records: climate(),
                rain_interface: Some(&cache),
                ..Auxiliaries::default()
            },
        );
        assert!(it_rained(&sim));
        let (_, got) = run_to_results(open_with_rain_interface(&using, climate(), &cache));
        assert!(want == got, "open_with_rain_interface dropped a record");

        // The mesh opener supplies nothing else, so its model declares no
        // other file.
        let mesh_only = |rest: &str| {
            meshed_model(rest)
                .replace("FILE rain.dat STA1 MM", "TIMESERIES T")
                .replace("[TEMPERATURE]\nFILE clim.dat\n", "")
                .replace(
                    "[EVAPORATION]\nTEMPERATURE\n",
                    "[TIMESERIES]\nT 0:00 20\nT 5:00 0\n",
                )
        };
        let (_, want) = results_of(&mesh_only(MESH), Auxiliaries::default());
        let (sim, got) = run_to_results(open_with_overland_mesh(&mesh_only(MESH_ELSEWHERE), MESH));
        assert!(it_rained(&sim));
        assert!(sim.network().overland.is_some(), "the mesh is in the run");
        assert!(want == got, "open_with_overland_mesh changed the results");
    }
}
