// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the settings a REPEATED `AcceptLink` carries.
//!
//! `AcceptLink` is the answer that records a link's settings: the required
//! `logSettings`, and the optional `attributes` and `timeoutInMillis` where the
//! call states them. The call is `@idempotent`, so a repeat of it on a link its
//! own acceptance already answered is served with the record that acceptance
//! left — but only while the repeat STATES the settings that record holds, which
//! is what makes it a repeat of the same call. A call on an already answered
//! link stating any other settings asks for an acceptance recording settings the
//! record does not hold, which that link's status no longer admits, so it is
//! refused with `ConflictException` (409) and leaves the record exactly as it
//! stands; the settings of a link whose request is answered change through
//! `UpdateLink`.
//!
//! The rule is about whether the settings stated are the ones held, never about
//! which member they differ in or how far the link has got, so the table spans
//! what it generalises over: each member of the accept's settings differing on
//! its own, a repeat restating all of them, a repeat restating only part of them
//! (an unstated optional member states no value, so it asks for nothing), a
//! member stated where the record holds none at all, and both statuses an
//! answered request stands in — the acceptance still coming up, and the link the
//! clock has brought up — with the record read back from both ends afterwards.
//!
//! The ranges the rows reach are the modelled ones:
//! `smithy_query(query="operation", operation="AcceptLink")` gives
//! `timeoutInMillis` the range 100..5000, and
//! `smithy_query(query="shape", shape="LinkApplicationLogSampling")` gives the
//! sampling members their range 0..100.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_rtbfabric_rtbfabric::state::{LINK_STATUS_ACCEPTED, LINK_STATUS_ACTIVE};
use service_com_amazonaws_rtbfabric_rtbfabric::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs for.
const REGION: &str = "us-west-2";

/// How long a poll waits for a status the clock owes before it gives up. Far
/// above any span this service owes a transition, so a slow or loaded host
/// changes how many times the loop looks, never whether it succeeds.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The settings an accept may state: the required `logSettings` sampling, and
/// the optional members where the call states them.
#[derive(Debug, Clone, Copy)]
struct Settings {
    error_log: f64,
    filter_log: f64,
    /// The `customerProvidedId` of the `attributes` stated, or `None` to state
    /// no attributes at all.
    customer_provided_id: Option<&'static str>,
    /// The `timeoutInMillis` stated, or `None` to state none.
    timeout_in_millis: Option<i64>,
}

/// What the first accept records on the link, which every row's second call is
/// measured against. Every member is stated, so a row can differ in any of them,
/// and the samplings sit at the bottom and the top of the modelled range so a
/// row can differ in either direction.
const RECORDED: Settings = Settings {
    error_log: 100.0,
    filter_log: 0.0,
    customer_provided_id: Some("accepted-fabric"),
    timeout_in_millis: Some(500),
};

/// `LinkLogSettings` with its one required member, as
/// `smithy_query(query="shape", shape="LinkLogSettings")` declares it.
fn log_settings(error_log: f64, filter_log: f64) -> Value {
    json!({ "applicationLogs": { "sampling": { "errorLog": error_log, "filterLog": filter_log } } })
}

/// The body one accept sends: the required `logSettings`, plus whichever
/// optional members the settings state.
fn accept_body(stated: &Settings) -> Value {
    let mut body = json!({ "logSettings": log_settings(stated.error_log, stated.filter_log) });
    if let Some(customer_provided_id) = stated.customer_provided_id {
        body["attributes"] = json!({ "customerProvidedId": customer_provided_id });
    }
    if let Some(timeout_in_millis) = stated.timeout_in_millis {
        body["timeoutInMillis"] = json!(timeout_in_millis);
    }
    body
}

fn text(body: &Value, member: &str) -> String {
    body[member].as_str().unwrap_or_default().to_string()
}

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

    /// Send one restJson1 request and return `(status, the wire error code from
    /// `x-amzn-errortype`, parsed body)`: a refusal is a status AND a code, and
    /// a caller's SDK dispatches on the code.
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String, Value) {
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
        let code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, code, parsed)
    }

    /// A requester gateway and a responder gateway, both over the wire, as
    /// `(the requester's id, the responder's id)`.
    async fn gateway_pair(&self, case: &str) -> (String, String) {
        let (status, _, requester) = self
            .send(
                "POST",
                "/requester-gateway",
                Some(json!({
                    "vpcId": "vpc-0123456789abcdef0",
                    "subnetIds": ["subnet-0123456789abcdef0"],
                    "securityGroupIds": ["sg-0123456789abcdef0"],
                    "clientToken": "accept-settings-requester",
                })),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateRequesterGateway to answer 200, got {status} {requester:?}"
        );
        let (status, _, responder) = self
            .send(
                "POST",
                "/responder-gateway",
                Some(json!({
                    "vpcId": "vpc-0123456789abcdef0",
                    "subnetIds": ["subnet-0123456789abcdef0"],
                    "securityGroupIds": ["sg-0123456789abcdef0"],
                    "port": 443,
                    "protocol": "HTTPS",
                    "domainName": "responder.example.com",
                    "clientToken": "accept-settings-responder",
                })),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateResponderGateway to answer 200, got {status} {responder:?}"
        );
        (text(&requester, "gatewayId"), text(&responder, "gatewayId"))
    }

    /// Open a link from the requester to the responder over the wire, and answer
    /// with its link id. The create states settings of its own, which the accept
    /// then records over.
    async fn open_link(&self, case: &str, opener_id: &str, peer_id: &str) -> String {
        let (status, _, link) = self
            .send(
                "POST",
                &format!("/gateway/{opener_id}/create-link"),
                Some(json!({
                    "peerGatewayId": peer_id,
                    "logSettings": log_settings(12.5, 25.0),
                })),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateLink to answer 200, got {status} {link:?}"
        );
        text(&link, "linkId")
    }

    /// `GetLink` for one link, addressed to `gateway_id`.
    async fn read_link(&self, case: &str, gateway_id: &str, link_id: &str) -> Value {
        let (status, _, body) = self
            .send("GET", &format!("/gateway/{gateway_id}/link/{link_id}"), None)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetLink on gateway {gateway_id:?} to answer 200, got {status} {body:?}"
        );
        body
    }

    /// Read the link through `GetLink` until it reports `expected`, and answer
    /// with that reading.
    ///
    /// A settled status is owed by the clock, so the test waits for the
    /// CONDITION rather than for a span: it looks again until the status holds,
    /// giving up only once [`POLL_DEADLINE`] has passed.
    async fn poll_link_status(
        &self,
        case: &str,
        gateway_id: &str,
        link_id: &str,
        expected: &str,
    ) -> Value {
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let body = self.read_link(case, gateway_id, link_id).await;
            if text(&body, "status") == expected {
                return body;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected link {link_id:?} to reach {expected:?}, got {:?}",
                body["status"]
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Accept the link's request, addressed to the end the request was put to —
    /// the answer that records `stated` on the link.
    async fn accept(
        &self,
        responder_id: &str,
        link_id: &str,
        stated: &Settings,
    ) -> (u16, String, Value) {
        self.send(
            "POST",
            &format!("/gateway/{responder_id}/link/{link_id}/accept"),
            Some(accept_body(stated)),
        )
        .await
    }

    /// A link whose request the peer end has accepted stating `recorded`, as
    /// `(the requester's id, the responder's id, the link id)`. The responder is
    /// the end the request was put to, so the accept is its answer to give.
    async fn accepted_link(&self, case: &str, recorded: &Settings) -> (String, String, String) {
        let (requester_id, responder_id) = self.gateway_pair(case).await;
        let link_id = self.open_link(case, &requester_id, &responder_id).await;
        let (status, _, accepted) = self.accept(&responder_id, &link_id, recorded).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the first AcceptLink to answer 200, got {status} {accepted:?}"
        );
        assert_eq!(
            accepted["logSettings"],
            log_settings(recorded.error_log, recorded.filter_log),
            "case {case:?}: expected the accept to report the settings it stated, got {:?}",
            accepted["logSettings"]
        );
        (requester_id, responder_id, link_id)
    }
}

/// Assert a reading reports the settings [`RECORDED`] left on the link,
/// untouched by whatever the row's second call asked for.
fn assert_holds_the_recorded_settings(case: &str, reading: &Value) {
    for (member, expected) in [
        (
            "logSettings",
            log_settings(RECORDED.error_log, RECORDED.filter_log),
        ),
        (
            "attributes",
            json!({ "customerProvidedId": RECORDED.customer_provided_id.unwrap() }),
        ),
        (
            "timeoutInMillis",
            json!(RECORDED.timeout_in_millis.unwrap()),
        ),
    ] {
        assert_eq!(
            reading[member], expected,
            "case {case:?}: expected the record to still hold {member} {expected:?}, got {:?}",
            reading[member]
        );
    }
}

/// Assert the link stands in one of the two statuses an accepted request has:
/// the acceptance coming up, and the link the clock has since brought up.
fn assert_answered_status(case: &str, reading: &Value) {
    let seen = text(reading, "status");
    assert!(
        [LINK_STATUS_ACCEPTED, LINK_STATUS_ACTIVE].contains(&seen.as_str()),
        "case {case:?}: expected the link to stand in an accepted status, got {seen:?}"
    );
}

/// One row: the settings a second accept states, and whether that call is the
/// repeat it would have to be to be served with the record.
struct Row {
    name: &'static str,
    stated: Settings,
    served: bool,
}

/// The settings a second accept may state, against the ones [`RECORDED`] left.
fn rows() -> Vec<Row> {
    vec![
        Row {
            name: "every member restated as the record holds it",
            stated: RECORDED,
            served: true,
        },
        Row {
            name: "only the required logSettings, restated",
            stated: Settings {
                customer_provided_id: None,
                timeout_in_millis: None,
                ..RECORDED
            },
            served: true,
        },
        Row {
            name: "the attributes restated, the timeout left unstated",
            stated: Settings {
                timeout_in_millis: None,
                ..RECORDED
            },
            served: true,
        },
        Row {
            name: "an errorLog sampling at the bottom of its modelled range",
            stated: Settings {
                error_log: 0.0,
                ..RECORDED
            },
            served: false,
        },
        Row {
            name: "an errorLog sampling between the bounds of its modelled range",
            stated: Settings {
                error_log: 99.5,
                ..RECORDED
            },
            served: false,
        },
        Row {
            name: "a filterLog sampling between the bounds of its modelled range",
            stated: Settings {
                filter_log: 50.0,
                ..RECORDED
            },
            served: false,
        },
        Row {
            name: "a filterLog sampling at the top of its modelled range",
            stated: Settings {
                filter_log: 100.0,
                ..RECORDED
            },
            served: false,
        },
        Row {
            name: "different attributes",
            stated: Settings {
                customer_provided_id: Some("other-fabric"),
                ..RECORDED
            },
            served: false,
        },
        Row {
            name: "a different timeoutInMillis",
            stated: Settings {
                timeout_in_millis: Some(3000),
                ..RECORDED
            },
            served: false,
        },
        Row {
            name: "a timeoutInMillis at the bottom of its modelled range",
            stated: Settings {
                timeout_in_millis: Some(100),
                ..RECORDED
            },
            served: false,
        },
        Row {
            name: "a timeoutInMillis at the top of its modelled range",
            stated: Settings {
                timeout_in_millis: Some(5000),
                ..RECORDED
            },
            served: false,
        },
        Row {
            name: "only the required logSettings, with a sampling of its own",
            stated: Settings {
                error_log: 0.0,
                filter_log: 1.0,
                customer_provided_id: None,
                timeout_in_millis: None,
            },
            served: false,
        },
    ]
}

/// Whether the link is brought up before the row's second accept: both are
/// statuses an answered request stands in, so the rule holds the same in each.
const STAGES: &[(&str, bool)] = &[
    ("with the acceptance still coming up", false),
    ("with the link up", true),
];

#[tokio::test]
async fn a_repeated_accept_is_served_only_while_it_states_the_settings_the_record_holds() {
    for (stage, bring_up) in STAGES {
        for row in rows() {
            let name = format!("{} {stage}", row.name);
            let case = name.as_str();
            let fabric = Fabric::new();
            let (requester_id, responder_id, link_id) =
                fabric.accepted_link(case, &RECORDED).await;
            if *bring_up {
                // The link coming up is owed by the clock: poll for it rather
                // than wait a span.
                fabric
                    .poll_link_status(case, &responder_id, &link_id, LINK_STATUS_ACTIVE)
                    .await;
            }
            let before = fabric.read_link(case, &requester_id, &link_id).await;

            let (status, code, body) = fabric.accept(&responder_id, &link_id, &row.stated).await;

            if row.served {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected a repeat stating the settings the record holds to answer 200, got {status} {body:?}"
                );
                assert_answered_status(case, &body);
                assert_eq!(
                    body["logSettings"],
                    log_settings(RECORDED.error_log, RECORDED.filter_log),
                    "case {case:?}: expected the repeat to report the recorded settings, got {:?}",
                    body["logSettings"]
                );
            } else {
                assert_eq!(
                    status, 409,
                    "case {case:?}: expected a call stating settings the record does not hold to answer 409, got {status} {body:?}"
                );
                assert_eq!(
                    code, "ConflictException",
                    "case {case:?}: expected ConflictException, got {code:?}"
                );
                // The refusal names the link and the gateway the call addressed,
                // and the status that refuses it — the one the record stood in,
                // or the one the clock has since moved it to.
                let message = text(&body, "message");
                for named in [link_id.as_str(), responder_id.as_str()] {
                    assert!(
                        message.contains(named),
                        "case {case:?}: expected the refusal to name {named:?}, got {message:?}"
                    );
                }
                let stood_in = text(&before, "status");
                assert!(
                    message.contains(&stood_in) || message.contains(LINK_STATUS_ACTIVE),
                    "case {case:?}: expected the refusal to name the status that refuses it ({stood_in:?}), got {message:?}"
                );
            }

            // Either way the record holds the settings the FIRST accept stated,
            // for both ends of the link: nothing the second call stated was
            // written over them.
            for (end, gateway_id) in [
                ("addressed end", &responder_id),
                ("other end", &requester_id),
            ] {
                let read_case = format!("{case} ({end})");
                let reading = fabric.read_link(&read_case, gateway_id, &link_id).await;
                assert_holds_the_recorded_settings(&read_case, &reading);
                assert_answered_status(&read_case, &reading);
            }

            if !row.served {
                // A refused call accepts no change, so the concurrency
                // precondition a reader took before it is still the one the
                // record hands out.
                let after = fabric.read_link(case, &requester_id, &link_id).await;
                assert_eq!(
                    after["lockToken"], before["lockToken"],
                    "case {case:?}: expected the refused call to leave the lockToken {:?} alone, got {:?}",
                    before["lockToken"], after["lockToken"]
                );
            }
        }
    }
}

#[tokio::test]
async fn a_second_accept_stating_a_member_the_record_holds_none_of_is_refused() {
    // The first accept states ONLY the required member, so the record holds no
    // attributes and no timeout: a later call stating either one states a value
    // the record does not hold, exactly as one stating a different value does.
    let recorded = Settings {
        customer_provided_id: None,
        timeout_in_millis: None,
        ..RECORDED
    };
    for (case, stated, served) in [
        ("the required member alone, restated", recorded, true),
        (
            "attributes the record holds none of",
            Settings {
                customer_provided_id: Some("late-fabric"),
                ..recorded
            },
            false,
        ),
        (
            "a timeout the record holds none of",
            Settings {
                timeout_in_millis: Some(250),
                ..recorded
            },
            false,
        ),
    ] {
        let fabric = Fabric::new();
        let (requester_id, responder_id, link_id) = fabric.accepted_link(case, &recorded).await;

        let (status, code, body) = fabric.accept(&responder_id, &link_id, &stated).await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the repeat to answer 200, got {status} {body:?}"
            );
        } else {
            assert_eq!(
                status, 409,
                "case {case:?}: expected the differing call to answer 409, got {status} {body:?}"
            );
            assert_eq!(
                code, "ConflictException",
                "case {case:?}: expected ConflictException, got {code:?}"
            );
        }

        // The record holds what the first accept stated, and nothing the second
        // call stated.
        let reading = fabric.read_link(case, &requester_id, &link_id).await;
        assert_eq!(
            reading["logSettings"],
            log_settings(recorded.error_log, recorded.filter_log),
            "case {case:?}: expected the recorded logSettings, got {:?}",
            reading["logSettings"]
        );
        assert_eq!(
            reading["attributes"],
            Value::Null,
            "case {case:?}: expected the record to hold no attributes, got {:?}",
            reading["attributes"]
        );
        assert_eq!(
            reading["timeoutInMillis"],
            Value::Null,
            "case {case:?}: expected the record to hold no timeout, got {:?}",
            reading["timeoutInMillis"]
        );
    }
}

#[tokio::test]
async fn the_settings_a_second_accept_is_refused_for_are_changed_by_an_update() {
    // The companion of the rule: the settings of a link whose request is
    // answered are not the accept's to record a second time, and `UpdateLink` is
    // the call that changes them.
    let case = "an update applies what the second accept was refused";
    let fabric = Fabric::new();
    let (requester_id, responder_id, link_id) = fabric.accepted_link(case, &RECORDED).await;
    let wanted = Settings {
        error_log: 0.0,
        filter_log: 75.0,
        customer_provided_id: None,
        timeout_in_millis: Some(1200),
    };

    let (status, code, refused) = fabric.accept(&responder_id, &link_id, &wanted).await;
    assert_eq!(
        status, 409,
        "case {case:?}: expected the accept stating other settings to answer 409, got {status} {refused:?}"
    );
    assert_eq!(
        code, "ConflictException",
        "case {case:?}: expected ConflictException, got {code:?}"
    );

    let (status, _, updated) = fabric
        .send(
            "PATCH",
            &format!("/gateway/{responder_id}/link/{link_id}"),
            Some(json!({
                "logSettings": log_settings(wanted.error_log, wanted.filter_log),
                "timeoutInMillis": wanted.timeout_in_millis.unwrap(),
            })),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected UpdateLink to answer 200, got {status} {updated:?}"
    );

    // The update is what a later reader of the link reports, from either end.
    for gateway_id in [&requester_id, &responder_id] {
        let reading = fabric.read_link(case, gateway_id, &link_id).await;
        assert_eq!(
            reading["logSettings"],
            log_settings(wanted.error_log, wanted.filter_log),
            "case {case:?}: expected the updated settings, got {:?}",
            reading["logSettings"]
        );
        assert_eq!(
            reading["timeoutInMillis"],
            json!(wanted.timeout_in_millis.unwrap()),
            "case {case:?}: expected the updated timeout, got {:?}",
            reading["timeoutInMillis"]
        );
    }
}
