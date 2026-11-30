// SPDX-License-Identifier: CC0-1.0

//! A `nextToken` is a position in the walk of the listing that issued it, and in no
//! other.
//!
//! The rule these suites assert: every paginated listing of this service accepts as
//! `nextToken` only a cursor IT issued; a cursor another listing of the same service
//! handed out names no position in this listing's collection, so it is refused as a
//! `ValidationException` (HTTP 400) rather than read as a start key — which would
//! answer an empty page, or re-serve the first one, over a store full of records.
//!
//! The rule generalises over which listing issued a cursor and which listing is fed it,
//! so the tables below span every ordered pair of this service's three paginated
//! listings, and over the key a cursor carries, so the encoding table spans keys of
//! several forms.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::state;

/// The region the suites sign with.
const REGION: &str = "us-east-2";

/// The smallest page `ListClusterSnapshots$maxResults` may ask for.
///
/// Source: `smithy_query(query="operation", operation="ListClusterSnapshots")` —
/// `maxResults` carries `range(min: 20, max: 100)`.
const SNAPSHOT_PAGE_MIN: usize = 20;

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

/// Percent-encode one query value, the way an AWS SDK does.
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

/// Send one request and return its status and parsed JSON body.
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

/// Create a cluster that must succeed and return its ARN.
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
        "case {name:?}: the fixture cluster must be created, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .expect("the created cluster carries its ARN")
        .to_string()
}

/// Snapshot `cluster_arn` under `name`, which must succeed.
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
        "case {name:?}: the fixture snapshot must be created, got {status} with {response}"
    );
    response["snapshotArn"]
        .as_str()
        .or_else(|| response["snapshot"]["snapshotArn"].as_str())
        .expect("the created snapshot carries its ARN")
        .to_string()
}

/// One paginated listing of this service: where it lives on the wire, the member it
/// pages over, and the query that makes it hand out a cursor.
struct Listing {
    /// How the case names it.
    name: &'static str,
    /// The listing's path.
    path: &'static str,
    /// The output member carrying the page.
    member: &'static str,
    /// The page size that makes the fixture store cross a page boundary, when the
    /// listing hands out a cursor at all.
    page_size: Option<usize>,
}

/// `GET <listing>?nextToken=<token>`, returning status and body.
async fn list_with_token(
    router: &MultiServiceRouter,
    listing: &Listing,
    token: &str,
) -> (u16, Value) {
    let path = format!("{}?nextToken={}", listing.path, label(token));
    call(router, "GET", &path, None).await
}

#[tokio::test]
async fn a_cursor_one_listing_issued_is_refused_by_every_other_listing() {
    let router = emulator();

    // Two clusters, so `ListClusters` with a page of one hands out a cursor, and
    // enough snapshots for `ListClusterSnapshots` to cross its smallest page.
    let first = create_cluster(&router, "cursoralpha").await;
    let second = create_cluster(&router, "cursorbravo").await;
    for index in 0..=SNAPSHOT_PAGE_MIN {
        let owner = if index % 2 == 0 { &first } else { &second };
        create_snapshot(&router, owner, &format!("cursor-snap-{index}")).await;
    }

    let clusters = Listing {
        name: "ListClusters",
        path: "/clusters",
        member: "clusters",
        page_size: Some(1),
    };
    let snapshots = Listing {
        name: "ListClusterSnapshots",
        path: "/cluster-snapshots",
        member: "snapshots",
        page_size: Some(SNAPSHOT_PAGE_MIN),
    };
    let pending = Listing {
        name: "ListPendingMaintenanceActions",
        path: "/pending-actions",
        member: "resourcePendingMaintenanceActions",
        // No cluster this emulator holds has a maintenance action pending, so this
        // listing never has a second page to hand a cursor out for; its cursor is
        // minted below through the same encoder the handler uses.
        page_size: None,
    };

    // The cursor each listing issues for the fixture store above.
    let mut issued: Vec<(&Listing, String)> = Vec::new();
    for listing in [&clusters, &snapshots] {
        let size = listing.page_size.expect("a listing that pages the fixture");
        let path = format!("{}?maxResults={size}", listing.path);
        let (status, page) = call(&router, "GET", &path, None).await;
        assert_eq!(
            status, 200,
            "case {}: the first page must answer 200, got {status} with {page}",
            listing.name
        );
        let token = page
            .get("nextToken")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!(
                    "case {}: the fixture store must leave a second page, got {page}",
                    listing.name
                )
            })
            .to_string();
        issued.push((listing, token));
    }
    // `ListPendingMaintenanceActions` pages over the clusters, so its cursor carries a
    // cluster ARN just as `ListClusters`' does: only the tag tells the two apart.
    issued.push((
        &pending,
        state::encode_page_token(state::PENDING_MAINTENANCE_ACTIONS_PAGE_TOKEN_TAG, &second),
    ));

    let every: Vec<&Listing> = vec![&clusters, &snapshots, &pending];
    for (issuer, token) in &issued {
        for target in &every {
            let case = format!("{} cursor fed to {}", issuer.name, target.name);
            let (status, response) = list_with_token(&router, target, token).await;
            if target.name == issuer.name {
                // Its own cursor is a position in its own walk: accepted.
                assert_eq!(
                    status, 200,
                    "case {case:?}: a listing must accept the cursor it issued, got \
                     {status} with {response}"
                );
                assert!(
                    response.get(target.member).is_some(),
                    "case {case:?}: the resumed page must carry `{}`, got {response}",
                    target.member
                );
                continue;
            }
            assert_eq!(
                status, 400,
                "case {case:?}: a cursor from another listing must be refused, got \
                 {status} with {response}"
            );
            assert_eq!(
                error_code(&response),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {response}"
            );
            assert_eq!(
                response["message"].as_str(),
                Some(
                    format!(
                        "Invalid Input - '{token}'. NextToken must be a pagination token \
                         this service issued."
                    )
                    .as_str()
                ),
                "case {case:?}: expected this service's refusal sentence, got {response}"
            );
        }
    }
}

#[tokio::test]
async fn a_walk_resumed_with_its_own_cursor_reports_every_record_exactly_once() {
    // The mirror of the refusal above: once each listing reads only its own cursors, a
    // walk neither empties out nor restarts. The rows differ in which listing is walked
    // and in its page size.
    let router = emulator();
    let cluster_arns: Vec<String> = {
        let mut arns = Vec::new();
        for name in ["walkalpha", "walkbravo", "walkcharlie"] {
            arns.push(create_cluster(&router, name).await);
        }
        arns.sort();
        arns
    };
    let mut snapshot_arns = Vec::new();
    for index in 0..=SNAPSHOT_PAGE_MIN {
        snapshot_arns.push(
            create_snapshot(&router, &cluster_arns[0], &format!("walk-snap-{index}")).await,
        );
    }
    snapshot_arns.sort();

    let rows: Vec<(&str, &str, &str, usize, &Vec<String>)> = vec![
        ("ListClusters, one per page", "/clusters", "clusters", 1, &cluster_arns),
        ("ListClusters, two per page", "/clusters", "clusters", 2, &cluster_arns),
        (
            "ListClusterSnapshots, the smallest page",
            "/cluster-snapshots",
            "snapshots",
            SNAPSHOT_PAGE_MIN,
            &snapshot_arns,
        ),
    ];

    for (case, path, member, page_size, expected) in rows {
        let arn_member = if member == "clusters" {
            "clusterArn"
        } else {
            "snapshotArn"
        };
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut query = vec![format!("maxResults={page_size}")];
            if let Some(cursor) = &token {
                query.push(format!("nextToken={}", label(cursor)));
            }
            let (status, page) = call(
                &router,
                "GET",
                &format!("{path}?{}", query.join("&")),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: every page of a walk answers 200, got {status} with {page}"
            );
            let reported: Vec<String> = page[member]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: no `{member}` in {page}"))
                .iter()
                .map(|item| item[arn_member].as_str().unwrap_or_default().to_string())
                .collect();
            assert!(
                reported.len() <= page_size,
                "case {case:?}: a page of {} exceeds the page size {page_size}",
                reported.len()
            );
            seen.extend(reported);
            pages += 1;
            match page.get("nextToken").and_then(Value::as_str) {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
            assert!(
                pages <= expected.len() + 1,
                "case {case:?}: the walk did not terminate after {pages} pages"
            );
        }
        assert!(
            pages > 1,
            "case {case:?}: the walk must cross a page boundary, walked {pages}"
        );
        let walked = seen.clone();
        seen.sort();
        assert_eq!(
            &seen, expected,
            "case {case:?}: the pages together must be exactly the stored records, once \
             each, got {walked:?}"
        );
    }
}

#[test]
fn a_cursor_decodes_under_its_own_listing_tag_and_under_no_other() {
    // The encoder and decoder the handlers share, over every ordered pair of this
    // service's listing tags and over keys of several forms: a cluster ARN, a snapshot
    // ARN of the same account and region (which sorts BELOW it), and an empty key.
    let tags = [
        (
            "ListClusters",
            state::CLUSTERS_PAGE_TOKEN_TAG,
        ),
        (
            "ListClusterSnapshots",
            state::CLUSTER_SNAPSHOTS_PAGE_TOKEN_TAG,
        ),
        (
            "ListPendingMaintenanceActions",
            state::PENDING_MAINTENANCE_ACTIONS_PAGE_TOKEN_TAG,
        ),
    ];
    let keys = [
        "arn:aws:docdb-elastic:us-east-2:000000000000:cluster/11111111-1111-1111-1111-111111111111",
        "arn:aws:docdb-elastic:us-east-2:000000000000:cluster-snapshot/22222222-2222-2222-2222-222222222222",
        "",
    ];

    for key in keys {
        let mut tokens: Vec<String> = Vec::new();
        for (issuer, tag) in tags {
            let token = state::encode_page_token(tag, key);
            let case = format!("{issuer} cursor for {key:?}");
            assert_eq!(
                state::decode_page_token(tag, &token).as_deref(),
                Some(key),
                "case {case:?}: a cursor must decode under its own tag, got {:?}",
                state::decode_page_token(tag, &token)
            );
            for (other, other_tag) in tags {
                if other_tag == tag {
                    continue;
                }
                let decoded = state::decode_page_token(other_tag, &token);
                assert!(
                    decoded.is_none(),
                    "case {case:?}: it must name no position in {other}'s walk, got \
                     {decoded:?}"
                );
            }
            tokens.push(token);
        }
        for (index, token) in tokens.iter().enumerate() {
            for other in &tokens[index + 1..] {
                assert_ne!(
                    token, other,
                    "case {key:?}: two listings must not issue the same cursor for one \
                     key, got {token:?}"
                );
            }
        }
    }
}
