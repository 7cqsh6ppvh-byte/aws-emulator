// SPDX-License-Identifier: CC0-1.0

//! Wire-envelope probes for the PartnerCentral Revenue Measurement emulator.
//!
//! These assert what every request to this service gets back regardless of
//! which operation it names: the `rpcv2Cbor` envelope on a success, a MODELLED
//! refusal rather than the scaffold's HTTP 501 `NotImplemented` (and never an
//! empty 200), and a 404 for an operation this service does not model.
//!
//! Every request goes through the crate's one `rpcv2Cbor` client
//! (`crate::prm_calls`) and the generated schema serializer, the same path a
//! client built from this project's types takes. The probe that names an
//! operation this service does not model has no input schema of its own, so it
//! carries a body serialized from a modelled input: the request never reaches a
//! handler, and what is asserted is the routing refusal.

use service_com_amazonaws_partnercentralrevenuemeasurement_partnercentralrevenuemeasurement as prm;

use crate::prm_calls::{share_arn, Answer, Emulator};
use prm::ops::types::{
    CreateMarketplaceRevenueShareInput, GetRevenueAttributionAllocationsTaskInput,
    ListTagsForResourceInput, MarketplaceRevenueShareProductEntry,
    CREATE_MARKETPLACE_REVENUE_SHARE_INPUT_SCHEMA,
    GET_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA, LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
};

/// A create body for a product this service accepts.
fn create_share_input() -> CreateMarketplaceRevenueShareInput {
    CreateMarketplaceRevenueShareInput {
        catalog: "AWS".to_string(),
        products: vec![MarketplaceRevenueShareProductEntry {
            product_id: "prod-abc1234567890".to_string(),
            accounts: None,
        }],
        ..Default::default()
    }
}

#[tokio::test]
async fn a_success_carries_the_rpcv2_cbor_envelope() {
    let emulator = Emulator::new();
    let answer = emulator
        .call(
            "CreateMarketplaceRevenueShare",
            CREATE_MARKETPLACE_REVENUE_SHARE_INPUT_SCHEMA,
            &create_share_input(),
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "expected the create to succeed, got {} with body {}",
        answer.status,
        answer.render()
    );
    // The two response headers the protocol requires, and a body that really is
    // a CBOR map.
    answer.decodable_cbor("the create");
}

/// One row per operation that used to carry the scaffold header, with a body
/// that satisfies every modelled constraint — so the answer comes from the
/// handler and not from the boundary validator.
///
/// The rule: every operation this service binds answers out of its own state, so
/// none of them answers the scaffold's HTTP 501 `NotImplemented` any more. Each
/// row names a resource the store does not hold, which is the modelled 404 —
/// a refusal a client can branch on, where 501 says "nobody has written this".
#[tokio::test]
async fn no_operation_answers_the_scaffold_501() {
    let emulator = Emulator::new();
    let share = share_arn("AWS", "mrs-abc1234567890");
    let answers: Vec<(&str, Answer)> = vec![
        (
            "ListTagsForResource",
            emulator
                .call(
                    "ListTagsForResource",
                    LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
                    &ListTagsForResourceInput {
                        resource_arn: share.clone(),
                    },
                )
                .await,
        ),
        (
            "GetRevenueAttributionAllocationsTask",
            emulator
                .call(
                    "GetRevenueAttributionAllocationsTask",
                    GET_REVENUE_ATTRIBUTION_ALLOCATIONS_TASK_INPUT_SCHEMA,
                    &GetRevenueAttributionAllocationsTaskInput {
                        catalog: "AWS".to_string(),
                        revenue_attribution_identifier: "ra-abc1234567890".to_string(),
                    },
                )
                .await,
        ),
    ];
    for (operation, answer) in answers {
        assert_eq!(
            answer.status, 404,
            "case {operation:?}: expected the modelled 404 for a resource the store does not \
             hold, got {} with body {}",
            answer.status,
            answer.render()
        );
        assert!(
            answer.mentions("ResourceNotFoundException") && !answer.mentions("NotImplemented"),
            "case {operation:?}: expected the modelled ResourceNotFoundException and no scaffold \
             signal, got {}",
            answer.render()
        );
    }
}

#[tokio::test]
async fn an_operation_the_model_does_not_declare_is_not_found() {
    let emulator = Emulator::new();
    // The body is a legal `rpcv2Cbor` map; what is asserted is that routing
    // refuses the operation name before any handler sees it.
    let answer = emulator
        .call(
            "DeleteMarketplaceRevenueShare",
            CREATE_MARKETPLACE_REVENUE_SHARE_INPUT_SCHEMA,
            &create_share_input(),
        )
        .await;
    assert_eq!(
        answer.status, 404,
        "expected HTTP 404 for an operation the model does not declare, got {} with body {}",
        answer.status,
        answer.render()
    );
}
