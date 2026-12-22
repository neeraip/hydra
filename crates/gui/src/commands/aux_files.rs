//! Auxiliary files a drainage model references by name — rain records,
//! climate files, interface files — shared between every import surface.
//!
//! The engine performs no file I/O (§12.1): whoever imports a model owns
//! finding these files and carrying their bytes. The archive import
//! matches them among the archive's entries; the single-file import looks
//! beside the picked model and lets the user locate what is not there;
//! `create_project` writes whatever was gathered into the bundle's
//! `base/aux/`, where the run queue reads it back.

/// One referenced auxiliary file: the name as the model wrote it, a human
/// label naming its role, whether the import has its bytes in hand, and
/// whether a run can actually consume them. An unsupported reference is
/// named — the user must know the model asks for it — but never promised:
/// carrying bytes nothing reads is not an import.
#[derive(serde::Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SidecarRef {
    pub file: String,
    pub label: String,
    pub carried: bool,
    pub supported: bool,
}

/// One reference as the survey finds it: name, role label, and whether
/// the run path can consume supplied bytes.
pub(crate) struct SidecarSource {
    pub file: String,
    pub label: String,
    pub supported: bool,
}

/// The trailing file name of a reference as a model wrote it — models
/// carry paths from the machine they were authored on, and every match
/// here is by this tail.
pub(crate) fn aux_basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// Where a reference's bytes live inside a bundle's `aux/`, or `None` when
/// the name cannot name a file there.
///
/// Trimming the directories is usually enough, because models carry paths
/// from the machine they were authored on and what is left is a plain file
/// name. What it does not leave is a guarantee, and a model can come from
/// anywhere — the archive import exists so a colleague can send you one.
/// `..` survives the trim whole, and on Windows so does `C:rain.dat`,
/// which carries a drive prefix: `Path::push` replaces the entire path
/// when handed one of those, so the join lands on another drive rather
/// than inside the bundle.
///
/// So the name is a plain file name or it is nothing. Refusing beats
/// repairing — a repaired name is still the one the model expects to be
/// honoured, and quietly reading or writing somewhere else answers a
/// question nobody asked. `:` is refused on every platform, not only the
/// one where it means a drive: a bundle is portable, and a name that
/// cannot work on Windows should not be carried into a bundle on Linux
/// and fail there later.
pub(crate) fn aux_file_path(dir: &std::path::Path, referenced: &str) -> Option<std::path::PathBuf> {
    let base = aux_basename(referenced);
    if base.is_empty() || base == "." || base == ".." || base.contains([':', '/', '\\']) {
        return None;
    }
    Some(dir.join(base))
}

/// A path with `/` separators and its `.` and `..` steps worked out, so two
/// spellings of one place compare equal.
pub(crate) fn normal_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for (i, part) in path.split('/').enumerate() {
        match part {
            "" if i > 0 => {}
            "." => {}
            ".." if parts.last().is_some_and(|p| !p.is_empty() && *p != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

/// The references among `run_files` that end in the same file name as this
/// one but mean a different file.
///
/// The names are compared without case, because a bundle is portable and
/// `Rain.dat` and `rain.dat` are one file on Windows and macOS.
fn sharing_a_name<'a>(referenced: &str, run_files: &'a [String]) -> Vec<&'a str> {
    let base = aux_basename(referenced).to_lowercase();
    let path = normal_path(referenced);
    run_files
        .iter()
        .map(String::as_str)
        .filter(|f| aux_basename(f).to_lowercase() == base && normal_path(f) != path)
        .collect()
}

/// Whether another file the run reads claims this reference's file name.
pub(crate) fn shares_a_name(referenced: &str, run_files: &[String]) -> bool {
    !sharing_a_name(referenced, run_files).is_empty()
}

/// The stored name of a reference whose plain file name is also claimed by
/// another: the name, marked with a hash of the path the model wrote.
///
/// It depends on this reference alone. A position in the list would change
/// when an edit removes a gage, and the run would then read the wrong file.
/// The hash is spelled out (64-bit FNV-1a) because bundles outlive the
/// program that wrote them, and the standard library's hasher promises
/// nothing from one release to the next.
fn distinct_name(referenced: &str) -> String {
    let hash = normal_path(referenced)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    let base = aux_basename(referenced);
    match base.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}-{hash:016x}.{ext}"),
        None => format!("{base}-{hash:016x}"),
    }
}

/// The name a reference's bytes are stored under in `aux/`, given every
/// file the model's run reads ([`uds_run_files`]). Everything that gathers,
/// attaches, carries or reports a file asks here, and [`stored_file`] reads
/// by the same rule.
///
/// It is the plain file name unless two references in the model share one
/// (`site1/rain.dat` and `site2/rain.dat`). Those are different records and
/// each gets a name of its own.
pub(crate) fn stored_name(referenced: &str, run_files: &[String]) -> String {
    // A name that cannot sit in `aux/` stays as it is, for
    // [`aux_file_path`] to refuse.
    let storable = aux_file_path(std::path::Path::new(""), referenced).is_some();
    if storable && shares_a_name(referenced, run_files) {
        distinct_name(referenced)
    } else {
        aux_basename(referenced).to_string()
    }
}

/// The file in `aux/` to read for a reference, or `None` when it is not
/// there or the name cannot sit there.
///
/// The reference's own name is tried first whatever the model says now,
/// because an edit can remove the reference it once shared a name with.
///
/// Bundles made before names were kept apart hold one plainly named file
/// for all the references that share it. Nothing records whose it is, so
/// that is an error naming them all.
pub(crate) fn stored_file(
    dir: &std::path::Path,
    referenced: &str,
    run_files: &[String],
) -> Result<Option<std::path::PathBuf>, String> {
    let Some(plain) = aux_file_path(dir, referenced) else {
        return Ok(None);
    };
    let own = dir.join(distinct_name(referenced));
    if own.is_file() {
        return Ok(Some(own));
    }
    if !plain.is_file() {
        return Ok(None);
    }
    let others = sharing_a_name(referenced, run_files);
    if others.is_empty() {
        return Ok(Some(plain));
    }
    let base = aux_basename(referenced);
    Err(format!(
        "this project's model reads different files that are all called \
         {base:?}: {}. The project was made by an older version of Hydra, \
         which kept only one of them, so the run could use the wrong data. \
         Import the model again as a new project to keep them all",
        quoted_list(std::iter::once(referenced).chain(others))
    ))
}

/// The names quoted and separated by commas, each said once.
fn quoted_list<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let mut quoted: Vec<String> = Vec::new();
    for name in names {
        let name = format!("\"{name}\"");
        if !quoted.contains(&name) {
            quoted.push(name);
        }
    }
    quoted.join(", ")
}

/// Which reference a file the user picked belongs to. `gathered_names` are
/// the stored names of the files already in hand.
///
/// The file name settles it unless several references share that name. Then
/// the folders do: the reference agreeing with the most of the picked path,
/// counted back from the file name. When that is a tie, a bare name still
/// waiting for its file takes it, since the model says nothing about its
/// folder. Otherwise nothing says which one was meant, and storing a record
/// under the wrong gage is worse than asking.
pub(crate) fn reference_for_picked(
    picked: &str,
    network: &hydra::uds::model::Network,
    gathered_names: &[String],
) -> Result<String, String> {
    let base = aux_basename(picked);
    let mut named = uds_sidecar_refs(network);
    named.retain(|s| aux_basename(&s.file).eq_ignore_ascii_case(base));
    let Some(first) = named.iter().find(|s| s.supported) else {
        return Err(match named.first() {
            Some(unsupported) => format!(
                "{} is declared by the model, but this format is not served yet, so \
                 attaching it would change nothing",
                unsupported.label
            ),
            None => format!(
                "the model does not reference a file named {base:?}. Check the \
                 model's [RAINGAGES] and climate declarations for the expected name"
            ),
        });
    };
    let run_files = uds_run_files(network);
    if !shares_a_name(&first.file, &run_files) {
        return Ok(first.file.clone());
    }

    let picked_path = normal_path(picked);
    let agreement = |file: &str| {
        normal_path(file)
            .rsplit('/')
            .zip(picked_path.rsplit('/'))
            .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
            .count()
    };
    let mut candidates: Vec<&str> = Vec::new();
    for source in named.iter().filter(|s| s.supported) {
        let path = normal_path(&source.file);
        if !candidates.iter().any(|c| normal_path(c) == path) {
            candidates.push(&source.file);
        }
    }
    let best = candidates.iter().map(|f| agreement(f)).max().unwrap_or(0);
    let mut closest = candidates.clone();
    closest.retain(|f| agreement(f) == best);
    if closest.len() > 1 {
        closest.retain(|f| {
            !normal_path(f).contains('/') && !gathered_names.contains(&stored_name(f, &run_files))
        });
    }
    match closest[..] {
        [only] => Ok(only.to_string()),
        _ => Err(format!(
            "the model reads several files called {base:?}: {}. Hydra tells \
             them apart by folder, and this file's folder does not match just \
             one of them. Put the file in a folder named as in the model, then \
             locate it again",
            quoted_list(candidates)
        )),
    }
}

/// External files a drainage model references, deduplicated in reference
/// order. `supported` says whether the run path consumes supplied bytes.
///
/// Rain records, climate records, hotstart state, routing inflows and the
/// rainfall, runoff and RDII interface formats all do: the run path reads
/// the same set the CLI reads. External `[TIMESERIES]` files do not. They
/// are parsed and written back, but no part of a run consumes one, so the
/// import says so rather than promising it.
///
/// This flag decides what the import asks the modeller to locate, so a
/// format the run needs and the import does not collect is a run that
/// fails on a file the user was never asked for.
pub(crate) fn uds_sidecar_refs(network: &hydra::uds::model::Network) -> Vec<SidecarSource> {
    use hydra::uds::model::{FileMode, GageSource, TemperatureSource, TimeSeriesSource};
    let mut out: Vec<SidecarSource> = Vec::new();
    let mut push = |file: &str, role: &str, supported: bool| {
        if !out.iter().any(|s| s.file == file) {
            out.push(SidecarSource {
                file: file.to_string(),
                label: format!("{role} \"{file}\""),
                supported,
            });
        }
    };
    for gage in &network.gages {
        if let GageSource::File { file, .. } = &gage.source {
            push(file, "rain file", true);
        }
    }
    if let Some(TemperatureSource::File { name, .. }) = &network.climate.temperature {
        push(name, "climate file", true);
    }
    let iface = &network.interface_files;
    if let Some(name) = &iface.hotstart_use {
        push(name, "hotstart file", true);
    }
    if let Some(name) = &iface.inflows {
        push(name, "routing inflows file", true);
    }
    for (slot, role) in [
        (&iface.rainfall, "rainfall interface file"),
        (&iface.runoff, "runoff interface file"),
        (&iface.rdii, "RDII interface file"),
    ] {
        if let Some((FileMode::Use, name)) = slot {
            push(name, role, true);
        }
    }
    for series in &network.timeseries {
        if let TimeSeriesSource::External { file } = &series.source {
            push(file, "data series file", false);
        }
    }
    out
}

/// The references whose bytes a run reads, as the model wrote them. These
/// are the ones a bundle stores, so they are the ones that can claim a
/// stored name.
pub(crate) fn uds_run_files(network: &hydra::uds::model::Network) -> Vec<String> {
    uds_sidecar_refs(network)
        .into_iter()
        .filter(|source| source.supported)
        .map(|source| source.file)
        .collect()
}

/// The references as [`SidecarRef`]s, `carried` answered by whether the
/// gathered bytes include the name this reference is stored under.
pub(crate) fn sidecar_status(
    network: &hydra::uds::model::Network,
    gathered_names: &[String],
) -> Vec<SidecarRef> {
    let run_files = uds_run_files(network);
    uds_sidecar_refs(network)
        .into_iter()
        .map(|source| {
            let stored = stored_name(&source.file, &run_files);
            SidecarRef {
                carried: gathered_names
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(&stored)),
                file: source.file,
                label: source.label,
                supported: source.supported,
            }
        })
        .collect()
}

/// Read what a picked model references from the folder it was picked in:
/// the path as written first, the bare file name second. Each file is
/// returned under the name it is to be stored under.
///
/// Only what a run can consume is gathered. An unsupported reference is
/// named to the wizard but never quietly held.
pub(crate) fn gather_aux_files(
    network: &hydra::uds::model::Network,
    dir: &std::path::Path,
) -> Vec<(String, Vec<u8>)> {
    let run_files = uds_run_files(network);
    run_files
        .iter()
        .filter_map(|file| {
            // A file beside the model answers for a path that no longer
            // exists, but not when two references would both claim it. Then
            // only the written path counts, with its separators put right in
            // case it came from Windows.
            let second = if shares_a_name(file, &run_files) {
                normal_path(file)
            } else {
                aux_basename(file).to_string()
            };
            let bytes = std::fs::read(dir.join(file))
                .or_else(|_| std::fs::read(dir.join(second)))
                .ok()?;
            Some((stored_name(file, &run_files), bytes))
        })
        .collect()
}

/// Write gathered auxiliary files into a project bundle's `base/aux/`,
/// under the names [`stored_name`] gave them.
pub(crate) fn write_aux_files(
    app_data: &std::path::Path,
    project_id: &str,
    files: &[(String, Vec<u8>)],
) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    let dir = crate::meta::bundle::aux_dir(app_data, project_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for (name, bytes) in files {
        // A name that cannot sit in `aux/` is skipped rather than failing
        // the write, so the files that can still land. The run then
        // refuses naming what it could not find, which is the report the
        // user can act on.
        let Some(path) = aux_file_path(&dir, name) else {
            tracing::warn!(file = %name, "auxiliary file name is not a plain file name; not stored");
            continue;
        };
        crate::meta::bundle::atomic_write(&path, bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Two identical catchments, each with its own gage. `first` and
    /// `second` are the two rain files as the model writes them.
    pub(crate) fn two_gage_model(first: &str, second: &str) -> String {
        format!(
            "\
[OPTIONS]
FLOW_UNITS    CFS
START_DATE    01/01/2020
END_DATE      01/01/2020
END_TIME      06:00:00

[RAINGAGES]
G1  VOLUME  1:00  1.0  FILE  \"{first}\"  STA  IN
G2  VOLUME  1:00  1.0  FILE  \"{second}\"  STA  IN

[SUBCATCHMENTS]
S1  G1  O1  10  100  500  0.5  0
S2  G2  O2  10  100  500  0.5  0

[SUBAREAS]
S1  0.012  0.1  0.05  0.05  25  OUTLET
S2  0.012  0.1  0.05  0.05  25  OUTLET

[INFILTRATION]
S1  3.0  0.5  4  7  0
S2  3.0  0.5  4  7  0

[OUTFALLS]
O1  97  FREE
O2  97  FREE
"
        )
    }

    /// A light storm and one twenty times heavier.
    pub(crate) const LIGHT: &[u8] = b"STA 2020 1 1 1 0 0.10\nSTA 2020 1 1 2 0 0.10\n";
    pub(crate) const HEAVY: &[u8] = b"STA 2020 1 1 1 0 2.00\nSTA 2020 1 1 2 0 2.00\n";

    /// Run the model against `aux` and say how many times more rain fell on
    /// the second catchment than on the first.
    pub(crate) fn rain_ratio(model: &str, aux: &std::path::Path) -> f64 {
        let (mut sim, _) =
            super::super::run_queue::open_uds_with_aux(model, None, aux).expect("the model opens");
        sim.run();
        let totals = sim.report_inputs().parcel_totals;
        assert!(totals[0].precip > 0.0, "it rains on the first catchment");
        totals[1].precip / totals[0].precip
    }

    fn network_of(model: &str) -> hydra::uds::model::Network {
        hydra::swmm::objects::parse_network(model).0
    }

    /// A folder on disk holding `files`, as a picked model's folder would.
    fn folder_of(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("source folder");
        for (name, bytes) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(path, bytes).expect("write");
        }
        dir
    }

    /// The defect: both files were stored as `rain.dat`, so one storm
    /// replaced the other and both catchments ran on it without a word.
    #[test]
    fn two_rain_files_that_share_a_name_each_reach_their_own_gage() {
        for (first, second) in [
            ("site1/rain.dat", "site2/rain.dat"),
            // One name is the bare one, and it sits beside the model.
            ("rain.dat", "site2/rain.dat"),
            // The names differ only in case, which is one file on Windows
            // and macOS.
            ("site1/Rain.dat", "site2/rain.DAT"),
        ] {
            let source = folder_of(&[(first, LIGHT), (second, HEAVY)]);
            let model = two_gage_model(first, second);
            let gathered = gather_aux_files(&network_of(&model), source.path());

            let app_data = tempfile::tempdir().expect("app data");
            write_aux_files(app_data.path(), "p1", &gathered).expect("writes");
            let aux = crate::meta::bundle::aux_dir(app_data.path(), "p1");
            let ratio = rain_ratio(&model, &aux);
            assert!((ratio - 20.0).abs() < 1e-6, "{first} and {second}: {ratio}");
        }
    }

    /// A bundle made before colliding names were kept apart holds one file
    /// for two references. Which one it is cannot be known, so the run says
    /// so and names both.
    #[test]
    fn a_bundle_that_already_lost_a_file_is_reported_and_not_run() {
        let aux = folder_of(&[("rain.dat", HEAVY)]);
        let model = two_gage_model("site1/rain.dat", "site2/rain.dat");
        let Err(err) = super::super::run_queue::open_uds_with_aux(&model, None, aux.path()) else {
            panic!("ran two gages on one record");
        };
        assert!(err.contains("site1/rain.dat"), "{err}");
        assert!(err.contains("site2/rain.dat"), "{err}");
        assert!(err.contains("Import the model again"), "{err}");

        // A scenario that has since dropped one of the gages still reads
        // from the same bundle.
        let scenario = model.replace("FILE  \"site1/rain.dat\"  STA  IN", "TIMESERIES  TS1")
            + "\n[TIMESERIES]\nTS1  1:00  0.1\n";
        let open = |base| super::super::run_queue::open_uds_with_aux(&scenario, base, aux.path());
        assert!(open(None).is_ok(), "the scenario opens on its own");
        let Err(err) = open(Some(&model)) else {
            panic!("ran the scenario on a record that may be the other gage's");
        };
        assert!(err.contains("site1/rain.dat"), "{err}");
    }

    /// Removing one of two gages must not change where the other's file is
    /// looked for.
    #[test]
    fn a_stored_name_survives_losing_the_reference_it_collided_with() {
        let model = two_gage_model("site1/rain.dat", "site2/rain.dat");
        let both = uds_run_files(&network_of(&model));
        let aux = folder_of(&[(&stored_name("site2/rain.dat", &both), HEAVY)]);
        let path = stored_file(aux.path(), "site2/rain.dat", &both[1..])
            .expect("not a collision")
            .expect("in the bundle");
        assert_eq!(std::fs::read(path).ok().as_deref(), Some(HEAVY));
        // The other one was never imported, which is a missing file and not
        // a lost one.
        assert_eq!(stored_file(aux.path(), "site1/rain.dat", &both), Ok(None));
    }

    /// Bundles on disk depend on these names, so they are pinned.
    #[test]
    fn stored_names_are_plain_unless_two_references_share_one() {
        let names = |refs: &[&str]| -> Vec<String> {
            let refs: Vec<String> = refs.iter().map(|r| (*r).to_string()).collect();
            refs.iter().map(|r| stored_name(r, &refs)).collect()
        };
        assert_eq!(
            names(&["site1/rain.dat", "site2/RAIN.dat", r"C:\data\climate.dat"]),
            [
                "rain-1c9bc28ffac41ac3.dat",
                "RAIN-2b75f98f4c4e86f0.dat",
                "climate.dat"
            ]
        );
        // Two spellings of one place are one file.
        assert_eq!(
            names(&[
                "site1/rain.dat",
                r".\site1\rain.dat",
                "site1/old/../rain.dat"
            ]),
            ["rain.dat", "rain.dat", "rain.dat"]
        );
        // A name that cannot be stored is still refused.
        let dir = std::path::Path::new("/aux");
        for name in names(&["a/C:rain.dat", "b/C:rain.dat", "../..", "a/.."]) {
            assert_eq!(aux_file_path(dir, &name), None, "{name}");
        }
    }

    /// A file no run reads is never stored, so it takes no name from one
    /// that is.
    #[test]
    fn an_unread_file_does_not_change_a_stored_name() {
        let model = two_gage_model("site1/rain.dat", "site1/rain.dat")
            + "\n[TIMESERIES]\nTS1  FILE  \"other/rain.dat\"\n";
        let network = network_of(&model);
        assert_eq!(uds_sidecar_refs(&network).len(), 2);
        let status = sidecar_status(&network, &["rain.dat".to_string()]);
        let carried: Vec<bool> = status.iter().map(|s| s.carried).collect();
        assert_eq!(carried, [true, false]);
    }

    /// A folder that is not there must not be papered over with the file
    /// beside the model: that file belongs to neither reference.
    #[test]
    fn a_file_beside_the_model_does_not_stand_in_for_two_references() {
        let source = folder_of(&[("rain.dat", HEAVY), ("site1/rain.dat", LIGHT)]);
        let network = network_of(&two_gage_model("site1/rain.dat", "site2/rain.dat"));
        let gathered = gather_aux_files(&network, source.path());
        assert_eq!(gathered.len(), 1);
        assert_eq!(gathered[0].1, LIGHT);

        let names: Vec<String> = gathered.into_iter().map(|(n, _)| n).collect();
        let carried: Vec<bool> = sidecar_status(&network, &names)
            .iter()
            .map(|s| s.carried)
            .collect();
        assert_eq!(carried, [true, false], "only the file in hand is ticked");
    }

    /// A minimal drainage model with one file-sourced gage.
    const FILE_GAGE_INP: &str = "\
[OPTIONS]
FLOW_UNITS  CMS

[RAINGAGES]
rg1  VOLUME  0:01  1.0  FILE  \"forcing/rain.dat\"  sta1  MM

[JUNCTIONS]
J1  10  2

[OUTFALLS]
O1  9  FREE

[CONDUITS]
C1  J1  O1  100  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.0  0  0  0
";

    /// `supported` decides what the import asks the modeller to locate, so
    /// it has to move with the run path. A format the run reads and the
    /// import does not collect is a run that fails on a file the user was
    /// never asked for; one the import collects and the run ignores is a
    /// file gathered for nothing.
    ///
    /// This is the import side of that invariant. The run side is
    /// `run_queue`'s own tests, which open a model against each of these.
    #[test]
    fn the_import_collects_exactly_what_a_run_reads() {
        const EVERY_SIDECAR: &str = "\
[OPTIONS]
FLOW_UNITS  CMS

[RAINGAGES]
rg1  VOLUME  0:01  1.0  FILE  \"rain.dat\"  sta1  MM

[TEMPERATURE]
FILE  climate.dat

[FILES]
USE HOTSTART   hot.hsf
USE INFLOWS    inflow.txt
USE RAINFALL   rain.iface
USE RUNOFF     runoff.iface
USE RDII       rdii.iface

[TIMESERIES]
TS1  FILE  \"series.dat\"

[JUNCTIONS]
J1  10  2

[OUTFALLS]
O1  9  FREE

[CONDUITS]
C1  J1  O1  100  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.0  0  0  0
";
        let (network, _) = hydra::swmm::objects::parse_network(EVERY_SIDECAR);
        let refs = uds_sidecar_refs(&network);
        let flag = |name: &str| {
            refs.iter()
                .find(|r| r.file == name)
                .unwrap_or_else(|| {
                    let names: Vec<&str> = refs.iter().map(|r| r.file.as_str()).collect();
                    panic!("{name} was not collected at all; the import asks for {names:?}")
                })
                .supported
        };

        // Everything a run reads, the import asks for.
        for name in [
            "rain.dat",
            "climate.dat",
            "hot.hsf",
            "inflow.txt",
            "rain.iface",
            "runoff.iface",
            "rdii.iface",
        ] {
            assert!(flag(name), "{name} is read by a run and must be collected");
        }

        // An external data series is parsed and written back, and no part
        // of a run consumes one, so the import says so rather than
        // promising it.
        assert!(!flag("series.dat"), "no run reads an external data series");
    }

    #[test]
    fn attach_covers_a_reference_and_refuses_a_stranger() {
        use super::super::network_dto::NetworkStateInner;
        let (network, _) = hydra::swmm::objects::parse_network(FILE_GAGE_INP);
        let mut inner = NetworkStateInner::LoadedUds {
            dirty: false,
            raw_text: FILE_GAGE_INP.to_string(),
            network: std::sync::Arc::new(network),
            aux_files: Vec::new(),
            owner_project_id: None,
            owner_scenario_id: None,
        };

        // A file the model never mentions is refused, not silently held.
        let err =
            super::super::projects::attach_aux_bytes(&mut inner, "unrelated.dat", b"x".to_vec())
                .unwrap_err();
        assert!(err.contains("unrelated.dat"), "{err}");

        // The referenced name attaches (matched by trailing name, case
        // apart) and the status flips to carried.
        let status = super::super::projects::attach_aux_bytes(
            &mut inner,
            "RAIN.DAT",
            b"sta1 2020 1 1 0 0 1.0\n".to_vec(),
        )
        .expect("attaches");
        assert_eq!(status.len(), 1);
        assert!(status[0].carried);

        // create_project's read side sees the gathered bytes.
        let NetworkStateInner::LoadedUds { aux_files, .. } = &inner else {
            unreachable!()
        };
        assert_eq!(aux_files.len(), 1);
        // Stored under the name the *model* wrote, not the picked file's:
        // the run path reads `rain.dat`, and on a case-sensitive
        // filesystem `RAIN.DAT` would be a different file.
        assert_eq!(aux_files[0].0, "rain.dat");
    }

    /// A model names its own auxiliary files, and an imported model is
    /// someone else's file. So the names that would leave `aux/` are
    /// refused rather than trimmed into something plausible.
    #[test]
    fn a_reference_that_would_leave_the_aux_directory_is_refused() {
        let dir = std::path::Path::new("/app/projects/p1/base/aux");

        // The ordinary cases still resolve, directories and all.
        for (name, expect) in [
            ("rain.dat", "rain.dat"),
            ("forcing/rain.dat", "rain.dat"),
            (r"C:\models\run\rain.dat", "rain.dat"),
            ("../rain.dat", "rain.dat"),
        ] {
            assert_eq!(
                aux_file_path(dir, name),
                Some(dir.join(expect)),
                "{name} should resolve to {expect}"
            );
        }

        for name in [
            "",
            ".",
            "..",
            "forcing/..",
            // A drive prefix and no separator: `Path::push` replaces the
            // whole path on Windows, so this would land on drive C.
            "C:rain.dat",
            r"sub\..",
        ] {
            assert_eq!(aux_file_path(dir, name), None, "{name:?} should be refused");
        }
    }

    /// The refusal has to hold at the write, not only in the helper.
    #[test]
    fn a_refused_reference_writes_nothing_and_lets_the_rest_through() {
        let app_data = tempfile::tempdir().expect("app data");
        write_aux_files(
            app_data.path(),
            "p1",
            &[
                ("C:escape.dat".into(), b"no".to_vec()),
                ("rain.dat".into(), b"yes".to_vec()),
            ],
        )
        .expect("the good file still lands");

        let aux = app_data.path().join("projects/p1/base/aux");
        assert_eq!(
            std::fs::read(aux.join("rain.dat")).ok(),
            Some(b"yes".into())
        );
        let stored: Vec<String> = std::fs::read_dir(&aux)
            .expect("aux dir")
            .filter_map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned()))
            .collect();
        assert_eq!(stored, ["rain.dat"], "only the plain name should be stored");
    }

    #[test]
    fn aux_files_land_in_the_bundles_aux_dir() {
        let app_data = tempfile::tempdir().expect("app data");
        write_aux_files(
            app_data.path(),
            "p1",
            &[("rain.dat".into(), b"sta1 2020 1 1 0 0 1.0\n".to_vec())],
        )
        .expect("writes");
        let written =
            std::fs::read(app_data.path().join("projects/p1/base/aux/rain.dat")).expect("readable");
        assert_eq!(written, b"sta1 2020 1 1 0 0 1.0\n");
    }
}
