// SPDX-License-Identifier: CC0-1.0

//! Which log group CLASS a subscription filter may be configured on, and what the destination
//! it names then receives — end to end on the fan-out router this target already assembles
//! ([`crate::subscription_fan_out::Emulator::with_iam`]: CloudWatch Logs beside Kinesis, IAM and
//! CloudWatch on one engine), so a delivery is observed where a consumer observes it and the
//! delivery role is the one IAM itself holds.
//!
//! RULE: real-time delivery of ingested events is outside the subset of features a log group
//! class other than Standard supports ("the `Standard` log class supports all CloudWatch Logs
//! features", `CreateLogGroup$logGroupClass`), so `PutSubscriptionFilter` naming a group of any
//! other class is refused with `ValidationException` and the service's fixed sentence for the
//! class, stores no filter and writes nothing at all to the destination it named — a group of
//! such a class therefore delivers nothing however much is ingested into it. On a group of the
//! Standard class the identical put is served, and every event the filter's pattern selects
//! reaches the destination stream as one gzip-framed `DATA_MESSAGE` envelope naming that group.
//!
//! The first test's rows differ along what the rule generalises over: the class the create
//! names (none at all, and each value of the model's `LogGroupClass`), whether that class takes
//! a customer write at all, and how many events the batch ingested into it carries. The second
//! test is the same rule over ONE destination both groups name, which is the shape of the flow
//! this suite was derived from: there the absence of a delivery is observed behind a BARRIER —
//! the served group's own envelope, ingested after the refused group's batch — so it cannot
//! pass by reading the stream too early.
//!
//! What is NEW here is the DELIVERY dimension: that only a Standard class group's events reach
//! the destination, and that a refused put leaves no record of any kind on the stream it named.
//! The configure-and-read half of the same rule — which operations a class refuses — is
//! [`crate::log_group_class_features`]'s, and the class list and the refusal's code and sentence
//! are read from there rather than restated, so the two suites cannot drift apart.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::delivery_identity_authorization::statement;
use crate::delivery_role_trust_spellings::trust;
use crate::harness::{base_ms, error_code};
use crate::log_group_class_features::{
    CLASS_REFUSAL_CODE, CLASS_REFUSAL_MESSAGE, FULL_FEATURE_CLASS, LOG_GROUP_CLASSES,
    VENDED_DELIVERY_CLASS,
};
use crate::subscription_fan_out::{
    stream_arn, Emulator, CONTROL_MESSAGE, DATA_MESSAGE, LOGS_TARGET_PREFIX,
};
use crate::vended_delivery_class_writes::{
    REFUSAL_CODE as VENDED_ONLY_CODE, REFUSAL_MESSAGE as VENDED_ONLY_MESSAGE,
};

/// The action a delivery role has to allow for a write to a data stream. Source:
/// `PutSubscriptionFilter$roleArn` — "grants CloudWatch Logs permissions to deliver ingested log
/// events to the destination stream" — and `PutDestination$roleArn`, which names the call:
/// "the Amazon Kinesis PutRecord operation on the destination stream".
const DELIVERY_ACTION: &str = "kinesis:PutRecord";

/// The principal a delivery role trusts, as a client writing one for this service spells it.
const SERVICE_PRINCIPAL: &str = "logs.amazonaws.com";

/// How long a wait for the records a delivery owes is given, and how often it looks again. The
/// deadline is generous: it is not a limit any case here tests, only room for a loaded host.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The log stream every batch here is ingested into.
const LOG_STREAM: &str = "ingestion";

/// The filter name every put here configures.
const FILTER: &str = "class-filter";

/// The ARN of the delivery role `role` of this account. An IAM ARN carries no Region.
fn role_arn(role: &str) -> String {
    format!("arn:aws:iam::{}:role/{role}", engine::emulator_account_id())
}

/// Create the delivery role `role` as the recorded flow creates one: IAM holds it with a trust
/// document naming this service ([`trust`]) and an inline policy allowing the stream write a
/// delivery is made under on `stream` ([`statement`]) — both written with this target's own
/// spellings of those documents.
async fn delivery_role(aws: &Emulator, case: &str, role: &str, stream: &str) {
    aws.iam(
        case,
        "CreateRole",
        &[
            ("RoleName", role.to_string()),
            (
                "AssumeRolePolicyDocument",
                trust(
                    "Allow",
                    "sts:AssumeRole",
                    &format!("\"{SERVICE_PRINCIPAL}\""),
                    "",
                ),
            ),
        ],
    )
    .await;
    aws.iam(
        case,
        "PutRolePolicy",
        &[
            ("RoleName", role.to_string()),
            ("PolicyName", "delivery".to_string()),
            (
                "PolicyDocument",
                statement("Allow", DELIVERY_ACTION, &stream_arn(stream)),
            ),
        ],
    )
    .await;
}

/// The put that configures `filter` on `group` against the Kinesis stream `stream`, under the
/// delivery role `role`.
fn put(group: &str, stream: &str, role: &str) -> Value {
    json!({
        "logGroupName": group,
        "filterName": FILTER,
        "filterPattern": "",
        "destinationArn": stream_arn(stream),
        "roleArn": role_arn(role),
    })
}

/// One `PutLogEvents` batch of `messages`, stamped from `base` — in-window instants, since the
/// ingestion window is not what this suite is about.
fn batch(group: &str, messages: &[&str], base: i64) -> Value {
    json!({
        "logGroupName": group,
        "logStreamName": LOG_STREAM,
        "logEvents": messages
            .iter()
            .enumerate()
            .map(|(offset, message)| json!({
                "timestamp": base + i64::try_from(offset).expect("a small offset fits"),
                "message": message,
            }))
            .collect::<Vec<Value>>(),
    })
}

/// Wait until the stream holds `expected` `DATA_MESSAGE` envelopes, answering what it holds —
/// a consumer polls for the records a producer owes it, and what is under test is that they
/// arrive, never how fast the host gets them there. The deadline is generous, and failing it is
/// reported as what it is: the delivery never arrived.
async fn await_delivered(
    aws: &Emulator,
    case: &str,
    stream: &str,
    expected: usize,
) -> Vec<(String, Value)> {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let delivered = aws.delivered(case, stream).await;
        if delivered.len() >= expected {
            return delivered;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected {expected} delivered envelope(s) on {stream} before the \
             {DELIVERY_DEADLINE:?} deadline, last read {delivered:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The `message` of every event an envelope carries.
fn carried(case: &str, envelope: &Value) -> Vec<String> {
    envelope["logEvents"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|event| {
            event["message"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case}: every delivered event carries a message, got {event}")
                })
                .to_string()
        })
        .collect()
}

/// One row: the class the create names, and the batch ingested into the group it creates.
struct Row {
    /// What the row varies, named in every assertion it makes.
    case: &'static str,
    /// The `logGroupClass` the create names, or `None` for a create that names none.
    class: Option<&'static str>,
    /// The messages the batch ingested into the group carries.
    messages: &'static [&'static str],
}

impl Row {
    /// The class the group the row creates then HOLDS: the one the create named, and the
    /// documented default where it named none (`CreateLogGroup$logGroupClass`: "if you omit this
    /// parameter, the default of `STANDARD` is used"). Derived from the row's own request, so
    /// every expectation below is the rule's and none is read back off the service.
    fn held(&self) -> &'static str {
        self.class.unwrap_or(FULL_FEATURE_CLASS)
    }
}

/// The table: the default class and every value of the enum, over batches of different sizes.
fn rows() -> Vec<Row> {
    let mut rows = vec![Row {
        case: "a create naming no class at all",
        class: None,
        messages: &["default-class marker"],
    }];
    for class in LOG_GROUP_CLASSES {
        rows.push(Row {
            case: class,
            class: Some(class),
            // Two events for the Standard class, so what a served filter forwards is a batch
            // rather than a single event; one for the classes whose put is refused.
            messages: if class == FULL_FEATURE_CLASS {
                &["standard marker one", "standard marker two"]
            } else {
                &["marker nothing may deliver"]
            },
        });
    }
    rows
}

/// RULE: a subscription filter is configured only on a log group of the class that supports
/// every feature, and only such a group's ingested events reach the destination stream — a put
/// on any other class is refused with the class's fixed sentence, stores nothing, and leaves the
/// stream it named with no record of any kind on it.
#[tokio::test]
async fn only_a_standard_class_group_subscribes_and_delivers() {
    let aws = Emulator::with_iam();

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let stream = format!("class-sink-{index}");
        let role = format!("CWLtoKinesis-{index}");
        let group = format!("/aws/emulator/class-{index}");
        let held = row.held();
        let supported = held == FULL_FEATURE_CLASS;

        aws.usable_stream(case, &stream).await;
        delivery_role(&aws, case, &role, &stream).await;

        let mut create = json!({"logGroupName": group});
        if let Some(class) = row.class {
            create["logGroupClass"] = json!(class);
        }
        aws.logs(case, "CreateLogGroup", &create).await;
        // The group holds the class the row names — the default where the create named none —
        // so what the expectations below are keyed on is the request, not the answer.
        let described = aws
            .logs(
                case,
                "DescribeLogGroups",
                &json!({"logGroupIdentifiers": [group]}),
            )
            .await;
        assert_eq!(
            described["logGroups"][0]["logGroupClass"].as_str(),
            Some(held),
            "case {case}: the created group holds the class the create named, got {described}"
        );

        let (status, answered) = aws
            .call(
                "logs",
                LOGS_TARGET_PREFIX,
                "PutSubscriptionFilter",
                &put(&group, &stream, &role),
            )
            .await;
        if supported {
            assert_eq!(
                status, 200,
                "case {case}: a put on the {held} class is served, got {status} {answered}"
            );
            let reported = aws
                .logs(
                    case,
                    "DescribeSubscriptionFilters",
                    &json!({"logGroupName": group}),
                )
                .await;
            assert_eq!(
                reported["subscriptionFilters"][0]["filterName"].as_str(),
                Some(FILTER),
                "case {case}: the stored filter reads back, got {reported}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case}: a put on the {held} class is refused, got {status} {answered}"
            );
            assert_eq!(
                (
                    error_code(&answered).as_str(),
                    answered["message"].as_str()
                ),
                (CLASS_REFUSAL_CODE, Some(CLASS_REFUSAL_MESSAGE)),
                "case {case}: expected {CLASS_REFUSAL_CODE} {CLASS_REFUSAL_MESSAGE:?}, got \
                 {answered}"
            );
        }

        // The class reserved for vended delivery takes no customer write at all, so its row has
        // no batch to ingest: that refusal is asserted here rather than assumed, and the
        // sentence it carries is the rule `crate::vended_delivery_class_writes` owns.
        let create_stream = json!({"logGroupName": group, "logStreamName": LOG_STREAM});
        let ingested: Vec<i64> = if held == VENDED_DELIVERY_CLASS {
            let (status, answered) = aws
                .call("logs", LOGS_TARGET_PREFIX, "CreateLogStream", &create_stream)
                .await;
            assert_eq!(
                status, 400,
                "case {case}: the {held} class takes no customer write, got {status} {answered}"
            );
            assert_eq!(
                (
                    error_code(&answered).as_str(),
                    answered["message"].as_str()
                ),
                (VENDED_ONLY_CODE, Some(VENDED_ONLY_MESSAGE)),
                "case {case}: expected {VENDED_ONLY_CODE} {VENDED_ONLY_MESSAGE:?}, got {answered}"
            );
            Vec::new()
        } else {
            aws.logs(case, "CreateLogStream", &create_stream).await;
            let base = base_ms();
            aws.logs(case, "PutLogEvents", &batch(&group, row.messages, base))
                .await;
            (0..row.messages.len())
                .map(|offset| base + i64::try_from(offset).expect("a small offset fits"))
                .collect()
        };

        if !supported {
            // Nothing of the group reached the stream: the refused put wrote no health check,
            // and a group holding no filter owes no delivery. The ordering-proof form of this
            // absence — read behind a barrier the destination DID take — is the second test's.
            let records = aws.every_envelope(case, &stream).await;
            assert!(
                records.is_empty(),
                "case {case}: the {held} class group's stream holds no record at all, got \
                 {records:?}"
            );
            continue;
        }

        let delivered = await_delivered(&aws, case, &stream, 1).await;
        assert_eq!(
            delivered.len(),
            1,
            "case {case}: the served group's one envelope is delivered, got {delivered:?}"
        );
        let (key, envelope) = &delivered[0];
        assert_eq!(
            key, LOG_STREAM,
            "case {case}: an envelope grouped by log stream is keyed on it, got {key}"
        );
        assert_eq!(
            envelope["messageType"], json!(DATA_MESSAGE),
            "case {case}: an envelope of ingested events is a {DATA_MESSAGE}, got {envelope}"
        );
        assert_eq!(
            envelope["owner"],
            json!(engine::emulator_account_id()),
            "case {case}: the envelope names the owning account, got {envelope}"
        );
        assert_eq!(
            envelope["logGroup"].as_str(),
            Some(group.as_str()),
            "case {case}: the envelope names the log group the events were ingested into, got \
             {envelope}"
        );
        assert_eq!(
            envelope["logStream"].as_str(),
            Some(LOG_STREAM),
            "case {case}: the envelope names the log stream, got {envelope}"
        );
        assert_eq!(
            envelope["subscriptionFilters"],
            json!([FILTER]),
            "case {case}: the envelope names the filter that selected the events, got {envelope}"
        );
        assert_eq!(
            carried(case, envelope),
            row.messages
                .iter()
                .map(|message| (*message).to_string())
                .collect::<Vec<_>>(),
            "case {case}: expected every ingested message delivered as written, got {envelope}"
        );
        let stamps: Vec<i64> = envelope["logEvents"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|event| {
                event["timestamp"].as_i64().unwrap_or_else(|| {
                    panic!("case {case}: every delivered event carries a timestamp, got {event}")
                })
            })
            .collect();
        assert_eq!(
            stamps, ingested,
            "case {case}: a delivered event keeps the timestamp it was ingested with, got \
             {stamps:?}"
        );
    }
}

/// RULE, over ONE destination both groups name: the refused put leaves nothing behind, so the
/// stream carries the health check the SERVED put wrote and the served group's envelopes only —
/// never an envelope of the group whose class the feature is unavailable on, and never what was
/// ingested into it.
///
/// This is the shape of the flow this suite was derived from: one Kinesis stream, one delivery
/// role and the two log groups side by side. The refused group's batch is ingested FIRST and the
/// served group's after it, so the served envelope is a BARRIER — once it is on the stream, a
/// delivery the refused group owed would already have been made, and its absence is a fact
/// rather than a read taken too early.
#[tokio::test]
async fn a_refused_put_delivers_nothing_to_the_destination_it_named() {
    let case = "one stream named by a Standard group's filter and by a refused one's put";
    let aws = Emulator::with_iam();
    let stream = "shared-sink";
    let role = "CWLtoKinesis-shared";
    let served_group = "/aws/emulator/shared-standard";
    let refused_group = "/aws/emulator/shared-infrequent";

    aws.usable_stream(case, stream).await;
    delivery_role(&aws, case, role, stream).await;

    for (group, class) in [
        (served_group, None),
        (refused_group, Some("INFREQUENT_ACCESS")),
    ] {
        let mut create = json!({"logGroupName": group});
        if let Some(class) = class {
            create["logGroupClass"] = json!(class);
        }
        aws.logs(case, "CreateLogGroup", &create).await;
        aws.logs(
            case,
            "CreateLogStream",
            &json!({"logGroupName": group, "logStreamName": LOG_STREAM}),
        )
        .await;
    }

    aws.logs(
        case,
        "PutSubscriptionFilter",
        &put(served_group, stream, role),
    )
    .await;
    let (status, answered) = aws
        .call(
            "logs",
            LOGS_TARGET_PREFIX,
            "PutSubscriptionFilter",
            &put(refused_group, stream, role),
        )
        .await;
    assert_eq!(
        status, 400,
        "case {case}: the put on the group of the unsupporting class is refused, got {status} \
         {answered}"
    );
    assert_eq!(
        (
            error_code(&answered).as_str(),
            answered["message"].as_str()
        ),
        (CLASS_REFUSAL_CODE, Some(CLASS_REFUSAL_MESSAGE)),
        "case {case}: expected {CLASS_REFUSAL_CODE} {CLASS_REFUSAL_MESSAGE:?}, got {answered}"
    );

    let base = base_ms();
    let refused_message = "shared infrequent marker";
    let served_messages = ["shared standard one", "shared standard two"];
    aws.logs(
        case,
        "PutLogEvents",
        &batch(refused_group, &[refused_message], base),
    )
    .await;
    aws.logs(
        case,
        "PutLogEvents",
        &batch(served_group, &served_messages, base),
    )
    .await;

    // The barrier: the envelope the stream DID take, ingested after the refused group's batch.
    let delivered = await_delivered(&aws, case, stream, 1).await;
    assert_eq!(
        delivered.len(),
        1,
        "case {case}: exactly the served group's one envelope is delivered, got {delivered:?}"
    );
    assert_eq!(
        delivered[0].1["logGroup"].as_str(),
        Some(served_group),
        "case {case}: the one envelope names the served group, got {:?}",
        delivered[0].1
    );
    assert_eq!(
        carried(case, &delivered[0].1),
        served_messages
            .iter()
            .map(|message| (*message).to_string())
            .collect::<Vec<_>>(),
        "case {case}: the envelope carries the served group's messages as written, got {:?}",
        delivered[0].1
    );

    // So nothing of the refused group ever reached the stream: no record names it, none carries
    // what was ingested into it, and the only record beside the delivery is the health check the
    // SERVED put wrote — the refused put wrote none.
    let every = aws.every_envelope(case, stream).await;
    for (_key, envelope) in &every {
        assert_ne!(
            envelope["logGroup"].as_str(),
            Some(refused_group),
            "case {case}: no record names the group whose put was refused, got {envelope}"
        );
        assert!(
            !envelope.to_string().contains(refused_message),
            "case {case}: no record carries what was ingested into the refused group, got \
             {envelope}"
        );
    }
    let control: Vec<&(String, Value)> = every
        .iter()
        .filter(|(_key, envelope)| envelope["messageType"] == json!(CONTROL_MESSAGE))
        .collect();
    assert_eq!(
        control.len(),
        1,
        "case {case}: only the served put's own health check is written to the destination, got \
         {control:?}"
    );
    assert_eq!(
        every.len(),
        2,
        "case {case}: the stream holds that health check and the one delivery, got {every:?}"
    );
}
