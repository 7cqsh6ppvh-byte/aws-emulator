// SPDX-License-Identifier: CC0-1.0

//! The STAGE RESPONSE CACHE over a method whose integration names ANOTHER DEPLOYED STAGE of
//! this emulator, whose answers differ on every request.
//!
//! RULE: a method whose stage settings enable caching, on a cluster that is up, is answered from
//! the entry the cluster holds rather than by performing its integration again ("Specifies
//! whether responses should be cached and returned for requests. A cache cluster must be enabled
//! on the stage for responses to be cached", `MethodSetting$cachingEnabled`) for as long as that
//! entry is held ("Specifies the time to live (TTL), in seconds, for cached responses",
//! `MethodSetting$cacheTtlInSeconds`) — whatever produced that answer, a backend included — and
//! `FlushStageCache` drops it, so the next request performs the integration again however much
//! of the entry's time to live is left.
//!
//! The sibling `stage_response_cache` suite reads that rule over a `MOCK` and over an `AWS`
//! service integration; this one reads it where the answer comes from an HTTP ENDPOINT of this
//! emulator — the invoke URL of a second api's deployed stage — which is the one case whose
//! answer is a whole response of this same data plane.
//!
//! What makes the hold OBSERVABLE is a backend that answers a FRESH value per request: the
//! backend api's integration response renders `$context.requestId`, the id API Gateway names each
//! request it answers by, so two reads of the backend stage never carry one value. A run of
//! front-stage responses carrying the SAME value therefore did not reach that backend. Nothing of
//! either api is rewritten, which is what lets the same rows read the post-flush refresh with the
//! entry's own time to live still live.
//!
//! The rows differ along what the rule generalises over: the integration type that produced the
//! held answer (`HTTP_PROXY`, whose backend answer IS the method response, and the non-proxy
//! `HTTP` type, whose answer the integration's own responses map), the time to live the stage's
//! settings name, and how many consecutive requests one run is.
//!
//! Every case drives the real wire path — requests through the multi-service router into the
//! mounted service, each api on its own `{rest-api-id}.execute-api.{region}.amazonaws.com` host —
//! and nothing waits a span out: every wait looks again for the CONDITION until a generous
//! deadline.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::execute_api_data_plane::{
    integration_response, invoke, json_template, method_response, put_integration, put_method,
    Invoked,
};
use crate::flush_stage_cache::flush_cache;
use crate::rest_api_lifecycle::{create_api, resource_under, Gateway};
use crate::stage_response_cache::settled_cluster;

/// How long a look-again wait keeps looking, and how long between two looks. Generous: nothing
/// here is timed, and the deadline is only what stops a test whose condition will never hold. It
/// is far below the time to live every row names, so a refreshed answer is never one that aged
/// out.
const WAIT: Duration = Duration::from_secs(30);
const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// The region both invoke hosts are addressed in; any region is served.
const REGION: &str = "us-east-1";

/// The stage and the resource of the BACKEND api, and of the FRONT api.
const BACKEND_STAGE: &str = "b";
const BACKEND_PART: &str = "count";
const FRONT_STAGE: &str = "prod";
const FRONT_PART: &str = "items";

/// The member the backend renders the id of the request it answered into.
const ID_MEMBER: &str = "reqId";

/// The backend's response template: the id API Gateway named the request it answered by, which is
/// a fresh value per request.
const BACKEND_TEMPLATE: &str = r#"{"reqId":"$context.requestId"}"#;

/// The api's own invoke host, which is the address the data plane is reached by.
fn api_host(api: &str) -> String {
    format!("{api}.execute-api.{REGION}.amazonaws.com")
}

/// The id an answered invoke carries, or `None` for an answer that carries none — a refusal, or a
/// body that is not the object the backend renders.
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

/// Which integration type produced the answer the cluster holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Integration {
    /// `HTTP_PROXY`: the backend's answer IS the method response, mapped by nothing.
    Proxy,
    /// `HTTP`: the backend's answer is mapped by the integration's own responses.
    Mapped,
}

impl Integration {
    fn declared(self) -> &'static str {
        match self {
            Self::Proxy => "HTTP_PROXY",
            Self::Mapped => "HTTP",
        }
    }
}

/// The BACKEND api: `GET /count` on a `MOCK` integration — "for testing without actually
/// invoking the backend" (`IntegrationType`) — whose integration response renders the id of the
/// request it answered, deployed to [`BACKEND_STAGE`]. As the api id.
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
            "responseTemplates": json_template(BACKEND_TEMPLATE),
        }),
    )
    .await;
    deploy_stage(gateway, &api, BACKEND_STAGE, &json!({})).await;
    api
}

/// The FRONT api: `GET /items` on an integration of `kind` addressing `backend_uri`, deployed to
/// [`FRONT_STAGE`] with a cache cluster, whose settings then cache that method for `ttl_seconds`.
/// As the api id.
async fn front(
    gateway: &Gateway,
    case: &str,
    name: &str,
    kind: Integration,
    backend_uri: &str,
    ttl_seconds: i64,
) -> String {
    let (api, root) = create_api(gateway, name).await;
    let resource = resource_under(gateway, &api, &root, FRONT_PART).await;
    put_method(
        gateway,
        &api,
        &resource,
        "GET",
        json!({ "authorizationType": "NONE" }),
    )
    .await;
    // `integrationHttpMethod` travels on the wire under the integration record's own member name
    // (`PutIntegration$integrationHttpMethod` carries `jsonName: httpMethod`), which is the verb
    // the backend is called with.
    put_integration(
        gateway,
        &api,
        &resource,
        "GET",
        json!({ "type": kind.declared(), "httpMethod": "GET", "uri": backend_uri }),
    )
    .await;
    // A PROXY integration maps nothing — "the client request passed through as-is"
    // (`IntegrationType`) — so it declares neither a method response nor an integration
    // response; the non-proxy type's answer is mapped by the response its `selectionPattern`
    // selects onto the method response it declares.
    if kind == Integration::Mapped {
        method_response(gateway, &api, &resource, "GET", "200", json!({})).await;
        integration_response(
            gateway,
            &api,
            &resource,
            "GET",
            "200",
            json!({ "selectionPattern": "" }),
        )
        .await;
    }
    deploy_stage(
        gateway,
        &api,
        FRONT_STAGE,
        &json!({ "cacheClusterEnabled": true, "cacheClusterSize": "0.5" }),
    )
    .await;
    let method_path = format!("/~1{FRONT_PART}/GET");
    let patched = gateway
        .call(
            "PATCH",
            &format!("/restapis/{api}/stages/{FRONT_STAGE}"),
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
    // The settings the patch wrote are what the stage reports for that method, under the method
    // path the pointer SPELLED — the pointer above with its own leading separator dropped.
    let setting = &patched.body["methodSettings"][format!("~1{FRONT_PART}/GET")];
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
    settled_cluster(gateway, &api, FRONT_STAGE, case).await;
    api
}

/// `CreateDeployment` of `api` to `stage`, carrying `extra` (the cache members a front stage
/// asks for), asserting the modelled 201.
async fn deploy_stage(gateway: &Gateway, api: &str, stage: &str, extra: &Value) {
    let mut request = json!({ "stageName": stage });
    if let (Some(target), Some(source)) = (request.as_object_mut(), extra.as_object()) {
        for (member, value) in source {
            target.insert(member.clone(), value.clone());
        }
    }
    let created = gateway
        .call(
            "POST",
            &format!("/restapis/{api}/deployments"),
            Some(request),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "case CreateDeployment({api} -> {stage}): expected 201, got {} with {:?}",
        created.status, created.body
    );
}

/// Invoke `api`'s stage at `path` until `run` consecutive requests all carry ONE id, and answer
/// that id.
///
/// This is what a client priming a cache observes: the first request fills the entry and the ones
/// after it are answered from it, so the run settles. A run that never settles is a stage
/// performing its integration for every request, which is what the deadline reports.
async fn settled_run(
    gateway: &Gateway,
    case: &str,
    what: &str,
    api: &str,
    path: &str,
    run: usize,
) -> String {
    let deadline = Instant::now() + WAIT;
    let mut seen: Vec<String> = Vec::new();
    loop {
        let answered = invoke(gateway, api, "GET", path, &[]).await;
        match answered_id(&answered) {
            Some(id) => seen.push(id),
            None => seen.clear(),
        }
        if let Some(tail) = seen.len().checked_sub(run) {
            let recent = &seen[tail..];
            if recent.iter().all(|id| id == &recent[0]) {
                return recent[0].clone();
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what} to settle on one answer for {run} consecutive \
             requests, last saw {} {:?} after {} request(s)",
            answered.status,
            answered.body,
            seen.len()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row: the integration that fills the entry, the time to live the settings name, and how
/// many consecutive requests one run is.
type Row = (&'static str, Integration, i64, usize);

#[tokio::test]
async fn a_cached_stage_holds_its_backends_answer_until_a_flush_drops_it() {
    let rows: &[Row] = &[
        (
            "a proxy integration's answer, held for five minutes",
            Integration::Proxy,
            300,
            5,
        ),
        (
            "a proxy integration's answer, held for an hour",
            Integration::Proxy,
            3_600,
            3,
        ),
        (
            "a non-proxy integration's answer, held the same way",
            Integration::Mapped,
            900,
            4,
        ),
    ];

    for (index, (case, kind, ttl_seconds, run)) in rows.iter().enumerate() {
        // One emulator per row: the apis, the cluster and what it holds are that row's own.
        let gateway = Gateway::new();
        let back = backend(&gateway, &format!("backend-cache-{index}")).await;
        let backend_path = format!("/{BACKEND_STAGE}/{BACKEND_PART}");

        // The control: reading the backend twice never carries one id, so an identical run at
        // the front cannot be the backend answering twice.
        let mut control: Vec<String> = Vec::new();
        for round in 0..2 {
            let answered = invoke(&gateway, &back, "GET", &backend_path, &[]).await;
            let id = answered_id(&answered).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the backend stage to answer an id (round {round}), \
                     got {} with {:?}",
                    answered.status, answered.body
                )
            });
            control.push(id);
        }
        assert_ne!(
            control[0], control[1],
            "case {case:?}: expected the backend stage to answer a fresh id per request, got \
             {control:?}"
        );

        let front_api = front(
            &gateway,
            case,
            &format!("front-cache-{index}"),
            *kind,
            &format!("https://{host}{backend_path}", host = api_host(&back)),
            *ttl_seconds,
        )
        .await;
        let front_path = format!("/{FRONT_STAGE}/{FRONT_PART}");

        // The run of requests the cluster answers: one id, for as many consecutive requests as
        // the row asks.
        let held = settled_run(
            &gateway,
            case,
            "the front stage's cache cluster",
            &front_api,
            &front_path,
            *run,
        )
        .await;
        assert!(
            !control.contains(&held),
            "case {case:?}: expected the entry to hold an answer of its own, got the control id \
             {held:?}"
        );

        // The flush drops it, so the stage settles on ANOTHER answer — with the entry's own time
        // to live nowhere near passing, since every row's TTL is far longer than this suite's
        // whole deadline.
        let flushed = flush_cache(&gateway, &front_api, FRONT_STAGE).await;
        assert_eq!(
            flushed.status, 202,
            "case {case:?}: expected 202 from FlushStageCache, got {} with {:?}",
            flushed.status, flushed.body
        );
        let refreshed = settled_run(
            &gateway,
            case,
            "the front stage after the flush",
            &front_api,
            &front_path,
            *run,
        )
        .await;
        assert_ne!(
            refreshed, held,
            "case {case:?}: expected the flushed cluster to send the next request to the \
             integration, so an answer other than {held:?}"
        );
    }
}
