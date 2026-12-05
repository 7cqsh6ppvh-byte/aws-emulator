// SPDX-License-Identifier: CC0-1.0

//! What a REFUSED `DeleteLocation` does to the account it was refused in, and which
//! locations the refusal applies to, driven end to end over HTTP.
//!
//! RULE: a location a transfer task names as its source or its destination is the location
//! that is IN USE — `DeleteLocation` refuses it and removes nothing, so every later read of
//! the account (the location itself, the tasks holding it, the listings it appears in, the
//! tags it holds) answers exactly what it answered before the refusal, and the delete of
//! that same ARN is served once no task names it any more. The guard is a property of the
//! ARN the request names, not of the account, so another location nothing references is
//! deleted while the held one is refused.
//!
//! Every case goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router. Nothing reaches into the state struct, so an answer that is not
//! computed from persisted state cannot pass.

use std::sync::Arc;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite signs for.
const SIGNED_REGION: &str = "us-west-2";

/// The discriminator DataSync reports, in both code members, for a delete of a location a
/// transfer task still names as one of its endpoints.
const LOCATION_IN_USE: &str = "LocationInUse";

/// The discriminator DataSync reports, in both code members, for a request naming a
/// location the account does not hold.
const LOCATION_NOT_FOUND: &str = "LocationNotFound";

/// A router with just this service mounted on a fresh engine.
fn service() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_datasync_fmrsservice::EmulatedService::new(engine),
    );
    router
}

/// One `awsJson1_1` call, returning the HTTP status and the parsed response body.
async fn call(
    router: &MultiServiceRouter,
    operation: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("FmrsService.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDDATASYNCTEST/20260101/{SIGNED_REGION}\
                 /datasync/aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// A call that must succeed, returning its body.
async fn ok(
    router: &MultiServiceRouter,
    operation: &str,
    body: serde_json::Value,
    case: &str,
) -> serde_json::Value {
    let (status, parsed) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
}

/// A call that must be refused with HTTP 400 `InvalidRequestException`, returning the
/// refusal body so its message and discriminators can be asserted.
async fn refused(
    router: &MultiServiceRouter,
    operation: &str,
    body: serde_json::Value,
    case: &str,
) -> serde_json::Value {
    let (status, parsed) = call(router, operation, body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected {operation} to answer 400, got {status} with {parsed}"
    );
    let wire_type = parsed["__type"].as_str().unwrap_or_default();
    assert!(
        wire_type.contains("InvalidRequestException"),
        "case {case:?}: expected an InvalidRequestException from {operation}, got {parsed}"
    );
    parsed
}

/// A required string member of a response body.
fn string(body: &serde_json::Value, member: &str, case: &str) -> String {
    body[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string {member}, got {body}"))
        .to_string()
}

/// The bare `loc-…` id of a location ARN — how DataSync identifies the location in the
/// sentence that reports it is in use.
fn location_id(location_arn: &str) -> &str {
    location_arn.split('/').next_back().unwrap_or(location_arn)
}

/// One kind of transfer location: the create that mints it, the describe that reports it,
/// and how many agents a location of that kind reaches its storage through.
struct Kind {
    case: &'static str,
    create_operation: &'static str,
    describe_operation: &'static str,
    agents: usize,
    /// The create request, built from an index that keeps each location of this kind
    /// addressable on its own and the ARNs of agents the account really activated.
    request: fn(usize, &[String]) -> serde_json::Value,
}

/// The kinds of location used here: the ones whose create names only agents this account
/// activated, so a row holds state of this service alone. The members of each request are
/// the ones the matching suites in this crate already exercise.
fn kinds() -> Vec<Kind> {
    vec![
        Kind {
            case: "an object storage location",
            create_operation: "CreateLocationObjectStorage",
            describe_operation: "DescribeLocationObjectStorage",
            agents: 1,
            request: |nth, agents| {
                json!({
                    "ServerHostname": format!("store-{nth}.example.com"),
                    "BucketName": format!("transfer-bucket-{nth}"),
                    "ServerProtocol": "HTTPS",
                    "Subdirectory": "/inbox",
                    "AgentArns": agents,
                })
            },
        },
        Kind {
            case: "an SMB location",
            create_operation: "CreateLocationSmb",
            describe_operation: "DescribeLocationSmb",
            agents: 1,
            request: |nth, agents| {
                json!({
                    "Subdirectory": format!("/share-{nth}"),
                    "ServerHostname": format!("fileserver-{nth}.example.com"),
                    "User": "guest",
                    "Password": "sh4re",
                    "AgentArns": agents,
                })
            },
        },
        Kind {
            case: "an NFS location",
            create_operation: "CreateLocationNfs",
            describe_operation: "DescribeLocationNfs",
            agents: 1,
            request: |nth, agents| {
                json!({
                    "Subdirectory": format!("/export-{nth}"),
                    "ServerHostname": format!("nas-{nth}.example.com"),
                    "OnPremConfig": { "AgentArns": agents },
                })
            },
        },
        Kind {
            case: "an Azure Blob Storage location",
            create_operation: "CreateLocationAzureBlob",
            describe_operation: "DescribeLocationAzureBlob",
            agents: 1,
            request: |nth, agents| {
                json!({
                    "ContainerUrl": format!(
                        "https://hotstore.blob.core.windows.net/transfer-in-{nth}"
                    ),
                    "AuthenticationType": "SAS",
                    "SasConfiguration": { "Token": "sv=2026-01-01&sig=abc" },
                    "AgentArns": agents,
                })
            },
        },
    ]
}

/// An activated agent, as a `CreateLocation*` that names agents needs.
async fn given_agent(router: &MultiServiceRouter, case: &str) -> String {
    let created = ok(
        router,
        "CreateAgent",
        json!({ "ActivationKey": "AAAAA-11111-BBBBB-22222-CCCCC" }),
        case,
    )
    .await;
    string(&created, "AgentArn", case)
}

/// Mint one location of `kind`, distinguished from every other by `nth`, and return its
/// ARN.
async fn given_location(
    router: &MultiServiceRouter,
    kind: &Kind,
    nth: usize,
    case: &str,
) -> String {
    let case = format!("{case}, minting {kind}", kind = kind.case);
    let mut activated: Vec<String> = Vec::with_capacity(kind.agents);
    for _ in 0..kind.agents {
        activated.push(given_agent(router, &case).await);
    }
    let created = ok(
        router,
        kind.create_operation,
        (kind.request)(nth, &activated),
        &case,
    )
    .await;
    string(&created, "LocationArn", &case)
}

/// A transfer task between two locations, returned by ARN.
async fn given_task(
    router: &MultiServiceRouter,
    source: &str,
    destination: &str,
    name: &str,
    case: &str,
) -> String {
    let created = ok(
        router,
        "CreateTask",
        json!({
            "SourceLocationArn": source,
            "DestinationLocationArn": destination,
            "Name": name,
        }),
        case,
    )
    .await;
    string(&created, "TaskArn", case)
}

/// Read a task's status back through `DescribeTask` until it is `want`, or give up after a
/// deadline far longer than the transition the clock owes.
///
/// The wait is for the CONDITION, never for an elapsed time, so a loaded host only makes
/// the loop go round more often.
async fn poll_task_status(router: &MultiServiceRouter, task_arn: &str, want: &str, case: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let described = ok(router, "DescribeTask", json!({ "TaskArn": task_arn }), case).await;
        let status = string(&described, "Status", case);
        if status == want {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the task to reach {want:?}, last saw {status:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Everything a later caller can read of this account, in one value: the two listings, the
/// read of every location the account holds, the tags every one of them holds, and the read
/// of every task.
///
/// Two of these taken either side of a refused delete are what says the refusal wrote
/// nothing: a guard that removed the location anyway, edited a holding task, or dropped a
/// tag shows up as a difference here.
async fn account_view(
    router: &MultiServiceRouter,
    locations: &[(usize, String)],
    kinds: &[Kind],
    tasks: &[String],
    case: &str,
) -> serde_json::Value {
    let mut described_locations = Vec::with_capacity(locations.len());
    let mut tags = Vec::with_capacity(locations.len());
    for (kind_index, arn) in locations {
        described_locations.push(
            ok(
                router,
                kinds[*kind_index].describe_operation,
                json!({ "LocationArn": arn }),
                case,
            )
            .await,
        );
        tags.push(ok(router, "ListTagsForResource", json!({ "ResourceArn": arn }), case).await);
    }
    let mut described_tasks = Vec::with_capacity(tasks.len());
    for task_arn in tasks {
        described_tasks
            .push(ok(router, "DescribeTask", json!({ "TaskArn": task_arn }), case).await);
    }

    json!({
        "listed_locations": ok(router, "ListLocations", json!({}), case).await,
        "listed_tasks": ok(router, "ListTasks", json!({}), case).await,
        "described_locations": described_locations,
        "tags": tags,
        "described_tasks": described_tasks,
    })
}

/// Refuse one `DeleteLocation` of a held location and assert the whole envelope: HTTP 400
/// `InvalidRequestException`, the one discriminator in both code members, and the sentence
/// naming the location by its bare resource id.
async fn refuse_delete(router: &MultiServiceRouter, location_arn: &str, case: &str) {
    let refusal = refused(
        router,
        "DeleteLocation",
        json!({ "LocationArn": location_arn }),
        case,
    )
    .await;
    assert_eq!(
        string(&refusal, "message", case),
        format!("Location {} is in use.", location_id(location_arn)),
        "case {case:?}: the refusal must name the location that is in use, got {refusal}"
    );
    for member in ["errorCode", "datasyncErrorCode"] {
        assert_eq!(
            string(&refusal, member, case),
            LOCATION_IN_USE,
            "case {case:?}: expected {member} {LOCATION_IN_USE:?}, got {refusal}"
        );
    }
}

/// Which endpoint member of each holding task carries the location whose delete is refused.
#[derive(Debug, Clone, Copy)]
enum HeldAs {
    Source,
    Destination,
    /// Half the holding tasks each way, so the location is held from both members at once.
    Alternating,
}

/// One row of the refused-delete table.
#[derive(Debug)]
struct Row {
    case: &'static str,
    kind_index: usize,
    held_as: HeldAs,
    /// How many tasks name the location.
    holders: usize,
    /// Tags the location holds when the delete is refused.
    tags: &'static [(&'static str, &'static str)],
    /// How many times the refused delete is retried, to show a refusal is not a
    /// half-performed delete that a later attempt completes.
    attempts: usize,
}

/// The `Tags` member of a tagging request, from key-value pairs.
fn tag_list(tags: &[(&str, &str)]) -> serde_json::Value {
    json!(
        tags.iter()
            .map(|(key, value)| json!({ "Key": key, "Value": value }))
            .collect::<Vec<_>>()
    )
}

/// RULE: a refused in-use `DeleteLocation` removes nothing and edits nothing — every later
/// read of the account answers what it answered before the refusal — and the delete of that
/// same ARN is served, HTTP 200 with an empty body, once no task names it any more.
///
/// The rows differ along everything the rule generalises over and the answer therefore must
/// NOT vary with: the kind of location being deleted, which endpoint member of a task holds
/// it, how many tasks hold it, whether it holds tags, and how many times the refused delete
/// is retried.
#[tokio::test]
async fn a_refused_delete_leaves_every_later_read_of_the_account_unchanged() {
    let kinds = kinds();

    let rows = [
        Row {
            case: "one task holding an object storage location as its source",
            kind_index: 0,
            held_as: HeldAs::Source,
            holders: 1,
            tags: &[],
            attempts: 1,
        },
        Row {
            case: "two tasks holding a tagged SMB location as their destination",
            kind_index: 1,
            held_as: HeldAs::Destination,
            holders: 2,
            tags: &[("stage", "canary")],
            attempts: 3,
        },
        Row {
            case: "three tasks holding a tagged NFS location from both endpoints",
            kind_index: 2,
            held_as: HeldAs::Alternating,
            holders: 3,
            tags: &[("stage", "canary"), ("team", "transfer")],
            attempts: 2,
        },
        Row {
            case: "one task holding an Azure Blob Storage location as its destination",
            kind_index: 3,
            held_as: HeldAs::Destination,
            holders: 1,
            tags: &[],
            attempts: 5,
        },
    ];

    for row in &rows {
        let case = row.case;
        // One account per row, so the two views below cover the whole of what this row
        // holds.
        let router = service();

        let held = given_location(&router, &kinds[row.kind_index], 0, case).await;
        if !row.tags.is_empty() {
            ok(
                &router,
                "TagResource",
                json!({ "ResourceArn": &held, "Tags": tag_list(row.tags) }),
                case,
            )
            .await;
        }

        // Each holding task needs a second endpoint of its own: a task copies one location
        // onto another, so its two endpoints cannot be the same location.
        let mut locations: Vec<(usize, String)> = vec![(row.kind_index, held.clone())];
        let mut holders: Vec<String> = Vec::with_capacity(row.holders);
        for holder in 0..row.holders {
            let other_index = (row.kind_index + 1 + holder) % kinds.len();
            let other = given_location(&router, &kinds[other_index], holder + 1, case).await;
            let held_as_source = match row.held_as {
                HeldAs::Source => true,
                HeldAs::Destination => false,
                HeldAs::Alternating => holder % 2 == 0,
            };
            let (source, destination) = if held_as_source {
                (&held, &other)
            } else {
                (&other, &held)
            };
            holders.push(
                given_task(
                    &router,
                    source,
                    destination,
                    &format!("holder-{holder}"),
                    case,
                )
                .await,
            );
            locations.push((other_index, other));
        }
        // The status a task settles in is owed by the clock, not by the delete: let every
        // task reach it first, so the two views below differ only if a refusal wrote.
        for holder in &holders {
            poll_task_status(&router, holder, "AVAILABLE", case).await;
        }

        let before = account_view(&router, &locations, &kinds, &holders, case).await;
        for attempt in 0..row.attempts {
            let case = format!("{case}, refused delete {attempt}");
            refuse_delete(&router, &held, &case).await;
        }
        let after = account_view(&router, &locations, &kinds, &holders, case).await;
        assert_eq!(
            before, after,
            "case {case:?}: a refused delete must leave every later read as it was"
        );

        // Every holder going is what releases the location: the delete is then served, and
        // only that location stops resolving.
        for holder in &holders {
            ok(&router, "DeleteTask", json!({ "TaskArn": holder }), case).await;
        }
        let deleted = ok(
            &router,
            "DeleteLocation",
            json!({ "LocationArn": &held }),
            case,
        )
        .await;
        assert_eq!(
            deleted,
            json!({}),
            "case {case:?}: DeleteLocation reports no members, got {deleted}"
        );

        let listed = ok(&router, "ListLocations", json!({}), case).await;
        let listed_arns: Vec<String> = listed["Locations"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a Locations array, got {listed}"))
            .iter()
            .map(|entry| string(entry, "LocationArn", case))
            .collect();
        assert!(
            !listed_arns.contains(&held),
            "case {case:?}: the deleted location must be absent from ListLocations, got {listed}"
        );
        for (_, other) in locations.iter().skip(1) {
            assert!(
                listed_arns.contains(other),
                "case {case:?}: {other} must still be listed, got {listed}"
            );
        }

        let gone = refused(
            &router,
            "DeleteLocation",
            json!({ "LocationArn": &held }),
            case,
        )
        .await;
        assert_eq!(
            string(&gone, "message", case),
            format!("Location {held} is not found."),
            "case {case:?}: the refusal must name the location it could not find, got {gone}"
        );
        for member in ["errorCode", "datasyncErrorCode"] {
            assert_eq!(
                string(&gone, member, case),
                LOCATION_NOT_FOUND,
                "case {case:?}: expected {member} {LOCATION_NOT_FOUND:?}, got {gone}"
            );
        }
    }
}

/// RULE (the same one, over WHICH location is held): being in use is a property of the
/// location a task names, so in one account holding both, the delete of a location no task
/// names is served while the delete of a held one is refused — whatever order the two are
/// asked in.
#[tokio::test]
async fn an_unreferenced_location_is_deleted_while_a_held_one_is_refused() {
    let kinds = kinds();

    // (case, whether the unreferenced location is deleted before the held one is refused)
    let rows: [(&str, bool); 2] = [
        ("the unreferenced location deleted first", true),
        ("the held location refused first", false),
    ];

    for (case, unreferenced_first) in rows {
        let router = service();

        // Two locations a task holds, and two nothing references.
        let mut held: Vec<(usize, String)> = Vec::new();
        for (nth, kind) in kinds.iter().enumerate().take(2) {
            held.push((nth, given_location(&router, kind, nth, case).await));
        }
        let mut free: Vec<(usize, String)> = Vec::new();
        for (nth, kind) in kinds.iter().enumerate().skip(2).take(2) {
            free.push((nth, given_location(&router, kind, nth, case).await));
        }
        let task = given_task(&router, &held[0].1, &held[1].1, "one-holder", case).await;

        let refuse_both = async {
            for (_, arn) in &held {
                let case = format!("{case}, refusing {arn}");
                refuse_delete(&router, arn, &case).await;
            }
        };
        let delete_free = async {
            for (kind_index, arn) in &free {
                let case = format!("{case}, deleting {arn}");
                let deleted = ok(
                    &router,
                    "DeleteLocation",
                    json!({ "LocationArn": arn }),
                    &case,
                )
                .await;
                assert_eq!(
                    deleted,
                    json!({}),
                    "case {case:?}: DeleteLocation reports no members, got {deleted}"
                );
                let gone = refused(
                    &router,
                    kinds[*kind_index].describe_operation,
                    json!({ "LocationArn": arn }),
                    &case,
                )
                .await;
                assert_eq!(
                    string(&gone, "errorCode", &case),
                    LOCATION_NOT_FOUND,
                    "case {case:?}: expected the deleted location to stop resolving, got {gone}"
                );
            }
        };
        if unreferenced_first {
            delete_free.await;
            refuse_both.await;
        } else {
            refuse_both.await;
            delete_free.await;
        }

        // The held pair is still there, and still held: the task reads back naming both.
        for (kind_index, arn) in &held {
            let described = ok(
                &router,
                kinds[*kind_index].describe_operation,
                json!({ "LocationArn": arn }),
                case,
            )
            .await;
            assert_eq!(
                &string(&described, "LocationArn", case),
                arn,
                "case {case:?}: the refused delete must leave {arn} readable, got {described}"
            );
        }
        let described = ok(&router, "DescribeTask", json!({ "TaskArn": &task }), case).await;
        assert_eq!(
            string(&described, "SourceLocationArn", case),
            held[0].1,
            "case {case:?}: the task must still name its source, got {described}"
        );
        assert_eq!(
            string(&described, "DestinationLocationArn", case),
            held[1].1,
            "case {case:?}: the task must still name its destination, got {described}"
        );

        // And once the one holder is gone, both held locations are deleted too.
        ok(&router, "DeleteTask", json!({ "TaskArn": &task }), case).await;
        for (kind_index, arn) in &held {
            let deleted = ok(
                &router,
                "DeleteLocation",
                json!({ "LocationArn": arn }),
                case,
            )
            .await;
            assert_eq!(
                deleted,
                json!({}),
                "case {case:?}: DeleteLocation reports no members, got {deleted}"
            );
            let gone = refused(
                &router,
                kinds[*kind_index].describe_operation,
                json!({ "LocationArn": arn }),
                case,
            )
            .await;
            assert_eq!(
                string(&gone, "errorCode", case),
                LOCATION_NOT_FOUND,
                "case {case:?}: expected the deleted location to stop resolving, got {gone}"
            );
        }
    }
}
