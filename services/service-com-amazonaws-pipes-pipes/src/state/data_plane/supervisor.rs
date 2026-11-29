// SPDX-License-Identifier: CC0-1.0

//! What keeps every pipe of this store POLLED: the one task that starts a poller for a pipe
//! whose own state says it is polling and that has none.
//!
//! A pipe polls its source because of the STATE IT IS IN — it rests in `RUNNING`, or it is on
//! its way there — and not because of which call last touched it. The lifecycle calls start a
//! poller for the pipe they just wrote ([`start_poller`]), but a poller is a task, and a task
//! can end while its pipe is still running: a pass that could not resolve the pipe's
//! configuration ends it ([`super::Pass::Unserved`]), and so does the task being given up on.
//! Nothing a client does afterwards would start another one, so the pipe would report healthy
//! and move nothing for as long as it existed — the one failure a consumer of a pipe cannot
//! tell apart from a filter that dropped its record.
//!
//! So the store carries ONE supervisor beside its pollers ([`keep_pipes_polled`]): every
//! [`SUPERVISION_INTERVAL`] it asks the store which pipes are in a state that polls and have no
//! poller ([`ComAmazonawsPipesPipesState::pipes_needing_a_poller`]) and starts one for each.
//! It decides nothing about a pipe itself — a pipe that is `STOPPED`, that failed to come up,
//! or that is being deleted is in none of those states and is left alone — and it starts a
//! poller through the same claim every other caller takes, so a pipe is never polled twice.
//!
//! The supervisor runs while the store holds a pipe at all and ends when it holds none, and a
//! later lifecycle call starts it again, so an emulator whose pipes have all been deleted
//! carries no task of its own.

use super::*;

/// How long between two looks at the store for a pipe that is polling with no poller.
///
/// The EMULATOR's own cadence, not an AWS number: it is many times the poller's own
/// [`POLL_INTERVAL`], because this is the recovery of a task that should not have ended rather
/// than the polling itself — a pipe whose poller is running is reached by none of this.
const SUPERVISION_INTERVAL: Duration = Duration::from_millis(500);

/// Start the one poller of the pipe named `pipe_name`, unless one is already running for it.
///
/// The ONE place a poller is spawned, taken by the lifecycle calls through
/// [`super::drive_pipe`] and by the supervisor below, so a poller started either way is the
/// same task reading the same record under the same claim.
pub(super) fn start_poller<Eng: Send + Sync + 'static>(
    runtime: &::tokio::runtime::Handle,
    callback: &smithy_server_runtime::EmbeddedEmulator,
    engine: &Eng,
    state: &::engine::ServiceState<ComAmazonawsPipesPipesState>,
    pipe_name: &str,
) {
    if !state.lock().claim_poller(pipe_name) {
        return;
    }
    // The two OTHER stores of this same engine the stages read: the IAM records the pipe's
    // execution role lives in, and the CloudWatch store the pipe publishes its own metrics
    // to. Resolved once per poller, because neither handle changes.
    let iam = super::super::execution_role::iam_state(engine);
    let metrics = super::super::metrics::PipeMetrics::new(
        pipe_name,
        super::super::metrics::cloudwatch_state(engine),
    );
    let claim = PollerClaim {
        state: ::engine::ServiceState::clone(state),
        pipe: pipe_name.to_string(),
        held: true,
    };
    let callback = callback.clone();
    runtime.spawn(async move {
        poll_pipe(&callback, claim, iam, metrics).await;
    });
}

/// Make sure the one supervisor of this store is running, so a pipe whose state says it is
/// polling gets a poller even when the task that was polling it has ended.
///
/// Called by [`super::drive_pipe`], which every lifecycle call that leaves a pipe running goes
/// through: the supervisor exists from the first such call and lives while the store holds a
/// pipe. At most one runs per store ([`ComAmazonawsPipesPipesState::claim_supervisor`]), and
/// its claim is released however it ends ([`SupervisorClaim`]), so a later call starts one
/// again.
pub(super) fn keep_pipes_polled<Eng: Send + Sync + 'static>(
    runtime: &::tokio::runtime::Handle,
    callback: &smithy_server_runtime::EmbeddedEmulator,
    engine: &::std::sync::Arc<Eng>,
    state: &::engine::ServiceState<ComAmazonawsPipesPipesState>,
) {
    if !state.lock().claim_supervisor() {
        return;
    }
    let state = ::engine::ServiceState::clone(state);
    let callback = callback.clone();
    let engine = ::std::sync::Arc::clone(engine);
    let own_runtime = runtime.clone();
    runtime.spawn(async move {
        let mut claim = SupervisorClaim {
            state: ::engine::ServiceState::clone(&state),
            held: true,
        };
        loop {
            ::tokio::time::sleep(SUPERVISION_INTERVAL).await;
            let unpolled = {
                let mut store = state.lock();
                // The states the clock has already made due, so a pipe whose `CREATING` span
                // has lapsed is seen as the `RUNNING` pipe it became — the same reading every
                // pass of a poller takes.
                store.settle_due_transitions();
                if store.pipes.is_empty() {
                    // Nothing left to supervise: the next lifecycle call starts a supervisor
                    // again, which is the same call that would start a poller.
                    claim.release(&mut store);
                    return;
                }
                store.pipes_needing_a_poller()
            };
            for pipe in unpolled {
                ::tracing::debug!(
                    pipe = %pipe,
                    "this pipe's state says it is polling and no poller was running for it; \
                     one is started"
                );
                start_poller(&own_runtime, &callback, &*engine, &state, &pipe);
            }
        }
    });
}

/// The claim of the one supervisor of a store, held for as long as that supervisor runs.
///
/// Released inside the critical section that decided the supervisor is done, exactly as a
/// poller's claim is, with the `Drop` as the backstop for every other way the task can end —
/// the runtime shutting down, or a panic — because a claim left behind would stop this store
/// from ever supervising its pipes again.
struct SupervisorClaim {
    state: ::engine::ServiceState<ComAmazonawsPipesPipesState>,
    /// Whether this claim is still the live one. Set to `false` by [`Self::release`], so the
    /// `Drop` cannot release a claim a LATER supervisor has since taken.
    held: bool,
}

impl SupervisorClaim {
    /// Release the claim through a store lock the caller already holds.
    fn release(&mut self, store: &mut ComAmazonawsPipesPipesState) {
        if self.held {
            store.release_supervisor();
            self.held = false;
        }
    }
}

impl Drop for SupervisorClaim {
    fn drop(&mut self) {
        if self.held {
            let mut store = self.state.lock();
            store.release_supervisor();
            self.held = false;
        }
    }
}
