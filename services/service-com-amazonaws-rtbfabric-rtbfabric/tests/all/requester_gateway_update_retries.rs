// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the `@idempotencyToken` of `UpdateRequesterGateway` when a
//! retry does NOT arrive straight after the call it retries.
//!
//! The rule under test is one rule over a set of retries rather than one recorded
//! request: the record of an accepted change lives on the resource that took it and
//! the resource retains EVERY token it has accepted, so a retry carrying the same
//! parameters is answered with that resource — whatever the resource has taken
//! since, and whether or not a later change is still being put into service — the
//! same token carrying different parameters is refused, and a token the addressed
//! resource has no record of is a request of its own.
//!
//! What this suite pins beyond `requester_gateway_deletion`, which retries a token
//! only once every change before it has settled: a retry that arrives while a LATER
//! change is still in flight, the token record being scoped to the gateway the call
//! addressed rather than to the service, and a replay leaving the changes that
//! follow it unaffected.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_rtbfabric_rtbfabric::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs for.
const REGION: &str = "us-west-2";

/// The status a gateway in service reports while a change it has taken is being put
/// into service.
const UPDATING_STATUS: &str = "PENDING_UPDATE";

/// The status the clock owes a gateway once provisioning, or a change it took, is
/// due.
const IN_SERVICE_STATUS: &str = "ACTIVE";

/// How long a wait for a status the clock owes gives up after. Generous: it bounds a
/// hang, it does not time the transition.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long such a wait pauses between two looks at the record.
const SETTLE_POLL: Duration = Duration::from_millis(20);

/// The one emulated service, behind the same `MultiServiceRouter` the production
/// router assembles.
struct Fabric {
    router: MultiServiceRouter,
}

impl Fabric {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Send one restJson1 request and return `(status, parsed body)`.
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let bytes = match body {
            Some(body) => Bytes::from(serde_json::to_vec(&body).expect("serialize the body")),
            None => Bytes::new(),
        };
        let request = ::http::Request::builder()
            .method(method)
            .uri(format!("https://rtbfabric.{REGION}.amazonaws.com{path}"))
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/rtbfabric/aws4_request, \
                     SignedHeaders=host, Signature=00"
                ),
            )
            .body(bytes)
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create one requester gateway carrying `description` and return the id the
    /// service minted, once it is in service.
    async fn in_service_gateway(
        &self,
        case: &str,
        description: Option<&str>,
        client_token: &str,
    ) -> String {
        let (status, body) = self
            .send(
                "POST",
                "/requester-gateway",
                Some(create_body(description, client_token)),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateRequesterGateway to answer 200, got {status} {body:?}"
        );
        let gateway_id = text(&body, "gatewayId");
        self.poll_until(case, &gateway_id, IN_SERVICE_STATUS).await;
        gateway_id
    }

    /// `GET /requester-gateway/{gatewayId}`, checked to answer 200.
    async fn read(&self, case: &str, gateway_id: &str) -> Value {
        let (status, body) = self
            .send("GET", &format!("/requester-gateway/{gateway_id}"), None)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetRequesterGateway to answer 200, got {status} {body:?}"
        );
        body
    }

    /// Read the gateway until it reports `expected`, and answer with that reading.
    ///
    /// Waits for the CONDITION rather than for a span: it looks again until the
    /// status holds, giving up only once [`SETTLE_DEADLINE`] has passed.
    async fn poll_until(&self, case: &str, gateway_id: &str, expected: &str) -> Value {
        let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
        loop {
            let read = self.read(case, gateway_id).await;
            if text(&read, "status") == expected {
                return read;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "case {case:?}: expected the gateway to reach {expected:?}, got {:?}",
                read["status"]
            );
            tokio::time::sleep(SETTLE_POLL).await;
        }
    }

    /// `POST /requester-gateway/{gatewayId}/update`.
    async fn update(
        &self,
        gateway_id: &str,
        description: Option<&str>,
        client_token: &str,
    ) -> (u16, Value) {
        self.send(
            "POST",
            &format!("/requester-gateway/{gateway_id}/update"),
            Some(update_body(description, client_token)),
        )
        .await
    }

    /// Apply one change and wait for the gateway to carry it, checked to answer 200.
    async fn settled_update(
        &self,
        case: &str,
        gateway_id: &str,
        description: Option<&str>,
        client_token: &str,
    ) {
        let (status, answered) = self.update(gateway_id, description, client_token).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the change under {client_token:?} to answer 200, got {status} {answered:?}"
        );
        self.poll_until(case, gateway_id, IN_SERVICE_STATUS).await;
    }
}

/// A `CreateRequesterGateway` body whose members satisfy the modelled patterns,
/// carrying `description` when one is given.
fn create_body(description: Option<&str>, client_token: &str) -> Value {
    let mut body = json!({
        "vpcId": "vpc-0123456789abcdef0",
        "subnetIds": ["subnet-0123456789abcdef0"],
        "securityGroupIds": ["sg-0123456789abcdef0"],
        "clientToken": client_token,
    });
    if let Some(description) = description {
        body["description"] = json!(description);
    }
    body
}

/// An `UpdateRequesterGateway` body: the required `clientToken`, plus `description`
/// only when the caller states one. Every description here satisfies the
/// `^[A-Za-z0-9 ]+$` the model gives `UpdateRequesterGatewayRequest$description`
/// (`smithy_query(query="operation", operation="UpdateRequesterGateway")`).
fn update_body(description: Option<&str>, client_token: &str) -> Value {
    let mut body = json!({ "clientToken": client_token });
    if let Some(description) = description {
        body["description"] = json!(description);
    }
    body
}

fn text(body: &Value, member: &str) -> String {
    body[member].as_str().unwrap_or_default().to_string()
}

/// The description a reading reports, absent when the record carries none.
fn description(body: &Value) -> Option<String> {
    body["description"].as_str().map(str::to_string)
}

/// The changes one gateway takes in turn, each under a `clientToken` of its own: the
/// operation applies `description` alone, so the rows differ along the value stated
/// and whether a value is stated at all.
const CHANGES: &[(&str, Option<&str>)] = &[
    ("token-one", Some("Display exchange")),
    ("token-two", Some("Video exchange")),
    ("token-three", None),
    ("token-four", Some("Spot bidding fabric")),
];

/// The change a retry races in the first test: the one accepted last, left in
/// flight, under a token none of the retries carries.
const IN_FLIGHT: (&str, &str) = ("token-in-flight", "A change still in flight");

/// A retry that arrives while a LATER change is still being put into service is
/// still answered from the record: the resource retains the earlier token, so the
/// retry reports the gateway rather than taking its change a second time over the
/// change in flight.
#[tokio::test]
async fn a_retry_is_answered_from_the_record_while_a_later_change_is_still_in_flight() {
    // Each row: how many of the changes above the gateway has taken and settled
    // before the last one is sent, and which earlier change the retry carries.
    for (case, settled, retried) in [
        ("the change before the one in flight", 1usize, 0usize),
        ("the first of two settled changes", 2, 0),
        ("the second of two settled changes", 2, 1),
        ("a settled change that stated no description", 3, 2),
    ] {
        let fabric = Fabric::new();
        let gateway_id = fabric
            .in_service_gateway(case, Some("Created by the suite"), "token-create")
            .await;

        for (token, stated) in &CHANGES[..settled] {
            fabric
                .settled_update(case, &gateway_id, *stated, token)
                .await;
        }

        // The change the retry races: it is accepted here and the clock owes it its
        // way into service, so this call is NOT waited out.
        let (in_flight_token, in_flight_description) = IN_FLIGHT;
        let (status, accepted) = fabric
            .update(&gateway_id, Some(in_flight_description), in_flight_token)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the change under {in_flight_token:?} to answer 200, got {status} {accepted:?}"
        );
        assert_eq!(
            text(&accepted, "status"),
            UPDATING_STATUS,
            "case {case:?}: expected the change under {in_flight_token:?} to be reported as pending, got {accepted:?}"
        );
        // What the record carries from the moment that change is accepted.
        let expected_description = Some(in_flight_description.to_string());

        // The retry an SDK would send, under a token the gateway took earlier.
        let (retried_token, retried_description) = CHANGES[retried];
        let (status, replayed) = fabric
            .update(&gateway_id, retried_description, retried_token)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the retry of {retried_token:?} to answer 200, got {status} {replayed:?}"
        );
        assert_eq!(
            text(&replayed, "gatewayId"),
            gateway_id,
            "case {case:?}: expected the retry of {retried_token:?} to answer for the same gateway, got {replayed:?}"
        );
        // The answer is the record's own status: the change in flight, or — if the
        // clock has made it due by now — the gateway back in service. Either way it
        // is a status of the record, never one this retry put it into.
        let answered = text(&replayed, "status");
        assert!(
            answered == UPDATING_STATUS || answered == IN_SERVICE_STATUS,
            "case {case:?}: expected the retry of {retried_token:?} to report the record's own status, got {answered:?}"
        );

        // Nothing of the change the retry carries is applied: the description the
        // gateway took from the change in flight stands, both straight away and once
        // the clock has put that change into service.
        let straight_after = fabric.read(case, &gateway_id).await;
        assert_eq!(
            description(&straight_after),
            expected_description,
            "case {case:?}: expected the retry of {retried_token:?} to apply nothing, got {straight_after:?}"
        );
        let settled_reading = fabric.poll_until(case, &gateway_id, IN_SERVICE_STATUS).await;
        assert_eq!(
            description(&settled_reading),
            expected_description,
            "case {case:?}: expected the change in flight to stand, got {settled_reading:?}"
        );

        // The same earlier token carrying different parameters is refused rather than
        // applied, and the refusal changes nothing.
        let (status, refused) = fabric
            .update(&gateway_id, Some("Different parameters"), retried_token)
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected {retried_token:?} with other parameters to be refused, got {status} {refused:?}"
        );
        assert_eq!(
            text(&refused, "message"),
            format!(
                "clientToken {retried_token} was already used for a UpdateRequesterGateway \
                 request with different parameters"
            ),
            "case {case:?}: expected the mismatch wording, got {refused:?}"
        );
        let after = fabric.read(case, &gateway_id).await;
        assert_eq!(
            after, settled_reading,
            "case {case:?}: expected the refused call to change nothing, got {after:?}"
        );
    }
}

/// The record of an accepted change lives on the gateway that took it, so the same
/// `clientToken` presented for ANOTHER gateway is a request of its own: it is
/// applied there, and the gateway that took it first is left alone and still
/// replays it.
#[tokio::test]
async fn the_same_token_presented_for_another_gateway_is_a_request_of_its_own() {
    for (case, taken, token) in [
        ("the token of the only change taken", 1usize, "token-one"),
        ("the token of an earlier change", 3, "token-one"),
        ("the token of the change taken last", 3, "token-three"),
    ] {
        let fabric = Fabric::new();
        let first = fabric
            .in_service_gateway(case, Some("Created by the suite"), "token-create-first")
            .await;
        let second = fabric
            .in_service_gateway(case, Some("Created by the suite"), "token-create-second")
            .await;

        for (change_token, stated) in &CHANGES[..taken] {
            fabric
                .settled_update(case, &first, *stated, change_token)
                .await;
        }
        let first_settled = fabric.read(case, &first).await;

        // The same token string, addressed to the gateway that has no record of it:
        // a request of its own, so the change it states is applied there.
        let (status, applied) = fabric.update(&second, Some("Elsewhere"), token).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {token:?} on another gateway to answer 200, got {status} {applied:?}"
        );
        assert_eq!(
            text(&applied, "status"),
            UPDATING_STATUS,
            "case {case:?}: expected {token:?} on another gateway to be taken as a change, got {applied:?}"
        );
        let second_settled = fabric.poll_until(case, &second, IN_SERVICE_STATUS).await;
        assert_eq!(
            description(&second_settled),
            Some("Elsewhere".to_string()),
            "case {case:?}: expected the other gateway to carry the change it was sent, got {second_settled:?}"
        );

        // The gateway that took the token first is untouched by that call, and the
        // record it keeps still answers a retry of it.
        let first_after = fabric.read(case, &first).await;
        assert_eq!(
            first_after, first_settled,
            "case {case:?}: expected the first gateway to be left alone, got {first_after:?}"
        );
        let (_, retried_description) = CHANGES
            .iter()
            .find(|(change_token, _)| *change_token == token)
            .copied()
            .unwrap_or_else(|| panic!("case {case:?}: {token:?} is one of the changes above"));
        let (status, replayed) = fabric.update(&first, retried_description, token).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the retry of {token:?} to answer 200, got {status} {replayed:?}"
        );
        let first_after = fabric.read(case, &first).await;
        assert_eq!(
            first_after, first_settled,
            "case {case:?}: expected the retry of {token:?} to apply nothing, got {first_after:?}"
        );
    }
}

/// A replay spends nothing: the changes that follow it are taken exactly as they
/// would have been, and every token the gateway retains is still recognised
/// afterwards.
#[tokio::test]
async fn a_replay_leaves_the_changes_that_follow_it_unaffected() {
    let case = "a replay between two changes";
    let fabric = Fabric::new();
    let gateway_id = fabric
        .in_service_gateway(case, Some("Created by the suite"), "token-create")
        .await;

    for (token, stated) in &CHANGES[..2] {
        fabric.settled_update(case, &gateway_id, *stated, token).await;
    }

    // The retry of the first change, now that the second has been taken.
    let (first_token, first_description) = CHANGES[0];
    let (status, replayed) = fabric
        .update(&gateway_id, first_description, first_token)
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the retry of {first_token:?} to answer 200, got {status} {replayed:?}"
    );

    // A change of its own is still taken after that replay.
    let (status, applied) = fabric
        .update(&gateway_id, Some("Taken after the replay"), "token-after")
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected a fresh token to answer 200, got {status} {applied:?}"
    );
    assert_eq!(
        text(&applied, "status"),
        UPDATING_STATUS,
        "case {case:?}: expected a fresh token to be taken as a change, got {applied:?}"
    );
    let settled = fabric.poll_until(case, &gateway_id, IN_SERVICE_STATUS).await;
    assert_eq!(
        description(&settled),
        Some("Taken after the replay".to_string()),
        "case {case:?}: expected the change after the replay to stand, got {settled:?}"
    );

    // Every token the gateway has taken — the replayed one included — is still
    // answered from the record rather than applied again.
    for (token, stated) in CHANGES[..2]
        .iter()
        .copied()
        .chain([("token-after", Some("Taken after the replay"))])
    {
        let (status, answered) = fabric.update(&gateway_id, stated, token).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the retry of {token:?} to answer 200, got {status} {answered:?}"
        );
        let after = fabric.read(case, &gateway_id).await;
        assert_eq!(
            after, settled,
            "case {case:?}: expected the retry of {token:?} to apply nothing, got {after:?}"
        );
    }
}
