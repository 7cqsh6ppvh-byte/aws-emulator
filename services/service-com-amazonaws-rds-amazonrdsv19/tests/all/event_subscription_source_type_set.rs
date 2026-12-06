// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the set of source types an event subscription may name.
//!
//! Every call goes over the wire: the service is mounted on a `MultiServiceRouter` exactly
//! as the production router mounts it (through `db_instances::emulator`), and each request
//! is a real awsQuery form POST. The assertions read the XML the emulator answered with.
//!
//! The rule under test: the source types `CreateEventSubscription` and
//! `ModifyEventSubscription` accept are exactly the ones their refusal sentence names, so a
//! value that sentence does not name is refused rather than stored — the sentence is how
//! Amazon RDS publishes the admissible set, and it is the only place it is published
//! (`CreateEventSubscriptionMessage$SourceType` is modelled as a plain string, and the
//! model's wider `SourceType` ENUM types the `DescribeEvents` read instead).
//!
//! The tables below span what that rule generalises over: every type the set carries,
//! including the one the member's prose omits; a value the model's enum declares but no
//! subscription may name; a type another event-source list of this same front door names;
//! a valid type in the wrong case; a plural; a resource type that is no event source at
//! all. Both operations are driven, and the refusal's message is pinned against the
//! sentence written out here rather than against the code under test.

use service_com_amazonaws_rds_amazonrdsv19::ops::types::SOURCE_TYPE_VALUES;
use service_com_amazonaws_rds_amazonrdsv19::state::EVENT_SUBSCRIPTION_SOURCE_TYPES;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_error, expect_ok, text, texts};

/// The SNS topic every subscription below publishes to.
const TOPIC_ARN: &str = "arn:aws:sns:us-west-2:000000000000:emu-source-type-events";

/// The sentence Amazon RDS refuses a `SourceType` no subscription may name with: fixed
/// text, then every type it DOES accept, single-quoted and comma-separated in the order the
/// service names them. Nothing from the request appears in it — the rejected value is not
/// echoed — so the same text answers every such request.
const INVALID_EVENT_SOURCE_TYPE: &str = "Invalid event source type. Valid types are \
                                         'db-instance', 'db-security-group', \
                                         'db-parameter-group', 'db-snapshot', 'db-cluster', \
                                         'db-cluster-snapshot', 'custom-engine-version', \
                                         'db-proxy', 'blue-green-deployment', \
                                         'db-shard-group', 'zero-etl'";

/// The valid values `CreateEventSubscriptionMessage$SourceType`'s own documentation spells
/// out, in the order it lists them
/// (`smithy_query(query="doc",shape="CreateEventSubscriptionMessage",member="SourceType")`).
const DOCUMENTED_SOURCE_TYPES: &[&str] = &[
    "db-instance",
    "db-cluster",
    "db-parameter-group",
    "db-security-group",
    "db-snapshot",
    "db-cluster-snapshot",
    "db-proxy",
    "zero-etl",
    "custom-engine-version",
    "blue-green-deployment",
];

/// Values no subscription may name, each differing from the accepted set in another way.
///
/// The first four are declared by the model's `SourceType` enum, which types the
/// `DescribeEvents` read and not this member; `branch` is named by the sibling refusal a
/// `DescribeEvents` source type gets and by no subscription; the rest are a valid type in
/// the wrong case, a plural, a resource type that is no event source, and a value that is
/// no type at all.
const REFUSED_SOURCE_TYPES: &[&str] = &[
    "db-cluster-group",
    "db-cluster-group-snapshot",
    "data-group",
    "integration-s3tables",
    "branch",
    "DB-Instance",
    "db-instances",
    "db-subnet-group",
    "not-a-source-type",
];

/// `CreateEventSubscription` naming `source_type`.
async fn create(
    router: &MultiServiceRouter,
    name: &str,
    source_type: &str,
) -> (u16, String) {
    call(
        router,
        "CreateEventSubscription",
        &[
            ("SubscriptionName", name),
            ("SnsTopicArn", TOPIC_ARN),
            ("SourceType", source_type),
        ],
    )
    .await
}

/// `ModifyEventSubscription` moving a stored subscription to `source_type`.
async fn modify(
    router: &MultiServiceRouter,
    name: &str,
    source_type: &str,
) -> (u16, String) {
    call(
        router,
        "ModifyEventSubscription",
        &[
            ("SubscriptionName", name),
            ("SourceType", source_type),
        ],
    )
    .await
}

/// Assert the refusal's status, its wire error `<Code>` and its exact `<Message>`.
fn expect_refusal(case: &str, response: (u16, String)) {
    let body = expect_error(case, response, 400, "InvalidParameterValue");
    let answered = text(&body, "Message");
    assert_eq!(
        answered, INVALID_EVENT_SOURCE_TYPE,
        "case {case:?}: expected the message {INVALID_EVENT_SOURCE_TYPE:?}, got {answered:?} \
         in {body}"
    );
}

#[tokio::test]
async fn the_refusal_names_exactly_the_source_types_a_subscription_may_name() {
    // The documented valid values are all accepted, and so is the one the prose omits and
    // the sentence names.
    for source_type in DOCUMENTED_SOURCE_TYPES {
        assert!(
            EVENT_SUBSCRIPTION_SOURCE_TYPES.contains(source_type),
            "case {source_type:?}: expected a documented valid value to be accepted, got \
             {EVENT_SUBSCRIPTION_SOURCE_TYPES:?}"
        );
    }
    assert!(
        EVENT_SUBSCRIPTION_SOURCE_TYPES.contains(&"db-shard-group"),
        "case db-shard-group: expected the type the refusal names beside the documented ones \
         to be accepted, got {EVENT_SUBSCRIPTION_SOURCE_TYPES:?}"
    );
    assert_eq!(
        EVENT_SUBSCRIPTION_SOURCE_TYPES.len(),
        DOCUMENTED_SOURCE_TYPES.len() + 1,
        "case the accepted set: expected the documented values plus db-shard-group, got \
         {EVENT_SUBSCRIPTION_SOURCE_TYPES:?}"
    );

    // The sentence names each accepted type once and names nothing else: the quoted tokens
    // in it are exactly the accepted set.
    let named: Vec<&str> = INVALID_EVENT_SOURCE_TYPE
        .split('\'')
        .skip(1)
        .step_by(2)
        .collect();
    assert_eq!(
        named,
        EVENT_SUBSCRIPTION_SOURCE_TYPES.to_vec(),
        "case the refusal sentence: expected it to name exactly the accepted source types, \
         got {named:?}"
    );
    for refused in REFUSED_SOURCE_TYPES {
        assert!(
            !named.contains(refused),
            "case {refused:?}: expected the refusal not to name a type it refuses, got \
             {named:?}"
        );
    }
}

#[tokio::test]
async fn every_source_type_the_refusal_names_is_stored_and_read_back() {
    let router = emulator();

    for (index, source_type) in EVENT_SUBSCRIPTION_SOURCE_TYPES.iter().enumerate() {
        let name = format!("emu-type-set-ok-{index}");
        let created = expect_ok(source_type, create(&router, &name, source_type).await);
        assert_eq!(
            text(&created, "SourceType"),
            *source_type,
            "case {source_type:?}: expected the created subscription to carry the source type \
             the request named, got {created}"
        );
        // The round trip: a later read reports what the create stored.
        let described = expect_ok(
            source_type,
            call(
                &router,
                "DescribeEventSubscriptions",
                &[("SubscriptionName", name.as_str())],
            )
            .await,
        );
        assert_eq!(
            texts(&described, "SourceType"),
            vec![(*source_type).to_string()],
            "case {source_type:?}: expected the stored subscription to report its source \
             type, got {described}"
        );
    }
}

#[tokio::test]
async fn a_source_type_the_refusal_does_not_name_is_refused_by_both_operations() {
    let router = emulator();

    // One stored subscription for the modify rows to move.
    let held = "emu-type-set-held";
    expect_ok(
        "a subscription on an accepted source type",
        create(&router, held, "db-instance").await,
    );

    for (index, source_type) in REFUSED_SOURCE_TYPES.iter().enumerate() {
        assert!(
            !EVENT_SUBSCRIPTION_SOURCE_TYPES.contains(source_type),
            "case {source_type:?}: expected the row to lie outside the accepted set, got \
             {EVENT_SUBSCRIPTION_SOURCE_TYPES:?}"
        );
        let name = format!("emu-type-set-refused-{index}");
        expect_refusal(
            &format!("CreateEventSubscription with {source_type}"),
            create(&router, &name, source_type).await,
        );
        // The refused create stored nothing for a later read to find.
        expect_error(
            &format!("the subscription the refused create did not store ({source_type})"),
            call(
                &router,
                "DescribeEventSubscriptions",
                &[("SubscriptionName", name.as_str())],
            )
            .await,
            404,
            "SubscriptionNotFound",
        );
        // The same set gates the modify, and the refused modify left the held
        // subscription's own source type alone.
        expect_refusal(
            &format!("ModifyEventSubscription with {source_type}"),
            modify(&router, held, source_type).await,
        );
        let described = expect_ok(
            source_type,
            call(
                &router,
                "DescribeEventSubscriptions",
                &[("SubscriptionName", held)],
            )
            .await,
        );
        assert_eq!(
            text(&described, "SourceType"),
            "db-instance",
            "case {source_type:?}: expected the refused modify to leave the stored source \
             type alone, got {described}"
        );
    }
}

#[tokio::test]
async fn the_source_types_only_a_read_may_narrow_by_are_not_subscribable() {
    let router = emulator();

    // The model's `SourceType` enum types `DescribeEventsMessage$SourceType`, so every
    // value it declares narrows that read; the ones it declares beyond the subscription set
    // name no subscribable source, so a subscription on one is refused while the read that
    // narrows by it is served.
    let read_only: Vec<&str> = SOURCE_TYPE_VALUES
        .iter()
        .copied()
        .filter(|value| !EVENT_SUBSCRIPTION_SOURCE_TYPES.contains(value))
        .collect();
    assert!(
        !read_only.is_empty(),
        "case the model's SourceType enum: expected it to declare values no subscription may \
         name, got {SOURCE_TYPE_VALUES:?}"
    );
    for (index, source_type) in read_only.iter().enumerate() {
        expect_ok(
            source_type,
            call(&router, "DescribeEvents", &[("SourceType", source_type)]).await,
        );
        expect_refusal(
            &format!("a subscription on the read-only source type {source_type}"),
            create(&router, &format!("emu-type-set-read-{index}"), source_type).await,
        );
    }
}
