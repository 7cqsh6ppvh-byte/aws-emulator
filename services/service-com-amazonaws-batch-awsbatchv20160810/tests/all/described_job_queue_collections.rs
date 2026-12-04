// SPDX-License-Identifier: CC0-1.0

//! The collections a described job queue carries, end to end over the wire.
//!
//! The rule under test: **a read of a job queue materialises the record's modelled
//! collections — every list and map member of `JobQueueDetail` is PRESENT in the answer, and
//! holds the EMPTY list or map where the queue holds nothing in it, never missing.** Absent
//! and empty are different answers to a client that indexes the member by key: absent is
//! "not reported", empty is "nothing configured".
//!
//! The members the rule covers, from the shape itself
//! (`smithy_query(query="shape", shape="JobQueueDetail")`): `computeEnvironmentOrder`
//! (`@required`), `serviceEnvironmentOrder`, `jobStateTimeLimitActions` and the `tags` map.
//!
//! Each suite asserts that over a SET of inputs, not one recorded queue: which KIND of
//! environment the queue orders (compute or service), how many entries the order has and in
//! which sequence the request listed them, which optional collections the create supplied,
//! whether the queue is read by name or by ARN, whether the read filters by queue or reports
//! every one, and at which point of the queue's life it is read (the transient status the
//! create leaves, the settled one the clock reaches, and after an update that names another
//! member entirely).

use std::time::Duration;

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::job_lifecycle::{arn, compute_environment, Batch};

/// Every collection member `JobQueueDetail` declares, with the kind of value it must hold.
/// A list member is asserted as an array and `tags` as an object, so a member answered with
/// a scalar or with nothing at all fails the case.
const LIST_MEMBERS: &[&str] = &[
    "computeEnvironmentOrder",
    "serviceEnvironmentOrder",
    "jobStateTimeLimitActions",
];

/// A service environment called `name`; answers its ARN.
async fn service_environment(batch: &Batch, name: &str) -> String {
    let body = batch
        .ok(
            "/v1/createserviceenvironment",
            json!({
                "serviceEnvironmentName": name,
                // `ServiceEnvironmentType`'s only modelled value
                // (`smithy_query(query="shape", shape="ServiceEnvironmentType")`).
                "serviceEnvironmentType": state::JOB_QUEUE_TYPE_SAGEMAKER_TRAINING,
                "capacityLimits": [{"maxCapacity": 2, "capacityUnit": "NUM_INSTANCES"}],
            }),
        )
        .await;
    body["serviceEnvironmentArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case create {name}: expected an ARN, got {body}"))
        .to_string()
}

/// One `jobStateTimeLimitActions` entry at the member's documented minimum wait: "The
/// minimum value is 600 (10 minutes)" (`JobStateTimeLimitAction$maxTimeSeconds`).
fn action_entry() -> Value {
    json!({
        "reason": "MISCONFIGURATION:COMPUTE_ENVIRONMENT_MAX_RESOURCE",
        "state": "RUNNABLE",
        "maxTimeSeconds": i64::from(state::MIN_JOB_STATE_TIME_LIMIT_SECONDS),
        "action": "CANCEL",
    })
}

/// Create the job queue `name` from `members` (beside `jobQueueName` and `priority`);
/// answers its ARN.
async fn job_queue(batch: &Batch, name: &str, members: Value) -> String {
    let mut request = members;
    request["jobQueueName"] = json!(name);
    request["priority"] = json!(1);
    let body = batch.ok("/v1/createjobqueue", request).await;
    body["jobQueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case create {name}: expected an ARN, got {body}"))
        .to_string()
}

/// The one record `DescribeJobQueues` reports for `reference` (a queue name or ARN).
async fn describe_queue(batch: &Batch, case: &str, reference: &str) -> Value {
    let body = batch
        .ok("/v1/describejobqueues", json!({"jobQueues": [reference]}))
        .await;
    let queues = body["jobQueues"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        queues.len(),
        1,
        "case {case}: expected exactly one JobQueueDetail for {reference}, got {body}"
    );
    queues[0].clone()
}

/// `DescribeJobQueues` with no filter at all, keyed by `jobQueueName`: the same projection,
/// reached by the other path through the handler.
async fn describe_every_queue(batch: &Batch) -> Vec<Value> {
    let body = batch.ok("/v1/describejobqueues", json!({})).await;
    body["jobQueues"].as_array().cloned().unwrap_or_default()
}

/// `DescribeJobQueues` for `reference`, polled until the queue reports `VALID`. Waits for
/// the CONDITION, with a deadline far longer than the span the clock owes.
async fn settled_queue(batch: &Batch, case: &str, reference: &str) -> Value {
    let span = u64::try_from(state::JOB_PHASE_MILLIS).unwrap_or(500);
    for _ in 0..240 {
        let described = describe_queue(batch, case, reference).await;
        if described["status"].as_str() == Some(state::STATUS_VALID) {
            return described;
        }
        tokio::time::sleep(Duration::from_millis((span / 10).max(5))).await;
    }
    panic!("case {case}: the job queue {reference} never reached VALID");
}

/// What one row expects of a described queue: how many entries each collection holds.
struct Expected {
    compute_order: usize,
    service_order: usize,
    time_limit_actions: usize,
    tags: usize,
}

/// Assert the rule on one described queue: every collection member is PRESENT and holds the
/// number of entries the row expects.
fn assert_collections(case: &str, described: &Value, expected: &Expected) {
    for member in LIST_MEMBERS {
        let value = described
            .get(member)
            .unwrap_or_else(|| panic!("case {case}: expected a {member} member, got {described}"));
        assert!(
            value.is_array(),
            "case {case}: expected {member} to be a list, got {value} in {described}"
        );
    }
    let tags = described
        .get("tags")
        .unwrap_or_else(|| panic!("case {case}: expected a tags member, got {described}"));
    assert!(
        tags.is_object(),
        "case {case}: expected tags to be a map, got {tags} in {described}"
    );

    let counted = |member: &str| described[member].as_array().map_or(0, Vec::len);
    for (member, wanted) in [
        ("computeEnvironmentOrder", expected.compute_order),
        ("serviceEnvironmentOrder", expected.service_order),
        ("jobStateTimeLimitActions", expected.time_limit_actions),
    ] {
        let actual = counted(member);
        assert_eq!(
            actual, wanted,
            "case {case}: expected {wanted} {member} entries, got {actual} in {described}"
        );
    }
    let actual_tags = tags.as_object().map_or(0, serde_json::Map::len);
    assert_eq!(
        actual_tags, expected.tags,
        "case {case}: expected {} tags, got {actual_tags} in {described}",
        expected.tags
    );
}

/// RULE: every collection of a described queue is present, holding what the queue holds and
/// the empty collection where it holds nothing. The rows vary the kind of environment the
/// queue orders, the number of entries and the sequence the request listed them in, and
/// which optional collections the create supplied; each queue is read back by NAME, by ARN
/// and through the unfiltered read.
#[tokio::test]
async fn every_collection_of_a_described_queue_is_present_and_empty_where_it_holds_nothing() {
    let batch = Batch::new();
    let first = compute_environment(&batch, "ce-collections-one").await;
    let second = compute_environment(&batch, "ce-collections-two").await;
    let service = service_environment(&batch, "se-collections").await;

    let rows: Vec<(&str, Value, Expected)> = vec![
        (
            // The shape the recorded client created: compute environments only, and no
            // service environment, no time-limit action and no tag anywhere in the request.
            "one compute environment and nothing else stated",
            json!({"computeEnvironmentOrder": [{"order": 1, "computeEnvironment": &first}]}),
            Expected {
                compute_order: 1,
                service_order: 0,
                time_limit_actions: 0,
                tags: 0,
            },
        ),
        (
            "two compute environments, listed with the higher order first",
            json!({
                "computeEnvironmentOrder": [
                    {"order": 2, "computeEnvironment": &second},
                    {"order": 1, "computeEnvironment": &first},
                ],
            }),
            Expected {
                compute_order: 2,
                service_order: 0,
                time_limit_actions: 0,
                tags: 0,
            },
        ),
        (
            // The other direction: a queue that orders a SERVICE environment holds nothing
            // in `computeEnvironmentOrder`, which is the member reported empty here.
            "one service environment and no compute environment",
            json!({
                "jobQueueType": state::JOB_QUEUE_TYPE_SAGEMAKER_TRAINING,
                "serviceEnvironmentOrder": [{"order": 1, "serviceEnvironment": &service}],
            }),
            Expected {
                compute_order: 0,
                service_order: 1,
                time_limit_actions: 0,
                tags: 0,
            },
        ),
        (
            "a compute order beside a time-limit action and two tags",
            json!({
                "computeEnvironmentOrder": [{"order": 1, "computeEnvironment": &first}],
                "jobStateTimeLimitActions": [action_entry()],
                "tags": {"team": "batch", "tier": "test"},
            }),
            Expected {
                compute_order: 1,
                service_order: 0,
                time_limit_actions: 1,
                tags: 2,
            },
        ),
    ];

    let mut names = Vec::new();
    for (index, (case, members, expected)) in rows.iter().enumerate() {
        let name = format!("jq-collections-{index}");
        let queue_arn = job_queue(&batch, &name, members.clone()).await;
        assert_eq!(
            queue_arn,
            arn(&format!("job-queue/{name}")),
            "case {case}: expected the minted ARN, got {queue_arn:?}"
        );

        // By name, by ARN: one record, the same collections.
        let by_name = settled_queue(&batch, case, &name).await;
        assert_collections(&format!("{case}, read by name"), &by_name, expected);
        let by_arn = describe_queue(&batch, case, &queue_arn).await;
        assert_collections(&format!("{case}, read by ARN"), &by_arn, expected);
        names.push((name, expected));
    }

    // And the unfiltered read, which walks every queue through the same projection.
    let listed = describe_every_queue(&batch).await;
    assert_eq!(
        listed.len(),
        names.len(),
        "case the unfiltered read: expected every queue, got {listed:?}"
    );
    for (name, expected) in &names {
        let described = listed
            .iter()
            .find(|queue| queue["jobQueueName"].as_str() == Some(name.as_str()))
            .unwrap_or_else(|| panic!("case the unfiltered read: {name} is missing, got {listed:?}"));
        assert_collections(
            &format!("the unfiltered read of {name}"),
            described,
            expected,
        );
    }
}

/// RULE: the collections are materialised by the READ, so they are present at every point of
/// a queue's life — in the transient status the create leaves it in, in the settled one the
/// clock reaches, and after an update that names another member entirely — and an update
/// that attaches a service environment is read back as the entries it wrote, not as the
/// empty list.
#[tokio::test]
async fn the_collections_stay_present_through_every_read_of_a_queues_life() {
    let batch = Batch::new();
    let environment = compute_environment(&batch, "ce-collections-life").await;
    let service = service_environment(&batch, "se-collections-life").await;
    let empty = Expected {
        compute_order: 1,
        service_order: 0,
        time_limit_actions: 0,
        tags: 0,
    };

    job_queue(
        &batch,
        "jq-collections-life",
        json!({"computeEnvironmentOrder": [{"order": 1, "computeEnvironment": &environment}]}),
    )
    .await;

    // The read a client makes straight after the create, before the clock has settled the
    // queue: the status is transient, the collections are already reported.
    let fresh = describe_queue(&batch, "straight after the create", "jq-collections-life").await;
    assert_collections("straight after the create", &fresh, &empty);
    let settled = settled_queue(&batch, "settled by the clock", "jq-collections-life").await;
    assert_collections("settled by the clock", &settled, &empty);

    // An update that names only the priority changes no collection.
    batch
        .ok(
            "/v1/updatejobqueue",
            json!({"jobQueue": "jq-collections-life", "priority": 5}),
        )
        .await;
    let updated = settled_queue(&batch, "after an update of the priority", "jq-collections-life")
        .await;
    assert_collections("after an update of the priority", &updated, &empty);

    // A queue the update ATTACHES to a service environment reports those entries: the
    // materialisation reports the empty list, it never replaces what the queue holds.
    job_queue(
        &batch,
        "jq-collections-service",
        json!({
            "jobQueueType": state::JOB_QUEUE_TYPE_SAGEMAKER_TRAINING,
            "serviceEnvironmentOrder": [{"order": 1, "serviceEnvironment": &service}],
        }),
    )
    .await;
    let attached = settled_queue(&batch, "a queue attached to a service environment", "jq-collections-service").await;
    assert_collections(
        "a queue attached to a service environment",
        &attached,
        &Expected {
            compute_order: 0,
            service_order: 1,
            time_limit_actions: 0,
            tags: 0,
        },
    );
    assert_eq!(
        attached["serviceEnvironmentOrder"][0]["serviceEnvironment"].as_str(),
        Some(service.as_str()),
        "case a queue attached to a service environment: expected the stored order, got {attached}"
    );
}
