// SPDX-License-Identifier: CC0-1.0

//! WHEN a step's command is answered for: the queue side of a `command-runner.jar` step.
//!
//! The status such a step ends in, and the session that answers it — a parse, a fixed
//! allow-list of session-local utilities, the AWS CLI's Amazon S3 transfers and its Data
//! Catalog reads, with NO host
//! command, process or shell started anywhere — are [`super::step_command_status`]'s,
//! [`super::step_command_transfers`]'s and [`super::step_catalog_cli`]'s. This module is only
//! about when that answer is given
//! and what one call may spend giving it: a step's command is owed an answer from the instant
//! its execution SPAN has passed ([`STEP_RUN_SPAN`]) — the work it does is the step's own
//! execution, so nothing of it is owed while the step is still RUNNING — and the answer is
//! given by the next operation that reports that step or its cluster, with no store guard held
//! — exactly as a submitted Spark
//! application's run is ([`super::spark_step_run`]).
//!
//! A step whose command has no answer yet does not END ([`StepRecord::awaits_command`]): the
//! state it ends in is the status its command answered, so it stays `RUNNING` until there is
//! an answer rather than being reported COMPLETED or FAILED for a command nothing has
//! answered for.
//!
//! # Where a command is performed
//!
//! On a THREAD of its own, like a submitted application's run, under the claim and the permit
//! every caller-supplied program of this crate is performed under
//! ([`super::performed_programs`], which states that part once for this module and the
//! bootstrap path both). What ONE command's transfers may spend is the transfers module's
//! ([`super::step_command_transfers::TRANSFER_BUDGET`]), and the wait for the thread is that
//! budget plus the grace that module gives one.
//!
//! The answer is written by that thread, under this store's guard and before it gives its claim
//! up ([`CommandRecord`]) — not by whoever was waiting for it. A command's transfers are real
//! effects on the object store, so a step must never be left owing an answer for a command that
//! has already been performed: the next call would perform it, and its effects, a second time.

use ::service_common::posix_shell_session::EnvironmentPrograms;

use super::*;

/// How many commands ONE call answers for, leaving the rest to the next call that reports the
/// cluster. CHOSEN: the ceiling on what one REQUEST costs, beside the session's own ceiling
/// on what one command costs. It is above the steps a cluster runs at once by a wide margin,
/// so a realistic queue settles in the call that reports it.
pub const MAX_COMMANDS_RESOLVED_PER_CALL: usize = 32;

/// How long ONE call spends performing owed commands before it leaves the rest to the next
/// call.
///
/// CHOSEN: the ceiling on what a REQUEST costs, beside the ceiling on what one command's
/// transfers cost. A further command is performed only while a whole one still fits inside
/// this span, so the longest a reporting operation can be held is this span plus the grace one
/// command is given rather than the product of the per-command budget and the count above.
pub const COMMAND_CALL_CEILING: Duration = Duration::from_secs(8);

/// The thread one step's command is performed on ([`performed_on_its_own_thread`]).
const COMMAND_THREAD_NAME: &str = "emr-step-command";

/// One command this service owes an answer: which step submitted it, what it is, and the
/// runtime role it carries of its own.
#[derive(Debug, Clone)]
struct StepCommandPlan {
    /// The step that submitted it.
    step_id: String,
    /// The command line the step's arguments are.
    command: StepCommand,
    /// The step's own runtime role, where it carries one ("the Amazon Resource Name (ARN) of
    /// the runtime role for a step on the cluster", `Step$ExecutionRoleArn`), which is what
    /// its calls are then signed as. A step carrying none presents what the cluster's
    /// instances obtain from their instance profile instead ([`cluster_step_credentials`]).
    execution_role_arn: Option<String>,
}

impl StepRecord {
    /// Whether the work this step's command does is DUE at `now`: the step's execution span
    /// has passed ([`STEP_RUN_SPAN`], the span its cluster's runner gives it from the instant
    /// it started).
    ///
    /// A step that is still RUNNING has not done its work yet, so its command's effects are
    /// not owed: what a command writes is owed at the instant the step's execution ENDS, and
    /// an operation that reports the step before then may not make an effect visible that the
    /// clock has not made due. That is also what makes a cancellation reach the work: "you can
    /// cancel steps that are in a `PENDING` or `RUNNING` state" (`CancelSteps` doc) and
    /// `StepCancellationOption` cancels one "to choose to cancel RUNNING steps"
    /// (`CancelSteps$StepCancellationOption` doc) by stopping the process it is running — so a
    /// cancel the service accepts while the step is still RUNNING settles the step without the
    /// command ever being performed ([`StepRecord::awaits_command`] answers `false` for a step
    /// that is stopping), and the work the command had not yet done does not happen.
    ///
    /// A step whose execution never started is owed nothing: there is no process on the node
    /// yet, which is why a pending step's cancel leaves nothing behind either.
    fn command_work_is_due(&self, now: SystemTime) -> bool {
        self.start_date_time
            .is_some_and(|started| now >= started + STEP_RUN_SPAN)
    }
}

impl ClusterRecord {
    /// Every command of this cluster that has no answer yet, in queue order: which step
    /// submitted it, what it is, and the runtime role it carries of its own.
    ///
    /// A step is owed an answer once the work its command does is DUE
    /// ([`StepRecord::command_work_is_due`]) and nothing has answered for it yet
    /// ([`StepRecord::awaits_command`]); a step whose execution span has not passed, one that
    /// has already been answered for, and one that is stopping are owed none.
    fn unanswered_step_commands(&self, now: SystemTime) -> Vec<StepCommandPlan> {
        self.steps
            .iter()
            .filter(|step| step.awaits_command() && step.command_work_is_due(now))
            .filter_map(|step| {
                Some(StepCommandPlan {
                    step_id: step.id.clone(),
                    command: step.command.clone()?,
                    execution_role_arn: step.execution_role_arn.clone(),
                })
            })
            .collect()
    }
}

/// Answer for every command of the cluster `cluster_id` whose work has come due, and record
/// what each answered.
///
/// WHAT A COMMAND REACHES: a parse, a fixed allow-list of session-local utilities
/// ([`super::step_command_status`], whose header states it in full), the AWS CLI's Amazon
/// S3 transfers ([`super::step_command_transfers`]) and its Data Catalog reads
/// ([`super::step_catalog_cli`]), which are really made against this
/// emulator's own object store and its own catalog over the in-process callback. No host
/// command, process or
/// shell is started, here or anywhere this calls. A command outside that list is refused with
/// the status a shell gives a command it could not find, and its step then reports that its
/// work was not run.
///
/// Called by the operations that report a step or its cluster, BEFORE they take this
/// service's store, and never with it held: the bounds that confine a command stand between
/// one caller's program and every other caller's latency rather than inside this service's
/// lock, and neither the session nor the object-store call it makes may happen under this
/// service's lock. The store is taken only to read the unanswered commands and to write the
/// outcomes, and this answers nothing at all for a cluster id this account holds no cluster
/// under.
///
/// Every transition this leads to was owed whether or not anybody called — the command's work
/// was owed from the instant the step's execution span passed — so a reporting operation may
/// apply it: what it adds is the step's own answer, which is what the step then ends in
/// ([`StepRecord::run_between`]). What ONE call answers for is bounded
/// ([`MAX_COMMANDS_RESOLVED_PER_CALL`], [`COMMAND_CALL_CEILING`]); a step whose turn did not
/// come stays owed an answer and the next call gives it.
pub async fn resolve_due_step_commands<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    cluster_id: &str,
    now: SystemTime,
) {
    let Some(state) = service_state(engine) else {
        return;
    };
    let job_flow_role: String = {
        let mut store = state.lock();
        // The queue is run up to this instant first, so a step whose turn has come is
        // STARTED and the command of one whose execution span has passed is among the
        // unanswered ones.
        run_due_steps(engine, &mut store, cluster_id, now);
        match store.clusters.get(cluster_id) {
            Some(cluster) if !cluster.unanswered_step_commands(now).is_empty() => {
                cluster.job_flow_role.clone().unwrap_or_default()
            }
            _ => return,
        }
    };
    // Whether the cluster's Hive metastore is the one this emulator holds, which is what the
    // SQL client of its command lines runs its statements against ([`step_sql_cli`]), and the
    // CONFIGURATION in force on its nodes, which is what that client's own `set` command reads
    // ([`step_session_config`]) — the launch's own with the reconfiguration of the primary
    // node's instance group applied over it ([`ClusterRecord::node_configurations`]). Both are
    // read once for this call.
    let (metastore_is_the_catalog, configuration) = {
        let store = state.lock();
        match store.clusters.get(cluster_id) {
            Some(cluster) => (
                uses_glue_data_catalog(cluster),
                configuration_properties(&cluster.node_configurations()),
            ),
            None => return,
        }
    };
    // What the cluster's Amazon EC2 instances obtain from their instance profile, resolved
    // once for this call: the credential a step carrying no runtime role of its own presents,
    // which is nothing at all where that profile carries no role those instances may assume.
    let instance_credentials = cluster_step_credentials(ctx, region, &job_flow_role).await;
    // The ROLE those instances run as, resolved once for this call as well: the permissions in
    // force on it are what decide the catalog calls a command line's statements make
    // (`step_catalog_access`). Nothing resolved is nothing known about those permissions,
    // which withholds no call.
    let instance_role = work_role_arn(ctx, region, &job_flow_role).await;
    // What this CALL may spend performing them: a further command is started only while a
    // whole one still fits, so the rest stay owed to the next call.
    let started = ::std::time::Instant::now();
    // The steps this call has already answered for, or given up on, so re-reading the queue
    // below never performs one command twice and never spins on a step nothing answered for.
    let mut attempted: HashSet<String> = HashSet::new();
    while attempted.len() < MAX_COMMANDS_RESOLVED_PER_CALL {
        if started.elapsed().saturating_add(TRANSFER_BUDGET) > COMMAND_CALL_CEILING {
            return;
        }
        // The queue is RE-READ every time round rather than listed once: the answer just
        // given is what lets its step END, which frees the concurrency slot the step behind
        // it was waiting for — so that step's command is owed an answer inside this same
        // call, and a queue whose steps run one at a time settles in the call that reports
        // it instead of one step per call.
        let next = {
            let mut store = state.lock();
            run_due_steps(engine, &mut store, cluster_id, now);
            store
                .clusters
                .get(cluster_id)
                .map(|cluster| cluster.unanswered_step_commands(now))
                .unwrap_or_default()
                .into_iter()
                .find(|plan| !attempted.contains(&plan.step_id))
        };
        let Some(plan) = next else {
            return;
        };
        attempted.insert(plan.step_id.clone());
        // A step's own runtime role is what its calls are signed as where it carries one;
        // every other step presents what the cluster's instances obtained.
        let credentials = match plan.execution_role_arn.as_deref() {
            Some(role_arn) => StepCredentials::Role(role_arn.to_string()),
            None => instance_credentials.clone(),
        };
        // The CLI this command's environment provides, built per command so each gets its own
        // transfer budget, and presenting that credential on every call it makes.
        let cli = step_object_cli(engine, ctx, region, &credentials, &plan.step_id);
        // The other half of the CLI this command's environment provides, built per command for
        // the same reason and presenting the same credential: the Data Catalog reads the command
        // line asks for, really made against this emulator's own catalog as the role the step
        // runs as, so that catalog's own authorization decides them
        // ([`super::step_catalog_cli`]).
        let catalog = step_catalog_cli(engine, ctx, region, &credentials, &plan.step_id);
        // The cluster's SQL client, built per command for the same reason: the statements it
        // runs read the relations' data through that same program, so one command's reads and
        // writes share its budget and its credential. What it may read and change in the
        // cluster's metastore is decided against the role the step runs as, which is the same
        // role its calls are signed as.
        let access = match plan.execution_role_arn.as_deref() {
            Some(role_arn) => work_role_arn(ctx, region, role_arn).await,
            None => instance_role.clone(),
        };
        let sql = step_sql_cli(
            engine,
            metastore_is_the_catalog,
            cli.clone(),
            configuration.clone(),
            access
                .as_deref()
                .and_then(|role_arn| step_catalog_access(ctx, region, role_arn, &plan.step_id)),
        );
        // The Spark the cluster's nodes have INSTALLED, read under this store's guard, and the
        // SUBMITTER the command line's environment provides for it — `spark-submit` itself
        // ([`super::spark_submit_cli`]), so a submission written anywhere in that line runs the
        // application it names. It is built with the guard RELEASED, because the seam it hands
        // the application reaches the rest of this emulator.
        let installed = {
            let store = state.lock();
            store
                .clusters
                .get(cluster_id)
                .and_then(cluster_installed_spark)
        };
        let submit = installed.map(|installed| {
            step_spark_submit(
                engine,
                ctx,
                region,
                SubmitterEnvironment {
                    step_id: plan.step_id.clone(),
                    credentials: credentials.clone(),
                    installed,
                    objects: cli.clone(),
                    metastore_is_the_catalog,
                    work_role_arn: access.clone(),
                },
            )
        });
        // The NODE the command line runs on: its local disk, which the session starts with and
        // is left holding what the command wrote, and the programs the cluster's applications
        // installed on it. Read under the guard, because both are the cluster's own state; the
        // command itself is performed with the guard released.
        let node = {
            let store = state.lock();
            let Some(cluster) = store.clusters.get(cluster_id) else {
                return;
            };
            let key = cluster.primary_node_key(region);
            // The programs the node's own applications installed: the Hadoop distribution,
            // the MapReduce examples and the S3DistCp tool an Amazon EMR release installs
            // beside it, and the Python interpreter every Amazon EMR release ships on a node
            // ([`super::node_interpreter`]).
            let interpreter = node_python_interpreter();
            let tools = ::service_common::posix_shell_session::layered(
                Box::new(MapReduceExamples) as Box<dyn EnvironmentPrograms>,
                Box::new(step_dist_cp(cli.clone())) as Box<dyn EnvironmentPrograms>,
            );
            let node_programs = ::service_common::posix_shell_session::layered(tools, interpreter);
            // Spark's own commands, on the nodes of a cluster whose release installed Spark
            // ([`super::spark_cli`]) — so a command line asking the node which engine it has
            // is answered by the engine the control plane reports for that cluster.
            let node_programs = match cluster_spark_cli(cluster) {
                Some(spark) => ::service_common::posix_shell_session::layered(
                    Box::new(spark) as Box<dyn EnvironmentPrograms>,
                    node_programs,
                ),
                None => node_programs,
            };
            // And the SUBMITTER of that same Spark, which RUNS the application a submission
            // written in the line names ([`super::spark_submit_cli`]). The two answer for
            // different invocations of the one command, so the order between them decides
            // nothing.
            let node_programs = match submit {
                Some(submit) => ::service_common::posix_shell_session::layered(
                    Box::new(submit) as Box<dyn EnvironmentPrograms>,
                    node_programs,
                ),
                None => node_programs,
            };
            // The cluster's own filesystem over Amazon S3 writes under the encryption its
            // security configuration selected, so the program EMRFS reaches the store through
            // is the command's own CLI applying it ([`super::emrfs_encryption`]).
            let emrfs = cli
                .clone()
                .map(|objects| objects.applying(store.cluster_emrfs_encryption(cluster_id)));
            StepNode {
                disk: cluster.node_disk(&key),
                key,
                programs: Some(match cluster_hadoop_cli(cluster, emrfs) {
                    Some(hadoop) => ::service_common::posix_shell_session::layered(
                        Box::new(hadoop) as Box<dyn EnvironmentPrograms>,
                        node_programs,
                    ),
                    None => node_programs,
                }),
            }
        };
        // One command is performed at a time, so a command another call is still performing —
        // including one that call has already given up waiting for — is not performed a second
        // time: its transfers are real effects on the object store, and a `mv` or an `rm`
        // applied twice is not what the command line asked for.
        let Some(claim) = claimed(cluster_id, &plan.step_id) else {
            continue;
        };
        // Read the step again UNDER the claim, and perform nothing for one that has since been
        // answered for. The plan above was read BEFORE the claim was taken, and the reads
        // between the two are awaited, so a caller that held the claim in that window may have
        // performed this very command and recorded its answer already — leaving the plan this
        // call is holding stale. A command's transfers are real effects on the object store, so
        // performing it again would apply them twice: the answer would be dropped
        // ([`CommandRecord::record`] takes one only while the step still awaits a command), but
        // the rows the statement wrote, or the objects a `cp` copied, would stand twice over.
        let still_owed = {
            let store = state.lock();
            store.clusters.get(cluster_id).is_some_and(|cluster| {
                cluster
                    .step(&plan.step_id)
                    .is_some_and(StepRecord::awaits_command)
            })
        };
        if !still_owed {
            continue;
        }
        // WHERE THE ANSWER IS WRITTEN: by the performance itself, not by whoever is waiting for
        // it. A command's transfers are real effects on the object store, so the answer of a
        // performance this call stops waiting for is still its step's — and a step left owing
        // an answer for a command that HAS been performed is one the next call performs all
        // over again, which would make those effects twice.
        let recorded = CommandRecord {
            state: ::engine::ServiceState::clone(&state),
            cluster_id: cluster_id.to_string(),
            step_id: plan.step_id.clone(),
            // What the node is called, kept here because the node itself is moved into the
            // thread the command is performed on.
            node_key: node.key.clone(),
        };
        performed_command(&plan, cli, catalog, sql, node, claim, recorded).await;
        let mut store = state.lock();
        // The steps can now reach the state their commands answered, if their spans have
        // already passed.
        run_due_steps(engine, &mut store, cluster_id, now);
    }
}

/// WHERE a performed command's answer is written: this service's store, the step the command
/// answers for, and the node whose local disk it is left holding.
///
/// Carried INTO the thread the command is performed on, so the answer is recorded by that
/// performance rather than by the call that asked for it. That is what makes one command
/// performed exactly once however many callers report the step and however long its own
/// transfers take: the claim is held until the performance has recorded its answer
/// ([`performed_command`]), so there is no instant at which a command that has already been
/// performed is still owed one.
struct CommandRecord {
    state: ::engine::ServiceState<ComAmazonawsEmrElasticmapreduceState>,
    cluster_id: String,
    step_id: String,
    node_key: String,
}

impl CommandRecord {
    /// Record what the command came to: what it left on the node's local disk is the node's
    /// from now on — the command really wrote it, whoever reports the step next — and the
    /// status it exited with is the step's answer.
    ///
    /// Only a step that STILL awaits an answer takes this one: while the command was being
    /// performed the caller may have cancelled the step or its cluster, and neither is
    /// overwritten by an answer computed before that happened.
    fn record(self, answer: CommandAnswer) {
        let mut store = self.state.lock();
        let Some(cluster) = store.clusters.get_mut(&self.cluster_id) else {
            return;
        };
        cluster.keep_node_disk(&self.node_key, answer.disk);
        if let Some(step) = cluster.step_mut(&self.step_id) {
            if step.awaits_command() {
                step.outcome = Some(answer.outcome);
            }
        }
    }
}

/// The key one step's command is claimed under, so a command two callers report at once is
/// performed by the first of them alone ([`claimed_program`]).
fn claimed(cluster_id: &str, step_id: &str) -> Option<InFlight> {
    claimed_program(&format!("{cluster_id}/{step_id}"))
}

/// Perform ONE owed command and RECORD what its step ends in.
///
/// The session is synchronous and makes calls of its own, so it is performed where every
/// caller-supplied program of this crate is ([`performed_on_its_own_thread`]): on a thread with
/// no runtime context of its own, holding `claim` and one of that module's permits, inside the
/// budget one command's transfers have plus the grace it gives them.
///
/// The answer is written by that thread ([`CommandRecord::record`]) before it gives the claim
/// up, so a call that stops waiting for a long-running command loses neither the answer nor
/// the step: the step is answered for exactly once, by the one performance of its command.
async fn performed_command(
    plan: &StepCommandPlan,
    cli: Option<StepObjectCli>,
    catalog: Option<StepCatalogCli>,
    sql: StepSqlCli,
    node: StepNode,
    claim: InFlight,
    recorded: CommandRecord,
) {
    let command = plan.command.clone();
    let _answered = performed_on_its_own_thread(COMMAND_THREAD_NAME, TRANSFER_BUDGET, claim, move || {
        // A command the session answered for nothing of ends the step the way every
        // unaccounted-for submission of this service ends it: in the modelled failure
        // state saying its work was not run, never a status nothing produced — and leaves
        // the node's disk as it found it, because nothing ran to change it.
        let disk = node.disk.clone();
        let answer =
            command_outcome(&command, cli, catalog, Some(sql), node).unwrap_or_else(|| {
                CommandAnswer {
                    outcome: not_executed(),
                    disk,
                }
            });
        recorded.record(answer);
    })
    .await;
}
