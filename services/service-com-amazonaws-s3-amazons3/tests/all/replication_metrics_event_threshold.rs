// SPDX-License-Identifier: CC0-1.0

//! What `PutBucketReplication` answers a destination whose replication METRICS do not carry
//! the event threshold its S3 Replication Time Control is measured against.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle suite owns), so what is pinned is the wire behaviour: the status, the
//! `<Error>` document a refused configuration answers with, and the configuration the bucket
//! carries afterwards.
//!
//! The rules under test, with their sources:
//!
//! * S3 RTC is "a container specifying S3 Replication Time Control (S3 RTC) … Must be
//!   specified together with a `Metrics` block" (`Destination$ReplicationTime`), and those
//!   metrics report against "the time threshold for emitting the
//!   `s3:Replication:OperationMissedThreshold` event" (`Metrics$EventThreshold`) — so a
//!   destination whose control is ENABLED beside a `Metrics` block that names no
//!   `EventThreshold` is refused `InvalidArgument` (HTTP 400) with the sentence
//!   [`EVENT_THRESHOLD_REQUIRED_MESSAGE`], naming the container at fault in
//!   `<ArgumentName>`. The requirement is read BEFORE the agreement between the two
//!   containers' statuses, so a destination that breaks both is told about the element it
//!   owes rather than about a status it would still have to add that element to.
//! * A destination that names the threshold, and one whose control is not enabled, are
//!   applied — and a refused configuration leaves the bucket's current one exactly as it was.
//!
//! The rows differ along the `Metrics` status (enabled, disabled, and a value the published
//! enum does not carry), whether the block names an `EventThreshold`, and whether the control
//! itself is enabled.

use service_com_amazonaws_s3_amazons3::state::{
    EVENT_THRESHOLD_REQUIRED_MESSAGE, INVALID_ARGUMENT_CODE, REPLICATION_METRICS_ELEMENT,
    REPLICATION_TIME_MINUTES,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, Answer};
use super::bucket_replication::{destination_bucket, versioned_bucket};

/// The XML namespace a client's writer puts on an S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The ARN of the IAM role S3 assumes when it replicates objects.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/s3-replication-role";

/// The destination bucket, as `Destination$Bucket` takes it: an S3 bucket ARN.
const DESTINATION_ARN: &str = "arn:aws:s3:::metrics-threshold-destination";

/// A configuration whose single rule's destination carries the `ReplicationTime` and `Metrics`
/// containers spelled out — the two members no round-tripped rule of the sibling suite names.
fn configuration(replication_time: &str, metrics: &str) -> String {
    format!(
        "<ReplicationConfiguration xmlns=\"{XMLNS}\">\
         <Role>{ROLE_ARN}</Role>\
         <Rule>\
         <ID>rtc</ID>\
         <Status>Enabled</Status>\
         <Priority>1</Priority>\
         <Filter><Prefix>reports/</Prefix></Filter>\
         <DeleteMarkerReplication><Status>Disabled</Status></DeleteMarkerReplication>\
         <Destination>\
         <Bucket>{DESTINATION_ARN}</Bucket>\
         {replication_time}\
         {metrics}\
         </Destination>\
         </Rule>\
         </ReplicationConfiguration>"
    )
}

/// A `ReplicationTime` container of `status`, stating the one time its value may carry.
fn replication_time(status: &str) -> String {
    format!(
        "<ReplicationTime><Status>{status}</Status>\
         <Time><Minutes>{REPLICATION_TIME_MINUTES}</Minutes></Time></ReplicationTime>"
    )
}

/// A `Metrics` container of `status`, with its `EventThreshold` when `threshold` is set.
fn metrics(status: &str, threshold: Option<i32>) -> String {
    let event_threshold = match threshold {
        None => String::new(),
        Some(minutes) => {
            format!("<EventThreshold><Minutes>{minutes}</Minutes></EventThreshold>")
        }
    };
    format!("<Metrics><Status>{status}</Status>{event_threshold}</Metrics>")
}

/// What a destination earns: the configuration applied, the refusal that says it owes the
/// event threshold, or the refusal of another rule of the same pair of containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Applied,
    OwesTheThreshold,
    RefusedByAnotherRule,
}

/// `PUT /<bucket>?replication` — `PutBucketReplication` with the payload spelled out.
async fn put_replication(router: &MultiServiceRouter, bucket: &str, payload: &str) -> Answer {
    send(
        router,
        "PUT",
        &format!("/{bucket}?replication"),
        &[],
        payload,
    )
    .await
}

/// `GET /<bucket>?replication` — `GetBucketReplication`.
async fn get_replication(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}?replication"), &[], "").await
}

#[tokio::test]
async fn a_control_measured_by_metrics_that_name_no_threshold_is_refused_naming_the_container() {
    let router = router();
    versioned_bucket(&router, destination_bucket(DESTINATION_ARN)).await;
    let bucket = "replication-metrics-threshold";
    versioned_bucket(&router, bucket).await;

    // (case, the ReplicationTime container, the Metrics container, what it earns)
    let rows: Vec<(&str, String, String, Verdict)> = vec![
        (
            "metrics enabled with no threshold, under an enabled control",
            replication_time("Enabled"),
            metrics("Enabled", None),
            Verdict::OwesTheThreshold,
        ),
        (
            // The two statuses disagree AND the block names no threshold: the element it owes
            // is what the refusal names, rather than a status the caller would have to add
            // that element to anyway.
            "metrics disabled with no threshold, under an enabled control",
            replication_time("Enabled"),
            metrics("Disabled", None),
            Verdict::OwesTheThreshold,
        ),
        (
            // The same disagreement with the threshold NAMED is a different rule, which the
            // threshold requirement does not swallow.
            "metrics disabled naming the threshold, under an enabled control",
            replication_time("Enabled"),
            metrics("Disabled", Some(REPLICATION_TIME_MINUTES)),
            Verdict::RefusedByAnotherRule,
        ),
        (
            "metrics naming the threshold, under an enabled control",
            replication_time("Enabled"),
            metrics("Enabled", Some(REPLICATION_TIME_MINUTES)),
            Verdict::Applied,
        ),
        (
            // A control that is not enabled is measured by nothing, so a block with no
            // threshold beside it asks for nothing S3 cannot carry out.
            "metrics with no threshold, under a disabled control",
            replication_time("Disabled"),
            metrics("Disabled", None),
            Verdict::Applied,
        ),
        (
            "metrics enabled with no threshold, under a disabled control",
            replication_time("Disabled"),
            metrics("Enabled", None),
            Verdict::Applied,
        ),
    ];

    for (case, time, block, verdict) in &rows {
        // A configuration already in force, so a refusal can be seen to change nothing.
        let stored = configuration(
            &replication_time("Enabled"),
            &metrics("Enabled", Some(REPLICATION_TIME_MINUTES)),
        );
        let setup = put_replication(&router, bucket, &stored).await;
        assert_eq!(
            setup.status, 200,
            "case {case:?}: the setup configuration must be applied, got {} with body {:?}",
            setup.status,
            String::from_utf8_lossy(&setup.body)
        );

        let answer = put_replication(&router, bucket, &configuration(time, block)).await;
        if *verdict == Verdict::Applied {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the configuration to be applied, got {} with body \
                 {:?}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
            continue;
        }
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            answer.error_code(),
            INVALID_ARGUMENT_CODE,
            "case {case:?}: expected {INVALID_ARGUMENT_CODE}, got {:?}",
            answer.error_code()
        );
        if *verdict == Verdict::RefusedByAnotherRule {
            assert_ne!(
                answer.error_message(),
                EVENT_THRESHOLD_REQUIRED_MESSAGE,
                "case {case:?}: a destination that names the threshold is not refused for \
                 owing one, got {:?}",
                answer.error_message()
            );
        } else {
            assert_eq!(
                answer.error_message(),
                EVENT_THRESHOLD_REQUIRED_MESSAGE,
                "case {case:?}: expected {EVENT_THRESHOLD_REQUIRED_MESSAGE:?}, got {:?}",
                answer.error_message()
            );
            assert_eq!(
                answer.element("ArgumentName").as_deref(),
                Some(REPLICATION_METRICS_ELEMENT),
                "case {case:?}: the refusal names the container at fault, got {:?}",
                answer.element("ArgumentName")
            );
        }

        // And the refusal changed nothing: the bucket still carries the configuration that
        // was in force.
        let reported = get_replication(&router, bucket).await;
        assert_eq!(
            reported.status, 200,
            "case {case:?}: the stored configuration must still be reported, got {}",
            reported.status
        );
        assert_eq!(
            reported.elements("Minutes"),
            vec![
                REPLICATION_TIME_MINUTES.to_string(),
                REPLICATION_TIME_MINUTES.to_string()
            ],
            "case {case:?}: the configuration in force is the one the setup applied, got {:?}",
            String::from_utf8_lossy(&reported.body)
        );
    }
}
