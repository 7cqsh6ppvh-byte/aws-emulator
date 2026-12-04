// SPDX-License-Identifier: CC0-1.0

//! When a change to a workspace is ACCEPTED and when it is REFUSED as a conflict, end to
//! end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULES UNDER TEST, both consequences of this service answering `202 Accepted` for a
//! change it has not finished:
//!
//! 1. **A workspace being deleted exists until the removal falls due.** `DeleteWorkspace`
//!    answers 202 with the workspace in `DELETING` and the clock owes the store its
//!    removal, so a poller reads `DELETING`, and the operation being `@idempotent` a
//!    repeated delete of a deletion already in flight is accepted again with the same
//!    record rather than refused. Once the removal falls due the id names nothing and
//!    every workspace operation answers `ResourceNotFoundException`.
//! 2. **A change to a workspace whose previous change is still in flight is a conflict.**
//!    Every operation that mutates a workspace asynchronously (the three the model gives
//!    both a 202 success status and a `ConflictException`) refuses a workspace in one of
//!    the progressive `WorkspaceStatus` values with HTTP 409 `ConflictException`, naming
//!    the status it is in, and stores nothing — the one exception being the `@idempotent`
//!    operation meeting the very change it asks for, rule 1's repeated delete; once the
//!    clock has settled the workspace the same call is accepted.
//! 3. **No write lands on a workspace whose deletion has been accepted.** The record is
//!    on its way out of the store, so a change written to it is one no later caller can
//!    read back: every operation that WRITES to the record and that the model gives a
//!    `ConflictException` — the synchronous writers of the workspace's authentication,
//!    API keys, service accounts and their tokens as well as the asynchronous mutators of
//!    rule 2 — refuses it with HTTP 409 `ConflictException` naming `DELETING` and stores
//!    nothing, while rule 1's reads keep reporting the record until the removal falls due.
//!
//! The tables span what the rules generalise over: the in-flight status the workspace is
//! in (`CREATING`, `UPDATING`, `DELETING`, each reached through the call that leaves it
//! there), the mutating operation (all three of them), the settled status a change is
//! accepted in, every writer of the record the model gives a `ConflictException` (with
//! several request bodies for the one this rule was found on), and — for the delete
//! lifecycle — every workspace operation that reads or changes the record.

/// Rule 2 for the operations that change a resource LIVING ON a workspace — the three
/// sub-resource creates, the three sub-resource deletes and `UpdateWorkspaceAuthentication`
/// — over every in-flight status.
///
/// It is a CHILD module of this suite rather than a suite of its own because this crate
/// still declares each suite by hand in `tests/all.rs`, which a fix may not edit; a module
/// declared from a declared suite needs no entry there, and keeps the same place once the
/// crate adopts the `automod` layout.
///
/// The `#[path]` is what points it into `workspace_mutation_gating/`: this suite is itself
/// declared with a `#[path]` from `tests/all.rs`, so a bare `mod` would be looked up beside
/// it.
#[path = "workspace_mutation_gating/subresource_conflict_gating.rs"]
mod subresource_conflict_gating;

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::LIFECYCLE_TRANSITION;
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The error code a refused change carries, spelled out here rather than imported so a
/// wrong code in the implementation fails.
const CONFLICT_CODE: &str = "ConflictException";

/// The `resourceType` a workspace refusal names.
const WORKSPACE_TYPE: &str = "Workspace";

/// How long a case waits for something the clock owes a workspace before giving up, and
/// how often it looks again. Nothing asserts on how long it actually took.
const CLOCK_DEADLINE: Duration = LIFECYCLE_TRANSITION.saturating_mul(40);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    /// The error message, or the empty string when the answer carries none.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }

    /// The `workspace` member a workspace operation answers with.
    fn workspace(&self) -> &Value {
        &self.body["workspace"]
    }

    /// That workspace's `status`.
    fn status_member(&self) -> &str {
        self.workspace()["status"].as_str().unwrap_or_default()
    }

    /// That workspace's id.
    fn id(&self) -> String {
        self.workspace()["id"]
            .as_str()
            .unwrap_or_else(|| panic!("the answer carries no workspace id: {:?}", self.body))
            .to_string()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "grafana.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// The three members `CreateWorkspace` requires.
fn minimal_create() -> Value {
    json!({
        "accountAccessType": "CURRENT_ACCOUNT",
        "permissionType": "CUSTOMER_MANAGED",
        "authenticationProviders": ["AWS_SSO"],
    })
}

async fn create(router: &MultiServiceRouter) -> Answer {
    call(router, "POST", "/workspaces", Some(minimal_create())).await
}

async fn describe(router: &MultiServiceRouter, id: &str) -> Answer {
    call(router, "GET", &format!("/workspaces/{id}"), None).await
}

async fn delete(router: &MultiServiceRouter, id: &str) -> Answer {
    call(router, "DELETE", &format!("/workspaces/{id}"), None).await
}

async fn update(router: &MultiServiceRouter, id: &str, body: Value) -> Answer {
    call(router, "PUT", &format!("/workspaces/{id}"), Some(body)).await
}

async fn update_configuration(router: &MultiServiceRouter, id: &str, body: Value) -> Answer {
    call(
        router,
        "PUT",
        &format!("/workspaces/{id}/configuration"),
        Some(body),
    )
    .await
}

async fn describe_configuration(router: &MultiServiceRouter, id: &str) -> Answer {
    call(router, "GET", &format!("/workspaces/{id}/configuration"), None).await
}

async fn list(router: &MultiServiceRouter) -> Vec<String> {
    let answer = call(router, "GET", "/workspaces", None).await;
    answer.body["workspaces"]
        .as_array()
        .unwrap_or_else(|| panic!("ListWorkspaces must answer a list: {:?}", answer.body))
        .iter()
        .map(|summary| summary["id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Look again at the workspace `id` until it reports `status`, or the deadline passes: the
/// wait for a state the clock owes it — `ACTIVE` after a create or an update — with
/// nothing asserted about how long it took.
async fn await_status(router: &MultiServiceRouter, id: &str, status: &str, what: &str) {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = describe(router, id).await;
        if described.status_member() == status {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: workspace {id} never reached {status}, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until the workspace `id` names nothing: the removal an accepted delete owes
/// the store, which the clock makes due.
async fn await_removed(router: &MultiServiceRouter, id: &str, what: &str) -> Answer {
    await_not_found(router, "GET", &format!("/workspaces/{id}"), what).await
}

/// Look again with `method` at `uri` until it answers 404, or the deadline passes: the
/// wait for the removal an accepted delete owes the store, materialised by whichever read
/// first sees it fall due — this one.
async fn await_not_found(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    what: &str,
) -> Answer {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let answer = call(router, method, uri, None).await;
        if answer.status == 404 {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: {method} {uri} never reported the deleted workspace gone, last read \
             {} with {:?}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create a workspace and hand it over settled, so the case decides what state it is in.
async fn active_workspace(router: &MultiServiceRouter) -> String {
    let created = create(router).await;
    assert_eq!(
        created.status, 202,
        "the fixture create must be accepted, got {} with {:?}",
        created.status, created.body
    );
    let id = created.id();
    await_status(router, &id, "ACTIVE", "the fixture workspace").await;
    id
}

/// The operations that change a workspace asynchronously: the ones the model gives both a
/// 202 success status and a `ConflictException` (`smithy_query(query="digest")` —
/// `UpdateWorkspace`, `UpdateWorkspaceConfiguration` and `DeleteWorkspace`).
/// Each row carries a request the operation would otherwise accept, and whether the model
/// marks the operation `@idempotent`.
struct Mutation {
    operation: &'static str,
    /// The body the operation carries, and `None` for the one that carries none.
    request: Option<fn() -> Value>,
    /// `@idempotent`: a repeat of the change this operation starts is accepted again
    /// rather than meeting the in-flight gate, because the change in flight IS the one
    /// the request asks for.
    idempotent: bool,
}

/// The three mutating operations under the conflict rule.
fn mutations() -> Vec<Mutation> {
    vec![
        Mutation {
            operation: "UpdateWorkspace",
            request: Some(|| json!({"workspaceDescription": "written-by-the-case"})),
            idempotent: false,
        },
        Mutation {
            operation: "UpdateWorkspaceConfiguration",
            request: Some(|| json!({"configuration": "{\"written\":\"by-the-case\"}"})),
            idempotent: false,
        },
        Mutation {
            operation: "DeleteWorkspace",
            request: None,
            idempotent: true,
        },
    ]
}

/// Drive one mutation against `id`.
async fn mutate(router: &MultiServiceRouter, mutation: &Mutation, id: &str) -> Answer {
    match mutation.operation {
        "UpdateWorkspace" => update(router, id, (mutation.request.expect("a body"))()).await,
        "UpdateWorkspaceConfiguration" => {
            update_configuration(router, id, (mutation.request.expect("a body"))()).await
        }
        "DeleteWorkspace" => delete(router, id).await,
        other => panic!("this suite drives no operation named {other:?}"),
    }
}

/// Everything a mutation could have written, read back through the operations that report
/// it: the workspace record and its configuration document.
async fn stored(router: &MultiServiceRouter, id: &str) -> (Value, String) {
    let described = describe(router, id).await;
    let configuration = describe_configuration(router, id).await;
    (
        described.workspace().clone(),
        configuration.body["configuration"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

/// How a case puts a workspace into the in-flight status it is about.
#[derive(Debug, Clone, Copy)]
enum StartedBy {
    /// The create itself, which leaves the workspace `CREATING`.
    Create,
    /// An accepted update, which leaves it `UPDATING`.
    Update,
    /// An accepted delete, which leaves it `DELETING`.
    Delete,
}

impl StartedBy {
    /// The operation that starts this change: what tells a mutation meeting the change it
    /// asks for from one meeting somebody else's.
    fn operation(self) -> &'static str {
        match self {
            StartedBy::Create => "CreateWorkspace",
            StartedBy::Update => "UpdateWorkspace",
            StartedBy::Delete => "DeleteWorkspace",
        }
    }
}

/// THE RULE: a workspace whose previous accepted change is still in flight refuses another
/// one with HTTP 409 `ConflictException` naming the status it is in, and stores nothing.
#[tokio::test]
async fn a_change_to_a_workspace_with_one_in_flight_is_a_conflict() {
    // (case, how the workspace got there, the status it reports)
    let in_flight: [(&str, StartedBy, &str); 3] = [
        ("a workspace whose create is in flight", StartedBy::Create, "CREATING"),
        ("a workspace whose update is in flight", StartedBy::Update, "UPDATING"),
        ("a workspace whose delete is in flight", StartedBy::Delete, "DELETING"),
    ];

    for (case, started_by, status) in in_flight {
        for mutation in mutations() {
            // An `@idempotent` operation meeting the very change it asks for is the one
            // row the gate does not refuse: it is accepted again, which rule 1's
            // `a_repeated_delete_of_a_deletion_in_flight_is_accepted` covers.
            if mutation.idempotent && mutation.operation == started_by.operation() {
                continue;
            }
            let case = format!("{} refused for {case:?}", mutation.operation);
            // A fresh store per row: no row can pass on another's write.
            let router = emulator();
            let id = match started_by {
                StartedBy::Create => create(&router).await.id(),
                StartedBy::Update => {
                    let id = active_workspace(&router).await;
                    let accepted = update(&router, &id, json!({"workspaceName": "first"})).await;
                    assert_eq!(
                        accepted.status, 202,
                        "case {case:?}: the first update must be accepted, got {} with {:?}",
                        accepted.status, accepted.body
                    );
                    id
                }
                StartedBy::Delete => {
                    let id = active_workspace(&router).await;
                    let accepted = delete(&router, &id).await;
                    assert_eq!(
                        accepted.status, 202,
                        "case {case:?}: the delete must be accepted, got {} with {:?}",
                        accepted.status, accepted.body
                    );
                    id
                }
            };
            assert_eq!(
                describe(&router, &id).await.status_member(),
                status,
                "case {case:?}: the workspace must report {status} before the refusal"
            );
            let before = stored(&router, &id).await;

            let refused = mutate(&router, &mutation, &id).await;
            assert_eq!(
                refused.status, 409,
                "case {case:?}: expected HTTP 409, got {} with {:?}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_code(),
                CONFLICT_CODE,
                "case {case:?}: expected {CONFLICT_CODE}, got {:?}",
                refused.body
            );
            assert_eq!(
                refused.message(),
                format!("Workspace operation failed. Workspace is currently in the {status} state."),
                "case {case:?}: expected the conflict to name the status, got {:?}",
                refused.message()
            );
            assert_eq!(
                (
                    refused.body["resourceId"].as_str().unwrap_or_default(),
                    refused.body["resourceType"].as_str().unwrap_or_default(),
                ),
                (id.as_str(), WORKSPACE_TYPE),
                "case {case:?}: the conflict must name the workspace in the way, got {:?}",
                refused.body
            );

            let after = stored(&router, &id).await;
            assert_eq!(
                before, after,
                "case {case:?}: a refused change must leave the stored record untouched"
            );
        }
    }
}

/// THE SAME RULE from the other side: a workspace the clock has settled accepts the very
/// call it refused while the change was in flight, and the change is then readable.
///
/// The `@idempotent` operation is left out: a repeat of the change it asks for is accepted
/// again rather than refused, which its own test below covers.
#[tokio::test]
async fn the_same_change_is_accepted_once_the_workspace_has_settled() {
    for mutation in mutations().into_iter().filter(|one| !one.idempotent) {
        let router = emulator();
        let id = active_workspace(&router).await;

        // One accepted change, so the next one meets the conflict.
        let first = mutate(&router, &mutation, &id).await;
        assert_eq!(
            first.status, 202,
            "case {:?}: a change to a settled workspace must be accepted, got {} with {:?}",
            mutation.operation, first.status, first.body
        );
        let refused = mutate(&router, &mutation, &id).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (409, CONFLICT_CODE),
            "case {:?}: the change issued while the first is in flight must be refused, \
             got {} with {:?}",
            mutation.operation,
            refused.status,
            refused.body
        );

        await_status(&router, &id, "ACTIVE", mutation.operation).await;
        let again = mutate(&router, &mutation, &id).await;
        assert_eq!(
            again.status, 202,
            "case {:?}: the same call must be accepted once the workspace has settled, \
             got {} with {:?}",
            mutation.operation,
            again.status,
            again.body
        );
    }
}

/// THE RULE: `DeleteWorkspace` is `@idempotent`, so a delete repeated while the deletion is
/// still in flight is accepted again — the same workspace, still `DELETING` — however many
/// times it is sent, and the workspace is removed only once, when the clock makes the
/// removal due.
#[tokio::test]
async fn a_repeated_delete_of_a_deletion_in_flight_is_accepted() {
    // The counts span "once more" and "several times more": at-least-once callers retry.
    for repeats in [1, 2, 5] {
        let router = emulator();
        let id = active_workspace(&router).await;
        let other = active_workspace(&router).await;

        let first = delete(&router, &id).await;
        assert_eq!(
            (first.status, first.id(), first.status_member().to_string()),
            (202, id.clone(), "DELETING".to_string()),
            "case {repeats}: the first delete must be accepted with the workspace DELETING, \
             got {} with {:?}",
            first.status,
            first.body
        );

        for attempt in 1..=repeats {
            let again = delete(&router, &id).await;
            assert_eq!(
                (again.status, again.id(), again.status_member().to_string()),
                (202, id.clone(), "DELETING".to_string()),
                "case {repeats}: delete #{attempt} while the deletion is in flight must be \
                 accepted with the same workspace, got {} with {:?}",
                again.status,
                again.body
            );
            let polled = describe(&router, &id).await;
            assert_eq!(
                (polled.status, polled.status_member()),
                (200, "DELETING"),
                "case {repeats}: a poller must read DELETING after delete #{attempt}, got {} \
                 with {:?}",
                polled.status,
                polled.body
            );
        }
        assert!(
            list(&router).await.contains(&id),
            "case {repeats}: a workspace being deleted is still listed"
        );

        // The removal is owed by the CLOCK, not by the number of deletes: once it falls
        // due the id names nothing, and nothing but that workspace went with it.
        let gone = await_removed(&router, &id, &format!("case {repeats}")).await;
        assert_eq!(
            (gone.status, gone.error_code()),
            (404, "ResourceNotFoundException"),
            "case {repeats}: the removed workspace must answer 404, got {} with {:?}",
            gone.status,
            gone.body
        );
        assert_eq!(
            list(&router).await,
            vec![other],
            "case {repeats}: only the deleted workspace may be removed"
        );
    }
}

/// THE RULE from the reading side: while a deletion is in flight the record is still
/// there, so every operation that READS the workspace answers about it; once the removal
/// falls due every one of them answers `ResourceNotFoundException`.
#[tokio::test]
async fn every_workspace_read_follows_the_deleting_then_removed_lifecycle() {
    // (case, method, the URI under the workspace)
    let reads: [(&str, &str, &str); 4] = [
        ("DescribeWorkspace", "GET", ""),
        ("DescribeWorkspaceConfiguration", "GET", "/configuration"),
        ("DescribeWorkspaceAuthentication", "GET", "/authentication"),
        ("ListWorkspaceServiceAccounts", "GET", "/serviceaccounts"),
    ];

    for (case, method, suffix) in reads {
        // A fresh store per row, and ONE read in it: each row has to decide existence
        // from the clock itself rather than inherit a release another call performed.
        let router = emulator();
        let id = active_workspace(&router).await;
        assert_eq!(
            delete(&router, &id).await.status,
            202,
            "case {case:?}: the delete this row needs must be accepted"
        );

        let reading = call(&router, method, &format!("/workspaces/{id}{suffix}"), None).await;
        assert_eq!(
            reading.status, 200,
            "case {case:?}: a workspace being deleted is still readable, got {} with {:?}",
            reading.status, reading.body
        );

        let gone = await_not_found(&router, method, &format!("/workspaces/{id}{suffix}"), case).await;
        assert_eq!(
            gone.status, 404,
            "case {case:?}: a removed workspace answers 404, got {} with {:?}",
            gone.status, gone.body
        );
        assert_eq!(
            gone.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            gone.body
        );
    }
}

/// THE RULE from the delete side: the refused delete leaves the transition the earlier
/// `202` owed the record where it was, so the workspace still settles into the status that
/// accepted change was owed — and the delete, issued again from there, is accepted and the
/// removal follows.
///
/// The rows span the in-flight statuses a delete is refused in and the call that leaves the
/// workspace in each.
#[tokio::test]
async fn a_refused_delete_leaves_the_change_in_flight_to_settle() {
    // (case, how the workspace got there, the status it reports)
    let in_flight: [(&str, StartedBy, &str); 2] = [
        ("a workspace whose create is in flight", StartedBy::Create, "CREATING"),
        ("a workspace whose update is in flight", StartedBy::Update, "UPDATING"),
    ];

    for (case, started_by, status) in in_flight {
        // A fresh store per row: no row can pass on another's write.
        let router = emulator();
        let id = match started_by {
            StartedBy::Create => create(&router).await.id(),
            StartedBy::Update => {
                let id = active_workspace(&router).await;
                let accepted = update(&router, &id, json!({"workspaceName": "first"})).await;
                assert_eq!(
                    accepted.status, 202,
                    "case {case:?}: the first update must be accepted, got {} with {:?}",
                    accepted.status, accepted.body
                );
                id
            }
            StartedBy::Delete => unreachable!("a delete in flight is the idempotent repeat"),
        };

        let refused = delete(&router, &id).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (409, CONFLICT_CODE),
            "case {case:?}: the delete must be refused while the change is in flight, \
             got {} with {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.message(),
            format!("Workspace operation failed. Workspace is currently in the {status} state."),
            "case {case:?}: expected the conflict to name the status, got {:?}",
            refused.message()
        );

        // The change in flight is still owed: it settles the workspace as if nothing had
        // been refused, rather than being replaced by a deletion.
        await_status(&router, &id, "ACTIVE", case).await;
        assert!(
            list(&router).await.contains(&id),
            "case {case:?}: the workspace the refused delete left alone is still listed"
        );

        // And from the settled status the delete is accepted, with the removal following.
        let accepted = delete(&router, &id).await;
        assert_eq!(
            (accepted.status, accepted.status_member().to_string()),
            (202, "DELETING".to_string()),
            "case {case:?}: the same delete must be accepted once the workspace has \
             settled, got {} with {:?}",
            accepted.status,
            accepted.body
        );
        let gone = await_removed(&router, &id, case).await;
        assert_eq!(
            gone.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: the removed workspace must answer ResourceNotFoundException, \
             got {:?}",
            gone.body
        );
    }
}

/// How a row of [`every_other_read_of_a_workspace_also_follows_the_removal`] addresses the
/// workspace: the account id and the workspace id, into the request URI.
type WorkspaceUri = fn(&str, &str) -> String;

/// The URI `ListTagsForResource` addresses one workspace at.
///
/// `resourceArn` is bound to a single NON-greedy `{resourceArn}` path segment, so its `:`
/// and `/` are percent-encoded in the path exactly as an AWS SDK sends them.
fn tags_uri(account: &str, id: &str) -> String {
    let arn = format!("arn:aws:grafana:eu-west-1:{account}:/workspaces/{id}");
    let encoded: String = arn
        .chars()
        .map(|c| match c {
            ':' => "%3A".to_string(),
            '/' => "%2F".to_string(),
            other => other.to_string(),
        })
        .collect();
    format!("/tags/{encoded}")
}

/// The URI `ListVersions` names one workspace at: its own `workspace-id` query parameter.
fn versions_uri(_account: &str, id: &str) -> String {
    format!("/versions?workspace-id={id}")
}

/// THE SAME RULE for the reads that resolve a workspace by something other than the
/// `workspaceId` label — a resource ARN, and the version catalogue's query parameter:
/// each decides existence from the clock on its own.
#[tokio::test]
async fn every_other_read_of_a_workspace_also_follows_the_removal() {
    let account = ::engine::emulator_account_id();
    // (case, method, the URI naming the workspace some other way)
    let reads: [(&str, &str, WorkspaceUri); 2] = [
        ("ListTagsForResource", "GET", tags_uri),
        ("ListVersions", "GET", versions_uri),
    ];

    for (case, method, uri) in reads {
        let router = emulator();
        let id = active_workspace(&router).await;
        assert_eq!(
            delete(&router, &id).await.status,
            202,
            "case {case:?}: the delete this row needs must be accepted"
        );

        let reading = call(&router, method, &uri(account, &id), None).await;
        assert_eq!(
            reading.status, 200,
            "case {case:?}: a workspace being deleted is still readable, got {} with {:?}",
            reading.status, reading.body
        );

        let gone = await_not_found(&router, method, &uri(account, &id), case).await;
        assert_eq!(
            (gone.status, gone.error_code()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a removed workspace answers 404 ResourceNotFoundException, \
             got {} with {:?}",
            gone.status,
            gone.body
        );
    }
}

/// The resources one row of the write tables drives its call against: a workspace, and the
/// API key, service account and service-account token it was given while it was still
/// settled, so the rows that REMOVE one of those have something to remove.
struct Fixture {
    workspace: String,
    key_name: String,
    account: String,
    token: String,
}

/// One write under rule 3: the request that carries it, and the status the same request
/// answers while no deletion is in flight.
struct Write {
    case: &'static str,
    method: &'static str,
    /// The request URI, addressed at the resources the row's own [`Fixture`] holds.
    uri: fn(&Fixture) -> String,
    /// The request body, and `None` for the writes that carry none.
    body: Option<fn() -> Value>,
    /// The success status this operation's model declares — 200 for the synchronous
    /// writers, 202 for the two that accept a change they have not finished.
    accepted: u16,
}

/// Create a workspace, settle it, and give it one API key, one service account and one
/// token of that account.
async fn fixture(router: &MultiServiceRouter) -> Fixture {
    let created = create(router).await;
    assert_eq!(
        created.status, 202,
        "the fixture create must be accepted, got {} with {:?}",
        created.status, created.body
    );
    let workspace = created.id();
    await_status(router, &workspace, "ACTIVE", "the fixture workspace").await;

    let key = call(
        router,
        "POST",
        &format!("/workspaces/{workspace}/apikeys"),
        Some(json!({"keyName": "held", "keyRole": "ADMIN", "secondsToLive": 3_600})),
    )
    .await;
    assert_eq!(
        key.status, 200,
        "the fixture API key must be created, got {} with {:?}",
        key.status, key.body
    );

    let account = call(
        router,
        "POST",
        &format!("/workspaces/{workspace}/serviceaccounts"),
        Some(json!({"name": "held", "grafanaRole": "ADMIN"})),
    )
    .await;
    assert_eq!(
        account.status, 200,
        "the fixture service account must be created, got {} with {:?}",
        account.status, account.body
    );
    let account_id = account.body["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the create must answer an account id: {:?}", account.body))
        .to_string();

    let token = call(
        router,
        "POST",
        &format!("/workspaces/{workspace}/serviceaccounts/{account_id}/tokens"),
        Some(json!({"name": "held", "secondsToLive": 3_600})),
    )
    .await;
    assert_eq!(
        token.status, 200,
        "the fixture token must be created, got {} with {:?}",
        token.status, token.body
    );
    let token_id = token.body["serviceAccountToken"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the create must answer a token id: {:?}", token.body))
        .to_string();

    Fixture {
        workspace,
        key_name: "held".to_string(),
        account: account_id,
        token: token_id,
    }
}

/// A SAML configuration whose IdP metadata is inline XML: one of the two `IdpMetadata`
/// variants the model admits, carried by a row that varies the request body.
fn saml_configuration() -> Value {
    json!({"idpMetadata": {"xml": "<EntityDescriptor entityID=\"https://idp.example.com\"/>"}})
}

/// Every write of this service that reaches the workspace RECORD and that the model gives
/// a `ConflictException` (`smithy_query(query="digest")`): the authentication writer, the
/// API-key and service-account writers, the token writers, and the two asynchronous
/// mutators of rule 2. The rows for the authentication writer differ along the request
/// body — which providers, how many of them, and whether a SAML configuration comes with
/// them — because the rule is about the workspace's state and not about what is being
/// written.
///
/// The operations that write to a workspace and model NO `ConflictException`
/// (`TagResource`, `UntagResource`, `UpdatePermissions`, `AssociateLicense`,
/// `DisassociateLicense`) are not here: 409 is not an answer their modelled error set
/// admits.
fn writes() -> Vec<Write> {
    vec![
        Write {
            case: "UpdateWorkspaceAuthentication, one provider",
            method: "POST",
            uri: |held| format!("/workspaces/{}/authentication", held.workspace),
            body: Some(|| json!({"authenticationProviders": ["SAML"]})),
            accepted: 200,
        },
        Write {
            case: "UpdateWorkspaceAuthentication, both providers",
            method: "POST",
            uri: |held| format!("/workspaces/{}/authentication", held.workspace),
            body: Some(|| json!({"authenticationProviders": ["AWS_SSO", "SAML"]})),
            accepted: 200,
        },
        Write {
            case: "UpdateWorkspaceAuthentication with a SAML configuration",
            method: "POST",
            uri: |held| format!("/workspaces/{}/authentication", held.workspace),
            body: Some(|| {
                json!({
                    "authenticationProviders": ["SAML"],
                    "samlConfiguration": saml_configuration(),
                })
            }),
            accepted: 200,
        },
        Write {
            case: "UpdateWorkspaceAuthentication with the providers it already holds",
            method: "POST",
            uri: |held| format!("/workspaces/{}/authentication", held.workspace),
            body: Some(|| json!({"authenticationProviders": ["AWS_SSO"]})),
            accepted: 200,
        },
        Write {
            case: "CreateWorkspaceApiKey",
            method: "POST",
            uri: |held| format!("/workspaces/{}/apikeys", held.workspace),
            body: Some(|| {
                json!({"keyName": "late", "keyRole": "VIEWER", "secondsToLive": 600})
            }),
            accepted: 200,
        },
        Write {
            case: "DeleteWorkspaceApiKey",
            method: "DELETE",
            uri: |held| format!("/workspaces/{}/apikeys/{}", held.workspace, held.key_name),
            body: None,
            accepted: 200,
        },
        Write {
            case: "CreateWorkspaceServiceAccount",
            method: "POST",
            uri: |held| format!("/workspaces/{}/serviceaccounts", held.workspace),
            body: Some(|| json!({"name": "late", "grafanaRole": "VIEWER"})),
            accepted: 200,
        },
        Write {
            case: "DeleteWorkspaceServiceAccount",
            method: "DELETE",
            uri: |held| {
                format!(
                    "/workspaces/{}/serviceaccounts/{}",
                    held.workspace, held.account
                )
            },
            body: None,
            accepted: 200,
        },
        Write {
            case: "CreateWorkspaceServiceAccountToken",
            method: "POST",
            uri: |held| {
                format!(
                    "/workspaces/{}/serviceaccounts/{}/tokens",
                    held.workspace, held.account
                )
            },
            body: Some(|| json!({"name": "late", "secondsToLive": 600})),
            accepted: 200,
        },
        Write {
            case: "DeleteWorkspaceServiceAccountToken",
            method: "DELETE",
            uri: |held| {
                format!(
                    "/workspaces/{}/serviceaccounts/{}/tokens/{}",
                    held.workspace, held.account, held.token
                )
            },
            body: None,
            accepted: 200,
        },
        Write {
            case: "UpdateWorkspace",
            method: "PUT",
            uri: |held| format!("/workspaces/{}", held.workspace),
            body: Some(|| json!({"workspaceName": "written-by-the-case"})),
            accepted: 202,
        },
        Write {
            case: "UpdateWorkspaceConfiguration",
            method: "PUT",
            uri: |held| format!("/workspaces/{}/configuration", held.workspace),
            body: Some(|| json!({"configuration": "{\"written\":\"by-the-case\"}"})),
            accepted: 202,
        },
    ]
}

/// Everything a refused write could have changed, read back through the operations that
/// report it: the authentication record, the service accounts of the workspace and the
/// tokens of the fixture's account. `Value::Null` once the removal the clock owes the
/// store has fallen due, because from that instant the record is gone and there is no
/// state left to compare.
///
/// The API keys have no read operation in this service, so for the two key rows the
/// refusal itself is what is asserted.
async fn written_record(router: &MultiServiceRouter, fixture: &Fixture) -> Value {
    let id = &fixture.workspace;
    let account = &fixture.account;
    let authentication =
        call(router, "GET", &format!("/workspaces/{id}/authentication"), None).await;
    if authentication.status == 404 {
        return Value::Null;
    }
    let accounts = call(router, "GET", &format!("/workspaces/{id}/serviceaccounts"), None).await;
    let tokens = call(
        router,
        "GET",
        &format!("/workspaces/{id}/serviceaccounts/{account}/tokens"),
        None,
    )
    .await;
    json!({
        "authentication": authentication.body["authentication"],
        "serviceAccounts": accounts.body["serviceAccounts"],
        "tokens": tokens.body["serviceAccountTokens"],
    })
}

/// THE RULE: once a deletion has been accepted for a workspace the record is on its way
/// out of the store, so every write to it that the model gives a `ConflictException` is
/// refused with HTTP 409 naming the status the workspace is in, and stores nothing.
#[tokio::test]
async fn no_write_lands_on_a_workspace_whose_deletion_was_accepted() {
    for write in writes() {
        // A fresh store per row: no row can pass on another's write, and each decides the
        // workspace's state from the delete it accepted itself.
        let router = emulator();
        let held = fixture(&router).await;
        let case = write.case;

        // Read what the store holds while the workspace is still settled: the delete
        // itself touches none of it.
        let before = written_record(&router, &held).await;

        let accepted = delete(&router, &held.workspace).await;
        assert_eq!(
            (accepted.status, accepted.status_member()),
            (202, "DELETING"),
            "case {case:?}: the delete this row needs must be accepted with the workspace \
             DELETING, got {} with {:?}",
            accepted.status,
            accepted.body
        );

        let refused = call(
            &router,
            write.method,
            &(write.uri)(&held),
            write.body.map(|body| body()),
        )
        .await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (409, CONFLICT_CODE),
            "case {case:?}: a write to a workspace whose deletion was accepted must answer \
             409 {CONFLICT_CODE}, got {} with {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.message(),
            "Workspace operation failed. Workspace is currently in the DELETING state.",
            "case {case:?}: expected the conflict to name the status, got {:?}",
            refused.message()
        );
        assert_eq!(
            (
                refused.body["resourceId"].as_str().unwrap_or_default(),
                refused.body["resourceType"].as_str().unwrap_or_default(),
            ),
            (held.workspace.as_str(), WORKSPACE_TYPE),
            "case {case:?}: the conflict must name the workspace in the way, got {:?}",
            refused.body
        );

        // Nothing was written. Once the removal falls due the record is gone instead,
        // which is the same answer from the other side: there was never a change to read
        // back.
        let after = written_record(&router, &held).await;
        if !after.is_null() {
            assert_eq!(
                before, after,
                "case {case:?}: a refused write must leave the stored record untouched, got \
                 {after:?}"
            );
        }
    }
}

/// THE SAME RULE from the other side: every one of those writes is ACCEPTED, with the
/// success status its model declares, on a workspace no deletion is tearing down — so the
/// gate refuses the state and not the request.
#[tokio::test]
async fn the_same_writes_are_accepted_while_no_deletion_is_in_flight() {
    for write in writes() {
        let router = emulator();
        let held = fixture(&router).await;
        let case = write.case;

        let answer = call(
            &router,
            write.method,
            &(write.uri)(&held),
            write.body.map(|body| body()),
        )
        .await;
        assert_eq!(
            answer.status, write.accepted,
            "case {case:?}: the same write on a settled workspace must answer HTTP {}, got \
             {} with {:?}",
            write.accepted, answer.status, answer.body
        );
    }
}
