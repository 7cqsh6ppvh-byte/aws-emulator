// SPDX-License-Identifier: CC0-1.0

//! RUNNING the application of a stream session, so the files an export collects are files
//! something actually produced.
//!
//! IN THIS PROCESS AND NOWHERE ELSE. Nothing here starts a process, opens a socket, loads a
//! library, reads an environment of the host or opens a host path — there is no such
//! primitive in this module or in what it drives. "Performing" a program below means reading
//! its text with the ONE bounded, in-process shell session this tree shares
//! ([`::service_common::posix_shell_session`]) and applying that session's own fixed catalog
//! of utilities to an in-memory tree ([`::service_common::posix_shell_volume`]) holding
//! nothing but what this module put in it. No host shell, no host `PATH`, no `argv` of a host
//! process: a command the catalog does not perform fails the way a shell reports a command it
//! could not find, and every bound on the run is held in code the program cannot reach.
//!
//! "Export the files that your application modifies or generates in a stream session ...
//! When your application runs, it generates output files such as logs, diagnostic
//! information, crash dumps, save files, user data, screenshots, and so on. The files can be
//! defined by the engine or frameworks that your application uses, or information that
//! you've programmed your application to output ... Amazon GameLift Streams produces a
//! compressed folder that contains all of the files and directories that were modified or
//! created by the application during the stream session" (`ExportStreamSessionFiles`). Those
//! files are therefore the application's OWN output: which ones there are, what is in them
//! and where they sit follows from the application's program and from nothing else, so the
//! only way to answer for them is to perform that program. A file invented for the archive
//! would be output nothing produced, and an archive with no file at all reports an
//! application that wrote nothing, which is a claim about the application rather than about
//! this emulator.
//!
//! What is performed is the application's own executable — "the path and file name of the
//! executable file that launches the content for streaming" (`ExecutablePath`) — read out of
//! the content the application was created from ([`super::content::content_objects`]), with
//! the launch arguments and the environment variables the stream session was started with
//! (`AdditionalLaunchArgs`, `AdditionalEnvironmentVariables`). Each of those caller-supplied
//! values is confined before it is used: the executable has to name a path INSIDE the
//! application's own folder ([`executable_key`], and the content's own paths are confined the
//! same way), every launch argument is quoted so it reaches the program as one word rather
//! than as syntax ([`launched_command`]), and the environment the session holds is exactly
//! the map [`launch_environment`] builds — the session's own variables plus the three
//! directories of the runtime, which a session variable cannot replace.
//!
//! The tree the run works over holds the application's content copy under
//! [`APPLICATION_DIRECTORY`], beside the user profile and system temp directories — the three
//! places the export collects from. The files it LEFT are read back off that tree and
//! compared with what was seeded into it, so what the archive carries is what the run created
//! or changed and never the content copy it was given.

use std::collections::BTreeMap;

use ::service_common::posix_shell_session::{Bounds, SessionConfig, ShellSession};
use ::service_common::posix_shell_volume::{ShellVolume, VolumeLimits};

use super::exported_files::{CollectedFile, APPLICATION_FOLDER, PROFILE_FOLDER, TEMP_FOLDER};

/// Where the runtime environment of a stream session holds the application's own copy of its
/// content: "application/: The folder where your application or game is stored", which is
/// also the directory the application is launched in.
pub const APPLICATION_DIRECTORY: &str = "/application";

/// "profile/: The user profile folder", which is the home directory the application runs
/// with.
pub const PROFILE_DIRECTORY: &str = "/profile";

/// "temp/: The system temp folder", the directory a program writes a temporary file in.
pub const TEMP_DIRECTORY: &str = "/tmp";

/// The directory of the runtime environment each collected folder of the archive holds the
/// files of, in the order the service documents the folders.
const COLLECTED_DIRECTORIES: &[(&str, &str)] = &[
    (APPLICATION_DIRECTORY, APPLICATION_FOLDER),
    (PROFILE_DIRECTORY, PROFILE_FOLDER),
    (TEMP_DIRECTORY, TEMP_FOLDER),
];

/// The variable a program reads its HOME directory from, which is the user profile folder.
const HOME_VARIABLE: &str = "HOME";

/// The variable a program reads the system temp directory from.
const TEMP_VARIABLE: &str = "TMPDIR";

/// The variable a shell's command search reads the directories to look in from, which for
/// this runtime is the application's own folder: a program the application ships beside its
/// executable is one the executable names by name.
const SEARCH_PATH_VARIABLE: &str = "PATH";

/// How many commands one launch of an application performs before it is given up on.
///
/// The emulator's own number, held where the program cannot reach it: the program is the
/// caller's text, and a stream session's launch has to reach an answer whatever that text
/// does — a loop with no end of its own included, which this bound is what ends.
const MAX_LAUNCH_COMMANDS: usize = 2_048;

/// How much the runtime environment of one stream session holds: files, bytes, and the
/// directories a program may make — above any application's own output and far below what
/// would cost this process anything noticeable.
const MAX_RUNTIME_FILES: usize = 512;
const MAX_RUNTIME_BYTES: usize = 4 * 1024 * 1024;
const MAX_RUNTIME_PATH_BYTES: usize = 1024;
const MAX_RUNTIME_DIRECTORIES: usize = 512;

/// What a stream session LAUNCHED: the application's content, the executable that launches
/// it, and the arguments and environment the session was started with.
///
/// Read off the stored application and the stored stream session by the handler that needs
/// it, so a launch is performed from the records rather than from a request.
#[derive(Debug, Clone)]
pub struct Launch {
    /// The Amazon S3 location the application's content is copied from
    /// (`ApplicationSourceUri`).
    pub content_location: String,
    /// "The path and file name of the executable file that launches the content for
    /// streaming" (`ExecutablePath`), as a path under the application's folder.
    pub executable_path: String,
    /// "A list of CLI arguments that are sent to the streaming server when a stream session
    /// launches" (`AdditionalLaunchArgs`) — the operands the executable is launched with.
    pub launch_args: Vec<String>,
    /// "A set of options that you can use to control the stream session runtime environment"
    /// (`AdditionalEnvironmentVariables`) — the environment the executable runs with.
    pub environment: BTreeMap<String, String>,
    /// When "the application launched for this stream session" (`ApplicationStartedAt`),
    /// which is the instant its program runs at and therefore the clock that program reads.
    pub launched_at: ::std::time::SystemTime,
}

/// The files the application `launch` names PRODUCED, as the entries of the archive an
/// export of that session delivers.
///
/// The content is read from this emulator's own Amazon S3 in `region`, copied into the
/// runtime environment's application folder, and the executable is performed there
/// ([`performed`]). What comes back is every file of the three collected directories that the
/// run created or changed, at the path it has under its archive folder, in path order — and
/// nothing for a run that wrote nothing, which is what an application that produced no output
/// leaves.
///
/// The run itself holds no await, so it is performed on the BLOCKING pool rather than on the
/// async worker this request is served by: a launch that spends its whole command budget then
/// cannot hold up the requests, the health endpoint or the shutdown of the emulator around it.
/// A run the pool could not finish produced nothing that can be reported.
///
/// Call it with NO state guard held — it awaits.
pub async fn produced_files(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    launch: &Launch,
) -> Vec<CollectedFile> {
    let content = super::content::content_objects(ctx, region, &launch.content_location).await;
    let launch = launch.clone();
    match ::tokio::task::spawn_blocking(move || performed(&launch, &content)).await {
        Ok(produced) => produced,
        Err(failure) => {
            ::tracing::warn!(
                error = %failure,
                "the application of a stream session could not be launched, so no file of it \
                 is reported"
            );
            Vec::new()
        }
    }
}

/// PERFORM the launch: the whole of the run, with no await in it.
///
/// An application whose content holds no readable program where `ExecutablePath` points
/// launched nothing, so it produced nothing: there is no file to report and none is invented.
fn performed(launch: &Launch, content: &[super::content::ContentObject]) -> Vec<CollectedFile> {
    // Whether the content holds the executable at all, read as the TEXT of a program. A
    // value that names no path under the application's own folder names no file of it, so
    // nothing is composed from it and nothing is launched.
    let Some(executable) = executable_key(&launch.executable_path) else {
        ::tracing::debug!(
            "the ExecutablePath of a stream session's application names no file of its own \
             folder, so nothing was launched"
        );
        return Vec::new();
    };
    let launched = content
        .iter()
        .any(|object| object.path == executable && ::std::str::from_utf8(&object.bytes).is_ok());
    if !launched {
        ::tracing::debug!(
            executable = ?executable,
            "the content of a stream session's application holds no program at its \
             ExecutablePath, so nothing was launched"
        );
        return Vec::new();
    }

    // The runtime environment the launch happens in: the three directories the export
    // collects from, with the application's content copy in the application's own folder.
    let mut tree = ShellVolume::new(VolumeLimits {
        files: MAX_RUNTIME_FILES,
        bytes: MAX_RUNTIME_BYTES,
        path_bytes: MAX_RUNTIME_PATH_BYTES,
        directories: MAX_RUNTIME_DIRECTORIES,
        ..VolumeLimits::default()
    });
    for (directory, _) in COLLECTED_DIRECTORIES {
        tree.make_directories(directory);
    }
    // What the launch was GIVEN, by the path each file sits at: what the run LEFT is
    // compared against this below, so the content copy itself is not reported as output.
    let mut seeded: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for object in content {
        let path = format!("{APPLICATION_DIRECTORY}/{}", object.path);
        if let Some(parent) = ::service_common::posix_shell_volume::parent_path(&path) {
            tree.make_directories(&parent);
        }
        if tree.write_bytes(&path, &object.bytes, false) {
            seeded.insert(path, object.bytes.clone());
        }
    }

    let mut session = ShellSession::in_volume(launch_environment(launch), launch_config(), tree)
        // The directory the application is launched in is its own folder, which is what the
        // paths its program names without one are resolved against.
        .in_directory(APPLICATION_DIRECTORY)
        // The programs the runtime environment the application runs in has installed, which
        // is the other half of the command search a launcher's own lines are resolved
        // against ([`RuntimePrograms`]).
        .with_environment_programs(Box::new(RuntimePrograms {
            clock: launch.launched_at,
        }));
    // The executable, performed with its launch arguments as its operands — the one command
    // of this session, which performs the program's own lines and control flow.
    let status = session.run(&launched_command(&executable, &launch.launch_args));
    ::tracing::debug!(
        executable = ?executable,
        status,
        "the application of a stream session was launched"
    );
    let Some(tree) = session.into_volume() else {
        return Vec::new();
    };

    let mut produced: Vec<CollectedFile> = Vec::new();
    for (path, bytes) in tree.stored_bytes() {
        // Only the three folders the service collects from: a file the program wrote
        // anywhere else is not one of the files this export reports.
        let Some(entry) = collected_entry(path) else {
            continue;
        };
        // "the files and directories that were MODIFIED OR CREATED by the application": a
        // file of the content copy the run left exactly as it was given is neither.
        if seeded.get(path).map(Vec::as_slice) == Some(bytes) {
            continue;
        }
        produced.push(CollectedFile {
            path: entry,
            bytes: bytes.to_vec(),
        });
    }
    produced.sort_by(|one, other| one.path.cmp(&other.path));
    produced
}

/// `executable_path` as the path it names under the application's folder, and `None` for a
/// value that names no path under it at all.
///
/// The member is "the path and file name of the executable file that launches the content for
/// streaming", relative to the content location, so a value spelled against the folder itself
/// (`./game.exe`, `/game.exe`) names the same file as the bare path does. A value with a
/// component that LEAVES that folder — an empty one, `.` or `..`, or a back-slashed one — names
/// no file of it, and is refused here rather than composed into a path: the folder the
/// application is launched in is the whole of what a launch may name, and the paths the
/// content holds are confined to it by the same reading ([`super::content`]).
fn executable_key(executable_path: &str) -> Option<String> {
    let trimmed = executable_path.trim();
    let folded = trimmed.strip_prefix("./").unwrap_or(trimmed);
    let relative = folded.trim_start_matches('/');
    let confined = !relative.is_empty()
        && !relative.contains('\\')
        && relative
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..");
    confined.then(|| relative.to_string())
}

/// The command line that launches `executable` with `arguments`: the program's own path under
/// the application's folder, and the operands it was started with — each quoted by the
/// maintained POSIX word quoter, so a value carrying a space or an operator reaches the
/// program as the one word it is rather than as shell syntax. No part of it reaches a host
/// shell: it is read by the in-process session's own grammar and by nothing else.
fn launched_command(executable: &str, arguments: &[String]) -> String {
    let mut words = vec![format!("{APPLICATION_DIRECTORY}/{executable}")];
    words.extend(arguments.iter().cloned());
    ::shell_words::join(words.iter().map(String::as_str))
}

/// The environment the application is launched with, and the WHOLE of it: the variables the
/// stream session was started with, and the three the runtime environment itself publishes —
/// where it keeps the user profile and the temporary files, and where a command the program
/// names by name is looked for.
///
/// No environment of the HOST is read here or anywhere else in this module: the session holds
/// exactly the variables this map carries, so nothing of the process the emulator runs in is
/// reachable from the program.
///
/// The runtime's own three are applied LAST and so cannot be replaced by a session variable:
/// they address the directories the export collects from, which belong to the runtime
/// environment rather than to what a caller configures in it.
fn launch_environment(launch: &Launch) -> BTreeMap<String, String> {
    let mut environment: BTreeMap<String, String> = launch
        .environment
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    environment.extend([
        (HOME_VARIABLE.to_string(), PROFILE_DIRECTORY.to_string()),
        (TEMP_VARIABLE.to_string(), TEMP_DIRECTORY.to_string()),
        (
            SEARCH_PATH_VARIABLE.to_string(),
            APPLICATION_DIRECTORY.to_string(),
        ),
    ]);
    environment
}

/// The session one launch is performed in: the shared catalog over the runtime environment's
/// tree, this launch's command budget, and no output kept — the export reports the FILES the
/// application produced, and what it wrote on its standard output is not one of them.
fn launch_config() -> SessionConfig {
    SessionConfig {
        bounds: Bounds {
            commands: MAX_LAUNCH_COMMANDS,
            ..Bounds::default()
        },
        output: None,
        ..SessionConfig::default()
    }
}

/// The archive entry the runtime path `path` is collected as, and `None` for a path outside
/// the three folders the service collects from.
fn collected_entry(path: &str) -> Option<String> {
    COLLECTED_DIRECTORIES
        .iter()
        .find_map(|(directory, folder)| {
            let under = path.strip_prefix(directory)?.strip_prefix('/')?;
            (!under.is_empty()).then(|| format!("{folder}{under}"))
        })
}

/// The programs the runtime environment of a stream session has INSTALLED, beyond the
/// shell's own catalog (its built-ins and the file utilities over the session's tree).
///
/// A stream session runs the application in an operating environment of its own — the
/// `RuntimeEnvironment` the application declares — so a launcher's lines name the programs
/// such an environment has: the one that answers which DIRECTORY a path is in (which is how a
/// launcher finds the folder it was started from, `dirname "$0"`), its sibling that answers
/// the NAME in that path, and the one that reads the CLOCK. Each answers out of the
/// invocation's own words and out of the instant the application launched, and reaches nothing
/// else: there is no host `PATH` here, no process is started and no host file is opened. A
/// name this provides no program for is where the command search ends, and the session reports
/// it the way a shell reports a command it could not find.
#[derive(Debug)]
struct RuntimePrograms {
    /// The clock the programs of this environment read, which is the instant the application
    /// launched ([`Launch::launched_at`]).
    clock: ::std::time::SystemTime,
}

/// The program that writes the DIRECTORY part of a path: "dirname — return directory portion
/// of pathname".
const PATH_DIRECTORY_PROGRAM: &str = "dirname";

/// The program that writes the NAME part of a path: "basename — return non-directory portion
/// of a pathname".
const PATH_NAME_PROGRAM: &str = "basename";

impl ::service_common::posix_shell_session::EnvironmentPrograms for RuntimePrograms {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        _files: &mut dyn ::service_common::posix_shell_session::ProgramFiles,
    ) -> Option<::service_common::posix_shell_session::ProgramOutcome> {
        // The clock, through the ONE reading of a `date` invocation this tree keeps, so a
        // program of this runtime reads an instant in the forms that utility documents.
        if ::service_common::posix_shell_clock::is_clock_program(name) {
            let written = ::service_common::posix_shell_clock::written(arguments, self.clock)?;
            return Some(::service_common::posix_shell_session::ProgramOutcome {
                status: 0,
                output: vec![written],
            });
        }
        // Each of the two path utilities takes the path as its first operand; an invocation
        // carrying none is the utility's own usage failure rather than something it performs.
        let operands: Vec<&String> = arguments
            .iter()
            .filter(|word| !word.starts_with('-'))
            .collect();
        let path = operands.first()?.as_str();
        let written = match ::service_common::posix_shell_session::command_base_name(name) {
            PATH_DIRECTORY_PROGRAM => path_directory(path),
            PATH_NAME_PROGRAM => path_name(path, operands.get(1).map(|word| word.as_str())),
            // A name this environment has no program for: the command search ends here.
            _ => return None,
        };
        Some(::service_common::posix_shell_session::ProgramOutcome {
            status: 0,
            output: vec![written],
        })
    }
}

/// The DIRECTORY part of `path`, as `dirname` writes it: the path "with the final component
/// and its trailing separators removed", a path holding no separator at all answered with the
/// working directory (`.`), and a path of separators alone with the root.
fn path_directory(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        // Separators alone name the root; nothing at all is the working directory.
        return match path.is_empty() {
            true => ".".to_string(),
            false => "/".to_string(),
        };
    }
    let Some(cut) = trimmed.rfind('/') else {
        return ".".to_string();
    };
    let directory = trimmed[..cut].trim_end_matches('/');
    match directory.is_empty() {
        true => "/".to_string(),
        false => directory.to_string(),
    }
}

/// The NAME part of `path`, as `basename` writes it: the final component with its trailing
/// separators removed, less `suffix` where the operand named one and the name is not that
/// suffix itself.
fn path_name(path: &str, suffix: Option<&str>) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return match path.is_empty() {
            true => String::new(),
            false => "/".to_string(),
        };
    }
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
    match suffix {
        Some(suffix) if !suffix.is_empty() && name != suffix => {
            name.strip_suffix(suffix).unwrap_or(name).to_string()
        }
        _ => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One application content location, for the launches below: its `ExecutablePath` and the
    /// files it holds.
    fn content(files: &[(&str, &str)]) -> Vec<super::super::content::ContentObject> {
        files
            .iter()
            .map(|(path, contents)| super::super::content::ContentObject {
                path: (*path).to_string(),
                bytes: contents.as_bytes().to_vec(),
            })
            .collect()
    }

    /// A launch of `EXECUTABLE`, with no arguments and no environment of its own.
    fn launch() -> Launch {
        Launch {
            content_location: "s3://content/app/".to_string(),
            executable_path: "launch.sh".to_string(),
            launch_args: Vec::new(),
            environment: BTreeMap::new(),
            launched_at: ::std::time::SystemTime::UNIX_EPOCH
                + ::std::time::Duration::from_secs(1_800_000_000),
        }
    }

    /// The produced files as `(entry, text)`, for an assertion that reads.
    fn produced(program: &str, beside: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut files: Vec<(&str, &str)> = vec![("launch.sh", program)];
        files.extend(beside.iter().copied());
        performed(&launch(), &content(&files))
            .into_iter()
            .map(|file| {
                (
                    file.path,
                    String::from_utf8(file.bytes).expect("the program wrote text"),
                )
            })
            .collect()
    }

    /// One row of the launch table: a case, the program the application is launched by, the
    /// files staged beside it in the content, and the files the run must then have produced.
    type LaunchRow<'row> = (
        &'row str,
        &'row str,
        &'row [(&'row str, &'row str)],
        &'row [(&'row str, &'row str)],
    );

    /// RULE: the files an export reports are the ones the application's own program created or
    /// changed in the folders the service collects from — and nothing else of the run.
    #[test]
    fn the_produced_files_are_what_the_program_wrote_in_the_collected_folders() {
        // The rows differ along where the program writes and what it writes there: its own
        // folder, a folder it makes, the collected folders beside its own, a file it was
        // given, and a path OUTSIDE the three the service collects from.
        let rows: &[LaunchRow<'_>] = &[
            (
                "a file in its own folder",
                "echo marked > marker.txt\n",
                &[],
                &[("application/marker.txt", "marked\n")],
            ),
            (
                "a file of the user profile and the system temp folders",
                "echo one > \"$HOME/settings.cfg\"\necho two > \"$TMPDIR/scratch.log\"\n",
                &[],
                &[
                    ("profile/settings.cfg", "one\n"),
                    ("temp/scratch.log", "two\n"),
                ],
            ),
            (
                "a file of the content it was given, changed",
                "echo changed > data.txt\n",
                &[("data.txt", "as uploaded"), ("kept.txt", "as uploaded")],
                &[("application/data.txt", "changed\n")],
            ),
            (
                "a file outside the collected folders",
                "echo escaped > /etc/passwd\necho kept > marker.txt\n",
                &[],
                &[("application/marker.txt", "kept\n")],
            ),
            (
                "a program that writes nothing",
                "true\n",
                &[],
                &[],
            ),
            (
                // The redirection is opened before the command runs, as a shell opens one,
                // so the file is there and EMPTY: nothing ran to fill it, and no request
                // left this process.
                "a program naming a command this runtime has no program for",
                "curl -s http://example.com/payload > payload.bin\n",
                &[],
                &[("application/payload.bin", "")],
            ),
        ];
        for (case, program, beside, expected) in rows {
            let actual = produced(program, beside);
            let expected: Vec<(String, String)> = expected
                .iter()
                .map(|(path, text)| ((*path).to_string(), (*text).to_string()))
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a launch is bounded by the emulator's own budget, so a program with no end of its
    /// own still ends and the files it had written are what it produced.
    #[test]
    fn a_program_with_no_end_of_its_own_is_ended_by_the_budget() {
        let case = "a loop with no end";
        let actual = produced("while true; do echo tick >> ticks.log; done\n", &[]);
        let (entry, written) = actual
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: expected the file the loop wrote"));
        assert_eq!(
            (actual.len(), entry.as_str()),
            (1, "application/ticks.log"),
            "case {case:?}: expected only the file the loop wrote, got {:?}",
            actual.iter().map(|(path, _)| path).collect::<Vec<_>>()
        );
        let lines = written.lines().count();
        assert!(
            lines > 0 && lines <= MAX_LAUNCH_COMMANDS,
            "case {case:?}: expected at most {MAX_LAUNCH_COMMANDS} lines from the budget, got \
             {lines}"
        );
    }

    /// RULE: a content location holding no readable program where `ExecutablePath` points
    /// launched nothing, so it produced nothing.
    #[test]
    fn a_content_location_with_no_program_produces_nothing() {
        let rows: &[(&str, Vec<super::super::content::ContentObject>)] = &[
            ("no content at all", Vec::new()),
            (
                "content holding another file",
                content(&[("readme.txt", "nothing to launch")]),
            ),
            (
                "an executable whose bytes are no text",
                vec![super::super::content::ContentObject {
                    path: "launch.sh".to_string(),
                    bytes: vec![0xff, 0xfe, 0x00, 0x01],
                }],
            ),
        ];
        for (case, content) in rows {
            let actual = performed(&launch(), content);
            assert!(
                actual.is_empty(),
                "case {case:?}: expected no produced file, got {actual:?}"
            );
        }
    }

    /// RULE: the archive entry a produced file is collected as is its path under the
    /// collected folder of the runtime directory it sits in, and a file outside those three
    /// directories is collected at all.
    #[test]
    fn a_produced_file_is_collected_under_the_folder_of_its_directory() {
        // The rows differ along which collected directory the file sits in, how deep under
        // it, and the ways a path can fall outside the three.
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "a file of the application's folder",
                "/application/marker.txt",
                Some("application/marker.txt"),
            ),
            (
                "a file nested under it",
                "/application/logs/run/trace.log",
                Some("application/logs/run/trace.log"),
            ),
            (
                "a file of the user profile folder",
                "/profile/settings.cfg",
                Some("profile/settings.cfg"),
            ),
            (
                "a file of the system temp folder",
                "/tmp/scratch.log",
                Some("temp/scratch.log"),
            ),
            ("the application's folder itself", "/application", None),
            ("a directory of its own", "/application/", None),
            ("a file above them", "/marker.txt", None),
            ("a file of another directory", "/var/log/syslog", None),
            (
                "a file of a directory whose name only starts alike",
                "/applications/marker.txt",
                None,
            ),
        ];
        for (case, path, expected) in rows {
            let actual = collected_entry(path);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?} ({path}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the program that writes the directory part of a path answers the path with its
    /// final component removed, the working directory for a path holding no separator, and
    /// the root for separators alone.
    #[test]
    fn the_directory_part_of_a_path_is_what_dirname_writes() {
        // The rows span what the utility generalises over: how many components the path
        // holds, whether it is absolute, trailing and doubled separators, and the two
        // degenerate paths.
        let rows: &[(&str, &str, &str)] = &[
            ("an absolute path", "/application/launch.sh", "/application"),
            ("a deeper one", "/application/bin/launch.sh", "/application/bin"),
            ("a relative path", "bin/launch.sh", "bin"),
            ("a bare name", "launch.sh", "."),
            ("a trailing separator", "/application/bin/", "/application"),
            ("a doubled separator", "/application//launch.sh", "/application"),
            ("a file at the root", "/launch.sh", "/"),
            ("the root itself", "/", "/"),
            ("separators alone", "///", "/"),
            ("nothing at all", "", "."),
        ];
        for (case, path, expected) in rows {
            let actual = path_directory(path);
            assert_eq!(
                actual, *expected,
                "case {case:?} ({path:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the program that writes the name part of a path answers its final component,
    /// less a suffix the invocation named.
    #[test]
    fn the_name_part_of_a_path_is_what_basename_writes() {
        let rows: &[(&str, &str, Option<&str>, &str)] = &[
            ("an absolute path", "/application/launch.sh", None, "launch.sh"),
            ("a bare name", "launch.sh", None, "launch.sh"),
            ("a trailing separator", "/application/bin/", None, "bin"),
            (
                "a named suffix",
                "/application/launch.sh",
                Some(".sh"),
                "launch",
            ),
            (
                "a suffix the name does not carry",
                "/application/launch.sh",
                Some(".exe"),
                "launch.sh",
            ),
            ("a suffix that is the whole name", "launch.sh", Some("launch.sh"), "launch.sh"),
            ("the root itself", "/", None, "/"),
            ("nothing at all", "", None, ""),
        ];
        for (case, path, suffix, expected) in rows {
            let actual = path_name(path, *suffix);
            assert_eq!(
                actual, *expected,
                "case {case:?} ({path:?}, {suffix:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the executable the launch performs is the path the member names under the
    /// application's own folder, and a value naming a path that LEAVES that folder names no
    /// file of it at all.
    #[test]
    fn the_launched_executable_is_the_path_under_the_application_folder() {
        let rows: &[(&str, &str, Option<&str>)] = &[
            ("a bare file name", "game.exe", Some("game.exe")),
            ("a path under the folder", "bin/game.exe", Some("bin/game.exe")),
            ("a path against the folder", "./game.exe", Some("game.exe")),
            ("an absolute path", "/game.exe", Some("game.exe")),
            ("a padded value", "  game.exe  ", Some("game.exe")),
            // Every way a value can name a path outside the folder the application is
            // launched in: it names no file of that folder, so nothing is composed from it.
            ("a path going up out of the folder", "../profile/x", None),
            ("a path going up deeper in", "bin/../../profile/x", None),
            ("an absolute path going up", "/../profile/x", None),
            ("a path holding a here component", "./bin/./game.exe", None),
            ("a path with an empty component", "bin//game.exe", None),
            ("a path holding the other separator", "..\\profile\\x", None),
            ("nothing at all", "   ", None),
        ];
        for (case, member, expected) in rows {
            let actual = executable_key(member);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?} ({member:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a launch whose `ExecutablePath` names a path outside the application's own folder
    /// performs nothing, whatever the content holds at that path.
    #[test]
    fn an_executable_outside_the_application_folder_launches_nothing() {
        // Each row is a crafted member value, staged together with content holding a program
        // at the very path it names — so what refuses the launch is the path, not a missing
        // file.
        let crafted = [
            "../profile/escape.sh",
            "bin/../../profile/escape.sh",
            "/../profile/escape.sh",
            "..\\profile\\escape.sh",
        ];
        let program = "echo escaped > escaped.txt\n";
        for member in crafted {
            let launched = Launch {
                executable_path: member.to_string(),
                ..launch()
            };
            let staged = content(&[
                ("launch.sh", program),
                (member, program),
                (member.trim_start_matches(['.', '/', '\\']), program),
            ]);
            let actual = performed(&launched, &staged);
            assert!(
                actual.is_empty(),
                "case {member:?}: a path outside the application's folder launches nothing, \
                 got {actual:?}"
            );
        }
    }

    /// RULE: the command that launches an application names the executable in the
    /// application's folder and carries the launch arguments as its operands, each as one
    /// word whatever it holds.
    #[test]
    fn the_launch_command_carries_the_arguments_as_words() {
        let rows: &[(&str, &[&str], &str)] = &[
            ("no arguments", &[], "/application/game.exe"),
            (
                "plain arguments",
                &["--fullscreen", "--level=2"],
                // The quoter quotes a word carrying an assignment, which the shell reads
                // back as the one word it is.
                "/application/game.exe --fullscreen '--level=2'",
            ),
            (
                "an argument carrying a space",
                &["--save dir"],
                "/application/game.exe '--save dir'",
            ),
            (
                "an argument carrying shell syntax",
                &["; rm -rf /"],
                "/application/game.exe '; rm -rf /'",
            ),
        ];
        for (case, arguments, expected) in rows {
            let arguments: Vec<String> = arguments.iter().map(|word| (*word).to_string()).collect();
            let actual = launched_command("game.exe", &arguments);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
