//! The urban drainage (`uds`) run path.
//!
//! The engine performs no file I/O: model text is handed to it in memory,
//! and every auxiliary file a model declares — daily climate records,
//! hotstart state, routing interface files — is read or written here.
//! Auxiliary paths resolve relative to the model file's directory, per the
//! predecessor's convention, which is why they need a local model path.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use hydra::swmm::climate::parse_any_climate_file;
use hydra::swmm::objects::parse_network;
use hydra::uds::model::{
    FileMode, GageSource, InterfaceFiles, Network, TemperatureSource, TimeSeriesSource,
};
use hydra::uds::simulation::engine::{OpenError, Simulation};

use crate::collisions::{self, NamedPath};
use crate::{
    emit_error, Cli, ProgressReporter, RunArgs, EXIT_INPUT, EXIT_INTERNAL, EXIT_IO, EXIT_OK,
};

/// Drive an urban drainage run: open, step to completion, write results.
///
/// The uds session advances hydrology, routing, and water quality together,
/// so progress is a single phase. `--results` writes the engine's
/// predecessor-compatible binary `.out`; `--summary` its text report.
pub(crate) fn run(args: &RunArgs, cli: &Cli, bytes: Vec<u8>) -> i32 {
    // The wds engine offers a JSON report; this one does not yet. Refuse
    // up front rather than writing a text report under a .json name.
    if args
        .summary
        .as_deref()
        .is_some_and(|p| p.ends_with(".json"))
    {
        emit_error(
            "input/report",
            "JSON summaries are not available for the uds engine yet. Use a .rpt path",
            None,
            None,
        );
        return EXIT_INPUT;
    }

    // Borrowed where the bytes are already valid UTF-8, which is every
    // model anyone actually has: `into_owned` copied the whole file for
    // nothing, and a model file can be tens of megabytes.
    let text = String::from_utf8_lossy(&bytes);

    // Survey the model's auxiliary-file declarations before opening. Parse
    // problems are deliberately ignored here — the open below re-parses and
    // reports them properly.
    //
    // Only the four sections the survey reads are handed to it. Parsing
    // the whole model to reach a handful of file names costs what parsing
    // the whole model costs, and it is paid twice: on a 306 MB model whose
    // time series run to five million records, the survey's tokens alone
    // were half a gigabyte, held beside the ones the real open was about
    // to build.
    let survey_text = survey_sections(&text);
    let (net, _) = parse_network(&survey_text);

    let climate_records = match &net.climate.temperature {
        Some(TemperatureSource::File { name, units, .. }) => {
            let path = match resolve_aux_path(&args.model, name) {
                Ok(p) => p,
                Err(code) => return code,
            };
            let climate_text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    emit_error(
                        "io/climate",
                        &format!("climate file {}: {e}", path.display()),
                        None,
                        None,
                    );
                    return EXIT_IO;
                }
            };
            match parse_any_climate_file(&climate_text, net.options.flow_units.is_us(), *units) {
                Ok((records, notices)) => {
                    // §14.14: a units word that governs nothing is said
                    // out loud rather than silently dropped.
                    for notice in notices {
                        emit_warning(
                            "input/climate",
                            &format!("climate file {}: {notice}", path.display()),
                            None,
                        );
                    }
                    records
                }
                Err(e) => {
                    emit_error(
                        "input/climate",
                        &format!("climate file {}: {e}", path.display()),
                        None,
                        None,
                    );
                    return EXIT_INPUT;
                }
            }
        }
        _ => Vec::new(),
    };

    // §14.8.3: a rainfall interface file caches records already parsed, so
    // when the model reads one the gages' own records are not read at all.
    let rain_iface = match &net.interface_files.rainfall {
        Some((hydra::uds::model::FileMode::Use, name)) => {
            let path = match resolve_aux_path(&args.model, name) {
                Ok(p) => p,
                Err(code) => return code,
            };
            match std::fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(e) => {
                    emit_error(
                        "io/interface",
                        &format!("rainfall interface file {}: {e}", path.display()),
                        None,
                        None,
                    );
                    return EXIT_IO;
                }
            }
        }
        _ => None,
    };

    // External rain records (§14.12): one read per distinct file a gage
    // names, resolved beside the model like every auxiliary file.
    let mut rain_files: Vec<(String, hydra::swmm::rain::RainRecords)> = Vec::new();
    for gage in &net.gages {
        if rain_iface.is_some() {
            break;
        }
        let hydra::uds::model::GageSource::File { file, .. } = &gage.source else {
            continue;
        };
        if rain_files.iter().any(|(name, _)| name == file) {
            continue;
        }
        let path = match resolve_aux_path(&args.model, file) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let rain_text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                emit_error(
                    "io/rain",
                    &format!("rain record {}: {e}", path.display()),
                    None,
                    None,
                );
                return EXIT_IO;
            }
        };
        match hydra::swmm::rain::parse_any_rain_file(&rain_text) {
            Ok((records, notices)) => {
                // §14.12.1: an accumulation this engine spread evenly is
                // said out loud, because four identical hours read as a
                // measurement to anyone not told otherwise.
                for notice in notices {
                    emit_warning(
                        "input/rain",
                        &format!("rain record {}: {notice}", path.display()),
                        None,
                    );
                }
                rain_files.push((file.clone(), records));
            }
            Err(e) => {
                emit_error(
                    "input/rain",
                    &format!("rain record {}: {e}", path.display()),
                    None,
                    None,
                );
                return EXIT_INPUT;
            }
        }
    }

    // Everything still wanted from the survey above is a handful of file
    // names, so the model it was read from goes now rather than sitting
    // beside the one the open is about to build. Two parsed networks of a
    // large model is tens of megabytes for no reason.
    let iface = net.interface_files.clone();
    // §14.15: a declared external mesh file is the caller's to read,
    // like every auxiliary.
    let mesh_file = net.overland.as_ref().and_then(|m| m.mesh_file.clone());
    let declared = declared_reads(&net);
    let unread_gages = unread_gage_files(&net);
    drop(net);
    let mesh_text = match &mesh_file {
        Some(name) => {
            let path = match resolve_aux_path(&args.model, name) {
                Ok(p) => p,
                Err(code) => return code,
            };
            match std::fs::read_to_string(&path) {
                Ok(t) => Some(t),
                Err(e) => {
                    emit_error(
                        "io/mesh",
                        &format!("mesh file {}: {e}", path.display()),
                        None,
                        None,
                    );
                    return EXIT_IO;
                }
            }
        }
        None => None,
    };

    // ── Open: parse, validate, build ──────────────────────────────────────────
    let opened = hydra::swmm::session::open_with_auxiliaries(
        &text,
        hydra::swmm::session::Auxiliaries {
            climate_records,
            rain_files,
            rain_interface: rain_iface.as_deref(),
            overland_mesh: mesh_text.as_deref(),
        },
    );
    let (mut sim, diags, findings) = match opened {
        Ok(session) => session,
        Err(hydra::swmm::session::OpenError::Parse(diags)) => {
            for d in diags.iter().filter(|d| d.kind.is_error()) {
                emit_error("input/parse", &d.to_string(), None, None);
            }
            return EXIT_INPUT;
        }
        Err(hydra::swmm::session::OpenError::Build(OpenError::Validation(findings))) => {
            for v in findings.iter().filter(|v| v.kind.is_error()) {
                emit_error("validation/network", &v.to_string(), None, None);
            }
            return EXIT_INPUT;
        }
        Err(hydra::swmm::session::OpenError::Build(OpenError::Routing(r))) => {
            emit_error("input/unsupported", &r.to_string(), None, None);
            return EXIT_INPUT;
        }
        Err(hydra::swmm::session::OpenError::Build(OpenError::Surface(s))) => {
            emit_error("input/unsupported", &s.to_string(), None, None);
            return EXIT_INPUT;
        }
        Err(hydra::swmm::session::OpenError::Build(
            OpenError::Controls(msg) | OpenError::Transport(msg) | OpenError::Overland(msg),
        )) => {
            emit_error("input/unsupported", &msg, None, None);
            return EXIT_INPUT;
        }
    };
    // The session owns everything it needs, so the model text goes now
    // instead of riding the whole run: on the largest real model it is
    // 320 MB the next four minutes have no use for.
    drop(text);
    drop(bytes);

    // Warning-class import and validation findings, before the run so they
    // are visible even if it is long.
    for d in diags.iter().filter(|d| !d.kind.is_error()) {
        emit_warning("input/notice", &d.to_string(), None);
    }
    for v in findings.iter().filter(|v| !v.kind.is_error()) {
        emit_warning("validation/mutation", &v.to_string(), Some(&v.element));
    }

    // ── Auxiliary inputs the engine cannot read itself ────────────────────────
    // Deferred interface files are the engine's own finding now (§14.8): a
    // USE refuses the open, a SAVE opens with a per-role notice. This used to
    // be restated here, and differently again in the demo, which left every
    // other consumer of the engine with silence.
    if let Some(name) = &iface.hotstart_use {
        let path = match resolve_aux_path(&args.model, name) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let hot = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                emit_error(
                    "io/hotstart",
                    &format!("hotstart file {}: {e}", path.display()),
                    None,
                    None,
                );
                return EXIT_IO;
            }
        };
        if let Err(e) = sim.load_hotstart(&hot) {
            emit_error(
                "input/hotstart",
                &format!("hotstart file {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_INPUT;
        }
    }
    if let Some(name) = &iface.inflows {
        let path = match resolve_aux_path(&args.model, name) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let inflow_text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                emit_error(
                    "io/interface",
                    &format!("routing inflows file {}: {e}", path.display()),
                    None,
                    None,
                );
                return EXIT_IO;
            }
        };
        if let Err(e) = hydra::swmm::session::supply_routing_inflows(&mut sim, &inflow_text) {
            emit_error(
                "input/interface",
                &format!("routing inflows file {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_INPUT;
        }
    }

    // §14.8.2: a runoff interface file replaces the surface entirely, so a
    // model declaring one and not receiving it would recompute the very
    // hydrology the file exists to skip.
    if let Some((hydra::uds::model::FileMode::Use, name)) = &iface.runoff {
        let path = match resolve_aux_path(&args.model, name) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                emit_error(
                    "io/interface",
                    &format!("runoff interface file {}: {e}", path.display()),
                    None,
                    None,
                );
                return EXIT_IO;
            }
        };
        if let Err(e) = hydra::swmm::session::supply_runoff(&mut sim, &bytes) {
            emit_error(
                "input/interface",
                &format!("runoff interface file {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_INPUT;
        }
    }

    // §14.8.1: an RDII interface file replaces the convolution, so a model
    // declaring one and not receiving it would compute a hydrograph the
    // modeller asked to reuse instead. Either encoding, so bytes.
    if let Some((hydra::uds::model::FileMode::Use, name)) = &iface.rdii {
        let path = match resolve_aux_path(&args.model, name) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                emit_error(
                    "io/interface",
                    &format!("RDII interface file {}: {e}", path.display()),
                    None,
                    None,
                );
                return EXIT_IO;
            }
        };
        if let Err(e) = hydra::swmm::session::supply_rdii(&mut sim, &bytes) {
            emit_error(
                "input/interface",
                &format!("RDII interface file {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_INPUT;
        }
    }

    // §12.3: resume before the run starts and after every auxiliary file
    // is in place, since the checkpoint is checked against the files this
    // run was given.
    if let Some(name) = args.resume.as_deref() {
        let path = std::path::Path::new(name);
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                emit_error(
                    "io/checkpoint",
                    &format!("checkpoint {}: {e}", path.display()),
                    None,
                    None,
                );
                return EXIT_IO;
            }
        };
        if let Err(e) = sim.load_checkpoint(&bytes) {
            emit_error(
                "input/checkpoint",
                &format!("checkpoint {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_INPUT;
        }
    }

    // ── Check that nothing is about to be overwritten ─────────────────────────
    // Here because only an open session knows its control-measure reports
    // and whether it has a surface, and nothing has been written yet.
    let saves = match SavePaths::resolve(&args.model, &iface, &sim) {
        Ok(saves) => saves,
        Err(code) => return code,
    };
    let mut reads = vec![NamedPath::new("the model", &args.model)];
    if let Some(path) = &args.resume {
        reads.push(NamedPath::new("--resume", path));
    }
    for (label, name) in &declared {
        let path = match resolve_aux_path(&args.model, name) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let read = NamedPath::new(*label, path);
        reads.push(if *label == USE_HOTSTART {
            read.in_family("hotstart")
        } else {
            read
        });
    }
    // No run reads these, so a model fetched over HTTP may declare one, and
    // then there is no local file to protect.
    if !is_remote(&args.model) {
        let gages = unread_gages.iter().map(|name| (GAGE_FILE, name.as_str()));
        let series = series_files(sim.network()).map(|name| ("a data file in [TIMESERIES]", name));
        for (label, name) in gages.chain(series) {
            let path = match resolve_aux_path(&args.model, name) {
                Ok(p) => p,
                Err(code) => return code,
            };
            reads.push(NamedPath::new(label, path));
        }
    }
    let mut writes = saves.named();
    if let Some(results) = args.results.as_deref() {
        writes.extend(collisions::results_outputs(results));
        if sim.has_overland() {
            writes.push(NamedPath::new(
                "the surface results written beside --results",
                two_d_results_path(results),
            ));
        }
    }
    if let Some(path) = &args.checkpoint {
        writes.push(NamedPath::new("--checkpoint", path));
    }
    if let Some(path) = &args.summary {
        writes.push(NamedPath::new("--summary", path));
    }
    if let Err(code) = collisions::refuse(&reads, &writes) {
        return code;
    }

    // ── Run ───────────────────────────────────────────────────────────────────
    // The drive loop, results persistence, warning emission, and summary
    // writing are the shared per-engine dispatch in hydra::engines — only
    // the auxiliary-file handling around them is uds-specific CLI work.
    let mut es = hydra::engines::EngineSession::from_uds(sim);

    // §12.3: a run keeps every reporting instant only for a checkpoint
    // that may be asked for. With neither a results file (whose attach
    // states the intent) nor `--checkpoint`, say so up front — on the
    // largest real model the instants are hundreds of megabytes held
    // for a guarantee nothing will use.
    if args.results.is_none() && args.checkpoint.is_none() {
        es.forgo_checkpoint();
    }

    if let Some(out_path) = args.results.as_deref() {
        let attach = std::fs::File::create(out_path).and_then(|f| {
            // The run keeps what a checkpoint carries only when one
            // was asked for: `--checkpoint` is the whole question.
            let may = if args.checkpoint.is_some() {
                hydra::engines::MayCheckpoint::Yes
            } else {
                hydra::engines::MayCheckpoint::No
            };
            es.begin_results(Box::new(std::io::BufWriter::new(f)), may, &args.model, "")
        });
        if let Err(e) = attach {
            emit_error("io/output", &format!("{out_path}: {e}"), None, None);
            return EXIT_IO;
        }
    }

    // §14.16: a mesh model's overland results stream to a sidecar
    // alongside the §14.9 file.
    if let Some(out_path) = args.results.as_deref() {
        if es.as_uds().is_some_and(Simulation::has_overland) {
            let p2 = two_d_results_path(out_path);
            let attach = std::fs::File::create(&p2).and_then(|f| {
                hydra::swmm::session::begin_overland_results(
                    es.as_uds_mut().expect("checked above"),
                    Box::new(std::io::BufWriter::new(f)),
                )
            });
            if let Err(e) = attach {
                emit_error("io/output", &format!("{p2}: {e}"), None, None);
                return EXIT_IO;
            }
        }
    }

    let mut progress = ProgressReporter::new(std::io::stderr().is_terminal() && !cli.quiet);
    progress.startup_banner();
    if let Err(code) = crate::drive_with_progress(&mut es, &mut progress) {
        return code;
    }

    // ── Outputs ───────────────────────────────────────────────────────────────
    let Some(sim) = es.as_uds() else {
        emit_error("internal", "uds session lost its engine", None, None);
        return EXIT_INTERNAL;
    };
    if let Some(path) = &saves.hotstart {
        if let Err(e) = create_and_write(path, |w| sim.save_hotstart(w)) {
            emit_error(
                "io/hotstart",
                &format!("hotstart file {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_IO;
        }
    }
    if let Some(path) = &saves.outflows {
        if let Err(e) = create_and_write(path, |w| {
            hydra::swmm::session::write_routing_outflows(sim, w)
        }) {
            emit_error(
                "io/interface",
                &format!("routing outflows file {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_IO;
        }
    }
    // §14.8.1: SAVE keeps the convolved hydrograph so a later run need not
    // recompute it. SCRATCH asks for the same work and then discards it, so
    // it is not written; the results are identical either way.
    if let Some(path) = &saves.rdii {
        if let Err(e) = create_and_write(path, |w| {
            hydra::swmm::session::write_rdii(sim, w).map(|_| ())
        }) {
            emit_error(
                "io/interface",
                &format!("RDII interface file {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_IO;
        }
    }
    // §14.8.4: each usage line naming a report file gets one, written
    // beside the model like every auxiliary file.
    for (i, (path, parcel, control)) in saves.lid_reports.iter().enumerate() {
        if let Err(e) = create_and_write(path, |w| sim.write_lid_report(i, w)) {
            emit_error(
                "io/interface",
                &format!(
                    "control-measure report file {} ({control} in {parcel}): {e}",
                    path.display()
                ),
                None,
                None,
            );
            return EXIT_IO;
        }
    }
    // §12.3: the checkpoint is written from the finished run, so a script
    // that resumes from it continues where this one stopped.
    if let Some(name) = args.checkpoint.as_deref() {
        let path = std::path::Path::new(name);
        let written = std::fs::File::create(path)
            .map_err(|e| e.to_string())
            .and_then(|f| {
                let mut w = std::io::BufWriter::new(f);
                sim.save_checkpoint(&mut w)?;
                std::io::Write::flush(&mut w).map_err(|e| e.to_string())
            });
        if let Err(e) = written {
            emit_error(
                "io/checkpoint",
                &format!("checkpoint {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_IO;
        }
    }
    // §14.8.3: SAVE keeps the parsed rain records so a later run need not
    // parse them again.
    if let Some(path) = &saves.rainfall {
        if let Err(e) = create_and_write(path, |w| {
            hydra::swmm::session::write_rain(sim, w).map(|_| ())
        }) {
            emit_error(
                "io/interface",
                &format!("rainfall interface file {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_IO;
        }
    }
    // §14.8.2: SAVE keeps the hydrology this run computed so a later run
    // can redo its routing without recomputing the surface.
    if let Some(path) = &saves.runoff {
        if let Err(e) = create_and_write(path, |w| {
            hydra::swmm::session::write_runoff(sim, w).map(|_| ())
        }) {
            emit_error(
                "io/interface",
                &format!("runoff interface file {}: {e}", path.display()),
                None,
                None,
            );
            return EXIT_IO;
        }
    }
    // §12.2: the two results streams fail apart. Losing the surface costs
    // the run neither its network results nor its report, but it is still
    // a requested output that was not written, so the run ends EXIT_IO
    // like every other one.
    let ended = es.finish_results_each();
    let surface_lost = ended.surface.is_err();
    if let Err(e) = ended.surface {
        let path = args.results.as_deref().map(two_d_results_path);
        emit_error(
            "io/output",
            &format!(
                "2D surface results {}: {e}. This file is incomplete and cannot be read",
                path.as_deref().unwrap_or_default()
            ),
            None,
            None,
        );
    }
    if let Err(e) = ended.network {
        emit_error("io/output", &e.to_string(), None, None);
        return EXIT_IO;
    }
    crate::write_warnings_sidecar(&es, args.results.as_deref());

    // When the report goes to stdout and progress was printed on stderr,
    // add a blank separator line so the two don't visually run together.
    if args.summary.is_none() && progress.enabled {
        let _ = writeln!(std::io::stderr());
    }
    if let Err(e) = crate::write_report(&es, args.summary.as_deref()) {
        emit_error("io/report", &e.to_string(), None, None);
        return EXIT_IO;
    }

    if surface_lost {
        EXIT_IO
    } else {
        EXIT_OK
    }
}

/// The label of the hotstart a run starts from, which the run may also save
/// over.
const USE_HOTSTART: &str = "USE HOTSTART in [FILES]";

/// The label of a gage's own record, whether or not the run reads it.
const GAGE_FILE: &str = "the rain file in [RAINGAGES]";

/// The auxiliary files this model makes a run read, each with the section
/// that declares it.
///
/// Gage records are left out when a rainfall interface file stands in for
/// them (§14.8.3), because then the run never opens them. They are listed by
/// [`unread_gage_files`] instead.
fn declared_reads(net: &Network) -> Vec<(&'static str, String)> {
    let mut reads = Vec::new();
    if let Some(TemperatureSource::File { name, .. }) = &net.climate.temperature {
        reads.push(("the climate file in [TEMPERATURE]", name.clone()));
    }
    let files = &net.interface_files;
    if let Some((FileMode::Use, name)) = &files.rainfall {
        reads.push(("USE RAINFALL in [FILES]", name.clone()));
    } else {
        reads.extend(gage_files(net).map(|file| (GAGE_FILE, file.clone())));
    }
    if let Some(name) = net.overland.as_ref().and_then(|m| m.mesh_file.as_ref()) {
        reads.push(("the mesh file in [2D_MESH_FILE]", name.clone()));
    }
    if let Some(name) = &files.hotstart_use {
        reads.push((USE_HOTSTART, name.clone()));
    }
    if let Some(name) = &files.inflows {
        reads.push(("USE INFLOWS in [FILES]", name.clone()));
    }
    if let Some((FileMode::Use, name)) = &files.runoff {
        reads.push(("USE RUNOFF in [FILES]", name.clone()));
    }
    if let Some((FileMode::Use, name)) = &files.rdii {
        reads.push(("USE RDII in [FILES]", name.clone()));
    }
    reads
}

/// The files the model's gages name as their own records.
fn gage_files(net: &Network) -> impl Iterator<Item = &String> {
    net.gages.iter().filter_map(|gage| match &gage.source {
        GageSource::File { file, .. } => Some(file),
        GageSource::Series { .. } => None,
    })
}

/// The gage records a rainfall interface file stands in for, which the run
/// never opens but an output must still not replace.
///
/// Asked of the survey, because opening the session turns a gage's record
/// into a series and the file name is gone.
fn unread_gage_files(net: &Network) -> Vec<String> {
    match &net.interface_files.rainfall {
        Some((FileMode::Use, _)) => gage_files(net).cloned().collect(),
        _ => Vec::new(),
    }
}

/// The files holding time series the model keeps outside itself.
///
/// Asked of the open session's model, because the survey behind
/// [`declared_reads`] leaves `[TIMESERIES]` out for its size.
fn series_files(net: &Network) -> impl Iterator<Item = &str> {
    net.timeseries.iter().filter_map(|s| match &s.source {
        TimeSeriesSource::External { file } => Some(file.as_str()),
        TimeSeriesSource::Points(_) => None,
    })
}

/// Where the files a model asks a run to save will go.
///
/// Resolved once, before the run, so the paths that were checked for
/// collisions are the paths that are written. Resolving looks at what
/// exists, and a run's own outputs would change the answer.
struct SavePaths {
    hotstart: Option<PathBuf>,
    outflows: Option<PathBuf>,
    rainfall: Option<PathBuf>,
    runoff: Option<PathBuf>,
    rdii: Option<PathBuf>,
    /// `(path, parcel, control)`, in the engine's own order.
    lid_reports: Vec<(PathBuf, String, String)>,
}

impl SavePaths {
    fn resolve(model: &str, iface: &InterfaceFiles, sim: &Simulation) -> Result<Self, i32> {
        let at = |name: Option<&String>| name.map(|n| resolve_aux_path(model, n)).transpose();
        let saved = |slot: &Option<(FileMode, String)>| match slot {
            Some((FileMode::Save, name)) => at(Some(name)),
            _ => Ok(None),
        };
        Ok(Self {
            hotstart: at(iface.hotstart_save.as_ref())?,
            outflows: at(iface.outflows.as_ref())?,
            rainfall: saved(&iface.rainfall)?,
            runoff: saved(&iface.runoff)?,
            rdii: saved(&iface.rdii)?,
            lid_reports: sim
                .lid_report_files()
                .into_iter()
                .map(|(name, parcel, control)| {
                    Ok((resolve_aux_path(model, &name)?, parcel, control))
                })
                .collect::<Result<_, i32>>()?,
        })
    }

    fn named(&self) -> Vec<NamedPath> {
        let mut named = Vec::new();
        if let Some(path) = &self.hotstart {
            named.push(NamedPath::new("SAVE HOTSTART in [FILES]", path).in_family("hotstart"));
        }
        for (label, path) in [
            ("SAVE OUTFLOWS in [FILES]", &self.outflows),
            ("SAVE RAINFALL in [FILES]", &self.rainfall),
            ("SAVE RUNOFF in [FILES]", &self.runoff),
            ("SAVE RDII in [FILES]", &self.rdii),
        ] {
            if let Some(path) = path {
                named.push(NamedPath::new(label, path));
            }
        }
        for (path, parcel, control) in &self.lid_reports {
            let label = format!("the report file of {control} in {parcel} in [LID_USAGE]");
            named.push(NamedPath::new(label, path).in_family("control report"));
        }
        named
    }
}

/// The sections the auxiliary-file survey reads, verbatim, and no others.
///
/// Section headers are `[NAME]` at the start of a line, case-insensitively,
/// which is the predecessor's own rule. Anything before the first header
/// is kept: a model may open with a title or comments, and dropping them
/// would change line numbers in a diagnostic the survey never emits but a
/// reader might still compare against.
fn survey_sections(text: &str) -> String {
    const WANTED: [&str; 5] = [
        "[OPTIONS]",
        "[TEMPERATURE]",
        "[FILES]",
        "[RAINGAGES]",
        "[2D_MESH_FILE",
    ];
    let mut out = String::new();
    let mut keep = true;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            let head = t.to_ascii_uppercase();
            keep = WANTED.iter().any(|w| head.starts_with(w));
        }
        if keep {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Whether the model is fetched over HTTP, and so has no directory.
fn is_remote(model: &str) -> bool {
    model.starts_with("http://") || model.starts_with("https://")
}

/// Resolve an auxiliary file named by the model, relative to the model
/// file's directory. Needs a local model path: a model fetched over HTTP
/// has no directory to resolve against.
fn resolve_aux_path(model: &str, name: &str) -> Result<PathBuf, i32> {
    if is_remote(model) {
        emit_error(
            "input/aux-file",
            &format!(
                "the model declares an auxiliary file ({name:?}), which cannot be \
                 resolved for a model fetched over HTTP. Run from a local path"
            ),
            None,
            None,
        );
        return Err(EXIT_INPUT);
    }
    let name_path = Path::new(name);
    if name_path.is_absolute() {
        return Ok(name_path.to_path_buf());
    }
    let base = Path::new(model).parent().unwrap_or(Path::new("."));
    let as_written = base.join(name_path);
    if as_written.exists() {
        return Ok(as_written);
    }
    // Models carry paths from the machine they were authored on; a file
    // that moved beside the model is found by its trailing name, the same
    // fallback the engine and GUI apply.
    // Split on either separator: a path authored on Windows carries
    // backslashes that `file_name` does not treat as separators here, and
    // an authored-elsewhere path is exactly the case this fallback is
    // for. The engine and the GUI split the same way.
    let by_basename = name
        .rsplit(['/', '\\'])
        .next()
        .map(|tail| base.join(tail))
        .filter(|p| p.exists());
    Ok(by_basename.unwrap_or(as_written))
}

/// Create `path` and stream `f` into it through a buffered writer.
fn create_and_write(
    path: &Path,
    f: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut w = std::io::BufWriter::new(std::fs::File::create(path)?);
    f(&mut w)?;
    w.flush()
}

/// Write a structured JSON-line warning to stderr, mirroring the wds
/// engine's warning stream.
fn emit_warning(code: &str, message: &str, object_id: Option<&str>) {
    let line = serde_json::json!({
        "level": "warning",
        "code": code,
        "message": message,
        "object_id": object_id,
        "time_step": null,
    });
    eprintln!("{line}");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The survey reads four sections, and is given four sections.
    ///
    /// It used to be handed the whole model to reach a handful of file
    /// names, and pay for parsing it — twice, since the real open parses
    /// again. On a 306 MB model whose time series run to five million
    /// records that was 233 MB of peak memory for nothing.
    #[test]
    fn the_survey_gets_the_sections_it_reads_and_no_others() {
        let inp = "\
[TITLE]
a model

[OPTIONS]
FLOW_UNITS  CMS

[RAINGAGES]
G1  INTENSITY  0:05  1.0  FILE  \"rain.dat\"  STA1  IN

[TIMESERIES]
TS1  0:00  1
TS1  0:05  2

[FILES]
USE RAINFALL  cache.rff

[COORDINATES]
J1  0  0
";
        let out = survey_sections(inp);
        for kept in [
            "[OPTIONS]",
            "[RAINGAGES]",
            "[FILES]",
            "rain.dat",
            "cache.rff",
        ] {
            assert!(out.contains(kept), "dropped {kept}:\n{out}");
        }
        // The bulk sections are what this exists to leave behind.
        for dropped in ["[TIMESERIES]", "TS1", "[COORDINATES]"] {
            assert!(!out.contains(dropped), "kept {dropped}:\n{out}");
        }
        // Headers are matched case-insensitively, as the predecessor does.
        assert!(survey_sections("[options]\nFLOW_UNITS  CMS\n").contains("FLOW_UNITS"));
        // And a section the survey does not read cannot smuggle lines in
        // by sharing a prefix.
        assert!(!survey_sections("[FILESYSTEM]\nx  y\n").contains("x  y"));
    }

    /// Every file a run opens on the model's behalf is one an output must
    /// not land on, and nothing that is only saved is counted as read.
    #[test]
    fn every_file_the_model_makes_a_run_read_is_listed() {
        let reads = |inp: &str| -> Vec<(String, String)> {
            declared_reads(&parse_network(inp).0)
                .into_iter()
                .map(|(label, name)| (label.to_string(), name))
                .collect()
        };
        let base = "\
[TEMPERATURE]
FILE  temp.dat

[RAINGAGES]
G1  INTENSITY  0:05  1.0  FILE  rain1.dat  STA1  IN
G2  INTENSITY  0:05  1.0  FILE  rain2.dat  STA1  IN

[2D_MESH_FILE]
FILE  mesh.2dm

[FILES]
USE HOTSTART  hot.hsf
USE INFLOWS   in.txt
USE RUNOFF    run.rff
USE RDII      rdii.txt
SAVE OUTFLOWS out.txt
";
        let names = |inp: &str| -> Vec<String> { reads(inp).into_iter().map(|r| r.1).collect() };
        assert_eq!(
            names(base),
            [
                "temp.dat",
                "rain1.dat",
                "rain2.dat",
                "mesh.2dm",
                "hot.hsf",
                "in.txt",
                "run.rff",
                "rdii.txt"
            ]
        );
        for (label, name) in reads(base) {
            let section = match name.as_str() {
                "temp.dat" => "[TEMPERATURE]",
                "rain1.dat" | "rain2.dat" => "[RAINGAGES]",
                "mesh.2dm" => "[2D_MESH_FILE]",
                "hot.hsf" => "USE HOTSTART in [FILES]",
                "in.txt" => "USE INFLOWS in [FILES]",
                "run.rff" => "USE RUNOFF in [FILES]",
                _ => "USE RDII in [FILES]",
            };
            assert!(label.contains(section), "{name} is labelled {label}");
        }

        // A rainfall interface file stands in for the gages' own records,
        // which are then unread but still listed, on their own.
        let cached = names(&format!("{base}USE RAINFALL cache.rff\n"));
        assert!(cached.contains(&"cache.rff".to_string()), "{cached:?}");
        assert!(!cached.contains(&"rain1.dat".to_string()), "{cached:?}");
        let unread = |inp: &str| unread_gage_files(&parse_network(inp).0);
        assert_eq!(
            unread(&format!("{base}USE RAINFALL cache.rff\n")),
            ["rain1.dat", "rain2.dat"]
        );
        for read in [base.to_string(), format!("{base}SAVE RAINFALL cache.rff\n")] {
            assert_eq!(unread(&read), Vec::<String>::new());
            assert!(names(&read).contains(&"rain1.dat".to_string()));
        }

        let saving = "[FILES]\nSAVE RAINFALL a\nSAVE RUNOFF b\nSAVE RDII c\nSAVE HOTSTART d\n";
        assert_eq!(names(saving), Vec::<String>::new());
    }

    #[test]
    fn every_file_the_model_saves_is_compared_and_two_reports_may_share_one() {
        let path = |name: &str| Some(PathBuf::from(name));
        let report = |name: &str| (PathBuf::from(name), "S1".to_string(), "GR1".to_string());
        let saves = SavePaths {
            hotstart: path("a"),
            outflows: path("b"),
            rainfall: path("c"),
            runoff: path("d"),
            rdii: path("e"),
            lid_reports: vec![report("f"), report("f")],
        };
        // The two reports share a name and nothing else does.
        assert_eq!(collisions::refuse(&[], &saves.named()), Ok(()));
        for name in ["a", "b", "c", "d", "e", "f"] {
            let read = [NamedPath::new("the model", name)];
            assert_eq!(
                collisions::refuse(&read, &saves.named()),
                Err(EXIT_INPUT),
                "{name}"
            );
        }
    }

    #[test]
    fn aux_paths_resolve_beside_the_model() {
        let p = resolve_aux_path("models/site/net.inp", "climate.dat").unwrap();
        assert_eq!(p, Path::new("models/site/climate.dat"));

        let p = resolve_aux_path("net.inp", "climate.dat").unwrap();
        assert_eq!(p, Path::new("climate.dat"));

        let abs = if cfg!(windows) {
            "C:\\c.dat"
        } else {
            "/tmp/c.dat"
        };
        let p = resolve_aux_path("models/net.inp", abs).unwrap();
        assert_eq!(p, Path::new(abs));
    }

    #[test]
    fn aux_files_refuse_http_models() {
        let err = resolve_aux_path("https://example.com/net.inp", "climate.dat");
        assert_eq!(err.unwrap_err(), EXIT_INPUT);
    }
}

/// The §14.16 sidecar's path beside the §14.9 results file: `run.out`
/// becomes `run.2d.out`, and a path without the extension gains it.
fn two_d_results_path(out_path: &str) -> String {
    match out_path.strip_suffix(".out") {
        Some(stem) => format!("{stem}.2d.out"),
        None => format!("{out_path}.2d.out"),
    }
}

#[cfg(test)]
mod overland_path_tests {
    use super::two_d_results_path;

    /// The sidecar lands beside the results file, named after it.
    #[test]
    fn the_sidecar_is_named_after_the_results_file() {
        assert_eq!(two_d_results_path("run.out"), "run.2d.out");
        assert_eq!(two_d_results_path("a/b/city.out"), "a/b/city.2d.out");
        assert_eq!(two_d_results_path("results"), "results.2d.out");
    }
}
