// SPDX-License-Identifier: CC0-1.0

//! The scaling ACTIVITY an alarm-driven policy invocation leaves behind, read back through
//! `DescribeScalingActivities`.
//!
//! RULE: an invocation of an alarm-driven scaling policy that moves a scalable target's capacity
//! appends TWO scaling activities to that target's history — the capacity-sizing record of the
//! movement it issued, and the record of the INVOCATION itself — each carrying every member the
//! model requires of a `ScalingActivity`: `ActivityId`, the `ServiceNamespace`, `ResourceId` and
//! `ScalableDimension` of the target it moved, a `Description` ("a simple description of what
//! action the scaling activity intends to accomplish", the fixed sentence "Setting desired count
//! to <N>." for an ECS service's task count, and for the invocation record the fixed text that
//! names the trigger instead), a `Cause` ("a simple description of what caused the
//! scaling activity to happen") naming the invoking alarm, the state that invoked it and the
//! policy, and a `StartTime` ("the Unix timestamp for when the scaling activity began") — and
//! settling with a terminal `ScalingActivityStatusCode` and an `EndTime` ("the Unix timestamp for
//! when the scaling activity ended") at or after that `StartTime`: the movement once the service
//! that owns the scaled resource holds the capacity it set, and the invocation as soon as the
//! capacity change is issued, which this service does by itself.
//! `DescribeScalingActivities` serves that
//! activity for every filter form that selects the target — the namespace alone, the namespace
//! and the resource, and the namespace, the resource and the dimension — and whatever
//! `IncludeNotScaledActivities` says, which "specifies whether to include activities that aren't
//! scaled" and so only ever ADDS entries.
//!
//! The rows differ along what the rule generalises over: the `AdjustmentType` the policy states
//! its step in, the DIRECTION the movement goes, the magnitude of the step, and whether the
//! capacity the step asked for landed inside the registered window or was held at its ceiling.
//! The capacities and the step sizes are inputs; what every row asserts is the record the
//! invocation left.
//!
//! Why this suite is here rather than beside one service's own: the chain spans three services
//! over one engine — Amazon ECS holds the service whose task count is scaled, CloudWatch holds
//! the alarm whose `AlarmActions` name the policy, and Application Auto Scaling decides the
//! movement and records the activity — which is what `build_router` assembles.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The account the container instance's identity document is read for, which is the account every
/// emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The ECS cluster, task-definition family, container and service every row creates. Each row
/// builds its own emulator, so the names are the same from row to row.
const CLUSTER: &str = "activityhistory";
const FAMILY: &str = "activityhistoryfamily";
const CONTAINER: &str = "app";
const SERVICE: &str = "web";

/// The namespace and dimension the target is registered in: "ecs:service:DesiredCount — The task
/// count of an ECS service" (`RegisterScalableTarget$ScalableDimension`).
const NAMESPACE: &str = "ecs";
const DIMENSION: &str = "ecs:service:DesiredCount";

/// The policy every row puts, and the alarm whose `AlarmActions` name it.
const POLICY: &str = "record-the-activity";
const ALARM: &str = "record-the-activity-alarm";

/// The metric the alarm watches, in a customer namespace so it is one a client could publish
/// itself, and the threshold a step's interval is a difference from. Nothing is published for it:
/// each row drives its alarm into `ALARM` directly, which is how a client breaches one without a
/// datapoint.
const METRIC_NAMESPACE: &str = "Emulator/ActivityHistory";
const METRIC_NAME: &str = "Load";
const THRESHOLD: f64 = 50.0;

/// The alarm's evaluation cadence, in seconds.
const ALARM_PERIOD: i64 = 10;

/// The wait the policy asks for, in seconds: "the amount of time, in seconds, to wait for a
/// previous scaling activity to take effect" (`StepScalingPolicyConfiguration$Cooldown`). Far
/// longer than a row lives, so the one movement each row drives is the only one its log can hold
/// — whatever a later invocation of the same still-breaching alarm would be given.
const COOLDOWN: i64 = 900;

/// The state the alarm invokes its actions in: "the actions to execute when this alarm transitions
/// to the ALARM state from any other state" (`PutMetricAlarmInput$AlarmActions`).
const ALARM_STATE: &str = "ALARM";

/// The terminal `ScalingActivityStatusCode` of a movement whose capacity the owning service took
/// on, out of that enum's own values [Pending, InProgress, Successful, Overridden, Unfulfilled,
/// Failed].
const SUCCESSFUL: &str = "Successful";

/// How often a poll re-reads, and how long it keeps trying.
///
/// Generous: the movement and the fulfilment that ends its activity are each owed by a clock, and
/// the poll stops the instant its own condition holds, so the deadline only turns a failure into a
/// failure rather than a hang. Nothing is waited out by sleeping for it.
const POLL: Duration = Duration::from_millis(200);
const BUDGET: Duration = Duration::from_secs(60);

/// One row: the window the target is registered with, the count the service starts at, the step
/// the policy takes and the capacity those come to.
struct Row {
    case: &'static str,
    /// The `desiredCount` the service is created with, inside the registered window.
    starting: i64,
    min: i64,
    max: i64,
    /// The policy's `AdjustmentType`, one of the model's own `AdjustmentType` values.
    adjustment_type: &'static str,
    /// The `ScalingAdjustment` of the policy's single step, read as that adjustment type states
    /// it.
    adjustment: i64,
    /// Whether the step covers the interval ABOVE the alarm's threshold, which is also the side
    /// the alarm's comparison breaches on.
    above: bool,
    /// The capacity the movement lands on, which is what its activity's `Description` names.
    scaled: i64,
}

/// The rows: one per shape of step the rule has to hold over.
const ROWS: &[Row] = &[
    Row {
        // The recorded shape: one task added inside a window of one to three.
        case: "a change in capacity that adds one task",
        starting: 1,
        min: 1,
        max: 3,
        adjustment_type: "ChangeInCapacity",
        adjustment: 1,
        above: true,
        scaled: 2,
    },
    Row {
        case: "a change in capacity that removes two tasks",
        starting: 5,
        min: 1,
        max: 8,
        adjustment_type: "ChangeInCapacity",
        adjustment: -2,
        above: false,
        scaled: 3,
    },
    Row {
        // "ExactCapacity — Change the desired capacity of the resource to the specified value."
        case: "an exact capacity above the count the service holds",
        starting: 2,
        min: 1,
        max: 6,
        adjustment_type: "ExactCapacity",
        adjustment: 5,
        above: true,
        scaled: 5,
    },
    Row {
        case: "a percentage that doubles the count",
        starting: 3,
        min: 1,
        max: 9,
        adjustment_type: "PercentChangeInCapacity",
        adjustment: 100,
        above: true,
        scaled: 6,
    },
    Row {
        // A step that asks PAST the registered ceiling still moves capacity — at the bound — so
        // it is still one activity naming the capacity it set.
        case: "a step the registered ceiling holds",
        starting: 2,
        min: 1,
        max: 3,
        adjustment_type: "ChangeInCapacity",
        adjustment: 4,
        above: true,
        scaled: 3,
    },
];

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

/// One `awsJson1_1` call that must succeed, answered with the parsed body.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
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
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", credential_scope(signing_name))
        .body(Bytes::from(body.to_string().into_bytes()))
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
        "AnyScaleFrontendService",
        operation,
        body,
        case,
    )
    .await
}

/// One CloudWatch call.
async fn cloudwatch(
    router: &MultiServiceRouter,
    operation: &str,
    body: Value,
    case: &str,
) -> Value {
    json_call(
        router,
        "monitoring",
        "GraniteServiceVersion20100801",
        operation,
        body,
        case,
    )
    .await
}

/// The `ResourceId` an `ecs:service:DesiredCount` target names the service by: "the resource type
/// is service and the unique identifier is the cluster name and service name"
/// (`DescribeScalingActivities$ResourceId`).
fn resource_id() -> String {
    format!("service/{CLUSTER}/{SERVICE}")
}

/// The three identity members of the scalable target each row scales.
fn target() -> Value {
    json!({
        "ServiceNamespace": NAMESPACE,
        "ResourceId": resource_id(),
        "ScalableDimension": DIMENSION,
    })
}

/// Build the estate one row scales: the cluster, a container instance registered into it, the
/// revision its tasks run and the service created at the row's starting count.
async fn given_estate(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    ecs(router, "CreateCluster", json!({"clusterName": CLUSTER}), case).await;
    ecs(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": "public.ecr.aws/nginx/nginx:latest",
                "memory": 128,
            }],
        }),
        case,
    )
    .await;
    // "The EC2 launch type runs your tasks on Amazon EC2 instances registered to your cluster",
    // so the cluster is given one to place them on, the way the container agent registers it.
    let identity_document = json!({
        "instanceId": "i-0c0ffee0c0ffee0c0",
        "region": REGION,
        "accountId": ACCOUNT,
        "imageId": "ami-0abcdef1234567890",
        "instanceType": "m5.large",
        "availabilityZone": format!("{REGION}a"),
    })
    .to_string();
    ecs(
        router,
        "RegisterContainerInstance",
        json!({
            "cluster": CLUSTER,
            "instanceIdentityDocument": identity_document,
            // What a signature IS of cannot be checked without the key that produced it; this is
            // base64 text of the length a 2048-bit signature has.
            "instanceIdentityDocumentSignature": "ZXhhbXBsZQ".repeat(35),
        }),
        case,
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
            "desiredCount": row.starting,
        }),
        case,
    )
    .await;
}

/// Register the scalable target, put the row's step scaling policy and create the alarm whose
/// `AlarmActions` name it — then drive that alarm into `ALARM`, which is the invocation.
async fn given_invocation(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let mut registration = target();
    registration["MinCapacity"] = json!(row.min);
    registration["MaxCapacity"] = json!(row.max);
    aas(router, "RegisterScalableTarget", registration, case).await;

    // "If the metric value is above the breach threshold, the lower bound is inclusive […]
    // Otherwise, it's exclusive": the step of a breach above the threshold is an interval of the
    // difference upwards from it, and one below it of the difference downwards.
    let step = if row.above {
        json!({"MetricIntervalLowerBound": 0.0, "ScalingAdjustment": row.adjustment})
    } else {
        json!({"MetricIntervalUpperBound": 0.0, "ScalingAdjustment": row.adjustment})
    };
    let mut request = target();
    request["PolicyName"] = json!(POLICY);
    request["PolicyType"] = json!("StepScaling");
    request["StepScalingPolicyConfiguration"] = json!({
        "AdjustmentType": row.adjustment_type,
        "MetricAggregationType": "Maximum",
        "Cooldown": COOLDOWN,
        "StepAdjustments": [step],
    });
    let put = aas(router, "PutScalingPolicy", request, case).await;
    let policy_arn = put["PolicyARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a PolicyARN, got {put}"))
        .to_string();

    let comparison = if row.above {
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
        case,
    )
    .await;
    cloudwatch(
        router,
        "SetAlarmState",
        json!({
            "AlarmName": ALARM,
            "StateValue": ALARM_STATE,
            "StateReason": "the load this suite drives the policy with",
        }),
        case,
    )
    .await;
}

/// The scaling activities `request` selects, newest first.
async fn activities(router: &MultiServiceRouter, request: Value, case: &str) -> Vec<Value> {
    let body = aas(router, "DescribeScalingActivities", request, case).await;
    body["ScalingActivities"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ScalingActivities list, got {body}"))
}

/// The whole log of the row's target, not-scaled activities included.
async fn whole_log(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let mut request = target();
    request["IncludeNotScaledActivities"] = json!(true);
    activities(router, request, case).await
}

/// Re-read the log until it holds an activity with `description` that has ENDED, answering it
/// beside the whole log — so a row whose invocation records nothing fails on what it last read.
async fn until_ended(
    router: &MultiServiceRouter,
    case: &str,
    description: &str,
) -> (Option<Value>, Vec<Value>) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let listed = whole_log(router, case).await;
        let ended = listed
            .iter()
            .find(|activity| {
                activity["Description"] == json!(description) && activity["EndTime"] != Value::Null
            })
            .cloned();
        if ended.is_some() || Instant::now() >= deadline {
            return (ended, listed);
        }
        tokio::time::sleep(POLL).await;
    }
}

/// The `desiredCount` Amazon ECS reports for the row's service: the capacity the dimension scales.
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

/// The activities of the log that SCALED — the ones a caller sees without asking for the rest.
fn scaled_only(log: &[Value]) -> Vec<Value> {
    log.iter()
        .filter(|activity| {
            activity["NotScaledReasons"]
                .as_array()
                .is_none_or(|reasons| reasons.is_empty())
        })
        .cloned()
        .collect()
}

/// The `Description` of the activity that records the INVOCATION an alarm breach raised on a
/// policy: the record of the invocation itself, which names the trigger rather than a capacity.
const POLICY_INVOCATION_DESCRIPTION: &str = "Attempting to scale due to alarm triggered";

/// The activities of `log` that are capacity MOVEMENTS: the ones that are not the record of an
/// invocation ([`POLICY_INVOCATION_DESCRIPTION`]).
fn movements_only(log: &[Value]) -> Vec<Value> {
    log.iter()
        .filter(|activity| activity["Description"] != json!(POLICY_INVOCATION_DESCRIPTION))
        .cloned()
        .collect()
}

/// Drive ONE row end to end and assert the rule on it.
async fn invocation_records_its_activity(row: &Row) {
    let case = row.case;
    let router = emulator();
    given_estate(&router, row).await;

    // Before the invocation the service holds the count it was created with, and its log is
    // empty: a registration inside the window moves nothing.
    let held = desired_count(&router, case).await;
    assert_eq!(
        held, row.starting,
        "case {case:?}: expected the created service to hold {} task(s), got {held}",
        row.starting
    );

    given_invocation(&router, row).await;

    let description = format!("Setting desired count to {}.", row.scaled);
    let (ended, listed) = until_ended(&router, case, &description).await;
    let activity = ended.unwrap_or_else(|| {
        panic!("case {case:?}: expected the activity {description:?} to reach an EndTime, got {listed:?}")
    });

    // The members the model REQUIRES of a `ScalingActivity`, each naming what this movement was
    // of: the target it moved, the action it took and what caused it.
    let activity_id = activity["ActivityId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an ActivityId, got {activity}"))
        .to_string();
    assert!(
        !activity_id.is_empty(),
        "case {case:?}: expected a non-empty ActivityId, got {activity}"
    );
    assert_eq!(
        activity["ServiceNamespace"],
        json!(NAMESPACE),
        "case {case:?}: expected the activity to name the target's namespace, got {activity}"
    );
    assert_eq!(
        activity["ResourceId"],
        json!(resource_id()),
        "case {case:?}: expected the activity to name the resource it moved, got {activity}"
    );
    assert_eq!(
        activity["ScalableDimension"],
        json!(DIMENSION),
        "case {case:?}: expected the activity to name the dimension it scaled, got {activity}"
    );
    let cause = activity["Cause"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a Cause, got {activity}"))
        .to_string();
    for named in [ALARM, ALARM_STATE, POLICY] {
        assert!(
            cause.contains(named),
            "case {case:?}: expected the Cause to name {named:?}, got {cause:?}"
        );
    }
    let start = activity["StartTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a StartTime, got {activity}"));
    let end = activity["EndTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected an EndTime, got {activity}"));
    assert!(
        end >= start,
        "case {case:?}: expected EndTime {end} at or after StartTime {start}, got {activity}"
    );
    assert_eq!(
        activity["StatusCode"],
        json!(SUCCESSFUL),
        "case {case:?}: expected a fulfilled movement to report {SUCCESSFUL}, got {activity}"
    );
    assert_eq!(
        activity["NotScaledReasons"],
        Value::Null,
        "case {case:?}: expected an activity that scaled to carry no NotScaledReasons, got \
         {activity}"
    );

    // ONE invocation, one movement: the log holds exactly one activity that scaled and moved
    // capacity, the record of the invocation that issued it beside that, and the capacity the
    // movement says it set is the capacity the owning service holds.
    let log = whole_log(&router, case).await;
    let scaled = scaled_only(&log);
    let movements = movements_only(&scaled);
    assert_eq!(
        movements.len(),
        1,
        "case {case:?}: expected exactly one activity that scaled and moved capacity, got \
         {scaled:?}"
    );
    let invocations: Vec<Value> = scaled
        .iter()
        .filter(|activity| activity["Description"] == json!(POLICY_INVOCATION_DESCRIPTION))
        .cloned()
        .collect();
    assert_eq!(
        invocations.len(),
        1,
        "case {case:?}: expected the record of the one invocation beside it, got {scaled:?}"
    );
    let invocation = &invocations[0];
    assert_eq!(
        invocation["StatusCode"],
        json!(SUCCESSFUL),
        "case {case:?}: expected the invocation that issued the change to report {SUCCESSFUL}, \
         got {invocation}"
    );
    let invocation_start = invocation["StartTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a StartTime, got {invocation}"));
    let invocation_end = invocation["EndTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected an EndTime, got {invocation}"));
    assert!(
        invocation_end >= invocation_start,
        "case {case:?}: expected EndTime {invocation_end} at or after StartTime \
         {invocation_start}, got {invocation}"
    );
    assert_eq!(
        invocation["Cause"],
        json!(cause),
        "case {case:?}: expected the invocation to report the same Cause as the movement it \
         issued, got {invocation}"
    );
    let moved = desired_count(&router, case).await;
    assert_eq!(
        moved, row.scaled,
        "case {case:?}: expected Amazon ECS to hold the {} task(s) the activity set, got {moved}",
        row.scaled
    );

    // Every filter form that selects the target serves that activity, under both values of the
    // flag that only ever ADDS the activities which were not scaled.
    let namespace_only = json!({"ServiceNamespace": NAMESPACE});
    let with_resource = json!({"ServiceNamespace": NAMESPACE, "ResourceId": resource_id()});
    for filter in [namespace_only, with_resource, target()] {
        for include in [false, true] {
            let mut request = filter.clone();
            request["IncludeNotScaledActivities"] = json!(include);
            let served = activities(&router, request, case).await;
            assert!(
                served
                    .iter()
                    .any(|listed| listed["ActivityId"] == json!(activity_id)),
                "case {case:?}: expected {filter} with IncludeNotScaledActivities {include} to \
                 serve the activity {activity_id:?}, got {served:?}"
            );
        }
    }

    // And reading the log leaves the next reader the same answer.
    let again = whole_log(&router, case).await;
    let once_more = whole_log(&router, case).await;
    assert_eq!(
        again, once_more,
        "case {case:?}: expected a second read of the log to answer identically, got {once_more:?}"
    );
}

#[tokio::test]
async fn every_alarm_invocation_that_moves_capacity_records_one_settled_activity() {
    for row in ROWS {
        invocation_records_its_activity(row).await;
    }
}
