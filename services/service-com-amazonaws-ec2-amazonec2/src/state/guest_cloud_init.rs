// SPDX-License-Identifier: CC0-1.0

//! What one instance's GUEST reports about the INITIALISATION of its own boot, and the program
//! it reports it with.
//!
//! # Why a guest needs this
//!
//! The initialisation of a machine is what turns a booted kernel into the machine the client
//! asked for: it reads the instance's user data and runs it, and until it has finished, a file
//! that program writes is not there yet. So every script that reads the RESULT of a boot asks
//! about that first — "cloud-init status --wait", and then the file — because a read taken while
//! the initialisation is still running says nothing about what the boot left behind. A guest that
//! answers nothing for it leaves such a script with no way to tell "the program has not run yet"
//! from "the program ran and wrote nothing".
//!
//! # What is real here
//!
//! The report is read off THIS boot of the machine ([`BootStage`]): the instant the boot was
//! materialised, and whether the initialisation of it has finished — which it has for every
//! program delivered to the machine afterwards, and has NOT for the boot's own user-data
//! program, since that program is a step of the initialisation reporting on it. The data source
//! named is the one this machine's initialisation reads its user data and its instance facts
//! from: the metadata service of an EC2 instance ([`super::guest_metadata`]).
//!
//! The program is a program OF THE GUEST, performed by the same bounded, in-process shell
//! session the guest's own boot script runs in ([`super::guest_console`]): it starts no process,
//! opens no socket and reaches no path of the host, and an invocation asking for something this
//! guest reports nothing of answers as a command that could not be run rather than a state
//! nothing stands behind.

use ::std::time::SystemTime;

use ::chrono::{DateTime, Utc};
use ::service_common::posix_shell_session::{
    EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome, ProgramStreams,
};

use super::guest_console::CLOUD_INIT_VERSION;

/// The program a guest reports its own initialisation with, which is the init system of every
/// Linux image this emulator's machines boot.
pub const CLOUD_INIT_PROGRAM: &str = "cloud-init";

/// Its subcommand that REPORTS that state: "cloud-init status … report whether cloud-init is
/// running, done, disabled or errored".
const STATUS_SUBCOMMAND: &str = "status";

/// The state reported once the initialisation of this boot has finished: "done: cloud-init
/// completed".
const DONE: &str = "done";

/// The state reported while it is still running: "running: cloud-init is still running".
const RUNNING: &str = "running";

/// What `boot_status_code` reports for a machine whose initialisation runs: the generator
/// enabled it, which is how it is enabled on every image this emulator's machines boot.
const BOOT_STATUS_CODE: &str = "enabled-by-generator";

/// The DATA SOURCE this machine's initialisation reads the instance's user data and facts from:
/// the local metadata service of an EC2 instance, which is the source cloud-init detects on one
/// ([`super::guest_metadata`]).
const DATA_SOURCE: &str = "DataSourceEc2Local";

/// The form the instant of the last update is written in: the civil calendar date-time
/// cloud-init writes that member in.
const UPDATE_FORMAT: &str = "%a, %d %b %Y %H:%M:%S %z";

/// The option that asks for every member of the report rather than the state alone.
const LONG_OPTION: &str = "--long";

/// The option that blocks until the initialisation has finished. Nothing of this emulator waits
/// for a boot that is already materialised, so what it changes is nothing: the state is reported
/// as it stands, which for a machine running a delivered program is the finished one.
const WAIT_OPTION: &str = "--wait";

/// The option that selects the FORM the report is written in, and the two forms this guest
/// writes it in: the columns of the report itself, and the document a program parses.
const FORMAT_OPTION: &str = "--format";
const TABULAR_FORMAT: &str = "tabular";
const JSON_FORMAT: &str = "json";

/// The options that ask for the program's own VERSION, which is the one the machine's init
/// system reports on its console ([`CLOUD_INIT_VERSION`]).
const VERSION_OPTIONS: &[&str] = &["--version", "-v"];

/// The path a guest's shell resolves this program at, which is what its version line names it
/// by.
const PROGRAM_PATH: &str = "/usr/bin/cloud-init";

/// The status a program of this guest exits with when it did what it was asked.
const SUCCESS: i32 = 0;

/// What the INITIALISATION of one boot has reached, as the guest of that boot reports it.
#[derive(Debug, Clone, Copy)]
pub struct BootStage {
    /// The instant this boot was materialised, which is the instant its initialisation last
    /// reported anything.
    pub booted_at: SystemTime,
    /// Whether that initialisation has FINISHED: it has for every program delivered to the
    /// machine after the boot, and it has not for the boot's own user-data program, which is a
    /// step of it.
    pub finished: bool,
}

impl BootStage {
    /// The state this boot reports: `done` once its initialisation has finished, and `running`
    /// while it is still being performed.
    fn state(self) -> &'static str {
        if self.finished {
            DONE
        } else {
            RUNNING
        }
    }

    /// The instant of the last update, written in the form the report writes it in.
    fn last_update(self) -> String {
        DateTime::<Utc>::from(self.booted_at)
            .format(UPDATE_FORMAT)
            .to_string()
    }
}

/// The programs a guest reports the initialisation of boot `stage` with, for a session that runs
/// a program of that guest.
#[must_use]
pub fn cloud_init_programs(stage: BootStage) -> Box<dyn EnvironmentPrograms> {
    Box::new(CloudInitPrograms { stage })
}

/// The initialisation programs of one machine's guest.
///
/// Holds that boot's own stage and nothing else — no store guard, no engine and no host handle
/// is reachable from a program.
#[derive(Debug)]
struct CloudInitPrograms {
    /// The boot these programs report on.
    stage: BootStage,
}

impl EnvironmentPrograms for CloudInitPrograms {
    /// `cloud-init status` reports what the initialisation of this boot has reached, and
    /// `cloud-init --version` the version of the init system reporting it.
    ///
    /// A program named by its absolute path is the same program, as a shell resolving a name on
    /// `PATH` finds. An invocation this guest reports nothing of — another subcommand, an option
    /// it does not read, a form it does not write — answers `None`.
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        let _ = files;
        if name.rsplit('/').next().unwrap_or(name) != CLOUD_INIT_PROGRAM {
            return None;
        }
        Some(ProgramOutcome {
            status: SUCCESS,
            output: self.written(arguments)?,
        })
    }

    /// The form the session asks, answered on standard output alone: every invocation this guest
    /// performs is one it has an answer for, so none of them writes a diagnostic.
    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        self.run(invocation.name, invocation.arguments, files)
            .map(|outcome| ProgramStreams {
                status: outcome.status,
                output: outcome.output,
                errors: Vec::new(),
            })
    }
}

impl CloudInitPrograms {
    /// The lines one invocation writes, or `None` for one this guest reports nothing of.
    fn written(&self, arguments: &[String]) -> Option<Vec<String>> {
        let mut words = arguments.iter().peekable();
        if words
            .peek()
            .is_some_and(|word| VERSION_OPTIONS.contains(&word.as_str()))
        {
            // The version line is the program's path and its version, as the program writes it.
            return (words.len() == 1)
                .then(|| vec![format!("{PROGRAM_PATH} {CLOUD_INIT_VERSION}")]);
        }
        if words.next().map(String::as_str) != Some(STATUS_SUBCOMMAND) {
            return None;
        }
        let mut long = false;
        let mut format = TABULAR_FORMAT.to_string();
        for word in words {
            if word == LONG_OPTION {
                long = true;
                continue;
            }
            if word == WAIT_OPTION {
                continue;
            }
            // `--format FORM` and `--format=FORM` name the same form.
            if let Some(named) = word.strip_prefix(FORMAT_OPTION) {
                let named = named.strip_prefix('=').unwrap_or(named);
                if named.is_empty() {
                    return None;
                }
                format = named.to_string();
                continue;
            }
            return None;
        }
        match format.as_str() {
            TABULAR_FORMAT => Some(self.tabular(long)),
            JSON_FORMAT => Some(self.document()),
            _ => None,
        }
    }

    /// The report as the columns the program writes it in: the state alone, and every member of
    /// it for an invocation that asked for the long form.
    fn tabular(&self, long: bool) -> Vec<String> {
        let state = self.stage.state();
        let mut written = vec![format!("status: {state}")];
        if long {
            written.push(format!("extended_status: {state}"));
            written.push(format!("boot_status_code: {BOOT_STATUS_CODE}"));
            written.push(format!("last_update: {}", self.stage.last_update()));
            written.push(format!("detail: {DATA_SOURCE}"));
            written.push("errors: []".to_string());
        }
        written
    }

    /// The same report as the DOCUMENT a program parses, which is the form `--format json`
    /// writes: one line, so a script reading it off the program's output reads one value.
    ///
    /// Every member is rendered as the JSON value it is, so nothing of the report can be read as
    /// anything but a document.
    fn document(&self) -> Vec<String> {
        let state = self.stage.state();
        let members = [
            ("boot_status_code", ::serde_json::Value::from(BOOT_STATUS_CODE)),
            ("detail", ::serde_json::Value::from(DATA_SOURCE)),
            ("errors", ::serde_json::Value::Array(Vec::new())),
            ("extended_status", ::serde_json::Value::from(state)),
            ("last_update", ::serde_json::Value::from(self.stage.last_update())),
            ("status", ::serde_json::Value::from(state)),
        ];
        let rendered: Vec<String> = members
            .into_iter()
            .map(|(member, value)| format!("\"{member}\": {value}"))
            .collect();
        vec![format!("{{{}}}", rendered.join(", "))]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tree that holds nothing: the report comes off the boot, so what it answers cannot
    /// depend on a file.
    struct NoFiles;

    impl ProgramFiles for NoFiles {
        fn read(&self, _path: &str) -> Option<String> {
            None
        }

        fn write(&mut self, _path: &str, _contents: &str) -> bool {
            false
        }

        fn remove(&mut self, _path: &str) -> bool {
            false
        }
    }

    /// The boot every row below reports on, materialised at 2023-11-14T22:13:20Z.
    fn stage(finished: bool) -> BootStage {
        BootStage {
            booted_at: SystemTime::UNIX_EPOCH + ::std::time::Duration::from_secs(1_700_000_000),
            finished,
        }
    }

    /// `asked` as the argument vector a command line hands this program.
    fn words(asked: &[&str]) -> Vec<String> {
        asked.iter().map(|word| (*word).to_string()).collect()
    }

    /// RULE: the state reported is the one the initialisation of THIS boot has reached, in the
    /// form the invocation asked for.
    #[test]
    fn the_report_is_the_state_this_boots_initialisation_reached() {
        // (case, whether the initialisation has finished, the words, the first line written)
        let rows: [(&str, bool, &[&str], &str); 6] = [
            ("a finished boot", true, &["status"], "status: done"),
            (
                "one still being initialised",
                false,
                &["status"],
                "status: running",
            ),
            (
                "a script that waits for it",
                true,
                &["status", "--wait"],
                "status: done",
            ),
            (
                "the long form",
                true,
                &["status", "--long"],
                "status: done",
            ),
            (
                "the document form",
                true,
                &["status", "--format=json"],
                "{\"boot_status_code\": \"enabled-by-generator\", \"detail\": \
                 \"DataSourceEc2Local\", \"errors\": [], \"extended_status\": \"done\", \
                 \"last_update\": \"Tue, 14 Nov 2023 22:13:20 +0000\", \"status\": \"done\"}",
            ),
            (
                "the version",
                true,
                &["--version"],
                "/usr/bin/cloud-init 23.4",
            ),
        ];
        for (case, finished, asked, expected) in rows {
            let programs = cloud_init_programs(stage(finished));
            let answered = programs.run(CLOUD_INIT_PROGRAM, &words(asked), &mut NoFiles);
            let outcome = answered
                .unwrap_or_else(|| panic!("case {case:?}: expected the guest to perform it"));
            assert_eq!(
                outcome.status, SUCCESS,
                "case {case:?}: a report the guest took is a program that succeeded, got \
                 {outcome:?}"
            );
            assert_eq!(
                outcome.output.first().map(String::as_str),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {:?}",
                outcome.output
            );
        }
    }

    /// RULE: the long form carries the instant of the last update, which is the instant this
    /// boot was materialised.
    #[test]
    fn the_long_form_carries_the_instant_of_the_boot() {
        let programs = cloud_init_programs(stage(true));
        let outcome = programs
            .run(CLOUD_INIT_PROGRAM, &words(&["status", "--long"]), &mut NoFiles)
            .expect("the guest must perform the long form");
        assert!(
            outcome
                .output
                .contains(&"last_update: Tue, 14 Nov 2023 22:13:20 +0000".to_string()),
            "expected the instant of the boot among the members, got {:?}",
            outcome.output
        );
        assert!(
            outcome
                .output
                .contains(&format!("detail: {DATA_SOURCE}")),
            "expected the data source this machine is initialised from, got {:?}",
            outcome.output
        );
    }

    /// RULE: an invocation this guest reports nothing of is performed by nothing, rather than
    /// answered with a state nothing stands behind.
    #[test]
    fn an_invocation_it_reports_nothing_of_is_performed_by_nothing() {
        let programs = cloud_init_programs(stage(true));
        // (case, the name a script invoked, the words it carried)
        let rows: [(&str, &str, &[&str]); 6] = [
            ("no subcommand at all", CLOUD_INIT_PROGRAM, &[]),
            ("another subcommand", CLOUD_INIT_PROGRAM, &["analyze"]),
            (
                "an option it does not read",
                CLOUD_INIT_PROGRAM,
                &["status", "--quiet"],
            ),
            (
                "a form it does not write",
                CLOUD_INIT_PROGRAM,
                &["status", "--format=yaml"],
            ),
            (
                "a version invocation carrying more words",
                CLOUD_INIT_PROGRAM,
                &["--version", "status"],
            ),
            ("another program entirely", "cloud-init-per", &["status"]),
        ];
        for (case, name, asked) in rows {
            let answered = programs.run(name, &words(asked), &mut NoFiles);
            assert!(
                answered.is_none(),
                "case {case:?}: expected nothing to be performed of it, got {answered:?}"
            );
        }
    }

    /// RULE: the program is the same program however a command line names it.
    #[test]
    fn the_program_is_named_by_its_name_or_its_path() {
        let programs = cloud_init_programs(stage(true));
        for name in [CLOUD_INIT_PROGRAM, PROGRAM_PATH, "/usr/local/bin/cloud-init"] {
            let answered = programs.run(name, &words(&["status"]), &mut NoFiles);
            assert!(
                answered.is_some(),
                "case {name:?}: the program is the same program under every path to it"
            );
        }
    }
}
