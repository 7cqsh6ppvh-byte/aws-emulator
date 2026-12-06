// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a log group of the class reserved for the logs AWS ITSELF
//! delivers takes, and for the retention such a group is created with.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a
//! response that is not computed from the shared store cannot pass.
//!
//! The rule under test: "use the `Delivery` log class only for delivering Lambda logs to store
//! in Amazon S3 or Amazon Data Firehose" (`CreateLogGroup$logGroupClass`), so a log group of
//! that class takes the records a vended-log delivery puts there and NO write a customer makes
//! — neither a log stream created in it nor a batch ingested into one — and the class keeps
//! what it takes in for a retention of its own, which every read of the group echoes.
//!
//! The tables span what the rule generalises over: which class the group is in (each value of
//! the model's `LogGroupClass`, and the default a create naming none gets), which write is
//! attempted (the stream create and the ingest), and which stream name it names (one the group
//! does not hold and one a create of another class holds).

use serde_json::{json, Value};

use crate::harness::{base_ms, batch, Logs};

/// The log group classes `CreateLogGroup` accepts. Source: the model's `LogGroupClass` enum
/// (`DELIVERY` | `ESSENTIALS` | `INFREQUENT_ACCESS` | `STANDARD`).
const LOG_GROUP_CLASSES: [&str; 4] = ["DELIVERY", "ESSENTIALS", "INFREQUENT_ACCESS", "STANDARD"];

/// The one class reserved for the logs AWS itself delivers, from the same enum.
const VENDED_DELIVERY_CLASS: &str = "DELIVERY";

/// The retention a group of that class is created with, in days. Stated here independently of
/// the crate under test.
const VENDED_DELIVERY_RETENTION_IN_DAYS: i64 = 2;

/// The error code a customer write into such a group is refused with: a parameter of the
/// request — the log group it names — is one this call cannot be made against.
///
/// `pub(crate)` with the sentence below: the suite about what a filter's destination receives
/// per log group class (`crate::subscription_filter_log_class_delivery`) asserts the same
/// refusal where its vended-delivery row has no batch to ingest, so this target states it once.
pub(crate) const REFUSAL_CODE: &str = "InvalidParameterException";

/// The whole sentence that refusal carries: fixed text for the class, carrying nothing of the
/// request. Stated here independently of the crate under test.
pub(crate) const REFUSAL_MESSAGE: &str = "This operation is only supported for AWS Services";

/// Create the log group `group` in `class` (the default where none is given).
async fn create_group(logs: &Logs, group: &str, class: Option<&str>) {
    let mut create = json!({"logGroupName": group});
    if let Some(class) = class {
        create["logGroupClass"] = json!(class);
    }
    logs.ok("CreateLogGroup", &create).await;
}

/// The log streams `DescribeLogStreams` reports for `group`, by name.
async fn stream_names(logs: &Logs, group: &str) -> Vec<String> {
    let page = logs
        .ok("DescribeLogStreams", &json!({"logGroupName": group}))
        .await;
    page.get("logStreams")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("DescribeLogStreams reports logStreams, got {page}"))
        .iter()
        .map(|stream| {
            stream
                .get("logStreamName")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("a listed stream carries its name, got {stream}"))
                .to_string()
        })
        .collect()
}

/// RULE: a log group of the class reserved for vended delivery takes no customer write — the
/// stream create and the ingest are both refused, with the service's fixed sentence for a call
/// only AWS's own services make — while a group of any other class takes both.
#[tokio::test]
async fn a_vended_delivery_group_takes_no_customer_write() {
    // The default (a create naming no class) beside every value of the enum.
    let classes: Vec<Option<&str>> = std::iter::once(None)
        .chain(LOG_GROUP_CLASSES.iter().map(|class| Some(*class)))
        .collect();
    // The stream names one case names: a plain one, one carrying the punctuation a stream name
    // admits, and one of the longest kind a client uses.
    let streams = ["app", "app/instance-1.log", "2026/01/01/[$LATEST]abcdef"];

    for class in classes {
        for stream in streams {
            let logs = Logs::new();
            let group = format!("/vended/{}", class.unwrap_or("default").to_lowercase());
            create_group(&logs, &group, class).await;
            let case = format!("{} class, stream {stream:?}", class.unwrap_or("default"));

            let create_stream = json!({"logGroupName": group, "logStreamName": stream});
            let put = json!({
                "logGroupName": group,
                "logStreamName": stream,
                "logEvents": batch(&[(base_ms(), "a customer's own event")]),
            });

            if class != Some(VENDED_DELIVERY_CLASS) {
                logs.ok("CreateLogStream", &create_stream).await;
                logs.ok("PutLogEvents", &put).await;
                assert_eq!(
                    stream_names(&logs, &group).await,
                    vec![stream.to_string()],
                    "case {case}: a class that takes a customer write holds the stream it created"
                );
                continue;
            }

            // Both writes are refused the same way, and the ingest is refused for the CLASS
            // rather than for the stream it names — which this group holds none of.
            for (operation, body) in [
                ("CreateLogStream", &create_stream),
                ("PutLogEvents", &put),
            ] {
                let (code, message) = logs.refusal(operation, body).await;
                assert_eq!(
                    code, REFUSAL_CODE,
                    "case {case} ({operation}): expected {REFUSAL_CODE}, got {code} ({message})"
                );
                assert_eq!(
                    message, REFUSAL_MESSAGE,
                    "case {case} ({operation}): expected {REFUSAL_MESSAGE:?}, got {message:?}"
                );
            }

            // And the refused writes left nothing behind: the group holds no stream at all,
            // so a client asserting that it holds no customer stream is answered that way.
            let listed = stream_names(&logs, &group).await;
            assert!(
                listed.is_empty(),
                "case {case}: a refused write creates no stream, got {listed:?}"
            );
        }
    }
}

/// RULE: a stream name another class holds is still refused on the vended-delivery class — the
/// refusal is about the group's class and not about which names are taken.
#[tokio::test]
async fn the_refusal_does_not_depend_on_the_stream_name_being_free() {
    let logs = Logs::new();
    let standard = "/vended/standard-holder";
    let delivery = "/vended/delivery-holder";
    let stream = "shared-name";
    create_group(&logs, standard, Some("STANDARD")).await;
    create_group(&logs, delivery, Some(VENDED_DELIVERY_CLASS)).await;
    logs.ok(
        "CreateLogStream",
        &json!({"logGroupName": standard, "logStreamName": stream}),
    )
    .await;

    // The same name again on the Standard group is the name collision; on the vended-delivery
    // group it is the class refusal, whether or not the name is free.
    let taken = logs
        .err(
            "CreateLogStream",
            &json!({"logGroupName": standard, "logStreamName": stream}),
        )
        .await;
    assert_eq!(
        taken, "ResourceAlreadyExistsException",
        "case the Standard group: a name it already holds is the collision, got {taken}"
    );
    let (code, message) = logs
        .refusal(
            "CreateLogStream",
            &json!({"logGroupName": delivery, "logStreamName": stream}),
        )
        .await;
    assert_eq!(
        code, REFUSAL_CODE,
        "case the vended-delivery group: expected {REFUSAL_CODE}, got {code} ({message})"
    );
    assert_eq!(
        message, REFUSAL_MESSAGE,
        "case the vended-delivery group: expected {REFUSAL_MESSAGE:?}, got {message:?}"
    );
}

/// RULE: the retention a log group is created with follows from its CLASS — the class reserved
/// for vended delivery is created with the retention it keeps what it takes in for, every
/// other class with none — and the group's projection echoes whatever retention it holds.
#[tokio::test]
async fn the_class_decides_the_retention_a_group_is_created_with() {
    let classes: Vec<Option<&str>> = std::iter::once(None)
        .chain(LOG_GROUP_CLASSES.iter().map(|class| Some(*class)))
        .collect();
    let logs = Logs::new();

    for class in classes {
        let group = format!("/retention/{}", class.unwrap_or("default").to_lowercase());
        create_group(&logs, &group, class).await;
        let case = format!("{} class", class.unwrap_or("default"));
        let expected = (class == Some(VENDED_DELIVERY_CLASS))
            .then_some(VENDED_DELIVERY_RETENTION_IN_DAYS);

        let reported = logs
            .describe_group(&group)
            .await
            .unwrap_or_else(|| panic!("case {case}: the group was just created"));
        assert_eq!(
            reported.get("retentionInDays").and_then(Value::as_i64),
            expected,
            "case {case}: expected the retention the class is created with ({expected:?}), got \
             {reported}"
        );

        // The same figure through a prefix listing of the whole account, so what is echoed is
        // the retention the group HOLDS rather than one lookup's projection.
        let page = logs
            .ok("DescribeLogGroups", &json!({"logGroupNamePrefix": "/retention/"}))
            .await;
        let listed = page
            .get("logGroups")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case}: DescribeLogGroups reports logGroups, got {page}"))
            .iter()
            .find(|group_value| {
                group_value.get("logGroupName").and_then(Value::as_str) == Some(group.as_str())
            })
            .cloned()
            .unwrap_or_else(|| panic!("case {case}: the created group is listed, got {page}"));
        assert_eq!(
            listed.get("retentionInDays").and_then(Value::as_i64),
            expected,
            "case {case}: the listing echoes the same retention, got {listed}"
        );
        assert_eq!(
            listed.get("logGroupClass").and_then(Value::as_str),
            Some(class.unwrap_or("STANDARD")),
            "case {case}: the listing reports the class the group was created in, got {listed}"
        );
    }
}

/// RULE: a retention a caller PUTS on a log group replaces the one its class was created with,
/// and the group echoes what it now holds — the class decides only what a create leaves there.
#[tokio::test]
async fn a_put_retention_replaces_the_one_the_class_was_created_with() {
    let logs = Logs::new();
    // Every retention here is one the documented catalogue admits (`Days`: 1, 3, 5, 7, 14,
    // 30, …, 3653), spanning its two ends and a value inside it.
    for (class, days) in [
        (VENDED_DELIVERY_CLASS, 1),
        (VENDED_DELIVERY_CLASS, 3653),
        ("STANDARD", 30),
    ] {
        let group = format!("/put-retention/{}-{days}", class.to_lowercase());
        create_group(&logs, &group, Some(class)).await;
        logs.ok(
            "PutRetentionPolicy",
            &json!({"logGroupName": group, "retentionInDays": days}),
        )
        .await;
        let reported = logs
            .describe_group(&group)
            .await
            .unwrap_or_else(|| panic!("case {class}/{days}: the group is there"));
        assert_eq!(
            reported.get("retentionInDays").and_then(Value::as_i64),
            Some(days),
            "case {class}/{days}: the put retention is the one echoed, got {reported}"
        );
    }
}
