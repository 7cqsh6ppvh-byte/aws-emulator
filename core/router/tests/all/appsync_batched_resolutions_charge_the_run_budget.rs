// SPDX-License-Identifier: CC0-1.0

//! What a GraphQL request may RUN, over the resolutions a BATCHED resolver merges — end to end
//! over the real `MultiServiceRouter`, with AppSync, Lambda, IAM and CloudFormation mounted on
//! one engine.
//!
//! RULE — one resolution is one RUN whether or not it travelled in a batched invocation, so the
//! resolutions a batched resolver merges are charged against what one request may run exactly
//! as an unbatched resolution is, ONCE each. Two halves follow, and both are asserted here:
//!
//! * a group LARGER than half that ceiling still resolves, every member of it, as long as the
//!   request is within budget — nothing is charged twice, so the group is performed and each
//!   member takes its value from the one invocation it travelled in;
//! * a request whose resolutions would take it PAST the ceiling resolves as many of them as the
//!   ceiling allows and reports the bound for the rest, so the number of invocations one request
//!   can drive is bounded however wide the list a parent resolver answered is.
//!
//! The rows differ along how many sibling parents one batched child field is resolved over: one
//! group wider than half the ceiling, and a list wider than the whole ceiling. How many
//! resolutions one invocation MERGED is read off the handler's own answer — it reports the
//! length of the event list it was given — so what the rows pin is what the endpoint really
//! performed rather than what it reported about itself.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_lambda_data_source_and_authorizer::{
    allowing, appsync_ok, build_router, create_function, create_role, post_published_uri,
};

/// The path a GraphQL API's `GRAPHQL` endpoint serves.
const GRAPHQL_PATH: &str = "/graphql";

/// How long the setup waits for a transition the clock owes, and how often it looks again. Both
/// are generous: what is under test is what the endpoint answers, never how fast this host runs.
const BUDGET: std::time::Duration = std::time::Duration::from_secs(120);
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(50);

/// The two data sources: the `AWS_LAMBDA` one the batched child field resolves against, and the
/// `NONE` one the parent list resolves against — "there is no data source", so the parents are
/// the request half's own payload and no invocation stands between them and the child field.
const DATA_SOURCE: &str = "handler";
const LOCAL_DATA_SOURCE: &str = "local";

/// How many resolutions this endpoint allows ONE request, which is the ceiling the rows are
/// placed either side of. The service's own copy is
/// `service::graphql_api::execution::MAX_RESOLVER_RUNS`.
const MAX_RESOLVER_RUNS: usize = 64;

/// "The maximum batching size for a resolver" (`Resolver$maxBatchSize`) the child field
/// configures: wide enough for every row's parents to merge into ONE invocation, so what splits
/// a row's resolutions is the run ceiling and never the batching size.
const MAX_BATCH_SIZE: i32 = 2_000;

/// The schema the API is created with: the parent list, whose length the caller asks for, and
/// the child field each of its elements is resolved for.
const SCHEMA: &str = "type Detail {\n  id: String\n  merged: Int\n}\n\
                      \n\
                      type Post {\n  id: String\n  detail: Detail\n}\n\
                      \n\
                      type Query {\n  posts(count: Int!): [Post]\n}\n";

/// The handler the batched child field invokes.
///
/// It answers from the EVENT alone: a batched invocation is a LIST of the payloads the request
/// halves rendered, and each element of the answer is the per-item envelope AppSync reads. The
/// `merged` each element carries is the LENGTH of that list, so it is what says how many
/// resolutions one invocation really carried.
const HANDLER_SOURCE: &str = r#"
def handler(event, context):
    if isinstance(event, list):
        return [{"data": {"id": item.get("id"), "merged": len(event)}} for item in event]
    return {"data": {"id": (event or {}).get("id"), "merged": 0}}
"#;

/// The parent list's own definition: its data source is "no data source", so the payload its
/// request half renders IS this step's result — as many parents as the caller asked for.
///
/// The list is built with `Array.from` rather than a loop, because the APPSYNC_JS runtime
/// refuses a `for` statement (`@aws-appsync/no-for`).
const PARENTS_CODE: &str = "export function request(ctx) {\n  \
                            const rows = Array.from(\n    \
                            {length: ctx.args.count},\n    \
                            (ignored, at) => ({id: 'p-' + at})\n  \
                            );\n  \
                            return {payload: rows};\n}\n\
                            export function response(ctx) {\n  return ctx.result;\n}\n";

/// The child field's definition: its payload is the parent it is resolved FOR, so one
/// invocation carries one payload per sibling parent.
const CHILD_CODE: &str = "export function request(ctx) {\n  \
                          return {operation: 'BatchInvoke', payload: {id: ctx.source.id}};\n}\n\
                          export function response(ctx) {\n  return ctx.result.data;\n}\n";

/// The `runtime` the two definitions are stored under. Source: `AppSyncRuntime`'s own values
/// (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The sentence a resolution past the run ceiling is reported with. The service's own copy is
/// `service::graphql_api::execution::TOO_MANY_RUNS`.
const TOO_MANY_RUNS: &str = "One request runs at most";

#[tokio::test]
async fn the_resolutions_one_batched_invocation_merges_are_charged_once_each() {
    let router = build_router();
    let function = create_function(&router, "batched-budget-handler", HANDLER_SOURCE).await;
    let role = create_role(
        &router,
        "appsync-batched-budget",
        &allowing("lambda:InvokeFunction"),
    )
    .await;
    let api = create_api(&router, "batched-budget", &function, &role).await;

    /// One row: how many sibling parents the child field is resolved over, and whether the
    /// request is within what it may run.
    struct Row {
        case: &'static str,
        parents: usize,
        /// Whether every parent's child must resolve: a request within the ceiling resolves
        /// all of them, one past it resolves as many as the ceiling allows.
        all_resolved: bool,
    }
    // One group wider than HALF the ceiling — which is what a resolution charged twice would
    // break — and a list wider than the whole ceiling, which the ceiling has to bound.
    let rows = &[
        Row {
            case: "a group wider than half the run ceiling, within budget",
            parents: (MAX_RESOLVER_RUNS / 2) + 8,
            all_resolved: true,
        },
        Row {
            case: "a list wider than the whole run ceiling",
            parents: MAX_RESOLVER_RUNS + 6,
            all_resolved: false,
        },
    ];
    for row in rows {
        let case = row.case;
        let (status, answered) = post_published_uri(
            case,
            &api.graphql_uri,
            &json!({
                "query": "query Read($count: Int!) { posts(count: $count) \
                          { id detail { id merged } } }",
                "variables": {"count": row.parents},
            }),
            &[("x-api-key", api.api_key.clone())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a GraphQL request is answered 200, got {status} and {answered}"
        );
        let posts = answered["data"]["posts"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            posts.len(),
            row.parents,
            "case {case:?}: the parent list resolves to every element it answered, got \
             {answered}"
        );
        // Which parents' children resolved, and how many resolutions the invocation each of
        // them travelled in carried.
        let resolved: Vec<&Value> = posts
            .iter()
            .filter(|post| !post["detail"].is_null())
            .collect();
        if row.all_resolved {
            assert_eq!(
                answered.get("errors"),
                None,
                "case {case:?}: a request within what it may run reports nothing, got {answered}"
            );
            assert_eq!(
                resolved.len(),
                row.parents,
                "case {case:?}: every parent's child must resolve, got {answered}"
            );
            // Every one of them resolved from ONE invocation, which carried a payload per
            // sibling parent — so each resolution was charged once and the group was performed.
            let merged: Vec<i64> = resolved
                .iter()
                .filter_map(|post| post["detail"]["merged"].as_i64())
                .collect();
            let expected = i64::try_from(row.parents).unwrap_or_default();
            assert!(
                merged.len() == row.parents && merged.iter().all(|held| *held == expected),
                "case {case:?}: expected every child to report {expected} resolutions merged, \
                 got {merged:?}"
            );
            continue;
        }
        // Past the ceiling: what the request ran is bounded by it, so the children that
        // resolved are no more than the ceiling allowed beside the parent list's own run, and
        // the rest report that bound.
        assert!(
            resolved.len() < row.parents && resolved.len() < MAX_RESOLVER_RUNS,
            "case {case:?}: expected the resolutions to be bounded by what one request may \
             run, got {} of {} resolved",
            resolved.len(),
            row.parents
        );
        let errors = answered["errors"].as_array().cloned().unwrap_or_default();
        assert!(
            errors.iter().any(|error| error["message"]
                .as_str()
                .is_some_and(|stated| stated.contains(TOO_MANY_RUNS))),
            "case {case:?}: expected the bound to be reported, got {answered}"
        );
    }
}

/// One created GraphQL API of this suite: where its endpoint is served and the key a call on it
/// presents.
struct Api {
    graphql_uri: String,
    api_key: String,
}

/// Create the `API_KEY` API with [`SCHEMA`], the `AWS_LAMBDA` data source that invokes
/// `function_arn` under `role_arn`, the `NONE` data source the parent list resolves against, and
/// one resolver per field — the parent list unbatched, the child field batched.
async fn create_api(
    router: &MultiServiceRouter,
    name: &str,
    function_arn: &str,
    role_arn: &str,
) -> Api {
    let created = appsync_ok(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": name, "authenticationType": "API_KEY"})),
    )
    .await;
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql_uri = api["uris"]["GRAPHQL"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        graphql_uri.ends_with(GRAPHQL_PATH) && graphql_uri.contains("127.0.0.1:"),
        "setup: uris.GRAPHQL must be a URL this emulator serves, got {graphql_uri:?}"
    );
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/schemacreation"),
        Some(json!({"definition": ::aws_smithy_types::base64::encode(SCHEMA)})),
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let settled = appsync_ok(
            router,
            "GET",
            &format!("/v1/apis/{api_id}/schemacreation"),
            None,
        )
        .await;
        if settled["status"].as_str() == Some("SUCCESS") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the schema creation must be performed, last read {settled}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({
            "name": DATA_SOURCE,
            "type": "AWS_LAMBDA",
            "serviceRoleArn": role_arn,
            "lambdaConfig": {"lambdaFunctionArn": function_arn},
        })),
    )
    .await;
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": LOCAL_DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/Query/resolvers"),
        Some(json!({
            "fieldName": "posts",
            "kind": "UNIT",
            "dataSourceName": LOCAL_DATA_SOURCE,
            "code": PARENTS_CODE,
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        })),
    )
    .await;
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/Post/resolvers"),
        Some(json!({
            "fieldName": "detail",
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
            "code": CHILD_CODE,
            "maxBatchSize": MAX_BATCH_SIZE,
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        })),
    )
    .await;
    let key = appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    Api {
        graphql_uri,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}
