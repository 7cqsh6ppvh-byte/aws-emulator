// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `DeleteWebFunctionEndpoint`: the delete of ONE endpoint of a
//! web function.
//!
//! RULE: the delete states an END STATE — the named endpoint of the named function is
//! not to exist — so it removes that endpoint from the one endpoint slice every reader
//! and every rule of this service reads (the reader reports it absent, its published
//! address stops being served, the listener it held is released, its name is free
//! again and the revision it was serving becomes deletable), it leaves everything else
//! in the store exactly as it was, and an endpoint the function does not carry already
//! satisfies the request, so the call settles as the modelled success (HTTP 204, an
//! empty body, no error shape) however many times it is repeated. A request addressed
//! THROUGH a function this store does not hold reports that FUNCTION absent, because
//! it cannot reach what it was asked to act on, and an identifier past the documented
//! length rule for the name form is a malformed parameter rather than a resource the
//! store happens not to hold.
//!
//! Every assertion goes over the wire through the same [`Emulator`] harness the
//! `web_function_lifecycle` suite uses: a request is built, dispatched through the
//! production router, and only the HTTP status, the `x-amzn-errortype` header and the
//! JSON body are inspected — except the two checks about what the delete RELEASED,
//! which read the data plane's own decision and the listener handles the store holds,
//! neither of which the control plane reports.
//!
//! The tests are tables: the rows differ along WHICH endpoint of a function is named,
//! which FORM named each resource (the name or the ARN), how a named endpoint misses,
//! how many times the call is repeated, and where an identifier sits relative to the
//! documented length bound.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use service_com_amazonaws_lambdaweb_lambdaweb::state::endpoint_plane::serve_request;
use service_com_amazonaws_lambdaweb_lambdaweb::state::service_state;

use crate::web_function_lifecycle::{expected_arn, percent_encoded, Emulator, Reply};

use super::{
    create_endpoint, create_revision, function_with_a_revision, member, poll_until_active, REGION,
};

/// The longest `endpointName` the member's documentation admits in the NAME form: "The
/// name is limited to 64 characters in length." (source: `smithy_query(query="doc",
/// shape="DeleteWebFunctionEndpointRequest", member="endpointName")`). Written out
/// here rather than taken from the service's constant, so the test pins the bound.
const ENDPOINT_NAME_MAX_CHARS: usize = 64;

/// The same bound, worded identically by the `functionName` an endpoint call is
/// addressed through.
const FUNCTION_NAME_MAX_CHARS: usize = 64;

/// `DELETE /2025-03-07/web-functions/{functionName}/endpoints/{endpointName}` —
/// `DeleteWebFunctionEndpoint` (model: `smithy_query(query="operation",
/// operation="DeleteWebFunctionEndpoint")`). Each identifier travels as ONE
/// percent-encoded URI segment, which is what an SDK does with an ARN it puts in a
/// path label.
async fn delete_endpoint(emulator: &Emulator, function: &str, endpoint: &str) -> Reply {
    emulator
        .send(
            "DELETE",
            &format!(
                "/web-functions/{}/endpoints/{}",
                percent_encoded(function),
                percent_encoded(endpoint)
            ),
            REGION,
            None,
        )
        .await
}

/// `GET /2025-03-07/web-functions/{functionName}/endpoints/{endpointName}`, addressing
/// both resources the way the delete above does.
async fn read_endpoint(emulator: &Emulator, function: &str, endpoint: &str) -> Reply {
    emulator
        .send(
            "GET",
            &format!(
                "/web-functions/{}/endpoints/{}",
                percent_encoded(function),
                percent_encoded(endpoint)
            ),
            REGION,
            None,
        )
        .await
}

/// `GET /2025-03-07/web-functions/{functionName}`.
async fn read_function(emulator: &Emulator, function: &str) -> Reply {
    emulator
        .send(
            "GET",
            &format!("/web-functions/{}", percent_encoded(function)),
            REGION,
            None,
        )
        .await
}

/// `DELETE /2025-03-07/web-functions/{functionName}`.
async fn delete_function(emulator: &Emulator, function: &str) -> Reply {
    emulator
        .send(
            "DELETE",
            &format!("/web-functions/{}", percent_encoded(function)),
            REGION,
            None,
        )
        .await
}

/// `DELETE /2025-03-07/web-functions/{functionName}/revisions/{revisionId}`.
async fn delete_revision(emulator: &Emulator, function: &str, revision_id: &str) -> Reply {
    emulator
        .send(
            "DELETE",
            &format!(
                "/web-functions/{}/revisions/{}",
                percent_encoded(function),
                percent_encoded(revision_id)
            ),
            REGION,
            None,
        )
        .await
}

/// `GET /2025-03-07/web-functions/{functionName}/revisions/{revisionId}`.
async fn read_revision(emulator: &Emulator, function: &str, revision_id: &str) -> Reply {
    emulator
        .send(
            "GET",
            &format!(
                "/web-functions/{}/revisions/{}",
                percent_encoded(function),
                percent_encoded(revision_id)
            ),
            REGION,
            None,
        )
        .await
}

/// The ARN a stored endpoint carries: `<functionArn>/endpoint/<endpointName>`, the
/// other form a request may address an endpoint by ("The endpoint name … The endpoint
/// ARN"). Written out here rather than taken from the service's helper, so the test
/// pins the form.
fn endpoint_arn(function_name: &str, endpoint_name: &str) -> String {
    format!(
        "{}/endpoint/{endpoint_name}",
        expected_arn(REGION, function_name)
    )
}

/// The request body that creates an endpoint of `auth_type` serving `revision_id` with
/// all of the traffic.
fn endpoint_config(endpoint_name: &str, auth_type: &str, revision_id: &str) -> Value {
    json!({
        "endpointName": endpoint_name,
        "endpointType": "HomeRegion",
        "authType": auth_type,
        "revisionWeights": [{ "revisionId": revision_id, "weight": 100 }],
    })
}

/// Assert `reply` is this operation's modelled success: HTTP 204, an empty body and no
/// error shape at all.
fn assert_settled(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 204,
        "case {case}: expected HTTP 204, got {} with {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.body,
        Value::Null,
        "case {case}: expected an empty body, got {:?}",
        reply.body
    );
    assert_eq!(
        reply.error(),
        "",
        "case {case}: expected no error shape, got {:?}",
        reply.error()
    );
}

/// Assert `reply` reports the endpoint `identifier` of `function_name` absent, in the
/// one sentence this service words an absent endpoint with: the fixed text around the
/// identifier the request addressed it by, verbatim, and the function's stored name.
fn assert_absent_endpoint(case: &str, identifier: &str, function_name: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 404,
        "case {case}: expected HTTP 404, got {} with {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error(),
        "ResourceNotFoundException",
        "case {case}: expected ResourceNotFoundException, got {:?}",
        reply.body
    );
    let expected =
        format!("The endpoint {identifier} doesn't exist on web function {function_name}.");
    assert_eq!(
        reply.string("message").as_deref(),
        Some(expected.as_str()),
        "case {case}: expected the message {expected:?}, got {:?}",
        reply.body
    );
}

/// Assert `reply` reports the web function `identifier` absent, in the one sentence
/// every operation of this service reports an absent function with.
fn assert_absent_function(case: &str, identifier: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 404,
        "case {case}: expected HTTP 404, got {} with {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error(),
        "ResourceNotFoundException",
        "case {case}: expected ResourceNotFoundException, got {:?}",
        reply.body
    );
    let expected = crate::absent_function_message::absent_function_message(identifier);
    assert_eq!(
        reply.string("message").as_deref(),
        Some(expected.as_str()),
        "case {case}: expected the message {expected:?}, got {:?}",
        reply.body
    );
}

/// The endpoint ARNs this service's store still holds a listener handle under: holding
/// one is what keeps that endpoint's published address answering, and releasing it is
/// what closes the port (`src/state.rs`). No operation reports them, so they are read
/// from the store the emulator serves from.
fn held_listeners(emulator: &Emulator) -> BTreeSet<String> {
    let state = service_state(&**emulator.engine()).expect("this service's store");
    let held: BTreeSet<String> = state.lock().endpoint_planes.keys().cloned().collect();
    held
}

/// The status the endpoint's own published data plane answers an unauthenticated GET
/// with — the decision the core's listener serves at the address that endpoint
/// publishes. What an endpoint that IS published answers is the web function's own
/// business, so the tests read one answer against another rather than writing a status
/// out here; `404` is the one answer that belongs to this suite, because it is what an
/// address publishing NO endpoint serves.
async fn served_status(emulator: &Emulator, function_name: &str, endpoint_name: &str) -> u16 {
    let request = ::http::Request::builder()
        .method("GET")
        .uri("/")
        .body(Vec::new())
        .expect("a well-formed request");
    let state = service_state(&**emulator.engine()).expect("this service's store");
    serve_request(&state, function_name, endpoint_name, &request)
        .await
        .status()
        .as_u16()
}

/// A stored web function with one revision and one `ApplicationManaged` endpoint per
/// name in `endpoints` — the authorization type under which the published data plane
/// refuses nothing of its own, so what it answers is about the endpoint being served
/// at all. Each endpoint is polled until it reports `Active`; the settled read of each
/// is returned beside the revision they all serve.
async fn function_with_endpoints(
    emulator: &Emulator,
    function_name: &str,
    endpoints: &[&str],
) -> (String, Vec<Value>) {
    let revision_id = function_with_a_revision(emulator, function_name).await;
    let mut settled = Vec::new();
    for endpoint_name in endpoints {
        let created = create_endpoint(
            emulator,
            function_name,
            endpoint_config(endpoint_name, "ApplicationManaged", &revision_id),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "case {function_name}/{endpoint_name}: CreateWebFunctionEndpoint expected 202, \
             got {} with {:?}",
            created.status, created.body
        );
        settled.push(poll_until_active(emulator, function_name, endpoint_name).await);
    }
    (revision_id, settled)
}

#[tokio::test]
async fn a_delete_removes_the_endpoint_it_names_and_leaves_everything_else() {
    // RULE: the delete removes the ONE endpoint the request names from its function's
    // endpoint slice — so the reader reports that endpoint absent and the listener it
    // held is released — and touches nothing else: the function and its other
    // endpoints read back exactly as they did before, each still holding its own
    // address. The rows span which of the function's endpoints is named (its first,
    // middle and last by stored order) and which form addressed each resource.
    let emulator = Emulator::new();
    let names = ["alpha", "beta", "gamma"];

    // Each row: the case, which of the three endpoints the request names, and whether
    // the function and the endpoint are addressed by their ARNs rather than by name.
    let rows: [(&str, usize, bool); 6] = [
        ("the first endpoint, by name", 0, false),
        ("the middle endpoint, by name", 1, false),
        ("the last endpoint, by name", 2, false),
        ("the first endpoint, by ARN", 0, true),
        ("the middle endpoint, by ARN", 1, true),
        ("the last endpoint, by ARN", 2, true),
    ];

    for (row, &(case, index, by_arn)) in rows.iter().enumerate() {
        let function_name = format!("endpoint-delete-{row}");
        let (_, settled) = function_with_endpoints(&emulator, &function_name, &names).await;
        let target = names[index];
        let (function_identifier, endpoint_identifier) = if by_arn {
            (
                expected_arn(REGION, &function_name),
                endpoint_arn(&function_name, target),
            )
        } else {
            (function_name.clone(), target.to_string())
        };

        assert_settled(
            case,
            &delete_endpoint(&emulator, &function_identifier, &endpoint_identifier).await,
        );

        // The named endpoint is gone for the reader, under either form of its
        // identifier.
        for identifier in [endpoint_identifier.clone(), target.to_string()] {
            let gone = read_endpoint(&emulator, &function_identifier, &identifier).await;
            assert_absent_endpoint(case, &identifier, &function_name, &gone);
        }

        // Nothing else moved: every surviving endpoint reads back exactly as it did
        // before the delete, and the function itself is still stored.
        for (other, before) in names.iter().zip(settled.iter()) {
            if *other == target {
                continue;
            }
            let after = read_endpoint(&emulator, &function_name, other).await;
            assert_eq!(
                after.status, 200,
                "case {case}: the surviving endpoint {other} expected 200, got {} with {:?}",
                after.status, after.body
            );
            assert_eq!(
                after.body, *before,
                "case {case}: the surviving endpoint {other} changed, got {:?}",
                after.body
            );
        }
        let function = read_function(&emulator, &function_name).await;
        assert_eq!(
            function.status, 200,
            "case {case}: the function is still stored, got {} with {:?}",
            function.status, function.body
        );

        // The listener the deleted endpoint's published address answered on was
        // released with the record; every surviving endpoint still holds its own.
        let held = held_listeners(&emulator);
        assert!(
            !held.contains(&endpoint_arn(&function_name, target)),
            "case {case}: the deleted endpoint's listener is released, held {held:?}"
        );
        for other in names.iter().filter(|other| **other != target) {
            assert!(
                held.contains(&endpoint_arn(&function_name, other)),
                "case {case}: the surviving endpoint {other} keeps its listener, held {held:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_delete_of_an_endpoint_that_holds_no_record_settles_as_the_modelled_success() {
    // RULE: the delete asks for the named endpoint not to exist, so a name the
    // function carries no endpoint under already satisfies the request and the call
    // settles as the operation's modelled success — HTTP 204, an empty body, no error
    // shape — rather than reporting the endpoint absent, which is what makes its
    // modelled `@idempotent` trait safe to retry on. The rows span how the named
    // endpoint misses, which form named it, and how many times the call is repeated.
    let emulator = Emulator::new();
    let function_name = "endpoint-delete-idempotence";
    let (_, settled) = function_with_endpoints(&emulator, function_name, &["held", "gone"]).await;
    let held = settled
        .first()
        .cloned()
        .expect("the held endpoint settled Active");
    assert_settled(
        "the first delete of a stored endpoint",
        &delete_endpoint(&emulator, function_name, "gone").await,
    );

    // Each row: what makes the named endpoint miss, and the name it is named by.
    let rows: [(&str, &str); 5] = [
        ("an endpoint that was never created", "never-created"),
        ("an endpoint that was already deleted", "gone"),
        ("a name that differs only in case", "Held"),
        ("a name that extends the stored one", "held-2"),
        ("a name that is a prefix of the stored one", "hel"),
    ];

    for (row, name) in rows {
        for (form, identifier) in [
            ("the name", name.to_string()),
            ("the ARN", endpoint_arn(function_name, name)),
        ] {
            let case = format!("{row}, addressed by {form} ({identifier})");
            // Repeated: the end state the call states is the same however many times
            // it is asked for.
            for repeat in 0..3 {
                assert_settled(
                    &format!("{case}, repeat {repeat}"),
                    &delete_endpoint(&emulator, function_name, &identifier).await,
                );
            }
            // The settled delete removed nothing: the endpoint that IS stored still
            // reads back unchanged.
            let after = read_endpoint(&emulator, function_name, "held").await;
            assert_eq!(
                after.body, held,
                "case {case}: the stored endpoint changed, got {:?}",
                after.body
            );
        }
    }

    // The control: the endpoint that was deleted stays deleted, and its READER still
    // reports it absent — the delete's 204 is about the end state it asks for, not
    // about the endpoint being there.
    let gone = read_endpoint(&emulator, function_name, "gone").await;
    assert_absent_endpoint("the deleted endpoint's reader", "gone", function_name, &gone);
}

#[tokio::test]
async fn a_delete_addressed_through_a_function_that_holds_no_record_reports_the_function() {
    // RULE: a call on a function's sub-resource cannot reach what it was asked to act
    // on when the function addressing it is not stored, so it reports THAT function
    // absent (the modelled `ResourceNotFoundException`, one sentence naming the
    // identifier the request used) instead of settling as the delete's idempotent
    // success. The rows span how the function misses, which form named it, and whether
    // the endpoint it names is one a stored function would carry.
    let emulator = Emulator::new();
    let stored = "endpoint-delete-stored";
    function_with_endpoints(&emulator, stored, &["ep"]).await;

    let removed = "endpoint-delete-removed";
    function_with_endpoints(&emulator, removed, &["ep"]).await;
    assert_settled(
        "the delete of the function whose endpoints go with it",
        &delete_function(&emulator, removed).await,
    );

    let rows: [(&str, &str); 3] = [
        ("a function that was never created", "never-created"),
        ("a function that was deleted", removed),
        ("a name that differs only in case", "Endpoint-Delete-Stored"),
    ];

    for (row, name) in rows {
        for (form, identifier) in [
            ("the name", name.to_string()),
            ("the ARN", expected_arn(REGION, name)),
        ] {
            for endpoint in ["ep", "never-created-endpoint"] {
                let case =
                    format!("{row}, addressed by {form} ({identifier}), endpoint {endpoint}");
                let reply = delete_endpoint(&emulator, &identifier, endpoint).await;
                assert_absent_function(&case, &identifier, &reply);
            }
        }
    }

    // The control: the function that IS stored still carries its endpoint, so the rows
    // above are about the function's absence and not about every delete failing.
    let reply = read_endpoint(&emulator, stored, "ep").await;
    assert_eq!(
        reply.status, 200,
        "case the stored function's endpoint: expected 200, got {} with {:?}",
        reply.status, reply.body
    );
}

#[tokio::test]
async fn an_identifier_past_the_documented_name_bound_is_refused_as_a_malformed_parameter() {
    // RULE: an addressing member takes either form, and "the length constraint applies
    // only to the full ARN. If you specify only the <resource> name, it is limited to
    // 64 characters in length" — so a NAME longer than that bound is a malformed
    // parameter (the modelled `ValidationException`, HTTP 400) judged before the store
    // is consulted, while a value at the bound, and an ARN-form value longer than it,
    // are resolved like any other. The rows sit at each published bound and past it,
    // for both addressing members.
    let emulator = Emulator::new();
    let function_name = "endpoint-delete-bounds";
    function_with_endpoints(&emulator, function_name, &["ep"]).await;

    // A name of exactly `chars` characters, legal in every other respect (letters
    // only, so no first/last-character rule is engaged).
    let name_of = |chars: usize| "e".repeat(chars);

    // Each row: the case, the two identifiers the request carries, and the member the
    // refusal has to name — `None` for a request that is resolved instead.
    let rows: [(&str, String, String, Option<&str>); 6] = [
        (
            "an endpointName at the documented bound",
            function_name.to_string(),
            name_of(ENDPOINT_NAME_MAX_CHARS),
            None,
        ),
        (
            "an endpointName one character past it",
            function_name.to_string(),
            name_of(ENDPOINT_NAME_MAX_CHARS + 1),
            Some("endpointName"),
        ),
        (
            "an endpointName far past it",
            function_name.to_string(),
            name_of(200),
            Some("endpointName"),
        ),
        (
            "an endpointName in the ARN form, longer than the name bound",
            function_name.to_string(),
            endpoint_arn(function_name, &name_of(ENDPOINT_NAME_MAX_CHARS + 1)),
            None,
        ),
        (
            "a functionName at the documented bound",
            name_of(FUNCTION_NAME_MAX_CHARS),
            "ep".to_string(),
            None,
        ),
        (
            "a functionName one character past it",
            name_of(FUNCTION_NAME_MAX_CHARS + 1),
            "ep".to_string(),
            Some("functionName"),
        ),
    ];

    for (case, function, endpoint, refused_member) in rows {
        let reply = delete_endpoint(&emulator, &function, &endpoint).await;
        match refused_member {
            Some(member_name) => {
                assert_eq!(
                    reply.status, 400,
                    "case {case}: expected HTTP 400, got {} with {:?}",
                    reply.status, reply.body
                );
                assert_eq!(
                    reply.error(),
                    "ValidationException",
                    "case {case}: expected ValidationException, got {:?}",
                    reply.body
                );
                let bound = if member_name == "endpointName" {
                    ENDPOINT_NAME_MAX_CHARS
                } else {
                    FUNCTION_NAME_MAX_CHARS
                };
                let expected =
                    format!("Member must have length less than or equal to {bound}: {member_name}");
                assert_eq!(
                    reply.string("message").as_deref(),
                    Some(expected.as_str()),
                    "case {case}: expected the message {expected:?}, got {:?}",
                    reply.body
                );
            }
            None if function == function_name => {
                // A value within the rule names no stored endpoint of a stored
                // function, so the delete settles as its idempotent success.
                assert_settled(case, &reply);
            }
            None => {
                // A legal `functionName` naming no stored function reports that
                // function, the way every call on a sub-resource does.
                assert_absent_function(case, &function, &reply);
            }
        }
    }

    // The control: the endpoint that IS stored was not touched by any of the refusals.
    let reply = read_endpoint(&emulator, function_name, "ep").await;
    assert_eq!(
        reply.status, 200,
        "case the stored endpoint after the refusals: expected 200, got {} with {:?}",
        reply.status, reply.body
    );
}

#[tokio::test]
async fn a_deleted_endpoint_stops_being_served_and_frees_what_it_held() {
    // RULE: the endpoint the delete removed is gone from the one slice every rule of
    // this service reads, so each consequence of holding it goes with it: its
    // published address publishes no endpoint any more, the revision it was serving —
    // which cannot be deleted while an endpoint serves it — becomes deletable, and its
    // name is free for a create again, which stores a FRESH endpoint rather than
    // reviving the deleted one. Each step below is the before/after pair of one of
    // those consequences, and the endpoint that was NOT deleted is the control for
    // every one of them.
    let emulator = Emulator::new();
    let function_name = "endpoint-delete-released";
    let revision_a = function_with_a_revision(&emulator, function_name).await;
    let revision_b = create_revision(&emulator, function_name).await;

    // Two endpoints serving DIFFERENT revisions, so the revision rule below is about
    // the endpoint that was deleted and not about the one that stayed.
    for (endpoint_name, revision_id) in [("serving", &revision_a), ("other", &revision_b)] {
        let created = create_endpoint(
            &emulator,
            function_name,
            endpoint_config(endpoint_name, "ApplicationManaged", revision_id),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "case {endpoint_name}: CreateWebFunctionEndpoint expected 202, got {} with {:?}",
            created.status, created.body
        );
        poll_until_active(&emulator, function_name, endpoint_name).await;
    }

    // Before: both addresses publish their endpoint, whatever the web function's own
    // code answers there.
    let serving_before = served_status(&emulator, function_name, "serving").await;
    let other_before = served_status(&emulator, function_name, "other").await;
    for (endpoint_name, status) in [("serving", serving_before), ("other", other_before)] {
        assert_ne!(
            status, 404,
            "case the stored endpoint {endpoint_name}: its address publishes the endpoint, \
             got {status}"
        );
    }

    // Before: the revision it serves cannot be deleted, and its name cannot be taken
    // by a second create.
    let refused = delete_revision(&emulator, function_name, &revision_a).await;
    assert_eq!(
        refused.status, 409,
        "case the revision an endpoint serves: expected HTTP 409, got {} with {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error(),
        "ConflictException",
        "case the revision an endpoint serves: expected ConflictException, got {:?}",
        refused.body
    );
    let taken = create_endpoint(
        &emulator,
        function_name,
        endpoint_config("serving", "ApplicationManaged", &revision_a),
    )
    .await;
    assert_eq!(
        taken.status, 409,
        "case a create under a taken endpoint name: expected HTTP 409, got {} with {:?}",
        taken.status, taken.body
    );

    assert_settled(
        "the delete of the endpoint serving the revision",
        &delete_endpoint(&emulator, function_name, "serving").await,
    );

    // After: its address publishes nothing, while the endpoint that stayed is served
    // exactly as it was.
    let serving_after = served_status(&emulator, function_name, "serving").await;
    assert_eq!(
        serving_after, 404,
        "case the deleted endpoint's address: expected HTTP 404, got {serving_after}"
    );
    let other_after = served_status(&emulator, function_name, "other").await;
    assert_eq!(
        other_after, other_before,
        "case the surviving endpoint's address: it is served as before, got {other_after}"
    );

    // After: the revision the deleted endpoint served is deletable, and its reader
    // reports it gone — the conflict rule reads the endpoints the store still holds.
    assert_settled(
        "the delete of the revision no endpoint serves any more",
        &delete_revision(&emulator, function_name, &revision_a).await,
    );
    let gone = read_revision(&emulator, function_name, &revision_a).await;
    assert_eq!(
        gone.status, 404,
        "case the deleted revision's reader: expected HTTP 404, got {} with {:?}",
        gone.status, gone.body
    );

    // After: the name is free again, and the create under it stores a FRESH record —
    // reported in the state a new endpoint starts in, with its OWN configuration, and
    // holding a listener of its own.
    let recreated = create_endpoint(
        &emulator,
        function_name,
        endpoint_config("serving", "IamAuth", &revision_b),
    )
    .await;
    assert_eq!(
        recreated.status, 202,
        "case a create under the freed endpoint name: expected 202, got {} with {:?}",
        recreated.status, recreated.body
    );
    let read = read_endpoint(&emulator, function_name, "serving").await;
    assert_eq!(
        member(&read.body, "state"),
        json!("Pending"),
        "case the re-created endpoint: a fresh record starts Pending, got {:?}",
        read.body
    );
    assert_eq!(
        member(&read.body, "authType"),
        json!("IamAuth"),
        "case the re-created endpoint: it reports its own configuration, got {:?}",
        read.body
    );
    let held = held_listeners(&emulator);
    assert!(
        held.contains(&endpoint_arn(function_name, "serving")),
        "case the re-created endpoint: it holds a listener of its own, held {held:?}"
    );
}
