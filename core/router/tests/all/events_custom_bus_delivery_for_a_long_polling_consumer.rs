// SPDX-License-Identifier: CC0-1.0

//! What a LONG-POLLING consumer of a custom event bus's Amazon SQS targets observes, driven
//! against the emulator a customer STARTS — the built binary, on its own TLS port, with every
//! call signed as an SDK signs it.
//!
//! Two rules are pinned here, both about an event a client publishes onto a NON-DEFAULT bus
//! being observable to the consumer that reads it with `ReceiveMessage`:
//!
//! * **A rule is evaluated only while its `State` is not `DISABLED`** (`RuleState` is
//!   `ENABLED | DISABLED | ENABLED_WITH_ALL_CLOUDTRAIL_MANAGEMENT_EVENTS`,
//!   `smithy_query(query="shape", shape="RuleState")`), so an event published inside a disabled
//!   window is matched by nothing — neither delivered nor dead-lettered, then or after the rule
//!   is enabled again — while from the first event published after `EnableRule` every matching
//!   event is handed to the rule's target, and a hand-over the target's own documents refuse is
//!   parked on the queue `Targets[].DeadLetterConfig.Arn` names ("the ARN of the SQS queue
//!   specified as the target for the dead-letter queue") carrying the rule, the target and the
//!   refusal that stopped the delivery.
//! * **`PutEvents.Entries` is `@required` and modelled `@length(min: 1, max: 10)`**
//!   (`smithy_query(query="shape", shape="PutEventsRequestEntryList")`), so a request past that
//!   bound is refused as a WHOLE — HTTP 400 `ValidationException`, quoting the entries the
//!   request carried, publishing none of them — while a request inside it is accepted
//!   (`FailedEntryCount` 0 with one `EventId` per entry) and every one of its entries reaches
//!   the target of the rule that matched it.
//!
//! What this adds to the suites that already pin both halves in process — this crate's
//! `tests/all/events_put_events_entry_bound_delivery.rs` and the owning crate's
//! `tests/all/rule_state_gates_evaluation_and_dead_lettering.rs` and
//! `tests/all/put_events_entry_count_limit.rs` — is the axis none of them can see: the consumer
//! reads the queues over a SOCKET, from the started binary, with the WAIT a long-polling
//! consumer names on the request (`ReceiveMessageRequest$WaitTimeSeconds`: "the duration (in
//! seconds) for which the call waits for a message to arrive in the queue before returning. If
//! a message is available, the call returns sooner than `WaitTimeSeconds`"), projecting every
//! message attribute the way a dead-letter consumer does. A wait bounds only how long an EMPTY
//! queue is waited on, so it never delays a message already parked and a wait that does expire
//! still answers, carrying no `Messages` — which is what makes the whole exchange reach a
//! verdict for a client that polls it.
//!
//! The rows differ along what each rule generalises over and nothing else: the FORM of the
//! consumer's wait (none at all, a zero, and the five seconds a long-polling consumer names) and
//! how many events the disabled window swallows for the first; the number of entries one request
//! carries — inside the bound and past it — for the second.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;

/// The Region every call below is signed for and addressed in — not the harness's own default,
/// because a delivery is decided in the Region the publication was made in and nothing about
/// either rule is particular to one Region.
const REGION: &str = "us-west-2";

/// `PutEventsRequestEntryList`'s modelled `@length` maximum, written out here rather than
/// imported so a wrong constant in the implementation cannot make a row pass.
///
/// `pub(crate)` with the harness below it: the sibling suite for the OTHER axes of this arm
/// ([`crate::events_rule_state_arm_on_a_started_emulator`]) drives the same started binary the
/// same way, so it reads this bound and that harness rather than keeping a second copy.
pub(crate) const MAX_ENTRIES: usize = 10;

/// The `DetailType` every entry below carries, and the service principal a delivery to a
/// resource-policy-governed target is made as.
const DETAIL_TYPE: &str = "Long Polling Consumer Probe";
pub(crate) const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The dead-letter message attributes "EventBridge adds … to the dead-letter message", which is
/// what a consumer of that queue triages on.
pub(crate) const RULE_ARN_ATTRIBUTE: &str = "RULE_ARN";
pub(crate) const TARGET_ARN_ATTRIBUTE: &str = "TARGET_ARN";
pub(crate) const ERROR_CODE_ATTRIBUTE: &str = "ERROR_CODE";
pub(crate) const ERROR_MESSAGE_ATTRIBUTE: &str = "ERROR_MESSAGE";

/// The error code a refused input member of EventBridge answers under.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// How long a row waits for something it EXPECTS, and how long it watches to conclude that
/// nothing was published. Both are generous: what each row waits for is a CONDITION, so a
/// loaded host delays a row instead of breaking it, and the absence window is the one span a
/// slow host may spend without changing a verdict — the arms that expect a delivery prove the
/// same wiring hands one over in a fraction of it.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(90);
const ABSENCE_WINDOW: Duration = Duration::from_secs(3);

/// How long a poll loop pauses between two looks at a queue when the consumer named no wait of
/// its own: the WAIT is what spaces a long-polling consumer's looks, and a consumer that names
/// none would otherwise look as fast as the host allows.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The pause one look costs for `wait`, which is none at all once the request carries a wait.
fn pause_after(wait: Option<u32>) {
    if wait.unwrap_or(0) == 0 {
        std::thread::sleep(POLL_PAUSE);
    }
}

/// One EventBridge call (`awsJson1_1`), as its status and parsed body.
fn events(started: &Started, operation: &str, body: &Value) -> (u16, Value) {
    let (status, text) = started.call_in_region(
        REGION,
        "events",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &format!("AWSEvents.{operation}")),
        ],
        body.to_string().into_bytes(),
    );
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// One EventBridge call that must answer 200.
pub(crate) fn served(started: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = events(started, operation, body);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with \
         {answered}"
    );
    answered
}

/// One Amazon SQS call (`awsJson1_0`) that must answer 200.
pub(crate) fn sqs(started: &Started, case: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = started.call_in_region(
        REGION,
        "sqs",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("x-amz-target", &format!("AmazonSQS.{operation}")),
        ],
        body.to_string().into_bytes(),
    );
    let answered: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with \
         {answered}"
    );
    answered
}

/// A queue called `name`, answering its url and the ARN a rule names it by; `policy` is written
/// onto it when given, from the queue's own ARN.
pub(crate) fn queue(
    started: &Started,
    case: &str,
    name: &str,
    policy: Option<&dyn Fn(&str) -> String>,
) -> (String, String) {
    let created = sqs(started, case, "CreateQueue", &json!({ "QueueName": name }));
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateQueue({name:?}) answered {created}"))
        .to_string();
    let attributes = sqs(
        started,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    );
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    if let Some(policy) = policy {
        sqs(
            started,
            case,
            "SetQueueAttributes",
            &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy(&arn) } }),
        );
    }
    (url, arn)
}

/// The grant a queue carries for this service's deliveries, scoped by `aws:SourceArn` to
/// `rule_arn` when given — the form AWS's own dead-letter guidance writes.
pub(crate) fn document(queue_arn: &str, rule_arn: Option<&str>) -> String {
    match rule_arn {
        Some(rule_arn) => scoped_document(queue_arn, "ArnEquals", rule_arn),
        None => grant_document(queue_arn, None),
    }
}

/// The same grant, scoped by `aws:SourceArn` with the condition operator `operator` to
/// `pattern`: `ArnEquals` names ONE rule's ARN, `ArnLike` a set of them (`rule/<bus>/*`), and
/// both are forms a client writes onto a queue a rule delivers to.
pub(crate) fn scoped_document(queue_arn: &str, operator: &str, pattern: &str) -> String {
    grant_document(
        queue_arn,
        Some(json!({ operator: { "aws:SourceArn": pattern } })),
    )
}

/// The one statement both forms above are, carrying `condition` where they scope it.
fn grant_document(queue_arn: &str, condition: Option<Value>) -> String {
    let mut statement = json!({
        "Effect": "Allow",
        "Principal": { "Service": EVENTS_PRINCIPAL },
        "Action": "sqs:SendMessage",
        "Resource": queue_arn,
    });
    if let Some(condition) = condition {
        statement["Condition"] = condition;
    }
    json!({ "Version": "2012-10-17", "Statement": [statement] }).to_string()
}

/// ONE receive on the queue at `url`, made the way a consumer makes it: up to ten messages,
/// every message attribute projected, and the row's own wait form — `None` for a consumer that
/// names none at all.
fn received(started: &Started, case: &str, url: &str, wait: Option<u32>) -> Vec<Value> {
    let mut request = json!({
        "QueueUrl": url,
        "MaxNumberOfMessages": 10,
        "MessageAttributeNames": ["All"],
    });
    if let Some(wait) = wait {
        request["WaitTimeSeconds"] = json!(wait);
    }
    let answered = sqs(started, case, "ReceiveMessage", &request);
    answered["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Look at `url` until it has handed over at least `wanted` messages or [`DELIVERY_DEADLINE`]
/// passes — whichever comes first. Each message is DELETED as it is taken, so nothing is
/// counted twice.
pub(crate) fn collected(
    started: &Started,
    case: &str,
    url: &str,
    wait: Option<u32>,
    wanted: usize,
) -> Vec<Value> {
    let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
    let mut taken: Vec<Value> = Vec::new();
    loop {
        let batch = received(started, case, url, wait);
        for message in &batch {
            if let Some(handle) = message["ReceiptHandle"].as_str() {
                sqs(
                    started,
                    case,
                    "DeleteMessage",
                    &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
                );
            }
        }
        taken.extend(batch);
        if taken.len() >= wanted || Instant::now() >= giving_up_at {
            return taken;
        }
        pause_after(wait);
    }
}

/// Watch `url` for [`ABSENCE_WINDOW`] and answer everything that arrived on it, so a row can
/// assert that nothing did.
pub(crate) fn watched(started: &Started, case: &str, url: &str, wait: Option<u32>) -> Vec<Value> {
    let watching = Instant::now();
    let mut seen: Vec<Value> = Vec::new();
    while watching.elapsed() < ABSENCE_WINDOW {
        seen.extend(received(started, case, url, wait));
        pause_after(wait);
    }
    seen
}

/// The `marker` each delivered envelope's detail carries, in ascending order.
pub(crate) fn markers(messages: &[Value]) -> Vec<String> {
    let mut found: Vec<String> = messages
        .iter()
        .filter_map(|message| {
            let body = message["Body"].as_str()?;
            let envelope: Value = serde_json::from_str(body).ok()?;
            Some(envelope.pointer("/detail/marker")?.as_str()?.to_string())
        })
        .collect();
    found.sort();
    found
}

/// The string value of `message`'s message attribute `name`, or the empty string.
pub(crate) fn attribute(message: &Value, name: &str) -> String {
    message["MessageAttributes"][name]["StringValue"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// One entry carrying `marker` for the bus `bus` and the source `source`.
fn marked_entry(bus: &str, source: &str, marker: &str) -> Value {
    json!({
        "Source": source,
        "DetailType": DETAIL_TYPE,
        "Detail": json!({ "marker": marker }).to_string(),
        "EventBusName": bus,
    })
}

/// A publication of one marked entry, which must be accepted whole.
pub(crate) fn publish(started: &Started, case: &str, bus: &str, source: &str, marker: &str) {
    let answered = served(
        started,
        case,
        "PutEvents",
        &json!({ "Entries": [marked_entry(bus, source, marker)] }),
    );
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {case:?}: the entry {marker:?} must be accepted, got {answered}"
    );
}

/// One row of the rule-state suite: the wait form its consumer reads the queues with, and how
/// many events the disabled window swallows.
struct StateRow {
    case: &'static str,
    wait: Option<u32>,
    published_while_disabled: usize,
}

/// RULE: a rule on a custom bus is evaluated only while its `State` is not `DISABLED`, and a
/// hand-over its target refuses is parked on the target's dead-letter queue — observable to the
/// consumer that long-polls it, whatever wait form that consumer names.
#[test]
fn a_disabled_rule_withholds_the_dead_letter_an_enabled_rule_parks() {
    let started = Started::start();
    let rows = [
        StateRow {
            case: "a consumer naming no wait at all, one event swallowed",
            wait: None,
            published_while_disabled: 1,
        },
        StateRow {
            case: "a consumer naming a zero wait, two events swallowed",
            wait: Some(0),
            published_while_disabled: 2,
        },
        StateRow {
            case: "a long-polling consumer, five seconds, three events swallowed",
            wait: Some(5),
            published_while_disabled: 3,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let bus = format!("long-poll-dlq-bus-{index}");
        let rule = format!("long-poll-dlq-rule-{index}");
        let source = format!("com.example.long-poll.dlq.{index}");

        served(&started, case, "CreateEventBus", &json!({ "Name": &bus }));
        let ruled = served(
            &started,
            case,
            "PutRule",
            &json!({
                "Name": &rule,
                "EventBusName": &bus,
                "EventPattern": json!({ "source": [&source] }).to_string(),
                "State": "ENABLED",
            }),
        );
        let rule_arn = ruled["RuleArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no RuleArn in {ruled}"))
            .to_string();

        // The target has granted this service nothing, so the hand-over is refused; the
        // dead-letter queue's own grant is scoped to the invoking rule.
        let (target_url, target_arn) = queue(&started, case, &format!("long-poll-bare-{index}"), None);
        let scoped = rule_arn.clone();
        let grant = move |queue_arn: &str| document(queue_arn, Some(&scoped));
        let (dead_letter_url, dead_letter_arn) =
            queue(&started, case, &format!("long-poll-dlq-{index}"), Some(&grant));

        let targeted = served(
            &started,
            case,
            "PutTargets",
            &json!({
                "Rule": &rule,
                "EventBusName": &bus,
                "Targets": [{
                    "Id": "bare",
                    "Arn": &target_arn,
                    "RetryPolicy": {
                        "MaximumRetryAttempts": 185,
                        "MaximumEventAgeInSeconds": 86_400,
                    },
                    "DeadLetterConfig": { "Arn": &dead_letter_arn },
                }],
            }),
        );
        assert_eq!(
            targeted["FailedEntryCount"],
            json!(0),
            "case {case:?}: the queue target must be accepted, got {targeted}"
        );

        // The disabled window: the rule is not evaluated at all inside it.
        served(
            &started,
            case,
            "DisableRule",
            &json!({ "Name": &rule, "EventBusName": &bus }),
        );
        let described = served(
            &started,
            case,
            "DescribeRule",
            &json!({ "Name": &rule, "EventBusName": &bus }),
        );
        assert_eq!(
            described["State"].as_str(),
            Some("DISABLED"),
            "case {case:?}: DescribeRule must report the state DisableRule left, got {described}"
        );
        let swallowed: Vec<String> = (0..row.published_while_disabled)
            .map(|at| format!("disabled-{at}"))
            .collect();
        for marker in &swallowed {
            publish(&started, case, &bus, &source, marker);
        }
        for (url, which) in [
            (&dead_letter_url, "dead-letter queue"),
            (&target_url, "target"),
        ] {
            let seen = watched(&started, case, url, row.wait);
            assert!(
                seen.is_empty(),
                "case {case:?}: a disabled rule is evaluated by nothing, so its {which} stays \
                 empty, got {:?}",
                markers(&seen)
            );
        }

        // Enabled again: from the next matching event the rule is evaluated as before.
        served(
            &started,
            case,
            "EnableRule",
            &json!({ "Name": &rule, "EventBusName": &bus }),
        );
        let described = served(
            &started,
            case,
            "DescribeRule",
            &json!({ "Name": &rule, "EventBusName": &bus }),
        );
        assert_eq!(
            described["State"].as_str(),
            Some("ENABLED"),
            "case {case:?}: DescribeRule must report ENABLED after EnableRule, got {described}"
        );
        publish(&started, case, &bus, &source, "enabled");

        let parked = collected(&started, case, &dead_letter_url, row.wait, 1);
        assert_eq!(
            markers(&parked),
            vec!["enabled".to_string()],
            "case {case:?}: expected exactly one dead letter, for the event published after the \
             rule was enabled, got {:?}",
            markers(&parked)
        );
        for message in &parked {
            let named = attribute(message, RULE_ARN_ATTRIBUTE);
            assert_eq!(
                named, rule_arn,
                "case {case:?}: expected {RULE_ARN_ATTRIBUTE} to name the invoking rule, got \
                 {named:?}"
            );
            let named = attribute(message, TARGET_ARN_ATTRIBUTE);
            assert_eq!(
                named, target_arn,
                "case {case:?}: expected {TARGET_ARN_ATTRIBUTE} to name the refused target, got \
                 {named:?}"
            );
            for name in [ERROR_CODE_ATTRIBUTE, ERROR_MESSAGE_ATTRIBUTE] {
                let stated = attribute(message, name);
                assert!(
                    !stated.is_empty(),
                    "case {case:?}: a dead letter states why the delivery failed, so {name} must \
                     carry a value, got {message}"
                );
            }
        }

        // Nothing of the disabled window arrives late on either queue, and the target that
        // refused the hand-over holds nothing.
        for (url, which) in [
            (&dead_letter_url, "dead-letter queue"),
            (&target_url, "target"),
        ] {
            let late = watched(&started, case, url, row.wait);
            assert!(
                late.is_empty(),
                "case {case:?}: nothing more reaches the {which} — the events of the disabled \
                 window are gone rather than deferred — got {:?}",
                markers(&late)
            );
        }
    }
}

/// `count` entries onto `bus`, each carrying the three properties an event needs and its
/// position in the batch.
pub(crate) fn entries(bus: &str, source: &str, count: usize) -> Vec<Value> {
    (0..count)
        .map(|index| marked_entry(bus, source, &format!("entry-{index}")))
        .collect()
}

/// The sentence the validation layer in front of EventBridge answers a request past the
/// `Entries` bound with, for the entries `submitted` carried.
///
/// Every word of it is fixed text but the values each entry supplied: the count and the clause
/// are the envelope's, and the echo prints the request object the layer refused, whose member
/// list and `null` markers are that object's — seven of them this model's own
/// (`smithy_query(query="shape", shape="PutEventsRequestEntry")` gives `Time Source Resources
/// DetailType Detail EventBusName TraceHeader`) and three it does not declare, which nothing in
/// a request to this service can set.
fn expected_refusal(submitted: &[Value]) -> String {
    let rendered: Vec<String> = submitted
        .iter()
        .map(|entry| {
            let member = |name: &str| entry[name].as_str().unwrap_or_default().to_string();
            format!(
                "PutEventsRequestEntry(time=null, source={}, resources=null, detailType={}, \
                 eventGroupId=null, detail={}, eventBusName={}, traceHeader=null, \
                 kmsKeyIdentifier=null, internalMetadata=null)",
                member("Source"),
                member("DetailType"),
                member("Detail"),
                member("EventBusName"),
            )
        })
        .collect();
    format!(
        "1 validation error detected: Value '[{}]' at 'entries' failed to satisfy constraint: \
         Member must have length less than or equal to {MAX_ENTRIES}",
        rendered.join(", ")
    )
}

/// RULE: a `PutEvents` past the modelled `Entries` bound is refused whole and publishes nothing,
/// while one inside it is accepted and every entry reaches the long-polling consumer of the
/// queue its rule targets on the custom bus it was published to.
#[test]
fn the_entry_bound_is_whole_and_an_accepted_batch_reaches_the_consumer() {
    let started = Started::start();
    // (case, how many entries the request carries, whether the bound admits it)
    let rows: [(&str, usize, bool); 5] = [
        ("one entry", 1, true),
        ("half the bound", MAX_ENTRIES / 2, true),
        ("exactly the bound", MAX_ENTRIES, true),
        ("one past the bound", MAX_ENTRIES + 1, false),
        ("three past the bound", MAX_ENTRIES + 3, false),
    ];

    for (index, (case, count, admitted)) in rows.iter().enumerate() {
        let (case, count, admitted) = (*case, *count, *admitted);
        let bus = format!("long-poll-bound-bus-{index}");
        let rule = format!("long-poll-bound-rule-{index}");
        let source = format!("com.example.long-poll.bound.{index}");

        served(&started, case, "CreateEventBus", &json!({ "Name": &bus }));
        let ruled = served(
            &started,
            case,
            "PutRule",
            &json!({
                "Name": &rule,
                "EventBusName": &bus,
                "EventPattern": json!({ "source": [&source] }).to_string(),
                "State": "ENABLED",
            }),
        );
        let rule_arn = ruled["RuleArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no RuleArn in {ruled}"))
            .to_string();
        let scoped = rule_arn.clone();
        let grant = move |queue_arn: &str| document(queue_arn, Some(&scoped));
        let (url, arn) = queue(
            &started,
            case,
            &format!("long-poll-bound-queue-{index}"),
            Some(&grant),
        );
        let targeted = served(
            &started,
            case,
            "PutTargets",
            &json!({
                "Rule": &rule,
                "EventBusName": &bus,
                "Targets": [{ "Id": "queue", "Arn": &arn }],
            }),
        );
        assert_eq!(
            targeted["FailedEntryCount"],
            json!(0),
            "case {case:?}: the queue target must be accepted, got {targeted}"
        );

        // The wiring is live before the row's own request is judged: one entry published and
        // handed to the consumer, the way a client checks a pipeline it just configured.
        publish(&started, case, &bus, &source, "liveness");
        let live = collected(&started, case, &url, Some(5), 1);
        assert_eq!(
            markers(&live),
            vec!["liveness".to_string()],
            "case {case:?}: the rule's target must receive the liveness event before the row is \
             judged, got {:?}",
            markers(&live)
        );

        let submitted = entries(&bus, &source, count);
        let (status, answered) = events(&started, "PutEvents", &json!({ "Entries": &submitted }));
        if admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: a request of {count} entries is inside the bound, got {status} \
                 with {answered}"
            );
            assert_eq!(
                answered["FailedEntryCount"],
                json!(0),
                "case {case:?}: every entry of an accepted request is published, got {answered}"
            );
            let ids: BTreeSet<String> = answered["Entries"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|entry| entry["EventId"].as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect();
            assert_eq!(
                ids.len(),
                count,
                "case {case:?}: expected {count} distinct non-empty EventIds, got {answered}"
            );
            let delivered = collected(&started, case, &url, Some(5), count);
            let expected: Vec<String> = {
                let mut markers: Vec<String> =
                    (0..count).map(|index| format!("entry-{index}")).collect();
                markers.sort();
                markers
            };
            assert_eq!(
                markers(&delivered),
                expected,
                "case {case:?}: expected every entry of the accepted request on the rule's \
                 target, got {:?}",
                markers(&delivered)
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: a request of {count} entries is past the bound, so it is refused \
                 whole, got {status} with {answered}"
            );
            let code = answered["__type"]
                .as_str()
                .map(|name| name.rsplit('#').next().unwrap_or(name).to_string())
                .unwrap_or_default();
            assert_eq!(
                code, VALIDATION_EXCEPTION,
                "case {case:?}: the refusal names the constraint that failed, got {answered}"
            );
            let message = answered["message"].as_str().unwrap_or_default();
            assert_eq!(
                message,
                expected_refusal(&submitted),
                "case {case:?}: the refusal states one clause about the entries list, quoting \
                 every entry the request carried, got {message:?}"
            );
            let seen = watched(&started, case, &url, Some(5));
            assert!(
                seen.is_empty(),
                "case {case:?}: a request refused whole publishes nothing, so none of its \
                 {count} entries reaches the target, got {:?}",
                markers(&seen)
            );
        }
    }
}
