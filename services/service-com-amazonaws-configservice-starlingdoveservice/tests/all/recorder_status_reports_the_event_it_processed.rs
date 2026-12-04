// SPDX-License-Identifier: CC0-1.0

//! What `DescribeConfigurationRecorderStatus` reports once the recorder has RECORDED a
//! configuration item, and what a later stop and start do to it.
//!
//! The rule pinned here: `lastStatus` is "the status of the latest recording event
//! processed by the recorder" (`ConfigurationRecorderStatus$lastStatus`, whose
//! `RecorderStatus` values are `Pending`, `Success`, `Failure` and `NotApplicable`), so a
//! configuration item the recorder WRITES is a recording event it processed — whichever
//! observation wrote it, for whichever resource type it records — and the recorder reports
//! that event at `Success` with `lastStatusChangeTime` at the instant the item was recorded
//! (`ConfigurationRecorderStatus$lastStatusChangeTime`: "The time of the latest change in
//! status of an recording event processed by the recorder"). Turning recording off and on
//! again processes no event, so a recorder that has processed one never reports `Pending`
//! again, however many times it is stopped and started: only `lastStartTime` moves.
//!
//! An observation that recorded NO item is no recording event of its own, so it leaves the
//! status where it was.
//!
//! The table below drives the ONE write every observation of this service goes through,
//! with instants it chooses, so the status a read reports is tied to the instant an item
//! was recorded rather than to how fast the host runs; the suite after it drives the same
//! rule over the wire through the operations a client calls, with the queue it records
//! living in Amazon SQS and reached through that service's own API.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_configservice_starlingdoveservice::state::{
    service_state, DiscoveredResourceEntry, RecorderEntry, RecorderStatusEntry,
    S3_BUCKET_RESOURCE_TYPE, SQS_QUEUE_RESOURCE_TYPE,
};

use crate::config_recorded_resource_compliance::{Emulator, ACCOUNT_ID};

/// The `lastStatus` of a recording event the recorder has processed, and of one it has
/// not: two values of `com.amazonaws.configservice#RecorderStatus`, whose full value list
/// is `Pending`, `Success`, `Failure` and `NotApplicable`.
const SUCCESS: &str = "Success";
/// See [`SUCCESS`].
const PENDING: &str = "Pending";

/// The recorder every case below drives.
const RECORDER_NAME: &str = "the-recorder";

/// How long a poll waits for a condition the clock owes. A pass falls due a fraction of a
/// second after the call that makes it due, so this is hundreds of passes' worth of slack
/// and not a span the behaviour depends on: the wait ends on the CONDITION, and the budget
/// is only there so a wedged emulator fails instead of hanging.
const CONVERGENCE_BUDGET: Duration = Duration::from_secs(180);

/// How long a poll waits between two reads.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Which shape of observation recorded the item: the one a read about a whole resource
/// TYPE performs (`ListDiscoveredResources`, and the inventory a start takes), or the one a
/// read about NAMED resources performs (`GetResourceConfigHistory`,
/// `BatchGetResourceConfig`).
#[derive(Debug, Clone, Copy)]
enum Observation {
    WholeType,
    NamedKeys,
}

/// One observation of a resource, as the recorder's read of the owning service hands it
/// over: the state it found, captured at `at`.
fn observed(
    resource_type: &str,
    resource_id: &str,
    configuration: &str,
    at: SystemTime,
) -> DiscoveredResourceEntry {
    DiscoveredResourceEntry {
        resource_type: resource_type.to_string(),
        resource_id: resource_id.to_string(),
        resource_name: Some(resource_id.to_string()),
        configuration: Some(configuration.to_string()),
        first_recorded_at: Some(at),
        last_recorded_at: Some(at),
        ..DiscoveredResourceEntry::default()
    }
}

/// A store holding one customer managed recorder that STARTED recording at `started_at`
/// and has processed no recording event yet, reached the way a handler reaches it.
fn recording_since(
    engine: &Arc<engine::InMemoryEngine>,
    started_at: SystemTime,
) -> ::engine::ServiceState<
    service_com_amazonaws_configservice_starlingdoveservice::state::ComAmazonawsConfigserviceStarlingdoveserviceState,
> {
    let state = service_state(&**engine).expect("the test engine is the shared engine");
    {
        let mut store = state.lock();
        let arn = format!("arn:aws:config:us-west-2:{ACCOUNT_ID}:config-recorder/{RECORDER_NAME}");
        store.recorders.insert(
            RECORDER_NAME.to_string(),
            RecorderEntry {
                name: RECORDER_NAME.to_string(),
                arn: arn.clone(),
                ..RecorderEntry::default()
            },
        );
        let mut status = RecorderStatusEntry::new(RECORDER_NAME, &arn);
        status.note_started(started_at);
        store
            .recorder_status
            .insert(RECORDER_NAME.to_string(), status);
    }
    state
}

#[test]
fn a_recorded_configuration_item_is_the_event_the_status_reports() {
    // The rows differ along the shape of the observation that recorded the item and along
    // the resource type it is about — two of the types this emulator's recorder observes
    // (`AWS::SQS::Queue` and `AWS::S3::Bucket`, entries of
    // `com.amazonaws.configservice#ResourceType`) — because the rule is about an item the
    // recorder RECORDED and not about which read or which type produced it.
    let rows: [(&str, &str, &str, Observation); 4] = [
        (
            "a whole-type observation of a queue",
            SQS_QUEUE_RESOURCE_TYPE,
            "https://localhost/000000000000/recorded-queue",
            Observation::WholeType,
        ),
        (
            "a named-key observation of a queue",
            SQS_QUEUE_RESOURCE_TYPE,
            "https://localhost/000000000000/recorded-queue",
            Observation::NamedKeys,
        ),
        (
            "a whole-type observation of a bucket",
            S3_BUCKET_RESOURCE_TYPE,
            "recorded-bucket",
            Observation::WholeType,
        ),
        (
            "a named-key observation of a bucket",
            S3_BUCKET_RESOURCE_TYPE,
            "recorded-bucket",
            Observation::NamedKeys,
        ),
    ];

    // Instants this test chooses, so what is asserted is the instant the item was
    // recorded at and not a span the host's speed decides.
    let started_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let recorded_at = started_at + Duration::from_secs(7);

    for (case, resource_type, resource_id, observation) in rows {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let state = recording_since(&engine, started_at);
        let mut store = state.lock();

        // Before any item is recorded the recorder is awaiting its first recording event.
        let awaiting = store
            .recorder_status
            .get(RECORDER_NAME)
            .expect("the seeded status")
            .clone();
        assert_eq!(
            awaiting.last_status.as_deref(),
            Some(PENDING),
            "case {case:?}: a recorder that has processed no event awaits its first, got \
             {awaiting:?}"
        );

        // The observation records the resource's first configuration item.
        let found = vec![observed(
            resource_type,
            resource_id,
            r#"{"VisibilityTimeout":"141"}"#,
            recorded_at,
        )];
        let recorded = match observation {
            Observation::WholeType => store.record_observed(resource_type, found, recorded_at),
            Observation::NamedKeys => {
                let ids = [resource_id.to_string()].into_iter().collect();
                store.record_observed_keys(resource_type, &ids, found, recorded_at)
            }
        };
        assert_eq!(
            recorded.len(),
            1,
            "case {case:?}: the observation records the resource's first configuration \
             item, got {recorded:?}"
        );

        let processed = store
            .recorder_status
            .get(RECORDER_NAME)
            .expect("the seeded status")
            .clone();
        assert_eq!(
            processed.last_status.as_deref(),
            Some(SUCCESS),
            "case {case:?}: the item recorded is a recording event the recorder processed, \
             got {processed:?}"
        );
        assert_eq!(
            processed.last_status_change_time,
            Some(recorded_at),
            "case {case:?}: the status changed at the instant the item was recorded, got \
             {processed:?}"
        );

        // However many times recording is turned off and on again, the status of the event
        // the recorder PROCESSED stands: a start processes no event, so only the instant
        // recording was turned on moves.
        for cycle in 1..=3 {
            let restarted_at = recorded_at + Duration::from_secs(3_600 * cycle);
            let status = store
                .recorder_status
                .get_mut(RECORDER_NAME)
                .expect("the seeded status");
            // What a stop leaves behind, and then the start that follows it.
            status.recording = false;
            status.last_stop_time = Some(restarted_at - Duration::from_secs(60));
            status.note_started(restarted_at);
            let status = status.clone();
            assert_eq!(
                status.last_status.as_deref(),
                Some(SUCCESS),
                "case {case:?}: restart {cycle} processes no event, so the status of the \
                 one the recorder processed stands, got {status:?}"
            );
            assert_eq!(
                status.last_status_change_time,
                Some(recorded_at),
                "case {case:?}: restart {cycle} changed no status, so the instant one last \
                 changed at stands, got {status:?}"
            );
            assert_eq!(
                status.last_start_time,
                Some(restarted_at),
                "case {case:?}: restart {cycle} stamps the instant recording was turned \
                 on, got {status:?}"
            );
            assert!(
                status.recording,
                "case {case:?}: restart {cycle} leaves the recorder recording, got \
                 {status:?}"
            );
        }
    }
}

#[test]
fn an_observation_that_recorded_no_item_processes_no_event() {
    // The rows differ along why the observation recorded nothing: it found no resource of
    // the type at all, and it found the one resource in the very state the item the
    // inventory holds already records.
    let started_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let recorded_at = started_at + Duration::from_secs(7);
    let observed_again_at = recorded_at + Duration::from_secs(90);
    let configuration = r#"{"VisibilityTimeout":"141"}"#;
    let resource_id = "https://localhost/000000000000/unchanged-queue";

    // An account whose observation finds no resource of the type records no item, so the
    // event the start made pending is still pending.
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let state = recording_since(&engine, started_at);
    {
        let mut store = state.lock();
        let recorded = store.record_observed(SQS_QUEUE_RESOURCE_TYPE, Vec::new(), recorded_at);
        assert!(
            recorded.is_empty(),
            "case \"nothing to record\": an observation that found no resource records no \
             item, got {recorded:?}"
        );
        let status = store
            .recorder_status
            .get(RECORDER_NAME)
            .expect("the seeded status")
            .clone();
        assert_eq!(
            status.last_status.as_deref(),
            Some(PENDING),
            "case \"nothing to record\": an observation that recorded nothing is no \
             recording event, got {status:?}"
        );
    }

    // And an observation that finds the resource in the state its held item records writes
    // no item either, so the instant the status last changed stays the instant of the item
    // that WAS recorded.
    {
        let mut store = state.lock();
        let first = store.record_observed(
            SQS_QUEUE_RESOURCE_TYPE,
            vec![observed(
                SQS_QUEUE_RESOURCE_TYPE,
                resource_id,
                configuration,
                recorded_at,
            )],
            recorded_at,
        );
        assert_eq!(
            first.len(),
            1,
            "case \"unchanged\": the resource's first item is recorded, got {first:?}"
        );
        let again = store.record_observed(
            SQS_QUEUE_RESOURCE_TYPE,
            vec![observed(
                SQS_QUEUE_RESOURCE_TYPE,
                resource_id,
                configuration,
                observed_again_at,
            )],
            observed_again_at,
        );
        assert!(
            again.is_empty(),
            "case \"unchanged\": a resource still in the state its item records has no \
             further item, got {again:?}"
        );
        let status = store
            .recorder_status
            .get(RECORDER_NAME)
            .expect("the seeded status")
            .clone();
        assert_eq!(
            status.last_status_change_time,
            Some(recorded_at),
            "case \"unchanged\": the status keeps the instant the recorded event changed \
             it, got {status:?}"
        );
    }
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

/// The reported instant `member` carries, as the seconds since the epoch the protocol
/// renders it as.
fn instant(case: &str, status: &Value, member: &str) -> f64 {
    status[member]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected {member} on {status}"))
}

/// The configuration items `GetResourceConfigHistory` reports for `queue_url`, newest
/// first, or `None` while Config holds no item for that resource.
async fn history(case: &str, emulator: &Emulator, queue_url: &str) -> Option<Vec<Value>> {
    let (status, body) = emulator
        .call(
            "config",
            "StarlingDoveService",
            "1.1",
            "GetResourceConfigHistory",
            &json!({ "resourceType": SQS_QUEUE_RESOURCE_TYPE, "resourceId": queue_url }),
        )
        .await;
    if status == 400 && body["__type"] == json!("ResourceNotDiscoveredException") {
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

/// Read `queue_url`'s configuration items until the newest one records `attribute` at
/// `value`, and answer them newest first.
async fn await_recorded_value(
    case: &str,
    emulator: &Emulator,
    queue_url: &str,
    attribute: &str,
    value: &str,
) -> Vec<Value> {
    let deadline = Instant::now() + CONVERGENCE_BUDGET;
    loop {
        let items = history(case, emulator, queue_url).await.unwrap_or_default();
        let newest = items.first().map(|item| configuration(case, item));
        if newest
            .as_ref()
            .is_some_and(|recorded| recorded[attribute] == json!(value))
        {
            return items;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the recorder records the state the change left, so an item \
             carrying {attribute}={value:?} is reported for {queue_url}, got {newest:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The recorded `configuration` document of `item`, decoded from the JSON string the
/// member carries.
fn configuration(case: &str, item: &Value) -> Value {
    let encoded = item["configuration"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a recorded configuration, got {item}"));
    serde_json::from_str(encoded).unwrap_or_else(|error| {
        panic!("case {case:?}: a recorded configuration must be JSON, got {error} for {encoded}")
    })
}

#[tokio::test]
async fn a_restarted_recorder_reports_the_event_it_processed_and_records_the_next_change() {
    // The rows differ along which READ the recorder's item is recorded by — the two
    // observation shapes a client's read performs — and along the attribute the change is
    // in: whichever read recorded it, the item is a recording event the recorder processed,
    // and a stop and a start do not take that event's status back to `Pending`.
    let rows: [(&str, &str, &str, &str, &str); 3] = [
        (
            "a read about the named resource",
            "GetResourceConfigHistory",
            "VisibilityTimeout",
            "137",
            "151",
        ),
        (
            "a batch read of the resource key",
            "BatchGetResourceConfig",
            "DelaySeconds",
            "3",
            "9",
        ),
        (
            "a read about the whole type",
            "ListDiscoveredResources",
            "MessageRetentionPeriod",
            "400",
            "600",
        ),
    ];

    for (case, read, attribute, created_with, then_changed) in rows {
        let emulator = Emulator::new();
        emulator.recording().await;
        let created = emulator
            .sqs(
                "CreateQueue",
                &json!({
                    "QueueName": "status-subject",
                    "Attributes": { attribute: created_with },
                }),
            )
            .await;
        let queue_url = created["QueueUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {created}"))
            .to_string();

        // The read of the row is what the recorder's item is recorded by: it is polled
        // until Config holds an item for the queue, which is the recording event the
        // recorder processed.
        let deadline = Instant::now() + CONVERGENCE_BUDGET;
        loop {
            match read {
                "GetResourceConfigHistory" => {
                    if history(case, &emulator, &queue_url).await.is_some() {
                        break;
                    }
                }
                "BatchGetResourceConfig" => {
                    let batch = emulator
                        .config(
                            "BatchGetResourceConfig",
                            &json!({
                                "resourceKeys": [{
                                    "resourceType": SQS_QUEUE_RESOURCE_TYPE,
                                    "resourceId": queue_url,
                                }]
                            }),
                        )
                        .await;
                    if !batch["baseConfigurationItems"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .is_empty()
                    {
                        break;
                    }
                }
                _ => {
                    let listed = emulator
                        .config(
                            "ListDiscoveredResources",
                            &json!({ "resourceType": SQS_QUEUE_RESOURCE_TYPE }),
                        )
                        .await;
                    if listed["resourceIdentifiers"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .any(|identifier| identifier["resourceId"] == json!(queue_url))
                    {
                        break;
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: {read} reports the item the recorder owes for {queue_url}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // The recorder has processed a recording event, so that is the status it reports.
        let processed = recorder_status(&emulator).await;
        assert_eq!(
            processed["lastStatus"],
            json!(SUCCESS),
            "case {case:?}: a recorder that has recorded an item reports the event it \
             processed, got {processed}"
        );
        let changed_at = instant(case, &processed, "lastStatusChangeTime");

        // Stopped and started again, it still reports that event — never `Pending` — with
        // the instant it changed at unchanged and only the start instant moved.
        emulator
            .config(
                "StopConfigurationRecorder",
                &json!({ "ConfigurationRecorderName": RECORDER_NAME }),
            )
            .await;
        let stopped = recorder_status(&emulator).await;
        assert_eq!(
            stopped["recording"],
            json!(false),
            "case {case:?}: a stopped recorder is not recording, got {stopped}"
        );
        assert_eq!(
            stopped["lastStatus"],
            json!(SUCCESS),
            "case {case:?}: stopping processes no event, so the status of the one the \
             recorder processed stands, got {stopped}"
        );
        emulator
            .config(
                "StartConfigurationRecorder",
                &json!({ "ConfigurationRecorderName": RECORDER_NAME }),
            )
            .await;
        let restarted = recorder_status(&emulator).await;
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

        // And the resumed recorder goes on recording: the change it observes after the
        // restart is recorded as a new item, captured after the restart.
        emulator
            .sqs(
                "SetQueueAttributes",
                &json!({
                    "QueueUrl": queue_url,
                    "Attributes": { attribute: then_changed },
                }),
            )
            .await;
        let items = await_recorded_value(case, &emulator, &queue_url, attribute, then_changed).await;
        let newest = &items[0];
        assert_eq!(
            newest["resourceName"],
            json!("status-subject"),
            "case {case:?}: the item names the queue's custom name, got {newest}"
        );
        assert!(
            instant(case, newest, "configurationItemCaptureTime") >= restarted_at,
            "case {case:?}: the item recording the change was captured after the restart \
             at {restarted_at}, got {newest}"
        );
    }
}
