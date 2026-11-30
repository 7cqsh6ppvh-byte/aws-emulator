// SPDX-License-Identifier: CC0-1.0

//! An alarm state transition reaching a LAMBDA FUNCTION, both ways a client wires it, end to end
//! over the whole mounted service set — the one `core/router/src/lib.rs` assembles for the binary.
//!
//! The RULE asserted here, in one sentence: **every change of an alarm's state, whatever kind of
//! alarm made it (a metric alarm or a composite alarm over such children), both executes the
//! actions configured for the state it moved to — "the actions to execute when this alarm
//! transitions to the ALARM state" (`PutMetricAlarmInput$AlarmActions`, and the same member of
//! `PutCompositeAlarm`), so an action naming a function invokes THAT function with the transition
//! under `alarmData` — and publishes that transition onto the account's default event bus as
//! `source` `aws.cloudwatch` / `detail-type` `CloudWatch Alarm State Change`, naming the alarm in
//! the event's `resources` and its `detail`, so a rule matching it hands the transition to its own
//! function target; and in BOTH paths the invocation is made as the invoking service's own
//! principal, so the TARGET's resource-based policy is the only document in force over it — a
//! function granting that principal `lambda:InvokeFunction` runs and a function granting it
//! nothing is not invoked at all.**
//!
//! That is the whole of what makes alarm-driven automation work: a remediation function wired to
//! an alarm has to RUN when the alarm fires, and the client's only evidence that it did is what
//! the run left in the function's own log group ("by default, Lambda functions send logs to a
//! default log group named `/aws/lambda/<function name>`", `LoggingConfig$LogGroup`) — which is
//! where every observation below is made. A positive path that never fires also makes its negative
//! leg vacuous: a function granting nothing has to be refused for a reason, not because nothing was
//! ever dispatched.
//!
//! Five services have to agree for it to hold — CloudFormation archives each inline handler into a
//! deployment package this emulator can run, IAM answers for the execution role a run's own log
//! delivery is judged against, CloudWatch evaluates the alarms and dispatches both the action and
//! the event, EventBridge matches the published event and hands its target over, AWS Lambda decides
//! each invocation against that function's policy and then runs it, and CloudWatch Logs holds what
//! the run printed — so the suite lives here rather than in any one crate. What the crate-local
//! suites pin and this one does not repeat:
//! `services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801/tests/all/lambda_alarm_actions.rs`
//! pins the policy decision over a table of grant FORMS for a metric alarm's own action, and
//! `core/router/tests/all/events_lambda_target_resource_policy.rs` the same decision for an
//! EventBridge target. What only this suite reaches is the two dispatch paths of ONE service,
//! driven from alarms of both kinds in one wave, so a path that delivers nothing cannot hide behind
//! the other.
//!
//! The rows differ along what the rule generalises over: WHICH path carries the transition (the
//! alarm's own action list, or a rule on the published state change), WHAT kind of alarm
//! transitioned (a metric alarm a caller drives, a composite alarm whose rule a driven child makes
//! true), and whether the target function's own document admits the invocation. Each refused row is
//! the control of the granted rows of its own path.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{elements, form_encode};

/// The Region every request below is signed for: the one the shared stack-settling helper signs
/// its own reads for.
const REGION: &str = "us-east-1";

/// The `StackStatus` the one deployment must reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The awsQuery API version AWS CloudFormation declares.
const CLOUDFORMATION_API_VERSION: &str = "2010-05-15";

/// CloudWatch's `X-Amz-Target` prefix and its signing name (`sigv4Name: monitoring`).
const CLOUDWATCH_TARGET: &str = "GraniteServiceVersion20100801";
/// See [`CLOUDWATCH_TARGET`].
const CLOUDWATCH_SIGNING_NAME: &str = "monitoring";

/// EventBridge's `X-Amz-Target` prefix and its signing name.
const EVENTS_TARGET: &str = "AWSEvents";
/// See [`EVENTS_TARGET`].
const EVENTS_SIGNING_NAME: &str = "events";

/// CloudWatch Logs' `X-Amz-Target` prefix and its signing name.
const LOGS_TARGET: &str = "Logs_20140328";
/// See [`LOGS_TARGET`].
const LOGS_SIGNING_NAME: &str = "logs";

/// The `source` and the `detail-type` an alarm state change is published under, written as the
/// literals a client's own rule has to match rather than read from a service crate's constants.
const EVENT_SOURCE: &str = "aws.cloudwatch";
/// See [`EVENT_SOURCE`].
const STATE_CHANGE_DETAIL_TYPE: &str = "CloudWatch Alarm State Change";

/// The principal AWS has a client grant a Lambda ALARM ACTION to, the principal EventBridge hands
/// a resource-policy-governed target over as, and the IAM action an invocation performs — which is
/// what either grant has to name ("Actions defined by AWS Lambda", IAM Service Authorization
/// Reference).
const ALARM_ACTION_PRINCIPAL: &str = "lambda.alarms.cloudwatch.amazonaws.com";
/// See [`ALARM_ACTION_PRINCIPAL`].
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
/// See [`ALARM_ACTION_PRINCIPAL`].
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The prefix of a function's default log group, which is where every observation is made.
const DEFAULT_GROUP_PREFIX: &str = "/aws/lambda/";

/// The error shape `FilterLogEvents` answers for a log group CloudWatch Logs holds nothing
/// under, which is what the group of a function nothing ever invoked resolves to — the ONLY
/// refusal a read of such a group is allowed to answer.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The one stack this suite deploys, and the prefix every name it uses takes from it.
const STACK: &str = "cw-alarm-lambda-paths";

/// The execution role the template declares, named so the run's own log delivery is granted.
const ROLE: &str = "cw-alarm-lambda-paths-role";

/// The namespace every alarm below watches. Nothing is ever published into it, so no alarm moves
/// except where a caller drives it.
const NAMESPACE: &str = "sim/AlarmDispatchPaths";

/// The state every row drives its alarm into, and the state a driven metric alarm's children are
/// forced into.
const ALARM_STATE: &str = "ALARM";

/// What every target function prints, behind which it writes the WHOLE document it was handed — so
/// what a delivery carried is readable in that function's own log group and every claim about it is
/// checked here rather than by the handler.
const PRINTED_PREFIX: &str = "ALARM-ENVELOPE ";

/// Each function's own `Timeout`, in seconds: well past what printing one line needs on any host.
const FUNCTION_TIMEOUT_SECS: u64 = 120;

/// How long this suite waits for work another service's clock owes — a stack settling, a function
/// reaching `Active`, a composite's evaluation, an asynchronous invocation, a log delivery — and
/// how often it looks while waiting. Generous on purpose: nothing is asserted about how fast the
/// host runs, and every wait is for a CONDITION rather than for a span.
const DEADLINE: Duration = Duration::from_secs(90);
/// See [`DEADLINE`].
const LOOK: Duration = Duration::from_millis(100);

/// How long a refused row's log group is looked at before concluding nothing was ever delivered to
/// it. It is only ever reached after every granted row of the same wave has already logged, so the
/// whole dispatch has demonstrably happened by the time this starts.
const QUIET_BUDGET: Duration = Duration::from_secs(5);

/// The handler every declared function runs: it prints the whole document it was invoked with, so
/// the transition it was handed is readable in that function's log group.
fn handler_source() -> String {
    format!(
        "import json\n\n\ndef handler(event, context):\n    \
         print(\"{PRINTED_PREFIX}\" + json.dumps(event))\n    return True\n"
    )
}

/// WHICH path carries the transition to the function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Path {
    /// The alarm's own `AlarmActions` names the function, so CloudWatch invokes it itself.
    AlarmAction,
    /// A rule on the published state change names the function as its target, so EventBridge
    /// invokes it.
    RuleTarget,
}

impl Path {
    /// The principal the invocation of that path is made as, which is what a grant for it names.
    fn principal(self) -> &'static str {
        match self {
            Self::AlarmAction => ALARM_ACTION_PRINCIPAL,
            Self::RuleTarget => EVENTS_PRINCIPAL,
        }
    }

    /// The member of the handed-over document the transition itself is carried under: `alarmData`
    /// for a Lambda alarm action, and the event's own `detail` for an EventBridge delivery.
    fn transition_member(self) -> &'static str {
        match self {
            Self::AlarmAction => "alarmData",
            Self::RuleTarget => "detail",
        }
    }
}

/// WHAT kind of alarm transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A metric alarm the caller drives with `SetAlarmState`.
    Metric,
    /// A composite alarm whose `AlarmRule` a driven child makes true.
    Composite,
}

/// One row: how the transition reaches the function, what moved, and what the function's own
/// document says about the invocation.
struct Row {
    case: &'static str,
    /// The suffix every name of this row takes, which keeps its function, its log group, its
    /// alarms and its rule apart from every sibling's.
    suffix: &'static str,
    path: Path,
    kind: Kind,
    /// Whether the target function is granted the invocation at all, which is what decides it.
    granted: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a metric alarm's own Lambda action, on a function granted the invocation",
        suffix: "action-metric",
        path: Path::AlarmAction,
        kind: Kind::Metric,
        granted: true,
    },
    Row {
        case: "a composite alarm's own Lambda action, on a function granted the invocation",
        suffix: "action-composite",
        path: Path::AlarmAction,
        kind: Kind::Composite,
        granted: true,
    },
    Row {
        case: "a metric alarm's own Lambda action, on a function granting nothing",
        suffix: "action-ungranted",
        path: Path::AlarmAction,
        kind: Kind::Metric,
        granted: false,
    },
    Row {
        case: "a rule on a metric alarm's state change, with a granted function target",
        suffix: "rule-metric",
        path: Path::RuleTarget,
        kind: Kind::Metric,
        granted: true,
    },
    Row {
        case: "a rule on a composite alarm's state change, with a granted function target",
        suffix: "rule-composite",
        path: Path::RuleTarget,
        kind: Kind::Composite,
        granted: true,
    },
    Row {
        case: "a rule on a metric alarm's state change, with a target granting nothing",
        suffix: "rule-ungranted",
        path: Path::RuleTarget,
        kind: Kind::Metric,
        granted: false,
    },
];

impl Row {
    /// The function this row's target is.
    fn function(&self) -> String {
        format!("{STACK}-{}", self.suffix)
    }

    /// The alarm whose transition this row is about: the metric alarm itself, or the composite.
    fn alarm(&self) -> String {
        format!("{STACK}-alarm-{}", self.suffix)
    }

    /// The metric alarm the caller DRIVES: this row's own alarm where it is a metric alarm, and
    /// the composite's child where it is a composite.
    fn driven(&self) -> String {
        match self.kind {
            Kind::Metric => self.alarm(),
            Kind::Composite => format!("{STACK}-child-{}", self.suffix),
        }
    }

    /// The rule a `RuleTarget` row installs on the state change.
    fn rule(&self) -> String {
        format!("{STACK}-rule-{}", self.suffix)
    }
}

/// The whole emulator over one engine, exactly as the binary assembles it: the invocation
/// CloudWatch makes for an alarm action, the event it publishes, the handover EventBridge makes and
/// the log delivery the run makes are all dispatched back into this same router.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature is never checked: the router above runs with authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One awsQuery call of `service`, answered with the HTTP status and the XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One `X-Amz-Target` RPC call against the service whose signing name is `signing_name`, as its
/// status and parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One CloudWatch call, which must answer 200.
async fn cloudwatch(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answered) = rpc(
        router,
        CLOUDWATCH_SIGNING_NAME,
        CLOUDWATCH_TARGET,
        "1.0",
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CloudWatch {operation} must answer 200, got {status} with {answered}"
    );
    answered
}

/// One EventBridge call, which must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = rpc(
        router,
        EVENTS_SIGNING_NAME,
        EVENTS_TARGET,
        "1.1",
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: EventBridge {operation} must answer 200, got {status} with {answered}"
    );
    answered
}

/// One CloudWatch Logs call, as its status and parsed body — a group no run has written to yet
/// does not exist, which is a refusal this suite reads THROUGH rather than asserts on, because
/// that is exactly what a client polling for a line that never came sees.
async fn logs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, LOGS_SIGNING_NAME, LOGS_TARGET, "1.1", operation, body).await
}

/// One Lambda `restJson1` call, as its status and parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |body| Bytes::from(body.to_string()));
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("lambda"))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The trust policy a Lambda execution role needs: Lambda has to be able to assume it for a
/// function to be handed it at all.
fn trust_policy() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "lambda.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
}

/// The inline document the execution role carries: the CloudWatch Logs calls an invocation's own
/// log delivery makes, which is what makes a run's printed line readable in its log group.
fn role_document() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["logs:CreateLogGroup", "logs:CreateLogStream", "logs:PutLogEvents"],
            "Resource": "*",
        }],
    })
}

/// The one template: the execution role and one target function per row. The inline source is
/// archived into each deployment package by CloudFormation, which is how a function whose handler
/// is written here comes to run at all.
fn template() -> String {
    let source = handler_source();
    let mut resources = serde_json::Map::new();
    resources.insert(
        "ExecutionRole".to_string(),
        json!({
            "Type": "AWS::IAM::Role",
            "Properties": {
                "RoleName": ROLE,
                "AssumeRolePolicyDocument": trust_policy(),
                "Policies": [{
                    "PolicyName": "basic-execution",
                    "PolicyDocument": role_document(),
                }],
            },
        }),
    );
    for (index, row) in ROWS.iter().enumerate() {
        resources.insert(
            format!("Target{index}"),
            json!({
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": row.function(),
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ExecutionRole", "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT_SECS,
                    "Code": {"ZipFile": source},
                },
            }),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": Value::Object(resources),
    })
    .to_string()
}

/// Deploy the one stack and wait for it to settle, naming the resource failures of a stack that
/// does not.
async fn deploy(router: &MultiServiceRouter) {
    let (status, answered) = query(
        router,
        "cloudformation",
        CLOUDFORMATION_API_VERSION,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &template()),
            // The template declares a named IAM role, which a create acknowledges before
            // CloudFormation provisions it.
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateStack must be accepted, got {status} with {answered}"
    );
    // The stack's completion is owed from the instant the owning services report its resources
    // ready, which no fixed sleep can name: this looks until it reports it.
    let (reported, described) = wait_for_stack_status(router, STACK, CREATE_COMPLETE).await;
    if reported != CREATE_COMPLETE {
        let (_, raised) = query(
            router,
            "cloudformation",
            CLOUDFORMATION_API_VERSION,
            "DescribeStackEvents",
            &[("StackName", STACK)],
        )
        .await;
        let failures = elements(&raised, "ResourceStatusReason");
        panic!(
            "the handler stack must reach {CREATE_COMPLETE}, got {described} with resource \
             failures {failures:?}"
        );
    }
}

/// The ARN Lambda assigned `function`, once it reports `Active` — the state an invocation needs
/// ("During this time, you can't invoke or modify the function", `CreateFunction`). Waited out by
/// LOOKING at the function's own `State` rather than by sleeping a span.
async fn active_function_arn(router: &MultiServiceRouter, case: &str, function: &str) -> String {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (status, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{function}/configuration"),
            None,
        )
        .await;
        if status == 200 && configuration["State"].as_str() == Some("Active") {
            return configuration["FunctionArn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: an active function reports a FunctionArn, got \
                         {configuration}"
                    )
                })
                .to_string();
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: {function:?} must report Active within {DEADLINE:?}, last read \
             {configuration}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Grant `principal` the invocation of `function`, which is how a client admits either path's
/// dispatch.
async fn add_permission(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    principal: &str,
) {
    let (status, answered) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        Some(&json!({
            "StatementId": "admit-the-dispatch",
            "Action": INVOKE_ACTION,
            "Principal": principal,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: AddPermission must answer 201, got {status} with {answered}"
    );
}

/// Put a metric alarm over a series of its own, with `actions` as its `AlarmActions`, and answer
/// the ARN `DescribeAlarms` reports for it.
async fn metric_alarm(
    router: &MultiServiceRouter,
    case: &str,
    alarm: &str,
    actions: &[String],
) -> String {
    cloudwatch(
        router,
        case,
        "PutMetricAlarm",
        &json!({
            "AlarmName": alarm,
            "Namespace": NAMESPACE,
            "MetricName": "Breaches",
            "Dimensions": [{"Name": "Alarm", "Value": alarm}],
            "Statistic": "Maximum",
            "Period": 60,
            "EvaluationPeriods": 1,
            "Threshold": 1.0,
            "ComparisonOperator": "GreaterThanThreshold",
            // Nothing is published into the namespace, so a period with no data must not breach:
            // every transition below is one a caller drove.
            "TreatMissingData": "notBreaching",
            "AlarmActions": actions,
        }),
    )
    .await;
    let described = cloudwatch(
        router,
        case,
        "DescribeAlarms",
        &json!({"AlarmNames": [alarm], "AlarmTypes": ["MetricAlarm"]}),
    )
    .await;
    described["MetricAlarms"][0]["AlarmArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {alarm:?} must report an AlarmArn, got {described}"))
        .to_string()
}

/// Put a composite alarm whose rule reads `child`, with `actions` as its `AlarmActions`, and
/// answer the ARN `DescribeAlarms` reports for it.
async fn composite_alarm(
    router: &MultiServiceRouter,
    case: &str,
    alarm: &str,
    child: &str,
    actions: &[String],
) -> String {
    cloudwatch(
        router,
        case,
        "PutCompositeAlarm",
        &json!({
            "AlarmName": alarm,
            "AlarmRule": format!("ALARM(\"{child}\")"),
            "AlarmActions": actions,
        }),
    )
    .await;
    let described = cloudwatch(
        router,
        case,
        "DescribeAlarms",
        &json!({"AlarmNames": [alarm], "AlarmTypes": ["CompositeAlarm"]}),
    )
    .await;
    described["CompositeAlarms"][0]["AlarmArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {alarm:?} must report an AlarmArn, got {described}"))
        .to_string()
}

/// The state `DescribeAlarms` reports for `alarm` of `alarm_type` right now, with the answer it
/// was read from.
async fn alarm_state(
    router: &MultiServiceRouter,
    case: &str,
    alarm: &str,
    alarm_type: &str,
) -> (String, Value) {
    let described = cloudwatch(
        router,
        case,
        "DescribeAlarms",
        &json!({"AlarmNames": [alarm], "AlarmTypes": [alarm_type]}),
    )
    .await;
    let member = if alarm_type == "CompositeAlarm" {
        "CompositeAlarms"
    } else {
        "MetricAlarms"
    };
    let state = described[member][0]["StateValue"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (state, described)
}

/// Look at `alarm` until it reports `wanted` — the evaluation its children's states owe having
/// happened, which no call forces and no sleep can name.
async fn awaited_alarm_state(
    router: &MultiServiceRouter,
    case: &str,
    alarm: &str,
    alarm_type: &str,
    wanted: &str,
) {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (last, described) = alarm_state(router, case, alarm, alarm_type).await;
        if last == wanted {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: {alarm:?} must report {wanted} within {DEADLINE:?}, last read \
             {described}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Every document the function `function` was handed, as its own log group reports them: the text
/// each run printed behind [`PRINTED_PREFIX`], parsed. A group no run has created is no documents
/// rather than a failure — but only where the owning service says the group is absent, so a read
/// that failed for any other reason is not read as "nothing was ever delivered".
async fn envelopes(router: &MultiServiceRouter, function: &str) -> Vec<Value> {
    let (status, body) = logs(
        router,
        "FilterLogEvents",
        &json!({"logGroupName": format!("{DEFAULT_GROUP_PREFIX}{function}")}),
    )
    .await;
    if status != 200 {
        assert!(
            body.to_string().contains(RESOURCE_NOT_FOUND),
            "reading {function:?}'s own log group must answer its events or report the group \
             absent as {RESOURCE_NOT_FOUND}, got {status} with {body}"
        );
        return Vec::new();
    }
    let held = body["events"].as_array().cloned().unwrap_or_default();
    let mut parsed = Vec::new();
    for event in &held {
        let Some(message) = event["message"].as_str() else {
            continue;
        };
        let Some(at) = message.find(PRINTED_PREFIX) else {
            continue;
        };
        if let Ok(document) =
            serde_json::from_str::<Value>(message[at + PRINTED_PREFIX.len()..].trim())
        {
            parsed.push(document);
        }
    }
    parsed
}

/// The transition document an envelope carries, under the member the row's path hands it over in.
fn transition<'a>(row: &Row, envelope: &'a Value) -> &'a Value {
    &envelope[row.path.transition_member()]
}

/// Look at the row's function's own log group until it holds a document reporting `alarm` moving
/// into [`ALARM_STATE`], and answer that document.
///
/// A metric alarm's forced state "returns to its actual state only once any of its children alarms
/// change state" (`SetAlarmState`), so a later evaluation of the same alarm may publish further
/// transitions: what is waited for is the one this row drove, not the only one there can be.
async fn awaited_envelope(router: &MultiServiceRouter, row: &Row, alarm: &str) -> Value {
    let case = row.case;
    let function = row.function();
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let held = envelopes(router, &function).await;
        let found = held.iter().find(|envelope| {
            let moved = transition(row, envelope);
            moved["alarmName"].as_str() == Some(alarm)
                && moved["state"]["value"].as_str() == Some(ALARM_STATE)
        });
        if let Some(found) = found {
            return found.clone();
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the {ALARM_STATE} transition of {alarm:?} must reach {function:?}, \
             whose log group still holds {held:?} after {DEADLINE:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Look at the row's function's own log group again and again for [`QUIET_BUDGET`], and answer the
/// first documents that ever appear in it — none at all, for a function nothing invoked.
async fn stayed_empty(router: &MultiServiceRouter, row: &Row) -> Vec<Value> {
    let function = row.function();
    let giving_up_at = Instant::now() + QUIET_BUDGET;
    loop {
        let held = envelopes(router, &function).await;
        if !held.is_empty() || Instant::now() >= giving_up_at {
            return held;
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// The whole wave: both dispatch paths, from alarms of both kinds, each against a target that
/// admits the invocation and one that admits nothing.
#[tokio::test]
async fn an_alarm_transition_reaches_its_function_by_action_and_by_rule() {
    let router = router();
    deploy(&router).await;

    // 1. Every target function, up and ready to be invoked, with the document its path's dispatch
    // is judged against.
    let mut function_arns = Vec::new();
    for row in ROWS {
        let arn = active_function_arn(&router, row.case, &row.function()).await;
        if row.granted {
            add_permission(&router, row.case, &row.function(), row.path.principal()).await;
        }
        function_arns.push(arn);
    }

    // 2. The alarms, and the rules of the rows whose path is a rule on the published state change.
    // A rule's pattern names the alarm it is about, so no row's rule matches another row's
    // transition.
    let mut alarm_arns = Vec::new();
    for (row, function_arn) in ROWS.iter().zip(&function_arns) {
        let actions: Vec<String> = match row.path {
            Path::AlarmAction => vec![function_arn.clone()],
            Path::RuleTarget => Vec::new(),
        };
        let alarm_arn = match row.kind {
            Kind::Metric => metric_alarm(&router, row.case, &row.alarm(), &actions).await,
            Kind::Composite => {
                metric_alarm(&router, row.case, &row.driven(), &[]).await;
                composite_alarm(&router, row.case, &row.alarm(), &row.driven(), &actions).await
            }
        };
        if row.path == Path::RuleTarget {
            events(
                &router,
                row.case,
                "PutRule",
                &json!({
                    "Name": row.rule(),
                    "EventPattern": json!({
                        "source": [EVENT_SOURCE],
                        "detail-type": [STATE_CHANGE_DETAIL_TYPE],
                        "detail": {"alarmName": [row.alarm()]},
                    })
                    .to_string(),
                    "State": "ENABLED",
                }),
            )
            .await;
            let targeted = events(
                &router,
                row.case,
                "PutTargets",
                &json!({
                    "Rule": row.rule(),
                    "Targets": [{"Id": "target", "Arn": function_arn}],
                }),
            )
            .await;
            assert_eq!(
                targeted["FailedEntryCount"].as_i64(),
                Some(0),
                "case {:?}: PutTargets must accept the function target, got {targeted}",
                row.case
            );
        }
        alarm_arns.push(alarm_arn);
    }

    // 3. The drive: the metric alarm each row owns is forced into ALARM, which is the state a
    // composite's rule is then evaluated over.
    for row in ROWS {
        cloudwatch(
            &router,
            row.case,
            "SetAlarmState",
            &json!({
                "AlarmName": row.driven(),
                "StateValue": ALARM_STATE,
                "StateReason": "driven by the suite that reads what the transition reached",
            }),
        )
        .await;
        if row.kind == Kind::Composite {
            awaited_alarm_state(&router, row.case, &row.alarm(), "CompositeAlarm", ALARM_STATE)
                .await;
        }
    }

    // 4. Every granted row's function RAN, and what it was handed reports the transition of the
    // alarm this row drove — under the member its path hands it over in, with the alarm named and
    // the state it moved into, and for the rule path the published envelope's own `source`,
    // `detail-type` and `resources`.
    for (row, alarm_arn) in ROWS.iter().zip(&alarm_arns) {
        if !row.granted {
            continue;
        }
        let case = row.case;
        let alarm = row.alarm();
        let envelope = awaited_envelope(&router, row, &alarm).await;
        assert_eq!(
            envelope["source"].as_str(),
            Some(EVENT_SOURCE),
            "case {case:?}: the document must name {EVENT_SOURCE} as its source, got {envelope}"
        );
        let moved = transition(row, &envelope);
        assert_eq!(
            moved["alarmName"].as_str(),
            Some(alarm.as_str()),
            "case {case:?}: the transition must name {alarm:?}, got {envelope}"
        );
        assert_eq!(
            moved["state"]["value"].as_str(),
            Some(ALARM_STATE),
            "case {case:?}: the transition must report the state moved to, got {envelope}"
        );
        // The state LEFT BEHIND is reported too, and it is a state rather than an absence: a
        // transition that names no previous state tells a consumer nothing about what moved.
        let previous = moved["previousState"]["value"].as_str();
        assert!(
            previous.is_some_and(|left| left != ALARM_STATE),
            "case {case:?}: the transition must report the state left behind, which is not \
             {ALARM_STATE}, got {envelope}"
        );
        match row.path {
            Path::AlarmAction => assert_eq!(
                envelope["alarmArn"].as_str(),
                Some(alarm_arn.as_str()),
                "case {case:?}: the invocation must name the alarm's own ARN, got {envelope}"
            ),
            Path::RuleTarget => {
                assert_eq!(
                    envelope["detail-type"].as_str(),
                    Some(STATE_CHANGE_DETAIL_TYPE),
                    "case {case:?}: the event must carry the state-change detail-type, got \
                     {envelope}"
                );
                let resources = envelope["resources"].as_array().cloned().unwrap_or_default();
                assert!(
                    resources.iter().any(|named| named.as_str() == Some(alarm_arn.as_str())),
                    "case {case:?}: the event must name {alarm_arn:?} in its resources, got \
                     {envelope}"
                );
            }
        }
    }

    // 5. ... and no row whose target granted the invocation nothing was invoked at all: its own
    // log group holds nothing, looked at after every granted row of the same wave has logged.
    for row in ROWS {
        if row.granted {
            continue;
        }
        let held = stayed_empty(&router, row).await;
        assert!(
            held.is_empty(),
            "case {:?}: a function granting the dispatch nothing must never be invoked, yet its \
             log group holds {held:?}",
            row.case
        );
    }
}
