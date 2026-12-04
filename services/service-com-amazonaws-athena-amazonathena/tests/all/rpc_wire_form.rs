// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the awsJson RPC wire form this service answers beside the routes its
//! model binds: `POST /` with `X-Amz-Target: AmazonAthena.<Operation>` and the whole input as
//! a JSON body, which is the form an AWS SDK and the AWS CLI address this service in.
//!
//! THE RULE UNDER TEST: a request is served in the wire form IT NAMES. A request naming the
//! awsJson form (an `x-amz-target` header, or an `application/x-amz-json-*` content type) is
//! served by the operation its target names, with every input member read out of its JSON body
//! — including a member the modelled form binds to a path segment or a query parameter — and
//! is answered in that form's own codec and envelope, under that form's media type. A request
//! naming no such marker keeps being served by the route the model binds, and both forms reach
//! the same operations over the same state and state the same refusals: the wire form a call
//! arrives in decides how it is read and answered, never what it means.
//!
//! Each rule is asserted over a TABLE rather than one request: the rows differ along what the
//! rule generalises over — the class of operation addressed (a write, a read of one resource,
//! a paged listing, a listing with no input), where the modelled form binds each of its input
//! members (body, path segment, query parameter), the modelled method (POST and GET), the
//! layer that refuses a bad call (the framework's constraint walk and a handler's own miss),
//! and which form the call that wrote the state arrived in.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{aws_json_request, call, error_code, message, router};

/// The `X-Amz-Target` prefix a client names this service by: the Smithy service shape's local
/// name, `com.amazonaws.athena#AmazonAthena`
/// (`smithy_query(query="service_info",model_path="services/service-com-amazonaws-athena-amazonathena/smithy-model/com-amazonaws-athena-amazonathena.json")`).
const TARGET_PREFIX: &str = "AmazonAthena";

/// The media type the awsJson `1.1` form announces its answers under.
const RPC_MEDIA_TYPE: &str = "application/x-amz-json-1.1";

/// One call in the RPC form: `POST /`, the operation in the target header, the whole input in
/// the body. Answers the status, the media type the answer was announced under, and its body.
async fn rpc(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Option<String>, Value) {
    let response = router
        .dispatch(aws_json_request("athena", TARGET_PREFIX, operation, body))
        .await;
    let status = response.status().as_u16();
    let media_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(ToString::to_string);
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, media_type, parsed)
}

/// RULE: a call in the RPC form is served by the operation its target names, reading every
/// input member out of the JSON body, and is answered under that form's media type.
#[tokio::test]
async fn a_call_in_the_rpc_form_is_served_by_the_operation_its_target_names() {
    let router = router();
    let workgroup = "rpc-form-wg";

    // (case, operation, input, the member its answer must carry)
    let rows: Vec<(&str, &str, Value, Option<&str>)> = vec![
        (
            "a write whose input is all body members",
            "CreateWorkGroup",
            json!({ "Name": workgroup }),
            None,
        ),
        (
            "a read whose input the modelled form binds to a path segment",
            "GetWorkGroup",
            json!({ "WorkGroup": workgroup }),
            Some("WorkGroup"),
        ),
        (
            "a paged listing whose input the modelled form binds to the query string",
            "ListEngineVersions",
            json!({ "MaxResults": 2 }),
            Some("EngineVersions"),
        ),
        (
            "a listing whose modelled route is a GET and whose input is empty",
            "ListDataCatalogs",
            json!({}),
            Some("DataCatalogsSummary"),
        ),
        (
            "a listing of what the write above created",
            "ListWorkGroups",
            json!({}),
            Some("WorkGroups"),
        ),
    ];

    for (case, operation, input, answered) in &rows {
        let (status, media_type, body) = rpc(&router, operation, input).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} in the RPC form must answer 200, got {status} with \
             {body:?}"
        );
        assert_eq!(
            media_type.as_deref(),
            Some(RPC_MEDIA_TYPE),
            "case {case:?}: expected the answer announced as {RPC_MEDIA_TYPE}, got \
             {media_type:?}"
        );
        if let Some(member) = answered {
            assert!(
                !body[*member].is_null(),
                "case {case:?}: expected the answer to carry {member}, got {body:?}"
            );
        }
    }

    // The read of the created workgroup reported the very name the write named, and the
    // listing carries it: the RPC call reached the handler and its state, not a stand-in.
    let (_, _, read) = rpc(&router, "GetWorkGroup", &json!({ "WorkGroup": workgroup })).await;
    assert_eq!(
        read["WorkGroup"]["Name"].as_str(),
        Some(workgroup),
        "the read must report the workgroup the write created, got {read:?}"
    );
    let (_, _, listed) = rpc(&router, "ListWorkGroups", &json!({})).await;
    let names: Vec<&str> = listed["WorkGroups"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry["Name"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        names.contains(&workgroup),
        "the listing must contain {workgroup:?}, got {names:?}"
    );
}

/// RULE: both wire forms state the SAME refusal — the same status, the same error shape, the
/// same class under both of the names this service's wire gives it, and the same sentence —
/// whichever layer refused the call, and the RPC form states it under its own media type.
#[tokio::test]
async fn the_same_refusal_is_stated_in_both_wire_forms() {
    let router = router();

    // (case, operation, input)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a required member the request left out",
            "CreateWorkGroup",
            json!({}),
        ),
        (
            "a value outside the character constraint of its member",
            "CreateWorkGroup",
            json!({ "Name": "not a valid name!" }),
        ),
        (
            "a value past the upper bound of its member",
            "ListEngineVersions",
            json!({ "MaxResults": 11 }),
        ),
        (
            "a resource the account does not hold, refused by the handler",
            "GetWorkGroup",
            json!({ "WorkGroup": "rpc-form-absent-wg" }),
        ),
        (
            "a page token no call of this service minted",
            "ListDataCatalogs",
            json!({ "NextToken": "not-a-token" }),
        ),
    ];

    for (case, operation, input) in &rows {
        let (rpc_status, media_type, refused) = rpc(&router, operation, input).await;
        let (modelled_status, stated) = call(&router, operation, input).await;

        assert!(
            (400..500).contains(&rpc_status),
            "case {case:?}: the RPC form must refuse the call, got {rpc_status} with {refused:?}"
        );
        // The comparison below is only evidence while the answer actually NAMES an error
        // shape and states a sentence: two bodies carrying neither would compare equal on
        // the readers' own placeholders.
        assert!(
            error_code(&refused).ends_with("Exception"),
            "case {case:?}: expected a named error shape of this service, got {refused:?}"
        );
        assert!(
            message(&refused) != "<no Message>" && !message(&refused).is_empty(),
            "case {case:?}: expected a stated sentence, got {refused:?}"
        );
        assert_eq!(
            media_type.as_deref(),
            Some(RPC_MEDIA_TYPE),
            "case {case:?}: expected the refusal announced as {RPC_MEDIA_TYPE}, got \
             {media_type:?}"
        );
        assert_eq!(
            rpc_status, modelled_status,
            "case {case:?}: both forms must answer the same status, got {rpc_status} in the RPC \
             form and {modelled_status} in the modelled one ({refused:?} vs {stated:?})"
        );
        assert_eq!(
            error_code(&refused),
            error_code(&stated),
            "case {case:?}: both forms must name the same error shape, got {refused:?} vs \
             {stated:?}"
        );
        assert_eq!(
            message(&refused),
            message(&stated),
            "case {case:?}: both forms must state the same sentence, got {refused:?} vs \
             {stated:?}"
        );
        for member in ["AthenaErrorCode", "ErrorCode"] {
            assert_eq!(
                refused[member], stated[member],
                "case {case:?}: both forms must carry the same {member}, got {refused:?} vs \
                 {stated:?}"
            );
        }
    }
}

/// RULE: the two forms reach ONE service state — what a call in either form wrote is what a
/// call in the other reads back.
#[tokio::test]
async fn state_written_in_one_wire_form_is_read_back_in_the_other() {
    let router = router();

    // (case, the form the write arrives in, the form the read arrives in, the workgroup)
    for (case, write_in_rpc_form, read_in_rpc_form, workgroup) in [
        ("written in the RPC form", true, false, "rpc-written-wg"),
        ("written in the modelled form", false, true, "route-written-wg"),
    ] {
        let write = json!({ "Name": workgroup });
        let created = if write_in_rpc_form {
            let (status, _, body) = rpc(&router, "CreateWorkGroup", &write).await;
            (status, body)
        } else {
            call(&router, "CreateWorkGroup", &write).await
        };
        assert_eq!(
            created.0, 200,
            "case {case:?}: the write must be accepted, got {} with {:?}",
            created.0, created.1
        );

        let addressed = json!({ "WorkGroup": workgroup });
        let read = if read_in_rpc_form {
            let (status, _, body) = rpc(&router, "GetWorkGroup", &addressed).await;
            (status, body)
        } else {
            call(&router, "GetWorkGroup", &addressed).await
        };
        assert_eq!(
            read.0, 200,
            "case {case:?}: the read in the other form must answer 200, got {} with {:?}",
            read.0, read.1
        );
        assert_eq!(
            read.1["WorkGroup"]["Name"].as_str(),
            Some(workgroup),
            "case {case:?}: the read must report the workgroup the write created, got {:?}",
            read.1
        );
    }
}

/// RULE: a target naming no operation this service models is not served — the RPC form routes
/// by the operation its target names, so a name no modelled operation answers to reaches no
/// handler instead of being guessed at.
#[tokio::test]
async fn a_target_naming_no_modelled_operation_is_not_served() {
    let router = router();

    // (case, the operation name the target carries)
    for (case, named) in [
        ("a name this model binds to no operation", "ListUnicorns"),
        (
            "a modelled operation name spelled in another case",
            "getworkgroup",
        ),
        ("a name that is one of another service's", "GetTables"),
        ("an empty operation name", ""),
    ] {
        let (status, _, body) = rpc(&router, named, &json!({})).await;
        assert!(
            !(200..300).contains(&status),
            "case {case:?}: a target naming {named:?} must not be served, got {status} with \
             {body:?}"
        );
    }
}
