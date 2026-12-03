// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH member `AssociateResolverQueryLogConfig` resolves
//! first, and the class each unresolvable member is refused under.
//!
//! The rule under test: the associate resolves the VPC the association would be
//! made IN (`ResourceId`, "the ID of an Amazon VPC that you want this query
//! logging configuration to log queries for") BEFORE the configuration it would
//! be made FOR (`ResolverQueryLogConfigId`), because the VPC is the member
//! ANOTHER service's inventory owns — so
//!
//! * an id the account's Amazon EC2 inventory holds no VPC under is refused as
//!   `InvalidParameterException`, in the sentence that inventory words for the
//!   id the request sent, whatever the configuration id names, exactly as
//!   `AssociateResolverRule` refuses a `VPCId` it cannot resolve; and
//! * only once the VPC resolves is a `ResolverQueryLogConfigId` this service
//!   holds no configuration under refused, as the resource the caller cannot
//!   address (`ResourceNotFoundException`, that fault's coded sentence closed
//!   with the trace clause of the request, and the type of the missing
//!   resource) — the one class and body every other operation that resolves
//!   this id reports it as.
//!
//! Both classes are HTTP 400 under awsJson1_1, and the model
//! (`smithy_query(query="operation",operation="AssociateResolverQueryLogConfig")`)
//! states no message text for either, so the class in `__type` is what tells a
//! caller which of the two members it has to fix. Neither refusal writes
//! anything.
//!
//! The rows differ along what the rule generalises over: which member resolves
//! to nothing (the VPC, the configuration, both), the form and the length of the
//! unresolvable id (Amazon EC2's two published forms, an id of no EC2 form, the
//! form this service mints for a configuration and for an association, and both
//! published bounds of the modelled `ResourceId`'s length 1..64,
//! `smithy_query(query="shape",shape="ResourceId")`), and whether the request
//! carried a tracing header.
//!
//! Every case goes over the wire the service actually speaks (awsJson1_1,
//! `POST /` with `X-Amz-Target: Route53Resolver.<OperationName>`), through the
//! shared [`super::harness`].

use serde_json::{json, Value};

use super::harness::{
    call, call_tracing, emulator, error_type, ok, string_member, traced_message, tracing_chain,
};
use super::resolver_query_log_config_associations::{association, association_count, config_id};

/// A VPC of the account every row that is not about the VPC names.
const HELD_VPC: &str = "vpc-00000000000000031";

/// The sentence a configuration this service holds nothing under is refused
/// with: fixed text behind that fault's own service error code, naming no id.
const CONFIG_GONE_SENTENCE: &str =
    "[RSLVR-01601] The specified query logging configuration doesn't exist.";

/// The modelled resource type a missing query logging configuration is named by.
const CONFIG_RESOURCE_TYPE: &str = "ResolverQueryLogConfig";

/// The `AssociateResolverQueryLogConfig` request naming `config` and `vpc`.
fn associate(config: &str, vpc: &str) -> Value {
    json!({ "ResolverQueryLogConfigId": config, "ResourceId": vpc })
}

/// What Amazon EC2 words for a VPC id its inventory holds nothing under, with
/// the id the REQUEST sent inside it.
fn vpc_gone_sentence(vpc_id: &str) -> String {
    format!("The vpc ID '{vpc_id}' does not exist")
}

/// Ids that name no VPC of the account, spanning the forms and lengths one
/// takes: Amazon EC2's two published forms, an id of no EC2 form, both published
/// bounds of the modelled `ResourceId`'s length 1..64, and an id differing from
/// the held one only by case.
fn unresolvable_vpc_ids() -> Vec<(&'static str, String)> {
    vec![
        ("an EC2 long-form id", "vpc-0123456789abcdef0".to_string()),
        ("an EC2 short-form id", "vpc-0a1b2c3d".to_string()),
        ("an id of no EC2 form", "not-a-vpc-of-this-account".to_string()),
        ("the shortest ResourceId (length 1)", "v".to_string()),
        ("the longest ResourceId (length 64)", "v".repeat(64)),
        (
            "an id differing from a held one only by case",
            HELD_VPC.to_uppercase(),
        ),
    ]
}

/// Ids that name no query logging configuration of this service, spanning the
/// forms and lengths one takes: the form a create mints, the form an associate
/// mints for an association, no Resolver form at all, and both published bounds
/// of the modelled `ResourceId`'s length 1..64.
fn unknown_config_ids() -> Vec<(&'static str, String)> {
    vec![
        (
            "the id form a create mints",
            "rqlc-0123456789abcdef0".to_string(),
        ),
        (
            "the id form an association carries",
            "rqlca-0123456789abcdef0".to_string(),
        ),
        ("no Resolver form at all", "not-a-config-id".to_string()),
        ("the shortest ResourceId (length 1)", "c".to_string()),
        ("the longest ResourceId (length 64)", "c".repeat(64)),
    ]
}

/// A `ResourceId` the account's Amazon EC2 inventory holds no VPC under is
/// refused as an invalid parameter in that inventory's own sentence — whether
/// the configuration the request names is one this service holds or one it does
/// not — and the associate writes nothing.
#[tokio::test]
async fn an_unresolvable_vpc_is_refused_as_an_invalid_parameter_before_the_configuration() {
    let router = emulator();
    router.hold_vpcs([HELD_VPC]);
    // A configuration the store DOES hold, so a row can vary ONLY the VPC, and
    // one it does not, so a row can name neither resource.
    let stored = config_id(&router, "vpc-first").await;
    let unknown_config = "rqlc-0000000000000000";

    for (vpc_case, unknown_vpc) in unresolvable_vpc_ids() {
        for (config_case, config) in [
            ("a configuration the store holds", stored.as_str()),
            ("a configuration the store holds nothing under", unknown_config),
        ] {
            let case = format!("{vpc_case} / {config_case}");
            let (status, parsed) = call(
                &router,
                "AssociateResolverQueryLogConfig",
                associate(config, &unknown_vpc),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status}: {parsed}"
            );
            let answered = error_type(&parsed);
            assert!(
                answered.contains("InvalidParameterException"),
                "case {case:?}: expected InvalidParameterException for the VPC, got \
                 {answered:?}: {parsed}"
            );
            assert!(
                !answered.contains("ResourceNotFoundException"),
                "case {case:?}: the VPC is resolved before the configuration, so the refusal is \
                 not the configuration's missing-resource one, got {answered:?}: {parsed}"
            );
            let message = string_member(&parsed, "Message");
            assert_eq!(
                message,
                vpc_gone_sentence(&unknown_vpc),
                "case {case:?}: expected the inventory's own sentence for the id the request \
                 sent, got {message:?}"
            );
            assert!(
                !message.contains(CONFIG_GONE_SENTENCE),
                "case {case:?}: the refusal must not state the configuration's sentence, got \
                 {message:?}"
            );
        }
    }

    // Nothing was written by any refusal: the stored configuration counts no
    // association and the account holds none.
    assert_eq!(
        association_count(&router, &stored).await,
        0,
        "the stored configuration must count no association after the refusals"
    );
    let listed = ok(&router, "ListResolverQueryLogConfigAssociations", json!({})).await;
    assert_eq!(
        listed.get("TotalCount").and_then(Value::as_i64),
        Some(0),
        "a refused associate must write no association, got {listed}"
    );
}

/// Once the VPC resolves, a `ResolverQueryLogConfigId` this service holds no
/// configuration under is refused as the resource the caller cannot address:
/// `ResourceNotFoundException`, that fault's coded sentence closed with the
/// trace clause of the request, and the type of the missing resource — and
/// nothing is written.
#[tokio::test]
async fn an_unknown_configuration_is_refused_as_a_missing_resource_once_the_vpc_resolves() {
    let router = emulator();
    router.hold_vpcs([HELD_VPC]);
    // A configuration the store DOES hold, so every row is about the one id
    // that resolves to nothing rather than about an empty store.
    let stored = config_id(&router, "config-second").await;

    for (index, (config_case, unknown)) in unknown_config_ids().into_iter().enumerate() {
        assert_ne!(
            unknown, stored,
            "case {config_case:?}: the id must name no stored configuration"
        );
        // Half the rows name their own trace chain and half name none, so the
        // refusal is asserted both where the caller supplies the trace and
        // where the service mints one for the request.
        let chain = (index % 2 == 0).then(|| tracing_chain(700 + u32::try_from(index).expect("a small index")));
        let case = format!(
            "{config_case} / {}",
            if chain.is_some() {
                "a caller naming a chain"
            } else {
                "a caller naming none"
            }
        );
        let (status, parsed) = call_tracing(
            &router,
            "AssociateResolverQueryLogConfig",
            associate(&unknown, HELD_VPC),
            chain.as_ref().map(|(header, _)| header.as_str()),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status}: {parsed}"
        );
        let answered = error_type(&parsed);
        assert!(
            answered.contains("ResourceNotFoundException"),
            "case {case:?}: expected ResourceNotFoundException, got {answered:?}: {parsed}"
        );
        assert_eq!(
            string_member(&parsed, "ResourceType"),
            CONFIG_RESOURCE_TYPE,
            "case {case:?}: expected ResourceType {CONFIG_RESOURCE_TYPE}, got {parsed}"
        );
        let message = string_member(&parsed, "Message");
        let (stated, trace) = traced_message(&message).unwrap_or_else(|| {
            panic!(
                "case {case:?}: the refusal must close with the trace clause of the request, got \
                 {message:?}"
            )
        });
        assert_eq!(
            stated, CONFIG_GONE_SENTENCE,
            "case {case:?}: expected the sentence {CONFIG_GONE_SENTENCE:?}, got {message:?}"
        );
        if let Some((_, root)) = chain.as_ref() {
            assert_eq!(
                trace, *root,
                "case {case:?}: the clause must carry the Root the request named, got {message:?}"
            );
        }
    }

    assert_eq!(
        association_count(&router, &stored).await,
        0,
        "the stored configuration must count no association after the refusals"
    );
}

/// The positive control of both rules: with the VPC held and the configuration
/// stored, the same request is SERVED, and the association it mints reads back
/// through `GetResolverQueryLogConfigAssociation` — so the refusals above are
/// about the ids that resolve to nothing and not about the operation.
#[tokio::test]
async fn an_associate_naming_a_held_vpc_and_a_stored_configuration_is_served() {
    let router = emulator();
    router.hold_vpcs([HELD_VPC]);
    let stored = config_id(&router, "served-pair").await;

    let made = ok(
        &router,
        "AssociateResolverQueryLogConfig",
        associate(&stored, HELD_VPC),
    )
    .await;
    let minted = association(&made);
    let association_id = string_member(minted, "Id");
    assert_eq!(
        string_member(minted, "ResolverQueryLogConfigId"),
        stored,
        "the association must name the configuration it was made for, got {made}"
    );
    assert_eq!(
        string_member(minted, "ResourceId"),
        HELD_VPC,
        "the association must name the VPC it was made in, got {made}"
    );

    let read = ok(
        &router,
        "GetResolverQueryLogConfigAssociation",
        json!({ "ResolverQueryLogConfigAssociationId": association_id.clone() }),
    )
    .await;
    assert_eq!(
        string_member(association(&read), "Id"),
        association_id,
        "the minted association must read back, got {read}"
    );
    assert_eq!(
        association_count(&router, &stored).await,
        1,
        "the configuration must count the VPC it logs for"
    );
}
