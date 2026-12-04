// SPDX-License-Identifier: CC0-1.0

//! The CLEANUP PHASE of a deployment whose REPLACEMENT had to be judged before it could take
//! over: taking the superseded physical resource down, once the replacement really is in
//! force.
//!
//! ## The rule this module implements
//!
//! A replacement is CREATE-before-delete: CloudFormation builds the new physical resource
//! beside the one the stack has and takes the old one down afterwards, in a phase of its own —
//! "UPDATE_COMPLETE_CLEANUP_IN_PROGRESS — the stack update was successful, but CloudFormation
//! is cleaning up the old resources". So the old resource is taken down only once the change
//! itself has GONE THROUGH, and a deployment whose new physical resource is still being judged
//! has changed nothing yet: "CloudFormation doesn't proceed with a stack creation or update
//! until resources receive the required number of signals or the timeout period is exceeded"
//! (`SignalResource`), and a declaration's `CreationPolicy` `ResourceSignal` is exactly that
//! judgement on the resource the deployment has just created.
//!
//! The walk therefore leaves such a resource's predecessor alone and reports it as superseded
//! without having been taken down ([`super::Materialised::superseded`]), which is what makes a
//! deployment the signals REJECT harmless to it: the rollback finds the resource exactly where
//! it was, re-declares the configuration it already has and asks its owning service for
//! nothing, so every identifier a client recorded before the update is still the one serving
//! after it. A deployment the signals RELEASE is the one that replaced anything, and this is
//! where its cleanup is carried out: the delete is a CALL to the service that owns the
//! resource, which neither the store under its lock nor a stack's clock can make, so it is
//! performed by the next operation of this service that can reach that service — exactly as
//! every other call a stack's own progress owes is ([`super::advance_stabilisations_in`]
//! drives this).
//!
//! The operation is not complete until it has:
//! [`crate::state::StoredStack::owes_a_replacement_cleanup`] is the one guard that says so, so
//! no stack reports an update finished while the resource it replaced is still there.
//!
//! ## Bounds
//!
//! One delete per superseded record, each taken off the stack by the pass that performs it, so
//! no resource is asked about twice and the whole set is bounded by the resources a stack may
//! hold ([`crate::state::template::MAX_RESOURCES_PER_TEMPLATE`]).

use super::*;

/// What one stack's replacement cleanup owes: the superseded physical resources to take down,
/// claimed off the stack by the pass that is about to perform it.
struct Owed {
    stack_id: String,
    /// The superseded physical resources: the set this walk takes down.
    superseded: Vec<StoredResource>,
    /// Their logical ids, which is what says the stack HELD each of them
    /// ([`Teardown::held`]).
    held: BTreeSet<String>,
}

/// Take down the physical resources the deployments of this Region's stacks have superseded,
/// for every stack whose deployment has gone through.
///
/// Claimed and read under one lock, performed with it released and recorded under a second,
/// exactly as [`super::advance_stabilisations_in`] — which drives this — performs every other
/// call a stack's own progress owes.
pub(super) async fn settle_due_replacement_cleanups(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    state: &::engine::ServiceState<super::super::ComAmazonawsCloudformationCloudformationState>,
    region: &str,
) {
    let due: Vec<Owed> = {
        let mut store = state.lock();
        store
            .stacks
            .iter_mut()
            .filter(|stack| stack.region == region)
            .filter_map(claimed_cleanup)
            .collect()
    };
    for owed in due {
        // The relation these records are judged against is EMPTY, for the reason the walk's
        // own cleanup of a replacement states: what this takes down is what one deployment
        // superseded, and the dependency relation of a template is not a relation over the
        // resources it replaced.
        let no_relation = Dependencies::new();
        // BOXED, for the reason every other pass's calls are: the delete is the whole handler
        // of the service that owns the resource, so its state is held off this function's
        // future rather than on the stack of the read that drove it.
        let deleted = Box::pin(delete(
            ctx,
            region,
            &owed.superseded,
            &Teardown {
                stack_id: &owed.stack_id,
                held: &owed.held,
                needs: &no_relation,
                // The change this cleanup follows is already in force, so a delete the owning
                // service refuses cannot undo it: the refusal is reported on the resource and
                // the old physical resource is left behind, no longer held by the stack —
                // which is the reading the walk's own cleanup of a replacement makes.
                on_refusal: OnRefusal::Orphan,
                // ...and what becomes of the old physical resource of a replacement is its
                // `UpdateReplacePolicy`, which is the attribute that walk reads too.
                policies: Policies::Replaced,
                left_alone: NOTHING_LEFT_ALONE,
            },
        ))
        .await;
        let now = SystemTime::now();
        let mut store = state.lock();
        let Some(stack) = store.resolve_mut(region, &owed.stack_id) else {
            continue;
        };
        // A resource whose owning service accepted the delete and still holds it holds the
        // operation open, exactly as the resource being replaced held it — recorded BEFORE
        // the walk's events, as every other teardown records them.
        stack.record_stabilisations(&deleted.removing, now);
        // ...and the status that says the change itself landed and the old resources are
        // going away ([`crate::state::StoredStack::report_update_cleanup`]).
        stack.report_update_cleanup(now);
        stack.schedule_resource_events(&deleted.transitions);
    }
}

/// What `stack`'s replacement cleanup owes NOW, claimed off the stack; `None` for a stack
/// that owes none.
fn claimed_cleanup(stack: &mut super::super::StoredStack) -> Option<Owed> {
    if !stack.owes_a_replacement_cleanup() {
        return None;
    }
    let mut superseded = stack.take_superseded_resources();
    // What becomes of each of them is the `UpdateReplacePolicy` the declaration the deployment
    // in flight is applying states, which is the one that replaced the resource
    // ([`replacement_policies_as_declared`]); the attribute each record carries is the one of
    // the template it was created under. Read off the deployment's own records — the set that
    // becomes the stack's when it completes — and written onto the copy THIS walk takes down,
    // never onto the record the stack holds, so a deployment the signals reject still rolls back
    // onto a record carrying the attribute of the template still in force for it.
    if let Some(deployment) = &stack.pending_deployment {
        replacement_policies_as_declared(&mut superseded, &deployment.resources);
    }
    Some(Owed {
        stack_id: stack.stack_id.clone(),
        held: superseded
            .iter()
            .map(|resource| resource.logical_id.clone())
            .collect(),
        superseded,
    })
}

/// Whether the deployment in flight on `stack` has gone through, so what it superseded is its
/// to take down.
///
/// The operation has to be SETTLING INTO its completion: one headed anywhere else has replaced
/// nothing — a failure is rolled back onto the resource the stack still holds, and one that
/// RESTS in its failed status (`DisableRollback`) leaves that resource serving — so the
/// superseded resource stays where it is and nothing is asked of any owning service about it.
/// A failure the operation has already reached but not reported yet
/// ([`crate::state::StoredStack::hold_failed_deployment`]) is one of those, and so is an
/// operation still held at a wait of its own: the replacement is not in force until the
/// signals it waits for have arrived, nor until the service that owns the new physical
/// resource reports it there and every resource the deployment WITHHELD has been acted on
/// ([`super::deferred`]) — a resource still outstanding is one whose own old half is yet to be
/// taken down, which has to happen before what that half depends on
/// ([`super::reconcile`] holds those halves back for exactly this phase).
fn cleanup_is_due(stack: &super::super::StoredStack) -> bool {
    stack.held_failure.is_none()
        && !stack.waiting_for_signals()
        && !stack.waiting_for_stabilisation()
        && stack
            .pending
            .as_ref()
            .is_some_and(|pending| pending.status == super::super::status::UPDATE_COMPLETE)
}

impl super::super::StoredStack {
    /// Whether the deployment in flight on this stack still holds a physical resource it
    /// SUPERSEDED — which is what [`Self::settle`] will not complete an operation over.
    ///
    /// An update is not finished while the resource it replaced is still there: the pass that
    /// takes it down is [`settle_due_replacement_cleanups`], which only a handler can run, so
    /// the clock owes nothing until it has.
    pub fn owes_a_replacement_cleanup(&self) -> bool {
        !self.superseded.is_empty() && cleanup_is_due(self)
    }
}
