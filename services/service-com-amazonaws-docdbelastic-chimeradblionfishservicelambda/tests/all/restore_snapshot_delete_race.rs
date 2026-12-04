// SPDX-License-Identifier: CC0-1.0

//! What `RestoreClusterFromSnapshot` answers when the snapshot it rebuilds a cluster from is
//! DELETED while the restore is in flight, end to end over HTTP.
//!
//! The rule these suites assert: **every precondition a mint call reads before it releases
//! the store lock across an await is judged AGAIN in the critical section that writes the
//! record, so a call that overlaps a change to that precondition is answered exactly as the
//! same two calls are answered in sequence.** The preconditions of a restore are the source
//! snapshot's existence, the cluster-count quota and the cluster-name index; a snapshot this
//! service no longer holds is `ResourceNotFoundException` (HTTP 404,
//! `smithy_query(query="operation", operation="RestoreClusterFromSnapshot")`), whether the
//! `DeleteClusterSnapshot` landed before the restore arrived or inside the window the restore
//! opens its data-plane socket in — and no cluster is minted either way.
//!
//! The rows below differ along what the rule generalises over: how many calls are in flight
//! at once, where the delete sits among them, whether it removes the snapshot being restored
//! or another one, which optional members each restore carries, and the name it asks for
//! (including the longest one `clusterName` allows). The sequential suite pins the other side
//! of the rule — the same two calls one after the other answer the same refusal, and a
//! restore of a snapshot that is still there succeeds and reads back.
//!
//! Each suite in this crate carries its own request harness (see `all/cluster_lifecycle.rs`):
//! the helpers below are the local copy rather than a second implementation of anything the
//! service itself owns.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// The region every suite here signs with.
const REGION: &str = "eu-central-1";

/// The sentence this service answers for a `snapshotArn` it holds no snapshot under. Source:
/// `ResourceKind::not_found_message` in `src/state.rs` — fixed text, one sentence per
/// resource class.
const SNAPSHOT_NOT_FOUND: &str = "Unable to find the snapshot";

/// The `resourceType` a snapshot miss reports. Source: `ResourceKind::type_name`.
const SNAPSHOT_TYPE_NAME: &str = "Snapshot";

/// The name of the one cluster every row's fixture keeps.
const FIXTURE_CLUSTER: &str = "racesource";

/// The upper bound of `clusterName`: "Must contain from 1 to 63 letters, numbers, or
/// hyphens. The first character must be a letter"
/// (`smithy_query(query="doc", shape="RestoreClusterFromSnapshotInput",
/// member="clusterName")`).
const LONGEST_CLUSTER_NAME_LENGTH: usize = 63;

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

/// Percent-encode one `@httpLabel` value, the way an AWS SDK does: a label is a single path
/// segment and an ARN carries both `:` and `/`, so neither may survive raw.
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

/// Send one request and return its status and parsed JSON body (`Value::Null` when the body
/// is empty).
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

/// Create a cluster that must succeed, returning its ARN.
async fn create_cluster(router: &MultiServiceRouter, name: &str) -> String {
    let body = json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": 1,
    });
    let (status, response) = call(router, "POST", "/cluster", Some(body)).await;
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

/// `POST /cluster-snapshot/{snapshotArn}/restore` — one `RestoreClusterFromSnapshot`, with
/// `extras` merged over the one required member a restore carries in its body.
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

/// `DELETE /cluster-snapshot/{snapshotArn}` — one `DeleteClusterSnapshot`.
async fn delete_snapshot(router: &MultiServiceRouter, snapshot_arn: &str) -> (u16, Value) {
    let path = format!("/cluster-snapshot/{}", label(snapshot_arn));
    call(router, "DELETE", &path, None).await
}

/// Every cluster this service holds, as `(clusterName, clusterArn)` sorted by name, walking
/// every page of `ListClusters`.
async fn clusters_held(router: &MultiServiceRouter, case: &str) -> Vec<(String, String)> {
    let mut held = Vec::new();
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
        for cluster in response["clusters"].as_array().unwrap_or_else(|| {
            panic!("case {case:?}: ListClusters must carry `clusters`, got {response}")
        }) {
            let name = cluster["clusterName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no clusterName in {cluster}"));
            let arn = cluster["clusterArn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {cluster}"));
            held.push((name.to_string(), arn.to_string()));
        }
        match response.get("nextToken").and_then(Value::as_str) {
            Some(token) => cursor = Some(token.to_string()),
            None => {
                held.sort();
                return held;
            }
        }
    }
}

/// Just the names of [`clusters_held`].
fn names_of(held: &[(String, String)]) -> Vec<String> {
    held.iter().map(|(name, _)| name.clone()).collect()
}

/// Delete every cluster but the fixture, so the next row starts from the same store.
async fn delete_all_but_the_fixture(router: &MultiServiceRouter, case: &str) {
    for (name, arn) in clusters_held(router, case).await {
        if name == FIXTURE_CLUSTER {
            continue;
        }
        let (status, response) =
            call(router, "DELETE", &format!("/cluster/{}", label(&arn)), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the cleanup delete of {name:?} must answer 200, got {status} with \
             {response}"
        );
    }
}

/// Assert one answer is the snapshot not-found refusal for `snapshot_arn`.
fn assert_snapshot_not_found(
    case: &str,
    which: &str,
    status: u16,
    response: &Value,
    snapshot_arn: &str,
) {
    assert_eq!(
        status, 404,
        "case {case:?}: {which} must be refused HTTP 404, got {status} with {response}"
    );
    assert_eq!(
        error_code(response),
        "ResourceNotFoundException",
        "case {case:?}: {which} must be a ResourceNotFoundException, got {response}"
    );
    assert_eq!(
        response["message"].as_str(),
        Some(SNAPSHOT_NOT_FOUND),
        "case {case:?}: {which} must carry the snapshot not-found sentence, got {response}"
    );
    assert_eq!(
        response["resourceId"].as_str(),
        Some(snapshot_arn),
        "case {case:?}: {which} must report the snapshot ARN it was asked for, got {response}"
    );
    assert_eq!(
        response["resourceType"].as_str(),
        Some(SNAPSHOT_TYPE_NAME),
        "case {case:?}: {which} must report the snapshot resource type, got {response}"
    );
}

/// One call of a row: a restore of the row's source snapshot, or a delete of one of the two
/// snapshots the row holds.
#[derive(Clone, Debug)]
enum Arm {
    /// Restore the row's SOURCE snapshot under this name, with these optional members.
    Restore(String, Value),
    /// Delete the row's source snapshot — the one every restore of the row is reading.
    DeleteSource,
    /// Delete the OTHER snapshot the row holds, which no restore here names.
    DeleteOther,
}

/// One row of the table: the calls issued all at once, and whether the source snapshot is
/// gone by the time the restores among them would write.
struct Row {
    case: &'static str,
    arms: Vec<Arm>,
    source_deleted: bool,
}

/// Issue every arm of a row at once and return the answers in the row's order.
///
/// `tokio::join!` drives its arms on one task, so a restore runs up to its first await — the
/// data-plane socket it opens, on a task of its own, before it writes anything and with the
/// source snapshot already resolved. `DeleteClusterSnapshot` holds the store lock for its
/// whole run and awaits nothing, so it lands entirely inside that window (and, whichever arm
/// the macro polls first, entirely before any restore resumes): exactly the interleaving the
/// rule is about.
async fn all_at_once(
    router: &MultiServiceRouter,
    source: &str,
    other: &str,
    arms: &[Arm],
) -> Vec<(u16, Value)> {
    async fn one(
        router: &MultiServiceRouter,
        source: &str,
        other: &str,
        arm: &Arm,
    ) -> (u16, Value) {
        match arm {
            Arm::Restore(name, extras) => restore(router, source, name, extras).await,
            Arm::DeleteSource => delete_snapshot(router, source).await,
            Arm::DeleteOther => delete_snapshot(router, other).await,
        }
    }
    match arms {
        [a, b] => {
            let (a, b) = tokio::join!(
                one(router, source, other, a),
                one(router, source, other, b)
            );
            vec![a, b]
        }
        [a, b, c] => {
            let (a, b, c) = tokio::join!(
                one(router, source, other, a),
                one(router, source, other, b),
                one(router, source, other, c)
            );
            vec![a, b, c]
        }
        [a, b, c, d] => {
            let (a, b, c, d) = tokio::join!(
                one(router, source, other, a),
                one(router, source, other, b),
                one(router, source, other, c),
                one(router, source, other, d)
            );
            vec![a, b, c, d]
        }
        other => panic!(
            "this harness issues two to four calls at once, not {}",
            other.len()
        ),
    }
}

/// The longest name `clusterName` allows: a letter and 62 more characters.
fn longest_cluster_name() -> String {
    format!("z{}", "y".repeat(LONGEST_CLUSTER_NAME_LENGTH - 1))
}

/// The rows: a restore overlapped by a snapshot delete, differing in how many calls are in
/// flight, where the delete sits among them, which snapshot it removes, and what each restore
/// carries.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a restore and the delete of its own snapshot, the restore first",
            arms: vec![Arm::Restore("raceone".to_string(), json!({})), Arm::DeleteSource],
            source_deleted: true,
        },
        Row {
            case: "the delete first, then a restore of the snapshot it removed",
            arms: vec![Arm::DeleteSource, Arm::Restore("racetwo".to_string(), json!({}))],
            source_deleted: true,
        },
        Row {
            case: "a restore carrying every optional member, overlapped by the delete",
            arms: vec![
                Arm::Restore(
                    "racethree".to_string(),
                    json!({
                        "shardCapacity": 4,
                        "shardInstanceCount": 2,
                        "subnetIds": ["subnet-33333333"],
                        "vpcSecurityGroupIds": ["sg-44444444"],
                        "kmsKeyId": "alias/docdb-elastic-race",
                        "tags": {"env": "race"},
                    }),
                ),
                Arm::DeleteSource,
            ],
            source_deleted: true,
        },
        Row {
            case: "two restores of one snapshot and the delete of it between them",
            arms: vec![
                Arm::Restore("racefour-a".to_string(), json!({})),
                Arm::DeleteSource,
                Arm::Restore("racefour-b".to_string(), json!({})),
            ],
            source_deleted: true,
        },
        Row {
            case: "three restores, one under the longest allowed name, and the delete last",
            arms: vec![
                Arm::Restore("racefive-a".to_string(), json!({})),
                Arm::Restore(longest_cluster_name(), json!({"shardCapacity": 8})),
                Arm::Restore("racefive-c".to_string(), json!({})),
                Arm::DeleteSource,
            ],
            source_deleted: true,
        },
        Row {
            case: "a restore overlapped by the delete of another snapshot entirely",
            arms: vec![Arm::Restore("racesix".to_string(), json!({})), Arm::DeleteOther],
            source_deleted: false,
        },
    ]
}

/// The names the restores of one row ask for, in the row's order.
fn restored_names(arms: &[Arm]) -> Vec<String> {
    arms.iter()
        .filter_map(|arm| match arm {
            Arm::Restore(name, _) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_restore_overlapping_the_delete_of_its_snapshot_is_refused_and_mints_nothing() {
    let router = emulator();
    let source_cluster = create_cluster(&router, FIXTURE_CLUSTER).await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        // Each row gets two snapshots of its own, because its delete consumes one of them.
        let source = create_snapshot(&router, &source_cluster, &format!("racesnap{index}")).await;
        let other = create_snapshot(&router, &source_cluster, &format!("raceother{index}")).await;
        let before = names_of(&clusters_held(&router, case).await);

        let answers = all_at_once(&router, &source, &other, &row.arms).await;

        // Every delete among the arms removed the snapshot it named, so the window the rule
        // is about really did open.
        for (position, arm) in row.arms.iter().enumerate() {
            if matches!(arm, Arm::DeleteSource | Arm::DeleteOther) {
                let (status, response) = &answers[position];
                assert_eq!(
                    *status, 200,
                    "case {case:?}: the delete at arm {position} must answer 200, got {status} \
                     with {response}"
                );
            }
        }

        for (position, arm) in row.arms.iter().enumerate() {
            let Arm::Restore(name, _) = arm else { continue };
            let (status, response) = &answers[position];
            let which = format!("the restore at arm {position} ({name})");
            if row.source_deleted {
                assert_snapshot_not_found(case, &which, *status, response, &source);
            } else {
                assert_eq!(
                    *status, 200,
                    "case {case:?}: {which} must answer 200 while its own snapshot is \
                     untouched, got {status} with {response}"
                );
            }
        }

        // What the store holds afterwards: a refused restore wrote nothing at all, and the one
        // restore whose snapshot survived added exactly its own cluster.
        let after = names_of(&clusters_held(&router, case).await);
        if row.source_deleted {
            assert_eq!(
                after, before,
                "case {case:?}: a refused restore must leave the cluster list unchanged, got \
                 {after:?} where it held {before:?}"
            );
            for name in restored_names(&row.arms) {
                assert!(
                    !after.contains(&name),
                    "case {case:?}: no cluster may be minted under {name:?} from a snapshot the \
                     store no longer holds, got {after:?}"
                );
            }
        } else {
            let mut expected = before.clone();
            expected.extend(restored_names(&row.arms));
            expected.sort();
            assert_eq!(
                after, expected,
                "case {case:?}: the restore whose snapshot survived must be the one cluster \
                 added, got {after:?} expecting {expected:?}"
            );
        }

        // The name a refused restore asked for is still free: nothing was written under it,
        // the name index included. Proven through the snapshot the row did not delete, so this
        // does not depend on the source snapshot being back.
        if row.source_deleted {
            let name = restored_names(&row.arms).remove(0);
            let (status, response) = restore(&router, &other, &name, &json!({})).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the name {name:?} a refused restore asked for must still be \
                 free, got {status} with {response}"
            );
        }

        delete_all_but_the_fixture(&router, case).await;
    }
}

#[tokio::test]
async fn the_same_two_calls_in_sequence_answer_the_same_refusal() {
    let router = emulator();
    let cluster = create_cluster(&router, "seqsource").await;

    // A restore of a snapshot that is still there succeeds and reads back: the other side of
    // the rule, so the refusals below are about the delete and not about the restore path.
    let case = "the snapshot is still there";
    let kept = create_snapshot(&router, &cluster, "seqkept").await;
    let (status, response) = restore(&router, &kept, "seqrestored", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a restore of a live snapshot must answer 200, got {status} with \
         {response}"
    );
    let restored_arn = response["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {response}"))
        .to_string();
    let (status, stored) = call(
        &router,
        "GET",
        &format!("/cluster/{}", label(&restored_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the restored cluster must read back, got {status} with {stored}"
    );
    assert_eq!(
        stored["cluster"]["clusterName"].as_str(),
        Some("seqrestored"),
        "case {case:?}: the restored cluster must read back under its own name, got {stored}"
    );

    // Deleted first, restored second: the refusal the overlapped run has to match.
    let case = "deleted, then restored";
    let gone = create_snapshot(&router, &cluster, "seqgone").await;
    let (status, response) = delete_snapshot(&router, &gone).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the delete must answer 200, got {status} with {response}"
    );
    let (sequential_status, sequential) = restore(&router, &gone, "seqnever", &json!({})).await;
    assert_snapshot_not_found(case, "the restore", sequential_status, &sequential, &gone);

    // The same two calls OVERLAPPED answer the same refusal, member for member bar the ARN
    // each run's own snapshot carries.
    let case = "overlapped";
    let overlapped = create_snapshot(&router, &cluster, "seqoverlap").await;
    let no_extras = json!({});
    let (restored, deleted) = tokio::join!(
        restore(&router, &overlapped, "seqnever", &no_extras),
        delete_snapshot(&router, &overlapped)
    );
    assert_eq!(
        deleted.0, 200,
        "case {case:?}: the overlapping delete must answer 200, got {} with {}",
        deleted.0, deleted.1
    );
    assert_snapshot_not_found(case, "the restore", restored.0, &restored.1, &overlapped);
    assert_eq!(
        restored.0, sequential_status,
        "case {case:?}: the overlapped restore must carry the status the sequential one does, \
         got {} where the sequential run answered {sequential_status}",
        restored.0
    );
    for member in ["__type", "message", "resourceType"] {
        assert_eq!(
            restored.1[member], sequential[member],
            "case {case:?}: the overlapped restore must carry the sequential run's {member}, \
             got {} where the sequential run answered {}",
            restored.1, sequential
        );
    }

    // Neither refusal left a cluster behind: the store holds the fixture and the one restore
    // that was served, and nothing under the name the refused restores asked for.
    let held = names_of(&clusters_held(&router, case).await);
    assert_eq!(
        held,
        vec!["seqrestored".to_string(), "seqsource".to_string()],
        "case {case:?}: a refused restore must mint nothing, got {held:?}"
    );
}
