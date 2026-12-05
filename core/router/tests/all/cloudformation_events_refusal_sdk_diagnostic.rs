// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation resource AMAZON EVENTBRIDGE refused reports on its own `*_FAILED`
//! stack event.
//!
//! RULE under test: **a resource provider words no diagnosis of its own for a call the owning
//! service refused — what the failed resource's `ResourceStatusReason` quotes is the exception
//! that provider's SDK raised: the service's own sentence followed by that SDK's diagnostic of
//! the call, naming the service as its own SDK names it, the HTTP status that service answered,
//! the id of the call and how many attempts the SDK made at it — all of it inside the envelope
//! CloudFormation adds, `Resource handler returned message: "…" (RequestToken: …,
//! HandlerErrorCode: <class>)`, under the class THAT TYPE's provider files the refusal in.**
//!
//! Why it matters: tooling that attributes a rolled-back deployment splits the reason on
//! ` (Service: ` to recover which service refused the call and with what HTTP status, and
//! branches on `HandlerErrorCode` to decide whether to retry or to send the template back to
//! its author. A quote that closes straight after the service's sentence attributes the failure
//! to no service at all, and a class that says the REQUEST was wrong where the provider reports
//! a service that failed sends that branch the wrong way.
//!
//! Two crates have to agree for the rule to hold (CloudFormation makes the call, wraps the
//! refusal and classifies it; EventBridge words it), so the suite lives here rather than in
//! either one.
//!
//! The rows differ along what the rule generalises over: WHICH `AWS::Events::*` type the stack
//! declares and therefore which call of EventBridge's is refused (`PutRule`,
//! `CreateApiDestination`, `CreateArchive`), WHAT the refusal is about (a schedule expression
//! outside both published forms, in three different ways; a connection that is not there; an
//! event bus that is not there), WHICH error code that service answered and therefore WHICH
//! `HandlerErrorCode` class the type's provider files it under, what the create asked for on
//! failure (the default rollback, and `DisableRollback=true` which keeps the failed state), the
//! Region deployed in and both template spellings.
//!
//! The control is the same rule declaration with a schedule expression EventBridge accepts:
//! nothing refuses it, the stack completes, no resource records a failure and EventBridge
//! itself reports the rule — which is what makes each row above a refusal of what it declared
//! rather than a deployment that fails whatever it is given.
//!
//! Every expected value is computed here from what the row declares and from the wording the
//! owning service publishes for the refusal class. The two values one run MINTS — the id of the
//! refused call and the token of the resource request — are per-run, so they are held to their
//! FORM and to being two different identifiers.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{elements, form_encode, members_of, opt_element};

/// The name Amazon EventBridge's own SDK client reports that service under, which is what the
/// diagnostic of a refused call states: that model's own `sdkId`
/// (`smithy_query(query="service_info")` on that service's model), which is neither its signing
/// name (`events`) nor the `Events` its CloudFormation resource types are spelled with.
const SDK_SERVICE: &str = "EventBridge";

/// The HTTP status EventBridge answers each refusal below with: every error of `PutRule`,
/// `CreateApiDestination` and `CreateArchive` is modelled HTTP 400
/// (`smithy_query(query="operation",operation="PutRule,CreateApiDestination,CreateArchive")`).
const REFUSAL_STATUS: u16 = 400;

/// How many attempts an AWS SDK made at a refusal it does not retry — none of the refusals
/// below is a condition that can clear on its own, so each was raised on the first attempt.
const SINGLE_ATTEMPT: u32 = 1;

/// The `HandlerErrorCode` classes the rows fall in, both values of the CloudFormation model's
/// own `HandlerErrorCode` enum (`smithy_query(query="shape",shape="HandlerErrorCode")`): the
/// class a provider that maps NONE of the owning service's exceptions reports any of them
/// under, and the class a provider that maps that service's missing-resource exception reports
/// one under.
const SERVICE_FAILED: &str = "GeneralServiceException";
const NOT_FOUND: &str = "NotFound";

/// The resource status a refused create is recorded under, and the two stack statuses a create
/// whose resource was refused settles in — the default rollback removing what it made, and the
/// kept failed state a caller asked for with `DisableRollback`.
const CREATE_FAILED: &str = "CREATE_FAILED";
const ROLLED_BACK: &str = "ROLLBACK_COMPLETE";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The sentence EventBridge words for a `ScheduleExpression` outside both of the published
/// forms: the parameter clause alone, naming the member it would not read and nothing of the
/// value it was given.
const SCHEDULE_NOT_VALID: &str = "Parameter ScheduleExpression is not valid.";

/// How long a wait for a stack to reach a terminal status, or for an event to be recorded, is
/// given.
///
/// Generous on purpose: what is waited FOR is the deployment settling, which is on the stack's
/// own clock, and every wait below ends as soon as its condition holds rather than after a
/// fixed span. Nothing here asserts on elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again waits before asking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here; the in-process call CloudFormation makes signs its own request either way, since the
/// credential scope is what routes it.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from. The signature is never
/// checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one Amazon EventBridge operation over the `awsJson1_1` wire its model declares
/// (`sigv4Name: events`, service shape `AWSEvents`) — which is how a client reads back what the
/// stack reported.
async fn events(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header("authorization", authorization("events", region))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let body = response.body();
    let document = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    };
    (status, document)
}

/// Submit `template` as `stack`, keeping the failed state where `keep_failed` asks for it, and
/// assert the submission itself was accepted.
async fn create_stack(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
    template: &str,
    keep_failed: bool,
) {
    let mut members = vec![("StackName", stack), ("TemplateBody", template)];
    if keep_failed {
        members.push(("DisableRollback", "true"));
    }
    let (status, body) = cloudformation(router, region, "CreateStack", &members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
}

/// Poll `stack` until its status is no longer an `*_IN_PROGRESS` one, and answer the status it
/// settled in.
///
/// The wait is on that CONDITION — the deployment reaching a terminal status, which is owed from
/// the instant the owning service has answered for every resource — so it ends as soon as the
/// stack has settled.
async fn settled_status(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
) -> String {
    let giving_up_at = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let reached = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") {
            return reached;
        }
        assert!(
            tokio::time::Instant::now() < giving_up_at,
            "case {case:?}: {stack} was still {reached:?} after {SETTLE_DEADLINE:?}, so nothing \
             settled it: {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `ResourceStatusReason` of the event `logical_id` reached `reported` in, or `None` where
/// the stack has recorded no such event.
///
/// Read from the `<member>` that carries the logical id, the status and the reason together, so
/// a reason is never read off another resource's — or another transition's — event.
async fn recorded_reason(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
    logical_id: &str,
    reported: &str,
) -> Option<String> {
    let (status, body) =
        cloudformation(router, region, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with body {body}"
    );
    members_of(&body).into_iter().find_map(|member| {
        let named = elements(member, "LogicalResourceId")
            .into_iter()
            .next()
            .is_some_and(|named| named == logical_id);
        let in_status = elements(member, "ResourceStatus")
            .into_iter()
            .next()
            .is_some_and(|status| status == reported);
        (named && in_status)
            .then(|| elements(member, "ResourceStatusReason").into_iter().next())
            .flatten()
            .filter(|reason| !reason.is_empty())
    })
}

/// The same reason, looked for again until the stack's own clock has recorded it or
/// [`SETTLE_DEADLINE`] passes.
async fn failure_reason(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
    logical_id: &str,
    reported: &str,
) -> String {
    let giving_up_at = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        if let Some(reason) =
            recorded_reason(router, case, region, stack, logical_id, reported).await
        {
            return reason;
        }
        assert!(
            tokio::time::Instant::now() < giving_up_at,
            "case {case:?}: {logical_id} recorded no {reported} reason within {SETTLE_DEADLINE:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The provider envelope CloudFormation reports a resource provider's answer in, taken apart.
struct Envelope {
    /// The provider's own message, which is the exception the called service's SDK raised.
    quoted: String,
    /// The token of the resource request the provider answered.
    token: String,
    /// The `HandlerErrorCode` class the refusal was filed under.
    class: String,
}

/// One `ResourceStatusReason` read as that envelope, every fixed fragment of it required.
fn envelope_of(case: &str, reason: &str) -> Envelope {
    const OPENS: &str = "Resource handler returned message: \"";
    const BEFORE_THE_TOKEN: &str = "\" (RequestToken: ";
    const BEFORE_THE_CLASS: &str = ", HandlerErrorCode: ";
    let rest = reason.strip_prefix(OPENS).unwrap_or_else(|| {
        panic!("case {case:?}: expected the reason to open with {OPENS:?}, got {reason:?}")
    });
    let (quoted, tail) = rest.split_once(BEFORE_THE_TOKEN).unwrap_or_else(|| {
        panic!("case {case:?}: expected a quoted exception and a RequestToken, got {reason:?}")
    });
    let (token, class) = tail
        .split_once(BEFORE_THE_CLASS)
        .and_then(|(token, class)| class.strip_suffix(')').map(|class| (token, class)))
        .unwrap_or_else(|| panic!("case {case:?}: expected a HandlerErrorCode, got {reason:?}"));
    Envelope {
        quoted: quoted.to_string(),
        token: token.to_string(),
        class: class.to_string(),
    }
}

/// The exception an Amazon EventBridge SDK raises for a refused call, taken apart: that
/// service's own sentence, and the diagnostic its SDK appends to it.
struct SdkException {
    sentence: String,
    request_id: String,
    attempts: u32,
}

/// Hold one quoted message to the shape that SDK words — the sentence, then
/// `(Service: <name>, Status Code: <status>, Request ID: <id>) (SDK Attempt Count: <n>)` and
/// nothing past it — and answer the three parts a row judges.
fn sdk_exception_of(case: &str, quoted: &str) -> SdkException {
    let opens = format!(" (Service: {SDK_SERVICE}, Status Code: {REFUSAL_STATUS}, Request ID: ");
    let (sentence, rest) = quoted.rsplit_once(&opens).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the quoted message to carry the diagnostic \
             {opens:?}<id>) (SDK Attempt Count: <n>)\", got {quoted:?}"
        )
    });
    let (request_id, rest) = rest.split_once(") (SDK Attempt Count: ").unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the attempts the SDK made after the call's id, got \
             {quoted:?}"
        )
    });
    let attempts = rest
        .strip_suffix(')')
        .and_then(|made| made.parse::<u32>().ok())
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the diagnostic to close with a count, got {quoted:?}")
        });
    SdkException {
        sentence: sentence.to_string(),
        request_id: request_id.to_string(),
        attempts,
    }
}

/// Whether `value` has the 8-4-4-4-12 lowercase-hexadecimal form an AWS request id carries.
fn is_a_request_id(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| {
            group
                .chars()
                .all(|held| held.is_ascii_hexdigit() && !held.is_ascii_uppercase())
        })
}

/// A template declaring one `AWS::Events::Rule` under `name`, scheduled by `schedule`.
fn rule_template(name: &str, schedule: &str) -> String {
    json!({
        "Resources": {
            "Rule": {
                "Type": "AWS::Events::Rule",
                "Properties": {"Name": name, "ScheduleExpression": schedule, "State": "ENABLED"}
            }
        }
    })
    .to_string()
}

/// The same declaration in YAML, so the row's refusal does not depend on the template's
/// spelling.
fn rule_template_yaml(name: &str, schedule: &str) -> String {
    [
        "Resources:",
        "  Rule:",
        "    Type: AWS::Events::Rule",
        "    Properties:",
        &format!("      Name: {name}"),
        &format!("      ScheduleExpression: \"{schedule}\""),
        "      State: ENABLED",
    ]
    .join("\n")
}

/// The connection ARN the api-destination row names: well formed (`ConnectionArn`'s own
/// pattern) and a connection nobody created.
const UNKNOWN_CONNECTION_ARN: &str = "arn:aws:events:us-east-1:000000000000:connection/\
                                      events-reason-no-connection/\
                                      0123abcd-4567-89ef-0123-456789abcdef";

/// The event bus the archive row names: a bus nobody created.
const UNKNOWN_BUS: &str = "events-reason-no-bus";

/// One row of the table: a stack whose declaration EventBridge refuses, and what the failed
/// resource's reason must then carry.
struct Row {
    case: &'static str,
    /// The Region the row deploys in: the refused call is made there.
    region: &'static str,
    stack: &'static str,
    /// The template body, in the form the row writes it (JSON or YAML).
    template: String,
    /// The logical id of the resource whose create must fail.
    logical_id: &'static str,
    /// Whether the create asked for the failed state to be KEPT, and so which status the stack
    /// settles in.
    keep_failed: bool,
    /// EventBridge's own sentence for the refusal, which the quoted exception opens with.
    says: String,
    /// The `HandlerErrorCode` class this type's provider files the refusal under.
    class: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a rule whose schedule states a rate in a unit nothing measures",
            region: "us-east-1",
            stack: "events-reason-rate-unit",
            template: rule_template("events-reason-rate-unit-rule", "rate(5 whatevers)"),
            logical_id: "Rule",
            keep_failed: true,
            says: SCHEDULE_NOT_VALID.to_string(),
            class: SERVICE_FAILED,
        },
        Row {
            case: "a rule whose schedule is a cron expression with too few fields, in YAML",
            region: "eu-west-1",
            stack: "events-reason-cron-fields",
            template: rule_template_yaml("events-reason-cron-fields-rule", "cron(0 20 * * ?)"),
            logical_id: "Rule",
            keep_failed: false,
            says: SCHEDULE_NOT_VALID.to_string(),
            class: SERVICE_FAILED,
        },
        Row {
            case: "a rule whose schedule is in neither published form",
            region: "ap-southeast-2",
            stack: "events-reason-no-form",
            template: rule_template("events-reason-no-form-rule", "every 5 minutes"),
            logical_id: "Rule",
            keep_failed: false,
            says: SCHEDULE_NOT_VALID.to_string(),
            class: SERVICE_FAILED,
        },
        Row {
            case: "an api destination naming a connection nobody created",
            region: "us-east-1",
            stack: "events-reason-no-connection",
            template: json!({
                "Resources": {
                    "Dest": {
                        "Type": "AWS::Events::ApiDestination",
                        "Properties": {
                            "Name": "events-reason-orphan-destination",
                            "ConnectionArn": UNKNOWN_CONNECTION_ARN,
                            "InvocationEndpoint": "https://example.test/hook",
                            "HttpMethod": "POST"
                        }
                    }
                }
            })
            .to_string(),
            logical_id: "Dest",
            keep_failed: false,
            // That service states the call that failed and then the connection the request
            // named, echoed as the declaration stated it.
            says: format!(
                "Failed to create the api-destination(s). Connection '{UNKNOWN_CONNECTION_ARN}' \
                 does not exist."
            ),
            class: NOT_FOUND,
        },
        Row {
            case: "an archive naming an event bus nobody created",
            region: "us-west-2",
            stack: "events-reason-no-bus",
            template: json!({
                "Resources": {
                    "Archive": {
                        "Type": "AWS::Events::Archive",
                        "Properties": {
                            "ArchiveName": "events-reason-orphan-archive",
                            // The type names the bus it records `SourceArn`; `CreateArchive`
                            // takes the same ARN as `EventSourceArn`.
                            "SourceArn": format!(
                                "arn:aws:events:us-west-2:000000000000:event-bus/{UNKNOWN_BUS}"
                            )
                        }
                    }
                }
            })
            .to_string(),
            logical_id: "Archive",
            keep_failed: true,
            says: format!("Event bus {UNKNOWN_BUS} does not exist."),
            class: NOT_FOUND,
        },
    ]
}

#[tokio::test]
async fn a_refused_eventbridge_call_reaches_the_failed_resource_with_its_sdk_diagnostic() {
    for row in rows() {
        let case = row.case;
        let region = row.region;
        let router = build_router();
        create_stack(
            &router,
            case,
            region,
            row.stack,
            &row.template,
            row.keep_failed,
        )
        .await;

        let expected_stack_status = if row.keep_failed {
            CREATE_FAILED
        } else {
            ROLLED_BACK
        };
        let settled = settled_status(&router, case, region, row.stack).await;
        assert_eq!(
            settled, expected_stack_status,
            "case {case:?}: expected the refused create to settle the stack \
             {expected_stack_status:?}, got {settled:?}"
        );

        let reason =
            failure_reason(&router, case, region, row.stack, row.logical_id, CREATE_FAILED).await;
        let envelope = envelope_of(case, &reason);
        assert_eq!(
            envelope.class, row.class,
            "case {case:?}: expected the refusal filed under {:?}, got {:?} in {reason:?}",
            row.class, envelope.class
        );
        assert!(
            is_a_request_id(&envelope.token),
            "case {case:?}: expected the resource request's token in the form this service \
             mints, got {:?} in {reason:?}",
            envelope.token
        );

        let exception = sdk_exception_of(case, &envelope.quoted);
        assert_eq!(
            exception.sentence, row.says,
            "case {case:?}: expected EventBridge's own sentence {:?}, got {:?} in {reason:?}",
            row.says, exception.sentence
        );
        assert_eq!(
            exception.attempts, SINGLE_ATTEMPT,
            "case {case:?}: expected the diagnostic to close with {SINGLE_ATTEMPT} attempt, got \
             {} in {reason:?}",
            exception.attempts
        );
        assert!(
            is_a_request_id(&exception.request_id),
            "case {case:?}: expected the refused call's id in the form that service's answers \
             carry, got {:?} in {reason:?}",
            exception.request_id
        );
        assert_ne!(
            exception.request_id, envelope.token,
            "case {case:?}: expected the refused call's id and the resource request's token to \
             be different identifiers, got {:?} for both",
            exception.request_id
        );
    }
}

/// The CONTROL: the same rule declaration with a schedule expression EventBridge accepts. The
/// stack completes, the resource records no failure, and EventBridge itself reports the rule
/// under the name the template declared with the schedule it declared — so every row above is a
/// refusal of what it declared rather than a deployment that fails whatever it is given.
#[tokio::test]
async fn a_schedule_eventbridge_accepts_creates_the_rule_and_records_no_refusal() {
    let case = "a rule scheduled every five minutes";
    let region = "us-east-1";
    let stack = "events-reason-accepted";
    let name = "events-reason-accepted-rule";
    let schedule = "rate(5 minutes)";
    let router = build_router();

    create_stack(
        &router,
        case,
        region,
        stack,
        &rule_template(name, schedule),
        false,
    )
    .await;
    let settled = settled_status(&router, case, region, stack).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case {case:?}: expected the accepted declaration to complete the stack, got {settled:?}"
    );
    let failed = recorded_reason(&router, case, region, stack, "Rule", CREATE_FAILED).await;
    assert!(
        failed.is_none(),
        "case {case:?}: expected no refused resource, got {failed:?}"
    );

    // Read back through EventBridge's own reader, which is where a client looks for the rule
    // the stack reported.
    let (status, described) = events(&router, region, "DescribeRule", &json!({"Name": name})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeRule({name}), got {status} with \
         {described}"
    );
    for (member, expected) in [("Name", name), ("ScheduleExpression", schedule)] {
        let reported = described.get(member).and_then(Value::as_str).unwrap_or_default();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected EventBridge to report {member} as {expected:?}, got \
             {reported:?} in {described}"
        );
    }
}
