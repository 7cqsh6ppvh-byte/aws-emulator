// SPDX-License-Identifier: CC0-1.0

//! A change to a CodeCommit APPROVAL RULE TEMPLATE reaches an EventBridge rule's Amazon
//! SQS target — through the WHOLE mounted service set, the one `core/router/src/lib.rs`
//! assembles for the binary.
//!
//! The RULE under test: **every call CodeCommit ACCEPTS that changes an approval rule
//! template — minting it, updating its content, its description or its name, deleting it,
//! and each change to which repositories hold it — publishes one event onto the account's
//! DEFAULT EventBridge bus, with no opt-in and no notification configuration, as `source`
//! `aws.codecommit` with `detail-type` `CodeCommit Approval Rule Template Change`. Its
//! `detail.event` names the change: `approvalRuleTemplateCreated`,
//! `approvalRuleTemplateUpdated` and `approvalRuleTemplateDeleted` for the template's own
//! lifecycle, and the API call for a change to which repositories hold it
//! (`associateApprovalRuleTemplateWithRepository`,
//! `batchAssociateApprovalRuleTemplateWithRepositories`,
//! `disassociateApprovalRuleTemplateFromRepository`,
//! `batchDisassociateApprovalRuleTemplateFromRepositories`). Beside it the `detail`
//! carries the template as the API itself reports it — `approvalRuleTemplateName`,
//! `approvalRuleTemplateId`, `approvalRuleTemplateContentSha256`, and `creationDate` and
//! `lastModifiedDate` spelled as a weekday, a month, a zero-padded day, the time to the
//! second, `UTC` and the year — the identity whose call made the change in
//! `callerUserArn`, and the repositories the change REACHED, as `detail.repositories`
//! mapping each repository's name to its `repositoryId` and as `resources` listing those
//! repositories' ARNs. A call the service REFUSES changes nothing, so it publishes
//! nothing; and a rule EventBridge matched hands every accepted entry to its queue
//! target, whichever source published it.**
//!
//! Source for the envelope: the CodeCommit EventBridge events, which the Smithy model
//! does not describe — it models the control plane only
//! (`smithy_query(query="operation", operation="CreateApprovalRuleTemplate")` models the
//! synchronous response). So every `detail` member asserted here is asserted against what
//! the SAME call's control-plane response, or a later read of the same resource, reported
//! for it: the template id and the content digest come from each call's own answer, the
//! repository ids and ARNs from `CreateRepository`, the two dates from the timestamps the
//! same answer carried, and the caller ARN from `sts:GetCallerIdentity` under the
//! credential the calls are signed with.
//!
//! Three crates have to agree for the rule to hold — CodeCommit publishes the change,
//! EventBridge matches the envelope against the installed pattern and hands it over, and
//! Amazon SQS holds what was handed to it — so the suite lives here rather than in any one
//! of them.
//!
//! The rows differ along exactly what the rule generalises over: WHICH change was made and
//! by which operation, how many repositories it reached (none, one, several, every
//! repository holding the template), and whether the call was accepted at all.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{authorization, router};
use crate::query_wire::element;

/// The Region the whole wiring lives in: the repositories, the template, the bus, the rule
/// and its queue.
const REGION: &str = "us-west-2";

/// CodeCommit's `X-Amz-Target` prefix and its signing name.
const CODECOMMIT_TARGET_PREFIX: &str = "CodeCommit_20150413";
const CODECOMMIT_SIGNING_NAME: &str = "codecommit";

/// What the envelope says about itself, spelled out here rather than imported from the
/// service crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.codecommit";
const TEMPLATE_CHANGE: &str = "CodeCommit Approval Rule Template Change";

/// The `detail.event` of each change to a template.
const TEMPLATE_CREATED: &str = "approvalRuleTemplateCreated";
const TEMPLATE_UPDATED: &str = "approvalRuleTemplateUpdated";
const TEMPLATE_DELETED: &str = "approvalRuleTemplateDeleted";
const ASSOCIATED: &str = "associateApprovalRuleTemplateWithRepository";
const BATCH_ASSOCIATED: &str = "batchAssociateApprovalRuleTemplateWithRepositories";
const DISASSOCIATED: &str = "disassociateApprovalRuleTemplateFromRepository";
const BATCH_DISASSOCIATED: &str = "batchDisassociateApprovalRuleTemplateFromRepositories";

/// A source of the caller's OWN, published through the public `PutEvents` API: the control
/// that proves the rule and its target are live before any CodeCommit call is made, and
/// that a matched entry reaches the queue whichever source published it.
const CUSTOM_SOURCE: &str = "com.example.review-gates";

/// The prefix every template name below carries, which is what the rule's own
/// `detail.approvalRuleTemplateName` prefix filter matches.
const STEM: &str = "review-gate";

/// The service principal EventBridge delivers to a queue target as, which is what that
/// queue's own resource policy has to allow: "for Lambda functions, Amazon SNS topics and
/// Amazon SQS queues, EventBridge relies on resource-based policies" (`PutTargets`).
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// How many times a leg polls the queue before calling an envelope undelivered, and the
/// long poll each look makes.
///
/// Generous on purpose: together they bound a loop that ends as soon as the envelope is on
/// the queue, so a fast machine never waits for the whole budget and a machine running the
/// whole workspace's tests at once is not failed by it.
const POLLS: usize = 30;
const WAIT_TIME_SECONDS: u32 = 1;

/// The three-letter months a date in this event's `detail` may name, in calendar order:
/// the catalog the layout's month field is read against.
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The weekdays, starting at the one the epoch fell on: 1970-01-01 was a Thursday, which
/// is what makes the weekday of an instant a count of days rather than a calendar lookup.
const WEEKDAYS_FROM_EPOCH: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];

/// One `X-Amz-Target` RPC call, with whatever status it answered.
async fn rpc_answered(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    content_type: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name, REGION))
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The same call, which must answer 200.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    content_type: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = rpc_answered(
        router,
        signing_name,
        target_prefix,
        content_type,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One CodeCommit call that must answer 200.
async fn codecommit(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        router,
        case,
        CODECOMMIT_SIGNING_NAME,
        CODECOMMIT_TARGET_PREFIX,
        "application/x-amz-json-1.1",
        operation,
        body,
    )
    .await
}

/// One CodeCommit call with whatever status it answered: what a REFUSED call is read by.
async fn codecommit_answered(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    rpc_answered(
        router,
        CODECOMMIT_SIGNING_NAME,
        CODECOMMIT_TARGET_PREFIX,
        "application/x-amz-json-1.1",
        operation,
        body,
    )
    .await
}

/// One EventBridge call that must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "events",
        "AWSEvents",
        "application/x-amz-json-1.1",
        operation,
        body,
    )
    .await
}

/// One Amazon SQS call that must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "sqs",
        "AmazonSQS",
        "application/x-amz-json-1.0",
        operation,
        body,
    )
    .await
}

/// The ARN `sts:GetCallerIdentity` answers for the credential every call below is signed
/// with: the identity each event must name as the one whose call made the change.
async fn caller_arn(router: &MultiServiceRouter, case: &str) -> String {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sts.{REGION}.amazonaws.com"))
        .header("authorization", authorization("sts", REGION))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from("Action=GetCallerIdentity&Version=2011-06-15"))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from STS GetCallerIdentity, got {status} with {body}"
    );
    element(&body, "Arn")
}

/// The same wiring for the one stem every other test uses ([`STEM`]).
async fn given_rule_and_queue(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    given_rule_and_queue_for(router, case, name, STEM).await
}

/// A queue carrying the grant a rule's target needs, behind an ENABLED rule on the default
/// bus whose pattern matches this service's template events and the control's own source,
/// scoped to template names starting with `stem`; answers the queue's url.
async fn given_rule_and_queue_for(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    stem: &str,
) -> String {
    let created = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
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
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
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
    let pattern = json!({
        "source": [EVENT_SOURCE, CUSTOM_SOURCE],
        "detail-type": [TEMPLATE_CHANGE],
        "detail": { "approvalRuleTemplateName": [{ "prefix": stem }] },
    })
    .to_string();
    events(
        router,
        case,
        "PutRule",
        &json!({ "Name": name, "State": "ENABLED", "EventPattern": pattern }),
    )
    .await;
    let targets = events(
        router,
        case,
        "PutTargets",
        &json!({
            "Rule": name,
            "Targets": [{ "Id": format!("{name}-target"), "Arn": arn }],
        }),
    )
    .await;
    assert_eq!(
        targets["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutTargets reported a failed entry: {targets}"
    );
    url
}

/// Every envelope waiting on the queue at `url`, deleting what it hands over so a later
/// look reads only what arrived since.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": WAIT_TIME_SECONDS,
        }),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::with_capacity(messages.len());
    for message in &messages {
        let body = message["Body"].as_str().unwrap_or_default();
        envelopes.push(serde_json::from_str::<Value>(body).unwrap_or_else(|error| {
            panic!("case {case:?}: the message body is not an event envelope ({error}): {body}")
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
    envelopes
}

/// The ONE envelope the change `case` published, polled for until it arrives or the polls
/// run out.
///
/// Waits for the ENVELOPE rather than for a span: one not delivered yet is looked for
/// again, so a fast machine never waits and a change that publishes nothing fails here
/// with the case that owed it.
async fn one_envelope(router: &MultiServiceRouter, case: &str, url: &str) -> Value {
    let mut arrived: Vec<Value> = Vec::new();
    for _ in 0..POLLS {
        if !arrived.is_empty() {
            break;
        }
        arrived.extend(drain(router, case, url).await);
    }
    assert_eq!(
        arrived.len(),
        1,
        "case {case:?}: expected exactly one envelope on the rule's queue, got {arrived:?}"
    );
    arrived.remove(0)
}

/// A valid approval rule template document, as compact JSON text. The structure
/// (`Version`, `Statements` of `Type` `Approvers` with `NumberOfApprovalsNeeded`,
/// `DestinationReferences`) is the one the CodeCommit User Guide documents for approval
/// rule template content.
fn document(approvals: u32, references: &[&str]) -> String {
    let mut body = json!({
        "Version": "2018-11-08",
        "Statements": [{
            "Type": "Approvers",
            "NumberOfApprovalsNeeded": approvals,
        }],
    });
    if !references.is_empty() {
        body["DestinationReferences"] = json!(references);
    }
    serde_json::to_string(&body).expect("the document serializes")
}

/// The whole seconds of an epoch timestamp the wire carried as a number: a timestamp is an
/// epoch second count with at most sub-second precision, and the layout a template event
/// spells a date in names the instant to the SECOND.
#[allow(clippy::cast_possible_truncation)]
fn whole_seconds(timestamp: f64) -> i64 {
    timestamp.trunc() as i64
}

/// The weekday and the time of day the instant `epoch_seconds` names in UTC, computed from
/// the instant itself rather than from a calendar: the epoch fell on a Thursday
/// ([`WEEKDAYS_FROM_EPOCH`]), so whole days decide the weekday and the seconds within the
/// day decide the clock.
fn weekday_and_time(epoch_seconds: i64) -> (&'static str, String) {
    let days = epoch_seconds.div_euclid(86_400);
    let seconds = epoch_seconds.rem_euclid(86_400);
    let weekday = WEEKDAYS_FROM_EPOCH[usize::try_from(days.rem_euclid(7)).unwrap_or(0)];
    (
        weekday,
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds % 3600) / 60,
            seconds % 60
        ),
    )
}

/// The date member `member` of this envelope's `detail`, in the layout a template event
/// spells a date in and naming the instant `epoch_seconds` — the one the SAME call's own
/// answer reported for it.
fn assert_date(case: &str, envelope: &Value, member: &str, epoch_seconds: i64) {
    let text = envelope["detail"][member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: detail.{member} is not a string in {envelope}"))
        .to_string();
    let fields: Vec<&str> = text.split_whitespace().collect();
    assert_eq!(
        fields.len(),
        6,
        "case {case:?}: expected detail.{member} as `<weekday> <month> <day> <time> UTC \
         <year>`, got {text:?}"
    );
    let (weekday, time) = weekday_and_time(epoch_seconds);
    assert_eq!(
        fields[0], weekday,
        "case {case:?}: expected detail.{member} on {weekday}, the weekday of the instant the \
         API reported, got {text:?}"
    );
    assert!(
        MONTHS.contains(&fields[1]),
        "case {case:?}: expected a three-letter month in detail.{member}, got {text:?}"
    );
    assert!(
        fields[2].len() == 2
            && fields[2].chars().all(|digit| digit.is_ascii_digit())
            && (1..=31).contains(&fields[2].parse::<u32>().unwrap_or_default()),
        "case {case:?}: expected a zero-padded day of the month in detail.{member}, got {text:?}"
    );
    assert_eq!(
        fields[3], time,
        "case {case:?}: expected detail.{member} at {time}, the time of day of the instant the \
         API reported, got {text:?}"
    );
    assert_eq!(
        fields[4], "UTC",
        "case {case:?}: expected the zone spelled UTC in detail.{member}, got {text:?}"
    );
    assert!(
        fields[5].len() == 4 && fields[5].chars().all(|digit| digit.is_ascii_digit()),
        "case {case:?}: expected a four-digit year in detail.{member}, got {text:?}"
    );
}

/// What the envelope of one change has to say, beside the two dates.
struct Expected<'a> {
    event: &'a str,
    name: &'a str,
    template_id: &'a str,
    content_sha256: &'a str,
    caller: &'a str,
    /// The repositories the change reached, as (name, `repositoryId`) pairs.
    repositories: Vec<(String, String)>,
    /// Their ARNs, which the envelope carries as `resources`.
    resources: Vec<String>,
}

/// Assert everything one envelope says: the envelope's own members, and every `detail`
/// member against what the same call's answer reported.
fn assert_envelope(case: &str, envelope: &Value, expected: &Expected<'_>) {
    assert_eq!(
        envelope["source"],
        json!(EVENT_SOURCE),
        "case {case:?}: expected the source {EVENT_SOURCE}, got {envelope}"
    );
    assert_eq!(
        envelope["detail-type"],
        json!(TEMPLATE_CHANGE),
        "case {case:?}: expected the detail-type {TEMPLATE_CHANGE}, got {envelope}"
    );
    assert_eq!(
        envelope["account"],
        json!(engine::emulator_account_id()),
        "case {case:?}: expected the caller's account, got {envelope}"
    );
    assert_eq!(
        envelope["region"],
        json!(REGION),
        "case {case:?}: expected the Region the call was signed for, got {envelope}"
    );
    assert!(
        envelope["time"].is_string(),
        "case {case:?}: expected the event stamped with when the change happened, got {envelope}"
    );
    let mut resources: Vec<String> = envelope["resources"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|arn| arn.as_str().unwrap_or_default().to_string())
        .collect();
    resources.sort();
    let mut wanted = expected.resources.clone();
    wanted.sort();
    assert_eq!(
        resources, wanted,
        "case {case:?}: expected the ARNs of the repositories the change reached as resources, \
         got {envelope}"
    );
    for (member, value) in [
        ("event", expected.event),
        ("approvalRuleTemplateName", expected.name),
        ("approvalRuleTemplateId", expected.template_id),
        ("approvalRuleTemplateContentSha256", expected.content_sha256),
        ("callerUserArn", expected.caller),
    ] {
        assert_eq!(
            envelope["detail"][member],
            json!(value),
            "case {case:?}: expected detail.{member} {value:?}, got {envelope}"
        );
    }
    let repositories: Value = envelope["detail"]["repositories"].clone();
    let wanted_repositories = Value::Object(
        expected
            .repositories
            .iter()
            .map(|(name, id)| (name.clone(), json!(id)))
            .collect(),
    );
    assert_eq!(
        repositories, wanted_repositories,
        "case {case:?}: expected detail.repositories to map each repository the change reached \
         to its repositoryId, got {envelope}"
    );
}

/// A repository of this emulator; answers its name, the `repositoryId` and the ARN the
/// create reported — the values the event has to name for it.
async fn given_repository(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> (String, String, String) {
    let created = codecommit(
        router,
        case,
        "CreateRepository",
        &json!({ "repositoryName": name }),
    )
    .await;
    let metadata = &created["repositoryMetadata"];
    (
        name.to_string(),
        metadata["repositoryId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no repositoryId in {created}"))
            .to_string(),
        metadata["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no Arn in {created}"))
            .to_string(),
    )
}

/// The template as one call's own answer reported it: its id, the digest of the content
/// stored under it, and the two instants.
struct Reported {
    template_id: String,
    content_sha256: String,
    created: i64,
    modified: i64,
}

/// Read the `approvalRuleTemplate` an accepted call answered with.
fn reported(case: &str, answer: &Value) -> Reported {
    let template = &answer["approvalRuleTemplate"];
    let seconds = |member: &str| -> i64 {
        whole_seconds(template[member].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: no numeric approvalRuleTemplate.{member} in {answer}")
        }))
    };
    Reported {
        template_id: template["approvalRuleTemplateId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no approvalRuleTemplateId in {answer}"))
            .to_string(),
        content_sha256: template["ruleContentSha256"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no ruleContentSha256 in {answer}"))
            .to_string(),
        created: seconds("creationDate"),
        modified: seconds("lastModifiedDate"),
    }
}

/// Put one entry of the caller's OWN source through the rule, and assert the queue
/// receives it: the control that the rule, its pattern and its target are live, which is
/// what tells "CodeCommit published nothing" apart from "the bus delivered nothing".
async fn assert_rule_is_live(router: &MultiServiceRouter, case: &str, url: &str) {
    let name = format!("{STEM}-liveness");
    let answered = events(
        router,
        case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": CUSTOM_SOURCE,
                "DetailType": TEMPLATE_CHANGE,
                "Detail": json!({ "approvalRuleTemplateName": name }).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutEvents refused the probe entry: {answered}"
    );
    let envelope = one_envelope(router, case, url).await;
    assert_eq!(
        envelope["detail"]["approvalRuleTemplateName"],
        json!(name),
        "case {case:?}: expected the probe entry the rule matched, got {envelope}"
    );
    assert_eq!(
        envelope["source"],
        json!(CUSTOM_SOURCE),
        "case {case:?}: expected the probe's own source, got {envelope}"
    );
}

/// One observing channel: a queue behind its own rule, matching the template names that
/// start with its own stem.
struct Channel {
    stem: String,
    url: String,
}

/// A channel of its own for `stem`: its queue, its policy, its rule and its target.
async fn given_channel(router: &MultiServiceRouter, case: &str, stem: &str) -> Channel {
    let url = given_rule_and_queue_for(router, case, &format!("channel-{stem}"), stem).await;
    Channel {
        stem: stem.to_string(),
        url,
    }
}

/// Put `stem`'s own probe entry through its rule and answer the envelopes that arrived for
/// it: the control each channel runs for itself.
async fn probe(router: &MultiServiceRouter, channel: &Channel) -> Vec<Value> {
    let case = format!("the channel {}", channel.stem);
    let name = format!("{}-liveness", channel.stem);
    let answered = events(
        router,
        &case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": CUSTOM_SOURCE,
                "DetailType": TEMPLATE_CHANGE,
                "Detail": json!({ "approvalRuleTemplateName": name }).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutEvents refused the probe entry: {answered}"
    );
    let mut arrived: Vec<Value> = Vec::new();
    for _ in 0..POLLS {
        if !arrived.is_empty() {
            break;
        }
        arrived.extend(drain(router, &case, &channel.url).await);
    }
    arrived
}

/// Create a template named for `stem` and answer the envelopes that arrived on that
/// channel for it.
async fn publish_a_template(router: &MultiServiceRouter, channel: &Channel) -> Vec<Value> {
    let case = format!("the channel {}", channel.stem);
    codecommit(
        router,
        &case,
        "CreateApprovalRuleTemplate",
        &json!({
            "approvalRuleTemplateName": format!("{}-tpl", channel.stem),
            "approvalRuleTemplateContent": document(1, &[]),
        }),
    )
    .await;
    let mut arrived: Vec<Value> = Vec::new();
    for _ in 0..POLLS {
        if !arrived.is_empty() {
            break;
        }
        arrived.extend(drain(router, &case, &channel.url).await);
    }
    arrived
}

/// RULE: a rule EventBridge matched hands every accepted entry to its own queue target,
/// whatever else the account holds and whoever else is publishing at the same time — so a
/// client that has just created a rule and confirmed it with a probe of its own can depend
/// on the next matching event reaching it.
///
/// The rows differ along what could make a delivery go missing: several rules on the one
/// default bus, each with a queue target of its own and a content filter that only ONE of
/// them matches, probes and real changes PUBLISHED AT THE SAME TIME, and a channel created
/// after the others have already been delivered to.
#[tokio::test]
async fn every_matched_entry_reaches_its_own_rules_queue_under_concurrent_traffic() {
    let router = router();
    let case = "concurrent channels on the default bus";

    // Three channels, each with its own rule, queue and content filter.
    let first = given_channel(&router, case, "gate-first").await;
    let second = given_channel(&router, case, "gate-second").await;
    let third = given_channel(&router, case, "gate-third").await;

    // Every channel probes AT THE SAME TIME, so the publications and the polls interleave.
    let (one, two, three) = tokio::join!(
        probe(&router, &first),
        probe(&router, &second),
        probe(&router, &third),
    );
    for (channel, arrived) in [(&first, one), (&second, two), (&third, three)] {
        assert_eq!(
            arrived.len(),
            1,
            "case {:?}: the probe each channel put through its own rule must reach its own \
             queue, got {arrived:?}",
            channel.stem
        );
        assert_eq!(
            arrived[0]["detail"]["approvalRuleTemplateName"],
            json!(format!("{}-liveness", channel.stem)),
            "case {:?}: a channel must receive its OWN entry, got {:?}",
            channel.stem,
            arrived[0]
        );
    }

    // And so does a real change, published by this service while the others publish theirs.
    let (one, two, three) = tokio::join!(
        publish_a_template(&router, &first),
        publish_a_template(&router, &second),
        publish_a_template(&router, &third),
    );
    for (channel, arrived) in [(&first, one), (&second, two), (&third, three)] {
        assert_eq!(
            arrived.len(),
            1,
            "case {:?}: the template change must reach the channel whose filter matches it, \
             got {arrived:?}",
            channel.stem
        );
        assert_eq!(
            arrived[0]["detail"]["event"],
            json!(TEMPLATE_CREATED),
            "case {:?}: expected the created template's own event, got {:?}",
            channel.stem,
            arrived[0]
        );
        assert_eq!(
            arrived[0]["detail"]["approvalRuleTemplateName"],
            json!(format!("{}-tpl", channel.stem)),
            "case {:?}: a channel must receive its OWN template's change, got {:?}",
            channel.stem,
            arrived[0]
        );
    }

    // A channel created AFTER all of that is delivered to as well: what the bus already
    // carried decides nothing about the next rule installed on it.
    let latecomer = given_channel(&router, case, "gate-latecomer").await;
    let arrived = probe(&router, &latecomer).await;
    assert_eq!(
        arrived.len(),
        1,
        "case {:?}: a rule installed after the bus has carried traffic must still be \
         delivered to, got {arrived:?}",
        latecomer.stem
    );
    let arrived = publish_a_template(&router, &latecomer).await;
    assert_eq!(
        arrived.len(),
        1,
        "case {:?}: the change a late channel's filter matches must reach it, got {arrived:?}",
        latecomer.stem
    );
}

/// RULE: the template's own lifecycle — minted, its content replaced, its description
/// replaced, renamed, deleted — reaches the rule's queue, one envelope per accepted call,
/// each naming the change and the template as the same call's answer reported it; and a
/// call the service refuses publishes nothing.
#[tokio::test]
async fn every_approval_rule_template_lifecycle_change_reaches_the_rules_queue() {
    let router = router();
    let case = "the template's own lifecycle";
    let url = given_rule_and_queue(&router, case, "codecommit-template-lifecycle").await;
    let caller = caller_arn(&router, case).await;

    // Before any CodeCommit call: the rule and its target are live.
    assert_rule_is_live(&router, case, &url).await;

    // Minted.
    let name = format!("{STEM}-lifecycle");
    let answer = codecommit(
        &router,
        case,
        "CreateApprovalRuleTemplate",
        &json!({
            "approvalRuleTemplateName": name,
            "approvalRuleTemplateContent": document(2, &[]),
        }),
    )
    .await;
    let created = reported(case, &answer);
    let envelope = one_envelope(&router, "a template was created", &url).await;
    assert_envelope(
        "a template was created",
        &envelope,
        &Expected {
            event: TEMPLATE_CREATED,
            name: &name,
            template_id: &created.template_id,
            content_sha256: &created.content_sha256,
            caller: &caller,
            repositories: Vec::new(),
            resources: Vec::new(),
        },
    );
    assert_date("a template was created", &envelope, "creationDate", created.created);
    assert_date(
        "a template was created",
        &envelope,
        "lastModifiedDate",
        created.modified,
    );

    // Its content replaced: the digest the event carries is the digest of what is now
    // stored, which the same answer reports.
    let answer = codecommit(
        &router,
        case,
        "UpdateApprovalRuleTemplateContent",
        &json!({
            "approvalRuleTemplateName": name,
            "newRuleContent": document(3, &["refs/heads/release"]),
        }),
    )
    .await;
    let updated = reported(case, &answer);
    assert_ne!(
        updated.content_sha256, created.content_sha256,
        "the replaced content must have a digest of its own, got {answer}"
    );
    let envelope = one_envelope(&router, "the content was replaced", &url).await;
    assert_envelope(
        "the content was replaced",
        &envelope,
        &Expected {
            event: TEMPLATE_UPDATED,
            name: &name,
            template_id: &created.template_id,
            content_sha256: &updated.content_sha256,
            caller: &caller,
            repositories: Vec::new(),
            resources: Vec::new(),
        },
    );
    assert_date(
        "the content was replaced",
        &envelope,
        "creationDate",
        created.created,
    );
    assert_date(
        "the content was replaced",
        &envelope,
        "lastModifiedDate",
        updated.modified,
    );

    // Its description replaced.
    let answer = codecommit(
        &router,
        case,
        "UpdateApprovalRuleTemplateDescription",
        &json!({
            "approvalRuleTemplateName": name,
            "approvalRuleTemplateDescription": "two reviewers on every release branch",
        }),
    )
    .await;
    let described = reported(case, &answer);
    let envelope = one_envelope(&router, "the description was replaced", &url).await;
    assert_envelope(
        "the description was replaced",
        &envelope,
        &Expected {
            event: TEMPLATE_UPDATED,
            name: &name,
            template_id: &created.template_id,
            content_sha256: &described.content_sha256,
            caller: &caller,
            repositories: Vec::new(),
            resources: Vec::new(),
        },
    );

    // Renamed: the event names the template under the name it now holds, and the id it has
    // held since it was minted.
    let renamed_name = format!("{STEM}-renamed");
    let answer = codecommit(
        &router,
        case,
        "UpdateApprovalRuleTemplateName",
        &json!({
            "oldApprovalRuleTemplateName": name,
            "newApprovalRuleTemplateName": renamed_name,
        }),
    )
    .await;
    let renamed = reported(case, &answer);
    let envelope = one_envelope(&router, "the template was renamed", &url).await;
    assert_envelope(
        "the template was renamed",
        &envelope,
        &Expected {
            event: TEMPLATE_UPDATED,
            name: &renamed_name,
            template_id: &created.template_id,
            content_sha256: &renamed.content_sha256,
            caller: &caller,
            repositories: Vec::new(),
            resources: Vec::new(),
        },
    );

    // A REFUSED call changes nothing, so it publishes nothing: content that is a document
    // providing no version is refused, and the queue stays empty.
    let (status, refusal) = codecommit_answered(
        &router,
        "CreateApprovalRuleTemplate",
        &json!({
            "approvalRuleTemplateName": format!("{STEM}-refused"),
            "approvalRuleTemplateContent": json!({ "Statements": "one approver please" }).to_string(),
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a document providing no version must be refused, got {status} with {refusal}"
    );

    // Deleted: the last change the template publishes, carrying what it held.
    codecommit(
        &router,
        case,
        "DeleteApprovalRuleTemplate",
        &json!({ "approvalRuleTemplateName": renamed_name }),
    )
    .await;
    let envelope = one_envelope(&router, "the template was deleted", &url).await;
    assert_envelope(
        "the template was deleted",
        &envelope,
        &Expected {
            event: TEMPLATE_DELETED,
            name: &renamed_name,
            template_id: &created.template_id,
            content_sha256: &renamed.content_sha256,
            caller: &caller,
            repositories: Vec::new(),
            resources: Vec::new(),
        },
    );

    // Nothing else arrived: the refused call published no envelope of its own.
    let left = drain(&router, "a refused call publishes nothing", &url).await;
    assert!(
        left.is_empty(),
        "a refused call must publish nothing, got {left:?}"
    );
}

/// RULE: a change to WHICH repositories hold the template reaches the same queue, named by
/// the API call that made it, with `detail.repositories` mapping every repository the
/// change reached to its `repositoryId` and `resources` carrying those repositories' ARNs —
/// one repository for the single-resource calls, several for the batch ones, and every
/// repository holding the template for a change to the template itself.
#[tokio::test]
async fn association_changes_name_the_repositories_they_reached() {
    let router = router();
    let case = "which repositories hold the template";
    let url = given_rule_and_queue(&router, case, "codecommit-template-associations").await;
    let caller = caller_arn(&router, case).await;
    assert_rule_is_live(&router, case, &url).await;

    let (alpha, alpha_id, alpha_arn) = given_repository(&router, case, "gate-alpha").await;
    let (beta, beta_id, beta_arn) = given_repository(&router, case, "gate-beta").await;
    let (gamma, gamma_id, gamma_arn) = given_repository(&router, case, "gate-gamma").await;

    let name = format!("{STEM}-associations");
    let answer = codecommit(
        &router,
        case,
        "CreateApprovalRuleTemplate",
        &json!({
            "approvalRuleTemplateName": name,
            "approvalRuleTemplateContent": document(1, &[]),
        }),
    )
    .await;
    let template = reported(case, &answer);
    // The create's own envelope, which the rows below are read after.
    one_envelope(&router, "the template was created", &url).await;

    // One repository, through the single-resource call.
    codecommit(
        &router,
        case,
        "AssociateApprovalRuleTemplateWithRepository",
        &json!({ "approvalRuleTemplateName": name, "repositoryName": alpha }),
    )
    .await;
    let envelope = one_envelope(&router, "one repository was associated", &url).await;
    assert_envelope(
        "one repository was associated",
        &envelope,
        &Expected {
            event: ASSOCIATED,
            name: &name,
            template_id: &template.template_id,
            content_sha256: &template.content_sha256,
            caller: &caller,
            repositories: vec![(alpha.clone(), alpha_id.clone())],
            resources: vec![alpha_arn.clone()],
        },
    );

    // Two repositories and a name no repository holds, through the batch call: the event
    // names exactly the repositories that GAINED the template.
    let absent = format!("{STEM}-absent");
    let batch = codecommit(
        &router,
        case,
        "BatchAssociateApprovalRuleTemplateWithRepositories",
        &json!({
            "approvalRuleTemplateName": name,
            "repositoryNames": [beta, gamma, absent],
        }),
    )
    .await;
    assert_eq!(
        batch["associatedRepositoryNames"],
        json!([beta, gamma]),
        "the batch must associate the two repositories that exist, got {batch}"
    );
    let envelope = one_envelope(&router, "a batch of repositories was associated", &url).await;
    assert_envelope(
        "a batch of repositories was associated",
        &envelope,
        &Expected {
            event: BATCH_ASSOCIATED,
            name: &name,
            template_id: &template.template_id,
            content_sha256: &template.content_sha256,
            caller: &caller,
            repositories: vec![
                (beta.clone(), beta_id.clone()),
                (gamma.clone(), gamma_id.clone()),
            ],
            resources: vec![beta_arn.clone(), gamma_arn.clone()],
        },
    );

    // A change to the TEMPLATE now reaches every repository holding it.
    let answer = codecommit(
        &router,
        case,
        "UpdateApprovalRuleTemplateContent",
        &json!({
            "approvalRuleTemplateName": name,
            "newRuleContent": document(2, &[]),
        }),
    )
    .await;
    let updated = reported(case, &answer);
    let envelope = one_envelope(&router, "the content of a held template was replaced", &url).await;
    assert_envelope(
        "the content of a held template was replaced",
        &envelope,
        &Expected {
            event: TEMPLATE_UPDATED,
            name: &name,
            template_id: &template.template_id,
            content_sha256: &updated.content_sha256,
            caller: &caller,
            repositories: vec![
                (alpha.clone(), alpha_id.clone()),
                (beta.clone(), beta_id.clone()),
                (gamma.clone(), gamma_id.clone()),
            ],
            resources: vec![alpha_arn.clone(), beta_arn.clone(), gamma_arn.clone()],
        },
    );

    // Released, in a batch and singly.
    let released = codecommit(
        &router,
        case,
        "BatchDisassociateApprovalRuleTemplateFromRepositories",
        &json!({
            "approvalRuleTemplateName": name,
            "repositoryNames": [beta, gamma],
        }),
    )
    .await;
    assert_eq!(
        released["disassociatedRepositoryNames"],
        json!([beta, gamma]),
        "the batch must release both repositories, got {released}"
    );
    let envelope = one_envelope(&router, "a batch of repositories was released", &url).await;
    assert_envelope(
        "a batch of repositories was released",
        &envelope,
        &Expected {
            event: BATCH_DISASSOCIATED,
            name: &name,
            template_id: &template.template_id,
            content_sha256: &updated.content_sha256,
            caller: &caller,
            repositories: vec![
                (beta.clone(), beta_id.clone()),
                (gamma.clone(), gamma_id.clone()),
            ],
            resources: vec![beta_arn.clone(), gamma_arn.clone()],
        },
    );

    codecommit(
        &router,
        case,
        "DisassociateApprovalRuleTemplateFromRepository",
        &json!({ "approvalRuleTemplateName": name, "repositoryName": alpha }),
    )
    .await;
    let envelope = one_envelope(&router, "one repository was released", &url).await;
    assert_envelope(
        "one repository was released",
        &envelope,
        &Expected {
            event: DISASSOCIATED,
            name: &name,
            template_id: &template.template_id,
            content_sha256: &updated.content_sha256,
            caller: &caller,
            repositories: vec![(alpha.clone(), alpha_id.clone())],
            resources: vec![alpha_arn.clone()],
        },
    );

    // The associations the events reported are the ones the API reports: no repository
    // holds the template any more, which is what lets it be deleted.
    let holders = codecommit(
        &router,
        case,
        "ListRepositoriesForApprovalRuleTemplate",
        &json!({ "approvalRuleTemplateName": name }),
    )
    .await;
    assert_eq!(
        holders["repositoryNames"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
        Vec::<Value>::new(),
        "every association the events reported released must be released, got {holders}"
    );
}
