// SPDX-License-Identifier: CC0-1.0

//! What a TOPIC RULE DESTINATION explains about the status it is in, over every answer its
//! confirmation endpoint can give the challenge this service sends it.
//!
//! RULE: `TopicRuleDestination$statusReason` ("Additional details or reason why the topic
//! rule destination is in the current status") explains only what the destination's CURRENT
//! status covers, and nothing a later reader cannot read off the record. `IN_PROGRESS` is "a
//! topic rule destination was created but has not been confirmed"
//! (`smithy_query(query="shape",shape="TopicRuleDestinationStatus")`), so a destination
//! reported in it states that its confirmation is awaited — the one sentence this service
//! words that state in — and reports nothing about what became of the confirmation message:
//! a confirmation that cannot be completed is the `ERROR` status ("Confirmation could not be
//! completed, for example if the confirmation timed out"), so an `IN_PROGRESS` destination
//! never reports a delivery failure, which a client or an operator would read as a
//! destination needing re-creation. A destination whose token has come back has nothing left
//! to explain and reports no reason at all, and a fresh challenge puts the awaited reason
//! back.
//!
//! The tables span the class rather than one recorded case:
//!
//! * the reason table varies what the confirmation ENDPOINT does with the challenge — takes
//!   it, takes it with another `2xx`, refuses it, answers a server error, or nothing answers
//!   there at all — which is exactly what the reason must NOT depend on. Each row drives the
//!   challenge itself over an in-process endpoint of its own and awaits it, so the assertion
//!   is made with the dispatch already done rather than racing it;
//! * the trajectory table walks a destination past its confirmation and back into a fresh
//!   challenge, over endpoints that answer the challenge differently.
//!
//! Every reader of the record is asserted together — the create's own answer,
//! `GetTopicRuleDestination` and the `ListTopicRuleDestinations` summary — so no two readers
//! of one destination can disagree about what it says.

use std::sync::{Arc, Mutex, PoisonError};

use aws_smithy_runtime_api::client::http::{
    HttpConnector, HttpConnectorFuture, SharedHttpConnector,
};
use aws_smithy_runtime_api::client::orchestrator::{HttpRequest, HttpResponse};
use aws_smithy_runtime_api::client::result::ConnectorError;
use aws_smithy_runtime_api::http::StatusCode;
use aws_smithy_types::body::SdkBody;
use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::topic_rule_destinations::{
    challenge_destination, InProcessTransport, DESTINATION_DISABLED, DESTINATION_IN_PROGRESS,
};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every call below is signed for.
const REGION: &str = "us-east-1";

/// The sentence this service states for a destination whose confirmation is awaited.
///
/// It is AWS's own text for that state: the recorded `CreateTopicRuleDestination` response of
/// the wire corpus carries it byte for byte for a freshly created HTTP destination, and this
/// suite asserts it is what every reader of an unconfirmed destination reports, whatever the
/// confirmation endpoint did with the challenge.
const AWAITING_CONFIRMATION: &str = "Awaiting confirmation. The confirmation message has not \
                                     been sent to the destination endpoint yet.";

/// Words a reason that blamed the confirmation DELIVERY would carry: a reason for the
/// `ERROR` status ("Confirmation could not be completed") and never for `IN_PROGRESS`, so no
/// reason reported for an unconfirmed destination may carry any of them.
const DELIVERY_FAILURE_WORDS: [&str; 5] = ["could not", "cannot", "failed", "unable", "error"];

/// Whether `reason` blames the confirmation delivery ([`DELIVERY_FAILURE_WORDS`]), compared
/// case-insensitively because what matters is the claim and not its casing.
fn blames_the_delivery(reason: &str) -> bool {
    let lowered = reason.to_ascii_lowercase();
    DELIVERY_FAILURE_WORDS
        .iter()
        .any(|word| lowered.contains(word))
}

// ---------------------------------------------------------------------------
// The confirmation endpoint, and what it answers the challenge with
// ---------------------------------------------------------------------------

/// What an endpoint does with the confirmation message it is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// It takes the message, answering `status` (a `2xx`).
    Takes(u16),
    /// It refuses the message, answering `status` (outside `2xx`).
    Refuses(u16),
    /// Nothing answers there at all, so the request itself does not complete.
    Unreachable,
}

/// One request the endpoint was sent, as the endpoint sees it.
#[derive(Debug, Clone)]
struct Captured {
    uri: String,
    body: Vec<u8>,
}

/// An in-process endpoint that records every request it is sent and answers it the way one
/// [`Answer`] says: the test seam `InProcessTransport::over_in_process_endpoint` documents.
#[derive(Debug, Clone)]
struct Endpoint {
    answer: Answer,
    captured: Arc<Mutex<Vec<Captured>>>,
}

impl Endpoint {
    fn new(answer: Answer) -> Self {
        Self {
            answer,
            captured: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn transport(&self) -> InProcessTransport {
        InProcessTransport::over_in_process_endpoint(SharedHttpConnector::new(self.clone()))
    }

    fn captured(&self) -> Vec<Captured> {
        self.captured
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl HttpConnector for Endpoint {
    fn call(&self, request: HttpRequest) -> HttpConnectorFuture {
        self.captured
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Captured {
                uri: request.uri().to_string(),
                body: request.body().bytes().unwrap_or_default().to_vec(),
            });
        let answered = match self.answer {
            Answer::Takes(status) | Answer::Refuses(status) => {
                let status = StatusCode::try_from(status).expect("a status this endpoint answers");
                Ok(HttpResponse::new(status, SdkBody::empty()))
            }
            Answer::Unreachable => Err(ConnectorError::io(Box::new(std::io::Error::other(
                "nothing answers at this endpoint",
            )))),
        };
        HttpConnectorFuture::new(Box::pin(async move { answered }))
    }
}

// ---------------------------------------------------------------------------
// The emulator
// ---------------------------------------------------------------------------

/// One HTTP answer, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    /// The `topicRuleDestination` member a create or a read reports.
    fn destination(&self) -> &Value {
        &self.body["topicRuleDestination"]
    }

    /// The reported destination's `arn`.
    fn arn(&self) -> String {
        self.destination()["arn"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The reported destination's `status`.
    fn status_value(&self) -> String {
        self.destination()["status"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The reported destination's `statusReason`, or `None` when the member is absent.
    fn status_reason(&self) -> Option<String> {
        self.destination()["statusReason"]
            .as_str()
            .map(str::to_string)
    }

    /// The `statusReason` the listing reports for `arn`, or `None` when the summary carries
    /// none; panics when the listing does not report that destination at all.
    fn listed_reason(&self, case: &str, arn: &str) -> Option<String> {
        let summaries = self.body["destinationSummaries"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: the listing reports no summaries: {:?}", self.body));
        let summary = summaries
            .iter()
            .find(|summary| summary["arn"].as_str() == Some(arn))
            .unwrap_or_else(|| panic!("case {case:?}: {arn} was not listed: {:?}", self.body));
        summary["statusReason"].as_str().map(str::to_string)
    }
}

/// The emulator under test: the IoT control plane on its own engine, which the cases also
/// hand to the challenge they drive themselves.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// One IoT control-plane call (restJson1 over the `iot` signing name).
    async fn iot(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header("host", format!("iot.{REGION}.amazonaws.com"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
                     SignedHeaders=host, Signature=0000"
                ),
            )
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply { status, body }
    }

    /// `CreateTopicRuleDestination` of an HTTP destination for `confirmation_url`.
    async fn create_http_destination(&self, confirmation_url: &str) -> Reply {
        self.iot(
            "POST",
            "/destinations",
            Some(&json!({
                "destinationConfiguration": {
                    "httpUrlConfiguration": { "confirmationUrl": confirmation_url },
                },
            })),
        )
        .await
    }

    /// `GetTopicRuleDestination`: `GET /destinations/{arn+}`.
    async fn get_destination(&self, arn: &str) -> Reply {
        self.iot("GET", &format!("/destinations/{arn}"), None).await
    }

    /// `ListTopicRuleDestinations`: `GET /destinations`.
    async fn list_destinations(&self) -> Reply {
        self.iot("GET", "/destinations", None).await
    }

    /// `ConfirmTopicRuleDestination`: `GET /confirmdestination/{confirmationToken+}`.
    async fn confirm_destination(&self, token: &str) -> Reply {
        self.iot("GET", &format!("/confirmdestination/{token}"), None)
            .await
    }

    /// `UpdateTopicRuleDestination`: `PATCH /destinations`.
    async fn update_destination(&self, arn: &str, status: &str) -> Reply {
        self.iot(
            "PATCH",
            "/destinations",
            Some(&json!({ "arn": arn, "status": status })),
        )
        .await
    }

    /// Send the destination's outstanding challenge to `endpoint` and WAIT for it, so the
    /// dispatch the create leaves owed has already happened when the case reads the record.
    ///
    /// The challenge is the one the create asked for: this drives the service's own dispatch
    /// ([`challenge_destination`]) over the endpoint a row configured, rather than racing the
    /// task the create spawned.
    async fn challenge(&self, case: &str, arn: &str, endpoint: &Endpoint) -> Vec<Captured> {
        challenge_destination(
            &self.engine,
            &endpoint.transport(),
            "https://emulator.invalid",
            arn,
        )
        .await;
        let captured = endpoint.captured();
        assert_eq!(
            captured.len(),
            1,
            "case {case:?}: expected exactly one challenge request to reach the endpoint, got \
             {captured:?}"
        );
        captured
    }
}

/// The `confirmationToken` the challenge document carries, which
/// `ConfirmTopicRuleDestination` accepts.
fn token_of(case: &str, captured: &Captured) -> String {
    let document: Value = serde_json::from_slice(&captured.body).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the challenge document must be JSON, got {error} for {:?}",
            String::from_utf8_lossy(&captured.body)
        )
    });
    document["confirmationToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the challenge names no token: {document}"))
        .to_string()
}

/// Assert `reason` is what an unconfirmed destination explains itself with: the awaited
/// sentence, and nothing that blames the delivery of the challenge.
fn assert_awaits_confirmation(case: &str, reported_by: &str, reason: Option<&str>) {
    assert_eq!(
        reason,
        Some(AWAITING_CONFIRMATION),
        "case {case:?}: expected {reported_by} to state that the confirmation is awaited, got \
         {reason:?}"
    );
    let reported = reason.unwrap_or_default();
    assert!(
        !blames_the_delivery(reported),
        "case {case:?}: expected {reported_by} to blame no delivery of the challenge while the \
         destination is {DESTINATION_IN_PROGRESS}, got {reported:?}"
    );
}

// ---------------------------------------------------------------------------
// What an unconfirmed destination explains, whatever its endpoint answered
// ---------------------------------------------------------------------------

/// RULE: a destination that is `IN_PROGRESS` states that its confirmation is awaited and
/// reports nothing about what became of the confirmation message — the same reason from the
/// create's own answer, through `GetTopicRuleDestination`, to the listing's summary, whether
/// the endpoint took the challenge, refused it, or was not there at all.
#[tokio::test]
async fn an_unconfirmed_destination_explains_only_that_its_confirmation_is_awaited() {
    // (case, the endpoint's answer to the challenge, the confirmation URL)
    let rows: [(&str, Answer, &str); 5] = [
        (
            "an endpoint that takes the message",
            Answer::Takes(200),
            "https://example.test/reason/took-it",
        ),
        (
            "an endpoint that takes it with another 2xx",
            Answer::Takes(204),
            "https://example.test/reason/took-it-204",
        ),
        (
            "an endpoint that refuses the message",
            Answer::Refuses(403),
            "https://example.test/reason/refused",
        ),
        (
            "an endpoint that answers a server error",
            Answer::Refuses(500),
            "https://example.test/reason/server-error",
        ),
        (
            "an endpoint nothing answers at",
            Answer::Unreachable,
            "https://example.test/reason/unreachable",
        ),
    ];
    let emulator = Emulator::new();

    for (case, answer, url) in rows {
        let created = emulator.create_http_destination(url).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateTopicRuleDestination answered {} {:?}",
            created.status, created.body
        );
        let arn = created.arn();
        assert_eq!(
            created.status_value(),
            DESTINATION_IN_PROGRESS,
            "case {case:?}: a created destination is {DESTINATION_IN_PROGRESS}, got {:?}",
            created.destination()
        );
        assert_awaits_confirmation(case, "the create", created.status_reason().as_deref());

        // The challenge goes out to the row's endpoint and is waited for, so the record is
        // read with the dispatch already done.
        let endpoint = Endpoint::new(answer);
        let captured = emulator.challenge(case, &arn, &endpoint).await;
        assert!(
            captured[0].uri.starts_with(url),
            "case {case:?}: expected the challenge to be sent to {url}, got {:?}",
            captured[0].uri
        );

        let read = emulator.get_destination(&arn).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: GetTopicRuleDestination answered {} {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.status_value(),
            DESTINATION_IN_PROGRESS,
            "case {case:?}: an unconfirmed destination stays {DESTINATION_IN_PROGRESS}, got {:?}",
            read.destination()
        );
        assert_awaits_confirmation(case, "the read", read.status_reason().as_deref());

        // The listing projects the same record, so it says the same thing about it.
        let listed = emulator.list_destinations().await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: ListTopicRuleDestinations answered {} {:?}",
            listed.status, listed.body
        );
        assert_awaits_confirmation(
            case,
            "the listing",
            listed.listed_reason(case, &arn).as_deref(),
        );
    }
}

// ---------------------------------------------------------------------------
// What the rest of the trajectory explains
// ---------------------------------------------------------------------------

/// RULE: a destination whose token has come back has nothing left to explain, so it reports
/// NO reason; a fresh challenge puts it back in the awaited state and the awaited reason with
/// it.
///
/// The rows differ along what the endpoint answered the first challenge with, which the
/// confirmation does not depend on: the token comes back through
/// `ConfirmTopicRuleDestination` and not from the endpoint's answer.
#[tokio::test]
async fn a_confirmed_destination_explains_nothing_and_a_fresh_challenge_awaits_again() {
    // (case, the endpoint's answer to the first challenge, the confirmation URL)
    let rows: [(&str, Answer, &str); 3] = [
        (
            "an endpoint that took the challenge",
            Answer::Takes(200),
            "https://example.test/trajectory/took-it",
        ),
        (
            "an endpoint that refused it",
            Answer::Refuses(404),
            "https://example.test/trajectory/refused",
        ),
        (
            "an endpoint nothing answered at",
            Answer::Unreachable,
            "https://example.test/trajectory/unreachable",
        ),
    ];
    let emulator = Emulator::new();

    for (case, answer, url) in rows {
        let created = emulator.create_http_destination(url).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateTopicRuleDestination answered {} {:?}",
            created.status, created.body
        );
        let arn = created.arn();
        let endpoint = Endpoint::new(answer);
        let captured = emulator.challenge(case, &arn, &endpoint).await;
        let token = token_of(case, &captured[0]);

        let confirmed = emulator.confirm_destination(&token).await;
        assert_eq!(
            confirmed.status, 200,
            "case {case:?}: ConfirmTopicRuleDestination answered {} {:?}",
            confirmed.status, confirmed.body
        );
        let after_confirmation = emulator.get_destination(&arn).await;
        assert_eq!(
            after_confirmation.status_reason(),
            None,
            "case {case:?}: a confirmed destination explains nothing, got {:?}",
            after_confirmation.destination()
        );
        let resting = after_confirmation.status_value();
        assert!(
            resting == DESTINATION_IN_PROGRESS || resting == DESTINATION_DISABLED,
            "case {case:?}: a confirmed destination holds {DESTINATION_IN_PROGRESS} until the \
             move the clock owes it is due and {DESTINATION_DISABLED} after, got {resting:?}"
        );

        // A requested fresh challenge puts it back where the create left it.
        let challenged = emulator
            .update_destination(&arn, DESTINATION_IN_PROGRESS)
            .await;
        assert_eq!(
            challenged.status, 200,
            "case {case:?}: UpdateTopicRuleDestination({DESTINATION_IN_PROGRESS}) answered {} \
             {:?}",
            challenged.status, challenged.body
        );
        let rechallenged = emulator.get_destination(&arn).await;
        assert_eq!(
            rechallenged.status_value(),
            DESTINATION_IN_PROGRESS,
            "case {case:?}: a re-challenged destination is {DESTINATION_IN_PROGRESS}, got {:?}",
            rechallenged.destination()
        );
        assert_awaits_confirmation(
            case,
            "the re-challenged read",
            rechallenged.status_reason().as_deref(),
        );

        // Its fresh challenge carries a token of its own, and the record says no more about
        // that one either.
        let fresh = Endpoint::new(answer);
        let fresh_captured = emulator.challenge(case, &arn, &fresh).await;
        let fresh_token = token_of(case, &fresh_captured[0]);
        assert_ne!(
            fresh_token, token,
            "case {case:?}: a fresh challenge must carry a token of its own"
        );
        let read = emulator.get_destination(&arn).await;
        assert_awaits_confirmation(case, "the read", read.status_reason().as_deref());
    }
}

/// RULE: reading a destination changes nothing a later caller sees — the reason, the status
/// and the instants a second read reports are the first read's, so the reason is a property
/// of the record and not of the read.
#[tokio::test]
async fn reading_a_destination_leaves_its_reason_where_it_was() {
    let case = "an unchanged destination read twice";
    let emulator = Emulator::new();
    let created = emulator
        .create_http_destination("https://example.test/reason/read-twice")
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateTopicRuleDestination answered {} {:?}",
        created.status, created.body
    );
    let arn = created.arn();
    let endpoint = Endpoint::new(Answer::Unreachable);
    emulator.challenge(case, &arn, &endpoint).await;

    let first = emulator.get_destination(&arn).await;
    let second = emulator.get_destination(&arn).await;
    assert_eq!(
        first.destination(),
        second.destination(),
        "case {case:?}: expected a read to change nothing, got {:?} then {:?}",
        first.destination(),
        second.destination()
    );
    assert_awaits_confirmation(case, "the second read", second.status_reason().as_deref());
}
