// SPDX-License-Identifier: CC0-1.0

//! `spark-submit`: the SPARK COMMAND a cluster's nodes provide, as the environment of a step's
//! command line provides it.
//!
//! # The rule this module implements
//!
//! "The Amazon EMR release … determines the version of the open-source application packages
//! installed on the cluster" (`RunJobFlow$ReleaseLabel` doc), and `Cluster$Applications` is
//! "the applications installed on this cluster" at the version that release ships
//! ([`installed_applications`], read off the one release catalog). So a cluster whose release
//! installs Spark has Spark's own commands ON ITS NODES, at exactly that version: a step's
//! command line can invoke them ("command-runner.jar … lets you run commands on your
//! cluster", Amazon EMR documentation), and what the node answers about the engine it has
//! installed agrees with what the control plane reports for it — the two come off the one
//! catalog ([`release_application_version`]) rather than from anything a request carried.
//!
//! The invocation this module performs is the one that asks what is installed: `spark-submit
//! --version`, which prints Spark's own banner, whose version is the version of Spark the
//! submitter would submit to ([`SPARK_BANNER_VERSION_LINE`]). It is written where
//! `spark-submit` writes it — on the DIAGNOSTIC stream, which is where that command's banner
//! and every other line of its own logging go — and the command exits zero, as a version query
//! does.
//!
//! This module is ONE PROGRAM of that command line's environment
//! ([`::service_common::posix_shell_session`], whose session-local utilities, bounds and
//! containment are stated there): the invocation above and nothing else. NO host command,
//! process or shell is started here or anywhere this calls, no host path is opened and no
//! socket is reached. A SUBMISSION — `spark-submit [options] <application>` — is not performed
//! here: what a submission comes to is the step's own ([`super::spark_submission`] for the
//! admission its cluster's capacity answers and [`super::spark_step_run`] for running the
//! application it names), so one written inside a command line is answered with `None`, which
//! the session reports as a command it could not run and the step then reports as work that was
//! not run. Nothing a caller can write makes that list longer.

use ::service_common::posix_shell_session::{
    command_base_name, EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome,
    ProgramStreams,
};

use super::*;

/// The option that asks `spark-submit` which Spark is installed: "--version: Print the version
/// of current Spark" (`spark-submit --help`).
const VERSION_OPTION: &str = "--version";

/// The status a version query exits with: `spark-submit` prints the banner and exits
/// successfully, which is what a command line reads it under `set -e`.
const PERFORMED: i32 = 0;

/// The lines of the banner `spark-submit` prints before the one stating the version
/// ([`SPARK_BANNER_VERSION_LINE`]): the greeting and the figure Spark draws beside it, as the
/// command writes them.
const SPARK_BANNER_HEAD: [&str; 4] = [
    r"Welcome to",
    r"      ____              __",
    r"     / __/__  ___ _____/ /__",
    r"    _\ \/ _ \/ _ `/ __/  '_/",
];

/// The banner line STATING the version, which is where the figure's last line carries it, and
/// the line that closes the figure.
///
/// The rest of what `spark-submit --version` prints is one BUILD's own facts — the Scala and
/// Java versions it was built against, the branch, the revision and the url it was built from —
/// which this emulator holds nothing of, so nothing is written for them.
const SPARK_BANNER_VERSION_LINE: &str = r"   /___/ .__/\_,_/_/ /_/\_\   version ";
const SPARK_BANNER_TAIL: &str = r"      /_/";

impl ClusterRecord {
    /// The version of Spark this cluster's nodes have INSTALLED: the one its release ships
    /// ([`release_application_version`]), which is the version `Cluster$Applications` reports
    /// for Spark on it — and `None` for a cluster whose release installs no Spark at all,
    /// whose nodes then have no Spark command.
    pub(super) fn installed_spark_version(&self) -> Option<&'static str> {
        self.release_label
            .as_deref()
            .and_then(|label| release_application_version(label, SPARK_APPLICATION_NAME))
    }
}

/// The Spark commands the nodes of `cluster` provide, and `None` for a cluster whose release
/// installs no Spark — whose nodes then have no such command.
#[must_use]
pub fn cluster_spark_cli(cluster: &ClusterRecord) -> Option<SparkCli> {
    Some(SparkCli {
        version: cluster.installed_spark_version()?.to_string(),
    })
}

/// The Spark installed on a cluster's nodes, as the environment of one command of one step
/// provides it.
#[derive(Debug, Clone)]
pub struct SparkCli {
    /// The version of Spark installed, which is what the submitter reports about itself.
    version: String,
}

impl EnvironmentPrograms for SparkCli {
    /// [`SparkCli::performed`] for a caller that reads ONE stream. The version banner stands on
    /// the DIAGNOSTIC stream, so this form carries nothing of it — the form the session asks
    /// does ([`Self::run_invocation`]).
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        self.performed(name, arguments)
            .map(|streams| ProgramOutcome {
                status: streams.status,
                output: streams.output,
            })
    }

    /// The invocation this module's header states, answered on BOTH of the command's streams;
    /// `None` for every other program name and every other invocation of this one, which the
    /// session reports as a command it could not run.
    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        self.performed(invocation.name, invocation.arguments)
    }
}

impl SparkCli {
    /// ONE invocation of the submitter: both of the command's streams and the status it exited
    /// with.
    fn performed(&self, name: &str, arguments: &[String]) -> Option<ProgramStreams> {
        if command_base_name(name) != SPARK_SUBMIT_COMMAND {
            return None;
        }
        match arguments {
            [option] if option == VERSION_OPTION => Some(self.reported_version()),
            _ => None,
        }
    }

    /// What `spark-submit --version` prints: Spark's own banner, stating the version of Spark
    /// the cluster's nodes have installed.
    fn reported_version(&self) -> ProgramStreams {
        let mut banner: Vec<String> = SPARK_BANNER_HEAD
            .iter()
            .map(|line| (*line).to_string())
            .collect();
        banner.push(format!("{SPARK_BANNER_VERSION_LINE}{}", self.version));
        banner.push(SPARK_BANNER_TAIL.to_string());
        ProgramStreams {
            status: PERFORMED,
            output: Vec::new(),
            errors: banner,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The version a row's Spark reports.
    fn submitter(version: &str) -> SparkCli {
        SparkCli {
            version: version.to_string(),
        }
    }

    /// One invocation, as the session hands it over.
    fn words(asked: &[&str]) -> Vec<String> {
        asked.iter().map(|word| (*word).to_string()).collect()
    }

    /// RULE: `spark-submit --version` prints the banner of the Spark installed, stating that
    /// version, on the stream the command writes it to and exiting zero — over a table of the
    /// versions the release catalog holds for Spark and of the names a command line can invoke
    /// the submitter by.
    #[test]
    fn the_submitter_reports_the_version_installed() {
        // (case, the name the command line wrote, the version installed)
        let rows: [(&str, &str, &str); 4] = [
            ("the bare name", SPARK_SUBMIT_COMMAND, "3.4.1"),
            ("a path to it", "/usr/bin/spark-submit", "3.5.0"),
            (
                "the path an Amazon EMR node installs it at",
                "/usr/lib/spark/bin/spark-submit",
                "2.4.8",
            ),
            ("a version of a later line", SPARK_SUBMIT_COMMAND, "3.5.2"),
        ];
        for (case, name, version) in rows {
            let answered = submitter(version)
                .performed(name, &words(&[VERSION_OPTION]))
                .unwrap_or_else(|| panic!("case {case:?}: expected the version query performed"));
            assert_eq!(
                answered.status, PERFORMED,
                "case {case:?}: expected the query to exit {PERFORMED}, got {}",
                answered.status
            );
            assert!(
                answered.output.is_empty(),
                "case {case:?}: the banner is a diagnostic, so nothing stands on the output \
                 stream, got {:?}",
                answered.output
            );
            let stated = answered
                .errors
                .iter()
                .find_map(|line| line.split_once("version "))
                .map(|(_, stated)| stated.trim().to_string())
                .unwrap_or_default();
            assert_eq!(
                stated, version,
                "case {case:?}: expected the banner to state version {version}, got {:?}",
                answered.errors
            );
        }
    }

    /// RULE: the submitter performs the version query and nothing else — a submission, another
    /// option and another program are each answered by nothing here.
    #[test]
    fn every_other_invocation_is_performed_by_nothing() {
        // (case, the name, the words after it)
        let rows: [(&str, &str, &[&str]); 6] = [
            ("a submission", SPARK_SUBMIT_COMMAND, &["s3://bucket/job.py"]),
            (
                "a submission with options",
                SPARK_SUBMIT_COMMAND,
                &["--deploy-mode", "cluster", "s3://bucket/job.py"],
            ),
            ("no words at all", SPARK_SUBMIT_COMMAND, &[]),
            ("another option", SPARK_SUBMIT_COMMAND, &["--help"]),
            (
                "the version query with more after it",
                SPARK_SUBMIT_COMMAND,
                &["--version", "--verbose"],
            ),
            ("another program entirely", "spark-shell", &["--version"]),
        ];
        for (case, name, asked) in rows {
            let answered = submitter("3.4.1").performed(name, &words(asked));
            assert!(
                answered.is_none(),
                "case {case:?}: expected nothing to be performed of it, got {answered:?}"
            );
        }
    }
}
