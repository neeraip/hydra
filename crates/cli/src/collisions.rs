//! Refusing an output path that names a file the user would lose.
//!
//! Every output is opened with truncation, so a path that names the model
//! destroys it, and one that names another output leaves neither usable.
//! Both used to exit 0. `hydra run` (either engine) and `hydra report` list
//! what they are about to read and write here before writing anything, along
//! with the data files a drainage model declares and the run does not read.

use std::path::{Path, PathBuf};

/// A file a command reads, writes or must leave alone, with the words the
/// user knows it by.
#[derive(Debug, Clone)]
pub(crate) struct NamedPath {
    /// The flag, or the model section and keyword, that named the file.
    label: String,
    path: PathBuf,
    /// Two files of one family may share a path. See [`Self::in_family`].
    family: Option<&'static str>,
}

impl NamedPath {
    pub(crate) fn new(label: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            label: label.into(),
            path: path.into(),
            family: None,
        }
    }

    /// Exempt this file from comparison with others of the same family.
    ///
    /// For pairs the model itself declares and the predecessor runs: a
    /// hotstart that is loaded and then replaced by the end state, and
    /// several control measures reporting to one name.
    pub(crate) fn in_family(mut self, family: &'static str) -> Self {
        self.family = Some(family);
        self
    }
}

/// The files `--results` produces: the results, and the warnings beside
/// them. Shared by both engines' run paths.
pub(crate) fn results_outputs(results: &str) -> Vec<NamedPath> {
    vec![
        NamedPath::new("--results", results),
        NamedPath::new(
            "the warnings file written beside --results",
            hydra::engines::warnings_path(Path::new(results)),
        ),
    ]
}

/// Report the first collision as an input error and return its exit code.
///
/// Call this before the first output is created: refusing is only worth
/// anything while every file is still as the user left it.
pub(crate) fn refuse(reads: &[NamedPath], writes: &[NamedPath]) -> Result<(), i32> {
    match find(reads, writes) {
        Some(message) => {
            crate::emit_error("input/arguments", &message, None, None);
            Err(crate::EXIT_INPUT)
        }
        None => Ok(()),
    }
}

/// The message for the first output that shares a file with an input or
/// with another output, or `None` when every output has a file to itself.
fn find(reads: &[NamedPath], writes: &[NamedPath]) -> Option<String> {
    let identify = |named: &NamedPath| FileId::of(&named.path);
    let reads: Vec<_> = reads.iter().map(|n| (n, identify(n))).collect();
    let writes: Vec<_> = writes
        .iter()
        .filter(|n| !is_standard_stream(&n.path))
        .map(|n| (n, identify(n)))
        .collect();
    let collide = |(a, a_id): &(&NamedPath, Option<FileId>),
                   (b, b_id): &(&NamedPath, Option<FileId>)| {
        let exempt = a.family.is_some() && a.family == b.family;
        !exempt && matches!((a_id, b_id), (Some(a), Some(b)) if a.same_file(b))
    };

    for (i, write) in writes.iter().enumerate() {
        if let Some(read) = reads.iter().find(|read| collide(write, read)) {
            return Some(format!(
                "{} names the same file as {} ({}) and would overwrite it. \
                 Give each its own path. Nothing was written",
                write.0.label,
                read.0.label,
                spellings(write.0, read.0),
            ));
        }
        if let Some(other) = writes[..i].iter().find(|other| collide(write, other)) {
            return Some(format!(
                "{} names the same file as {} ({}). \
                 Give each its own path. Nothing was written",
                write.0.label,
                other.0.label,
                spellings(write.0, other.0),
            ));
        }
    }
    None
}

/// The path as the user wrote it, or both spellings when they differ.
fn spellings(a: &NamedPath, b: &NamedPath) -> String {
    let (a, b) = (a.path.display().to_string(), b.path.display().to_string());
    if a == b {
        a
    } else {
        format!("{a} and {b}")
    }
}

/// Whether a path is one of the names for this process's own streams, or
/// the null device on Windows, whose metadata does not say it is a device.
///
/// On Linux these resolve to whatever the shell redirected them to, which
/// may be a regular file. Sending two outputs there is the user's choice
/// all the same. The list is by name, because other files under `/dev`
/// (`/dev/shm`) are ordinary ones worth protecting.
fn is_standard_stream(path: &Path) -> bool {
    ["/dev/stdin", "/dev/stdout", "/dev/stderr"]
        .iter()
        .any(|name| path == Path::new(name))
        || path.starts_with("/dev/fd")
        || path.starts_with("/proc/self/fd")
        || (cfg!(windows) && path.as_os_str().eq_ignore_ascii_case("nul"))
}

/// Which file a path leads to, whether or not that file exists yet.
#[derive(Debug)]
struct FileId {
    /// The path with symbolic links, `.` and `..` resolved.
    resolved: PathBuf,
    /// Device and inode, which see through hard links. `None` for a file
    /// that does not exist, or a platform with no stable equivalent.
    inode: Option<(u64, u64)>,
    exists: bool,
}

impl FileId {
    /// `None` when writing to the path cannot damage a file: it leads to a
    /// device, a pipe or a directory, or into a directory that is not there.
    /// The open itself reports the ones that are mistakes.
    fn of(path: &Path) -> Option<Self> {
        if let Ok(meta) = std::fs::metadata(path) {
            return meta.is_file().then(|| Self {
                resolved: std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
                inode: inode_of(&meta),
                exists: true,
            });
        }
        // Creating a file through a dangling link creates its target, so
        // follow the links by hand. The bound ends a link that loops.
        let mut path = path.to_path_buf();
        for _ in 0..40 {
            let parent = match path.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                _ => Path::new("."),
            };
            match std::fs::read_link(&path) {
                Ok(target) => path = parent.join(target),
                Err(_) => {
                    return Some(Self {
                        resolved: std::fs::canonicalize(parent).ok()?.join(path.file_name()?),
                        inode: None,
                        exists: false,
                    })
                }
            }
        }
        None
    }

    fn same_file(&self, other: &Self) -> bool {
        if self.resolved == other.resolved || (self.inode.is_some() && self.inode == other.inode) {
            return true;
        }
        // Resolving an existing file settles its case. Two that do not exist
        // yet have to be compared by the rules of the directory they share.
        !self.exists
            && !other.exists
            && self.resolved.parent() == other.resolved.parent()
            && lowercase_name(&self.resolved) == lowercase_name(&other.resolved)
            && self.resolved.parent().is_some_and(ignores_case)
    }
}

fn lowercase_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

/// Whether two names differing only in case are one file in `dir`.
///
/// Asked of the directory itself, through a file already in it, because the
/// platform does not settle it: macOS volumes can be case-sensitive and
/// Linux mounts can be the opposite. A directory with nothing to ask gets
/// the platform's usual answer.
fn ignores_case(dir: &Path) -> bool {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let flipped: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_lowercase() {
                    c.to_ascii_uppercase()
                } else {
                    c.to_ascii_lowercase()
                }
            })
            .collect();
        if flipped == name {
            continue;
        }
        let Ok(as_listed) = std::fs::metadata(dir.join(name)) else {
            continue;
        };
        return std::fs::metadata(dir.join(&flipped)).is_ok_and(|other| {
            match (inode_of(&as_listed), inode_of(&other)) {
                (Some(a), Some(b)) => a == b,
                // No identity to compare. The other spelling opening at all
                // is the evidence there is.
                _ => true,
            }
        });
    }
    cfg!(any(target_os = "macos", windows))
}

#[cfg(unix)]
fn inode_of(meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn inode_of(_: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().expect("tempdir")
    }

    fn one(label: &str, path: impl Into<PathBuf>) -> Vec<NamedPath> {
        vec![NamedPath::new(label, path)]
    }

    #[test]
    fn files_of_their_own_are_no_collision() {
        let d = dir();
        let model = d.path().join("m.inp");
        std::fs::write(&model, "x").expect("write");
        std::fs::write(d.path().join("old.out"), "x").expect("write");
        let mut writes = results_outputs(d.path().join("old.out").to_str().expect("utf-8"));
        writes.extend(one("--summary", d.path().join("new.rpt")));
        assert_eq!(find(&one("the model", model), &writes), None);
    }

    #[test]
    fn a_relative_spelling_of_an_input_is_the_input() {
        let d = dir();
        std::fs::create_dir(d.path().join("sub")).expect("mkdir");
        let model = d.path().join("m.inp");
        std::fs::write(&model, "x").expect("write");
        let around = d.path().join("sub").join("..").join("m.inp");
        let message = find(&one("the model", &model), &one("--summary", &around)).expect("refused");
        for part in ["--summary", "the model", "sub", "would overwrite"] {
            assert!(message.contains(part), "no {part:?} in {message}");
        }
    }

    #[test]
    fn outputs_that_do_not_exist_yet_are_compared_after_resolving() {
        let d = dir();
        std::fs::create_dir(d.path().join("sub")).expect("mkdir");
        let writes = [
            NamedPath::new("--results", d.path().join("a.out")),
            NamedPath::new("--summary", d.path().join("sub").join("..").join("a.out")),
        ];
        let message = find(&[], &writes).expect("refused");
        assert!(message.contains("--results") && message.contains("--summary"));
    }

    #[test]
    fn one_name_in_two_directories_is_two_files() {
        let d = dir();
        std::fs::create_dir(d.path().join("sub")).expect("mkdir");
        let writes = [
            NamedPath::new("--results", d.path().join("a.out")),
            NamedPath::new("--summary", d.path().join("sub").join("a.out")),
        ];
        assert_eq!(find(&[], &writes), None);
    }

    /// The expected answer comes from the filesystem, not the platform, so
    /// this holds on either kind of volume.
    #[test]
    fn case_only_matters_where_the_directory_says_it_does() {
        let d = dir();
        std::fs::write(d.path().join("probe"), "x").expect("write");
        let folds = d.path().join("PROBE").exists();
        assert_eq!(ignores_case(d.path()), folds);

        let new_pair = [
            NamedPath::new("--results", d.path().join("run.out")),
            NamedPath::new("--summary", d.path().join("RUN.out")),
        ];
        assert_eq!(find(&[], &new_pair).is_some(), folds);

        let existing = find(
            &one("the model", d.path().join("probe")),
            &one("--summary", d.path().join("PROBE")),
        );
        assert_eq!(existing.is_some(), folds);
    }

    #[test]
    fn a_missing_directory_is_left_for_the_open_to_report() {
        let d = dir();
        let nowhere = d.path().join("none").join("a.out");
        let writes = [
            NamedPath::new("--results", &nowhere),
            NamedPath::new("--summary", &nowhere),
        ];
        assert_eq!(find(&[], &writes), None);
    }

    #[test]
    fn only_files_of_one_family_may_share_a_path() {
        let d = dir();
        let shared = d.path().join("state.hsf");
        let used = [NamedPath::new("USE", &shared).in_family("hotstart")];
        let saved = [NamedPath::new("SAVE", &shared).in_family("hotstart")];
        let other = [NamedPath::new("REPORT", &shared).in_family("lid")];
        assert_eq!(find(&used, &saved), None);
        assert!(find(&used, &other).is_some());
        assert!(find(&used, &one("--results", &shared)).is_some());
        // No family is not a family.
        assert!(find(&one("--resume", &shared), &one("--results", &shared)).is_some());
    }

    #[test]
    fn only_the_stream_names_are_exempt_by_name() {
        for stream in ["/dev/stdout", "/dev/stderr", "/dev/fd/1", "/proc/self/fd/1"] {
            assert!(is_standard_stream(Path::new(stream)), "{stream}");
        }
        for file in ["/dev/shm/m.inp", "/dev/stdout.rpt", "stdout", "/dev/fdx"] {
            assert!(!is_standard_stream(Path::new(file)), "{file}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_to_the_file_they_reach() {
        use std::os::unix::fs::symlink;
        let d = dir();
        let model = d.path().join("m.inp");
        std::fs::write(&model, "x").expect("write");
        let reads = one("the model", &model);

        symlink("m.inp", d.path().join("soft")).expect("symlink");
        assert!(find(&reads, &one("--summary", d.path().join("soft"))).is_some());

        std::fs::hard_link(&model, d.path().join("hard")).expect("hard link");
        assert!(find(&reads, &one("--summary", d.path().join("hard"))).is_some());

        // Creating through a dangling link creates what it points at.
        symlink("later.out", d.path().join("dangling")).expect("symlink");
        let writes = [
            NamedPath::new("--results", d.path().join("dangling")),
            NamedPath::new("--summary", d.path().join("later.out")),
        ];
        assert!(find(&[], &writes).is_some());

        // A link that loops ends in no file at all, and must end.
        symlink("loop", d.path().join("loop")).expect("symlink");
        assert!(FileId::of(&d.path().join("loop")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_device_may_be_shared() {
        let writes = [
            NamedPath::new("--results", "/dev/null"),
            NamedPath::new("--summary", "/dev/null"),
        ];
        assert_eq!(find(&one("the model", "/dev/null"), &writes), None);
    }
}
