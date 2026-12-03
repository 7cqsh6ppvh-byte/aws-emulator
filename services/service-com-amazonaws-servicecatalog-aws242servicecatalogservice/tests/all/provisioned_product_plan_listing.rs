// SPDX-License-Identifier: CC0-1.0

//! `ListProvisionedProductPlans` over the wire, driven as awsJson1_1 requests through a
//! `MultiServiceRouter` carrying Service Catalog beside the services a plan is computed
//! out of.
//!
//! The rules under test:
//!
//! * the operation "lists the plans for the specified provisioned product or all plans to
//!   which the user has access": with no `ProvisionProductId` every stored plan of the
//!   account is reported, and with one only that provisioned product's plans are;
//! * every member of a reported summary is read from the STORED plan, so a listed plan
//!   carries exactly what its create answered and what `DescribeProvisionedProductPlan`
//!   reports for it — and a plan something has EXECUTED is still one of the account's
//!   plans;
//! * `PageSize` bounds one page and `NextPageToken` resumes the walk where the previous
//!   page stopped, so the pages together report each plan exactly once;
//! * a `ProvisionProductId` this account holds no provisioned product for is refused as a
//!   missing provisioned product, a `PageToken` this service did not mint and an
//!   `AccessLevelFilter$Value` the model does not support are refused as bad parameters,
//!   and a read changes nothing a later caller sees.
//!
//! The rows differ along what the rules generalise over: how many plans the account
//! holds, the product type planned, the tags and provisioning parameters each plan
//! carries, whether the request narrows to one provisioned product, the page size and the
//! access level asked for.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_portfolio, create_product_with_info, create_template_bucket,
    emulator_with_template_services, error_code, first_provisioning_artifact_id, message,
    seed_launch_path, stage_template, staged_template_url, tag_list,
};

/// The only `ProvisionedProductPlanType` the model declares
/// (`smithy_query query="shape" shape="ProvisionedProductPlanType"`).
const PLAN_TYPE: &str = "CLOUDFORMATION";

/// `ProvisionedProductPlanStatus`'s terminal value for a plan that was created
/// (`smithy_query query="shape" shape="ProvisionedProductPlanStatus"`:
/// CREATE_IN_PROGRESS, CREATE_SUCCESS, CREATE_FAILED, EXECUTE_IN_PROGRESS,
/// EXECUTE_SUCCESS, EXECUTE_FAILED).
const CREATE_SUCCESS: &str = "CREATE_SUCCESS";

/// The `AccessLevelFilterKey` values the model declares
/// (`smithy_query query="shape" shape="AccessLevelFilterKey"`).
const ACCESS_LEVEL_KEYS: &[&str] = &["Account", "Role", "User"];

/// The only `AccessLevelFilter$Value` the model supports: "The user to which the access
/// level applies. The only supported value is `self`."
const ACCESS_LEVEL_SELF: &str = "self";

/// How long a poll keeps looking for a condition the emulator's clock owes before it
/// gives up. Far longer than any span this emulator settles on, so a loaded or slow host
/// cannot fail a case a fast one passes: the loop waits for the CONDITION, never for a
/// fixed time.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One row of the listing table: the plan one launch is planned for.
struct PlanCase {
    case: &'static str,
    /// The `ProductType` of the product the row plans a provisioning of.
    product_type: &'static str,
    /// The resources the row's staged template declares, as (logical id, type).
    resources: &'static [(&'static str, &'static str)],
    tags: &'static [(&'static str, &'static str)],
    /// Whether the row's plan names the launch path explicitly.
    names_path: bool,
}

/// A staged template declaring `resources`, each a bare resource of its type: what a
/// plan over the version naming it plans the creation of.
fn template_of(resources: &[(&str, &str)]) -> String {
    let declared: serde_json::Map<String, Value> = resources
        .iter()
        .map(|(logical, kind)| (logical.to_string(), json!({"Type": kind})))
        .collect();
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "A staged product template",
        "Resources": Value::Object(declared)
    })
    .to_string()
}

/// The launch one row plans a provisioning of.
struct Launch {
    product_id: String,
    artifact_id: String,
    /// The id minted for the product's one launch path, which a plan names as `PathId`.
    path_id: String,
}

/// Stage `template`, create one product of `product_type` whose only version names it,
/// put that product in one portfolio and grant this harness's principal access to it:
/// the launch a plan is created for.
async fn seed_launch(
    router: &MultiServiceRouter,
    slug: &str,
    product_type: &str,
    template: &str,
) -> Launch {
    let key = format!("{slug}/template.json");
    stage_template(router, &key, template).await;
    let product_id = create_product_with_info(
        router,
        &format!("{slug}-product"),
        product_type,
        // The accepted `Info` keys are the model's own:
        // `ProvisioningArtifactProperties$Info` documents
        // "Keys accepted: [ LoadTemplateFromURL, ImportFromPhysicalId ]".
        &json!({"LoadTemplateFromURL": staged_template_url(&key)}),
        slug,
    )
    .await;
    let artifact_id = first_provisioning_artifact_id(router, &product_id).await;
    let portfolio_id = create_portfolio(
        router,
        &format!("{slug}-portfolio"),
        "acme",
        &[],
        &format!("{slug}-portfolio"),
    )
    .await;
    let path_id = seed_launch_path(router, &product_id, &portfolio_id).await;
    Launch {
        product_id,
        artifact_id,
        path_id,
    }
}

/// What one created plan is, as the create answered it.
#[derive(Debug, Clone)]
struct CreatedPlan {
    case: String,
    plan_id: String,
    plan_name: String,
    provision_product_id: String,
    provisioned_product_name: String,
    artifact_id: String,
}

/// Create one plan for `launch` and answer what the create said it is.
async fn create_plan(
    router: &MultiServiceRouter,
    case: &str,
    slug: &str,
    launch: &Launch,
    tags: &[(&str, &str)],
    names_path: bool,
) -> CreatedPlan {
    let provisioned_product_name = format!("{slug}-pp");
    let plan_name = format!("{slug}-plan");
    let mut request = json!({
        "PlanName": plan_name,
        "PlanType": PLAN_TYPE,
        "ProductId": launch.product_id,
        "ProvisionedProductName": provisioned_product_name,
        "ProvisioningArtifactId": launch.artifact_id,
        "IdempotencyToken": format!("{slug}-plan-token"),
    });
    if names_path {
        request["PathId"] = json!(launch.path_id);
    }
    if !tags.is_empty() {
        request["Tags"] = tag_list(tags);
    }
    let (status, created) = call(router, "CreateProvisionedProductPlan", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the plan to be created, got {status} with {created}"
    );
    let plan_id = created["PlanId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no PlanId in {created}"))
        .to_string();
    let provision_product_id = created["ProvisionProductId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no ProvisionProductId in {created}"))
        .to_string();
    assert_eq!(
        created["PlanName"].as_str(),
        Some(plan_name.as_str()),
        "case {case:?}: expected the create to answer the plan's name, got {created}"
    );
    CreatedPlan {
        case: case.to_string(),
        plan_id,
        plan_name,
        provision_product_id,
        provisioned_product_name,
        artifact_id: launch.artifact_id.clone(),
    }
}

/// List the account's plans, narrowed by `request`.
async fn list_plans(router: &MultiServiceRouter, case: &str, request: &Value) -> Value {
    let (status, listed) = call(router, "ListProvisionedProductPlans", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the plans to be listed, got {status} with {listed}"
    );
    listed
}

/// The `ProvisionedProductPlans` of one listing, keyed by `PlanId`.
fn summaries(case: &str, listed: &Value) -> BTreeMap<String, Value> {
    listed["ProvisionedProductPlans"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a ProvisionedProductPlans list, got {listed}")
        })
        .iter()
        .map(|summary| {
            (
                summary["PlanId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: a summary has no PlanId: {summary}"))
                    .to_string(),
                summary.clone(),
            )
        })
        .collect()
}

/// The `PlanId`s of one listing, in the order the listing reported them.
fn listed_ids(case: &str, listed: &Value) -> Vec<String> {
    listed["ProvisionedProductPlans"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a ProvisionedProductPlans list, got {listed}")
        })
        .iter()
        .map(|summary| {
            summary["PlanId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a summary has no PlanId: {summary}"))
                .to_string()
        })
        .collect()
}

/// Assert that `summary` reports `plan` exactly as the create answered it.
fn assert_summary_is(case: &str, summary: &Value, plan: &CreatedPlan) {
    for (member, expected) in [
        ("PlanId", plan.plan_id.as_str()),
        ("PlanName", plan.plan_name.as_str()),
        ("ProvisionProductId", plan.provision_product_id.as_str()),
        (
            "ProvisionProductName",
            plan.provisioned_product_name.as_str(),
        ),
        ("PlanType", PLAN_TYPE),
        ("ProvisioningArtifactId", plan.artifact_id.as_str()),
    ] {
        assert_eq!(
            summary[member].as_str(),
            Some(expected),
            "case {case:?}: expected the listed plan's {member} to be {expected:?}, got {summary}"
        );
    }
}

/// Describe one plan.
async fn describe_plan(router: &MultiServiceRouter, case: &str, plan_id: &str) -> Value {
    let (status, body) = call(
        router,
        "DescribeProvisionedProductPlan",
        &json!({"PlanId": plan_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected plan {plan_id} to be described, got {status} with {body}"
    );
    body
}

/// Look at the plan until it reports `wanted`, or the generous deadline passes: a plan's
/// status settles on the emulator's clock, so the loop waits for the CONDITION and never
/// for a fixed time.
async fn plan_settles_to(router: &MultiServiceRouter, case: &str, plan_id: &str, wanted: &str) {
    let started = std::time::Instant::now();
    loop {
        let body = describe_plan(router, case, plan_id).await;
        let reported = body["ProvisionedProductPlanDetails"]["Status"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no plan Status in {body}"))
            .to_string();
        if reported == wanted {
            return;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected plan {plan_id} to reach {wanted}, last reported {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The table of plans the listing suites drive: the rows differ in the product type
/// planned, the resources the version's template declares, the tags the plan carries and
/// whether the request names the launch path.
const PLAN_CASES: &[PlanCase] = &[
    PlanCase {
        case: "one bucket, path named, tagged",
        product_type: "CLOUD_FORMATION_TEMPLATE",
        resources: &[("Data", "AWS::S3::Bucket")],
        tags: &[("owner", "platform"), ("tier", "1")],
        names_path: true,
    },
    PlanCase {
        case: "two resources, path inferred, untagged",
        product_type: "CLOUD_FORMATION_TEMPLATE",
        resources: &[("Data", "AWS::S3::Bucket"), ("Events", "AWS::SQS::Queue")],
        tags: &[],
        names_path: false,
    },
    PlanCase {
        case: "a marketplace product's plan",
        product_type: "MARKETPLACE",
        resources: &[("Queue", "AWS::SQS::Queue")],
        tags: &[("tier", "2")],
        names_path: true,
    },
];

/// Seed one plan per row of [`PLAN_CASES`] on a fresh emulator and answer them.
async fn seed_plans(router: &MultiServiceRouter, prefix: &str) -> Vec<CreatedPlan> {
    create_template_bucket(router).await;
    let mut plans = Vec::new();
    for (row, case) in PLAN_CASES.iter().enumerate() {
        let slug = format!("{prefix}-{row}");
        let launch = seed_launch(
            router,
            &slug,
            case.product_type,
            &template_of(case.resources),
        )
        .await;
        plans.push(create_plan(router, case.case, &slug, &launch, case.tags, case.names_path).await);
    }
    plans
}

/// With no `ProvisionProductId` every plan the account holds is reported, and each
/// summary reports the STORED plan: the same values the create answered and the describe
/// reports.
#[tokio::test]
async fn every_plan_of_the_account_is_listed() {
    let router = emulator_with_template_services();
    let plans = seed_plans(&router, "list-all").await;

    let case = "every plan";
    let listed = list_plans(&router, case, &json!({})).await;
    let reported = summaries(case, &listed);
    assert_eq!(
        reported.len(),
        plans.len(),
        "case {case:?}: expected the {} stored plans, got {listed}",
        plans.len()
    );
    assert!(
        listed["NextPageToken"].is_null(),
        "case {case:?}: the whole set fits in one page, so no cursor is owed, got {listed}"
    );
    for plan in &plans {
        let summary = reported.get(&plan.plan_id).unwrap_or_else(|| {
            panic!(
                "case {:?}: expected plan {} to be listed, got {listed}",
                plan.case, plan.plan_id
            )
        });
        assert_summary_is(&plan.case, summary, plan);

        // The same stored plan the describe reports: a list and a describe of one plan
        // cannot report it two ways.
        let described = describe_plan(&router, &plan.case, &plan.plan_id).await;
        let details = &described["ProvisionedProductPlanDetails"];
        for member in [
            "PlanId",
            "PlanName",
            "ProvisionProductId",
            "ProvisionProductName",
            "PlanType",
            "ProvisioningArtifactId",
        ] {
            assert_eq!(
                summary[member], details[member],
                "case {:?}: expected the listed {member} to be the described one, got \
                 {summary} and {details}",
                plan.case
            );
        }
    }

    // A read changes nothing a later caller sees: the same request answers the same set.
    let again = list_plans(&router, case, &json!({})).await;
    assert_eq!(
        summaries(case, &again),
        reported,
        "case {case:?}: listing the plans must not change what a later caller sees"
    );
}

/// `ProvisionProductId` narrows the listing to the plans of ONE provisioned product.
#[tokio::test]
async fn a_listing_narrowed_to_one_provisioned_product_reports_only_its_plans() {
    let router = emulator_with_template_services();
    let plans = seed_plans(&router, "list-one").await;

    for plan in &plans {
        let case = format!("{} narrowed to its provisioned product", plan.case);
        let listed = list_plans(
            &router,
            &case,
            &json!({"ProvisionProductId": plan.provision_product_id}),
        )
        .await;
        let reported = summaries(&case, &listed);
        assert_eq!(
            reported.keys().cloned().collect::<Vec<_>>(),
            vec![plan.plan_id.clone()],
            "case {case:?}: expected only the plan of {}, got {listed}",
            plan.provision_product_id
        );
        assert_summary_is(&case, &reported[&plan.plan_id], plan);
    }
}

/// `PageSize` bounds one page and `NextPageToken` resumes the walk where the previous
/// page stopped, so the pages together report each plan exactly once.
#[tokio::test]
async fn page_size_bounds_a_page_and_the_token_resumes_the_walk() {
    let router = emulator_with_template_services();
    let plans = seed_plans(&router, "list-page").await;
    let count = plans.len();
    let all: BTreeSet<String> = plans.iter().map(|plan| plan.plan_id.clone()).collect();

    // The order the whole set comes out in, which the walk below must reproduce.
    let whole = listed_ids("whole set", &list_plans(&router, "whole set", &json!({})).await);

    // Every page size from one plan per page up to the modelled `PageSize` maximum of
    // 20, plus the default 0 — which asks for no caller-imposed bound.
    for page_size in [0usize, 1, 2, count, count + 1, 20] {
        let case = format!("walk at PageSize={page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let mut request = json!({"PageSize": page_size});
            if let Some(cursor) = &token {
                request["PageToken"] = json!(cursor);
            }
            let page = list_plans(&router, &case, &request).await;
            let ids = listed_ids(&case, &page);
            if page_size > 0 {
                assert!(
                    ids.len() <= page_size,
                    "case {case:?}: PageSize {page_size} is a bound, got {} entries in {page}",
                    ids.len()
                );
            }
            walked.extend(ids);
            pages += 1;
            token = page["NextPageToken"].as_str().map(str::to_string);
            if token.is_none() {
                break;
            }
            assert!(
                pages <= count + 1,
                "case {case:?}: the walk must terminate, got {pages} pages for {count} plans"
            );
        }
        assert_eq!(
            walked, whole,
            "case {case:?}: the pages together must report the whole set, in the order one \
             page reports it"
        );
        assert_eq!(
            walked.iter().cloned().collect::<BTreeSet<_>>(),
            all,
            "case {case:?}: expected every stored plan exactly once, got {walked:?}"
        );
        let expected_pages = if page_size == 0 {
            1
        } else {
            count.div_ceil(page_size).max(1)
        };
        assert_eq!(
            pages, expected_pages,
            "case {case:?}: expected {expected_pages} page(s) for {count} plans, got {pages}"
        );
    }

    // `PageSize` is modelled `range 0..20`: the bounds are served above, and the first
    // value past the maximum is refused by the modelled constraint.
    let (status, refused) = call(
        &router,
        "ListProvisionedProductPlans",
        &json!({"PageSize": 21}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"PageSize past the maximum\": expected a 400 refusal, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "case \"PageSize past the maximum\": expected ValidationException, got {refused}"
    );
}

/// An `AccessLevelFilter` selects this account's set under every modelled `Key`, and only
/// a `Value` the model does not support is refused.
#[tokio::test]
async fn an_access_level_filter_selects_this_accounts_plans() {
    let router = emulator_with_template_services();
    let plans = seed_plans(&router, "list-access").await;
    let all: BTreeSet<String> = plans.iter().map(|plan| plan.plan_id.clone()).collect();

    for key in ACCESS_LEVEL_KEYS {
        for value in [None, Some(ACCESS_LEVEL_SELF)] {
            let case = format!("AccessLevelFilter Key={key} Value={value:?}");
            let mut filter = json!({"Key": key});
            if let Some(value) = value {
                filter["Value"] = json!(value);
            }
            let listed = list_plans(&router, &case, &json!({"AccessLevelFilter": filter})).await;
            assert_eq!(
                summaries(&case, &listed).keys().cloned().collect::<BTreeSet<_>>(),
                all,
                "case {case:?}: expected this account's plans, got {listed}"
            );
        }
    }

    for value in ["other", "arn:aws:iam::000000000000:user/someone"] {
        let case = format!("AccessLevelFilter Value={value}");
        let (status, refused) = call(
            &router,
            "ListProvisionedProductPlans",
            &json!({"AccessLevelFilter": {"Key": "User", "Value": value}}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a 400 refusal, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "InvalidParametersException",
            "case {case:?}: expected InvalidParametersException, got {refused}"
        );
        assert_eq!(
            message(&refused),
            format!(
                "Invalid AccessLevelFilter value {value}: the only supported value is \
                 {ACCESS_LEVEL_SELF}."
            ),
            "case {case:?}: expected the sentence this service refuses an unsupported access \
             level value with, got {refused}"
        );
    }
}

/// A `ProvisionProductId` this account holds no provisioned product for is refused as a
/// missing provisioned product, and a `PageToken` this service did not mint as a bad
/// parameter.
#[tokio::test]
async fn a_listing_refuses_what_it_cannot_serve() {
    let router = emulator_with_template_services();
    let plans = seed_plans(&router, "list-refuse").await;

    // An identifier of the right shape that nothing stored carries, and the id of a
    // provisioned product's PLAN, which is not a provisioned product either.
    for unknown in [
        "pp-doesnotexist".to_string(),
        plans[0].plan_id.clone(),
        "pp_0".to_string(),
    ] {
        let case = format!("ProvisionProductId {unknown}");
        let (status, refused) = call(
            &router,
            "ListProvisionedProductPlans",
            &json!({"ProvisionProductId": unknown}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a 400 refusal, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {refused}"
        );
        assert_eq!(
            message(&refused),
            format!("Provisioned product not found: {unknown}"),
            "case {case:?}: expected the sentence this service refuses a missing provisioned \
             product with, got {refused}"
        );
    }

    // A page token is this service's own opaque cursor: anything else is a bad
    // parameter. The rows differ in HOW they are not one of ours: not hex at all, hex
    // of a value the modelled `Id` pattern does not admit, and hex of nothing.
    for token in ["not-a-cursor", "2121", "00"] {
        let case = format!("PageToken {token}");
        let (status, refused) = call(
            &router,
            "ListProvisionedProductPlans",
            &json!({"PageToken": token}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a 400 refusal, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "InvalidParametersException",
            "case {case:?}: expected InvalidParametersException, got {refused}"
        );
        assert_eq!(
            message(&refused),
            "PageToken is not a valid page token.",
            "case {case:?}: expected the sentence every paged read in this service refuses a \
             foreign cursor with, got {refused}"
        );
    }
}

/// A plan something has EXECUTED is still one of the account's plans: executing it
/// carries its resource changes out, it does not remove the plan.
#[tokio::test]
async fn an_executed_plan_is_still_listed() {
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    let case = "an executed plan";
    let launch = seed_launch(
        &router,
        "list-executed",
        "CLOUD_FORMATION_TEMPLATE",
        &template_of(&[("Data", "AWS::S3::Bucket")]),
    )
    .await;
    let plan = create_plan(
        &router,
        case,
        "list-executed",
        &launch,
        &[("owner", "platform")],
        true,
    )
    .await;
    plan_settles_to(&router, case, &plan.plan_id, CREATE_SUCCESS).await;

    let (status, executed) = call(
        &router,
        "ExecuteProvisionedProductPlan",
        &json!({"PlanId": plan.plan_id, "IdempotencyToken": "list-executed-exec"}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the plan to be executed, got {status} with {executed}"
    );

    let listed = list_plans(
        &router,
        case,
        &json!({"ProvisionProductId": plan.provision_product_id}),
    )
    .await;
    let reported = summaries(case, &listed);
    assert_eq!(
        reported.keys().cloned().collect::<Vec<_>>(),
        vec![plan.plan_id.clone()],
        "case {case:?}: expected the executed plan to still be listed, got {listed}"
    );
    assert_summary_is(case, &reported[&plan.plan_id], &plan);
}
