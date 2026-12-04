// SPDX-License-Identifier: CC0-1.0

//! `AssociateServiceActionWithProvisioningArtifact` and its two companions over the wire,
//! driven as awsJson1_1 requests through the same `MultiServiceRouter` the production
//! emulator mounts.
//!
//! The rule under test: associating a self-service action with a provisioning artifact
//! stores the (product, version, action) triple, so
//! `ListServiceActionsForProvisioningArtifact` reports exactly the actions that version
//! carries and no other version's; a triple already stored is the modelled
//! `DuplicateResourceException`; a product, version or action this account does not hold
//! is `ResourceNotFoundException`; a version past the per-version quota is
//! `LimitExceededException`;
//! `DisassociateServiceActionFromProvisioningArtifact` removes exactly that one triple;
//! and an action a version still carries cannot be deleted.
//!
//! Each row varies what the rule generalises over: how many actions one version carries,
//! how many versions one action reaches, which half of the pair is wrong, the page size a
//! list is asked for, and the definition the stored action carries. Every assertion is
//! about STORED state: a reported action is compared against the summary
//! `DescribeServiceAction` reports for it, never against the body of the request that made
//! the association.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_servicecatalog_aws242servicecatalogservice::state::MAX_SERVICE_ACTIONS_PER_PROVISIONING_ARTIFACT;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_product, emulator, error_code, first_provisioning_artifact_id, message,
};

/// `case` as an `IdempotencyToken`: the modelled pattern is
/// `^[a-zA-Z0-9][a-zA-Z0-9_-]*$`, which a prose case name is not.
fn token(case: &str) -> String {
    case.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// One self-service action every case seeds: its name and its definition. The definition
/// keys are the modelled `ServiceActionDefinitionKey` values
/// (`smithy_query query="shape" shape="ServiceActionDefinitionKey"`: Name, Version,
/// AssumeRole, Parameters).
struct ActionSeed {
    name: &'static str,
    definition: &'static [(&'static str, &'static str)],
}

/// The seeded actions: the smallest definition, one carrying every definition key, and
/// one named with the underscores and digits the modelled `ServiceActionName` pattern
/// admits, so the rows span the stored record's shape as well as the association itself.
const ACTIONS: [ActionSeed; 4] = [
    ActionSeed {
        name: "RestartInstance",
        definition: &[("Name", "AWS-RestartEC2Instance")],
    },
    ActionSeed {
        name: "StopInstance",
        definition: &[("Name", "AWS-StopEC2Instance"), ("Version", "3")],
    },
    ActionSeed {
        name: "Restart.Instance_v2-1",
        definition: &[
            ("Name", "AWS-RestartEC2Instance"),
            ("Version", "1"),
            ("AssumeRole", "arn:aws:iam::000000000000:role/SCRole"),
            ("Parameters", "[{\"Name\":\"InstanceId\",\"Type\":\"TARGET\"}]"),
        ],
    },
    ActionSeed {
        name: "action_0123456789",
        definition: &[("Name", "AWS-StartEC2Instance"), ("Version", "2")],
    },
];

/// Create one self-service action and answer the id the service minted.
async fn create_service_action(
    router: &MultiServiceRouter,
    name: &str,
    definition: &[(&str, &str)],
) -> String {
    let definition: serde_json::Map<String, Value> = definition
        .iter()
        .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
        .collect();
    let (status, created) = call(
        router,
        "CreateServiceAction",
        &json!({
            "Name": name,
            "DefinitionType": "SSM_AUTOMATION",
            "Definition": definition,
            "IdempotencyToken": token(name),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "seed CreateServiceAction({name:?}): expected 200, got {status} with {created}"
    );
    created["ServiceActionDetail"]["ServiceActionSummary"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("seed CreateServiceAction({name:?}): no Id in {created}"))
        .to_string()
}

/// Seed every action in [`ACTIONS`] and answer their ids in table order.
async fn seed_actions(router: &MultiServiceRouter) -> Vec<String> {
    let mut ids = Vec::new();
    for seed in &ACTIONS {
        ids.push(create_service_action(router, seed.name, seed.definition).await);
    }
    ids
}

/// One product and the id of the single version `CreateProduct` minted for it — the pair
/// an association is addressed by.
struct Version {
    product_id: String,
    provisioning_artifact_id: String,
}

/// Seed one product and answer it with its first version.
async fn seed_version(router: &MultiServiceRouter, name: &str) -> Version {
    let product_id = create_product(router, name, &token(name)).await;
    let provisioning_artifact_id = first_provisioning_artifact_id(router, &product_id).await;
    Version {
        product_id,
        provisioning_artifact_id,
    }
}

/// Associate one action with one version, expecting the call to be served.
async fn associate(router: &MultiServiceRouter, case: &str, version: &Version, action_id: &str) {
    let (status, body) = call(
        router,
        "AssociateServiceActionWithProvisioningArtifact",
        &json!({
            "ProductId": version.product_id,
            "ProvisioningArtifactId": version.provisioning_artifact_id,
            "ServiceActionId": action_id,
            "IdempotencyToken": token(case),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: AssociateServiceActionWithProvisioningArtifact({}, {}, {action_id}): \
         expected 200, got {status} with {body}",
        version.product_id, version.provisioning_artifact_id
    );
}

/// One page of `ListServiceActionsForProvisioningArtifact`: the summaries it reported and
/// the cursor it handed back, if any.
struct Page {
    summaries: Vec<Value>,
    next_page_token: Option<String>,
}

/// Read one page of the actions `version` carries, asking for `page_size` items (0 asks
/// for no caller-imposed bound, the modelled default) and resuming at `page_token`.
async fn list_page(
    router: &MultiServiceRouter,
    case: &str,
    version: &Version,
    page_size: u32,
    page_token: Option<&str>,
) -> Page {
    let mut request = json!({
        "ProductId": version.product_id,
        "ProvisioningArtifactId": version.provisioning_artifact_id,
    });
    if page_size > 0 {
        request["PageSize"] = json!(page_size);
    }
    if let Some(page_token) = page_token {
        request["PageToken"] = json!(page_token);
    }
    let (status, body) = call(
        router,
        "ListServiceActionsForProvisioningArtifact",
        &request,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListServiceActionsForProvisioningArtifact({}, {}), got \
         {status} with {body}",
        version.product_id, version.provisioning_artifact_id
    );
    Page {
        summaries: body["ServiceActionSummaries"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: no ServiceActionSummaries list in {body}")
            })
            .clone(),
        next_page_token: body["NextPageToken"].as_str().map(str::to_string),
    }
}

/// Every action `version` carries, walked over as many pages as the cursor hands back.
async fn listed_summaries(
    router: &MultiServiceRouter,
    case: &str,
    version: &Version,
    page_size: u32,
) -> Vec<Value> {
    let mut summaries = Vec::new();
    let mut page_token: Option<String> = None;
    // One more walk than the set can hold is enough for any page size: a cursor that
    // did not advance would be caught here rather than looping forever.
    for _ in 0..=MAX_SERVICE_ACTIONS_PER_PROVISIONING_ARTIFACT {
        let page = list_page(router, case, version, page_size, page_token.as_deref()).await;
        summaries.extend(page.summaries);
        match page.next_page_token {
            Some(next) => page_token = Some(next),
            None => return summaries,
        }
    }
    panic!(
        "case {case:?}: the page cursor never ran out; collected {} summaries",
        summaries.len()
    )
}

/// The ids in a list of reported `ServiceActionSummary` objects.
fn reported_ids(case: &str, summaries: &[Value]) -> BTreeSet<String> {
    summaries
        .iter()
        .map(|summary| {
            summary["Id"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a summary has no Id: {summary}"))
                .to_string()
        })
        .collect()
}

/// The summary `DescribeServiceAction` reports for `action_id` — the stored record every
/// reader of an association must agree with.
async fn described_summary(router: &MultiServiceRouter, case: &str, action_id: &str) -> Value {
    let (status, body) = call(router, "DescribeServiceAction", &json!({"Id": action_id})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from DescribeServiceAction({action_id}), got {status} with \
         {body}"
    );
    body["ServiceActionDetail"]["ServiceActionSummary"].clone()
}

/// One association row: how the case is named, and which seeded actions the version
/// carries by index into [`ACTIONS`].
struct AssociationCase {
    case: &'static str,
    actions: &'static [usize],
}

/// The rows: from no association through one to every seeded action, and two rows that
/// share an action (index 0 appears in several), so one action reaching several versions
/// is covered as well as several actions on one version.
const ASSOCIATION_CASES: [AssociationCase; 5] = [
    AssociationCase {
        case: "a version with no action",
        actions: &[],
    },
    AssociationCase {
        case: "a version with one action",
        actions: &[0],
    },
    AssociationCase {
        case: "a version with two actions",
        actions: &[0, 2],
    },
    AssociationCase {
        case: "a version with every seeded action",
        actions: &[0, 1, 2, 3],
    },
    AssociationCase {
        case: "a version with the last seeded action only",
        actions: &[3],
    },
];

#[tokio::test]
async fn a_versions_listed_actions_are_its_stored_associations() {
    let router = emulator();
    let action_ids = seed_actions(&router).await;

    for case in &ASSOCIATION_CASES {
        let version = seed_version(&router, case.case).await;

        // Before any association, the version reports no action at all: a reader that
        // answered one here would not be reading stored state.
        let before = listed_summaries(&router, case.case, &version, 0).await;
        assert!(
            before.is_empty(),
            "case {:?}: a version with no association must report no action, got {before:?}",
            case.case
        );

        for index in case.actions {
            associate(&router, case.case, &version, &action_ids[*index]).await;
        }

        let expected: BTreeSet<String> = case
            .actions
            .iter()
            .map(|index| action_ids[*index].clone())
            .collect();
        let listed = listed_summaries(&router, case.case, &version, 0).await;
        assert_eq!(
            reported_ids(case.case, &listed),
            expected,
            "case {:?}: expected exactly the associated actions {expected:?}, got {listed:?}",
            case.case
        );

        // Each reported entry is the action's own stored summary: an association reports
        // the record, not a copy of the request that made it.
        for summary in &listed {
            let id = summary["Id"].as_str().unwrap_or_default();
            let stored = described_summary(&router, case.case, id).await;
            assert_eq!(
                *summary, stored,
                "case {:?}: the listed action must be the stored one {stored}, got {summary}",
                case.case
            );
        }
    }
}

#[tokio::test]
async fn one_action_reaches_every_version_it_is_associated_with() {
    let router = emulator();
    let action_id = create_service_action(&router, "RestartInstance", &[("Name", "AWS-Restart")]).await;
    let other_id = create_service_action(&router, "StopInstance", &[("Name", "AWS-Stop")]).await;
    let first = seed_version(&router, "shared-first").await;
    let second = seed_version(&router, "shared-second").await;

    // An action is not consumed by an association: associating one with a second version
    // leaves the first association standing, and each version reports only its own.
    associate(&router, "shared: first version", &first, &action_id).await;
    associate(&router, "shared: second version", &second, &action_id).await;
    associate(&router, "shared: second version other", &second, &other_id).await;

    for (case, version, expected) in [
        (
            "shared: first version",
            &first,
            BTreeSet::from([action_id.clone()]),
        ),
        (
            "shared: second version",
            &second,
            BTreeSet::from([action_id.clone(), other_id.clone()]),
        ),
    ] {
        let listed = listed_summaries(&router, case, version, 0).await;
        assert_eq!(
            reported_ids(case, &listed),
            expected,
            "case {case:?}: expected {expected:?}, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn every_page_size_walks_the_same_set_once() {
    let router = emulator();
    let action_ids = seed_actions(&router).await;
    let version = seed_version(&router, "paged").await;
    for (index, action_id) in action_ids.iter().enumerate() {
        associate(&router, &format!("paged-{index}"), &version, action_id).await;
    }
    let expected: BTreeSet<String> = action_ids.iter().cloned().collect();

    // Rows: the modelled default (0, no caller-imposed bound), one item a page, a page
    // that divides the set, a page that does not, the set's own size, and the modelled
    // maximum `PageSize` (`smithy_query query="operation"
    // operation="ListServiceActionsForProvisioningArtifact"`: range 0..20) — every page
    // size reports each action exactly once.
    for page_size in [0u32, 1, 2, 3, 4, 20] {
        let case = format!("PageSize {page_size}");
        let listed = listed_summaries(&router, &case, &version, page_size).await;
        assert_eq!(
            listed.len(),
            action_ids.len(),
            "case {case:?}: expected each action once over the whole walk, got {listed:?}"
        );
        assert_eq!(
            reported_ids(&case, &listed),
            expected,
            "case {case:?}: expected {expected:?}, got {listed:?}"
        );
    }

    // A page size smaller than the set hands back a cursor; one that covers it does not.
    let first = list_page(&router, "cursor: partial page", &version, 1, None).await;
    assert_eq!(
        first.summaries.len(),
        1,
        "case \"cursor: partial page\": PageSize 1 must report one action, got {:?}",
        first.summaries
    );
    assert!(
        first.next_page_token.is_some(),
        "case \"cursor: partial page\": a page that left actions behind must hand back a cursor"
    );
    let whole = list_page(&router, "cursor: whole set", &version, 20, None).await;
    assert!(
        whole.next_page_token.is_none(),
        "case \"cursor: whole set\": a page covering the set must hand back no cursor, got {:?}",
        whole.next_page_token
    );
}

#[tokio::test]
async fn a_page_token_this_service_did_not_mint_is_refused() {
    let router = emulator();
    let version = seed_version(&router, "bad-token").await;

    // Rows: a token that is not hex at all, hex that decodes to bytes no id could be,
    // and a value that looks like an id rather than the opaque cursor the service mints.
    for (case, page_token) in [
        ("not a cursor", "not-a-token"),
        ("hex of a value no id admits", "2f2f2f"),
        ("a raw id instead of a cursor", "act-abcdefghijklm"),
    ] {
        let (status, refused) = call(
            &router,
            "ListServiceActionsForProvisioningArtifact",
            &json!({
                "ProductId": version.product_id,
                "ProvisioningArtifactId": version.provisioning_artifact_id,
                "PageToken": page_token,
            }),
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
    }
}

#[tokio::test]
async fn associating_a_stored_triple_again_is_the_duplicate() {
    let router = emulator();
    let action_ids = seed_actions(&router).await;
    let version = seed_version(&router, "duplicate").await;
    associate(&router, "duplicate", &version, &action_ids[0]).await;

    let (status, refused) = call(
        &router,
        "AssociateServiceActionWithProvisioningArtifact",
        &json!({
            "ProductId": version.product_id,
            "ProvisioningArtifactId": version.provisioning_artifact_id,
            "ServiceActionId": action_ids[0],
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"duplicate\": a triple already stored must be refused, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "DuplicateResourceException",
        "case \"duplicate\": expected DuplicateResourceException, got {refused}"
    );

    // The refusal changed nothing, and another action still associates.
    associate(&router, "duplicate: another action", &version, &action_ids[1]).await;
    let listed = listed_summaries(&router, "duplicate", &version, 0).await;
    assert_eq!(
        reported_ids("duplicate", &listed),
        BTreeSet::from([action_ids[0].clone(), action_ids[1].clone()]),
        "case \"duplicate\": expected both actions once each, got {listed:?}"
    );
}

#[tokio::test]
async fn an_unknown_product_version_or_action_is_not_found() {
    let router = emulator();
    let action_ids = seed_actions(&router).await;
    let version = seed_version(&router, "not-found").await;
    let other = seed_version(&router, "not-found-other").await;

    // Rows: each of the three ids in turn naming nothing stored; a well-formed id of the
    // WRONG kind in each position; and — the row that proves the association is
    // addressed by the PAIR — one product with another product's version id.
    let cases: [(&str, &str, &str, &str); 7] = [
        (
            "unknown product",
            "prod-zzzzzzzzzzzzz",
            version.provisioning_artifact_id.as_str(),
            action_ids[0].as_str(),
        ),
        (
            "unknown version",
            version.product_id.as_str(),
            "pa-zzzzzzzzzzzzz",
            action_ids[0].as_str(),
        ),
        (
            "unknown action",
            version.product_id.as_str(),
            version.provisioning_artifact_id.as_str(),
            "act-zzzzzzzzzzzzz",
        ),
        (
            "another product's version",
            version.product_id.as_str(),
            other.provisioning_artifact_id.as_str(),
            action_ids[0].as_str(),
        ),
        (
            "an action id as the product",
            action_ids[0].as_str(),
            version.provisioning_artifact_id.as_str(),
            action_ids[0].as_str(),
        ),
        (
            "a product id as the version",
            version.product_id.as_str(),
            version.product_id.as_str(),
            action_ids[0].as_str(),
        ),
        (
            "a version id as the action",
            version.product_id.as_str(),
            version.provisioning_artifact_id.as_str(),
            version.provisioning_artifact_id.as_str(),
        ),
    ];

    for (case, product_id, provisioning_artifact_id, service_action_id) in cases {
        for operation in [
            "AssociateServiceActionWithProvisioningArtifact",
            "DisassociateServiceActionFromProvisioningArtifact",
        ] {
            let (status, refused) = call(
                &router,
                operation,
                &json!({
                    "ProductId": product_id,
                    "ProvisioningArtifactId": provisioning_artifact_id,
                    "ServiceActionId": service_action_id,
                }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected a 400 refusal from {operation}, got {status} with \
                 {refused}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceNotFoundException",
                "case {case:?}: expected ResourceNotFoundException from {operation}, got {refused}"
            );
        }
    }

    // The read refuses an unknown product or version the same way.
    for (case, product_id, provisioning_artifact_id) in [
        (
            "list an unknown product",
            "prod-zzzzzzzzzzzzz",
            version.provisioning_artifact_id.as_str(),
        ),
        (
            "list an unknown version",
            version.product_id.as_str(),
            "pa-zzzzzzzzzzzzz",
        ),
    ] {
        let (status, refused) = call(
            &router,
            "ListServiceActionsForProvisioningArtifact",
            &json!({
                "ProductId": product_id,
                "ProvisioningArtifactId": provisioning_artifact_id,
            }),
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
    }

    // Nothing above was stored: both seeded versions still report no action.
    for (case, version) in [
        ("nothing stored on the version", &version),
        ("nothing stored on the other version", &other),
    ] {
        let listed = listed_summaries(&router, case, version, 0).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: a refused association must store nothing, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn a_version_takes_actions_up_to_the_quota_and_no_more() {
    let router = emulator();
    let version = seed_version(&router, "quota").await;

    // Every association up to the quota the emulator enforces is stored, and the first
    // one past it is refused: the bound itself and the first value outside it.
    let mut associated = BTreeSet::new();
    for index in 0..MAX_SERVICE_ACTIONS_PER_PROVISIONING_ARTIFACT {
        let action_id = create_service_action(
            &router,
            &format!("QuotaAction{index}"),
            &[("Name", "AWS-RestartEC2Instance")],
        )
        .await;
        associate(&router, "within the quota", &version, &action_id).await;
        associated.insert(action_id);
    }

    let one_too_many = create_service_action(
        &router,
        "QuotaActionOneTooMany",
        &[("Name", "AWS-RestartEC2Instance")],
    )
    .await;
    let (status, refused) = call(
        &router,
        "AssociateServiceActionWithProvisioningArtifact",
        &json!({
            "ProductId": version.product_id,
            "ProvisioningArtifactId": version.provisioning_artifact_id,
            "ServiceActionId": one_too_many,
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"past the quota\": expected a 400 refusal, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "LimitExceededException",
        "case \"past the quota\": expected LimitExceededException, got {refused}"
    );

    let listed = listed_summaries(&router, "past the quota", &version, 0).await;
    assert_eq!(
        reported_ids("past the quota", &listed),
        associated,
        "case \"past the quota\": the refused association must store nothing, got {listed:?}"
    );
}

#[tokio::test]
async fn disassociating_removes_exactly_the_one_triple() {
    let router = emulator();
    let action_ids = seed_actions(&router).await;
    let kept = seed_version(&router, "disassociate-kept").await;
    let version = seed_version(&router, "disassociate").await;
    for (index, action_id) in action_ids.iter().enumerate() {
        associate(&router, &format!("disassociate-{index}"), &version, action_id).await;
    }
    // The same action on a second version, which this call must leave alone.
    associate(&router, "disassociate-kept", &kept, &action_ids[0]).await;

    let (status, body) = call(
        &router,
        "DisassociateServiceActionFromProvisioningArtifact",
        &json!({
            "ProductId": version.product_id,
            "ProvisioningArtifactId": version.provisioning_artifact_id,
            "ServiceActionId": action_ids[0],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"disassociate\": expected 200, got {status} with {body}"
    );

    let expected: BTreeSet<String> = action_ids[1..].iter().cloned().collect();
    let listed = listed_summaries(&router, "disassociate", &version, 0).await;
    assert_eq!(
        reported_ids("disassociate", &listed),
        expected,
        "case \"disassociate\": expected the remaining actions {expected:?}, got {listed:?}"
    );

    let listed = listed_summaries(&router, "disassociate-kept", &kept, 0).await;
    assert_eq!(
        reported_ids("disassociate-kept", &listed),
        BTreeSet::from([action_ids[0].clone()]),
        "case \"disassociate-kept\": another version's association must survive, got {listed:?}"
    );

    // The pair is gone, so removing it again finds no association to remove.
    let (status, refused) = call(
        &router,
        "DisassociateServiceActionFromProvisioningArtifact",
        &json!({
            "ProductId": version.product_id,
            "ProvisioningArtifactId": version.provisioning_artifact_id,
            "ServiceActionId": action_ids[0],
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"disassociate twice\": expected a 400 refusal, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ResourceNotFoundException",
        "case \"disassociate twice\": expected ResourceNotFoundException, got {refused}"
    );

    // The association can be made again: a disassociate frees the pair rather than
    // blocking it.
    associate(&router, "disassociate then associate", &version, &action_ids[0]).await;
    let listed = listed_summaries(&router, "disassociate then associate", &version, 0).await;
    assert_eq!(
        reported_ids("disassociate then associate", &listed),
        action_ids.iter().cloned().collect::<BTreeSet<String>>(),
        "case \"disassociate then associate\": expected every action again, got {listed:?}"
    );
}

#[tokio::test]
async fn an_action_a_version_carries_cannot_be_deleted() {
    let router = emulator();
    let held_id = create_service_action(&router, "HeldAction", &[("Name", "AWS-Restart")]).await;
    let free_id = create_service_action(&router, "FreeAction", &[("Name", "AWS-Stop")]).await;
    let version = seed_version(&router, "in-use").await;
    associate(&router, "in use", &version, &held_id).await;

    let (status, refused) = call(&router, "DeleteServiceAction", &json!({"Id": held_id})).await;
    assert_eq!(
        status, 400,
        "case \"in use\": an action a version carries must not be deleted, got {status} with \
         {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ResourceInUseException",
        "case \"in use\": expected ResourceInUseException, got {refused}"
    );
    assert!(
        message(&refused).contains(&held_id),
        "case \"in use\": the refusal must name the action it refused, got {}",
        message(&refused)
    );

    // The refused delete left both the action and its association in place.
    let listed = listed_summaries(&router, "in use", &version, 0).await;
    assert_eq!(
        reported_ids("in use", &listed),
        BTreeSet::from([held_id.clone()]),
        "case \"in use\": the association must survive a refused delete, got {listed:?}"
    );

    // An action no version carries is deleted as before.
    let (status, deleted) = call(&router, "DeleteServiceAction", &json!({"Id": free_id})).await;
    assert_eq!(
        status, 200,
        "case \"not in use\": expected 200 from DeleteServiceAction({free_id}), got {status} with \
         {deleted}"
    );

    // Once the association is released, so is the action.
    let (status, body) = call(
        &router,
        "DisassociateServiceActionFromProvisioningArtifact",
        &json!({
            "ProductId": version.product_id,
            "ProvisioningArtifactId": version.provisioning_artifact_id,
            "ServiceActionId": held_id,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"released\": expected 200 from the disassociate, got {status} with {body}"
    );
    let (status, deleted) = call(&router, "DeleteServiceAction", &json!({"Id": held_id})).await;
    assert_eq!(
        status, 200,
        "case \"released\": expected 200 from DeleteServiceAction({held_id}), got {status} with \
         {deleted}"
    );
}

#[tokio::test]
async fn listing_a_versions_actions_does_not_change_them() {
    let router = emulator();
    let action_id = create_service_action(&router, "ReadAction", &[("Name", "AWS-Restart")]).await;
    let version = seed_version(&router, "repeated-read").await;
    associate(&router, "repeated read", &version, &action_id).await;

    let first = listed_summaries(&router, "repeated read", &version, 0).await;
    let second = listed_summaries(&router, "repeated read", &version, 0).await;
    assert_eq!(
        first, second,
        "case \"repeated read\": a read must not change what the next caller sees: {first:?} then \
         {second:?}"
    );
}
