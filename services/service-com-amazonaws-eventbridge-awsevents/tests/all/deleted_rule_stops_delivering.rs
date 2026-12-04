// SPDX-License-Identifier: CC0-1.0

//! A rule a successful `DeleteRule` removed matches nothing further, while a SIBLING rule on
//! the same `EventPattern` keeps delivering — asserted end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the real
//! `MultiServiceRouter` with Amazon SQS on the same engine, so each observation is made where
//! a client makes one: on the target queue.
//!
//! The RULE pinned here: a rule removed by a successful delete is gone from the matching set
//! of its bus, so an event published afterwards reaches the targets of the rules that are
//! still there and no target of the deleted one — and deleting one rule never changes what a
//! rule that was not deleted matches or delivers.
//!
//! The rows differ along what the rule generalises over: how many rules share the pattern,
//! WHICH of them is deleted (the first written, a middle one, the last), and how many targets
//! the deleted rule carried before its targets were removed. A second test reads the same rule
//! across BUSES: a delete is scoped to the bus the request names.
//!
//! The harness (the router with EventBridge, Amazon SQS, Step Functions, IAM and CloudWatch on
//! one engine) is `tests/all/target_dispatch.rs`'s.

use serde_json::{json, Value};

use crate::target_dispatch::{
    drain, emulator, events, given_queue, given_rule, publish, Emulator, DETAIL_TYPE, SOURCE,
};

/// One row of the table: how many rules share the pattern, which of them is deleted, and how
/// many queue targets that rule carried.
struct Row {
    case: &'static str,
    /// How many rules on one bus carry the same `EventPattern`.
    siblings: usize,
    /// The 0-based position of the rule this row deletes.
    deleted: usize,
    /// How many queue targets the deleted rule carried before the delete.
    targets_of_the_deleted: usize,
}

/// The target id of the `n`th target of a rule.
fn target_id(index: usize) -> String {
    format!("q{index}")
}

/// Remove `ids` from `rule`, which must be accepted with no failed entry: a rule still
/// carrying targets cannot be deleted ("Before you can delete the rule, you must remove all
/// targets, using RemoveTargets").
async fn remove_targets(emulator: &Emulator, case: &str, rule: &str, ids: &[String]) {
    let (status, body) = events(
        emulator,
        "RemoveTargets",
        &json!({ "Rule": rule, "Ids": ids }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: RemoveTargets on {rule} answered {status}, body {body}"
    );
    assert_eq!(
        body["FailedEntryCount"],
        json!(0),
        "case {case:?}: RemoveTargets on {rule} reported a failed entry: {body}"
    );
}

/// Delete `rule`, which must succeed, and then be reported missing by `DescribeRule`.
async fn delete_rule(emulator: &Emulator, case: &str, rule: &str) {
    let (status, body) = events(emulator, "DeleteRule", &json!({ "Name": rule })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteRule on {rule} answered {status}, body {body}"
    );
    let (status, described) = events(emulator, "DescribeRule", &json!({ "Name": rule })).await;
    assert_eq!(
        status, 400,
        "case {case:?}: a deleted rule must not describe, got {status} with {described}"
    );
}

/// The `Id`s a rule currently carries, as `ListTargetsByRule` reports them.
async fn target_ids(emulator: &Emulator, case: &str, rule: &str) -> Vec<String> {
    let (status, body) = events(emulator, "ListTargetsByRule", &json!({ "Rule": rule })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTargetsByRule on {rule} answered {status}, body {body}"
    );
    body["Targets"]
        .as_array()
        .map(|targets| {
            targets
                .iter()
                .map(|target| target["Id"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// A rule a successful delete removed delivers nothing further; every sibling on the same
/// pattern keeps delivering.
#[tokio::test]
async fn a_deleted_rule_stops_delivering_while_its_siblings_keep_delivering() {
    let rows = [
        Row {
            case: "two rules on one pattern, the first deleted",
            siblings: 2,
            deleted: 0,
            targets_of_the_deleted: 1,
        },
        Row {
            case: "two rules on one pattern, the second deleted",
            siblings: 2,
            deleted: 1,
            targets_of_the_deleted: 1,
        },
        Row {
            case: "three rules on one pattern, the middle one deleted",
            siblings: 3,
            deleted: 1,
            targets_of_the_deleted: 1,
        },
        Row {
            case: "three rules on one pattern, the last deleted, carrying two targets",
            siblings: 3,
            deleted: 2,
            targets_of_the_deleted: 2,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let emulator = emulator();
        let case = row.case;

        // One rule per sibling, each with its OWN queue target — or several of them, for the
        // row whose deleted rule carried more than one.
        let mut queues: Vec<Vec<(String, String)>> = Vec::new();
        for sibling in 0..row.siblings {
            let count = if sibling == row.deleted {
                row.targets_of_the_deleted
            } else {
                1
            };
            let mut of_this_rule: Vec<(String, String)> = Vec::new();
            let mut targets: Vec<Value> = Vec::new();
            for target in 0..count {
                let (url, arn) = given_queue(
                    &emulator,
                    &format!("deleted-rule-{index}-{sibling}-{target}"),
                )
                .await;
                targets.push(json!({ "Id": target_id(target), "Arn": arn }));
                of_this_rule.push((url, arn));
            }
            given_rule(
                &emulator,
                &format!("deleted-rule-{index}-{sibling}"),
                json!(targets),
            )
            .await;
            queues.push(of_this_rule);
        }

        // Before the delete every rule delivers: that is what makes the comparison after it
        // about the delete and not about a rule that never matched.
        publish(&emulator).await;
        for (sibling, of_this_rule) in queues.iter().enumerate() {
            for (url, arn) in of_this_rule {
                let received = drain(&emulator, url).await;
                assert_eq!(
                    received.len(),
                    1,
                    "case {case:?}: rule {sibling}'s target {arn} must receive the first event, \
                     got {received:?}"
                );
            }
        }

        let deleted_rule = format!("deleted-rule-{index}-{}", row.deleted);
        let ids: Vec<String> = (0..row.targets_of_the_deleted).map(target_id).collect();
        remove_targets(&emulator, case, &deleted_rule, &ids).await;
        assert!(
            target_ids(&emulator, case, &deleted_rule).await.is_empty(),
            "case {case:?}: {deleted_rule} must carry no target once they are removed"
        );
        delete_rule(&emulator, case, &deleted_rule).await;

        // The event published AFTER the delete: the deleted rule's queues receive none of it,
        // every sibling's receives it.
        publish(&emulator).await;
        for (sibling, of_this_rule) in queues.iter().enumerate() {
            let expected = usize::from(sibling != row.deleted);
            for (url, arn) in of_this_rule {
                let received = drain(&emulator, url).await;
                assert_eq!(
                    received.len(),
                    expected,
                    "case {case:?}: rule {sibling}'s target {arn} must receive {expected} \
                     message(s) after rule {} was deleted, got {received:?}",
                    row.deleted
                );
            }
        }
    }
}

/// The same rule on a CUSTOM event bus, and across TWO buses: the delete is scoped to the bus
/// the request names, so a same-named rule on another bus keeps matching and delivering.
#[tokio::test]
async fn a_delete_removes_the_rule_of_the_bus_it_names_and_no_other() {
    let case = "one rule name on two buses, deleted on one of them";
    let emulator = emulator();
    let buses = ["deleted-rule-bus-a", "deleted-rule-bus-b"];
    let rule = "shared-rule-name";
    let pattern = json!({ "source": [SOURCE], "detail-type": [DETAIL_TYPE] }).to_string();

    let mut queues: Vec<(String, String)> = Vec::new();
    for (index, bus) in buses.iter().enumerate() {
        let (status, body) = events(&emulator, "CreateEventBus", &json!({ "Name": bus })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateEventBus {bus} answered {status}, body {body}"
        );
        let (url, arn) = given_queue(&emulator, &format!("deleted-rule-bus-{index}")).await;
        let (status, body) = events(
            &emulator,
            "PutRule",
            &json!({ "Name": rule, "EventBusName": bus, "EventPattern": pattern }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutRule on {bus} answered {status}, body {body}"
        );
        let (status, body) = events(
            &emulator,
            "PutTargets",
            &json!({
                "Rule": rule,
                "EventBusName": bus,
                "Targets": [{ "Id": target_id(0), "Arn": arn }],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutTargets on {bus} answered {status}, body {body}"
        );
        queues.push((url, arn));
    }

    // Both buses deliver before the delete.
    for bus in &buses {
        publish_onto(&emulator, case, bus).await;
    }
    for (index, (url, arn)) in queues.iter().enumerate() {
        let received = drain(&emulator, url).await;
        assert_eq!(
            received.len(),
            1,
            "case {case:?}: {arn} must receive the event published onto bus {index}, got \
             {received:?}"
        );
    }

    // The rule of the FIRST bus is removed; the second bus's rule of the same name is not.
    let (status, body) = events(
        &emulator,
        "RemoveTargets",
        &json!({ "Rule": rule, "EventBusName": buses[0], "Ids": [target_id(0)] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: RemoveTargets answered {status}, body {body}"
    );
    let (status, body) = events(
        &emulator,
        "DeleteRule",
        &json!({ "Name": rule, "EventBusName": buses[0] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteRule answered {status}, body {body}"
    );
    let (status, described) = events(
        &emulator,
        "DescribeRule",
        &json!({ "Name": rule, "EventBusName": buses[1] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the other bus's rule of the same name survives, got {status} with \
         {described}"
    );

    for bus in &buses {
        publish_onto(&emulator, case, bus).await;
    }
    for (index, (url, arn)) in queues.iter().enumerate() {
        let expected = usize::from(index != 0);
        let received = drain(&emulator, url).await;
        assert_eq!(
            received.len(),
            expected,
            "case {case:?}: {arn} must receive {expected} message(s) after the delete on bus \
             {}, got {received:?}",
            buses[0]
        );
    }
}

/// Publish the one matching event onto `bus`, asserting it was accepted.
async fn publish_onto(emulator: &Emulator, case: &str, bus: &str) {
    let (status, body) = events(
        emulator,
        "PutEvents",
        &json!({
            "Entries": [{
                "EventBusName": bus,
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Detail": r#"{"orderId":"A-1"}"#,
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutEvents onto {bus} answered {status}, body {body}"
    );
    assert_eq!(
        body["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutEvents onto {bus} reported a failed entry: {body}"
    );
}
