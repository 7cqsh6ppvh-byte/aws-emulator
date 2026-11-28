// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the one member every reporter of a responder gateway
//! carries for its Availability Zone routing: `clientRoutingPolicy`, reported by
//! `CreateResponderGateway`, `GetResponderGateway` and `UpdateResponderGateway`.
//!
//! The rule under test is about state, not about one recorded request: a
//! responder gateway reports exactly the client routing policy it has been
//! given — by the create that named one, or by a later update that named one —
//! it omits the member for as long as it has never been given one, and an update
//! that does not name the member keeps the policy the record holds. The modelled
//! documentation of the reported member states the omission itself
//! (`smithy_query(query="shape", shape="GetResponderGatewayResponse")`, member
//! `clientRoutingPolicy`): the member is omitted when the gateway has never had
//! a client routing policy, and an omitted value means the gateway uses
//! `AVAILABILITY_ZONE_AFFINITY`. So the absent member is itself a report, not a
//! gap, and a gateway created without the member must keep answering with it
//! absent until something gives it a policy.
//!
//! The table spans what the rule generalises over: every member of the modelled
//! `ClientRoutingPolicy` enum plus the absent member, as the value the create
//! names, crossed with each of those as the value a later update names — so each
//! reporter is checked both where the policy comes from the create, where it
//! comes from the update, and where the gateway has never been given one.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_rtbfabric_rtbfabric::ops::types::CLIENT_ROUTING_POLICY_VALUES;
use service_com_amazonaws_rtbfabric_rtbfabric::state::GATEWAY_STATUS_ACTIVE;
use service_com_amazonaws_rtbfabric_rtbfabric::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs for.
const REGION: &str = "us-west-2";

/// How long a poll waits for a status the clock owes before it gives up. Far
/// above any span this service owes a transition, so a slow or loaded host
/// changes how many times the loop looks, never whether it succeeds.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks.
const SETTLE_POLL: Duration = Duration::from_millis(20);

/// The members of the create body this suite holds fixed; only the policy
/// varies.
const BASELINE_PORT: i64 = 443;
const BASELINE_PROTOCOL: &str = "HTTPS";
const BASELINE_DOMAIN_NAME: &str = "responder.example.com";

/// The one emulated service, behind the same `MultiServiceRouter` the production
/// router assembles, so these calls take the real deserialize -> validate ->
/// handle -> serialize path.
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

    /// Read the gateway until it reports `expected`, and answer with that
    /// reading.
    ///
    /// A settled status is owed by the clock, so the test waits for the
    /// CONDITION rather than for a span: it looks again until the status holds,
    /// giving up only once [`SETTLE_DEADLINE`] has passed.
    async fn poll_gateway_status(&self, case: &str, gateway_id: &str, expected: &str) -> Value {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let (status, read) = self
                .send("GET", &format!("/responder-gateway/{gateway_id}"), None)
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected GetResponderGateway to answer 200 for {gateway_id:?}, got {status} {read:?}"
            );
            if read["status"].as_str() == Some(expected) {
                return read;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected gateway {gateway_id:?} to reach {expected:?}, got {:?}",
                read["status"]
            );
            tokio::time::sleep(SETTLE_POLL).await;
        }
    }
}

/// The values a caller can name for the member, plus the absent member: the
/// members of the modelled `ClientRoutingPolicy` enum are read off the generated
/// value list rather than written out here
/// (`smithy_query(query="shape", shape="ClientRoutingPolicy")`).
fn policy_choices() -> Vec<Option<&'static str>> {
    let mut choices: Vec<Option<&'static str>> = vec![None];
    choices.extend(CLIENT_ROUTING_POLICY_VALUES.iter().copied().map(Some));
    choices
}

/// What a response must carry for the member given the policy the gateway has
/// been given: the policy itself, or an absent member while it has none.
fn reported(policy: Option<&str>) -> Value {
    match policy {
        Some(policy) => json!(policy),
        None => Value::Null,
    }
}

/// A `CreateResponderGateway` body, naming the policy only when the case does.
fn create_body(client_token: &str, policy: Option<&str>) -> Value {
    let mut body = json!({
        "vpcId": "vpc-0123456789abcdef0",
        "subnetIds": ["subnet-0123456789abcdef0"],
        "securityGroupIds": ["sg-0123456789abcdef0"],
        "port": BASELINE_PORT,
        "protocol": BASELINE_PROTOCOL,
        "listenerConfig": { "protocols": [BASELINE_PROTOCOL] },
        "domainName": BASELINE_DOMAIN_NAME,
        "clientToken": client_token,
    });
    if let Some(policy) = policy {
        body["clientRoutingPolicy"] = json!(policy);
    }
    body
}

/// An `UpdateResponderGateway` body: the members the model makes `@required`
/// beside the path's `gatewayId`, naming the policy only when the case does.
fn update_body(client_token: &str, policy: Option<&str>) -> Value {
    let mut body = json!({
        "port": BASELINE_PORT,
        "protocol": BASELINE_PROTOCOL,
        "clientToken": client_token,
    });
    if let Some(policy) = policy {
        body["clientRoutingPolicy"] = json!(policy);
    }
    body
}

#[tokio::test]
async fn a_responder_gateway_reports_the_client_routing_policy_it_was_given() {
    for created in policy_choices() {
        let case = format!("created with {created:?}");
        let case = case.as_str();
        let fabric = Fabric::new();

        let (status, answered) = fabric
            .send(
                "POST",
                "/responder-gateway",
                Some(create_body("create", created)),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateResponderGateway to answer 200, got {status} {answered:?}"
        );
        let expected = reported(created);
        assert_eq!(
            answered["clientRoutingPolicy"], expected,
            "case {case:?}: expected the create to report {expected:?}, got {:?}",
            answered["clientRoutingPolicy"]
        );

        // A create is only correct if a later read returns what it stored, and
        // the stored policy outlives the transition the clock owes the gateway.
        let gateway_id = answered["gatewayId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a gatewayId, got {answered:?}"))
            .to_string();
        let read = fabric
            .poll_gateway_status(case, &gateway_id, GATEWAY_STATUS_ACTIVE)
            .await;
        assert_eq!(
            read["clientRoutingPolicy"], expected,
            "case {case:?}: expected the read to report {expected:?}, got {:?}",
            read["clientRoutingPolicy"]
        );

        // The replay of the create under the same token answers the record the
        // first call produced, so it reports the same member.
        let (status, replayed) = fabric
            .send(
                "POST",
                "/responder-gateway",
                Some(create_body("create", created)),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the replayed create to answer 200, got {status} {replayed:?}"
        );
        assert_eq!(
            replayed["clientRoutingPolicy"], expected,
            "case {case:?}: expected the replayed create to report {expected:?}, got {:?}",
            replayed["clientRoutingPolicy"]
        );
    }
}

#[tokio::test]
async fn an_update_gives_the_policy_it_names_and_keeps_the_one_it_does_not() {
    for created in policy_choices() {
        for updated in policy_choices() {
            let case = format!("created with {created:?}, updated with {updated:?}");
            let case = case.as_str();
            let fabric = Fabric::new();

            let (status, created_body) = fabric
                .send(
                    "POST",
                    "/responder-gateway",
                    Some(create_body("create", created)),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected CreateResponderGateway to answer 200, got {status} {created_body:?}"
            );
            let gateway_id = created_body["gatewayId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a gatewayId, got {created_body:?}")
                })
                .to_string();
            fabric
                .poll_gateway_status(case, &gateway_id, GATEWAY_STATUS_ACTIVE)
                .await;

            let (status, answered) = fabric
                .send(
                    "POST",
                    &format!("/responder-gateway/{gateway_id}/update"),
                    Some(update_body("update", updated)),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the update to answer 200, got {status} {answered:?}"
            );
            // A member the caller states replaces what the record holds; one it
            // leaves out is not a request to clear the stored value.
            let expected = reported(updated.or(created));
            assert_eq!(
                answered["clientRoutingPolicy"], expected,
                "case {case:?}: expected the update to report {expected:?}, got {:?}",
                answered["clientRoutingPolicy"]
            );

            let read = fabric
                .poll_gateway_status(case, &gateway_id, GATEWAY_STATUS_ACTIVE)
                .await;
            assert_eq!(
                read["clientRoutingPolicy"], expected,
                "case {case:?}: expected the read after the update to report {expected:?}, got {:?}",
                read["clientRoutingPolicy"]
            );
        }
    }
}
