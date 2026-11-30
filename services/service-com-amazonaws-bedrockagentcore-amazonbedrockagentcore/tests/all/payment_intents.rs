// SPDX-License-Identifier: CC0-1.0

//! The PAYMENTS plane's traditional-commerce family: `CreatePaymentIntent`,
//! `CreateBuyerApprovalUrl`, `InitiatePaymentIntent`, `AuthorizePaymentIntent`,
//! `CapturePaymentIntent`, `CancelPaymentIntent` and `GetPaymentIntent`.
//!
//! RULE: a payment intent is state this service holds under the payment manager that owns it
//! — the create mints its `paymentIntentId`, opens it at version 1 with the buyer's approval
//! still to be collected and persists the connector, the checkout and the capture timing the
//! request named; each later call of the family moves it one documented step of
//! `PaymentIntentStatus` and records what that step produced (the approval URL, the partner
//! references, the hold, each capture); every read reports that record, captures included;
//! and a call the stored status does not admit is refused as a conflict rather than carried
//! out. A request naming a manager the account does not hold is denied before anything is
//! read or written, and one naming an intent the manager holds none of is not found.
//!
//! The rows of each table differ along what that rule generalises over: which capture
//! strategy an intent was opened with, how its checkout states its total, which operation of
//! the family makes the call, which status the intent is in when it arrives, how much of the
//! hold a capture settles, whether a `clientToken` is a replay, and whether the intent the
//! call addresses exists under that manager at all.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as agentcorecontrol;

/// The role a payment manager runs under, in the form `RoleArn` publishes as its pattern
/// (source: smithy_query query="operation" operation="CreatePaymentManager" on the control
/// plane's model).
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/AgentCorePayments";

/// A connector of the modelled form (`PaymentConnectorId` is
/// `^([0-9a-z_][-]?){1,100}-[0-9a-z]{10}$`, length 12..211).
const CONNECTOR_ID: &str = "stripe-0123456789";

/// A manager of the modelled form that no create ever made, in another partition and region
/// so the case does not depend on where the held ones live.
const GHOST_MANAGER_ARN: &str =
    "arn:aws-us-gov:bedrock-agentcore:us-gov-west-1:000000000000:payment-manager/ghost-9z8y7x6w5v";

/// A `paymentIntentId` of the modelled form that addresses no intent here (`PaymentIntentId`
/// is `^payment-intent-[0-9a-zA-Z-]{15}$`, length exactly 30).
const GHOST_INTENT_ID: &str = "payment-intent-0000000000ghost";

/// The header each optional `@httpHeader` member of the plane is carried in.
const USER_ID_HEADER: &str = "X-Amzn-Bedrock-AgentCore-Payments-User-Id";
const AGENT_NAME_HEADER: &str = "X-Amzn-Bedrock-AgentCore-Payments-Agent-Name";

/// A `clientToken` of the modelled length (33..256) and pattern.
const CLIENT_TOKEN: &str = "paymentintenttoken000000000000001";
/// A second `clientToken`, so a case can tell a replay from a fresh call.
const OTHER_CLIENT_TOKEN: &str = "paymentintenttoken000000000000002";

/// The origin permitted to embed the buyer approval widget.
const PARENT_ORIGIN: &str = "https://checkout.example.test";

/// Further into the past than any span this plane owes a change at, so a case reaches the far
/// side of one without waiting for it.
const PAST_ANY_OWED_SPAN: Duration = Duration::from_secs(60);

/// The emulator, with request authentication off so a test signs nothing, plus the manager
/// most cases work under and a second one so a case can show an intent belongs to ONE of
/// them.
///
/// The AgentCore CONTROL plane is mounted beside this service because it OWNS payment
/// managers: a case that needs one creates a real manager through `CreatePaymentManager`
/// rather than naming an ARN nothing holds.
struct Fixture {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
    manager: String,
    other_manager: String,
}

async fn emulator() -> Fixture {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(agentcorecontrol::EmulatedService::new(Arc::clone(&engine)));
    let manager = create_payment_manager(&router, "payments").await;
    let other_manager = create_payment_manager(&router, "otherpayments").await;
    Fixture {
        router,
        engine,
        manager,
        other_manager,
    }
}

/// Create one payment manager through the control plane and return the `paymentManagerArn` it
/// minted. `CreatePaymentManager` is `POST /payments/managers`, answering 202 (source:
/// smithy_query query="operation" operation="CreatePaymentManager" on the control plane's
/// model).
async fn create_payment_manager(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = send(
        router,
        "/payments/managers",
        json!({"name": name, "authorizerType": "AWS_IAM", "roleArn": ROLE_ARN}),
        None,
    )
    .await;
    assert_eq!(
        status, 202,
        "the fixture payment manager must be created, got {status} with {created:?}"
    );
    created["paymentManagerArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreatePaymentManager reported no ARN: {created:?}"))
        .to_string()
}

/// Send one request of the payments plane, with the optional user and agent headers when a
/// case carries them.
async fn send(
    router: &MultiServiceRouter,
    path: &str,
    body: Value,
    user_id: Option<&str>,
) -> (u16, Value) {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://bedrock-agentcore.us-east-1.amazonaws.com{path}"
        ))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/bedrock-agentcore/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .header("content-type", "application/json")
        .header(AGENT_NAME_HEADER, "checkout-agent");
    if let Some(user_id) = user_id {
        request = request.header(USER_ID_HEADER, user_id);
    }
    let request = request
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// A checkout whose line items, shipping and tax total its `totalAmount` exactly: two items
/// at 10.00 plus 5.00 shipping and 1.50 tax, less a 1.50 discount.
fn balanced_checkout() -> Value {
    json!({
        "lineItems": [
            {"sku": "sku-1", "quantity": 2, "amount": {"value": "10.00", "currency": "USD"}},
        ],
        "totalAmount": {"value": "25.00", "currency": "USD"},
        "amountBreakdown": {
            "shipping": {"value": "5.00", "currency": "USD"},
            "tax": {"value": "1.50", "currency": "USD"},
            "discount": {"value": "1.50", "currency": "USD"},
        },
        "merchant": {"name": "Example Store", "website": "https://store.example.test"},
        "returnUrl": "https://store.example.test/thanks",
    })
}

/// `CreatePaymentIntent`: `POST /payments/createPaymentIntent`.
async fn create_intent(
    router: &MultiServiceRouter,
    manager: &str,
    checkout: Value,
    capture_strategy: &str,
    client_token: Option<&str>,
) -> (u16, Value) {
    let mut body = json!({
        "paymentManagerArn": manager,
        "paymentConnectorId": CONNECTOR_ID,
        "checkoutDetails": checkout,
        "captureStrategy": capture_strategy,
    });
    if let Some(token) = client_token {
        body["clientToken"] = json!(token);
    }
    send(router, "/payments/createPaymentIntent", body, Some("buyer-1")).await
}

/// One call of the family that addresses an intent by id, by its route.
async fn call_on_intent(
    router: &MultiServiceRouter,
    route: &str,
    manager: &str,
    intent_id: &str,
    extra: Value,
) -> (u16, Value) {
    let mut body = json!({"paymentManagerArn": manager, "paymentIntentId": intent_id});
    if let Value::Object(members) = extra {
        for (name, value) in members {
            body[name] = value;
        }
    }
    send(router, route, body, Some("buyer-1")).await
}

/// Move everything the clock owes a stored intent `by` further into the past, so a case can
/// reach the far side of a span this plane owes a change at without waiting for it. This is
/// the test reaching into the store the handlers share, not an emulator behaviour.
fn age_intent(engine: &engine::InMemoryEngine, intent_id: &str, by: Duration) {
    let state = agentcore::state::service_state(engine).expect("the service state");
    let mut store = state.lock();
    let intent = store
        .payment_intents
        .get_mut(intent_id)
        .expect("the payment intent that was just created");
    intent.created_at -= by;
    intent.updated_at -= by;
    if let Some(approval) = intent.buyer_approval.as_mut() {
        approval.issued_at -= by;
        approval.confirmed_due_at -= by;
    }
    if let Some(due) = intent.save_due_at.as_mut() {
        *due -= by;
    }
    for capture in &mut intent.captures {
        capture.created_at -= by;
        capture.updated_at -= by;
    }
}

/// How many payment intents this emulator holds — the check that a refused or replayed create
/// wrote nothing new.
fn intent_count(engine: &engine::InMemoryEngine) -> usize {
    let state = agentcore::state::service_state(engine).expect("the service state");
    let store = state.lock();
    store.payment_intents.len()
}

/// Whether a reported value is an RFC 3339 date-time STRING, which is what a member targeting
/// `DateTimestamp` (`@timestampFormat("date-time")`) is on this service's restJson1 wire —
/// never an epoch number.
fn is_date_time(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| ::aws_smithy_types::DateTime::from_str(text, ::aws_smithy_types::date_time::Format::DateTime).is_ok())
}

/// Create an intent, collect the buyer's approval of its version and initiate it, which is
/// the documented route every charge of an intent goes through. Returns the `paymentIntentId`.
async fn intent_ready_to_authorize(
    fixture: &Fixture,
    checkout: Value,
    capture_strategy: &str,
) -> String {
    let (status, created) =
        create_intent(&fixture.router, &fixture.manager, checkout, capture_strategy, None).await;
    assert_eq!(
        status, 201,
        "the fixture intent must be created, got {status} with {created:?}"
    );
    let intent_id = created["paymentIntent"]["paymentIntentId"]
        .as_str()
        .expect("the created intent carries an id")
        .to_string();

    let (status, _) = call_on_intent(
        &fixture.router,
        "/payments/createBuyerApprovalUrl",
        &fixture.manager,
        &intent_id,
        json!({"parentOrigin": PARENT_ORIGIN}),
    )
    .await;
    assert_eq!(status, 201, "the fixture approval URL must be issued");
    // The buyer approves on a surface outside this API, so the confirmation is owed by the
    // clock: the fixture reaches the far side of that span instead of waiting for it.
    age_intent(&fixture.engine, &intent_id, PAST_ANY_OWED_SPAN);

    let (status, initiated) = call_on_intent(
        &fixture.router,
        "/payments/initiatePaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;
    assert_eq!(
        status, 200,
        "the fixture intent must be initiated, got {status} with {initiated:?}"
    );
    intent_id
}

/// Each capture strategy's documented route through the status ladder, end to end, computed
/// from what the store holds: the rows differ in the strategy the intent was opened with, so
/// each one exercises a different branch of the authorization and capture steps.
#[tokio::test]
async fn each_capture_strategy_runs_its_documented_route_through_the_status_ladder() {
    // INSTANT captures at authorization, FUTURE holds for a later capture, and SETUP saves a
    // method the capture then charges off-session against the UPTO ceiling (source:
    // smithy_query query="shape" shape="CaptureStrategy").
    let fixture = emulator().await;

    // INSTANT: the authorization captures the funds, so the intent is CAPTURED with the
    // capture that call created.
    let instant = intent_ready_to_authorize(&fixture, balanced_checkout(), "INSTANT").await;
    let (status, authorized) = call_on_intent(
        &fixture.router,
        "/payments/authorizePaymentIntent",
        &fixture.manager,
        &instant,
        json!({}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"INSTANT authorize\": expected 200, got {status} with {authorized:?}"
    );
    assert_eq!(
        authorized["paymentIntent"]["status"], "CAPTURED",
        "case \"INSTANT authorize\": expected the intent CAPTURED, got {authorized:?}"
    );
    assert_eq!(
        authorized["paymentIntent"]["capturedAmount"]["value"], "25.00",
        "case \"INSTANT authorize\": expected the checkout total captured, got {authorized:?}"
    );
    assert_eq!(
        authorized["capture"]["status"], "CAPTURED",
        "case \"INSTANT authorize\": expected the capture it created, got {authorized:?}"
    );
    assert!(
        authorized["paymentIntent"]["partnerAuthorizationReference"].is_string(),
        "case \"INSTANT authorize\": expected the provider authorization reference, got \
         {authorized:?}"
    );

    // FUTURE: the authorization only holds the funds, and two partial captures settle them.
    let future = intent_ready_to_authorize(&fixture, balanced_checkout(), "FUTURE").await;
    let (status, held) = call_on_intent(
        &fixture.router,
        "/payments/authorizePaymentIntent",
        &fixture.manager,
        &future,
        json!({}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"FUTURE authorize\": expected 200, got {status} with {held:?}"
    );
    assert_eq!(
        held["paymentIntent"]["status"], "AUTHORIZED",
        "case \"FUTURE authorize\": expected the intent AUTHORIZED, got {held:?}"
    );
    assert!(
        held["capture"].is_null(),
        "case \"FUTURE authorize\": a hold creates no capture, got {held:?}"
    );
    assert_eq!(
        held["paymentIntent"]["authorizedAmount"]["value"], "25.00",
        "case \"FUTURE authorize\": expected the checkout total held, got {held:?}"
    );

    let (status, part) = call_on_intent(
        &fixture.router,
        "/payments/capturePaymentIntent",
        &fixture.manager,
        &future,
        json!({"captureAmount": {"value": "10.00", "currency": "USD"}, "clientToken": CLIENT_TOKEN}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"FUTURE partial capture\": expected 200, got {status} with {part:?}"
    );
    assert_eq!(
        part["paymentIntent"]["status"], "PARTIALLY_CAPTURED",
        "case \"FUTURE partial capture\": expected PARTIALLY_CAPTURED, got {part:?}"
    );
    assert_eq!(
        part["paymentIntent"]["capturedAmount"]["value"], "10.00",
        "case \"FUTURE partial capture\": expected the roll-up of one capture, got {part:?}"
    );

    let (status, rest) = call_on_intent(
        &fixture.router,
        "/payments/capturePaymentIntent",
        &fixture.manager,
        &future,
        json!({"clientToken": OTHER_CLIENT_TOKEN}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"FUTURE final capture\": expected 200, got {status} with {rest:?}"
    );
    assert_eq!(
        rest["capture"]["captureAmount"]["value"], "15.00",
        "case \"FUTURE final capture\": a capture naming no amount settles what is left, got \
         {rest:?}"
    );
    assert_eq!(
        rest["paymentIntent"]["status"], "CAPTURED",
        "case \"FUTURE final capture\": expected CAPTURED once nothing is left, got {rest:?}"
    );
    assert_eq!(
        rest["paymentIntent"]["capturedAmount"]["value"], "25.00",
        "case \"FUTURE final capture\": expected the cumulative roll-up, got {rest:?}"
    );
    assert_eq!(
        rest["paymentIntent"]["captures"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default(),
        2,
        "case \"FUTURE final capture\": expected both captures on the intent, got {rest:?}"
    );

    // SETUP: initiating opens the hosted save, which the clock owes, and the capture then
    // charges the saved method against the UPTO ceiling.
    let mut ceiling = balanced_checkout();
    ceiling["amountMode"] = json!("UPTO");
    let setup = intent_ready_to_authorize(&fixture, ceiling, "SETUP").await;
    let (status, pending) = call_on_intent(
        &fixture.router,
        "/payments/getPaymentIntent",
        &fixture.manager,
        &setup,
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "case \"SETUP initiated\": expected 200");
    assert_eq!(
        pending["paymentIntent"]["status"], "SAVE_PENDING",
        "case \"SETUP initiated\": expected SAVE_PENDING while the buyer saves a method, got \
         {pending:?}"
    );

    age_intent(&fixture.engine, &setup, PAST_ANY_OWED_SPAN);
    let (status, saved) = call_on_intent(
        &fixture.router,
        "/payments/capturePaymentIntent",
        &fixture.manager,
        &setup,
        json!({"captureAmount": {"value": "4.00", "currency": "USD"}}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"SETUP off-session charge\": expected 200, got {status} with {saved:?}"
    );
    assert_eq!(
        saved["paymentIntent"]["status"], "PARTIALLY_CAPTURED",
        "case \"SETUP off-session charge\": expected PARTIALLY_CAPTURED under the ceiling, got \
         {saved:?}"
    );
    assert_eq!(
        saved["paymentIntent"]["capturedAmount"]["value"], "4.00",
        "case \"SETUP off-session charge\": expected the charge rolled up, got {saved:?}"
    );
}

/// A read reports the record the writes left, every member of it, and the timestamps are the
/// date-time STRINGS the model's `DateTimestamp` puts on this service's wire.
#[tokio::test]
async fn a_read_reports_the_record_the_writes_left_with_date_time_timestamps() {
    let fixture = emulator().await;
    let intent_id = intent_ready_to_authorize(&fixture, balanced_checkout(), "INSTANT").await;
    let (_, authorized) = call_on_intent(
        &fixture.router,
        "/payments/authorizePaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;

    let (status, read) = call_on_intent(
        &fixture.router,
        "/payments/getPaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "case \"read back\": expected 200, got {read:?}");
    assert_eq!(
        read["paymentIntent"], authorized["paymentIntent"],
        "case \"read back\": the read must report what the write left, got {read:?}"
    );
    let intent = &read["paymentIntent"];
    assert_eq!(
        intent["version"], 1,
        "case \"read back\": expected the version the create opened, got {intent:?}"
    );
    assert_eq!(
        intent["buyerApprovalStatus"], "BUYER_APPROVAL_CONFIRMED",
        "case \"read back\": expected the approval the clock made due, got {intent:?}"
    );
    assert_eq!(
        intent["paymentConnectorId"], CONNECTOR_ID,
        "case \"read back\": expected the connector the create named, got {intent:?}"
    );
    assert_eq!(
        intent["checkoutDetails"]["totalAmount"]["value"], "25.00",
        "case \"read back\": expected the checkout the create stated, got {intent:?}"
    );
    assert_eq!(
        intent["captureStrategy"], "INSTANT",
        "case \"read back\": expected the strategy the create named, got {intent:?}"
    );
    assert!(
        intent["partnerIntentReference"].is_string(),
        "case \"read back\": expected the partner session reference, got {intent:?}"
    );

    for member in ["createdAt", "updatedAt"] {
        assert!(
            is_date_time(&intent[member]),
            "case \"read back\": expected {member} as a date-time string, got {:?}",
            intent[member]
        );
    }
    let capture = &intent["captures"][0];
    for member in ["createdAt", "updatedAt"] {
        assert!(
            is_date_time(&capture[member]),
            "case \"capture {member}\": expected a date-time string, got {:?}",
            capture[member]
        );
    }
}

/// The buyer approval URL leads back to THIS emulator, at the address of the intent version
/// it approves, and the deadline it reports is when that signature stops verifying.
#[tokio::test]
async fn the_buyer_approval_url_is_signed_against_this_emulator_for_the_version_it_approves() {
    let fixture = emulator().await;
    let (_, created) = create_intent(
        &fixture.router,
        &fixture.manager,
        balanced_checkout(),
        "FUTURE",
        None,
    )
    .await;
    let intent_id = created["paymentIntent"]["paymentIntentId"]
        .as_str()
        .expect("the created intent carries an id")
        .to_string();

    let (status, issued) = call_on_intent(
        &fixture.router,
        "/payments/createBuyerApprovalUrl",
        &fixture.manager,
        &intent_id,
        json!({"parentOrigin": PARENT_ORIGIN, "clientToken": CLIENT_TOKEN}),
    )
    .await;
    assert_eq!(status, 201, "expected 201, got {status} with {issued:?}");
    assert_eq!(
        issued["paymentIntentId"], intent_id.as_str(),
        "the URL must name the intent it approves, got {issued:?}"
    );
    assert_eq!(
        issued["paymentIntentVersion"], 1,
        "the URL must name the version it approves, got {issued:?}"
    );
    let url = issued["buyerApprovalUrl"].as_str().unwrap_or_default();
    assert!(
        url.starts_with("https://"),
        "expected an https URL on this emulator, got {url:?}"
    );
    assert!(
        url.contains(&format!("/payments/buyer-approval/{intent_id}/1")),
        "expected the URL to address the intent version it approves, got {url:?}"
    );
    assert!(
        url.contains("X-Amz-Signature=") && url.contains("X-Amz-Credential="),
        "expected a SigV4 query-signed URL, got {url:?}"
    );
    assert!(
        url.contains("parentOrigin="),
        "expected the embedding origin carried on the URL, got {url:?}"
    );
    assert!(
        is_date_time(&issued["expiresAt"]),
        "expected expiresAt as a date-time string, got {:?}",
        issued["expiresAt"]
    );

    // Issuing the URL puts the approval in progress; a replay of the issuing token answers
    // with the URL it already created rather than a second one.
    let (status, replayed) = call_on_intent(
        &fixture.router,
        "/payments/createBuyerApprovalUrl",
        &fixture.manager,
        &intent_id,
        json!({"parentOrigin": PARENT_ORIGIN, "clientToken": CLIENT_TOKEN}),
    )
    .await;
    assert_eq!(status, 201, "expected the replay to succeed, got {replayed:?}");
    assert_eq!(
        replayed["buyerApprovalUrl"], issued["buyerApprovalUrl"],
        "a replayed clientToken must answer with the URL it created, got {replayed:?}"
    );

    let (_, in_progress) = call_on_intent(
        &fixture.router,
        "/payments/getPaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;
    assert_eq!(
        in_progress["paymentIntent"]["buyerApprovalStatus"], "BUYER_APPROVAL_IN_PROGRESS",
        "expected the approval in progress while the URL is unredeemed, got {in_progress:?}"
    );
}

/// A checkout's parts have to add up before an intent is opened for it: the sum of the line
/// items plus shipping and tax, less the discount, equals `totalAmount`, or does not exceed it
/// when the total is an UPTO ceiling, and every amount is in the total's currency and zero or
/// more (source: smithy_query query="doc" shape="PaymentIntentCheckoutDetails"
/// member="lineItems").
#[tokio::test]
async fn a_checkout_is_accepted_only_when_its_parts_total_what_it_states() {
    let fixture = emulator().await;

    let mut over_ceiling = balanced_checkout();
    over_ceiling["amountMode"] = json!("UPTO");
    over_ceiling["totalAmount"] = json!({"value": "20.00", "currency": "USD"});

    let mut under_ceiling = balanced_checkout();
    under_ceiling["amountMode"] = json!("UPTO");
    under_ceiling["totalAmount"] = json!({"value": "40.00", "currency": "USD"});

    let mut unbalanced = balanced_checkout();
    unbalanced["totalAmount"] = json!({"value": "25.01", "currency": "USD"});

    let mut mixed_currency = balanced_checkout();
    mixed_currency["amountBreakdown"]["tax"] = json!({"value": "1.50", "currency": "EUR"});

    let mut negative_discount = balanced_checkout();
    negative_discount["amountBreakdown"]["discount"] =
        json!({"value": "-1.50", "currency": "USD"});
    negative_discount["totalAmount"] = json!({"value": "28.00", "currency": "USD"});

    let mut no_items = balanced_checkout();
    no_items.as_object_mut().expect("an object").remove("lineItems");

    let mut whole_numbers = balanced_checkout();
    whole_numbers["lineItems"] =
        json!([{"sku": "sku-1", "quantity": 3, "amount": {"value": "7", "currency": "USD"}}]);
    whole_numbers["totalAmount"] = json!({"value": "26.00", "currency": "USD"});

    // (case, checkout, expected status)
    let cases: Vec<(&str, Value, u16)> = vec![
        ("items and breakdown total the amount", balanced_checkout(), 201),
        ("no line items states the total once", no_items, 201),
        ("scales differ but the values agree", whole_numbers, 201),
        ("UPTO ceiling not exceeded", under_ceiling, 201),
        ("items total more than the amount", unbalanced, 400),
        ("items exceed the UPTO ceiling", over_ceiling, 400),
        ("an amount in another currency", mixed_currency, 400),
        ("a negative discount", negative_discount, 400),
    ];

    for (case, checkout, expected) in cases {
        let held_before = intent_count(&fixture.engine);
        let (status, answered) = create_intent(
            &fixture.router,
            &fixture.manager,
            checkout,
            "FUTURE",
            None,
        )
        .await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected HTTP {expected}, got {status} with {answered:?}"
        );
        if expected == 400 {
            let message = answered["message"].as_str().unwrap_or_default();
            assert!(
                message.contains("checkoutDetails"),
                "case {case:?}: the refusal must name the member at fault, got {message:?}"
            );
            assert_eq!(
                intent_count(&fixture.engine), held_before,
                "case {case:?}: a refused create must open no intent"
            );
        } else {
            assert_eq!(
                answered["paymentIntent"]["status"], "CREATED",
                "case {case:?}: an opened intent starts CREATED, got {answered:?}"
            );
            assert_eq!(
                answered["paymentIntent"]["buyerApprovalStatus"], "BUYER_APPROVAL_REQUIRED",
                "case {case:?}: an opened intent still needs its buyer's approval, got \
                 {answered:?}"
            );
        }
    }
}

/// A call the intent's stored state does not admit is refused as a conflict, and changes
/// nothing: the row names the call and the state the intent is in when it arrives.
#[tokio::test]
async fn a_call_the_intents_state_does_not_admit_is_a_conflict() {
    let fixture = emulator().await;

    // An intent nobody has approved yet: initiating it is refused on the approval, and the
    // calls past initiation are refused on the status.
    let (_, created) = create_intent(
        &fixture.router,
        &fixture.manager,
        balanced_checkout(),
        "FUTURE",
        None,
    )
    .await;
    let fresh = created["paymentIntent"]["paymentIntentId"]
        .as_str()
        .expect("an id")
        .to_string();

    // (case, route, extra members)
    let on_a_fresh_intent: Vec<(&str, &str, Value)> = vec![
        ("initiate before any approval", "/payments/initiatePaymentIntent", json!({})),
        ("authorize before initiating", "/payments/authorizePaymentIntent", json!({})),
        ("capture before authorizing", "/payments/capturePaymentIntent", json!({})),
    ];
    for (case, route, extra) in on_a_fresh_intent {
        let (status, answered) =
            call_on_intent(&fixture.router, route, &fixture.manager, &fresh, extra).await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected HTTP 409, got {status} with {answered:?}"
        );
        let message = answered["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("payment intent"),
            "case {case:?}: the refusal must state the rule, got {message:?}"
        );
    }

    // The approval is in progress until the clock makes it due, so an initiation that runs
    // first is still refused — and the intent is left where it was.
    let (status, _) = call_on_intent(
        &fixture.router,
        "/payments/createBuyerApprovalUrl",
        &fixture.manager,
        &fresh,
        json!({"parentOrigin": PARENT_ORIGIN}),
    )
    .await;
    assert_eq!(status, 201, "the approval URL must be issued");
    let (status, answered) = call_on_intent(
        &fixture.router,
        "/payments/initiatePaymentIntent",
        &fixture.manager,
        &fresh,
        json!({}),
    )
    .await;
    assert_eq!(
        status, 409,
        "case \"initiate while the approval is in progress\": expected HTTP 409, got {status} \
         with {answered:?}"
    );
    assert!(
        answered["message"]
            .as_str()
            .unwrap_or_default()
            .contains("BUYER_APPROVAL_IN_PROGRESS"),
        "case \"initiate while the approval is in progress\": the refusal must state the \
         approval status, got {answered:?}"
    );
    let (_, unchanged) = call_on_intent(
        &fixture.router,
        "/payments/getPaymentIntent",
        &fixture.manager,
        &fresh,
        json!({}),
    )
    .await;
    assert_eq!(
        unchanged["paymentIntent"]["status"], "CREATED",
        "a refused initiation must leave the intent where it was, got {unchanged:?}"
    );
    assert!(
        unchanged["paymentIntent"]["partnerIntentReference"].is_null(),
        "a refused initiation must open no partner session, got {unchanged:?}"
    );

    // A captured intent is terminal: it can be neither cancelled nor captured again, and a
    // second authorization reports the first one rather than taking a new hold.
    let captured = intent_ready_to_authorize(&fixture, balanced_checkout(), "INSTANT").await;
    let (_, first) = call_on_intent(
        &fixture.router,
        "/payments/authorizePaymentIntent",
        &fixture.manager,
        &captured,
        json!({}),
    )
    .await;
    let (status, again) = call_on_intent(
        &fixture.router,
        "/payments/authorizePaymentIntent",
        &fixture.manager,
        &captured,
        json!({}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"authorize twice\": the call is idempotent, got {status} with {again:?}"
    );
    assert_eq!(
        again["paymentIntent"], first["paymentIntent"],
        "case \"authorize twice\": expected the authorization the first call produced, got \
         {again:?}"
    );

    for (case, route, extra) in [
        ("cancel a captured intent", "/payments/cancelPaymentIntent", json!({})),
        ("capture a captured intent", "/payments/capturePaymentIntent", json!({})),
    ] {
        let (status, answered) =
            call_on_intent(&fixture.router, route, &fixture.manager, &captured, extra).await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected HTTP 409, got {status} with {answered:?}"
        );
    }

    // A capture may not take the settled total above what the provider holds.
    let held = intent_ready_to_authorize(&fixture, balanced_checkout(), "FUTURE").await;
    let (_, _) = call_on_intent(
        &fixture.router,
        "/payments/authorizePaymentIntent",
        &fixture.manager,
        &held,
        json!({}),
    )
    .await;
    for (case, amount, expected) in [
        ("more than the hold", json!({"value": "25.01", "currency": "USD"}), 400),
        ("another currency", json!({"value": "1.00", "currency": "EUR"}), 400),
        ("zero", json!({"value": "0", "currency": "USD"}), 400),
        ("exactly the hold", json!({"value": "25.00", "currency": "USD"}), 200),
    ] {
        let (status, answered) = call_on_intent(
            &fixture.router,
            "/payments/capturePaymentIntent",
            &fixture.manager,
            &held,
            json!({"captureAmount": amount}),
        )
        .await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected HTTP {expected}, got {status} with {answered:?}"
        );
        if expected == 400 {
            assert!(
                answered["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("captureAmount"),
                "case {case:?}: the refusal must name the member at fault, got {answered:?}"
            );
        }
    }
}

/// Cancelling an intent that has not been captured is the documented step, and a repeat of the
/// cancel reports the cancelled intent rather than refusing.
#[tokio::test]
async fn cancelling_an_uncaptured_intent_is_terminal_and_idempotent() {
    let fixture = emulator().await;
    let intent_id = intent_ready_to_authorize(&fixture, balanced_checkout(), "FUTURE").await;
    let (_, _) = call_on_intent(
        &fixture.router,
        "/payments/authorizePaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;

    let (status, cancelled) = call_on_intent(
        &fixture.router,
        "/payments/cancelPaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"cancel a held intent\": expected 200, got {status} with {cancelled:?}"
    );
    assert_eq!(
        cancelled["paymentIntent"]["status"], "CANCELLED",
        "case \"cancel a held intent\": expected CANCELLED, got {cancelled:?}"
    );

    let (status, repeated) = call_on_intent(
        &fixture.router,
        "/payments/cancelPaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"cancel twice\": the call is idempotent, got {status} with {repeated:?}"
    );
    assert_eq!(
        repeated["paymentIntent"], cancelled["paymentIntent"],
        "case \"cancel twice\": expected the same cancelled intent, got {repeated:?}"
    );

    // A cancelled intent holds nothing to capture.
    let (status, refused) = call_on_intent(
        &fixture.router,
        "/payments/capturePaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;
    assert_eq!(
        status, 409,
        "case \"capture a cancelled intent\": expected HTTP 409, got {status} with {refused:?}"
    );
}

/// A `clientToken` that already did the work answers with what it did: the create opens no
/// second intent, and a capture retry charges nothing again.
#[tokio::test]
async fn a_replayed_client_token_does_the_work_once() {
    let fixture = emulator().await;

    let (status, first) = create_intent(
        &fixture.router,
        &fixture.manager,
        balanced_checkout(),
        "FUTURE",
        Some(CLIENT_TOKEN),
    )
    .await;
    assert_eq!(status, 201, "expected the create to succeed, got {first:?}");
    let held = intent_count(&fixture.engine);

    let (status, replayed) = create_intent(
        &fixture.router,
        &fixture.manager,
        balanced_checkout(),
        "FUTURE",
        Some(CLIENT_TOKEN),
    )
    .await;
    assert_eq!(status, 201, "expected the replay to succeed, got {replayed:?}");
    assert_eq!(
        replayed["paymentIntent"]["paymentIntentId"], first["paymentIntent"]["paymentIntentId"],
        "case \"replayed create\": expected the intent that token opened, got {replayed:?}"
    );
    assert_eq!(
        intent_count(&fixture.engine), held,
        "case \"replayed create\": no second intent may be opened"
    );

    // The same token under ANOTHER manager opens that manager's own intent.
    let (status, elsewhere) = create_intent(
        &fixture.router,
        &fixture.other_manager,
        balanced_checkout(),
        "FUTURE",
        Some(CLIENT_TOKEN),
    )
    .await;
    assert_eq!(status, 201, "expected the create to succeed, got {elsewhere:?}");
    assert_ne!(
        elsewhere["paymentIntent"]["paymentIntentId"], first["paymentIntent"]["paymentIntentId"],
        "case \"same token, other manager\": expected that manager's own intent, got \
         {elsewhere:?}"
    );

    let intent_id = intent_ready_to_authorize(&fixture, balanced_checkout(), "FUTURE").await;
    let (_, _) = call_on_intent(
        &fixture.router,
        "/payments/authorizePaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;
    let capture = json!({
        "captureAmount": {"value": "10.00", "currency": "USD"},
        "clientToken": CLIENT_TOKEN,
    });
    let (_, settled) = call_on_intent(
        &fixture.router,
        "/payments/capturePaymentIntent",
        &fixture.manager,
        &intent_id,
        capture.clone(),
    )
    .await;
    let (status, retried) = call_on_intent(
        &fixture.router,
        "/payments/capturePaymentIntent",
        &fixture.manager,
        &intent_id,
        capture,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"capture retry\": expected 200, got {status} with {retried:?}"
    );
    assert_eq!(
        retried["capture"], settled["capture"],
        "case \"capture retry\": expected the capture that token created, got {retried:?}"
    );
    assert_eq!(
        retried["paymentIntent"]["capturedAmount"]["value"], "10.00",
        "case \"capture retry\": a retry must charge nothing again, got {retried:?}"
    );
}

/// An intent holds at most as many captures as the modelled `CaptureList` does, and the
/// capture past that bound is refused rather than stored.
#[tokio::test]
async fn an_intent_holds_at_most_the_modelled_number_of_captures() {
    // `PaymentIntent$captures` targets `CaptureList`, whose `@length` is `max 100` (source:
    // smithy_query query="shape" shape="PaymentIntent").
    const MODELLED_MAX_CAPTURES: usize = 100;

    let fixture = emulator().await;
    let intent_id = intent_ready_to_authorize(&fixture, balanced_checkout(), "FUTURE").await;
    let (_, _) = call_on_intent(
        &fixture.router,
        "/payments/authorizePaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;

    // Each capture settles a hundredth of a unit, so the hold is nowhere near exhausted when
    // the count bound is reached and the two cannot be confused.
    for taken in 0..MODELLED_MAX_CAPTURES {
        let (status, answered) = call_on_intent(
            &fixture.router,
            "/payments/capturePaymentIntent",
            &fixture.manager,
            &intent_id,
            json!({"captureAmount": {"value": "0.01", "currency": "USD"}}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case \"capture {taken}\": expected 200 under the bound, got {status} with \
             {answered:?}"
        );
    }

    let (status, refused) = call_on_intent(
        &fixture.router,
        "/payments/capturePaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({"captureAmount": {"value": "0.01", "currency": "USD"}}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"one capture past the bound\": expected HTTP 400, got {status} with {refused:?}"
    );
    assert!(
        refused["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&MODELLED_MAX_CAPTURES.to_string()),
        "case \"one capture past the bound\": the refusal must state the bound, got {refused:?}"
    );

    let (_, read) = call_on_intent(
        &fixture.router,
        "/payments/getPaymentIntent",
        &fixture.manager,
        &intent_id,
        json!({}),
    )
    .await;
    assert_eq!(
        read["paymentIntent"]["captures"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default(),
        MODELLED_MAX_CAPTURES,
        "case \"one capture past the bound\": a refused capture must store nothing, got {read:?}"
    );
}

/// Every call of the family resolves the manager it names against the plane that owns
/// managers, and addresses an intent only WITHIN that manager: the row names the operation,
/// and the rule holds for each one.
#[tokio::test]
async fn an_intent_is_addressed_only_within_the_manager_that_owns_it() {
    let fixture = emulator().await;
    let intent_id = intent_ready_to_authorize(&fixture, balanced_checkout(), "FUTURE").await;

    // Each route of the family that addresses an intent by id, with a body the model admits.
    let routes: Vec<(&str, &str, Value)> = vec![
        ("GetPaymentIntent", "/payments/getPaymentIntent", json!({})),
        (
            "CreateBuyerApprovalUrl",
            "/payments/createBuyerApprovalUrl",
            json!({"parentOrigin": PARENT_ORIGIN}),
        ),
        ("InitiatePaymentIntent", "/payments/initiatePaymentIntent", json!({})),
        ("AuthorizePaymentIntent", "/payments/authorizePaymentIntent", json!({})),
        ("CapturePaymentIntent", "/payments/capturePaymentIntent", json!({})),
        ("CancelPaymentIntent", "/payments/cancelPaymentIntent", json!({})),
    ];

    for (case, route, extra) in routes {
        // An id nothing was ever created under is not found...
        let (status, answered) = call_on_intent(
            &fixture.router,
            route,
            &fixture.manager,
            GHOST_INTENT_ID,
            extra.clone(),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?} with an unknown id: expected HTTP 404, got {status} with {answered:?}"
        );
        assert_eq!(
            answered["message"].as_str().unwrap_or_default(),
            format!("Payment intent not found: {GHOST_INTENT_ID}"),
            "case {case:?} with an unknown id: expected the plane's not-found sentence, got \
             {answered:?}"
        );

        // ...and so is an id another manager's intent carries.
        let (status, answered) = call_on_intent(
            &fixture.router,
            route,
            &fixture.other_manager,
            &intent_id,
            extra.clone(),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?} under another manager: expected HTTP 404, got {status} with \
             {answered:?}"
        );

        // A manager the account does not hold is denied before the intent is looked up.
        let (status, answered) = call_on_intent(
            &fixture.router,
            route,
            GHOST_MANAGER_ARN,
            &intent_id,
            extra,
        )
        .await;
        assert_eq!(
            status, 403,
            "case {case:?} under an unknown manager: expected HTTP 403, got {status} with \
             {answered:?}"
        );
        assert_eq!(
            answered["message"].as_str().unwrap_or_default(),
            "Payment manager not found",
            "case {case:?} under an unknown manager: expected the plane's one denial sentence, \
             got {answered:?}"
        );
    }
}
