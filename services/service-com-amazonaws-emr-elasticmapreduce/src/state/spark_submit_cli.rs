// SPDX-License-Identifier: CC0-1.0

//! The SUBMITTER a cluster's nodes provide to a step's command line: `spark-submit` of an
//! application, performed wherever the line writes it.
//!
//! # The rule this module implements
//!
//! "command-runner.jar … lets you run commands on your cluster" (Amazon EMR documentation),
//! and "the Amazon EMR release … determines the version of the open-source application
//! packages installed on the cluster" (`RunJobFlow$ReleaseLabel` doc) — so a cluster whose
//! release installs Spark has Spark's own commands ON ITS NODES, and `spark-submit` is one of
//! them: a command of the step's command line, exactly like the Hadoop distribution's
//! ([`super::hadoop_cli`]) and the AWS CLI's ([`super::step_command_transfers`]). It is
//! therefore the SAME submitter however the step wrote it — as the step's own first argument,
//! or in the middle of the shell script the step's `bash -c` carries — so a script that stages
//! an application, submits it, branches on the status it exited with and captures the driver's
//! own log gets the application RUN, the driver's two streams on the invoking command's two
//! streams, and the driver's own exit status as the status the shell reads.
//!
//! What a submission comes to is already this service's: which application a command line
//! submits ([`super::spark_application`]), what the cluster ADMITS it to
//! ([`super::spark_submission`]) and the contained Python engine the application is RUN in with
//! the Spark runtime this crate supplies ([`super::spark_step_run`], [`super::spark_runtime`]).
//! This module is the NODE-SIDE command that drives those for one invocation written inside a
//! command line, so the two forms of the same submission do the same thing.
//!
//! This module is ONE PROGRAM of that command line's environment
//! ([`::service_common::posix_shell_session`], whose session-local utilities, bounds and
//! containment are stated there), beside the version query of the same command
//! ([`super::spark_cli`]). NO host command, process or shell is started here or anywhere this
//! calls, no host path is opened and no socket is reached: the application's code comes out of
//! the session's own tree or out of this emulator's object store, and it runs in the contained
//! interpreter this workspace embeds, whose containment and bounds are that engine's and this
//! crate's ([`application_budget`], [`APPLICATION_HOST_CEILING`]). An invocation this program
//! performs nothing of — a submission of a jar, of a file in a filesystem this emulator holds
//! nothing of, of an application that is no Python file — is answered with `None`, which the
//! session reports as a command it could not run. Nothing a caller can write makes that list
//! longer.

use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::python;
use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::{
    function_sdk_access, AwsAccess,
};
use ::service_common::posix_shell_session::{
    command_base_name, EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome,
    ProgramStreams,
};

use super::*;

/// The thread ONE submission's application runs on.
const SUBMISSION_THREAD_NAME: &str = "emr-spark-submission";

/// The status `spark-submit` exits with when what it submitted did not run to success and no
/// status of the application's own is what the shell reads — a submission the cluster refused,
/// an application whose file could not be read, a run this emulator stopped at one of its
/// bounds. It is the shell's own failure status, which is what a line reading `|| rc=$?` takes.
const SUBMISSION_FAILED: i32 = 1;

/// How many words of one invocation this reading walks: the same bound the reading of a step's
/// own command line uses ([`super::spark_application`]).
const MAX_SUBMITTED_WORDS: usize = 512;

/// The bound a submission with nothing left of this command line's host time names: the host
/// time one run of an application may take ([`APPLICATION_HOST_CEILING`]), which the
/// submissions of one command line share.
const SPENT_HOST_TIME: &str =
    "the host time this emulator gives one command line's submissions together";

/// WHERE the code of a submitted application comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ApplicationFile {
    /// A file of the NODE the command line runs on, which is the session's own tree: the file
    /// an earlier command of the same line staged there.
    Node,
    /// An object of this emulator's Amazon S3.
    Object(S3Object),
}

/// ONE submission, as the submitter resolved it off the words of its invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Submission {
    /// The application as the command line named it, which is what its own `sys.argv[0]`
    /// reports.
    path: String,
    /// Where its code is.
    held: ApplicationFile,
    /// The application's own arguments, in order — the words after it, which is what
    /// `spark-submit` passes it.
    arguments: Vec<String>,
}

/// What the Spark a cluster's nodes INSTALLED provides to one command line, read off the
/// cluster under this service's guard.
#[derive(Debug, Clone)]
pub struct InstalledSpark {
    /// The version its release ships, which is what an application is told it runs on.
    version: String,
    /// The Spark properties the cluster's own configuration sets, which are the defaults an
    /// application's configuration starts with ([`spark_default_properties`]).
    settings: Vec<(String, String)>,
    /// What the cluster can ADMIT a submission to ([`ClusterSubmissionCapacity`]), and `None`
    /// for a cluster whose capacity this service cannot size — which holds a submission to no
    /// ceiling and so refuses none.
    capacity: Option<ClusterSubmissionCapacity>,
}

/// The Spark installed on the nodes of `cluster`, and `None` for a cluster whose release
/// installs none — whose nodes then have no submitter at all.
#[must_use]
pub fn cluster_installed_spark(cluster: &ClusterRecord) -> Option<InstalledSpark> {
    Some(InstalledSpark {
        version: cluster.installed_spark_version()?.to_string(),
        settings: spark_default_properties(&cluster.node_configurations()),
        capacity: ClusterSubmissionCapacity::of(cluster),
    })
}

/// `spark-submit` as the environment of ONE command of ONE step provides it.
///
/// Built per command ([`step_spark_submit`]), like every other program of that environment, so
/// the calls a submission makes present that step's own credential and are bounded with the
/// rest of that command's.
#[derive(Debug, Clone)]
pub struct StepSparkSubmit {
    /// The step the command belongs to, which is what the run is identified by.
    step_id: String,
    /// The Spark the node has installed: the engine a submission reaches.
    installed: InstalledSpark,
    /// The program that reaches Amazon S3, so an application whose file is an OBJECT is read
    /// through the same program, under the same credential and the same budget, as the rest of
    /// the command's calls ([`super::step_command_transfers`]).
    objects: Option<StepObjectCli>,
    /// What the application itself reaches the rest of this emulator through: the seam the
    /// contained interpreter hands a guest, signed as the role the step runs as. `None` where
    /// the environment holds no credential at all, in which case a call the application makes
    /// is made by nothing rather than signed with a credential the cluster's instances do not
    /// hold.
    access: Option<AwsAccess>,
    /// How much of [`APPLICATION_HOST_CEILING`] the submissions of this command have already
    /// SPENT of this host, held behind a handle every clone of this program shares.
    ///
    /// A command line is caller-supplied text and may write as many submissions as the
    /// session's own command budget allows, so what they may take of this host TOGETHER is
    /// bounded as well as what each may take: one command line's submissions share the host
    /// time ONE run is given, and a submission with nothing left of it runs nothing and reports
    /// that bound.
    spent: ::std::sync::Arc<::std::sync::Mutex<Duration>>,
}

/// What ONE command's submitter is built FROM, beside the engine and the context of the
/// request that performs the command.
///
/// Held together because every field is one command's own: the step it belongs to, what its
/// calls present, the Spark its node installed, the program of its environment that reaches the
/// object store, and where the statements a submitted application's session runs are resolved.
pub struct SubmitterEnvironment {
    /// The step the command belongs to, which is what the run is identified by and the name the
    /// session its calls present is opened under.
    pub step_id: String,
    /// What the step's calls present ([`super::instance_profile_credentials`]).
    pub credentials: StepCredentials,
    /// The Spark the node has installed ([`cluster_installed_spark`]).
    pub installed: InstalledSpark,
    /// The program of that command's environment that reaches Amazon S3.
    pub objects: Option<StepObjectCli>,
    /// Whether the cluster's Hive metastore is the catalog this emulator holds
    /// ([`uses_glue_data_catalog`]), and the role its statements reach it as — the same two the
    /// application of a `spark-submit` STEP is run with ([`super::spark_step_run`]), because it
    /// is the same metastore and the same role.
    pub metastore_is_the_catalog: bool,
    pub work_role_arn: Option<String>,
}

/// The submitter one command of a step gets, built from what that command's environment holds
/// ([`SubmitterEnvironment`]).
#[must_use]
pub fn step_spark_submit<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    environment: SubmitterEnvironment,
) -> StepSparkSubmit {
    let SubmitterEnvironment {
        step_id,
        credentials,
        installed,
        objects,
        metastore_is_the_catalog,
        work_role_arn,
    } = environment;
    // The calls the application makes present what the step runs with, over the same
    // in-process callback, and the application never sees the credential.
    let access = match &credentials {
        StepCredentials::Role(role_arn) => {
            function_sdk_access(engine, ctx, region, role_arn, &step_id)
        }
        StepCredentials::Absent => None,
    };
    // And WHERE the statements its session submits are planned and run: the cluster's Hive
    // metastore and the data its tables point at, read as the role the step runs as.
    let access = access.map(|access| {
        access.running_statements_on(Some(::std::sync::Arc::new(spark_session_sql(
            engine,
            metastore_is_the_catalog,
            metastore_is_the_catalog
                .then(|| objects.as_ref().map(StepObjectCli::renewed))
                .flatten(),
            work_role_arn
                .as_deref()
                .and_then(|role_arn| step_catalog_access(ctx, region, role_arn, &step_id)),
        ))))
    });
    StepSparkSubmit {
        step_id,
        installed,
        objects,
        access,
        spent: ::std::sync::Arc::new(::std::sync::Mutex::new(Duration::ZERO)),
    }
}

impl EnvironmentPrograms for StepSparkSubmit {
    /// [`StepSparkSubmit::performed`] for a caller that reads ONE stream: the driver's own
    /// output. What the driver wrote as a DIAGNOSTIC is the error stream's, which this form
    /// does not carry — the form the session asks does ([`Self::run_invocation`]).
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        self.performed(name, arguments, files)
            .map(|streams| ProgramOutcome {
                status: streams.status,
                output: streams.output,
            })
    }

    /// One submission, answered on BOTH of the command's streams: a client-mode
    /// `spark-submit` leaves the driver's own output on standard output and the engine's
    /// logging and any traceback on standard error, so a line that redirects one of them
    /// captures what the driver really wrote there.
    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        self.performed(invocation.name, invocation.arguments, files)
    }
}

impl StepSparkSubmit {
    /// ONE invocation of the submitter: both of the command's streams and the status it
    /// exited with, which is the driver's own where a driver ran.
    ///
    /// `None` for every other program name and for every invocation this submitter performs
    /// nothing of, which the session reports as a command it could not run.
    fn performed(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        if command_base_name(name) != SPARK_SUBMIT_COMMAND {
            return None;
        }
        let submission = submitted(arguments)?;
        // The cluster's own capacity answers the admission FIRST: `spark-submit` refuses a
        // submission whose containers it cannot allocate before it submits anything of it
        // ([`super::spark_submission`]), and the refusal is what the command reports.
        let refusal = self
            .installed
            .capacity
            .as_ref()
            .and_then(|capacity| capacity.refusal(&spark_request_of(arguments)));
        if let Some(refusal) = refusal {
            return Some(diagnostic(refusal.message));
        }
        let source = match self.source_of(&submission, &*files) {
            Ok(source) => source,
            // The application's own file could not be read, so there is nothing to run and
            // the command says exactly that.
            Err(detail) => {
                return Some(diagnostic(application_unreadable_message(
                    &submission.path,
                    &detail,
                )))
            }
        };
        self.ran(&submission, &source)
    }

    /// The application's own source: the file the NODE holds at that path, or the object the
    /// path addresses, read through this command's own program for the store.
    fn source_of(
        &self,
        submission: &Submission,
        files: &dyn ProgramFiles,
    ) -> Result<String, String> {
        match &submission.held {
            ApplicationFile::Node => files
                .read(&submission.path)
                .ok_or_else(|| format!("the node holds no file at {}", submission.path)),
            ApplicationFile::Object(address) => {
                let objects = self
                    .objects
                    .as_ref()
                    .ok_or_else(|| NO_CREDENTIAL_LOCATED.to_string())?;
                objects.renewed().get_object(address)
            }
        }
    }

    /// RUN the application and answer what the command exits with and what the driver wrote.
    ///
    /// The interpreter is synchronous and CPU-bound, so the run happens on a thread with a
    /// stack of its own ([`APPLICATION_STACK_BYTES`]) and this command waits for it: the
    /// command is already being performed on a thread of its own, off every async worker
    /// ([`super::performed_programs`]), and what the run may spend of this host is the bound
    /// the engine stops it on whatever its own clock reads ([`APPLICATION_HOST_CEILING`]) —
    /// what is LEFT of it for this command line's submissions ([`Self::spent`]).
    ///
    /// `None` when the run answered NOTHING about the application — the interpreter could not
    /// be built or driven, its thread could not be started, or it ended without reporting —
    /// which the session reports as a command it could not run rather than as a status nothing
    /// produced.
    fn ran(&self, submission: &Submission, source: &str) -> Option<ProgramStreams> {
        let left = APPLICATION_HOST_CEILING
            .checked_sub(self.spent())
            .filter(|left| !left.is_zero());
        let Some(left) = left else {
            return Some(diagnostic(application_bound_message(SPENT_HOST_TIME)));
        };
        let event = ::serde_json::json!({
            "path": submission.path,
            "source": source,
            "arguments": submission.arguments,
            "streamCharacters": APPLICATION_STREAM_CHARACTERS,
        })
        .to_string();
        let step_id = self.step_id.clone();
        let version = self.installed.version.clone();
        let settings = self.installed.settings.clone();
        let access = self.access.clone();
        let started = ::std::time::Instant::now();
        let finished = ::std::thread::Builder::new()
            .name(SUBMISSION_THREAD_NAME.to_string())
            .stack_size(APPLICATION_STACK_BYTES)
            .spawn(move || {
                let modules = spark_runtime_modules(Some(&version), &settings);
                let handler = application_entry_handler();
                python::run_against(
                    &python::Run {
                        modules: &modules,
                        handler: &handler,
                        // A Spark application reads its parameters off its command line, so
                        // the run is given no environment of its own.
                        environment: &BTreeMap::new(),
                        architecture:
                            ::service_com_amazonaws_lambda_awsgirapiservice::state::DEFAULT_ARCHITECTURE,
                        event: Some(&event),
                        request_id: &step_id,
                        invoked_function_arn: "",
                        client_context: None,
                        tenant_id: None,
                        cognito_identity: None,
                        budget: application_budget(),
                        aws: access.as_ref(),
                        durable: None,
                        file_systems: &[],
                    },
                    // The same clock a submitted application's run is read against: one the
                    // RUN drives, so what the submission comes to is what the application came
                    // to rather than what this host's load made of it, stating what the run may
                    // take of THIS host besides.
                    &python::Clock::driven(APPLICATION_CLOCK_TICK)
                        .waiting()
                        .within(left),
                )
            })
            .ok();
        let finished = finished.and_then(|run| run.join().ok());
        // What the run TOOK of this host is charged to the command line's share of it, whether
        // or not the run answered.
        self.charge(started.elapsed());
        self.reported(&finished?.completion)
    }

    /// How much of the host time this command line's submissions have spent so far.
    fn spent(&self) -> Duration {
        *self
            .spent
            .lock()
            .unwrap_or_else(::std::sync::PoisonError::into_inner)
    }

    /// Charge `taken` to it, recovering a guard a panicking run left poisoned: one submission
    /// must not stop every later one from being accounted for.
    fn charge(&self, taken: Duration) {
        let mut held = self
            .spent
            .lock()
            .unwrap_or_else(::std::sync::PoisonError::into_inner);
        *held = held.saturating_add(taken);
    }

    /// What the command answered, given what the interpreter answered.
    fn reported(&self, completion: &python::Completion) -> Option<ProgramStreams> {
        match completion {
            // The entry module REPORTS what the run came to ([`super::spark_runtime`]): the
            // status the driver exited with and the two streams it wrote.
            python::Completion::Returned(answered) => driver_streams(answered),
            // The entry module itself raised, which is not the application's own failure: the
            // engine reports the exception, and what it ran is still what failed.
            python::Completion::Raised {
                error_type,
                error_message,
                ..
            } => Some(diagnostic(application_failure_message(
                error_type,
                error_message,
            ))),
            // A bound of this emulator stopped the run, which the command reports as the
            // failure of the submission, naming that bound.
            python::Completion::Stopped(stop) => Some(diagnostic(application_bound_message(
                stopped_on(stop),
            ))),
            // Nothing is known about what the application came to.
            python::Completion::Streamed { .. } | python::Completion::Internal(_) => None,
        }
    }
}

/// What the command answered for a run the entry module reported: the status the driver
/// exited with and the two streams it wrote, each as its own lines.
///
/// A document this service cannot read is one nothing is known from, so the command answers
/// nothing of it.
fn driver_streams(answered: &str) -> Option<ProgramStreams> {
    let document = ::serde_json::from_str::<::serde_json::Value>(answered).ok()?;
    let status = document
        .get("exitStatus")
        .and_then(::serde_json::Value::as_i64)
        .and_then(|status| i32::try_from(status).ok())?;
    let lines = |member: &str| -> Vec<String> {
        document
            .get(member)
            .and_then(::serde_json::Value::as_str)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    };
    Some(ProgramStreams {
        status,
        output: lines("stdout"),
        errors: lines("stderr"),
    })
}

/// What the command answers when nothing of the submission RAN: the failure status with the
/// one line saying why, on the stream a command's diagnostics go to.
fn diagnostic(message: String) -> ProgramStreams {
    ProgramStreams {
        status: SUBMISSION_FAILED,
        output: Vec::new(),
        errors: vec![message],
    }
}

/// The submission the words after `spark-submit` make, or `None` when they submit no
/// application this emulator holds an engine and bytes for.
///
/// The grammar walked is the command's own — `spark-submit [options] <application>
/// [application arguments]` — so the application is the FIRST positional word, an option word
/// is skipped and so is the word after one of the options that takes its value there
/// ([`VALUE_OPTIONS`], the one list of them this crate keeps). The words after the application
/// are the application's own.
fn submitted(arguments: &[String]) -> Option<Submission> {
    let mut rest = arguments.iter().take(MAX_SUBMITTED_WORDS);
    let mut named: Option<&String> = None;
    while let Some(word) = rest.next() {
        if word.starts_with('-') {
            if VALUE_OPTIONS.contains(&word.as_str()) {
                rest.next();
            }
            continue;
        }
        named = Some(word);
        break;
    }
    let path = named?;
    if !path.ends_with(PYTHON_APPLICATION_SUFFIX) {
        return None;
    }
    // A path in Amazon S3 is an object of this emulator's store; a path in no filesystem at
    // all is a file of the NODE the command line runs on, which the commands before it wrote.
    // A path in another filesystem — one this emulator holds nothing of — and an address in
    // the store naming no one object are no application file this emulator has bytes for.
    let held = match s3_object(path) {
        Some(address) => ApplicationFile::Object(address),
        None if path.contains("://") => return None,
        None => ApplicationFile::Node,
    };
    Some(Submission {
        path: path.clone(),
        held,
        arguments: rest.cloned().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One invocation, as the session hands its words over.
    fn words(asked: &[&str]) -> Vec<String> {
        asked.iter().map(|word| (*word).to_string()).collect()
    }

    /// One row of the reading table: an invocation's words and what the submitter resolves of
    /// them.
    struct Resolved {
        case: &'static str,
        /// The words after the command itself.
        asked: &'static [&'static str],
        /// The application's path, and whether its code is an OBJECT rather than a file of the
        /// node — `None` for an invocation this submitter performs nothing of.
        names: Option<(&'static str, bool)>,
        /// The application's own arguments.
        arguments: &'static [&'static str],
    }

    /// RULE: the submitter resolves the application a command line submits by walking
    /// `spark-submit`'s own grammar — over a table of the option forms before it, the
    /// filesystems its path names and the words after it, which are the application's own.
    #[test]
    fn the_submitter_resolves_the_application_and_its_arguments() {
        let rows: [Resolved; 8] = [
            Resolved {
                case: "a file the line staged on the node",
                asked: &["/tmp/consume.py"],
                names: Some(("/tmp/consume.py", false)),
                arguments: &[],
            },
            Resolved {
                case: "the deploy mode before it, two arguments after it",
                asked: &[
                    "--deploy-mode",
                    "client",
                    "/tmp/consume.py",
                    "s3://bucket/in.txt",
                    "s3://bucket/out",
                ],
                names: Some(("/tmp/consume.py", false)),
                arguments: &["s3://bucket/in.txt", "s3://bucket/out"],
            },
            Resolved {
                case: "an object of the store",
                asked: &["s3://bucket/jobs/job.py", "17"],
                names: Some(("s3://bucket/jobs/job.py", true)),
                arguments: &["17"],
            },
            Resolved {
                case: "an option carrying its value in the same word, and a flag",
                asked: &[
                    "--conf=spark.sql.shuffle.partitions=4",
                    "--verbose",
                    "job.py",
                ],
                names: Some(("job.py", false)),
                arguments: &[],
            },
            Resolved {
                case: "a value option whose value ends in the suffix is not the application",
                asked: &["--properties-file", "/etc/spark/defaults.py", "/tmp/run.py"],
                names: Some(("/tmp/run.py", false)),
                arguments: &[],
            },
            Resolved {
                case: "a jar, which no engine here runs",
                asked: &["/tmp/job.jar"],
                names: None,
                arguments: &[],
            },
            Resolved {
                case: "a path in a filesystem this emulator holds nothing of",
                asked: &["hdfs:///jobs/job.py"],
                names: None,
                arguments: &[],
            },
            Resolved {
                case: "no application at all",
                asked: &["--version"],
                names: None,
                arguments: &[],
            },
        ];
        for row in rows {
            let case = row.case;
            let read = submitted(&words(row.asked));
            let answered = read.as_ref().map(|submission| {
                (
                    submission.path.as_str(),
                    matches!(submission.held, ApplicationFile::Object(_)),
                )
            });
            assert_eq!(
                answered, row.names,
                "case {case:?}: expected {:?}, got {answered:?}",
                row.names
            );
            if let Some(submission) = read {
                assert_eq!(
                    submission.arguments,
                    words(row.arguments),
                    "case {case:?}: expected the application's own arguments {:?}, got {:?}",
                    row.arguments,
                    submission.arguments
                );
            }
        }
    }

    /// One row of the reporting table: the document a run was reported in and what the command
    /// answers for it.
    struct Reported {
        case: &'static str,
        document: &'static str,
        /// The status the command exits with — `None` for a document this service cannot read.
        status: Option<i32>,
        output: &'static [&'static str],
        errors: &'static [&'static str],
    }

    /// RULE: what the command answers for a run comes off the document the entry module
    /// reported — the driver's own status and its two streams, kept apart.
    #[test]
    fn the_command_answers_the_drivers_own_status_and_streams() {
        let rows: [Reported; 4] = [
            Reported {
                case: "a driver that ran to its end",
                document: r#"{"exitStatus":0,"stdout":"50 1275\n","stderr":""}"#,
                status: Some(0),
                output: &["50 1275"],
                errors: &[],
            },
            Reported {
                case: "a driver that raised",
                document: r#"{"exitStatus":1,"stdout":"","stderr":"Traceback\nInput path does not exist: s3://b/k\n"}"#,
                status: Some(1),
                output: &[],
                errors: &["Traceback", "Input path does not exist: s3://b/k"],
            },
            Reported {
                case: "a driver that exited with a status of its own",
                document: r#"{"exitStatus":3,"stdout":"one\ntwo\n","stderr":"warned\n"}"#,
                status: Some(3),
                output: &["one", "two"],
                errors: &["warned"],
            },
            Reported {
                case: "a document this service cannot read",
                document: r#"{"stdout":"","stderr":""}"#,
                status: None,
                output: &[],
                errors: &[],
            },
        ];
        for row in rows {
            let case = row.case;
            let answered = driver_streams(row.document);
            assert_eq!(
                answered.as_ref().map(|streams| streams.status),
                row.status,
                "case {case:?}: expected the status {:?}, got {answered:?}",
                row.status
            );
            if let Some(streams) = answered {
                assert_eq!(
                    streams.output,
                    words(row.output),
                    "case {case:?}: expected the output {:?}, got {:?}",
                    row.output,
                    streams.output
                );
                assert_eq!(
                    streams.errors,
                    words(row.errors),
                    "case {case:?}: expected the diagnostics {:?}, got {:?}",
                    row.errors,
                    streams.errors
                );
            }
        }
    }
}
