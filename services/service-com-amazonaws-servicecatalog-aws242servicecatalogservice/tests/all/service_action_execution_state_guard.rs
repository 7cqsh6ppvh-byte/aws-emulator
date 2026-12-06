// SPDX-License-Identifier: CC0-1.0

//! WHICH provisioned products a self-service action can be executed on, driven as
//! awsJson1_1 requests through the same `MultiServiceRouter` the production emulator
//! mounts.
//!
//! The rule under test: a self-service action is performed on the resources a provisioning
//! stood up, so `ExecuteProvisionedProductServiceAction` serves the request only while the
//! provisioned product is in a status that allows actions, and refuses it from every other
//! status with HTTP 400, the error code `ValidationException` and one sentence naming the
//! action asked for. Such a refusal WRITES NOTHING: the provisioned product keeps the
//! status it had and its record history keeps exactly the records of the request operations
//! that did happen.
//!
//! The rows differ along which status outside that set the provisioned product is in and how
//! it got there — an execution still in flight, a last operation that did not happen, and a
//! provisioned product a plan created and nothing has provisioned — with the stable status
//! that DOES allow actions as the control, which the same request is served from.
//!
//! Every assertion is about STORED state: the status is read back through
//! `DescribeProvisionedProduct` and the history through `ListRecordHistory`, both of them
//! readers of what the earlier calls persisted.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_portfolio, create_product, emulator_with_automation_services, error_code,
    first_provisioning_artifact_id, is_catalog_id, message, seed_launch_path, ssm,
};

/// How long a poll keeps looking for a condition the emulator's clock owes before it gives
/// up. Far longer than any span this emulator settles on, so a loaded or slow host cannot
/// fail a case a fast one passes: every loop below waits for the CONDITION, never for a
/// fixed time.
const POLL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(90);

/// How long a poll waits between two looks.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// `ProvisionedProductStatus`'s stable value, "ready to perform any operation"
/// (`smithy_query query="shape" shape="ProvisionedProductStatus"`: AVAILABLE, UNDER_CHANGE,
/// TAINTED, ERROR, PLAN_IN_PROGRESS).
const AVAILABLE: &str = "AVAILABLE";

/// The value of a provisioned product whose last operation is still in flight: "operations
/// performed might not have valid results. Wait for an AVAILABLE status before performing
/// operations".
const UNDER_CHANGE: &str = "UNDER_CHANGE";

/// The value of one whose "stack is not running".
const ERROR: &str = "ERROR";

/// The value of one "the plan operations were performed to provision a new product, but
/// resources have not yet been created" for.
const PLAN_IN_PROGRESS: &str = "PLAN_IN_PROGRESS";

/// The `RecordType` the record of an EXECUTION of a self-service action carries, which the
/// three values `RecordDetail$RecordType` documents (`smithy_query query="doc"
/// shape="RecordDetail" member="RecordType"`: PROVISION_PRODUCT,
/// UPDATE_PROVISIONED_PRODUCT, TERMINATE_PROVISIONED_PRODUCT) do not include: it is
/// recorded behaviour.
const EXECUTE_PROVISIONED_PRODUCT_ACTION: &str = "EXECUTE_PROVISIONED_PRODUCT_ACTION";

/// The `PlanType` a plan over a CloudFormation-backed product carries, the only value the
/// model admits (`smithy_query query="shape" shape="ProvisionedProductPlanType"`).
const PLAN_TYPE: &str = "CLOUDFORMATION";

/// The `SearchFilter` key that scopes a record history to one provisioned product:
/// "`provisionedproduct` - Filter results based on the provisioned product identifier"
/// (`smithy_query query="doc" shape="ListRecordHistorySearchFilter" member="Key"`).
const FILTER_BY_PROVISIONED_PRODUCT: &str = "provisionedproduct";

/// The runbook every row's action names: one whose single step waits out a span far longer
/// than this suite's own work, so an execution of it is still in flight at every look a case
/// takes at it. Nothing here ever waits for that span — the wait is what keeps the
/// provisioned product in a transitive status while a case acts on it.
const WAITING_RUNBOOK: &str = "ServiceCatalog-WaitForTheCase";

/// The span that runbook's one step waits out, as an ISO 8601 duration.
const WAITING_RUNBOOK_SPAN: &str = "PT10M";

/// A runbook name Systems Manager holds nothing under, so the execution of an action naming
/// it is refused by that service and the record of it ends as a failure — which is what
/// leaves the provisioned product reporting [`ERROR`].
const MISSING_RUNBOOK: &str = "ServiceCatalog-NoRunbookOfThisName";

/// The sentence Service Catalog refuses an execution of a self-service action with when the
/// provisioned product is not in a status that allows actions.
///
/// Fixed text either side of the one variable part, which is the action the request asked to
/// execute.
fn refusal_sentence(service_action_id: &str) -> String {
    format!(
        "Can't execute action {service_action_id} because it's still under change or its \
         status does not allow Actions."
    )
}

/// How a row's provisioned product comes to be in the status the row is about.
enum Reach {
    /// One execution of the action was accepted and the automation it started has not
    /// ended, so the provisioned product is being changed already.
    AnExecutionStillInFlight,
    /// One execution was accepted and Systems Manager would not run its automation, so the
    /// last operation on the provisioned product did not happen.
    ALastOperationThatDidNotHappen,
    /// A plan brought the provisioned product into existence and nothing has provisioned it,
    /// so no resources stand behind it.
    APlanNothingHasProvisioned,
    /// The launch settled: the resources are standing and nothing is in flight.
    ALaunchThatSettled,
}

/// One row of the status table.
struct StateCase {
    case: &'static str,
    /// How the provisioned product gets into [`StateCase::status`].
    reach: Reach,
    /// The `ProvisionedProductStatus` it is in when the action is executed on it.
    status: &'static str,
    /// Whether that status allows a self-service action to be executed.
    allows_actions: bool,
}

/// What one row seeded: the emulator it seeded into, the provisioned product the action is
/// executed on and the action associated with the version it was provisioned from.
struct Seeded {
    router: MultiServiceRouter,
    provisioned_product_id: String,
    service_action_id: String,
}

/// Create one Automation runbook whose single step waits out `span`, as an administrator
/// stages the document a self-service action names before creating the action from it.
async fn create_runbook(router: &MultiServiceRouter, name: &str, span: &str) {
    let content = json!({
        "schemaVersion": "0.3",
        "description": "Waits out the span the case gives it.",
        "mainSteps": [
            {"name": "wait", "action": "aws:sleep", "inputs": {"Duration": span}},
        ],
    });
    let (status, created) = ssm(
        router,
        "CreateDocument",
        &json!({
            "Name": name,
            "DocumentType": "Automation",
            "Content": content.to_string(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the runbook {name} must be created first, got {status} with {created}"
    );
}

/// Create one `SSM_AUTOMATION` self-service action naming the runbook `document`, and answer
/// the id the service minted.
///
/// The definition keys are the model's own (`smithy_query query="shape"
/// shape="ServiceActionDefinitionKey"`: Name, Version, AssumeRole, Parameters) and
/// `DefinitionType` is the one value `ServiceActionDefinitionType` admits.
async fn create_action(router: &MultiServiceRouter, name: &str, document: &str) -> String {
    let (status, created) = call(
        router,
        "CreateServiceAction",
        &json!({
            "Name": name,
            "DefinitionType": "SSM_AUTOMATION",
            "Definition": {"Name": document, "Version": "1"},
            "IdempotencyToken": format!("{name}-action"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateServiceAction {name}: expected 200, got {status} with {created}"
    );
    created["ServiceActionDetail"]["ServiceActionSummary"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateServiceAction {name}: no Id in {created}"))
        .to_string()
}

/// Associate one self-service action with one product version.
async fn associate(
    router: &MultiServiceRouter,
    product_id: &str,
    provisioning_artifact_id: &str,
    service_action_id: &str,
) {
    let (status, body) = call(
        router,
        "AssociateServiceActionWithProvisioningArtifact",
        &json!({
            "ProductId": product_id,
            "ProvisioningArtifactId": provisioning_artifact_id,
            "ServiceActionId": service_action_id,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "associating {service_action_id} with {provisioning_artifact_id}: expected 200, got \
         {status} with {body}"
    );
}

/// Provision one product and answer the id of the provisioned product it minted.
async fn provision(
    router: &MultiServiceRouter,
    name: &str,
    product_id: &str,
    provisioning_artifact_id: &str,
) -> String {
    let (status, provisioned) = call(
        router,
        "ProvisionProduct",
        &json!({
            "ProductId": product_id,
            "ProvisioningArtifactId": provisioning_artifact_id,
            "ProvisionedProductName": format!("{name}-stack"),
            "ProvisionToken": format!("{name}-provision"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "provisioning {name}: expected 200, got {status} with {provisioned}"
    );
    provisioned["RecordDetail"]["ProvisionedProductId"]
        .as_str()
        .unwrap_or_else(|| panic!("provisioning {name}: no ProvisionedProductId in {provisioned}"))
        .to_string()
}

/// Plan the provisioning of a provisioned product this account does not hold yet, and answer
/// the id of the provisioned product the plan brought into existence.
async fn plan(
    router: &MultiServiceRouter,
    name: &str,
    product_id: &str,
    provisioning_artifact_id: &str,
) -> String {
    let (status, created) = call(
        router,
        "CreateProvisionedProductPlan",
        &json!({
            "PlanName": format!("{name}-plan"),
            "PlanType": PLAN_TYPE,
            "ProductId": product_id,
            "ProvisioningArtifactId": provisioning_artifact_id,
            "ProvisionedProductName": format!("{name}-planned"),
            "IdempotencyToken": format!("{name}-plan-token"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "planning {name}: expected 200, got {status} with {created}"
    );
    created["ProvisionProductId"]
        .as_str()
        .unwrap_or_else(|| panic!("planning {name}: no ProvisionProductId in {created}"))
        .to_string()
}

/// One `ExecuteProvisionedProductServiceAction` request.
async fn execute(
    router: &MultiServiceRouter,
    provisioned_product_id: &str,
    service_action_id: &str,
    token: &str,
) -> (u16, Value) {
    call(
        router,
        "ExecuteProvisionedProductServiceAction",
        &json!({
            "ProvisionedProductId": provisioned_product_id,
            "ServiceActionId": service_action_id,
            "ExecuteToken": token,
        }),
    )
    .await
}

/// The `ProvisionedProductStatus` one provisioned product reports.
async fn reported_status(
    router: &MultiServiceRouter,
    case: &str,
    provisioned_product_id: &str,
) -> String {
    let (status, described) = call(
        router,
        "DescribeProvisionedProduct",
        &json!({"Id": provisioned_product_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeProvisionedProduct({provisioned_product_id}): expected 200, got \
         {status} with {described}"
    );
    described["ProvisionedProductDetail"]["Status"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no Status in {described}"))
        .to_string()
}

/// Look at the provisioned product until it reports `wanted`, or the generous deadline
/// passes: the transition belongs to the emulator's clock, so the loop waits for the
/// CONDITION and never for a fixed time.
async fn settles_to(
    router: &MultiServiceRouter,
    case: &str,
    provisioned_product_id: &str,
    wanted: &str,
) {
    let started = std::time::Instant::now();
    loop {
        let reported = reported_status(router, case, provisioned_product_id).await;
        if reported == wanted {
            return;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected the provisioned product to reach {wanted}, last reported \
             {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `RecordId`s the record history of one provisioned product holds, in the order
/// reported.
async fn history_ids(
    router: &MultiServiceRouter,
    case: &str,
    provisioned_product_id: &str,
) -> Vec<String> {
    let (status, listed) = call(
        router,
        "ListRecordHistory",
        &json!({
            "SearchFilter": {
                "Key": FILTER_BY_PROVISIONED_PRODUCT,
                "Value": provisioned_product_id,
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListRecordHistory({provisioned_product_id}): expected 200, got {status} \
         with {listed}"
    );
    listed["RecordDetails"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no RecordDetails list in {listed}"))
        .iter()
        .map(|detail| {
            detail["RecordId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a record has no RecordId: {detail}"))
                .to_string()
        })
        .collect()
}

/// Seed one row: an emulator holding Service Catalog and the Systems Manager that runs a
/// self-service action's automation, a product with a launch path, the action associated
/// with its one version, and a provisioned product brought into the row's own status.
async fn seed(index: usize, case: &StateCase) -> Seeded {
    let router = emulator_with_automation_services();
    let name = format!("state-guard-{index}");
    create_runbook(&router, WAITING_RUNBOOK, WAITING_RUNBOOK_SPAN).await;

    let portfolio_id =
        create_portfolio(&router, &format!("{name}-portfolio"), "acme", &[], &name).await;
    let product_id = create_product(&router, &format!("{name}-product"), &name).await;
    seed_launch_path(&router, &product_id, &portfolio_id).await;
    let provisioning_artifact_id = first_provisioning_artifact_id(&router, &product_id).await;

    // The action under test names the runbook whose fate this row needs: one Systems Manager
    // runs and does not finish, or one it holds nothing under and so will not run at all.
    let document = match case.reach {
        Reach::ALastOperationThatDidNotHappen => MISSING_RUNBOOK,
        _ => WAITING_RUNBOOK,
    };
    let service_action_id = create_action(&router, &name, document).await;
    associate(
        &router,
        &product_id,
        &provisioning_artifact_id,
        &service_action_id,
    )
    .await;

    let provisioned_product_id = match case.reach {
        Reach::APlanNothingHasProvisioned => {
            plan(&router, &name, &product_id, &provisioning_artifact_id).await
        }
        _ => {
            let provisioned_product_id =
                provision(&router, &name, &product_id, &provisioning_artifact_id).await;
            settles_to(&router, case.case, &provisioned_product_id, AVAILABLE).await;
            if !matches!(case.reach, Reach::ALaunchThatSettled) {
                // The one operation that puts the provisioned product where this row wants
                // it: an execution the launch's own settled state admits.
                let (status, executed) = execute(
                    &router,
                    &provisioned_product_id,
                    &service_action_id,
                    &format!("{name}-first"),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: the first execution must be accepted, got {status} with {executed}",
                    case.case
                );
            }
            provisioned_product_id
        }
    };
    settles_to(&router, case.case, &provisioned_product_id, case.status).await;

    Seeded {
        router,
        provisioned_product_id,
        service_action_id,
    }
}

/// A self-service action is executed on a provisioned product only from a status that allows
/// actions; from every other status the request is refused with HTTP 400,
/// `ValidationException` and the sentence naming the action, and the refusal writes nothing.
#[tokio::test]
async fn a_self_service_action_is_refused_unless_the_provisioned_products_status_allows_actions() {
    // Rows differ along the status the provisioned product is in and how it got there; the
    // last row is the control, the one stable status the same request is served from.
    let cases = [
        StateCase {
            case: "an execution of an action still in flight",
            reach: Reach::AnExecutionStillInFlight,
            status: UNDER_CHANGE,
            allows_actions: false,
        },
        StateCase {
            case: "a last operation that did not happen",
            reach: Reach::ALastOperationThatDidNotHappen,
            status: ERROR,
            allows_actions: false,
        },
        StateCase {
            case: "a plan nothing has provisioned",
            reach: Reach::APlanNothingHasProvisioned,
            status: PLAN_IN_PROGRESS,
            allows_actions: false,
        },
        StateCase {
            case: "a launch that settled",
            reach: Reach::ALaunchThatSettled,
            status: AVAILABLE,
            allows_actions: true,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let seeded = seed(index, case).await;
        let router = &seeded.router;
        let before = history_ids(router, case.case, &seeded.provisioned_product_id).await;

        let (status, answered) = execute(
            router,
            &seeded.provisioned_product_id,
            &seeded.service_action_id,
            &format!("state-guard-{index}-under-test"),
        )
        .await;

        if case.allows_actions {
            assert_eq!(
                status, 200,
                "case {:?}: a status that allows actions must serve the execution, got {status} \
                 with {answered}",
                case.case
            );
            let record = answered["RecordDetail"].clone();
            let record_id = record["RecordId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {:?}: no RecordId in {answered}", case.case))
                .to_string();
            assert!(
                is_catalog_id("rec", &record_id),
                "case {:?}: the minted record id must have this service's own form, got \
                 {record_id:?}",
                case.case
            );
            assert_eq!(
                record["RecordType"].as_str(),
                Some(EXECUTE_PROVISIONED_PRODUCT_ACTION),
                "case {:?}: expected the record type of an execution, got {answered}",
                case.case
            );
            let after = history_ids(router, case.case, &seeded.provisioned_product_id).await;
            assert!(
                after.contains(&record_id) && after.len() == before.len() + 1,
                "case {:?}: the served execution must add exactly its own record to the \
                 history, got {after:?} after {before:?}",
                case.case
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {:?}: expected HTTP 400, got {status} with {answered}",
            case.case
        );
        assert_eq!(
            error_code(&answered),
            "ValidationException",
            "case {:?}: expected the recorded refusal code, got {answered}",
            case.case
        );
        assert_eq!(
            message(&answered),
            refusal_sentence(&seeded.service_action_id),
            "case {:?}: expected the refusal to name the action asked for, got {answered}",
            case.case
        );

        // The refusal wrote nothing: the provisioned product is in the same status it was in
        // and its history holds exactly the records it held before.
        let reported = reported_status(router, case.case, &seeded.provisioned_product_id).await;
        assert_eq!(
            reported, case.status,
            "case {:?}: the refused request must leave the status alone, got {reported:?}",
            case.case
        );
        let after = history_ids(router, case.case, &seeded.provisioned_product_id).await;
        assert_eq!(
            after, before,
            "case {:?}: the refused request must record nothing, got {after:?} after {before:?}",
            case.case
        );
    }
}
