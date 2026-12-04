// SPDX-License-Identifier: CC0-1.0

//! The two legs a diagnose-and-remediate workflow over a deployed Amazon ECS service stands on:
//! the alarm it declared over that service being READABLE BY ITS NAME, and the parameter read its
//! container makes being decided against the TASK ROLE the launch resolved.
//!
//! # The rules under test
//!
//! 1. **An alarm the account holds is reported by `DescribeAlarms` exactly once when its name is
//!    among `AlarmNames`, in the list for its own alarm type, whatever series it watches and
//!    however its name is spelled; a name the account holds no alarm of is reported by nothing.**
//!    `AlarmNames` are "the names of the alarms to retrieve information about", and which LIST an
//!    alarm is reported in is the `AlarmTypes` selection's: "if you omit this parameter, only
//!    metric alarms are returned, even if composite alarms or log alarms exist in the account"
//!    (`smithy_query(query="doc", shape="DescribeAlarmsInput", member="AlarmTypes")`). So a client
//!    that has just created an alarm — on the series its own service publishes or on the series
//!    Amazon ECS publishes for it — reads that one alarm back under the name it created it with,
//!    which is the first thing any workflow keyed off an alarm has to be able to do.
//!
//! 2. **A container's own parameter read is decided against the identity-based documents in force
//!    on the TASK ROLE, over both the action and the resource — so a role that does not allow
//!    `ssm:GetParameter` on the parameter the command names has that read refused with
//!    `AccessDeniedException`, and the refusal is what the container's program observes.**
//!    `TaskDefinition$taskRoleArn` is "the IAM role that grants containers in the task permission
//!    to call Amazon Web Services APIs on your behalf", and `aws ssm get-parameter` "gets
//!    information about a single parameter", so the difference between a granted and a withheld
//!    task role is visible from inside the task: one container prints the value the account holds,
//!    the other prints the sentence Systems Manager refused its read with.
//!
//! Why this suite lives beside the router: no one service owns either decision. The roles and
//! their documents are IAM's records, the session a container signs with is the token service's,
//! the network a Fargate task is placed in is Amazon EC2's, the parameter is Systems Manager's,
//! what a container WROTE is CloudWatch Logs' and the cluster, the service and the alarms are
//! Amazon ECS's and CloudWatch's. Every resource below is created through the real operation of
//! the service that owns it on ONE shared engine, and everything asserted is read back through a
//! real read.
//!
//! The rows differ along what each rule generalises over. For the alarm: the alarm TYPE (metric
//! and composite), the series it watches (the `AWS/ECS` series of the deployed service, and the
//! custom latency series its own workload publishes, with two, one and no dimensions), the
//! statistic it grades the window with (an aggregate and a percentile), and the SPELLING and
//! LENGTH of its name — dashes, dots and underscores, a mixed-case path, and each bound
//! `AlarmName` publishes (1 and 255 characters) plus one character past it. For the parameter
//! read: what the task role's document covers — the action listed or omitted, and the grant scoped
//! to every parameter, to that parameter's own ARN, or to another parameter's.
//!
//! Every clock-owed move is POLLED for until it holds, with a deadline only so a failure is a
//! failure rather than a hang; nothing here sleeps for an outcome or asserts how long one took.
//!
//! Member and doc source: `smithy_query(query="operation", operation="DescribeAlarms")`,
//! `"PutMetricAlarm"` and `"PutCompositeAlarm"` for the alarm members and the lists a read
//! answers, `smithy_query(query="shape", shape="AlarmName")` for the name bounds,
//! `smithy_query(query="shape", shape="AlarmType")` for the type values, and
//! `smithy_query(query="shape", shape="TaskDefinition")` for `taskRoleArn`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and so the Region every resource it makes
/// belongs to.
const REGION: &str = "us-west-2";

/// The cluster both tests run everything in, and the service the first one deploys into it.
const CLUSTER: &str = "flintquartz";
const SERVICE: &str = "flintquartzsvc";

/// The family the deployed service's revision is registered under, and the one container of every
/// revision below.
const SERVICE_FAMILY: &str = "flintquartzsvc";
const CONTAINER: &str = "quartz";

/// The image every container starts from: the official AWS CLI image, which is what a workload
/// whose program is a sequence of `aws` commands is routinely built on. Its own entry point is
/// that program, so every revision states the `entryPoint` the shell program it runs needs.
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:2.36.44";

/// The log group every container delivers its output to, and the `awslogs-stream-prefix` every
/// revision configures.
const LOG_GROUP: &str = "/emulator/ecs/flint-quartz";
const STREAM_PREFIX: &str = "quartz";

/// The parameter every program below reads, the value the account holds for it, and a SECOND
/// parameter a row's grant may be scoped to instead — so a grant that covers the wrong resource is
/// a row of its own rather than a role with no statement at all.
const PARAMETER: &str = "/flint/prod/quartz-latency-mode";
const PARAMETER_VALUE: &str = "degraded";
const OTHER_PARAMETER: &str = "/flint/prod/quartz-publish";
const OTHER_PARAMETER_VALUE: &str = "on";

/// The namespace Amazon ECS publishes a service's own utilization series under, and the metric and
/// dimensions of it a row's alarm watches.
const ECS_NAMESPACE: &str = "AWS/ECS";
const ECS_METRIC: &str = "CPUUtilization";

/// The namespace and metric the service's own workload publishes its latency under, which is the
/// series a "service latency" alarm is declared over.
const LATENCY_NAMESPACE: &str = "Flint/Quartz";
const LATENCY_METRIC: &str = "APILatency";

/// The name the first test asks for and the account holds NO alarm of, which is what tells an
/// empty answer that means "no such alarm" from one that means "the read reports nothing".
const UNCREATED_ALARM: &str = "flint-prod-service-latency-never-created";

/// The bounds `AlarmName` publishes (`smithy_query(query="shape", shape="AlarmName")`: a string of
/// length 1..255), and one character past the top of that range.
const SHORTEST_ALARM_NAME: usize = 1;
const LONGEST_ALARM_NAME: usize = 255;
const PAST_LONGEST_ALARM_NAME: usize = LONGEST_ALARM_NAME + 1;

/// The values `AlarmType` publishes that an alarm below can be
/// (`smithy_query(query="shape", shape="AlarmType")`), as `DescribeAlarms` takes them.
const ALARM_TYPES: [&str; 2] = ["MetricAlarm", "CompositeAlarm"];

/// The error class CloudWatch refuses a write outside a member's published constraint with.
const CONSTRAINT_REFUSAL: &str = "ValidationException";

/// The error class Systems Manager refuses a read no document in force permits with.
const DENIAL_CODE: &str = "AccessDeniedException";

/// The operation a container's single-parameter read performs, as the CLI names it in the sentence
/// it reports a refused call with, and the IAM action it is withheld by name as.
const READ_OPERATION: &str = "GetParameter";
const READ_ACTION: &str = "ssm:GetParameter";

/// The two words a container's program reports its own outcome under, so the one line the log
/// stream holds says WHICH branch the task role decided.
const READ_PREFIX: &str = "READ=";
const REFUSED_PREFIX: &str = "REFUSED=";

/// How long a poll keeps looking before it calls a clock-owed move stalled, and how long it leaves
/// between looks. Generous on purpose: every wait ends on its CONDITION, and the deadline is only
/// there so something that never happens fails the test instead of hanging it.
const DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// The services these decisions span over ONE shared engine, as `core/router/src/lib.rs` mounts
/// them, with the engine handle the network records are written through.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// One RPC call to the service `signing_name` under `target_prefix`, in the JSON protocol
/// `content_type` names, answered with the HTTP status and the parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target_prefix: &str,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the test body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// One Amazon ECS call that has to succeed.
async fn ecs_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, answer) = rpc(
        router,
        "ecs",
        "application/x-amz-json-1.1",
        "AmazonEC2ContainerServiceV20141113",
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ecs {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One CloudWatch Logs call, answered with its status and body: a stream nothing has been
/// delivered to yet is a refusal this suite treats as "nothing yet" rather than as a failure.
async fn logs(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    rpc(
        router,
        "logs",
        "application/x-amz-json-1.1",
        "Logs_20140328",
        operation,
        body,
    )
    .await
}

/// One Systems Manager call that has to succeed.
async fn ssm_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, answer) = rpc(
        router,
        "ssm",
        "application/x-amz-json-1.1",
        "AmazonSSM",
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ssm {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One CloudWatch call, over that service's `x-amz-json-1.0` wire, answered with its status and
/// body — the form a row that expects a REFUSAL reads.
async fn cloudwatch(
    router: &MultiServiceRouter,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    rpc(
        router,
        "monitoring",
        "application/x-amz-json-1.0",
        "GraniteServiceVersion20100801",
        operation,
        body,
    )
    .await
}

/// One CloudWatch call that has to succeed.
async fn cloudwatch_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, answer) = cloudwatch(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: cloudwatch {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// The wire error code of a refusal body (`__type` on the awsJson protocols), without its
/// namespace prefix.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .map(|name| name.rsplit('#').next().unwrap_or(name).to_string())
        .unwrap_or_default()
}

/// One awsQuery call to IAM that has to succeed, answered with its XML body.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&crate::query_wire::form_encode(name));
        body.push('=');
        body.push_str(&crate::query_wire::form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "iam.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("iam"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: iam {action} must answer 200, got {status} with {text}"
    );
    text
}

/// One ec2Query action that has to succeed, answered with the first `element` of its XML body.
async fn ec2_element(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
    element: &str,
) -> String {
    let mut body = format!("Action={action}&Version=2016-11-15");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&crate::query_wire::form_encode(name));
        body.push('=');
        body.push_str(&crate::query_wire::form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: ec2 {action} must answer 200, got {status} with {text}"
    );
    crate::query_wire::opt_element(&text, element)
        .unwrap_or_else(|| panic!("case {case:?}: no <{element}> in {text}"))
}

/// The trust policy a role Amazon ECS assumes for a task carries.
fn ecs_tasks_trust() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ecs-tasks.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// Create the role `name`, trusted by that principal, through IAM's own API; answer its ARN.
async fn role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", &ecs_tasks_trust()),
        ],
    )
    .await;
    crate::query_wire::opt_element(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: no <Arn> in {created}"))
}

/// Give `role_name` an inline policy allowing `actions` on `resource`, through IAM's own
/// `PutRolePolicy` — the call a client makes to grant a task role an action.
async fn grant(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    policy_name: &str,
    actions: &[&str],
    resource: &str,
) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": resource }],
    })
    .to_string();
    iam(
        router,
        case,
        "PutRolePolicy",
        &[
            ("RoleName", role_name),
            ("PolicyName", policy_name),
            ("PolicyDocument", &document),
        ],
    )
    .await;
}

/// The ARN of the parameter `name` names in this account and Region: a hierarchical name keeps its
/// whole path after the `parameter/` prefix, as `arn:aws:ssm:<region>:<account>:parameter/Dev/DBServer`
/// does.
fn parameter_arn(name: &str) -> String {
    format!(
        "arn:aws:ssm:{REGION}:{}:parameter/{}",
        engine::emulator_account_id(),
        name.trim_start_matches('/')
    )
}

/// The network a Fargate task is placed in, with the route off the VPC a task that fetches a
/// public image needs, and the log group every container delivers to. Answers the subnet.
async fn given_the_network(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
) -> String {
    let vpc = ec2_element(
        router,
        case,
        "CreateVpc",
        &[("CidrBlock", "10.0.0.0/16")],
        "vpcId",
    )
    .await;
    let subnet = ec2_element(
        router,
        case,
        "CreateSubnet",
        &[
            ("VpcId", vpc.as_str()),
            ("CidrBlock", "10.0.0.0/24"),
            ("AvailabilityZone", &format!("{REGION}a")),
        ],
        "subnetId",
    )
    .await;
    crate::ec2_network::register_internet_route(engine, &vpc);
    let (status, answer) = logs(
        router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: logs CreateLogGroup must answer 200, got {status} with {answer}"
    );
    ecs_ok(
        router,
        case,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
    )
    .await;
    subnet
}

/// Create the EXECUTION role every revision below names — the one the agent delivers a container's
/// output as — and answer its ARN.
async fn given_the_execution_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> String {
    let arn = role(router, case, name).await;
    grant(
        router,
        case,
        name,
        "deliver-container-logs",
        &["logs:CreateLogStream", "logs:PutLogEvents"],
        "*",
    )
    .await;
    arn
}

// ---------------------------------------------------------------------------------------------
// Rule 1: every alarm the account holds is describable by its name
// ---------------------------------------------------------------------------------------------

/// The series one metric alarm below watches.
#[derive(Debug, Clone, Copy)]
struct Series {
    namespace: &'static str,
    metric: &'static str,
    /// The dimensions the alarm carries, in the order it declares them.
    dimensions: &'static [(&'static str, &'static str)],
    /// The statistic the alarm grades its window with: a percentile is an `ExtendedStatistic`
    /// ("specify a value between p0.0 and p100"), every other value a `Statistic`.
    statistic: &'static str,
}

impl Series {
    /// Whether this row's statistic is the percentile member rather than the aggregate one.
    fn is_percentile(self) -> bool {
        self.statistic.starts_with('p')
    }

    /// The `Dimensions` list a write and a read both spell the same way.
    fn declared_dimensions(self) -> Value {
        Value::Array(
            self.dimensions
                .iter()
                .map(|(name, value)| json!({ "Name": name, "Value": value }))
                .collect(),
        )
    }
}

/// How a row's alarm name is spelled.
#[derive(Debug, Clone, Copy)]
enum Naming {
    /// The name written out, which is what a client names its alarm.
    Literal(&'static str),
    /// A name of exactly this many characters, for the bounds `AlarmName` publishes and the one
    /// length past the top of that range.
    Length(usize),
}

impl Naming {
    fn name(self) -> String {
        match self {
            Self::Literal(name) => name.to_string(),
            // A padded name whose first characters still say which row it is, so a failure's
            // message names the case rather than a wall of one letter.
            Self::Length(length) => {
                let stem = "latency-alarm-of-";
                let mut name = String::new();
                while name.len() + stem.len() <= length {
                    name.push_str(stem);
                }
                while name.len() < length {
                    name.push('x');
                }
                name
            }
        }
    }
}

/// One alarm the account is asked to hold, and what a read of its name must then answer.
struct AlarmRow {
    case: &'static str,
    naming: Naming,
    /// The series a METRIC alarm watches, and `None` for the COMPOSITE row, which watches the
    /// alarms the first rows declare rather than a series of its own.
    series: Option<Series>,
    /// Whether CloudWatch stores the alarm at all: a name past the bound `AlarmName` publishes is
    /// refused, so nothing is describable under it.
    stored: bool,
}

impl AlarmRow {
    /// Which `AlarmTypes` list this row's alarm is reported in.
    fn alarm_type(&self) -> &'static str {
        match self.series {
            Some(_) => "MetricAlarm",
            None => "CompositeAlarm",
        }
    }
}

/// The alarms the first test creates and reads back. The rows differ along the alarm TYPE, the
/// series watched (the service's own `AWS/ECS` series and the custom latency series its workload
/// publishes, with two, one and no dimensions), the statistic, and the spelling and length of the
/// name — never by renaming the same alarm alone.
const ALARM_ROWS: &[AlarmRow] = &[
    AlarmRow {
        case: "a metric alarm on the deployed service's own AWS/ECS series",
        naming: Naming::Literal("flint-prod-quartz-cpu"),
        series: Some(Series {
            namespace: ECS_NAMESPACE,
            metric: ECS_METRIC,
            dimensions: &[("ClusterName", CLUSTER), ("ServiceName", SERVICE)],
            statistic: "Average",
        }),
        stored: true,
    },
    AlarmRow {
        case: "a metric alarm on the latency series the deployed service's workload publishes",
        naming: Naming::Literal("flint-prod-quartz-service-latency"),
        series: Some(Series {
            namespace: LATENCY_NAMESPACE,
            metric: LATENCY_METRIC,
            dimensions: &[("Service", SERVICE), ("Operation", "ReportPerson")],
            statistic: "p99",
        }),
        stored: true,
    },
    AlarmRow {
        case: "a metric alarm whose name is written with dots and underscores",
        naming: Naming::Literal("flint.prod.quartz_service_latency"),
        series: Some(Series {
            namespace: LATENCY_NAMESPACE,
            metric: LATENCY_METRIC,
            dimensions: &[("Service", SERVICE)],
            statistic: "Maximum",
        }),
        stored: true,
    },
    AlarmRow {
        case: "a metric alarm whose name is written as a mixed-case path",
        naming: Naming::Literal("Flint/Prod/QuartzServiceLatency"),
        series: Some(Series {
            namespace: LATENCY_NAMESPACE,
            metric: LATENCY_METRIC,
            dimensions: &[],
            statistic: "Sum",
        }),
        stored: true,
    },
    AlarmRow {
        case: "a metric alarm whose name is the shortest AlarmName takes",
        naming: Naming::Length(SHORTEST_ALARM_NAME),
        series: Some(Series {
            namespace: LATENCY_NAMESPACE,
            metric: LATENCY_METRIC,
            dimensions: &[("Service", SERVICE)],
            statistic: "Minimum",
        }),
        stored: true,
    },
    AlarmRow {
        case: "a metric alarm whose name is the longest AlarmName takes",
        naming: Naming::Length(LONGEST_ALARM_NAME),
        series: Some(Series {
            namespace: LATENCY_NAMESPACE,
            metric: LATENCY_METRIC,
            dimensions: &[("Service", SERVICE)],
            statistic: "Average",
        }),
        stored: true,
    },
    AlarmRow {
        case: "a metric alarm whose name is one character past the longest AlarmName takes",
        naming: Naming::Length(PAST_LONGEST_ALARM_NAME),
        series: Some(Series {
            namespace: LATENCY_NAMESPACE,
            metric: LATENCY_METRIC,
            dimensions: &[("Service", SERVICE)],
            statistic: "Average",
        }),
        stored: false,
    },
    AlarmRow {
        case: "a composite alarm over the metric alarms the account holds",
        naming: Naming::Literal("flint-prod-quartz-service-health"),
        series: None,
        stored: true,
    },
];

/// The threshold, period and evaluation periods every metric alarm below is declared with. They
/// decide nothing about the rule under test — what is read back is the alarm the write created —
/// so one set is used for every row.
const THRESHOLD: f64 = 15_000.0;
const PERIOD_SECS: i64 = 60;
const EVALUATION_PERIODS: i64 = 2;
const COMPARISON_OPERATOR: &str = "GreaterThanThreshold";

/// The write that creates `row`'s alarm, answered with its status and body.
async fn put_alarm(router: &MultiServiceRouter, row: &AlarmRow, rule: &str) -> (u16, Value) {
    let name = row.naming.name();
    match row.series {
        Some(series) => {
            let mut body = json!({
                "AlarmName": name,
                "Namespace": series.namespace,
                "MetricName": series.metric,
                "Dimensions": series.declared_dimensions(),
                "Period": PERIOD_SECS,
                "EvaluationPeriods": EVALUATION_PERIODS,
                "Threshold": THRESHOLD,
                "ComparisonOperator": COMPARISON_OPERATOR,
            });
            let member = if series.is_percentile() {
                "ExtendedStatistic"
            } else {
                "Statistic"
            };
            body[member] = json!(series.statistic);
            cloudwatch(router, "PutMetricAlarm", body).await
        }
        None => {
            cloudwatch(
                router,
                "PutCompositeAlarm",
                json!({ "AlarmName": name, "AlarmRule": rule }),
            )
            .await
        }
    }
}

/// Read `names` back, selecting both alarm types, and answer the whole body.
async fn describe_alarms(
    router: &MultiServiceRouter,
    case: &str,
    names: &[String],
    types: &[&str],
) -> Value {
    let mut body = json!({ "AlarmNames": names });
    if !types.is_empty() {
        body["AlarmTypes"] = json!(types);
    }
    cloudwatch_ok(router, case, "DescribeAlarms", body).await
}

/// The entries one list of a `DescribeAlarms` answer holds.
fn alarms_of(described: &Value, member: &str) -> Vec<Value> {
    described[member].as_array().cloned().unwrap_or_default()
}

/// The names one list of a `DescribeAlarms` answer reports, in the order it reported them.
fn names_of(described: &Value, member: &str) -> Vec<String> {
    alarms_of(described, member)
        .iter()
        .map(|alarm| alarm["AlarmName"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// RULE: an alarm the account holds is reported by `DescribeAlarms` exactly once when its name is
/// among `AlarmNames`, in the list for its own alarm type, whatever series it watches and however
/// its name is spelled — and a name the account holds no alarm of is reported by nothing.
#[tokio::test]
async fn every_alarm_the_account_holds_is_described_exactly_once_by_its_name() {
    let case = "the alarms a deployed service is monitored by";
    let (router, engine) = emulator();
    let subnet = given_the_network(&router, &engine, case).await;
    let execution = given_the_execution_role(&router, case, "flintquartzexec").await;

    // The DEPLOY the workflow's first phase makes: a Fargate service of its own revision, read
    // back through Amazon ECS's own read until it carries the task set it was asked for. The
    // alarms below are declared over THAT service's series, so the dimensions they carry name a
    // service the account really holds.
    ecs_ok(
        &router,
        case,
        "RegisterTaskDefinition",
        json!({
            "family": SERVICE_FAMILY,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "executionRoleArn": execution,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "entryPoint": ["bash", "-c"],
                "command": ["while true; do sleep 30; done"],
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": REGION,
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            }],
        }),
    )
    .await;
    ecs_ok(
        &router,
        case,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": SERVICE,
            "taskDefinition": SERVICE_FAMILY,
            "desiredCount": 1,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": { "subnets": [subnet], "assignPublicIp": "ENABLED" }
            },
        }),
    )
    .await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = ecs_ok(
            &router,
            case,
            "DescribeServices",
            json!({ "cluster": CLUSTER, "services": [SERVICE] }),
        )
        .await;
        let service = described["services"][0].clone();
        let running = service["runningCount"].as_i64().unwrap_or_default();
        let desired = service["desiredCount"].as_i64().unwrap_or_default();
        if desired > 0 && running == desired {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the service to reach runningCount == desiredCount, last \
             read running {running} desired {desired} in {service}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }

    // The rule the composite row's alarm is declared with: it names the metric alarms created
    // before it, which is what makes the composite one an alarm OVER the account's own alarms.
    let composite_rule = ALARM_ROWS
        .iter()
        .filter(|row| row.stored && row.series.is_some())
        .map(|row| format!("ALARM(\"{}\")", row.naming.name()))
        .collect::<Vec<String>>()
        .join(" OR ");

    let mut held: Vec<String> = Vec::new();
    for row in ALARM_ROWS {
        let case = row.case;
        let name = row.naming.name();
        let (status, answer) = put_alarm(&router, row, &composite_rule).await;

        if !row.stored {
            // A name outside the bound the member publishes is refused, and the account then
            // holds no alarm of it at all.
            assert_eq!(
                status, 400,
                "case {case:?}: expected a name of {} characters to be refused with HTTP 400, \
                 got {status} with {answer}",
                name.len()
            );
            let code = error_code(&answer);
            assert_eq!(
                code, CONSTRAINT_REFUSAL,
                "case {case:?}: expected {CONSTRAINT_REFUSAL}, got {code:?} with {answer}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: expected the write of the alarm named with {} characters to answer \
             200, got {status} with {answer}",
            name.len()
        );
        held.push(name.clone());

        // The read a workflow keyed off the alarm it just created makes: the name alone, both
        // types selected, exactly one entry.
        let described =
            describe_alarms(&router, case, std::slice::from_ref(&name), &ALARM_TYPES).await;
        let metric = names_of(&described, "MetricAlarms");
        let composite = names_of(&described, "CompositeAlarms");
        let (mine, other, other_member) = match row.alarm_type() {
            "MetricAlarm" => (metric, composite, "CompositeAlarms"),
            _ => (composite, metric, "MetricAlarms"),
        };
        assert_eq!(
            mine,
            vec![name.clone()],
            "case {case:?}: expected exactly one {} entry named {name:?}, got {described}",
            row.alarm_type()
        );
        assert!(
            other.is_empty(),
            "case {case:?}: expected no {other_member} entry for the {} {name:?}, got {other:?}",
            row.alarm_type()
        );

        // The configuration the write stated is the configuration the read reports, so what came
        // back is the alarm that was created and not a placeholder under its name.
        if let Some(series) = row.series {
            let alarm = alarms_of(&described, "MetricAlarms")
                .into_iter()
                .next()
                .expect("the entry asserted above");
            for (member, expected) in [
                ("Namespace", json!(series.namespace)),
                ("MetricName", json!(series.metric)),
                ("Dimensions", series.declared_dimensions()),
                ("Period", json!(PERIOD_SECS)),
                ("EvaluationPeriods", json!(EVALUATION_PERIODS)),
                ("Threshold", json!(THRESHOLD)),
                ("ComparisonOperator", json!(COMPARISON_OPERATOR)),
                (
                    if series.is_percentile() {
                        "ExtendedStatistic"
                    } else {
                        "Statistic"
                    },
                    json!(series.statistic),
                ),
            ] {
                assert_eq!(
                    alarm[member], expected,
                    "case {case:?}: expected the read to report {member} as {expected}, got {}",
                    alarm[member]
                );
            }
            assert_eq!(
                alarm["AlarmArn"].as_str().unwrap_or_default(),
                format!(
                    "arn:aws:cloudwatch:{REGION}:{}:alarm:{name}",
                    engine::emulator_account_id()
                ),
                "case {case:?}: expected the read to report the alarm's own ARN, got {alarm}"
            );
        }

        // The DEFAULT selection: "if you omit this parameter, only metric alarms are returned,
        // even if composite alarms or log alarms exist in the account" — so the composite row's
        // name is answered by nothing at all when no type is selected.
        let defaulted = describe_alarms(&router, case, std::slice::from_ref(&name), &[]).await;
        let expected_default: Vec<String> = match row.alarm_type() {
            "MetricAlarm" => vec![name.clone()],
            _ => Vec::new(),
        };
        assert_eq!(
            names_of(&defaulted, "MetricAlarms"),
            expected_default,
            "case {case:?}: expected the defaulted read to report {expected_default:?}, got \
             {defaulted}"
        );
    }

    // Every alarm the account holds, asked for in ONE read: each name once and nothing besides,
    // so no row's alarm was stored twice or lost by another row's write.
    let case = "every alarm the account holds, read in one call";
    let described = describe_alarms(&router, case, &held, &ALARM_TYPES).await;
    let mut reported = names_of(&described, "MetricAlarms");
    reported.extend(names_of(&described, "CompositeAlarms"));
    reported.sort();
    let mut expected = held.clone();
    expected.sort();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected every created alarm exactly once, got {reported:?}"
    );

    // A name the account holds no alarm of is reported by nothing — which is what tells a missing
    // alarm from one that exists and has no data.
    let case = "a name the account holds no alarm of";
    let described = describe_alarms(
        &router,
        case,
        &[UNCREATED_ALARM.to_string()],
        &ALARM_TYPES,
    )
    .await;
    for member in ["MetricAlarms", "CompositeAlarms"] {
        assert!(
            alarms_of(&described, member).is_empty(),
            "case {case:?}: expected no {member} entry for {UNCREATED_ALARM:?}, got {described}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Rule 2: the task role decides the container's own parameter read
// ---------------------------------------------------------------------------------------------

/// What a row's grant covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Every resource, as a role carrying a blanket statement does.
    EveryResource,
    /// The ARN of the parameter the container's command names.
    ThatParameter,
    /// The ARN of ANOTHER parameter of the same account, so the action is listed but the resource
    /// the read addresses is outside the grant.
    AnotherParameter,
}

impl Scope {
    fn resource(self) -> String {
        match self {
            Self::EveryResource => "*".to_string(),
            Self::ThatParameter => parameter_arn(PARAMETER),
            Self::AnotherParameter => parameter_arn(OTHER_PARAMETER),
        }
    }
}

/// One task role a launch names, what its one statement allows, and therefore what the ONE program
/// below observes.
struct ReadRow {
    case: &'static str,
    /// The family its revision is registered under, which is also its role's name.
    family: &'static str,
    /// The actions its one statement lists.
    actions: &'static [&'static str],
    /// The resource that statement covers.
    scope: Scope,
    /// Whether Systems Manager serves the read that role's session makes.
    served: bool,
}

/// The task roles the second test launches a task for. The rows differ along what the role's
/// document covers — whether the single-parameter read is listed at all, and which resource the
/// grant is scoped to — and by nothing about the program.
const READ_ROWS: &[ReadRow] = &[
    ReadRow {
        case: "a task role granting the read on every resource",
        family: "quartzreadsany",
        actions: &[READ_ACTION],
        scope: Scope::EveryResource,
        served: true,
    },
    ReadRow {
        case: "a task role granting the read on that parameter's own ARN",
        family: "quartzreadsthat",
        actions: &[READ_ACTION],
        scope: Scope::ThatParameter,
        served: true,
    },
    ReadRow {
        case: "a task role whose document omits the read altogether",
        family: "quartzreadsnone",
        actions: &["cloudwatch:PutMetricData"],
        scope: Scope::EveryResource,
        served: false,
    },
    ReadRow {
        case: "a task role granting the read on another parameter only",
        family: "quartzreadsother",
        actions: &[READ_ACTION],
        scope: Scope::AnotherParameter,
        served: false,
    },
];

/// The program every row's container runs: ONE read of the parameter the account holds, asking for
/// the one member of the answer it needs, with the command's own diagnostics folded onto the stream
/// the substitution captures — so whichever of the two the call produced is the word this container
/// reports. Written as one program for every row, so what differs between them is the task role's
/// document and nothing about the program.
fn program() -> String {
    format!(
        "if OUT=$(aws ssm get-parameter --name {PARAMETER} --query 'Parameter.Value' \
           --output text --no-cli-pager 2>&1); \
         then echo \"{READ_PREFIX}$OUT\"; else echo \"{REFUSED_PREFIX}$OUT\"; fi"
    )
}

/// Register one revision of `row`'s family whose single essential container runs that program
/// through a shell and delivers its output through the `awslogs` driver.
///
/// `entryPoint` is stated because the image's own entry point is the CLI itself: "the entry point
/// that's passed to the container" (`ContainerDefinition$entryPoint`) is what the runtime exec's,
/// so a task definition carrying a script states the shell there.
async fn register_reader(router: &MultiServiceRouter, row: &ReadRow, execution_role_arn: &str) {
    ecs_ok(
        router,
        row.case,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "executionRoleArn": execution_role_arn,
            "taskRoleArn": format!(
                "arn:aws:iam::{}:role/{}",
                engine::emulator_account_id(),
                row.family
            ),
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "entryPoint": ["bash", "-c"],
                "command": [program()],
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": REGION,
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            }],
        }),
    )
    .await;
}

/// `RunTask` one Fargate task of `row`'s family in `subnet`, with a public address as a task that
/// fetches its image from a public registry is launched with, and answer its ARN.
async fn run_reader(router: &MultiServiceRouter, row: &ReadRow, subnet: &str) -> String {
    let answer = ecs_ok(
        router,
        row.case,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": row.family,
            "count": 1,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": { "subnets": [subnet], "assignPublicIp": "ENABLED" }
            },
        }),
    )
    .await;
    assert_eq!(
        answer["failures"].as_array().map(Vec::len).unwrap_or(0),
        0,
        "case {:?}: expected no failure beside the placed task, got {answer}",
        row.case
    );
    answer["tasks"][0]["taskArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected RunTask to place one task, got {answer}",
                row.case
            )
        })
        .to_string()
}

/// The lines the stream of the task `arn` holds, in order, and an empty list while nothing has been
/// delivered to it yet.
async fn delivered_lines(router: &MultiServiceRouter, arn: &str) -> Vec<String> {
    let task_id = arn.rsplit('/').next().unwrap_or_default();
    let (status, read) = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}"),
            "startFromHead": true,
        }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    read["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect()
}

/// The one line a container reported its own outcome on, looked at again until it has been
/// delivered or [`DEADLINE`] passes.
async fn reported_outcome(router: &MultiServiceRouter, case: &str, arn: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let lines = delivered_lines(router, arn).await;
        if let Some(line) = lines
            .iter()
            .find(|line| line.starts_with(READ_PREFIX) || line.starts_with(REFUSED_PREFIX))
        {
            return line.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the container to report a line beginning \
             {READ_PREFIX:?} or {REFUSED_PREFIX:?}, got its own lines {lines:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// RULE: a container's own parameter read is decided against the identity-based documents in force
/// on the TASK ROLE, over both the action and the resource — so a role that does not allow
/// `ssm:GetParameter` on the parameter the command names has that read refused with
/// `AccessDeniedException`, and the refusal is what the container's program observes, while the
/// granted twin is answered the value the account holds.
#[tokio::test]
async fn a_task_roles_grant_decides_its_containers_own_parameter_read() {
    let case = "the parameter read a container makes as its task role";
    let (router, engine) = emulator();
    let subnet = given_the_network(&router, &engine, case).await;
    let execution = given_the_execution_role(&router, case, "quartzreaderexec").await;

    ssm_ok(
        &router,
        case,
        "PutParameter",
        json!({ "Name": PARAMETER, "Value": PARAMETER_VALUE, "Type": "String" }),
    )
    .await;
    ssm_ok(
        &router,
        case,
        "PutParameter",
        json!({ "Name": OTHER_PARAMETER, "Value": OTHER_PARAMETER_VALUE, "Type": "String" }),
    )
    .await;

    for row in READ_ROWS {
        role(&router, row.case, row.family).await;
        grant(
            &router,
            row.case,
            row.family,
            "what-this-task-may-do",
            row.actions,
            &row.scope.resource(),
        )
        .await;
    }

    // Every task is launched FIRST and polled afterwards: they run in parallel in the one
    // emulator, so this suite waits for the slowest rather than for their sum.
    let mut launched: Vec<(&ReadRow, String)> = Vec::new();
    for row in READ_ROWS {
        register_reader(&router, row, &execution).await;
        launched.push((row, run_reader(&router, row, &subnet).await));
    }

    let read_arn = parameter_arn(PARAMETER);
    for (row, arn) in &launched {
        let case = row.case;
        let line = reported_outcome(&router, case, arn).await;

        if row.served {
            let value = line.strip_prefix(READ_PREFIX).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the container to report a served read beginning \
                     {READ_PREFIX:?}, got {line:?}"
                )
            });
            // The value is the account's own, selected down to the one member the command asked
            // for — so the read really reached the parameter store.
            assert_eq!(
                value, PARAMETER_VALUE,
                "case {case:?}: expected the container to report the value the account holds, \
                 got {value:?}"
            );
            continue;
        }

        let refusal = line.strip_prefix(REFUSED_PREFIX).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the container to report a refused read beginning \
                 {REFUSED_PREFIX:?}, got {line:?}"
            )
        });
        // The CLI's own sentence for a call a service refused, naming the error class and the
        // operation the command performed.
        let answered = format!(
            "An error occurred ({DENIAL_CODE}) when calling the {READ_OPERATION} operation:"
        );
        assert!(
            refusal.contains(&answered),
            "case {case:?}: expected the refusal to carry {answered:?}, got {refusal:?}"
        );
        // IAM's own sentence inside it: the withheld action and the resource the read addressed.
        let withheld = format!("is not authorized to perform: {READ_ACTION} on resource: {read_arn}");
        assert!(
            refusal.contains(&withheld),
            "case {case:?}: expected the refusal to carry {withheld:?}, got {refusal:?}"
        );
        // And WHO it was refused as: the session of the TASK role the launch resolved, never the
        // execution role's.
        let session = format!("assumed-role/{}/", row.family);
        assert!(
            refusal.contains(&session),
            "case {case:?}: expected the refusal to name the task role's own session {session:?}, \
             got {refusal:?}"
        );
        assert!(
            !refusal.contains(PARAMETER_VALUE),
            "case {case:?}: expected a refused read to disclose nothing of the value, got \
             {refusal:?}"
        );
    }
}
