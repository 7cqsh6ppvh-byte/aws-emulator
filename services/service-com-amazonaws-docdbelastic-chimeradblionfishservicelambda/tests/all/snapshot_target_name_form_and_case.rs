// SPDX-License-Identifier: CC0-1.0

//! The name form and the case rule of the snapshot-name members.
//!
//! Two rules are asserted here.
//!
//! FORM: a name member whose documentation states a form is held to the WHOLE of it, not
//! to the length half alone. `CopyClusterSnapshotInput$targetSnapshotName` states one
//! ("Must contain from 1 to 63 letters, numbers, or hyphens. The first character must be
//! a letter. Cannot end with a hyphen or contain two consecutive hyphens"), so a value
//! breaking any clause of it is `ValidationException` (HTTP 400) and mints nothing, while
//! `CreateClusterSnapshotInput$snapshotName`, whose documentation states no form, keeps
//! taking any name inside its modelled length.
//!
//! CASE: a snapshot name identifies ONE snapshot whatever its spelling
//! (`targetSnapshotName`: "This parameter is not case sensitive"), so a request asking to
//! mint a snapshot under a name an existing snapshot holds in any case is the taken-name
//! `ConflictException` (HTTP 409) — on every operation that mints a snapshot — and the
//! name becomes free again, in every spelling, once the snapshot holding it is deleted.
//!
//! The rules generalise over the value, so the tables below span the length bounds and one
//! step past each, every clause of the form, ASCII and non-ASCII characters, and names
//! differing from a stored one only in case.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// The region the suites sign with.
const REGION: &str = "eu-west-2";

/// The inclusive length bounds of both snapshot-name members.
///
/// Source: `smithy_query(query="operation", operation="CreateClusterSnapshot,CopyClusterSnapshot")`
/// — `snapshotName` and `targetSnapshotName` both carry `length(min: 1, max: 63)`.
const SNAPSHOT_NAME_LEN: (usize, usize) = (1, 63);

/// The sentence this service answers when a snapshot already holds the requested name.
const SNAPSHOT_SENTENCE: &str = "A snapshot already exists with given name";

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

/// Percent-encode one `@httpLabel` value, the way an AWS SDK does.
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

/// Create a cluster that must succeed, returning its `clusterArn`.
async fn create_cluster(router: &MultiServiceRouter, name: &str) -> String {
    let (status, response) = call(
        router,
        "POST",
        "/cluster",
        Some(json!({
            "clusterName": name,
            "authType": "PLAIN_TEXT",
            "adminUserName": "admin",
            "adminUserPassword": "Secret123!",
            "shardCapacity": 2,
            "shardCount": 1,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {name:?}: the fixture cluster must be created, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .expect("the created cluster carries its ARN")
        .to_string()
}

/// `CreateClusterSnapshot` of `cluster_arn` under `name`: its status and body.
async fn create_snapshot(
    router: &MultiServiceRouter,
    cluster_arn: &str,
    name: &str,
) -> (u16, Value) {
    call(
        router,
        "POST",
        "/cluster-snapshot",
        Some(json!({"clusterArn": cluster_arn, "snapshotName": name})),
    )
    .await
}

/// `CreateClusterSnapshot` that must succeed, returning the new `snapshotArn`.
async fn snapshot_arn(router: &MultiServiceRouter, cluster_arn: &str, name: &str) -> String {
    let (status, response) = create_snapshot(router, cluster_arn, name).await;
    assert_eq!(
        status, 200,
        "case {name:?}: the fixture snapshot must be created, got {status} with {response}"
    );
    response["snapshot"]["snapshotArn"]
        .as_str()
        .expect("the created snapshot carries its ARN")
        .to_string()
}

/// `CopyClusterSnapshot` of `source_arn` under `target`: its status and body.
async fn copy_snapshot(
    router: &MultiServiceRouter,
    source_arn: &str,
    target: &str,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/cluster-snapshot/{}/copy", label(source_arn)),
        Some(json!({"targetSnapshotName": target})),
    )
    .await
}

/// Every `snapshotName` `ListClusterSnapshots` reports.
async fn listed_names(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let (status, listing) = call(router, "GET", "/cluster-snapshots", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListClusterSnapshots must answer, got {status} with {listing}"
    );
    listing["snapshots"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the listing must carry `snapshots`"))
        .iter()
        .map(|s| s["snapshotName"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// One row of the form table: a `targetSnapshotName` and whether the documented form
/// admits it.
struct FormRow {
    case: &'static str,
    name: String,
    accepted: bool,
}

/// The form table: every clause of the documented sentence, each published length bound
/// and one step past it.
fn form_rows() -> Vec<FormRow> {
    let (min, max) = SNAPSHOT_NAME_LEN;
    let row = |case: &'static str, name: String, accepted: bool| FormRow {
        case,
        name,
        accepted,
    };
    vec![
        // Accepted: the length bounds, the documented example, and the character classes
        // the form admits.
        row("the shortest allowed name", "a".repeat(min), true),
        row(
            "a name at the published maximum",
            format!("e{}", "x".repeat(max - 1)),
            true,
        ),
        row(
            "the example the member documents",
            "elastic-cluster-snapshot-5".to_string(),
            true,
        ),
        row(
            "letters, numbers and single hyphens",
            "nightly-2026-10-31".to_string(),
            true,
        ),
        row(
            "an upper-case first letter is a letter",
            "Nightly-1".to_string(),
            true,
        ),
        // Refused: one step past each length bound, then one row per remaining clause.
        row("an empty name", String::new(), false),
        row(
            "a name one character past the maximum",
            format!("f{}", "y".repeat(max)),
            false,
        ),
        row(
            "a first character that is a digit",
            "9lives".to_string(),
            false,
        ),
        row(
            "a first character that is a hyphen",
            "-nightly".to_string(),
            false,
        ),
        row("a trailing hyphen", "nightly-".to_string(), false),
        row("two consecutive hyphens", "nightly--1".to_string(), false),
        row(
            "a character outside letters, numbers and hyphens",
            "Nightly Backup".to_string(),
            false,
        ),
        row("an underscore", "nightly_1".to_string(), false),
        row(
            "a letter outside ASCII",
            "sauvegarde-de-nuit-é".to_string(),
            false,
        ),
    ]
}

#[tokio::test]
async fn copy_cluster_snapshot_holds_its_target_name_to_the_documented_form() {
    let router = emulator();
    let cluster_arn = create_cluster(&router, "form-source").await;
    let source_arn = snapshot_arn(&router, &cluster_arn, "form-source-snap").await;

    let rows = form_rows();
    for row in &rows {
        let case = row.case;
        let (status, response) = copy_snapshot(&router, &source_arn, &row.name).await;
        let expected = if row.accepted { 200 } else { 400 };
        assert_eq!(
            status, expected,
            "case {case:?}: expected HTTP {expected} for targetSnapshotName {:?}, got {status} \
             with {response}",
            row.name
        );
        if row.accepted {
            // The copy carries the name the request asked for, and the reader agrees.
            assert_eq!(
                response["snapshot"]["snapshotName"].as_str(),
                Some(row.name.as_str()),
                "case {case:?}: expected snapshotName {:?}, got {response}",
                row.name
            );
            let arn = response["snapshot"]["snapshotArn"]
                .as_str()
                .expect("the copy carries its ARN")
                .to_string();
            let (status, read) =
                call(&router, "GET", &format!("/cluster-snapshot/{}", label(&arn)), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the copy {arn:?} must be readable, got {status} with {read}"
            );
            assert_eq!(
                read["snapshot"]["snapshotName"].as_str(),
                Some(row.name.as_str()),
                "case {case:?}: the reader must report the stored name {:?}, got {read}",
                row.name
            );
        } else {
            assert_eq!(
                error_code(&response),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {response}"
            );
            let message = response["message"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: the refusal must carry `message`"));
            // A value outside the member's modelled length is refused by that constraint,
            // which words itself; the clauses this service checks itself are worded in
            // its own `Invalid Input - '<subject>'. <rule>` sentence.
            let within_length = (SNAPSHOT_NAME_LEN.0..=SNAPSHOT_NAME_LEN.1)
                .contains(&row.name.chars().count());
            if within_length {
                assert!(
                    message.starts_with("Invalid Input - '") && message.ends_with('.'),
                    "case {case:?}: the refusal must state the subject and then the rule as one \
                     sentence, got {message:?}"
                );
            }
        }
    }

    // A refused copy left nothing behind: only the source and the names the form admits
    // are stored.
    let mut listed = listed_names(&router, "form listing").await;
    listed.sort();
    let mut expected: Vec<String> = rows
        .iter()
        .filter(|row| row.accepted)
        .map(|row| row.name.clone())
        .chain(["form-source-snap".to_string()])
        .collect();
    expected.sort();
    assert_eq!(
        listed, expected,
        "case form listing: expected exactly {expected:?}, got {listed:?}"
    );

    // The contrast the model draws: `snapshotName` documents no form, so the names the
    // copy target refuses are still legal snapshot names inside the modelled length.
    for row in rows.iter().filter(|row| {
        !row.accepted && (SNAPSHOT_NAME_LEN.0..=SNAPSHOT_NAME_LEN.1).contains(&row.name.chars().count())
    }) {
        let case = row.case;
        let (status, response) = create_snapshot(&router, &cluster_arn, &row.name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateClusterSnapshot documents no name form, so {:?} must be \
             accepted, got {status} with {response}",
            row.name
        );
    }
}

/// One row of the case table: a name a snapshot is created under, a name a later request
/// asks for, and whether the two are the same name.
struct CaseRow {
    case: &'static str,
    created: &'static str,
    requested: &'static str,
    same_name: bool,
}

#[tokio::test]
async fn a_snapshot_name_is_one_name_whatever_its_case() {
    let rows = [
        CaseRow {
            case: "the same spelling",
            created: "nightly-1",
            requested: "nightly-1",
            same_name: true,
        },
        CaseRow {
            case: "the stored name upper-cased",
            created: "weekly-2",
            requested: "WEEKLY-2",
            same_name: true,
        },
        CaseRow {
            case: "the stored name in mixed case",
            created: "monthly-3",
            requested: "MoNtHlY-3",
            same_name: true,
        },
        CaseRow {
            case: "a stored mixed-case name asked for in lower case",
            created: "Backup-7",
            requested: "backup-7",
            same_name: true,
        },
        CaseRow {
            case: "a name differing by more than case",
            created: "hourly-4",
            requested: "hourly-5",
            same_name: false,
        },
    ];

    let router = emulator();
    let cluster_arn = create_cluster(&router, "case-source").await;

    for row in &rows {
        let case = row.case;
        let held_arn = snapshot_arn(&router, &cluster_arn, row.created).await;

        // Both doors onto the name: a copy's `targetSnapshotName` and a create's
        // `snapshotName` take a name out of the same space.
        let (copy_status, copy_body) = copy_snapshot(&router, &held_arn, row.requested).await;
        let (create_status, create_body) =
            create_snapshot(&router, &cluster_arn, row.requested).await;
        if row.same_name {
            for (door, status, body) in [
                ("CopyClusterSnapshot", copy_status, &copy_body),
                ("CreateClusterSnapshot", create_status, &create_body),
            ] {
                assert_eq!(
                    status, 409,
                    "case {case:?} / {door}: {:?} is the name {:?} in another case, so it must \
                     be HTTP 409, got {status} with {body}",
                    row.requested, row.created
                );
                assert_eq!(
                    error_code(body),
                    "ConflictException",
                    "case {case:?} / {door}: expected a ConflictException, got {body}"
                );
                assert_eq!(
                    body["message"].as_str(),
                    Some(SNAPSHOT_SENTENCE),
                    "case {case:?} / {door}: expected the fixed sentence \
                     {SNAPSHOT_SENTENCE:?}, got {body}"
                );
                assert_eq!(
                    body["resourceId"].as_str(),
                    Some(held_arn.as_str()),
                    "case {case:?} / {door}: resourceId must name the snapshot already \
                     holding the name, got {body}"
                );
            }
            // One name means one snapshot: no spelling of it was minted beside the
            // snapshot that holds it.
            let folded = row.requested.to_lowercase();
            let under_the_name = listed_names(&router, case)
                .await
                .into_iter()
                .filter(|name| name.to_lowercase() == folded)
                .count();
            assert_eq!(
                under_the_name, 1,
                "case {case:?}: exactly one snapshot may hold {folded:?} in any spelling, got \
                 {under_the_name}"
            );
        } else {
            assert_eq!(
                copy_status, 200,
                "case {case:?}: {:?} is another name, so the copy must succeed, got \
                 {copy_status} with {copy_body}",
                row.requested
            );
            assert_eq!(
                create_status, 409,
                "case {case:?}: the copy above took {:?}, so the create must now be refused, \
                 got {create_status} with {create_body}",
                row.requested
            );
        }
    }

    // Non-ASCII names fold too: `snapshotName` admits them, and a request differing from
    // a stored one only in case asks for that same stored name.
    let accented = "sauvegarde-de-nuit-é";
    snapshot_arn(&router, &cluster_arn, accented).await;
    let (status, response) = create_snapshot(&router, &cluster_arn, "SAUVEGARDE-DE-NUIT-É").await;
    assert_eq!(
        status, 409,
        "case a non-ASCII name in another case: expected HTTP 409, got {status} with {response}"
    );

    // Deleting the snapshot that holds a name frees it in every spelling: the index is
    // keyed and cleared by the same folded name.
    let freed_arn = snapshot_arn(&router, &cluster_arn, "release-me").await;
    let source_arn = snapshot_arn(&router, &cluster_arn, "release-source").await;
    let (status, deleted) = call(
        &router,
        "DELETE",
        &format!("/cluster-snapshot/{}", label(&freed_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case freeing a name: the snapshot must be deletable, got {status} with {deleted}"
    );
    let (status, response) = copy_snapshot(&router, &source_arn, "RELEASE-ME").await;
    assert_eq!(
        status, 200,
        "case freeing a name: a freed name must be takeable in any spelling, got {status} with \
         {response}"
    );
}
