// SPDX-License-Identifier: CC0-1.0

//! The `time` a Parameter Store policy-action event carries is the instant the POLICY states,
//! not the instant of the write that stored the policy.
//!
//! The RULE pinned here: **a parameter policy whose action is a notification states its own
//! instant — an expiration notification states the `Timestamp` of the expiration it warns about
//! less the `Before` x `Unit` lead it is written with, a no-change notification the last write
//! plus its `After` x `Unit` period — and the policy-action event announcing it reports THAT
//! instant as its own `time`, for every count and every unit the lead or the period is stated
//! in. The instant is read off the request alone (the expiration's timestamp and the span's
//! attributes), so a client that rotates on the warning reads the instant the policy warns
//! about, which for an expiration notification lies before the expiration and never at the
//! moment of the write that stored it.**
//!
//! Source for the envelope and the detail members: the Parameter Store EventBridge event types
//! and the `Policies` documentation of `PutParameter`
//! (`smithy_query(query="operation", operation="PutParameter")` models `Policies` as an opaque
//! string and models no event, so the envelope is held to the documented one, while the lead and
//! the expiration the instant is computed from are both the request's own values).
//!
//! Three crates have to agree for the rule to be observable — Systems Manager performs the
//! policy action and publishes it, EventBridge matches the envelope against the installed
//! pattern, and Amazon SQS holds what was handed over — so the suite lives here rather than in
//! any one of them.
//!
//! Nothing here sleeps for an announcement or asserts on the wall clock: every read that waits
//! looks AGAIN — on a bounded interval ([`LOOK_AGAIN_AFTER`]) — until the envelopes are there or
//! a generous deadline ([`POLL_DEADLINE`]) passes, and every instant asserted on is one the
//! request itself fixed.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The `source` every event below carries, spelled out here rather than imported from the
/// service crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ssm";

/// The `detail-type` of the event published when a parameter policy acts.
const POLICY_ACTION: &str = "Parameter Store Policy Action";

/// The `Type` of the policy that notifies ahead of an expiration.
const EXPIRATION_NOTIFICATION: &str = "ExpirationNotification";

/// The `Type` of the policy that notifies when a parameter has not been written for a period.
const NO_CHANGE_NOTIFICATION: &str = "NoChangeNotification";

/// The `Type` of the policy that deletes the parameter at its own instant.
const EXPIRATION: &str = "Expiration";

/// The value every parameter below is stored with, which it must still read back once its
/// notification has announced itself.
const STORED_VALUE: &str = "rotation-key";

/// An hour, in seconds, as the rows below state their spans in.
const HOUR: i64 = 60 * 60;

/// A day, in seconds.
const DAY: i64 = 24 * HOUR;

/// How long a poll loop looks for the envelopes it waits on before failing the case.
///
/// Generous on purpose: the loop waits for the ENVELOPES, looked for again until they are all
/// there, and this deadline only bounds a delivery that never happens at all — so a loaded or a
/// slow host still sees one that does.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll loop pauses before it looks again.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// Systems Manager, EventBridge and Amazon SQS over ONE engine, as `core/router/src/lib.rs`
/// mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope, which
    // is where a service reads the Region from.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host;x-amz-target, Signature=0000"
    )
}

/// One JSON-protocol call at `signing_name`'s endpoint, as its status and parsed body.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Systems Manager call, which must answer 200.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = call(
        router,
        "ssm",
        "application/x-amz-json-1.1",
        &format!("AmazonSSM.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Systems Manager {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One EventBridge call, which must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = call(
        router,
        "events",
        "application/x-amz-json-1.1",
        &format!("AWSEvents.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One Amazon SQS call, which must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = call(
        router,
        "sqs",
        "application/x-amz-json-1.0",
        &format!("AmazonSQS.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// A queue called `name` carrying the grant a rule's target needs — EventBridge makes the
/// target's `sqs:SendMessage` as its own service principal and relies on the queue's resource
/// policy for it — and an ENABLED rule of the same name whose `EventPattern` is `pattern` on the
/// default bus, with that queue as its only target. Answers the queue's url.
async fn given_rule_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    pattern: &Value,
) -> String {
    let created = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "events.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy } }),
    )
    .await;
    let put = events(
        router,
        case,
        "PutRule",
        &json!({ "Name": name, "State": "ENABLED", "EventPattern": pattern.to_string() }),
    )
    .await;
    assert!(
        put["RuleArn"].is_string(),
        "case {case:?}: expected the rule's own ARN, got {put}"
    );
    let targeted = events(
        router,
        case,
        "PutTargets",
        &json!({ "Rule": name, "Targets": [{ "Id": format!("{name}-target"), "Arn": arn }] }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: expected the queue to be accepted as a target, got {targeted}"
    );
    url
}

/// Every envelope waiting on the queue at `url`, oldest first.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    /// How many `ReceiveMessage` calls one drain makes at most.
    const MAX_RECEIVES: usize = 8;
    let mut envelopes = Vec::new();
    for _ in 0..MAX_RECEIVES {
        let received = sqs(
            router,
            case,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        let messages = received["Messages"].as_array().cloned().unwrap_or_default();
        if messages.is_empty() {
            break;
        }
        for message in messages {
            let raw = message["Body"].as_str().unwrap_or_default();
            envelopes.push(serde_json::from_str::<Value>(raw).unwrap_or(Value::Null));
        }
    }
    envelopes
}

/// Poll the queue at `url` until the envelopes handed over satisfy `enough`, or until
/// [`POLL_DEADLINE`] passes, answering everything drained.
///
/// The case waits for the ENVELOPES rather than for a span: one not delivered yet is looked for
/// again, and one that is never delivered fails the case at the deadline rather than hanging it.
async fn delivered_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    what: &str,
    enough: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let deadline = Instant::now() + POLL_DEADLINE;
    let mut envelopes = Vec::new();
    loop {
        envelopes.extend(drain(router, case, url).await);
        if enough(&envelopes) {
            return envelopes;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what} on {url:?}, got {envelopes:?}"
        );
        // Pause before looking again, so the emulator's own clock-owed work gets the host rather
        // than this loop spinning on it; what the case waits for is still the ENVELOPES.
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The clock as whole seconds since the epoch, which is the resolution both a policy's
/// `Timestamp` attribute and an envelope's `time` are compared in here.
fn now_seconds() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .expect("the clock is in range")
}

/// The instant `seconds` after the epoch, as a parameter policy's `Timestamp` attribute states
/// one.
fn stated_instant(seconds: i64) -> String {
    ::aws_smithy_types::DateTime::from_secs(seconds)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("the instant renders")
}

/// The whole seconds since the epoch `text` states, as an envelope's `time` is written to.
fn instant_of(case: &str, text: &str) -> i64 {
    ::aws_smithy_types::DateTime::from_str(text, ::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: expected an RFC 3339 instant, got {text:?}: {error}")
        })
        .secs()
}

/// The span `count` of `unit` states, in seconds: the rows state their spans "in units of days
/// or hours" (`PutParameter`'s `Policies` doc), which are the two a notification's `Unit`
/// attribute names.
fn span_seconds(case: &str, count: u32, unit: &str) -> i64 {
    let seconds = match unit {
        "Days" => DAY,
        "Hours" => HOUR,
        other => panic!("case {case:?}: expected a span in days or hours, got {other:?}"),
    };
    seconds * i64::from(count)
}

/// What one row's `PutParameter` stored, and the instants the announcement it owes is judged
/// against.
struct Written {
    /// The case this row is reported as.
    case: String,
    /// The parameter's name, which is what its announcement names it by.
    name: &'static str,
    /// The `Type` of the policy whose announcement is expected.
    policy_type: &'static str,
    /// The expiration the stored document states, as whole seconds since the epoch — `None`
    /// for a document that states none.
    expires_at: Option<i64>,
    /// The earliest and the latest instant the stored policy can be STATING: one instant for a
    /// lead, which is measured back from the expiration the same document states, and the span
    /// the write was made in plus the period for a no-change notification, whose instant is
    /// measured forward from a write the emulator's own clock timed.
    states: (i64, i64),
}

/// One row of [`each_policy_action_reports_the_instant_its_own_policy_states`]: the case, the
/// parameter's name, the notification's policy type, the span its attributes state as
/// `(count, unit)` and how far ahead of the write the expiration it warns about stands — `None`
/// for a document that states no expiration, which a no-change notification needs no more than
/// the parameter does.
type Row = (
    &'static str,
    &'static str,
    &'static str,
    (u32, &'static str),
    Option<i64>,
);

/// RULE: the `time` of the policy-action event a notification publishes is the instant that
/// notification STATES — the expiration's `Timestamp` less the stated lead for an expiration
/// notification, the last write plus the stated period for a no-change notification — and never
/// the instant of the write that stored the policy; for an expiration notification that instant
/// lies before the expiration it warns about, and the parameter still reads its value back
/// afterwards.
///
/// The rows differ along what the rule generalises over: the policy type that notifies, the
/// COUNT and the UNIT its span is stated in — "in units of days or hours" (`PutParameter`'s
/// `Policies` doc) — and how far beyond the lead the expiration itself stands, which is what
/// decides where the stated instant falls. Every row is written into the SAME emulator behind
/// ONE rule whose pattern lists all of their names, so an announcement carrying another
/// parameter's instant fails the case.
#[tokio::test]
async fn each_policy_action_reports_the_instant_its_own_policy_states() {
    let rows: [Row; 5] = [
        (
            "a lead of one day, two minutes short of the expiration",
            "/policy-instants/one-day-lead",
            EXPIRATION_NOTIFICATION,
            (1, "Days"),
            Some(DAY + 120),
        ),
        (
            "a lead of one hour, two minutes short of the expiration",
            "/policy-instants/one-hour-lead",
            EXPIRATION_NOTIFICATION,
            (1, "Hours"),
            Some(HOUR + 120),
        ),
        (
            "a lead of twelve hours, against an expiration a week away",
            "/policy-instants/twelve-hour-lead",
            EXPIRATION_NOTIFICATION,
            (12, "Hours"),
            Some(7 * DAY),
        ),
        (
            "a lead of two days, against an expiration a month away",
            "/policy-instants/two-day-lead",
            EXPIRATION_NOTIFICATION,
            (2, "Days"),
            Some(30 * DAY),
        ),
        (
            "a no-change notification a day after the write, with no expiration at all",
            "/policy-instants/unchanged-for-a-day",
            NO_CHANGE_NOTIFICATION,
            (1, "Days"),
            None,
        ),
    ];
    let case = "five advanced-tier parameters, each notifying at an instant of its own";
    let router = build_router();
    let names: Vec<&str> = rows.iter().map(|(_, name, _, _, _)| *name).collect();
    let queue = given_rule_queue(
        &router,
        case,
        "parameter-policy-instants",
        &json!({
            "source": [EVENT_SOURCE],
            "detail-type": [POLICY_ACTION],
            "detail": { "parameter-name": names },
        }),
    )
    .await;

    // What each parameter was written with, and the instant its notification therefore states:
    // a lead is measured back from the expiration the same document states, and a period
    // forward from the write itself — which this suite brackets rather than guesses, since the
    // write's own instant is the emulator's.
    let mut written: Vec<Written> = Vec::new();
    for (row, name, policy_type, (count, unit), expires_in) in rows {
        let case = format!("{case} — {row}");
        let span = span_seconds(&case, count, unit);
        // The attribute the span is stated in is the one that policy type measures: a lead
        // BEFORE the expiration for an expiration notification, a period AFTER the last write
        // for a no-change notification.
        let attribute = if policy_type == NO_CHANGE_NOTIFICATION {
            "After"
        } else {
            "Before"
        };
        let notification = json!({
            "Type": policy_type,
            "Version": "1.0",
            "Attributes": { attribute: count.to_string(), "Unit": unit },
        });
        let expires_at = expires_in.map(|ahead| now_seconds() + ahead);
        let document: Vec<Value> = expires_at
            .map(|at| {
                json!({
                    "Type": EXPIRATION,
                    "Version": "1.0",
                    "Attributes": { "Timestamp": stated_instant(at) },
                })
            })
            .into_iter()
            .chain([notification])
            .collect();
        let before_the_write = now_seconds();
        ssm(
            &router,
            &case,
            "PutParameter",
            &json!({
                "Name": name,
                "Value": STORED_VALUE,
                "Type": "String",
                "Tier": "Advanced",
                "Policies": Value::Array(document).to_string(),
            }),
        )
        .await;
        let after_the_write = now_seconds();
        // The instant the policy states, as the two instants it can lie between: an expiration
        // notification states exactly one — the expiration less its lead — while a no-change
        // notification states its period past a write whose own instant is the emulator's, so
        // it lies in the span the write was made in.
        let states = match expires_at {
            Some(expires_at) => (expires_at - span, expires_at - span),
            None => (before_the_write + span, after_the_write + span),
        };
        written.push(Written {
            case,
            name,
            policy_type,
            expires_at,
            states,
        });
    }

    // Every parameter's own notification, waited for by the NAME it must carry: one rule, five
    // envelopes, each about a different parameter.
    let envelopes = delivered_until(&router, case, &queue, "one policy action per parameter", {
        let names = names.clone();
        move |held| {
            names.iter().all(|name| {
                held.iter()
                    .any(|envelope| envelope["detail"]["parameter-name"] == json!(name))
            })
        }
    })
    .await;

    for row in &written {
        let Written {
            case,
            name,
            policy_type,
            expires_at,
            states: (earliest, latest),
        } = row;
        let case = case.as_str();
        let announced: Vec<&Value> = envelopes
            .iter()
            .filter(|envelope| envelope["detail"]["parameter-name"] == json!(name))
            .collect();
        assert_eq!(
            announced.len(),
            1,
            "case {case:?}: expected exactly one policy action for {name:?}, got {announced:?}"
        );
        let announced = announced[0];
        assert_eq!(
            announced["detail"]["policy-type"],
            json!(policy_type),
            "case {case:?}: expected the notification to be the policy that acted, got \
             {announced}"
        );
        // The instant the event is OF: the one the policy states, which is what a client that
        // rotates on the warning reads.
        let at = instant_of(case, announced["time"].as_str().unwrap_or_default());
        assert!(
            at >= *earliest && at <= *latest,
            "case {case:?}: expected the policy's own instant, between {earliest} and {latest}, \
             got {at} in {announced}"
        );
        // And it lies before the expiration it warns about: a warning at or after the instant
        // it warns about has nothing left to warn about.
        if let Some(expires_at) = expires_at {
            assert!(
                at < *expires_at,
                "case {case:?}: expected the announcement before the expiration at \
                 {expires_at}, got {at} in {announced}"
            );
        }

        // A notification leaves the parameter exactly as it stands: its value still reads back.
        let read = ssm(&router, case, "GetParameter", &json!({ "Name": name })).await;
        assert_eq!(
            read["Parameter"]["Value"],
            json!(STORED_VALUE),
            "case {case:?}: expected the parameter to outlive its notification, got {read}"
        );
    }
}
