// SPDX-License-Identifier: CC0-1.0

//! What a RETRY of this service's two `@idempotent` cluster writes is answered with, end
//! to end over HTTP.
//!
//! The rule these suites assert: **a call to an operation modelled `@idempotent` whose
//! `clientToken` member carries `@idempotencyToken` is answered, when the token has
//! already served a call of that operation, with what that call produced — it acts no
//! second time and it is not refused.** An SDK fills that member in and reuses it verbatim
//! when it retries a call whose response it never saw, so the retry must be answered with
//! the cluster the first call minted or changed rather than with a `ConflictException`
//! about the name that call took or the change it is still carrying. The token's record
//! lives as long as the cluster it names: once the cluster is deleted the token serves a
//! request of its own again.
//!
//! The two operations the rule covers are `CreateCluster` and `UpdateCluster`
//! (`smithy_query(query="operation", operation="CreateCluster,UpdateCluster")` — both
//! `idempotent: true` with `clientToken` carrying `idempotencyToken: true`); no other
//! operation of this service models such a member.
//!
//! The tables below differ along what the rule generalises over: which optional members the
//! request carries, the form of the token itself (the member is a plain `String` in the
//! model, with no length bound and no pattern, so a row may spell it any way a caller
//! can), the name and size of the cluster, which member a modification changes and how
//! many, whether the request changes anything at all, and whether the cluster's previous
//! change has settled by the time the retry arrives.
//!
//! Each suite in this crate carries its own request harness (see
//! `all/cluster_lifecycle.rs`): the helpers are private to their module, so the few lines
//! below are the local copy rather than a second implementation of anything the service
//! itself owns.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;
use std::time::Duration;

/// The region every suite here signs with.
const REGION: &str = "eu-west-2";

/// The sentence this service answers when a cluster already holds the requested name —
/// what a create that is NOT a retry of the minting call meets.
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

/// One `CreateCluster` call that must succeed, returning the `Cluster` it answered.
async fn create_ok(router: &MultiServiceRouter, case: &str, body: &Value) -> Value {
    let (status, response) = create(router, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    response["cluster"].clone()
}

/// `PUT /cluster/{clusterArn}` — one `UpdateCluster` call, with `client_token` carried when
/// the row sends one.
async fn update(
    router: &MultiServiceRouter,
    cluster_arn: &str,
    patch: &Value,
    client_token: Option<&str>,
) -> (u16, Value) {
    let mut body = patch.clone();
    if let Some(token) = client_token {
        body.as_object_mut()
            .expect("an object patch")
            .insert("clientToken".to_string(), json!(token));
    }
    let path = format!("/cluster/{}", label(cluster_arn));
    call(router, "PUT", &path, Some(body)).await
}

/// One `UpdateCluster` call that must succeed, returning the `Cluster` it answered.
async fn update_ok(
    router: &MultiServiceRouter,
    case: &str,
    cluster_arn: &str,
    patch: &Value,
    client_token: Option<&str>,
) -> Value {
    let (status, response) = update(router, cluster_arn, patch, client_token).await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateCluster must answer 200, got {status} with {response}"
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

/// Poll `GetCluster` until the cluster reports `ACTIVE` — the status the clock owes it a
/// short span after the call that started its current transition — and return it.
///
/// The deadline is deliberately generous (a minute of 50 ms looks): the wait is for the
/// CONDITION, so a loaded host cannot exhaust it.
async fn wait_until_active(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    for _ in 0..1200 {
        let cluster = get_cluster(router, case, cluster_arn).await;
        if cluster["status"].as_str() == Some("ACTIVE") {
            return cluster;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("case {case:?}: the cluster never settled to ACTIVE");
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
        .unwrap_or_else(|| panic!("case {case:?}: ListClusters must carry `clusters`, got {listing}"))
        .iter()
        .filter(|cluster| cluster["clusterName"].as_str() == Some(name))
        .count()
}

/// One `CreateCluster` row: the members it carries and the token it is sent with.
struct CreateRow {
    case: &'static str,
    name: String,
    token: String,
    extras: Value,
}

/// Creates differing in the optional members they carry, in the length and shape of the
/// cluster name, and in the form of the client token.
///
/// `clientToken` is modelled as a plain `String` with `idempotencyToken: true` and no
/// length bound or pattern (`smithy_query(query="operation", operation="CreateCluster")`),
/// so the rows spell it as a UUID, as one character, as 64 characters and outside ASCII.
fn create_rows() -> Vec<CreateRow> {
    vec![
        CreateRow {
            case: "the required members only, a UUID token",
            name: "retry-minimal".to_string(),
            token: "11111111-1111-1111-1111-111111111111".to_string(),
            extras: json!({}),
        },
        CreateRow {
            case: "every optional member too, a one-character token",
            name: "retry-every-member".to_string(),
            token: "t".to_string(),
            extras: json!({
                "shardInstanceCount": 2,
                "backupRetentionPeriod": 7,
                "preferredMaintenanceWindow": "Tue:04:00-Tue:04:30",
                "preferredBackupWindow": "02:00-02:30",
                "subnetIds": ["subnet-11111111", "subnet-22222222"],
                "vpcSecurityGroupIds": ["sg-33333333"],
                "kmsKeyId": "alias/docdb-elastic-retry",
                "tags": {"env": "test", "owner": "retry-suite"},
            }),
        },
        CreateRow {
            // The longest well-formed name: a letter and 62 more characters, the upper
            // bound of `clusterName` ("Must contain from 1 to 63 letters, numbers, or
            // hyphens. The first character must be a letter").
            case: "the longest allowed cluster name, a 64-character token",
            name: format!("z{}", "y".repeat(62)),
            token: "k".repeat(64),
            extras: json!({"tags": {"size": "longest"}}),
        },
        CreateRow {
            case: "a token outside ASCII",
            name: "retry-non-ascii-token".to_string(),
            token: "jeton-de-réessai-✓".to_string(),
            extras: json!({"shardCount": 2}),
        },
    ]
}

#[tokio::test]
async fn a_retried_create_answers_the_cluster_its_client_token_already_minted() {
    let router = emulator();
    for row in create_rows() {
        let case = row.case;
        let body = create_body(&row.name, Some(&row.token), &row.extras);
        let minted = create_ok(&router, case, &body).await;
        let cluster_arn = arn_of(case, &minted);

        // The SDK's retry: the identical request with the identical token. It is answered
        // with the cluster that token minted, byte for byte what the first call answered —
        // no second cluster, no refusal of the name the first call took.
        let retried = create_ok(&router, case, &body).await;
        assert_eq!(
            retried, minted,
            "case {case:?}: the retry must answer the cluster the token already minted \
             ({minted}), got {retried}"
        );
        assert_eq!(
            clusters_named(&router, case, &row.name).await,
            1,
            "case {case:?}: the retry must have minted no second cluster"
        );

        // The answer is read from the STORED record, so once the clock-owed transition has
        // been materialised the retry reports the settled cluster — the same cluster a read
        // reports, not a frozen copy of the first response.
        let settled = wait_until_active(&router, case, &cluster_arn).await;
        let retried_again = create_ok(&router, case, &body).await;
        assert_eq!(
            retried_again, settled,
            "case {case:?}: the retry must answer the cluster as stored ({settled}), got \
             {retried_again}"
        );

        // A create of the same name that is NOT that retry is still refused: the token is
        // what makes a repeat idempotent, so a different token and no token at all both
        // meet the taken name.
        for (attempt, token) in [
            ("a different client token", Some("a-fresh-token")),
            ("no client token at all", None),
        ] {
            let other = create_body(&row.name, token, &row.extras);
            let (status, response) = create(&router, &other).await;
            assert_eq!(
                status, 409,
                "case {case:?} / {attempt}: a taken cluster name must answer HTTP 409, got \
                 {status} with {response}"
            );
            assert_eq!(
                error_code(&response),
                "ConflictException",
                "case {case:?} / {attempt}: expected a ConflictException, got {response}"
            );
            assert_eq!(
                response["message"].as_str(),
                Some(CLUSTER_NAME_TAKEN),
                "case {case:?} / {attempt}: expected the taken-name sentence, got {response}"
            );
            assert_eq!(
                response["resourceId"].as_str(),
                Some(cluster_arn.as_str()),
                "case {case:?} / {attempt}: resourceId must name the cluster holding the \
                 name, got {response}"
            );
        }

        // Positive control: a fresh token asking for a free name is a call of its own and
        // mints a cluster of its own.
        let other_name = format!("{}-second", &row.name[..row.name.len().min(50)]);
        let fresh = create_body(
            &other_name,
            Some(&format!("{}-second", row.token)),
            &row.extras,
        );
        let second = create_ok(&router, case, &fresh).await;
        assert_ne!(
            arn_of(case, &second),
            cluster_arn,
            "case {case:?}: a fresh token and a free name must mint a second cluster, got \
             {second}"
        );
    }
}

#[tokio::test]
async fn a_deleted_clusters_client_token_serves_a_create_of_its_own_again() {
    let router = emulator();
    // Rows differing in the form of the token, because the record's life is the cluster's
    // whatever the token is spelled like.
    for (case, name, token) in [
        (
            "a UUID token",
            "token-release-uuid",
            "22222222-2222-2222-2222-222222222222",
        ),
        ("a one-character token", "token-release-short", "r"),
        (
            "a token outside ASCII",
            "token-release-non-ascii",
            "jeton-libéré",
        ),
    ] {
        let body = create_body(name, Some(token), &json!({}));
        let first = create_ok(&router, case, &body).await;
        let first_arn = arn_of(case, &first);
        wait_until_active(&router, case, &first_arn).await;

        let (status, response) = call(
            &router,
            "DELETE",
            &format!("/cluster/{}", label(&first_arn)),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteCluster must answer 200, got {status} with {response}"
        );

        // The token named a cluster this store no longer holds, so the same request is a
        // create of its own: it mints a new cluster rather than answering with the ARN of
        // the one that is gone.
        let second = create_ok(&router, case, &body).await;
        let second_arn = arn_of(case, &second);
        assert_ne!(
            second_arn, first_arn,
            "case {case:?}: the deleted cluster's token must mint a new cluster, got {second}"
        );
        let read_back = get_cluster(&router, case, &second_arn).await;
        assert_eq!(
            read_back["clusterName"].as_str(),
            Some(name),
            "case {case:?}: the new cluster must read back under its name, got {read_back}"
        );
    }
}

/// One `UpdateCluster` row: the patch it sends and the members that patch must leave on the
/// cluster.
struct UpdateRow {
    case: &'static str,
    name: &'static str,
    patch: Value,
    /// `(member, value)` pairs the applied change must leave on the cluster. Empty for a
    /// request that names no updatable member.
    expected: Vec<(&'static str, Value)>,
}

/// Modifications differing in which member they carry, in how many, and in whether they
/// change anything at all.
fn update_rows() -> Vec<UpdateRow> {
    vec![
        UpdateRow {
            case: "a shard count",
            name: "retry-update-shards",
            patch: json!({"shardCount": 3}),
            expected: vec![("shardCount", json!(3))],
        },
        UpdateRow {
            case: "a shard capacity",
            name: "retry-update-capacity",
            patch: json!({"shardCapacity": 8}),
            expected: vec![("shardCapacity", json!(8))],
        },
        UpdateRow {
            case: "a backup retention period",
            name: "retry-update-retention",
            patch: json!({"backupRetentionPeriod": 7}),
            expected: vec![("backupRetentionPeriod", json!(7))],
        },
        UpdateRow {
            case: "a maintenance window",
            name: "retry-update-window",
            patch: json!({"preferredMaintenanceWindow": "Wed:05:30-Wed:06:00"}),
            expected: vec![(
                "preferredMaintenanceWindow",
                json!("Wed:05:30-Wed:06:00"),
            )],
        },
        UpdateRow {
            case: "a list of subnets",
            name: "retry-update-subnets",
            patch: json!({"subnetIds": ["subnet-aaaaaaaa", "subnet-bbbbbbbb"]}),
            expected: vec![(
                "subnetIds",
                json!(["subnet-aaaaaaaa", "subnet-bbbbbbbb"]),
            )],
        },
        UpdateRow {
            case: "three members at once",
            name: "retry-update-several",
            patch: json!({
                "shardInstanceCount": 2,
                "preferredBackupWindow": "03:00-03:30",
                "vpcSecurityGroupIds": ["sg-cccccccc"],
            }),
            expected: vec![
                ("shardInstanceCount", json!(2)),
                ("preferredBackupWindow", json!("03:00-03:30")),
                ("vpcSecurityGroupIds", json!(["sg-cccccccc"])),
            ],
        },
        UpdateRow {
            case: "no updatable member at all",
            name: "retry-update-nothing",
            patch: json!({}),
            expected: Vec::new(),
        },
    ]
}

#[tokio::test]
async fn a_retried_update_answers_the_cluster_it_already_changed_and_applies_nothing_again() {
    let router = emulator();
    for row in update_rows() {
        let case = row.case;
        let token = format!("update-token-{}", row.name);
        let cluster = create_ok(&router, case, &create_body(row.name, None, &json!({}))).await;
        let cluster_arn = arn_of(case, &cluster);
        wait_until_active(&router, case, &cluster_arn).await;

        let applied = update_ok(&router, case, &cluster_arn, &row.patch, Some(&token)).await;
        for (member, value) in &row.expected {
            assert_eq!(
                &applied[member], value,
                "case {case:?}: the update must leave {member} as {value}, got {applied}"
            );
        }
        let moved_status = match row.expected.is_empty() {
            // A request that named no updatable member changed nothing, so it moved no
            // status either.
            true => "ACTIVE",
            false => "UPDATING",
        };
        assert_eq!(
            applied["status"].as_str(),
            Some(moved_status),
            "case {case:?}: an applied change must report {moved_status}, got {applied}"
        );

        // The SDK's retry, arriving while the change it repeats is still in flight: it is
        // answered with the cluster that call produced — exactly the first answer — and NOT
        // refused as a second modification of a cluster that is already being modified.
        let retried = update_ok(&router, case, &cluster_arn, &row.patch, Some(&token)).await;
        assert_eq!(
            retried, applied,
            "case {case:?}: the retry must answer the cluster the token already changed \
             ({applied}), got {retried}"
        );

        // Once the clock-owed transition has been materialised, the retry still answers the
        // stored cluster and moves nothing: a cluster reported ACTIVE here is the proof the
        // change was not applied a second time, whatever the pace of the host.
        let settled = wait_until_active(&router, case, &cluster_arn).await;
        let retried_again = update_ok(&router, case, &cluster_arn, &row.patch, Some(&token)).await;
        assert_eq!(
            retried_again, settled,
            "case {case:?}: the retry must answer the settled cluster ({settled}), got \
             {retried_again}"
        );
        assert_eq!(
            retried_again["status"].as_str(),
            Some("ACTIVE"),
            "case {case:?}: a retry applies nothing, so it starts no transition, got \
             {retried_again}"
        );

        // Positive control: the same request under a FRESH token is a modification of its
        // own, so it is applied and moves the status.
        let fresh = update_ok(
            &router,
            case,
            &cluster_arn,
            &row.patch,
            Some(&format!("{token}-fresh")),
        )
        .await;
        assert_eq!(
            fresh["status"].as_str(),
            Some(moved_status),
            "case {case:?}: a fresh token must be a modification of its own reporting \
             {moved_status}, got {fresh}"
        );
    }
}

#[tokio::test]
async fn an_update_token_remembered_against_one_cluster_does_not_answer_another() {
    let router = emulator();
    let case = "one token, two clusters";
    // A client token is remembered against the cluster the call it served acted on, so a
    // request about a DIFFERENT cluster is a call of its own even when it carries it.
    let token = "33333333-3333-3333-3333-333333333333";
    let first = create_ok(&router, case, &create_body("token-scope-one", None, &json!({}))).await;
    let first_arn = arn_of(case, &first);
    let second = create_ok(&router, case, &create_body("token-scope-two", None, &json!({}))).await;
    let second_arn = arn_of(case, &second);
    wait_until_active(&router, case, &first_arn).await;
    wait_until_active(&router, case, &second_arn).await;

    let patch = json!({"shardCapacity": 4});
    let applied = update_ok(&router, case, &first_arn, &patch, Some(token)).await;
    assert_eq!(
        arn_of(case, &applied),
        first_arn,
        "case {case:?}: the first update must answer the cluster it addressed, got {applied}"
    );

    let other = update_ok(&router, case, &second_arn, &patch, Some(token)).await;
    assert_eq!(
        arn_of(case, &other),
        second_arn,
        "case {case:?}: a request about another cluster must be answered about THAT cluster, \
         got {other}"
    );
    assert_eq!(
        other["shardCapacity"], json!(4),
        "case {case:?}: the change must have been applied to the second cluster, got {other}"
    );
    assert_eq!(
        other["status"].as_str(),
        Some("UPDATING"),
        "case {case:?}: the second cluster's own modification must move its status, got {other}"
    );
}

/// One row of the table below: how many clusters the ONE token is sent about, the
/// modification it carries, the form of the token, and the order the retries arrive in.
struct SharedTokenRow {
    case: &'static str,
    /// The cluster names the row creates, in the order the token is sent about them.
    names: Vec<&'static str>,
    patch: Value,
    token: String,
    /// Whether the retries arrive in the reverse of the order the calls were made, so the
    /// row does not depend on the last call being the one retried first.
    retry_in_reverse: bool,
}

/// Rows differing along what the rule generalises over: how many clusters one token is sent
/// about, which members the modification carries and how many, whether it carries an
/// updatable member at all, the form of the token (a plain `String` with
/// `idempotencyToken: true` and no length bound or pattern —
/// `smithy_query(query="operation", operation="UpdateCluster")`), and the order the retries
/// arrive in.
fn shared_token_rows() -> Vec<SharedTokenRow> {
    vec![
        SharedTokenRow {
            case: "two clusters, a shard capacity, a UUID token, retried in order",
            names: vec!["shared-token-capacity-one", "shared-token-capacity-two"],
            patch: json!({"shardCapacity": 4}),
            token: "44444444-4444-4444-4444-444444444444".to_string(),
            retry_in_reverse: false,
        },
        SharedTokenRow {
            case: "two clusters, a shard count, a one-character token, retried in reverse",
            names: vec!["shared-token-shards-one", "shared-token-shards-two"],
            patch: json!({"shardCount": 2}),
            token: "s".to_string(),
            retry_in_reverse: true,
        },
        SharedTokenRow {
            case: "three clusters, three members at once, a token outside ASCII, retried in \
                   reverse",
            names: vec![
                "shared-token-several-one",
                "shared-token-several-two",
                "shared-token-several-three",
            ],
            patch: json!({
                "shardInstanceCount": 2,
                "preferredBackupWindow": "04:00-04:30",
                "vpcSecurityGroupIds": ["sg-44444444"],
            }),
            token: "jeton-partagé-✓".to_string(),
            retry_in_reverse: true,
        },
        SharedTokenRow {
            case: "two clusters, no updatable member, a 64-character token, retried in order",
            names: vec!["shared-token-nothing-one", "shared-token-nothing-two"],
            patch: json!({}),
            token: "n".repeat(64),
            retry_in_reverse: false,
        },
    ]
}

#[tokio::test]
async fn one_client_token_sent_about_several_clusters_keeps_a_retry_for_each() {
    let router = emulator();
    for row in shared_token_rows() {
        let case = row.case;
        let members: Vec<(String, Value)> = row
            .patch
            .as_object()
            .expect("an object patch")
            .iter()
            .map(|(member, value)| (member.clone(), value.clone()))
            .collect();
        // A request that names no updatable member changed nothing, so it moved no status.
        let moved_status = match members.is_empty() {
            true => "ACTIVE",
            false => "UPDATING",
        };

        let mut arns = Vec::new();
        for name in &row.names {
            let cluster = create_ok(&router, case, &create_body(name, None, &json!({}))).await;
            arns.push(arn_of(case, &cluster));
        }
        for arn in &arns {
            wait_until_active(&router, case, arn).await;
        }

        // The one token, sent about each cluster in turn: a request about another cluster is
        // a call of its own, so each is applied to the cluster it addressed.
        let mut applied = Vec::new();
        for arn in &arns {
            let answer = update_ok(&router, case, arn, &row.patch, Some(&row.token)).await;
            assert_eq!(
                arn_of(case, &answer),
                *arn,
                "case {case:?}: the update must answer the cluster it addressed ({arn}), got \
                 {answer}"
            );
            for (member, value) in &members {
                assert_eq!(
                    &answer[member], value,
                    "case {case:?}: the update of {arn} must leave {member} as {value}, got \
                     {answer}"
                );
            }
            assert_eq!(
                answer["status"].as_str(),
                Some(moved_status),
                "case {case:?}: the update of {arn} must report {moved_status}, got {answer}"
            );
            applied.push(answer);
        }

        // The SDK's retry of EACH of those calls, every one of them arriving while the change
        // it repeats is still in flight: each is answered with the cluster that call produced.
        // A record the service remembered against the token alone would name only the cluster
        // of the LAST call, so every earlier retry would be taken for a second modification
        // and refused with a 409 about a change still in flight.
        let mut retry_order: Vec<usize> = (0..arns.len()).collect();
        if row.retry_in_reverse {
            retry_order.reverse();
        }
        for index in retry_order {
            let arn = &arns[index];
            let (status, response) = update(&router, arn, &row.patch, Some(&row.token)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the retry of the update to {arn} must answer 200, got {status} \
                 with {response}"
            );
            assert_eq!(
                response["cluster"], applied[index],
                "case {case:?}: the retry of the update to {arn} must answer the cluster that \
                 call produced ({}), got {response}",
                applied[index]
            );
        }

        // Once each cluster's clock-owed transition has been materialised, the retry answers
        // the stored cluster and still applies nothing: a cluster reported ACTIVE here is the
        // proof none of the retries above started a change of its own.
        for arn in &arns {
            let settled = wait_until_active(&router, case, arn).await;
            let retried = update_ok(&router, case, arn, &row.patch, Some(&row.token)).await;
            assert_eq!(
                retried, settled,
                "case {case:?}: the retry of the update to {arn} must answer the settled \
                 cluster ({settled}), got {retried}"
            );
            assert_eq!(
                retried["status"].as_str(),
                Some("ACTIVE"),
                "case {case:?}: a retry applies nothing, so it starts no transition, got \
                 {retried}"
            );
        }

        // Positive control: the same request about the first cluster under a FRESH token is a
        // modification of its own, so it is applied and moves the status.
        let fresh = update_ok(
            &router,
            case,
            &arns[0],
            &row.patch,
            Some(&format!("{}-fresh", row.token)),
        )
        .await;
        assert_eq!(
            fresh["status"].as_str(),
            Some(moved_status),
            "case {case:?}: a fresh token must be a modification of its own reporting \
             {moved_status}, got {fresh}"
        );
    }
}

#[tokio::test]
async fn a_token_that_served_a_create_still_serves_an_update_of_that_cluster() {
    let router = emulator();
    // The operation a token was sent on is part of the record too, so the create's record
    // and the update's coexist: rows differ in the form of the token and in the member the
    // modification carries.
    for (case, name, token, patch) in [
        (
            "a UUID token",
            "both-writes-uuid",
            "55555555-5555-5555-5555-555555555555".to_string(),
            json!({"shardCapacity": 8}),
        ),
        (
            "a one-character token",
            "both-writes-short",
            "b".to_string(),
            json!({"backupRetentionPeriod": 7}),
        ),
        (
            "a token outside ASCII",
            "both-writes-non-ascii",
            "jeton-des-deux-écritures".to_string(),
            json!({"preferredMaintenanceWindow": "Thu:06:30-Thu:07:00"}),
        ),
    ] {
        let body = create_body(name, Some(&token), &json!({}));
        let minted = create_ok(&router, case, &body).await;
        let cluster_arn = arn_of(case, &minted);
        wait_until_active(&router, case, &cluster_arn).await;

        // The same token on the OTHER operation is a different request, so it is applied
        // rather than answered with what the create produced.
        let applied = update_ok(&router, case, &cluster_arn, &patch, Some(&token)).await;
        for (member, value) in patch.as_object().expect("an object patch") {
            assert_eq!(
                &applied[member], value,
                "case {case:?}: the update must leave {member} as {value}, got {applied}"
            );
        }
        assert_eq!(
            applied["status"].as_str(),
            Some("UPDATING"),
            "case {case:?}: the update must be applied and move the status, got {applied}"
        );

        // Both records are still held: the create's token answers the retry of the create,
        // and the update's answers the retry of the update, each with the cluster as stored.
        let retried_update = update_ok(&router, case, &cluster_arn, &patch, Some(&token)).await;
        assert_eq!(
            retried_update, applied,
            "case {case:?}: the retry of the update must answer the cluster that call \
             produced ({applied}), got {retried_update}"
        );
        let retried_create = create_ok(&router, case, &body).await;
        assert_eq!(
            retried_create, applied,
            "case {case:?}: the retry of the create must still answer the cluster that token \
             minted, as stored ({applied}), got {retried_create}"
        );
        assert_eq!(
            clusters_named(&router, case, name).await,
            1,
            "case {case:?}: neither retry may have minted a second cluster"
        );
    }
}
