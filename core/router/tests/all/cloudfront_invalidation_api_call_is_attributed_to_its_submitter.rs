// SPDX-License-Identifier: CC0-1.0

//! WHO a CloudFront invalidation's API-call event names as its caller, over the whole
//! "object written -> EventBridge rule -> Lambda -> `CreateInvalidation`" chain and over the
//! two other ways the same call is made — the one thing a client auditing that chain reads,
//! and the one thing none of the suites that drive it assert.
//!
//! RULE: while a trail of the Region is logging, each MUTATING management call the account
//! serves is also published onto the account's default event bus with `source`
//! `aws.<service>`, `detail-type` `AWS API Call via CloudTrail` and the CloudTrail record of
//! THAT call as the event's `detail` — and a record names the principal that MADE the call,
//! so one and the same operation is attributed to whoever submitted it: a call signed with
//! the account's own long-term credential to that IAM user, and a call a RUNNING Lambda
//! handler made to a session of that function's own execution role
//! (`userIdentity.type` `AssumedRole`, `userIdentity.arn` the session's own
//! `arn:<partition>:sts::<account>:assumed-role/<role>/<session>`, and
//! `sessionContext.sessionIssuer` the ROLE that issued it), whether the handler was invoked
//! directly or handed its event by a rule's target. The record is the whole audit record of
//! that call, not the principal alone: its kind (`eventType` `AwsApiCall`), the instant it was
//! served, the credential it was presented under, the parameters it carried and the OUTCOME it
//! answered with. And the channel carries API CALLS: what the CLOCK then owes the submitted
//! batch — an invalidation reaching the terminal `Status` the model documents, "when the
//! invalidation batch is finished, the status is `Completed`"
//! (`smithy_query(query="shape",shape="Invalidation")`) — is no call of the account, so it
//! publishes no event of its own.
//!
//! The quiet window below therefore says ONE thing about the reads that watched the batch
//! finish: nothing reached a rule in the default `ENABLED` state. Whether a reporting call is
//! recorded and published at all is not this suite's subject but
//! [`super::cloudtrail_read_only_api_calls`]' and
//! [`super::cloudtrail_management_event_rule_state`]', which pin that it IS, and that an
//! `ENABLED` rule is matched against the calls that CHANGED the account alone.
//!
//! Only a cross-service suite can state this: the invalidation and the published call are
//! CloudFront's, the delivery decision CloudTrail's, the match and the handover
//! EventBridge's, what arrived SQS's, the handler and its runtime Lambda's, the execution
//! role and the session IAM's and the token service's, the object that drives the chain
//! Amazon S3's, and the rule, the functions and the grant CloudFormation's.
//! [`super::cloudfront_api_call_events`] pins WHICH rule a CloudFront call reaches and what
//! the envelope carries, for calls a client makes itself;
//! [`super::s3_object_created_invalidates_the_distribution_edge`] and
//! [`super::events_rule_target_handler_invalidates_its_distribution`] pin that a rule's
//! target really submits the batch. None of them states whose call the record of that batch
//! says it was — so nothing distinguishes an invalidation the chain's function submitted
//! under its own role from one the account's own credential submitted, which is exactly the
//! attribution an auditor of the chain reads.
//!
//! The harness is those suites': the router, the origin, the origin access control, the
//! distribution and the chain's stack are reused rather than repeated, so the two readings
//! of one wire cannot drift.
//!
//! The rows differ along what the rule generalises over — the PRINCIPAL that submitted the
//! batch: the account's own long-term credential, a function invoked directly by a client,
//! and a function a rule's target handed an `aws.s3` "Object Created" event to. The last two
//! are different functions, so the session a record names is the calling function's own and
//! not one value for all of them. Beside them stand the controls: the rule's sibling target,
//! which no statement admits, submitted nothing for the write that drove the chain — though
//! the row above proves that same function CAN submit one — and once every batch has
//! finished, the channel has nothing further on it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudfront_oac_s3_origin_edge::{
    awaited_deployment, call, create_bucket, create_distribution, create_origin_access_control,
    policy, put_bucket_policy, put_object, Answer, API_VERSION, CLOUDFRONT_HOST,
    CLOUDFRONT_PRINCIPAL, REGION,
};
use crate::s3_object_created_invalidates_the_distribution_edge::{
    deploy_chain, enable_event_bridge, setup_router, stayed_absent, wait_for_invalidation,
    wait_until_completed, BLOCKED_PREFIX, CACHING_OPTIMIZED, COMPLETED,
    PERMITTED_PREFIX,
};

/// The account every emulated resource below belongs to.
const ACCOUNT: &str = "000000000000";

/// The envelope a published API-call event of CloudFront carries.
const CLOUDFRONT_EVENT_SOURCE: &str = "aws.cloudfront";
const API_CALL_DETAIL_TYPE: &str = "AWS API Call via CloudTrail";

/// The operation every row submits, as a record names it.
const CREATE_INVALIDATION: &str = "CreateInvalidation";

/// `userIdentity.type` for a call signed with a long-term access key, and for one signed
/// with the temporary credential of an assumed role — the two values the recorder states
/// once (`service_common::management_events`'s `PRINCIPAL_TYPE_IAM_USER` and
/// `PRINCIPAL_TYPE_ASSUMED_ROLE`), written out here because a test crate reads a record off
/// the wire rather than from the implementation.
const IAM_USER: &str = "IAMUser";
const ASSUMED_ROLE: &str = "AssumedRole";

/// `sessionContext.sessionIssuer.type` for a session an IAM ROLE issued
/// (`service_common::management_events`'s `SESSION_ISSUER_TYPE_ROLE`).
const ROLE_ISSUER: &str = "Role";

/// The IAM user this emulator's one published long-term credential speaks for
/// (`service_common::caller_principal`'s `AMBIENT_USER_NAME`) — the identity a record of a
/// call signed with it names as its principal.
const AMBIENT_USER: &str = "emulator";

/// The origin bucket, the object behind the invalidated path, the origin access control the
/// origin names, the distribution's caller reference, and the stack that wires the chain.
const BUCKET: &str = "invalidation-attribution-origin";
const KEY: &str = "page.txt";
const BYTES: &str = "the first revision of the page";
const CONTROL_NAME: &str = "invalidation-attribution";
const CALLER_REFERENCE: &str = "invalidation-attribution-reference";
const STACK: &str = "xsvc-invalidation-attribution";

/// The trail that makes the account deliver its management calls, the bucket it delivers log
/// files into, and the queue and rule the API-call channel is read at.
const TRAIL: &str = "invalidation-attribution-trail";
const TRAIL_BUCKET: &str = "invalidation-attribution-trail-logs";
const SINK_QUEUE: &str = "invalidation-attribution-sink";
const SINK_RULE: &str = "invalidation-attribution-sink-rule";

/// The service principal an EventBridge rule hands an SQS target over as.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The object the directly-invoked function is handed the key of, and the one whose write
/// drives the chain — each its own, so one row's batch is never read as another's.
const DIRECT_KEY: &str = "assets/direct.js";
const CHAIN_KEY: &str = "assets/chain.js";
const CHAIN_BYTES: &str = "the second revision of the asset";

/// The event id a DIRECT invocation hands the function, which the handler makes its batch's
/// `CallerReference` out of: a client's own invocation chooses the whole payload.
const DIRECT_EVENT_ID: &str = "direct-invocation";

/// The labels the stack's two handlers append to the `CallerReference` they submit, which is
/// what tells the batch of one from the batch of the other.
const PERMITTED_LABEL: &str = "-permitted";
const BLOCKED_LABEL: &str = "-blocked";

/// How long an observable end state is waited for, and how often it is looked at. Generous:
/// nothing here measures a deadline, only an outcome.
const DELIVERY_BUDGET: Duration = Duration::from_secs(90);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// How long a thing that must NOT happen is watched for before it is taken not to have.
const QUIET_BUDGET: Duration = Duration::from_secs(5);

/// One `X-Amz-Target` RPC call of `signing_name`, as its status and parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target: &str,
    json_version: &str,
    body: &Value,
) -> (u16, Value) {
    let content_type = format!("application/x-amz-json-{json_version}");
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let answered = call(
        router,
        signing_name,
        &host,
        "POST",
        "/",
        &[
            ("content-type", content_type.as_str()),
            ("x-amz-target", target),
        ],
        Bytes::from(body.to_string()),
    )
    .await;
    let parsed = if answered.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&answered.body).unwrap_or(Value::Null)
    };
    (answered.status, parsed)
}

/// An EventBridge call that must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(
        router,
        "events",
        &format!("AWSEvents.{operation}"),
        "1.1",
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: EventBridge {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// An SQS call that must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(
        router,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "1.0",
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SQS {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// A CloudTrail call that must answer 200.
async fn cloudtrail(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = rpc(
        router,
        "cloudtrail",
        &format!("CloudTrail_20131101.{operation}"),
        "1.1",
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CloudTrail {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One CloudFront control-plane call.
async fn cloudfront(router: &MultiServiceRouter, method: &str, path: &str, body: &str) -> Answer {
    call(
        router,
        "cloudfront",
        CLOUDFRONT_HOST,
        method,
        path,
        &[("content-type", "application/xml")],
        Bytes::from(body.to_owned()),
    )
    .await
}

/// A trail of the Region, logging — the condition under which the account publishes the
/// management calls it serves. Its destination is resolved in the object store, so the
/// bucket really exists and carries the document that lets CloudTrail write into it.
async fn start_trail(router: &MultiServiceRouter, case: &str) {
    create_bucket(router, case, TRAIL_BUCKET).await;
    put_bucket_policy(
        router,
        case,
        TRAIL_BUCKET,
        &policy(
            "cloudtrail.amazonaws.com",
            "s3:PutObject",
            &format!("arn:aws:s3:::{TRAIL_BUCKET}/*"),
            Some("{\"StringEquals\":{\"s3:x-amz-acl\":\"bucket-owner-full-control\"}}"),
        ),
    )
    .await;
    cloudtrail(
        router,
        case,
        "CreateTrail",
        &json!({ "Name": TRAIL, "S3BucketName": TRAIL_BUCKET }),
    )
    .await;
    cloudtrail(router, case, "StartLogging", &json!({ "Name": TRAIL })).await;
}

/// The queue every published `aws.cloudfront` event is read at, and the rule that hands them
/// to it: the pattern names the SOURCE alone, so the sink holds every event of this service
/// and the negative rows can say the channel carried nothing more.
async fn open_sink(router: &MultiServiceRouter, case: &str) -> String {
    let created = sqs(
        router,
        case,
        "CreateQueue",
        &json!({ "QueueName": SINK_QUEUE }),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {created}"))
        .to_string();
    let arn = format!("arn:aws:sqs:{REGION}:{ACCOUNT}:{SINK_QUEUE}");
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({
            "QueueUrl": url,
            "Attributes": {
                "Policy": json!({
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": { "Service": EVENTS_PRINCIPAL },
                        "Action": "sqs:SendMessage",
                        "Resource": arn,
                    }],
                })
                .to_string(),
            },
        }),
    )
    .await;
    events(
        router,
        case,
        "PutRule",
        &json!({
            "Name": SINK_RULE,
            "EventPattern": json!({ "source": [CLOUDFRONT_EVENT_SOURCE] }).to_string(),
        }),
    )
    .await;
    let installed = events(
        router,
        case,
        "PutTargets",
        &json!({ "Rule": SINK_RULE, "Targets": [{ "Id": "sink", "Arn": arn }] }),
    )
    .await;
    assert_eq!(
        installed["FailedEntryCount"],
        json!(0),
        "case {case:?}: the sink's target must be installed, got {installed}"
    );
    url
}

/// Everything the sink holds right now, drained: each message's body parsed, and the message
/// deleted, so an envelope is never read twice and a later look reports only what arrived
/// after this one.
async fn drained(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let mut envelopes = Vec::new();
    loop {
        let answer = sqs(
            router,
            case,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        let messages = answer["Messages"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if messages.is_empty() {
            return envelopes;
        }
        for message in messages {
            let body = message["Body"].as_str().unwrap_or_default();
            envelopes.push(serde_json::from_str(body).unwrap_or_else(|error| {
                panic!("case {case:?}: a delivered envelope must be JSON ({error}): {body}")
            }));
            if let Some(handle) = message["ReceiptHandle"].as_str() {
                sqs(
                    router,
                    case,
                    "DeleteMessage",
                    &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
                )
                .await;
            }
        }
    }
}

/// Keep draining the sink until it has delivered `want` envelopes, answering everything seen
/// — fewer than `want` when the deadline passes first, which is what a row's own assertion
/// then reports.
async fn awaited_envelopes(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    want: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    let mut held = Vec::new();
    loop {
        held.extend(drained(router, case, url).await);
        if held.len() >= want || Instant::now() >= deadline {
            return held;
        }
        ::tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// One synchronous `Invoke` of `function` with `payload`, whose answer is the handler's own
/// return value: a run the runtime could not complete reports itself in
/// `X-Amz-Function-Error` instead, so the absence of that header is part of the read.
async fn invoke(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    payload: &Value,
) -> Value {
    let answered = call(
        router,
        "lambda",
        &format!("lambda.{REGION}.amazonaws.com"),
        "POST",
        &format!("/2015-03-31/functions/{function}/invocations"),
        &[("content-type", "application/json")],
        Bytes::from(payload.to_string()),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: Invoke({function}) must answer 200, got {} with {:?}",
        answered.status,
        answered.text()
    );
    assert_eq!(
        answered.header("x-amz-function-error"),
        "",
        "case {case:?}: the run must not fault, got {:?} with {:?}",
        answered.header("x-amz-function-error"),
        answered.text()
    );
    serde_json::from_slice(&answered.body).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the handler's payload must be JSON ({error}): {:?}",
            answered.text()
        )
    })
}

/// The `eventType` CloudTrail stamps on the record of an AWS API call, as against a service
/// event or a console sign-in.
const AWS_API_CALL: &str = "AwsApiCall";

/// The form a CloudTrail event's `eventTime` is published under:
/// `yyyy-MM-dd'T'HH:mm:ss'Z'`, ISO 8601 at whole-second resolution. Written as a MASK, `d`
/// standing for one decimal digit and every other position for itself, so the check below
/// reads the whole form rather than two of its characters.
const EVENT_TIME_FORM: &str = "dddd-dd-ddTdd:dd:ddZ";

/// Whether `value` is an instant in [`EVENT_TIME_FORM`] — the form, not any one instant.
fn is_published_event_time(value: &str) -> bool {
    value.chars().count() == EVENT_TIME_FORM.chars().count()
        && value
            .chars()
            .zip(EVENT_TIME_FORM.chars())
            .all(|(read, expected)| {
                if expected == 'd' {
                    read.is_ascii_digit()
                } else {
                    read == expected
                }
            })
}

/// The principal a row's record has to name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Principal {
    /// The account's own published long-term credential, which speaks for one IAM user.
    AmbientUser,
    /// A session of an execution role, opened under the name the running function is known
    /// by: `(role name, session name)`.
    RoleSession(String, String),
}

/// What a row's batch has to carry as its `CallerReference`: a value the row itself chose,
/// or — for the row the BUS drove, whose handler makes the reference out of the event id the
/// bus minted — the label that handler appends.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reference {
    Exactly(String),
    EndingWith(&'static str),
}

/// One row: how the batch was submitted, what it named, and who the record of that call has
/// to say made it.
struct Row {
    case: &'static str,
    principal: Principal,
    paths: Vec<String>,
    reference: Reference,
}

/// Assert `identity` — a record's `userIdentity` — names `principal` and nobody else.
fn assert_identity(case: &str, identity: &Value, principal: &Principal) {
    match principal {
        Principal::AmbientUser => {
            assert_eq!(
                identity.get("type"),
                Some(&json!(IAM_USER)),
                "case {case:?}: a call signed with a long-term key is an {IAM_USER}, got \
                 {identity}"
            );
            assert_eq!(
                identity.get("arn"),
                Some(&json!(format!("arn:aws:iam::{ACCOUNT}:user/{AMBIENT_USER}"))),
                "case {case:?}: the record names the IAM user the credential speaks for, got \
                 {identity}"
            );
            assert!(
                identity.get("sessionContext").is_none(),
                "case {case:?}: a long-term credential belongs to no session, got {identity}"
            );
        }
        Principal::RoleSession(role, session) => {
            let arn = format!("arn:aws:sts::{ACCOUNT}:assumed-role/{role}/{session}");
            assert_eq!(
                identity.get("type"),
                Some(&json!(ASSUMED_ROLE)),
                "case {case:?}: a call a function made under its execution role is an \
                 {ASSUMED_ROLE}, got {identity}"
            );
            assert_eq!(
                identity.get("arn"),
                Some(&json!(arn)),
                "case {case:?}: expected the session's own ARN {arn:?}, got {identity}"
            );
            // "`<RoleId>:<RoleSessionName>`": the role's unique id is minted per run, the
            // session name is the name the run was opened under.
            let principal_id = identity
                .get("principalId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                principal_id.ends_with(&format!(":{session}")),
                "case {case:?}: expected a principalId naming the session {session:?}, got \
                 {principal_id:?}"
            );
            assert_eq!(
                identity.pointer("/sessionContext/sessionIssuer/type"),
                Some(&json!(ROLE_ISSUER)),
                "case {case:?}: the session was issued by a role, got {identity}"
            );
            assert_eq!(
                identity.pointer("/sessionContext/sessionIssuer/arn"),
                Some(&json!(format!("arn:aws:iam::{ACCOUNT}:role/{role}"))),
                "case {case:?}: the issuer is the execution role {role:?}, got {identity}"
            );
            assert_eq!(
                identity.pointer("/sessionContext/sessionIssuer/userName"),
                Some(&json!(role)),
                "case {case:?}: the issuer's name is the role's, got {identity}"
            );
        }
    }
    // WHICH credential the call was PRESENTED under, whoever it belongs to: a record names
    // it, and the rows read it back against each other below. The id itself is minted per
    // session, so nothing here reads its spelling.
    let key = identity
        .get("accessKeyId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        !key.is_empty(),
        "case {case:?}: a record names the credential the call was presented under, got \
         {identity}"
    );
}

/// The credential a record says its call was presented under.
fn presented_credential(envelope: &Value) -> String {
    envelope
        .pointer("/detail/userIdentity/accessKeyId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The one envelope of `principal`'s call among everything the sink delivered.
fn envelope_of<'held>(
    case: &str,
    held: &'held [Value],
    principal: &Principal,
) -> &'held Value {
    let wanted = match principal {
        Principal::AmbientUser => format!("arn:aws:iam::{ACCOUNT}:user/{AMBIENT_USER}"),
        Principal::RoleSession(role, session) => {
            format!("arn:aws:sts::{ACCOUNT}:assumed-role/{role}/{session}")
        }
    };
    let found: Vec<&Value> = held
        .iter()
        .filter(|envelope| {
            envelope.pointer("/detail/userIdentity/arn") == Some(&json!(wanted))
        })
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one delivered API-call event of {wanted:?}, got \
         {held:?}"
    );
    found[0]
}

/// RULE: the record a CloudFront invalidation's API-call event carries names the principal
/// that submitted the batch — the account's own credential, or the execution-role session of
/// whichever function submitted it — and the batch finishing publishes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_invalidations_api_call_event_names_the_principal_that_submitted_it() {
    let case = "an invalidation chain read through its API-call events";
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    // The emulator as it is ASSEMBLED: a handler's own SDK call is dispatched back into this
    // same router, so the invalidation it submits is this distribution's and the record of
    // that call is this account's.
    let router = setup_router(&engine);

    // The origin and the distribution over it, under an origin access control, before
    // anything is wired: every call here is the account's own, and none of them is read
    // below, the trail not being started yet.
    create_bucket(&router, case, BUCKET).await;
    put_object(&router, case, BUCKET, KEY, BYTES, &[]).await;
    let control = create_origin_access_control(&router, case, CONTROL_NAME, "always").await;
    let (distribution, _published, arn) = create_distribution(
        &router,
        case,
        CALLER_REFERENCE,
        BUCKET,
        &control,
        CACHING_OPTIMIZED,
    )
    .await;
    put_bucket_policy(
        &router,
        case,
        BUCKET,
        &policy(
            CLOUDFRONT_PRINCIPAL,
            "s3:GetObject",
            &format!("arn:aws:s3:::{BUCKET}/*"),
            Some(&format!(
                "{{\"StringEquals\":{{\"AWS:SourceArn\":\"{arn}\"}}}}"
            )),
        ),
    )
    .await;
    awaited_deployment(&router, case, &distribution).await;

    // The chain: the execution role, the two functions, the rule over this bucket's "Object
    // Created" events with both as targets, and the one statement that admits a handover.
    let (permitted, blocked) = deploy_chain(&router, case, STACK, BUCKET, &distribution).await;
    enable_event_bridge(&router, case, BUCKET).await;
    let role = format!("{STACK}-exec");

    // The audit channel, opened LAST so the only calls on it are the rows' own.
    start_trail(&router, case).await;
    let sink = open_sink(&router, case).await;

    // Row 1: the account's own credential submits a batch directly.
    let client_paths = vec![format!("{PERMITTED_PREFIX}{KEY}")];
    let client_reference = format!("{CALLER_REFERENCE}-client");
    let submitted = cloudfront(
        &router,
        "POST",
        &format!("/{API_VERSION}/distribution/{distribution}/invalidation"),
        &format!(
            "<InvalidationBatch xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
             <Paths><Quantity>1</Quantity><Items><Path>{}</Path></Items></Paths>\
             <CallerReference>{client_reference}</CallerReference>\
             </InvalidationBatch>",
            client_paths[0]
        ),
    )
    .await;
    assert_eq!(
        submitted.status,
        201,
        "case {case:?}: the client's own CreateInvalidation must succeed, got {} with {:?}",
        submitted.status,
        submitted.text()
    );

    // Row 2: a function a CLIENT invoked submits a batch under its own execution role. It is
    // the rule's UN-permitted target, invoked here directly — which is what says the control
    // below is the rule's resource-policy decision and not a function that cannot submit
    // one.
    let direct = invoke(
        &router,
        case,
        &blocked,
        &json!({
            "id": DIRECT_EVENT_ID,
            "detail": { "object": { "key": DIRECT_KEY } },
        }),
    )
    .await;
    assert!(
        direct
            .get("invalidation")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty()),
        "case {case:?}: the handler must report the invalidation it submitted, got {direct}"
    );

    // Row 3: the write that drives the chain. Everything between it and the reads below is
    // the emulator's own doing.
    put_object(&router, case, BUCKET, CHAIN_KEY, CHAIN_BYTES, &[]).await;

    let rows = vec![
        Row {
            case: "the account's own long-term credential",
            principal: Principal::AmbientUser,
            paths: client_paths,
            reference: Reference::Exactly(client_reference),
        },
        Row {
            case: "a function a client invoked directly",
            principal: Principal::RoleSession(role.clone(), blocked.clone()),
            paths: vec![format!("{BLOCKED_PREFIX}{DIRECT_KEY}")],
            reference: Reference::Exactly(format!("{DIRECT_EVENT_ID}{BLOCKED_LABEL}")),
        },
        Row {
            case: "a function a rule's target handed an Object Created event to",
            principal: Principal::RoleSession(role.clone(), permitted.clone()),
            paths: vec![format!("{PERMITTED_PREFIX}{CHAIN_KEY}")],
            reference: Reference::EndingWith(PERMITTED_LABEL),
        },
    ];

    // Each row's batch is CloudFront's own record, found by the paths it named.
    let mut submitted_ids = Vec::new();
    for row in &rows {
        let (found, held) =
            wait_for_invalidation(&router, row.case, &distribution, &row.paths).await;
        let found = found.unwrap_or_else(|| {
            panic!(
                "case {:?}: expected an invalidation of {:?}, got the invalidations {held:?}",
                row.case, row.paths
            )
        });
        match &row.reference {
            Reference::Exactly(reference) => assert_eq!(
                &found.reference, reference,
                "case {:?}: expected the batch's own CallerReference {reference:?}, got {:?}",
                row.case, found.reference
            ),
            Reference::EndingWith(label) => assert!(
                found.reference.ends_with(label) && found.reference.len() > label.len(),
                "case {:?}: expected a CallerReference the handler built, ending {label:?}, \
                 got {:?}",
                row.case,
                found.reference
            ),
        }
        submitted_ids.push(found.read_id);
    }

    // And each row's CALL is on the account's API-call channel, attributed to the principal
    // that made it.
    let delivered = awaited_envelopes(&router, case, &sink, rows.len()).await;
    assert_eq!(
        delivered.len(),
        rows.len(),
        "case {case:?}: expected one API-call event per submitted batch, got {delivered:?}"
    );
    let mut presented: Vec<(&str, String)> = Vec::new();
    for (row, submitted) in rows.iter().zip(&submitted_ids) {
        let envelope = envelope_of(row.case, &delivered, &row.principal);
        assert_eq!(
            envelope.get("source"),
            Some(&json!(CLOUDFRONT_EVENT_SOURCE)),
            "case {:?}: expected source {CLOUDFRONT_EVENT_SOURCE:?}, got {envelope}",
            row.case
        );
        assert_eq!(
            envelope.get("detail-type"),
            Some(&json!(API_CALL_DETAIL_TYPE)),
            "case {:?}: expected detail-type {API_CALL_DETAIL_TYPE:?}, got {envelope}",
            row.case
        );
        assert_eq!(
            envelope.pointer("/detail/eventName"),
            Some(&json!(CREATE_INVALIDATION)),
            "case {:?}: expected the record of a {CREATE_INVALIDATION}, got {envelope}",
            row.case
        );
        assert_eq!(
            envelope.pointer("/detail/eventSource"),
            Some(&json!("cloudfront.amazonaws.com")),
            "case {:?}: the record names the serving service, got {envelope}",
            row.case
        );
        // The KIND of record: an AWS API call that CHANGED the account, which is what a
        // lookup filters on and what decides the channel this event is on at all.
        assert_eq!(
            envelope.pointer("/detail/eventType"),
            Some(&json!(AWS_API_CALL)),
            "case {:?}: expected the record of an {AWS_API_CALL}, got {envelope}",
            row.case
        );
        assert_eq!(
            envelope.pointer("/detail/readOnly"),
            Some(&json!(false)),
            "case {:?}: submitting a batch changes the account, got {envelope}",
            row.case
        );
        // WHEN it was served: a record carries the instant in the form a CloudTrail event's
        // `eventTime` is published under, which is what an auditor parses and orders two
        // records by. The instant itself is the clock's, so only its form is read.
        let served_at = envelope
            .pointer("/detail/eventTime")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            is_published_event_time(served_at),
            "case {:?}: expected the instant the call was served, in the form \
             {EVENT_TIME_FORM}, got {served_at:?}",
            row.case
        );
        assert_eq!(
            envelope.pointer("/detail/requestParameters/distributionId"),
            Some(&json!(distribution)),
            "case {:?}: the record names the distribution the batch was submitted to, got \
             {envelope}",
            row.case
        );
        // The OUTCOME: a served call records what it answered and no error at all, and what
        // it answered is the very invalidation CloudFront now holds for this row.
        assert_eq!(
            envelope.pointer("/detail/responseElements/invalidation/id"),
            Some(&json!(submitted)),
            "case {:?}: the record's outcome is the invalidation {submitted:?} the service \
             holds, got {envelope}",
            row.case
        );
        for absent in ["errorCode", "errorMessage"] {
            assert!(
                envelope.pointer(&format!("/detail/{absent}")).is_none(),
                "case {:?}: a call the service served records no {absent}, got {envelope}",
                row.case
            );
        }
        let identity = envelope
            .pointer("/detail/userIdentity")
            .unwrap_or_else(|| panic!("case {:?}: a record names its caller: {envelope}", row.case));
        assert_identity(row.case, identity, &row.principal);
        presented.push((row.case, presented_credential(envelope)));
    }

    // One further reading of the same records: no two of these calls were presented under the
    // same credential. The account's own long-term key is not what either function's call
    // carried, and each function's execution environment holds its own session — so a record
    // naming the right principal under a credential another row also used would say the
    // attribution came from somewhere other than the call.
    for (one, other) in [(0, 1), (0, 2), (1, 2)] {
        let (one_case, one_key) = &presented[one];
        let (other_case, other_key) = &presented[other];
        assert_ne!(
            one_key, other_key,
            "case {one_case:?} vs {other_case:?}: expected each call's own credential on its \
             record, got {one_key:?} on both"
        );
    }

    // The control: the rule's sibling target, which no statement admits, was never handed
    // the write that drove the chain — so the batch its own handler would have submitted for
    // that key is nowhere, though the row above submitted one through that very function.
    let withheld = vec![format!("{BLOCKED_PREFIX}{CHAIN_KEY}")];
    let leaked = stayed_absent(&router, case, &distribution, &withheld).await;
    assert!(
        leaked.is_none(),
        "case {case:?}: no statement admits the sibling target, so expected no invalidation \
         of {withheld:?}, got {leaked:?}"
    );

    // What the CLOCK owes each batch: the terminal status the model documents. Nothing here
    // sleeps for it; each batch is watched until it reports it.
    for id in &submitted_ids {
        let status = wait_until_completed(&router, &distribution, id).await;
        assert_eq!(
            status, COMPLETED,
            "case {case:?}: the batch {id:?} never reached {COMPLETED}, last read {status:?}"
        );
    }

    // And finishing is not an API call: the channel carries nothing beyond the three records
    // above, however often it is looked at and however often the batches were read back.
    let quiet = Instant::now() + QUIET_BUDGET;
    while Instant::now() < quiet {
        let after = drained(&router, case, &sink).await;
        assert!(
            after.is_empty(),
            "case {case:?}: a batch finishing, and the reads that watched it, publish no \
             event, got {after:?}"
        );
        ::tokio::time::sleep(LOOK_INTERVAL).await;
    }
}
