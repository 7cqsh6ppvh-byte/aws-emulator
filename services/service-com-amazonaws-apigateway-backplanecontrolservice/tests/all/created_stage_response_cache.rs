// SPDX-License-Identifier: CC0-1.0

//! The STAGE RESPONSE CACHE of a stage stood up by `CreateStage` against an existing
//! deployment, beside one a `CreateDeployment` named, over the whole trajectory a client
//! priming and then flushing that cache walks.
//!
//! RULE: a method whose stage settings enable caching, on a cluster that is up, is answered from
//! the entry the cluster holds rather than by performing its integration again ("Specifies
//! whether responses should be cached and returned for requests. A cache cluster must be enabled
//! on the stage for responses to be cached", `MethodSetting$cachingEnabled`) for as long as that
//! entry is held ("Specifies the time to live (TTL), in seconds, for cached responses",
//! `MethodSetting$cacheTtlInSeconds`) — whichever call created the stage and asked for its
//! cluster — and `FlushStageCache` drops that entry, so the next run settles on another answer
//! however much of the entry's time to live is left, while `FlushStageAuthorizersCache` empties
//! a different cache and leaves the response cache cluster `AVAILABLE`.
//!
//! What makes the hold OBSERVABLE is a backend that answers a FRESH value per request: the
//! backend api's integration response renders `$context.requestId`, the id API Gateway names each
//! request it answers by, so two reads of the backend never carry one value. A run of front-stage
//! responses carrying the SAME value therefore did not reach that backend.
//!
//! The rows differ along what the rule generalises over: which call created the stage and its
//! cluster (`CreateStage` naming a deployment, and a `CreateDeployment` that names the stage), the
//! time to live the settings name, and how many consecutive requests one run is.
//!
//! Every case drives the real wire path — requests through the multi-service router into the
//! mounted service, each api on its own `{rest-api-id}.execute-api.{region}.amazonaws.com` host —
//! and nothing waits a span out: every wait looks again for the CONDITION until a generous
//! deadline.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_apigateway_backplanecontrolservice::state::CACHE_CLUSTER_AVAILABLE;

use crate::execute_api_data_plane::{
    integration_response, invoke, json_template, method_response, put_integration, put_method,
    Invoked,
};
use crate::flush_stage_cache::{cluster_status, flush_cache};
use crate::rest_api_lifecycle::{create_api, resource_under, string_member, Gateway};
use crate::stage_lifecycle::get_stage;
use crate::stage_response_cache::settled_cluster;

/// How long a look-again wait keeps looking, and how long between two looks. Generous: nothing
/// here is timed, and the deadline is only what stops a test whose condition will never hold. It
/// is far below the time to live every row names, so a held answer is never one that aged out.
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

/// Which call created the front stage and asked for its cache cluster.
#[derive(Debug, Clone, Copy)]
enum StoodUpBy {
    /// `CreateStage`, naming a deployment a previous `CreateDeployment` made.
    CreateStage,
    /// `CreateDeployment`, which creates the stage it names.
    CreateDeployment,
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
    deployment_of(gateway, &api, &json!({ "stageName": BACKEND_STAGE })).await;
    api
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

/// The FRONT api: `GET /items` on an `HTTP_PROXY` integration addressing `backend_uri`, on a
/// [`FRONT_STAGE`] `stood_up` created with a cache cluster, whose settings then cache that method
/// for `ttl_seconds`. As the api id.
async fn front(
    gateway: &Gateway,
    case: &str,
    name: &str,
    stood_up: StoodUpBy,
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
        json!({ "type": "HTTP_PROXY", "httpMethod": "GET", "uri": backend_uri }),
    )
    .await;
    let cluster = json!({ "cacheClusterEnabled": true, "cacheClusterSize": "0.5" });
    match stood_up {
        StoodUpBy::CreateStage => {
            // The deployment the stage is to serve exists first; `CreateStage` names it and asks
            // for the cluster.
            let deployment = deployment_of(gateway, &api, &json!({})).await;
            let mut request = json!({ "stageName": FRONT_STAGE, "deploymentId": deployment });
            merge(&mut request, &cluster);
            let created = gateway
                .call("POST", &format!("/restapis/{api}/stages"), Some(request))
                .await;
            assert_eq!(
                created.status, 201,
                "case {case:?}: expected 201 from CreateStage, got {} with {:?}",
                created.status, created.body
            );
        }
        StoodUpBy::CreateDeployment => {
            let mut request = json!({ "stageName": FRONT_STAGE });
            merge(&mut request, &cluster);
            deployment_of(gateway, &api, &request).await;
        }
    }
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

/// `target` with every member of `extra` set on it.
fn merge(target: &mut Value, extra: &Value) {
    if let (Some(target), Some(source)) = (target.as_object_mut(), extra.as_object()) {
        for (member, value) in source {
            target.insert(member.clone(), value.clone());
        }
    }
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
            "case {case:?}: expected the front stage's cache cluster to settle on one answer for \
             {run} consecutive requests, last saw {} {:?} after {} request(s)",
            answered.status,
            answered.body,
            seen.len()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row: which call stood the stage up, the time to live its settings name, and how many
/// consecutive requests one run is.
type Row = (&'static str, StoodUpBy, i64, usize);

#[tokio::test]
async fn a_cached_stage_holds_its_backends_answer_until_a_flush_drops_it_however_it_was_created() {
    let rows: &[Row] = &[
        (
            "a stage CreateStage named, held for five minutes",
            StoodUpBy::CreateStage,
            300,
            5,
        ),
        (
            "a stage CreateStage named, held for an hour",
            StoodUpBy::CreateStage,
            3_600,
            3,
        ),
        (
            "a stage CreateDeployment named, held the same way",
            StoodUpBy::CreateDeployment,
            300,
            4,
        ),
    ];

    for (index, (case, stood_up, ttl_seconds, run)) in rows.iter().enumerate() {
        // One emulator per row: the apis, the cluster and what it holds are that row's own.
        let gateway = Gateway::new();
        let back = backend(&gateway, &format!("backend-made-{index}")).await;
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
            &format!("front-made-{index}"),
            *stood_up,
            &format!("https://{host}{backend_path}", host = api_host(&back)),
            *ttl_seconds,
        )
        .await;
        let front_path = format!("/{FRONT_STAGE}/{FRONT_PART}");

        let held = settled_run(&gateway, case, &front_api, &front_path, *run).await;
        assert!(
            !control.contains(&held),
            "case {case:?}: expected the entry to hold an answer of its own, got the control id \
             {held:?}"
        );

        // `FlushStageCache` "flushes a stage's cache": the entry it dropped is not served again,
        // so the stage settles on ANOTHER answer — with the entry's own time to live nowhere near
        // passing, since every row's TTL is far longer than this suite's whole deadline.
        let flushed = flush_cache(&gateway, &front_api, FRONT_STAGE).await;
        assert_eq!(
            flushed.status, 202,
            "case {case:?}: expected 202 from FlushStageCache, got {} with {:?}",
            flushed.status, flushed.body
        );
        let refreshed = settled_run(&gateway, case, &front_api, &front_path, *run).await;
        assert_ne!(
            refreshed, held,
            "case {case:?}: expected the flushed cluster to send the next request to the \
             integration, so an answer other than {held:?}"
        );

        // The flushed cluster settles back to `AVAILABLE` — a flush empties a cluster, it does
        // not take one away — and the AUTHORIZER cache is a different cache: flushing it is
        // accepted back to back and leaves the response cache cluster where it was.
        settled_cluster(&gateway, &front_api, FRONT_STAGE, case).await;
        for round in 0..2 {
            let authorizers = gateway
                .call(
                    "DELETE",
                    &format!("/restapis/{front_api}/stages/{FRONT_STAGE}/cache/authorizers"),
                    None,
                )
                .await;
            assert_eq!(
                authorizers.status, 202,
                "case {case:?}: expected 202 from FlushStageAuthorizersCache (round {round}), got \
                 {} with {:?}",
                authorizers.status, authorizers.body
            );
        }
        let read = get_stage(&gateway, &front_api, FRONT_STAGE).await;
        assert_eq!(
            cluster_status(&read.body, case),
            CACHE_CLUSTER_AVAILABLE,
            "case {case:?}: expected the response cache cluster left where it was, got {:?}",
            read.body
        );
    }
}
