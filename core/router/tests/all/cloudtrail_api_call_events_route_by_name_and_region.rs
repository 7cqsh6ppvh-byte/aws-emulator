// SPDX-License-Identifier: CC0-1.0

//! WHICH rule of WHICH Region a CloudTrail-derived management event reaches, driven against
//! the emulator a customer STARTS: the built binary, on its own port, with request
//! authentication on, reached over TLS with SigV4-signed calls.
//!
//! RULE: while a trail of the account is logging management events of a call's read/write
//! class, every control-plane call the account serves is ALSO published onto the DEFAULT
//! event bus of the Region the call's record is filed in — the partition's leader Region for a
//! GLOBAL service, the Region the call was served in for a REGIONAL one — with `source`
//! `aws.<endpoint-prefix>` of the serving service, `detail-type`
//! `AWS API Call via CloudTrail` and the CloudTrail record of the call as `detail`; so a rule
//! is handed exactly those published events its pattern agrees with, and nothing a bus of
//! another Region carries.
//!
//! The rows are the rules a client scoping audit automation writes, each on its own queue so
//! what arrived at one is never read as another's: two rules of the leader Region differing
//! ONLY in the `detail.eventName` they pin, one rule of a second Region naming both services
//! and every one of those event names, and the two near misses of the Region split — the
//! regional service's event name on the leader Region's bus, and the global service's on the
//! second Region's. Three writes are then made — two calls of the global service and one of
//! the regional service — so every row reads as both halves of the rule at once: the call it
//! names arrives, and the calls it does not (its sibling's event name, and an event published
//! in another Region) do not.
//!
//! The sibling suites pin the neighbouring halves of this channel:
//! `all/cloudtrail_api_call_events_by_region` spans the Region split in process,
//! `all/cloudtrail_iam_api_call_events_on_a_started_emulator` one rule of the leader Region on
//! the started binary, and `all/events_queue_target_grant_forms` the document that admits the
//! hand-over to a queue. What this suite adds is the REGIONAL service's own delivery in a
//! second Region on the started binary, beside the event-name discrimination of two rules of
//! one bus.
//!
//! Every assertion quotes the emulator's own log, which is where a delivery that could not be
//! made says so. The emulator is started and signed for through the one `pub(crate)` harness
//! of this test target (`all/cfn_deployed_pipeline_on_a_started_emulator`), so nothing about
//! how the binary is started or a call is signed is written a second time here.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;

/// The partition's leader Region: where a GLOBAL service's management events are filed, so the
/// Region whose default bus carries them and where the trail of this suite is created. It is
/// the Region the shared harness signs its own helpers for
/// (`crate::cfn_deployed_pipeline_on_a_started_emulator::REGION`).
const LEADER_REGION: &str = crate::cfn_deployed_pipeline_on_a_started_emulator::REGION;

/// The comparison Region: where the regional calls below are served, and where the third rule
/// watches its own Region's bus.
const OTHER_REGION: &str = "us-west-2";

/// The account every emulated resource belongs to (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// IAM's API version, which every awsQuery form body of it carries.
const IAM_API_VERSION: &str = "2010-05-08";

/// The `detail-type` CloudTrail's management-event fan-out carries
/// (`service_common::api_call_events::API_CALL_DETAIL_TYPE`). Spelled out here rather than
/// imported from a service crate, so a wrong constant in the implementation cannot make this
/// suite pass.
const API_CALL_DETAIL_TYPE: &str = "AWS API Call via CloudTrail";

/// The `source` an event published for an IAM call carries, and the `eventSource` the record
/// inside it names.
const IAM_EVENT_SOURCE: &str = "aws.iam";
const IAM_RECORD_SOURCE: &str = "iam.amazonaws.com";

/// The same two values for Amazon SQS, the REGIONAL service of this suite.
const SQS_EVENT_SOURCE: &str = "aws.sqs";
const SQS_RECORD_SOURCE: &str = "sqs.amazonaws.com";

/// The three writes this suite makes, as their records name them.
const CREATE_ROLE: &str = "CreateRole";
const DELETE_ROLE: &str = "DeleteRole";
const TAG_QUEUE: &str = "TagQueue";

/// The role the two global-service writes create and remove.
const ROLE: &str = "api-call-event-routing";

/// The trail and the bucket it delivers into.
const TRAIL: &str = "api-call-event-routing";
const BUCKET: &str = "api-call-event-routing-trail";

/// The input transformation every target of the FIRST case delivers through — the shape a
/// client wires an audit consumer with: the rule that matched, and the whole event beside it.
/// The two placeholders are EventBridge's own reserved fills. The second case installs targets
/// carrying no transformation at all, which is the other wiring a client writes.
const INPUT_TEMPLATE: &str =
    r#"{"rule": "<aws.events.rule-name>", "event": <aws.events.event.json>}"#;

/// The trust policy the role is created with.
const TRUST_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"AWS":"arn:aws:iam::000000000000:root"},"Action":"sts:AssumeRole"}]}"#
);

/// How long a delivery is waited for. Generous: every wait is on the CONDITION (the envelope
/// arriving), and this is only the point at which waiting longer cannot help.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long the client waits on one `ReceiveMessage`, in seconds — "The duration (in seconds)
/// for which the call waits for a message to arrive in the queue before returning"
/// (`ReceiveMessageRequest$WaitTimeSeconds`). A long poll is how a consumer of this channel
/// waits for a delivery it cannot otherwise be told about.
const WAIT_TIME_SECONDS: u64 = 2;

/// `text` as JSON, or null for a body that is not JSON at all.
fn parsed(text: &str) -> Value {
    if text.is_empty() {
        return Value::Null;
    }
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// One Amazon SQS call in `region`, which must answer 200.
fn sqs(started: &Started, region: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = started.rpc_in_region(
        region,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    );
    let answered = parsed(&text);
    assert_eq!(
        status, 200,
        "Amazon SQS {operation} in {region} must answer 200, got {status} with {answered}; \
         the log:\n{}",
        started.log()
    );
    answered
}

/// One EventBridge call in `region`, which must answer 200.
fn events(started: &Started, region: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = started.rpc_in_region(
        region,
        "events",
        &format!("AWSEvents.{operation}"),
        "application/x-amz-json-1.1",
        body,
    );
    let answered = parsed(&text);
    assert_eq!(
        status, 200,
        "EventBridge {operation} in {region} must answer 200, got {status} with {answered}; \
         the log:\n{}",
        started.log()
    );
    answered
}

/// One CloudTrail call, which must answer 200.
fn cloudtrail(started: &Started, operation: &str, body: &Value) -> Value {
    let (status, text) = started.rpc_in_region(
        LEADER_REGION,
        "cloudtrail",
        &format!("CloudTrail_20131101.{operation}"),
        "application/x-amz-json-1.1",
        body,
    );
    let answered = parsed(&text);
    assert_eq!(
        status, 200,
        "CloudTrail {operation} must answer 200, got {status} with {answered}; the log:\n{}",
        started.log()
    );
    answered
}

/// One IAM awsQuery form POST, which must answer 200, as its body text.
///
/// Signed for the leader Region, which is where the endpoint of a global service is reached —
/// the Region its records are filed in is the service's own and no part of the request.
fn iam(started: &Started, action: &str, parameters: &[(&str, &str)]) -> String {
    let (status, text) = started.form_call("iam", IAM_API_VERSION, action, parameters);
    assert_eq!(
        status, 200,
        "IAM {action} must answer 200, got {status} with {text}; the log:\n{}",
        started.log()
    );
    text
}

/// A trail's destination bucket, with the policy that lets CloudTrail write into it.
fn create_bucket(started: &Started, bucket: &str) {
    let (status, body) = started.s3("PUT", &format!("/{bucket}"), "");
    assert_eq!(
        status, 200,
        "CreateBucket({bucket:?}) must succeed, got {status} with {body}"
    );
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AWSCloudTrailWrite",
            "Effect": "Allow",
            "Principal": { "Service": "cloudtrail.amazonaws.com" },
            "Action": "s3:PutObject",
            "Resource": format!("arn:aws:s3:::{bucket}/*"),
            "Condition": {
                "StringEquals": { "s3:x-amz-acl": "bucket-owner-full-control" },
            },
        }],
    })
    .to_string();
    let (status, body) = started.s3("PUT", &format!("/{bucket}?policy"), &policy);
    assert!(
        (200..300).contains(&status),
        "PutBucketPolicy({bucket:?}) must succeed, got {status} with {body}"
    );
}

/// The account's trail: a bucket of its own, a trail over it that applies to every Region and
/// logs the WRITE management events of the partition's global services with them, and the
/// start that makes it deliver.
fn logging_trail(started: &Started, trail: &str, bucket: &str) {
    create_bucket(started, bucket);
    cloudtrail(
        started,
        "CreateTrail",
        &json!({
            "Name": trail,
            "S3BucketName": bucket,
            "IsMultiRegionTrail": true,
            "IncludeGlobalServiceEvents": true,
        }),
    );
    cloudtrail(
        started,
        "PutEventSelectors",
        &json!({
            "TrailName": trail,
            "EventSelectors": [{
                "ReadWriteType": "WriteOnly",
                "IncludeManagementEvents": true,
            }],
        }),
    );
    cloudtrail(started, "StartLogging", &json!({ "Name": trail }));
    let status = cloudtrail(started, "GetTrailStatus", &json!({ "Name": trail }));
    assert_eq!(
        status["IsLogging"],
        json!(true),
        "the trail must be logging, got {status}; the log:\n{}",
        started.log()
    );
}

/// Create a queue in `region`, carrying `attributes` — the attributes a client passes a queue
/// at CREATE time, its resource policy among them — and hand back its url and the ARN it
/// reports for itself.
fn create_queue(
    started: &Started,
    region: &str,
    name: &str,
    attributes: &Value,
) -> (String, String) {
    let created = sqs(
        started,
        region,
        "CreateQueue",
        &json!({ "QueueName": name, "Attributes": attributes }),
    );
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a QueueUrl for {name:?}, got {created}"))
        .to_string();
    let attributes = sqs(
        started,
        region,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    );
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a QueueArn for {name:?}, got {attributes}"))
        .to_string();
    assert_eq!(
        arn,
        format!("arn:aws:sqs:{region}:{ACCOUNT}:{name}"),
        "a queue of {region} reports its own Region in its ARN, got {arn}"
    );
    (url, arn)
}

/// Let `rule_arn` — and only it — send to the queue at `url`: the resource policy a client
/// writes for an EventBridge target, naming the service principal the delivery is made as and
/// scoping it to the rule that makes it.
fn admitting_rule(started: &Started, region: &str, url: &str, queue_arn: &str, rule_arn: &str) {
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "events.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn } },
        }],
    });
    sqs(
        started,
        region,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy.to_string() } }),
    );
}

/// Long-poll `url` in `region` until it has handed back at least `wanted` envelopes, or
/// [`SETTLE_DEADLINE`] has passed — whichever comes first, and then ONCE more, with `selectors`
/// merged into every `ReceiveMessage`. The CONDITION is what is waited for; the deadline only
/// bounds a wait that will never be satisfied.
///
/// The extra look is what lets a row read "exactly these envelopes": one more arriving a moment
/// after the last awaited one would otherwise go unseen. Nothing read is DELETED, so what one
/// wait reports a later one reports again once the messages are visible — which is why each
/// queue here is read exactly once, by the row that owns it.
fn delivered(
    started: &Started,
    region: &str,
    url: &str,
    wanted: usize,
    selectors: &Value,
) -> Vec<Value> {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let mut seen: Vec<Value> = Vec::new();
    loop {
        let mut request = json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": WAIT_TIME_SECONDS,
        });
        for (member, value) in selectors.as_object().into_iter().flatten() {
            request[member] = value.clone();
        }
        let answer = sqs(started, region, "ReceiveMessage", &request);
        let handed = answer["Messages"].as_array().cloned().unwrap_or_default();
        let enough = seen.len() >= wanted;
        for message in &handed {
            let body = message["Body"].as_str().unwrap_or_default();
            seen.push(serde_json::from_str(body).unwrap_or_else(|error| {
                panic!("a delivered envelope is JSON ({error}): {body}")
            }));
        }
        // A look that handed something back is never the last one: the next one is what says no
        // further envelope followed it.
        if (enough && handed.is_empty()) || Instant::now() >= deadline {
            return seen;
        }
    }
}

/// The row whose queue the regional subject call acts on: the comparison Region's rule, named
/// rather than searched for by what it expects, so adding a row cannot silently move the
/// subject call to another queue.
const COMPARISON_ROW: &str = "api-call-event-comparison";

/// One rule this suite installs: the Region of the bus it watches, the pattern it matches with,
/// and the one published event — if any — that must reach it.
struct Row {
    case: &'static str,
    /// The queue and rule names, which are this row's alone.
    name: &'static str,
    /// The Region the rule is created in, which is the bus it watches.
    region: &'static str,
    /// The rule's `EventPattern`.
    pattern: Value,
    /// The `source`, `eventSource` and `eventName` of the record this row expects, or `None`
    /// for a row that must stay empty.
    expects: Option<(&'static str, &'static str, &'static str)>,
}

/// The rules, each on its own queue so what arrived at one is never read as another's.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the leader Region's rule pinned to one global-service event name",
            name: "api-call-event-create-role",
            region: LEADER_REGION,
            pattern: json!({
                "source": [IAM_EVENT_SOURCE],
                "detail-type": [API_CALL_DETAIL_TYPE],
                "detail": {
                    "eventSource": [IAM_RECORD_SOURCE],
                    "eventName": [CREATE_ROLE],
                },
            }),
            expects: Some((IAM_EVENT_SOURCE, IAM_RECORD_SOURCE, CREATE_ROLE)),
        },
        Row {
            case: "its sibling, differing only in the event name it pins",
            name: "api-call-event-delete-role",
            region: LEADER_REGION,
            pattern: json!({
                "source": [IAM_EVENT_SOURCE],
                "detail-type": [API_CALL_DETAIL_TYPE],
                "detail": {
                    "eventSource": [IAM_RECORD_SOURCE],
                    "eventName": [DELETE_ROLE],
                },
            }),
            expects: Some((IAM_EVENT_SOURCE, IAM_RECORD_SOURCE, DELETE_ROLE)),
        },
        Row {
            case: "the comparison Region's rule over both services and every event name",
            name: COMPARISON_ROW,
            region: OTHER_REGION,
            pattern: json!({
                "source": [IAM_EVENT_SOURCE, SQS_EVENT_SOURCE],
                "detail-type": [API_CALL_DETAIL_TYPE],
                "detail": {
                    "eventName": [CREATE_ROLE, DELETE_ROLE, TAG_QUEUE],
                },
            }),
            // The regional call of its own Region, and NOT the global service's two writes:
            // those belong to the leader Region's bus alone.
            expects: Some((SQS_EVENT_SOURCE, SQS_RECORD_SOURCE, TAG_QUEUE)),
        },
        Row {
            case: "a regional call is not published in a Region it was not served in",
            name: "api-call-event-regional-elsewhere",
            region: LEADER_REGION,
            pattern: json!({
                "source": [SQS_EVENT_SOURCE],
                "detail-type": [API_CALL_DETAIL_TYPE],
                "detail": {
                    "eventSource": [SQS_RECORD_SOURCE],
                    "eventName": [TAG_QUEUE],
                },
            }),
            expects: None,
        },
        Row {
            case: "a global service's calls are not published outside the leader Region",
            name: "api-call-event-global-elsewhere",
            region: OTHER_REGION,
            pattern: json!({
                "source": [IAM_EVENT_SOURCE],
                "detail-type": [API_CALL_DETAIL_TYPE],
                "detail": {
                    "eventSource": [IAM_RECORD_SOURCE],
                    "eventName": [CREATE_ROLE, DELETE_ROLE],
                },
            }),
            expects: None,
        },
    ]
}

/// Install the rule of `row`: a queue, the rule, a target delivering through
/// [`INPUT_TEMPLATE`], and the grant that lets that rule send to that queue. Hands back the
/// queue's url.
fn install(started: &Started, row: &Row) -> String {
    let (url, queue_arn) = create_queue(started, row.region, row.name, &json!({}));
    let created = events(
        started,
        row.region,
        "PutRule",
        &json!({ "Name": row.name, "EventPattern": row.pattern.to_string() }),
    );
    let rule_arn = created["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: expected a RuleArn, got {created}", row.case))
        .to_string();
    let put = events(
        started,
        row.region,
        "PutTargets",
        &json!({
            "Rule": row.name,
            "Targets": [{
                "Id": "sink",
                "Arn": queue_arn,
                "InputTransformer": { "InputTemplate": INPUT_TEMPLATE },
            }],
        }),
    );
    assert_eq!(
        put["FailedEntryCount"],
        json!(0),
        "case {:?}: the target must be installed, got {put}",
        row.case
    );
    admitting_rule(started, row.region, &url, &queue_arn, &rule_arn);
    url
}

#[test]
fn api_call_events_reach_the_rule_of_their_event_name_in_their_own_region() {
    let started = Started::start();

    // A multi-Region trail of the account, logging the WRITE management events of every Region
    // and the partition's global services with them.
    logging_trail(&started, TRAIL, BUCKET);

    let rows = rows();
    let urls: Vec<String> = rows.iter().map(|row| install(&started, row)).collect();
    // The access key every call below is signed with, which is what each record names as the
    // credential the caller presented.
    let presented_key = started.credentials().0.to_string();

    // The three writes: two calls of the GLOBAL service, and one call of the REGIONAL service
    // made in the comparison Region — on that Region's own queue, which is where a client
    // auditing a Region acts.
    let created = iam(
        &started,
        CREATE_ROLE,
        &[
            ("RoleName", ROLE),
            ("AssumeRolePolicyDocument", TRUST_POLICY),
        ],
    );
    let role_id = crate::cognito_group_role_mapping::xml_element(&created, "RoleId");
    iam(&started, DELETE_ROLE, &[("RoleName", ROLE)]);
    let comparison = rows
        .iter()
        .position(|row| row.name == COMPARISON_ROW)
        .expect("the comparison Region's row");
    let comparison_url = urls[comparison].clone();
    sqs(
        &started,
        OTHER_REGION,
        TAG_QUEUE,
        &json!({ "QueueUrl": comparison_url, "Tags": { "owner": "api-call-event-routing" } }),
    );

    // Every row is read for exactly what it expects: one envelope, and then one more look that
    // says nothing followed it. The rows expecting a delivery come first, so a row that must
    // stay empty is read after the fan-out has run rather than before.
    for (row, url) in rows.iter().zip(urls.iter()) {
        let wanted = usize::from(row.expects.is_some());
        let arrived = delivered(&started, row.region, url, wanted, &json!({}));
        let case = row.case;
        let Some((source, record_source, event_name)) = row.expects else {
            assert!(
                arrived.is_empty(),
                "case {case:?}: expected no delivery on the {} bus, got {arrived:?}; the \
                 log:\n{}",
                row.region,
                started.log()
            );
            continue;
        };
        assert_eq!(
            arrived.len(),
            1,
            "case {case:?}: expected exactly one delivered envelope, got {arrived:?}; the \
             log:\n{}",
            started.log()
        );
        let delivered = &arrived[0];
        assert_eq!(
            delivered["rule"],
            json!(row.name),
            "case {case:?}: expected the matched rule {:?}, got {delivered}",
            row.name
        );
        let envelope = &delivered["event"];
        assert_eq!(
            envelope["source"],
            json!(source),
            "case {case:?}: expected source {source:?}, got {envelope}"
        );
        assert_eq!(
            envelope["detail-type"],
            json!(API_CALL_DETAIL_TYPE),
            "case {case:?}: expected detail-type {API_CALL_DETAIL_TYPE:?}, got {envelope}"
        );
        assert_eq!(
            envelope["account"],
            json!(ACCOUNT),
            "case {case:?}: expected account {ACCOUNT:?}, got {envelope}"
        );
        assert_eq!(
            envelope["region"],
            json!(row.region),
            "case {case:?}: expected region {:?}, got {envelope}",
            row.region
        );
        let detail = &envelope["detail"];
        assert_eq!(
            detail["eventSource"],
            json!(record_source),
            "case {case:?}: expected eventSource {record_source:?}, got {detail}"
        );
        assert_eq!(
            detail["eventName"],
            json!(event_name),
            "case {case:?}: expected eventName {event_name:?}, got {detail}"
        );
        assert_eq!(
            detail["awsRegion"],
            json!(row.region),
            "case {case:?}: expected awsRegion {:?}, got {detail}",
            row.region
        );
        assert_eq!(
            detail["readOnly"],
            json!(false),
            "case {case:?}: a write must be recorded readOnly=false, got {detail}"
        );
        // WHEN the call was served, WHO presented the credential it was signed with, and that
        // it SUCCEEDED: a record of an accepted call carries the instant in the second-
        // resolution ISO 8601 form CloudTrail publishes, the access key id of the caller, and
        // no error of its own.
        let event_time = detail["eventTime"].as_str().unwrap_or_default();
        assert!(
            event_time.len() == 20
                && event_time.ends_with('Z')
                && event_time.contains('T')
                && event_time
                    .trim_end_matches('Z')
                    .split(['-', 'T', ':'])
                    .all(|field| !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit())),
            "case {case:?}: expected an eventTime of the form yyyy-MM-ddTHH:mm:ssZ, got \
             {event_time:?} in {detail}"
        );
        assert_eq!(
            detail["userIdentity"]["accessKeyId"],
            json!(presented_key),
            "case {case:?}: the record must name the access key the call was signed with, got \
             {detail}"
        );
        assert_eq!(
            detail.get("errorCode"),
            None,
            "case {case:?}: a call the service accepted carries no errorCode, got {detail}"
        );
        // The record is the record of THAT call: the resource its parameters named, and — for
        // the create — the id its own response answered.
        if event_name == TAG_QUEUE {
            assert_eq!(
                detail["requestParameters"]["queueUrl"],
                json!(comparison_url),
                "case {case:?}: the record must carry the queue the call named, got {detail}"
            );
        } else {
            assert_eq!(
                detail["requestParameters"]["roleName"],
                json!(ROLE),
                "case {case:?}: the record must carry the role the call named, got {detail}"
            );
        }
        if event_name == CREATE_ROLE {
            assert_eq!(
                detail["responseElements"]["role"]["roleId"],
                json!(role_id),
                "case {case:?}: the create's record must carry the id its response answered \
                 ({role_id}), got {detail}"
            );
        }
    }
}

/// The trail, the queue and the two rules of the second case below, which drives the same
/// channel through ONE queue two rules deliver to.
const SHARED_TRAIL: &str = "api-call-event-shared-sink";
const SHARED_BUCKET: &str = "api-call-event-shared-sink-trail";
const SHARED_QUEUE: &str = "api-call-event-shared-sink";
const SHARED_ROLE: &str = "api-call-event-shared-sink-role";

#[test]
fn two_rules_of_one_bus_deliver_to_one_queue_their_shared_grant_admits() {
    let started = Started::start();
    logging_trail(&started, SHARED_TRAIL, SHARED_BUCKET);

    // The queue both rules deliver to, carrying its resource policy from the moment it is
    // CREATED — before any rule exists to name, so the grant is scoped to the account's rules
    // by wildcard, which is what a client writes when the queue comes first.
    let (url, queue_arn) = create_queue(
        &started,
        LEADER_REGION,
        SHARED_QUEUE,
        &json!({
            "Policy": json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": "events.amazonaws.com" },
                    "Action": "sqs:SendMessage",
                    "Resource": format!("arn:aws:sqs:{LEADER_REGION}:{ACCOUNT}:{SHARED_QUEUE}"),
                    "Condition": { "ArnLike": {
                        "aws:SourceArn": format!("arn:aws:events:{LEADER_REGION}:{ACCOUNT}:rule/*"),
                    } },
                }],
            }).to_string(),
        }),
    );

    // Two rules of the one bus, pinned to one event name each, both delivering the event
    // ITSELF — a target carrying no input transformation at all, which is the plain wiring.
    let mut rule_arns = Vec::new();
    for (rule, event_name) in [
        (format!("{SHARED_QUEUE}-create"), CREATE_ROLE),
        (format!("{SHARED_QUEUE}-delete"), DELETE_ROLE),
    ] {
        let pattern = json!({
            "source": [IAM_EVENT_SOURCE],
            "detail-type": [API_CALL_DETAIL_TYPE],
            "detail": {
                "eventSource": [IAM_RECORD_SOURCE],
                "eventName": [event_name],
            },
        });
        let created = events(
            &started,
            LEADER_REGION,
            "PutRule",
            &json!({ "Name": &rule, "EventPattern": pattern.to_string() }),
        );
        rule_arns.push(
            created["RuleArn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {rule:?}: expected a RuleArn, got {created}"))
                .to_string(),
        );
        let put = events(
            &started,
            LEADER_REGION,
            "PutTargets",
            &json!({ "Rule": &rule, "Targets": [{ "Id": "sink", "Arn": &queue_arn }] }),
        );
        assert_eq!(
            put["FailedEntryCount"],
            json!(0),
            "case {rule:?}: the target must be installed, got {put}"
        );
    }

    // The grant REWRITTEN now that both rules exist: one statement naming BOTH of them, which
    // is how a client scopes one queue's grant to the several rules that deliver to it.
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "events.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arns } },
        }],
    });
    sqs(
        &started,
        LEADER_REGION,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy.to_string() } }),
    );

    iam(
        &started,
        CREATE_ROLE,
        &[
            ("RoleName", SHARED_ROLE),
            ("AssumeRolePolicyDocument", TRUST_POLICY),
        ],
    );
    iam(&started, DELETE_ROLE, &[("RoleName", SHARED_ROLE)]);

    // Both calls' envelopes reach the one queue, each through its own rule — read with the
    // attribute selections a consumer asks for beside the body.
    let arrived = delivered(
        &started,
        LEADER_REGION,
        &url,
        2,
        &json!({ "MessageSystemAttributeNames": ["All"], "MessageAttributeNames": ["All"] }),
    );
    assert_eq!(
        arrived.len(),
        2,
        "expected one envelope per matching call, got {arrived:?}; the log:\n{}",
        started.log()
    );
    for event_name in [CREATE_ROLE, DELETE_ROLE] {
        let envelope = arrived
            .iter()
            .find(|envelope| envelope["detail"]["eventName"] == json!(event_name))
            .unwrap_or_else(|| {
                panic!("case {event_name:?}: no envelope carries this event name, got {arrived:?}")
            });
        // A target carrying no input transformation delivers the event itself, so the body IS
        // the envelope rather than a rendering of it.
        assert_eq!(
            envelope["source"],
            json!(IAM_EVENT_SOURCE),
            "case {event_name:?}: expected source {IAM_EVENT_SOURCE:?}, got {envelope}"
        );
        assert_eq!(
            envelope["detail-type"],
            json!(API_CALL_DETAIL_TYPE),
            "case {event_name:?}: expected detail-type {API_CALL_DETAIL_TYPE:?}, got {envelope}"
        );
        assert_eq!(
            envelope["region"],
            json!(LEADER_REGION),
            "case {event_name:?}: expected region {LEADER_REGION:?}, got {envelope}"
        );
        assert_eq!(
            envelope["detail"]["requestParameters"]["roleName"],
            json!(SHARED_ROLE),
            "case {event_name:?}: the record must carry the role the call named, got {envelope}"
        );
    }
}
