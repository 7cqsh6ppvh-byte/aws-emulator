// SPDX-License-Identifier: CC0-1.0

//! What the extension-publisher registration a caller MAKES opens, end to end over the
//! awsQuery wire.
//!
//! The rule every case here holds the service to: **the publisher registration the gated
//! operations read is the one the ACCOUNT holds — the record `RegisterPublisher` writes — so
//! an account that holds one is not refused by the gate at all: each gated operation resolves
//! the extension the request names and answers the outcome that SUBJECT is owed, the
//! registry's modelled `TypeNotFoundException` (404) `The type '<TypeName>' cannot be found.`
//! for a name no registry holds among them. An account that holds none is refused at the
//! gate.**
//!
//! That is the other side of `test_type_publisher_gate.rs`, which holds the refusal and its
//! position ahead of the registry: this suite holds that the gate has an OPEN branch, that the
//! registration a caller makes is what opens it, and that what lies behind it is the registry's
//! own answer rather than a second refusal — the answer a caller following the gate's own
//! remediation (`RegisterPublisher`) is owed.
//!
//! The table spans what the rule generalises over: both publisher-gated operations (`TestType`
//! and `PublishType`), and extension names spanning what the modelled `TypeName` admits —
//! both published length bounds, a name bearing digits, the optional `::MODULE` suffix, each
//! under a different `RegistryType` (`publisher_gate_scope.rs`, so both sides of the gate are
//! held to ONE set of names). Every row is driven twice, before the registration and after
//! it, so the registration is the only difference between the two answers.
//!
//! Which ACCOUNT an emulator stands for decides whether that registration is there before any
//! call: the registration and the Marketplace-seller enrollment behind it are made outside
//! this API (`state::publisher`), and this store stands for an account that never made them
//! until a call does — `state::publisher::MARKETPLACE_SELLER_ENV` is the one knob over the
//! enrollment half.
//!
//! Every call goes through the real request path (form-encoded body in, XML envelope out), so
//! what is asserted is what a client sees.

use service_com_amazonaws_cloudformation_cloudformation::state::publisher::{
    identity_provider, publisher_status,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::extension_registry::router_with_registry;
use crate::publish_type::{not_a_verified_publisher, publish_type, NOT_FOUND_IN_YOUR_ACCOUNT};
use crate::publisher_gate_scope::{unregistered, Unregistered};
use crate::stack_lifecycle::{call, member, xml_text};
use crate::type_testing::{assert_not_found, assert_registry_refusal, test_type, NOT_A_PUBLISHER};

/// Register this account as an extension publisher through the wire that writes the record,
/// and answer the id the registration was assigned — the record every gated call below reads.
async fn register_publisher(router: &MultiServiceRouter, case: &str) -> String {
    let (status_code, body) = call(
        router,
        "RegisterPublisher",
        &[member("AcceptTermsAndConditions", "true")],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected the registration served, got {status_code} {body}"
    );
    xml_text(&body, "PublisherId")
        .unwrap_or_else(|| panic!("case {case:?}: expected a PublisherId, got {body}"))
}

/// The registration this account holds, as `DescribePublisher` reports it.
async fn described_publisher_id(router: &MultiServiceRouter, case: &str) -> String {
    let (status_code, body) = call(router, "DescribePublisher", &[]).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected the account's own registration readable, got {status_code} \
         {body}"
    );
    for (member_name, expected) in [
        // "Currently, all registered publishers are verified", and a registration that
        // supplied no source-control connection was verified through the account's own Amazon
        // Web Services Marketplace account.
        ("PublisherStatus", publisher_status::VERIFIED),
        ("IdentityProvider", identity_provider::AWS_MARKETPLACE),
    ] {
        let reported = xml_text(&body, member_name);
        assert_eq!(
            reported.as_deref(),
            Some(expected),
            "case {case:?}: expected {member_name} {expected:?}, got {reported:?}"
        );
    }
    let publisher_id = xml_text(&body, "PublisherId")
        .unwrap_or_else(|| panic!("case {case:?}: expected a PublisherId, got {body}"));
    // The modelled `PublisherId`: `@length(1..40)` and `@pattern("^[0-9a-zA-Z]{12,40}$")`
    // (`smithy_query(query="operation", operation="DescribePublisher")`).
    let length = publisher_id.chars().count();
    assert!(
        (12..=40).contains(&length) && publisher_id.chars().all(|c| c.is_ascii_alphanumeric()),
        "case {case:?}: expected a modelled PublisherId, got {publisher_id:?}"
    );
    publisher_id
}

/// The registration is the only difference between the gate's refusal and the registry's own
/// answer: the same request, over the same names, is refused while the account holds none and
/// answered what its identifier is owed once it holds one.
#[tokio::test]
async fn a_registered_publisher_is_served_the_outcome_its_extension_is_owed() {
    let (router, _engine) = router_with_registry();

    // Before the registration: every row is refused for the CALLER, which is the gate
    // `test_type_publisher_gate.rs` is the table for.
    let refused_publication = not_a_verified_publisher();
    for Unregistered {
        case,
        type_kind,
        type_name,
    } in unregistered()
    {
        let identified = [("Type", type_kind), ("TypeName", type_name.as_str())];
        let (status_code, body) = test_type(&router, &identified).await;
        assert_registry_refusal(case, status_code, &body, NOT_A_PUBLISHER);
        let (status_code, body) = publish_type(&router, &identified).await;
        assert_registry_refusal(case, status_code, &body, &refused_publication);
    }

    // The registration a caller makes, which is what the gate's own refusal asks for, and the
    // read of it that reports the record it wrote.
    let registered = register_publisher(&router, "registering as a publisher").await;
    assert_eq!(
        described_publisher_id(&router, "a read of the registration just made").await,
        registered,
        "expected the read to report the id the registration was assigned"
    );

    // After it: each row reaches its SUBJECT. An extension no registry holds is the registry's
    // modelled 404 on the gated read, and the publication's own not-registered sentence on the
    // gated write — neither of them the caller refusal above.
    for Unregistered {
        case,
        type_kind,
        type_name,
    } in unregistered()
    {
        let identified = [("Type", type_kind), ("TypeName", type_name.as_str())];
        let (status_code, body) = test_type(&router, &identified).await;
        assert_not_found(case, status_code, &body, &type_name);
        let (status_code, body) = publish_type(&router, &identified).await;
        assert_registry_refusal(case, status_code, &body, NOT_FOUND_IN_YOUR_ACCOUNT);
    }
}

/// The registration is the ACCOUNT's and the operation is `@idempotent`: registering again
/// answers the id the account already has rather than a second one, so a caller that follows
/// the gate's remediation twice is not given two identities.
#[tokio::test]
async fn registering_again_answers_the_id_the_account_already_holds() {
    let (router, _engine) = router_with_registry();

    let case = "a repeated registration";
    let first = register_publisher(&router, case).await;
    let second = register_publisher(&router, case).await;
    assert_eq!(
        second, first,
        "case {case:?}: expected the id the account already holds, got {second:?}"
    );
    assert_eq!(
        described_publisher_id(&router, case).await,
        first,
        "case {case:?}: expected the account to hold one id"
    );
}
