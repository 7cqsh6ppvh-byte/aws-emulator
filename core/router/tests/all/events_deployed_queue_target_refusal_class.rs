// SPDX-License-Identifier: CC0-1.0

//! WHICH class a dead letter carries for a CloudFormation-DEPLOYED Amazon SQS target whose
//! deployed resource policy does not authorize this service's send, over the FORMS such a
//! document takes — end to end over the real `MultiServiceRouter` with CloudFormation,
//! EventBridge, Amazon SQS and KMS mounted on one engine.
//!
//! RULE: EventBridge assumes no role for an Amazon SQS target — the send is authorized by the
//! destination queue's own resource policy alone — and the dead letter it writes for a send
//! that service REFUSED reports that service's answer: the `ERROR_MESSAGE` carries the answer
//! in full and the `ERROR_CODE` is the class of the error code INSIDE it, never a verdict this
//! service reached about why the send was withheld. Amazon SQS models no authorization failure
//! on `SendMessage` at all — its errors are `InvalidAddress`, `InvalidMessageContents`,
//! `InvalidSecurity`, the `Kms*` family, `QueueDoesNotExist`, `RequestThrottled` and
//! `UnsupportedOperation` (`smithy_query(query="operation", operation="SendMessage",
//! model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`)
//! — because it does not disclose a queue it will not let the caller write to: it answers
//! `QueueDoesNotExist`, HTTP 400 under the `awsQueryError` code
//! `AWS.SimpleQueueService.NonExistentQueue` (`smithy_query(query="shape",
//! shape="QueueDoesNotExist", model_path="…")`), under fixed text stating the absence and the
//! want of access without saying which holds. So every delivery a document in force over the
//! queue withheld lands in the RESOURCE class, whatever shape that document takes — and the
//! queue was there all along, which a client sees by writing to it itself.
//!
//! The one refusal of such a send that really is an authorization failure is the one that
//! service RELAYS for the key an encrypted queue's messages are sealed under
//! (`KMS.AccessDeniedException`, `smithy_query(query="shape", shape="KmsAccessDenied",
//! model_path="…")`), and the class read off THAT answer is the PERMISSION one: the
//! discriminator is which refusal the target's service actually answered, so the classifier
//! cannot be flipped wholesale either way.
//!
//! None of it depends on HOW the queue, its document, its key or the rule came to exist: a
//! stack's `AWS::SQS::QueuePolicy`, `AWS::KMS::Key` and `AWS::Events::Rule` leave behind the
//! same document, key, rule and target a client's own `SetQueueAttributes`, `CreateKey`,
//! `PutRule` and `PutTargets` do, and the delivery reads them in the services that own them.
//!
//! The rows differ along what the rule generalises over, and nothing else: the FORM the
//! deployed document takes (none declared at all, an outright `Deny` of this service's send, a
//! `Deny` beside a grant of it, a grant scoped by `aws:SourceArn` to ANOTHER rule the same
//! stack deploys, a grant of another action of the same service, a grant of the send to
//! another service principal, a grant naming the stack's OTHER queue as its resource, and a
//! grant that admits the send) and whether the deployed queue is sealed under a deployed key
//! whose own policy admits this service nothing.
//!
//! Four crates have to agree for that to hold — CloudFormation provisions the bus, the queues,
//! the documents, the key and the rule with its per-target `RetryPolicy`/`DeadLetterConfig`;
//! EventBridge matches, decides the send against the queue's document and dead-letters what it
//! could not hand over; Amazon SQS holds the queues and both documents; KMS decides the data
//! key — so the suite lives here rather than in any one crate. Every observation is made where
//! a client makes one: on the two queues the stack publishes.
//!
//! `service-com-amazonaws-eventbridge-awsevents`'s own
//! `tests/all/queue_target_policy_authorization.rs` is the suite for WHICH documents admit the
//! send, and `tests/all/cloudformation_events_queue_target_dead_letter_boundary.rs` the suite
//! for the deployed pipeline whose target carries no document and the stack update that grants
//! it the send. This one is the suite for the deployed document's FORM making no difference to
//! the class, and for the one deployed refusal that is the permission class.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{form_encode, outputs_of};

/// The Region every request here is signed for — the one `wait_for_stack_status` polls in.
const REGION: &str = "us-east-1";

/// The `source` the deployed rule matches on, and one no target of this stack is reached by.
const SOURCE: &str = "sim2real.events.deployed-queue-target";
const OTHER_SOURCE: &str = "sim2real.events.deployed-queue-target.unmatched";

/// The `detail-type` every event this suite publishes carries.
const DETAIL_TYPE: &str = "Deployed Queue Target Probe";

/// The service principal EventBridge hands a resource-policy-governed target over as.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// A service principal that is not this one, which a grant of the send may name instead.
const OTHER_PRINCIPAL: &str = "sns.amazonaws.com";

/// The action a delivery to a queue target performs on that queue, and one it does not.
const SEND_MESSAGE: &str = "sqs:SendMessage";
const OTHER_QUEUE_ACTION: &str = "sqs:ReceiveMessage";

/// The stack status this suite waits for.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The dead-letter message attributes EventBridge adds to an undeliverable event.
const RULE_ARN_ATTRIBUTE: &str = "RULE_ARN";
const TARGET_ARN_ATTRIBUTE: &str = "TARGET_ARN";
const ERROR_CODE_ATTRIBUTE: &str = "ERROR_CODE";
const ERROR_MESSAGE_ATTRIBUTE: &str = "ERROR_MESSAGE";

/// The two further attributes a RETRIED delivery's dead letter carries, which a refusal
/// nothing retries does not.
const RETRY_ATTEMPTS_ATTRIBUTE: &str = "RETRY_ATTEMPTS";
const EXHAUSTED_RETRY_CONDITION_ATTRIBUTE: &str = "EXHAUSTED_RETRY_CONDITION";

/// The classes EventBridge reports for a refused delivery — written out here rather than read
/// from any implementation, so a wrong class cannot make this suite pass. Which one a delivery
/// the target's service ANSWERED lands in is the class of that answer's own error code: the
/// resource one for a not-found code, the permission one for an authorization code.
const NO_RESOURCE: &str = "NO_RESOURCE";
const NO_PERMISSIONS: &str = "NO_PERMISSIONS";

/// The name Amazon SQS's own error metadata carries, and the answer it gives a sender no
/// document in force over the queue permitted: its not-found class, under fixed text in its
/// entirety — nothing of the request, of the queue or of the account appears in it.
const SQS_SERVICE_NAME: &str = "AmazonSQS";
const QUEUE_NOT_DISCLOSED_CODE: &str = "AWS.SimpleQueueService.NonExistentQueue";
const QUEUE_NOT_DISCLOSED_STATUS: u16 = 400;
const QUEUE_NOT_DISCLOSED_SENTENCE: &str =
    "The specified queue does not exist or you do not have access to it.";

/// The code and status that service relays when the key an ENCRYPTED queue's messages are
/// sealed under withholds the data key — the one refusal of a send it answers as an
/// authorization failure — and the call that refusal is about.
const KEY_WITHHELD_CODE: &str = "KMS.AccessDeniedException";
const KEY_WITHHELD_STATUS: u16 = 400;
const DATA_KEY_ACTION: &str = "kms:GenerateDataKey";

/// What closes the metadata block an AWS answer carries, after the id of the refused call.
const ANSWER_TAIL: &str = "; Proxy: null)";

/// How long a wait for work the clock owes gives up after, and how often it looks meanwhile.
/// The wait is on the CONDITION (a message is there), never on a span: generous enough that a
/// host running many suites at once reaches it rather than the deadline.
const WORK_WAIT: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(25);

/// How many looks a queue that must stay EMPTY is given: what such a queue holds is settled by
/// the time the delivery or the dead letter has arrived, so these are margin.
const QUIET_LOOKS: usize = 4;

/// CloudFormation, EventBridge, Amazon SQS and KMS over ONE engine, as `core/router/src/lib.rs`
/// mounts them: the four services that have to agree for the rule above to hold, and the four
/// the deployment's own calls reach.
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
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature is never checked: this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One CloudFormation `awsQuery` call that must answer 200.
async fn cloudformation(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CloudFormation {action}, got {status} with {text}"
    );
    text
}

/// One `X-Amz-Target` RPC call, as its status and parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`) that must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "events", "AWSEvents", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`) that must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "sqs", "AmazonSQS", "1.0", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// Every message the queue at `url` holds right now, with its message attributes — which is
/// how a client reads what EventBridge recorded on a dead letter.
async fn received(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let answered = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "MessageAttributeNames": ["All"],
        }),
    )
    .await;
    answered["Messages"].as_array().cloned().unwrap_or_default()
}

/// Look at the queue at `url` until it holds at least one message or [`WORK_WAIT`] has passed,
/// and answer everything it handed over.
async fn wait_for_messages(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let giving_up_at = Instant::now() + WORK_WAIT;
    let mut held: Vec<Value> = Vec::new();
    loop {
        held.extend(received(router, case, url).await);
        if !held.is_empty() || Instant::now() >= giving_up_at {
            return held;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Everything the queue at `url` held over a run of looks, for a queue that must hold nothing.
async fn stayed_quiet(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let mut held: Vec<Value> = Vec::new();
    for _ in 0..QUIET_LOOKS {
        held.extend(received(router, case, url).await);
        if !held.is_empty() {
            return held;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    held
}

/// The string value of one message attribute.
fn attribute(message: &Value, name: &str) -> String {
    message["MessageAttributes"][name]["StringValue"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Whether `request_id` is an AWS request id: a UUID in the canonical 8-4-4-4-12 form.
fn is_request_id(request_id: &str) -> bool {
    request_id.split('-').map(str::len).eq([8, 4, 4, 4, 12])
}

/// A statement list wrapped as a policy document.
fn document(statements: Vec<Value>) -> Value {
    json!({ "Version": "2012-10-17", "Statement": statements })
}

/// One statement about a service principal: `effect` of `action` on `resource`, scoped by
/// `condition` when the row states one. `resource` is written as the template names it, which
/// for a resource of the same stack is its own `Fn::GetAtt … Arn`.
fn statement(
    effect: &str,
    principal: &str,
    action: &str,
    resource: Value,
    condition: Option<Value>,
) -> Value {
    let mut written = json!({
        "Effect": effect,
        "Principal": { "Service": principal },
        "Action": action,
        "Resource": resource,
    });
    if let Some(condition) = condition {
        written["Condition"] = condition;
    }
    written
}

/// The condition a least-privilege queue policy scopes a grant by: the deliveries of ONE rule.
fn from_rule(rule_arn: &str) -> Value {
    json!({ "ArnEquals": { "aws:SourceArn": rule_arn } })
}

/// The key policy `CreateKey` writes for a new key when no other is asked for: the account
/// root's own authority over it, and nothing for any service principal.
fn account_root_key_policy(account: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Id": "key-default-1",
        "Statement": [{
            "Sid": "Enable IAM User Permissions",
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{account}:root") },
            "Action": "kms:*",
            "Resource": "*",
        }],
    })
}

/// What a row's template refers to the stack's own resources by, and the ARNs its rules carry.
struct Refs {
    /// How a document names the target queue and the dead-letter queue: each resource's own
    /// `Fn::GetAtt … Arn`, which resolves to what the owning service minted.
    target: Value,
    dead_letter: Value,
    /// The ARN of the rule whose delivery is under test, and of the second rule the same stack
    /// deploys — the one a grant scoped to ANOTHER rule's deliveries names.
    rule_arn: String,
    other_rule_arn: String,
    /// The account every deployed resource belongs to.
    account: String,
}

/// What a row expects of the one matching event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expected {
    /// The send is admitted: the envelope arrives on the target queue and nothing is parked.
    Delivered,
    /// Amazon SQS refuses the send without disclosing the queue, so the dead letter carries
    /// that answer and the class its not-found code belongs to.
    Undisclosed,
    /// Amazon SQS relays the refusal the queue's KEY decided, so the dead letter carries the
    /// nested answer and the class its authorization code belongs to.
    KeyWithheld,
}

impl Expected {
    /// The class the dead letter's `ERROR_CODE` carries for this answer.
    fn class(self) -> &'static str {
        match self {
            Self::Delivered => "",
            Self::Undisclosed => NO_RESOURCE,
            Self::KeyWithheld => NO_PERMISSIONS,
        }
    }
}

/// One row of the table.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The statements the stack's `AWS::SQS::QueuePolicy` for the TARGET queue declares — empty
    /// for a row whose stack declares no document for that queue at all.
    statements: fn(&Refs) -> Vec<Value>,
    /// Whether the deployed target queue is sealed under the stack's own key, whose policy
    /// admits this service nothing.
    encrypted: bool,
    expected: Expected,
}

/// The documents that WITHHOLD the send, each deployed as the stack's own
/// `AWS::SQS::QueuePolicy` for the target queue.
fn withholding_rows() -> Vec<Row> {
    vec![
        Row {
            case: "the stack declares no document for the target queue at all",
            stack: "deployed-target-no-document",
            statements: |_| Vec::new(),
            encrypted: false,
            expected: Expected::Undisclosed,
        },
        Row {
            case: "a deployed document denying this service's send outright",
            stack: "deployed-target-denied",
            statements: |refs| {
                vec![statement(
                    "Deny",
                    EVENTS_PRINCIPAL,
                    SEND_MESSAGE,
                    refs.target.clone(),
                    None,
                )]
            },
            encrypted: false,
            expected: Expected::Undisclosed,
        },
        Row {
            case: "a deployed document denying the send beside a grant of it",
            stack: "deployed-target-granted-and-denied",
            statements: |refs| {
                vec![
                    statement(
                        "Allow",
                        EVENTS_PRINCIPAL,
                        SEND_MESSAGE,
                        refs.target.clone(),
                        None,
                    ),
                    statement(
                        "Deny",
                        EVENTS_PRINCIPAL,
                        SEND_MESSAGE,
                        refs.target.clone(),
                        None,
                    ),
                ]
            },
            encrypted: false,
            expected: Expected::Undisclosed,
        },
        Row {
            case: "a deployed grant scoped by aws:SourceArn to the stack's other rule",
            stack: "deployed-target-other-rule",
            statements: |refs| {
                vec![statement(
                    "Allow",
                    EVENTS_PRINCIPAL,
                    SEND_MESSAGE,
                    refs.target.clone(),
                    Some(from_rule(&refs.other_rule_arn)),
                )]
            },
            encrypted: false,
            expected: Expected::Undisclosed,
        },
        Row {
            case: "a deployed grant of another action of the same service",
            stack: "deployed-target-other-action",
            statements: |refs| {
                vec![statement(
                    "Allow",
                    EVENTS_PRINCIPAL,
                    OTHER_QUEUE_ACTION,
                    refs.target.clone(),
                    None,
                )]
            },
            encrypted: false,
            expected: Expected::Undisclosed,
        },
        Row {
            case: "a deployed grant of the send to another service principal",
            stack: "deployed-target-other-principal",
            statements: |refs| {
                vec![statement(
                    "Allow",
                    OTHER_PRINCIPAL,
                    SEND_MESSAGE,
                    refs.target.clone(),
                    None,
                )]
            },
            encrypted: false,
            expected: Expected::Undisclosed,
        },
        Row {
            case: "a deployed grant naming the stack's dead-letter queue as its resource",
            stack: "deployed-target-other-resource",
            statements: |refs| {
                vec![statement(
                    "Allow",
                    EVENTS_PRINCIPAL,
                    SEND_MESSAGE,
                    refs.dead_letter.clone(),
                    None,
                )]
            },
            encrypted: false,
            expected: Expected::Undisclosed,
        },
    ]
}

/// The two rows whose deployed document ADMITS the send: one plain queue, which takes the
/// event, and one sealed under a key that admits this service nothing, whose service relays
/// the key's own authorization refusal.
fn admitted_rows() -> Vec<Row> {
    vec![
        Row {
            case: "a deployed grant of the send on the target queue",
            stack: "deployed-target-granted",
            statements: |refs| {
                vec![statement(
                    "Allow",
                    EVENTS_PRINCIPAL,
                    SEND_MESSAGE,
                    refs.target.clone(),
                    None,
                )]
            },
            encrypted: false,
            expected: Expected::Delivered,
        },
        Row {
            case: "a deployed grant of the send on a queue sealed under the stack's own key",
            stack: "deployed-target-sealed",
            statements: |refs| {
                vec![statement(
                    "Allow",
                    EVENTS_PRINCIPAL,
                    SEND_MESSAGE,
                    refs.target.clone(),
                    None,
                )]
            },
            encrypted: true,
            expected: Expected::KeyWithheld,
        },
    ]
}

/// The template one row deploys: a custom event bus, the target queue (sealed under the
/// stack's own key where the row asks for it), the dead-letter queue with a grant of this
/// service's send on IT, the row's own document for the target queue where it declares one,
/// the rule whose single target is that queue — carrying a `RetryPolicy` allowing no retries
/// and the `DeadLetterConfig` naming the dead-letter queue — and a second rule on the same bus,
/// whose ARN is the one a grant scoped to another rule's deliveries names.
fn template(row: &Row, refs: &Refs) -> String {
    let stack = row.stack;
    let mut target_queue = json!({
        "Type": "AWS::SQS::Queue",
        "Properties": { "QueueName": format!("{stack}-target") },
    });
    let mut resources = json!({
        "Bus": {
            "Type": "AWS::Events::EventBus",
            "Properties": { "Name": format!("{stack}-bus") },
        },
        "Dlq": {
            "Type": "AWS::SQS::Queue",
            "Properties": { "QueueName": format!("{stack}-dlq") },
        },
        "DlqPolicy": {
            "Type": "AWS::SQS::QueuePolicy",
            "Properties": {
                "Queues": [{ "Ref": "Dlq" }],
                "PolicyDocument": document(vec![statement(
                    "Allow",
                    EVENTS_PRINCIPAL,
                    SEND_MESSAGE,
                    refs.dead_letter.clone(),
                    None,
                )]),
            },
        },
        "Rule": {
            "Type": "AWS::Events::Rule",
            "Properties": {
                "Name": format!("{stack}-rule"),
                "EventBusName": { "Ref": "Bus" },
                "EventPattern": { "source": [SOURCE], "detail-type": [DETAIL_TYPE] },
                "State": "ENABLED",
                "Targets": [{
                    "Id": "queue",
                    "Arn": { "Fn::GetAtt": ["TargetQueue", "Arn"] },
                    // No retries: a refusal of the send is not retried, so the one matching
                    // event is parked once and the dead letter names no retry accounting.
                    "RetryPolicy": {
                        "MaximumRetryAttempts": 0,
                        "MaximumEventAgeInSeconds": 60,
                    },
                    "DeadLetterConfig": { "Arn": { "Fn::GetAtt": ["Dlq", "Arn"] } },
                }],
            },
        },
        "OtherRule": {
            "Type": "AWS::Events::Rule",
            "Properties": {
                "Name": format!("{stack}-other-rule"),
                "EventBusName": { "Ref": "Bus" },
                "EventPattern": { "source": [OTHER_SOURCE] },
                "State": "ENABLED",
            },
        },
    });
    if row.encrypted {
        resources["Key"] = json!({
            "Type": "AWS::KMS::Key",
            "Properties": { "KeyPolicy": account_root_key_policy(&refs.account) },
        });
        target_queue["Properties"]["KmsMasterKeyId"] = json!({ "Fn::GetAtt": ["Key", "Arn"] });
    }
    resources["TargetQueue"] = target_queue;
    let statements = (row.statements)(refs);
    if !statements.is_empty() {
        resources["TargetPolicy"] = json!({
            "Type": "AWS::SQS::QueuePolicy",
            "Properties": {
                "Queues": [{ "Ref": "TargetQueue" }],
                "PolicyDocument": document(statements),
            },
        });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": {
            "TargetUrl": { "Value": { "Ref": "TargetQueue" } },
            "TargetArn": { "Value": { "Fn::GetAtt": ["TargetQueue", "Arn"] } },
            "DlqUrl": { "Value": { "Ref": "Dlq" } },
            "DlqArn": { "Value": { "Fn::GetAtt": ["Dlq", "Arn"] } },
            "RuleName": { "Value": { "Ref": "Rule" } },
            "RuleArn": { "Value": { "Fn::GetAtt": ["Rule", "Arn"] } },
            "OtherRuleArn": { "Value": { "Fn::GetAtt": ["OtherRule", "Arn"] } },
            "BusName": { "Value": { "Ref": "Bus" } },
        },
    })
    .to_string()
}

/// Publish one entry onto `bus` and answer the `EventId` EventBridge minted for it: the
/// envelope a target is handed — and the one a dead letter parks — carries that id as its `id`.
async fn publish(
    router: &MultiServiceRouter,
    case: &str,
    bus: &str,
    source: &str,
    marker: &str,
) -> String {
    let answered = events(
        router,
        case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": source,
                "DetailType": DETAIL_TYPE,
                "EventBusName": bus,
                "Detail": json!({ "probe": marker }).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {case:?}: expected the entry to be accepted, got {answered}"
    );
    answered["Entries"][0]["EventId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the accepted entry to carry an EventId, got {answered}")
        })
        .to_string()
}

/// Whether any of `held` carries `event_id` in its body.
fn holds(held: &[Value], event_id: &str) -> bool {
    held.iter().any(|message| {
        message["Body"]
            .as_str()
            .is_some_and(|body| body.contains(event_id))
    })
}

/// Deploy one row's stack, publish one matching event onto its bus and check what the row
/// expects of it: the class and the answer on the dead letter for a send the deployed
/// documents withheld, or the envelope on the target queue for one they admit.
async fn check(row: &Row) {
    let case = row.case;
    let router = build_router();
    let account = engine::emulator_account_id().to_string();
    // The ARNs the stack's two rules will carry: a rule on a bus other than the account's
    // `default` one names that bus, and both names are the template's own, so a document the
    // template declares can name either rule before the stack exists.
    let refs = Refs {
        target: json!({ "Fn::GetAtt": ["TargetQueue", "Arn"] }),
        dead_letter: json!({ "Fn::GetAtt": ["Dlq", "Arn"] }),
        rule_arn: format!(
            "arn:aws:events:{REGION}:{account}:rule/{}-bus/{}-rule",
            row.stack, row.stack
        ),
        other_rule_arn: format!(
            "arn:aws:events:{REGION}:{account}:rule/{}-bus/{}-other-rule",
            row.stack, row.stack
        ),
        account,
    };

    cloudformation(
        &router,
        case,
        "CreateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", &template(row, &refs)),
        ],
    )
    .await;
    let (status, described) = wait_for_stack_status(&router, row.stack, CREATE_COMPLETE).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the stack to deploy, got {status} with {described}"
    );
    let outputs = outputs_of(&described);
    let published = |name: &str| {
        outputs.get(name).cloned().unwrap_or_else(|| {
            panic!("case {case:?}: expected the stack to publish {name}, got {described}")
        })
    };
    let target_url = published("TargetUrl");
    let target_arn = published("TargetArn");
    let dead_letter_url = published("DlqUrl");
    let dead_letter_arn = published("DlqArn");
    let bus = published("BusName");
    let rule_name = published("RuleName");
    let rule_arn = published("RuleArn");
    for (name, deployed, named) in [
        ("rule", &rule_arn, &refs.rule_arn),
        ("other rule", &published("OtherRuleArn"), &refs.other_rule_arn),
    ] {
        assert_eq!(
            deployed, named,
            "case {case:?}: expected the deployed {name} to carry the ARN a scoped grant names \
             it by"
        );
    }

    // The deployed document and key landed on the queue the delivery reads them from, which is
    // the queue Amazon SQS itself reports — not a copy of the stack's declaration.
    let read = sqs(
        &router,
        case,
        "GetQueueAttributes",
        &json!({
            "QueueUrl": &target_url,
            "AttributeNames": ["QueueArn", "Policy", "KmsMasterKeyId"],
        }),
    )
    .await;
    assert_eq!(
        read["Attributes"]["QueueArn"].as_str(),
        Some(target_arn.as_str()),
        "case {case:?}: expected the deployed queue to report the ARN the stack published, got \
         {read}"
    );
    let carried = read["Attributes"]["Policy"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        carried.is_empty(),
        (row.statements)(&refs).is_empty(),
        "case {case:?}: expected the queue to carry a document exactly when the stack declares \
         one for it, got {carried:?}"
    );
    let sealed = !read["Attributes"]["KmsMasterKeyId"]
        .as_str()
        .unwrap_or_default()
        .is_empty();
    assert_eq!(
        sealed, row.encrypted,
        "case {case:?}: expected the deployed queue to be sealed under a key exactly when the \
         stack declares one, got {read}"
    );

    // The deployed target reads back with the two per-target documents the dead-letter path is
    // governed by.
    let listed = events(
        &router,
        case,
        "ListTargetsByRule",
        &json!({ "Rule": &rule_name, "EventBusName": &bus }),
    )
    .await;
    let target = &listed["Targets"][0];
    assert_eq!(
        target["Arn"].as_str(),
        Some(target_arn.as_str()),
        "case {case:?}: expected the target to name the deployed queue, got {listed}"
    );
    assert_eq!(
        target["DeadLetterConfig"]["Arn"].as_str(),
        Some(dead_letter_arn.as_str()),
        "case {case:?}: expected the target's DeadLetterConfig to name the deployed dead-letter \
         queue, got {listed}"
    );

    // An entry the rule's pattern does not name, published first so the waits below give it
    // every chance to arrive somewhere it must not.
    let unmatched = publish(&router, case, &bus, OTHER_SOURCE, "unmatched").await;
    let matched = publish(&router, case, &bus, SOURCE, "matched").await;

    if row.expected == Expected::Delivered {
        let delivered = wait_for_messages(&router, case, &target_url).await;
        assert!(
            holds(&delivered, &matched),
            "case {case:?}: expected the envelope on the queue the deployed document admits the \
             send to, got {delivered:?}"
        );
        assert!(
            !holds(&delivered, &unmatched),
            "case {case:?}: expected the event the pattern does not name to reach nothing, got \
             {delivered:?}"
        );
        let parked = stayed_quiet(&router, case, &dead_letter_url).await;
        assert!(
            parked.is_empty(),
            "case {case:?}: a delivery that was made is dead-lettered nowhere, got {parked:?}"
        );
        return;
    }

    let dead_letters = wait_for_messages(&router, case, &dead_letter_url).await;
    assert_eq!(
        dead_letters.len(),
        1,
        "case {case:?}: expected exactly one dead letter for a delivery nothing retries, got \
         {dead_letters:?}"
    );
    let parked = &dead_letters[0];
    assert!(
        holds(&dead_letters, &matched),
        "case {case:?}: expected the dead-lettered body to be the envelope carrying the \
         published event's id {matched:?}, got {parked:?}"
    );
    assert!(
        !holds(&dead_letters, &unmatched),
        "case {case:?}: expected the event the pattern does not name to reach nothing, got \
         {parked:?}"
    );

    // The rule and the target the delivery failed for, read from this service's own state.
    for (name, expected) in [
        (RULE_ARN_ATTRIBUTE, rule_arn.clone()),
        (TARGET_ARN_ATTRIBUTE, target_arn.clone()),
        (ERROR_CODE_ATTRIBUTE, row.expected.class().to_string()),
    ] {
        let actual = attribute(parked, name);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the dead letter's {name} {expected:?}, got {actual:?} in \
             {parked:?}"
        );
    }

    // The answer beside that class, which is the one the target's own service gave.
    let reported = attribute(parked, ERROR_MESSAGE_ATTRIBUTE);
    match row.expected {
        Expected::Undisclosed => {
            // Fixed text in its entirety but for the id of the ONE refused call.
            let head = format!(
                "{QUEUE_NOT_DISCLOSED_SENTENCE} (Service: {SQS_SERVICE_NAME}; Status Code: \
                 {QUEUE_NOT_DISCLOSED_STATUS}; Error Code: {QUEUE_NOT_DISCLOSED_CODE}; Request \
                 ID: "
            );
            let request_id = reported
                .strip_prefix(head.as_str())
                .and_then(|rest| rest.strip_suffix(ANSWER_TAIL))
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected the answer that service gives a send it will \
                         not disclose the queue of, got {reported:?}"
                    )
                });
            assert!(
                is_request_id(request_id),
                "case {case:?}: expected the refused call's own request id between the fixed \
                 text, got {request_id:?}"
            );
            // That answer discloses nothing of the send it refused.
            for undisclosed in [target_arn.as_str(), EVENTS_PRINCIPAL, SEND_MESSAGE] {
                assert!(
                    !reported.contains(undisclosed),
                    "case {case:?}: expected {undisclosed:?} NOT to be disclosed by that answer, \
                     got {reported:?}"
                );
            }
        }
        Expected::KeyWithheld => {
            let relayed = format!(
                "(Service: {SQS_SERVICE_NAME}; Status Code: {KEY_WITHHELD_STATUS}; Error Code: \
                 {KEY_WITHHELD_CODE}; Request ID: "
            );
            assert!(
                reported.contains(relayed.as_str()),
                "case {case:?}: expected the target's service to relay the key's own refusal, \
                 got {reported:?}"
            );
            assert!(
                reported.contains(DATA_KEY_ACTION) && reported.contains(EVENTS_PRINCIPAL),
                "case {case:?}: expected the relayed refusal to name the data-key call it was \
                 made for, got {reported:?}"
            );
            assert!(
                !reported.contains(QUEUE_NOT_DISCLOSED_CODE),
                "case {case:?}: an authorization refusal is not answered under that service's \
                 not-found code, got {reported:?}"
            );
        }
        Expected::Delivered => unreachable!("a delivered row returns above"),
    }

    // A refusal of the send is not retryable, so nothing was retried and the dead letter names
    // no retry count and no exhausted bound.
    for name in [
        RETRY_ATTEMPTS_ATTRIBUTE,
        EXHAUSTED_RETRY_CONDITION_ATTRIBUTE,
    ] {
        assert!(
            parked["MessageAttributes"][name].is_null(),
            "case {case:?}: a refusal nothing retries carries no {name}, got {parked:?}"
        );
    }

    // Nothing was enqueued on the target itself.
    let withheld = stayed_quiet(&router, case, &target_url).await;
    assert!(
        withheld.is_empty(),
        "case {case:?}: a withheld send enqueues nothing on the target, got {withheld:?}"
    );

    if row.expected == Expected::Undisclosed {
        // The class names the ANSWER the delivery got, not a reading of whether the queue is
        // there: the client's own write reaches the very queue that answer refused to disclose.
        let written = format!("a client's own write to {target_arn}");
        sqs(
            &router,
            case,
            "SendMessage",
            &json!({ "QueueUrl": &target_url, "MessageBody": &written }),
        )
        .await;
        let held = wait_for_messages(&router, case, &target_url).await;
        assert!(
            held.iter().any(|message| message["Body"].as_str() == Some(written.as_str())),
            "case {case:?}: expected the queue whose absence that answer did not claim to take \
             the client's own write, got {held:?}"
        );
    }
}

/// RULE: every FORM a deployed document takes that withholds this service's send is answered by
/// Amazon SQS under its own not-found code, so the dead letter carries that answer and the
/// RESOURCE class — and the queue was there all along, which the client sees by writing to it
/// itself.
#[tokio::test]
async fn a_deployed_document_withholding_the_send_dead_letters_under_the_resource_class() {
    for row in withholding_rows() {
        check(&row).await;
    }
}

/// RULE: a deployed document that ADMITS the send delivers the envelope, and the one refusal of
/// such a send the target's service answers as an authorization failure — the one it relays for
/// the key the queue is sealed under — carries the PERMISSION class instead, so the
/// classification follows the answering service rather than the fact that a delivery failed.
#[tokio::test]
async fn a_deployed_document_admitting_the_send_delivers_unless_the_key_withholds_it() {
    for row in admitted_rows() {
        check(&row).await;
    }
}
