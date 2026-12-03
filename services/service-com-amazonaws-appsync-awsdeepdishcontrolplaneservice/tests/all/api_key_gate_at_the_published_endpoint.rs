// SPDX-License-Identifier: CC0-1.0

//! What the address a GraphQL API PUBLISHES answers, decided from the keys the control plane
//! holds for that API at the instant the request arrives.
//!
//! The rule these cases assert, one level above the recorded cases (a client that reads
//! `uris.GRAPHQL`, POSTs a document with `x-api-key`, and then deletes the key it presented):
//!
//! > An `API_KEY` API publishes its `GRAPHQL` endpoint at an address this emulator serves, and
//! > every request that reaches it is decided against the keys that API holds AT THAT INSTANT:
//! > material naming a key the API currently holds is EXECUTED against the API's own resolvers
//! > and answered `200` with the field's value and no error, and any other material — a key
//! > the API no longer holds, a key belonging to another API, a well-formed key id nothing
//! > minted, or nothing at all — authorizes nobody and is refused `401` with exactly one
//! > `UnauthorizedException` error and no `data`, reaching no resolver. So a control-plane
//! > `DeleteApiKey` decides the next request the published address serves, while every other
//! > key of that API, and every key of every other API, is left standing.
//!
//! The rows span what the rule generalises over: the PROVENANCE of the material presented
//! (the key minted with the API, a sibling key minted later on it, a live key of another API,
//! a well-formed key id nothing minted, nothing at all) and its LIFECYCLE (the same key before
//! and after the control plane deleted it, and the standing of its siblings across that
//! delete).
//!
//! The division of labour with the suite that owns the endpoint itself
//! ([`crate::graphql_api_query_endpoint`]): that one spans what a request ADDRESSES and the
//! classes of material it can present at one instant (a live key, none, an unknown key), and
//! this one spans the control plane's keys CHANGING under the same endpoint — a key deleted,
//! its siblings, another API's keys — which is what no suite drove before. The three rows of
//! this table that restate the other suite's classes are kept as the control the lifecycle
//! rows are read against: without them a delete admitting nothing proves nothing.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::{appsync, loopback_port};
use crate::graphql_api_mapping_template_resolvers::{
    create_api, emulator, post_graphql, GraphqlApi,
};

/// The argument every case selects the API's `probe` field with, and therefore the value an
/// admitted request must be answered: that field's resolver answers the argument it was given.
const PROBED: &str = "admitted";

/// The error shape AppSync refuses material that authorizes nobody with, and the status that
/// refusal carries. Source: `UnauthorizedException`
/// (`smithy_query(query="shape",shape="UnauthorizedException")`).
const UNAUTHORIZED_ERROR_TYPE: &str = "UnauthorizedException";
const UNAUTHORIZED_STATUS: u16 = 401;

/// A well-formed API key id of the version this service mints that no `CreateApiKey` answered,
/// so no API holds it. The leading label is the key version every minted id carries
/// (`state::CURRENT_API_KEY_VERSION`).
const UNMINTED_KEY: &str = "da2-neverminted000000000000";

/// `CreateApiKey` on `api_id`, answering the id of the key it minted — a key the API holds
/// beside the one it was created with.
async fn mint_key(router: &MultiServiceRouter, api_id: &str) -> String {
    let (status, minted) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "a sibling key"})),
    )
    .await;
    assert_eq!(status, 200, "CreateApiKey must answer 200, got {minted}");
    minted["apiKey"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateApiKey must answer the key it minted, got {minted}"))
        .to_string()
}

/// `DeleteApiKey` on one key of `api_id`: the control-plane call whose effect the rows that
/// follow it read on the data plane.
async fn delete_key(router: &MultiServiceRouter, api_id: &str, key_id: &str) {
    let (status, deleted) = appsync(
        router,
        "DELETE",
        &format!("/v1/apis/{api_id}/apikeys/{key_id}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "DeleteApiKey must answer 200, got {deleted}");
}

/// POST one document to the address `api` published for its `GRAPHQL` endpoint, presenting
/// `key` as `x-api-key` where a row presents one, and assert the endpoint decided it the way
/// the rule says: executed and answered with the field's value, or refused with the one
/// modelled error and no data.
async fn assert_decided(case: &str, api: &GraphqlApi, key: Option<&str>, admitted: bool) {
    let mut fields: Vec<(&str, &str)> = Vec::new();
    if let Some(key) = key {
        fields.push(("x-api-key", key));
    }
    let body = json!({"query": format!("query {{ probe(msg: \"{PROBED}\") }}")});
    let (status, answered) = post_graphql(case, api, &body, &fields).await;
    if admitted {
        assert_eq!(
            (status, answered["data"]["probe"].as_str()),
            (200, Some(PROBED)),
            "case {case:?}: the published endpoint must execute the document, got {status} and \
             {answered}"
        );
        assert!(
            answered["errors"].is_null(),
            "case {case:?}: an executed document reports no error, got {answered}"
        );
        return;
    }
    assert_eq!(
        (
            status,
            answered
                .pointer("/errors/0/errorType")
                .and_then(Value::as_str),
        ),
        (UNAUTHORIZED_STATUS, Some(UNAUTHORIZED_ERROR_TYPE)),
        "case {case:?}: expected {UNAUTHORIZED_STATUS} {UNAUTHORIZED_ERROR_TYPE}, got {status} \
         and {answered}"
    );
    assert!(
        answered["errors"].as_array().is_some_and(|errors| errors.len() == 1)
            && answered.get("data").is_none(),
        "case {case:?}: a refused request carries exactly one error and no data, got {answered}"
    );
}

#[tokio::test]
async fn the_published_endpoint_decides_each_request_from_the_apis_live_keys() {
    let router = emulator();
    let api = create_api(&router, "key-gate", None).await;
    // A second key of the SAME API, so no case can pass by the endpoint admitting one
    // particular key, and the delete below has a sibling to leave standing.
    let sibling = mint_key(&router, &api.api_id).await;
    // Another API with keys of its own, so a row can present material that is live — just not
    // this API's.
    let other = create_api(&router, "key-gate-other", None).await;

    // The address the API published is one this emulator serves: a port of the loopback host
    // the core bound the endpoint's socket on, never a host belonging to another server.
    let port = loopback_port("the published graphql endpoint", &api.graphql);
    assert!(
        port > 0 && !api.graphql.contains("amazonaws.com"),
        "case the published graphql endpoint: expected a socket this emulator serves, got \
         {:?}",
        api.graphql
    );

    // (case, the material presented, whether the endpoint executes the document)
    let before: &[(&str, Option<&str>, bool)] = &[
        (
            "the key minted with the api",
            Some(api.api_key.as_str()),
            true,
        ),
        (
            "a sibling key minted later on the same api",
            Some(sibling.as_str()),
            true,
        ),
        (
            "a live key of another api",
            Some(other.api_key.as_str()),
            false,
        ),
        (
            "a well-formed key id nothing minted",
            Some(UNMINTED_KEY),
            false,
        ),
        ("no material at all", None, false),
    ];
    for (case, key, admitted) in before {
        assert_decided(case, &api, *key, *admitted).await;
    }

    // The control plane deletes the key the first row presented. Nothing else changes.
    delete_key(&router, &api.api_id, &api.api_key).await;

    let after: &[(&str, Option<&str>, bool)] = &[
        (
            "the deleted key, at the next request the endpoint serves",
            Some(api.api_key.as_str()),
            false,
        ),
        (
            "the sibling key that delete left standing",
            Some(sibling.as_str()),
            true,
        ),
    ];
    for (case, key, admitted) in after {
        assert_decided(case, &api, *key, *admitted).await;
    }
    // And the delete reached ONE API's keys: the other API still serves its own key at the
    // address it published for itself.
    assert_decided(
        "the other api's own key at its own published endpoint",
        &other,
        Some(other.api_key.as_str()),
        true,
    )
    .await;

    // With every key of this API gone, the published address serves no document at all — the
    // endpoint is still there, and it authorizes nobody.
    delete_key(&router, &api.api_id, &sibling).await;
    assert_decided(
        "the last key of the api, once it too is deleted",
        &api,
        Some(sibling.as_str()),
        false,
    )
    .await;
}
