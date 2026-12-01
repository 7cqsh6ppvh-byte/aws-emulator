// SPDX-License-Identifier: CC0-1.0

//! What the cluster-count quota answers when mint calls OVERLAP, driven through
//! `RestoreClusterFromSnapshot` as well as through `CreateCluster`, end to end over HTTP.
//!
//! The rule these suites assert: **a quota that bounds how many records this service
//! holds is judged in the same critical section that writes the record, so the bound holds
//! however many mint calls are in flight at once — every call beyond the quota is refused
//! `ServiceQuotaExceededException` (HTTP 402, `smithy_query(query="operation",
//! operation="CreateCluster,RestoreClusterFromSnapshot")`), whichever of the two mint
//! paths asked, and the store is never left holding more clusters than the quota allows.**
//! A quota read in one critical section and acted on in a later one is no bound at all:
//! two calls that interleave between the two both read the same count, both pass, and both
//! write.
//!
//! The rows below differ along what the rule generalises over: how many calls are in
//! flight at once, which mint path each of them takes (restore, create, or one of each),
//! the names and the optional members the requests carry. The sequential suite pins the
//! other side of the rule — the quota refuses a lone restore at the cap too, and an
//! explicit delete frees exactly one slot for one.
//!
//! Each suite in this crate carries its own request harness (see
//! `all/cluster_lifecycle.rs`): the helpers below are the local copy rather than a second
//! implementation of anything the service itself owns.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// The region every suite here signs with.
const REGION: &str = "eu-west-2";

/// How many clusters this service holds at most. Source: `MAX_CLUSTERS` in
/// `src/state.rs`, the constant `state::ensure_cluster_capacity` judges against.
const MAX_CLUSTERS: usize = 100;

/// The sentence this service answers when the cluster quota is reached. Everything in it
/// is fixed text but the quota itself.
fn quota_sentence() -> String {
    format!(
        "The maximum number of elastic clusters ({MAX_CLUSTERS}) has been reached; delete one \
         before creating another"
    )
}

/// A SigV4 `Authorization` header for this service in [`REGION`]: the credential scope is
/// what the router routes on and what the handlers read the region from.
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

/// The wire error code of an error response (`__type`, bare or namespaced).
fn error_code(body: &Value) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>");
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// A `CreateCluster` body with every required member and nothing else.
fn minimal_create(name: &str) -> Value {
    json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": 1,
    })
}

/// `POST /cluster` — one `CreateCluster` call.
async fn create(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    call(router, "POST", "/cluster", Some(minimal_create(name))).await
}

/// Create a cluster that must succeed, returning its ARN.
async fn create_ok(router: &MultiServiceRouter, name: &str) -> String {
    let (status, response) = create(router, name).await;
    assert_eq!(
        status, 200,
        "fixture {name:?}: the cluster must be created, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("fixture {name:?}: no clusterArn in {response}"))
        .to_string()
}

/// Snapshot `cluster_arn` under `name`, which must succeed, returning its ARN.
async fn create_snapshot(router: &MultiServiceRouter, cluster_arn: &str, name: &str) -> String {
    let (status, response) = call(
        router,
        "POST",
        "/cluster-snapshot",
        Some(json!({"clusterArn": cluster_arn, "snapshotName": name})),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture {name:?}: the snapshot must be created, got {status} with {response}"
    );
    response["snapshot"]["snapshotArn"]
        .as_str()
        .unwrap_or_else(|| panic!("fixture {name:?}: no snapshotArn in {response}"))
        .to_string()
}

/// `POST /cluster-snapshot/{snapshotArn}/restore` — one `RestoreClusterFromSnapshot`,
/// with `extras` merged over the one required member a restore carries in its body.
async fn restore(
    router: &MultiServiceRouter,
    snapshot_arn: &str,
    cluster_name: &str,
    extras: &Value,
) -> (u16, Value) {
    let mut body = json!({"clusterName": cluster_name});
    let members: &mut Map<String, Value> = body.as_object_mut().expect("an object body");
    if let Some(extra) = extras.as_object() {
        for (key, value) in extra {
            members.insert(key.clone(), value.clone());
        }
    }
    let path = format!("/cluster-snapshot/{}/restore", label(snapshot_arn));
    call(router, "POST", &path, Some(body)).await
}

/// `DELETE /cluster/{clusterArn}` — asserted to succeed.
async fn delete_cluster(router: &MultiServiceRouter, case: &str, cluster_arn: &str) {
    let path = format!("/cluster/{}", label(cluster_arn));
    let (status, response) = call(router, "DELETE", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the cleanup delete of {cluster_arn} must answer 200, got {status} with \
         {response}"
    );
}

/// How many clusters this service holds, walking every page of `ListClusters`: the default
/// page is the quota itself, so one page cannot say whether the store went past it.
async fn cluster_count(router: &MultiServiceRouter, case: &str) -> usize {
    let mut total = 0usize;
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(token) => format!("/clusters?maxResults=100&nextToken={}", label(token)),
            None => "/clusters?maxResults=100".to_string(),
        };
        let (status, response) = call(router, "GET", &path, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListClusters must answer 200, got {status} with {response}"
        );
        total += response["clusters"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: ListClusters must carry `clusters`, got {response}")
            })
            .len();
        match response.get("nextToken").and_then(Value::as_str) {
            Some(token) => cursor = Some(token.to_string()),
            None => return total,
        }
    }
}

/// Assert one refusal is the quota refusal, whichever mint path answered it.
fn assert_quota_refusal(case: &str, which: &str, status: u16, response: &Value) {
    assert_eq!(
        status, 402,
        "case {case:?}: {which} must be refused HTTP 402, got {status} with {response}"
    );
    assert_eq!(
        error_code(response),
        "ServiceQuotaExceededException",
        "case {case:?}: {which} must be a ServiceQuotaExceededException, got {response}"
    );
    assert_eq!(
        response["message"].as_str(),
        Some(quota_sentence().as_str()),
        "case {case:?}: {which} must carry the quota sentence, got {response}"
    );
}

/// Which mint path one call of a row takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Path {
    Restore,
    Create,
}

/// One row: the calls issued all at once once the store holds `MAX_CLUSTERS - 1` clusters.
struct Row {
    case: &'static str,
    /// The mint path, the cluster name and the optional members of each overlapping call.
    calls: Vec<(Path, String, Value)>,
}

/// Fill the store to one cluster short of the quota and snapshot one of them, returning
/// the ARNs of the clusters it created and the snapshot's ARN.
async fn store_one_short_of_the_quota(router: &MultiServiceRouter) -> (Vec<String>, String) {
    let mut arns = Vec::new();
    let source = create_ok(router, "capsource").await;
    let snapshot_arn = create_snapshot(router, &source, "capsource-snap").await;
    arns.push(source);
    for index in 0..MAX_CLUSTERS - 2 {
        arns.push(create_ok(router, &format!("capfill{index}")).await);
    }
    assert_eq!(
        arns.len(),
        MAX_CLUSTERS - 1,
        "the fixture must leave exactly one slot free"
    );
    (arns, snapshot_arn)
}

/// Issue every call of a row at once and return the answers in the row's order.
///
/// `tokio::join!` drives its arms on one task, so each call runs up to its first await —
/// the data-plane socket a mint path opens before it writes anything — before any of them
/// gets to finish. That is exactly the window in which a quota read before the write would
/// be read by two calls at once.
async fn all_at_once(
    router: &MultiServiceRouter,
    snapshot_arn: &str,
    calls: &[(Path, String, Value)],
) -> Vec<(u16, Value)> {
    async fn one(
        router: &MultiServiceRouter,
        snapshot_arn: &str,
        call: &(Path, String, Value),
    ) -> (u16, Value) {
        match call.0 {
            Path::Restore => restore(router, snapshot_arn, &call.1, &call.2).await,
            Path::Create => create(router, &call.1).await,
        }
    }
    match calls {
        [a] => vec![one(router, snapshot_arn, a).await],
        [a, b] => {
            let (a, b) = tokio::join!(
                one(router, snapshot_arn, a),
                one(router, snapshot_arn, b)
            );
            vec![a, b]
        }
        [a, b, c] => {
            let (a, b, c) = tokio::join!(
                one(router, snapshot_arn, a),
                one(router, snapshot_arn, b),
                one(router, snapshot_arn, c)
            );
            vec![a, b, c]
        }
        [a, b, c, d] => {
            let (a, b, c, d) = tokio::join!(
                one(router, snapshot_arn, a),
                one(router, snapshot_arn, b),
                one(router, snapshot_arn, c),
                one(router, snapshot_arn, d)
            );
            vec![a, b, c, d]
        }
        other => panic!(
            "this harness issues one to four calls at once, not {}",
            other.len()
        ),
    }
}

/// The rows: mint calls that overlap at the last free slot, differing in how many are in
/// flight, which path each takes, and what each request carries.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one restore alone, the control",
            calls: vec![(Path::Restore, "caplone".to_string(), json!({}))],
        },
        Row {
            case: "two restores at once, different names",
            calls: vec![
                (Path::Restore, "captwo-a".to_string(), json!({})),
                (Path::Restore, "captwo-b".to_string(), json!({})),
            ],
        },
        Row {
            case: "three restores at once, one carrying every optional member",
            calls: vec![
                (Path::Restore, "capthree-a".to_string(), json!({})),
                (
                    Path::Restore,
                    "capthree-b".to_string(),
                    json!({
                        "shardCapacity": 4,
                        "shardInstanceCount": 2,
                        "subnetIds": ["subnet-11111111"],
                        "vpcSecurityGroupIds": ["sg-22222222"],
                        "kmsKeyId": "alias/docdb-elastic-cap",
                        "tags": {"env": "test"},
                    }),
                ),
                (Path::Restore, "capthree-c".to_string(), json!({})),
            ],
        },
        Row {
            // The longest well-formed name: a letter and 62 more characters, the upper
            // bound of `clusterName` ("Must contain from 1 to 63 letters, numbers, or
            // hyphens. The first character must be a letter").
            case: "four restores at once, one under the longest allowed name",
            calls: vec![
                (Path::Restore, "capfour-a".to_string(), json!({})),
                (Path::Restore, format!("z{}", "y".repeat(62)), json!({})),
                (Path::Restore, "capfour-c".to_string(), json!({})),
                (Path::Restore, "capfour-d".to_string(), json!({})),
            ],
        },
        Row {
            case: "a restore and a create at once",
            calls: vec![
                (Path::Restore, "capmixed-restore".to_string(), json!({})),
                (Path::Create, "capmixed-create".to_string(), json!({})),
            ],
        },
        Row {
            case: "a create and a restore at once, the other way round",
            calls: vec![
                (Path::Create, "capmixed2-create".to_string(), json!({})),
                (Path::Restore, "capmixed2-restore".to_string(), json!({})),
            ],
        },
    ]
}

#[tokio::test]
async fn mint_calls_that_overlap_at_the_quota_mint_exactly_one_cluster() {
    let router = emulator();
    let (_fixture, snapshot_arn) = store_one_short_of_the_quota(&router).await;

    for row in rows() {
        let case = row.case;
        assert_eq!(
            cluster_count(&router, case).await,
            MAX_CLUSTERS - 1,
            "case {case:?}: the row must start with exactly one slot free"
        );

        let answers = all_at_once(&router, &snapshot_arn, &row.calls).await;
        let minted: Vec<&(u16, Value)> = answers.iter().filter(|(s, _)| *s == 200).collect();
        assert_eq!(
            minted.len(),
            1,
            "case {case:?}: exactly one of {} overlapping mint calls may take the last slot, \
             got {answers:?}",
            answers.len()
        );
        for (index, (status, response)) in answers
            .iter()
            .enumerate()
            .filter(|(_, (status, _))| *status != 200)
        {
            assert_quota_refusal(case, &format!("call {index}"), *status, response);
        }

        // The store never holds more clusters than the quota allows, whatever overlapped.
        let after = cluster_count(&router, case).await;
        assert_eq!(
            after, MAX_CLUSTERS,
            "case {case:?}: the store must hold exactly {MAX_CLUSTERS} clusters after the race, \
             got {after}"
        );

        // Round trip: the cluster the race minted is the one the reader reports, under the
        // name the winning call asked for — then it is deleted, freeing the slot the next
        // row races for.
        let cluster = minted[0].1["cluster"].clone();
        let cluster_arn = cluster["clusterArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {cluster}"))
            .to_string();
        let path = format!("/cluster/{}", label(&cluster_arn));
        let (status, stored) = call(&router, "GET", &path, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the minted cluster must read back, got {status} with {stored}"
        );
        assert_eq!(
            stored["cluster"]["clusterName"], cluster["clusterName"],
            "case {case:?}: the minted cluster must read back under its own name, got {stored}"
        );
        delete_cluster(&router, case, &cluster_arn).await;
    }
}

#[tokio::test]
async fn the_quota_refuses_a_lone_restore_and_a_delete_frees_one_slot_for_one() {
    let router = emulator();
    let (fixture, snapshot_arn) = store_one_short_of_the_quota(&router).await;

    // The last free slot, taken by a restore: nothing overlaps, so this is the quota judged
    // sequentially through the restore path.
    let case = "the last free slot";
    let (status, response) = restore(&router, &snapshot_arn, "capseq", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a restore into the last free slot must answer 200, got {status} with \
         {response}"
    );

    // At the quota, every mint path is refused, and both state the one sentence the quota
    // has: the two paths ask the same guard.
    let case = "at the quota";
    let (restore_status, refused_restore) =
        restore(&router, &snapshot_arn, "capseq-past", &json!({})).await;
    assert_quota_refusal(case, "the restore", restore_status, &refused_restore);
    let (create_status, refused_create) = create(&router, "capseq-past-create").await;
    assert_quota_refusal(case, "the create", create_status, &refused_create);
    assert_eq!(
        refused_restore["message"], refused_create["message"],
        "case {case:?}: both mint paths must state the quota the same way, got \
         {refused_restore} and {refused_create}"
    );
    assert_eq!(
        cluster_count(&router, case).await,
        MAX_CLUSTERS,
        "case {case:?}: a refused mint call must leave the cluster count at the quota"
    );

    // A delete frees exactly one slot: one restore succeeds into it and the next is refused
    // again.
    let case = "one slot freed";
    delete_cluster(&router, case, &fixture[1]).await;
    let (status, response) = restore(&router, &snapshot_arn, "capfreed", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a restore must succeed once a slot is free, got {status} with {response}"
    );
    let (status, refused) = restore(&router, &snapshot_arn, "capfreed-second", &json!({})).await;
    assert_quota_refusal(case, "the second restore", status, &refused);
    assert_eq!(
        cluster_count(&router, case).await,
        MAX_CLUSTERS,
        "case {case:?}: only one slot was freed, so the count must be back at the quota"
    );
}
