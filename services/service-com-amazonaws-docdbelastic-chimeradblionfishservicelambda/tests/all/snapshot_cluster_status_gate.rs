// SPDX-License-Identifier: CC0-1.0

//! Taking a snapshot of an elastic cluster is gated on the cluster's stored status.
//!
//! The rule these suites assert: **a call that ACTS on a stored cluster first completes
//! the transition the clock already owes that cluster and then acts only from its settled
//! available status; a cluster in any other status is refused with the state refusal the
//! operation models and the refused call writes nothing.** `CreateClusterSnapshot` models
//! `ConflictException` (HTTP 409, `smithy_query(query="operation",
//! operation="CreateClusterSnapshot")`), so a snapshot of a cluster the service is still
//! building or changing, of one that is stopping, stopped or restarting, is that access
//! conflict — worded as the same fixed in-use sentence every state-refused call on a
//! cluster carries — and no snapshot is minted.
//!
//! The tables differ along what the rule generalises over: the status the cluster is in
//! when the snapshot arrives (carrying a change, carrying a resize, being stopped, settled
//! stopped, being restarted), the shape of the cluster (shard count, capacity, instances
//! per shard, auth type), what the snapshot request carries beyond the required members
//! (tags), and how many times the refused call is retried.
//!
//! Each suite in this crate carries its own request harness (see
//! `all/cluster_lifecycle.rs`): the helpers below are the local copy rather than a second
//! implementation of anything the service itself owns.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

/// The region these suites sign with.
const REGION: &str = "us-west-2";

/// The sentence this service answers when a cluster cannot take the operation asked of it
/// because it is not settled and available. Recorded behaviour: the whole message is fixed
/// text, with no part taken from the request or from the cluster's record.
const IN_USE_SENTENCE: &str = "Can't perform operation on cluster as it's in use";

/// The AWS resource type name the conflict body reports for a cluster.
///
/// Source: `smithy_query(query="shape", shape="ConflictException")` — `resourceType` is
/// "The type of the resource where there was an access conflict".
const CLUSTER_TYPE: &str = "Cluster";

/// How long a poll loop waits for a transition the clock owes before giving up. Generous
/// on purpose: the suites wait for the CONDITION, never for a fixed time, so a loaded host
/// cannot exhaust it.
const POLL_ATTEMPTS: usize = 1200;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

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

/// Percent-encode one `@httpLabel` or query value, the way an AWS SDK does: a label is a
/// single path segment and an ARN carries both `:` and `/`, so neither may survive raw.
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

/// The wire error code of an error response (`__type`, bare or namespaced).
fn error_code(body: &Value) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>");
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// A `CreateCluster` body with every required member, plus whatever `extra` carries.
fn create_body(name: &str, extra: &Value) -> Value {
    let mut body = json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": 1,
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        body[member] = value;
    }
    body
}

/// Create one cluster and return its `clusterArn`, without waiting for it to settle.
async fn create_cluster(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    extra: &Value,
) -> String {
    let (status, response) = call(router, "POST", "/cluster", Some(create_body(name, extra))).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {response}"))
        .to_string()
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

/// Poll `GetCluster` until the cluster reports `wanted` — the status the clock owes it a
/// short span after the call that started its current transition — and return it.
async fn wait_for_status(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
    wanted: &str,
) -> Value {
    for _ in 0..POLL_ATTEMPTS {
        let cluster = get_cluster(router, case, cluster_arn).await;
        if cluster["status"].as_str() == Some(wanted) {
            return cluster;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the cluster never reported {wanted}");
}

/// Create one cluster of shape `extra` and return its `clusterArn` once it has settled to
/// the available status.
async fn create_active_cluster(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    extra: &Value,
) -> String {
    let cluster_arn = create_cluster(router, case, name, extra).await;
    wait_for_status(router, case, &cluster_arn, "ACTIVE").await;
    cluster_arn
}

/// `PUT /cluster/{clusterArn}` — one `UpdateCluster` call, asserted accepted, and the
/// status its own response reported.
async fn update(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
    patch: Value,
) -> String {
    let path = format!("/cluster/{}", label(cluster_arn));
    let (status, response) = call(router, "PUT", &path, Some(patch)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the setup modification must be accepted, got {status} with {response}"
    );
    reported_status(case, &response)
}

/// `POST /cluster/{clusterArn}/stop`, asserted accepted, and the status it reported.
async fn stop(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> String {
    let path = format!("/cluster/{}/stop", label(cluster_arn));
    let (status, response) = call(router, "POST", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: StopCluster must answer 200, got {status} with {response}"
    );
    reported_status(case, &response)
}

/// `POST /cluster/{clusterArn}/start`, asserted accepted, and the status it reported.
async fn start(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> String {
    let path = format!("/cluster/{}/start", label(cluster_arn));
    let (status, response) = call(router, "POST", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: StartCluster must answer 200, got {status} with {response}"
    );
    reported_status(case, &response)
}

/// The `cluster.status` an accepted call reported for the cluster it acted on.
fn reported_status(case: &str, response: &Value) -> String {
    response["cluster"]["status"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no cluster.status in {response}"))
        .to_string()
}

/// `POST /cluster-snapshot` — one `CreateClusterSnapshot` call, whatever it answers.
async fn snapshot(
    router: &MultiServiceRouter,
    cluster_arn: &str,
    name: &str,
    tags: Option<Value>,
) -> (u16, Value) {
    let mut body = json!({"clusterArn": cluster_arn, "snapshotName": name});
    if let Some(tags) = tags {
        body["tags"] = tags;
    }
    call(router, "POST", "/cluster-snapshot", Some(body)).await
}

/// `GET /cluster-snapshot/{snapshotArn}` — the stored snapshot, asserted readable.
async fn get_snapshot(router: &MultiServiceRouter, case: &str, snapshot_arn: &str) -> Value {
    let path = format!("/cluster-snapshot/{}", label(snapshot_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetClusterSnapshot must answer 200, got {status} with {response}"
    );
    response["snapshot"].clone()
}

/// The `snapshotName`s `ListClusterSnapshots` reports for one cluster.
async fn snapshot_names_of(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
) -> BTreeSet<String> {
    let path = format!("/cluster-snapshots?clusterArn={}", label(cluster_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListClusterSnapshots must answer 200, got {status} with {response}"
    );
    response["snapshots"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no `snapshots` in {response}"))
        .iter()
        .map(|item| item["snapshotName"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Check one refused snapshot against the rule, returning the `message` it carried.
fn assert_in_use(case: &str, status: u16, body: &Value, cluster_arn: &str) -> String {
    assert_eq!(
        status, 409,
        "case {case:?}: a snapshot of a cluster that is not available must answer HTTP 409, got \
         {status} with {body}"
    );
    assert_eq!(
        error_code(body),
        "ConflictException",
        "case {case:?}: expected a ConflictException, got {body}"
    );
    let message = body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the refusal must carry `message`, got {body}"))
        .to_string();
    assert_eq!(
        message, IN_USE_SENTENCE,
        "case {case:?}: the refusal must be the fixed sentence {IN_USE_SENTENCE:?}, got {message:?}"
    );
    assert_eq!(
        body["resourceId"].as_str(),
        Some(cluster_arn),
        "case {case:?}: resourceId must name the cluster the conflict is about, got {body}"
    );
    assert_eq!(
        body["resourceType"].as_str(),
        Some(CLUSTER_TYPE),
        "case {case:?}: resourceType must be {CLUSTER_TYPE:?}, got {body}"
    );
    message
}

/// How a row gets its cluster out of the settled available status.
///
/// A cluster still being BUILT is not one of these: a mint reports its transient status in
/// its own response and the next caller to look — reader or writer — is answered the
/// settled cluster, so a snapshot arriving after a create reaches an available cluster.
/// What is left is every status a change to an EXISTING cluster leaves it in, plus the
/// settled status that is not the available one.
#[derive(Debug, Clone, Copy)]
enum Setup {
    /// A cluster carrying a modification that is still in flight.
    WhileUpdating,
    /// A cluster carrying a resize of its shard count that is still in flight.
    WhileResizing,
    /// A cluster whose stop is still in flight.
    WhileStopping,
    /// A cluster whose stop has settled: not transient, but not available either.
    WhenStopped,
    /// A cluster whose restart is still in flight.
    WhileStarting,
}

/// One row: the cluster to build and its shape, the status it must report when the
/// snapshot arrives, the name the refused snapshot asks for, and the tags it carries.
struct Row {
    case: &'static str,
    name: &'static str,
    extra: Value,
    setup: Setup,
    status: &'static str,
    snapshot_name: &'static str,
    tags: Option<Value>,
}

/// The rows: every way a cluster can be unavailable for a snapshot, each on a differently
/// shaped cluster and with a differently shaped snapshot request.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cluster carrying a modification still in flight",
            name: "snapgatealpha",
            extra: json!({}),
            setup: Setup::WhileUpdating,
            status: "UPDATING",
            snapshot_name: "snap-of-updating",
            tags: None,
        },
        Row {
            case: "a cluster carrying a shard-count resize still in flight",
            name: "snapgatebravo",
            extra: json!({"shardCount": 3, "shardCapacity": 8}),
            setup: Setup::WhileResizing,
            status: "UPDATING",
            snapshot_name: "snap-of-resizing",
            tags: Some(json!({"env": "test"})),
        },
        Row {
            case: "a cluster being stopped",
            name: "snapgatecharlie",
            extra: json!({"shardInstanceCount": 2, "shardCount": 2}),
            setup: Setup::WhileStopping,
            status: "STOPPING",
            snapshot_name: "snap-of-stopping",
            tags: None,
        },
        Row {
            case: "a cluster settled stopped",
            name: "snapgatedelta",
            extra: json!({"authType": "SECRET_ARN", "tags": {"tier": "gold"}}),
            setup: Setup::WhenStopped,
            status: "STOPPED",
            snapshot_name: "snap-of-stopped",
            tags: Some(json!({"team": "data", "env": "prod"})),
        },
        Row {
            case: "a cluster being restarted",
            name: "snapgateecho",
            extra: json!({"shardCapacity": 64, "shardCount": 1}),
            setup: Setup::WhileStarting,
            status: "STARTING",
            snapshot_name: "snap-of-starting",
            tags: None,
        },
    ]
}

/// Build the row's cluster and leave it in the status the row names, returning its ARN and
/// the status the service last REPORTED for it.
///
/// A change to a cluster is in flight when the call that started it answers, so that
/// answer is where its transient status lives; the settled status it leads to is owed from
/// the same instant, so a call that only REPORTS the cluster afterwards is answered the
/// settled one. The row's status is therefore taken from the setup's own last answer
/// rather than from a `GetCluster` squeezed in before the snapshot.
async fn arrange(router: &MultiServiceRouter, row: &Row) -> (String, String) {
    let case = row.case;
    let cluster_arn = create_active_cluster(router, case, row.name, &row.extra).await;
    let reported = match row.setup {
        Setup::WhileUpdating => {
            update(router, case, &cluster_arn, json!({"shardCapacity": 4})).await
        }
        Setup::WhileResizing => update(router, case, &cluster_arn, json!({"shardCount": 5})).await,
        Setup::WhileStopping => stop(router, case, &cluster_arn).await,
        Setup::WhenStopped => {
            stop(router, case, &cluster_arn).await;
            let stopped = wait_for_status(router, case, &cluster_arn, "STOPPED").await;
            stopped["status"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no status in {stopped}"))
                .to_string()
        }
        Setup::WhileStarting => {
            stop(router, case, &cluster_arn).await;
            wait_for_status(router, case, &cluster_arn, "STOPPED").await;
            start(router, case, &cluster_arn).await
        }
    };
    (cluster_arn, reported)
}

#[tokio::test]
async fn a_snapshot_of_a_cluster_that_is_not_available_is_refused_and_mints_nothing() {
    let router = emulator();
    for row in rows() {
        let case = row.case;
        let (cluster_arn, reported) = arrange(&router, &row).await;
        assert_eq!(
            reported, row.status,
            "case {case:?}: the row's cluster must be reported {:?} when the snapshot arrives, \
             got {reported:?}",
            row.status
        );

        // Retried, so neither the answer nor the store can be a function of how many times
        // the call arrives.
        for attempt in 1..=3 {
            let (status, refused) =
                snapshot(&router, &cluster_arn, row.snapshot_name, row.tags.clone()).await;
            let message = assert_in_use(case, status, &refused, &cluster_arn);
            // The sentence is fixed text: it names neither the cluster, nor its ARN, nor
            // the status it is in, nor the snapshot that was asked for.
            for part in [row.name, cluster_arn.as_str(), row.status, row.snapshot_name] {
                assert!(
                    !message.contains(part),
                    "case {case:?} attempt {attempt}: the refusal interpolates nothing, but \
                     {message:?} carries {part:?}"
                );
            }
        }

        // Nothing was minted: the cluster has no snapshot at all.
        let stored = snapshot_names_of(&router, case, &cluster_arn).await;
        assert!(
            stored.is_empty(),
            "case {case:?}: a refused snapshot must persist nothing, but the cluster reports \
             {stored:?}"
        );
    }
}

#[tokio::test]
async fn one_sentence_serves_every_cluster_a_snapshot_is_refused_of() {
    // The defect this pins: a snapshot of a cluster in ANY status was minted, so the rows
    // collect what the service answers over every way a cluster can be unavailable; the
    // answer must be ONE sentence, and the positive control shows the refusal is about the
    // cluster's status and not about the request.
    let router = emulator();
    let mut messages = BTreeSet::new();
    for row in rows() {
        let case = row.case;
        let (cluster_arn, _) = arrange(&router, &row).await;
        let (status, refused) =
            snapshot(&router, &cluster_arn, row.snapshot_name, row.tags.clone()).await;
        assert_eq!(
            status, 409,
            "case {case:?}: an unavailable cluster refuses a snapshot with HTTP 409, got {status} \
             with {refused}"
        );
        messages.insert(refused["message"].as_str().unwrap_or_default().to_string());
    }
    assert_eq!(
        messages,
        [IN_USE_SENTENCE.to_string()].into_iter().collect(),
        "case every unavailable cluster: one fixed sentence must serve them all, got {messages:?}"
    );

    // Positive control: the same request shape against an available cluster is accepted.
    let case = "an available cluster";
    let cluster_arn = create_active_cluster(&router, case, "snapgatecontrol", &json!({})).await;
    let (status, accepted) = snapshot(&router, &cluster_arn, "snap-of-available", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a snapshot of an available cluster must be accepted, got {status} with \
         {accepted}"
    );
    assert_eq!(
        accepted["snapshot"]["status"].as_str(),
        Some("CREATING"),
        "case {case:?}: the accepted snapshot reports its mint in flight, got {accepted}"
    );
}

#[tokio::test]
async fn the_snapshot_gate_closes_with_the_stop_and_opens_with_the_restart() {
    // The gate both ways round on one cluster per row, so the answers are not a property of
    // one record: accepted while running, refused once stopped, accepted again once the
    // restart has settled. A refused snapshot leaves the name free, which is what proves
    // nothing was persisted under it.
    let router = emulator();
    let shapes: &[(&str, &str, Value)] = &[
        ("the minimum shape", "snaproundtripmin", json!({})),
        (
            "several shards and instances",
            "snaproundtripshards",
            json!({"shardCount": 2, "shardInstanceCount": 2, "shardCapacity": 8}),
        ),
    ];

    for (case, name, extra) in shapes {
        let cluster_arn = create_active_cluster(&router, case, name, extra).await;
        let first_name = format!("{name}-running");
        let (status, accepted) = snapshot(&router, &cluster_arn, &first_name, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a snapshot of a running cluster must answer 200, got {status} with \
             {accepted}"
        );
        let snapshot_arn = accepted["snapshot"]["snapshotArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no snapshotArn in {accepted}"))
            .to_string();
        // Read back through the implemented reader: the snapshot is persisted, records the
        // cluster it was taken of, and has settled to the status the clock owed it.
        let stored = get_snapshot(&router, case, &snapshot_arn).await;
        assert_eq!(
            stored["clusterArn"].as_str(),
            Some(cluster_arn.as_str()),
            "case {case:?}: the stored snapshot must record its source cluster, got {stored}"
        );
        assert_eq!(
            stored["status"].as_str(),
            Some("ACTIVE"),
            "case {case:?}: the snapshot settles to the status the clock owes it, got {stored}"
        );

        // Stopping the cluster closes the gate.
        stop(&router, case, &cluster_arn).await;
        let stopped = wait_for_status(&router, case, &cluster_arn, "STOPPED").await;
        let refused_name = format!("{name}-stopped");
        let (status, refused) = snapshot(&router, &cluster_arn, &refused_name, None).await;
        assert_in_use(case, status, &refused, &cluster_arn);
        // The refused call wrote nothing — not to the snapshots, and not to the cluster.
        let after = get_cluster(&router, case, &cluster_arn).await;
        assert_eq!(
            after, stopped,
            "case {case:?}: a refused snapshot must leave the stored cluster untouched, got \
             {after} where it was {stopped}"
        );
        let names = snapshot_names_of(&router, case, &cluster_arn).await;
        assert_eq!(
            names,
            [first_name.clone()].into_iter().collect::<BTreeSet<_>>(),
            "case {case:?}: only the snapshot taken while the cluster was running may be \
             stored, got {names:?}"
        );

        // Restarting it opens the gate again, and the name the refused call asked for is
        // still free: nothing was persisted under it.
        start(&router, case, &cluster_arn).await;
        wait_for_status(&router, case, &cluster_arn, "ACTIVE").await;
        let (status, accepted) = snapshot(&router, &cluster_arn, &refused_name, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a snapshot of the restarted cluster must answer 200, got {status} \
             with {accepted}"
        );
        assert_eq!(
            accepted["snapshot"]["snapshotName"].as_str(),
            Some(refused_name.as_str()),
            "case {case:?}: the name the refused call asked for must still be free, got \
             {accepted}"
        );
        let names = snapshot_names_of(&router, case, &cluster_arn).await;
        assert_eq!(
            names,
            [first_name, refused_name]
                .into_iter()
                .collect::<BTreeSet<_>>(),
            "case {case:?}: both accepted snapshots must be stored, got {names:?}"
        );
    }
}
