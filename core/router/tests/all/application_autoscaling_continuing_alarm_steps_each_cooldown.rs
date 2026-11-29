// SPDX-License-Identifier: CC0-1.0

//! A step scaling policy whose alarm STAYS in `ALARM` goes on scaling, one step per cooldown.
//!
//! RULE: a CloudWatch alarm raises the actions its state names for as long as it HOLDS that
//! state, and not only at the instant it moved there — so a scaling policy an alarm's
//! `AlarmActions` name is invoked again and again while the breach lasts. What bounds what
//! those invocations do is the policy's own wait, "the amount of time, in seconds, to wait for
//! a previous scaling activity to take effect" (`StepScalingPolicyConfiguration$Cooldown`): an
//! invocation raised inside that wait adds nothing beyond the movement it is a wait on, and the
//! first invocation after it applies the step adjustment again to the capacity the target holds
//! then, clamped into the registered `MinCapacity`/`MaxCapacity`. So a breach that does not let
//! up keeps moving the capacity, one adjustment per cooldown, until a bound of the window stops
//! it — and every movement is recorded as a scaling activity whose `Cause` names the alarm that
//! invoked the policy.
//!
//! Why this suite is here rather than beside one service's own: the chain spans three services
//! over one engine — CloudWatch holds the alarm and grades the datapoints that keep it
//! breaching, Application Auto Scaling decides and records the movements, and Amazon ECS holds
//! the `desiredCount` they move — which is what `build_router` assembles.
//!
//! The cases differ along what the rule generalises over: how the adjustment is interpreted
//! (`ChangeInCapacity` and `PercentChangeInCapacity`), its magnitude, its DIRECTION (a scale out
//! and a scale in), whether the policy asks for a wait at all or for one that is really waited
//! out, and which bound of the registered window the climb is heading for. Each case runs the
//! same climb ([`climbs_one_step_per_cooldown`]) and is its own test, so the cases wait for
//! their alarms side by side.
//!
//! What makes this a statement about a CONTINUING alarm rather than about a new breach: the
//! alarm's own `StateTransitionedTimestamp` — "the timestamp of the last change to the alarm's
//! StateValue" (`MetricAlarm$StateTransitionedTimestamp`) — is read after the first step and
//! again after the second, and it is the SAME instant. The alarm never left `ALARM`, so the
//! second movement was invoked by the state it was holding.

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

/// How long a poll keeps looking for the capacity it is waiting for.
///
/// Generous: every leg is owed by a clock — the alarm's evaluation, the invocation its state
/// goes on raising, the execution that follows and the activity it records — and each poll stops
/// the instant its own condition holds, so the deadline only turns a failure into a failure
/// rather than a hang. Nothing in the emulator is waited out by sleeping for it.
const BUDGET: Duration = Duration::from_secs(240);

/// One case: the window the target is registered with, the capacity the ECS service starts at,
/// the policy that is invoked, and the two capacities the successive invocations have to drive
/// it through.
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
    /// The capacity the first invocation lands on, and the capacity the first invocation after
    /// the cooldown has elapsed lands on.
    first: i64,
    second: i64,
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

/// Create the cluster, the task definition and the service whose `desiredCount` the policy
/// moves.
async fn given_ecs_service(router: &MultiServiceRouter, case: &Case) {
    let name = case.case;
    ecs(router, "CreateCluster", json!({"clusterName": CLUSTER}), name).await;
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

/// Every capacity MOVEMENT the target's log holds, oldest first.
///
/// A decision that moved no capacity reports why (`ScalingActivity$NotScaledReasons`), so the
/// movements are the activities that carry none: this is the log of what the successive
/// invocations really did to the resource.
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

/// The whole climb one case describes.
async fn climbs_one_step_per_cooldown(case: &Case) {
    let name = case.case;
    let router = emulator();
    given_ecs_service(&router, case).await;
    given_policy_and_alarm(&router, case).await;

    // The breach puts the alarm in `ALARM`, and the invocation that state raises executes the
    // policy: one step adjustment, clamped into the registered window.
    let first = until_desired_count(&router, case, case.first).await;
    assert_eq!(
        first, case.first,
        "case {name:?}: expected the first invocation to drive the ECS desiredCount to {}, \
         got {first:?}",
        case.first
    );
    let first_description = format!("Setting desired count to {}.", case.first);
    let settled = until_ended(&router, case, &first_description)
        .await
        .unwrap_or_else(|| {
            panic!("case {name:?}: expected the first movement to reach an EndTime")
        });
    let first_end = settled["EndTime"].as_f64().unwrap_or_else(|| {
        panic!("case {name:?}: expected an EndTime to be a timestamp, got {settled}")
    });
    let (state, transitioned) = alarm_state(&router, name).await;
    assert_eq!(
        state, "ALARM",
        "case {name:?}: expected the alarm that invoked the policy to report ALARM, got {state:?}"
    );

    // And the climb goes on. The metric keeps breaching, the alarm never leaves `ALARM`, and the
    // first invocation after the policy's wait has elapsed applies the step again — to the
    // capacity the target holds by then.
    let second = until_desired_count(&router, case, case.second).await;
    assert_eq!(
        second, case.second,
        "case {name:?}: expected the continuing alarm to drive the ECS desiredCount on to {} \
         once the {}s cooldown had elapsed, got {second:?}",
        case.second, case.cooldown
    );

    // The same breach throughout: the alarm is still in `ALARM` and its state has not changed
    // since the first step, so what invoked the second movement is the state it was HOLDING.
    let (held, still) = alarm_state(&router, name).await;
    assert_eq!(
        held, "ALARM",
        "case {name:?}: expected the alarm never to leave ALARM, got {held:?}"
    );
    assert_eq!(
        still, transitioned,
        "case {name:?}: expected the alarm's StateTransitionedTimestamp to be the one it \
         carried at the first step ({transitioned}), got {still}"
    );

    // Two movements, in the order they happened, each naming the capacity it set — and the
    // second one started no earlier than one cooldown after the first had taken effect, which is
    // the wait the policy asked for.
    let moved = movements(&router, name).await;
    let descriptions: Vec<String> = moved
        .iter()
        .map(|activity| {
            activity["Description"]
                .as_str()
                .unwrap_or_else(|| panic!("case {name:?}: expected a Description, got {activity}"))
                .to_string()
        })
        .collect();
    assert_eq!(
        descriptions,
        vec![
            first_description.clone(),
            format!("Setting desired count to {}.", case.second),
        ],
        "case {name:?}: expected the two movements the climb made, got {descriptions:?}"
    );
    let second_activity = &moved[1];
    let second_start = second_activity["StartTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {name:?}: expected a StartTime, got {second_activity}"));
    let cooldown = f64::from(case.cooldown);
    assert!(
        second_start >= first_end + cooldown,
        "case {name:?}: expected the second movement to start at or after the first movement's \
         EndTime {first_end} plus the {cooldown}s cooldown, got {second_start}"
    );
    // The cause of a movement an alarm invoked names that alarm and the policy it invoked.
    let expected_cause = format!("monitor alarm {ALARM} in state ALARM triggered policy {POLICY}");
    assert_eq!(
        second_activity["Cause"],
        json!(expected_cause),
        "case {name:?}: expected Cause {expected_cause:?}, got {second_activity}"
    );
}

/// One task per invocation, with no wait at all between them, heading for the ceiling.
#[tokio::test]
async fn a_change_in_capacity_step_climbs_while_the_alarm_holds_alarm() {
    climbs_one_step_per_cooldown(&Case {
        case: "one task per invocation to the ceiling",
        starting: 1,
        min: 1,
        max: 3,
        adjustment_type: "ChangeInCapacity",
        adjustment: 1,
        cooldown: 0,
        above: true,
        first: 2,
        second: 3,
    })
    .await;
}

/// A larger step, and a wait that is really waited out before the next invocation applies one.
#[tokio::test]
async fn a_two_task_step_adds_the_next_one_only_after_its_cooldown() {
    climbs_one_step_per_cooldown(&Case {
        case: "two tasks per invocation, one cooldown apart",
        starting: 1,
        min: 1,
        max: 10,
        adjustment_type: "ChangeInCapacity",
        adjustment: 2,
        cooldown: 30,
        above: true,
        first: 3,
        second: 5,
    })
    .await;
}

/// The other direction: a breach BELOW the threshold goes on removing capacity.
#[tokio::test]
async fn a_scale_in_step_keeps_removing_while_the_alarm_holds_alarm() {
    climbs_one_step_per_cooldown(&Case {
        case: "one task removed per invocation toward the floor",
        starting: 4,
        min: 1,
        max: 10,
        adjustment_type: "ChangeInCapacity",
        adjustment: -1,
        cooldown: 0,
        above: false,
        first: 3,
        second: 2,
    })
    .await;
}

/// The adjustment interpreted as a PERCENTAGE: each invocation applies it to the capacity it
/// finds, so the climb compounds rather than repeating one unit count.
#[tokio::test]
async fn a_percent_change_step_climbs_from_the_capacity_each_invocation_finds() {
    climbs_one_step_per_cooldown(&Case {
        case: "a percentage of the capacity each invocation finds",
        starting: 2,
        min: 1,
        max: 20,
        adjustment_type: "PercentChangeInCapacity",
        adjustment: 100,
        cooldown: 0,
        above: true,
        first: 4,
        second: 8,
    })
    .await;
}
