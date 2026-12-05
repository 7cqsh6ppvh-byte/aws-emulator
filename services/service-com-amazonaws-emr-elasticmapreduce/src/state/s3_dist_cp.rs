// SPDX-License-Identifier: CC0-1.0

//! `s3-dist-cp`: the Amazon EMR tool that COPIES objects between Amazon S3 locations, and
//! AGGREGATES the ones a pattern groups together, as the environment of a step's command line
//! provides it.
//!
//! # The rule this module implements
//!
//! "command-runner.jar … lets you run commands on your cluster" (Amazon EMR documentation), so
//! a `command-runner.jar` step's arguments are a command line and what that command line does
//! is the step's own work. An Amazon EMR release installs S3DistCp on its nodes, and that tool
//! "copies data from `--src` to `--dest`"; `--groupBy` "concatenates files that match" the
//! expression it carries, naming each concatenation after the capture groups of the match, and
//! `--targetSize` is "the size, in mebibytes, of the files to create" out of one such group
//! (Amazon EMR Release Guide, S3DistCp options). The sources are left where they are — the tool
//! copies — and with `--groupBy` in force an object the expression does not match is no part of
//! the job, so nothing of it reaches the destination.
//!
//! So a step whose command is this tool really performs that work: the objects under `--src`
//! are read, grouped and written under `--dest` through this emulator's own object store, and
//! the status the command exits with is the status the step ends in — zero once every object
//! the job covered was written, as `AddJobFlowSteps` documents, and the tool's own failure when
//! one of them could not be read or written.
//!
//! This module is ONE PROGRAM of that command line's environment
//! ([`::service_common::posix_shell_session`], whose session-local utilities, bounds and
//! containment are stated there). The calls it makes are the SAME program's as every other
//! Amazon S3 call of that command line ([`super::step_command_transfers`]): the same
//! credential, the same budget and the same per-object ceiling, over the in-process callback.
//! No host command, process or shell is started here, no host path is opened and no socket is
//! reached.
//!
//! An invocation outside the options above — another option of the tool, a source or a
//! destination outside Amazon S3, a `--groupBy` with no capture group — is answered with `None`,
//! which the session reports as a command it could not run and the step then reports as work
//! that was not run. Nothing a caller can write makes that list longer.

use ::service_common::posix_shell_session::{
    command_base_name, EnvironmentPrograms, ProgramFiles, ProgramOutcome,
};

use super::*;

/// The name a command line invokes the tool by.
pub const S3_DIST_CP_PROGRAM: &str = "s3-dist-cp";

/// The options the tool is asked for, as the Release Guide spells them.
const SOURCE_OPTION: &str = "--src";
const DESTINATION_OPTION: &str = "--dest";
const GROUP_BY_OPTION: &str = "--groupBy";
const TARGET_SIZE_OPTION: &str = "--targetSize";
const SOURCE_PATTERN_OPTION: &str = "--srcPattern";

/// The status the tool exits with when the job it ran copied what it covered.
const PERFORMED: i32 = 0;

/// The status it exits with when it could not copy: "a non-zero exit code" is what the tool
/// answers for a copy that did not happen.
const REFUSED: i32 = 1;

/// How many objects under `--src` ONE job walks.
///
/// CHOSEN: the ceiling on what one step's command costs, beside the per-object ceiling every
/// Amazon S3 call of a command line carries ([`MAX_TRANSFERRED_BYTES`]).
const MAX_SOURCE_OBJECTS: usize = 1024;

/// How many bytes one mebibyte of `--targetSize` is.
const BYTES_PER_MEBIBYTE: u64 = 1024 * 1024;

/// How large the COMPILED form of one of this tool's expressions may be.
///
/// CHOSEN: the ceiling on what reading one command line's `--groupBy` or `--srcPattern` costs
/// this host, far above any real expression; a pattern whose compiled form is larger is one
/// this tool reports it could not read rather than one it spends the host on.
const MAX_EXPRESSION_BYTES: usize = 64 * 1024;

/// What one invocation of the tool asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Requested {
    /// `--src`: the bucket and the key prefix the objects to copy lie under.
    source: ObjectPlace,
    /// `--dest`: the bucket and the key prefix the job writes under.
    destination: ObjectPlace,
    /// `--groupBy`, where the invocation carries one: the expression whose matches are
    /// concatenated, and whose capture groups name each concatenation.
    group_by: Option<String>,
    /// `--srcPattern`, where the invocation carries one: the expression a source object's path
    /// must match to be part of the job at all.
    source_pattern: Option<String>,
    /// `--targetSize`, in mebibytes, where the invocation carries one.
    target_size: Option<u64>,
}

/// A PLACE of the object store: the bucket, and the key prefix under it, which is what a source
/// or a destination of this tool names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ObjectPlace {
    bucket: String,
    /// The prefix, empty for the bucket's own root and otherwise ending in the separator: both
    /// ends of this tool are DIRECTORIES, whether or not the command line wrote the separator.
    prefix: String,
}

impl ObjectPlace {
    /// The place `written` names, and `None` for a path outside Amazon S3 — a local path, an
    /// HDFS path, another scheme — which is an end this program performs nothing for.
    fn of(written: &str) -> Option<Self> {
        let rest = S3_URI_SCHEMES
            .iter()
            .find_map(|scheme| written.strip_prefix(scheme))?;
        let (bucket, key) = match rest.split_once('/') {
            Some((bucket, key)) => (bucket, key),
            None => (rest, ""),
        };
        if bucket.is_empty() {
            return None;
        }
        let key = key.trim_end_matches('/');
        Some(Self {
            bucket: bucket.to_string(),
            prefix: if key.is_empty() {
                String::new()
            } else {
                format!("{key}/")
            },
        })
    }

    /// The object at `key` of this place's bucket, as the store addresses one.
    fn object(&self, key: &str) -> S3Object {
        S3Object {
            bucket: self.bucket.clone(),
            key: key.to_string(),
        }
    }

    /// The URI of `key`, which is how the tool names an object in what it reports.
    fn shown(&self, key: &str) -> String {
        format!("s3://{}/{key}", self.bucket)
    }
}

/// The S3DistCp tool as the environment of one command of one step provides it.
#[derive(Debug, Clone)]
pub struct S3DistCp {
    /// The ONE program of that environment that reaches Amazon S3, so this tool's reads and
    /// writes are made under the same credential and the same budget as the command line's
    /// other calls.
    objects: Option<StepObjectCli>,
}

/// The tool, reaching the store through `objects` — and reaching it not at all for a command
/// whose environment holds no such program, which is then a command this program answers
/// nothing for.
#[must_use]
pub fn step_dist_cp(objects: Option<StepObjectCli>) -> S3DistCp {
    S3DistCp { objects }
}

impl EnvironmentPrograms for S3DistCp {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        if command_base_name(name) != S3_DIST_CP_PROGRAM {
            return None;
        }
        self.ran(arguments)
    }
}

impl S3DistCp {
    /// What ONE invocation of the tool answers, and `None` for an invocation this program
    /// performs nothing of.
    pub(super) fn ran(&self, arguments: &[String]) -> Option<ProgramOutcome> {
        let requested = requested(arguments)?;
        let objects = self.objects.as_ref()?;
        Some(performed(objects, &requested))
    }
}

/// What the command line `arguments` asks the tool for, or `None` for every invocation this
/// program performs nothing of.
///
/// Each option is read in both spellings the tool takes it in (`--src=PATH`, `--src PATH`).
/// An invocation naming an option outside the list — every one of them changes what the job
/// does — carrying neither end, or naming an end outside Amazon S3, is one this program answers
/// nothing for.
fn requested(arguments: &[String]) -> Option<Requested> {
    let mut source: Option<String> = None;
    let mut destination: Option<String> = None;
    let mut group_by: Option<String> = None;
    let mut source_pattern: Option<String> = None;
    let mut target_size: Option<u64> = None;
    let mut words = arguments.iter();
    while let Some(word) = words.next() {
        let (option, value) = match word.split_once('=') {
            Some((option, value)) => (option, Some(value.to_string())),
            None => (word.as_str(), None),
        };
        let value = match value {
            Some(value) => value,
            None => words.next()?.clone(),
        };
        match option {
            SOURCE_OPTION => source = Some(value),
            DESTINATION_OPTION => destination = Some(value),
            GROUP_BY_OPTION => group_by = Some(value),
            SOURCE_PATTERN_OPTION => source_pattern = Some(value),
            TARGET_SIZE_OPTION => target_size = Some(value.parse().ok().filter(|size| *size > 0)?),
            _ => return None,
        }
    }
    Some(Requested {
        source: ObjectPlace::of(&source?)?,
        destination: ObjectPlace::of(&destination?)?,
        group_by,
        source_pattern,
        target_size,
    })
}

/// Run the job `requested` asks for and answer what the tool exits with.
///
/// The objects under the source are listed, narrowed to the ones the job covers, and written
/// under the destination: one object per group with `--groupBy` in force, and one object per
/// source object without it. Nothing is taken away from the source, because the tool copies.
fn performed(objects: &StepObjectCli, requested: &Requested) -> ProgramOutcome {
    let listed = match objects.listed_objects(
        &requested.source.bucket,
        &requested.source.prefix,
        MAX_SOURCE_OBJECTS,
    ) {
        Ok(listed) => listed,
        Err(detail) => return refused(&requested.source.shown(&requested.source.prefix), &detail),
    };
    // A key ending in the separator is a directory marker a filesystem over the store wrote:
    // it holds no data, so it is no file of the job.
    let mut keys: Vec<String> = listed
        .into_iter()
        .map(|object| object.key)
        .filter(|key| !key.ends_with('/'))
        .collect();
    keys.sort();
    if let Some(pattern) = requested.source_pattern.as_deref() {
        let Some(pattern) = expression(pattern) else {
            return refused(pattern, "The expression could not be read.");
        };
        keys.retain(|key| pattern.is_match(&requested.source.shown(key)));
    }
    match requested.group_by.as_deref() {
        Some(group_by) => aggregated(objects, requested, &keys, group_by),
        None => copied(objects, requested, &keys),
    }
}

/// The job with `--groupBy` in force: every object whose path the expression matches, read and
/// written back as ONE object per group — named by the concatenation of the match's capture
/// groups — with a group larger than `--targetSize` written as several.
fn aggregated(
    objects: &StepObjectCli,
    requested: &Requested,
    keys: &[String],
    group_by: &str,
) -> ProgramOutcome {
    let Some(pattern) = expression(group_by) else {
        return refused(group_by, "The expression could not be read.");
    };
    if pattern.captures_len() < 2 {
        return refused(
            group_by,
            "The expression carries no capture group, so no group has a name.",
        );
    }
    // The groups in the order their names sort, each holding its own objects in key order, so
    // one job over one source always writes the same objects.
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for key in keys {
        let shown = requested.source.shown(key);
        let Some(matched) = pattern.captures(&shown) else {
            continue;
        };
        let name: String = matched
            .iter()
            .skip(1)
            .flatten()
            .map(|group| group.as_str())
            .collect();
        if name.is_empty() {
            continue;
        }
        groups.entry(name).or_default().push(key.clone());
    }
    let target = requested
        .target_size
        .map(|size| size.saturating_mul(BYTES_PER_MEBIBYTE));
    for (name, members) in groups {
        // One group's objects, read in key order and concatenated into as few files as the
        // target size leaves room for: a file is started once the one being built would go
        // past that size, and a group with no target size is one file.
        let mut written: Vec<String> = Vec::new();
        let mut building = String::new();
        for key in &members {
            let held = match objects.get_object(&requested.source.object(key)) {
                Ok(held) => held,
                Err(detail) => return refused(&requested.source.shown(key), &detail),
            };
            let past = target.is_some_and(|target| {
                u64::try_from(building.len().saturating_add(held.len())).unwrap_or(u64::MAX)
                    > target
            });
            if past && !building.is_empty() {
                written.push(::std::mem::take(&mut building));
            }
            building.push_str(&held);
        }
        written.push(building);
        for (index, contents) in written.iter().enumerate() {
            // The first file of a group carries the group's own name, and a group that came to
            // several carries the file's ordinal after it. CHOSEN: the name is the
            // concatenation of the capture groups, which is one name, so the files past the
            // first are told apart by their order in the group.
            let key = match index {
                0 => format!("{}{name}", requested.destination.prefix),
                _ => format!("{}{name}{index}", requested.destination.prefix),
            };
            let address = requested.destination.object(&key);
            if let Err(detail) = objects.put_object(&address, contents) {
                return refused(&requested.destination.shown(&key), &detail);
            }
        }
    }
    ProgramOutcome {
        status: PERFORMED,
        output: Vec::new(),
    }
}

/// The job with no `--groupBy`: every object under the source, written under the destination at
/// the same place below it.
fn copied(objects: &StepObjectCli, requested: &Requested, keys: &[String]) -> ProgramOutcome {
    for key in keys {
        let Some(under) = key.strip_prefix(requested.source.prefix.as_str()) else {
            continue;
        };
        let held = match objects.get_object(&requested.source.object(key)) {
            Ok(held) => held,
            Err(detail) => return refused(&requested.source.shown(key), &detail),
        };
        let written = format!("{}{under}", requested.destination.prefix);
        if let Err(detail) = objects.put_object(&requested.destination.object(&written), &held) {
            return refused(&requested.destination.shown(&written), &detail);
        }
    }
    ProgramOutcome {
        status: PERFORMED,
        output: Vec::new(),
    }
}

/// `pattern` as the expression the tool matches a path against: the WHOLE path has to match,
/// which is how the tool's own expressions are written, and `None` for a pattern that is no
/// expression.
///
/// The expression comes from the command line, so what COMPILING and matching it may cost is
/// bounded here: the compiled program is held to [`MAX_EXPRESSION_BYTES`], and the engine
/// itself matches in time linear in the subject, so no pattern a caller writes makes one match
/// cost more than the path's own length.
fn expression(pattern: &str) -> Option<::regex::Regex> {
    ::regex::RegexBuilder::new(&format!("^(?:{pattern})$"))
        .size_limit(MAX_EXPRESSION_BYTES)
        .build()
        .ok()
}

/// What the tool reports for work it could not do: the end it was reading or writing, and what
/// the store answered about it, exiting non-zero.
fn refused(what: &str, detail: &str) -> ProgramOutcome {
    ProgramOutcome {
        status: REFUSED,
        output: vec![format!("{what}: {detail}")],
    }
}

#[cfg(test)]
mod tests {
    use super::{expression, requested, ObjectPlace};

    /// RULE: the tool is asked for its two ends and its grouping options, in both spellings it
    /// takes them in, and an invocation naming anything else — another option, an end outside
    /// Amazon S3 — is one this program performs nothing of.
    #[test]
    fn the_invocations_this_program_performs() {
        // (case, arguments, whether the tool performs it)
        let rows: [(&str, &[&str], bool); 6] = [
            (
                "the attached spelling of every option",
                &[
                    "--src=s3://logs/in/",
                    "--dest=s3://logs/out/",
                    "--groupBy=.*/(shard)-[0-9]+\\.log",
                    "--targetSize=128",
                ],
                true,
            ),
            (
                "the separated spelling",
                &["--src", "s3://logs/in", "--dest", "s3://logs/out"],
                true,
            ),
            ("no destination", &["--src=s3://logs/in/"], false),
            (
                "an option the tool takes elsewhere",
                &["--src=s3://logs/in/", "--dest=s3://logs/out/", "--deleteOnSuccess"],
                false,
            ),
            (
                "a source outside Amazon S3",
                &["--src=hdfs:///in/", "--dest=s3://logs/out/"],
                false,
            ),
            (
                "a target size that is no size",
                &["--src=s3://logs/in/", "--dest=s3://logs/out/", "--targetSize=none"],
                false,
            ),
        ];
        for (case, arguments, performed) in rows {
            let words: Vec<String> = arguments.iter().map(|word| (*word).to_string()).collect();
            let read = requested(&words);
            assert_eq!(
                read.is_some(),
                performed,
                "case {case:?}: expected performed={performed}, got {read:?}"
            );
        }
        // Both ends are DIRECTORIES, whether or not the command line wrote the separator.
        assert_eq!(
            ObjectPlace::of("s3://logs/in").map(|place| place.prefix),
            Some("in/".to_string()),
            "a prefix written without the separator still names a place"
        );
        assert_eq!(
            ObjectPlace::of("s3://logs").map(|place| place.prefix),
            Some(String::new()),
            "a bucket names its own root"
        );
        // The WHOLE path has to match, which is what anchors the expression.
        let pattern = expression(".*/(shard)-[0-9]+\\.log").expect("a readable expression");
        assert!(
            pattern.is_match("s3://logs/in/shard-7.log"),
            "the expression matches a path it covers"
        );
        assert!(
            !pattern.is_match("s3://logs/in/shard-7.log.gz"),
            "the expression matches no path past its end"
        );
    }
}
