// SPDX-License-Identifier: CC0-1.0

//! Every list operation reads its `nextToken` by the SAME rule.
//!
//! The rule these suites assert: a `nextToken` THIS listing issued is the inclusive key
//! the page resumes at, and any other `nextToken` — one this service never issued, or one
//! a sibling listing of this service issued, which names no position in this listing's
//! collection — is a refused request: HTTP 400 `ValidationException`, worded as this
//! service words a refused request value, with the token as the request spelled it,
//! rather than an arbitrary start key or a silently empty page.
//!
//! Source: `smithy_query(query="shape", shape="PaginationToken")` — the member is the
//! "token or cursor used in paginated operations", which "the service returns results
//! from where the previous response left off" for, so the only values it accepts are the
//! ones that listing itself handed out.
//!
//! The rule generalises over WHICH list operation reads the cursor and over the form a
//! foreign token takes, so the tables below span every paginated operation this service
//! bounds (`ListClusters`, `ListClusterSnapshots`, `ListPendingMaintenanceActions`) and
//! a token that is not hex at all, hex of an untagged payload, hex of a near-miss tag,
//! hex that is not UTF-8, odd-length hex, and an issued cursor with a digit dropped.

// The emulator, the query-value encoder, the request sender and the `CreateCluster` body
// this suite drives are the ones the crate's test crate already exposes, rather than a
// further copy of each.
use crate::error_type_header_form::{answer, emulator, label, minimal_create};
use serde_json::Value;
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::state;
use smithy_server_runtime::MultiServiceRouter;

/// Every paginated list operation of this service: its name, its path, and the output
/// member carrying the page's items.
///
/// Source: `smithy_query(query="digest")` — these are the three operations carrying
/// `paginated(inputToken: nextToken, outputToken: nextToken)`.
const LIST_OPERATIONS: &[(&str, &str, &str)] = &[
    ("ListClusters", "/clusters", "clusters"),
    ("ListClusterSnapshots", "/cluster-snapshots", "snapshots"),
    (
        "ListPendingMaintenanceActions",
        "/pending-actions",
        "resourcePendingMaintenanceActions",
    ),
];

/// The inclusive bounds `ListClusterSnapshots$maxResults` is modelled with.
///
/// Source: `smithy_query(query="operation", operation="ListClusterSnapshots")` —
/// `maxResults` carries `range(min: 20, max: 100)`.
const SNAPSHOT_MAX_RESULTS_RANGE: (i32, i32) = (20, 100);

/// Create a cluster that must succeed and return its ARN.
async fn create_cluster(router: &MultiServiceRouter, name: &str) -> String {
    let (status, _, response) = answer(router, "POST", "/cluster", Some(minimal_create(name))).await;
    assert_eq!(
        status, 200,
        "case {name:?}: the fixture cluster must be created, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .expect("the created cluster carries its ARN")
        .to_string()
}

/// The wire error code of an error response (`__type`, bare or namespaced).
fn error_code(body: &Value) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>");
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// The `message` of an error response.
fn message_of(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// Snapshot `cluster_arn` under `name` and return the new snapshot's ARN.
async fn create_snapshot(router: &MultiServiceRouter, cluster_arn: &str, name: &str) -> String {
    let (status, _, response) = answer(
        router,
        "POST",
        "/cluster-snapshot",
        Some(serde_json::json!({"clusterArn": cluster_arn, "snapshotName": name})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {name:?}: the fixture snapshot must be created, got {status} with {response}"
    );
    response["snapshot"]["snapshotArn"]
        .as_str()
        .expect("the created snapshot carries its ARN")
        .to_string()
}

/// One page of `path`, which must answer 200.
async fn page(router: &MultiServiceRouter, case: &str, path: &str) -> Value {
    let (status, _, response) = answer(router, "GET", path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a listing answers 200, got {status} with {response}"
    );
    response
}

/// The cursor a page carries, or `None` on the last page.
fn cursor_of(response: &Value) -> Option<String> {
    response
        .get("nextToken")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// A cursor the CLUSTER listing really issued, taken from a one-record page of it — the
/// tagged, hex-encoded cursor that listing hands out over the cluster keyspace.
async fn issued_cursor(router: &MultiServiceRouter) -> String {
    let response = page(router, "an issued cursor", "/clusters?maxResults=1").await;
    cursor_of(&response).expect("a store holding more clusters than the page size issues a cursor")
}

#[tokio::test]
async fn every_list_operation_refuses_a_cursor_this_service_did_not_issue() {
    let router = emulator();
    // The store is NOT empty: a foreign cursor is refused because of what it is, not
    // because there is nothing to page over.
    let cluster = create_cluster(&router, "cursoralpha").await;
    create_cluster(&router, "cursorbravo").await;
    create_snapshot(&router, &cluster, "cursoralpha-one").await;
    create_snapshot(&router, &cluster, "cursoralpha-two").await;

    // An issued cursor with its last hex digit dropped: the closest a caller can get to
    // a real cursor and still not hold one this service issued.
    let truncated = {
        let mut issued = issued_cursor(&router).await;
        issued.pop();
        issued
    };

    // One row per form a token that is not this service's cursor can take.
    let forged: Vec<(&str, String)> = vec![
        ("not hex at all", "not-a-token".to_string()),
        (
            "hex of a payload carrying no cursor tag",
            ::hex::encode(b"arn:aws:docdb-elastic:eu-west-2:000000000000:cluster/abc"),
        ),
        (
            "hex of a near-miss tag",
            ::hex::encode(b"docdb-elastic/snapshots#arn:aws:docdb-elastic:::cluster/abc"),
        ),
        ("hex that is not UTF-8", "fffe".to_string()),
        ("odd-length hex", "abc".to_string()),
        ("an issued cursor with a digit dropped", truncated),
    ];

    for (operation, path, _items) in LIST_OPERATIONS {
        for (form, token) in &forged {
            let case = format!("{operation} / {form}");
            let (status, _, response) = answer(
                &router,
                "GET",
                &format!("{path}?nextToken={}", label(token)),
                None,
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 for a foreign cursor, got {status} with \
                 {response}"
            );
            assert_eq!(
                error_code(&response),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {response}"
            );
            let expected = format!(
                "Invalid Input - '{token}'. NextToken must be a pagination token this \
                 service issued."
            );
            assert_eq!(
                message_of(&response),
                expected,
                "case {case:?}: expected {expected:?}, got {response}"
            );
        }
    }
}

#[tokio::test]
async fn every_list_operation_accepts_a_cursor_it_issued_itself() {
    let router = emulator();
    let cluster = create_cluster(&router, "resumealpha").await;
    create_cluster(&router, "resumebravo").await;
    let snapshot = create_snapshot(&router, &cluster, "resumealpha-one").await;

    // A cursor is a position in ONE listing's walk, so each listing is fed the cursor it
    // issues ITSELF: the cluster listing's comes off the wire, and the other two are
    // minted through the same encoder their handlers issue with, under their own tag,
    // because neither hands one out over this fixture — the snapshot listing's smallest
    // page is larger than it, and no cluster here has a maintenance action pending.
    let rows: Vec<(&str, &str, &str, String)> = vec![
        (
            "ListClusters",
            "/clusters",
            "clusters",
            issued_cursor(&router).await,
        ),
        (
            "ListClusterSnapshots",
            "/cluster-snapshots",
            "snapshots",
            state::encode_page_token(state::CLUSTER_SNAPSHOTS_PAGE_TOKEN_TAG, &snapshot),
        ),
        (
            "ListPendingMaintenanceActions",
            "/pending-actions",
            "resourcePendingMaintenanceActions",
            state::encode_page_token(state::PENDING_MAINTENANCE_ACTIONS_PAGE_TOKEN_TAG, &cluster),
        ),
    ];

    for (operation, path, items, cursor) in rows {
        let case = format!("{operation} / a cursor this listing issued");
        let response = page(&router, &case, &format!("{path}?nextToken={cursor}")).await;
        assert!(
            response.get(items).is_some(),
            "case {case:?}: the page must carry its items member `{items}`, got {response}"
        );
    }
}

#[tokio::test]
async fn the_cluster_listing_resumes_exactly_at_the_cursor_it_issued() {
    let router = emulator();
    let mut arns = Vec::new();
    for name in ["walkalpha", "walkbravo", "walkcharlie"] {
        arns.push(create_cluster(&router, name).await);
    }
    arns.sort();

    // `ListClusters$maxResults` is modelled range(1, 100), so one record per page makes
    // every cursor in the walk observable.
    let mut walked: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let case = format!("page {} of the cluster walk", pages + 1);
        let path = match &cursor {
            Some(token) => format!("/clusters?maxResults=1&nextToken={token}"),
            None => "/clusters?maxResults=1".to_string(),
        };
        let response = page(&router, &case, &path).await;
        let clusters = response["clusters"].as_array().unwrap_or_else(|| {
            panic!("case {case:?}: the page must carry `clusters`, got {response}")
        });
        let reported: Vec<String> = clusters
            .iter()
            .map(|item| item["clusterArn"].as_str().unwrap_or_default().to_string())
            .collect();
        // The cursor is the INCLUSIVE key the next page starts at, so the page a cursor
        // fetches opens on exactly the record the walk had not reached yet.
        assert_eq!(
            reported.first().map(String::as_str),
            arns.get(walked.len()).map(String::as_str),
            "case {case:?}: the page must open at the next cluster in clusterArn order, \
             got {reported:?}"
        );
        walked.extend(reported);
        pages += 1;
        match cursor_of(&response) {
            Some(next) => cursor = Some(next),
            None => break,
        }
        assert!(
            pages <= arns.len() + 1,
            "case {case:?}: pagination did not terminate after {pages} pages"
        );
    }
    assert_eq!(
        walked, arns,
        "the walk must report every cluster once, in clusterArn order, got {walked:?}"
    );
}

#[tokio::test]
async fn the_snapshot_listing_resumes_exactly_at_the_cursor_it_issued() {
    let router = emulator();
    let cluster = create_cluster(&router, "snapwalk").await;
    // More snapshots than the smallest page `maxResults` can ask for, so the walk really
    // crosses a page boundary and a cursor is issued.
    let page_size = SNAPSHOT_MAX_RESULTS_RANGE.0;
    let mut arns = Vec::new();
    for index in 0..(page_size + 2) {
        arns.push(create_snapshot(&router, &cluster, &format!("snapwalk-{index}")).await);
    }
    arns.sort();

    let first = page(
        &router,
        "the first snapshot page",
        &format!("/cluster-snapshots?maxResults={page_size}"),
    )
    .await;
    let cursor =
        cursor_of(&first).expect("a store with more snapshots than one page issues a cursor");
    let second = page(
        &router,
        "the page the cursor fetches",
        &format!("/cluster-snapshots?maxResults={page_size}&nextToken={cursor}"),
    )
    .await;
    let reported: Vec<String> = second["snapshots"]
        .as_array()
        .expect("the page carries `snapshots`")
        .iter()
        .map(|item| item["snapshotArn"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        reported,
        arns[page_size as usize..],
        "the cursor's page must open at the first snapshot the previous page did not \
         report, got {reported:?}"
    );
    assert!(
        cursor_of(&second).is_none(),
        "the page reporting the last snapshots carries no cursor, got {second}"
    );
}
