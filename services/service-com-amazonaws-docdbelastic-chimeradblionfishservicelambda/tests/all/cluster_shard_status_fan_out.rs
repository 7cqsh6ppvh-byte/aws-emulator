// SPDX-License-Identifier: CC0-1.0

//! A status written on a cluster is written on every shard that cluster owns.
//!
//! The rule these suites assert: **whichever lifecycle call moves an elastic cluster's
//! status, and whichever end of the transition is being reported — the transient status
//! the acting call answers with, or the settled status a later read materialises — the
//! cluster and every shard it owns report that one status.** The shard list is part of
//! the cluster's own projection, so no caller can be answered a cluster whose shards
//! disagree with it.
//!
//! The rows span what the rule generalises over: which operation writes the status
//! (`CreateCluster`, `UpdateCluster`, `StopCluster`, `StartCluster`, `DeleteCluster`),
//! how many shards the fan-out has to cover, whether the status is the transient one or
//! the settled one the clock owed, and — for a resize — whether a shard was minted by
//! the very call that wrote the status.
//!
//! Each suite in this crate carries its own request harness (see
//! `all/cluster_lifecycle.rs`): the helpers below are the local copy rather than a second
//! implementation of anything the service owns.

use serde_json::{json, Value};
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

/// One emulator: the shared engine plus a router carrying only this service.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::EmulatedService::new(
            engine,
        ),
    );
    router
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

/// `POST /cluster` — the cluster the create answered with, asserted accepted.
async fn create_cluster(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    shard_count: i32,
) -> Value {
    let body = json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": shard_count,
    });
    let (status, response) = call(router, "POST", "/cluster", Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    response["cluster"].clone()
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

/// Poll `GetCluster` until the cluster reports `wanted`, and answer the cluster it then
/// reported.
///
/// The deadline is deliberately generous (a minute of 50 ms looks): the wait is for the
/// CONDITION, so a loaded host cannot exhaust it.
async fn wait_for_status(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
    wanted: &str,
) -> Value {
    for _ in 0..1200 {
        let cluster = get_cluster(router, case, cluster_arn).await;
        if cluster["status"].as_str() == Some(wanted) {
            return cluster;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("case {case:?}: the cluster never reported {wanted}");
}

/// The `clusterArn` of a cluster the service answered with.
fn arn_of(case: &str, cluster: &Value) -> String {
    cluster["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {cluster}"))
        .to_string()
}

/// Create one cluster and return it once it has settled to the available status.
async fn create_active_cluster(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    shard_count: i32,
) -> String {
    let created = create_cluster(router, case, name, shard_count).await;
    let cluster_arn = arn_of(case, &created);
    wait_for_status(router, case, &cluster_arn, "ACTIVE").await;
    cluster_arn
}

/// Assert the fan-out on one projected cluster: the cluster reports `expected`, it owns
/// `shard_count` shards, and every one of them reports that same status.
fn assert_fan_out(case: &str, cluster: &Value, expected: &str, shard_count: usize) {
    assert_eq!(
        cluster["status"].as_str(),
        Some(expected),
        "case {case:?}: expected the cluster to report {expected}, got {cluster}"
    );
    let shards = cluster["shards"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the cluster reports no shard list: {cluster}"));
    assert_eq!(
        shards.len(),
        shard_count,
        "case {case:?}: expected {shard_count} shards, got {}: {cluster}",
        shards.len()
    );
    for (index, shard) in shards.iter().enumerate() {
        assert_eq!(
            shard["status"].as_str(),
            Some(expected),
            "case {case:?}: expected shard {index} to report {expected}, got {shard}"
        );
    }
}

/// One lifecycle operation of this service that writes a cluster's status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Write {
    Create,
    Update,
    Stop,
    Start,
    Delete,
}

/// Every operation of this service that moves a cluster's status. Source: the
/// cluster-addressed writes this service binds (`smithy_query(query="digest")` lists
/// `CreateCluster`, `UpdateCluster`, `StopCluster`, `StartCluster` and `DeleteCluster`
/// among them); `RestoreClusterFromSnapshot` mints a cluster the same way
/// `CreateCluster` does and is covered by `all/maintenance_and_restore.rs`.
const WRITES: &[Write] = &[
    Write::Create,
    Write::Update,
    Write::Stop,
    Write::Start,
    Write::Delete,
];

impl Write {
    /// The transient status the call that performs this write reports.
    fn transient(self) -> &'static str {
        match self {
            Write::Create => "CREATING",
            Write::Update => "UPDATING",
            Write::Stop => "STOPPING",
            Write::Start => "STARTING",
            Write::Delete => "DELETING",
        }
    }

    /// The settled status the clock owes a cluster that took this write, or `None` for a
    /// write after which the cluster is gone.
    fn settled(self) -> Option<&'static str> {
        match self {
            Write::Create | Write::Update | Write::Start => Some("ACTIVE"),
            Write::Stop => Some("STOPPED"),
            Write::Delete => None,
        }
    }
}

/// Bring one cluster to the point where `write` can be performed, perform it, and answer
/// the cluster the performing call projected together with its ARN.
async fn perform(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    shard_count: i32,
    write: Write,
) -> (String, Value) {
    if write == Write::Create {
        let created = create_cluster(router, case, name, shard_count).await;
        let cluster_arn = arn_of(case, &created);
        return (cluster_arn, created);
    }
    let cluster_arn = create_active_cluster(router, case, name, shard_count).await;
    if write == Write::Start {
        // A start acts only from the stopped status, so the cluster has to be stopped —
        // and reported stopped — before the restart under test can begin.
        let path = format!("/cluster/{}/stop", label(&cluster_arn));
        let (status, response) = call(router, "POST", &path, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the setup stop must be accepted, got {status} with {response}"
        );
        wait_for_status(router, case, &cluster_arn, "STOPPED").await;
    }
    let (method, path, body) = match write {
        Write::Create => unreachable!("handled above"),
        Write::Update => (
            "PUT",
            format!("/cluster/{}", label(&cluster_arn)),
            Some(json!({"shardCapacity": 4})),
        ),
        Write::Stop => (
            "POST",
            format!("/cluster/{}/stop", label(&cluster_arn)),
            None,
        ),
        Write::Start => (
            "POST",
            format!("/cluster/{}/start", label(&cluster_arn)),
            None,
        ),
        Write::Delete => ("DELETE", format!("/cluster/{}", label(&cluster_arn)), None),
    };
    let (status, response) = call(router, method, &path, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the {write:?} under test must answer 200, got {status} with {response}"
    );
    (cluster_arn, response["cluster"].clone())
}

#[tokio::test]
async fn every_write_reports_its_status_on_the_cluster_and_on_every_shard() {
    // writes x shard counts: the status the acting call answers with is on the cluster
    // and on each of its shards, however many shards the cluster owns.
    let router = emulator();
    for (index, write) in WRITES.iter().enumerate() {
        for (offset, shard_count) in [1, 3].into_iter().enumerate() {
            let case = format!("{write:?} on a cluster of {shard_count} shards");
            let name = format!("fanout{index}{offset}");
            let (_arn, cluster) = perform(&router, &case, &name, shard_count, *write).await;
            assert_fan_out(&case, &cluster, write.transient(), shard_count as usize);
        }
    }
}

#[tokio::test]
async fn the_settled_status_a_read_materialises_is_on_every_shard_too() {
    // The other end of the same transition: the status the clock owed the cluster is
    // fanned out exactly as the transient one was, for every write after which the
    // cluster is still there.
    let router = emulator();
    for (index, write) in WRITES.iter().enumerate() {
        let Some(settled) = write.settled() else {
            // A deleted cluster has no later read: `GetCluster` answers 404, which
            // `all/cluster_delete_state_gate.rs` is the suite for.
            continue;
        };
        let shard_count = 2;
        let case = format!("the status owed a cluster after a {write:?}");
        let name = format!("settled{index}");
        let (cluster_arn, _acting) = perform(&router, &case, &name, shard_count, *write).await;
        let reported = wait_for_status(&router, &case, &cluster_arn, settled).await;
        assert_fan_out(&case, &reported, settled, shard_count as usize);
    }
}

#[tokio::test]
async fn a_resize_reports_its_status_on_the_shards_it_just_minted() {
    // A shard the writing call itself minted is covered by the same fan-out: a resize
    // from one shard to three reports UPDATING on all three, and the settled status on
    // all three afterwards. The rows differ in the direction of the resize.
    let router = emulator();
    for (index, (from, to)) in [(1, 3), (3, 1)].into_iter().enumerate() {
        let case = format!("a resize from {from} shards to {to}");
        let name = format!("resize{index}");
        let cluster_arn = create_active_cluster(&router, &case, &name, from).await;

        let path = format!("/cluster/{}", label(&cluster_arn));
        let (status, response) =
            call(&router, "PUT", &path, Some(json!({"shardCount": to}))).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the resize must answer 200, got {status} with {response}"
        );
        assert_fan_out(&case, &response["cluster"], "UPDATING", to as usize);

        let reported = wait_for_status(&router, &case, &cluster_arn, "ACTIVE").await;
        assert_fan_out(&case, &reported, "ACTIVE", to as usize);
    }
}
