// SPDX-License-Identifier: CC0-1.0

//! The `MetricsCollection` of an `AWS::AutoScaling::AutoScalingGroup` a stack deploys, started,
//! revised and stopped through Amazon EC2 Auto Scaling's own calls.
//!
//! RULE under test: **a declared property the owning service provisions through a call of its
//! own, rather than as a member of the resource's create, is handed to that service as THAT
//! call after the resource itself exists — so the stack reaches `CREATE_COMPLETE` and the
//! owning service's own read reports exactly what the declaration states; a revision is applied
//! in place through the same pair of calls; and a call that service refuses fails the resource
//! with THAT service's sentence inside its SDK's envelope.** The property here is the group's
//! `MetricsCollection`: that service collects the metrics of a group that EXISTS
//! (`EnableMetricsCollection` "enables group metrics collection for the specified Auto Scaling
//! group", `DisableMetricsCollection` "disables group metrics collection for the specified Auto
//! Scaling group"), so each declared collection reaches it as one such call and
//! `DescribeAutoScalingGroups` answers with one `EnabledMetrics` entry — a (metric,
//! granularity) pair — per collected metric.
//!
//! Why it matters: group metrics are how a client watches a group it deployed, so a template
//! that enables them is the normal way to deploy a group for observability at all. A deployment
//! that drops the property leaves the group publishing nothing while the stack reports it as
//! created; one that fails the resource over it cannot deploy the template AWS accepts.
//!
//! The rows differ along what the rule generalises over: how many collections one declaration
//! states and how many metrics each names, WHICH published metric they name, whether a metric
//! repeats, whether the collection names its metrics at all (naming none is "if you specify
//! Granularity and don't specify any metrics, all metrics are enabled",
//! `EnableMetricsCollectionQuery$Metrics`), the FORM the declaration takes (a list, one entry
//! spelled without the sequence syntax, the empty list, the property absent), how a revision
//! changes the set (a metric added, the set narrowed, every metric narrowed to a few, a few
//! widened to every, the collection emptied, the property dropped, metrics introduced on a
//! group deployed with none, a change beside one the group's own update call carries), and —
//! for the refusal — WHAT the owning service refuses (a metric outside the catalog it publishes,
//! a granularity it does not aggregate at).
//!
//! The metrics and the granularity the rows name are read back from
//! `DescribeMetricCollectionTypes` over that service's own wire before they are used, so no row
//! can pass on a value this emulator and this suite agree on but that service never publishes;
//! every accepted row reads the group's collection back through `DescribeAutoScalingGroups`, so
//! none can pass on an accepted-but-unprovisioned declaration.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

use crate::auto_scaling_group_reads::described_group;
use crate::harness::{
    assert_sdk_diagnostic_with_attempts, failed_resource_reason, quoted_and_class,
    stack_event_reasons,
};
use crate::stack_lifecycle::{
    autoscaling, call, create_stack, member, router, settled_stack, xml_blocks, xml_text,
    xml_texts, REGION,
};

/// The AMI the launch template's data names, in Amazon EC2's own id form (`ami-` plus 17
/// hexadecimal characters).
const IMAGE_ID: &str = "ami-00000000000000001";

/// The Availability Zone the groups place instances in — one of the Region these stacks deploy
/// in. The groups launch nothing (`MinSize` is zero), because what the rows are about is a
/// property of the group rather than its capacity.
const ZONE: &str = "us-east-1a";

/// The SDK's own name for Amazon EC2 Auto Scaling, as the exception its SDK raises states it:
/// that model's `awsService.cloudFormationName`.
const AUTO_SCALING_SERVICE: &str = "AutoScaling";

/// The status that service answers a call it will not carry out with, and the
/// `HandlerErrorCode` class a refusal of the REQUEST falls in — one of the model's own
/// `HandlerErrorCode` values.
const REFUSED_STATUS: u16 = 400;
const INVALID_REQUEST: &str = "InvalidRequest";

/// The granularity a `MetricsCollection` entry states, which is the only one that service
/// aggregates at: "the granularity. The only valid value is 1Minute"
/// (`MetricGranularityType$Granularity`). Asserted to be one the catalog publishes before any
/// row uses it ([`assert_the_catalog_holds_the_declared_values`]).
const ONE_MINUTE: &str = "1Minute";

/// A granularity outside that catalog, in the spelling of one that is in it: the value whose
/// refusal one failing row is about.
const UNPUBLISHED_GRANULARITY: &str = "5Minute";

/// Five of the group metrics `DescribeMetricCollectionTypes` publishes
/// (`MetricCollectionType$Metric`), spelled out here so a wrong constant in the implementation
/// cannot make a row pass, and each one asserted to be in the catalog that service publishes.
/// `GROUP_TOTAL_CAPACITY` is named by no row of the issue this suite closes, so the rule is
/// exercised past the recorded case.
const GROUP_IN_SERVICE_INSTANCES: &str = "GroupInServiceInstances";
const GROUP_DESIRED_CAPACITY: &str = "GroupDesiredCapacity";
const GROUP_MIN_SIZE: &str = "GroupMinSize";
const GROUP_MAX_SIZE: &str = "GroupMaxSize";
const GROUP_TOTAL_CAPACITY: &str = "GroupTotalCapacity";

/// A metric outside that catalog, in the spelling of one that is in it: the value whose refusal
/// the other failing row is about.
const UNPUBLISHED_METRIC: &str = "GroupNotAMetric";

/// The `MaxSize` every row's create declares, and the one the row that also revises a member of
/// the group's own update call states.
const CREATED_MAX_SIZE: u32 = 2;
const REVISED_MAX_SIZE: u32 = 3;

/// One declared `MetricsCollection` entry: the granularity it states and the metrics it names,
/// where `None` is an entry naming none — which asks for every metric that service collects.
#[derive(Debug, Clone, Copy)]
struct Collection {
    granularity: &'static str,
    metrics: Option<&'static [&'static str]>,
}

/// The catalog that service publishes right now: the metrics it collects and the granularities
/// it aggregates at, as `DescribeMetricCollectionTypes` reports them.
async fn published_catalog(router: &MultiServiceRouter) -> (Vec<String>, Vec<String>) {
    let (status_code, body) = autoscaling(router, "DescribeMetricCollectionTypes", &[]).await;
    assert_eq!(
        status_code, 200,
        "DescribeMetricCollectionTypes must answer 200, got {status_code} {body}"
    );
    let metrics = xml_texts(&body, "Metric");
    let granularities = xml_texts(&body, "Granularity");
    assert!(
        metrics.len() > 1 && !granularities.is_empty(),
        "the published catalog must name the metrics a group collects and the granularities it \
         collects them at, got {metrics:?} and {granularities:?}"
    );
    (metrics, granularities)
}

/// Hold the values the rows name to the catalog that service publishes, and the refused ones to
/// being outside it: a row naming a published value for a refusal, or an unpublished one for an
/// accepted case, would be testing the opposite rule.
async fn assert_the_catalog_holds_the_declared_values(router: &MultiServiceRouter) {
    let (metrics, granularities) = published_catalog(router).await;
    for declared in [
        GROUP_IN_SERVICE_INSTANCES,
        GROUP_DESIRED_CAPACITY,
        GROUP_MIN_SIZE,
        GROUP_MAX_SIZE,
        GROUP_TOTAL_CAPACITY,
    ] {
        assert!(
            metrics.iter().any(|known| known == declared),
            "expected {declared} to be one of the metrics that service collects, got {metrics:?}"
        );
    }
    assert!(
        !metrics.iter().any(|known| known == UNPUBLISHED_METRIC),
        "expected {UNPUBLISHED_METRIC} to be outside the published catalog, got {metrics:?}"
    );
    assert!(
        granularities.iter().any(|known| known == ONE_MINUTE),
        "expected {ONE_MINUTE} to be a granularity that service aggregates at, got \
         {granularities:?}"
    );
    assert!(
        !granularities
            .iter()
            .any(|known| known == UNPUBLISHED_GRANULARITY),
        "expected {UNPUBLISHED_GRANULARITY} to be outside the published granularities, got \
         {granularities:?}"
    );
}

/// The declared entries as the type states them: one `MetricsCollection` entry per collection,
/// each stating its granularity and, where the row names any, the metrics it asks for.
fn declared_entries(collections: &[Collection]) -> Vec<Value> {
    collections
        .iter()
        .map(|collection| match collection.metrics {
            Some(metrics) => json!({
                "Granularity": collection.granularity,
                "Metrics": metrics,
            }),
            None => json!({"Granularity": collection.granularity}),
        })
        .collect()
}

/// How a declaration SPELLS the property, which is a declaration of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// The sequence syntax, which is how a list property is normally written.
    List,
    /// ONE entry written without it, which is the one-entry list of itself.
    OneStructure,
    /// The property not stated at all, which asks for a group that collects nothing.
    Absent,
}

/// The template one revision states: the launch template the group launches from, and the group
/// with the metrics collections this revision declares, spelled as the row asks.
fn template(
    group: &str,
    collections: &[Collection],
    spelling: Spelling,
    max_size: u32,
) -> String {
    let mut declared = json!({
        "AutoScalingGroupName": group,
        "AvailabilityZones": [ZONE],
        "MinSize": "0",
        "MaxSize": max_size.to_string(),
        "DesiredCapacity": "0",
        "LaunchTemplate": {
            "LaunchTemplateId": {"Ref": "Lt"},
            "Version": {"Fn::GetAtt": ["Lt", "LatestVersionNumber"]},
        },
    });
    let stated = declared_entries(collections);
    match spelling {
        Spelling::List => {
            declared["MetricsCollection"] = Value::Array(stated);
        }
        Spelling::OneStructure => {
            let [only] = stated.as_slice() else {
                panic!("a declaration spelled as one structure states exactly one entry");
            };
            declared["MetricsCollection"] = only.clone();
        }
        Spelling::Absent => {}
    }
    template_with(declared)
}

/// A template whose group declares `declared` verbatim — the one template writer of this suite,
/// so the rows that declare a value the owning service refuses state the same group as the rest.
fn template_with(declared: Value) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Lt": {
                "Type": "AWS::EC2::LaunchTemplate",
                "Properties": {
                    "LaunchTemplateData": {"ImageId": IMAGE_ID, "InstanceType": "t3.micro"},
                },
            },
            "Asg": {
                "Type": "AWS::AutoScaling::AutoScalingGroup",
                "Properties": declared,
            },
        },
    })
    .to_string()
}

/// The group's own declaration, with the `MetricsCollection` entries `entries` states verbatim —
/// for the rows whose entry carries a value no [`Collection`] can state.
fn group_with_entries(group: &str, entries: Vec<Value>) -> Value {
    json!({
        "AutoScalingGroupName": group,
        "AvailabilityZones": [ZONE],
        "MinSize": "0",
        "MaxSize": CREATED_MAX_SIZE.to_string(),
        "DesiredCapacity": "0",
        "LaunchTemplate": {
            "LaunchTemplateId": {"Ref": "Lt"},
            "Version": {"Fn::GetAtt": ["Lt", "LatestVersionNumber"]},
        },
        "MetricsCollection": Value::Array(entries),
    })
}

/// The (metric, granularity) pairs Amazon EC2 Auto Scaling reports the group collecting right
/// now — the read a client takes with the group name a completed deployment handed it.
///
/// Read off the group's own `EnabledMetrics` block before its members are scanned, so no
/// sibling list of the same answer can be swept up with it.
async fn reported_metrics(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
) -> Vec<(String, String)> {
    let body = described_group(case, router, group).await;
    let blocks = xml_blocks(&body, "EnabledMetrics");
    let mut reported: Vec<(String, String)> = blocks
        .iter()
        .flat_map(|block| xml_blocks(block, "member"))
        .map(|entry| {
            (
                xml_text(&entry, "Metric").unwrap_or_default(),
                xml_text(&entry, "Granularity").unwrap_or_default(),
            )
        })
        .collect();
    reported.sort();
    reported
}

/// The pairs a declaration asks the group to end up collecting, in the order the read above
/// answers in.
///
/// `EnableMetricsCollection` enables the metrics a call names and leaves every metric already
/// collected collected, so the collections of one declaration add up; an entry naming NO metric
/// asks for every metric the catalog publishes, which is why the catalog itself is passed in
/// rather than spelled here. A metric named twice is collected once — "a metric is either
/// collected or it is not" — and a metric named at two granularities is collected at the one
/// declared last.
fn wanted_metrics(collections: &[Collection], catalog: &[String]) -> Vec<(String, String)> {
    let mut wanted: Vec<(String, String)> = Vec::new();
    for collection in collections {
        let named: Vec<String> = match collection.metrics {
            Some(metrics) => metrics.iter().map(|metric| (*metric).to_string()).collect(),
            None => catalog.to_vec(),
        };
        for metric in named {
            wanted.retain(|(collected, _)| *collected != metric);
            wanted.push((metric, collection.granularity.to_string()));
        }
    }
    wanted.sort();
    wanted
}

/// One row of the CREATE table: the stack it deploys, the group it declares, and the collections
/// the declaration states, in the spelling it states them.
struct Created {
    case: &'static str,
    stack: &'static str,
    group: &'static str,
    collections: &'static [Collection],
    spelling: Spelling,
}

const THREE_METRICS: Collection = Collection {
    granularity: ONE_MINUTE,
    metrics: Some(&[
        GROUP_IN_SERVICE_INSTANCES,
        GROUP_DESIRED_CAPACITY,
        GROUP_MIN_SIZE,
    ]),
};

const ONE_METRIC: Collection = Collection {
    granularity: ONE_MINUTE,
    metrics: Some(&[GROUP_TOTAL_CAPACITY]),
};

const EVERY_METRIC: Collection = Collection {
    granularity: ONE_MINUTE,
    metrics: None,
};

const CREATED: &[Created] = &[
    Created {
        case: "one collection naming three of the published metrics",
        stack: "asg-metrics-three",
        group: "asg-metrics-three-group",
        collections: &[THREE_METRICS],
        spelling: Spelling::List,
    },
    Created {
        case: "one collection naming a single metric no other row names",
        stack: "asg-metrics-one",
        group: "asg-metrics-one-group",
        collections: &[ONE_METRIC],
        spelling: Spelling::List,
    },
    Created {
        case: "two collections at the same granularity, each naming metrics of its own",
        stack: "asg-metrics-two-entries",
        group: "asg-metrics-two-entries-group",
        collections: &[
            Collection {
                granularity: ONE_MINUTE,
                metrics: Some(&[GROUP_MIN_SIZE]),
            },
            Collection {
                granularity: ONE_MINUTE,
                metrics: Some(&[GROUP_MAX_SIZE, GROUP_TOTAL_CAPACITY]),
            },
        ],
        spelling: Spelling::List,
    },
    Created {
        case: "one metric named twice, which collects one",
        stack: "asg-metrics-repeated",
        group: "asg-metrics-repeated-group",
        collections: &[Collection {
            granularity: ONE_MINUTE,
            metrics: Some(&[GROUP_DESIRED_CAPACITY, GROUP_DESIRED_CAPACITY]),
        }],
        spelling: Spelling::List,
    },
    Created {
        case: "a collection naming no metric, which collects every one the catalog publishes",
        stack: "asg-metrics-every",
        group: "asg-metrics-every-group",
        collections: &[EVERY_METRIC],
        spelling: Spelling::List,
    },
    Created {
        case: "the one collection spelled without the sequence syntax",
        stack: "asg-metrics-one-structure",
        group: "asg-metrics-one-structure-group",
        collections: &[ONE_METRIC],
        spelling: Spelling::OneStructure,
    },
    Created {
        case: "the property stated as an empty list",
        stack: "asg-metrics-empty",
        group: "asg-metrics-empty-group",
        collections: &[],
        spelling: Spelling::List,
    },
    Created {
        case: "the property not stated at all",
        stack: "asg-metrics-absent",
        group: "asg-metrics-absent-group",
        collections: &[],
        spelling: Spelling::Absent,
    },
];

#[tokio::test]
async fn a_stack_provisions_the_metrics_collection_its_group_declares() {
    let router = router();
    assert_the_catalog_holds_the_declared_values(&router).await;
    let (catalog, _) = published_catalog(&router).await;

    // Every row's stack is created first and settled afterwards: the groups live in ONE
    // emulator, so a read for one group's metrics has other groups' to confuse it with.
    for row in CREATED {
        let (status_code, body) = create_stack(
            &router,
            row.stack,
            &template(row.group, row.collections, row.spelling, CREATED_MAX_SIZE),
            &[],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {:?}: CreateStack must answer 200, got {status_code} {body}",
            row.case
        );
    }

    for row in CREATED {
        let case = row.case;
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: expected the stack to deploy, got {described} (reasons {:?})",
            stack_event_reasons(&router, REGION, row.stack).await
        );
        let expected = wanted_metrics(row.collections, &catalog);
        let reported = reported_metrics(case, &router, row.group).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the group to collect {expected:?}, got {reported:?}"
        );
    }
}

/// One row of the UPDATE table: what the create declares, and what the revision declares.
struct Revised {
    case: &'static str,
    stack: &'static str,
    group: &'static str,
    created: &'static [Collection],
    revised: &'static [Collection],
    /// How the REVISION spells the property, so one row removes every collection by dropping it.
    spelling: Spelling,
    /// The `MaxSize` the revision declares, so one row revises a member the group's own update
    /// call carries beside its metrics.
    revised_max_size: u32,
}

const TWO_METRICS: Collection = Collection {
    granularity: ONE_MINUTE,
    metrics: Some(&[GROUP_MIN_SIZE, GROUP_MAX_SIZE]),
};

const ANOTHER_METRIC: Collection = Collection {
    granularity: ONE_MINUTE,
    metrics: Some(&[GROUP_MAX_SIZE]),
};

const REVISIONS: &[Revised] = &[
    Revised {
        case: "a metric added to the ones the group already collects",
        stack: "asg-metrics-grown",
        group: "asg-metrics-grown-group",
        created: &[ANOTHER_METRIC],
        revised: &[TWO_METRICS],
        spelling: Spelling::List,
        revised_max_size: CREATED_MAX_SIZE,
    },
    Revised {
        case: "the collection narrowed to another metric, beside a change the group's own \
               update carries",
        stack: "asg-metrics-narrowed",
        group: "asg-metrics-narrowed-group",
        created: &[TWO_METRICS],
        revised: &[ONE_METRIC],
        spelling: Spelling::List,
        revised_max_size: REVISED_MAX_SIZE,
    },
    Revised {
        case: "every metric narrowed to the three the revision names",
        stack: "asg-metrics-from-every",
        group: "asg-metrics-from-every-group",
        created: &[EVERY_METRIC],
        revised: &[THREE_METRICS],
        spelling: Spelling::List,
        revised_max_size: CREATED_MAX_SIZE,
    },
    Revised {
        case: "a named collection widened to every metric the catalog publishes",
        stack: "asg-metrics-to-every",
        group: "asg-metrics-to-every-group",
        created: &[ONE_METRIC],
        revised: &[EVERY_METRIC],
        spelling: Spelling::List,
        revised_max_size: CREATED_MAX_SIZE,
    },
    Revised {
        case: "every collection removed, the property stated as an empty list",
        stack: "asg-metrics-emptied",
        group: "asg-metrics-emptied-group",
        created: &[THREE_METRICS],
        revised: &[],
        spelling: Spelling::List,
        revised_max_size: CREATED_MAX_SIZE,
    },
    Revised {
        case: "every collection removed, the property no longer stated at all",
        stack: "asg-metrics-dropped",
        group: "asg-metrics-dropped-group",
        created: &[EVERY_METRIC],
        revised: &[],
        spelling: Spelling::Absent,
        revised_max_size: CREATED_MAX_SIZE,
    },
    Revised {
        case: "metrics declared on a group deployed with none",
        stack: "asg-metrics-introduced",
        group: "asg-metrics-introduced-group",
        created: &[],
        revised: &[TWO_METRICS],
        spelling: Spelling::List,
        revised_max_size: CREATED_MAX_SIZE,
    },
];

#[tokio::test]
async fn an_update_applies_the_metrics_collection_the_revision_declares() {
    let router = router();
    assert_the_catalog_holds_the_declared_values(&router).await;
    let (catalog, _) = published_catalog(&router).await;

    for row in REVISIONS {
        let (status_code, body) = create_stack(
            &router,
            row.stack,
            &template(row.group, row.created, Spelling::List, CREATED_MAX_SIZE),
            &[],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {:?}: CreateStack must answer 200, got {status_code} {body}",
            row.case
        );
    }

    for row in REVISIONS {
        let case = row.case;
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: expected the stack to deploy, got {described} (reasons {:?})",
            stack_event_reasons(&router, REGION, row.stack).await
        );
        // What the CREATE asked for is the group's, which is what makes the revision's
        // reconciliation observable at all.
        let expected = wanted_metrics(row.created, &catalog);
        let reported = reported_metrics(case, &router, row.group).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the create to collect {expected:?}, got {reported:?}"
        );
    }

    for row in REVISIONS {
        let (status_code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", row.stack),
                member(
                    "TemplateBody",
                    &template(row.group, row.revised, row.spelling, row.revised_max_size),
                ),
            ],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {:?}: UpdateStack must answer 200, got {status_code} {body}",
            row.case
        );
    }

    for row in REVISIONS {
        let case = row.case;
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::UPDATE_COMPLETE),
            "case {case:?}: expected the update to complete, got {described} (reasons {:?})",
            stack_event_reasons(&router, REGION, row.stack).await
        );

        // The member the group's own update call carries landed on the group it published.
        let group = described_group(case, &router, row.group).await;
        assert_eq!(
            xml_text(&group, "MaxSize").as_deref(),
            Some(row.revised_max_size.to_string().as_str()),
            "case {case:?}: expected the group to run at the revised MaxSize {}, got {group}",
            row.revised_max_size
        );

        // ...and the metrics it collects are exactly the ones the revision declares.
        let expected = wanted_metrics(row.revised, &catalog);
        let reported = reported_metrics(case, &router, row.group).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the revision to leave {expected:?}, got {reported:?}"
        );
    }
}

/// One row of the REFUSAL table: the collection it declares — carrying the value the owning
/// service refuses — and the value that service's sentence must name.
struct Refused {
    case: &'static str,
    stack: &'static str,
    group: &'static str,
    granularity: &'static str,
    metrics: &'static [&'static str],
    /// A value the refusal must name: that service answers a value outside an enumerated
    /// member's own set by reporting THAT set, so the sentence for a refused metric enumerates
    /// the metrics it collects and the one for a refused granularity the granularities it
    /// aggregates at — and a row names a value of the set its own refusal is about.
    names: &'static str,
}

const REFUSALS: &[Refused] = &[
    Refused {
        case: "a metric outside the catalog that service publishes",
        stack: "asg-metrics-refused-metric",
        group: "asg-metrics-refused-metric-group",
        granularity: ONE_MINUTE,
        metrics: &[GROUP_MIN_SIZE, UNPUBLISHED_METRIC],
        names: GROUP_MIN_SIZE,
    },
    Refused {
        case: "a granularity that service does not aggregate at",
        stack: "asg-metrics-refused-granularity",
        group: "asg-metrics-refused-granularity-group",
        granularity: UNPUBLISHED_GRANULARITY,
        metrics: &[GROUP_MIN_SIZE],
        names: ONE_MINUTE,
    },
];

#[tokio::test]
async fn a_refused_metrics_collection_fails_the_resource_and_leaves_the_group() {
    let router = router();
    assert_the_catalog_holds_the_declared_values(&router).await;

    // `DisableRollback` keeps the failed create exactly as it failed, which is what makes what
    // the calls already did readable: the group its own create made is still there.
    for row in REFUSALS {
        let entries = vec![json!({
            "Granularity": row.granularity,
            "Metrics": row.metrics,
        })];
        let (status_code, body) = create_stack(
            &router,
            row.stack,
            &template_with(group_with_entries(row.group, entries)),
            &[member("DisableRollback", "true")],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {:?}: CreateStack must answer 200, got {status_code} {body}",
            row.case
        );
    }

    for row in REFUSALS {
        let case = row.case;
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_FAILED),
            "case {case:?}: expected the refused create to rest failed, got {described}"
        );

        // The failed resource reports the exception its provider's SDK raised: the owning
        // service's own sentence, enumerating the set it refused the value against, inside that
        // SDK's envelope.
        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack,
            "Asg",
            resource_status::CREATE_FAILED,
        )
        .await;
        let (quoted, class) = quoted_and_class(case, &reason);
        assert!(
            quoted.contains(row.names),
            "case {case:?}: expected the owning service's sentence naming {:?}, got {quoted:?}",
            row.names
        );
        assert_eq!(
            class, INVALID_REQUEST,
            "case {case:?}: expected the {INVALID_REQUEST} class, got {class:?} in {reason:?}"
        );
        assert_sdk_diagnostic_with_attempts(case, &quoted, AUTO_SCALING_SERVICE, REFUSED_STATUS);

        // The group itself was created by a call of its own, so it is still registered in the
        // owning service — collecting nothing, the one metrics call this declaration owed being
        // the refused one.
        let group = described_group(case, &router, row.group).await;
        assert_eq!(
            xml_text(&group, "AutoScalingGroupName").as_deref(),
            Some(row.group),
            "case {case:?}: expected the group the create made to survive the refusal, got \
             {group}"
        );
        let reported = reported_metrics(case, &router, row.group).await;
        assert!(
            reported.is_empty(),
            "case {case:?}: expected the surviving group to collect nothing, got {reported:?}"
        );
    }
}
