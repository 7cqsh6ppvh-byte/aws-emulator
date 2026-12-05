// SPDX-License-Identifier: CC0-1.0

//! WHETHER a `vpcConfiguration` that repeats an id can reach the store, end to end over
//! HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULE UNDER TEST: a list member whose own documentation states that duplicates are
//! not allowed admits each value at most once, so a request repeating one is refused with
//! 400 `ValidationException` naming the member at fault and nothing is written. In this
//! service the members that state it are `VpcConfiguration`'s two
//! (`smithy_query(query="shape",shape="VpcConfiguration")`: the security group ids and the
//! subnet ids, each "Duplicates not allowed."), and neither list shape carries
//! `@uniqueItems`, so no modelled constraint refuses the repeat ahead of the handler. The
//! rule is a condition on the stored record, so EVERY writer of the member judges it —
//! `CreateWorkspace` as much as `UpdateWorkspace` — and no order of calls leaves a
//! workspace reporting a repeated id.
//!
//! The tables span what the rule generalises over: WHICH writer is called (the create and
//! the update), WHICH of the two members repeats (either, and both at once), WHERE the
//! repeat sits (adjacent entries and entries apart, the first value repeated and the last),
//! and HOW LONG the list is (from the shortest each member admits up to the published
//! maximum of its own `@length`). The admitted rows span the same sizes with distinct ids,
//! including values that share a prefix and a value carried by both lists — distinct within
//! each list, which is what the rule is about.
//!
//! It is a CHILD module of `workspace_refusal_messages` rather than a suite of its own
//! because this crate still declares each suite by hand in `tests/all.rs`, which a fix may
//! not edit; a module declared from a declared suite needs no entry there, and keeps the
//! same place once the crate adopts the `automod` layout. It shares that suite's
//! `emulator`, `call` and `Answer`, so a refusal is read the same way here as there.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::{
    active_workspace, at, call, create, describe, emulator, update, workspace_of, Answer, ACTIVE,
    CLOCK_DEADLINE, FIELD_VALIDATION_FAILED, POLL_INTERVAL,
};

/// The modelled refusal of a member value, and the status its `@httpError` publishes.
const VALIDATION_EXCEPTION: &str = "ValidationException";
const VALIDATION_STATUS: u16 = 400;

/// The two members the rule is stated on, as the wire spells them, and the paths a
/// refusal names them by.
const SECURITY_GROUP_IDS: &str = "vpcConfiguration.securityGroupIds";
const SUBNET_IDS: &str = "vpcConfiguration.subnetIds";

/// The published bounds of the two list shapes
/// (`smithy_query(query="shape",shape="SecurityGroupIds,SubnetIds")`:
/// `SecurityGroupIds` is `@length(min: 1, max: 5)` and `SubnetIds` `@length(min: 2,
/// max: 6)`). Every case below stays inside them, so each refusal comes from the
/// uniqueness rule rather than from a modelled constraint the request boundary refuses
/// first.
const MIN_SECURITY_GROUP_IDS: usize = 1;
const MAX_SECURITY_GROUP_IDS: usize = 5;
const MIN_SUBNET_IDS: usize = 2;
const MAX_SUBNET_IDS: usize = 6;

/// A security group id, and a subnet id, told apart by `which`: `SecurityGroupId` and
/// `SubnetId` are modelled only `@length(min: 0, max: 255)`, so any distinct strings
/// serve, and these carry the form Amazon EC2 publishes.
fn security_group(which: usize) -> String {
    format!("sg-{which:017x}")
}

fn subnet(which: usize) -> String {
    format!("subnet-{which:017x}")
}

/// `count` distinct ids of each kind.
fn security_groups(count: usize) -> Vec<String> {
    (1..=count).map(security_group).collect()
}

fn subnets(count: usize) -> Vec<String> {
    (1..=count).map(subnet).collect()
}

/// The `vpcConfiguration` member a request carries.
fn vpc(security_group_ids: Vec<String>, subnet_ids: Vec<String>) -> Value {
    json!({"securityGroupIds": security_group_ids, "subnetIds": subnet_ids})
}

/// A list with `entry` appended to it — the repeat, however far from its first occurrence.
fn repeating(mut entries: Vec<String>, entry: String) -> Vec<String> {
    entries.push(entry);
    entries
}

/// How many workspaces the account holds, read through `ListWorkspaces` — the store
/// itself, so a refused create is shown to have minted nothing.
async fn workspace_count(router: &MultiServiceRouter) -> usize {
    let listed = call(router, "GET", "/workspaces", None).await;
    assert_eq!(
        listed.status, 200,
        "the listing must answer HTTP 200, got {} with {:?}",
        listed.status, listed.body
    );
    listed.body["workspaces"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}

/// Look again until the workspace reports `ACTIVE`, then answer its description.
///
/// An accepted change is in flight until the clock settles it, and a further change to a
/// workspace in that state is a conflict — so a case that makes a second call lets the
/// record settle first. The loop waits for the CONDITION a read reports, never for a span
/// of time.
async fn settled(router: &MultiServiceRouter, id: &str) -> Value {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = describe(router, id).await;
        let workspace = workspace_of(&described);
        if at(&workspace, "/status") == json!(ACTIVE) {
            return workspace;
        }
        assert!(
            Instant::now() < deadline,
            "workspace {id} never reached {ACTIVE}, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE, asserted on one refusal: 400 `ValidationException`, classified as a member
/// failure, naming a member whose list repeats in both the message and `fieldList`.
fn assert_refuses_the_duplicate(case: &str, answer: &Answer, admissible: &[&str]) {
    assert_eq!(
        answer.status, VALIDATION_STATUS,
        "case {case:?}: expected HTTP {VALIDATION_STATUS}, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body["reason"].as_str().unwrap_or_default(),
        FIELD_VALIDATION_FAILED,
        "case {case:?}: expected reason {FIELD_VALIDATION_FAILED}, got {:?}",
        answer.body
    );
    let named: Vec<String> = answer.body["fieldList"]
        .as_array()
        .map(|fields| {
            fields
                .iter()
                .map(|field| field["name"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        named
            .iter()
            .any(|name| admissible.contains(&name.as_str())),
        "case {case:?}: the refusal must name one of {admissible:?} in its fieldList, got \
         {named:?}"
    );
    let message = answer.message();
    assert!(
        admissible.iter().any(|member| message.contains(member)),
        "case {case:?}: the message must name one of {admissible:?}, got {message:?}"
    );
}

/// The configurations the rule rules out: the case, the member value, and the members a
/// refusal may name (the ones whose list repeats).
fn configurations_the_rule_rules_out() -> Vec<(&'static str, Value, Vec<&'static str>)> {
    vec![
        (
            "the shortest security group list that can repeat, as adjacent entries",
            vpc(
                repeating(security_groups(MIN_SECURITY_GROUP_IDS), security_group(1)),
                subnets(MIN_SUBNET_IDS),
            ),
            vec![SECURITY_GROUP_IDS],
        ),
        (
            "a security group repeated with another id between the two occurrences",
            vpc(
                repeating(security_groups(2), security_group(1)),
                subnets(MIN_SUBNET_IDS),
            ),
            vec![SECURITY_GROUP_IDS],
        ),
        (
            "the LAST security group of the list repeated at its published maximum length",
            vpc(
                repeating(
                    security_groups(MAX_SECURITY_GROUP_IDS - 1),
                    security_group(MAX_SECURITY_GROUP_IDS - 1),
                ),
                subnets(MIN_SUBNET_IDS),
            ),
            vec![SECURITY_GROUP_IDS],
        ),
        (
            "the shortest subnet list that can repeat, with distinct security groups",
            vpc(
                security_groups(MIN_SECURITY_GROUP_IDS),
                repeating(subnets(MIN_SUBNET_IDS), subnet(1)),
            ),
            vec![SUBNET_IDS],
        ),
        (
            "a subnet repeated at the published maximum length of the subnet list",
            vpc(
                security_groups(2),
                repeating(subnets(MAX_SUBNET_IDS - 1), subnet(2)),
            ),
            vec![SUBNET_IDS],
        ),
        (
            "both lists repeating an id in one request",
            vpc(
                repeating(security_groups(2), security_group(2)),
                repeating(subnets(MIN_SUBNET_IDS), subnet(2)),
            ),
            vec![SECURITY_GROUP_IDS, SUBNET_IDS],
        ),
    ]
}

/// The configurations the rule admits: every list distinct, across the sizes each member
/// admits and values that are easy to mistake for repeats.
fn configurations_the_rule_admits() -> Vec<(&'static str, Value)> {
    vec![
        (
            "the shortest lists both members admit",
            vpc(
                security_groups(MIN_SECURITY_GROUP_IDS),
                subnets(MIN_SUBNET_IDS),
            ),
        ),
        (
            "the longest lists both members admit",
            vpc(
                security_groups(MAX_SECURITY_GROUP_IDS),
                subnets(MAX_SUBNET_IDS),
            ),
        ),
        (
            "lists of a size between the published bounds",
            vpc(security_groups(3), subnets(4)),
        ),
        (
            "distinct ids that share a prefix",
            vpc(
                vec!["sg-1".to_string(), "sg-10".to_string()],
                vec!["subnet-1".to_string(), "subnet-10".to_string()],
            ),
        ),
        (
            "one value carried by BOTH lists, distinct within each",
            vpc(
                vec![security_group(7)],
                vec![security_group(7), subnet(7)],
            ),
        ),
    ]
}

/// A create the model admits, carrying `configuration` as its `vpcConfiguration`.
fn create_with(configuration: Value) -> Value {
    json!({
        "accountAccessType": "CURRENT_ACCOUNT",
        "permissionType": "CUSTOMER_MANAGED",
        "authenticationProviders": ["AWS_SSO"],
        "vpcConfiguration": configuration,
    })
}

/// THE RULE on the create: a `vpcConfiguration` repeating an id is refused, and mints
/// nothing.
#[tokio::test]
async fn create_workspace_refuses_a_duplicate_id_in_vpc_configuration() {
    let router = emulator();
    for (case, configuration, admissible) in configurations_the_rule_rules_out() {
        let held_before = workspace_count(&router).await;

        let refused = create(&router, create_with(configuration)).await;
        assert_refuses_the_duplicate(case, &refused, &admissible);

        let held_after = workspace_count(&router).await;
        assert_eq!(
            held_after, held_before,
            "case {case:?}: a refused create must mint nothing, the account went from \
             {held_before} to {held_after} workspaces"
        );
    }
}

/// The other side of the same rule on the create: distinct lists are accepted and reported
/// back exactly as sent, so the refusals above come from the repeat and not from the member
/// being rejected outright.
#[tokio::test]
async fn create_workspace_stores_distinct_vpc_configuration_ids() {
    let router = emulator();
    for (case, configuration) in configurations_the_rule_admits() {
        let created = create(&router, create_with(configuration.clone())).await;
        assert_eq!(
            created.status, 202,
            "case {case:?}: expected HTTP 202, got {} with {:?}",
            created.status, created.body
        );
        let id = workspace_of(&created)["id"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the create must answer a workspace id, got {:?}",
                    created.body
                )
            })
            .to_string();

        // Read the record back through the implemented reader: what the create stored is
        // what a later caller sees.
        let described = workspace_of(&describe(&router, &id).await);
        let reported = at(&described, "/vpcConfiguration");
        assert_eq!(
            reported, configuration,
            "case {case:?}: expected vpcConfiguration {configuration:?}, got {reported:?}"
        );
    }
}

/// THE RULE on the update: a `vpcConfiguration` repeating an id is refused, and the stored
/// configuration is left as the accepted create wrote it — so no order of calls leaves a
/// workspace reporting a repeated id.
#[tokio::test]
async fn update_workspace_refuses_a_duplicate_id_in_vpc_configuration() {
    let router = emulator();
    let stored = vpc(security_groups(2), subnets(3));
    let id = active_workspace(&router, create_with(stored.clone())).await;

    for (case, configuration, admissible) in configurations_the_rule_rules_out() {
        let refused = update(&router, &id, json!({"vpcConfiguration": configuration})).await;
        assert_refuses_the_duplicate(case, &refused, &admissible);

        // A refused update writes nothing: the workspace still reports what the create
        // stored, and still rests in the status it was read in.
        let described = workspace_of(&describe(&router, &id).await);
        let reported = at(&described, "/vpcConfiguration");
        assert_eq!(
            reported, stored,
            "case {case:?}: a refused update must leave the stored vpcConfiguration \
             {stored:?}, got {reported:?}"
        );
        assert_eq!(
            at(&described, "/status"),
            json!(ACTIVE),
            "case {case:?}: a refused update must leave the workspace {ACTIVE}, got {:?}",
            at(&described, "/status")
        );
    }
}

/// The other side of the same rule on the update: distinct lists are accepted and the
/// settled record reports exactly what the patch carried.
#[tokio::test]
async fn update_workspace_stores_distinct_vpc_configuration_ids() {
    let router = emulator();
    let id = active_workspace(
        &router,
        create_with(vpc(
            security_groups(MIN_SECURITY_GROUP_IDS),
            subnets(MIN_SUBNET_IDS),
        )),
    )
    .await;

    for (case, configuration) in configurations_the_rule_admits() {
        let accepted = update(&router, &id, json!({"vpcConfiguration": configuration.clone()})).await;
        assert_eq!(
            accepted.status, 202,
            "case {case:?}: expected HTTP 202, got {} with {:?}",
            accepted.status, accepted.body
        );

        // The next patch needs a settled record, and the settled record is what a later
        // caller reads.
        let described = settled(&router, &id).await;
        let reported = at(&described, "/vpcConfiguration");
        assert_eq!(
            reported, configuration,
            "case {case:?}: expected vpcConfiguration {configuration:?}, got {reported:?}"
        );
    }
}
