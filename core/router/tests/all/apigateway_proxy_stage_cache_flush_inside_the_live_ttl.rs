// SPDX-License-Identifier: CC0-1.0

//! What a deployed REST stage with a CACHE CLUSTER serves for a method whose answers are
//! DIFFERENT every time the integration is performed, and what the two cache flushes make of
//! it.
//!
//! RULE: a method whose stage settings enable caching, on a cluster that is up, is answered
//! from the entry the cluster holds for the call rather than by performing its integration
//! again ("Specifies whether responses should be cached and returned for requests. A cache
//! cluster must be enabled on the stage for responses to be cached",
//! `MethodSetting$cachingEnabled`), for as long as that entry is held ("Specifies the time to
//! live (TTL), in seconds, for cached responses", `MethodSetting$cacheTtlInSeconds`) — so a run
//! of identical requests carries ONE answer, whatever the integration would answer now.
//! `FlushStageCache` "flushes a stage's cache", so the entry it dropped is not served again
//! however much of its time to live is left, and the stage settles back on an `AVAILABLE`
//! cluster ([`CacheClusterStatus`]); `FlushStageAuthorizersCache` empties a different cache and
//! leaves that cluster where it was.
//!
//! What makes the hold OBSERVABLE here is a backend that answers a FRESH value per request: the
//! backend api's `MOCK` method renders `$context.requestId`, the id API Gateway names each
//! request it answers by, so two reads of the backend stage never carry one value. A run of
//! front-stage responses carrying the SAME value therefore did not reach that backend, and one
//! carrying a value no held entry could have is the integration performed afresh. Nothing of
//! either api is rewritten to tell the two apart, which is what lets the same rows read the
//! post-flush refresh inside a time to live that is still live.
//!
//! Only this target reaches the trajectory: the front stage's integration addresses an endpoint
//! of the ASSEMBLED emulator, so the request is carried through the router every service is
//! mounted in rather than through one crate's own service.
//!
//! The rows differ along what the rule generalises over: the integration type that produced the
//! held answer (`HTTP_PROXY`, whose backend answer IS the method response, and the non-proxy
//! `HTTP` type, whose answer the integration's own responses map), the form the integration
//! names the backend stage by and the form the CLIENT dials each stage at (the api's own
//! `execute-api` invoke host, and the prefixed path-style address this emulator announces for a
//! client that resolves no AWS host), the time to live the stage's settings name, and how many
//! consecutive requests one run is.
//!
//! Nothing here waits a span out or reads a clock to decide an outcome: every wait looks again
//! for the CONDITION — a cluster reporting `AVAILABLE`, a run of requests settling on one
//! answer — until a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above the size the sibling router suites use: assembling the router costs
/// stack.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call here is signed for, and so the Region of each api's own invoke host.
const REGION: &str = "us-east-1";

/// The resource and the stage of the BACKEND api, whose `MOCK` method answers the id of the
/// request it answered.
const BACKEND_PART: &str = "count";
const BACKEND_STAGE: &str = "b";

/// The resource and the stage of the FRONT api, whose method integrates with that stage.
const FRONT_PART: &str = "items";
const FRONT_STAGE: &str = "prod";

/// The cache cluster the front stage asks for, and the statuses one reports
/// (`CacheClusterStatus`).
const CACHE_CLUSTER_SIZE: &str = "0.5";
const CACHE_CLUSTER_AVAILABLE: &str = "AVAILABLE";

/// How long a look-again wait keeps looking, and how long between two looks. Generous on
/// purpose: everything waited for happens in this process, so a loaded host does not decide the
/// outcome. It is far below the time to live every flushed row names, so a refreshed answer is
/// never one that aged out.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// The endpoint a client on the machine this emulator runs on really dials, which is the host of
/// the path-style address this emulator announces a stage at.
const LOCAL_ENDPOINT: &str = "localhost:9297";

/// The reserved path prefix that address carries ahead of the api id:
/// `/_aws/execute-api/{api-id}/{stage}/{resource-path}`.
const DATA_PLANE_PREFIX: &str = "/_aws/execute-api";

/// The member the backend's integration response renders the id of the request it answered
/// into, and the member every answer this suite reads is keyed by.
const ID_MEMBER: &str = "reqId";

/// The backend's response template: the id API Gateway named the request it answered by, which
/// is a fresh value per request.
const BACKEND_TEMPLATE: &str = r#"{"reqId":"$context.requestId"}"#;

/// One answered request: its status and its body verbatim.
struct Answered {
    status: u16,
    body: Bytes,
}

impl Answered {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn summary(&self) -> String {
        format!("{} {}", self.status, self.text())
    }

    /// The id the answer carries, or `None` for an answer that carries none — a refusal, or a
    /// body that is not the object the backend renders.
    fn id(&self) -> Option<String> {
        if self.status != 200 {
            return None;
        }
        self.json()
            .get(ID_MEMBER)
            .and_then(Value::as_str)
            .map(str::to_string)
    }
}

/// The emulator as it is ASSEMBLED, on one engine: both apis, the stage cache and the
/// integration that carries one stage's request to another are API Gateway's, reached through
/// the router every service is mounted in.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<::engine::InMemoryEngine> = Arc::new(::engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification belongs to the emulator, not to this check: a control-plane call
    // carries a credential scope so the router can name the target service, and an invoke of a
    // published stage URL carries none, as a client of an open method sends none.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes a
/// control-plane call. The signature itself is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> Answered {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    Answered {
        status: parts.status.as_u16(),
        body,
    }
}

/// One API Gateway control-plane call that has to answer `expected`.
async fn apigw(
    router: &MultiServiceRouter,
    what: &str,
    method: &str,
    path: &str,
    request: Option<Value>,
    expected: u16,
) -> Value {
    let payload = request.map(|value| value.to_string()).unwrap_or_default();
    let answered = dispatch(
        router,
        method,
        &format!("apigateway.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("apigateway")),
        ],
        Bytes::from(payload),
    )
    .await;
    assert_eq!(
        answered.status, expected,
        "setup {what:?}: expected HTTP {expected} from {method} {path}, got {}",
        answered.summary()
    );
    answered.json()
}

/// The api's own invoke host, which is the endpoint `RestApi$disableExecuteApiEndpoint`
/// documents ("clients can invoke your API with the default
/// `https://{api_id}.execute-api.{region}.amazonaws.com` endpoint").
fn execute_api_host(api: &str) -> String {
    format!("{api}.execute-api.{REGION}.amazonaws.com")
}

/// One request to a deployed stage, carrying no credential at all, as a client of an open
/// method sends none.
async fn invoke(router: &MultiServiceRouter, at: &Dialled) -> Answered {
    dispatch(
        router,
        "GET",
        &at.host,
        &at.path,
        &[("accept", "application/json")],
        Bytes::new(),
    )
    .await
}

/// The host and path one stage of one api is reached at, in the form a row addresses it.
struct Dialled {
    host: String,
    path: String,
}

impl Dialled {
    /// The whole address, as the `uri` of an integration naming this stage spells it.
    fn url(&self) -> String {
        format!("https://{host}{path}", host = self.host, path = self.path)
    }
}

/// Where `part` of `stage` of `api` is reached, in the addressing `how` names: this data plane
/// publishes a stage at both, so a client dials either and an integration names either.
fn addressed(api: &str, stage: &str, part: &str, how: Addressing) -> Dialled {
    match how {
        Addressing::ExecuteApiHost => Dialled {
            host: execute_api_host(api),
            path: format!("/{stage}/{part}"),
        },
        Addressing::AnnouncedPath => Dialled {
            host: LOCAL_ENDPOINT.to_string(),
            path: format!("{DATA_PLANE_PREFIX}/{api}/{stage}/{part}"),
        },
    }
}

/// A required string member of a response body.
fn member(what: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup {what:?}: no {name:?} in {body}"))
        .to_string()
}

/// Look at `host``path` until `run` consecutive requests all carry ONE id, and answer that id.
///
/// This is what a client priming a cache observes: the first request fills the entry and the
/// ones after it are answered from it, so the run settles. A run that never settles is a stage
/// performing its integration for every request, which is what the deadline reports.
async fn settled_run(
    router: &MultiServiceRouter,
    case: &str,
    what: &str,
    at: &Dialled,
    run: usize,
) -> String {
    let deadline = Instant::now() + BUDGET;
    let mut seen: Vec<String> = Vec::new();
    loop {
        let answered = invoke(router, at).await;
        match answered.id() {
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
             requests, last saw {last} after {count} request(s)",
            last = answered.summary(),
            count = seen.len()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Look at the front stage until its cache cluster reports `AVAILABLE`, which is what "a cache
/// cluster must be enabled on the stage for responses to be cached" needs of it: a cluster
/// still coming up, or one being flushed, caches nothing. Answers the stage as it read then.
async fn settled_cluster(router: &MultiServiceRouter, case: &str, what: &str, api: &str) -> Value {
    let deadline = Instant::now() + BUDGET;
    loop {
        let stage = read_stage(router, api).await;
        let status = cluster_status(&stage);
        if status == CACHE_CLUSTER_AVAILABLE {
            return stage;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the cache cluster {what} to report \
             {CACHE_CLUSTER_AVAILABLE}, last saw {status:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `GetStage` of the front stage.
async fn read_stage(router: &MultiServiceRouter, api: &str) -> Value {
    apigw(
        router,
        "GetStage",
        "GET",
        &format!("/restapis/{api}/stages/{FRONT_STAGE}"),
        None,
        200,
    )
    .await
}

/// The `cacheClusterStatus` a stage body reports.
fn cluster_status(stage: &Value) -> String {
    stage
        .get("cacheClusterStatus")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The BACKEND api: `GET /count` on a `MOCK` integration — "for testing without actually
/// invoking the backend" (`IntegrationType`) — whose integration response renders the id of the
/// request it answered, deployed to [`BACKEND_STAGE`]. Answers its api id.
async fn backend(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = apigw(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": name, "endpointConfiguration": { "types": ["REGIONAL"] } })),
        201,
    )
    .await;
    let api = member(case, &created, "id");
    let root = member(case, &created, "rootResourceId");
    let resource = apigw(
        router,
        "CreateResource",
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": BACKEND_PART })),
        201,
    )
    .await;
    let resource = member(case, &resource, "id");
    let method = format!("/restapis/{api}/resources/{resource}/methods/GET");
    apigw(
        router,
        "PutMethod",
        "PUT",
        &method,
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegration",
        "PUT",
        &format!("{method}/integration"),
        Some(json!({
            "type": "MOCK",
            "requestTemplates": { "application/json": "{\"statusCode\":200}" },
        })),
        201,
    )
    .await;
    apigw(
        router,
        "PutMethodResponse",
        "PUT",
        &format!("{method}/responses/200"),
        Some(json!({})),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegrationResponse",
        "PUT",
        &format!("{method}/integration/responses/200"),
        Some(json!({
            "selectionPattern": "",
            "responseTemplates": { "application/json": BACKEND_TEMPLATE },
        })),
        201,
    )
    .await;
    apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": BACKEND_STAGE })),
        201,
    )
    .await;
    api
}

/// The FRONT api: `GET /items` on an integration of `kind` addressing `backend_uri`, deployed to
/// [`FRONT_STAGE`] with a cache cluster whose settings cache that method for `ttl_seconds`.
/// Answers its api id.
async fn front(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    kind: Integration,
    backend_uri: &str,
    ttl_seconds: u32,
) -> String {
    let created = apigw(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": name, "endpointConfiguration": { "types": ["REGIONAL"] } })),
        201,
    )
    .await;
    let api = member(case, &created, "id");
    let root = member(case, &created, "rootResourceId");
    let resource = apigw(
        router,
        "CreateResource",
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": FRONT_PART })),
        201,
    )
    .await;
    let resource = member(case, &resource, "id");
    let method = format!("/restapis/{api}/resources/{resource}/methods/GET");
    apigw(
        router,
        "PutMethod",
        "PUT",
        &method,
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegration",
        "PUT",
        &format!("{method}/integration"),
        // `integrationHttpMethod` travels on the wire under the integration record's own member
        // name (`PutIntegration$integrationHttpMethod` carries `jsonName: httpMethod`), which
        // is the verb the backend is called with.
        Some(json!({
            "type": kind.declared(),
            "httpMethod": "GET",
            "uri": backend_uri,
        })),
        201,
    )
    .await;
    // A PROXY integration maps nothing — "the client request passed through as-is"
    // (`IntegrationType`) — so it declares neither a method response nor an integration
    // response; the non-proxy type's answer is mapped by the response its `selectionPattern`
    // selects onto the method response it declares.
    if kind == Integration::Mapped {
        apigw(
            router,
            "PutMethodResponse",
            "PUT",
            &format!("{method}/responses/200"),
            Some(json!({})),
            201,
        )
        .await;
        apigw(
            router,
            "PutIntegrationResponse",
            "PUT",
            &format!("{method}/integration/responses/200"),
            Some(json!({ "selectionPattern": "" })),
            201,
        )
        .await;
    }
    let deployment = apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        None,
        201,
    )
    .await;
    let deployment = member(case, &deployment, "id");
    apigw(
        router,
        "CreateStage",
        "POST",
        &format!("/restapis/{api}/stages"),
        Some(json!({
            "stageName": FRONT_STAGE,
            "deploymentId": deployment,
            "cacheClusterEnabled": true,
            "cacheClusterSize": CACHE_CLUSTER_SIZE,
        })),
        201,
    )
    .await;
    let patched = apigw(
        router,
        "UpdateStage",
        "PATCH",
        &format!("/restapis/{api}/stages/{FRONT_STAGE}"),
        Some(json!({
            "patchOperations": [
                {
                    "op": "replace",
                    "path": format!("/~1{FRONT_PART}/GET/caching/enabled"),
                    "value": "true",
                },
                {
                    "op": "replace",
                    "path": format!("/~1{FRONT_PART}/GET/caching/ttlInSeconds"),
                    "value": ttl_seconds.to_string(),
                },
            ],
        })),
        200,
    )
    .await;
    // The settings the patch wrote are what the stage reports for that method: the key is the
    // method path the pointer SPELLED, which is the pointer above with its own leading
    // separator dropped.
    let setting = patched
        .get("methodSettings")
        .and_then(|settings| settings.get(format!("~1{FRONT_PART}/GET")))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        setting.get("cachingEnabled").and_then(Value::as_bool),
        Some(true),
        "case {case:?}: expected the stage to report caching enabled for the method, got \
         {setting:?}"
    );
    assert_eq!(
        setting.get("cacheTtlInSeconds").and_then(Value::as_i64),
        Some(i64::from(ttl_seconds)),
        "case {case:?}: expected the stage to report the time to live the patch set, got \
         {setting:?}"
    );
    api
}

/// `FlushStageCache` of the front stage, which "flushes a stage's cache": `202`.
async fn flush_cache(router: &MultiServiceRouter, case: &str, api: &str) {
    apigw(
        router,
        &format!("{case}: FlushStageCache"),
        "DELETE",
        &format!("/restapis/{api}/stages/{FRONT_STAGE}/cache/data"),
        None,
        202,
    )
    .await;
}

/// `FlushStageAuthorizersCache` of the front stage: a different cache, also `202`.
async fn flush_authorizers_cache(router: &MultiServiceRouter, case: &str, api: &str) {
    apigw(
        router,
        &format!("{case}: FlushStageAuthorizersCache"),
        "DELETE",
        &format!("/restapis/{api}/stages/{FRONT_STAGE}/cache/authorizers"),
        None,
        202,
    )
    .await;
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

/// How a row's integration names the backend stage it addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Addressing {
    /// The api's own `execute-api` invoke host.
    ExecuteApiHost,
    /// The prefixed path-style address this emulator announces for a client that resolves no AWS
    /// host.
    AnnouncedPath,
}

/// One row: the case, the integration that fills the entry, how it addresses the backend, how
/// the CLIENT addresses each stage, the time to live the stage's settings name, and how many
/// consecutive requests one run is.
struct Row {
    case: &'static str,
    integration: Integration,
    addressing: Addressing,
    dialled: Addressing,
    ttl_seconds: u32,
    run: usize,
}

const ROWS: &[Row] = &[
    Row {
        case: "a proxy integration's answer held on the backend's own invoke host",
        integration: Integration::Proxy,
        addressing: Addressing::ExecuteApiHost,
        dialled: Addressing::ExecuteApiHost,
        ttl_seconds: 300,
        run: 5,
    },
    Row {
        case: "a proxy integration's answer held on the announced path address",
        integration: Integration::Proxy,
        addressing: Addressing::AnnouncedPath,
        dialled: Addressing::AnnouncedPath,
        ttl_seconds: 3_600,
        run: 3,
    },
    Row {
        case: "a non-proxy integration's answer held the same way",
        integration: Integration::Mapped,
        addressing: Addressing::ExecuteApiHost,
        dialled: Addressing::AnnouncedPath,
        ttl_seconds: 900,
        run: 4,
    },
];

/// RULE: a method the stage's settings cache, on a cluster that is up, is answered from the
/// entry the cluster holds — so a run of identical requests carries one answer however many
/// fresh ones its integration would produce — and `FlushStageCache` drops that entry, so the
/// next run carries another answer with the entry's own time to live still live, after which
/// the cluster is `AVAILABLE` again and `FlushStageAuthorizersCache` leaves it there.
#[test]
fn a_cached_stage_settles_on_one_answer_until_a_flush_drops_the_entry() {
    std::thread::Builder::new()
        .name("apigateway-proxy-stage-cache-flush".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            // The MULTI-THREADED flavour the emulator serves on (`core/router/src/main.rs`),
            // because one request to the front stage drives a nested in-process request to the
            // backend stage.
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
                .expect("build a multi-thread runtime");
            runtime.block_on(suite());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread must not panic");
}

async fn suite() {
    for (index, row) in ROWS.iter().enumerate() {
        // One emulator per row: the apis, the cluster and what it holds are that row's own.
        let router = emulator();
        let case = row.case;

        // 1. The backend, and the proof that reading it twice never carries one id: every
        //    request it answers is named by an id of its own, so an identical run at the front
        //    cannot be the backend answering twice.
        let backend_api = backend(&router, case, &format!("proxy-cache-backend-{index}")).await;
        let backend_at = addressed(&backend_api, BACKEND_STAGE, BACKEND_PART, row.dialled);
        let mut control: Vec<String> = Vec::new();
        for round in 0..2 {
            let answered = invoke(&router, &backend_at).await;
            let id = answered.id().unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the backend stage to answer an id (round {round}), \
                     got {}",
                    answered.summary()
                )
            });
            control.push(id);
        }
        assert_ne!(
            control[0], control[1],
            "case {case:?}: expected the backend stage to answer a fresh id per request, got \
             {control:?}"
        );

        // 2. The front stage, whose integration addresses that stage and whose settings cache
        //    the method, on a cluster that has come up.
        let backend_uri =
            addressed(&backend_api, BACKEND_STAGE, BACKEND_PART, row.addressing).url();
        let front_api = front(
            &router,
            case,
            &format!("proxy-cache-front-{index}"),
            row.integration,
            &backend_uri,
            row.ttl_seconds,
        )
        .await;
        settled_cluster(&router, case, "the front stage asked for", &front_api).await;
        let front_at = addressed(&front_api, FRONT_STAGE, FRONT_PART, row.dialled);

        // 3. The run of requests the cluster answers: one id, for as many consecutive requests
        //    as the row asks.
        let held = settled_run(
            &router,
            case,
            "the front stage's cache cluster",
            &front_at,
            row.run,
        )
        .await;
        assert!(
            !control.contains(&held),
            "case {case:?}: expected the entry to hold an answer of its own, got the control \
             id {held:?}"
        );

        // 4. The flush drops it, so the stage settles on ANOTHER answer — with the entry's own
        //    time to live nowhere near passing, since every row's TTL is far longer than this
        //    suite's whole deadline.
        flush_cache(&router, case, &front_api).await;
        let refreshed = settled_run(
            &router,
            case,
            "the front stage after the flush",
            &front_at,
            row.run,
        )
        .await;
        assert_ne!(
            refreshed, held,
            "case {case:?}: expected the flushed cluster to send the next request to the \
             integration, so an answer other than {held:?}"
        );

        // 5. The cluster settles back on `AVAILABLE`, and the AUTHORIZER cache — a different
        //    cache — is flushed back to back without disturbing it.
        settled_cluster(&router, case, "after the flush", &front_api).await;
        for round in 0..2 {
            flush_authorizers_cache(&router, case, &front_api).await;
            let status = cluster_status(&read_stage(&router, &front_api).await);
            assert_eq!(
                status, CACHE_CLUSTER_AVAILABLE,
                "case {case:?}: expected the response cache cluster to stay \
                 {CACHE_CLUSTER_AVAILABLE} across an authorizers-cache flush (round {round}), \
                 got {status:?}"
            );
        }

        // 6. And what the cluster holds now is held: the run after the authorizer flushes is
        //    the answer the refreshed entry carries, not a fresh one.
        let after = settled_run(
            &router,
            case,
            "the front stage once both authorizer flushes have been answered",
            &front_at,
            row.run,
        )
        .await;
        assert_eq!(
            after, refreshed,
            "case {case:?}: expected the entry the response cluster holds to outlive an \
             authorizers-cache flush, so {refreshed:?}"
        );
    }
}
