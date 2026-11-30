// SPDX-License-Identifier: CC0-1.0

//! A step scaling policy fires once per alarm TRANSITION, and holds while the alarm stays in
//! `ALARM` — the expiry of its cooldown invokes nothing.
//!
//! RULE: a CloudWatch alarm executes the actions its state names when it CHANGES state — "the
//! actions to execute when this alarm transitions to the ALARM state from any other state. Each
//! action is specified as an Amazon Resource Name (ARN)"
//! (`PutMetricAlarmInput$AlarmActions`) — so one `OK`/`INSUFFICIENT_DATA` -> `ALARM` edge
//! invokes a policy that list names exactly ONCE: one scaling activity, and one capacity change
//! of the adjustment the step its breach falls in names, clamped into the registered
//! `MinCapacity`/`MaxCapacity`. While the alarm then HOLDS `ALARM` with no further state change,
//! the policy is invoked again by nothing: the capacity stays where that one activity left it,
//! however long the wait the policy asks for ("the amount of time, in seconds, to wait for a
//! previous scaling activity to take effect. If not specified, the default value is 300",
//! `StepScalingPolicyConfiguration$Cooldown`) has been over. Only the NEXT transition into
//! `ALARM` invokes the policy again, and that invocation applies the adjustment to the capacity
//! the target holds by then.
//!
//! Why this suite is here rather than beside one service's own: the chain spans three services
//! over one engine — CloudWatch holds the alarm, grades the datapoints that keep it breaching
//! and decides its state changes, Application Auto Scaling decides and records the movements,
//! and Amazon ECS holds the `desiredCount` they move — which is what `build_router` assembles.
//!
//! The cases differ along what the rule generalises over: how the adjustment is interpreted
//! (`ChangeInCapacity` and `PercentChangeInCapacity`), its magnitude, its DIRECTION (a scale out
//! and a scale in), the capacity the climb starts from, the registered window it happens inside,
//! and the wait the policy asks for — including the case that asks for none at all, where
//! nothing but a transition could ever hold a movement back. Each case is its own test, so the
//! cases watch their alarms side by side.
//!
//! What makes each watch a statement about a CONTINUING alarm rather than about a lull: the
//! alarm's own `StateValue` and `StateTransitionedTimestamp` — "the timestamp of the last change
//! to the alarm's StateValue" (`MetricAlarm$StateTransitionedTimestamp`) — are read after the
//! movement and again at the end of the watch, and they are the SAME state and the SAME instant.
//! The alarm never left `ALARM`, so anything that moved the capacity in between would have been
//! invoked by the state it was holding.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The ECS cluster, task-definition family and service each case creates. Every case builds its
/// own emulator, so the names are the same from case to case.
const CLUSTER: &str = "continuing";
const SERVICE: &str = "web";
const FAMILY: &str = "continuing-task";

/// The policy every case puts, and the alarm that invokes it.
const POLICY: &str = "step-policy";
const ALARM: &str = "continuing-alarm";

/// The metric the alarm watches, in a CUSTOMER namespace so every datapoint goes over the wire
/// exactly as a client's does, and the threshold a step's interval is a difference from.
const METRIC_NAMESPACE: &str = "Emulator/ContinuingAlarm";
const METRIC_NAME: &str = "Load";
const THRESHOLD: f64 = 50.0;

/// The alarm's evaluation cadence, in seconds: the shortest CloudWatch grades an alarm at
/// ("Valid values are 10, 20, 30, and any multiple of 60", `PutMetricAlarmInput$Period`), so the
/// window that grades a just-published datapoint rolls past it promptly and the alarm is graded
/// many times over while a case watches it.
const ALARM_PERIOD: i64 = 10;

/// How far past the threshold each published datapoint is, in the direction of the breach: large
/// enough that the value is unambiguously on its own side of the threshold.
const BREACH: f64 = 25.0;

/// How often a poll re-reads, publishing the datapoint that keeps the alarm breaching as it
/// goes.
const POLL: Duration = Duration::from_millis(250);

/// How long a poll keeps looking for the capacity or the alarm state it is waiting for.
///
/// Generous: every leg is owed by a clock — the alarm's evaluation, the execution its transition
/// invokes and the activity that execution records — and each poll stops the instant its own
/// condition holds, so the deadline only turns a failure into a failure rather than a hang.
/// Nothing in the emulator is waited out by sleeping for it.
const BUDGET: Duration = Duration::from_secs(240);

/// One case: the window the target is registered with, the capacity the ECS service starts at,
/// the policy that is invoked, the capacity its one invocation lands on, how long the alarm is
/// then watched standing in `ALARM`, and the capacity the NEXT transition lands it on.
struct Case {
    case: &'static str,
    /// The `desiredCount` the ECS service is created with.
    starting: i64,
    min: i64,
    max: i64,
    adjustment_type: &'static str,
    /// The `ScalingAdjustment` of the policy's single step, interpreted by `adjustment_type`.
    adjustment: i64,
    /// The policy's `Cooldown`, in seconds.
    cooldown: i32,
    /// Whether the breach is ABOVE the threshold, which names both the alarm's comparison and
    /// the side of the threshold the step's interval covers.
    above: bool,
    /// The capacity the one invocation the first transition raised lands on.
    first: i64,
    /// How long the capacity is watched while the alarm goes on standing in `ALARM`.
    ///
    /// Longer than the wait the case's policy asks for, and long enough over the cadence the
    /// alarm is graded at that the state has been read, and the policy could have been asked for
    /// a decision about it, many times over.
    hold: Duration,
    /// The capacity the NEXT transition into `ALARM` lands the target on, for a case that drives
    /// one — and `None` for the case that only watches, whose whole statement is that the
    /// capacity does not move.
    second: Option<i64>,
}

/// The `Authorization` header a call carries while the router authenticates nothing: the
/// credential scope, which is what names the target service and its Region.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0"
    )
}

/// One emulator: every service the production router assembles, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<aws_emulator_router::InMemoryEngine> =
        Arc::new(aws_emulator_router::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// One `awsJson` call that must succeed, answered with the parsed body.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target_prefix: &str,
    operation: &str,
    body: Value,
    case: &str,
) -> Value {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", credential_scope(signing_name))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = serde_json::from_slice(&payload)
        .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }));
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} {parsed}"
    );
    parsed
}

/// One Amazon ECS call.
async fn ecs(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    json_call(
        router,
        "ecs",
        "application/x-amz-json-1.1",
        "AmazonEC2ContainerServiceV20141113",
        operation,
        body,
        case,
    )
    .await
}

/// One Application Auto Scaling call.
async fn aas(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    json_call(
        router,
        "application-autoscaling",
        "application/x-amz-json-1.1",
        "AnyScaleFrontendService",
        operation,
        body,
        case,
    )
    .await
}

/// One CloudWatch call.
async fn cloudwatch(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    json_call(
        router,
        "monitoring",
        "application/x-amz-json-1.0",
        "GraniteServiceVersion20100801",
        operation,
        body,
        case,
    )
    .await
}

/// The three identity members of the `ecs` scalable target: "ecs:service:DesiredCount - The task
/// count of an ECS service" (`RegisterScalableTarget$ScalableDimension`).
fn target() -> Value {
    json!({
        "ServiceNamespace": "ecs",
        "ResourceId": format!("service/{CLUSTER}/{SERVICE}"),
        "ScalableDimension": "ecs:service:DesiredCount",
    })
}

/// The account id an instance identity document names, and the instance the capacity of each
/// case's cluster is registered for.
const ACCOUNT: &str = "000000000000";
const CAPACITY_INSTANCE_ID: &str = "i-0c0ffee0c0ffee0c0";

/// An EC2 instance identity document, as the container agent reads it from the instance
/// metadata service: it carries the `accountId` and the `instanceId` a registration supplies.
fn identity_document() -> String {
    json!({
        "accountId": ACCOUNT,
        "instanceId": CAPACITY_INSTANCE_ID,
        "region": REGION,
        "instanceType": "m5.large",
        "availabilityZone": format!("{REGION}a"),
    })
    .to_string()
}

/// Create the cluster, the task definition and the service whose `desiredCount` the policy
/// moves — and the capacity that cluster places its tasks on.
///
/// The container instance is part of the estate because a movement's activity ENDS when Amazon
/// ECS has realised the count it set, and a cluster with nothing to place a task on never does:
/// "the EC2 launch type runs your tasks on Amazon EC2 instances registered to your cluster". The
/// rule under test here is the alarm's, so the estate is one where the counts the policy sets
/// are realised.
async fn given_ecs_service(router: &MultiServiceRouter, case: &Case) {
    let name = case.case;
    ecs(router, "CreateCluster", json!({"clusterName": CLUSTER}), name).await;
    ecs(
        router,
        "RegisterContainerInstance",
        json!({
            "cluster": CLUSTER,
            "instanceIdentityDocument": identity_document(),
            // What a signature IS of cannot be checked without the key that produced it; this is
            // base64 text of the length a 2048-bit signature has.
            "instanceIdentityDocumentSignature": "ZXhhbXBsZQ".repeat(35),
        }),
        name,
    )
    .await;
    ecs(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "containerDefinitions": [
                {"name": "app", "image": "public.ecr.aws/nginx/nginx:latest", "memory": 128},
            ],
        }),
        name,
    )
    .await;
    ecs(
        router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": SERVICE,
            "taskDefinition": FAMILY,
            "launchType": "EC2",
            "desiredCount": case.starting,
        }),
        name,
    )
    .await;
}

/// Register the scalable target, put the step scaling policy and create the alarm whose
/// `AlarmActions` name it — the whole of the wiring a client attaches a step scaling policy by.
async fn given_policy_and_alarm(router: &MultiServiceRouter, case: &Case) {
    let name = case.case;
    let mut registration = target();
    registration["MinCapacity"] = json!(case.min);
    registration["MaxCapacity"] = json!(case.max);
    aas(router, "RegisterScalableTarget", registration, name).await;

    let mut step = json!({"ScalingAdjustment": case.adjustment});
    // "If the metric value is above the breach threshold, the lower bound is inclusive […]
    // Otherwise, it's exclusive" (`StepAdjustment$MetricIntervalLowerBound`): the bound the case
    // states is the one on its own side of the threshold.
    if case.above {
        step["MetricIntervalLowerBound"] = json!(0.0);
    } else {
        step["MetricIntervalUpperBound"] = json!(0.0);
    }
    let mut request = target();
    request["PolicyName"] = json!(POLICY);
    request["PolicyType"] = json!("StepScaling");
    request["StepScalingPolicyConfiguration"] = json!({
        "AdjustmentType": case.adjustment_type,
        "MetricAggregationType": "Maximum",
        "Cooldown": case.cooldown,
        "StepAdjustments": [step],
    });
    let put = aas(router, "PutScalingPolicy", request, name).await;
    let policy_arn = put["PolicyARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: expected a PolicyARN, got {put}"))
        .to_string();

    let comparison = if case.above {
        "GreaterThanThreshold"
    } else {
        "LessThanThreshold"
    };
    cloudwatch(
        router,
        "PutMetricAlarm",
        json!({
            "AlarmName": ALARM,
            "Namespace": METRIC_NAMESPACE,
            "MetricName": METRIC_NAME,
            "Statistic": "Maximum",
            "Period": ALARM_PERIOD,
            "EvaluationPeriods": 1,
            "DatapointsToAlarm": 1,
            "Threshold": THRESHOLD,
            "ComparisonOperator": comparison,
            "TreatMissingData": "notBreaching",
            "AlarmActions": [policy_arn],
        }),
        name,
    )
    .await;
}

/// Publish one datapoint on the side of the threshold the case's step covers, the way a client
/// under a load that does not let up keeps publishing the series its alarm grades: no
/// `Timestamp`, so the datapoint is stamped at the instant of the call.
async fn publish(router: &MultiServiceRouter, case: &Case) {
    let value = if case.above {
        THRESHOLD + BREACH
    } else {
        THRESHOLD - BREACH
    };
    cloudwatch(
        router,
        "PutMetricData",
        json!({
            "Namespace": METRIC_NAMESPACE,
            "MetricData": [{"MetricName": METRIC_NAME, "Value": value}],
        }),
        case.case,
    )
    .await;
}

/// The `desiredCount` Amazon ECS reports for the scaled service.
async fn desired_count(router: &MultiServiceRouter, case: &str) -> i64 {
    let described = ecs(
        router,
        "DescribeServices",
        json!({"cluster": CLUSTER, "services": [SERVICE]}),
        case,
    )
    .await;
    described["services"][0]["desiredCount"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a desiredCount, got {described}"))
}

/// Keep the breach alive and re-read the ECS service until its `desiredCount` reaches `wanted`,
/// answering what it last read.
async fn until_desired_count(router: &MultiServiceRouter, case: &Case, wanted: i64) -> i64 {
    let deadline = Instant::now() + BUDGET;
    loop {
        publish(router, case).await;
        let last = desired_count(router, case.case).await;
        if last == wanted || Instant::now() >= deadline {
            return last;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Keep the breach alive for the whole of `case.hold` and answer the `desiredCount` the ECS
/// service last reported — returning as soon as it LEAVES `held`, which is the movement a case
/// that expects none fails on.
async fn while_holding_alarm(router: &MultiServiceRouter, case: &Case, held: i64) -> i64 {
    let deadline = Instant::now() + case.hold;
    loop {
        publish(router, case).await;
        let last = desired_count(router, case.case).await;
        if last != held || Instant::now() >= deadline {
            return last;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// What the alarm reports now: its `StateValue` and the instant its state last CHANGED.
async fn alarm_state(router: &MultiServiceRouter, case: &str) -> (String, Value) {
    let described = cloudwatch(
        router,
        "DescribeAlarms",
        json!({"AlarmNames": [ALARM]}),
        case,
    )
    .await;
    let alarm = &described["MetricAlarms"][0];
    (
        alarm["StateValue"].as_str().unwrap_or_default().to_string(),
        alarm["StateTransitionedTimestamp"].clone(),
    )
}

/// Drive the alarm out of `ALARM` and let the series it is still breaching put it back, so its
/// state CHANGES into `ALARM` afresh — the edge that executes the actions its state names.
///
/// Answered with the instant of the new transition.
async fn given_fresh_transition(router: &MultiServiceRouter, case: &Case) -> Value {
    let name = case.case;
    cloudwatch(
        router,
        "SetAlarmState",
        json!({
            "AlarmName": ALARM,
            "StateValue": "OK",
            "StateReason": "the case lets the breach up",
        }),
        name,
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        publish(router, case).await;
        let (state, transitioned) = alarm_state(router, name).await;
        if state == "ALARM" {
            return transitioned;
        }
        assert!(
            Instant::now() < deadline,
            "case {name:?}: expected the still-breaching series to put {ALARM:?} back in ALARM, \
             it reports {state:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Every capacity MOVEMENT the target's log holds, oldest first.
///
/// A decision that moved no capacity reports why (`ScalingActivity$NotScaledReasons`), so the
/// movements are the activities that carry none: this is the log of what the invocations the
/// alarm raised really did to the resource.
async fn movements(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let mut request = target();
    request["IncludeNotScaledActivities"] = json!(true);
    let body = aas(router, "DescribeScalingActivities", request, case).await;
    let mut listed = body["ScalingActivities"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ScalingActivities list, got {body}"));
    listed.reverse();
    listed
        .into_iter()
        .filter(|activity| activity["NotScaledReasons"] == Value::Null)
        .collect()
}

/// The `Description` of each movement of the log, oldest first.
async fn movement_descriptions(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    movements(router, case)
        .await
        .iter()
        .map(|activity| {
            activity["Description"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a Description, got {activity}"))
                .to_string()
        })
        .collect()
}

/// What this service describes a movement to `capacity` as.
fn describes(capacity: i64) -> String {
    format!("Setting desired count to {capacity}.")
}

/// The movement of the log whose `Description` is `description` and which has ENDED, read again
/// until there is one; `None` where none ever ends.
async fn until_ended(router: &MultiServiceRouter, case: &Case, description: &str) -> Option<Value> {
    let deadline = Instant::now() + BUDGET;
    loop {
        publish(router, case).await;
        let ended = movements(router, case.case).await.into_iter().find(|moved| {
            moved["Description"] == json!(description) && moved["EndTime"] != Value::Null
        });
        if ended.is_some() || Instant::now() >= deadline {
            return ended;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Drive one case: the one movement its first transition invokes, the watch over which the
/// standing alarm invokes nothing, and the movement its next transition invokes.
async fn one_movement_per_transition(case: &Case) {
    let name = case.case;
    let router = emulator();
    given_ecs_service(&router, case).await;
    given_policy_and_alarm(&router, case).await;

    // The breach puts the alarm in `ALARM`, and the invocation that TRANSITION raises executes
    // the policy: one step adjustment, clamped into the registered window.
    let first = until_desired_count(&router, case, case.first).await;
    assert_eq!(
        first, case.first,
        "case {name:?}: expected the transition into ALARM to drive the ECS desiredCount to {}, \
         got {first:?}",
        case.first
    );
    let first_description = describes(case.first);
    until_ended(&router, case, &first_description)
        .await
        .unwrap_or_else(|| panic!("case {name:?}: expected the movement to reach an EndTime"));
    let (state, transitioned) = alarm_state(&router, name).await;
    assert_eq!(
        state, "ALARM",
        "case {name:?}: expected the alarm that invoked the policy to report ALARM, got {state:?}"
    );

    // And now nothing else happens. The metric goes on breaching and the alarm goes on standing
    // in `ALARM`, past the wait the policy asked for — and the capacity stays where the one
    // invocation left it, because no state change has invoked the policy again.
    let watched = while_holding_alarm(&router, case, case.first).await;
    assert_eq!(
        watched, case.first,
        "case {name:?}: expected the ECS desiredCount to stay at {} while the alarm held ALARM \
         past its policy's {}s cooldown, got {watched:?}",
        case.first, case.cooldown
    );
    let held_descriptions = movement_descriptions(&router, name).await;
    assert_eq!(
        held_descriptions,
        vec![first_description.clone()],
        "case {name:?}: expected the one movement the transition invoked and no other, got \
         {held_descriptions:?}"
    );

    // The same breach throughout: the alarm is still in `ALARM` and its state has not changed
    // since the movement, so nothing in the watch was an invocation of anything.
    let (held, still) = alarm_state(&router, name).await;
    assert_eq!(
        held, "ALARM",
        "case {name:?}: expected the alarm never to leave ALARM, got {held:?}"
    );
    assert_eq!(
        still, transitioned,
        "case {name:?}: expected the alarm's StateTransitionedTimestamp to be the one it \
         carried at the movement ({transitioned}), got {still}"
    );

    let Some(second) = case.second else {
        return;
    };
    // The next TRANSITION into `ALARM` is the next invocation, and it applies the adjustment to
    // the capacity the target holds by then.
    let moved_on = given_fresh_transition(&router, case).await;
    assert_ne!(
        moved_on, transitioned,
        "case {name:?}: expected the fresh breach to be a new transition, got the instant the \
         first one carried ({transitioned})"
    );
    let reached = until_desired_count(&router, case, second).await;
    assert_eq!(
        reached, second,
        "case {name:?}: expected the next transition into ALARM to drive the ECS desiredCount \
         to {second}, got {reached:?}"
    );

    // Two movements, in the order they happened, each naming the capacity it set — one per
    // transition and no more.
    let descriptions = movement_descriptions(&router, name).await;
    assert_eq!(
        descriptions,
        vec![first_description, describes(second)],
        "case {name:?}: expected one movement per transition, got {descriptions:?}"
    );
    // The cause of a movement an alarm invoked names that alarm and the policy it invoked.
    let expected_cause = format!("monitor alarm {ALARM} in state ALARM triggered policy {POLICY}");
    let second_activity = movements(&router, name).await.remove(1);
    assert_eq!(
        second_activity["Cause"],
        json!(expected_cause),
        "case {name:?}: expected Cause {expected_cause:?}, got {second_activity}"
    );
}

/// A policy that asks for NO wait at all, watched while its alarm holds `ALARM` for far longer
/// than any wait it could have asked for: with no cooldown to withhold anything, a second
/// movement could only come from a second invocation — and the standing state raises none.
#[tokio::test]
async fn a_policy_without_a_cooldown_moves_once_while_its_alarm_holds_alarm() {
    one_movement_per_transition(&Case {
        case: "one task per transition, no cooldown",
        starting: 1,
        min: 1,
        max: 10,
        adjustment_type: "ChangeInCapacity",
        adjustment: 1,
        cooldown: 0,
        above: true,
        first: 2,
        hold: Duration::from_secs(65),
        second: None,
    })
    .await;
}

/// The adjustment interpreted as a PERCENTAGE, and a wait that is really waited out inside the
/// watch: the capacity still holds, and the next transition applies the percentage to the
/// capacity it then finds.
#[tokio::test]
async fn a_percent_change_step_holds_past_its_cooldown_and_moves_on_the_next_transition() {
    one_movement_per_transition(&Case {
        case: "a percentage of the capacity each transition finds",
        starting: 2,
        min: 1,
        max: 20,
        adjustment_type: "PercentChangeInCapacity",
        adjustment: 100,
        cooldown: 30,
        above: true,
        first: 4,
        hold: Duration::from_secs(45),
        second: Some(8),
    })
    .await;
}

/// The other direction: a breach BELOW the threshold removes capacity once per transition, and
/// the capacity holds between them.
#[tokio::test]
async fn a_scale_in_step_removes_capacity_once_per_transition() {
    one_movement_per_transition(&Case {
        case: "one task removed per transition toward the floor",
        starting: 4,
        min: 1,
        max: 10,
        adjustment_type: "ChangeInCapacity",
        adjustment: -1,
        cooldown: 5,
        above: false,
        first: 3,
        hold: Duration::from_secs(20),
        second: Some(2),
    })
    .await;
}
