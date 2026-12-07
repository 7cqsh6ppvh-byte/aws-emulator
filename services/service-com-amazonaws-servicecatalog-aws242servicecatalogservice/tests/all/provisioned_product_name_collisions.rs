// SPDX-License-Identifier: CC0-1.0

//! `ProvisionProduct` over a `ProvisionedProductName` this account already holds, driven as
//! awsJson1_1 requests through a `MultiServiceRouter` carrying Service Catalog beside the
//! services a launch really stands its resources up in.
//!
//! The rule under test: `ProvisionedProductName` "must be unique for the Amazon Web Services
//! account", and WHICH of the two things holds a taken name is what the refusal reports —
//! a name nothing has been provisioned under yet, held only by the stack a pending plan's
//! change would stand up (`ProvisionedProductStatus` `PLAN_IN_PROGRESS`: "the plan
//! operations were performed to provision a new product, but resources have not yet been
//! created"), is refused as the stack-name collision it is, with
//! `InvalidParametersException` and the sentence "A stack named <name> already exists.";
//! a name a provisioned product really holds is refused as a duplicate resource, with
//! `DuplicateResourceException`. The reservation is released when the plan is deleted, and
//! the identical provisioning then succeeds.
//!
//! The rows differ along what the rule generalises over: what holds the name (a plan's
//! reservation, a provisioning of the account's own, a plan the account executed), whether
//! the plan's change set has settled yet, and the shape of the name itself — the characters
//! the modelled `ProvisionedProductName` pattern admits and its 128-character bound.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_portfolio, create_product_with_info, create_template_bucket,
    emulator_with_template_services, error_code, first_provisioning_artifact_id, is_catalog_id,
    message, seed_launch_path, stage_template, staged_template_url,
};

/// The only `ProvisionedProductPlanType` the model declares
/// (`smithy_query query="shape" shape="ProvisionedProductPlanType"`).
const PLAN_TYPE: &str = "CLOUDFORMATION";

/// `ProvisionedProductPlanStatus`'s terminal value for a plan that was created
/// (`smithy_query query="shape" shape="ProvisionedProductPlanStatus"`:
/// CREATE_IN_PROGRESS, CREATE_SUCCESS, CREATE_FAILED, EXECUTE_IN_PROGRESS, EXECUTE_SUCCESS,
/// EXECUTE_FAILED).
const CREATE_SUCCESS: &str = "CREATE_SUCCESS";

/// `ProvisionedProductStatus`'s stable value, and the one a plan's own reservation reports
/// (`smithy_query query="shape" shape="ProvisionedProductStatus"`: AVAILABLE, UNDER_CHANGE,
/// TAINTED, ERROR, PLAN_IN_PROGRESS).
const AVAILABLE: &str = "AVAILABLE";

/// The status of a provisioned product a plan only reserved the name of.
const PLAN_IN_PROGRESS: &str = "PLAN_IN_PROGRESS";

/// The two error codes `ProvisionProduct` refuses a taken name with
/// (`smithy_query query="operation" operation="ProvisionProduct"` models
/// DuplicateResourceException, InvalidParametersException and ResourceNotFoundException,
/// all at HTTP 400).
const INVALID_PARAMETERS: &str = "InvalidParametersException";
const DUPLICATE_RESOURCE: &str = "DuplicateResourceException";

/// The type prefix of a provisioned product id, as `ProvisionProduct` answers it.
const PROVISIONED_PRODUCT_PREFIX: &str = "pp";

/// How long a poll keeps looking for a condition the emulator's clock owes before it gives
/// up. Far longer than any span this emulator settles on, so a loaded or slow host cannot
/// fail a case a fast one passes: the loop waits for the CONDITION, never for a fixed time.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A staged product template declaring ONE bucket, named by a parameter so each row's
/// launch stands its own resource up.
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

/// The launch one row provisions through.
struct Launch {
    product_id: String,
    artifact_id: String,
    path_id: String,
}

/// Stage the template, create one product whose only version names it, put that product in
/// one portfolio and answer the launch that makes.
async fn seed_launch(router: &MultiServiceRouter, slug: &str) -> Launch {
    let key = format!("{slug}/template.json");
    stage_template(router, &key, &one_bucket_template()).await;
    let product_id = create_product_with_info(
        router,
        &format!("{slug}-product"),
        "CLOUD_FORMATION_TEMPLATE",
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

/// Ask for one provisioning of `launch` under `name`, and answer what the service said.
async fn provision(
    router: &MultiServiceRouter,
    launch: &Launch,
    name: &str,
    bucket: &str,
    token: &str,
) -> (u16, Value) {
    call(
        router,
        "ProvisionProduct",
        &json!({
            "ProductId": launch.product_id,
            "ProvisioningArtifactId": launch.artifact_id,
            "PathId": launch.path_id,
            "ProvisionedProductName": name,
            "ProvisioningParameters": [{"Key": "BucketName", "Value": bucket}],
            "ProvisionToken": token,
        }),
    )
    .await
}

/// Create one plan for `launch` reserving `name`, and answer
/// `(plan id, ProvisionProductId)`.
async fn create_plan(
    router: &MultiServiceRouter,
    case: &str,
    launch: &Launch,
    slug: &str,
    name: &str,
) -> (String, String) {
    let (status, created) = call(
        router,
        "CreateProvisionedProductPlan",
        &json!({
            "PlanName": format!("{slug}-plan"),
            "PlanType": PLAN_TYPE,
            "ProductId": launch.product_id,
            "ProvisioningArtifactId": launch.artifact_id,
            "PathId": launch.path_id,
            "ProvisionedProductName": name,
            "ProvisioningParameters": [
                {"Key": "BucketName", "Value": format!("{slug}-planned"), "UsePreviousValue": false}
            ],
            "IdempotencyToken": format!("{slug}-plan-token"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the plan to be created, got {status} with {created}"
    );
    let plan_id = created["PlanId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no PlanId in {created}"))
        .to_string();
    let reserved = created["ProvisionProductId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no ProvisionProductId in {created}"))
        .to_string();
    (plan_id, reserved)
}

/// Look at the plan until it reports `wanted`, or the generous deadline passes: a plan's
/// status settles on the emulator's clock, so the loop waits for the CONDITION.
async fn plan_settles_to(router: &MultiServiceRouter, case: &str, plan_id: &str, wanted: &str) {
    let started = std::time::Instant::now();
    loop {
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

/// Look at the provisioned product `name` until it reports `wanted`, or the generous
/// deadline passes, and answer the id it resolves to.
async fn provisioned_product_settles_to(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: &str,
) -> String {
    let started = std::time::Instant::now();
    loop {
        let (status, body) =
            call(router, "DescribeProvisionedProduct", &json!({"Name": name})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected provisioned product {name} to be described, got {status} \
             with {body}"
        );
        let detail = &body["ProvisionedProductDetail"];
        let reported = detail["Status"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no provisioned product Status in {body}"))
            .to_string();
        if reported == wanted {
            return detail["Id"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no provisioned product Id in {body}"))
                .to_string();
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected provisioned product {name} to reach {wanted}, last reported \
             {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What holds the name one row asks to provision under.
#[derive(Clone, Copy)]
enum Holder {
    /// A plan only RESERVED the name: nothing has been provisioned under it, and the plan's
    /// change set is still being computed.
    PlanBeingComputed,
    /// A plan reserved the name and its change set has settled.
    SettledPlan,
    /// A provisioning of this account's own holds the name.
    Provisioned,
    /// A plan the account EXECUTED holds the name: the execution provisioned the product,
    /// so an operation has been performed on it.
    ExecutedPlan,
}

/// One row of the collision table.
struct Case {
    case: &'static str,
    holder: Holder,
    /// The `ProvisionedProductName` the row asks for. The modelled member is
    /// `ProvisionedProductName` (len 1..128, pattern `^[a-zA-Z0-9][a-zA-Z0-9._-]*$`), so the
    /// rows span the characters it admits and its upper length bound.
    name: String,
}

/// A name of exactly `len` characters the modelled pattern admits.
fn name_of_length(len: usize) -> String {
    "n".repeat(len)
}

/// A taken `ProvisionedProductName` is refused for WHAT holds it: a plan's bare
/// reservation is the stack-name collision, a provisioned product is the duplicate
/// resource.
#[tokio::test]
async fn provisioning_a_taken_name_is_refused_for_what_holds_it() {
    let cases = [
        Case {
            case: "a plan whose change set is still being computed reserved the name",
            holder: Holder::PlanBeingComputed,
            name: "reserved-plain".to_string(),
        },
        Case {
            case: "a settled plan reserved a name of every admitted character class",
            holder: Holder::SettledPlan,
            name: "Res3rved.name_with-parts".to_string(),
        },
        Case {
            case: "a settled plan reserved a name at the modelled 128-character bound",
            holder: Holder::SettledPlan,
            name: name_of_length(128),
        },
        Case {
            case: "a provisioning of this account's own holds the name",
            holder: Holder::Provisioned,
            name: "provisioned.held-name".to_string(),
        },
        Case {
            case: "a plan this account executed holds the name",
            holder: Holder::ExecutedPlan,
            name: name_of_length(1),
        },
    ];

    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    for (row, case) in cases.iter().enumerate() {
        let slug = format!("collide-{row}");
        let launch = seed_launch(&router, &slug).await;
        let name = case.name.as_str();

        // What holds the name, set up through the operation that really takes it.
        match case.holder {
            Holder::Provisioned => {
                let (status, provisioned) = provision(
                    &router,
                    &launch,
                    name,
                    &format!("{slug}-first"),
                    &format!("{slug}-first-token"),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: expected the first provisioning to be accepted, got {status} \
                     with {provisioned}",
                    case.case
                );
                provisioned_product_settles_to(&router, case.case, name, AVAILABLE).await;
            }
            Holder::PlanBeingComputed => {
                create_plan(&router, case.case, &launch, &slug, name).await;
            }
            Holder::SettledPlan => {
                let (plan_id, _) = create_plan(&router, case.case, &launch, &slug, name).await;
                plan_settles_to(&router, case.case, &plan_id, CREATE_SUCCESS).await;
            }
            Holder::ExecutedPlan => {
                let (plan_id, _) = create_plan(&router, case.case, &launch, &slug, name).await;
                plan_settles_to(&router, case.case, &plan_id, CREATE_SUCCESS).await;
                let (status, executed) = call(
                    &router,
                    "ExecuteProvisionedProductPlan",
                    &json!({"PlanId": plan_id, "IdempotencyToken": format!("{slug}-exec")}),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: expected the plan to be executed, got {status} with {executed}",
                    case.case
                );
                provisioned_product_settles_to(&router, case.case, name, AVAILABLE).await;
            }
        }

        // A name only RESERVED by a plan is held by the stack that plan's change would
        // stand up; a name a provisioned product holds is a duplicate of that resource.
        let reserved_only = matches!(
            case.holder,
            Holder::PlanBeingComputed | Holder::SettledPlan
        );
        let (expected_code, expected_status) = if reserved_only {
            (INVALID_PARAMETERS, PLAN_IN_PROGRESS)
        } else {
            (DUPLICATE_RESOURCE, AVAILABLE)
        };

        // The name resolves to what holds it, in the status that says what that is.
        let (status, described) =
            call(&router, "DescribeProvisionedProduct", &json!({"Name": name})).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the name to resolve to what holds it, got {status} with \
             {described}",
            case.case
        );
        assert_eq!(
            described["ProvisionedProductDetail"]["Status"]
                .as_str()
                .unwrap_or_default(),
            expected_status,
            "case {:?}: expected the holder to report {expected_status}, got {described}",
            case.case
        );

        let (status, refused) = provision(
            &router,
            &launch,
            name,
            &format!("{slug}-second"),
            &format!("{slug}-second-token"),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {:?}: expected the second provisioning to be refused, got {status} with \
             {refused}",
            case.case
        );
        assert_eq!(
            error_code(&refused),
            expected_code,
            "case {:?}: expected the refusal to answer {expected_code}, got {refused}",
            case.case
        );
        let said = message(&refused);
        if reserved_only {
            assert_eq!(
                said,
                format!("A stack named {name} already exists."),
                "case {:?}: expected the stack-name collision sentence naming the requested \
                 name, got {said:?}",
                case.case
            );
        } else {
            assert_ne!(
                said,
                format!("A stack named {name} already exists."),
                "case {:?}: expected a duplicate resource rather than a stack-name collision, \
                 got {said:?}",
                case.case
            );
            assert!(
                said.contains(name),
                "case {:?}: expected the refusal to name the duplicate, got {said:?}",
                case.case
            );
        }
    }
}

/// The name a plan reserved is released when the plan is deleted: the identical
/// provisioning is refused while the plan stands and accepted once it is gone, and the
/// provisioned product it then mints is what the name resolves to.
#[tokio::test]
async fn deleting_a_plan_releases_the_name_it_reserved() {
    let case = "a name reserved by a plan, then released";
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    let launch = seed_launch(&router, "release").await;
    let name = "release-pp";

    let (plan_id, reserved) = create_plan(&router, case, &launch, "release", name).await;
    plan_settles_to(&router, case, &plan_id, CREATE_SUCCESS).await;

    // While the plan stands, the name resolves to the plan's own `ProvisionProductId`...
    let (status, described) =
        call(&router, "DescribeProvisionedProduct", &json!({"Name": name})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the reserved name to resolve, got {status} with {described}"
    );
    assert_eq!(
        described["ProvisionedProductDetail"]["Id"]
            .as_str()
            .unwrap_or_default(),
        reserved,
        "case {case:?}: expected the name to resolve to the plan's ProvisionProductId, got \
         {described}"
    );

    // ...and the provisioning of it is refused as the stack-name collision.
    let (status, refused) =
        provision(&router, &launch, name, "release-second", "release-token").await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the provisioning to be refused while the plan stands, got \
         {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        INVALID_PARAMETERS,
        "case {case:?}: expected the parameter error, got {refused}"
    );
    assert_eq!(
        message(&refused),
        format!("A stack named {name} already exists."),
        "case {case:?}: expected the stack-name collision sentence, got {refused}"
    );

    let (status, deleted) = call(
        &router,
        "DeleteProvisionedProductPlan",
        &json!({"PlanId": plan_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the plan to be deleted, got {status} with {deleted}"
    );

    // The identical request now provisions the product: the reservation is gone.
    let (status, provisioned) =
        provision(&router, &launch, name, "release-second", "release-token").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the identical provisioning to be accepted once the plan was \
         deleted, got {status} with {provisioned}"
    );
    let minted = provisioned["RecordDetail"]["ProvisionedProductId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no ProvisionedProductId in {provisioned}"))
        .to_string();
    assert!(
        is_catalog_id(PROVISIONED_PRODUCT_PREFIX, &minted),
        "case {case:?}: expected a minted provisioned product id, got {minted:?}"
    );
    assert_ne!(
        minted, reserved,
        "case {case:?}: expected a provisioned product of its own rather than the deleted \
         plan's reservation, got {minted}"
    );

    // Read back through the describe: the name resolves to what the provisioning minted.
    let settled = provisioned_product_settles_to(&router, case, name, AVAILABLE).await;
    assert_eq!(
        settled, minted,
        "case {case:?}: expected the name to resolve to the provisioned product the launch \
         minted, got {settled}"
    );
}

/// A name nothing holds is provisioned, whatever shape it has: the collision check refuses
/// only a name something really holds.
#[tokio::test]
async fn a_free_name_is_provisioned() {
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    let launch = seed_launch(&router, "free").await;

    // The rows span the modelled `ProvisionedProductName` (len 1..128, pattern
    // `^[a-zA-Z0-9][a-zA-Z0-9._-]*$`): its lower bound, a name of every admitted character
    // class, and its upper bound.
    let names = [
        ("the shortest admitted name", name_of_length(1)),
        (
            "a name of every admitted character class",
            "Free3.name_with-parts".to_string(),
        ),
        ("a name at the 128-character bound", name_of_length(128)),
    ];
    for (row, (case, name)) in names.iter().enumerate() {
        let (status, provisioned) = provision(
            &router,
            &launch,
            name,
            &format!("free-bucket-{row}"),
            &format!("free-token-{row}"),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the free name to be provisioned, got {status} with \
             {provisioned}"
        );
        let minted = provisioned["RecordDetail"]["ProvisionedProductId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no ProvisionedProductId in {provisioned}"))
            .to_string();
        assert!(
            is_catalog_id(PROVISIONED_PRODUCT_PREFIX, &minted),
            "case {case:?}: expected a minted provisioned product id, got {minted:?}"
        );
    }
}
