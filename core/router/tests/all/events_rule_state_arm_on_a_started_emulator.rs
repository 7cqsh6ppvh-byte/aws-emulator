// SPDX-License-Identifier: CC0-1.0

//! What ARMS a rule's dead-letter path: which WRITER left the rule's `State`, and which
//! SPELLING the dead-letter queue's own grant is written in — against the emulator a customer
//! STARTS, the built binary on its own TLS port with every call signed as an SDK signs it.
//!
//! The RULE pinned here: a rule is evaluated on its `State` and on nothing else about how that
//! state was written — `PutRule` writing `DISABLED` takes a rule out of evaluation exactly as
//! `DisableRule` does, and `PutRule` writing `ENABLED_WITH_ALL_CLOUDTRAIL_MANAGEMENT_EVENTS`
//! leaves it in (`RuleState` is `ENABLED | DISABLED |
//! ENABLED_WITH_ALL_CLOUDTRAIL_MANAGEMENT_EVENTS`, `smithy_query(query="shape",
//! shape="RuleState")`) — and the dead letter a refused hand-over is parked as is admitted by
//! whatever document is in force over the dead-letter queue, in any spelling that admits this
//! service for the invoking rule, one dead letter per refused hand-over however many entries
//! the publishing request carried.
//!
//! `crate::events_custom_bus_delivery_for_a_long_polling_consumer` is the suite for the arm
//! itself — a `DisableRule` window swallowing events, the dead letter an `EnableRule` parks, and
//! the `Entries` bound — read under every wait form a consumer names; this suite borrows its
//! harness and adds only the axes it does not vary: the state's WRITER, the grant's SPELLING
//! (`ArnLike` over every rule of the bus, which is the form a client scopes a shared
//! dead-letter queue by, beside the unconditioned one), and a whole BATCH published once the
//! rule is enabled.

use std::collections::BTreeSet;

use serde_json::json;

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::events_custom_bus_delivery_for_a_long_polling_consumer::{
    attribute, collected, document, entries, markers, publish, queue, scoped_document, served,
    watched, ERROR_CODE_ATTRIBUTE, ERROR_MESSAGE_ATTRIBUTE, MAX_ENTRIES, RULE_ARN_ATTRIBUTE,
    TARGET_ARN_ATTRIBUTE,
};

/// The consumer every row here reads its queues as: one that names no wait, because what this
/// suite varies is the configuration rather than the consumer (the sibling suite is the one that
/// varies the wait form).
const NO_WAIT: Option<u32> = None;

/// The condition operators a grant scopes `aws:SourceArn` by, as IAM spells them: one ARN, and
/// a set of them.
const ARN_LIKE: &str = "ArnLike";

/// How the dead-letter queue's own grant is written.
#[derive(Clone, Copy, Debug)]
enum Grant {
    /// `sqs:SendMessage` for the service principal on that queue, unconditionally.
    Unconditional,
    /// The same grant, scoped by `ArnLike` to every rule of the publishing bus
    /// (`…:rule/<bus>/*`) — one document admitting the deliveries of a whole bus.
    LikeEveryRuleOfTheBus,
}

/// One row: the `State` the row writes with `PutRule`, whether a rule in that state is
/// evaluated, how many events are published while it is in it, how the dead-letter grant is
/// written, and how many entries the request published after `EnableRule` carries.
struct Row {
    case: &'static str,
    written_state: &'static str,
    evaluated: bool,
    published_while_written: usize,
    grant: Grant,
    live_entries: usize,
}

/// Write the rule `rule` of `bus` in `state` through `PutRule` — create or update, which is what
/// `PutRule` is — and answer the ARN it reports.
fn put_rule(started: &Started, case: &str, bus: &str, rule: &str, source: &str, state: &str) -> String {
    let ruled = served(
        started,
        case,
        "PutRule",
        &json!({
            "Name": rule,
            "EventBusName": bus,
            "EventPattern": json!({ "source": [source] }).to_string(),
            "State": state,
        }),
    );
    ruled["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no RuleArn in {ruled}"))
        .to_string()
}

/// `DescribeRule`'s `State` for the rule `rule` of `bus`.
fn described_state(started: &Started, case: &str, bus: &str, rule: &str) -> String {
    let described = served(
        started,
        case,
        "DescribeRule",
        &json!({ "Name": rule, "EventBusName": bus }),
    );
    described["State"].as_str().unwrap_or_default().to_string()
}

/// Publish `count` entries onto `bus` in ONE request, which must be accepted entire: one
/// non-empty `EventId` per entry, each its own. Answers the markers those entries carry.
fn publish_batch(
    started: &Started,
    case: &str,
    bus: &str,
    source: &str,
    count: usize,
) -> Vec<String> {
    let submitted = entries(bus, source, count);
    let answered = served(started, case, "PutEvents", &json!({ "Entries": &submitted }));
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {case:?}: every entry of the batch must be accepted, got {answered}"
    );
    let reported: Vec<String> = answered["Entries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| entry["EventId"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        reported.len(),
        count,
        "case {case:?}: one result entry per submitted entry, got {answered}"
    );
    assert!(
        reported.iter().all(|id| !id.is_empty()),
        "case {case:?}: every accepted entry carries an EventId, got {reported:?}"
    );
    let distinct: BTreeSet<&String> = reported.iter().collect();
    assert_eq!(
        distinct.len(),
        reported.len(),
        "case {case:?}: every accepted entry's EventId is its own, got {reported:?}"
    );
    let mut markers: Vec<String> = submitted
        .iter()
        .filter_map(|entry| {
            let detail: serde_json::Value = serde_json::from_str(entry["Detail"].as_str()?).ok()?;
            Some(detail["marker"].as_str()?.to_string())
        })
        .collect();
    markers.sort();
    markers
}

/// RULE: the state a `PutRule` wrote decides evaluation exactly as `DisableRule`/`EnableRule`
/// do, and every spelling of the dead-letter queue's grant admits the dead letter of a refused
/// hand-over — one per refused hand-over, whatever the publishing request's entry count.
#[test]
fn the_state_writer_and_the_dead_letter_grant_spelling_arm_the_same_path() {
    let rows = [
        Row {
            case: "PutRule writing DISABLED, a dead-letter grant over every rule of the bus",
            written_state: "DISABLED",
            evaluated: false,
            published_while_written: 1,
            grant: Grant::LikeEveryRuleOfTheBus,
            live_entries: 1,
        },
        Row {
            case: "PutRule writing the CloudTrail-management state, which is not a disabled rule",
            written_state: "ENABLED_WITH_ALL_CLOUDTRAIL_MANAGEMENT_EVENTS",
            evaluated: true,
            published_while_written: 2,
            grant: Grant::Unconditional,
            live_entries: 1,
        },
        Row {
            case: "PutRule writing DISABLED, then a whole batch published once it is enabled",
            written_state: "DISABLED",
            evaluated: false,
            published_while_written: 2,
            grant: Grant::LikeEveryRuleOfTheBus,
            live_entries: MAX_ENTRIES,
        },
    ];

    let started = Started::start();

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let bus = format!("state-writer-bus-{index}");
        let rule = format!("state-writer-rule-{index}");
        let source = format!("com.example.state-writer.{index}");

        served(&started, case, "CreateEventBus", &json!({ "Name": &bus }));
        let rule_arn = put_rule(&started, case, &bus, &rule, &source, "ENABLED");

        // The target has granted this service nothing, so every hand-over to it is refused and
        // the dead-letter queue is where a delivered event is observable.
        let (target_url, target_arn) = queue(&started, case, &format!("state-writer-bare-{index}"), None);
        // The dead-letter queue, carrying the row's spelling of the grant. `ArnLike` is scoped
        // to the rules of this bus, which is `rule/<bus>/*` — the ARN of any rule on it with its
        // last segment replaced by the wildcard.
        let every_rule_of_the_bus = format!(
            "{}/*",
            rule_arn
                .rsplit_once('/')
                .map(|(stem, _)| stem)
                .unwrap_or(rule_arn.as_str())
        );
        let grant = |queue_arn: &str| match row.grant {
            Grant::Unconditional => document(queue_arn, None),
            Grant::LikeEveryRuleOfTheBus => {
                scoped_document(queue_arn, ARN_LIKE, &every_rule_of_the_bus)
            }
        };
        let (dead_letter_url, dead_letter_arn) =
            queue(&started, case, &format!("state-writer-dlq-{index}"), Some(&grant));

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

        // The window the row's own `PutRule` wrote, and the events published inside it.
        put_rule(&started, case, &bus, &rule, &source, row.written_state);
        let described = described_state(&started, case, &bus, &rule);
        assert_eq!(
            described, row.written_state,
            "case {case:?}: DescribeRule must report the state PutRule wrote, got {described:?}"
        );
        let written_markers: Vec<String> = (0..row.published_while_written)
            .map(|at| format!("written-{at}"))
            .collect();
        for marker in &written_markers {
            publish(&started, case, &bus, &source, marker);
        }

        if row.evaluated {
            // A state that is not `DISABLED` is evaluated, so each of those events is a
            // hand-over the target refused and a dead letter parked for it.
            let parked = collected(
                &started,
                case,
                &dead_letter_url,
                NO_WAIT,
                written_markers.len(),
            );
            assert_eq!(
                markers(&parked),
                written_markers,
                "case {case:?}: a rule in {:?} is evaluated, so every event published while it \
                 was in that state is dead-lettered, got {:?}",
                row.written_state,
                markers(&parked)
            );
        } else {
            // A disabled rule is evaluated by nothing, whichever writer disabled it.
            for (url, which) in [
                (&dead_letter_url, "dead-letter queue"),
                (&target_url, "target"),
            ] {
                let seen = watched(&started, case, url, NO_WAIT);
                assert!(
                    seen.is_empty(),
                    "case {case:?}: a rule PutRule wrote as DISABLED is evaluated by nothing, so \
                     its {which} stays empty, got {:?}",
                    markers(&seen)
                );
            }
        }

        // Enabled again: from the next request the rule is evaluated as before, and the whole
        // request is dead-lettered one hand-over at a time.
        served(
            &started,
            case,
            "EnableRule",
            &json!({ "Name": &rule, "EventBusName": &bus }),
        );
        let described = described_state(&started, case, &bus, &rule);
        assert_eq!(
            described, "ENABLED",
            "case {case:?}: DescribeRule must report ENABLED after EnableRule, got {described:?}"
        );
        let live_markers = publish_batch(&started, case, &bus, &source, row.live_entries);

        let parked = collected(
            &started,
            case,
            &dead_letter_url,
            NO_WAIT,
            live_markers.len(),
        );
        assert_eq!(
            markers(&parked),
            live_markers,
            "case {case:?}: expected one dead letter per entry of the accepted batch, got {:?}",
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

        // Nothing more reaches either queue: the events of a disabled window are gone rather
        // than deferred, and a refused hand-over enqueues nothing on the target.
        for (url, which) in [
            (&dead_letter_url, "dead-letter queue"),
            (&target_url, "target"),
        ] {
            let late = watched(&started, case, url, NO_WAIT);
            assert!(
                late.is_empty(),
                "case {case:?}: nothing more reaches the {which} after the batch published while \
                 the rule was enabled, got {:?}",
                markers(&late)
            );
        }
    }
}
