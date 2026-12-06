// SPDX-License-Identifier: CC0-1.0

//! `ExecuteProvisionedProductServiceAction` and the association it reads
//! (`AssociateServiceActionWithProvisioningArtifact`) over the wire, driven as awsJson1_1
//! requests through the same `MultiServiceRouter` the production emulator mounts.
//!
//! The rules under test:
//!
//! * a self-service action is offered on a provisioned product through the product VERSION
//!   it was provisioned from, so an action associated with none of that provisioned
//!   product's versions cannot be executed on it and the refusal names the pair;
//! * an execution of an ASSOCIATED action persists the record of one request operation on
//!   the provisioned product — readable through `DescribeRecord`, in flight until the clock
//!   owes its completion — and that record is NOT part of the provisioned product's
//!   provisioning history;
//! * the automation such an action names is Systems Manager's to run, so what the record
//!   settles on is what Systems Manager answered: an execution it started completes, and
//!   one it refused carries that refusal.
//!
//! Every assertion is about STORED state: a response is checked against what an earlier
//! create, associate, provision or execute persisted, or against a value derived from it,
//! and the automation is read back from the service that owns it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_portfolio, create_product, create_product_with_info, create_template_bucket,
    emulator, emulator_with_automation_and_launch_services, emulator_with_automation_services,
    error_code, first_provisioning_artifact_id, is_catalog_id, message, seed_launch_path,
    ssm, stage_template, staged_template_url,
};

/// How long a poll keeps looking for a condition the emulator's clock owes before it gives
/// up. Far longer than any span this emulator settles on, so a loaded or slow host cannot
/// fail a case a fast one passes: every loop below waits for the CONDITION, never for a
/// fixed time.
const POLL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(90);

/// How long a poll waits between two looks.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// `ProvisionedProductStatus`'s stable value, "ready to perform any operation"
/// (`smithy_query query="shape" shape="ProvisionedProductStatus"`: AVAILABLE,
/// UNDER_CHANGE, TAINTED, ERROR, PLAN_IN_PROGRESS).
const AVAILABLE: &str = "AVAILABLE";

/// `ProvisionedProductStatus`'s value for a provisioned product whose last operation did
/// not happen.
const ERROR: &str = "ERROR";

/// `RecordStatus`'s terminal value for an operation that completed
/// (`smithy_query query="shape" shape="RecordStatus"`: CREATED, IN_PROGRESS,
/// IN_PROGRESS_IN_ERROR, SUCCEEDED, FAILED).
const SUCCEEDED: &str = "SUCCEEDED";

/// `RecordStatus`'s non-terminal first value: "the request was created but the operation
/// has not started".
const CREATED: &str = "CREATED";

/// `RecordStatus`'s other terminal value, for an operation that did not happen.
const FAILED: &str = "FAILED";

/// The `RecordType` the record of an EXECUTION of a self-service action carries.
///
/// The three values `RecordDetail$RecordType` documents (`smithy_query query="doc"
/// shape="RecordDetail" member="RecordType"`: PROVISION_PRODUCT,
/// UPDATE_PROVISIONED_PRODUCT, TERMINATE_PROVISIONED_PRODUCT) do not include it: it is
/// recorded behaviour, and it is why `LastProvisioningRecordId` is a different member from
/// `LastRecordId`.
const EXECUTE_PROVISIONED_PRODUCT_ACTION: &str = "EXECUTE_PROVISIONED_PRODUCT_ACTION";

/// One seeded, launched provisioned product: the product and version it was provisioned
/// from, its own id, and the record of that provisioning.
struct Launched {
    product_id: String,
    provisioning_artifact_id: String,
    provisioned_product_id: String,
    provisioning_record_id: String,
}

/// Provision one product through its own portfolio and wait for the launch to settle, so a
/// case acts on a provisioned product in a state an action can be executed on.
///
/// `template_info` is the `Info` of the product's one version: a case that needs the
/// RESOURCES behind the provisioned product names a template it staged, and one that does
/// not takes the harness's own default.
async fn launch(
    router: &MultiServiceRouter,
    name: &str,
    template_info: Option<Value>,
) -> Launched {
    let portfolio_id = create_portfolio(router, &format!("{name}-portfolio"), "acme", &[], name).await;
    let product_id = match template_info {
        Some(info) => {
            create_product_with_info(
                router,
                &format!("{name}-product"),
                "CLOUD_FORMATION_TEMPLATE",
                &info,
                name,
            )
            .await
        }
        None => create_product(router, &format!("{name}-product"), name).await,
    };
    seed_launch_path(router, &product_id, &portfolio_id).await;
    let provisioning_artifact_id = first_provisioning_artifact_id(router, &product_id).await;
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
    let provisioning_record_id = provisioned["RecordDetail"]["RecordId"]
        .as_str()
        .unwrap_or_else(|| panic!("provisioning {name}: no RecordId in {provisioned}"))
        .to_string();
    let provisioned_product_id = provisioned["RecordDetail"]["ProvisionedProductId"]
        .as_str()
        .unwrap_or_else(|| panic!("provisioning {name}: no ProvisionedProductId in {provisioned}"))
        .to_string();
    provisioned_product_settles_to(router, name, &provisioned_product_id, AVAILABLE).await;
    Launched {
        product_id,
        provisioning_artifact_id,
        provisioned_product_id,
        provisioning_record_id,
    }
}

/// Look at the provisioned product until it reports `wanted`, or the deadline passes, and
/// answer the detail reported then.
async fn provisioned_product_settles_to(
    router: &MultiServiceRouter,
    case: &str,
    provisioned_product_id: &str,
    wanted: &str,
) -> Value {
    let started = std::time::Instant::now();
    loop {
        let detail = provisioned_product(router, case, provisioned_product_id).await;
        if detail["Status"].as_str() == Some(wanted) {
            return detail;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected the provisioned product to reach {wanted}, last reported \
             {detail:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The stored `ProvisionedProductDetail` of one provisioned product.
async fn provisioned_product(
    router: &MultiServiceRouter,
    case: &str,
    provisioned_product_id: &str,
) -> Value {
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
    described["ProvisionedProductDetail"].clone()
}

/// Look at one record until it reports `wanted`, or the deadline passes, and answer the
/// whole `DescribeRecord` body reported then — the record's detail and the outputs it
/// reports.
async fn record_settles_to(
    router: &MultiServiceRouter,
    case: &str,
    record_id: &str,
    wanted: &str,
) -> Value {
    let started = std::time::Instant::now();
    loop {
        let (status, described) = call(router, "DescribeRecord", &json!({"Id": record_id})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeRecord({record_id}): expected 200, got {status} with \
             {described}"
        );
        let detail = described["RecordDetail"].clone();
        if detail["Status"].as_str() == Some(wanted) {
            return described;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected record {record_id} to reach {wanted}, last reported {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The record outputs one `DescribeRecord` body reports, as a key -> value map.
fn record_outputs(case: &str, described: &Value) -> std::collections::BTreeMap<String, String> {
    described["RecordOutputs"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no RecordOutputs list in {described}"))
        .iter()
        .map(|output| {
            let key = output["OutputKey"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: an output has no key: {output}"));
            let value = output["OutputValue"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: output {key} has no value: {output}"));
            (key.to_string(), value.to_string())
        })
        .collect()
}

/// Create one `SSM_AUTOMATION` self-service action naming the runbook `document` and answer
/// the id the service minted.
///
/// The definition keys are the model's own (`smithy_query query="shape"
/// shape="ServiceActionDefinitionKey"`: Name, Version, AssumeRole, Parameters), and
/// `DefinitionType` is the one value `ServiceActionDefinitionType` admits. `parameters` is
/// the definition's `Parameters` document — "the list of parameters in JSON format" — for an
/// action that declares any.
async fn create_service_action_declaring(
    router: &MultiServiceRouter,
    name: &str,
    document: &str,
    parameters: Option<&str>,
    token: &str,
) -> String {
    let mut definition = json!({"Name": document, "Version": "1"});
    if let Some(parameters) = parameters {
        definition["Parameters"] = json!(parameters);
    }
    let (status, created) = call(
        router,
        "CreateServiceAction",
        &json!({
            "Name": name,
            "DefinitionType": "SSM_AUTOMATION",
            "Definition": definition,
            "IdempotencyToken": token,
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

/// Create one `SSM_AUTOMATION` self-service action that declares no parameters.
async fn create_service_action(
    router: &MultiServiceRouter,
    name: &str,
    document: &str,
    token: &str,
) -> String {
    create_service_action_declaring(router, name, document, None, token).await
}

/// Associate one self-service action with one product version, asserting it succeeded.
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

/// Create one Automation runbook in Systems Manager, as an administrator stages the
/// document a self-service action names before creating the action from it.
///
/// `required` names a parameter the runbook declares WITHOUT a default, which Systems
/// Manager then refuses a start that does not supply.
async fn create_runbook_requiring(
    router: &MultiServiceRouter,
    name: &str,
    required: Option<&str>,
) {
    let mut content = json!({
        "schemaVersion": "0.3",
        "description": "Waits out no time at all.",
        "mainSteps": [
            {"name": "wait", "action": "aws:sleep", "inputs": {"Duration": "PT0S"}},
        ],
    });
    if let Some(required) = required {
        content["parameters"] = json!({
            required: {"type": "StringList", "description": "(Required) What to act on."},
        });
    }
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

/// Create one Automation runbook that declares no parameters.
async fn create_runbook(router: &MultiServiceRouter, name: &str) {
    create_runbook_requiring(router, name, None).await;
}

/// The automation executions Systems Manager holds for `document`, read through its own
/// report of them.
async fn automation_executions(router: &MultiServiceRouter, case: &str, document: &str) -> usize {
    automation_execution_ids(router, case, document).await.len()
}

/// The ids of the automation executions Systems Manager holds for `document`.
async fn automation_execution_ids(
    router: &MultiServiceRouter,
    case: &str,
    document: &str,
) -> Vec<String> {
    let (status, described) = ssm(router, "DescribeAutomationExecutions", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutomationExecutions: expected 200, got {status} with {described}"
    );
    described["AutomationExecutionMetadataList"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no execution list in {described}"))
        .iter()
        .filter(|execution| execution["DocumentName"].as_str() == Some(document))
        .map(|execution| {
            execution["AutomationExecutionId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: an execution has no id: {execution}"))
                .to_string()
        })
        .collect()
}

/// One row of the not-associated table: which OTHER association the version or the action
/// carries while the action under test is associated with nothing the provisioned product
/// was provisioned from.
struct NotAssociatedCase {
    case: &'static str,
    /// The action under test is associated with ANOTHER product's version.
    associated_elsewhere: bool,
    /// A DIFFERENT action is associated with the provisioned product's own version.
    another_action_associated: bool,
}

/// A self-service action associated with none of the provisioned product's versions cannot
/// be executed on it, the refusal names the action and the provisioned product, and nothing
/// is recorded for it.
#[tokio::test]
async fn an_unassociated_service_action_cannot_be_executed_on_a_provisioned_product() {
    // Rows differ along WHY the association is missing: nothing is associated at all, the
    // action is associated with another product's version, and the version carries a
    // different action than the one asked for.
    let cases = [
        NotAssociatedCase {
            case: "nothing associated at all",
            associated_elsewhere: false,
            another_action_associated: false,
        },
        NotAssociatedCase {
            case: "the action associated with another product's version",
            associated_elsewhere: true,
            another_action_associated: false,
        },
        NotAssociatedCase {
            case: "another action associated with this version",
            associated_elsewhere: false,
            another_action_associated: true,
        },
    ];

    for case in cases {
        let router = emulator();
        let launched = launch(&router, "unassociated", None).await;
        let action_id = create_service_action(
            &router,
            "restart",
            "AWS-RestartEC2Instance",
            "action-under-test",
        )
        .await;
        if case.associated_elsewhere {
            let other_product_id = create_product(&router, "other-product", "other").await;
            let other_artifact_id =
                first_provisioning_artifact_id(&router, &other_product_id).await;
            associate(&router, &other_product_id, &other_artifact_id, &action_id).await;
        }
        if case.another_action_associated {
            let other_action_id =
                create_service_action(&router, "stop", "AWS-StopEC2Instance", "other-action").await;
            associate(
                &router,
                &launched.product_id,
                &launched.provisioning_artifact_id,
                &other_action_id,
            )
            .await;
        }

        let (status, refused) = execute(
            &router,
            &launched.provisioned_product_id,
            &action_id,
            "execute-unassociated",
        )
        .await;
        assert_eq!(
            status, 400,
            "case {}: expected HTTP 400, got {status} with {refused}",
            case.case
        );
        assert_eq!(
            error_code(&refused),
            "ResourceNotFoundException",
            "case {}: expected the modelled not-found, got {refused}",
            case.case
        );
        assert_eq!(
            message(&refused),
            format!(
                "ServiceAction: {action_id} is not associated with ProvisionedProduct {}",
                launched.provisioned_product_id
            ),
            "case {}: unexpected refusal wording, got {refused}",
            case.case
        );

        // The refusal persisted nothing: the provisioned product's history still ends with
        // the record of its provisioning, and it is still ready for any operation.
        let detail = provisioned_product(&router, case.case, &launched.provisioned_product_id).await;
        assert_eq!(
            detail["LastRecordId"].as_str(),
            Some(launched.provisioning_record_id.as_str()),
            "case {}: the refusal must record nothing, got {detail}",
            case.case
        );
        assert_eq!(
            detail["Status"].as_str(),
            Some(AVAILABLE),
            "case {}: the refusal must not change the provisioned product, got {detail}",
            case.case
        );
    }
}

/// One row of the unresolved-identifier table: how the request addresses the two resources,
/// and the sentence that identifier is refused with.
struct NotFoundCase {
    case: &'static str,
    /// The provisioned product the request names: `None` for the one the case provisioned.
    provisioned_product_id: Option<&'static str>,
    /// The self-service action the request names: `None` for the one the case created and
    /// associated.
    service_action_id: Option<&'static str>,
}

/// An identifier that resolves to no stored resource is refused in that resource's own
/// words, whichever of the two the request got wrong.
#[tokio::test]
async fn an_execution_naming_a_resource_nothing_stores_is_refused_for_that_resource() {
    let cases = [
        NotFoundCase {
            case: "a provisioned-product id nothing stored carries",
            provisioned_product_id: Some("pp-nothingstores"),
            service_action_id: None,
        },
        NotFoundCase {
            case: "a self-service action id nothing stored carries",
            provisioned_product_id: None,
            service_action_id: Some("act-nothingstores"),
        },
    ];

    let router = emulator();
    let launched = launch(&router, "resolution", None).await;
    let action_id =
        create_service_action(&router, "restart", "AWS-RestartEC2Instance", "action").await;
    associate(
        &router,
        &launched.product_id,
        &launched.provisioning_artifact_id,
        &action_id,
    )
    .await;

    for (index, case) in cases.iter().enumerate() {
        let provisioned_product_id = case
            .provisioned_product_id
            .unwrap_or(&launched.provisioned_product_id);
        let service_action_id = case.service_action_id.unwrap_or(&action_id);
        let expected = match case.provisioned_product_id {
            Some(unknown) => format!("Provisioned product not found: {unknown}"),
            None => format!("Service action {service_action_id} not found"),
        };
        let (status, refused) = execute(
            &router,
            provisioned_product_id,
            service_action_id,
            &format!("resolution-{index}"),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {}: expected HTTP 400, got {status} with {refused}",
            case.case
        );
        assert_eq!(
            error_code(&refused),
            "ResourceNotFoundException",
            "case {}: expected the modelled not-found, got {refused}",
            case.case
        );
        assert_eq!(
            message(&refused),
            expected,
            "case {}: unexpected refusal wording, got {refused}",
            case.case
        );
    }
}

/// Executing an associated action records one request operation on the provisioned product,
/// runs the automation the action names in Systems Manager, and answers the same record on
/// a repeat of the request.
#[tokio::test]
async fn executing_an_associated_service_action_records_it_and_runs_the_automation() {
    let document = "ServiceCatalog-RestartNode";
    let router = emulator_with_automation_services();
    create_runbook(&router, document).await;
    let launched = launch(&router, "execution", None).await;
    let action_id = create_service_action(&router, "restart", document, "action").await;
    associate(
        &router,
        &launched.product_id,
        &launched.provisioning_artifact_id,
        &action_id,
    )
    .await;
    assert_eq!(
        automation_executions(&router, "before the execution", document).await,
        0,
        "nothing must have run the automation before the action was executed"
    );

    let (status, executed) = execute(
        &router,
        &launched.provisioned_product_id,
        &action_id,
        "execute-once",
    )
    .await;
    assert_eq!(
        status, 200,
        "executing the associated action: expected 200, got {status} with {executed}"
    );
    let answered = executed["RecordDetail"].clone();
    let record_id = answered["RecordId"]
        .as_str()
        .unwrap_or_else(|| panic!("no RecordId in {answered}"))
        .to_string();
    assert!(
        is_catalog_id("rec", &record_id),
        "the minted record id must have this service's own form, got {record_id:?}"
    );
    assert_eq!(
        (
            answered["Status"].as_str(),
            answered["RecordType"].as_str(),
            answered["ProvisionedProductId"].as_str(),
            answered["ProductId"].as_str(),
            answered["ProvisioningArtifactId"].as_str(),
        ),
        (
            Some(CREATED),
            Some(EXECUTE_PROVISIONED_PRODUCT_ACTION),
            Some(launched.provisioned_product_id.as_str()),
            Some(launched.product_id.as_str()),
            Some(launched.provisioning_artifact_id.as_str()),
        ),
        "the answered record must report the stored provisioned product, got {answered}"
    );

    // The automation the action names is Systems Manager's to run, and it ran exactly one.
    assert_eq!(
        automation_executions(&router, "after the execution", document).await,
        1,
        "executing the action must start the automation it names in Systems Manager"
    );

    // A repeat of the request is the SAME execution: it answers that record and starts no
    // second automation.
    let (status, replayed) = execute(
        &router,
        &launched.provisioned_product_id,
        &action_id,
        "execute-once",
    )
    .await;
    assert_eq!(
        status, 200,
        "repeating the execute request: expected 200, got {status} with {replayed}"
    );
    assert_eq!(
        replayed["RecordDetail"]["RecordId"].as_str(),
        Some(record_id.as_str()),
        "a repeat of the execute request must answer the record of the execution it started, \
         got {replayed}"
    );
    assert_eq!(
        automation_executions(&router, "after the repeat", document).await,
        1,
        "a repeat of the execute request must not run the automation a second time"
    );

    // The record is readable through `DescribeRecord` and completes when the clock owes it.
    let settled = record_settles_to(&router, "the execution", &record_id, SUCCEEDED).await;
    assert_eq!(
        settled["RecordDetail"]["RecordErrors"]
            .as_array()
            .map(Vec::len),
        Some(0),
        "a completed execution reports no errors, got {settled}"
    );

    // The record of an execution reports WHICH self-service action it ran and WHICH
    // automation that run started — the one Systems Manager itself reports for the runbook.
    let started = automation_execution_ids(&router, "the execution", document).await;
    assert_eq!(
        started.len(),
        1,
        "expected the one automation the execution started, got {started:?}"
    );
    let reported = record_outputs("the execution", &settled);
    assert_eq!(
        (
            reported.get("ProvisionedProductActionId").map(String::as_str),
            reported.get("AutomationExecutionID").map(String::as_str),
        ),
        (Some(action_id.as_str()), Some(started[0].as_str())),
        "the record must report the action it ran and the automation it started, got {settled}"
    );

    // The execution is complete when the AUTOMATION it started is: by the time the record
    // reports a terminal status, Systems Manager reports that automation as ended.
    let (status, read) = ssm(
        &router,
        "GetAutomationExecution",
        &json!({"AutomationExecutionId": started[0]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "GetAutomationExecution: expected 200, got {status} with {read}"
    );
    assert_eq!(
        read["AutomationExecution"]["AutomationExecutionStatus"].as_str(),
        Some("Success"),
        "a completed execution's automation must have ended, got {read}"
    );

    // Executing a self-service action is not one of the operations
    // `LastProvisioningRecordId` counts, so the provisioned product's PROVISIONING history
    // still ends with its launch while its last record is this execution.
    let detail =
        provisioned_product_settles_to(&router, "the execution", &launched.provisioned_product_id, AVAILABLE)
            .await;
    assert_eq!(
        (
            detail["LastRecordId"].as_str(),
            detail["LastProvisioningRecordId"].as_str(),
            detail["LastSuccessfulProvisioningRecordId"].as_str(),
        ),
        (
            Some(record_id.as_str()),
            Some(launched.provisioning_record_id.as_str()),
            Some(launched.provisioning_record_id.as_str()),
        ),
        "the execution is the last record but not the last provisioning, got {detail}"
    );
}

/// An execution of an action whose automation Systems Manager will not run settles as a
/// failure carrying what Systems Manager answered, and the provisioned product reports the
/// same sentence.
#[tokio::test]
async fn an_execution_settles_on_what_systems_manager_answered() {
    let router = emulator_with_automation_services();
    let launched = launch(&router, "refused", None).await;
    // The action names a runbook this account does not hold: no `CreateDocument` staged it.
    let action_id =
        create_service_action(&router, "restart", "ServiceCatalog-Missing", "action").await;
    associate(
        &router,
        &launched.product_id,
        &launched.provisioning_artifact_id,
        &action_id,
    )
    .await;

    let (status, executed) = execute(
        &router,
        &launched.provisioned_product_id,
        &action_id,
        "execute-refused",
    )
    .await;
    assert_eq!(
        status, 200,
        "the request is accepted before the automation is asked for: expected 200, got {status} \
         with {executed}"
    );
    let record_id = executed["RecordDetail"]["RecordId"]
        .as_str()
        .unwrap_or_else(|| panic!("no RecordId in {executed}"))
        .to_string();

    let settled = record_settles_to(&router, "a refused automation", &record_id, FAILED).await;
    let errors = settled["RecordDetail"]["RecordErrors"]
        .as_array()
        .unwrap_or_else(|| panic!("no RecordErrors list in {settled}"));
    assert_eq!(
        errors.len(),
        1,
        "a refused execution carries the one refusal it was refused with, got {settled}"
    );
    let description = errors[0]["Description"].as_str().unwrap_or_default();
    assert!(
        description.contains("AmazonSSMException"),
        "the record must carry the exception the automation's call raised, got {settled}"
    );
    let detail = provisioned_product_settles_to(
        &router,
        "a refused automation",
        &launched.provisioned_product_id,
        ERROR,
    )
    .await;
    assert_eq!(
        detail["StatusMessage"].as_str(),
        Some(description),
        "the provisioned product reports the same sentence as the record, got {detail}"
    );

    // Nothing ran, so the record names no automation: it reports the action it was asked
    // for and nothing Systems Manager never started.
    let reported = record_outputs("a refused automation", &settled);
    assert_eq!(
        (
            reported.get("ProvisionedProductActionId").map(String::as_str),
            reported.get("AutomationExecutionID"),
        ),
        (Some(action_id.as_str()), None),
        "a refused execution must report no automation, got {settled}"
    );
}

/// A provisioned product whose last operation is still in flight is in no state for an
/// action to be executed on it.
#[tokio::test]
async fn a_service_action_cannot_be_executed_while_an_operation_is_in_flight() {
    let router = emulator();
    let launched = launch(&router, "in-flight", None).await;
    let action_id =
        create_service_action(&router, "restart", "AWS-RestartEC2Instance", "action").await;
    associate(
        &router,
        &launched.product_id,
        &launched.provisioning_artifact_id,
        &action_id,
    )
    .await;

    let (status, executed) = execute(
        &router,
        &launched.provisioned_product_id,
        &action_id,
        "execute-first",
    )
    .await;
    assert_eq!(
        status, 200,
        "the first execution: expected 200, got {status} with {executed}"
    );

    // The execution it started is still in flight, so the provisioned product is under
    // change and a SECOND execution — a different request, carrying its own token — has
    // nothing settled to be performed on.
    let (status, refused) = execute(
        &router,
        &launched.provisioned_product_id,
        &action_id,
        "execute-second",
    )
    .await;
    assert_eq!(
        status, 400,
        "the second execution: expected HTTP 400, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "expected the refusal Service Catalog answers a status that allows no action with, got \
         {refused}"
    );
    assert_eq!(
        message(&refused),
        format!(
            "Can't execute action {action_id} because it's still under change or its status \
             does not allow Actions."
        ),
        "the refusal must name the action asked for, got {refused}"
    );
}

/// An action a product version still carries cannot be deleted, and associating the same
/// action with the same version twice is the duplicate the operation models.
#[tokio::test]
async fn an_action_a_version_carries_is_in_use_and_cannot_be_associated_twice() {
    let router = emulator();
    let product_id = create_product(&router, "associated-product", "product").await;
    let artifact_id = first_provisioning_artifact_id(&router, &product_id).await;
    let action_id =
        create_service_action(&router, "restart", "AWS-RestartEC2Instance", "action").await;

    let request = json!({
        "ProductId": product_id,
        "ProvisioningArtifactId": artifact_id,
        "ServiceActionId": action_id,
    });
    let (status, body) = call(
        &router,
        "AssociateServiceActionWithProvisioningArtifact",
        &request,
    )
    .await;
    assert_eq!(status, 200, "the first associate: got {status} with {body}");

    // The association IS the (version, action) pair, so asking for it again asks for one
    // that already exists.
    let (status, refused) = call(
        &router,
        "AssociateServiceActionWithProvisioningArtifact",
        &request,
    )
    .await;
    assert_eq!(
        status, 400,
        "associating the same pair again: expected HTTP 400, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "DuplicateResourceException",
        "expected the modelled duplicate, got {refused}"
    );

    // An action a version still carries is IN USE, so it cannot be deleted until nothing
    // carries it; disassociating it is what releases it.
    let (status, refused) = call(&router, "DeleteServiceAction", &json!({"Id": action_id})).await;
    assert_eq!(
        status, 400,
        "deleting an associated action: expected HTTP 400, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ResourceInUseException",
        "expected the modelled in-use refusal, got {refused}"
    );
    let (status, released) = call(
        &router,
        "DisassociateServiceActionFromProvisioningArtifact",
        &request,
    )
    .await;
    assert_eq!(
        status, 200,
        "disassociating the action: got {status} with {released}"
    );
    let (status, deleted) = call(&router, "DeleteServiceAction", &json!({"Id": action_id})).await;
    assert_eq!(
        status, 200,
        "deleting the action nothing carries any more: got {status} with {deleted}"
    );
}

/// A template standing one bucket up, so the provisioned product has a resource of its own
/// for a `TARGET` parameter to name.
fn template_for(bucket: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "A staged product template",
        "Resources": {
            "Data": {"Type": "AWS::S3::Bucket", "Properties": {"BucketName": bucket}}
        }
    })
    .to_string()
}

/// One row of the generated-parameter table: what the action declares for its one
/// parameter, what the request supplies for it, and the values the automation must run with.
struct TargetParameterCase {
    case: &'static str,
    /// The `Parameters` document the action's definition declares.
    declared: &'static str,
    /// What the execute request supplies for that parameter, if anything.
    supplied: Option<&'static str>,
}

/// A parameter the action declares and the request does not supply carries the value Service
/// Catalog generates for it — the provisioned product's own resources for one of the special
/// `TARGET` type, and the declared defaults otherwise — while a value the request does
/// supply overrides it.
#[tokio::test]
async fn a_declared_parameter_the_request_omits_carries_the_value_service_catalog_generates() {
    let document = "ServiceCatalog-TouchResources";
    let parameter = "Names";
    // Rows differ along the TYPE the action declares for the parameter (TARGET, whose value
    // Service Catalog generates from the provisioned product, and a plain value with
    // declared defaults) and along whether the request supplies a value of its own.
    let cases = [
        TargetParameterCase {
            case: "a TARGET parameter the request omits",
            declared: r#"[{"Name":"Names","Type":"TARGET"}]"#,
            supplied: None,
        },
        TargetParameterCase {
            case: "a TARGET parameter the request supplies",
            declared: r#"[{"Name":"Names","Type":"TARGET"}]"#,
            supplied: Some("supplied-by-the-caller"),
        },
        TargetParameterCase {
            case: "a declared parameter with default values",
            declared: r#"[{"Name":"Names","Type":"TEXT_VALUE","DefaultValues":["declared-default"]}]"#,
            supplied: None,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let bucket = format!("service-action-target-{index}");
        let router = emulator_with_automation_and_launch_services();
        create_template_bucket(&router).await;
        let key = format!("target-{index}.template.json");
        stage_template(&router, &key, &template_for(&bucket)).await;
        create_runbook_requiring(&router, document, Some(parameter)).await;
        let launched = launch(
            &router,
            &format!("target-{index}"),
            Some(json!({"LoadTemplateFromURL": staged_template_url(&key)})),
        )
        .await;
        let action_id = create_service_action_declaring(
            &router,
            "touch",
            document,
            Some(case.declared),
            "action",
        )
        .await;
        associate(
            &router,
            &launched.product_id,
            &launched.provisioning_artifact_id,
            &action_id,
        )
        .await;

        let mut request = json!({
            "ProvisionedProductId": launched.provisioned_product_id,
            "ServiceActionId": action_id,
            "ExecuteToken": format!("execute-target-{index}"),
        });
        if let Some(supplied) = case.supplied {
            request["Parameters"] = json!({parameter: [supplied]});
        }
        let (status, executed) = call(
            &router,
            "ExecuteProvisionedProductServiceAction",
            &request,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: expected 200, got {status} with {executed}",
            case.case
        );
        let record_id = executed["RecordDetail"]["RecordId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {}: no RecordId in {executed}", case.case))
            .to_string();

        // What the automation ran with, as Systems Manager's own read of the execution
        // reports it: the resource the launch stood up for a generated TARGET, the
        // caller's own value where the request supplied one, and the declared default
        // otherwise.
        let expected = match (case.supplied, case.declared.contains("TARGET")) {
            (Some(supplied), _) => vec![supplied.to_string()],
            (None, true) => vec![bucket.clone()],
            (None, false) => vec!["declared-default".to_string()],
        };
        let started = automation_execution_ids(&router, case.case, document).await;
        assert_eq!(
            started.len(),
            1,
            "case {}: expected the one automation the execution started, got {started:?}",
            case.case
        );
        let (status, read) = ssm(
            &router,
            "GetAutomationExecution",
            &json!({"AutomationExecutionId": started[0]}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: GetAutomationExecution: expected 200, got {status} with {read}",
            case.case
        );
        let ran_with: Vec<String> = read["AutomationExecution"]["Parameters"][parameter]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {}: expected the {parameter:?} parameter, got {read}",
                    case.case
                )
            })
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .unwrap_or_else(|| panic!("case {}: a value is not a string: {read}", case.case))
                    .to_string()
            })
            .collect();
        assert_eq!(
            ran_with, expected,
            "case {}: the automation must run with the generated value, got {read}",
            case.case
        );

        // Systems Manager accepted the start, so the execution's record completes.
        let settled = record_settles_to(&router, case.case, &record_id, SUCCEEDED).await;
        assert_eq!(
            settled["RecordDetail"]["RecordErrors"].as_array().map(Vec::len),
            Some(0),
            "case {}: a completed execution reports no errors, got {settled}",
            case.case
        );
    }
}
