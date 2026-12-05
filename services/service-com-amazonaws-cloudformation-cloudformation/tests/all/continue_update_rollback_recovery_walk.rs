// SPDX-License-Identifier: CC0-1.0

//! The documented recovery `ContinueUpdateRollback` drives, walked end to end over a stack
//! whose only resource is provisioned by a PROVIDER, and how the call is refused at every
//! stage of that walk it is not valid from.
//!
//! RULE under test, in two halves:
//!
//! 1. **The recovery CONVERGES. A failed update whose rollback the resource's provider also
//!    refuses leaves the stack in the TERMINAL `UPDATE_ROLLBACK_FAILED`; from there
//!    `ContinueUpdateRollback` is served (HTTP 200), asks that provider for the previous
//!    declaration again, and the answer that carries the revert out takes the stack to the
//!    terminal `UPDATE_ROLLBACK_COMPLETE` — "continues rolling back a stack from
//!    UPDATE_ROLLBACK_FAILED to UPDATE_ROLLBACK_COMPLETE state". No stage of the walk is left
//!    in flight.**
//! 2. **A wrong-state refusal of that call, where the stack has no rollback outstanding at
//!    all, is ONE invariant sentence. The control plane's own gate for the internal operation
//!    this one is dispatched as refuses it with HTTP 400 and a `Sender`/`ValidationError`
//!    fault whose message carries no part of the stack and no status, so the sentence is the
//!    same whichever such status the stack is in, and the refused call leaves the stack's own
//!    `StackStatus` untouched. A stack that no longer exists is not a status refusal: it
//!    answers this operation's own does-not-exist sentence, which names the stack the request
//!    spelled.**
//!
//! The OTHER gate is deliberately worded differently and is not this suite's subject: a stack
//! whose failed update is still awaiting its rollback reaches this operation's own precondition
//! instead, which quotes the invoked operation and that status back to the caller. The sibling
//! suite `continue_update_rollback_status_gate.rs` is where that second sentence and the whole
//! `StackStatus` enum are pinned; the stages below are outside the recovery statuses, so what
//! they must answer is the invariant sentence above.
//!
//! Both sentences are spelled out here rather than imported from the crate, because the
//! sentences ARE the requirement: a reworded message, one naming the invoked operation, or one
//! that interpolates the status the stack happens to be in must fail this suite.
//!
//! The sibling suite seeds every `StackStatus` the model declares; the stages here are the
//! statuses a client really reaches by driving the recovery — the stack a create completed, the
//! one a refused rollback parked, the one a completed resumption left, and the stack a deletion
//! took away — so each refusal is asserted against a status this service itself put the stack
//! in.
//!
//! Every wait is a poll for the CONDITION — a provider request the emulator published, a
//! status the clock owes — under a generous deadline; nothing sleeps for a span and nothing
//! asserts on elapsed time.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::provisioning::custom_resource::ProviderRequest;
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::custom_resource_providers::{awaited_request, emulator, put_response, template};
use crate::harness::{call, create_stack, member, settled_stack_status, xml_text, REGION};

/// The one walk this suite drives, named on every assertion beside the STAGE of the walk the
/// assertion is about.
const CASE: &str = "a provider-backed stack driven through the whole recovery";

/// The sentence CloudFormation answers when the continuation arrives at a stack whose status a
/// rollback cannot be continued from: entirely fixed text, with no part of the request and no
/// part of the stack's own state in it.
const CANNOT_CONTINUE: &str = "RollbackUpdatedStack cannot be called from current stack status";

/// The sentence this operation answers for a stack it cannot resolve at all — its own template
/// for that class, whose only variable part is the name the request spelled.
fn does_not_exist(stack_name: &str) -> String {
    format!("Stack: {stack_name} does not exist")
}

/// The stack the walk deploys, and the logical id of the custom resource its template declares
/// — the one [`crate::custom_resource_providers::template`] names.
const STACK: &str = "continue-recovery-walk";
const THING: &str = "Thing";

/// The `PhysicalResourceId` the provider mints on the create and carries back on every later
/// answer, so no answer of this walk is read as a replacement.
const MINTED: &str = "recovery-walk-instance";

/// The `Reason` the provider states for the update it refuses, and for the revert it refuses.
const REFUSED_THE_CHANGE: &str = "the provider refused the change";
const REFUSED_TO_PUT_IT_BACK: &str = "the provider refused to put it back";

/// How long a condition is polled for before the walk calls the stack stuck, and how often it
/// is looked at. The deadline is far longer than any span this service gives a transition, so a
/// loaded host cannot fail the walk; what is asserted is the condition, never the time it took.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);

/// The next provider request the stack is holding about [`THING`] that this walk has not
/// answered yet: the stack's id and the request itself.
///
/// Polled for, because a stack operation publishes its request out of band — and keyed on the
/// request ids already seen, so the request a later stage publishes is never mistaken for the
/// one before it.
async fn next_request(
    engine: &Arc<engine::InMemoryEngine>,
    stage: &str,
    seen: &[String],
) -> (String, ProviderRequest) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Some((stack_id, request, _)) = awaited_request(engine, STACK, THING)
            .filter(|(_, request, _)| !seen.contains(&request.request_id))
        {
            return (stack_id, request);
        }
        assert!(
            Instant::now() < deadline,
            "case {CASE:?}: at {stage:?} no provider request arrived for {THING} of {STACK:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Answer one provider request the way a provider does — the plain, unsigned `PUT` to the
/// `ResponseURL` that request published — with `outcome` and the id the provider minted.
async fn answer(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    stage: &str,
    awaited: &(String, ProviderRequest),
    outcome: &str,
    reason: Option<&str>,
) {
    let (stack_id, request) = awaited;
    let mut document = json!({ "Status": outcome, "PhysicalResourceId": MINTED });
    if let Some(reason) = reason {
        document["Reason"] = Value::String(reason.to_string());
    }
    let (code, body) = put_response(
        router,
        engine,
        stack_id,
        THING,
        &request.request_id,
        &document,
    )
    .await;
    assert!(
        (200..300).contains(&code),
        "case {CASE:?}: at {stage:?} expected the provider's answer to be accepted, got {code} \
         {body}"
    );
}

/// The `RequestType` one awaited request was sent under, and the `Marker` property it carried —
/// which says WHICH declaration it asked for: the revision the update submitted, or the one the
/// rollback puts back.
fn asked_for(awaited: &(String, ProviderRequest)) -> (&str, Option<&str>) {
    let request = &awaited.1;
    (
        request.request_type.as_str(),
        request.properties.get("Marker").and_then(Value::as_str),
    )
}

/// The `StackStatus` this service reports for the stack right now, without waiting for anything.
async fn reported_status(router: &MultiServiceRouter) -> String {
    let (code, body) = call(router, "DescribeStacks", &[member("StackName", STACK)]).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: expected DescribeStacks to answer for {STACK:?}, got {code} {body}"
    );
    xml_text(&body, "StackStatus").unwrap_or_default()
}

/// Call `ContinueUpdateRollback` and assert it was refused as a `ValidationError` carrying
/// `expected`, answering the sentence it really carried.
async fn refused_continuation(
    router: &MultiServiceRouter,
    stage: &str,
    expected: &str,
) -> String {
    let (code, body) = call(
        router,
        "ContinueUpdateRollback",
        &[member("StackName", STACK)],
    )
    .await;
    assert_eq!(
        code, 400,
        "case {CASE:?}: at {stage:?} expected HTTP 400, got {code} {body}"
    );
    assert_eq!(
        xml_text(&body, "Type").as_deref(),
        Some("Sender"),
        "case {CASE:?}: at {stage:?} expected a Sender fault, got {body}"
    );
    assert_eq!(
        xml_text(&body, "Code").as_deref(),
        Some("ValidationError"),
        "case {CASE:?}: at {stage:?} expected a ValidationError, got {body}"
    );
    let message = xml_text(&body, "Message").unwrap_or_default();
    assert_eq!(
        message, expected,
        "case {CASE:?}: at {stage:?} expected the refusal to read {expected:?}, got {message:?}"
    );
    message
}

#[tokio::test]
async fn the_recovery_walk_converges_and_every_wrong_state_refusal_is_the_same_sentence() {
    let (router, engine) = emulator(CASE).await;
    let mut seen: Vec<String> = Vec::new();
    // The wrong-state sentences this walk collects. AWS's is invariant, so whatever status the
    // stack was in when it refused the call, this set must hold exactly one sentence.
    let mut wrong_state: BTreeSet<String> = BTreeSet::new();

    // The stack is created and its resource answered, so the update below has a declaration in
    // force to change and a provider that can refuse putting it back.
    let (code, created) =
        create_stack(&router, STACK, &template("Custom::Phase", "v1", &[]), &[]).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: expected CreateStack to be accepted, got {code} {created}"
    );
    let stack_id = xml_text(&created, "StackId").unwrap_or_else(|| {
        panic!("case {CASE:?}: expected CreateStack to report a StackId, got {created}")
    });
    let awaited = next_request(&engine, "the create", &seen).await;
    assert_eq!(
        asked_for(&awaited).0,
        "Create",
        "case {CASE:?}: expected the create's own request, got {awaited:?}"
    );
    seen.push(awaited.1.request_id.clone());
    answer(&router, &engine, "the create", &awaited, "SUCCESS", None).await;
    let settled = settled_stack_status(CASE, &router, REGION, STACK).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {CASE:?}: expected the answered create to complete, got {settled:?}"
    );

    // Stage 1: there is nothing to continue on a stack whose create completed, so the call is
    // refused — and the refusal leaves that stack exactly where it was.
    wrong_state.insert(
        refused_continuation(&router, status::CREATE_COMPLETE, CANNOT_CONTINUE).await,
    );
    let after = reported_status(&router).await;
    assert_eq!(
        after,
        status::CREATE_COMPLETE,
        "case {CASE:?}: expected the refused call to leave the stack where it was, got {after:?}"
    );

    // The update changes the resource, its provider refuses the change, and the rollback that
    // failure owes asks the provider for the previous declaration — which it refuses too.
    let (code, updated) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", STACK),
            member("TemplateBody", &template("Custom::Phase", "v2", &[])),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: expected UpdateStack to be accepted, got {code} {updated}"
    );
    let awaited = next_request(&engine, "the update", &seen).await;
    assert_eq!(
        asked_for(&awaited),
        ("Update", Some("v2")),
        "case {CASE:?}: expected the update to ask the provider for the new declaration, got \
         {awaited:?}"
    );
    seen.push(awaited.1.request_id.clone());
    answer(
        &router,
        &engine,
        "the update",
        &awaited,
        "FAILED",
        Some(REFUSED_THE_CHANGE),
    )
    .await;
    let awaited = next_request(&engine, "the rollback", &seen).await;
    assert_eq!(
        asked_for(&awaited),
        ("Update", Some("v1")),
        "case {CASE:?}: expected the rollback to ask the provider for the previous declaration, \
         got {awaited:?}"
    );
    seen.push(awaited.1.request_id.clone());
    answer(
        &router,
        &engine,
        "the rollback",
        &awaited,
        "FAILED",
        Some(REFUSED_TO_PUT_IT_BACK),
    )
    .await;

    // The rollback could not be carried out, and that is a TERMINAL state: the stack rests in
    // the one status a rollback is continued from rather than staying in flight.
    let settled = settled_stack_status(CASE, &router, REGION, STACK).await;
    assert_eq!(
        settled,
        status::UPDATE_ROLLBACK_FAILED,
        "case {CASE:?}: expected the refused rollback to rest in {}, got {settled:?}",
        status::UPDATE_ROLLBACK_FAILED
    );

    // Stage 2: from THAT status the call is served, and the resumption asks the provider for
    // the previous declaration once more.
    let (code, resumed) = call(
        &router,
        "ContinueUpdateRollback",
        &[member("StackName", STACK)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: expected ContinueUpdateRollback to be served from {}, got {code} \
         {resumed}",
        status::UPDATE_ROLLBACK_FAILED
    );
    let awaited = next_request(&engine, "the resumption", &seen).await;
    assert_eq!(
        asked_for(&awaited),
        ("Update", Some("v1")),
        "case {CASE:?}: expected the resumption to ask the provider for the previous \
         declaration, got {awaited:?}"
    );
    seen.push(awaited.1.request_id.clone());
    answer(&router, &engine, "the resumption", &awaited, "SUCCESS", None).await;

    // ...and the answered resumption CONVERGES on the status the operation documents as its
    // destination.
    let settled = settled_stack_status(CASE, &router, REGION, STACK).await;
    assert_eq!(
        settled,
        status::UPDATE_ROLLBACK_COMPLETE,
        "case {CASE:?}: expected the answered resumption to reach {}, got {settled:?}",
        status::UPDATE_ROLLBACK_COMPLETE
    );

    // Stage 3: the completed resumption leaves nothing to continue either, so the same sentence
    // refuses the next call — from a different status, with the stack again untouched.
    wrong_state.insert(
        refused_continuation(&router, status::UPDATE_ROLLBACK_COMPLETE, CANNOT_CONTINUE).await,
    );
    let after = reported_status(&router).await;
    assert_eq!(
        after,
        status::UPDATE_ROLLBACK_COMPLETE,
        "case {CASE:?}: expected the refused call to leave the stack where it was, got {after:?}"
    );

    // The two refusals came from two different statuses, and AWS's sentence has no variable
    // part — so exactly one sentence was answered, and it names neither the stack nor a status.
    assert_eq!(
        wrong_state.iter().cloned().collect::<Vec<String>>(),
        vec![CANNOT_CONTINUE.to_string()],
        "case {CASE:?}: expected one invariant sentence whatever the status, got {wrong_state:?}"
    );
    // ...and the sentence the service ANSWERED carries no part of the stack it refused and no
    // status: not the name the request spelled, not the id this run minted, and neither of the
    // statuses the two refusals were made from.
    for answered in &wrong_state {
        for leaked in [
            STACK,
            stack_id.as_str(),
            status::CREATE_COMPLETE,
            status::UPDATE_ROLLBACK_COMPLETE,
        ] {
            assert!(
                !answered.contains(leaked),
                "case {CASE:?}: expected the refusal to carry no part of the stack or its \
                 status, got {leaked:?} in {answered:?}"
            );
        }
    }

    // Stage 4: a stack that no longer exists is a different refusal — the one that names the
    // stack the request spelled.
    let (code, deleted) = call(&router, "DeleteStack", &[member("StackName", STACK)]).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: expected DeleteStack to be accepted, got {code} {deleted}"
    );
    let awaited = next_request(&engine, "the deletion", &seen).await;
    assert_eq!(
        asked_for(&awaited).0,
        "Delete",
        "case {CASE:?}: expected the deletion to ask the provider to delete the resource, got \
         {awaited:?}"
    );
    seen.push(awaited.1.request_id.clone());
    answer(&router, &engine, "the deletion", &awaited, "SUCCESS", None).await;
    // Read by stack ID, which stays addressable once a deletion has completed.
    let settled = settled_stack_status(CASE, &router, REGION, &stack_id).await;
    assert_eq!(
        settled,
        status::DELETE_COMPLETE,
        "case {CASE:?}: expected the answered deletion to complete, got {settled:?}"
    );
    refused_continuation(&router, status::DELETE_COMPLETE, &does_not_exist(STACK)).await;
}
