// SPDX-License-Identifier: CC0-1.0

//! The SHAPE of every identifier this service mints, over the wire.
//!
//! A Service Catalog id is a type prefix, a dash, and exactly thirteen characters of
//! the lowercase base-32 alphabet — one shape shared by every kind of id the service
//! hands out, which is why this suite walks the id kinds rather than one operation:
//! the portfolio, product, product-view, provisioning-artifact, launch-path, constraint,
//! service-action, TagOption and copy-token ids all come from the one minting routine,
//! so the rule either holds for all of them or for none.
//!
//! (The provisioned-product, record and plan ids the same routine mints are asserted
//! through the same shared reader by the `provisioned_products`,
//! `provisioned_product_plans` and `provisioned_product_termination` suites, which
//! stage the templates a launch needs.)

use serde_json::{json, Value};

// The wire transport and the response readers every suite in this crate shares.
use crate::harness::{
    call, create_portfolio, emulator, is_catalog_id, seed_launch_path, ACCOUNT_ID, DEFAULT_REGION,
    LAUNCH_PATH_PREFIX,
};

/// The alphabet the random part of a Service Catalog id is drawn from: the lowercase
/// letters plus the digits 2 to 7 — the lowercase form of RFC 4648's base-32 alphabet,
/// which is how AWS spells its own id examples (the `port-2qwzkwxt3y5fk` of the
/// `AcceptPortfolioShare` CLI example carried in
/// `src/ops/accept_portfolio_share.rs`). The digits 0, 1, 8 and 9 never appear in one.
const ID_ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz234567";

/// How many alphabet characters follow the `<prefix>-`.
const ID_RANDOM_LEN: usize = 13;

/// Assert `id` is an identifier of the shape AWS mints: `<prefix>-` and then exactly
/// [`ID_RANDOM_LEN`] characters of [`ID_ALPHABET`].
fn assert_minted_id(case: &str, prefix: &str, id: &str) {
    let random = id.strip_prefix(&format!("{prefix}-")).unwrap_or_else(|| {
        panic!("case {case:?}: expected an id starting {prefix}-, got {id:?}");
    });
    assert_eq!(
        random.chars().count(),
        ID_RANDOM_LEN,
        "case {case:?}: expected {ID_RANDOM_LEN} characters after {prefix}-, got {id:?} with \
         {} of them",
        random.chars().count()
    );
    let stray: Vec<char> = random
        .chars()
        .filter(|c| !ID_ALPHABET.contains(*c))
        .collect();
    assert!(
        stray.is_empty(),
        "case {case:?}: id {id:?} carries {stray:?}, which is outside the alphabet \
         {ID_ALPHABET:?} AWS mints an id from"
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

/// One minted id and the kind of resource it names.
struct MintedId {
    /// The id kind, which is also the case name.
    case: &'static str,
    /// The type prefix the kind's ids carry.
    prefix: &'static str,
    /// The id the service minted.
    id: String,
}
#[tokio::test]
async fn every_kind_of_minted_id_has_the_catalog_id_shape() {
    let router = emulator();
    let mut minted: Vec<MintedId> = Vec::new();

    // A portfolio id, straight from CreatePortfolio.
    let portfolio_id = create_portfolio(&router, "shape-portfolio", "acme", &[], "tok-port").await;
    minted.push(MintedId {
        case: "portfolio",
        prefix: "port",
        id: portfolio_id.clone(),
    });

    // A product carries THREE minted ids: the product's own, its product view's, and
    // the first version's.
    let (status, created) = call(
        &router,
        "CreateProduct",
        &json!({
            "Name": "shape-product",
            "Owner": "acme",
            "ProductType": "CLOUD_FORMATION_TEMPLATE",
            "ProvisioningArtifactParameters": {
                "Name": "v1",
                "Type": "CLOUD_FORMATION_TEMPLATE",
                "Info": {"LoadTemplateFromURL": "https://example.invalid/template.json"},
            },
            "IdempotencyToken": "tok-prod",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"product\": expected 200 from CreateProduct, got {status} with {created}"
    );
    let product_id = string_at(
        "product",
        &created,
        "/ProductViewDetail/ProductViewSummary/ProductId",
    );
    minted.push(MintedId {
        case: "product",
        prefix: "prod",
        id: product_id.clone(),
    });
    minted.push(MintedId {
        case: "product view",
        prefix: "prodview",
        id: string_at(
            "product view",
            &created,
            "/ProductViewDetail/ProductViewSummary/Id",
        ),
    });
    minted.push(MintedId {
        case: "the product's first version",
        prefix: "pa",
        id: string_at(
            "the product's first version",
            &created,
            "/ProvisioningArtifactDetail/Id",
        ),
    });

    // A second version, minted by CreateProvisioningArtifact rather than by the create,
    // is not reached here: that operation is still scaffolded (its 501 is its own stub
    // issue), so the version id the minting routine hands out comes from the create.

    // A constraint is created on a portfolio-product pair, so the product goes in the
    // portfolio first — and that association is itself a LAUNCH PATH, which carries a
    // minted id of its own kind.
    let path_id = seed_launch_path(&router, &product_id, &portfolio_id).await;
    minted.push(MintedId {
        case: "launch path",
        prefix: LAUNCH_PATH_PREFIX,
        id: path_id.clone(),
    });
    let (status, constraint) = call(
        &router,
        "CreateConstraint",
        &json!({
            "PortfolioId": portfolio_id,
            "ProductId": product_id,
            "Type": "LAUNCH",
            "Parameters": r#"{"LocalRoleName":"SCBasicLaunchRole"}"#,
            "IdempotencyToken": "tok-cons",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"constraint\": expected 200 from CreateConstraint, got {status} with {constraint}"
    );
    minted.push(MintedId {
        case: "constraint",
        prefix: "cons",
        id: string_at("constraint", &constraint, "/ConstraintDetail/ConstraintId"),
    });

    // A service action.
    let (status, action) = call(
        &router,
        "CreateServiceAction",
        &json!({
            "Name": "shape-action",
            "DefinitionType": "SSM_AUTOMATION",
            "Definition": {
                "Name": "AWS-RestartEC2Instance",
                "Version": "1",
                "AssumeRole": "arn:aws:iam::000000000000:role/SCActionRole",
                "Parameters": "[{\"Name\":\"InstanceId\",\"Type\":\"TARGET\"}]",
            },
            "IdempotencyToken": "tok-act",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"service action\": expected 200 from CreateServiceAction, got {status} with {action}"
    );
    minted.push(MintedId {
        case: "service action",
        prefix: "act",
        id: string_at(
            "service action",
            &action,
            "/ServiceActionDetail/ServiceActionSummary/Id",
        ),
    });

    // A TagOption.
    let (status, tag_option) = call(
        &router,
        "CreateTagOption",
        &json!({"Key": "Environment", "Value": "Production"}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"TagOption\": expected 200 from CreateTagOption, got {status} with {tag_option}"
    );
    minted.push(MintedId {
        case: "TagOption",
        prefix: "tag",
        id: string_at("TagOption", &tag_option, "/TagOptionDetail/Id"),
    });

    // A copy token, which the same routine mints for CopyProduct to be addressed by.
    let (status, copied) = call(
        &router,
        "CopyProduct",
        &json!({
            "SourceProductArn":
                format!("arn:aws:catalog:{DEFAULT_REGION}:{ACCOUNT_ID}:product/{product_id}"),
            "TargetProductName": "shape-product-copy",
            "IdempotencyToken": "tok-copy",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"copy token\": expected 200 from CopyProduct, got {status} with {copied}"
    );
    minted.push(MintedId {
        case: "copy token",
        prefix: "copy-product",
        id: string_at("copy token", &copied, "/CopyProductToken"),
    });

    // Every kind the service mints carries the one shape, and no two resources got the
    // same id.
    for row in &minted {
        assert_minted_id(row.case, row.prefix, &row.id);
    }
    for (index, row) in minted.iter().enumerate() {
        let clash = minted
            .iter()
            .skip(index + 1)
            .find(|other| other.id == row.id);
        assert!(
            clash.is_none(),
            "case {:?}: the id {:?} was minted twice, also for {:?}",
            row.case,
            row.id,
            clash.map(|other| other.case)
        );
    }

    // A minted id is a working handle: each of the two the suite reads back resolves to
    // the resource it names.
    let (status, described) = call(&router, "DescribePortfolio", &json!({"Id": portfolio_id})).await;
    assert_eq!(
        status, 200,
        "case \"portfolio read back\": expected 200 from DescribePortfolio, got {status} with \
         {described}"
    );
    assert_eq!(
        string_at("portfolio read back", &described, "/PortfolioDetail/Id"),
        portfolio_id,
        "case \"portfolio read back\": expected the minted id back, got {described}"
    );
    let (status, described) =
        call(&router, "DescribeProductAsAdmin", &json!({"Id": product_id})).await;
    assert_eq!(
        status, 200,
        "case \"product read back\": expected 200 from DescribeProductAsAdmin, got {status} with \
         {described}"
    );
    assert_eq!(
        string_at(
            "product read back",
            &described,
            "/ProductViewDetail/ProductViewSummary/ProductId"
        ),
        product_id,
        "case \"product read back\": expected the minted id back, got {described}"
    );

    // The minted LAUNCH PATH id is what a launch names its path by, so a read of the
    // launch addressed through it is served.
    let (status, parameters) = call(
        &router,
        "DescribeProvisioningParameters",
        &json!({
            "ProductId": product_id,
            "ProvisioningArtifactId": string_at(
                "the product's first version",
                &created,
                "/ProvisioningArtifactDetail/Id",
            ),
            "PathId": path_id,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"launch path read back\": expected 200 from DescribeProvisioningParameters for \
         PathId {path_id}, got {status} with {parameters}"
    );
}

/// The random part is drawn from the WHOLE alphabet and never repeats: over a batch of
/// mints every one of the 32 characters shows up, and no two ids are equal.
#[tokio::test]
async fn minted_ids_span_the_whole_alphabet_and_never_repeat() {
    let router = emulator();

    // 64 portfolios is 832 random characters over a 32-character alphabet: enough that
    // a minting routine using the whole alphabet shows every character, and few enough
    // to stay fast. The routine is deterministic, so this does not vary between runs.
    const BATCH: usize = 64;
    let mut ids: Vec<String> = Vec::with_capacity(BATCH);
    for row in 0..BATCH {
        let case = format!("portfolio {row}");
        let id = create_portfolio(
            &router,
            &format!("batch-{row}"),
            "acme",
            &[],
            &format!("tok-batch-{row}"),
        )
        .await;
        assert_minted_id(&case, "port", &id);
        assert!(
            !ids.contains(&id),
            "case {case:?}: the id {id:?} was already minted for another portfolio"
        );
        ids.push(id);
    }

    let unseen: Vec<char> = ID_ALPHABET
        .chars()
        .filter(|c| !ids.iter().any(|id| id["port-".len()..].contains(*c)))
        .collect();
    assert!(
        unseen.is_empty(),
        "case \"a batch of {BATCH} ids\": the characters {unseen:?} never appear, so the minted \
         ids do not span the alphabet {ID_ALPHABET:?}; got {ids:?}"
    );
}
