// SPDX-License-Identifier: CC0-1.0

//! Whether an environment will take another deployment right now.
//!
//! An environment is AppConfig's deployment target and it carries ONE deployment at a
//! time: while the deployment it holds is still rolling out, baking or rolling back, a
//! call that would deploy into that environment conflicts with the state the environment
//! is in, and is refused rather than queued ([`super::environment_not_ready_for_deployment`]
//! words it, naming the environment and the state it is in).
//!
//! `StartDeployment` is the call that says so in its own name, but it is not the only one:
//! an experiment-run transition is delivered BY a deployment of the environment the
//! experiment's definition is scoped to — which is why `StartExperimentRun`,
//! `UpdateExperimentRun` and `StopExperimentRun` each carry `DeploymentParameters`, "the
//! deployment parameters for an experiment run"
//! (`smithy_query(query="doc",shape="DeploymentParameters")`), and why each of them models
//! `ConflictException` (HTTP 409). So every one of those calls is refused while the
//! environment is still working on a deployment, and writes nothing: the record it would
//! have moved stays exactly as it was, so the caller can retry once the deployment has
//! finished.
//!
//! The two kinds of caller read that refusal differently, and the difference is where the
//! call was made: a caller that deploys DIRECTLY reads the sentence alone, while a transition
//! that asks AppConfig to deploy for it reads the refusal of that inner call, relayed —
//! the same sentence followed by the clause an SDK layer states around a failed call
//! ([`relayed_refusal_in`]).
//!
//! The gate lives here, in one place, so the calls that share it cannot come to disagree
//! about when an environment is busy or about how that refusal is worded.

use std::time::SystemTime;

use super::{environment_not_ready_for_deployment, Application, Environment};

/// Why a call that would deploy into `environment` is refused at `at`, or `None` when the
/// environment is free to take a deployment.
///
/// The environment is brought up to the state the clock already owes it first: a
/// deployment whose rollout and bake time have both elapsed finished without anybody
/// calling, so it is not in flight and must not block anything.
pub fn refusal(environment: &mut Environment, at: SystemTime) -> Option<String> {
    environment.materialize(at);
    // No deployment in flight is no refusal.
    environment.active_deployment()?;
    Some(environment_not_ready_for_deployment(
        &environment.id,
        &environment.state,
    ))
}

/// The same gate for a call addressed at a record SCOPED to an environment rather than at
/// the environment itself — an experiment definition names the environment its experiments
/// run in, and this is the gate the transitions of its runs pass.
///
/// An environment the application no longer holds is working on no deployment: the record
/// scoped to it is still there and still addressable, so the transition is not refused for
/// an environment that is gone — nothing is deploying into it.
pub fn refusal_in(
    application: &mut Application,
    environment_id: &str,
    at: SystemTime,
) -> Option<String> {
    refusal(application.environments.get_mut(environment_id)?, at)
}

/// AppConfig's own name, as the SDK layer that relays a call to it reports it: the service
/// shape this emulator serves (`com.amazonaws.appconfig#AmazonAppConfig`).
///
/// The deployment an experiment-run transition drives is a call AppConfig makes to ITSELF, so
/// the relayed envelope names this service rather than a component beside it (which is what
/// `super::deployment_backend` relays from).
const APPCONFIG_SERVICE: &str = "AmazonAppConfig";

/// The error code the inner deployment's refusal is answered under, and the HTTP status that
/// code carries — `ConflictException`, HTTP 409, as the model declares it for the deployment
/// and for every experiment-run transition alike
/// (`smithy_query(query="operation", operation="StopExperimentRun")`).
const CONFLICT_CODE: &str = "ConflictException";
/// See [`CONFLICT_CODE`].
const CONFLICT_STATUS: u16 = 409;

/// Why a transition that reaches the deployment through AppConfig's OWN deployment call is
/// refused, or `None` when the environment is free to take one.
///
/// A transition of an experiment run does not deploy by itself: it asks AppConfig to deploy
/// the configuration the run delivers, and the refusal the caller reads is the one THAT call
/// answered, relayed rather than re-worded — the inner refusal's sentence followed by the
/// clause the SDK layer states around a failed call: which service answered, with what
/// status, under which code, and for which call. A caller that deploys directly reads the
/// sentence alone ([`refusal_in`]), because nothing relayed its refusal.
///
/// The clause is the workspace's ONE rendering of that envelope
/// ([`::service_common::relayed_refusal::caught_exception_message`]), so a client parsing the
/// service, the status or the code back out of a message reads the same form whichever
/// emulated service relayed the call. The request id belongs to the relayed CALL, so one is
/// minted per call and never derived from the request.
pub fn relayed_refusal_in(
    application: &mut Application,
    environment_id: &str,
    at: SystemTime,
) -> Option<String> {
    let reason = refusal_in(application, environment_id, at)?;
    Some(::service_common::relayed_refusal::caught_exception_message(
        "",
        "",
        &reason,
        ::service_common::relayed_refusal::CaughtCall {
            service: APPCONFIG_SERVICE,
            status: CONFLICT_STATUS,
            code: CONFLICT_CODE,
            request_id: &::service_common::query_error_envelope::new_request_id(),
        },
    ))
}
