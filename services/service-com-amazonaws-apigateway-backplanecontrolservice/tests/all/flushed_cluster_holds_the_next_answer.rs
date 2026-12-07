// SPDX-License-Identifier: CC0-1.0

//! What a stage's cache cluster does with the request that follows a `FlushStageCache`.
//!
//! RULE: a method whose stage settings enable caching, on a cache cluster that is UP, is answered
//! from the entry that cluster holds rather than by performing its integration again ("Specifies
//! whether responses should be cached and returned for requests. A cache cluster must be enabled
//! on the stage for responses to be cached", `MethodSetting$cachingEnabled`), and
//! `FlushStageCache` "flushes a stage's cache" — it takes away the ENTRIES the cluster holds, not
//! the cluster: so the first request after the flush is a miss whose integration is performed,
//! and the requests after it are answered from the entry that one filled, however much of the
//! entry's time to live was left ("Specifies the time to live (TTL), in seconds, for cached
//! responses", `MethodSetting$cacheTtlInSeconds`). A stage reports the emptying as
//! `FLUSH_IN_PROGRESS` while it is outstanding (`CacheClusterStatus`), which is a report of a
//! cluster that is there; the statuses of a cluster that is NOT up — one still being provisioned,
//! one being torn down, and a stage with no cluster at all — are what the sibling
//! `stage_response_cache` suite reads the uncached path over.
//!
//! What makes the hold OBSERVABLE is an integration whose own answer carries a FRESH value per
//! request: the id API Gateway names each request it answers by (`$context.requestId`), which no
//! two requests share. A run of responses carrying ONE id therefore did not perform that
//! integration more than once, and a run carrying an id the earlier run never saw is the
//! integration performed afresh after the flush. Nothing of either api is rewritten to tell the
//! two apart, which is what lets each row read the post-flush run with the entry's own time to
//! live still live.
//!
//! The rows differ along what the rule generalises over: what produced the held answer (a `MOCK`
//! integration, whose rendered request IS its answer, and an `HTTP_PROXY` integration onto
//! another deployed stage of this plane, whose backend answer is), the time to live the stage's
//! settings name (five minutes, a quarter of an hour, and the published maximum the setting
//! takes), how many consecutive requests one run is, and how many flushes are asked for
//! back to back before the run.
//!
//! Every case drives the real wire path — requests through the multi-service router into the
//! mounted service, each api on its own `{rest-api-id}.execute-api.{region}.amazonaws.com` host.
//! Nothing waits a span out: the only wait is for a CONDITION (a cluster reporting itself up), and
//! the post-flush run is issued straight after the 202, because answering it from the entry the
//! first of its requests filled is the rule under test.

use serde_json::{json, Value};
use service_com_amazonaws_apigateway_backplanecontrolservice::state::{
    CACHE_CLUSTER_AVAILABLE, CACHE_CLUSTER_FLUSH_IN_PROGRESS,
};

use crate::execute_api_data_plane::{
    integration_response, invoke, json_template, method_response, put_integration, put_method,
    Invoked,
};
use crate::flush_stage_cache::{cluster_status, flush_cache, polled_stage};
use crate::rest_api_lifecycle::{create_api, resource_under, string_member, Gateway};
use crate::stage_lifecycle::get_stage;
use crate::stage_response_cache::settled_cluster;

/// The region every invoke host is addressed in; any region is served.
const REGION: &str = "us-east-1";

/// The stage and the resource of the BACKEND api a proxied row reads through, and of the api whose
/// stage holds the cache.
const BACKEND_STAGE: &str = "b";
const BACKEND_PART: &str = "count";
const CACHED_STAGE: &str = "prod";
const CACHED_PART: &str = "items";

/// The member every answer this suite reads carries the id of the request that produced it in.
const ID_MEMBER: &str = "reqId";

/// The response template of the api that answers a FRESH value per request: the id API Gateway
/// named the request it answered by.
const FRESH_ID_TEMPLATE: &str = r#"{"reqId":"$context.requestId"}"#;

/// The request template of a `MOCK` whose own ANSWER carries that id — a `MOCK` is "for testing
/// without actually invoking the backend" (`IntegrationType`), so its rendered integration request
/// is what it answers, and that answer is what a cluster holds.
const MOCK_ANSWER_TEMPLATE: &str = r#"{"statusCode":200,"reqId":"$context.requestId"}"#;

/// The response template that maps that answer onto the method response, reading the id out of the
/// answer the integration gave rather than off the request being served: so a request answered
/// from the cluster reports the id of the request that FILLED the entry.
const MOCK_RESPONSE_TEMPLATE: &str = r#"{"reqId":"$input.path('$.reqId')"}"#;

/// The api's own invoke host, which is the address the data plane is reached by.
fn api_host(api: &str) -> String {
    format!("{api}.execute-api.{REGION}.amazonaws.com")
}

/// The id an answered invoke carries, or `None` for an answer that carries none — a refusal, or a
/// body that is not the object these apis render.
fn answered_id(answered: &Invoked) -> Option<String> {
    if answered.status != 200 {
        return None;
    }
    serde_json::from_str::<Value>(&answered.body)
        .ok()?
        .get(ID_MEMBER)?
        .as_str()
        .map(str::to_string)
}

/// What produced the answer the cluster holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answered {
    /// A `MOCK` integration, whose rendered request is its own answer.
    Mock,
    /// An `HTTP_PROXY` integration onto another deployed stage of this plane, whose answer is a
    /// whole response of this same data plane.
    Proxy,
}

/// `CreateDeployment` of `api` carrying `request`, asserting the modelled 201 and answering the
/// deployment id.
async fn deployment_of(gateway: &Gateway, api: &str, request: &Value) -> String {
    let created = gateway
        .call(
            "POST",
            &format!("/restapis/{api}/deployments"),
            Some(request.clone()),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "case CreateDeployment({api}): expected 201, got {} with {:?}",
        created.status, created.body
    );
    string_member(&created.body, "id", "CreateDeployment")
}

/// The BACKEND api a proxied row reads through: `GET /count` on a `MOCK` whose integration
/// response renders the id of the request it answered, deployed to [`BACKEND_STAGE`]. As the api
/// id.
async fn backend(gateway: &Gateway, name: &str) -> String {
    let (api, root) = create_api(gateway, name).await;
    let resource = resource_under(gateway, &api, &root, BACKEND_PART).await;
    put_method(
        gateway,
        &api,
        &resource,
        "GET",
        json!({ "authorizationType": "NONE" }),
    )
    .await;
    put_integration(
        gateway,
        &api,
        &resource,
        "GET",
        json!({
            "type": "MOCK",
            "requestTemplates": { "application/json": "{\"statusCode\":200}" },
        }),
    )
    .await;
    method_response(gateway, &api, &resource, "GET", "200", json!({})).await;
    integration_response(
        gateway,
        &api,
        &resource,
        "GET",
        "200",
        json!({
            "selectionPattern": "",
            "responseTemplates": json_template(FRESH_ID_TEMPLATE),
        }),
    )
    .await;
    deployment_of(gateway, &api, &json!({ "stageName": BACKEND_STAGE })).await;
    api
}

/// The api whose stage holds the cache: `GET /items` answered as `answered` says, deployed to
/// [`CACHED_STAGE`] with a cache cluster, whose settings then cache that method for
/// `ttl_seconds`. As the api id.
async fn cached_api(
    gateway: &Gateway,
    case: &str,
    name: &str,
    answered: Answered,
    backend_uri: &str,
    ttl_seconds: i64,
) -> String {
    let (api, root) = create_api(gateway, name).await;
    let resource = resource_under(gateway, &api, &root, CACHED_PART).await;
    put_method(
        gateway,
        &api,
        &resource,
        "GET",
        json!({ "authorizationType": "NONE" }),
    )
    .await;
    match answered {
        Answered::Mock => {
            put_integration(
                gateway,
                &api,
                &resource,
                "GET",
                json!({
                    "type": "MOCK",
                    "requestTemplates": json_template(MOCK_ANSWER_TEMPLATE),
                }),
            )
            .await;
            method_response(gateway, &api, &resource, "GET", "200", json!({})).await;
            integration_response(
                gateway,
                &api,
                &resource,
                "GET",
                "200",
                json!({
                    "selectionPattern": "",
                    "responseTemplates": json_template(MOCK_RESPONSE_TEMPLATE),
                }),
            )
            .await;
        }
        // A PROXY integration maps nothing — "the client request passed through as-is"
        // (`IntegrationType`) — so it declares neither a method response nor an integration
        // response, and the backend's own answer IS the method response.
        Answered::Proxy => {
            put_integration(
                gateway,
                &api,
                &resource,
                "GET",
                json!({ "type": "HTTP_PROXY", "httpMethod": "GET", "uri": backend_uri }),
            )
            .await;
        }
    }
    let deployment = deployment_of(gateway, &api, &json!({})).await;
    let created = gateway
        .call(
            "POST",
            &format!("/restapis/{api}/stages"),
            Some(json!({
                "stageName": CACHED_STAGE,
                "deploymentId": deployment,
                "cacheClusterEnabled": true,
                "cacheClusterSize": "0.5",
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 from CreateStage, got {} with {:?}",
        created.status, created.body
    );
    let method_path = format!("/~1{CACHED_PART}/GET");
    let patched = gateway
        .call(
            "PATCH",
            &format!("/restapis/{api}/stages/{CACHED_STAGE}"),
            Some(json!({ "patchOperations": [
                {
                    "op": "replace",
                    "path": format!("{method_path}/caching/enabled"),
                    "value": "true",
                },
                {
                    "op": "replace",
                    "path": format!("{method_path}/caching/ttlInSeconds"),
                    "value": ttl_seconds.to_string(),
                },
            ]})),
        )
        .await;
    assert_eq!(
        patched.status, 200,
        "case {case:?}: expected 200 from UpdateStage, got {} with {:?}",
        patched.status, patched.body
    );
    let setting = &patched.body["methodSettings"][format!("~1{CACHED_PART}/GET")];
    assert_eq!(
        setting["cachingEnabled"],
        json!(true),
        "case {case:?}: expected the stage to report caching enabled for the method, got \
         {setting:?}"
    );
    assert_eq!(
        setting["cacheTtlInSeconds"],
        json!(ttl_seconds),
        "case {case:?}: expected the stage to report the time to live the patch set, got \
         {setting:?}"
    );
    settled_cluster(gateway, &api, CACHED_STAGE, case).await;
    api
}

/// `run` consecutive requests to `api`'s cached method, as the ids they carried.
///
/// Issued back to back with nothing waited out: the FIRST of them is the one whose integration is
/// performed, and every one after it is the cluster answering, which is what the caller asserts.
async fn run_of(gateway: &Gateway, case: &str, api: &str, run: usize) -> Vec<String> {
    let path = format!("/{CACHED_STAGE}/{CACHED_PART}");
    let mut ids = Vec::with_capacity(run);
    for round in 0..run {
        let answered = invoke(gateway, api, "GET", &path, &[]).await;
        let id = answered_id(&answered).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected request {round} of the run to be answered an id, got {} \
                 with {:?}",
                answered.status, answered.body
            )
        });
        ids.push(id);
    }
    ids
}

/// Assert `ids` is one id repeated, answering it.
fn settled_on(case: &str, what: &str, ids: &[String]) -> String {
    let first = ids
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected {what} to answer at least one request"))
        .clone();
    assert!(
        ids.iter().all(|id| *id == first),
        "case {case:?}: expected {what} to carry one id for all {} consecutive requests, got \
         {ids:?}",
        ids.len()
    );
    first
}

/// One row: what produced the held answer, the time to live the settings name, how many
/// consecutive requests one run is, and how many flushes are asked for back to back.
struct Row {
    case: &'static str,
    answered: Answered,
    /// Inside the published range of the setting
    /// (`MethodSetting$cacheTtlInSeconds`, 0..=3600): every row's is far longer than the
    /// whole suite runs for, so no answer here is one that aged out.
    ttl_seconds: i64,
    run: usize,
    flushes: usize,
}

const ROWS: &[Row] = &[
    Row {
        case: "a mock answer, held for five minutes, flushed once",
        answered: Answered::Mock,
        ttl_seconds: 300,
        run: 5,
        flushes: 1,
    },
    Row {
        case: "a mock answer, held for the longest span the setting takes, flushed twice back to \
               back",
        answered: Answered::Mock,
        ttl_seconds: 3_600,
        run: 3,
        flushes: 2,
    },
    Row {
        case: "a proxied backend answer, held for a quarter of an hour, flushed once",
        answered: Answered::Proxy,
        ttl_seconds: 900,
        run: 4,
        flushes: 1,
    },
    Row {
        case: "a proxied backend answer, held for five minutes, flushed twice back to back",
        answered: Answered::Proxy,
        ttl_seconds: 300,
        run: 3,
        flushes: 2,
    },
];

/// RULE: a flush takes the ENTRIES away and leaves the cluster caching, so the run of requests
/// after it settles on the answer its FIRST request earned.
#[tokio::test]
async fn a_flushed_cluster_holds_the_answer_the_next_request_earns() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        // One emulator per row: the apis, the cluster and what it holds are that row's own.
        let gateway = Gateway::new();
        let backend_uri = if row.answered == Answered::Proxy {
            let back = backend(&gateway, &format!("flushed-backend-{index}")).await;
            format!(
                "https://{host}/{BACKEND_STAGE}/{BACKEND_PART}",
                host = api_host(&back)
            )
        } else {
            String::new()
        };
        let api = cached_api(
            &gateway,
            case,
            &format!("flushed-cached-{index}"),
            row.answered,
            &backend_uri,
            row.ttl_seconds,
        )
        .await;

        // PRIMED: the first request's integration is performed and the ones after it are answered
        // from the entry it filled, so the run carries one id.
        let primed = run_of(&gateway, case, &api, row.run).await;
        let held = settled_on(case, "the primed cluster", &primed);

        // The flushes, each accepted 202 — asked for back to back where the row asks twice, which
        // is what a client that flushes again while a flush is outstanding does.
        for round in 0..row.flushes {
            let flushed = flush_cache(&gateway, &api, CACHED_STAGE).await;
            assert_eq!(
                flushed.status, 202,
                "case {case:?}: expected 202 from FlushStageCache (round {round}), got {} with \
                 {:?}",
                flushed.status, flushed.body
            );
        }

        // The cluster the flush emptied is one that is THERE: the stage reports the emptying while
        // it is outstanding, and the settled cluster once it is due — never a cluster that is
        // gone, still coming up or being torn down.
        let read = get_stage(&gateway, &api, CACHED_STAGE).await;
        let status = cluster_status(&read.body, case);
        assert!(
            status == CACHE_CLUSTER_FLUSH_IN_PROGRESS || status == CACHE_CLUSTER_AVAILABLE,
            "case {case:?}: expected the flushed cluster to report itself there \
             ({CACHE_CLUSTER_FLUSH_IN_PROGRESS} or {CACHE_CLUSTER_AVAILABLE}), got {status:?}"
        );

        // REFILLED: the entries the flush took away are gone, so the next request performs the
        // integration again — and the cluster holds what it answered, so the run after the flush
        // settles on that one NEW id from its first request on, with the entry's own time to live
        // nowhere near passing.
        let refreshed = run_of(&gateway, case, &api, row.run).await;
        let settled = settled_on(case, "the flushed cluster", &refreshed);
        assert_ne!(
            settled, held,
            "case {case:?}: expected the flushed cluster to send the next request to the \
             integration, so an id other than {held:?}"
        );

        // And the return to a settled cluster is the transition the clock then owes.
        polled_stage(
            &gateway,
            &api,
            CACHED_STAGE,
            CACHE_CLUSTER_AVAILABLE,
            "once the flush span has passed",
        )
        .await;
    }
}
