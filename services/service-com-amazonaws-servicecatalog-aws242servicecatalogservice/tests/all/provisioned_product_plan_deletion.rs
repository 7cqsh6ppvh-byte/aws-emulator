// SPDX-License-Identifier: CC0-1.0

//! `DeleteProvisionedProductPlan` over the wire, driven as awsJson1_1 requests through a
//! `MultiServiceRouter` carrying Service Catalog beside the services a plan is computed
//! out of and the ones the resources it plans really live in.
//!
//! The rules under test:
//!
//! * "deletes the specified plan": the plan addressed by `PlanId` stops existing — no read
//!   of it resolves it, no listing reports it and nothing can execute it — and so does the
//!   CloudFormation change set the plan IS, read back from CloudFormation itself;
//! * a provisioned product that exists only because the plan does — one the plan brought
//!   into existence and nothing has executed — stops being managed with the plan, while a
//!   provisioned product an operation HAS been performed on outlives it, keeping its
//!   status, its stack and the resources behind it;
//! * a plan id that resolves to no stored plan is refused as a missing plan, which a plan
//!   already deleted is one of;
//! * the plan's idempotency token and the provisioned product name it held are free
//!   afterwards: the same create makes a NEW plan rather than replaying the deleted one.
//!
//! The rows differ along what the rules generalise over: whether the account already held
//! the provisioned product the plan is for, whether the plan had been executed, what
//! `IgnoreErrors` asks for, the tags the plan carries and the shape of the identifier a
//! refused request addresses.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_portfolio, create_product_with_info, create_template_bucket,
    emulator_with_template_services, error_code, first_provisioning_artifact_id, message, s3,
    seed_launch_path, stage_template, staged_template_url, tag_list, ACCOUNT_ID, DEFAULT_REGION,
    HARNESS_ACCESS_KEY_ID,
};

/// The only `ProvisionedProductPlanType` the model declares
/// (`smithy_query query="shape" shape="ProvisionedProductPlanType"`).
const PLAN_TYPE: &str = "CLOUDFORMATION";

/// `ProvisionedProductPlanStatus`'s terminal value for a plan that was created
/// (`smithy_query query="shape" shape="ProvisionedProductPlanStatus"`:
/// CREATE_IN_PROGRESS, CREATE_SUCCESS, CREATE_FAILED, EXECUTE_IN_PROGRESS,
/// EXECUTE_SUCCESS, EXECUTE_FAILED).
const CREATE_SUCCESS: &str = "CREATE_SUCCESS";

/// `ProvisionedProductPlanStatus`'s terminal value for a plan whose execution completed.
const EXECUTE_SUCCESS: &str = "EXECUTE_SUCCESS";

/// `ProvisionedProductStatus`'s stable value (`smithy_query query="shape"
/// shape="ProvisionedProductStatus"`: AVAILABLE, UNDER_CHANGE, TAINTED, ERROR,
/// PLAN_IN_PROGRESS).
const AVAILABLE: &str = "AVAILABLE";

/// The error code every refusal of a plan id that resolves to nothing carries
/// (`smithy_query query="operation" operation="DeleteProvisionedProductPlan"` models
/// InvalidParametersException and ResourceNotFoundException, both at HTTP 400).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// How long a poll keeps looking for a condition the emulator's clock owes before it
/// gives up. Far longer than any span this emulator settles on, so a loaded or slow host
/// cannot fail a case a fast one passes: the loop waits for the CONDITION, never for a
/// fixed time.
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

/// The launch one row plans a provisioning of.
struct Launch {
    product_id: String,
    artifact_id: String,
    portfolio_id: String,
    /// The id minted for the product's one launch path, which a plan names as `PathId`.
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
        portfolio_id,
        path_id,
    }
}

/// Drive one CloudFormation request through the same router, as a client's own SDK sends
/// it: the query protocol that service speaks. CloudFormation OWNS the change set a plan
/// is and the stack behind a provisioned product, so what became of each is read from it.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    pairs: &[(&str, &str)],
) -> (u16, String) {
    let mut form = ::form_urlencoded::Serializer::new(String::new());
    form.append_pair("Action", action);
    form.append_pair("Version", "2010-05-15");
    for (key, value) in pairs {
        form.append_pair(key, value);
    }
    let request = ::http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://cloudformation.{DEFAULT_REGION}.amazonaws.com/"
        ))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={HARNESS_ACCESS_KEY_ID}/20260101/{DEFAULT_REGION}/\
                 cloudformation/aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .body(bytes::Bytes::from(form.finish()))
        .expect("a well-formed query-protocol request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let read = String::from_utf8_lossy(&response.into_body()).to_string();
    (status, read)
}

/// The stack AWS deploys for one provisioned product: `SC-<account id>-<provisioned
/// product id>`.
fn stack_of(provisioned_product_id: &str) -> String {
    format!("SC-{ACCOUNT_ID}-{provisioned_product_id}")
}

/// Whether CloudFormation holds the change set `plan_id` names on the stack `stack`.
async fn holds_change_set(router: &MultiServiceRouter, plan_id: &str, stack: &str) -> (bool, String) {
    let (status, body) = cloudformation(
        router,
        "DescribeChangeSet",
        // A change set is addressed by its name within the stack it is computed against:
        // "StackName must be specified if ChangeSetName is not specified as an ARN".
        &[("ChangeSetName", plan_id), ("StackName", stack)],
    )
    .await;
    (status == 200, body)
}

/// Whether CloudFormation holds the stack `stack` names.
async fn holds_stack(router: &MultiServiceRouter, stack: &str) -> (bool, String) {
    let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
    (status == 200, body)
}

/// Look for the stack `stack` until CloudFormation no longer holds it, or the generous
/// deadline passes: a stack's deletion settles on the emulator's clock, so the loop waits
/// for the CONDITION and never for a fixed time.
async fn stack_disappears(router: &MultiServiceRouter, case: &str, stack: &str) {
    let started = std::time::Instant::now();
    loop {
        let (held, body) = holds_stack(router, stack).await;
        if !held {
            return;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected CloudFormation to stop holding the stack {stack} of the \
             provisioned product the deleted plan stopped managing, last answered {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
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

/// Look at the plan until it reports `wanted`, or the deadline passes: a plan's status
/// settles on the emulator's clock.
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
            "case {case:?}: expected plan {plan_id} to reach {wanted}, last reported {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look at the provisioned product `name` until it reports `wanted`, or the deadline
/// passes.
async fn provisioned_product_settles_to(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: &str,
) {
    let started = std::time::Instant::now();
    loop {
        let (status, body) =
            call(router, "DescribeProvisionedProduct", &json!({"Name": name})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected provisioned product {name} to be described, got {status} \
             with {body}"
        );
        let reported = body["ProvisionedProductDetail"]["Status"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no provisioned product Status in {body}"))
            .to_string();
        if reported == wanted {
            return;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected provisioned product {name} to reach {wanted}, last \
             reported {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `parameters` as the modelled `UpdateProvisioningParameters` list a plan carries.
fn plan_parameters(parameters: &[(&str, &str)]) -> Value {
    Value::Array(
        parameters
            .iter()
            .map(|(key, value)| json!({"Key": key, "Value": value, "UsePreviousValue": false}))
            .collect(),
    )
}

/// Create one plan for `launch` and answer `(plan id, provisioned product id)`.
///
/// Every name the plan carries derives from `slug` — the plan's name, the provisioned
/// product it is for, the bucket it plans and the idempotency token it is created with —
/// so the same slug asks for the same plan twice, which is what a replay is.
async fn create_plan(
    router: &MultiServiceRouter,
    case: &str,
    launch: &Launch,
    slug: &str,
    tags: &[(&str, &str)],
) -> (String, String) {
    let planned_bucket = format!("{slug}-planned");
    let mut request = json!({
        "PlanName": format!("{slug}-plan"),
        "PlanType": PLAN_TYPE,
        "ProductId": launch.product_id,
        "ProvisionedProductName": format!("{slug}-pp"),
        "ProvisioningArtifactId": launch.artifact_id,
        "PathId": launch.path_id,
        "ProvisioningParameters": plan_parameters(&[(
            "BucketName",
            planned_bucket.as_str(),
        )]),
        "IdempotencyToken": format!("{slug}-plan-token"),
    });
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
    let provisioned_product_id = created["ProvisionProductId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no ProvisionProductId in {created}"))
        .to_string();
    (plan_id, provisioned_product_id)
}

/// Delete one plan, asking `ignore_errors` of it when the row names one, and assert the
/// request is answered.
async fn delete_plan(
    router: &MultiServiceRouter,
    case: &str,
    plan_id: &str,
    ignore_errors: Option<bool>,
) {
    let mut request = json!({"PlanId": plan_id});
    if let Some(asked) = ignore_errors {
        request["IgnoreErrors"] = json!(asked);
    }
    let (status, deleted) = call(router, "DeleteProvisionedProductPlan", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the plan to be deleted, got {status} with {deleted}"
    );
    assert_eq!(
        deleted,
        json!({}),
        "case {case:?}: expected the modelled empty answer, got {deleted}"
    );
}

/// Assert that nothing addresses the plan `plan_id` any more: it cannot be described,
/// cannot be executed, is listed by nothing and a second delete of it is refused as a
/// missing plan.
async fn assert_plan_is_gone(router: &MultiServiceRouter, case: &str, plan_id: &str) {
    let missing = format!("No plan with ID {plan_id} exists.");
    let reads = [
        (
            "DescribeProvisionedProductPlan",
            json!({"PlanId": plan_id}),
        ),
        (
            "ExecuteProvisionedProductPlan",
            json!({"PlanId": plan_id, "IdempotencyToken": "after-delete-token"}),
        ),
        (
            "DeleteProvisionedProductPlan",
            json!({"PlanId": plan_id}),
        ),
    ];
    for (operation, request) in reads {
        let (status, refused) = call(router, operation, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected {operation} to refuse the deleted plan, got {status} with \
             {refused}"
        );
        assert_eq!(
            error_code(&refused),
            RESOURCE_NOT_FOUND,
            "case {case:?}: expected {operation} to answer the not-found error, got {refused}"
        );
        assert_eq!(
            message(&refused),
            missing,
            "case {case:?}: expected {operation} to word the missing plan the one way, got \
             {refused}"
        );
    }

    let (status, listed) = call(router, "ListProvisionedProductPlans", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the account's plans to be listed, got {status} with {listed}"
    );
    let still_listed: Vec<String> = listed["ProvisionedProductPlans"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a plan list, got {listed}"))
        .iter()
        .filter_map(|summary| summary["PlanId"].as_str())
        .map(str::to_string)
        .collect();
    assert!(
        !still_listed.contains(&plan_id.to_string()),
        "case {case:?}: expected the deleted plan to be listed by nothing, got {still_listed:?}"
    );
}

/// One row of the deletion table.
struct DeletionCase {
    case: &'static str,
    /// Whether this account already holds the provisioned product the plan is for: one it
    /// holds was provisioned independently of the plan and outlives it, one it does not
    /// hold is brought into existence by the plan itself.
    provisioned_first: bool,
    /// What the row asks of `IgnoreErrors`: nothing (the modelled default), `false`, or
    /// `true`.
    ignore_errors: Option<bool>,
    tags: &'static [(&'static str, &'static str)],
}

/// Deleting a plan takes the plan and the change set behind it away, and stops Service
/// Catalog managing the provisioned product that existed only because the plan did — while
/// a provisioned product the account provisioned itself keeps its status, its stack and
/// the resources behind it.
#[tokio::test]
async fn deleting_a_plan_takes_the_plan_and_its_change_set_away() {
    let cases = [
        DeletionCase {
            case: "a plan for a new provisioned product, IgnoreErrors not asked for",
            provisioned_first: false,
            ignore_errors: None,
            tags: &[],
        },
        DeletionCase {
            case: "a plan for a new provisioned product, IgnoreErrors asked for",
            provisioned_first: false,
            ignore_errors: Some(true),
            tags: &[("env", "prod"), ("owner", "platform")],
        },
        DeletionCase {
            case: "a plan for a provisioned product this account already holds",
            provisioned_first: true,
            ignore_errors: Some(false),
            tags: &[("env", "stage")],
        },
    ];

    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    for (row, case) in cases.iter().enumerate() {
        let slug = format!("del-{row}");
        let launch = seed_launch(&router, &slug).await;
        let provisioned_name = format!("{slug}-pp");
        let planned_bucket = format!("{slug}-planned");

        // A row whose provisioned product already exists provisions it FIRST, with another
        // bucket: the plan then plans a change to it rather than its creation.
        if case.provisioned_first {
            let (status, provisioned) = call(
                &router,
                "ProvisionProduct",
                &json!({
                    "ProductId": launch.product_id,
                    "ProvisioningArtifactId": launch.artifact_id,
                    "ProvisionedProductName": provisioned_name,
                    "ProvisioningParameters": [
                        {"Key": "BucketName", "Value": format!("{slug}-provisioned")}
                    ],
                    "ProvisionToken": format!("{slug}-provision"),
                }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?}: expected the product to be provisioned first, got {status} with \
                 {provisioned}",
                case.case
            );
            provisioned_product_settles_to(&router, case.case, &provisioned_name, AVAILABLE).await;
        }

        let (plan_id, provisioned_product_id) =
            create_plan(&router, case.case, &launch, &slug, case.tags).await;
        plan_settles_to(&router, case.case, &plan_id, CREATE_SUCCESS).await;

        // Before the deletion: CloudFormation holds the change set the plan IS.
        let stack = stack_of(&provisioned_product_id);
        let (held, body) = holds_change_set(&router, &plan_id, &stack).await;
        assert!(
            held,
            "case {:?}: expected CloudFormation to hold the change set {plan_id} before the \
             deletion, got {body}",
            case.case
        );

        delete_plan(&router, case.case, &plan_id, case.ignore_errors).await;
        assert_plan_is_gone(&router, case.case, &plan_id).await;

        // The change set the plan was is CloudFormation's record, and the deletion took it
        // away: the service that OWNS it no longer answers for it.
        let (held, body) = holds_change_set(&router, &plan_id, &stack).await;
        assert!(
            !held,
            "case {:?}: expected CloudFormation to hold no change set {plan_id} after the \
             deletion, got {body}",
            case.case
        );

        if case.provisioned_first {
            // An operation HAS been performed on this provisioned product, so deleting the
            // plan of a change to it leaves it exactly where it was — stack and resources
            // included.
            provisioned_product_settles_to(&router, case.case, &provisioned_name, AVAILABLE).await;
            let (held, body) = holds_stack(&router, &stack).await;
            assert!(
                held,
                "case {:?}: expected CloudFormation to keep holding the stack {stack} behind \
                 the provisioned product, got {body}",
                case.case
            );
            let (status, read) = s3(&router, "HEAD", &format!("/{slug}-provisioned"), b"").await;
            assert_eq!(
                status, 200,
                "case {:?}: expected the resources the provisioning stood up to be untouched, \
                 got {status} with {read}",
                case.case
            );
        } else {
            // The plan was the only reason this provisioned product existed, so deleting
            // the plan stopped Service Catalog managing it — and the stack the planning
            // stood up for it goes with it.
            let (status, described) = call(
                &router,
                "DescribeProvisionedProduct",
                &json!({"Name": provisioned_name}),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {:?}: expected the provisioned product the plan created to stop being \
                 managed, got {status} with {described}",
                case.case
            );
            assert_eq!(
                error_code(&described),
                RESOURCE_NOT_FOUND,
                "case {:?}: expected the not-found error for it, got {described}",
                case.case
            );
            stack_disappears(&router, case.case, &stack).await;
            // Nothing was provisioned either way: the plan was never executed, so the
            // bucket it planned never came to exist.
            let (status, read) = s3(&router, "HEAD", &format!("/{planned_bucket}"), b"").await;
            assert_ne!(
                status, 200,
                "case {:?}: expected the resource an unexecuted plan listed never to exist, \
                 got {status} with {read}",
                case.case
            );
        }
        // The launch the plan was created for is untouched by its deletion: the portfolio
        // still carries the product, so another plan can be created for it.
        let (status, portfolios) = call(
            &router,
            "ListPortfoliosForProduct",
            &json!({"ProductId": launch.product_id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the product's portfolios to be listed, got {status} with \
             {portfolios}",
            case.case
        );
        let carries: Vec<String> = portfolios["PortfolioDetails"]
            .as_array()
            .map(|details| {
                details
                    .iter()
                    .filter_map(|detail| detail["Id"].as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            carries.contains(&launch.portfolio_id),
            "case {:?}: expected the portfolio to still carry the product, got {carries:?}",
            case.case
        );
    }
}

/// A plan something EXECUTED is deleted without touching what that execution provisioned:
/// the provisioned product was provisioned by an operation of its own, so it, its stack and
/// its resources outlive the plan.
#[tokio::test]
async fn deleting_an_executed_plan_leaves_what_it_provisioned() {
    let case = "an executed plan";
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    let launch = seed_launch(&router, "executed").await;

    let (plan_id, provisioned_product_id) =
        create_plan(&router, case, &launch, "executed", &[("env", "prod")]).await;
    plan_settles_to(&router, case, &plan_id, CREATE_SUCCESS).await;

    let (status, executed) = call(
        &router,
        "ExecuteProvisionedProductPlan",
        &json!({"PlanId": plan_id, "IdempotencyToken": "executed-exec-token"}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the plan to be executed, got {status} with {executed}"
    );
    plan_settles_to(&router, case, &plan_id, EXECUTE_SUCCESS).await;
    provisioned_product_settles_to(&router, case, "executed-pp", AVAILABLE).await;

    delete_plan(&router, case, &plan_id, None).await;
    assert_plan_is_gone(&router, case, &plan_id).await;

    // The provisioned product the execution provisioned stays, with the stack behind it
    // and the resource that stack stood up.
    provisioned_product_settles_to(&router, case, "executed-pp", AVAILABLE).await;
    let stack = stack_of(&provisioned_product_id);
    let (held, body) = holds_stack(&router, &stack).await;
    assert!(
        held,
        "case {case:?}: expected CloudFormation to keep holding the stack {stack} the \
         execution deployed, got {body}"
    );
    let (status, read) = s3(&router, "HEAD", "/executed-planned", b"").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the resource the executed plan created to be untouched, got \
         {status} with {read}"
    );
}

/// A plan id that resolves to no stored plan is refused as a missing plan, whatever shape
/// the identifier has and whatever `IgnoreErrors` asks for.
#[tokio::test]
async fn an_unknown_plan_cannot_be_deleted() {
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    let launch = seed_launch(&router, "unknown").await;

    // Each row is an identifier the modelled `Id` pattern admits that addresses no plan:
    // one of this service's own minted shapes, an identifier of ANOTHER kind of resource,
    // and a bare word — asked with and without `IgnoreErrors`, which governs resources
    // behind a plan and so cannot make a missing one deletable.
    let cases = [
        ("a plan id nothing minted", "plan-000000000000".to_string(), None),
        ("a portfolio id", launch.portfolio_id.clone(), Some(true)),
        ("a product id", launch.product_id.clone(), Some(false)),
        ("a launch path id", launch.path_id.clone(), None),
        ("a bare word", "nope".to_string(), Some(true)),
    ];
    for (case, plan_id, ignore_errors) in cases {
        let mut request = json!({"PlanId": plan_id});
        if let Some(asked) = ignore_errors {
            request["IgnoreErrors"] = json!(asked);
        }
        let (status, refused) = call(&router, "DeleteProvisionedProductPlan", &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the deletion to be refused, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            RESOURCE_NOT_FOUND,
            "case {case:?}: expected the not-found error, got {refused}"
        );
        assert_eq!(
            message(&refused),
            format!("No plan with ID {plan_id} exists."),
            "case {case:?}: expected the sentence a missing plan is refused with, got {refused}"
        );
    }
}

/// Deleting a plan frees what the plan held: the idempotency token the create carried
/// replays nothing afterwards, and the provisioned product name the plan brought into
/// existence is available again — so the SAME create makes a new plan rather than
/// answering the deleted one.
#[tokio::test]
async fn deleting_a_plan_frees_its_token_and_its_provisioned_product_name() {
    let case = "a plan created twice under one token";
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    let launch = seed_launch(&router, "replay").await;

    let (first_plan, first_provisioned) =
        create_plan(&router, case, &launch, "replay", &[]).await;
    plan_settles_to(&router, case, &first_plan, CREATE_SUCCESS).await;

    // The same request, before the deletion: `IdempotencyToken` is `@idempotencyToken`, so
    // it replays the plan it already made.
    let (replayed_plan, _) = create_plan(&router, case, &launch, "replay", &[]).await;
    assert_eq!(
        replayed_plan, first_plan,
        "case {case:?}: expected the repeat to replay the plan the token already made, got \
         {replayed_plan}"
    );

    delete_plan(&router, case, &first_plan, None).await;
    assert_plan_is_gone(&router, case, &first_plan).await;

    // And the same request after it: the token's plan is gone, so nothing is replayed and
    // the name the deleted plan's provisioned product held is free for the new one.
    let (second_plan, second_provisioned) =
        create_plan(&router, case, &launch, "replay", &[]).await;
    assert_ne!(
        second_plan, first_plan,
        "case {case:?}: expected a new plan rather than the deleted one, got {second_plan}"
    );
    assert_ne!(
        second_provisioned, first_provisioned,
        "case {case:?}: expected a new provisioned product for the new plan, got \
         {second_provisioned}"
    );
    plan_settles_to(&router, case, &second_plan, CREATE_SUCCESS).await;
}
