// SPDX-License-Identifier: CC0-1.0

//! What a Compute Optimizer recommendation SUMMARY prices, once the account has stored a
//! recommendation preference.
//!
//! RULE under test: a summary of a resource type is a roll-up of the SAME recommendations the
//! per-resource reader of that type reports, computed under the preferences in force for each
//! resource — so what it says adopting them saves is the saving of the option that reader ranks
//! first (nothing at all for a resource the preferences leave no option of), and the workload
//! types it groups those savings by are the ones that reader reports for the resource, which it
//! reports none of once the account deactivated the inference. A summary that priced a candidate
//! the preference excludes would let a client read a saving for an instance type no other answer
//! about the same resource offers.
//!
//! Only a cross-service suite can drive the Amazon EC2 instance half of that rule: an instance
//! recommendation is computed over the instances AMAZON EC2 holds for the account and the
//! utilization published for each of them in CLOUDWATCH, so all three services are mounted on
//! ONE engine — as `core/router/src/lib.rs` mounts them — and each resource lives in the store
//! that owns it before Compute Optimizer is asked about it. The Auto Scaling group half is
//! driven beside it in the same answer, because one summary set reports both groups and the two
//! halves are the same rule.
//!
//! The ORACLE of every row is what the per-resource readers report in the SAME store, so nothing
//! below restates an instance type, a price or a saving the analysis happens to hold. The rows
//! span what the rule generalises over: the forms a stored preference takes (an exclude list
//! naming a candidate family, an include list naming one family, an exclude list that leaves no
//! candidate at all, a CPU headroom a candidate has to carry) and the inference preference the
//! workload grouping follows — up to the preference that leaves a resource no option.
//!
//! Nothing here waits a fixed time: the analysis an enrollment starts is made due by moving the
//! stored enrollment instant back a span, so no assertion depends on how fast the host runs.

use std::collections::BTreeMap;
use std::sync::Arc;

use aws_smithy_types::DateTime;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state as cloudwatch;
use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state as compute_optimizer;
use service_com_amazonaws_ec2_amazonec2 as ec2;

/// The Region every request below is signed for: the SigV4 credential scope is what routes a
/// request and names the regional endpoint it addressed.
const REGION: &str = "us-east-1";

/// The one account this emulator presents, and so the account that owns every resource here.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The Availability Zone the analysed instances are placed in — a zone of [`REGION`], so they are
/// instances of the Region every request here is signed for.
const INSTANCE_ZONE: &str = "us-east-1a";

/// How many entries `inferredWorkloadSavings` reports: "The array contains the top five savings
/// opportunites for the instances that run inferred workload types"
/// (`RecommendationSummary$inferredWorkloadSavings`).
const TOP_INFERRED_WORKLOAD_SAVINGS: usize = 5;

/// How far apart two money figures may be and still be the same figure: both sides are rounded
/// to the cent, so a difference below one is rounding and nothing else.
const CENT: f64 = 0.01;

/// One Amazon EC2 instance of the account, as this fixture declares it.
struct AnalysedInstance {
    /// The instance id Amazon EC2 holds it under.
    instance_id: &'static str,
    /// The instance type it runs.
    instance_type: &'static str,
    /// The program its guest RUNS, which is what an inferred workload type is inferred from.
    program: Option<&'static str>,
    /// The CPU percentages published for it, as `(peak, the other reading)`.
    cpu: (f64, f64),
    /// The memory percentages the agent published for it, the same way.
    memory: (f64, f64),
}

/// The instances every emulator below starts with: they span what an instance recommendation
/// reaches — one whose workload fits on a smaller type (so adopting its option saves, and the
/// analysis offers a candidate per CPU architecture), one that outgrew its type (so its option
/// costs more and saves nothing) and one already at the capacity its workload needs (so the
/// analysis offers no option at all) — and two of them run a program a workload type is inferred
/// from, so the savings have more than one workload group to fall into.
const ANALYSED_INSTANCES: &[AnalysedInstance] = &[
    AnalysedInstance {
        instance_id: "i-0a1b2c3d4e5f71001",
        instance_type: "m5.2xlarge",
        program: Some("postgres"),
        cpu: (22.5, 12.0),
        memory: (31.0, 20.0),
    },
    AnalysedInstance {
        instance_id: "i-0a1b2c3d4e5f71002",
        instance_type: "m5.large",
        program: Some("redis-server"),
        cpu: (88.0, 64.0),
        memory: (97.0, 90.0),
    },
    AnalysedInstance {
        instance_id: "i-0a1b2c3d4e5f71003",
        instance_type: "m5.xlarge",
        program: None,
        cpu: (80.0, 60.0),
        memory: (80.0, 70.0),
    },
];

/// One resource's recommendation as its own reader reports it — the oracle every summary figure
/// below is computed from.
#[derive(Debug, Clone)]
struct Reported {
    /// The `Finding` the reader reports for the resource.
    finding: String,
    /// How many options the reader reports, i.e. how many candidates the preferences leave.
    options: usize,
    /// What adopting the option the reader ranks FIRST saves per month, and nothing where it
    /// reports no option.
    top_savings: f64,
    /// The workload types the reader reports for the resource, or `None` where it reports the
    /// member not at all.
    inferred_workload_types: Option<Vec<String>>,
}

/// One row: the preference the account stores before the answers are compared.
struct Row {
    case: &'static str,
    /// The `includeList` of the preferred-resource entry written, empty for a row that writes
    /// none.
    included: &'static [&'static str],
    /// Its `excludeList`, the same way.
    excluded: &'static [&'static str],
    /// Whether the row leaves the workload-type inference active.
    infers_workload_types: bool,
    /// The `CustomizableMetricHeadroom` a candidate instance type has to carry on top of the
    /// analysed CPU utilization, for a row that customizes the threshold
    /// (`smithy_query(query="shape",shape="CustomizableMetricHeadroom")`: PERCENT_30 | PERCENT_20
    /// | PERCENT_0 for CPU), or `None` for one that leaves the service's own.
    cpu_headroom: Option<&'static str>,
}

/// The rows this suite drives, the preference forms spanning what the rule generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no preference stored at all",
            included: &[],
            excluded: &[],
            infers_workload_types: true,
            cpu_headroom: None,
        },
        Row {
            case: "an exclude list naming one candidate family",
            included: &[],
            excluded: &["m5"],
            infers_workload_types: true,
            cpu_headroom: None,
        },
        Row {
            case: "an exclude list naming the other candidate family",
            included: &[],
            excluded: &["m6g"],
            infers_workload_types: true,
            cpu_headroom: None,
        },
        Row {
            case: "an include list naming one family",
            included: &["m5"],
            excluded: &[],
            infers_workload_types: true,
            cpu_headroom: None,
        },
        Row {
            case: "an exclude list that leaves no candidate at all",
            included: &[],
            excluded: &["*"],
            infers_workload_types: true,
            cpu_headroom: None,
        },
        Row {
            case: "the workload-type inference deactivated",
            included: &[],
            excluded: &[],
            infers_workload_types: false,
            cpu_headroom: None,
        },
        Row {
            case: "a CPU headroom every candidate has to carry",
            included: &[],
            excluded: &[],
            infers_workload_types: true,
            cpu_headroom: Some("PERCENT_30"),
        },
        Row {
            case: "an exclude list beside the inference deactivated",
            included: &[],
            excluded: &["m5"],
            infers_workload_types: false,
            cpu_headroom: None,
        },
    ]
}

/// A summary prices the options the per-resource reader of the same analysis reports, under
/// whatever preference the account stored, for both resource types whose recommendations are
/// rightsized from candidate instance types.
#[tokio::test]
async fn a_summary_prices_the_options_its_resource_readers_report() {
    let mut instance_savings: Vec<(&str, f64)> = Vec::new();
    let mut group_savings: Vec<(&str, f64)> = Vec::new();
    let mut saw_an_emptied_resource = false;
    let mut saw_a_workload_group = false;
    let mut saw_no_workload_group = false;

    for row in rows() {
        // A fresh emulator per row: what each row reads is its OWN write, not the last row's.
        let router = analysed_emulator().await;
        // The groups a preference is written at, read from the reader that reports them: an Auto
        // Scaling group preference names ONE group's ARN.
        let group_arns: Vec<String> = reported_groups(&router, row.case)
            .await
            .into_keys()
            .collect();
        assert!(
            !group_arns.is_empty(),
            "case {:?}: the analysis must hold an Auto Scaling group, or the group half proves \
             nothing",
            row.case
        );
        store_preferences(&router, &row, &group_arns).await;

        let instances = reported_instances(&router, row.case).await;
        let groups = reported_groups(&router, row.case).await;
        let summaries = summary_set(&router, row.case).await;

        for (resource_type, reported) in [
            (compute_optimizer::SOURCE_TYPE_EC2_INSTANCE, &instances),
            (compute_optimizer::SOURCE_TYPE_AUTO_SCALING_GROUP, &groups),
        ] {
            let summary = summary_of(row.case, &summaries, resource_type);
            assert_summary_agrees(row.case, resource_type, summary, reported);
        }

        instance_savings.push((row.case, expected_savings(&instances)));
        group_savings.push((row.case, expected_savings(&groups)));
        saw_an_emptied_resource |= instances
            .values()
            .chain(groups.values())
            .any(|reported| reported.options == 0);
        let workload_groups = expected_inferred_savings(&instances).len()
            + expected_inferred_savings(&groups).len();
        saw_a_workload_group |= workload_groups > 0;
        saw_no_workload_group |= workload_groups == 0;
    }

    // The table has teeth only if the preferences it writes actually move what the readers
    // report: a row whose saving differs from the baseline's is what a summary built from an
    // unfiltered candidate could not follow.
    for (what, savings) in [
        ("the instances", &instance_savings),
        ("the Auto Scaling groups", &group_savings),
    ] {
        let baseline = savings
            .first()
            .expect("the table holds at least the baseline row")
            .1;
        assert!(
            savings
                .iter()
                .any(|(_, value)| (value - baseline).abs() > CENT),
            "the preferences written must change what adopting the recommendations of {what} \
             saves, or the table proves nothing: got {savings:?} against the baseline {baseline}"
        );
        assert!(
            savings.iter().any(|(_, value)| *value < CENT),
            "a preference that leaves no candidate must leave {what} nothing to save, got \
             {savings:?}"
        );
    }
    assert!(
        saw_an_emptied_resource,
        "the table must hold a row that leaves a resource no option at all, or the empty case is \
         untested"
    );
    assert!(
        saw_a_workload_group && saw_no_workload_group,
        "the table must hold a row whose savings fall into a workload group and one whose do not, \
         or the inferred-workload half is untested"
    );
}

/// Every assertion one resource type's summary owes its own readers: the saving it reports, the
/// percentage beside it, the counts by finding, and the savings grouped by inferred workload
/// type.
fn assert_summary_agrees(
    case: &str,
    resource_type: &str,
    summary: &Value,
    reported: &BTreeMap<String, Reported>,
) {
    let expected = expected_savings(reported);
    let opportunity = &summary["savingsOpportunity"];
    let value = number(
        &opportunity["estimatedMonthlySavings"]["value"],
        case,
        resource_type,
    );
    assert!(
        (value - expected).abs() < CENT,
        "case {case:?}/{resource_type}: the summary saves what the readers of the same \
         recommendations report, expected {expected}, got {value} from {opportunity}"
    );
    let percentage = number(
        &opportunity["savingsOpportunityPercentage"],
        case,
        resource_type,
    );
    assert_eq!(
        percentage == 0.0,
        value == 0.0,
        "case {case:?}/{resource_type}: a percentage is zero exactly when the saving is, got \
         {percentage} for {value}"
    );

    // The counts by finding come from the same rows, so a group the summary prices is a group it
    // counts: a resource the preference left no option of is still one of the account's.
    for (finding, reported_as) in compute_optimizer::findings_reported_for(resource_type) {
        let counted = reported
            .values()
            .filter(|row| row.finding == *finding)
            .count() as f64;
        let entry = summary["summaries"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .find(|entry| entry["name"] == json!(reported_as))
            .unwrap_or_else(|| {
                panic!("case {case:?}/{resource_type}: {reported_as} must be counted, got {summary}")
            });
        let value = number(&entry["value"], case, resource_type);
        assert!(
            (value - counted).abs() < CENT,
            "case {case:?}/{resource_type}: expected {counted} resources at {reported_as}, got \
             {value}"
        );
    }

    let expected_inferred = expected_inferred_savings(reported);
    let reported_inferred: Vec<(Vec<String>, f64)> = summary["inferredWorkloadSavings"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            (
                strings(&entry["inferredWorkloadTypes"]),
                number(&entry["estimatedMonthlySavings"]["value"], case, resource_type),
            )
        })
        .collect();
    assert_eq!(
        reported_inferred.len(),
        expected_inferred.len(),
        "case {case:?}/{resource_type}: expected {expected_inferred:?} grouped by workload type, \
         got {reported_inferred:?}"
    );
    for (reported_entry, expected_entry) in reported_inferred.iter().zip(&expected_inferred) {
        assert_eq!(
            reported_entry.0, expected_entry.0,
            "case {case:?}/{resource_type}: expected the workload types {:?}, got {:?}",
            expected_entry.0, reported_entry.0
        );
        assert!(
            (reported_entry.1 - expected_entry.1).abs() < CENT,
            "case {case:?}/{resource_type}: expected {:?} to save {}, got {}",
            expected_entry.0,
            expected_entry.1,
            reported_entry.1
        );
    }
}

/// What adopting the reported recommendations saves per month: the saving of the option each
/// reader ranks first, summed over the resources it reports.
fn expected_savings(reported: &BTreeMap<String, Reported>) -> f64 {
    reported.values().map(|row| row.top_savings).sum()
}

/// The savings the reported recommendations group into by inferred workload type: what the
/// resources running the exact same set of workload types save together, largest first, at most
/// [`TOP_INFERRED_WORKLOAD_SAVINGS`] of them, and no group for a set that saves nothing — the
/// rule `RecommendationSummary$inferredWorkloadSavings` documents ("the savings are the sum of
/// the monthly savings from instances that run the exact combination of the inferred workload
/// types").
fn expected_inferred_savings(reported: &BTreeMap<String, Reported>) -> Vec<(Vec<String>, f64)> {
    let mut by_workload: BTreeMap<Vec<String>, f64> = BTreeMap::new();
    for row in reported.values() {
        let Some(types) = row.inferred_workload_types.as_ref() else {
            continue;
        };
        if types.is_empty() {
            continue;
        }
        *by_workload.entry(types.clone()).or_insert(0.0) += row.top_savings;
    }
    let mut savings: Vec<(Vec<String>, f64)> = by_workload
        .into_iter()
        .filter(|(_, value)| *value > 0.0)
        .collect();
    savings.sort_by(|left, right| right.1.total_cmp(&left.1));
    savings.truncate(TOP_INFERRED_WORKLOAD_SAVINGS);
    savings
}

/// Every Amazon EC2 instance recommendation the account holds, keyed by instance ARN.
async fn reported_instances(router: &MultiServiceRouter, case: &str) -> BTreeMap<String, Reported> {
    let body = served(
        router,
        case,
        "GetEC2InstanceRecommendations",
        json!({"maxResults": 100}),
    )
    .await;
    read_recommendations(case, &body, "instanceRecommendations", "instanceArn")
}

/// Every Auto Scaling group recommendation the account holds, keyed by group ARN.
async fn reported_groups(router: &MultiServiceRouter, case: &str) -> BTreeMap<String, Reported> {
    let body = served(
        router,
        case,
        "GetAutoScalingGroupRecommendations",
        json!({"maxResults": 100}),
    )
    .await;
    read_recommendations(
        case,
        &body,
        "autoScalingGroupRecommendations",
        "autoScalingGroupArn",
    )
}

/// The recommendations one reader's answer carries, read the same way for either resource type:
/// the finding, how many options it reports, what the option it ranks FIRST saves, and the
/// workload types it reports for the resource.
fn read_recommendations(
    case: &str,
    body: &Value,
    items: &str,
    identity: &str,
) -> BTreeMap<String, Reported> {
    body[items]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: {items} must be a list, got {body}"))
        .iter()
        .map(|recommendation| {
            let arn = recommendation[identity]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a recommendation names its resource, got {recommendation}")
                })
                .to_string();
            let options = recommendation["recommendationOptions"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let top = options
                .iter()
                .find(|option| option["rank"] == json!(1))
                .or_else(|| options.first());
            let top_savings = top
                .map(|option| {
                    option["savingsOpportunity"]["estimatedMonthlySavings"]["value"]
                        .as_f64()
                        .unwrap_or_else(|| {
                            panic!(
                                "case {case:?}: the top option of {arn} states what it saves, got \
                                 {option}"
                            )
                        })
                })
                .unwrap_or(0.0);
            let reported = Reported {
                finding: recommendation["finding"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                options: options.len(),
                top_savings,
                inferred_workload_types: recommendation["inferredWorkloadTypes"]
                    .as_array()
                    .map(|_| strings(&recommendation["inferredWorkloadTypes"])),
            };
            (arn, reported)
        })
        .collect()
}

/// Store the preference one row writes, for both resource types the rule covers: at the account
/// scope for the Amazon EC2 instances, and at each group's own `ResourceArn` scope for the Auto
/// Scaling groups — "you can create recommendation preferences for Auto Scaling groups only at
/// the resource level by specifying a scope name of ResourceArn and a scope value of the Auto
/// Scaling group Amazon Resource Name (ARN)" (`PutRecommendationPreferences$scope`).
///
/// A row that writes nothing stores nothing: the preferences in force are then the service's own
/// defaults, which is the baseline every other row is read against.
async fn store_preferences(router: &MultiServiceRouter, row: &Row, group_arns: &[String]) {
    let preferred = preferred_resource_entry(row);
    let mut instance_request = json!({
        "resourceType": compute_optimizer::RESOURCE_TYPE_EC2_INSTANCE,
        "scope": {"name": "AccountId", "value": ACCOUNT},
    });
    let mut group_members = json!({});
    let mut writes_instance = false;
    let mut writes_group = false;
    if let Some(entry) = &preferred {
        instance_request["preferredResources"] = json!([entry]);
        group_members["preferredResources"] = json!([entry]);
        writes_instance = true;
        writes_group = true;
    }
    if !row.infers_workload_types {
        instance_request["inferredWorkloadTypes"] = json!("Inactive");
        group_members["inferredWorkloadTypes"] = json!("Inactive");
        writes_instance = true;
        writes_group = true;
    }
    if let Some(headroom) = row.cpu_headroom {
        // "You can only set CPU and memory utilization preferences for the Amazon EC2 instance
        // resource type" (`PutRecommendationPreferences$utilizationPreferences`), so this half of
        // a row is written for the instances alone.
        instance_request["utilizationPreferences"] = json!([{
            "metricName": "CpuUtilization",
            "metricParameters": {"headroom": headroom},
        }]);
        writes_instance = true;
    }
    if writes_instance {
        served(
            router,
            row.case,
            "PutRecommendationPreferences",
            instance_request,
        )
        .await;
    }
    if !writes_group {
        return;
    }
    for arn in group_arns {
        let mut request = group_members.clone();
        request["resourceType"] = json!(compute_optimizer::RESOURCE_TYPE_AUTO_SCALING_GROUP);
        request["scope"] = json!({"name": "ResourceArn", "value": arn});
        served(router, row.case, "PutRecommendationPreferences", request).await;
    }
}

/// The `PreferredResource` entry a row writes, or `None` for a row that states no list: an entry
/// names which resource type values are considered, so a row with neither list writes no entry at
/// all rather than an empty one.
fn preferred_resource_entry(row: &Row) -> Option<Value> {
    if row.included.is_empty() && row.excluded.is_empty() {
        return None;
    }
    let mut entry = json!({"name": "Ec2InstanceTypes"});
    if !row.included.is_empty() {
        entry["includeList"] = json!(row.included);
    }
    if !row.excluded.is_empty() {
        entry["excludeList"] = json!(row.excluded);
    }
    Some(entry)
}

/// The whole summary set of the account, which one answer carries.
async fn summary_set(router: &MultiServiceRouter, case: &str) -> Value {
    served(router, case, "GetRecommendationSummaries", json!({})).await
}

/// The summary of one resource type in an answer.
fn summary_of<'a>(case: &str, body: &'a Value, resource_type: &str) -> &'a Value {
    body["recommendationSummaries"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .find(|summary| summary["recommendationResourceType"] == json!(resource_type))
        .unwrap_or_else(|| panic!("case {case:?}: {resource_type} must be summarised, got {body}"))
}

/// One Compute Optimizer call that must be served.
async fn served(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: Value,
) -> Value {
    let (status, body) = call(router, operation, request.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {operation} {request}, got {status}: {body}"
    );
    body
}

/// A number a response carries, named by the case it belongs to.
fn number(reported: &Value, case: &str, resource_type: &str) -> f64 {
    reported.as_f64().unwrap_or_else(|| {
        panic!("case {case:?}/{resource_type}: expected a number, got {reported}")
    })
}

/// A list of strings a response carries, empty for a member it does not carry.
fn strings(reported: &Value) -> Vec<String> {
    reported
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|value| value.as_str().unwrap_or_default().to_string())
        .collect()
}

/// The emulator every row reads from: Compute Optimizer, Amazon EC2 and CloudWatch on ONE
/// engine, with the account enrolled, its analysis due, and the account's instances running with
/// the utilization published for them. The Auto Scaling group analysis is part of Compute
/// Optimizer's own store, as the analysis it performs over an observed workload is.
async fn analysed_emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These callers sign nothing, so they must not be refused for it; the credential scope on
    // each request is what routes it and names its Region.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_computeoptimizer_computeoptimizerservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));

    register_instances(&engine);
    opt_in(&router).await;
    // The analysis an enrollment starts is the gate every recommendation reader applies, so the
    // fixture moves the stored enrollment instant back instead of waiting for the clock to reach
    // the instant it comes due.
    make_analysis_due(&engine);
    router
}

/// Opt the account in, which every reader here requires.
async fn opt_in(router: &MultiServiceRouter) {
    let (status, body) = call(
        router,
        "UpdateEnrollmentStatus",
        json!({"status": "Active", "includeMemberAccounts": false}),
    )
    .await;
    assert_eq!(status, 200, "opting in: expected 200, got {status}: {body}");
}

/// Make the analysis the account's enrollment started DUE, by moving the stored enrollment
/// instant back a span rather than sleeping for one: the condition is then true however fast or
/// loaded the host is, and nothing here depends on elapsed time.
fn make_analysis_due(engine: &Arc<engine::InMemoryEngine>) {
    let state = compute_optimizer::service_state(&**engine)
        .expect("the engine bears Compute Optimizer's state");
    let mut store = state.lock();
    let written = store
        .enrollment
        .last_updated_timestamp
        .as_ref()
        .map(DateTime::as_secs_f64)
        .expect("the account must be opted in before its analysis can be made due");
    store.enrollment.last_updated_timestamp = Some(DateTime::from_secs_f64(
        written - compute_optimizer::ANALYSIS_DELAY.as_secs_f64(),
    ));
}

/// Put [`ANALYSED_INSTANCES`] into the stores that OWN them: each instance into Amazon EC2's
/// instance store, and the utilization observed on it into the CloudWatch metric store.
///
/// The record is Amazon EC2's own ([`ec2::state::InstanceRecord`]), and the series are written
/// straight into the metric store because `PutMetricData` refuses a namespace beginning with
/// `AWS/` — the utilization Compute Optimizer analyses is published by the service that owns the
/// measurement, and a guest's memory by the CloudWatch agent inside it.
fn register_instances(engine: &Arc<engine::InMemoryEngine>) {
    let now = cloudwatch::now_secs();
    for (index, instance) in ANALYSED_INSTANCES.iter().enumerate() {
        {
            let state =
                ec2::state::service_state(&**engine).expect("the engine bears Amazon EC2's state");
            let mut store = state.lock();
            let mut guest_runtime = ec2::state::GuestRuntime::default();
            if let Some(program) = instance.program {
                guest_runtime.running.insert(program.to_string());
            }
            store.instances.insert(
                instance.instance_id.to_string(),
                ec2::state::InstanceRecord {
                    instance_id: instance.instance_id.to_string(),
                    reservation_id: format!("r-{:017x}", index + 1),
                    image_id: None,
                    instance_type: instance.instance_type.to_string(),
                    key_name: None,
                    subnet_id: None,
                    security_groups: Vec::new(),
                    private_dns_name: format!("ip-10-0-0-{}.ec2.internal", index + 10),
                    private_ip: format!("10.0.0.{}", index + 10),
                    public_ip: None,
                    mapped_public_ipv4: false,
                    // A running instance: that is the state Compute Optimizer analyses the
                    // workload of, and the clock owes it no further move.
                    state: ec2::state::InstanceStateName::Running,
                    pending_transition: None,
                    state_transition_reason: None,
                    state_reason: None,
                    queued_reboots: 0,
                    last_reboot_queued_at: None,
                    boots: Vec::new(),
                    guest_files: BTreeMap::new(),
                    guest_runtime,
                    managed_ssh_keys: Vec::new(),
                    boot_due: None,
                    diagnostic_interrupts: 0,
                    last_diagnostic_interrupt_at: None,
                    launch_time: std::time::SystemTime::now(),
                    ami_launch_index: 0,
                    user_data: None,
                    placement_az: INSTANCE_ZONE.to_string(),
                    monitoring_state: "disabled".to_string(),
                    monitoring_transition: None,
                    detail: ec2::state::InstanceDetail::default(),
                    architecture: ec2::state::architecture_for(instance.instance_type),
                    kernel_id: None,
                    ramdisk_id: None,
                    source_dest_check: true,
                    ebs_optimized: false,
                    sriov_net_support: None,
                    ena_support: None,
                    hibernation_configured: false,
                    hibernated: false,
                    root_block_device: None,
                    data_block_devices: Vec::new(),
                    disable_api_termination: false,
                    tags: BTreeMap::new(),
                    launched_volume_tags: Vec::new(),
                    launched_interface_tags: Vec::new(),
                    client_token: None,
                    spot_instance_request_id: None,
                    cpu_credits: None,
                },
            );
        }
        // Amazon EC2 publishes an instance's CPU utilization as a percentage in its own
        // namespace, and the CloudWatch agent in the guest publishes the machine's memory under
        // the same instance dimension, which is the series Compute Optimizer reads for memory.
        seed_series(
            engine,
            "AWS/EC2",
            "CPUUtilization",
            instance.instance_id,
            now,
            instance.cpu,
        );
        seed_series(
            engine,
            "CWAgent",
            "mem_used_percent",
            instance.instance_id,
            now,
            instance.memory,
        );
    }
}

/// Write one instance's percentage series into the CloudWatch metric store, as two readings of
/// the window the analysis folds: the peak the series reached and one below it.
fn seed_series(
    engine: &Arc<engine::InMemoryEngine>,
    namespace: &str,
    metric_name: &str,
    instance_id: &str,
    at_secs: f64,
    readings: (f64, f64),
) {
    let key = cloudwatch::MetricKey {
        namespace: namespace.to_string(),
        metric_name: metric_name.to_string(),
        dimensions: [("InstanceId".to_string(), instance_id.to_string())]
            .into_iter()
            .collect(),
    };
    let data: Vec<cloudwatch::StoredDatum> = [readings.0, readings.1]
        .into_iter()
        .map(|value| cloudwatch::StoredDatum {
            timestamp_secs: at_secs,
            sample_count: 1.0,
            sum: value,
            minimum: value,
            maximum: value,
            unit: Some("Percent".to_string()),
            // The default `StorageResolution` of a published datum.
            storage_resolution: 60,
        })
        .collect();
    engine
        .state::<cloudwatch::ComAmazonawsCloudwatchGraniteserviceversion20100801State>()
        .lock()
        .append_datapoints(key, data)
        .expect("the metric store has room for the seeded series");
}

/// Call one Compute Optimizer operation, answering the HTTP status and the parsed JSON body.
async fn call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("compute-optimizer.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("ComputeOptimizerService.{operation}"))
        .header("authorization", credential_scope("compute-optimizer"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, parse(response.body()))
}

/// The SigV4 credential scope that routes a request to `signing_name` at [`REGION`]: the scope is
/// what names the service and the regional endpoint a request addressed.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
}

/// The parsed body of an answer, or `Null` for one that carries none.
fn parse(body: &[u8]) -> Value {
    if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    }
}
