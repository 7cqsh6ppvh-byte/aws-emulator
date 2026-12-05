// SPDX-License-Identifier: CC0-1.0

//! The DELIVERY a sent command still owes a node whose agent has not picked it up yet.
//!
//! # What a delivery is, and why one can be outstanding
//!
//! Run Command delivers a document's script to the AGENT in a node's guest, and this emulator
//! performs that script in the guest as the send goes through
//! ([`crate::ops::send_command`]) — the agent is in that guest and the guest is Amazon EC2's
//! own ([`super::guest_execution`]). An agent whose guest has no operating system up yet has
//! taken nothing: a node is a managed node from the instant its instance was launched
//! ([`super::node_registration`], because the agent is part of the machine the launch starts),
//! while the guest it runs in comes up when that service's own clock brings it up. A send that
//! reaches such a node therefore leaves its invocation exactly where Run Command leaves one
//! nothing has reached — "Pending: The command hasn't been sent to the managed node"
//! (`CommandInvocation$StatusDetails`) — with the script it is to run kept beside it
//! ([`super::commands::AwaitedDelivery`]).
//!
//! # Why a read may make the write
//!
//! The agent takes the command once its guest is up, whether or not anybody calls in between:
//! the delivery is owed to the CLOCK, like every other move this store materialises on a read
//! ([`super::association_patch_runs`] is the same arrangement). So the operations that report
//! what a command did take this first, and what it writes is only ever what was already owed:
//! a run that has happened, recorded on the invocation that was waiting for it, with the move
//! off `Pending` owed at the instant the SEND fixed ([`super::commands::AwaitedDelivery::due_at`])
//! rather than at this call, so a deferred delivery cannot report a command as finished
//! earlier than the send did.
//!
//! # Why a read is not the only thing that makes it
//!
//! What the delivery PRODUCES is read somewhere else entirely: the output of a command whose
//! send enabled CloudWatch output is streamed into a log group
//! ([`super::command_cloudwatch_output`]), and a client watching that group calls CloudWatch
//! Logs and nothing of this service. So the send ARMS the deliveries it left owed
//! ([`arm_owed_deliveries`]) for the instants they come due at: the delivery happens on the
//! clock, whichever service the client goes on calling, and a read that gets there first
//! settles it exactly as before.
//!
//! An invocation whose guest is still not up is left waiting, and one whose guest never comes
//! up is not left waiting for ever: the placeholder the send recorded times out at the
//! command's own delivery timeout ("`ExpiresAfter` is calculated based on the total timeout
//! for the overall command", `Command$ExpiresAfter`), which is what reports it as a command
//! that was never delivered.

use std::sync::Arc;
use std::time::SystemTime;

use super::commands::{InvocationOutcome, MAX_GUEST_DELIVERIES_PER_SEND};
use super::ComAmazonawsSsmAmazonssmState;

/// One delivery a command owes one node: everything the run needs, read while the store's
/// guard was held.
#[derive(Debug, Clone)]
struct OwedDelivery {
    /// The command whose invocation is waiting.
    command_id: String,
    /// The node whose agent has not taken it yet.
    instance_id: String,
    /// The step of the document whose plugin that agent runs.
    plugin_name: String,
    /// The lines it delivers, as ONE script.
    commands: Vec<String>,
    /// The instant the send fixed for the invocation's move off `Pending`.
    due_at: SystemTime,
    /// The CloudWatch Logs log group this command's output is streamed into, for a send that
    /// enabled CloudWatch output ([`super::command_cloudwatch_output::log_group`]); `None`
    /// for one that enabled none.
    log_group: Option<String>,
}

/// Perform every delivery `region`'s commands already owe, so a read of a command reports
/// what the agents in their nodes' guests have run whether or not anybody called.
///
/// Call it with NO guard of this service's store held: each run reaches the store that owns
/// the guest, and the programs one delivery installs in that guest are resolved from several
/// other services' stores ([`super::guest_execution::delivery_in_guest`]).
///
/// Bounded the way a send's own deliveries are ([`MAX_GUEST_DELIVERIES_PER_SEND`]): the work
/// one request can make this process do is the product of the nodes it delivers to and the
/// bound on one run, and this caps the first factor. A delivery past the cap stays owed and is
/// performed by the next read.
pub async fn settle_due_deliveries<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) {
    let Some(state) = super::service_state(&**engine) else {
        return;
    };
    let owed = {
        let store = state.lock();
        owed_deliveries(&store, region)
    };
    if owed.is_empty() {
        return;
    }
    // What the guest PROGRAMS of this one request may spend between them, made once and
    // handed to every delivery of it — the same bound a send's own deliveries share.
    let programs = super::guest_python::ProgramAllowance::for_one_request();
    for owed in owed {
        // One delivery per node, each performing a bounded run: the yield between them is
        // what keeps the calling handler's task cancellable while they are performed.
        ::tokio::task::yield_now().await;
        let delivery = super::guest_execution::delivery_in_guest(
            &**engine,
            ctx,
            region,
            &owed.instance_id,
            SystemTime::now(),
            &programs,
        );
        settle_one(engine, ctx.callback(), region, &owed, delivery).await;
    }
}

/// Perform ONE owed delivery — the script in the node's guest, with the programs `delivery`
/// installs in it — record what it ran on the invocation that was waiting for it, and stream
/// what it wrote into the command's CloudWatch Logs group.
///
/// The one place a delivery owed to the clock is performed, so the read that materialises one
/// ([`settle_due_deliveries`]) and the task a send arms for one ([`arm_owed_deliveries`]) cannot
/// record or stream it differently. Call it with NO guard of this service's store held.
async fn settle_one<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    owed: &OwedDelivery,
    delivery: super::guest_execution::GuestDelivery,
) {
    let Some(state) = super::service_state(&**engine) else {
        return;
    };
    // The run is synchronous and CPU-bound and is performed with the guard of the store
    // that owns the guest held, so it happens on a BLOCKING thread rather than on a
    // worker of this runtime, exactly as a send's own delivery does.
    let spawned = Arc::clone(engine);
    let node = owed.instance_id.clone();
    let commands = owed.commands.clone();
    let performed = ::tokio::task::spawn_blocking(move || {
        super::guest_execution::perform_delivery(&*spawned, &node, &commands, delivery)
    })
    .await;
    // A guest that is still not up has taken nothing, so the delivery stays owed and
    // nothing is written for it: no outcome is reported for a run that did not happen.
    let Some(run) = performed.ok().flatten() else {
        return;
    };
    // The record is written with the guard held and the guard ends with this block, so
    // the delivery below — which reaches CloudWatch Logs — holds none.
    let streaming = {
        let mut store = state.lock();
        let Some(invocation) = store
            .command_mut(region, &owed.command_id)
            .and_then(|command| command.invocations.get_mut(&owed.instance_id))
        else {
            return;
        };
        // Read again under this guard: another caller may have settled the same delivery
        // while this run was being performed, and an agent takes one command once.
        if invocation.awaiting.is_none() {
            return;
        }
        let outcome = InvocationOutcome {
            plugin_name: owed.plugin_name.clone(),
            output: run.output,
            errors: run.errors,
            output_ends_with_newline: run.output_ends_with_newline,
            errors_end_with_newline: run.errors_end_with_newline,
            response_code: run.status,
            // The instant the SEND fixed, or the end of the run this delivery performed where
            // that stands later: a delivery that was owed does not report the invocation
            // finished before the send said it would be, and a script that waits is still
            // running until that wait is out
            // ([`super::commands::run_finishes_at`]).
            due_at: owed
                .due_at
                .max(super::commands::run_finishes_at(SystemTime::now(), run.took)),
            delivered: true,
        };
        // The run this call performed is the one whose output is streamed, so the records
        // to deliver are read off the outcome THIS call recorded — a delivery another
        // caller settled first was left above, and its own call streams it.
        let streaming = owed
            .log_group
            .clone()
            .map(|log_group| (log_group, outcome.clone()));
        invocation.delivered(outcome);
        streaming
    };
    // Delivered with NO guard of this store held, the way the send's own deliveries are:
    // the records go in through CloudWatch Logs' own ingest path.
    if let Some((log_group, outcome)) = streaming {
        super::command_cloudwatch_output::streamed(
            callback,
            region,
            &log_group,
            &owed.command_id,
            &owed.instance_id,
            &outcome,
        )
        .await;
    }
}

/// One delivery a SEND left owed, with the delivery its own context resolved for that node's
/// guest — what [`arm_owed_deliveries`] waits for the clock to make due.
pub struct ArmedDelivery {
    /// The command whose invocation is waiting.
    pub command_id: String,
    /// The node whose agent has not taken the script yet.
    pub instance_id: String,
    /// The step of the document whose plugin that agent runs.
    pub plugin_name: String,
    /// The lines it delivers, as ONE script.
    pub commands: Vec<String>,
    /// The instant the send fixed for the invocation's move off `Pending`, which is the
    /// instant this delivery is waited for.
    pub due_at: SystemTime,
    /// The CloudWatch Logs log group the command's output is streamed into, or `None` for a
    /// send that enabled none.
    pub log_group: Option<String>,
    /// What the send resolved to install in that node's guest, built with the SEND's own
    /// context: what the agent is handed was fixed when the command was sent, exactly as the
    /// step and the lines it delivers were ([`super::commands::AwaitedDelivery`]).
    pub delivery: super::guest_execution::GuestDelivery,
}

/// How many deferred deliveries this process waits on at once.
///
/// The emulator's own guard, NOT an AWS quota, and the same ceiling the other armed work of
/// this crate is held to ([`super::parameter_policies::MAX_ARMED_POLICY_TASKS`]): a client may
/// send as often as it likes, and each send that reached a node whose guest was not up yet arms
/// one task. Past the ceiling nothing is armed and the delivery stays owed for the next read of
/// the command, which is where it was before any of this existed.
pub const MAX_ARMED_DELIVERY_TASKS: usize = 64;

/// The slack a wake adds to the instant it waited for, so the clock is PAST that instant when
/// the delivery is performed rather than a sliver before it.
const DUE_SLACK: ::std::time::Duration = ::std::time::Duration::from_millis(250);

/// Wait for the instants `armed` come due at and perform each delivery then, so a node whose
/// guest was not up when the send reached it has its command taken — and its output streamed —
/// whether or not anybody calls this service again.
///
/// Returns at once: the send has to answer `Pending` while the delivery is still owed, so the
/// deliveries are performed from a task of its own. The task does not stand in for the clock:
/// each delivery is performed at the instant that delivery was already owed at, and a delivery
/// another caller settled first is left alone ([`settle_one`] takes the guard again to check).
/// With no async runtime to spawn onto there is no task, and the deliveries stay owed for the
/// next read of the command ([`settle_due_deliveries`]).
pub fn arm_owed_deliveries<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    armed: Vec<ArmedDelivery>,
) {
    if armed.is_empty() || ::tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    // The place this task holds among the armed ones, taken before it starts and given back
    // however it ends.
    let Some(place) = Armed::take(&**engine) else {
        ::tracing::warn!(
            region = %region,
            "{MAX_ARMED_DELIVERY_TASKS} command deliveries are already waiting in this process; \
             these are performed on the next read of their command"
        );
        return;
    };
    let engine = Arc::clone(engine);
    let callback = callback.clone();
    let region = region.to_string();
    ::tokio::spawn(async move {
        let _place = place;
        for owed in armed {
            // What is LEFT until that instant, read off the clock at this wake: a wait that
            // overran leaves the next one shorter rather than pushing it out.
            let left = owed
                .due_at
                .duration_since(SystemTime::now())
                .unwrap_or_default();
            ::tokio::time::sleep(left.saturating_add(DUE_SLACK)).await;
            let ArmedDelivery {
                command_id,
                instance_id,
                plugin_name,
                commands,
                due_at,
                log_group,
                delivery,
            } = owed;
            let owed = OwedDelivery {
                command_id,
                instance_id,
                plugin_name,
                commands,
                due_at,
                log_group,
            };
            settle_one(&engine, &callback, &region, &owed, delivery).await;
        }
    });
}

/// One armed task's place in [`MAX_ARMED_DELIVERY_TASKS`], given back however the task that
/// holds it ends — including one dropped at runtime shutdown or unwound by a panic, which a
/// trailing statement would leak.
struct Armed {
    /// The store the count is held on, so the place is given back to the one that took it.
    state: ::engine::ServiceState<ComAmazonawsSsmAmazonssmState>,
}

impl Armed {
    /// Take one place, or `None` when this process already holds
    /// [`MAX_ARMED_DELIVERY_TASKS`] of them.
    ///
    /// Counted BEFORE the task starts, so two sends arriving together cannot each see a free
    /// place.
    fn take<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        let state = super::service_state(engine)?;
        {
            let mut store = state.lock();
            if store.armed_delivery_tasks >= MAX_ARMED_DELIVERY_TASKS {
                return None;
            }
            store.armed_delivery_tasks = store.armed_delivery_tasks.saturating_add(1);
        }
        Some(Self { state })
    }
}

impl Drop for Armed {
    fn drop(&mut self) {
        let mut store = self.state.lock();
        store.armed_delivery_tasks = store.armed_delivery_tasks.saturating_sub(1);
    }
}

/// Every delivery `region`'s commands owe: one per invocation whose node's agent has not
/// picked the script up yet and whose invocation has not been cancelled or finished since.
///
/// A READ of the store, so the walk that writes above takes the guard again rather than
/// holding one while it reaches another service's state.
fn owed_deliveries(store: &ComAmazonawsSsmAmazonssmState, region: &str) -> Vec<OwedDelivery> {
    store
        .commands_in_region(region)
        .flat_map(|(command_id, command)| {
            command
                .invocations
                .values()
                .filter(|invocation| invocation.cancel_settles_at.is_none())
                .filter_map(|invocation| {
                    let awaited = invocation.awaiting.as_ref()?;
                    Some(OwedDelivery {
                        command_id: command_id.to_string(),
                        instance_id: invocation.instance_id.clone(),
                        plugin_name: awaited.plugin_name.clone(),
                        commands: awaited.commands.clone(),
                        due_at: awaited.due_at,
                        log_group: super::command_cloudwatch_output::log_group(
                            command.cloud_watch_output_config.as_ref(),
                            command.document(),
                        ),
                    })
                })
                .collect::<Vec<OwedDelivery>>()
        })
        .take(MAX_GUEST_DELIVERIES_PER_SEND)
        .collect()
}
