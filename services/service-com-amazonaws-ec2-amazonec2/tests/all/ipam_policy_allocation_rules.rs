// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the IPAM POLICY slice — `CreateIpamPolicy`, the
//! `DescribeIpamPolicies` that reads a policy back, and the
//! `ModifyIpamPolicyAllocationRules` / `GetIpamPolicyAllocationRules` pair that writes and
//! reports a policy's allocation rules — driven over the wire the service actually speaks
//! (`ec2Query`, an `application/x-www-form-urlencoded` POST answered with XML).
//!
//! The rules under test:
//!
//! 1. `CreateIpamPolicy` CREATES THE POLICY OF THE IPAM IT NAMES: the policy carries that
//!    IPAM's id and Region, the tags the request asked for, an id and ARN this service mints
//!    and the account that owns it, and it is answered in the non-terminal
//!    `create-in-progress` state the clock then owes `create-complete` — every member of it
//!    reading back through `DescribeIpamPolicies`.
//! 2. `ModifyIpamPolicyAllocationRules` STATES THE RULES OF ONE (locale, resource type) PAIR:
//!    "allocation rules are optional configurations within an IPAM policy that map Amazon Web
//!    Services resource types to specific IPAM pools"
//!    (`ModifyIpamPolicyAllocationRules`), so the rules the request carries REPLACE the ones
//!    that pair held, and `GetIpamPolicyAllocationRules` reports exactly the documents the
//!    writes left — narrowed by the `Locale` and `ResourceType` a read names.
//! 3. WHAT EACH REFUSES: an id of no known form is `.Malformed` and a well-formed one the
//!    account holds no policy for is `.NotFound`; a resource type outside the modelled
//!    `IpamPolicyResourceType` catalog and a locale that is no Region code are refused; a
//!    rule naming an IPAM pool the account does not hold is refused and nothing is written.
//!
//! Every table row is a distinct input along what those generalise over — which resource type
//! of the catalog, which locale, how many rules a write carries, how many pairs a policy holds
//! — so no single recorded call is the specification.

use std::time::Duration;

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, error_code, error_message};
use super::wire::{param, Param};

/// The Region every call here is signed for, which is therefore each IPAM's home Region.
const REGION: &str = "us-east-1";

/// Longer than the span the clock owes a `create-in-progress` record
/// ([`ec2::state::TRANSITION_DELAY`]), so a read after this much has certainly passed the due
/// instant.
const PAST_THE_TRANSITION: Duration = Duration::from_millis(900);

/// Every member of the modelled `IpamPolicyResourceType` catalog
/// (`crate::ops::types::IPAM_POLICY_RESOURCE_TYPE_VALUES`), which is what a write and a read
/// name a pair's resource type by.
const RESOURCE_TYPES: &[&str] = ec2::ops::types::IPAM_POLICY_RESOURCE_TYPE_VALUES;

/// The emulator the tests drive: the router and the engine its store lives in.
fn emulator() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    super::ec2_query::emulator()
}

/// One call of `action` carrying `params`, as its HTTP status and XML body.
async fn call(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// One call of `action` requiring success, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// An IPAM of this account whose one operating Region is [`REGION`], and the IPAM id.
async fn created_ipam(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(
        case,
        router,
        "CreateIpam",
        &[param("OperatingRegion.1.RegionName", REGION)],
    )
    .await;
    element(&body, "ipamId").unwrap_or_else(|| panic!("case {case:?}: no ipamId in {body}"))
}

/// An IPAM policy of `ipam_id`, and the `IpamPolicyId` the create answered.
async fn created_policy(case: &str, router: &MultiServiceRouter, ipam_id: &str) -> String {
    let body = ok(
        case,
        router,
        "CreateIpamPolicy",
        &[param("IpamId", ipam_id)],
    )
    .await;
    element(&body, "ipamPolicyId")
        .unwrap_or_else(|| panic!("case {case:?}: no ipamPolicyId in {body}"))
}

/// An IPAM pool in `scope_id`, and the `IpamPoolId` the create answered — the pool a rule
/// draws from.
async fn created_pool(case: &str, router: &MultiServiceRouter, scope_id: &str) -> String {
    let body = ok(
        case,
        router,
        "CreateIpamPool",
        &[
            param("IpamScopeId", scope_id),
            param("AddressFamily", "ipv4"),
            param("Locale", REGION),
        ],
    )
    .await;
    element(&body, "ipamPoolId")
        .unwrap_or_else(|| panic!("case {case:?}: no ipamPoolId in {body}"))
}

/// The private default scope of the IPAM `ipam_id` names, read off `DescribeIpams`.
async fn private_scope(case: &str, router: &MultiServiceRouter, ipam_id: &str) -> String {
    let body = ok(
        case,
        router,
        "DescribeIpams",
        &[param("IpamId.1", ipam_id)],
    )
    .await;
    element(&body, "privateDefaultScopeId")
        .unwrap_or_else(|| panic!("case {case:?}: no privateDefaultScopeId in {body}"))
}

/// The form fields of one `ModifyIpamPolicyAllocationRules` request: the policy, the pair and
/// the pools its rules draw from.
fn modify_params(
    policy_id: &str,
    locale: &str,
    resource_type: &str,
    pools: &[&str],
) -> Vec<Param> {
    let mut params = vec![
        param("IpamPolicyId", policy_id),
        param("Locale", locale),
        param("ResourceType", resource_type),
    ];
    for (index, pool) in pools.iter().enumerate() {
        params.push(param(
            &format!("AllocationRule.{}.SourceIpamPoolId", index + 1),
            pool,
        ));
    }
    params
}

/// RULE 1: the create writes the policy of the IPAM it names, derives everything the service
/// owns, and every member reads back through the describe.
#[tokio::test]
async fn a_created_policy_belongs_to_its_ipam_and_reads_back() {
    // The rows differ along the tag set a create asks for, which is the one member of a
    // policy a request decides beside the IPAM.
    let rows: Vec<(&str, Vec<(&str, &str)>)> = vec![
        ("no tags", Vec::new()),
        ("one tag", vec![("Owner", "TeamA")]),
        ("two tags", vec![("Owner", "TeamB"), ("Tier", "prod")]),
    ];
    for (case, tags) in rows {
        let (router, _engine) = emulator();
        let ipam_id = created_ipam(case, &router).await;

        let mut params = vec![param("IpamId", &ipam_id)];
        if !tags.is_empty() {
            params.push(param("TagSpecification.1.ResourceType", "ipam-policy"));
            for (index, (key, value)) in tags.iter().enumerate() {
                params.push(param(
                    &format!("TagSpecification.1.Tag.{}.Key", index + 1),
                    key,
                ));
                params.push(param(
                    &format!("TagSpecification.1.Tag.{}.Value", index + 1),
                    value,
                ));
            }
        }
        let created = ok(case, &router, "CreateIpamPolicy", &params).await;

        let policy_id = element(&created, "ipamPolicyId").unwrap_or_default();
        assert!(
            policy_id.starts_with("ipam-policy-"),
            "case {case:?}: expected an ipam-policy id, got {policy_id:?} in {created}"
        );
        assert_eq!(
            element(&created, "ipamId").as_deref(),
            Some(ipam_id.as_str()),
            "case {case:?}: the policy names the IPAM the create asked for, got {created}"
        );
        assert_eq!(
            element(&created, "ipamPolicyRegion").as_deref(),
            Some(REGION),
            "case {case:?}: the policy's Region is its IPAM's, got {created}"
        );
        assert_eq!(
            element(&created, "state").as_deref(),
            Some("create-in-progress"),
            "case {case:?}: a create answers the non-terminal state, got {created}"
        );
        let arn = element(&created, "ipamPolicyArn").unwrap_or_default();
        assert!(
            arn.contains(&format!("ipam-policy/{policy_id}")),
            "case {case:?}: expected the ARN to name the policy, got {arn:?}"
        );
        let mut reported_tags: Vec<String> = elements(&created, "key");
        reported_tags.sort();
        let mut wanted: Vec<String> = tags.iter().map(|(key, _)| (*key).to_string()).collect();
        wanted.sort();
        assert_eq!(
            reported_tags, wanted,
            "case {case:?}: expected the tag keys {wanted:?}, got {reported_tags:?}"
        );

        // The clock owes the terminal state, and the describe reports the policy as it then
        // stands rather than as the create left it.
        tokio::time::sleep(PAST_THE_TRANSITION).await;
        let described = ok(
            case,
            &router,
            "DescribeIpamPolicies",
            &[param("IpamPolicyId.1", &policy_id)],
        )
        .await;
        assert_eq!(
            element(&described, "state").as_deref(),
            Some("create-complete"),
            "case {case:?}: the clock owes the terminal state, got {described}"
        );
        assert_eq!(
            element(&described, "ipamPolicyId").as_deref(),
            Some(policy_id.as_str()),
            "case {case:?}: the describe reports the created policy, got {described}"
        );
        assert_eq!(
            element(&described, "ipamId").as_deref(),
            Some(ipam_id.as_str()),
            "case {case:?}: the described policy names its IPAM, got {described}"
        );
    }
}

/// RULE 2: a write states the rules of ONE (locale, resource type) pair, and the read reports
/// the documents the writes left — narrowed by the pair a read names.
#[tokio::test]
async fn allocation_rules_are_stated_per_locale_and_resource_type() {
    let case = "the documents of one policy";
    let (router, _engine) = emulator();
    let ipam_id = created_ipam(case, &router).await;
    let scope_id = private_scope(case, &router, &ipam_id).await;
    let first_pool = created_pool(case, &router, &scope_id).await;
    let second_pool = created_pool(case, &router, &scope_id).await;
    let policy_id = created_policy(case, &router, &ipam_id).await;

    // A policy starts with no rules defined at all: "if no rules are defined, the resource
    // types default to using Amazon-provided IP addresses".
    let empty = ok(
        case,
        &router,
        "GetIpamPolicyAllocationRules",
        &[param("IpamPolicyId", &policy_id)],
    )
    .await;
    assert_eq!(
        elements(&empty, "ipamPolicyId"),
        Vec::<String>::new(),
        "case {case:?}: a fresh policy holds no document, got {empty}"
    );

    // One write per row, each a distinct input along what the rule generalises over: which
    // resource type of the catalog, which locale, and how many rules the write carries.
    let rows: Vec<(&str, &str, Vec<&str>)> = vec![
        (REGION, RESOURCE_TYPES[0], vec![first_pool.as_str()]),
        (
            REGION,
            RESOURCE_TYPES[1],
            vec![first_pool.as_str(), second_pool.as_str()],
        ),
        ("eu-west-1", RESOURCE_TYPES[1], vec![second_pool.as_str()]),
        (REGION, RESOURCE_TYPES[2], Vec::new()),
    ];
    for (locale, resource_type, pools) in &rows {
        let row = format!("{locale} {resource_type} with {} rule(s)", pools.len());
        let row = row.as_str();
        let answered = ok(
            row,
            &router,
            "ModifyIpamPolicyAllocationRules",
            &modify_params(&policy_id, locale, resource_type, pools),
        )
        .await;
        assert_eq!(
            (
                element(&answered, "ipamPolicyId").as_deref(),
                element(&answered, "locale").as_deref(),
                element(&answered, "resourceType").as_deref(),
            ),
            (Some(policy_id.as_str()), Some(*locale), Some(*resource_type)),
            "case {row:?}: the write answers the document it wrote, got {answered}"
        );
        assert_eq!(
            elements(&answered, "sourceIpamPoolId"),
            pools
                .iter()
                .map(|pool| (*pool).to_string())
                .collect::<Vec<String>>(),
            "case {row:?}: the document carries the rules the write stated, got {answered}"
        );
    }

    // The read reports every document the writes left, in (locale, resource type) order.
    let all = ok(
        case,
        &router,
        "GetIpamPolicyAllocationRules",
        &[param("IpamPolicyId", &policy_id)],
    )
    .await;
    let reported: Vec<(String, String)> = elements(&all, "locale")
        .into_iter()
        .zip(elements(&all, "resourceType"))
        .collect();
    let mut expected: Vec<(String, String)> = rows
        .iter()
        .map(|(locale, resource_type, _)| {
            ((*locale).to_string(), (*resource_type).to_string())
        })
        .collect();
    expected.sort();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected one document per pair in order, got {reported:?} in {all}"
    );

    // Narrowed by the pair a read names, which is what a client asking about one locale sends.
    for (locale, resource_type, pools) in &rows {
        let row = format!("read of {locale} {resource_type}");
        let row = row.as_str();
        let narrowed = ok(
            row,
            &router,
            "GetIpamPolicyAllocationRules",
            &[
                param("IpamPolicyId", &policy_id),
                param("Locale", locale),
                param("ResourceType", resource_type),
            ],
        )
        .await;
        assert_eq!(
            elements(&narrowed, "locale"),
            vec![(*locale).to_string()],
            "case {row:?}: expected the one document of that pair, got {narrowed}"
        );
        assert_eq!(
            elements(&narrowed, "sourceIpamPoolId"),
            pools
                .iter()
                .map(|pool| (*pool).to_string())
                .collect::<Vec<String>>(),
            "case {row:?}: expected that pair's own rules, got {narrowed}"
        );
    }

    // A second write to a pair REPLACES its rules rather than adding to them.
    let replaced = ok(
        case,
        &router,
        "ModifyIpamPolicyAllocationRules",
        &modify_params(&policy_id, REGION, RESOURCE_TYPES[0], &[&second_pool]),
    )
    .await;
    assert_eq!(
        elements(&replaced, "sourceIpamPoolId"),
        vec![second_pool.clone()],
        "case {case:?}: the write states the pair's rules, got {replaced}"
    );
    let after = ok(
        case,
        &router,
        "GetIpamPolicyAllocationRules",
        &[
            param("IpamPolicyId", &policy_id),
            param("Locale", REGION),
            param("ResourceType", RESOURCE_TYPES[0]),
        ],
    )
    .await;
    assert_eq!(
        elements(&after, "sourceIpamPoolId"),
        vec![second_pool.clone()],
        "case {case:?}: the read reports the rules the last write stated, got {after}"
    );
}

/// RULE 3: what the three operations refuse, and that a refused write leaves the policy's
/// rules as they were.
#[tokio::test]
async fn the_refusals_name_what_the_request_got_wrong() {
    let case = "the refusals";
    let (router, _engine) = emulator();
    let ipam_id = created_ipam(case, &router).await;
    let scope_id = private_scope(case, &router, &ipam_id).await;
    let pool_id = created_pool(case, &router, &scope_id).await;
    let policy_id = created_policy(case, &router, &ipam_id).await;
    // One document in force, so a refused write is visible as one that changed nothing.
    ok(
        case,
        &router,
        "ModifyIpamPolicyAllocationRules",
        &modify_params(&policy_id, REGION, RESOURCE_TYPES[0], &[&pool_id]),
    )
    .await;

    // (the case, the action, the fields, the code) — every row a value of its own kind: an id
    // of no known form, a well-formed id nothing holds, a resource type outside the catalog,
    // a locale that is no Region, and a rule naming a pool the account does not hold.
    let rows: Vec<(&str, &str, Vec<Param>, &str)> = vec![
        (
            "a policy id of no known form",
            "ModifyIpamPolicyAllocationRules",
            modify_params("not-a-policy", REGION, RESOURCE_TYPES[0], &[&pool_id]),
            "InvalidIpamPolicyId.Malformed",
        ),
        (
            "a well-formed policy id nothing holds",
            "ModifyIpamPolicyAllocationRules",
            modify_params(
                "ipam-policy-00000000000000000",
                REGION,
                RESOURCE_TYPES[0],
                &[&pool_id],
            ),
            "InvalidIpamPolicyId.NotFound",
        ),
        (
            "a resource type outside the catalog",
            "ModifyIpamPolicyAllocationRules",
            modify_params(&policy_id, REGION, "ec2", &[&pool_id]),
            "InvalidParameterValue",
        ),
        (
            "a locale that is no Region code",
            "ModifyIpamPolicyAllocationRules",
            modify_params(&policy_id, "not-a-region", RESOURCE_TYPES[0], &[&pool_id]),
            "InvalidParameterValue",
        ),
        (
            "a rule naming a pool nothing holds",
            "ModifyIpamPolicyAllocationRules",
            modify_params(
                &policy_id,
                REGION,
                RESOURCE_TYPES[0],
                &["ipam-pool-00000000000000000"],
            ),
            "InvalidIpamPoolId.NotFound",
        ),
        (
            "a read of a policy id of no known form",
            "GetIpamPolicyAllocationRules",
            vec![param("IpamPolicyId", "not-a-policy")],
            "InvalidIpamPolicyId.Malformed",
        ),
        (
            "a read of a well-formed id nothing holds",
            "GetIpamPolicyAllocationRules",
            vec![param("IpamPolicyId", "ipam-policy-00000000000000000")],
            "InvalidIpamPolicyId.NotFound",
        ),
        (
            "a read filter the operation does not resolve",
            "GetIpamPolicyAllocationRules",
            vec![
                param("IpamPolicyId", &policy_id),
                param("Filter.1.Name", "pool-colour"),
                param("Filter.1.Value.1", "green"),
            ],
            "InvalidParameterValue",
        ),
        (
            "a create naming an IPAM id of no known form",
            "CreateIpamPolicy",
            vec![param("IpamId", "not-an-ipam")],
            "InvalidIpamId.Malformed",
        ),
        (
            "a create naming an IPAM nothing holds",
            "CreateIpamPolicy",
            vec![param("IpamId", "ipam-00000000000000000")],
            "InvalidIpamId.NotFound",
        ),
        (
            "a describe filter the operation does not resolve",
            "DescribeIpamPolicies",
            vec![
                param("Filter.1.Name", "policy-colour"),
                param("Filter.1.Value.1", "green"),
            ],
            "InvalidParameterValue",
        ),
    ];
    for (row, action, params, code) in rows {
        let (status, body) = call(&router, action, &params).await;
        assert_eq!(
            status, 400,
            "case {row:?}: expected HTTP 400 from {action}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {row:?}: expected {code}, got {body}"
        );
        assert!(
            !error_message(&body).is_empty(),
            "case {row:?}: every refusal carries a message, got {body}"
        );
    }

    // The resource-type refusal's own sentence, which both sides of dispatch word the same
    // way: the value the request sent and nothing about the catalog. Each row is a value
    // outside the catalog of a different kind — a plausible service name, a member of the
    // catalog in the wrong case, and a value that is no word of it at all.
    for value in ["ec2", "ALB", "not-a-resource-type"] {
        let row = format!("the resource type {value}");
        let row = row.as_str();
        let (status, body) = call(
            &router,
            "ModifyIpamPolicyAllocationRules",
            &modify_params(&policy_id, REGION, value, &[&pool_id]),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {row:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("The resource type {value} is not valid."),
            "case {row:?}: expected the sentence EC2 words for that parameter, got {body}"
        );
    }

    // Nothing any of those refused writes asked for reached the store.
    let after = ok(
        case,
        &router,
        "GetIpamPolicyAllocationRules",
        &[param("IpamPolicyId", &policy_id)],
    )
    .await;
    assert_eq!(
        elements(&after, "sourceIpamPoolId"),
        vec![pool_id.clone()],
        "case {case:?}: a refused write changes nothing, got {after}"
    );
    assert_eq!(
        elements(&after, "resourceType"),
        vec![RESOURCE_TYPES[0].to_string()],
        "case {case:?}: no refused write opened a pair, got {after}"
    );
}

/// RULE 2, the teardown: a policy a delete has been asked for keeps no allocation rules, and
/// its own read then refuses the id.
#[tokio::test]
async fn a_deleted_policy_holds_no_allocation_rules() {
    let case = "a deleted policy";
    let (router, _engine) = emulator();
    let ipam_id = created_ipam(case, &router).await;
    let scope_id = private_scope(case, &router, &ipam_id).await;
    let pool_id = created_pool(case, &router, &scope_id).await;
    let policy_id = created_policy(case, &router, &ipam_id).await;
    for resource_type in RESOURCE_TYPES {
        ok(
            case,
            &router,
            "ModifyIpamPolicyAllocationRules",
            &modify_params(&policy_id, REGION, resource_type, &[&pool_id]),
        )
        .await;
    }

    ok(
        case,
        &router,
        "DeleteIpamPolicy",
        &[param("IpamPolicyId", &policy_id)],
    )
    .await;
    let after = ok(
        case,
        &router,
        "GetIpamPolicyAllocationRules",
        &[param("IpamPolicyId", &policy_id)],
    )
    .await;
    assert_eq!(
        elements(&after, "locale"),
        Vec::<String>::new(),
        "case {case:?}: a policy on its way out holds no rules, got {after}"
    );

    // And a write to it is refused for the state it is in rather than performed.
    let (status, body) = call(
        &router,
        "ModifyIpamPolicyAllocationRules",
        &modify_params(&policy_id, REGION, RESOURCE_TYPES[0], &[&pool_id]),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 for a deleting policy, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "IncorrectState",
        "case {case:?}: expected IncorrectState, got {body}"
    );
}
