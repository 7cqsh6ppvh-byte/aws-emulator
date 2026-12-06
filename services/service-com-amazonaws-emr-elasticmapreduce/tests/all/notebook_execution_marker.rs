// SPDX-License-Identifier: CC0-1.0

//! WHICH envelope the notebook-execution listing refuses an unusable `Marker` in, end to end
//! over the wire.
//!
//! THE RULE: `ListNotebookExecutions` is paginated on `Marker` as both its input and its
//! output token (`smithy_query(query="operation", operation="ListNotebookExecutions")`:
//! `paginated {inputToken: Marker, outputToken: Marker, items: NotebookExecutions}`), and a
//! `Marker` this listing did not mint is judged on the request's own INPUT — nothing of the
//! service is looked up for it — so it is refused through the request-validation envelope:
//! HTTP 400, error code `ValidationException`, carrying the one sentence this service words
//! that class with (`Marker '<marker>' is not valid.`, the marker quoted back exactly as the
//! request sent it) and no `ErrorCode` member, which is what the service's OWN resource
//! refusals carry. A page token is bound to the operation that minted it, so a token another
//! listing minted is refused here and still pages that listing afterwards.
//!
//! The rows span what the rule generalises over: WHERE the token came from (nothing minted
//! it, another operation minted it, this listing minted it for a list the filter excludes),
//! and the FORM a client sends (a base64 page token, a value shaped like the ids this
//! listing pages on, a value that is no id at all, a near miss of a real id, and the empty
//! string). The admitted rows are the other half of the rule: a marker this listing really
//! did mint pages from there, and the other listing's token still pages the other listing.
//!
//! The sibling suite `tests/all/malformed_input_refusals.rs` owns the same rule for the
//! listings recorded refusing a token as a value the SERVICE cannot use, which carry its
//! `InvalidRequestException` and the continuation-token discriminator instead.
//!
//! Every case drives the real HTTP path — `POST /` with
//! `X-Amz-Target: ElasticMapReduce.<Op>` and an `awsJson1_1` body — through the router's
//! `dispatch`, using the harness `tests/all/job_flow_lifecycle.rs` owns, so these are the
//! same bytes an SDK client sends.

use serde_json::{json, Value};

use crate::job_flow_lifecycle::{assert_refused, at, kept_alive_request, Emr};
use crate::notebook_executions::REQUEST_VALIDATION;
use crate::refusal_messages::message;
use crate::resource_tags::error_code;

/// The sentence this service refuses a `Marker` it did not mint with: the member, the value
/// the request sent, and that it is not valid
/// (`service_com_amazonaws_emr_elasticmapreduce::state::malformed_marker_message`).
fn marker_sentence(marker: &str) -> String {
    format!("Marker '{marker}' is not valid.")
}

/// The smallest `StartNotebookExecution` request that satisfies the operation's required
/// members, running `name` on the cluster `engine_id`.
///
/// It names no `NotebookS3Location`, so nothing of it depends on an object store: the
/// notebook an execution runs is the sibling suite
/// `tests/all/notebook_start_missing_object.rs`'s concern.
fn start_request(name: &str, engine_id: &str) -> Value {
    json!({
        "NotebookExecutionName": name,
        "RelativePath": "notebooks/demo.ipynb",
        "ExecutionEngine": { "Id": engine_id, "Type": "EMR" },
        "ServiceRole": "EMR_Notebooks_DefaultRole",
    })
}

/// The execution ids `ListNotebookExecutions` reports for `filter`, and the marker it hands
/// back for the rest.
async fn listed(emr: &Emr, filter: Value) -> (Vec<String>, Option<String>) {
    let page = emr.ok("ListNotebookExecutions", filter).await;
    let ids = at(&page, &["NotebookExecutions"])
        .as_array()
        .map(|executions| {
            executions
                .iter()
                .filter_map(|execution| {
                    at(execution, &["NotebookExecutionId"])
                        .as_str()
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let marker = at(&page, &["Marker"]).as_str().map(str::to_string);
    (ids, marker)
}

#[tokio::test]
async fn a_marker_the_notebook_listing_did_not_mint_is_refused_as_a_bad_request() {
    let emr = Emr::new();
    let cluster = emr.run_job_flow(kept_alive_request("marker-host")).await;

    // Two executions, so the listing has a list to page and an id of its own to offer as a
    // marker below.
    let mut minted: Vec<String> = Vec::new();
    for name in ["first", "second"] {
        let out = emr
            .ok("StartNotebookExecution", start_request(name, &cluster))
            .await;
        minted.push(
            at(&out, &["NotebookExecutionId"])
                .as_str()
                .unwrap_or_else(|| panic!("StartNotebookExecution answers an id, got {out}"))
                .to_string(),
        );
    }
    let (reported, _) = listed(&emr, json!({})).await;
    assert_eq!(
        reported.len(),
        minted.len(),
        "the listing must report both executions before any marker is sent, got {reported:?}"
    );

    // A token ANOTHER operation minted: `ListReleaseLabels` pages on its own `NextToken`,
    // which is a page token of this service and is still not a `Marker` of this listing.
    let paged = emr
        .ok("ListReleaseLabels", json!({ "MaxResults": 1 }))
        .await;
    let other_token = at(&paged, &["NextToken"])
        .as_str()
        .unwrap_or_else(|| panic!("ListReleaseLabels must hand back a NextToken, got {paged}"))
        .to_string();

    let cases: Vec<(String, String)> = vec![
        // A token nothing minted, in the base64 form a client copies out of a saved page.
        (
            "a base64 token nothing minted".to_string(),
            "Zm9yZ2VkLXBhZ2UtdG9rZW4=".to_string(),
        ),
        // A token another operation of this service minted.
        (
            "a token another operation minted".to_string(),
            other_token.clone(),
        ),
        // A value shaped like the ids this listing pages on, which it never minted.
        (
            "an execution id nothing minted".to_string(),
            "ex-0000000000099".to_string(),
        ),
        // A near miss of an id this listing DID mint: one trailing space.
        (
            "a minted id with a trailing space".to_string(),
            format!("{} ", minted[0]),
        ),
        // A value that is no id of this service at all, and the empty string, which
        // `Marker` (a plain string, `smithy_query(query="shape", shape="Marker")`) admits.
        ("no id at all".to_string(), "not-a-marker".to_string()),
        ("the empty marker".to_string(), String::new()),
    ];

    for (case, marker) in cases {
        let (status, payload) = emr
            .call("ListNotebookExecutions", json!({ "Marker": marker }))
            .await;
        assert_refused(&case, status, &payload, REQUEST_VALIDATION);
        assert_eq!(
            message(&case, &payload),
            marker_sentence(&marker),
            "case {case:?}: expected the marker sentence quoting {marker:?}, got {payload}"
        );
        assert_eq!(
            error_code(&payload),
            None,
            "case {case:?}: the request-validation envelope carries no ErrorCode, got {:?} in \
             {payload}",
            error_code(&payload)
        );
    }

    // A marker this listing DID mint pages from there, so the refusals above are about the
    // token and not about the operation.
    let (from_marker, _) = listed(&emr, json!({ "Marker": minted[0].clone() })).await;
    assert_eq!(
        from_marker.first().map(String::as_str),
        Some(minted[0].as_str()),
        "the minted marker must begin a page, got {from_marker:?}"
    );

    // And the other listing's token still pages the other listing: the refusal above was
    // this listing's reading of the token, not the token being spent.
    let resumed = emr
        .ok(
            "ListReleaseLabels",
            json!({ "MaxResults": 1, "NextToken": other_token }),
        )
        .await;
    assert_eq!(
        at(&resumed, &["ReleaseLabels"]).as_array().map(Vec::len),
        Some(1),
        "the other listing must still page with its own token, got {resumed}"
    );
}

#[tokio::test]
async fn a_marker_outside_the_filtered_list_is_refused_the_same_way() {
    let emr = Emr::new();
    let cluster = emr.run_job_flow(kept_alive_request("filtered-host")).await;
    let second = emr.run_job_flow(kept_alive_request("other-engine")).await;

    let on_cluster = emr
        .ok("StartNotebookExecution", start_request("here", &cluster))
        .await;
    let on_cluster = at(&on_cluster, &["NotebookExecutionId"])
        .as_str()
        .unwrap_or_else(|| panic!("StartNotebookExecution answers an id, got {on_cluster}"))
        .to_string();
    let elsewhere = emr
        .ok("StartNotebookExecution", start_request("there", &second))
        .await;
    let elsewhere = at(&elsewhere, &["NotebookExecutionId"])
        .as_str()
        .unwrap_or_else(|| panic!("StartNotebookExecution answers an id, got {elsewhere}"))
        .to_string();

    // A marker this listing really minted, presented with a filter whose list it is not in:
    // "the pagination token, returned by a previous `ListNotebookExecutions` call, that
    // indicates the start of the list for this `ListNotebookExecutions` call"
    // (`ListNotebookExecutionsInput$Marker` doc) — the start of THIS call's list, so a token
    // of another list cannot resume it.
    let case = "a minted id outside the filtered list";
    let (status, payload) = emr
        .call(
            "ListNotebookExecutions",
            json!({ "ExecutionEngineId": second.clone(), "Marker": on_cluster.clone() }),
        )
        .await;
    assert_refused(case, status, &payload, REQUEST_VALIDATION);
    assert_eq!(
        message(case, &payload),
        marker_sentence(&on_cluster),
        "case {case:?}: expected the marker sentence quoting the token, got {payload}"
    );

    // The same marker against the list it IS in is served, and the other engine's list is
    // served from its own marker: the refusal is about the pair, not about either value.
    let (here, _) = listed(
        &emr,
        json!({ "ExecutionEngineId": cluster, "Marker": on_cluster.clone() }),
    )
    .await;
    assert_eq!(
        here, vec![on_cluster],
        "the token's own filtered list must be served from it, got {here:?}"
    );
    let (there, _) = listed(
        &emr,
        json!({ "ExecutionEngineId": second, "Marker": elsewhere.clone() }),
    )
    .await;
    assert_eq!(
        there, vec![elsewhere],
        "the other engine's list must be served from its own token, got {there:?}"
    );
}
