// SPDX-License-Identifier: CC0-1.0

//! A lifecycle event the CLOCK owes reaches the queue a consumer is watching whatever state
//! this service's own clock pump is in.
//!
//! RULE: what a service's clock has already made due is handed over by whoever SERVES the
//! consumer waiting for it — a client that reacts to a group through EventBridge calls Amazon
//! SQS and nothing else — so a group's `EC2 Instance Launch Successful` envelope reaches the
//! target of the rule that matches it on the consumer's OWN read, with no further Auto Scaling
//! call, and whether or not this service's background pump is alive to publish it. The
//! hand-over is recorded in the register the read of a queue asks before it decides what there
//! is to deliver (`service_common::due_queue_deliveries`), and the single pump's claim is taken
//! over from a task that has ended while holding it, so neither a pump that is not publishing
//! nor one that ended can silence the publication.
//!
//! The suites beside this one ([`crate::published_image_launch_event_delivery`],
//! [`crate::instance_lifecycle_events`]) span the publication itself — which door moved the
//! capacity, which image the group launched, which rule matches — with the pump free to do the
//! publishing. What only this suite reaches is the pump's own state: the rows differ along it,
//! because that is what the rule generalises over.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;
use service_com_amazonaws_ec2_amazonec2 as ec2_service;

use crate::support::{new_engine, query, seed_launch_templates, seed_subnets, tag_values};

/// The `source` and the `detail-type` Auto Scaling publishes a completed launch under, spelled
/// out here rather than imported, so a wrong constant in the implementation cannot make a row
/// pass.
const EVENT_SOURCE: &str = "aws.autoscaling";
const LAUNCH_SUCCESSFUL: &str = "EC2 Instance Launch Successful";

/// The service principal EventBridge delivers to an Amazon SQS target as, which is what the
/// queue's own resource policy admits.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The launch template every group here launches from.
const TEMPLATE: &str = "owed-deliveries-template";

/// How long a row waits for a condition the clock owes, and how often it looks. Generous on
/// purpose: every wait below is on the CONDITION, so machine load decides when a row finishes
/// and never whether it passes.
const DEADLINE: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(25);

/// How long each read of the target queue is held open, the way a consumer waiting for a
/// delivery reads one.
const LONG_POLL_SECONDS: u64 = 1;

/// The state this service's single clock pump is in when the capacity change is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pump {
    /// Nothing holds the claim: the capacity change starts a pump of its own.
    Free,
    /// The claim is held by a task that has already ENDED — a pump whose wake-up panicked or
    /// was cancelled. Nothing it owed was published, and without a take-over no later call
    /// could ever start a pump against this store again.
    EndedHoldingTheClaim,
    /// The claim is held by a task that is still RUNNING and publishes nothing, so no pump can
    /// be started beside it: only the consumer's own read can reach what the clock owes.
    RunningPublishingNothing,
}

/// One emulator: Auto Scaling, Amazon EC2, EventBridge and Amazon SQS over ONE shared engine —
/// every service a published lifecycle event travels through — with this suite's launch
/// template and a subnet to place a group in.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>, String) {
    let engine = new_engine();
    seed_launch_templates(&engine, &[TEMPLATE]);
    let subnet = seed_subnets(&engine, 1)
        .first()
        .map(|subnet| subnet.id.clone())
        .expect("one seeded subnet");
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(autoscaling::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(ec2_service::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine, subnet)
}

/// One `awsJson` RPC call that must be served, as the JSON it answered.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, answered) = crate::support::json_rpc(
        router,
        signing_name,
        target_prefix,
        json_version,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must be served, got {status} with {answered}"
    );
    answered
}

/// One EventBridge call that must be served.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    rpc(router, case, "events", "AWSEvents", "1.1", operation, body).await
}

/// One Amazon SQS call that must be served.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    rpc(router, case, "sqs", "AmazonSQS", "1.0", operation, body).await
}

/// One Auto Scaling call that must be served.
async fn asg(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = query(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Auto Scaling {action} must be served, got {status} with {body}"
    );
    body
}

/// The ENABLED rule `name` matching this group's launches, pointed at a queue of its own whose
/// grant to EventBridge is scoped to that rule; answers the queue's url.
async fn given_rule_with_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    group: &str,
) -> String {
    let pattern = json!({
        "source": [EVENT_SOURCE],
        "detail-type": [LAUNCH_SUCCESSFUL],
        "detail": { "AutoScalingGroupName": [group] },
    });
    let put = events(
        router,
        case,
        "PutRule",
        json!({ "Name": name, "EventPattern": pattern.to_string(), "State": "ENABLED" }),
    )
    .await;
    let rule_arn = put["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: PutRule must report the rule's ARN, got {put}"))
        .to_string();
    let created = sqs(router, case, "CreateQueue", json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn } },
        }],
    });
    sqs(
        router,
        case,
        "SetQueueAttributes",
        json!({ "QueueUrl": &url, "Attributes": { "Policy": document.to_string() } }),
    )
    .await;
    let targeted = events(
        router,
        case,
        "PutTargets",
        json!({ "Rule": name, "Targets": [{ "Id": "1", "Arn": &queue_arn }] }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: the queue target must be accepted, got {targeted}"
    );
    url
}

/// Put this store's single clock pump in the state `pump` names, by taking its claim with a
/// task of this suite's own.
///
/// Taking the claim is what makes the row's state observable: while this handle holds it, the
/// service's own doors can start no pump beside it, so a row with
/// [`Pump::RunningPublishingNothing`] has nothing but the consumer's read to reach what the
/// clock owes. Nothing of the store's data is touched.
async fn given_pump(engine: &Arc<engine::InMemoryEngine>, case: &str, pump: Pump) {
    if pump == Pump::Free {
        return;
    }
    let state = autoscaling::state::service_state(&**engine)
        .expect("the Auto Scaling store is mounted on this engine");
    let handle = tokio::spawn(async move {
        if pump == Pump::RunningPublishingNothing {
            // A task that never completes and publishes nothing: the claim stays held by a
            // live pump for as long as the row runs.
            ::std::future::pending::<()>().await;
        }
    });
    if pump == Pump::EndedHoldingTheClaim {
        let giving_up_at = Instant::now() + DEADLINE;
        while !handle.is_finished() {
            assert!(
                Instant::now() < giving_up_at,
                "case {case:?}: the stand-in pump task must end inside {DEADLINE:?}"
            );
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }
    // The group's creation started a pump of its own, which stands down as soon as the store
    // owes nothing; the claim is taken once it has.
    let giving_up_at = Instant::now() + DEADLINE;
    let generation = loop {
        if let Some(generation) = state.lock().start_lifecycle_clock_pump() {
            break generation;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the pump the group's creation started must stand down inside \
             {DEADLINE:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    };
    state.lock().set_lifecycle_clock_pump(generation, handle);
}

/// Read the queue at `url` the way a consumer waiting for a delivery reads it, deleting what it
/// hands over, and answer the envelopes it carried.
async fn read(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": LONG_POLL_SECONDS,
        }),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut taken = Vec::with_capacity(messages.len());
    for message in &messages {
        let raw = message["Body"].as_str().unwrap_or_default();
        taken.push(serde_json::from_str::<Value>(raw).unwrap_or(Value::Null));
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                "DeleteMessage",
                json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
    taken
}

/// Collect envelopes off the queue at `url` — and ONLY off that queue — until one of
/// `LAUNCH_SUCCESSFUL` has been delivered, and answer it.
///
/// Nothing in this loop calls Auto Scaling, which is the point: a client that watches a group
/// through EventBridge makes no further call to the service that publishes.
async fn launch_envelope(router: &MultiServiceRouter, case: &str, url: &str) -> Value {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut seen: Vec<Value> = Vec::new();
    loop {
        seen.extend(read(router, case, url).await);
        if let Some(found) = seen
            .iter()
            .find(|envelope| envelope["detail-type"] == json!(LAUNCH_SUCCESSFUL))
        {
            return found.clone();
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected an envelope of {LAUNCH_SUCCESSFUL} on the queue inside \
             {DEADLINE:?}, got {seen:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// One row: the state this service's pump is in, and the names its resources take.
struct Row {
    case: &'static str,
    pump: Pump,
    group: &'static str,
    rule: &'static str,
}

/// RULE: the launch a capacity change made is published to the rule's target queue on the
/// consumer's own read, with no further Auto Scaling call, whatever state this service's clock
/// pump is in.
async fn the_launch_reaches_the_consumer(row: &Row) {
    let case = row.case;
    let (router, engine, subnet) = emulator();
    let url = given_rule_with_queue(&router, case, row.rule, row.group).await;
    asg(
        &router,
        case,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", row.group),
            ("MinSize", "0"),
            ("MaxSize", "2"),
            ("DesiredCapacity", "0"),
            ("LaunchTemplate.LaunchTemplateName", TEMPLATE),
            ("VPCZoneIdentifier", &subnet),
        ],
    )
    .await;
    given_pump(&engine, case, row.pump).await;

    asg(
        &router,
        case,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", row.group),
            ("DesiredCapacity", "1"),
            ("HonorCooldown", "false"),
        ],
    )
    .await;

    // From here the consumer calls Amazon SQS and nothing else.
    let delivered = launch_envelope(&router, case, &url).await;
    assert_eq!(
        (
            delivered["source"].clone(),
            delivered["detail-type"].clone(),
            delivered["detail"]["AutoScalingGroupName"].clone(),
        ),
        (
            json!(EVENT_SOURCE),
            json!(LAUNCH_SUCCESSFUL),
            json!(row.group),
        ),
        "case {case:?}: expected the group's own launch envelope, got {delivered}"
    );
    let named = delivered["detail"]["EC2InstanceId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the envelope must name its instance, got {delivered}")
        })
        .to_string();
    // And the instance it names is one the group itself reports: the envelope reports a launch
    // that really happened.
    let reported = tag_values(
        &asg(
            &router,
            case,
            "DescribeAutoScalingGroups",
            &[("AutoScalingGroupNames.member.1", row.group)],
        )
        .await,
        "InstanceId",
    );
    assert!(
        reported.contains(&named),
        "case {case:?}: the envelope must name an instance the group reports, got {named} beside \
         {reported:?}"
    );
}

#[tokio::test]
async fn a_launch_reaches_the_consumer_with_the_pump_free() {
    the_launch_reaches_the_consumer(&Row {
        case: "the pump is free to publish",
        pump: Pump::Free,
        group: "owed-free-group",
        rule: "owed-free-rule",
    })
    .await;
}

#[tokio::test]
async fn a_launch_reaches_the_consumer_after_a_pump_ended_holding_the_claim() {
    the_launch_reaches_the_consumer(&Row {
        case: "a pump that ended while still holding the claim",
        pump: Pump::EndedHoldingTheClaim,
        group: "owed-ended-group",
        rule: "owed-ended-rule",
    })
    .await;
}

#[tokio::test]
async fn a_launch_reaches_the_consumer_while_a_pump_publishes_nothing() {
    the_launch_reaches_the_consumer(&Row {
        case: "a running pump that publishes nothing",
        pump: Pump::RunningPublishingNothing,
        group: "owed-running-group",
        rule: "owed-running-rule",
    })
    .await;
}

/// RULE: ONE pump runs against a store at a time — a claim held by a LIVE task admits no
/// second pump — and a claim held by a task that has ENDED is taken over, so a pump that
/// panicked or was cancelled cannot stop this store from ever publishing again.
#[tokio::test]
async fn the_pump_claim_is_taken_over_only_from_a_task_that_has_ended() {
    let engine = new_engine();
    let state = autoscaling::state::service_state(&*engine)
        .expect("the Auto Scaling store is mounted on this engine");

    // A store nobody has claimed admits a pump.
    let first = state.lock().start_lifecycle_clock_pump();
    assert!(
        first.is_some(),
        "case \"an unclaimed store\": expected a claim, got {first:?}"
    );
    let generation = first.expect("the claim just granted");
    let live = tokio::spawn(::std::future::pending::<()>());
    state.lock().set_lifecycle_clock_pump(generation, live);

    // While that task runs, no second pump may start beside it.
    let beside = state.lock().start_lifecycle_clock_pump();
    assert!(
        beside.is_none(),
        "case \"a claim held by a live task\": expected no second claim, got {beside:?}"
    );

    // A task that has ENDED while holding the claim is taken over, under a NEW generation, so
    // the release of the pump it replaces cannot clear the new claim. It is installed under the
    // live claim's own generation, which is what takes the live task's place.
    let ended = tokio::spawn(async {});
    let giving_up_at = Instant::now() + DEADLINE;
    while !ended.is_finished() {
        assert!(
            Instant::now() < giving_up_at,
            "case \"a claim held by an ended task\": the stand-in task must end inside \
             {DEADLINE:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    state.lock().set_lifecycle_clock_pump(generation, ended);
    let taken = state.lock().start_lifecycle_clock_pump();
    assert!(
        taken.is_some_and(|taken| taken != generation),
        "case \"a claim held by an ended task\": expected the claim to be taken over under a new \
         generation, got {taken:?} against {generation}"
    );
}
