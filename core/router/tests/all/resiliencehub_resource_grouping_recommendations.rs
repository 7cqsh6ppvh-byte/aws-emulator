// SPDX-License-Identifier: CC0-1.0

//! Resilience Hub's resource grouping RECOMMENDATIONS through the assembled ROUTER:
//! `ListResourceGroupingRecommendations` end to end over the wire a client actually
//! talks to.
//!
//! The rule pinned here: the grouping recommendations an application has are what its
//! last COMPLETED grouping recommendation task produced, and that analysis recommends
//! grouping the application's resources that were defined TOGETHER — in one
//! CloudFormation stack, one Terraform state file, one Amazon EKS cluster namespace or
//! one resource group, whichever its `logicalResourceId` names — into one Application
//! Component, as long as at least two of them share that source and they are not
//! grouped together already. A listing is a READ: it reports what the task settled,
//! it analyses nothing and it changes nothing a later caller sees. An `appArn` the
//! service holds no application under is the modelled 404; an application whose
//! analysis has not finished has an empty list, which is not the same answer.
//!
//! This suite lives here because the owning crate still roots its integration tests at
//! a hand-declared `tests/all.rs`, which a fix may not edit, while the router's
//! `tests/all/` picks a new suite up automatically. The task half of this rule — what
//! `StartResourceGroupingRecommendationTask` and
//! `DescribeResourceGroupingRecommendationTask` answer — is
//! `all/resiliencehub_resource_grouping_recommendation_task.rs`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_resiliencehub_awsresiliencehub::state::ComAmazonawsResiliencehubAwsresiliencehubState;

/// The endpoint host; its first label is the route key the service claims.
const HOST: &str = "resiliencehub.us-east-1.amazonaws.com";

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The `GroupingRecommendationStatusType` a recommendation nobody has decided about
/// carries, written out here rather than read from the crate so this suite pins what a
/// client sees (the modelled enum is `Accepted | Rejected | PendingDecision`,
/// `smithy_query query="shape" shape="GroupingRecommendationStatusType"`).
const PENDING_DECISION: &str = "PendingDecision";

/// The two `GroupingRecommendationConfidenceLevel` values, written out here for the
/// same reason (`smithy_query query="shape"
/// shape="GroupingRecommendationConfidenceLevel"`).
const HIGH: &str = "High";
const MEDIUM: &str = "Medium";

/// Every `GroupingRecommendationRejectionReason` value — "all the reasons available
/// for rejecting a grouping recommendation", which is what
/// `GroupingRecommendation$recommendationReasons` reports (`smithy_query query="doc"
/// shape="GroupingRecommendation" member="recommendationReasons"`, and `query="shape"
/// shape="GroupingRecommendationRejectionReason"` for the values). Written out here
/// rather than read from the crate.
const REJECTION_REASONS: [&str; 4] = [
    "DistinctBusinessPurpose",
    "DistinctUserGroupHandling",
    "Other",
    "SeparateDataConcern",
];

/// The Application Component type this service gives a component it proposes without a
/// tier — the application-wide type from the Resilience Hub user guide's "Grouping
/// resources in an AppComponent" list, the same one a component created by a resource
/// mapping carries.
const APP_COMMON_TYPE: &str = "AWS::ResilienceHub::AppCommonAppComponent";

/// Resilience Hub over one shared engine, and that engine, so a case can move the
/// CLOCK a task is waiting on instead of sleeping through its span.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These requests carry an unverifiable placeholder signature: this suite tests the
    // operations, not SigV4.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_resiliencehub_awsresiliencehub::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    (router, engine)
}

/// What a dispatched request answered.
#[derive(Debug)]
struct Reply {
    status: u16,
    /// The restJson1 error shape name, from `x-amzn-errortype`; empty on success.
    error_code: String,
    body: Value,
}

impl Reply {
    /// The response body, asserting the call succeeded.
    fn ok(&self, case: &str) -> &Value {
        assert_eq!(
            self.status, 200,
            "case {case:?}: expected HTTP 200, got {} {:?} {:?}",
            self.status, self.error_code, self.body
        );
        &self.body
    }

    /// A string member of the body, or the empty string when it carries none.
    fn text(&self, member: &str) -> String {
        self.body
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `groupingRecommendations` of a successful listing.
    fn recommendations(&self, case: &str) -> Vec<Value> {
        self.ok(case)["groupingRecommendations"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: groupingRecommendations is @required, got {:?}",
                    self.body
                )
            })
            .clone()
    }
}

/// Dispatch one request through the router, exactly as the server front door does.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    target: &str,
    body: Option<&Value>,
) -> Reply {
    let payload = body.map_or_else(Vec::new, |body| {
        serde_json::to_vec(body).expect("serializable body")
    });
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{HOST}{target}"))
        .header("host", HOST)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/resiliencehub/\
                 aws4_request, SignedHeaders=host, Signature=00"
            ),
        );
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_code = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let raw = response.into_body();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&raw)}))
    };
    Reply {
        status,
        error_code,
        body,
    }
}

async fn post(router: &MultiServiceRouter, target: &str, body: &Value) -> Reply {
    call(router, "POST", target, Some(body)).await
}

async fn get(router: &MultiServiceRouter, target: &str) -> Reply {
    call(router, "GET", target, None).await
}

/// An application named `name`, and the `appArn` `CreateApp` minted for it.
async fn create_an_app(router: &MultiServiceRouter, name: &str) -> String {
    let reply = post(router, "/create-app", &json!({"name": name})).await;
    reply.ok(name)["app"]["appArn"]
        .as_str()
        .expect("a minted appArn")
        .to_string()
}

/// One resource of an application's draft version, as a case describes it: the
/// `logicalResourceId` it is created with (which is what names the source it was
/// defined in) and the Application Components it is grouped into.
struct Resource {
    /// The `logicalResourceId$identifier`, which is also the resource's name here.
    identifier: &'static str,
    /// The other `logicalResourceId` members the case sets, by their modelled names.
    source: &'static [(&'static str, &'static str)],
    /// The `appComponents` the mapping names.
    components: &'static [&'static str],
}

/// Map one resource into the draft version of `app_arn`: `identifier` as its
/// `logicalResourceId$identifier`, `source` as the other members of that logical id,
/// and `components` as the Application Components it is grouped into.
async fn map_a_resource(
    router: &MultiServiceRouter,
    app_arn: &str,
    identifier: &str,
    source: &[(&str, &str)],
    components: &[&str],
) {
    let mut logical = serde_json::Map::new();
    logical.insert("identifier".to_string(), json!(identifier));
    for (member, value) in source {
        logical.insert((*member).to_string(), json!(value));
    }
    let created = post(
        router,
        "/create-app-version-resource",
        &json!({
            "appArn": app_arn,
            "logicalResourceId": Value::Object(logical),
            "physicalResourceId": format!("physical-{identifier}"),
            // A type from the service's supported-resources catalogue; nothing in this
            // emulator owns it, so the mapping is accepted unprobed.
            "resourceType": RESOURCE_TYPE,
            "appComponents": components,
        }),
    )
    .await;
    created.ok(identifier);
}

/// The resource type every mapping below names.
const RESOURCE_TYPE: &str = "AWS::S3::Bucket";

/// Start one application's grouping recommendation task and move the clock it waits on
/// into the PAST, so the case can read what the finished analysis produced without
/// sleeping through its span. Answers the task's `groupingId`.
async fn run_the_analysis(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    app_arn: &str,
) -> String {
    let started = post(
        router,
        "/start-resource-grouping-recommendation-task",
        &json!({"appArn": app_arn}),
    )
    .await;
    let grouping_id = started.ok("starting the analysis").clone()["groupingId"]
        .as_str()
        .expect("a minted groupingId")
        .to_string();
    finish_the_task(engine, app_arn, &grouping_id);
    grouping_id
}

/// Move the clock one task is waiting on into the PAST.
fn finish_the_task(engine: &Arc<engine::InMemoryEngine>, app_arn: &str, grouping_id: &str) {
    engine
        .state::<ComAmazonawsResiliencehubAwsresiliencehubState>()
        .lock()
        .grouping_task_mut(app_arn, grouping_id)
        .expect("the task the call recorded")
        .completes_at = SystemTime::now() - Duration::from_secs(1);
}

/// List one application's grouping recommendations.
async fn list_for(router: &MultiServiceRouter, app_arn: &str) -> Reply {
    get(
        router,
        &format!("/list-resource-grouping-recommendations?appArn={app_arn}"),
    )
    .await
}

/// The `resourceName`s one recommendation groups, sorted: which resources it groups is
/// the rule, the order it lists them in is not.
fn grouped_names(recommendation: &Value) -> Vec<String> {
    let mut names: Vec<String> = recommendation["resources"]
        .as_array()
        .expect("resources is @required")
        .iter()
        .map(|resource| {
            resource["resourceName"]
                .as_str()
                .expect("resourceName is @required")
                .to_string()
        })
        .collect();
    names.sort();
    names
}

/// What one recommendation is expected to say: the Application Component it proposes,
/// the resources it groups, and the confidence the analysis has in it.
struct Expected {
    /// The `appComponentName` and `appComponentId` of the proposed component.
    component: &'static str,
    /// The `resourceName`s it groups, sorted.
    resources: &'static [&'static str],
    confidence: &'static str,
    score: f64,
}

/// One row of the table: an application's resources, and the recommendations the
/// analysis of them produces.
struct Row {
    case: &'static str,
    resources: &'static [Resource],
    expected: &'static [Expected],
}

/// The analysis recommends grouping the resources one source defined together, and
/// nothing else: the rows vary the `logicalResourceId` member that names the source,
/// how many resources share one, how many sources there are, and how the resources are
/// grouped already.
#[tokio::test]
async fn a_grouping_recommendation_groups_the_resources_one_source_defined_together() {
    let rows: &[Row] = &[
        Row {
            case: "two resources of one CloudFormation stack",
            resources: &[
                Resource {
                    identifier: "Orders",
                    source: &[("logicalStackName", "orders-stack")],
                    components: &["appcommon"],
                },
                Resource {
                    identifier: "Invoices",
                    source: &[("logicalStackName", "orders-stack")],
                    components: &["appcommon"],
                },
            ],
            expected: &[Expected {
                component: "grouping-orders-stack",
                resources: &["Invoices", "Orders"],
                confidence: HIGH,
                score: 1.0,
            }],
        },
        Row {
            case: "two resources of one Terraform state file",
            resources: &[
                Resource {
                    identifier: "TfOne",
                    source: &[("terraformSourceName", "main.tfstate")],
                    components: &["appcommon"],
                },
                Resource {
                    identifier: "TfTwo",
                    source: &[("terraformSourceName", "main.tfstate")],
                    components: &["appcommon"],
                },
            ],
            expected: &[Expected {
                // The source name's `.` is not a character `EntityName255` carries.
                component: "grouping-main-tfstate",
                resources: &["TfOne", "TfTwo"],
                confidence: HIGH,
                score: 1.0,
            }],
        },
        Row {
            case: "two resources of one Amazon EKS cluster namespace",
            resources: &[
                Resource {
                    identifier: "EksOne",
                    source: &[("eksSourceName", "payments-namespace")],
                    components: &["appcommon"],
                },
                Resource {
                    identifier: "EksTwo",
                    source: &[("eksSourceName", "payments-namespace")],
                    components: &["appcommon"],
                },
            ],
            expected: &[Expected {
                component: "grouping-payments-namespace",
                resources: &["EksOne", "EksTwo"],
                confidence: HIGH,
                score: 1.0,
            }],
        },
        Row {
            case: "two resources of one resource group",
            resources: &[
                Resource {
                    identifier: "RgOne",
                    source: &[("resourceGroupName", "shared-group")],
                    components: &["appcommon"],
                },
                Resource {
                    identifier: "RgTwo",
                    source: &[("resourceGroupName", "shared-group")],
                    components: &["appcommon"],
                },
            ],
            expected: &[Expected {
                component: "grouping-shared-group",
                resources: &["RgOne", "RgTwo"],
                confidence: HIGH,
                score: 1.0,
            }],
        },
        Row {
            case: "one resource alone in its stack",
            resources: &[Resource {
                identifier: "Lonely",
                source: &[("logicalStackName", "lonely-stack")],
                components: &["appcommon"],
            }],
            expected: &[],
        },
        Row {
            case: "resources that name no source at all",
            resources: &[
                Resource {
                    identifier: "Sourceless",
                    source: &[],
                    components: &["appcommon"],
                },
                Resource {
                    identifier: "AlsoSourceless",
                    source: &[],
                    components: &["appcommon"],
                },
            ],
            expected: &[],
        },
        Row {
            case: "two stacks of two resources each",
            resources: &[
                Resource {
                    identifier: "FrontOne",
                    source: &[("logicalStackName", "front")],
                    components: &["appcommon"],
                },
                Resource {
                    identifier: "FrontTwo",
                    source: &[("logicalStackName", "front")],
                    components: &["appcommon"],
                },
                Resource {
                    identifier: "BackOne",
                    source: &[("logicalStackName", "back")],
                    components: &["appcommon"],
                },
                Resource {
                    identifier: "BackTwo",
                    source: &[("logicalStackName", "back")],
                    components: &["appcommon"],
                },
            ],
            expected: &[
                Expected {
                    component: "grouping-back",
                    resources: &["BackOne", "BackTwo"],
                    confidence: HIGH,
                    score: 1.0,
                },
                Expected {
                    component: "grouping-front",
                    resources: &["FrontOne", "FrontTwo"],
                    confidence: HIGH,
                    score: 1.0,
                },
            ],
        },
        Row {
            case: "one stack whose resources are grouped together already",
            resources: &[
                Resource {
                    identifier: "GroupedOne",
                    source: &[("logicalStackName", "grouped-stack")],
                    components: &["orders"],
                },
                Resource {
                    identifier: "GroupedTwo",
                    source: &[("logicalStackName", "grouped-stack")],
                    components: &["orders"],
                },
            ],
            expected: &[],
        },
        Row {
            case: "one stack where one resource is grouped and the other is not",
            resources: &[
                Resource {
                    identifier: "HalfGroupedOne",
                    source: &[("logicalStackName", "half-stack")],
                    components: &["orders"],
                },
                Resource {
                    identifier: "HalfGroupedTwo",
                    source: &[("logicalStackName", "half-stack")],
                    components: &["appcommon"],
                },
            ],
            expected: &[Expected {
                component: "grouping-half-stack",
                resources: &["HalfGroupedOne", "HalfGroupedTwo"],
                // Accepting it moves a resource out of a grouping the caller chose.
                confidence: MEDIUM,
                score: 0.5,
            }],
        },
    ];

    let (router, engine) = emulator();
    let reasons: BTreeSet<String> = REJECTION_REASONS.iter().map(|r| (*r).to_string()).collect();

    for (index, row) in rows.iter().enumerate() {
        let app_arn = create_an_app(&router, &format!("grouping-rec-{index}")).await;
        for resource in row.resources {
            map_a_resource(
                &router,
                &app_arn,
                resource.identifier,
                resource.source,
                resource.components,
            )
            .await;
        }
        run_the_analysis(&router, &engine, &app_arn).await;

        let listed = list_for(&router, &app_arn).await;
        let reported = listed.recommendations(row.case);
        assert_eq!(
            reported.len(),
            row.expected.len(),
            "case {:?}: expected {} grouping recommendation(s), got {reported:?}",
            row.case,
            row.expected.len()
        );
        let mut handles = BTreeSet::new();
        for (expected, actual) in row.expected.iter().zip(reported.iter()) {
            let case = format!("{} / {}", row.case, expected.component);
            assert_eq!(
                actual["groupingAppComponent"]["appComponentName"].as_str(),
                Some(expected.component),
                "case {case:?}: the proposed component is named for the source, got {actual:?}"
            );
            assert_eq!(
                actual["groupingAppComponent"]["appComponentId"].as_str(),
                Some(expected.component),
                "case {case:?}: the proposed component is addressed by that name, got {actual:?}"
            );
            assert_eq!(
                actual["groupingAppComponent"]["appComponentType"].as_str(),
                Some(APP_COMMON_TYPE),
                "case {case:?}: the proposed component's type, got {actual:?}"
            );
            let expected_names: Vec<String> = expected
                .resources
                .iter()
                .map(|name| (*name).to_string())
                .collect();
            assert_eq!(
                grouped_names(actual),
                expected_names,
                "case {case:?}: the resources the source defined together, got {actual:?}"
            );
            assert_eq!(
                actual["confidenceLevel"].as_str(),
                Some(expected.confidence),
                "case {case:?}: the confidence the analysis has in it, got {actual:?}"
            );
            assert_eq!(
                actual["score"].as_f64(),
                Some(expected.score),
                "case {case:?}: the score beside that confidence, got {actual:?}"
            );
            assert_eq!(
                actual["status"].as_str(),
                Some(PENDING_DECISION),
                "case {case:?}: nobody has decided about it yet, got {actual:?}"
            );
            assert!(
                actual
                    .get("rejectionReason")
                    .is_none_or(serde_json::Value::is_null),
                "case {case:?}: nobody has rejected it, so it states no reason, got {actual:?}"
            );
            let reported_reasons: BTreeSet<String> = actual["recommendationReasons"]
                .as_array()
                .expect("recommendationReasons is @required")
                .iter()
                .map(|reason| {
                    reason
                        .as_str()
                        .expect("a String255 reason")
                        .to_string()
                })
                .collect();
            assert_eq!(
                reported_reasons, reasons,
                "case {case:?}: the reasons available for rejecting it, got {actual:?}"
            );
            assert!(
                actual["creationTime"].as_f64().is_some_and(|at| at > 0.0),
                "case {case:?}: the instant the analysis produced it, got {actual:?}"
            );
            let handle = actual["groupingRecommendationId"]
                .as_str()
                .expect("groupingRecommendationId is @required")
                .to_string();
            assert!(
                !handle.is_empty() && !handle.contains(expected.component),
                "case {case:?}: an opaque server-minted handle, got {actual:?}"
            );
            assert!(
                handles.insert(handle),
                "case {case:?}: each recommendation has its own handle, got {reported:?}"
            );
            // Every grouped resource reports the components it sits in today.
            for resource in actual["resources"]
                .as_array()
                .expect("resources is @required")
            {
                assert!(
                    resource["sourceAppComponentIds"]
                        .as_array()
                        .is_some_and(|ids| !ids.is_empty()),
                    "case {case:?}: the components the resource is grouped into today, got \
                     {resource:?}"
                );
                assert_eq!(
                    resource["resourceType"].as_str(),
                    Some(RESOURCE_TYPE),
                    "case {case:?}: the resource's own type, got {resource:?}"
                );
                assert!(
                    resource["physicalResourceId"]["identifier"]
                        .as_str()
                        .is_some_and(|identifier| identifier.starts_with("physical-")),
                    "case {case:?}: the resource's own physical identifier, got {resource:?}"
                );
            }
        }
    }
}

/// A listing reports what a task SETTLED: nothing before one has been started, nothing
/// while one runs, the analysis's output once it has ended — and it writes nothing, so
/// two listings answer identically and the task history is untouched. A task started
/// after that one ended replaces the recommendations when IT ends.
#[tokio::test]
async fn a_listing_reports_the_finished_analysis_and_changes_nothing() {
    let (router, engine) = emulator();
    let app_arn = create_an_app(&router, "grouping-rec-clock").await;
    for identifier in ["First", "Second"] {
        map_a_resource(
            &router,
            &app_arn,
            identifier,
            &[("logicalStackName", "one-stack")],
            &["appcommon"],
        )
        .await;
    }

    assert!(
        list_for(&router, &app_arn)
            .await
            .recommendations("before any task")
            .is_empty(),
        "case \"before any task\": an application nothing has analysed has no grouping \
         recommendation"
    );

    let started = post(
        &router,
        "/start-resource-grouping-recommendation-task",
        &json!({"appArn": app_arn}),
    )
    .await;
    let first_task = started.ok("the start").clone()["groupingId"]
        .as_str()
        .expect("a minted groupingId")
        .to_string();
    assert!(
        list_for(&router, &app_arn)
            .await
            .recommendations("while the task runs")
            .is_empty(),
        "case \"while the task runs\": an analysis that has not finished has produced nothing"
    );

    finish_the_task(&engine, &app_arn, &first_task);
    let listed = list_for(&router, &app_arn).await;
    let first_round = listed.recommendations("the finished analysis");
    assert_eq!(
        first_round.len(),
        1,
        "case \"the finished analysis\": the one stack's grouping, got {first_round:?}"
    );
    let first_handle = first_round[0]["groupingRecommendationId"].clone();

    // A read changes nothing a later caller sees: the same answer, and the task
    // history is as the starts left it.
    let again = list_for(&router, &app_arn).await;
    assert_eq!(
        again.recommendations("a second listing"),
        first_round,
        "case \"a second listing\": a read answers identically, got {:?}",
        again.body
    );
    assert_eq!(
        engine
            .state::<ComAmazonawsResiliencehubAwsresiliencehubState>()
            .lock()
            .grouping_task_count_of(&app_arn),
        1,
        "case \"a second listing\": a read records no task of its own"
    );

    // A second analysis, over a template that has grown a second stack, replaces the
    // recommendations once IT has ended.
    for identifier in ["ThirdOne", "ThirdTwo"] {
        map_a_resource(
            &router,
            &app_arn,
            identifier,
            &[("logicalStackName", "second-stack")],
            &["appcommon"],
        )
        .await;
    }
    let second_task = run_the_analysis(&router, &engine, &app_arn).await;
    assert_ne!(
        second_task, first_task,
        "case \"the second analysis\": a start after the first ended mints a new task"
    );
    let second_round = list_for(&router, &app_arn).await;
    let reported = second_round.recommendations("the second analysis");
    assert_eq!(
        reported.len(),
        2,
        "case \"the second analysis\": both stacks' groupings, got {reported:?}"
    );
    assert!(
        reported
            .iter()
            .all(|recommendation| recommendation["groupingRecommendationId"] != first_handle),
        "case \"the second analysis\": its own recommendations, not the ended task's, got \
         {reported:?}"
    );
}

/// An application this service holds none of has no grouping recommendation to report:
/// the rows are an application deleted since and an application id nothing was created
/// under. An empty page would say the application has no recommendation, which is not
/// what "there is no such application" means.
#[tokio::test]
async fn an_application_the_service_holds_none_of_has_no_grouping_recommendations() {
    let (router, engine) = emulator();

    let deleted = create_an_app(&router, "grouping-rec-deleted").await;
    for identifier in ["Doomed", "AlsoDoomed"] {
        map_a_resource(
            &router,
            &deleted,
            identifier,
            &[("logicalStackName", "doomed-stack")],
            &["appcommon"],
        )
        .await;
    }
    run_the_analysis(&router, &engine, &deleted).await;
    assert_eq!(
        list_for(&router, &deleted)
            .await
            .recommendations("before the delete")
            .len(),
        1,
        "case \"before the delete\": the analysis of the application that is about to go"
    );
    post(&router, "/delete-app", &json!({"appArn": deleted}))
        .await
        .ok("deleting the application");

    for (case, app_arn) in [
        ("an application deleted since", deleted.clone()),
        (
            "an application id nothing was created under",
            format!(
                "arn:aws:resiliencehub:{REGION}:000000000000:app/00000000-0000-4000-8000-000000000000"
            ),
        ),
    ] {
        let reply = list_for(&router, &app_arn).await;
        assert_eq!(
            (reply.status, reply.error_code.as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected HTTP 404 ResourceNotFoundException, got {} {:?} {:?}",
            reply.status,
            reply.error_code,
            reply.body
        );
        let sentence = format!("App not found for appArn {app_arn}");
        assert_eq!(
            reply.text("message"),
            sentence,
            "case {case:?}: expected the message {sentence:?}, got {:?}",
            reply.body
        );
    }
}

/// A listing that names no application reports every application's recommendations, it
/// pages them out of ONE order with no repeat and no loss, and it refuses a `nextToken`
/// it did not issue.
#[tokio::test]
async fn a_listing_pages_one_order_and_refuses_a_token_it_did_not_issue() {
    let (router, engine) = emulator();

    let mut expected_handles = BTreeSet::new();
    for (app_index, stacks) in [(0_usize, ["alpha", "beta"]), (1, ["gamma", "delta"])] {
        let app_arn = create_an_app(&router, &format!("grouping-rec-page-{app_index}")).await;
        for stack in stacks {
            for half in ["One", "Two"] {
                map_a_resource(
                    &router,
                    &app_arn,
                    &format!("{stack}{half}"),
                    &[("logicalStackName", stack)],
                    &["appcommon"],
                )
                .await;
            }
        }
        run_the_analysis(&router, &engine, &app_arn).await;
        for recommendation in list_for(&router, &app_arn)
            .await
            .recommendations("one application's own listing")
        {
            expected_handles.insert(
                recommendation["groupingRecommendationId"]
                    .as_str()
                    .expect("groupingRecommendationId is @required")
                    .to_string(),
            );
        }
    }
    assert_eq!(
        expected_handles.len(),
        4,
        "case \"the whole account\": two applications of two stacks each, got \
         {expected_handles:?}"
    );

    let everything = get(&router, "/list-resource-grouping-recommendations").await;
    let listed = everything.recommendations("a listing that names no application");
    assert_eq!(
        listed.len(),
        expected_handles.len(),
        "case \"a listing that names no application\": every application's recommendations, got \
         {listed:?}"
    );

    // One page at a time walks the same order: every handle once, and the last page
    // carries no token.
    let mut walked = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..10 {
        let target = match token.as_deref() {
            None => "/list-resource-grouping-recommendations?maxResults=1".to_string(),
            Some(token) => format!(
                "/list-resource-grouping-recommendations?maxResults=1&nextToken={token}"
            ),
        };
        let reply = get(&router, &target).await;
        let case = format!("page {page}");
        let page_items = reply.recommendations(&case);
        assert!(
            page_items.len() <= 1,
            "case {case:?}: maxResults=1 bounds the page, got {page_items:?}"
        );
        for recommendation in page_items {
            walked.push(
                recommendation["groupingRecommendationId"]
                    .as_str()
                    .expect("groupingRecommendationId is @required")
                    .to_string(),
            );
        }
        token = reply.body.get("nextToken").and_then(Value::as_str).map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        walked.iter().cloned().collect::<BTreeSet<String>>(),
        expected_handles,
        "case \"the paged walk\": every recommendation exactly once, got {walked:?}"
    );
    assert_eq!(
        walked.len(),
        expected_handles.len(),
        "case \"the paged walk\": no recommendation twice, got {walked:?}"
    );

    let refused = get(
        &router,
        "/list-resource-grouping-recommendations?nextToken=not-a-token",
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, "ValidationException"),
        "case \"a token this operation did not issue\": expected HTTP 400 ValidationException, \
         got {} {:?} {:?}",
        refused.status,
        refused.error_code,
        refused.body
    );
}
