// SPDX-License-Identifier: CC0-1.0

//! What a retry of `CreateCluster` that OVERLAPS the call it repeats is answered with, end
//! to end over HTTP.
//!
//! The rule these suites assert: **a call to an operation modelled `@idempotent` whose
//! `clientToken` member carries `@idempotencyToken` is answered with what the call that
//! token already served produced, whether that call has finished or is still running — the
//! token is judged in the same critical section that records it, so a retry in flight
//! beside the call it repeats is never refused as a second request.** An SDK reuses the
//! token verbatim precisely when it never saw the first response, which is when that first
//! call may still be executing, so the overlapping retry is the common case rather than an
//! exotic one.
//!
//! `CreateCluster` is one of the two operations of this service carrying such a member
//! (`smithy_query(query="operation", operation="CreateCluster,UpdateCluster")` — both
//! `idempotent: true` with `clientToken` carrying `idempotencyToken: true`), and the only
//! one that mints a cluster, so it is the one whose retry would otherwise meet the refusal
//! of the name the call it repeats took. `UpdateCluster` judges its token and writes its
//! record under one lock it never releases, so no such span exists there.
//!
//! The table below differs along what the rule generalises over: how many copies of the
//! request are in flight at once, the form of the token, which optional members the request
//! carries, and the name and size of the cluster. The controls at the bottom pin the other
//! side of the rule: overlapping creates of one name that are NOT retries of each other
//! (distinct tokens, or no token at all) still leave exactly one cluster and one refusal.
//!
//! Each suite in this crate carries its own request harness (see
//! `all/cluster_lifecycle.rs`): the helpers are private to their module, so the few lines
//! below are the local copy rather than a second implementation of anything the service
//! itself owns.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::collections::BTreeSet;
use std::sync::Arc;

/// The region every suite here signs with.
const REGION: &str = "eu-west-2";

/// The sentence this service answers when a cluster already holds the requested name —
/// what an overlapping create that is NOT a retry of the minting call meets.
const CLUSTER_NAME_TAKEN: &str = "A cluster already exists with given name";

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

/// A `CreateCluster` body with every required member, `extras` merged over it and
/// `client_token` carried when the row sends one.
fn create_body(name: &str, client_token: Option<&str>, extras: &Value) -> Value {
    let mut body = json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": 1,
    });
    let members: &mut Map<String, Value> = body.as_object_mut().expect("an object body");
    if let Some(extra) = extras.as_object() {
        for (key, value) in extra {
            members.insert(key.clone(), value.clone());
        }
    }
    if let Some(token) = client_token {
        members.insert("clientToken".to_string(), json!(token));
    }
    body
}

/// `POST /cluster` — one `CreateCluster` call.
async fn create(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/cluster", Some(body.clone())).await
}

/// Issue several `CreateCluster` calls that are all in flight at once, and return each
/// answer in the order the bodies were given.
///
/// `tokio::join!` drives its arms on one task, so each call runs up to its first await —
/// the data-plane socket the handler opens before it writes anything — before any of them
/// gets to finish. That is exactly the span an SDK's retry arrives in.
async fn all_at_once(router: &MultiServiceRouter, bodies: &[Value]) -> Vec<(u16, Value)> {
    match bodies {
        [one] => vec![create(router, one).await],
        [one, two] => {
            let (a, b) = tokio::join!(create(router, one), create(router, two));
            vec![a, b]
        }
        [one, two, three] => {
            let (a, b, c) = tokio::join!(
                create(router, one),
                create(router, two),
                create(router, three),
            );
            vec![a, b, c]
        }
        [one, two, three, four] => {
            let (a, b, c, d) = tokio::join!(
                create(router, one),
                create(router, two),
                create(router, three),
                create(router, four),
            );
            vec![a, b, c, d]
        }
        other => panic!("this harness issues one to four calls at once, not {}", other.len()),
    }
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

/// The ARN of a cluster an operation answered with.
fn arn_of(case: &str, cluster: &Value) -> String {
    cluster["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {cluster}"))
        .to_string()
}

/// How many clusters `ListClusters` reports under `name`.
async fn clusters_named(router: &MultiServiceRouter, case: &str, name: &str) -> usize {
    let (status, listing) = call(router, "GET", "/clusters", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListClusters must answer 200, got {status} with {listing}"
    );
    listing["clusters"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: ListClusters must carry `clusters`, got {listing}")
        })
        .iter()
        .filter(|cluster| cluster["clusterName"].as_str() == Some(name))
        .count()
}

/// One row: a request, the token every copy of it carries, and how many copies are in
/// flight at once.
struct OverlapRow {
    case: &'static str,
    name: String,
    token: String,
    /// How many identical copies of the request are issued at once.
    copies: usize,
    extras: Value,
}

/// Overlapping retries differing in how many are in flight at once, in the form of the
/// token, in the optional members the request carries and in the cluster name.
///
/// `clientToken` is modelled as a plain `String` with `idempotencyToken: true` and no
/// length bound or pattern (`smithy_query(query="operation", operation="CreateCluster")`),
/// so the rows spell it as a UUID, as one character, as 64 characters and outside ASCII.
fn overlap_rows() -> Vec<OverlapRow> {
    vec![
        OverlapRow {
            case: "two at once, the required members only, a UUID token",
            name: "overlap-retry".to_string(),
            token: "11111111-1111-1111-1111-111111111111".to_string(),
            copies: 2,
            extras: json!({}),
        },
        OverlapRow {
            case: "two at once, every optional member too, a one-character token",
            name: "overlap-every-member".to_string(),
            token: "t".to_string(),
            copies: 2,
            extras: json!({
                "shardInstanceCount": 2,
                "backupRetentionPeriod": 7,
                "preferredMaintenanceWindow": "Tue:04:00-Tue:04:30",
                "preferredBackupWindow": "02:00-02:30",
                "subnetIds": ["subnet-11111111", "subnet-22222222"],
                "vpcSecurityGroupIds": ["sg-33333333"],
                "kmsKeyId": "alias/docdb-elastic-overlap",
                "tags": {"env": "test", "owner": "overlap-suite"},
            }),
        },
        OverlapRow {
            case: "three at once, a token outside ASCII, two shards",
            name: "overlap-non-ascii-token".to_string(),
            token: "jeton-de-réessai-✓".to_string(),
            copies: 3,
            extras: json!({"shardCount": 2}),
        },
        OverlapRow {
            // The longest well-formed name: a letter and 62 more characters, the upper
            // bound of `clusterName` ("Must contain from 1 to 63 letters, numbers, or
            // hyphens. The first character must be a letter").
            case: "four at once, a 64-character token, the longest allowed cluster name",
            name: format!("z{}", "y".repeat(62)),
            token: "k".repeat(64),
            copies: 4,
            extras: json!({"tags": {"size": "longest"}}),
        },
    ]
}

#[tokio::test]
async fn overlapping_retries_of_one_create_all_answer_the_single_cluster_the_token_minted() {
    let router = emulator();
    for row in overlap_rows() {
        let case = row.case;
        let body = create_body(&row.name, Some(&row.token), &row.extras);
        let bodies = vec![body.clone(); row.copies];

        let answers = all_at_once(&router, &bodies).await;
        for (index, (status, response)) in answers.iter().enumerate() {
            assert_eq!(
                *status, 200,
                "case {case:?}: copy {index} of {} must answer 200, got {status} with \
                 {response}",
                row.copies
            );
        }
        // Every copy carries the SAME cluster: one of them minted it and the rest are its
        // retry, so no copy may be answered a cluster of its own.
        let first = answers[0].1["cluster"].clone();
        for (index, (_, response)) in answers.iter().enumerate() {
            assert_eq!(
                response["cluster"], first,
                "case {case:?}: copy {index} must answer the cluster the token minted \
                 ({first}), got {response}"
            );
        }
        let arns: BTreeSet<String> = answers
            .iter()
            .map(|(_, response)| arn_of(case, &response["cluster"]))
            .collect();
        assert_eq!(
            arns.len(),
            1,
            "case {case:?}: overlapping retries must name exactly one cluster, got {arns:?}"
        );

        // And exactly one cluster was minted under the name, whatever the fan-out.
        let cluster_arn = arn_of(case, &first);
        assert_eq!(
            clusters_named(&router, case, &row.name).await,
            1,
            "case {case:?}: {} overlapping retries must mint exactly one cluster",
            row.copies
        );
        // Round trip: the cluster the race answered is the one the reader reports.
        let stored = get_cluster(&router, case, &cluster_arn).await;
        assert_eq!(
            stored["clusterName"].as_str(),
            Some(row.name.as_str()),
            "case {case:?}: the minted cluster must read back under its name, got {stored}"
        );
        assert!(
            stored["clusterEndpoint"]
                .as_str()
                .is_some_and(|endpoint| endpoint.contains(':')),
            "case {case:?}: the minted cluster must report a host:port endpoint, got {stored}"
        );

        // A later, SEQUENTIAL retry of the same request is the same retry and is answered
        // the same cluster: the record the race wrote is the one the ledger holds.
        let (status, later) = create(&router, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the sequential retry must answer 200, got {status} with {later}"
        );
        assert_eq!(
            arn_of(case, &later["cluster"]),
            cluster_arn,
            "case {case:?}: the sequential retry must answer the same cluster, got {later}"
        );
        assert_eq!(
            clusters_named(&router, case, &row.name).await,
            1,
            "case {case:?}: the sequential retry must have minted no second cluster"
        );
    }
}

#[tokio::test]
async fn overlapping_creates_of_one_name_that_are_not_retries_leave_one_cluster_and_refusals() {
    let router = emulator();
    // The control rows: calls that overlap exactly as the retries above do but are NOT
    // retries of each other, because the token is what makes a repeat idempotent. They
    // differ in how many overlap and in whether they carry a distinct token or none at all.
    let rows: Vec<(&str, &str, Vec<Option<String>>)> = vec![
        (
            "two at once, distinct tokens",
            "overlap-distinct-tokens",
            vec![
                Some("44444444-4444-4444-4444-444444444444".to_string()),
                Some("55555555-5555-5555-5555-555555555555".to_string()),
            ],
        ),
        (
            "two at once, no token at all",
            "overlap-no-token",
            vec![None, None],
        ),
        (
            "three at once, a token on one of them only",
            "overlap-mixed-tokens",
            vec![None, Some("one-token-only".to_string()), None],
        ),
    ];

    for (case, name, tokens) in rows {
        let bodies: Vec<Value> = tokens
            .iter()
            .map(|token| create_body(name, token.as_deref(), &json!({})))
            .collect();
        let answers = all_at_once(&router, &bodies).await;

        let minted: Vec<&(u16, Value)> = answers
            .iter()
            .filter(|(status, _)| *status == 200)
            .collect();
        let refused: Vec<&(u16, Value)> = answers
            .iter()
            .filter(|(status, _)| *status != 200)
            .collect();
        assert_eq!(
            minted.len(),
            1,
            "case {case:?}: exactly one of {} overlapping creates may mint the name, got \
             {answers:?}",
            answers.len()
        );
        assert_eq!(
            refused.len(),
            answers.len() - 1,
            "case {case:?}: every create that is not the minting one must be refused, got \
             {answers:?}"
        );

        let cluster_arn = arn_of(case, &minted[0].1["cluster"]);
        for (index, (status, response)) in refused.iter().enumerate() {
            assert_eq!(
                *status, 409,
                "case {case:?}: refusal {index} must be HTTP 409, got {status} with {response}"
            );
            assert_eq!(
                error_code(response),
                "ConflictException",
                "case {case:?}: refusal {index} must be a ConflictException, got {response}"
            );
            assert_eq!(
                response["message"].as_str(),
                Some(CLUSTER_NAME_TAKEN),
                "case {case:?}: refusal {index} must carry the taken-name sentence, got \
                 {response}"
            );
            assert_eq!(
                response["resourceId"].as_str(),
                Some(cluster_arn.as_str()),
                "case {case:?}: refusal {index} must name the cluster holding the name, got \
                 {response}"
            );
        }
        assert_eq!(
            clusters_named(&router, case, name).await,
            1,
            "case {case:?}: overlapping creates of one name must leave exactly one cluster"
        );
    }
}
