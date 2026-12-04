// SPDX-License-Identifier: CC0-1.0

//! The WIDTH of the identifiers the provisioned-product PLAN lifecycle hands out, over
//! the wire.
//!
//! The rule under test: every identifier this service mints is a fixed type prefix, a
//! dash, and exactly THIRTEEN characters of the lowercase base-32 alphabet — so a plan
//! id is 18 characters, the planned provisioned product's id 16 and the id of the record
//! an execution mints 17, whatever the request that produced them looked like. A client
//! that pattern-matches, length-checks or fixed-width-stores one of those ids holds it to
//! that width, so a kind short of it is rejected even though the call succeeded.
//!
//! `minted_id_shape` walks the id kinds the catalog operations mint. This suite walks the
//! three the PLAN lifecycle mints — `CreateProvisionedProductPlan`'s `PlanId` and
//! `ProvisionProductId`, and `ExecuteProvisionedProductPlan`'s `RecordDetail.RecordId` —
//! and proves each one is also a working handle: the describe addressed by it answers the
//! resource it names, byte for byte.
//!
//! The rows differ along what the rule generalises over: the resources the planned
//! template declares, how many launch paths the product has and whether the request names
//! one, the provisioning parameters, the tags, and the length of the provisioned product
//! name — none of which the minted width may depend on.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_portfolio, create_product_with_info, create_template_bucket,
    emulator_with_template_services, first_provisioning_artifact_id, is_catalog_id,
    seed_launch_path, stage_template, staged_template_url, tag_list,
};

/// The only `ProvisionedProductPlanType` the model declares
/// (`smithy_query query="shape" shape="ProvisionedProductPlanType"`).
const PLAN_TYPE: &str = "CLOUDFORMATION";

/// `ProvisionedProductPlanStatus`'s terminal value for a plan that was created
/// (`smithy_query query="shape" shape="ProvisionedProductPlanStatus"`:
/// CREATE_IN_PROGRESS, CREATE_SUCCESS, CREATE_FAILED, EXECUTE_IN_PROGRESS,
/// EXECUTE_SUCCESS, EXECUTE_FAILED) — the status a plan has to be in before it can be
/// executed.
const CREATE_SUCCESS: &str = "CREATE_SUCCESS";

/// The alphabet the random part of a minted id is drawn from: the lowercase letters plus
/// the digits 2 to 7, the lowercase form of RFC 4648's base-32 alphabet, which is how AWS
/// spells its own id examples (the `port-2qwzkwxt3y5fk` of the `AcceptPortfolioShare` CLI
/// example carried in `src/ops/accept_portfolio_share.rs`).
const ID_ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz234567";

/// How many alphabet characters follow the `<prefix>-` of a minted id.
const ID_RANDOM_LEN: usize = 13;

/// The type prefix of a plan id.
const PLAN_PREFIX: &str = "plan";

/// The type prefix of a provisioned-product id.
const PROVISIONED_PRODUCT_PREFIX: &str = "pp";

/// The type prefix of a record id.
const RECORD_PREFIX: &str = "rec";

/// How long a poll keeps looking for a condition the emulator's clock owes before it
/// gives up. Far longer than any span this emulator settles on, so a loaded or slow host
/// cannot fail a case a fast one passes: the loop waits for the CONDITION, never for a
/// fixed time.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Assert `id` is an identifier of the width AWS mints: the `<prefix>-`, then exactly
/// [`ID_RANDOM_LEN`] characters of [`ID_ALPHABET`], and nothing else.
fn assert_minted_id(case: &str, prefix: &str, id: &str) {
    let expected_len = prefix.chars().count() + 1 + ID_RANDOM_LEN;
    assert_eq!(
        id.chars().count(),
        expected_len,
        "case {case:?}: expected a {prefix}- id of {expected_len} characters, got {id:?} with {} \
         of them",
        id.chars().count()
    );
    let random = id.strip_prefix(&format!("{prefix}-")).unwrap_or_else(|| {
        panic!("case {case:?}: expected an id starting {prefix}-, got {id:?}");
    });
    assert_eq!(
        random.chars().count(),
        ID_RANDOM_LEN,
        "case {case:?}: expected {ID_RANDOM_LEN} characters after {prefix}-, got {id:?} with {} \
         of them",
        random.chars().count()
    );
    let stray: Vec<char> = random.chars().filter(|c| !ID_ALPHABET.contains(*c)).collect();
    assert!(
        stray.is_empty(),
        "case {case:?}: id {id:?} carries {stray:?}, which is outside the alphabet \
         {ID_ALPHABET:?} a minted id is drawn from"
    );
    // The reader every other suite in this crate asserts an id through must agree.
    assert!(
        is_catalog_id(prefix, id),
        "case {case:?}: expected a well-formed {prefix}- id, got {id:?}"
    );
}

/// Read one string out of a response body, or fail naming the case.
fn string_at(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no string at {pointer} in {body}"))
        .to_string()
}

/// A staged product template declaring ONE resource and no parameters.
fn one_resource_template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "A staged product template",
        "Resources": {"Data": {"Type": "AWS::S3::Bucket"}}
    })
    .to_string()
}

/// A staged template declaring TWO resources and a parameter with a default, so the plan
/// over it carries more than one change and the launch takes a parameter.
fn two_resource_template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {"BucketName": {"Type": "String", "Default": "planned-data"}},
        "Resources": {
            "Data": {
                "Type": "AWS::S3::Bucket",
                "Properties": {"BucketName": {"Ref": "BucketName"}}
            },
            "Events": {"Type": "AWS::SQS::Queue"}
        }
    })
    .to_string()
}

/// The launch one row plans a provisioning of.
struct Launch {
    product_id: String,
    artifact_id: String,
    /// The launch-path id of each associated portfolio, in association order.
    path_ids: Vec<String>,
}

/// Stage `template`, create one product whose only version names it, put that product in
/// `portfolios` portfolios and answer the launch that makes.
async fn seed_launch(
    router: &MultiServiceRouter,
    slug: &str,
    template: &str,
    portfolios: usize,
) -> Launch {
    let key = format!("{slug}/template.json");
    stage_template(router, &key, template).await;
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
    let mut path_ids = Vec::new();
    for index in 0..portfolios {
        let portfolio_id = create_portfolio(
            router,
            &format!("{slug}-portfolio-{index}"),
            "acme",
            &[],
            &format!("{slug}-portfolio-{index}"),
        )
        .await;
        path_ids.push(seed_launch_path(router, &product_id, &portfolio_id).await);
    }
    Launch {
        product_id,
        artifact_id,
        path_ids,
    }
}

/// Look at the plan until it reports `wanted`, or the generous deadline passes: the change
/// set behind it settles on the emulator's clock, so the loop waits for the CONDITION and
/// never for a fixed time.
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
        let reported = string_at(case, &body, "/ProvisionedProductPlanDetails/Status");
        if reported == wanted {
            return;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected plan {plan_id} to reach {wanted}, last reported {reported:?} \
             with {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of the plan-lifecycle table.
struct LifecycleCase {
    case: &'static str,
    /// The template the row's product version names.
    template: fn() -> String,
    /// How many portfolios the product sits in: one leaves a default launch path, two make
    /// `PathId` the only way to name one.
    portfolios: usize,
    /// Whether the request names `PathId` explicitly.
    names_path: bool,
    /// The `ProvisioningParameters` the plan carries, as (key, value) pairs.
    parameters: &'static [(&'static str, &'static str)],
    tags: &'static [(&'static str, &'static str)],
    /// The provisioned product name the plan asks for — the shortest the modelled
    /// `ProvisionedProductName` pattern `^[a-zA-Z0-9][a-zA-Z0-9._-]*$` admits in one row,
    /// a long one in another.
    provisioned_name: &'static str,
}

/// Every identifier the plan lifecycle mints carries the prefix, the dash and exactly
/// thirteen alphabet characters, is distinct from the others, and addresses the resource it
/// names.
#[tokio::test]
async fn the_plan_lifecycle_mints_ids_of_awss_width() {
    let cases = [
        LifecycleCase {
            case: "one declared resource, the default path, no parameters, no tags, a \
                   one-character provisioned product name",
            template: one_resource_template,
            portfolios: 1,
            names_path: false,
            parameters: &[],
            tags: &[],
            provisioned_name: "a",
        },
        LifecycleCase {
            case: "two declared resources, a named second path, one parameter, two tags, a \
                   long provisioned product name",
            template: two_resource_template,
            portfolios: 2,
            names_path: true,
            parameters: &[("BucketName", "planned-amber")],
            tags: &[("env", "prod"), ("owner", "platform")],
            provisioned_name: "a-provisioned-product-with-a-rather-long-name-0123456789",
        },
    ];

    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    for (row, case) in cases.iter().enumerate() {
        let slug = format!("width-{row}");
        let launch = seed_launch(&router, &slug, &(case.template)(), case.portfolios).await;

        let mut request = json!({
            "PlanName": format!("{slug}-plan"),
            "PlanType": PLAN_TYPE,
            "ProductId": launch.product_id,
            "ProvisionedProductName": case.provisioned_name,
            "ProvisioningArtifactId": launch.artifact_id,
            "IdempotencyToken": format!("{slug}-plan-token"),
        });
        if case.names_path {
            request["PathId"] = json!(launch.path_ids[launch.path_ids.len() - 1]);
        }
        if !case.parameters.is_empty() {
            request["ProvisioningParameters"] = Value::Array(
                case.parameters
                    .iter()
                    .map(|(key, value)| json!({"Key": key, "Value": value}))
                    .collect(),
            );
        }
        if !case.tags.is_empty() {
            request["Tags"] = tag_list(case.tags);
        }

        let (status, created) = call(&router, "CreateProvisionedProductPlan", &request).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the plan to be created, got {status} with {created}",
            case.case
        );
        let plan_id = string_at(case.case, &created, "/PlanId");
        let provision_product_id = string_at(case.case, &created, "/ProvisionProductId");
        assert_minted_id(case.case, PLAN_PREFIX, &plan_id);
        assert_minted_id(case.case, PROVISIONED_PRODUCT_PREFIX, &provision_product_id);

        // The execution of that plan mints the record of the one operation it is, whose id
        // carries the same width.
        plan_settles_to(&router, case.case, &plan_id, CREATE_SUCCESS).await;
        let (status, executed) = call(
            &router,
            "ExecuteProvisionedProductPlan",
            &json!({
                "PlanId": plan_id,
                "IdempotencyToken": format!("{slug}-exec-token"),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the plan to be executed, got {status} with {executed}",
            case.case
        );
        let record_id = string_at(case.case, &executed, "/RecordDetail/RecordId");
        assert_minted_id(case.case, RECORD_PREFIX, &record_id);

        // No two of the three name the same thing.
        let minted = [
            ("the plan", &plan_id),
            ("the planned provisioned product", &provision_product_id),
            ("the execution's record", &record_id),
        ];
        for (index, (kind, id)) in minted.iter().enumerate() {
            let clash = minted
                .iter()
                .skip(index + 1)
                .find(|(_, other)| other == id);
            assert!(
                clash.is_none(),
                "case {:?}: the id {id:?} of {kind} was minted again, for {:?}",
                case.case,
                clash.map(|(other, _)| *other)
            );
        }

        // Each minted id is a working handle: the read addressed by it answers the
        // resource it names, byte for byte.
        let (status, plan) = call(
            &router,
            "DescribeProvisionedProductPlan",
            &json!({"PlanId": plan_id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the plan to be described by its id, got {status} with {plan}",
            case.case
        );
        assert_eq!(
            string_at(case.case, &plan, "/ProvisionedProductPlanDetails/PlanId"),
            plan_id,
            "case {:?}: expected the minted plan id back, got {plan}",
            case.case
        );

        let (status, provisioned) = call(
            &router,
            "DescribeProvisionedProduct",
            &json!({"Id": provision_product_id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the planned provisioned product to be described by its id, got \
             {status} with {provisioned}",
            case.case
        );
        assert_eq!(
            string_at(case.case, &provisioned, "/ProvisionedProductDetail/Id"),
            provision_product_id,
            "case {:?}: expected the minted provisioned product id back, got {provisioned}",
            case.case
        );

        let (status, record) = call(&router, "DescribeRecord", &json!({"Id": record_id})).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the record to be described by its id, got {status} with {record}",
            case.case
        );
        assert_eq!(
            string_at(case.case, &record, "/RecordDetail/RecordId"),
            record_id,
            "case {:?}: expected the minted record id back, got {record}",
            case.case
        );
    }
}

/// The width does not drift as the service keeps minting: a batch of plans over the one
/// launch all carry ids of the same width, and no two are equal.
#[tokio::test]
async fn every_plan_in_a_batch_is_minted_at_the_same_width() {
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    let launch = seed_launch(&router, "batch", &one_resource_template(), 1).await;

    // Eight plans is enough to carry the shared counter well past the first mint while
    // staying fast: a plan's change set settles on the clock, and this test never waits
    // for it — the id is answered by the create itself.
    const BATCH: usize = 8;
    let mut plan_ids: Vec<String> = Vec::with_capacity(BATCH);
    let mut provisioned_ids: Vec<String> = Vec::with_capacity(BATCH);
    for row in 0..BATCH {
        let case = format!("plan {row} of a batch of {BATCH}");
        let (status, created) = call(
            &router,
            "CreateProvisionedProductPlan",
            &json!({
                "PlanName": format!("batch-plan-{row}"),
                "PlanType": PLAN_TYPE,
                "ProductId": launch.product_id,
                // One plan per provisioned product: each row plans a product this
                // account does not yet hold.
                "ProvisionedProductName": format!("batch-pp-{row}"),
                "ProvisioningArtifactId": launch.artifact_id,
                "IdempotencyToken": format!("batch-plan-token-{row}"),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the plan to be created, got {status} with {created}"
        );
        let plan_id = string_at(&case, &created, "/PlanId");
        let provisioned_id = string_at(&case, &created, "/ProvisionProductId");
        assert_minted_id(&case, PLAN_PREFIX, &plan_id);
        assert_minted_id(&case, PROVISIONED_PRODUCT_PREFIX, &provisioned_id);
        assert!(
            !plan_ids.contains(&plan_id),
            "case {case:?}: the plan id {plan_id:?} was already minted for another plan"
        );
        assert!(
            !provisioned_ids.contains(&provisioned_id),
            "case {case:?}: the provisioned product id {provisioned_id:?} was already minted for \
             another provisioned product"
        );
        plan_ids.push(plan_id);
        provisioned_ids.push(provisioned_id);
    }

    // A fixed-width store holds every one of them: the batch has ONE id length per kind.
    let plan_widths: Vec<usize> = plan_ids.iter().map(|id| id.chars().count()).collect();
    assert!(
        plan_widths.iter().all(|width| *width == plan_widths[0]),
        "case \"a batch of {BATCH} plans\": expected one plan id width, got {plan_widths:?} for \
         {plan_ids:?}"
    );
    let provisioned_widths: Vec<usize> = provisioned_ids
        .iter()
        .map(|id| id.chars().count())
        .collect();
    assert!(
        provisioned_widths
            .iter()
            .all(|width| *width == provisioned_widths[0]),
        "case \"a batch of {BATCH} plans\": expected one provisioned product id width, got \
         {provisioned_widths:?} for {provisioned_ids:?}"
    );
}
