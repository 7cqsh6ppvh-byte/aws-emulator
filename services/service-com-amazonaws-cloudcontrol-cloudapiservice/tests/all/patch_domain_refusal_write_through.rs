// SPDX-License-Identifier: CC0-1.0

//! What a REFUSED patch reports and what the OWNING service holds after it.
//!
//! The rule every case here holds the service to: **a resource operation whose resource model
//! would leave a property outside the DOMAIN the resource type's schema publishes for it — the
//! range of a count, the two values of a flag, the set of a choice — is invalid input from the
//! user: the request terminates `FAILED` with `ProgressEvent.ErrorCode` `InvalidRequest`, "the
//! resource handler has returned that invalid input from the user has generated a generic
//! exception" (`smithy_query(query="doc",shape="InvalidRequestException")`), and the resource
//! the request addressed is left exactly as the service that owns it held it. The code is
//! decided by the MODEL the operation would leave, not by the shape of the document that
//! carried the value, and not by which side of the handler spotted it.** The other catch-all
//! code of the model's own `HandlerErrorCode` enum, `GeneralServiceException`, is for "the
//! downstream service generated an error that doesn't map to any other handler error code"
//! (`smithy_query(query="doc",shape="GeneralServiceException")`) — a refusal the one value does
//! not settle — so a client reading `ErrorCode` is told to repair its request rather than to
//! retry a request that can never succeed.
//!
//! Two services have to agree for that to hold, and this suite is where the second one is read:
//! Cloud Control API accepts, judges and fails the `UpdateResource`, while the live queue it
//! addressed is read back through Amazon SQS's OWN API, so a refusal reported as repairable
//! cannot have changed the resource on the way to it.
//!
//! The rows differ along what the rule generalises over: which property carries the value,
//! which KIND of domain it leaves (a numeric range, a flag's two values, a documented value
//! set), which END of a range it falls past and how far past it, which RFC 6902 operation the
//! patch document carries the value in (`replace`, `add`, and `copy`, where the offending value
//! is in the model the patch LEAVES rather than anywhere in the document), which kind of queue
//! the resource is, and whether the queue carried the property from its own create or from the
//! documented default. The control is each published bound itself, patched in through the same
//! path and read back from the owning service.
//!
//! Catalog source: the `Attributes` documentation of `SetQueueAttributes`
//! (`smithy_query(query="doc",shape="SetQueueAttributesRequest",member="Attributes",
//! model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`),
//! which is what the `AWS::SQS::Queue` schema publishes with each of its attribute properties —
//! `VisibilityTimeout` "An integer from 0 to 43,200 (12 hours). Default: 30",
//! `MessageRetentionPeriod` "from 60 (1 minute) to 1,209,600 (14 days). Default: 345,600 (4
//! days)", `DelaySeconds` "An integer from 0 to 900 (15 minutes). Default: 0",
//! `MaximumMessageSize` "An integer from 1,024 bytes (1 KiB) up to 1,048,576 bytes (1 MiB)",
//! `ReceiveMessageWaitTimeSeconds` "An integer from 0 to 20 (seconds). Default: 0",
//! `SqsManagedSseEnabled` the flag of SQS-owned encryption, and `DeduplicationScope` "Valid
//! values are messageGroup and queue".
//!
//! `property_value_domain_refusals` holds the same classification on the CREATE path, over the
//! whole table of properties, reading the refused model back through this service; what only
//! this suite asserts is the patch's own dimension — the operation that carried the value and
//! the model it leaves — together with what the owning service still holds afterwards.

use serde_json::{json, Value};

use super::emulator::{progress, text, Emulator, STATUS_FAILED, STATUS_SUCCESS};
use super::sqs_queue_read_through::{native_attribute, QUEUE};

/// The handler code for invalid input from the user, which is what a value outside a published
/// domain is whichever side of the handler spots it.
const MODEL_FAULT: &str = "InvalidRequest";

/// The sentence the owning service words a refused parameter value in: its fixed text around the
/// one parameter at fault, naming nothing else, because what a parameter accepts is published
/// with the parameter rather than restated per call.
fn invalid_value(property: &str) -> String {
    format!("Invalid value for the parameter {property}.")
}

/// One case: a queue to create, a patch to refuse on it, and what the owning service must report
/// for the property at fault both before and after that refusal.
struct Row {
    /// What this row varies, named in every assertion of it.
    case: &'static str,
    /// The `DesiredState` the queue is created with.
    desired: Value,
    /// The patch document the update carries.
    patch: Value,
    /// The property whose value the patch would take outside its published domain — the one the
    /// refusal has to name.
    property: &'static str,
    /// What the owning service reports for that property while the queue stands: the value this
    /// row's create asked for, or the documented default where it asked for none.
    held: &'static str,
}

/// The rows: see this suite's header for what they differ along.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a count replaced one past the largest value of its range",
            desired: json!({ "QueueName": "patch-domain-just-past", "VisibilityTimeout": 42 }),
            patch: json!([{ "op": "replace", "path": "/VisibilityTimeout", "value": 43_201 }]),
            property: "VisibilityTimeout",
            held: "42",
        },
        Row {
            case: "a count replaced far past the largest value of its range",
            desired: json!({ "QueueName": "patch-domain-far-past", "VisibilityTimeout": 77 }),
            patch: json!([{ "op": "replace", "path": "/VisibilityTimeout", "value": 1_000_000 }]),
            property: "VisibilityTimeout",
            held: "77",
        },
        Row {
            case: "a count replaced one below the smallest value of its range",
            desired: json!({
                "QueueName": "patch-domain-below",
                "MessageRetentionPeriod": 600,
            }),
            patch: json!([{ "op": "replace", "path": "/MessageRetentionPeriod", "value": 59 }]),
            property: "MessageRetentionPeriod",
            held: "600",
        },
        Row {
            case: "a count the queue carries by default, added past the largest value",
            desired: json!({ "QueueName": "patch-domain-added" }),
            patch: json!([{ "op": "add", "path": "/DelaySeconds", "value": 901 }]),
            property: "DelaySeconds",
            held: "0",
        },
        Row {
            case: "a count copied from a property whose value its own range does not admit",
            desired: json!({ "QueueName": "patch-domain-copied" }),
            patch: json!([{
                "op": "copy",
                "from": "/MessageRetentionPeriod",
                "path": "/VisibilityTimeout",
            }]),
            property: "VisibilityTimeout",
            // The queue carries the documented default of each, so the copy lands 345,600 in a
            // property whose range stops at 43,200 while the one it read stays valid.
            held: "30",
        },
        Row {
            case: "a flag replaced with neither of its two values",
            desired: json!({ "QueueName": "patch-domain-flag" }),
            patch: json!([{
                "op": "replace",
                "path": "/SqsManagedSseEnabled",
                "value": "maybe",
            }]),
            property: "SqsManagedSseEnabled",
            held: "true",
        },
        Row {
            case: "a FIFO queue's choice replaced with a value outside its published set",
            desired: json!({
                "QueueName": "patch-domain-scope.fifo",
                "FifoQueue": true,
                "DeduplicationScope": "queue",
            }),
            patch: json!([{
                "op": "replace",
                "path": "/DeduplicationScope",
                "value": "everywhere",
            }]),
            property: "DeduplicationScope",
            held: "queue",
        },
    ]
}

/// Create one queue per `(case, desired state)` pair and answer the primary identifier each was
/// provisioned under — the server-resolved one, never a value a case chose.
///
/// Started together, then waited for: the creates are of resources of their own, so one span
/// covers them all however many there are.
async fn provision_each(emulator: &Emulator, requested: &[(&str, Value)]) -> Vec<String> {
    let mut accepted = Vec::with_capacity(requested.len());
    for (case, desired) in requested {
        let (status, body) = emulator.create(QUEUE, desired, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create to be accepted, got {status} with body {body:?}"
        );
        accepted.push(text(&progress(&body), "RequestToken"));
    }
    let mut identifiers = Vec::with_capacity(requested.len());
    for ((case, _), token) in requested.iter().zip(&accepted) {
        let settled = emulator.terminal(token).await;
        assert_eq!(
            text(&settled, "OperationStatus"),
            STATUS_SUCCESS,
            "case {case:?}: expected the queue to be provisioned, got {settled:?}"
        );
        identifiers.push(text(&settled, "Identifier"));
    }
    identifiers
}

/// Start the update each row asks for, answering the `RequestToken` each was accepted under.
///
/// One patch per resource, so the patches are independent and one span covers every row; a
/// second patch of the SAME resource would be a different rule's case.
async fn patch_each(emulator: &Emulator, rows: &[Row], identifiers: &[String]) -> Vec<String> {
    let mut accepted = Vec::with_capacity(rows.len());
    for (row, identifier) in rows.iter().zip(identifiers) {
        let (status, body) = emulator.update(QUEUE, identifier, &row.patch, None).await;
        assert_eq!(
            status, 200,
            "case {:?}: the type's schema publishes no row this front door judges, so the patch \
             must be accepted, got {status} with body {body:?}",
            row.case
        );
        accepted.push(text(&progress(&body), "RequestToken"));
    }
    accepted
}

#[tokio::test]
async fn a_patch_whose_model_leaves_a_published_domain_fails_as_invalid_input() {
    let emulator = Emulator::with_sqs();
    let rows = rows();
    let requested: Vec<(&str, Value)> = rows
        .iter()
        .map(|row| (row.case, row.desired.clone()))
        .collect();
    let identifiers = provision_each(&emulator, &requested).await;

    // What each store holds before the patch — asserted here too, so the "unchanged" claim
    // below is about a value that really was there.
    let mut before = Vec::with_capacity(rows.len());
    for (row, identifier) in rows.iter().zip(&identifiers) {
        let reported = native_attribute(&emulator, identifier, row.property).await;
        assert_eq!(
            reported.as_deref(),
            Some(row.held),
            "case {:?}: expected Amazon SQS to report {:?} for {:?} before the patch, got \
             {reported:?}",
            row.case,
            row.held,
            row.property
        );
        before.push(emulator.properties(QUEUE, identifier).await);
    }

    let accepted = patch_each(&emulator, &rows, &identifiers).await;

    for (((row, identifier), token), before) in
        rows.iter().zip(&identifiers).zip(&accepted).zip(&before)
    {
        let settled = emulator.terminal(token).await;
        assert_eq!(
            (
                text(&settled, "OperationStatus"),
                text(&settled, "ErrorCode"),
                text(&settled, "StatusMessage"),
            ),
            (
                STATUS_FAILED.to_string(),
                MODEL_FAULT.to_string(),
                invalid_value(row.property),
            ),
            "case {:?}: expected the request to fail with the {MODEL_FAULT} handler code naming \
             {:?}, got {settled:?}",
            row.case,
            row.property
        );
        // The refusal reached the caller without touching the live resource: the service that
        // OWNS the queue still reports the value it held before the patch.
        let after = native_attribute(&emulator, identifier, row.property).await;
        assert_eq!(
            after.as_deref(),
            Some(row.held),
            "case {:?}: a refused patch must leave {:?} at {:?} in Amazon SQS, got {after:?}",
            row.case,
            row.property,
            row.held
        );
        // And this service reads that same resource, so the whole model is as it was: nothing of
        // a patch that was refused is stored, not even the operations before the offending one.
        let model = emulator.properties(QUEUE, identifier).await;
        assert_eq!(
            &model, before,
            "case {:?}: a refused patch must leave the resource model as it was, got {model:?}",
            row.case
        );
    }
}

/// One control: the published bound a patch sets a property to, and the queue to set it on.
///
/// Catalog source: this suite's header — each bound is the one that property's own entry in the
/// `Attributes` documentation publishes.
struct Bound {
    /// What this row varies, named in every assertion of it.
    case: &'static str,
    /// The queue this bound is patched into.
    name: &'static str,
    /// The property whose range the bound belongs to.
    property: &'static str,
    /// The bound itself.
    value: i64,
}

/// Both ends of the range of the property most of this suite's refusals are about, and one end of
/// every other range the type publishes: a value ON a bound is INSIDE the domain, so the path
/// that refuses the row past it has to apply this one.
fn bounds() -> Vec<Bound> {
    vec![
        Bound {
            case: "the smallest value of VisibilityTimeout",
            name: "patch-bound-visibility-min",
            property: "VisibilityTimeout",
            value: 0,
        },
        Bound {
            case: "the largest value of VisibilityTimeout",
            name: "patch-bound-visibility-max",
            property: "VisibilityTimeout",
            value: 43_200,
        },
        Bound {
            case: "the largest value of DelaySeconds",
            name: "patch-bound-delay-max",
            property: "DelaySeconds",
            value: 900,
        },
        Bound {
            case: "the smallest value of MessageRetentionPeriod",
            name: "patch-bound-retention-min",
            property: "MessageRetentionPeriod",
            value: 60,
        },
        Bound {
            case: "the largest value of ReceiveMessageWaitTimeSeconds",
            name: "patch-bound-wait-max",
            property: "ReceiveMessageWaitTimeSeconds",
            value: 20,
        },
        Bound {
            case: "the smallest value of MaximumMessageSize",
            name: "patch-bound-size-min",
            property: "MaximumMessageSize",
            value: 1_024,
        },
    ]
}

#[tokio::test]
async fn a_patch_to_a_published_bound_is_applied_and_reaches_the_owning_service() {
    let emulator = Emulator::with_sqs();
    let bounds = bounds();
    let requested: Vec<(&str, Value)> = bounds
        .iter()
        .map(|bound| (bound.case, json!({ "QueueName": bound.name })))
        .collect();
    let identifiers = provision_each(&emulator, &requested).await;
    let rows: Vec<Row> = bounds
        .iter()
        .map(|bound| Row {
            case: bound.case,
            desired: json!({ "QueueName": bound.name }),
            patch: json!([{
                "op": "replace",
                "path": format!("/{}", bound.property),
                "value": bound.value,
            }]),
            property: bound.property,
            held: "",
        })
        .collect();

    let accepted = patch_each(&emulator, &rows, &identifiers).await;

    for ((bound, identifier), token) in bounds.iter().zip(&identifiers).zip(&accepted) {
        let settled = emulator.terminal(token).await;
        assert_eq!(
            text(&settled, "OperationStatus"),
            STATUS_SUCCESS,
            "case {:?}: a value on a published bound is inside the domain, so the patch must be \
             applied, got {settled:?}",
            bound.case
        );
        // The write reached the service that owns the queue, which is where a client of that
        // service's own API reads it.
        let reported = native_attribute(&emulator, identifier, bound.property).await;
        assert_eq!(
            reported.as_deref(),
            Some(bound.value.to_string().as_str()),
            "case {:?}: expected Amazon SQS to report {} for {:?}, got {reported:?}",
            bound.case,
            bound.value,
            bound.property
        );
        let model = emulator.properties(QUEUE, identifier).await;
        assert_eq!(
            model[bound.property],
            json!(bound.value),
            "case {:?}: expected the model to carry {} for {:?}, got {model:?}",
            bound.case,
            bound.value,
            bound.property
        );
    }
}
