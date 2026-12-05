// SPDX-License-Identifier: CC0-1.0

//! How `ExecuteProvisionedProductPlan` refuses a plan that is in no state to be executed,
//! driven as awsJson1_1 requests through a `MultiServiceRouter` carrying Service Catalog
//! beside the services a plan's change set is computed out of.
//!
//! The rule under test: a plan can be executed only from the one
//! `ProvisionedProductPlanStatus` that says its change set has been computed and nothing
//! has executed it (`CREATE_SUCCESS`), so an execution of a plan in ANY other status is
//! refused with HTTP 400 `InvalidParametersException` whose message is the fixed sentence
//! `Cannot execute ProvisionProduct Plan. Plan is in Invalid State ` followed by the
//! status the plan is in, read from service state — no plan id, no trailing period.
//!
//! The rows differ along what the rule generalises over: WHICH status the plan is in when
//! the execution arrives (one the clock still owes a transition from, and two terminal
//! ones), reached by a different history in each row, plus the product type, the template
//! the planned launch names and the tags the plan carries.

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

/// Every `ProvisionedProductPlanStatus` value (`smithy_query query="shape"
/// shape="ProvisionedProductPlanStatus"`: CREATE_IN_PROGRESS, CREATE_SUCCESS,
/// CREATE_FAILED, EXECUTE_IN_PROGRESS, EXECUTE_SUCCESS, EXECUTE_FAILED). `CREATE_SUCCESS`
/// is the one a plan is executable from; the rest are what this suite drives.
const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
const CREATE_SUCCESS: &str = "CREATE_SUCCESS";
const CREATE_FAILED: &str = "CREATE_FAILED";
const EXECUTE_IN_PROGRESS: &str = "EXECUTE_IN_PROGRESS";
const EXECUTE_SUCCESS: &str = "EXECUTE_SUCCESS";

/// The error code an execution of a plan in a status it cannot be executed from is
/// refused with: the plan is a PARAMETER of the request, so the state it is in makes that
/// parameter invalid (`smithy_query query="operation"
/// operation="ExecuteProvisionedProductPlan"` models InvalidParametersException,
/// InvalidStateException and ResourceNotFoundException, all at HTTP 400).
const INVALID_PARAMETERS: &str = "InvalidParametersException";

/// The fixed text of that refusal's message. The status the plan is in follows it, and
/// nothing else does.
const INVALID_PLAN_STATE_PREFIX: &str =
    "Cannot execute ProvisionProduct Plan. Plan is in Invalid State ";

/// How long a poll keeps looking for a status the emulator's clock owes before it gives
/// up. Far longer than any span this emulator settles on, so a loaded or slow host cannot
/// fail a case a fast one passes: the loop waits for the CONDITION, never for a fixed
/// time.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A staged product template declaring ONE bucket, named by a parameter.
fn one_bucket_template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "A staged product template",
        "Parameters": {"BucketName": {"Type": "String"}},
        "Resources": {
            "Data": {
                "Type": "AWS::S3::Bucket",
                "Properties": {"BucketName": {"Ref": "BucketName"}}
            }
        }
    })
    .to_string()
}

/// A staged template declaring TWO buckets, each named by a parameter.
fn two_bucket_template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {"BucketName": {"Type": "String"}, "ArchiveName": {"Type": "String"}},
        "Resources": {
            "Data": {
                "Type": "AWS::S3::Bucket",
                "Properties": {"BucketName": {"Ref": "BucketName"}}
            },
            "Archive": {
                "Type": "AWS::S3::Bucket",
                "Properties": {"BucketName": {"Ref": "ArchiveName"}}
            }
        }
    })
    .to_string()
}

/// WHICH history puts the row's plan in the status the execution is then refused on.
#[derive(Debug, Clone, Copy)]
enum History {
    /// The change set is still being computed, so the plan has no settled list of changes:
    /// the execution arrives straight after the plan was created.
    ChangeSetInFlight,
    /// The change set could not be computed at all, because the product version names a
    /// template nothing can read.
    ChangeSetRefused,
    /// Something has executed the plan and that execution is still in flight.
    ExecutionInFlight,
    /// Something has executed the plan and that execution has settled.
    Executed,
}

/// One row of the refusal table.
#[derive(Debug, Clone, Copy)]
struct Case {
    case: &'static str,
    /// Names this row's product, portfolio, plan, provisioned product and staged
    /// template, so no two rows share one.
    slug: &'static str,
    history: History,
    /// The `ProductType` of the product the row plans a provisioning of.
    product_type: &'static str,
    /// Whether the row's template declares the second (archive) bucket, which the plan
    /// then names a parameter for.
    archives: bool,
    tags: &'static [(&'static str, &'static str)],
    /// The statuses the plan may be in when the refused execution arrives: one value for
    /// a history that settles, and both of a transition's ends for one the clock owes.
    statuses: &'static [&'static str],
}

/// Describe one plan.
async fn describe_plan(router: &MultiServiceRouter, plan_id: &str) -> (u16, Value) {
    call(
        router,
        "DescribeProvisionedProductPlan",
        &json!({"PlanId": plan_id}),
    )
    .await
}

/// Look at the plan until it reports `wanted`, or the generous deadline passes: a plan's
/// status settles on the emulator's clock, so the loop waits for the CONDITION and never
/// for a fixed time.
async fn plan_settles_to(router: &MultiServiceRouter, case: &str, plan_id: &str, wanted: &str) {
    let started = std::time::Instant::now();
    loop {
        let (status, body) = describe_plan(router, plan_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected plan {plan_id} to be described, got {status} with {body}"
        );
        let reported = body["ProvisionedProductPlanDetails"]["Status"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no plan Status in {body}"))
            .to_string();
        if reported == wanted {
            return;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected plan {plan_id} to reach {wanted}, last reported \
             {reported:?} with {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create one plan for a product version naming `info` as its template source, and answer
/// the plan id the service minted.
async fn seed_plan(router: &MultiServiceRouter, case: &Case, info: &Value) -> String {
    let slug = case.slug;
    let product_id = create_product_with_info(
        router,
        &format!("{slug}-product"),
        case.product_type,
        info,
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
    seed_launch_path(router, &product_id, &portfolio_id).await;

    let mut parameters = vec![json!({
        "Key": "BucketName",
        "Value": format!("{slug}-planned"),
        "UsePreviousValue": false,
    })];
    if case.archives {
        parameters.push(json!({
            "Key": "ArchiveName",
            "Value": format!("{slug}-archive"),
            "UsePreviousValue": false,
        }));
    }
    let mut request = json!({
        "PlanName": format!("{slug}-plan"),
        "PlanType": PLAN_TYPE,
        "ProductId": product_id,
        "ProvisionedProductName": format!("{slug}-pp"),
        "ProvisioningArtifactId": artifact_id,
        "IdempotencyToken": format!("{slug}-plan-token"),
    });
    // A product version that names no readable template declares no parameters either, so
    // only a row whose change set CAN be computed carries them.
    if !matches!(case.history, History::ChangeSetRefused) {
        request["ProvisioningParameters"] = Value::Array(parameters);
    }
    if !case.tags.is_empty() {
        request["Tags"] = tag_list(case.tags);
    }

    let (status, created) = call(router, "CreateProvisionedProductPlan", &request).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the plan to be created, got {status} with {created}",
        case.case
    );
    created["PlanId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no PlanId in {created}", case.case))
        .to_string()
}

/// Ask for one execution of `plan_id`.
async fn execute(router: &MultiServiceRouter, plan_id: &str, token: &str) -> (u16, Value) {
    call(
        router,
        "ExecuteProvisionedProductPlan",
        &json!({"PlanId": plan_id, "IdempotencyToken": token}),
    )
    .await
}

/// A plan is executable only from the one status that says its change set has been
/// computed and nothing has executed it: an execution of a plan in any other status is
/// refused as an invalid parameter, named by the status the plan is in.
#[tokio::test]
async fn an_execution_of_a_plan_in_a_status_it_cannot_be_executed_from_is_refused() {
    let cases = [
        Case {
            case: "a plan whose change set is still being computed",
            slug: "state-planning",
            history: History::ChangeSetInFlight,
            product_type: "CLOUD_FORMATION_TEMPLATE",
            archives: false,
            tags: &[],
            // The plan is answered in the non-terminal status and the clock owes the
            // transition, so a caller acting straight after the create sees it.
            statuses: &[CREATE_IN_PROGRESS],
        },
        Case {
            case: "a plan whose change set could not be computed at all",
            slug: "state-unplanned",
            history: History::ChangeSetRefused,
            product_type: "CLOUD_FORMATION_TEMPLATE",
            archives: false,
            tags: &[("env", "dev")],
            statuses: &[CREATE_FAILED],
        },
        Case {
            case: "a plan whose execution is still in flight",
            slug: "state-executing",
            history: History::ExecutionInFlight,
            product_type: "CLOUD_FORMATION_TEMPLATE",
            archives: true,
            tags: &[("owner", "platform")],
            // Either end of the transition the clock owes the execution refuses the next
            // one, so the row admits both and pins the sentence to whichever it reports.
            statuses: &[EXECUTE_IN_PROGRESS, EXECUTE_SUCCESS],
        },
        Case {
            case: "a plan something has already executed",
            slug: "state-executed",
            history: History::Executed,
            product_type: "CLOUD_FORMATION_TEMPLATE",
            archives: false,
            tags: &[],
            statuses: &[EXECUTE_SUCCESS],
        },
        Case {
            case: "a Marketplace product's plan something has already executed",
            slug: "state-executed-marketplace",
            history: History::Executed,
            product_type: "MARKETPLACE",
            archives: true,
            tags: &[("tier", "2"), ("env", "prod")],
            statuses: &[EXECUTE_SUCCESS],
        },
    ];

    let router = emulator_with_template_services();
    create_template_bucket(&router).await;

    for case in &cases {
        let slug = case.slug;
        let info = match case.history {
            // A product version naming the physical id of a stack that does not exist
            // addresses a template nothing can read, so the change set cannot be computed.
            History::ChangeSetRefused => json!({"ImportFromPhysicalId": "SC-000000000000-absent"}),
            _ => {
                let key = format!("{slug}/template.json");
                let template = if case.archives {
                    two_bucket_template()
                } else {
                    one_bucket_template()
                };
                stage_template(&router, &key, &template).await;
                json!({"LoadTemplateFromURL": staged_template_url(&key)})
            }
        };
        let plan_id = seed_plan(&router, case, &info).await;

        // Each row's history, which is what puts the plan in the status the refused
        // execution then names.
        match case.history {
            History::ChangeSetInFlight => {}
            History::ChangeSetRefused => {
                plan_settles_to(&router, case.case, &plan_id, CREATE_FAILED).await;
            }
            History::ExecutionInFlight | History::Executed => {
                plan_settles_to(&router, case.case, &plan_id, CREATE_SUCCESS).await;
                let (status, executed) =
                    execute(&router, &plan_id, &format!("{slug}-exec-token")).await;
                assert_eq!(
                    status, 200,
                    "case {:?}: expected the plan to be executed, got {status} with {executed}",
                    case.case
                );
                if matches!(case.history, History::Executed) {
                    plan_settles_to(&router, case.case, &plan_id, EXECUTE_SUCCESS).await;
                }
            }
        }

        // A NEW idempotency token, so no repeat of an earlier request is replayed: this is
        // an execution of the plan in the status its history put it in.
        let (status, refused) = execute(&router, &plan_id, &format!("{slug}-exec-token-two")).await;
        assert_eq!(
            status, 400,
            "case {:?}: expected the execution to be refused, got {status} with {refused}",
            case.case
        );
        assert_eq!(
            error_code(&refused),
            INVALID_PARAMETERS,
            "case {:?}: expected {INVALID_PARAMETERS}, got {refused}",
            case.case
        );
        let reported = message(&refused);
        let named = reported.strip_prefix(INVALID_PLAN_STATE_PREFIX);
        assert!(
            named.is_some_and(|status| case.statuses.contains(&status)),
            "case {:?}: expected the fixed text {INVALID_PLAN_STATE_PREFIX:?} followed by one \
             of {:?}, got {reported:?}",
            case.case,
            case.statuses
        );
        // AWS's sentence addresses no plan and ends with no period: the status is the one
        // variable part of it.
        assert!(
            !reported.contains(&plan_id) && !reported.ends_with('.'),
            "case {:?}: expected the refusal to name only the plan's status, got {reported:?}",
            case.case
        );
    }
}
