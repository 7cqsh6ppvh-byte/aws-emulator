// SPDX-License-Identifier: CC0-1.0

//! EVERY operation this service binds, addressed the way an AWS SDK and the AWS CLI address
//! it: `POST /` with `X-Amz-Target: AmazonAthena.<Operation>` and the whole input as a JSON
//! body.
//!
//! THE RULE UNDER TEST: a request is resolved to the operation it NAMES and answered by that
//! operation — its modelled output, or one of the errors that operation declares, with that
//! error's own HTTP status — so no call of this service is ever answered by the framework's
//! unroutable-request renderer. That renderer's answer (HTTP 501, code `NotImplemented`) is
//! outside this service's response surface altogether: the model declares no such error and
//! binds no operation to `POST /`, and a client branching on a modelled error code never
//! matches it. The rule holds per OPERATION, not per handler, which is why it is asserted over
//! the whole bound surface here rather than over the few operations the other wire-form suites
//! drive: every one of this service's operations was once unreachable at the same time, with
//! all of them implemented, because the form its clients address it in named no operation.
//!
//! The expectation each row is judged against comes from the model: the operation contract the
//! scaffold renders from `smithy-model/com-amazonaws-athena-amazonathena.json`, read through the
//! harness's ONE reader of it (`crate::harness::operation_contracts`), gives every operation its
//! input members, which of them are required, and the errors it declares with each one's status.
//! So a call carrying an empty input must be answered 200 when the operation requires no
//! member, and refused as one of that operation's OWN modelled errors otherwise; the rows differ
//! along the operation class (write, read, listing, batch read, tagging, session and notebook
//! operations), the modelled method and the layer that answers.

use serde_json::{json, Value};

use crate::harness::{error_code, message, operation_contracts, router, rpc, RPC_MEDIA_TYPE};

/// RULE: every operation the model binds is answered, in the form its clients address this
/// service in, by that operation itself — 200 when its input requires nothing, otherwise one of
/// the errors it declares with that error's own status — and never by the framework's
/// unroutable-request renderer.
#[tokio::test]
async fn every_bound_operation_answers_its_own_modelled_surface_in_the_rpc_form() {
    let census = operation_contracts();
    assert_eq!(
        census.len(),
        crate::harness::ROUTES.len(),
        "the census must cover every bound operation, got {} against the {} routes this \
         crate drives",
        census.len(),
        crate::harness::ROUTES.len()
    );

    let router = router();
    for contract in &census {
        let case = contract.operation.as_str();
        let (status, media_type, answer) = rpc(&router, case, &json!({})).await;

        // The symptom this rule rules out, named on its own so a regression reads as what it
        // is rather than as an unexpected status.
        let code = error_code(&answer);
        assert!(
            status != 501 && code != "NotImplemented",
            "case {case:?}: expected the operation's own answer, got the unroutable-request \
             refusal {status} {code:?}: {:?}",
            message(&answer)
        );
        assert_eq!(
            media_type.as_deref(),
            Some(RPC_MEDIA_TYPE),
            "case {case:?}: expected the answer announced as {RPC_MEDIA_TYPE}, got {media_type:?}"
        );

        if !contract.requires_a_member() {
            assert_eq!(
                status, 200,
                "case {case:?}: an operation whose input requires no member must answer its \
                 modelled output, got {status} with {answer:?}"
            );
            continue;
        }

        // An input the operation cannot be served without is refused as one of the errors THAT
        // operation declares, with the status the model gives that error.
        let declared = contract
            .errors
            .iter()
            .find(|(shape, _)| *shape == code)
            .map(|(_, status)| *status);
        let names: Vec<&str> = contract
            .errors
            .iter()
            .map(|(shape, _)| shape.as_str())
            .collect();
        assert!(
            declared.is_some(),
            "case {case:?}: expected one of the errors this operation declares {names:?}, got \
             {code:?} with {status} and {answer:?}"
        );
        assert_eq!(
            Some(status),
            declared,
            "case {case:?}: expected {code:?} under its modelled status {declared:?}, got \
             {status} with {answer:?}"
        );
        assert!(
            !message(&answer).is_empty() && message(&answer) != "<no Message>",
            "case {case:?}: expected a stated sentence beside {code:?}, got {answer:?}"
        );
    }
}

/// RULE: the same operations reached in that form act on this service's own state — what a
/// write in the RPC form stored is what the reads of it report, and what a delete in it removed
/// is gone.
///
/// A named query is the resource class under test here, which the other wire-form suites do not
/// drive: its whole lifecycle runs over `POST /` alone.
#[tokio::test]
async fn a_resource_written_in_the_rpc_form_is_read_back_and_deleted_in_it() {
    let router = router();
    let name = "rpc-census-named-query";
    let database = "rpc_census_db";
    let sql = "SELECT 1 AS answered";

    let (status, _, created) = rpc(
        &router,
        "CreateNamedQuery",
        &json!({ "Name": name, "Database": database, "QueryString": sql }),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateNamedQuery in the RPC form must be accepted, got {status} with {created:?}"
    );
    let id = created["NamedQueryId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateNamedQuery must mint an id, got {created:?}"))
        .to_string();

    let addressed = json!({ "NamedQueryId": id });
    let (status, _, read) = rpc(&router, "GetNamedQuery", &addressed).await;
    assert_eq!(
        status, 200,
        "GetNamedQuery in the RPC form must answer 200, got {status} with {read:?}"
    );
    for (member, expected) in [
        ("Name", name),
        ("Database", database),
        ("QueryString", sql),
    ] {
        let actual = read["NamedQuery"][member].as_str();
        assert_eq!(
            actual,
            Some(expected),
            "the read must report {member} as {expected:?}, got {actual:?} in {read:?}"
        );
    }

    let (status, _, listed) = rpc(&router, "ListNamedQueries", &json!({})).await;
    assert_eq!(
        status, 200,
        "ListNamedQueries in the RPC form must answer 200, got {status} with {listed:?}"
    );
    let ids: Vec<&str> = listed["NamedQueryIds"]
        .as_array()
        .map(|entries| entries.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert!(
        ids.contains(&id.as_str()),
        "the listing must carry the minted id {id:?}, got {ids:?}"
    );

    let (status, _, deleted) = rpc(&router, "DeleteNamedQuery", &addressed).await;
    assert_eq!(
        status, 200,
        "DeleteNamedQuery in the RPC form must be accepted, got {status} with {deleted:?}"
    );
    let (status, _, gone) = rpc(&router, "GetNamedQuery", &addressed).await;
    assert_eq!(
        status, 400,
        "the deleted query must be refused, got {status} with {gone:?}"
    );
    assert_eq!(
        error_code(&gone),
        "InvalidRequestException",
        "the deleted query must be refused as InvalidRequestException, got {gone:?}"
    );
}
