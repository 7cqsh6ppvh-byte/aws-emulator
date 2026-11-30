// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the idempotency of this service's deletes: a
//! request repeating the `clientToken` an accepted delete already used is that
//! delete again, so it is answered with the first call's response — not with
//! the modelled 404 of the resource the delete itself took away.
//!
//! Every delete here carries `clientToken`, the member the model marks
//! `@idempotencyToken` (`smithy_query operation=DeleteBrowser,
//! DeleteCodeInterpreter,DeleteBrowserProfile`), and this service's own model
//! spells the contract out on its payment operations: "If this token matches a
//! previous request, the service ignores the request, but doesn't return an
//! error."
//!
//! The rows span the two shapes a delete of this service takes — the one whose
//! teardown completes inside the call (the browser and the code interpreter,
//! removed before the call returns) and the one whose teardown the clock owes
//! (the browser profile, removed when the span passes) — because the rule is
//! the same for both: once the resource is gone, the token record is all that
//! can answer the replay.
//!
//! Every test drives the service the way the router does: an `http::Request`
//! through [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`),
//! the boundary constraint validation and the handlers are all exercised.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the tests sign for.
const REGION: &str = "us-east-1";

/// How often a poll loop looks again for a removal the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long a poll loop waits for a removal the clock owes before it gives up.
/// Generous: the test waits for the CONDITION, and the span itself is the
/// service's own.
const REMOVAL_DEADLINE: Duration = Duration::from_secs(60);

/// A `clientToken` inside the modelled `ClientToken` constraints (len 33..256,
/// `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,256}$`, `smithy_query operation=DeleteBrowser`).
fn client_token(seed: &str) -> String {
    let token = format!("{seed}{}", "0".repeat(48));
    token[..48].to_string()
}

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service in `region`. It is what the
/// router routes on.
fn authorization(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{region}/bedrock-agentcore/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization(REGION))
        .header("host", "bedrock-agentcore-control.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The error code `restJson1` puts in `__type` / `x-amzn-errortype`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One delete plane under test: how its resource is created, read and deleted,
/// and how it words a missing resource.
struct Plane {
    /// The case this row names in every assertion.
    case: &'static str,
    /// The collection route the create addresses (`PUT <collection>`).
    collection: &'static str,
    /// The create's request body beyond nothing — it already carries `name`.
    create_body: fn(&str) -> Value,
    /// The member of the create's response holding the minted id.
    id_member: &'static str,
    /// The resource the not-found sentence names, as this service words it:
    /// "<resource> with ID <id> does not exist" (`crate::state`'s
    /// `browser_not_found` / `code_interpreter_not_found` /
    /// `browser_profile_not_found`).
    resource: &'static str,
    /// The HTTP status the delete answers on success (`smithy_query
    /// operation=DeleteBrowser,DeleteCodeInterpreter,DeleteBrowserProfile`).
    delete_status: u16,
}

/// The planes the rule is asserted over. The rows differ along the delete's own
/// shape: two whose teardown completes inside the call and answer 202, one whose
/// teardown the clock owes and answers 200.
fn planes() -> Vec<Plane> {
    vec![
        Plane {
            case: "a custom browser, removed inside the delete",
            collection: "/browsers",
            create_body: |name| {
                json!({"name": name, "networkConfiguration": {"networkMode": "PUBLIC"}})
            },
            id_member: "browserId",
            resource: "Browser",
            delete_status: 202,
        },
        Plane {
            case: "a custom code interpreter, removed inside the delete",
            collection: "/code-interpreters",
            create_body: |name| {
                json!({"name": name, "networkConfiguration": {"networkMode": "SANDBOX"}})
            },
            id_member: "codeInterpreterId",
            resource: "Code interpreter",
            delete_status: 202,
        },
        Plane {
            case: "a browser profile, removed when the clock owes it",
            collection: "/browser-profiles",
            create_body: |name| json!({"name": name}),
            id_member: "profileId",
            resource: "Browser profile",
            delete_status: 200,
        },
    ]
}

impl Plane {
    /// Create one resource of this plane and answer the id the service minted.
    async fn create(&self, router: &MultiServiceRouter, name: &str) -> String {
        let body = (self.create_body)(name);
        let (status, created) = send(router, "PUT", self.collection, Some(&body)).await;
        assert!(
            status == 200 || status == 202,
            "case {:?}: expected the create to be accepted, got {status} ({created})",
            self.case
        );
        let id = text(&created, self.id_member);
        assert!(
            !id.is_empty(),
            "case {:?}: the create reports the id it minted in {}, got {created}",
            self.case,
            self.id_member
        );
        id
    }

    /// Read the resource back: `GET <collection>/{id}`.
    async fn read(&self, router: &MultiServiceRouter, id: &str) -> (u16, Value) {
        send(router, "GET", &format!("{}/{id}", self.collection), None).await
    }

    /// Delete the resource, carrying `client_token` on the query string when the
    /// request has one.
    async fn delete(
        &self,
        router: &MultiServiceRouter,
        id: &str,
        client_token: Option<&str>,
    ) -> (u16, Value) {
        let uri = match client_token {
            Some(token) => format!("{}/{id}?clientToken={token}", self.collection),
            None => format!("{}/{id}", self.collection),
        };
        send(router, "DELETE", &uri, None).await
    }

    /// Look again until the resource is gone, so the test waits for the
    /// CONDITION rather than for a span.
    async fn poll_until_gone(&self, router: &MultiServiceRouter, id: &str) -> Value {
        let deadline = Instant::now() + REMOVAL_DEADLINE;
        loop {
            let (status, answered) = self.read(router, id).await;
            if status == 404 {
                return answered;
            }
            assert!(
                Instant::now() < deadline,
                "case {:?}: the deleted resource is still readable, last answer {status} \
                 ({answered})",
                self.case
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// The sentence this service answers a missing resource of this plane with.
    fn not_found_message(&self, id: &str) -> String {
        format!("{} with ID {id} does not exist", self.resource)
    }
}

/// A delete accepted with a `clientToken` is answered with its first result
/// again whenever that token comes back, even once the resource it deleted is
/// gone and every read of the id is the modelled 404.
#[tokio::test]
async fn a_replayed_delete_is_answered_with_the_first_calls_result() {
    let router = router();

    for plane in planes() {
        let id = plane.create(&router, "replayedDelete").await;
        let token = client_token("replayOf");

        let (status, first) = plane.delete(&router, &id, Some(&token)).await;
        assert_eq!(
            status, plane.delete_status,
            "case {:?}: expected HTTP {} from the delete, got {status} ({first})",
            plane.case, plane.delete_status
        );

        // The resource is gone, so nothing but the token record can answer the
        // replay.
        let gone = plane.poll_until_gone(&router, &id).await;
        assert_eq!(
            error_code(&gone),
            "ResourceNotFoundException",
            "case {:?}: a read of the deleted resource is the modelled not-found, got {} ({gone})",
            plane.case,
            error_code(&gone)
        );

        // Idempotency is not one-shot: every repeat of the token is the same
        // delete again.
        for attempt in 2..=3 {
            let (status, replayed) = plane.delete(&router, &id, Some(&token)).await;
            assert_eq!(
                status, plane.delete_status,
                "case {:?} (delete {attempt}): a replayed delete is accepted, got {status} \
                 ({replayed})",
                plane.case
            );
            assert_eq!(
                replayed, first,
                "case {:?} (delete {attempt}): a replayed delete reports the first call's result, \
                 got {replayed} against {first}",
                plane.case
            );
        }

        // The replay answered from the record alone: the resource is still gone.
        let (status, after) = plane.read(&router, &id).await;
        assert_eq!(
            status, 404,
            "case {:?}: a replayed delete resurrects nothing, got {status} ({after})",
            plane.case
        );
    }
}

/// A delete that is NOT a replay is served fresh, so once the resource is gone
/// it is the modelled 404 — whether the request carries a token no accepted
/// delete used, no token at all, or a token that accepted delete used against
/// ANOTHER resource.
#[tokio::test]
async fn a_delete_carrying_no_matching_token_is_the_modelled_not_found() {
    let router = router();

    for plane in planes() {
        let deleted = plane.create(&router, "unmatchedToken").await;
        let elsewhere = plane.create(&router, "otherResource").await;
        let accepted = client_token("acceptedFor");
        let elsewhere_token = client_token("acceptedElse");

        for (resource, token) in [(&deleted, &accepted), (&elsewhere, &elsewhere_token)] {
            let (status, answered) = plane.delete(&router, resource, Some(token)).await;
            assert_eq!(
                status, plane.delete_status,
                "case {:?}: expected HTTP {} from the delete of {resource}, got {status} \
                 ({answered})",
                plane.case, plane.delete_status
            );
        }
        plane.poll_until_gone(&router, &deleted).await;
        plane.poll_until_gone(&router, &elsewhere).await;

        // (what the repeat carries, the token on its query string)
        let rows: [(&str, Option<String>); 3] = [
            ("a token no accepted delete used", Some(client_token("neverUsed"))),
            ("no token at all", None),
            (
                "a token an accepted delete used against another resource",
                Some(elsewhere_token.clone()),
            ),
        ];

        for (row, token) in rows {
            let (status, answered) = plane.delete(&router, &deleted, token.as_deref()).await;
            assert_eq!(
                status, 404,
                "case {:?} ({row}): a delete that is no replay is served fresh, got {status} \
                 ({answered})",
                plane.case
            );
            assert_eq!(
                error_code(&answered),
                "ResourceNotFoundException",
                "case {:?} ({row}): expected ResourceNotFoundException, got {} ({answered})",
                plane.case,
                error_code(&answered)
            );
            assert_eq!(
                text(&answered, "message"),
                plane.not_found_message(&deleted),
                "case {:?} ({row}): the refusal names the id the request carried, got {}",
                plane.case,
                text(&answered, "message")
            );
        }
    }
}

/// One token's record belongs to the operation it was presented to: the same
/// token on a DIFFERENT delete operation is no replay, so it deletes that
/// operation's own resource and reports it.
#[tokio::test]
async fn a_delete_token_is_scoped_to_the_operation_it_was_presented_to() {
    let router = router();
    let shared = client_token("sharedAcross");

    let planes = planes();
    let mut deleted: Vec<(&'static str, String, Value)> = Vec::new();
    for plane in &planes {
        let id = plane.create(&router, "sharedToken").await;
        let (status, answered) = plane.delete(&router, &id, Some(&shared)).await;
        assert_eq!(
            status, plane.delete_status,
            "case {:?}: expected HTTP {} from the delete, got {status} ({answered})",
            plane.case, plane.delete_status
        );
        assert_eq!(
            text(&answered, plane.id_member),
            id,
            "case {:?}: the delete reports the resource it was addressed to, got {answered}",
            plane.case
        );
        deleted.push((plane.case, id, answered));
    }

    // Every plane's replay still answers with its OWN first result.
    for (plane, (case, id, first)) in planes.iter().zip(deleted) {
        plane.poll_until_gone(&router, &id).await;
        let (status, replayed) = plane.delete(&router, &id, Some(&shared)).await;
        assert_eq!(
            status, plane.delete_status,
            "case {case:?}: the replay is accepted, got {status} ({replayed})"
        );
        assert_eq!(
            replayed, first,
            "case {case:?}: the replay reports this operation's own first result, got {replayed} \
             against {first}"
        );
    }
}
