// SPDX-License-Identifier: CC0-1.0

//! The CloudWatch alarms a target-tracking policy whose metric is CUSTOMIZED is provisioned
//! with, in both forms a customized specification may state that metric in.
//!
//! The rule under test: "The CloudWatch alarms created for the target tracking scaling policy"
//! (`PolicyARNType$Alarms`) are created for a target-tracking policy whatever form its
//! configuration states its metric in, and each alarm grades the metric in THAT form — a
//! customized specification that names one metric (`CustomizedMetricSpecification$Namespace`,
//! `$MetricName`, `$Statistic`, `$Unit`, `$Dimensions`, `$Period`) gives alarms over that one
//! series, and one stated as "the metrics to include in the target tracking scaling policy, as
//! a metric data query […] both raw metric and metric math expressions"
//! (`CustomizedMetricSpecification$Metrics`) gives alarms over that query array, expression
//! included. The two forms fill disjoint alarm members, so neither alarm carries the other's.
//!
//! What each row asserts, over a table whose rows differ in the FORM the metric is stated in,
//! in how many queries the array holds, in whether the result is a raw metric or an expression,
//! in the dimensions and periods the queries name, and in whether scaling in is disabled:
//!
//! 1. the put answers one `Alarms` entry per direction the policy can scale
//!    ([`TargetTrackingConfiguration$DisableScaleIn`]: "If scaling in is disabled, the target
//!    tracking scaling policy doesn't remove instances from the Auto Scaling group"), each
//!    named `TargetTracking-<group>-Alarm{High,Low}-<id>`;
//! 2. CloudWatch's own `DescribeAlarms` resolves every answered alarm, and each one grades the
//!    metric the specification states, in the form it states it;
//! 3. each alarm acts on the policy it was created for, the scale-out alarm firing above the
//!    tracked value and the scale-in alarm below it;
//! 4. `DescribePolicies` reports the same alarm set the put answered.
//!
//! A second test pins the UPDATE arm of the same rule: re-putting one policy with its metric
//! stated in the other form keeps its alarms and rewrites what they grade, so a policy never
//! leaves an alarm behind that watches a metric it no longer tracks.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;
use service_com_amazonaws_cloudwatch_graniteserviceversion20100801 as cloudwatch_service;

use crate::support::{borrowed, json_rpc, new_engine, p, query, tag_values};

/// The launch source every group in this suite is created from — a launch TEMPLATE, because no
/// account can create a launch configuration.
const LAUNCH_SOURCE: (&str, &str) = ("LaunchTemplate.LaunchTemplateName", "lt-1");

/// The signing name a client scopes a CloudWatch request to.
const CLOUDWATCH_SIGNING_NAME: &str = "monitoring";

/// The `x-amz-target` prefix CloudWatch's awsJson protocol names its operations under.
const CLOUDWATCH_TARGET_PREFIX: &str = "GraniteServiceVersion20100801";

/// The awsJson version a CloudWatch client sends.
const CLOUDWATCH_JSON_VERSION: &str = "1.0";

/// The wire prefix of the member a target-tracking put carries its customized metric under.
const CUSTOMIZED: &str = "TargetTrackingConfiguration.CustomizedMetricSpecification";

/// The period a query that states none is retrieved at: "The period of the metric in seconds.
/// The default value is 60." (`TargetTrackingMetricStat$Period`).
const DEFAULT_PERIOD: i64 = 60;

/// A router carrying Amazon EC2 Auto Scaling and CloudWatch on ONE engine: the alarms a
/// target-tracking policy mints are CloudWatch's own resources, so they are read back through
/// CloudWatch's own API.
fn router() -> MultiServiceRouter {
    let engine = new_engine();
    crate::support::seed_launch_templates(&engine, &[LAUNCH_SOURCE.1]);
    let mut router = MultiServiceRouter::new();
    router.register_service(autoscaling::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(cloudwatch_service::EmulatedService::new(Arc::clone(&engine)));
    router
}

/// Create one group and assert the create succeeded.
async fn create_group(router: &MultiServiceRouter, name: &str) {
    let (status, body) = query(
        router,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", name),
            LAUNCH_SOURCE,
            ("MinSize", "0"),
            ("MaxSize", "4"),
            ("DesiredCapacity", "0"),
            ("AvailabilityZones.member.1", "us-west-2a"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the group {name:?} must be created, got {status} with {body:?}"
    );
}

/// POST one `PutScalingPolicy` and answer its status and body.
async fn put_policy(
    router: &MultiServiceRouter,
    group: &str,
    policy: &str,
    extra: &[(String, String)],
) -> (u16, String) {
    let mut params = vec![p("AutoScalingGroupName", group), p("PolicyName", policy)];
    params.extend_from_slice(extra);
    query(router, "PutScalingPolicy", &borrowed(&params)).await
}

/// The alarms CloudWatch's own store holds under the given names.
async fn alarms_named(router: &MultiServiceRouter, names: &[String]) -> Vec<Value> {
    let (status, answer) = json_rpc(
        router,
        CLOUDWATCH_SIGNING_NAME,
        CLOUDWATCH_TARGET_PREFIX,
        CLOUDWATCH_JSON_VERSION,
        "DescribeAlarms",
        json!({"AlarmNames": names, "AlarmTypes": ["MetricAlarm"]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeAlarms must succeed, got {status} with {answer}"
    );
    answer
        .pointer("/MetricAlarms")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The string member `name` of one reported alarm, or the empty string where it carries none.
fn member(alarm: &Value, name: &str) -> String {
    alarm
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The alarm names `DescribePolicies` reports for one policy.
async fn reported_alarms(router: &MultiServiceRouter, group: &str, policy: &str) -> Vec<String> {
    let (status, body) = query(
        router,
        "DescribePolicies",
        &[
            ("AutoScalingGroupName", group),
            ("PolicyNames.member.1", policy),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribePolicies must succeed, got {status} with {body:?}"
    );
    tag_values(&body, "AlarmName")
}

/// One entry of the `Metrics` array a row's put sends, as the model states one:
/// `TargetTrackingMetricDataQuery` — an `Id`, either an `Expression` or a `MetricStat`, a
/// `Label`, and the `ReturnData` switch naming the query the policy is based on.
struct SentQuery {
    id: &'static str,
    expression: Option<&'static str>,
    /// `(Namespace, MetricName, Stat)` of a query that RETRIEVES a metric.
    metric: Option<(&'static str, &'static str, &'static str)>,
    /// `TargetTrackingMetricStat$Unit`, where the query names one.
    unit: Option<&'static str>,
    /// `TargetTrackingMetricStat$Period`, where the query names one.
    period: Option<i64>,
    /// `Metric$Dimensions`, in the order the query names them.
    dimensions: Vec<(&'static str, &'static str)>,
    label: Option<&'static str>,
    return_data: Option<bool>,
}

impl SentQuery {
    /// The request parameters this query is sent as, under the array entry `index` (1-based).
    fn params(&self, index: usize) -> Vec<(String, String)> {
        let at = format!("{CUSTOMIZED}.Metrics.member.{index}");
        let mut params = vec![p(&format!("{at}.Id"), self.id)];
        if let Some(expression) = self.expression {
            params.push(p(&format!("{at}.Expression"), expression));
        }
        if let Some((namespace, metric_name, stat)) = self.metric {
            params.push(p(&format!("{at}.MetricStat.Metric.Namespace"), namespace));
            params.push(p(&format!("{at}.MetricStat.Metric.MetricName"), metric_name));
            params.push(p(&format!("{at}.MetricStat.Stat"), stat));
            if let Some(unit) = self.unit {
                params.push(p(&format!("{at}.MetricStat.Unit"), unit));
            }
            if let Some(period) = self.period {
                params.push(p(&format!("{at}.MetricStat.Period"), period.to_string()));
            }
            for (ordinal, (name, value)) in self.dimensions.iter().enumerate() {
                let dimension = format!(
                    "{at}.MetricStat.Metric.Dimensions.member.{}",
                    ordinal + 1
                );
                params.push(p(&format!("{dimension}.Name"), *name));
                params.push(p(&format!("{dimension}.Value"), *value));
            }
        }
        if let Some(label) = self.label {
            params.push(p(&format!("{at}.Label"), label));
        }
        if let Some(return_data) = self.return_data {
            params.push(p(&format!("{at}.ReturnData"), return_data.to_string()));
        }
        params
    }

    /// The entry a created alarm must report for this query: the same query, member for member,
    /// with the documented default filling the period a retrieving query left unstated and a
    /// metric's dimensions reported as the list it named — the empty one where it named none.
    fn expected(&self) -> Value {
        let mut expected = json!({"Id": self.id});
        if let Some(expression) = self.expression {
            expected["Expression"] = json!(expression);
        }
        if let Some((namespace, metric_name, stat)) = self.metric {
            let dimensions: Vec<Value> = self
                .dimensions
                .iter()
                .map(|(name, value)| json!({"Name": name, "Value": value}))
                .collect();
            let mut stat_object = json!({
                "Metric": {
                    "Namespace": namespace,
                    "MetricName": metric_name,
                    "Dimensions": dimensions,
                },
                "Period": self.period.unwrap_or(DEFAULT_PERIOD),
                "Stat": stat,
            });
            if let Some(unit) = self.unit {
                stat_object["Unit"] = json!(unit);
            }
            expected["MetricStat"] = stat_object;
        }
        if let Some(label) = self.label {
            expected["Label"] = json!(label);
        }
        if let Some(return_data) = self.return_data {
            expected["ReturnData"] = json!(return_data);
        }
        expected
    }
}

/// The form a row states its customized metric in, and so the form its alarms grade it in.
enum WatchedForm {
    /// One NAMED series: the namespace, metric name, statistic, unit, period and dimensions the
    /// specification describes it with.
    Series {
        namespace: &'static str,
        metric_name: &'static str,
        statistic: &'static str,
        unit: Option<&'static str>,
        period: Option<i64>,
        dimensions: Vec<(&'static str, &'static str)>,
    },
    /// A metric data query array.
    Queries(Vec<SentQuery>),
}

impl WatchedForm {
    /// The customized-specification parameters this form is sent as.
    fn params(&self) -> Vec<(String, String)> {
        match self {
            Self::Series {
                namespace,
                metric_name,
                statistic,
                unit,
                period,
                dimensions,
            } => {
                let mut params = vec![
                    p(&format!("{CUSTOMIZED}.Namespace"), *namespace),
                    p(&format!("{CUSTOMIZED}.MetricName"), *metric_name),
                    p(&format!("{CUSTOMIZED}.Statistic"), *statistic),
                ];
                if let Some(unit) = unit {
                    params.push(p(&format!("{CUSTOMIZED}.Unit"), *unit));
                }
                if let Some(period) = period {
                    params.push(p(&format!("{CUSTOMIZED}.Period"), period.to_string()));
                }
                for (ordinal, (name, value)) in dimensions.iter().enumerate() {
                    let at = format!("{CUSTOMIZED}.Dimensions.member.{}", ordinal + 1);
                    params.push(p(&format!("{at}.Name"), *name));
                    params.push(p(&format!("{at}.Value"), *value));
                }
                params
            }
            Self::Queries(queries) => queries
                .iter()
                .enumerate()
                .flat_map(|(index, sent)| sent.params(index + 1))
                .collect(),
        }
    }

    /// Assert one reported alarm grades the metric in THIS form, and carries none of the
    /// members the other form fills.
    fn assert_graded(&self, case: &str, alarm: &Value) {
        let name = member(alarm, "AlarmName");
        match self {
            Self::Series {
                namespace,
                metric_name,
                statistic,
                unit,
                period,
                dimensions,
            } => {
                for (member_name, expected) in [
                    ("Namespace", *namespace),
                    ("MetricName", *metric_name),
                    ("Statistic", *statistic),
                ] {
                    let actual = member(alarm, member_name);
                    assert_eq!(
                        actual, expected,
                        "case {case:?}: alarm {name:?} must grade {member_name} {expected:?}, \
                         got {actual:?}"
                    );
                }
                let actual_unit = alarm.get("Unit").and_then(Value::as_str);
                assert_eq!(
                    actual_unit, *unit,
                    "case {case:?}: alarm {name:?} must grade the unit {unit:?}, got \
                     {actual_unit:?}"
                );
                let actual_period = alarm.get("Period").and_then(Value::as_i64);
                assert_eq!(
                    actual_period,
                    Some(period.unwrap_or(DEFAULT_PERIOD)),
                    "case {case:?}: alarm {name:?} must grade the period \
                     {:?}, got {actual_period:?}",
                    period.unwrap_or(DEFAULT_PERIOD)
                );
                let expected_dimensions: Vec<Value> = dimensions
                    .iter()
                    .map(|(name, value)| json!({"Name": name, "Value": value}))
                    .collect();
                let actual_dimensions = alarm.get("Dimensions").cloned().unwrap_or(Value::Null);
                assert_eq!(
                    actual_dimensions,
                    Value::Array(expected_dimensions.clone()),
                    "case {case:?}: alarm {name:?} must grade the dimensions \
                     {expected_dimensions:?}, got {actual_dimensions:?}"
                );
                assert!(
                    alarm.get("Metrics").is_none(),
                    "case {case:?}: alarm {name:?} grades one named series, so it must carry no \
                     Metrics array, got {:?}",
                    alarm.get("Metrics")
                );
            }
            Self::Queries(queries) => {
                let expected: Vec<Value> = queries.iter().map(SentQuery::expected).collect();
                let actual = alarm.get("Metrics").cloned().unwrap_or(Value::Null);
                assert_eq!(
                    actual,
                    Value::Array(expected.clone()),
                    "case {case:?}: alarm {name:?} must grade the query array {expected:?}, got \
                     {actual:?}"
                );
                // The query array IS what this alarm grades, so the members that describe one
                // named series are unset: a reader cannot be left two different metrics.
                for member_name in [
                    "Namespace",
                    "MetricName",
                    "Statistic",
                    "Unit",
                    "Period",
                    "Dimensions",
                ] {
                    assert!(
                        alarm.get(member_name).is_none(),
                        "case {case:?}: alarm {name:?} grades a query array, so it must carry no \
                         {member_name}, got {:?}",
                        alarm.get(member_name)
                    );
                }
            }
        }
    }
}

/// One row: a customized metric specification, the value the policy keeps it at, and whether
/// the policy may scale in.
struct Case {
    case: &'static str,
    watched: WatchedForm,
    /// The value the policy keeps the metric at, as the request spells it — one per row, so the
    /// thresholds asserted below cannot pass by matching another row's value.
    target_value: &'static str,
    disable_scale_in: bool,
}

impl Case {
    /// The members this row's put carries.
    fn params(&self) -> Vec<(String, String)> {
        let mut params = vec![
            p("PolicyType", "TargetTrackingScaling"),
            p("TargetTrackingConfiguration.TargetValue", self.target_value),
        ];
        if self.disable_scale_in {
            params.push(p("TargetTrackingConfiguration.DisableScaleIn", "true"));
        }
        params.extend(self.watched.params());
        params
    }

    /// How many alarms the policy owes: the scale-out alarm always, and the scale-in alarm
    /// unless the configuration disabled scaling in.
    fn alarm_count(&self) -> usize {
        if self.disable_scale_in {
            1
        } else {
            2
        }
    }
}

/// The table: both forms a customized metric specification may state its metric in, and inside
/// the query form a row per shape of array — one raw metric alone, a math expression over one
/// metric, an expression over two metrics with dimensions and a stated period, and the same
/// with scaling in disabled.
fn table() -> Vec<Case> {
    vec![
        Case {
            case: "a named customized metric",
            watched: WatchedForm::Series {
                namespace: "Acme/Fleet",
                metric_name: "QueueDepth",
                statistic: "Average",
                unit: Some("Count"),
                period: None,
                dimensions: vec![("Queue", "orders")],
            },
            target_value: "42",
            disable_scale_in: false,
        },
        Case {
            case: "a query array holding one raw metric, which returns data by default",
            watched: WatchedForm::Queries(vec![SentQuery {
                id: "m1",
                expression: None,
                metric: Some(("Acme/Fleet", "Backlog", "Sum")),
                unit: None,
                period: None,
                dimensions: Vec::new(),
                label: None,
                return_data: None,
            }]),
            target_value: "55.5",
            disable_scale_in: false,
        },
        Case {
            case: "a math expression over one raw metric",
            watched: WatchedForm::Queries(vec![
                SentQuery {
                    id: "m1",
                    expression: None,
                    metric: Some(("Acme/Fleet", "Backlog", "Sum")),
                    unit: None,
                    period: None,
                    dimensions: Vec::new(),
                    label: None,
                    return_data: Some(false),
                },
                SentQuery {
                    id: "e1",
                    expression: Some("m1 / 2"),
                    metric: None,
                    unit: None,
                    period: None,
                    dimensions: Vec::new(),
                    label: Some("per-instance"),
                    return_data: Some(true),
                },
            ]),
            target_value: "10",
            disable_scale_in: false,
        },
        Case {
            case: "a math expression over two raw metrics, with dimensions, units and periods",
            watched: WatchedForm::Queries(vec![
                SentQuery {
                    id: "m1",
                    expression: None,
                    metric: Some(("Acme/Fleet", "Backlog", "Sum")),
                    unit: Some("Count"),
                    period: Some(10),
                    dimensions: vec![("Queue", "orders"), ("Shard", "a")],
                    label: Some("backlog"),
                    return_data: Some(false),
                },
                SentQuery {
                    id: "m2",
                    expression: None,
                    metric: Some(("Acme/Fleet", "InServiceCapacity", "Average")),
                    unit: None,
                    period: Some(30),
                    dimensions: vec![("Queue", "orders")],
                    label: None,
                    return_data: Some(false),
                },
                SentQuery {
                    id: "e1",
                    expression: Some("m1 / m2"),
                    metric: None,
                    unit: None,
                    period: None,
                    dimensions: Vec::new(),
                    label: Some("backlog per instance"),
                    return_data: Some(true),
                },
            ]),
            target_value: "3.25",
            disable_scale_in: false,
        },
        Case {
            case: "a math expression on a policy that may not scale in",
            watched: WatchedForm::Queries(vec![
                SentQuery {
                    id: "m1",
                    expression: None,
                    metric: Some(("Acme/Fleet", "Backlog", "Sum")),
                    unit: None,
                    period: None,
                    dimensions: Vec::new(),
                    label: None,
                    return_data: Some(false),
                },
                SentQuery {
                    id: "e1",
                    expression: Some("m1 * 100"),
                    metric: None,
                    unit: None,
                    period: None,
                    dimensions: Vec::new(),
                    label: None,
                    return_data: Some(true),
                },
            ]),
            target_value: "7",
            disable_scale_in: true,
        },
    ]
}

/// THE RULE: every row's put is provisioned with its alarms, CloudWatch holds each one, and
/// each one grades the metric in the form the specification stated it.
#[tokio::test]
async fn a_customized_target_tracking_policys_alarms_grade_the_form_its_metric_is_stated_in() {
    let router = router();
    let group = "asg-customized-alarms";
    create_group(&router, group).await;

    for (index, case) in table().into_iter().enumerate() {
        let label = case.case;
        let policy_name = format!("customized-{index}");
        let (status, body) = put_policy(&router, group, &policy_name, &case.params()).await;
        assert_eq!(
            status, 200,
            "case {label:?}: expected HTTP 200, got {status} with {body:?}"
        );

        let answered = tag_values(&body, "AlarmName");
        assert_eq!(
            answered.len(),
            case.alarm_count(),
            "case {label:?}: expected {} alarm(s) in the put's own answer, got {answered:?}",
            case.alarm_count()
        );
        let arns = tag_values(&body, "AlarmARN");
        assert_eq!(
            arns.len(),
            answered.len(),
            "case {label:?}: every answered alarm must carry its ARN, got {arns:?} for \
             {answered:?}"
        );
        for name in &answered {
            let expected_prefix = format!("TargetTracking-{group}-Alarm");
            assert!(
                name.starts_with(&expected_prefix),
                "case {label:?}: an alarm of this policy must be named \
                 {expected_prefix:?}{{High,Low}}-<id>, got {name:?}"
            );
        }

        let reported = alarms_named(&router, &answered).await;
        assert_eq!(
            reported.len(),
            answered.len(),
            "case {label:?}: CloudWatch must hold every alarm the policy reports, got \
             {reported:?} for {answered:?}"
        );

        let target_value: f64 = case
            .target_value
            .parse()
            .expect("the row's target value is a number");
        let mut scale_out = 0usize;
        let mut scale_in = 0usize;
        for alarm in &reported {
            let name = member(alarm, "AlarmName");
            case.watched.assert_graded(label, alarm);

            let actions: Vec<String> = alarm
                .get("AlarmActions")
                .and_then(Value::as_array)
                .map(|actions| {
                    actions
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            assert!(
                actions.iter().any(|action| action.ends_with(&policy_name)),
                "case {label:?}: alarm {name:?} must act on the policy {policy_name:?}, got \
                 {actions:?}"
            );

            let threshold = alarm.get("Threshold").and_then(Value::as_f64);
            let comparison = member(alarm, "ComparisonOperator");
            if comparison == "GreaterThanThreshold" {
                scale_out += 1;
                assert_eq!(
                    threshold,
                    Some(target_value),
                    "case {label:?}: the scale-out alarm {name:?} must fire above the tracked \
                     value {target_value}, got {threshold:?}"
                );
            } else {
                scale_in += 1;
                assert_eq!(
                    comparison, "LessThanThreshold",
                    "case {label:?}: alarm {name:?} must compare the metric to its threshold \
                     from one side or the other, got {comparison:?}"
                );
                let threshold = threshold.unwrap_or_else(|| {
                    panic!("case {label:?}: alarm {name:?} must carry a threshold")
                });
                assert!(
                    threshold < target_value,
                    "case {label:?}: the scale-in alarm {name:?} must fire below the tracked \
                     value {target_value}, got {threshold}"
                );
            }
        }
        let expected_pair = (1, usize::from(!case.disable_scale_in));
        assert_eq!(
            (scale_out, scale_in),
            expected_pair,
            "case {label:?}: expected {expected_pair:?} as the (scale-out, scale-in) alarm \
             counts, got {:?} from {reported:?}",
            (scale_out, scale_in)
        );

        // The policy REPORTS the alarms the store holds for it, so a client reading it back
        // finds the same set the put answered.
        let mut read_back = reported_alarms(&router, group, &policy_name).await;
        read_back.sort();
        let mut expected = answered.clone();
        expected.sort();
        assert_eq!(
            read_back, expected,
            "case {label:?}: DescribePolicies must report the alarms the put answered, got \
             {read_back:?} for {expected:?}"
        );
    }
}

/// The UPDATE arm: a policy re-put with its metric stated in the other form keeps its alarms
/// and rewrites what they grade, so no alarm is left watching a metric the policy dropped.
#[tokio::test]
async fn re_putting_a_policy_in_the_other_metric_form_rewrites_the_alarms_it_already_has() {
    let router = router();
    let group = "asg-customized-alarm-update";
    create_group(&router, group).await;
    let policy_name = "switched";

    let named = Case {
        case: "the policy's metric named",
        watched: WatchedForm::Series {
            namespace: "Acme/Fleet",
            metric_name: "Backlog",
            statistic: "Sum",
            unit: None,
            period: Some(30),
            dimensions: vec![("Queue", "orders")],
        },
        target_value: "12",
        disable_scale_in: false,
    };
    let queried = Case {
        case: "the same policy's metric as a math expression",
        watched: WatchedForm::Queries(vec![
            SentQuery {
                id: "m1",
                expression: None,
                metric: Some(("Acme/Fleet", "Backlog", "Sum")),
                unit: None,
                period: Some(30),
                dimensions: vec![("Queue", "orders")],
                label: None,
                return_data: Some(false),
            },
            SentQuery {
                id: "e1",
                expression: Some("m1 / 4"),
                metric: None,
                unit: None,
                period: None,
                dimensions: Vec::new(),
                label: Some("per-instance"),
                return_data: Some(true),
            },
        ]),
        target_value: "12",
        disable_scale_in: false,
    };

    let (status, body) = put_policy(&router, group, policy_name, &named.params()).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200, got {status} with {body:?}",
        named.case
    );
    let mut first = tag_values(&body, "AlarmName");
    first.sort();
    assert_eq!(
        first.len(),
        2,
        "case {:?}: expected the scale-out and the scale-in alarm, got {first:?}",
        named.case
    );
    for alarm in &alarms_named(&router, &first).await {
        named.watched.assert_graded(named.case, alarm);
    }

    let (status, body) = put_policy(&router, group, policy_name, &queried.params()).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200, got {status} with {body:?}",
        queried.case
    );
    let mut second = tag_values(&body, "AlarmName");
    second.sort();
    assert_eq!(
        second, first,
        "case {:?}: a re-put of one policy keeps the alarms it already has, got {second:?} for \
         {first:?}",
        queried.case
    );
    let reported = alarms_named(&router, &second).await;
    assert_eq!(
        reported.len(),
        second.len(),
        "case {:?}: CloudWatch must hold every alarm the policy reports, got {reported:?} for \
         {second:?}",
        queried.case
    );
    for alarm in &reported {
        queried.watched.assert_graded(queried.case, alarm);
    }
}
