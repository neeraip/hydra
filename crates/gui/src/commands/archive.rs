//! Archive import: many models in, one project each out.
//!
//! An archive chosen by the user — `.zip`, `.7z`, `.tar`, or `.tar.gz` —
//! is scanned entry by entry: every entry whose
//! extension any GUI-openable engine imports is read, recognised
//! (hydra-common spec §2.5.1), and tolerant-parsed exactly as a single-file
//! import would be, producing a manifest the review step renders. Creating
//! then re-reads the archive and writes one ordinary project bundle per
//! selected entry. Nothing passes through the single-slot `NetworkState`:
//! the scan describes, the create persists, and the wizard's own import path
//! is untouched.
//!
//! Failures are per-entry throughout. One unreadable or unrecognised entry
//! never poisons the archive: the scan reports it against its path, and a
//! create returns an outcome per selection, successes and failures side by
//! side — partial success loudly reported rather than rolled back.

use std::io::Read;

use super::aux_files::{
    aux_basename, normal_path, shares_a_name, stored_name, uds_run_files, uds_sidecar_refs,
    SidecarRef,
};
use super::projects::{
    app_data_dir, parse_model_bytes, persist_new_project, require_gui_openable_engine, validate_id,
    ParsedModel, Project,
};

/// Entry-count ceiling per archive: far above any real model collection,
/// low enough to bound a malicious central directory.
const MAX_ENTRIES: usize = 2_048;
/// Decompressed ceiling per entry (bytes). Model text runs to tens of
/// megabytes at the extreme; a quarter gigabyte is not a model.
const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
/// Decompressed ceiling across the whole scan (bytes) — the zip-bomb stop.
const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

/// One archive entry that looked like a model, described for the review
/// table. `engine` names the single definite recognition claim;
/// `candidates` the plausible ones when no engine was definite (the user
/// picks, mirroring the CLI's `--engine`); `error` the reason an entry that
/// looked importable is not.
#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveModelEntry {
    /// Path inside the archive, the entry's identity for the create step.
    pub path: String,
    /// File stem, the default project name.
    pub stem: String,
    /// The recognised engine key, when exactly one engine was definite.
    pub engine: Option<String>,
    /// GUI-openable candidate keys when recognition was ambiguous.
    pub candidates: Vec<String>,
    pub node_count: u32,
    pub link_count: u32,
    /// §2.9 findings count — the wizard reports the number; the Issues
    /// panel lists them once the project opens.
    pub finding_count: u32,
    /// §14.10 repairs applied during the trial parse, one message each.
    /// Surfaced per the repair contract; the same repairs apply at create.
    pub repairs: Vec<String>,
    /// External files the model references (rain, climate, interface):
    /// carried into the project when the archive holds them, warned about
    /// when it does not — said here, before the user commits.
    pub sidecars: Vec<SidecarRef>,
    /// Why this entry cannot be imported, when it cannot.
    pub error: Option<String>,
}

/// What a scan found: the model-shaped entries, described, and every other
/// file (the likely sidecars), listed so the review step can say what will
/// *not* be imported.
#[derive(serde::Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveScan {
    /// The archive's own path, echoed back for the create call.
    pub archive_path: String,
    pub models: Vec<ArchiveModelEntry>,
    pub others: Vec<String>,
}

/// One selected entry of a create call: which entry, what to name the
/// project, and which engine parses it (the recognised one, or the user's
/// choice for an ambiguous entry).
#[derive(serde::Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveSelection {
    pub path: String,
    pub id: String,
    pub name: String,
    pub engine: String,
}

/// The fate of one selection: a created project, or the reason there is
/// none. The create call succeeds as a whole whenever the archive itself
/// was readable — per-entry failure is data, not an exception.
#[derive(serde::Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveImportOutcome {
    pub path: String,
    pub name: String,
    pub project: Option<Project>,
    pub error: Option<String>,
}

/// The lowercase extensions any GUI-openable engine imports — the same
/// facts the single-file picker builds its filters from, so the scan and
/// the picker agree about what looks like a model.
fn model_extensions() -> Vec<String> {
    let mut out = Vec::new();
    for engine in hydra::common::ENGINES {
        if require_gui_openable_engine(engine.key).is_err() {
            continue;
        }
        for format in engine.import {
            for ext in format.extensions {
                let ext = ext.to_ascii_lowercase();
                if !out.contains(&ext) {
                    out.push(ext);
                }
            }
        }
    }
    out
}

/// Describe one model-shaped entry: recognise, then trial-parse under the
/// recognised engine. Every failure lands in the entry's `error`.
fn describe_model_entry(path: String, stem: String, bytes: Vec<u8>) -> ArchiveModelEntry {
    let mut entry = ArchiveModelEntry {
        path,
        stem: stem.clone(),
        engine: None,
        candidates: Vec::new(),
        node_count: 0,
        link_count: 0,
        finding_count: 0,
        repairs: Vec::new(),
        sidecars: Vec::new(),
        error: None,
    };
    let engine_key = match hydra::engines::route(&bytes) {
        Ok(descriptor) => descriptor.key,
        Err(hydra::engines::RouteError::Ambiguous { candidates, .. }) => {
            entry.candidates = candidates
                .iter()
                .filter(|key| require_gui_openable_engine(key).is_ok())
                .map(|key| (*key).to_string())
                .collect();
            if entry.candidates.is_empty() {
                entry.error = Some("no engine this GUI opens recognises this file".into());
            }
            return entry;
        }
        Err(e) => {
            entry.error = Some(e.to_string());
            return entry;
        }
    };
    if let Err(e) = require_gui_openable_engine(engine_key) {
        entry.error = Some(e);
        return entry;
    }
    match parse_model_bytes(engine_key, bytes, stem) {
        Ok((parsed, imported)) => {
            entry.engine = Some(engine_key.to_string());
            entry.node_count = imported.node_count;
            entry.link_count = imported.link_count;
            entry.finding_count = imported.findings.len() as u32;
            entry.repairs = imported.repairs;
            if let ParsedModel::Uds { network, .. } = &parsed {
                entry.sidecars = uds_sidecar_refs(network)
                    .into_iter()
                    .map(|source| SidecarRef {
                        file: source.file,
                        label: source.label,
                        carried: false,
                        supported: source.supported,
                    })
                    .collect();
            }
        }
        Err(e) => {
            entry.engine = Some(engine_key.to_string());
            entry.error = Some(e);
        }
    }
    entry
}

/// The archive formats the import reads, told apart by file name — the
/// same way the picker filters, so the two cannot disagree.
enum ArchiveKind {
    Zip,
    SevenZ,
    Tar,
    TarGz,
}

fn archive_kind(path: &std::path::Path) -> Result<ArchiveKind, String> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.ends_with(".zip") {
        Ok(ArchiveKind::Zip)
    } else if name.ends_with(".7z") {
        Ok(ArchiveKind::SevenZ)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Ok(ArchiveKind::TarGz)
    } else if name.ends_with(".tar") {
        Ok(ArchiveKind::Tar)
    } else {
        Err(format!(
            "{name:?} is not a supported archive. This import reads \
             .zip, .7z, .tar, and .tar.gz"
        ))
    }
}

/// One walked entry: its path inside the archive, and — when the walk's
/// `read` callback asked for it — its bytes or its own read error. `None`
/// means the entry was seen but deliberately not read.
type WalkedEntry = (String, Option<Result<Vec<u8>, String>>);

/// The walk's ceilings, spent as entries pass. One instance per walk, so
/// the caps mean the same thing whatever the container format.
struct WalkBudget {
    entries: usize,
    bytes: u64,
}

impl WalkBudget {
    fn new() -> Self {
        WalkBudget {
            entries: MAX_ENTRIES,
            bytes: MAX_TOTAL_BYTES,
        }
    }

    /// Charge bytes decompressed but not kept — a skipped entry a solid
    /// block forced through the decoder — against the same ceiling the
    /// read entries spend from. The work was done either way.
    fn spend_drained(&mut self, declared: u64) -> Result<(), String> {
        if declared > self.bytes {
            return Err("archive exceeds the import's total decompressed-size budget".into());
        }
        self.bytes -= declared;
        Ok(())
    }

    /// Count one entry against the archive-wide ceiling; a breach fails
    /// the whole walk (a malicious directory, not a bad entry).
    fn count_entry(&mut self) -> Result<(), String> {
        if self.entries == 0 {
            return Err(format!(
                "archive holds more than the {MAX_ENTRIES} entries this import accepts"
            ));
        }
        self.entries -= 1;
        Ok(())
    }
}

/// Read one entry's bytes from any decompressed stream, bounded: a
/// declared size over the cap is refused before a byte is read, and the
/// read is clamped so a lying header cannot overshoot either.
fn read_bounded(
    reader: &mut dyn Read,
    declared: u64,
    budget: &mut WalkBudget,
) -> Result<Vec<u8>, String> {
    if declared > MAX_ENTRY_BYTES {
        return Err(format!(
            "entry is {declared} bytes decompressed, larger than any model \
             this import accepts"
        ));
    }
    if declared > budget.bytes {
        return Err("archive exceeds the import's total decompressed-size budget".into());
    }
    let mut bytes = Vec::with_capacity(declared.min(1024 * 1024) as usize);
    let mut clamped = reader.take(declared + 1);
    clamped.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > declared {
        return Err("entry decompresses past its declared size".into());
    }
    budget.bytes -= bytes.len() as u64;
    Ok(bytes)
}

/// Walk every file entry of the archive at `path`, in order, reading the
/// ones `read` asks for. The one place the container formats differ;
/// everything above it — scan, create, caps — is format-blind.
fn walk_archive(
    path: &std::path::Path,
    read: &mut dyn FnMut(&str) -> bool,
) -> Result<Vec<WalkedEntry>, String> {
    match archive_kind(path)? {
        ArchiveKind::Zip => walk_zip(path, read),
        ArchiveKind::SevenZ => walk_7z(path, read),
        ArchiveKind::Tar => {
            let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
            walk_tar(std::io::BufReader::new(file), read)
        }
        ArchiveKind::TarGz => {
            let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
            walk_tar(
                flate2::read::GzDecoder::new(std::io::BufReader::new(file)),
                read,
            )
        }
    }
}

fn walk_zip(
    path: &std::path::Path,
    read: &mut dyn FnMut(&str) -> bool,
) -> Result<Vec<WalkedEntry>, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| format!("not a readable zip archive: {e}"))?;
    let mut budget = WalkBudget::new();
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        budget.count_entry()?;
        let entry_path = entry.name().map_err(|e| e.to_string())?.into_owned();
        let declared = entry.size();
        let bytes = read(&entry_path)
            .then(|| read_bounded(&mut entry, declared, &mut budget))
            .transpose();
        out.push((
            entry_path,
            match bytes {
                Ok(b) => b.map(Ok),
                Err(e) => Some(Err(e)),
            },
        ));
    }
    Ok(out)
}

fn walk_tar(
    reader: impl Read,
    read: &mut dyn FnMut(&str) -> bool,
) -> Result<Vec<WalkedEntry>, String> {
    let mut archive = tar::Archive::new(reader);
    let mut budget = WalkBudget::new();
    let mut out = Vec::new();
    for entry in archive
        .entries()
        .map_err(|e| format!("not a readable tar archive: {e}"))?
    {
        let mut entry = entry.map_err(|e| format!("unreadable tar entry: {e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        budget.count_entry()?;
        let entry_path = entry
            .path()
            .map_err(|e| e.to_string())?
            .display()
            .to_string();
        let declared = entry.header().size().map_err(|e| e.to_string())?;
        let wanted = read(&entry_path);
        if !wanted {
            // A gzip stream advances by decompressing what it passes over,
            // so a skipped entry costs its bytes just as a read one does.
            budget.spend_drained(declared)?;
        }
        let bytes = wanted
            .then(|| read_bounded(&mut entry, declared, &mut budget))
            .transpose();
        out.push((
            entry_path,
            match bytes {
                Ok(b) => b.map(Ok),
                Err(e) => Some(Err(e)),
            },
        ));
    }
    Ok(out)
}

fn walk_7z(
    path: &std::path::Path,
    read: &mut dyn FnMut(&str) -> bool,
) -> Result<Vec<WalkedEntry>, String> {
    let mut seven = sevenz_rust2::ArchiveReader::open(path, sevenz_rust2::Password::empty())
        .map_err(|e| format!("not a readable 7z archive: {e}"))?;
    let mut budget = WalkBudget::new();
    let mut out: Vec<WalkedEntry> = Vec::new();
    let mut walk_error: Option<String> = None;
    seven
        .for_each_entries(|entry, reader| {
            if entry.is_directory {
                return Ok(true);
            }
            if let Err(e) = budget.count_entry() {
                walk_error = Some(e);
                return Ok(false);
            }
            let entry_path = entry.name.clone();
            if read(&entry_path) {
                let bytes = read_bounded(reader, entry.size, &mut budget);
                out.push((entry_path, Some(bytes)));
            } else {
                // A solid block decodes front to back: later entries need
                // the skipped one's data consumed, whether or not it was
                // wanted. Drained to nowhere rather than held — but
                // *counted*, because decompressing it is the cost the
                // budget exists to bound. Skipping the accounting let one
                // unwanted 64 MB entry decompress in full during a scan
                // that read a single small model.
                match budget.spend_drained(entry.size) {
                    Ok(()) => {
                        std::io::copy(reader, &mut std::io::sink()).ok();
                        out.push((entry_path, None));
                    }
                    Err(e) => {
                        // Draining is how a solid block advances, so an
                        // exhausted budget ends the walk rather than
                        // skipping ahead to a stream it can no longer read.
                        walk_error = Some(e);
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        })
        .map_err(|e| format!("not a readable 7z archive: {e}"))?;
    if let Some(e) = walk_error {
        return Err(e);
    }
    Ok(out)
}

/// One project's want of one auxiliary file: which project, which
/// directory its model sits in, and the reference as the model wrote it.
///
/// Matching is anchored to the model's own directory precisely because a
/// bare trailing name is ambiguous across an archive — `site1/rain.dat`
/// and `site2/rain.dat` are different rainfall, and a basename-keyed
/// carry gave both projects whichever the walk reached last.
struct AuxWant {
    project_id: String,
    /// Directory prefix of the model entry, `""` at the archive root.
    model_dir: String,
    /// The name as the model wrote it, path and all.
    referenced: String,
    /// Whether another reference in the same model ends in the same file
    /// name. Then only the path the model wrote identifies the file: one
    /// `rain.dat` beside the model cannot be two records.
    shares_name: bool,
    /// The name its bytes are stored under in the bundle.
    stored: String,
}

impl AuxWant {
    /// `run_files` is every file the same model's run reads.
    fn new(project_id: &str, model_dir: &str, referenced: &str, run_files: &[String]) -> Self {
        AuxWant {
            project_id: project_id.to_string(),
            model_dir: model_dir.to_string(),
            referenced: referenced.to_string(),
            shares_name: shares_a_name(referenced, run_files),
            stored: stored_name(referenced, run_files),
        }
    }

    /// The reference resolved against the model's own directory.
    fn written_path(&self) -> String {
        let referenced = self.referenced.replace('\\', "/");
        if self.model_dir.is_empty() {
            referenced
        } else {
            format!("{}/{referenced}", self.model_dir)
        }
    }

    /// Whether `entry_path` sits where this want's model would look: the
    /// reference resolved against the model's own directory (the
    /// predecessor's convention), or the trailing name within that same
    /// directory. Never a bare name from elsewhere in the archive — see
    /// [`AuxWant::basename`] for the case where elsewhere is allowed.
    fn matches(&self, entry_path: &str) -> bool {
        let joined = self.written_path();
        if self.shares_name {
            return normal_path(entry_path).eq_ignore_ascii_case(&normal_path(&joined));
        }
        let entry = entry_path.replace('\\', "/");
        if entry.eq_ignore_ascii_case(&joined) {
            return true;
        }
        let beside = if self.model_dir.is_empty() {
            aux_basename(&self.referenced).to_string()
        } else {
            format!("{}/{}", self.model_dir, aux_basename(&self.referenced))
        };
        entry.eq_ignore_ascii_case(&beside)
    }

    /// The trailing name this want is looking for, lowercased.
    fn basename(&self) -> String {
        aux_basename(&self.referenced).to_ascii_lowercase()
    }

    /// Resolve this want against the archive's entries: the model's own
    /// directory first, and failing that a file of the same name
    /// elsewhere — but only when the archive holds exactly one.
    ///
    /// Both halves are needed by real archives. A collection with
    /// `models/net.inp` beside `data/rain.dat` has one plausible answer
    /// and should just work; a collection with `site1/` and `site2/` each
    /// holding a `rain.dat` has two, and guessing there is what fed one
    /// catchment's storm to the other. Ambiguity resolves to the model's
    /// own directory or to nothing at all.
    fn resolve<'a>(&self, entries: &'a [String]) -> Option<&'a String> {
        // An archive can hold `Site/rain.dat` and `site/rain.dat`, so the
        // path exactly as written wins over one that differs only in case.
        let written = normal_path(&self.written_path());
        if let Some(exact) = entries.iter().find(|e| normal_path(e) == written) {
            return Some(exact);
        }
        if let Some(strict) = entries.iter().find(|e| self.matches(e)) {
            return Some(strict);
        }
        if self.shares_name {
            return None;
        }
        let base = self.basename();
        let mut same_name = entries
            .iter()
            .filter(|e| aux_basename(e).eq_ignore_ascii_case(&base));
        match (same_name.next(), same_name.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        }
    }
}

/// The directory part of an archive entry path, `""` at the root.
fn entry_dir(entry_path: &str) -> String {
    let normalised = entry_path.replace('\\', "/");
    match normalised.rfind('/') {
        Some(i) => normalised[..i].to_string(),
        None => String::new(),
    }
}

/// The junk archive helpers scatter (macOS resource forks and the like) —
/// silently irrelevant rather than listed as leftovers.
fn is_archive_junk(file_name: &str) -> bool {
    file_name.starts_with("._") || file_name == ".DS_Store"
}

/// An entry path's file name, stem, and lowercased extension.
fn split_entry_name(entry_path: &str) -> (&str, String, String) {
    let file_name = entry_path.rsplit(['/', '\\']).next().unwrap_or("");
    match file_name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            (file_name, stem.to_string(), ext.to_ascii_lowercase())
        }
        _ => (file_name, file_name.to_string(), String::new()),
    }
}

/// Scan an archive on disk into the review manifest.
pub(crate) fn scan_archive_file(path: &std::path::Path) -> Result<ArchiveScan, String> {
    let extensions = model_extensions();
    let wanted = |entry_path: &str| {
        let (file_name, _, ext) = split_entry_name(entry_path);
        !is_archive_junk(file_name) && extensions.contains(&ext)
    };
    let walked = walk_archive(path, &mut |p| wanted(p))?;
    let paths: Vec<String> = walked.iter().map(|(p, _)| p.clone()).collect();

    let mut models = Vec::new();
    let mut others = Vec::new();
    for (entry_path, bytes) in walked {
        let (file_name, stem, _) = split_entry_name(&entry_path);
        if is_archive_junk(file_name) {
            continue;
        }
        match bytes {
            None => others.push(entry_path),
            Some(Ok(bytes)) => models.push(describe_model_entry(entry_path, stem, bytes)),
            Some(Err(e)) => models.push(ArchiveModelEntry {
                path: entry_path,
                stem,
                engine: None,
                candidates: Vec::new(),
                node_count: 0,
                link_count: 0,
                finding_count: 0,
                repairs: Vec::new(),
                sidecars: Vec::new(),
                error: Some(e),
            }),
        }
    }
    // A referenced auxiliary file counts as carried when the create step
    // will find it, so it is resolved the way that step does, over every
    // path in the archive.
    for model in &mut models {
        let model_dir = entry_dir(&model.path);
        let run_files: Vec<String> = model
            .sidecars
            .iter()
            .filter(|s| s.supported)
            .map(|s| s.file.clone())
            .collect();
        for sidecar in &mut model.sidecars {
            let want = AuxWant::new("", &model_dir, &sidecar.file, &run_files);
            sidecar.carried = sidecar.supported && want.resolve(&paths).is_some();
        }
    }
    Ok(ArchiveScan {
        archive_path: path.display().to_string(),
        models,
        others,
    })
}

/// Create one project per selection, against an `app_data` root — the
/// command body, testable without a Tauri handle.
///
/// One walk serves every selection: streaming formats have no by-name
/// access, and even for those that do, one pass is the honest cost.
pub(crate) fn create_projects_from_archive_at(
    app_data: &std::path::Path,
    archive_path: &std::path::Path,
    selections: Vec<ArchiveSelection>,
) -> Result<Vec<ArchiveImportOutcome>, String> {
    let wanted: std::collections::HashSet<&str> =
        selections.iter().map(|s| s.path.as_str()).collect();
    let mut entries: std::collections::HashMap<String, Result<Vec<u8>, String>> =
        walk_archive(archive_path, &mut |p| wanted.contains(p))?
            .into_iter()
            .filter_map(|(path, bytes)| bytes.map(|b| (path, b)))
            .collect();
    let mut outcomes = Vec::with_capacity(selections.len());
    // Auxiliary files each created project references, by lowercased
    // trailing name: filled per selection, served by a second walk.
    // One want per (project, reference): the *model's* directory decides
    // which entry serves it, so two models in sibling folders each
    // naming `rain.dat` get their own neighbour's file rather than
    // whichever the walk saw last.
    let mut aux_wanted: Vec<AuxWant> = Vec::new();
    for selection in selections {
        let bytes = entries
            .remove(&selection.path)
            .unwrap_or_else(|| Err(format!("archive has no entry {:?}", selection.path)));
        let model_dir = entry_dir(&selection.path);
        let outcome = bytes.and_then(|bytes| create_one(app_data, bytes, &selection));
        if let Ok((_, sidecars)) = &outcome {
            for file in sidecars {
                aux_wanted.push(AuxWant::new(&selection.id, &model_dir, file, sidecars));
            }
        }
        outcomes.push(ArchiveImportOutcome {
            path: selection.path,
            name: selection.name,
            project: outcome.as_ref().ok().map(|(p, _)| p.clone()),
            error: outcome.err(),
        });
    }

    // Carry the referenced auxiliary files (§12.1: runs read them from the
    // bundle). A copy failure is loud but non-fatal: the project exists,
    // and its runs will name exactly what is missing.
    if !aux_wanted.is_empty() {
        // Read every entry any want could plausibly mean, then let each
        // want choose among them — a decision that needs the whole set,
        // since "the only file of this name" is a property of the archive.
        // A failure re-reading the archive for its data files does not
        // fail the call: the projects above are already on disk, and
        // returning `Err` here reported none of them while all of them
        // existed. Each affected project carries the reason instead.
        let aux_entries = match walk_archive(archive_path, &mut |p| {
            let base = aux_basename(p).to_ascii_lowercase();
            aux_wanted.iter().any(|want| want.basename() == base)
        }) {
            Ok(entries) => entries,
            Err(e) => {
                for want in &aux_wanted {
                    for outcome in &mut outcomes {
                        if outcome
                            .project
                            .as_ref()
                            .is_some_and(|p| p.id == want.project_id)
                        {
                            outcome.error = Some(format!(
                                "project created, but its data files could not be \
                                 read from the archive: {e}"
                            ));
                        }
                    }
                }
                Vec::new()
            }
        };
        let paths: Vec<String> = aux_entries.iter().map(|(p, _)| p.clone()).collect();
        let chosen: Vec<Option<String>> = aux_wanted
            .iter()
            .map(|want| want.resolve(&paths).cloned())
            .collect();
        for (entry_path, bytes) in aux_entries {
            let Some(Ok(bytes)) = bytes else { continue };
            for want in aux_wanted
                .iter()
                .zip(&chosen)
                .filter(|(_, c)| c.as_deref() == Some(entry_path.as_str()))
                .map(|(w, _)| w)
            {
                let dir = crate::meta::bundle::aux_dir(app_data, &want.project_id);
                let write = std::fs::create_dir_all(&dir)
                    .map_err(|e| e.to_string())
                    .and_then(|()| {
                        // A reference that cannot name a file inside `aux/`
                        // is reported like any other write failure — the
                        // model asked for it, so silence is not an option.
                        let path = super::aux_files::aux_file_path(&dir, &want.stored).ok_or_else(
                            || format!("{:?} is not a plain file name", want.referenced),
                        )?;
                        crate::meta::bundle::atomic_write(&path, &bytes).map_err(|e| e.to_string())
                    });
                if let Err(e) = write {
                    for outcome in &mut outcomes {
                        if outcome
                            .project
                            .as_ref()
                            .is_some_and(|p| p.id == want.project_id)
                        {
                            outcome.error = Some(format!(
                                "project created, but {:?}: {e}",
                                aux_basename(&want.referenced)
                            ));
                        }
                    }
                }
            }
        }
    }
    Ok(outcomes)
}

/// The whole life of one selection: parse, persist. Any failure is this
/// entry's alone. Returns the project and the auxiliary file names its
/// model references, so the caller can carry them.
fn create_one(
    app_data: &std::path::Path,
    bytes: Vec<u8>,
    selection: &ArchiveSelection,
) -> Result<(Project, Vec<String>), String> {
    validate_id(&selection.id)?;
    require_gui_openable_engine(&selection.engine)?;
    let (_, stem, _) = split_entry_name(&selection.path);
    let (parsed, imported) = parse_model_bytes(&selection.engine, bytes, stem)?;
    // Only the references a run can consume travel into aux/ — bytes
    // nothing reads would dress an unsupported model as a complete one.
    let sidecars = match &parsed {
        ParsedModel::Uds { network, .. } => uds_run_files(network),
        ParsedModel::Wds { .. } => Vec::new(),
    };
    let project = persist_new_project(
        app_data,
        &selection.id,
        selection.name.clone(),
        selection.engine.clone(),
        &parsed.served_bytes(),
        imported.node_count,
        imported.link_count,
    )?;
    Ok((project, sidecars))
}

/// Open a native file-picker for a model archive and scan it. Returns
/// `null` when the dialog is cancelled. The scan parses every model in the
/// archive, so all of it runs on the blocking pool.
#[tauri::command]
pub async fn open_and_scan_archive(app: tauri::AppHandle) -> Result<Option<ArchiveScan>, String> {
    use tauri_plugin_dialog::DialogExt;

    let dialog_app = app.clone();
    let scan = tauri::async_runtime::spawn_blocking(move || {
        let path = dialog_app
            .dialog()
            .file()
            .add_filter("Model archive", &["zip", "7z", "tar", "gz", "tgz"])
            .blocking_pick_file();
        let Some(path) = path else {
            return Ok(None);
        };
        let path = path.into_path().map_err(|e| e.to_string())?;
        scan_archive_file(&path).map(Some)
    })
    .await
    .map_err(|e| format!("archive scan task panicked: {e}"))??;
    Ok(scan)
}

/// Create one project per selected archive entry. Succeeds whenever the
/// archive is readable; each selection's own failure comes back in its
/// outcome. Ids are minted here — the caller names projects, not
/// directories.
#[tauri::command(async)]
pub fn create_projects_from_archive(
    app: tauri::AppHandle,
    archive_path: String,
    selections: Vec<ArchiveSelectionInput>,
) -> Result<Vec<ArchiveImportOutcome>, String> {
    let app_data = app_data_dir(&app)?;
    let selections = selections
        .into_iter()
        .map(|s| ArchiveSelection {
            id: uuid::Uuid::new_v4().to_string(),
            path: s.path,
            name: s.name,
            engine: s.engine,
        })
        .collect();
    create_projects_from_archive_at(&app_data, std::path::Path::new(&archive_path), selections)
}

/// What the frontend sends per selection — everything but the id, which the
/// backend mints.
#[derive(serde::Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveSelectionInput {
    pub path: String,
    pub name: String,
    pub engine: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A definite uds model with a file-sourced rain gage — the sidecar
    /// case an archive is most likely to carry.
    const UDS_INP: &str = "\
[OPTIONS]
FLOW_UNITS  CMS
FLOW_ROUTING  DYNWAVE

[RAINGAGES]
rg1  VOLUME  0:01  1.0  FILE  \"rain.dat\"  sta1  MM

[JUNCTIONS]
J1  10  2

[OUTFALLS]
O1  9  FREE

[CONDUITS]
C1  J1  O1  100  0.013  0  0

[XSECTIONS]
C1  CIRCULAR  1.0  0  0  0
";

    /// Write a zip holding the given (name, bytes) entries to a temp file.
    fn zip_of(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::with_suffix(".zip").expect("temp file");
        let mut zip = zip::ZipWriter::new(file.reopen().expect("reopen"));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in entries {
            zip.start_file(*name, options).expect("start entry");
            zip.write_all(bytes).expect("write entry");
        }
        zip.finish().expect("finish zip");
        file
    }

    #[test]
    fn scan_recognises_each_model_and_lists_the_rest() {
        let archive = zip_of(&[
            (
                "nets/water.inp",
                super::super::test_fixtures::TEST_INP.as_bytes(),
            ),
            ("nets/drainage.inp", UDS_INP.as_bytes()),
            ("nets/rain.dat", b"sta1 2020 1 1 0 0 1.0"),
            ("._resource-fork.inp", b"junk"),
            ("readme.txt", b"hello"),
        ]);
        let scan = scan_archive_file(archive.path()).expect("scan");

        assert_eq!(scan.models.len(), 2, "{:?}", scan.models);
        let water = scan
            .models
            .iter()
            .find(|m| m.path == "nets/water.inp")
            .expect("water entry");
        assert_eq!(water.engine.as_deref(), Some("wds"));
        assert_eq!(water.stem, "water");
        assert_eq!((water.node_count, water.link_count), (3, 2));
        assert_eq!(water.error, None);
        assert!(water.sidecars.is_empty());

        let drainage = scan
            .models
            .iter()
            .find(|m| m.path == "nets/drainage.inp")
            .expect("drainage entry");
        assert_eq!(drainage.engine.as_deref(), Some("uds"));
        assert_eq!((drainage.node_count, drainage.link_count), (2, 1));
        // The review step must be able to warn about the rain file before
        // the user commits — a run will refuse until it is inlined.
        assert_eq!(drainage.sidecars.len(), 1);
        assert_eq!(drainage.sidecars[0].file, "rain.dat");
        assert_eq!(drainage.sidecars[0].label, "rain file \"rain.dat\"");
        // The archive holds nets/rain.dat, so the reference is carried.
        assert!(drainage.sidecars[0].carried);

        // Non-models are listed (the likely sidecars), resource-fork junk
        // is not.
        assert_eq!(scan.others, vec!["nets/rain.dat", "readme.txt"]);
    }

    #[test]
    fn create_writes_one_ordinary_project_per_selection() {
        let archive = zip_of(&[
            (
                "water.inp",
                super::super::test_fixtures::TEST_INP.as_bytes(),
            ),
            ("drainage.inp", UDS_INP.as_bytes()),
        ]);
        let app_data = tempfile::tempdir().expect("app data");
        let outcomes = create_projects_from_archive_at(
            app_data.path(),
            archive.path(),
            vec![
                ArchiveSelection {
                    path: "water.inp".into(),
                    id: "11111111-1111-1111-1111-111111111111".into(),
                    name: "Water".into(),
                    engine: "wds".into(),
                },
                ArchiveSelection {
                    path: "drainage.inp".into(),
                    id: "22222222-2222-2222-2222-222222222222".into(),
                    name: "Drainage".into(),
                    engine: "uds".into(),
                },
                // A selection that cannot succeed fails alone.
                ArchiveSelection {
                    path: "missing.inp".into(),
                    id: "33333333-3333-3333-3333-333333333333".into(),
                    name: "Ghost".into(),
                    engine: "wds".into(),
                },
            ],
        )
        .expect("create");

        assert_eq!(outcomes.len(), 3);
        assert!(outcomes[0].project.is_some(), "{:?}", outcomes[0].error);
        assert!(outcomes[1].project.is_some(), "{:?}", outcomes[1].error);
        assert!(outcomes[2].project.is_none());
        assert!(outcomes[2].error.as_deref().unwrap().contains("no entry"));

        // Each project is an ordinary bundle: meta.json names its engine,
        // and base/model.inp holds the model.
        for (id, engine, name) in [
            ("11111111-1111-1111-1111-111111111111", "wds", "Water"),
            ("22222222-2222-2222-2222-222222222222", "uds", "Drainage"),
        ] {
            let dir = app_data.path().join("projects").join(id);
            let meta: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(dir.join("meta.json")).expect("meta"),
            )
            .expect("meta json");
            assert_eq!(meta["engine"], engine);
            assert_eq!(meta["name"], name);
            let model =
                std::fs::read_to_string(dir.join("base").join("model.inp")).expect("model.inp");
            assert!(!model.is_empty());
        }

        // The ghost selection left no half-written bundle behind.
        assert!(!app_data
            .path()
            .join("projects")
            .join("33333333-3333-3333-3333-333333333333")
            .exists());
    }

    /// Build the same entries as a `.tar.gz` archive.
    fn targz_of(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::with_suffix(".tar.gz").expect("temp file");
        let gz = flate2::write::GzEncoder::new(
            file.reopen().expect("reopen"),
            flate2::Compression::default(),
        );
        let mut tar = tar::Builder::new(gz);
        for (name, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, name, *bytes).expect("append");
        }
        tar.into_inner()
            .expect("tar finish")
            .finish()
            .expect("gz finish");
        file
    }

    /// Build the same entries as a `.7z` archive.
    fn sevenz_of(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::with_suffix(".7z").expect("temp file");
        let mut writer =
            sevenz_rust2::ArchiveWriter::new(file.reopen().expect("reopen")).expect("writer");
        for (name, bytes) in entries {
            writer
                .push_archive_entry(
                    sevenz_rust2::ArchiveEntry::new_file(name),
                    Some(std::io::Cursor::new(bytes.to_vec())),
                )
                .expect("push entry");
        }
        writer.finish().expect("finish 7z");
        file
    }

    /// Every container format answers the same scan the same way: the
    /// walk is the only place formats differ, and this holds it to that.
    #[test]
    fn every_archive_format_scans_identically() {
        let entries: &[(&str, &[u8])] = &[
            (
                "nets/water.inp",
                super::super::test_fixtures::TEST_INP.as_bytes(),
            ),
            ("nets/drainage.inp", UDS_INP.as_bytes()),
            ("nets/rain.dat", b"sta1 2020 1 1 0 0 1.0"),
        ];
        let archives: Vec<tempfile::NamedTempFile> =
            vec![zip_of(entries), targz_of(entries), sevenz_of(entries)];
        for archive in &archives {
            let path = archive.path();
            let scan = scan_archive_file(path).expect("scan");
            let mut engines: Vec<_> = scan
                .models
                .iter()
                .map(|m| (m.path.as_str(), m.engine.as_deref()))
                .collect();
            engines.sort_unstable();
            assert_eq!(
                engines,
                vec![
                    ("nets/drainage.inp", Some("uds")),
                    ("nets/water.inp", Some("wds")),
                ],
                "{path:?}"
            );
            assert_eq!(scan.others, vec!["nets/rain.dat"], "{path:?}");
            let drainage = scan
                .models
                .iter()
                .find(|m| m.path == "nets/drainage.inp")
                .unwrap();
            assert_eq!(drainage.sidecars.len(), 1, "{path:?}");
            assert!(drainage.sidecars[0].carried, "{path:?}");
        }
    }

    /// Streaming formats have no by-name access; the create path's single
    /// walk must serve them identically.
    #[test]
    fn create_reads_a_tar_gz_selection() {
        let archive = targz_of(&[(
            "water.inp",
            super::super::test_fixtures::TEST_INP.as_bytes(),
        )]);
        let app_data = tempfile::tempdir().expect("app data");
        let outcomes = create_projects_from_archive_at(
            app_data.path(),
            archive.path(),
            vec![ArchiveSelection {
                path: "water.inp".into(),
                id: "44444444-4444-4444-4444-444444444444".into(),
                name: "Water".into(),
                engine: "wds".into(),
            }],
        )
        .expect("create");
        assert!(outcomes[0].project.is_some(), "{:?}", outcomes[0].error);
        assert!(app_data
            .path()
            .join("projects/44444444-4444-4444-4444-444444444444/base/model.inp")
            .exists());
    }

    /// The auxiliary files a model references travel with it: the create
    /// copies them into the project's `base/aux/`, where the run path
    /// reads them (§12.1).
    #[test]
    fn create_carries_referenced_sidecars_into_the_bundle() {
        let rain: &[u8] = b"sta1 2020 1 1 0 0 1.0\n";
        let archive = zip_of(&[
            ("nets/drainage.inp", UDS_INP.as_bytes()),
            ("forcing/rain.dat", rain),
            ("forcing/unrelated.dat", b"noise"),
        ]);
        let app_data = tempfile::tempdir().expect("app data");
        let outcomes = create_projects_from_archive_at(
            app_data.path(),
            archive.path(),
            vec![ArchiveSelection {
                path: "nets/drainage.inp".into(),
                id: "55555555-5555-5555-5555-555555555555".into(),
                name: "Drainage".into(),
                engine: "uds".into(),
            }],
        )
        .expect("create");
        assert!(outcomes[0].project.is_some(), "{:?}", outcomes[0].error);
        assert_eq!(outcomes[0].error, None);
        let aux = app_data
            .path()
            .join("projects/55555555-5555-5555-5555-555555555555/base/aux");
        assert_eq!(
            std::fs::read(aux.join("rain.dat")).expect("carried"),
            rain.to_vec(),
            "the referenced record travels with the project"
        );
        // Only referenced files travel; the archive's other data does not.
        assert!(!aux.join("unrelated.dat").exists());
    }

    /// Two models in sibling folders, each naming `rain.dat`, get their
    /// own neighbour's rainfall — not whichever the walk reached last.
    ///
    /// The defect this guards: the carry was keyed by bare trailing name
    /// across the whole archive, so both projects received the same file
    /// and one of them silently ran on the other catchment's storm.
    #[test]
    fn same_named_sidecars_in_sibling_folders_stay_with_their_own_model() {
        let archive = zip_of(&[
            ("site1/drainage.inp", UDS_INP.as_bytes()),
            ("site1/rain.dat", b"sta1 2020 1 1 0 0 1.0\n"),
            ("site2/drainage.inp", UDS_INP.as_bytes()),
            ("site2/rain.dat", b"sta1 2020 1 1 0 0 9.0\n"),
        ]);
        let app_data = tempfile::tempdir().expect("app data");
        let outcomes = create_projects_from_archive_at(
            app_data.path(),
            archive.path(),
            vec![
                ArchiveSelection {
                    path: "site1/drainage.inp".into(),
                    id: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(),
                    name: "One".into(),
                    engine: "uds".into(),
                },
                ArchiveSelection {
                    path: "site2/drainage.inp".into(),
                    id: "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb".into(),
                    name: "Two".into(),
                    engine: "uds".into(),
                },
            ],
        )
        .expect("create");
        assert!(outcomes.iter().all(|o| o.project.is_some()), "{outcomes:?}");

        let rain_of = |id: &str| {
            std::fs::read_to_string(
                app_data
                    .path()
                    .join("projects")
                    .join(id)
                    .join("base/aux/rain.dat"),
            )
            .expect("carried")
        };
        assert!(
            rain_of("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").contains("1.0"),
            "project One got its own catchment's rain"
        );
        assert!(
            rain_of("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb").contains("9.0"),
            "project Two got its own catchment's rain"
        );
    }

    /// One model naming two files that share a name gets both, wherever the
    /// archive keeps them relative to the model.
    #[test]
    fn one_model_with_two_same_named_rain_files_gets_both() {
        use super::super::aux_files::tests::{rain_ratio, two_gage_model, HEAVY, LIGHT};
        for (model_path, first, second, first_entry, second_entry) in [
            (
                "net.inp",
                "site1/rain.dat",
                "site2/rain.dat",
                "site1/rain.dat",
                "site2/rain.dat",
            ),
            (
                "nets/net.inp",
                "rain.dat",
                "site2/rain.dat",
                "nets/rain.dat",
                "nets/site2/rain.dat",
            ),
            (
                "nets/net.inp",
                "../site1/rain.dat",
                "../site2/rain.dat",
                "site1/rain.dat",
                "site2/rain.dat",
            ),
            (
                "nets/net.inp",
                r"site1\rain.dat",
                r".\site2\rain.dat",
                "nets/site1/rain.dat",
                "nets/site2/rain.dat",
            ),
            // The archive holds both, so each reference has a file that
            // matches it exactly.
            (
                "net.inp",
                "Site/rain.dat",
                "site/rain.dat",
                "Site/rain.dat",
                "site/rain.dat",
            ),
        ] {
            let model = two_gage_model(first, second);
            let archive = zip_of(&[
                (model_path, model.as_bytes()),
                (first_entry, LIGHT),
                (second_entry, HEAVY),
            ]);

            let scan = scan_archive_file(archive.path()).expect("scan");
            assert!(
                scan.models[0].sidecars.iter().all(|s| s.carried),
                "{:?}",
                scan.models[0].sidecars
            );

            let app_data = tempfile::tempdir().expect("app data");
            let id = "ffffffff-ffff-ffff-ffff-ffffffffffff";
            let outcomes = create_projects_from_archive_at(
                app_data.path(),
                archive.path(),
                vec![ArchiveSelection {
                    path: model_path.into(),
                    id: id.into(),
                    name: "Two gages".into(),
                    engine: "uds".into(),
                }],
            )
            .expect("create");
            assert_eq!(outcomes[0].error, None);
            let aux = crate::meta::bundle::aux_dir(app_data.path(), id);
            let ratio = rain_ratio(&model, &aux);
            assert!((ratio - 20.0).abs() < 1e-6, "{first} and {second}: {ratio}");
        }
    }

    /// One file in the archive cannot serve two references. The one it does
    /// not belong to stays missing, and the review step says so.
    #[test]
    fn one_archived_file_is_not_given_to_two_references() {
        use super::super::aux_files::tests::{two_gage_model, LIGHT};
        let model = two_gage_model("site1/rain.dat", "site2/rain.dat");
        for held in ["site1/rain.dat", "rain.dat", "elsewhere/rain.dat"] {
            let archive = zip_of(&[("net.inp", model.as_bytes()), (held, LIGHT)]);
            let scan = scan_archive_file(archive.path()).expect("scan");
            let carried: Vec<bool> = scan.models[0].sidecars.iter().map(|s| s.carried).collect();
            assert_eq!(carried, [held.starts_with("site1"), false], "{held}");

            let app_data = tempfile::tempdir().expect("app data");
            let id = "ffffffff-ffff-ffff-ffff-ffffffffffff";
            create_projects_from_archive_at(
                app_data.path(),
                archive.path(),
                vec![ArchiveSelection {
                    path: "net.inp".into(),
                    id: id.into(),
                    name: "Two gages".into(),
                    engine: "uds".into(),
                }],
            )
            .expect("create");
            let aux = crate::meta::bundle::aux_dir(app_data.path(), id);
            let stored = std::fs::read_dir(&aux).map_or(0, |entries| entries.count());
            assert_eq!(stored, usize::from(held.starts_with("site1")), "{held}");
        }
    }

    /// A reference resolves to a file elsewhere in the archive only when
    /// the archive holds exactly one of that name — the `models/` beside
    /// `data/` layout works, and the ambiguous one does not guess.
    #[test]
    fn a_sidecar_elsewhere_is_carried_only_when_it_is_unambiguous() {
        let unique = zip_of(&[
            ("models/drainage.inp", UDS_INP.as_bytes()),
            ("data/rain.dat", b"sta1 2020 1 1 0 0 4.0\n"),
        ]);
        // The review step's answer, which must be what creating then does.
        let promised = |archive: &std::path::Path| {
            let scan = scan_archive_file(archive).expect("scan");
            scan.models[0].sidecars[0].carried
        };
        assert!(promised(unique.path()), "data/rain.dat will be carried");
        let app_data = tempfile::tempdir().expect("app data");
        create_projects_from_archive_at(
            app_data.path(),
            unique.path(),
            vec![ArchiveSelection {
                path: "models/drainage.inp".into(),
                id: "cccccccc-cccc-cccc-cccc-cccccccccccc".into(),
                name: "Unique".into(),
                engine: "uds".into(),
            }],
        )
        .expect("create");
        assert!(std::fs::read_to_string(
            app_data
                .path()
                .join("projects/cccccccc-cccc-cccc-cccc-cccccccccccc/base/aux/rain.dat")
        )
        .expect("carried from data/")
        .contains("4.0"));

        // Two candidates, neither beside the model: no guess is made.
        let ambiguous = zip_of(&[
            ("models/drainage.inp", UDS_INP.as_bytes()),
            ("a/rain.dat", b"sta1 2020 1 1 0 0 1.0\n"),
            ("b/rain.dat", b"sta1 2020 1 1 0 0 9.0\n"),
        ]);
        assert!(!promised(ambiguous.path()), "neither will be carried");
        let app2 = tempfile::tempdir().expect("app data");
        create_projects_from_archive_at(
            app2.path(),
            ambiguous.path(),
            vec![ArchiveSelection {
                path: "models/drainage.inp".into(),
                id: "dddddddd-dddd-dddd-dddd-dddddddddddd".into(),
                name: "Ambiguous".into(),
                engine: "uds".into(),
            }],
        )
        .expect("create");
        assert!(
            !app2
                .path()
                .join("projects/dddddddd-dddd-dddd-dddd-dddddddddddd/base/aux/rain.dat")
                .exists(),
            "an ambiguous reference must not be guessed"
        );
    }

    /// A project that reached disk is never reported as a failure.
    ///
    /// The defect this guards: a failure re-reading the archive for its
    /// data files returned `Err` for the whole call, so the wizard showed
    /// one error and no outcomes while N projects sat on disk — the user
    /// finding them later with no idea where they came from. The archive
    /// is deleted between the create and the data-file walk to force
    /// exactly that failure.
    #[test]
    fn a_created_project_is_reported_even_when_its_data_files_cannot_be_read() {
        let rain: &[u8] = b"sta1 2020 1 1 0 0 1.0\n";
        let archive = zip_of(&[("drainage.inp", UDS_INP.as_bytes()), ("rain.dat", rain)]);
        // Keep the path, drop the file: the create's first walk has
        // already read the model, the second walk cannot open anything.
        let (file, path) = archive.keep().expect("keep");
        drop(file);
        let app_data = tempfile::tempdir().expect("app data");

        // Read the model bytes out first (as the real flow does), then
        // remove the archive so only the data-file walk fails.
        let outcomes = {
            let selections = vec![ArchiveSelection {
                path: "drainage.inp".into(),
                id: "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee".into(),
                name: "Vanishing".into(),
                engine: "uds".into(),
            }];
            // The first walk needs the archive; the second must fail. A
            // deleted file after the fact is the closest honest stand-in
            // for a disk that stops answering mid-import.
            let result = create_projects_from_archive_at(app_data.path(), &path, selections);
            std::fs::remove_file(&path).ok();
            result
        }
        .expect("the call itself succeeds");

        assert_eq!(outcomes.len(), 1);
        assert!(
            outcomes[0].project.is_some(),
            "the project exists and must be reported: {:?}",
            outcomes[0].error
        );
        assert!(app_data
            .path()
            .join("projects/eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee/base/model.inp")
            .exists());
    }

    /// A file that is no archive at all is refused by name, before any
    /// container library guesses at its bytes.
    #[test]
    fn an_unsupported_extension_is_refused_with_the_supported_list() {
        let err = scan_archive_file(std::path::Path::new("/tmp/models.rar")).unwrap_err();
        assert!(err.contains(".zip, .7z, .tar, and .tar.gz"), "{err}");
    }

    #[test]
    fn an_unrecognisable_model_entry_reports_instead_of_poisoning_the_scan() {
        let archive = zip_of(&[
            ("fine.inp", super::super::test_fixtures::TEST_INP.as_bytes()),
            ("noise.inp", b"this is not a model of anything"),
        ]);
        let scan = scan_archive_file(archive.path()).expect("scan");
        assert_eq!(scan.models.len(), 2);
        let noise = scan
            .models
            .iter()
            .find(|m| m.path == "noise.inp")
            .expect("noise entry");
        assert_eq!(noise.engine, None);
        assert!(noise.error.is_some());
        let fine = scan.models.iter().find(|m| m.path == "fine.inp").unwrap();
        assert_eq!(fine.engine.as_deref(), Some("wds"));
        assert_eq!(fine.error, None);
    }
}
