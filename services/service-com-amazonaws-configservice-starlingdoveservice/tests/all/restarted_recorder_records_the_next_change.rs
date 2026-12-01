// SPDX-License-Identifier: CC0-1.0

//! What a recorder taken through `StopConfigurationRecorder` ->
//! `StartConfigurationRecorder` then reports, and what the next change to a resource of
//! the types it records is recorded as.
//!
//! Two rules are pinned here:
//!
//! 1. A read whose answer is the configuration items of a NAMED resource materialises what
//!    the recorder owes for THAT resource: the item of the state the resource is in is
//!    reported by the read that asks about it, so the first such read after a change
//!    reports it, whatever else the account holds and however many other resources of that
//!    type there are.
//! 2. `lastStatus` is "the status of the latest recording event processed by the recorder"
//!    (`ConfigurationRecorderStatus$lastStatus`), so turning recording on processes no
//!    event and moves nothing: a recorder that has already processed one goes on reporting
//!    `Success` across a stop and a restart, with the instant that status changed at
//!    unchanged and only `lastStartTime` moved, while a recorder that has processed none
//!    reports no status at all until it has.
//!
//! Every configuration item asserted on is one the recorder OBSERVED: the queues live in
//! Amazon SQS and are created, changed and read through that service's own API, and nothing
//! below calls `PutResourceConfig`. What the recorder records of its own accord is waited
//! on through `GetDiscoveredResourceCounts`, which reports the inventory and observes
//! nothing.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config_recorded_resource_compliance::{Emulator, ACCOUNT_ID};

/// The resource type Config records an Amazon SQS queue under, an entry of
/// `com.amazonaws.configservice#ResourceType`.
const QUEUE_RESOURCE_TYPE: &str = "AWS::SQS::Queue";

/// The error a configuration-item read answers for a resource Config holds no item for.
const NOT_DISCOVERED: &str = "ResourceNotDiscoveredException";

/// The recorder [`Emulator::recording`] writes and every row below drives.
const RECORDER_NAME: &str = "the-recorder";

/// The `lastStatus` of a recording event that has been processed
/// (`com.amazonaws.configservice#RecorderStatus`, whose values are `Pending`, `Success`,
/// `Failure` and `NotApplicable`).
const SUCCESS: &str = "Success";
/// See [`SUCCESS`]: the status of a recording event that has not been processed yet.
const PENDING: &str = "Pending";

/// How long a poll waits for the recording pass the clock owes. A pass falls due a fraction
/// of a second after the call that makes it due, so this is hundreds of passes' worth of
/// slack and not a span the behaviour depends on: the wait ends on the CONDITION, and the
/// budget is only there so a wedged emulator fails instead of hanging.
const CONVERGENCE_BUDGET: Duration = Duration::from_secs(180);

/// How long a poll waits between two reads.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The configuration items `GetResourceConfigHistory` reports for `queue_url`, newest
/// first, or `None` while Config holds no item for that resource — which is the refusal
/// that read answers for a resource it has not discovered.
async fn history(case: &str, emulator: &Emulator, queue_url: &str) -> Option<Vec<Value>> {
    let (status, body) = emulator
        .call(
            "config",
            "StarlingDoveService",
            "1.1",
            "GetResourceConfigHistory",
            &json!({ "resourceType": QUEUE_RESOURCE_TYPE, "resourceId": queue_url }),
        )
        .await;
    if status == 400 && body["__type"] == json!(NOT_DISCOVERED) {
        return None;
    }
    assert_eq!(
        status, 200,
        "case {case:?}: GetResourceConfigHistory must answer 200, got {status} with {body}"
    );
    Some(
        body["configurationItems"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
    )
}

/// The recorded `configuration` document of `item`, decoded from the JSON string the member
/// carries.
fn configuration(case: &str, item: &Value) -> Value {
    let encoded = item["configuration"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a recorded configuration, got {item}"));
    serde_json::from_str(encoded).unwrap_or_else(|error| {
        panic!("case {case:?}: a recorded configuration must be JSON, got {error} for {encoded}")
    })
}

/// Create a queue through Amazon SQS' own API and answer its url.
async fn create_queue(case: &str, emulator: &Emulator, name: &str, attributes: &Value) -> String {
    let mut request = json!({ "QueueName": name });
    if !attributes.is_null() {
        request["Attributes"] = attributes.clone();
    }
    let created = emulator.sqs("CreateQueue", &request).await;
    created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {created}"))
        .to_string()
}

/// Change one attribute of `queue_url` through Amazon SQS' own API.
async fn set_attribute(emulator: &Emulator, queue_url: &str, attribute: &str, value: &str) {
    emulator
        .sqs(
            "SetQueueAttributes",
            &json!({ "QueueUrl": queue_url, "Attributes": { attribute: value } }),
        )
        .await;
}

/// The status `DescribeConfigurationRecorderStatus` reports for [`RECORDER_NAME`].
async fn recorder_status(emulator: &Emulator) -> Value {
    let described = emulator
        .config(
            "DescribeConfigurationRecorderStatus",
            &json!({ "ConfigurationRecorderNames": [RECORDER_NAME] }),
        )
        .await;
    described["ConfigurationRecordersStatus"][0].clone()
}

/// Stop [`RECORDER_NAME`], and answer the status the stop left.
async fn stop_recording(case: &str, emulator: &Emulator) -> Value {
    emulator
        .config(
            "StopConfigurationRecorder",
            &json!({ "ConfigurationRecorderName": RECORDER_NAME }),
        )
        .await;
    let stopped = recorder_status(emulator).await;
    assert_eq!(
        stopped["recording"],
        json!(false),
        "case {case:?}: a stopped recorder is not recording, got {stopped}"
    );
    stopped
}

/// Start [`RECORDER_NAME`] again, and answer the status its FIRST describe reports.
async fn start_recording(emulator: &Emulator) -> Value {
    emulator
        .config(
            "StartConfigurationRecorder",
            &json!({ "ConfigurationRecorderName": RECORDER_NAME }),
        )
        .await;
    recorder_status(emulator).await
}

/// Wait until the recorder reports a recording event it PROCESSED, and answer that status.
async fn await_processed_event(case: &str, emulator: &Emulator) -> Value {
    let deadline = Instant::now() + CONVERGENCE_BUDGET;
    loop {
        let status = recorder_status(emulator).await;
        if status["lastStatus"] == json!(SUCCESS) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: a recorder whose pass has observed this account reaches \
             lastStatus {SUCCESS:?}, got {status}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The reported instant `member` carries, as the seconds since the epoch the protocol
/// renders it as.
fn instant(case: &str, status: &Value, member: &str) -> f64 {
    status[member]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected {member} on {status}"))
}

#[tokio::test]
async fn the_first_history_read_after_a_restart_reports_the_change_it_observed() {
    // The rows differ along how many OTHER queues the account holds when the read is made —
    // none, one, a dozen, and more than one page of Amazon SQS' own listing answers — and
    // along which attribute the change is in: what one resource's configuration item costs
    // is that resource's own reads, so the item is reported by the FIRST read that asks
    // about it however many other queues there are.
    //
    // The largest row holds one queue more than the page a listing that names no page size
    // answers with, so the listing the observation reads spans a page boundary too.
    let rows: [(&str, usize, &str, &str, &str); 4] = [
        ("no other queue", 0, "VisibilityTimeout", "141", "151"),
        ("one other queue", 1, "DelaySeconds", "3", "9"),
        (
            "a dozen other queues",
            12,
            "MessageRetentionPeriod",
            "400",
            "600",
        ),
        (
            "more queues than one listing page",
            101,
            "VisibilityTimeout",
            "41",
            "51",
        ),
    ];

    for (case, others, attribute, while_stopped, then_changed) in rows {
        let emulator = Emulator::new();
        emulator.recording().await;
        for index in 0..others {
            create_queue(case, &emulator, &format!("other-queue-{index:04}"), &Value::Null).await;
        }

        // The subject queue comes into existence while the recorder is STOPPED, so Config
        // never recorded the state that window left it in.
        stop_recording(case, &emulator).await;
        let queue_url = create_queue(
            case,
            &emulator,
            "restarted-subject",
            &json!({ attribute: while_stopped }),
        )
        .await;
        assert!(
            history(case, &emulator, &queue_url).await.is_none(),
            "case {case:?}: a resource that came into existence while the recorder was \
             stopped is undiscovered"
        );

        // Recording resumes, and the next change the recorder OBSERVES is the item the
        // resource owes: the FIRST read about that resource reports it.
        start_recording(&emulator).await;
        set_attribute(&emulator, &queue_url, attribute, then_changed).await;
        let items = history(case, &emulator, &queue_url)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the first read after the change reports the item the \
                     resource owes, got no item for {queue_url}"
                )
            });
        let newest = items.first().unwrap_or_else(|| {
            panic!("case {case:?}: expected a configuration item, got {items:?}")
        });
        assert_eq!(
            configuration(case, newest)[attribute],
            json!(then_changed),
            "case {case:?}: the newest item records the state the change left, got {newest}"
        );
        for item in &items {
            assert_ne!(
                configuration(case, item)[attribute],
                json!(while_stopped),
                "case {case:?}: no item records what changed while the recorder was \
                 stopped, got {item}"
            );
        }
        assert_eq!(
            newest["resourceName"],
            json!("restarted-subject"),
            "case {case:?}: the item names the queue's custom name, got {newest}"
        );
    }
}

#[tokio::test]
async fn the_recorders_own_passes_record_the_resources_nobody_asked_about() {
    // A read about ONE resource materialises that resource; the resources NOBODY asks about
    // are recorded by the recorder itself, which goes on observing the types it records
    // with no further call.
    //
    // The read this is waited on through is `GetDiscoveredResourceCounts`, which REPORTS
    // what the inventory holds and observes nothing — so the counts it answers can only
    // come from a pass the recorder ran of its own accord. Every queue below is created
    // AFTER the recorder was started, so the inventory the start itself took saw none of
    // them either.
    let case = "the recorder's own passes";
    let emulator = Emulator::new();
    emulator.recording().await;
    let mut urls = Vec::new();
    for index in 0..3 {
        urls.push(
            create_queue(case, &emulator, &format!("listed-queue-{index}"), &Value::Null).await,
        );
    }

    let deadline = Instant::now() + CONVERGENCE_BUDGET;
    loop {
        let counted = emulator
            .config(
                "GetDiscoveredResourceCounts",
                &json!({ "resourceTypes": [QUEUE_RESOURCE_TYPE] }),
            )
            .await;
        let queues = counted["resourceCounts"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .find(|entry| entry["resourceType"] == json!(QUEUE_RESOURCE_TYPE))
            .and_then(|entry| entry["count"].as_i64())
            .unwrap_or_default();
        if queues >= urls.len() as i64 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the recorder's own pass records every queue of the account, so \
             the counts report at least {} of them, got {queues}",
            urls.len()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // And ONE batch read of every key reports the item each of them holds.
    let keys: Vec<Value> = urls
        .iter()
        .map(|url| json!({ "resourceType": QUEUE_RESOURCE_TYPE, "resourceId": url }))
        .collect();
    let batch = emulator
        .config("BatchGetResourceConfig", &json!({ "resourceKeys": keys }))
        .await;
    let reported: Vec<String> = batch["baseConfigurationItems"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item["resourceId"].as_str().map(String::from))
        .collect();
    for url in &urls {
        assert!(
            reported.contains(url),
            "case {case:?}: the batch read reports an item for {url}, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn a_restart_does_not_take_back_the_status_of_the_event_the_recorder_processed() {
    let emulator = Emulator::new();

    // A recorder that has NEVER been started has processed no recording event, so it
    // reports no status for one at all.
    emulator
        .config(
            "PutConfigurationRecorder",
            &json!({
                "ConfigurationRecorder": {
                    "name": RECORDER_NAME,
                    "roleARN": format!("arn:aws:iam::{ACCOUNT_ID}:role/config-role"),
                    "recordingGroup": { "allSupported": true },
                }
            }),
        )
        .await;
    emulator
        .config(
            "PutDeliveryChannel",
            &json!({ "DeliveryChannel": { "s3BucketName": "config-delivery" } }),
        )
        .await;
    let never_started = recorder_status(&emulator).await;
    assert_eq!(
        never_started["recording"],
        json!(false),
        "case \"never started\": the recorder is not recording, got {never_started}"
    );
    assert!(
        never_started.get("lastStatus").is_none(),
        "case \"never started\": no recording event has been processed, so no status is \
         reported for one, got {never_started}"
    );
    assert!(
        never_started.get("lastStatusChangeTime").is_none(),
        "case \"never started\": no status has changed, got {never_started}"
    );

    // Started for the first time, the recorder is awaiting its first recording event, and
    // the pass that processes it is what moves the status to Success.
    emulator
        .config(
            "StartConfigurationRecorder",
            &json!({ "ConfigurationRecorderName": RECORDER_NAME }),
        )
        .await;
    let status_subject = create_queue(
        "the first event",
        &emulator,
        "status-subject",
        &json!({ "VisibilityTimeout": "31" }),
    )
    .await;
    let processed = await_processed_event("the first event", &emulator).await;
    let changed_at = instant("the first event", &processed, "lastStatusChangeTime");
    let mut started_at = instant("the first event", &processed, "lastStartTime");

    // The rows are successive stop-and-restart cycles: however many times recording is
    // turned off and on again, the status of the event the recorder PROCESSED is still
    // that event's — reported by the FIRST describe after the restart, with the instant it
    // changed at unchanged and only the start time moved.
    for cycle in 1..=3 {
        let case = format!("restart {cycle}");
        let case = case.as_str();
        let stopped = stop_recording(case, &emulator).await;
        assert_eq!(
            stopped["lastStatus"],
            json!(SUCCESS),
            "case {case:?}: stopping the recorder processes no event, so the status of the \
             one it processed stands, got {stopped}"
        );

        let restarted = start_recording(&emulator).await;
        assert_eq!(
            restarted["recording"],
            json!(true),
            "case {case:?}: the restarted recorder is recording, got {restarted}"
        );
        assert_ne!(
            restarted["lastStatus"],
            json!(PENDING),
            "case {case:?}: a recorder that has processed a recording event does not report \
             it as pending again, got {restarted}"
        );
        assert_eq!(
            restarted["lastStatus"],
            json!(SUCCESS),
            "case {case:?}: the status reported is that of the latest event processed, got \
             {restarted}"
        );
        assert_eq!(
            instant(case, &restarted, "lastStatusChangeTime"),
            changed_at,
            "case {case:?}: no status changed, so the instant one last changed at stands, \
             got {restarted}"
        );
        let restarted_at = instant(case, &restarted, "lastStartTime");
        assert!(
            restarted_at >= started_at,
            "case {case:?}: the restart stamps the instant recording was turned on, got \
             {restarted_at} after {started_at}"
        );
        started_at = restarted_at;

        // And the recorder goes on recording: the change the resumed recorder observes is
        // recorded, which is the event its status is still about.
        set_attribute(
            &emulator,
            &status_subject,
            "VisibilityTimeout",
            &format!("{}", 40 + cycle),
        )
        .await;
        await_processed_event(case, &emulator).await;
    }
}
