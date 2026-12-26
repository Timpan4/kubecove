//! What a path is, and what one directory holds.
use super::exec::{ContainerExec, Exit, Output, failed, missing, run};
use super::path::{as_directory, split};
use crate::models::{
    AppError, AppErrorKind, ContainerFileEntry, ContainerFileKind, ContainerFilesListing,
    MAX_CONTAINER_FILE_ENTRIES,
};
use chrono::{DateTime, SecondsFormat};
use uuid::Uuid;

const MAX_LISTING_BYTES: usize = 4 * 1024 * 1024;
const NAMES_ONLY: &str =
    "This container has no find or stat, so types, sizes and dates are missing.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileStat {
    pub(super) mode: u32,
    pub(super) size: u64,
    pub(super) modified: i64,
    pub(super) device: u64,
    pub(super) inode: u64,
}

impl FileStat {
    pub(super) fn kind(self) -> ContainerFileKind {
        match self.mode & 0o170_000 {
            0o100_000 => ContainerFileKind::File,
            0o040_000 => ContainerFileKind::Directory,
            0o120_000 => ContainerFileKind::Symlink,
            _ => ContainerFileKind::Special,
        }
    }

    pub(super) fn entry(self, name: &str) -> ContainerFileEntry {
        let kind = self.kind();
        ContainerFileEntry {
            name: name.into(),
            kind,
            size: (kind == ContainerFileKind::File).then_some(self.size),
            modified_at: DateTime::from_timestamp(self.modified, 0)
                .map(|time| time.to_rfc3339_opts(SecondsFormat::Secs, true)),
        }
    }

    /// Reads `%f %s %Y %d %i`, and returns what follows it.
    fn parse(text: &str) -> Option<(Self, &str)> {
        let mut parts = text.splitn(6, ' ');
        let stat = Self {
            mode: u32::from_str_radix(parts.next()?, 16).ok()?,
            size: parts.next()?.parse().ok()?,
            modified: parts.next()?.parse().ok()?,
            device: parts.next()?.parse().ok()?,
            inode: parts.next()?.trim_end().parse().ok()?,
        };
        Some((stat, parts.next().unwrap_or_default()))
    }
}

pub(super) fn not_found(path: &str, container: &str) -> AppError {
    AppError::new(
        format!("{path} was not found in container {container}."),
        AppErrorKind::NotFound,
    )
}

fn names_nothing(stderr: &str) -> bool {
    stderr.contains("No such file or directory") || stderr.contains("Not a directory")
}

/// What `path` is, without following it. A path that ends in `/` follows a link to a directory.
/// `None` only when the container says that nothing is there.
pub(super) async fn stat<E: ContainerExec>(
    exec: &E,
    path: &str,
) -> Result<Option<FileStat>, AppError> {
    let output = run(exec, &["stat", "-c", "%f %s %Y %d %i", "--", path], 1024).await?;
    if output.exit == Exit::Success
        && let Some((stat, _)) = FileStat::parse(&String::from_utf8_lossy(&output.stdout))
    {
        return Ok(Some(stat));
    }
    if matches!(output.exit, Exit::Failed(_)) && names_nothing(&output.stderr) {
        return Ok(None);
    }
    Err(failed(
        exec.container(),
        "stat",
        &output.exit,
        &output.stderr,
    ))
}

/// What every path is, in the same order. An error when one of them cannot be read.
pub(super) async fn stat_all<E: ContainerExec>(
    exec: &E,
    paths: &[String],
) -> Result<Vec<FileStat>, AppError> {
    let mut parts = vec!["stat", "-c", "%f %s %Y %d %i", "--"];
    parts.extend(paths.iter().map(String::as_str));
    let output = run(exec, &parts, 1024 * paths.len()).await?;
    let found: Vec<_> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| FileStat::parse(line).map(|(stat, _)| stat))
        .collect();
    if output.exit == Exit::Success && found.len() == paths.len() {
        return Ok(found);
    }
    if matches!(output.exit, Exit::Failed(_))
        && names_nothing(&output.stderr)
        && let Some(path) = paths.last()
    {
        return Err(not_found(path, exec.container()));
    }
    Err(failed(
        exec.container(),
        "stat",
        &output.exit,
        &output.stderr,
    ))
}

pub(super) async fn list<E: ContainerExec>(
    exec: &E,
    path: String,
) -> Result<ContainerFilesListing, AppError> {
    let directory = as_directory(&path);
    // A file name can hold anything but `/`, also a line break and a line that looks like ours. The
    // marker of each record cannot be known to whoever named the files.
    let marker = Uuid::new_v4().simple().to_string();
    let format = format!("{marker} %f %s %Y %d %i %n");
    let output = run(
        exec,
        &[
            "find",
            &directory,
            "-mindepth",
            "1",
            "-maxdepth",
            "1",
            "-exec",
            "stat",
            "-c",
            &format,
            "--",
            "{}",
            "+",
        ],
        MAX_LISTING_BYTES,
    )
    .await?;
    let no_stat = ["'stat'", "‘stat’", "find: stat:"]
        .iter()
        .any(|text| output.stderr.contains(text));
    let found = records(&output, &marker);
    // `find` also fails when one entry vanished or could not be read. Then the rest still counts.
    let (mut entries, cut, note) = if output.exit == Exit::Success && !no_stat || !found.is_empty()
    {
        (found, output.cut, None)
    } else if output.exit == Exit::Lost
        || names_nothing(&output.stderr) && !no_stat
        || output.stderr.contains("Permission denied")
    {
        return Err(refused(exec, &path, "find", &output));
    } else {
        // Without `find` or `stat`, or with one that lacks these options.
        let (entries, cut) = names(exec, &path, &directory).await?;
        (entries, cut, Some(NAMES_ONLY.to_owned()))
    };
    entries.sort_by(|a, b| {
        let file = |entry: &ContainerFileEntry| entry.kind != ContainerFileKind::Directory;
        file(a).cmp(&file(b)).then_with(|| a.name.cmp(&b.name))
    });
    let truncated = cut || entries.len() > MAX_CONTAINER_FILE_ENTRIES;
    entries.truncate(MAX_CONTAINER_FILE_ENTRIES);
    Ok(ContainerFilesListing {
        parent: split(&path).map(|(parent, _)| parent.to_owned()),
        path,
        entries,
        truncated,
        note,
    })
}

fn records(output: &Output, marker: &str) -> Vec<ContainerFileEntry> {
    let text = String::from_utf8_lossy(&output.stdout);
    let mut records: Vec<_> = text.split(&format!("{marker} ")).skip(1).collect();
    if output.cut {
        records.pop();
    }
    records
        .into_iter()
        .filter_map(|record| {
            let (stat, path) = FileStat::parse(record.strip_suffix('\n').unwrap_or(record))?;
            let (_, name) = path.rsplit_once('/')?;
            Some(stat.entry(name))
        })
        .collect()
}

/// The names alone, for a container that has only `ls`.
async fn names<E: ContainerExec>(
    exec: &E,
    path: &str,
    directory: &str,
) -> Result<(Vec<ContainerFileEntry>, bool), AppError> {
    let output = run(exec, &["ls", "-1Ap", "--", directory], MAX_LISTING_BYTES).await?;
    if output.exit == Exit::Missing {
        return Err(missing(exec.container(), "ls"));
    }
    if output.exit != Exit::Success && output.stdout.is_empty() {
        return Err(refused(exec, path, "ls", &output));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines: Vec<_> = text.lines().collect();
    if output.cut {
        lines.pop();
    }
    let entries = lines
        .into_iter()
        .map(|line| {
            let (name, kind) = match line.strip_suffix('/') {
                Some(name) => (name, ContainerFileKind::Directory),
                None => (line, ContainerFileKind::Unknown),
            };
            ContainerFileEntry {
                name: name.into(),
                kind,
                size: None,
                modified_at: None,
            }
        })
        .collect();
    Ok((entries, output.cut))
}

fn refused<E: ContainerExec>(exec: &E, path: &str, tool: &str, output: &Output) -> AppError {
    if output.stderr.contains("Not a directory") {
        return AppError::new(
            format!("{path} is not a directory."),
            AppErrorKind::Validation,
        );
    }
    if output.exit != Exit::Lost && names_nothing(&output.stderr) {
        return not_found(path, exec.container());
    }
    failed(exec.container(), tool, &output.exit, &output.stderr)
}
