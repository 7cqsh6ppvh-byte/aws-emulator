// SPDX-License-Identifier: CC0-1.0

//! A CONTENT MATCHER nested under a rule's `detail`, pinned end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the real
//! `MultiServiceRouter` with Amazon SQS beside EventBridge on one engine — so every row is
//! read where a consumer reads it: on the queue the rule targets.
//!
//! The RULE pinned here: **an enabled rule matches a published event when EVERY member of its
//! `EventPattern` matches, and a member nested under `detail` is matched against the value the
//! event's `detail` document carries at THAT path — so a content matcher written there (an
//! `{"<operator>": <operand>}` object: `prefix`, `suffix`, `equals-ignore-case`, `wildcard`,
//! `anything-but`, `numeric`, `cidr`, `exists`) decides the match from that field's own value,
//! whatever depth it sits at and whether the path is spelled by nesting or by a member name
//! carrying the separator. An event the whole pattern admits is delivered to every target of
//! that rule, so a queue target receives one message carrying the whole envelope — admitted by
//! that queue's own `Policy`, here a grant to `events.amazonaws.com` scoped by `aws:SourceArn`
//! to the invoking rule's ARN — and an event the pattern does not admit is delivered nowhere,
//! while the publication is accepted all the same (`FailedEntryCount` 0), because an event no
//! rule matched is not a failed entry.**
//!
//! The operator list is the one the pattern language admits
//! (`crate`-internal `state::event_pattern`'s own match types, the set `match_operator`
//! answers for), and the rows are tested on operators and shapes beyond the one a recording
//! happens to carry: the matcher kind, the DEPTH the filtered member sits at inside `detail`,
//! whether the path is spelled as nesting or as a dotted member name, a matcher folded through
//! `equals-ignore-case`, and — for the same pattern shape — a value the matcher admits beside
//! one it does not.
//!
//! The harness (the router with EventBridge and Amazon SQS on one engine) is
//! `tests/all/target_dispatch.rs`'s.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::target_dispatch::{drain, emulator, events, given_queue_with_policy, Emulator};

/// The service principal EventBridge invokes a resource-policy target as, written out here
/// rather than imported so a wrong constant in the implementation cannot make a row pass.
const SERVICE_PRINCIPAL: &str = "events.amazonaws.com";

/// The `Source` and `DetailType` every row publishes under, and the two the rules' patterns
/// list beside their nested matcher. The source list names a RESERVED source as well, which a
/// pattern may list and no caller may publish under, so a row's event matches on the second
/// member of that list.
const RESERVED_SOURCE: &str = "aws.codecommit";
const SOURCE: &str = "com.example.review-gates";
const DETAIL_TYPE: &str = "CodeCommit Approval Rule Template Change";

/// The value every row's filtered member is compared against, and the prefix the rows that
/// filter on one use: a name, with a suffix making it longer than the prefix.
const STEM: &str = "sim2real-art-6dfe220e727f";

/// How long a row that EXPECTS a delivery looks for it. Generous, because what it waits for is
/// a condition rather than a span.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);

/// How long a row that expects NO delivery keeps looking before concluding none was made. A
/// bound on an ABSENCE, so it is the one span a slow host may spend without changing the
/// verdict: the admitted rows prove the same wiring delivers in a fraction of it.
const WITHHELD_WINDOW: Duration = Duration::from_secs(3);

/// How long the poll loops pause between two looks at the queue.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// One row: the case, the `detail` half of the rule's pattern, the `Detail` document the event
/// carries, and whether that event is one the pattern admits.
struct Row {
    case: &'static str,
    detail_pattern: Value,
    detail: Value,
    delivered: bool,
}

/// The rows: one content matcher nested under `detail` each, spanning the operators the
/// language admits, the depth the filtered member sits at, and both verdicts.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a prefix matcher the field's value starts with",
            detail_pattern: json!({ "approvalRuleTemplateName": [{ "prefix": STEM }] }),
            detail: json!({ "approvalRuleTemplateName": format!("{STEM}-liveness") }),
            delivered: true,
        },
        Row {
            case: "a prefix matcher the field's value does not start with",
            detail_pattern: json!({ "approvalRuleTemplateName": [{ "prefix": STEM }] }),
            detail: json!({ "approvalRuleTemplateName": format!("other-{STEM}") }),
            delivered: false,
        },
        Row {
            case: "a prefix matcher beside a literal member of the same document",
            detail_pattern: json!({
                "approvalRuleTemplateName": [{ "prefix": STEM }],
                "event": ["approvalRuleTemplateCreated"],
            }),
            detail: json!({
                "approvalRuleTemplateName": format!("{STEM}-gate0"),
                "event": "approvalRuleTemplateCreated",
            }),
            delivered: true,
        },
        Row {
            case: "a prefix matcher two levels inside detail",
            detail_pattern: json!({
                "template": { "name": [{ "prefix": STEM }] },
            }),
            detail: json!({ "template": { "name": format!("{STEM}-nested") } }),
            delivered: true,
        },
        Row {
            case: "a prefix matcher at a path spelled by a dotted member name",
            detail_pattern: json!({ "template.name": [{ "prefix": STEM }] }),
            detail: json!({ "template": { "name": format!("{STEM}-dotted") } }),
            delivered: true,
        },
        Row {
            case: "a suffix matcher the field's value ends with",
            detail_pattern: json!({ "approvalRuleTemplateName": [{ "suffix": "-liveness" }] }),
            detail: json!({ "approvalRuleTemplateName": format!("{STEM}-liveness") }),
            delivered: true,
        },
        Row {
            case: "an equals-ignore-case matcher folding the field's own case",
            detail_pattern: json!({
                "event": [{ "equals-ignore-case": "APPROVALRULETEMPLATECREATED" }],
            }),
            detail: json!({ "event": "approvalRuleTemplateCreated" }),
            delivered: true,
        },
        Row {
            case: "a wildcard matcher spanning a run of characters",
            detail_pattern: json!({ "approvalRuleTemplateName": [{ "wildcard": "sim2real-*-gate*" }] }),
            detail: json!({ "approvalRuleTemplateName": format!("{STEM}-gate1") }),
            delivered: true,
        },
        Row {
            case: "a prefix matcher folded through equals-ignore-case",
            detail_pattern: json!({
                "approvalRuleTemplateName": [{
                    "prefix": { "equals-ignore-case": STEM.to_uppercase() },
                }],
            }),
            detail: json!({ "approvalRuleTemplateName": format!("{STEM}-folded") }),
            delivered: true,
        },
        Row {
            case: "an anything-but matcher excluding the field's value",
            detail_pattern: json!({
                "event": [{ "anything-but": ["approvalRuleTemplateCreated"] }],
            }),
            detail: json!({ "event": "approvalRuleTemplateCreated" }),
            delivered: false,
        },
        Row {
            case: "an anything-but matcher admitting a value outside its list",
            detail_pattern: json!({
                "event": [{ "anything-but": ["approvalRuleTemplateDeleted"] }],
            }),
            detail: json!({ "event": "approvalRuleTemplateUpdated" }),
            delivered: true,
        },
        Row {
            case: "a numeric matcher covering the nested number",
            detail_pattern: json!({
                "content": { "approvals": [{ "numeric": [">=", 1, "<", 5] }] },
            }),
            detail: json!({ "content": { "approvals": 2 } }),
            delivered: true,
        },
        Row {
            case: "a numeric matcher the nested number sits outside",
            detail_pattern: json!({
                "content": { "approvals": [{ "numeric": [">", 5] }] },
            }),
            detail: json!({ "content": { "approvals": 2 } }),
            delivered: false,
        },
        Row {
            case: "an exists matcher on a member the detail carries",
            detail_pattern: json!({ "approvalRuleTemplateId": [{ "exists": true }] }),
            detail: json!({ "approvalRuleTemplateId": "11111111-2222-3333-4444-555555555555" }),
            delivered: true,
        },
        Row {
            case: "an exists matcher on a member the detail does not carry",
            detail_pattern: json!({ "repositoryName": [{ "exists": false }] }),
            detail: json!({ "approvalRuleTemplateName": format!("{STEM}-no-repository") }),
            delivered: true,
        },
        Row {
            case: "a cidr matcher covering the nested address",
            detail_pattern: json!({ "caller": { "ip": [{ "cidr": "10.0.0.0/8" }] } }),
            detail: json!({ "caller": { "ip": "10.7.3.1" } }),
            delivered: true,
        },
        Row {
            case: "a matcher over a member the event carries a list at",
            detail_pattern: json!({ "approvalRuleTemplateNames": [{ "prefix": STEM }] }),
            detail: json!({
                "approvalRuleTemplateNames": ["other", format!("{STEM}-in-a-list")],
            }),
            delivered: true,
        },
    ]
}

/// The whole `EventPattern` a row's rule carries: the two source values and the detail type
/// every row publishes under, and that row's own nested matcher.
fn pattern(detail_pattern: &Value) -> String {
    json!({
        "source": [RESERVED_SOURCE, SOURCE],
        "detail-type": [DETAIL_TYPE],
        "detail": detail_pattern,
    })
    .to_string()
}

/// The queue policy a row writes: this service's principal allowed `sqs:SendMessage` on that
/// queue, scoped by `aws:SourceArn` to the ARN of the rule being invoked — the grant form a
/// client scoping a queue to one rule writes.
fn document(queue_arn: &str, rule_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowThisRule",
            "Effect": "Allow",
            "Principal": { "Service": SERVICE_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn } },
        }],
    })
    .to_string()
}

/// A rule called `name` carrying `pattern`, `ENABLED`; answers the ARN this service minted for
/// it, which is what the row's queue policy is scoped to.
async fn given_rule(emulator: &Emulator, case: &str, name: &str, pattern: &str) -> String {
    let (status, body) = events(
        emulator,
        "PutRule",
        &json!({ "Name": name, "EventPattern": pattern, "State": "ENABLED" }),
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: PutRule answered {status} {body}");
    body["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no RuleArn in {body}"))
        .to_string()
}

/// A content matcher nested under `detail` decides the match from the event's own detail field,
/// and an event the whole pattern admits reaches the rule's queue target.
#[tokio::test]
async fn a_nested_content_matcher_decides_the_delivery_to_a_queue_target() {
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        let rule = format!("nested-matcher-rule-{index}");
        let rule_arn = given_rule(&emulator, case, &rule, &pattern(&row.detail_pattern)).await;
        let scoped = rule_arn.clone();
        let policy = move |queue_arn: &str| document(queue_arn, &scoped);
        let (url, queue_arn) = given_queue_with_policy(
            &emulator,
            &format!("nested-matcher-queue-{index}"),
            Some(&policy),
        )
        .await;

        let (status, body) = events(
            &emulator,
            "PutTargets",
            &json!({
                "Rule": rule,
                "Targets": [{ "Id": "art-queue", "Arn": queue_arn }],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutTargets answered {status} {body}"
        );
        assert_eq!(
            body["FailedEntryCount"],
            json!(0),
            "case {case:?}: the queue target was accepted, got {body}"
        );

        let (status, body) = events(
            &emulator,
            "PutEvents",
            &json!({
                "Entries": [{
                    "Source": SOURCE,
                    "DetailType": DETAIL_TYPE,
                    "Detail": row.detail.to_string(),
                }],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutEvents answered {status} {body}"
        );
        // Accepted whether or not any rule matched it: an entry no rule matched is not a
        // failed entry.
        assert_eq!(
            body["FailedEntryCount"],
            json!(0),
            "case {case:?}: the entry was accepted, got {body}"
        );

        if row.delivered {
            let deadline = Instant::now() + DELIVERY_DEADLINE;
            let mut messages: Vec<Value> = Vec::new();
            while messages.is_empty() && Instant::now() < deadline {
                messages.extend(drain(&emulator, &url).await);
                tokio::time::sleep(POLL_PAUSE).await;
            }
            assert_eq!(
                messages.len(),
                1,
                "case {case:?}: the matched event reaches the rule's queue once, got {messages:?}"
            );
            let text = messages[0]["Body"].as_str().unwrap_or_default();
            let envelope: Value = serde_json::from_str(text)
                .unwrap_or_else(|error| panic!("case {case:?}: the body is not JSON ({error})"));
            assert_eq!(
                envelope["source"].as_str(),
                Some(SOURCE),
                "case {case:?}: the delivered envelope carries the published source, got {text}"
            );
            assert_eq!(
                envelope["detail-type"].as_str(),
                Some(DETAIL_TYPE),
                "case {case:?}: the delivered envelope carries the published detail type, got \
                 {text}"
            );
            assert_eq!(
                envelope.get("detail"),
                Some(&row.detail),
                "case {case:?}: the delivered envelope carries the published detail document, \
                 got {text}"
            );
        } else {
            let watching = Instant::now();
            while watching.elapsed() < WITHHELD_WINDOW {
                let messages = drain(&emulator, &url).await;
                assert!(
                    messages.is_empty(),
                    "case {case:?}: an event this pattern does not admit reaches no target, got \
                     {messages:?}"
                );
                tokio::time::sleep(POLL_PAUSE).await;
            }
        }
    }
}
