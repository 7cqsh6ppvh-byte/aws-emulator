// SPDX-License-Identifier: CC0-1.0

//! Taking the SNAPSHOT of an initialized execution environment: what `PublishVersion` does to
//! a function whose `SnapStart.ApplyOn` is `PublishedVersions`, and what a before-snapshot
//! runtime hook that RAISES does to the version being published.
//!
//! SnapStart "create[s] a snapshot of the initialized execution environment when you publish a
//! function version" (`SnapStart$ApplyOn`), and taking that snapshot runs the function's own
//! initialization — the module-level code of its deployment package — together with every
//! before-snapshot runtime hook that initialization registered
//! ([`super::snapshot_restore_guest`]). So the publish of such a version is where the hooks
//! run, and the version is usable only if they returned: a hook that raises leaves no
//! environment a snapshot could be taken of, which the version reports as the failure of its
//! own initialization ([`crate::state::FunctionVersionRecord`]).
//!
//! Nothing here runs the HANDLER: no invocation is bound to the environment, the handler is
//! only resolved (which is the initialization's own last step), and the environment is torn
//! down again once the hooks have run. The snapshot this emulator keeps of such a version is
//! therefore the OUTCOME of that phase rather than a frozen interpreter: an invocation of the
//! version builds its environment the way every other invocation does
//! ([`super::warm_pool`]), and what the snapshot decided is what says whether the version may
//! be invoked at all.
//!
//! The run happens on a thread of its own, holding its own share of the engine memory this
//! process allows its runs together ([`super::MAX_CONCURRENT_RUN_MEMORY_MB`]) and its own place
//! in the pool that bounds how many callers' archives this process holds inflated at once
//! ([`super::mount_readers`]), and no state guard of this service — exactly as a run of a
//! handler does ([`super::run_invocation`]) —
//! and it is bounded by the same bounds that phase of an invocation is: the span an
//! initialization is allowed, the step budget, the memory ceiling and the host's own watch
//! over all three ([`super::python`]).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;

use super::outcome::{Completion, Finished};
use super::{python, Engine, Invocation};

/// Everything taking the snapshot of ONE published version takes: the version's own frozen
/// configuration, and the deployment package it froze.
#[derive(Debug, Clone)]
pub struct SnapshotRun {
    /// The function's name.
    pub function_name: String,
    /// The published version the snapshot is taken for, as its label reads ("1", "2", …).
    pub version: String,
    /// The ARN of that version, which the environment reports as the one it was invoked
    /// through.
    pub function_arn: String,
    /// The Region the publish was made in.
    pub region: String,
    /// The `Runtime` the version froze, which says WHICH engine — and therefore which runtime
    /// hooks — the snapshot is taken with.
    pub runtime: Option<String>,
    /// The `Handler` it froze.
    pub handler: Option<String>,
    /// The version's own `RevisionId`.
    pub code_revision: String,
    /// The function's own environment variables, which the initialization and the hooks read.
    pub variables: BTreeMap<String, String>,
    /// The `MemorySize` the version froze.
    pub memory_size: i32,
    /// Its `EphemeralStorage.Size`.
    pub ephemeral_storage_mb: i32,
    /// Its `Architectures` entry.
    pub architecture: String,
    /// Its `Timeout`.
    pub timeout: i32,
    /// The deployment package bytes it froze, when this emulator holds them.
    pub zip_bytes: Option<Vec<u8>>,
    /// The archives of the LAYERS it froze, in the order its configuration names them.
    pub layer_zips: Vec<Arc<Vec<u8>>>,
    /// The ARNs of those same layers, in the same order.
    pub layer_arns: Vec<String>,
}

/// What taking the snapshot came to.
#[derive(Debug, Clone)]
pub enum Snapshot {
    /// The snapshot was taken: the initialization ran and every before-snapshot hook it
    /// registered returned.
    Taken,
    /// The function's own initialization FAILED — its module-level code raised, its handler
    /// could not be resolved, one of its before-snapshot hooks raised, or the phase ran past
    /// one of its bounds — so there is no environment to snapshot. The version is not usable.
    Failed,
    /// This emulator took NO snapshot, and the reason it could not: a runtime it runs no
    /// engine for, a package it cannot read, or an interpreter it could not stand up. It is a
    /// gap of the EMULATOR rather than a failure of the function, so it says nothing about the
    /// version — which is left reporting what every other published version reports.
    NotTaken(String),
}

/// Take the snapshot `run` describes and report what it came to.
///
/// Awaited by the call that publishes the version, because the state that version settles into
/// is the outcome of this phase: a caller polling the version's `State` is told `Failed` for a
/// function whose hook raised, and the hook ran before the answer was given.
pub async fn take_snapshot(run: SnapshotRun) -> Snapshot {
    // Only the engine whose runtime supplies the registry has hooks to run: the snapshot of a
    // version of any other runtime is one this emulator does not take, and says nothing about.
    if super::engine_for(run.runtime.as_deref()) != Some(Engine::Python) {
        return Snapshot::NotTaken(format!(
            "no snapshot is taken for the {} runtime",
            run.runtime.clone().unwrap_or_else(|| "image".to_string())
        ));
    }
    let Some(handler) = run.handler.clone() else {
        return Snapshot::NotTaken("the version carries no handler to initialize".to_string());
    };
    // The archives this phase reads are INFLATED below: the package and the layer bytes are the
    // caller's, so how many of them this process holds expanded at once is bounded by the pool
    // that bounds the invocation path's reads ([`super::mount_readers`]) rather than by how fast
    // publishes arrive. The permit is taken BEFORE a byte is expanded and moved onto the
    // snapshot's own thread below, so it is held for exactly as long as the inflated bytes are
    // live; a pool still full after the wait takes no snapshot rather than inflating anyway.
    let reading = match ::tokio::time::timeout(
        super::PERMIT_WAIT,
        Arc::clone(super::mount_readers()).acquire_owned(),
    )
    .await
    {
        Ok(Ok(permit)) => permit,
        Ok(Err(error)) => {
            return Snapshot::NotTaken(format!("the mount readers are gone: {error}"))
        }
        Err(_) => {
            return Snapshot::NotTaken(
                "too many deployment packages are being read in this emulator".to_string(),
            )
        }
    };
    let modules = match super::mounted_modules(
        Engine::Python,
        run.zip_bytes.as_deref(),
        &run.layer_zips,
    ) {
        Ok(modules) => modules,
        Err(why) => return Snapshot::NotTaken(why),
    };
    let budget = super::run_budget(
        run.timeout,
        run.memory_size,
        run.ephemeral_storage_mb,
        false,
    );
    // This phase's share of the engine memory the process allows its runs together, held for
    // as long as the run's own thread lasts: the interpreter the snapshot stands up holds the
    // same memory a run of the handler would.
    let claim = super::run_memory_claim_mb(run.memory_size);
    let permit = match ::tokio::time::timeout(
        super::PERMIT_WAIT,
        Arc::clone(super::run_memory()).acquire_many_owned(claim),
    )
    .await
    {
        Ok(Ok(permit)) => permit,
        Ok(Err(error)) => return Snapshot::NotTaken(format!("the run memory is gone: {error}")),
        Err(_) => {
            return Snapshot::NotTaken(
                "the engine memory this emulator runs handlers in did not come free".to_string(),
            )
        }
    };
    // The ENVIRONMENT the initialization and the hooks read: the version's own variables plus
    // the ones the runtime sets, built by the one function that builds a run's environment
    // ([`super::runtime_environment`]) so a hook reads exactly what a handler of this version
    // reads — with the initialization type the variable reports while a SnapStart environment
    // is being initialized for a snapshot.
    let request_id = super::mint_request_id();
    let invocation = initializing_invocation(&run, &handler, &request_id);
    let environment_key = super::warm_pool::EnvironmentKey {
        function_name: run.function_name.clone(),
        executed_version: run.version.clone(),
        region: run.region.clone(),
        code_revision: run.code_revision.clone(),
        runtime: run.runtime.clone().unwrap_or_default(),
        handler: handler.clone(),
        memory_size: run.memory_size,
        architecture: run.architecture.clone(),
        initialization_type: crate::state::execution_slot::INITIALIZATION_TYPE_SNAP_START,
        tenant_id: None,
    };
    let metadata = super::instance_metadata::session_of(&environment_key);
    let environment = super::runtime_environment(&invocation, SystemTime::now(), &metadata);
    let (sender, receiver) = ::tokio::sync::oneshot::channel();
    let spawned = ::std::thread::Builder::new()
        .name("lambda-snapshot".to_string())
        .stack_size(super::RUN_STACK_BYTES)
        .spawn(move || {
            // The two claims this phase holds for as long as its own memory is live, moved ONTO
            // this thread so they go back when the thread ends rather than when this future
            // stops waiting: its share of the run envelope, and its place in the pool that
            // bounds how many callers' archive sets this process holds inflated at once — the
            // modules below ARE those inflated bytes, and they live exactly as long as this
            // thread does.
            let _envelope = permit;
            let _mounts = reading;
            let architecture = run.architecture.clone();
            let finished = python::snapshot(&python::Run {
                modules: &modules,
                handler: &handler,
                environment: &environment,
                architecture: &architecture,
                // No invocation is being served: a snapshot has no event, no client context,
                // no tenant and no caller identity, and it reports the steps of no durable
                // execution.
                event: None,
                request_id: &request_id,
                invoked_function_arn: &run.function_arn,
                client_context: None,
                tenant_id: None,
                cognito_identity: None,
                budget,
                // No SDK seam and no mounts of another service: what this phase runs is the
                // package's own initialization, and the credential an invocation reaches other
                // services with belongs to the invocation rather than to the snapshot.
                aws: None,
                durable: None,
                file_systems: &[],
            });
            let _ = sender.send(finished);
        });
    if let Err(error) = spawned {
        return Snapshot::NotTaken(format!("the snapshot thread could not be started: {error}"));
    }
    // The wait allows for the whole of the phase the snapshot IS — the span an initialization
    // is allowed, plus the span this emulator may spend standing the environment up — so a
    // snapshot is never reported as not taken because the wait was shorter than the work it
    // waits for.
    let wait = super::INIT_PHASE_LIMIT
        .saturating_add(super::ENVIRONMENT_BUILD_SPAN)
        .saturating_add(super::ABANDON_GRACE);
    match ::tokio::time::timeout(wait, receiver).await {
        Ok(Ok(finished)) => outcome(&finished),
        Ok(Err(_)) => {
            Snapshot::NotTaken("the snapshot thread ended without reporting".to_string())
        }
        Err(_) => Snapshot::NotTaken(format!(
            "the snapshot was given up on after {} seconds",
            wait.as_secs()
        )),
    }
}

/// What the phase answered, as the version's own state is decided from it.
///
/// A package that raised, a handler that could not be resolved and a hook that raised are the
/// function's own initialization failing, which is what makes the version unusable. A bound
/// the phase ran past is the same thing: nothing initialized. An INTERNAL failure is this
/// emulator's own — the interpreter could not be stood up — so it is reported as no snapshot
/// rather than as the function's failure.
fn outcome(finished: &Finished) -> Snapshot {
    match &finished.completion {
        Completion::Returned(_) | Completion::Streamed { .. } => Snapshot::Taken,
        Completion::Raised { .. } | Completion::Stopped(_) => Snapshot::Failed,
        Completion::Internal(why) => Snapshot::NotTaken(why.clone()),
    }
}

/// The INVOCATION this phase's environment is described by, which is what the one builder of a
/// run's environment reads ([`super::runtime_environment`]).
///
/// It is not an invocation anything serves: no event, no caller, no credential and no delivery
/// — the members that describe one are empty here, and the handler is never called. What it
/// carries is the VERSION's own configuration, which is what decides the environment the
/// initialization and the hooks read.
fn initializing_invocation(run: &SnapshotRun, handler: &str, request_id: &str) -> Invocation {
    Invocation {
        function_name: run.function_name.clone(),
        executed_version: run.version.clone(),
        invoked_function_arn: run.function_arn.clone(),
        region: run.region.clone(),
        runtime: run.runtime.clone(),
        handler: Some(handler.to_string()),
        code_revision: run.code_revision.clone(),
        variables: run.variables.clone(),
        memory_size: run.memory_size,
        ephemeral_storage_mb: run.ephemeral_storage_mb,
        architecture: run.architecture.clone(),
        timeout: run.timeout,
        zip_bytes: None,
        layer_zips: Vec::new(),
        layer_arns: run.layer_arns.clone(),
        payload: Vec::new(),
        client_context: None,
        tenant_id: None,
        cognito_identity: None,
        request_id: request_id.to_string(),
        trace: None,
        initialization_type: crate::state::execution_slot::INITIALIZATION_TYPE_SNAP_START,
        aws: None,
        logs: None,
        streamed: false,
        // Nothing of this run's answer is handed over as it is written: no caller is reading
        // one (`crate::state::live_answer`).
        live: None,
        file_systems: Ok(Vec::new()),
        // The environment being initialized IS the one the snapshot is taken from, so it is
        // not itself restored from one.
        restored_from_a_snapshot: false,
        metrics: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the version's state follows from the PHASE, not from the class of what it
    /// answered: anything the function's own initialization came to — a raise, whatever its
    /// class, or a bound it ran past — fails the snapshot, a phase that answered took one, and
    /// a failure of this emulator's own takes none and says nothing.
    #[test]
    fn the_snapshot_fails_on_what_the_initialization_came_to() {
        // (case, what the phase answered, what the snapshot came to)
        let rows: [(&str, Completion, &str); 7] = [
            ("every hook returned", Completion::Returned(String::new()), "taken"),
            (
                "a hook raised",
                Completion::Raised {
                    error_type: "RuntimeError".to_string(),
                    error_message: "no".to_string(),
                    stack_trace: Vec::new(),
                    initialization: true,
                },
                "failed",
            ),
            (
                "the package's own top-level code raised",
                Completion::Raised {
                    error_type: "ZeroDivisionError".to_string(),
                    error_message: "division by zero".to_string(),
                    stack_trace: Vec::new(),
                    initialization: true,
                },
                "failed",
            ),
            (
                "the handler could not be resolved",
                Completion::Raised {
                    error_type: "Runtime.HandlerNotFound".to_string(),
                    error_message: "missing".to_string(),
                    stack_trace: Vec::new(),
                    initialization: true,
                },
                "failed",
            ),
            (
                "the phase ran past its span",
                Completion::Stopped(super::super::outcome::Stop::Deadline),
                "failed",
            ),
            (
                "the phase ran past its memory ceiling",
                Completion::Stopped(super::super::outcome::Stop::Memory),
                "failed",
            ),
            (
                "the interpreter could not be stood up",
                Completion::Internal("no interpreter".to_string()),
                "not taken",
            ),
        ];
        for (case, completion, expected) in rows {
            let finished = Finished {
                completion,
                log: String::new(),
                log_records: Vec::new(),
                init_records: Vec::new(),
                initialized: true,
                init_duration: None,
                log_stream: None,
                elapsed: ::std::time::Duration::ZERO,
                unwaited: ::std::time::Duration::ZERO,
                max_memory_bytes: None,
            };
            let actual = match outcome(&finished) {
                Snapshot::Taken => "taken",
                Snapshot::Failed => "failed",
                Snapshot::NotTaken(_) => "not taken",
            };
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
