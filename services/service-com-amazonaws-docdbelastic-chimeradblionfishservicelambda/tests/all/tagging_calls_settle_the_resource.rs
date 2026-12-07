// SPDX-License-Identifier: CC0-1.0

//! The ARN-addressed tagging calls settle the resource record they resolve.
//!
//! The rule these suites assert: **every call that resolves a resource record out of
//! this service's store completes, on that record, the status transition it has been
//! owed since the call that started it answered** — the settled status is owed whether
//! or not anybody looked — **so which call a client happens to make never decides what
//! status the next call it makes meets.** The tagging calls reach a record by ARN alone,
//! so they pay that debt exactly as the cluster and snapshot reads do; only the calls
//! that ACT on the resource's lifecycle hold the transient status for a span, so that
//! two overlapping changes have a decided outcome.
//!
//! The rows span what the rule generalises over: which tagging call resolves the record
//! (`ListTagsForResource`, `TagResource`, `UntagResource`), which transition is in
//! flight when it resolves it (a stop, a restart, a modification), and which KIND of
//! taggable resource it names (an elastic cluster, a cluster snapshot). The recorded
//! case — a stop, then a tag listing, then a start — is one row of it.
//!
//! Each suite in this crate carries its own request harness (see
//! `all/cluster_lifecycle.rs`): the helpers below are the local copy rather than a second
//! implementation of anything the service owns.

use serde_json::{json, Map, Value};
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::state;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;
use std::time::Duration;

/// The region every suite here signs with.
const REGION: &str = "us-west-2";

/// A SigV4 `Authorization` header for this service in [`REGION`].
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/docdb-elastic/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One emulator: the shared engine plus a router carrying only this service. The engine
/// is handed back too, because the suites read the stored record the handlers write.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// Percent-encode one `@httpLabel` value, the way an AWS SDK does: a label is a single
/// path segment and an ARN carries both `:` and `/`, so neither may survive raw.
fn label(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Send one request and return its status and parsed JSON body (`Value::Null` when the
/// body is empty).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://docdb-elastic.{REGION}.amazonaws.com{path}"))
        .header("host", format!("docdb-elastic.{REGION}.amazonaws.com"))
        .header("authorization", authorization())
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "{method} {path}: body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// Create one cluster, carrying the tag the untagging row removes, and return its
/// `clusterArn` without waiting for it to settle.
async fn create_cluster(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let body = json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": 2,
        "tags": one_tag(),
    });
    let (status, response) = call(router, "POST", "/cluster", Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {response}"))
        .to_string()
}

/// The one tag key the tagging rows write and remove.
const TAG_KEY: &str = "Project";

/// The tag map a tagging write carries: the single key above, so the write the row makes
/// is the same whichever resource it names.
fn one_tag() -> Value {
    let mut object = Map::new();
    object.insert(TAG_KEY.to_string(), Value::String("lionfish".to_string()));
    Value::Object(object)
}

/// `GET /cluster/{clusterArn}` — the stored cluster, asserted readable.
async fn get_cluster(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    let path = format!("/cluster/{}", label(cluster_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCluster must answer 200, got {status} with {response}"
    );
    response["cluster"].clone()
}

/// Poll `GetCluster` until the cluster reports `wanted`.
///
/// The deadline is deliberately generous (a minute of 50 ms looks): the wait is for the
/// CONDITION, so a loaded host cannot exhaust it.
async fn wait_for_status(router: &MultiServiceRouter, case: &str, cluster_arn: &str, wanted: &str) {
    for _ in 0..1200 {
        let cluster = get_cluster(router, case, cluster_arn).await;
        if cluster["status"].as_str() == Some(wanted) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("case {case:?}: the cluster never reported {wanted}");
}

/// Create one cluster and return its ARN once it has settled to the available status.
async fn create_active_cluster(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let cluster_arn = create_cluster(router, case, name).await;
    wait_for_status(router, case, &cluster_arn, "ACTIVE").await;
    cluster_arn
}

/// The status, and whether a change is still in flight, of one cluster AS STORED — the
/// record every handler reads, rather than the projection one of them answered with.
fn stored_cluster(engine: &engine::InMemoryEngine, case: &str, cluster_arn: &str) -> (String, bool) {
    let store = state::service_state(engine).expect("this service's store in the shared engine");
    let guard = store.lock();
    let record = guard
        .clusters
        .get(cluster_arn)
        .unwrap_or_else(|| panic!("case {case:?}: the cluster {cluster_arn} must be in the store"));
    (
        record.status.clone(),
        record.change_in_flight_until.is_some(),
    )
}

/// The same, for one stored snapshot.
fn stored_snapshot(
    engine: &engine::InMemoryEngine,
    case: &str,
    snapshot_arn: &str,
) -> (String, bool) {
    let store = state::service_state(engine).expect("this service's store in the shared engine");
    let guard = store.lock();
    let record = guard.snapshots.get(snapshot_arn).unwrap_or_else(|| {
        panic!("case {case:?}: the snapshot {snapshot_arn} must be in the store")
    });
    (
        record.status.clone(),
        record.change_in_flight_until.is_some(),
    )
}

/// One ARN-addressed tagging call of this service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagCall {
    /// `ListTagsForResource`.
    List,
    /// `TagResource`.
    Tag,
    /// `UntagResource`.
    Untag,
}

impl TagCall {
    /// The modelled operation this call makes, as the assertions name it.
    fn operation(self) -> &'static str {
        match self {
            TagCall::List => "ListTagsForResource",
            TagCall::Tag => "TagResource",
            TagCall::Untag => "UntagResource",
        }
    }
}

/// Every operation that reaches a resource record through its ARN alone. Source: the
/// tagging operations this service binds on `/tags/{resourceArn}`
/// (`smithy_query(query="digest")` lists `ListTagsForResource` GET, `TagResource` POST
/// and `UntagResource` DELETE).
const TAG_CALLS: &[TagCall] = &[TagCall::List, TagCall::Tag, TagCall::Untag];

/// Make one tagging call about `resource_arn`, asserting it answered 200.
async fn tag_call(router: &MultiServiceRouter, case: &str, which: TagCall, resource_arn: &str) {
    let encoded = label(resource_arn);
    let (method, path, body) = match which {
        TagCall::List => ("GET", format!("/tags/{encoded}"), None),
        TagCall::Tag => (
            "POST",
            format!("/tags/{encoded}"),
            Some(json!({"tags": one_tag()})),
        ),
        TagCall::Untag => ("DELETE", format!("/tags/{encoded}?tagKeys={TAG_KEY}"), None),
    };
    let operation = which.operation();
    let (status, response) = call(router, method, &path, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must answer 200, got {status} with {response}"
    );
    if which == TagCall::List {
        assert!(
            response["tags"].is_object(),
            "case {case:?}: {operation} must report the resource's tag map, got {response}"
        );
    }
}

/// One transition a cluster can be carrying when a tagging call resolves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transition {
    /// `StopCluster`: `STOPPING`, owed `STOPPED`.
    Stop,
    /// `StartCluster`: `STARTING`, owed `ACTIVE`.
    Start,
    /// `UpdateCluster`: `UPDATING`, owed `ACTIVE`.
    Update,
}

impl Transition {
    /// The settled status the clock owes a cluster carrying this transition.
    fn settled(self) -> &'static str {
        match self {
            Transition::Stop => "STOPPED",
            Transition::Start | Transition::Update => "ACTIVE",
        }
    }

    /// The transient status the call that starts this transition reports.
    fn transient(self) -> &'static str {
        match self {
            Transition::Stop => "STOPPING",
            Transition::Start => "STARTING",
            Transition::Update => "UPDATING",
        }
    }
}

/// Bring one cluster to the point where `transition` can be started, start it, and
/// assert the starting call reported the transient status.
async fn begin(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    transition: Transition,
) -> String {
    let cluster_arn = create_active_cluster(router, case, name).await;
    if transition == Transition::Start {
        // A start acts only from the stopped status, so the cluster has to be stopped —
        // and settled stopped — before the restart under test can begin.
        let path = format!("/cluster/{}/stop", label(&cluster_arn));
        let (status, response) = call(router, "POST", &path, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the setup stop must be accepted, got {status} with {response}"
        );
        wait_for_status(router, case, &cluster_arn, "STOPPED").await;
    }
    let (method, path, body) = match transition {
        Transition::Stop => (
            "POST",
            format!("/cluster/{}/stop", label(&cluster_arn)),
            None,
        ),
        Transition::Start => (
            "POST",
            format!("/cluster/{}/start", label(&cluster_arn)),
            None,
        ),
        Transition::Update => (
            "PUT",
            format!("/cluster/{}", label(&cluster_arn)),
            Some(json!({"shardCount": 3})),
        ),
    };
    let (status, response) = call(router, method, &path, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the {transition:?} that starts the transition must answer 200, got \
         {status} with {response}"
    );
    assert_eq!(
        response["cluster"]["status"].as_str(),
        Some(transition.transient()),
        "case {case:?}: the acting call reports the transition in flight, got {response}"
    );
    cluster_arn
}

#[tokio::test]
async fn every_tagging_call_leaves_the_cluster_in_the_status_the_clock_owed_it() {
    // tagging calls x transitions: after ONE tagging call about the cluster, the record
    // every later caller reads carries the settled status and no change in flight —
    // whichever tagging call resolved it, and whichever transition it was carrying.
    let (router, engine) = emulator();
    for (index, which) in TAG_CALLS.iter().enumerate() {
        for (offset, transition) in [Transition::Stop, Transition::Start, Transition::Update]
            .into_iter()
            .enumerate()
        {
            let case = format!(
                "{} resolving a cluster carrying a {transition:?}",
                which.operation()
            );
            let name = format!("tagsettle{index}{offset}");
            let cluster_arn = begin(&router, &case, &name, transition).await;

            tag_call(&router, &case, *which, &cluster_arn).await;

            let (status, in_flight) = stored_cluster(&engine, &case, &cluster_arn);
            assert_eq!(
                status,
                transition.settled(),
                "case {case:?}: expected the tagging call to leave the stored cluster in {}, got \
                 {status:?}",
                transition.settled()
            );
            assert!(
                !in_flight,
                "case {case:?}: expected the tagging call to leave no change in flight, but the \
                 stored cluster still carries one in {status:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_next_lifecycle_call_is_accepted_whichever_tagging_call_looked() {
    // The same table over the wire: the lifecycle call that follows the tagging call is
    // one only the SETTLED status admits, so it is accepted whichever tagging call
    // intervened. The follow-up per transition: a stopped cluster is started, a cluster
    // back in its available status is stopped (a restart) or modified again.
    let (router, _engine) = emulator();
    for (index, which) in TAG_CALLS.iter().enumerate() {
        for (offset, transition) in [Transition::Stop, Transition::Start, Transition::Update]
            .into_iter()
            .enumerate()
        {
            let case = format!(
                "{} before the call that follows a {transition:?}",
                which.operation()
            );
            let name = format!("tagfollow{index}{offset}");
            let cluster_arn = begin(&router, &case, &name, transition).await;

            tag_call(&router, &case, *which, &cluster_arn).await;

            let (method, path, body, expected) = match transition {
                Transition::Stop => (
                    "POST",
                    format!("/cluster/{}/start", label(&cluster_arn)),
                    None,
                    "STARTING",
                ),
                Transition::Start => (
                    "POST",
                    format!("/cluster/{}/stop", label(&cluster_arn)),
                    None,
                    "STOPPING",
                ),
                Transition::Update => (
                    "PUT",
                    format!("/cluster/{}", label(&cluster_arn)),
                    Some(json!({"shardCapacity": 4})),
                    "UPDATING",
                ),
            };
            let (status, response) = call(&router, method, &path, body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the call after the tagging call must be accepted, got {status} \
                 with {response}"
            );
            assert_eq!(
                response["cluster"]["status"].as_str(),
                Some(expected),
                "case {case:?}: the accepted call reports its own transition in flight, got \
                 {response}"
            );
        }
    }
}

#[tokio::test]
async fn a_tagging_call_settles_the_snapshot_kind_too() {
    // The other taggable kind: a tagging call is addressed by ARN alone, so the same
    // rule holds for the snapshot a mint left carrying its transition. Rows differ along
    // which tagging call resolves the snapshot.
    let (router, engine) = emulator();
    for (index, which) in TAG_CALLS.iter().enumerate() {
        let case = format!("{} resolving a freshly minted snapshot", which.operation());
        let cluster_arn = create_active_cluster(&router, &case, &format!("snaptag{index}")).await;
        let body = json!({
            "clusterArn": cluster_arn,
            "snapshotName": format!("snaptagsnap{index}"),
            "tags": one_tag(),
        });
        let (status, created) = call(&router, "POST", "/cluster-snapshot", Some(body)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateClusterSnapshot must answer 200, got {status} with {created}"
        );
        assert_eq!(
            created["snapshot"]["status"].as_str(),
            Some("CREATING"),
            "case {case:?}: the mint reports the transition it started, got {created}"
        );
        let snapshot_arn = created["snapshot"]["snapshotArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no snapshotArn in {created}"))
            .to_string();

        tag_call(&router, &case, *which, &snapshot_arn).await;

        let (status, in_flight) = stored_snapshot(&engine, &case, &snapshot_arn);
        assert_eq!(
            status, "ACTIVE",
            "case {case:?}: expected the tagging call to leave the stored snapshot in ACTIVE, \
             got {status:?}"
        );
        assert!(
            !in_flight,
            "case {case:?}: expected the tagging call to leave no change in flight, but the \
             stored snapshot still carries one in {status:?}"
        );
    }
}
