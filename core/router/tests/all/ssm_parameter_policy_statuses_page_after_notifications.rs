// SPDX-License-Identifier: CC0-1.0

//! What a client reads AFTER an expiration notification has announced itself: the parameters are
//! all still there, and a metadata read BOUNDED into pages reports every one of them, each with
//! the status the clock brought each of its policies to.
//!
//! The RULE pinned here: **a parameter policy that notifies ahead of an expiration is acted on by
//! the clock for every parameter carrying one, whatever lead it states and in whichever unit, and
//! each action is announced once on the account's default EventBridge bus under the `detail-type`
//! of a policy action at an instant before the expiration it warns about — leaving the parameter
//! exactly as it stands. From then on the metadata read reports that parameter with its
//! notification `Finished` and the expiration the clock has not reached `Pending`, over however
//! many pages the read is bounded into: each page holds at most the `MaxResults` it was bounded
//! by, each parameter is reported exactly once across the walk, and the walk ENDS — the page that
//! exhausts the store hands out no `NextToken`.**
//!
//! Source for the pagination contract: `smithy_query(query="operation",
//! operation="DescribeParameters")` — `MaxResults` is `@range(min: 1, max: 50)` and `NextToken`
//! is "the token for the next set of items to return"; for the policy statuses,
//! `ParameterInlinePolicy$PolicyStatus`; for the envelope and its detail members, the Parameter
//! Store EventBridge event types and the `Policies` documentation of `PutParameter` (which models
//! `Policies` as an opaque string and models no event, so the envelope is held to the documented
//! one).
//!
//! Why the walk belongs with the announcement: a client that waits for the warning then reads the
//! parameters back does so through the PAGINATED metadata read, so a read that kept handing out
//! tokens, or dropped or repeated a parameter across a page boundary, would leave the warning
//! unobservable however correctly it was published. Three crates have to agree for any of it to
//! be seen — Systems Manager performs the policy action and publishes it, EventBridge matches the
//! envelope against the installed pattern, and Amazon SQS holds what was handed over — so the
//! suite lives here rather than in any one of them.
//!
//! Nothing here sleeps for the announcement or asserts on the wall clock: every read that waits
//! looks AGAIN — on a bounded interval ([`LOOK_AGAIN_AFTER`]) — until the envelopes are all there
//! or a generous deadline ([`POLL_DEADLINE`]) passes, and the only instants asserted on are the
//! ones the requests themselves fixed.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The `source` every event below carries, spelled out here rather than imported from the service
/// crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ssm";

/// The `detail-type` of the event published when a parameter policy acts.
const POLICY_ACTION: &str = "Parameter Store Policy Action";

/// The `detail.action-status` of an action Parameter Store carried out.
const SUCCESS: &str = "SUCCESS";

/// The `Type` of the policy that notifies ahead of an expiration.
const EXPIRATION_NOTIFICATION: &str = "ExpirationNotification";

/// The `Type` of the policy that deletes the parameter at its own instant.
const EXPIRATION: &str = "Expiration";

/// How a policy a read reports is worded once the clock has applied it
/// (`ParameterInlinePolicy$PolicyStatus`).
const POLICY_FINISHED: &str = "Finished";

/// How a policy a read reports is worded while the clock has not reached it yet.
const POLICY_PENDING: &str = "Pending";

/// The value every parameter below is stored with, which it must still read back once its
/// notification has announced itself.
const STORED_VALUE: &str = "lead-time";

/// An hour, in seconds, as the rows below state their spans in.
const HOUR: u64 = 60 * 60;

/// How long a poll loop looks for the envelopes it waits on before failing the case.
///
/// Generous on purpose: the loop waits for the ENVELOPES, looked for again until they are all
/// there, and this deadline only bounds a delivery that never happens at all — so a loaded or a
/// slow host still sees one that does.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll loop pauses before it looks again.
///
/// Short enough that an envelope is picked up as soon as it is handed over, and long enough that
/// the loop is not SPINNING while it waits: a loop that only yields keeps a core busy for the
/// whole wait, which on a loaded host slows down the very clock-owed work it waits for.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// Systems Manager, EventBridge and Amazon SQS over ONE engine, as `core/router/src/lib.rs`
/// mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope, which is
    // where a service reads the Region from.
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
        "case {case:?}: expected HTTP 200 from Systems Manager {operation} on {body}, got \
         {status} with {parsed}"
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
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with {parsed}"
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
///
/// Drained in several receives because one `ReceiveMessage` answers at most ten messages and a
/// received message is invisible afterwards, so the loop sees each message once.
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
/// A drain takes what it reports off the queue, so what each attempt collects is kept.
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

/// The instant `ahead` from now, as a parameter policy's `Timestamp` attribute states one.
fn stated_instant(ahead: Duration) -> String {
    let at = ::aws_smithy_types::DateTime::from(SystemTime::now() + ahead);
    at.fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("the instant renders")
}

/// The instant `text` states, as the whole seconds since the epoch both an envelope's `time` and
/// a policy's `Timestamp` attribute are written to ([`stated_instant`]).
fn instant_of(case: &str, text: &str) -> i64 {
    ::aws_smithy_types::DateTime::from_str(text, ::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: expected an RFC 3339 instant, got {text:?}: {error}")
        })
        .secs()
}

/// Every parameter a `DescribeParameters` walk reports, as `name -> its metadata`, bounded into
/// pages of `max_results` when one is given.
///
/// This is the walk a paginating client makes: follow the `NextToken` of each page until a page
/// hands out none. The walk is bounded by [`MAX_PAGES`] so a read that kept handing out tokens
/// FAILS the case with what it reported rather than looping for as long as the suite is allowed
/// to run, and a parameter reported twice fails it too.
async fn walked_metadata(
    router: &MultiServiceRouter,
    case: &str,
    max_results: Option<u32>,
) -> BTreeMap<String, Value> {
    /// How many pages one walk follows at most: the rows below write four parameters, so even a
    /// page of one parameter is exhausted well inside this.
    const MAX_PAGES: usize = 32;
    let mut reported: BTreeMap<String, Value> = BTreeMap::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let mut body = ::serde_json::Map::new();
        if let Some(max_results) = max_results {
            body.insert("MaxResults".to_string(), json!(max_results));
        }
        if let Some(token) = &token {
            body.insert("NextToken".to_string(), json!(token));
        }
        let page = ssm(
            router,
            case,
            "DescribeParameters",
            &Value::Object(body.clone()),
        )
        .await;
        pages += 1;
        let held = page["Parameters"].as_array().cloned().unwrap_or_default();
        if let Some(max_results) = max_results {
            assert!(
                held.len() <= max_results as usize,
                "case {case:?}: expected at most {max_results} parameters on a page, got \
                 {} in {page}",
                held.len()
            );
        }
        for parameter in held {
            let name = parameter["Name"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a Name in {parameter}"))
                .to_string();
            let already = reported.insert(name.clone(), parameter);
            assert!(
                already.is_none(),
                "case {case:?}: expected {name:?} on one page of the walk only, got it again on \
                 page {pages}"
            );
        }
        token = page["NextToken"].as_str().map(str::to_string);
        let Some(held_token) = token.clone() else {
            // The page that exhausted the store ENDS the walk: this is the termination a
            // paginating client depends on.
            return reported;
        };
        assert!(
            pages < MAX_PAGES,
            "case {case:?}: expected the walk to end, got a {held_token:?} after {pages} pages \
             reporting {:?}",
            reported.keys().collect::<Vec<_>>()
        );
    }
}

/// The `(PolicyType, PolicyStatus)` pairs a metadata record reports, in the order it reports them.
fn reported_policies(metadata: &Value) -> Vec<(String, String)> {
    metadata["Policies"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|policy| {
            (
                policy["PolicyType"].as_str().unwrap_or_default().to_string(),
                policy["PolicyStatus"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// The account segment of `arn` — the account the resource the event is about belongs to, which is
/// the account the envelope reports as its own.
fn account_of(case: &str, arn: &str) -> String {
    arn.split(':')
        .nth(4)
        .unwrap_or_else(|| panic!("case {case:?}: expected an ARN with an account, got {arn:?}"))
        .to_string()
}

/// One row of [`notified_parameters_report_their_statuses_across_every_page_size`]: the case, the
/// parameter's name, the lead its notification states as `(count, unit)`, and how far ahead the
/// expiration it warns about stands.
type Row = (&'static str, &'static str, (u32, &'static str), Duration);

/// RULE: every parameter carrying an expiration notification has that notification acted on by
/// the clock and announced once on the default bus — [`EVENT_SOURCE`], [`POLICY_ACTION`], the
/// parameter's own ARN and account, its name, the type it was stored as, the notification's text
/// as written and the [`SUCCESS`] of an action carried out — at an instant before the expiration
/// it warns about, leaving the parameter readable. From then on the metadata read reports that
/// parameter with its notification [`POLICY_FINISHED`] and the expiration still ahead of the
/// clock [`POLICY_PENDING`], and it reports it under EVERY page bound: a page holds at most the
/// `MaxResults` it was given, each parameter is reported exactly once across the walk, the walk
/// ends, and the set it reports is the same whichever bound it was walked under.
///
/// The rows differ along what the rule generalises over: the COUNT the lead is stated in, the UNIT
/// it is stated in — "in units of days or hours" (`PutParameter`'s `Policies` doc) — and how far
/// beyond the lead the expiration itself stands. The walks differ along the other thing the rule
/// generalises over, the page bound: each published bound of `MaxResults`
/// (`smithy_query(query="operation", operation="DescribeParameters")`: `@range(min: 1, max: 50)`),
/// a bound between them that cuts the parameters into several pages, and no bound at all.
#[tokio::test]
async fn notified_parameters_report_their_statuses_across_every_page_size() {
    let rows: [Row; 4] = [
        (
            "a lead of one hour, two minutes short of the expiration",
            "/policy-pages/one-hour-lead",
            (1, "Hours"),
            Duration::from_secs(HOUR + 120),
        ),
        (
            "the same lead stated in days, two minutes short of the expiration",
            "/policy-pages/one-day-lead",
            (1, "Days"),
            Duration::from_secs(24 * HOUR + 120),
        ),
        (
            "a lead of six hours, against an expiration a week away",
            "/policy-pages/six-hour-lead",
            (6, "Hours"),
            Duration::from_secs(7 * 24 * HOUR),
        ),
        (
            "a lead of two days, against an expiration a month away",
            "/policy-pages/two-day-lead",
            (2, "Days"),
            Duration::from_secs(30 * 24 * HOUR),
        ),
    ];
    let case = "four advanced-tier parameters, each notifying ahead of its own expiration";
    let router = build_router();
    let names: Vec<&str> = rows.iter().map(|(_, name, _, _)| *name).collect();
    let queue = given_rule_queue(
        &router,
        case,
        "parameter-policy-statuses",
        &json!({
            "source": [EVENT_SOURCE],
            "detail-type": [POLICY_ACTION],
            "detail": { "parameter-name": names },
        }),
    )
    .await;

    // What each parameter was written with, kept so every assertion below is made against the
    // document the put stored rather than against a document rebuilt from the event.
    let mut written: Vec<(String, &'static str, Value, Value)> = Vec::new();
    for (row, name, (count, unit), expires_in) in rows {
        let case = format!("{case} — {row}");
        let notification = json!({
            "Type": EXPIRATION_NOTIFICATION,
            "Version": "1.0",
            "Attributes": { "Before": count.to_string(), "Unit": unit },
        });
        let expiration = json!({
            "Type": EXPIRATION,
            "Version": "1.0",
            "Attributes": { "Timestamp": stated_instant(expires_in) },
        });
        ssm(
            &router,
            &case,
            "PutParameter",
            &json!({
                "Name": name,
                "Value": STORED_VALUE,
                "Type": "String",
                "Tier": "Advanced",
                "Policies": json!([expiration.clone(), notification.clone()]).to_string(),
            }),
        )
        .await;
        written.push((case, name, notification, expiration));
    }

    // Every parameter's own notification, waited for by the NAME it must carry: one rule, four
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

    for (row_case, name, notification, expiration) in &written {
        let case = row_case.as_str();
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
            announced["source"],
            json!(EVENT_SOURCE),
            "case {case:?}: expected the source {EVENT_SOURCE:?}, got {announced}"
        );
        assert_eq!(
            announced["detail-type"],
            json!(POLICY_ACTION),
            "case {case:?}: expected the detail-type {POLICY_ACTION:?}, got {announced}"
        );
        assert_eq!(
            announced["detail"]["policy-type"],
            json!(EXPIRATION_NOTIFICATION),
            "case {case:?}: expected the notification to be the policy that acted, got {announced}"
        );
        assert_eq!(
            announced["detail"]["action-status"],
            json!(SUCCESS),
            "case {case:?}: expected the status of an action carried out, got {announced}"
        );
        assert_eq!(
            announced["detail"]["parameter-type"],
            json!("String"),
            "case {case:?}: expected the type the put stored the parameter as, got {announced}"
        );
        // The action names the POLICY that acted by its own text, which is how a client tells
        // which of the several a parameter carries came due — the notification's own document,
        // not the expiration's.
        let content: Value = announced["detail"]["policy-content"]
            .as_str()
            .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        assert_eq!(
            &content, notification,
            "case {case:?}: expected the notification's own text, got {announced}"
        );

        // A notification leaves the parameter exactly as it stands: its value still reads back,
        // and the ARN that read reports is the resource — and the account — the action named.
        let read = ssm(&router, case, "GetParameter", &json!({ "Name": name })).await;
        assert_eq!(
            read["Parameter"]["Value"],
            json!(STORED_VALUE),
            "case {case:?}: expected the parameter to outlive its notification, got {read}"
        );
        let arn = read["Parameter"]["ARN"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected the parameter's ARN in {read}"))
            .to_string();
        assert_eq!(
            announced["resources"],
            json!([arn]),
            "case {case:?}: expected the resources to name the parameter's own ARN, got \
             {announced} beside {read}"
        );
        assert_eq!(
            announced["account"],
            json!(account_of(case, &arn)),
            "case {case:?}: expected the account the parameter belongs to, got {announced} beside \
             {read}"
        );

        // The warning lands BEFORE the instant it warns about: one at or after the expiration has
        // nothing left to warn about.
        let at = instant_of(case, announced["time"].as_str().unwrap_or_default());
        let expires = instant_of(
            case,
            expiration["Attributes"]["Timestamp"]
                .as_str()
                .unwrap_or_default(),
        );
        assert!(
            at < expires,
            "case {case:?}: expected the announcement before the expiration at {expires}, got {at} \
             in {announced}"
        );
    }

    // And from then on the PAGINATED metadata read reports every one of them, whatever bound it
    // is walked under: the published bounds of `MaxResults`, a bound in between that cuts the four
    // parameters into pages, and no bound at all.
    let bounds: [(&str, Option<u32>); 4] = [
        ("a page of one, the smallest bound the read admits", Some(1)),
        ("a page of three, which cuts the four into two pages", Some(3)),
        ("a page of fifty, the largest bound the read admits", Some(50)),
        ("no bound at all", None),
    ];
    let wanted = vec![
        (EXPIRATION.to_string(), POLICY_PENDING.to_string()),
        (
            EXPIRATION_NOTIFICATION.to_string(),
            POLICY_FINISHED.to_string(),
        ),
    ];
    for (bound_case, max_results) in bounds {
        let case = format!("{case} — walked with {bound_case}");
        let walked = walked_metadata(&router, &case, max_results).await;
        let reported_names: Vec<&String> = walked.keys().collect();
        let mut wanted_names: Vec<&str> = names.clone();
        wanted_names.sort_unstable();
        assert_eq!(
            reported_names
                .iter()
                .map(|name| name.as_str())
                .collect::<Vec<&str>>(),
            wanted_names,
            "case {case:?}: expected the walk to report every parameter exactly once, got \
             {reported_names:?}"
        );
        for name in &wanted_names {
            let metadata = &walked[*name];
            let reported = reported_policies(metadata);
            assert_eq!(
                reported, wanted,
                "case {case:?}: expected {name:?} to report the statuses {wanted:?}, got \
                 {metadata}"
            );
        }
    }
}
