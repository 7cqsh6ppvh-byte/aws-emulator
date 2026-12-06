// SPDX-License-Identifier: CC0-1.0

//! What a change to a stored subscription's resources may leave a flat-rate CloudFront
//! subscription covering — never a distribution that no web ACL it covers fronts.
//!
//! RULE: for the plan family whose composition is documented — "the associated resources
//! must always include exactly one Amazon CloudFront distribution and exactly one WAF web
//! ACL. You cannot remove these required resources."
//! (`smithy_query(query="doc",shape="DisassociateResourcesFromSubscription")`) — that
//! multiplicity is EXACT and is weighed on the set every writer would leave behind, so a
//! subscription covers exactly one resource of each required kind for its whole life: a
//! removal cannot take either of them off and an addition cannot put a second of either on.
//! The resources a plan's eligibility gate weighs a distribution against are the web ACLs
//! the same SET names, so the pair a stored subscription covers is the pair the gate
//! admitted at create time, and no resource change can leave the subscription covering a
//! distribution the web ACLs it covers do not front. The refusal of a set the plan does not
//! admit is a statement about that plan: the modelled business-rule failure
//! (`ValidationException`, HTTP 400) whose sentence quotes the tier the STORED subscription
//! is on and names no resource, with nothing written.
//!
//! The OTHER side of the same pair — a CloudFront write that would take the web ACL off a
//! distribution a subscription covers — is `pricing_plan_subscription_web_acl_lock`'s, so
//! between the two suites neither half of a sold pair can be taken apart while it is sold.
//!
//! Only a cross-service suite can state the second half of that invariant: whether a web ACL
//! fronts a distribution is a fact CloudFront holds and only WAFv2 mints a web ACL ARN, so
//! this suite mounts Pricing Plan Manager beside both and asks CloudFront itself, after every
//! call, which web ACL fronts the covered distribution. The halves that need nobody — a
//! removal of a required resource refused on every published tier, and a create over a set
//! naming two resources of a required kind refused — are the Pricing Plan Manager crate's own
//! `tests/all/disassociate_no_op_removal.rs` and `tests/all/subscription_plan_composition.rs`.
//!
//! The rows differ along what the rule generalises over: the plan tier the subscription is
//! bought at (every published one), which resources it covers beside the required pair and
//! how many, which of them one removal names, where in the request's list they sit, whether
//! the request also names resources the subscription does not cover, and whether the removal
//! is one the resulting set admits.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudfront_oac_s3_origin_edge::{call, API_VERSION, CLOUDFRONT_HOST};
use crate::pricing_plan_subscription_resource_eligibility::{
    associate_web_acl, create_distribution, create_web_acl, emulator, error_code, parsed_body,
    pricing_call, ACCOUNT, CLOUDFRONT_FAMILY, NOT_ELIGIBLE_PREFIX, VALIDATION_EXCEPTION,
};

/// Every published plan tier, "`FREE`, `PRO`, `BUSINESS`, or `PREMIUM`"
/// (`smithy_query(query="doc",shape="Subscription",member="planTier")`). The free one is
/// "always activated immediately", and the paid ones are asked for under `IMMEDIATE`, so
/// every row's subscription is ACTIVE and its resources are changeable.
const FREE_TIER: &str = "FREE";
const PRO_TIER: &str = "PRO";
const BUSINESS_TIER: &str = "BUSINESS";
const PREMIUM_TIER: &str = "PREMIUM";

/// What one Pricing Plan Manager call answered: its status, its parsed body, the error class
/// it named and the concurrency token it handed out.
struct Answered {
    status: u16,
    body: Value,
    code: String,
    /// The `ETag` response header, empty when the operation sent none.
    etag: String,
}

/// One Pricing Plan Manager call, optionally under the caller's concurrency token.
async fn pricing(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
    if_match: Option<&str>,
) -> Answered {
    let answered = pricing_call(router, operation, body, if_match).await;
    Answered {
        status: answered.status,
        body: parsed_body(&answered),
        code: error_code(&answered),
        etag: answered.header("etag"),
    }
}

/// A `CreateSubscription` body naming `resources` under the CloudFront plan family at `tier`.
fn create_body(tier: &str, resources: &[String]) -> Value {
    json!({
        "planFamily": CLOUDFRONT_FAMILY,
        "planTier": tier,
        "resourceArns": resources,
        "approvalMode": "IMMEDIATE",
    })
}

/// The ARN forms the owning services mint for the other resources a CloudFront subscription
/// may cover — "other supported resources, such as Amazon Route 53 hosted zones, and
/// CloudFront KeyValueStores"
/// (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="resourceArns")`):
/// `arn:aws:route53::<account>:hostedzone/<id>` and
/// `arn:aws:cloudfront::<account>:key-value-store/<id>`.
fn hosted_zone(id: &str) -> String {
    format!("arn:aws:route53::{ACCOUNT}:hostedzone/{id}")
}
fn key_value_store(id: &str) -> String {
    format!("arn:aws:cloudfront::{ACCOUNT}:key-value-store/{id}")
}

/// A distribution ARN of the form CloudFront mints, under an id it never minted.
fn unminted_distribution(id: &str) -> String {
    format!("arn:aws:cloudfront::{ACCOUNT}:distribution/{id}")
}

/// The fixed sentence this service refuses a resource set its plan does not admit with: its
/// only variable part is the tier the subscription is on, quoted.
fn incompatible_with_tier(tier: &str) -> String {
    format!(
        "Resources are incompatible with plan tier '{tier}': modify resources or select a \
         different tier."
    )
}

/// The web ACL CloudFront ITSELF reports as fronting the distribution `id`: `WebACLId` in
/// the configuration `GetDistribution` answers with, which is the fact a subscription's
/// eligibility is weighed against. The empty string is CloudFront reporting no association.
async fn fronting_web_acl(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let read = call(
        router,
        "cloudfront",
        CLOUDFRONT_HOST,
        "GET",
        &format!("/{API_VERSION}/distribution/{id}"),
        &[],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: GetDistribution must answer the distribution's configuration, got {} \
         with {:?}",
        read.status,
        read.text()
    );
    read.element("WebACLId")
}

/// The resource ARNs a subscription body reports, in the order it reports them.
fn covered(body: &Value) -> Vec<String> {
    body["resourceArns"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|resource| resource.as_str().unwrap_or_default().to_string())
        .collect()
}

/// One row: the tier the subscription is bought at, the resources it covers beside the real
/// pair, which of the resources it covers one removal names (by position in the covered set,
/// where 0 is the distribution and 1 the web ACL that fronts it), which names the request
/// adds that the subscription does not cover, and whether the removal must be admitted.
struct Row {
    case: &'static str,
    tier: &'static str,
    extras: Vec<String>,
    removed_positions: Vec<usize>,
    removed_uncovered: Vec<String>,
    admitted: bool,
}

/// Whatever one `DisassociateResourcesFromSubscription` call does, the subscription is left
/// covering a set the create gate admits: exactly one distribution, exactly one web ACL, and
/// CloudFront reporting that web ACL as the one fronting that distribution.
#[tokio::test]
async fn a_removal_leaves_the_distribution_fronted_by_a_web_acl_the_subscription_covers() {
    let rows = vec![
        Row {
            case: "a hosted zone comes off and the pair stays",
            tier: FREE_TIER,
            extras: vec![hosted_zone("Z1REMOVAL")],
            removed_positions: vec![2],
            removed_uncovered: Vec::new(),
            admitted: true,
        },
        Row {
            case: "the web ACL that fronts the distribution cannot come off",
            tier: FREE_TIER,
            extras: vec![hosted_zone("Z2REMOVAL")],
            removed_positions: vec![1],
            removed_uncovered: Vec::new(),
            admitted: false,
        },
        Row {
            case: "the distribution cannot come off",
            tier: FREE_TIER,
            extras: vec![hosted_zone("Z3REMOVAL")],
            removed_positions: vec![0],
            removed_uncovered: Vec::new(),
            admitted: false,
        },
        Row {
            case: "the fronting web ACL cannot come off beside a hosted zone",
            tier: PRO_TIER,
            extras: vec![hosted_zone("Z4REMOVAL"), key_value_store("kvs-removal-1")],
            removed_positions: vec![1, 2],
            removed_uncovered: Vec::new(),
            admitted: false,
        },
        Row {
            case: "a KeyValueStore and a hosted zone come off at once",
            tier: PRO_TIER,
            extras: vec![key_value_store("kvs-removal-2"), hosted_zone("Z5REMOVAL")],
            removed_positions: vec![2, 3],
            removed_uncovered: Vec::new(),
            admitted: true,
        },
        Row {
            case: "the request names only resources the subscription does not cover",
            tier: BUSINESS_TIER,
            extras: vec![hosted_zone("Z6REMOVAL")],
            removed_positions: Vec::new(),
            removed_uncovered: vec![
                unminted_distribution("E1NEVERMINTED1X"),
                hosted_zone("Z6NEVERHELD"),
            ],
            admitted: true,
        },
        Row {
            case: "every optional resource comes off, leaving the pair",
            tier: BUSINESS_TIER,
            extras: vec![
                hosted_zone("Z7REMOVALA"),
                hosted_zone("Z7REMOVALB"),
                key_value_store("kvs-removal-3"),
            ],
            removed_positions: vec![2, 3, 4],
            removed_uncovered: Vec::new(),
            admitted: true,
        },
        Row {
            case: "the fronting web ACL named behind a resource the subscription never covered",
            tier: PREMIUM_TIER,
            extras: Vec::new(),
            removed_positions: vec![1],
            removed_uncovered: vec![hosted_zone("Z8NEVERHELD")],
            admitted: false,
        },
        Row {
            case: "both required resources at once",
            tier: PREMIUM_TIER,
            extras: vec![hosted_zone("Z9REMOVAL")],
            removed_positions: vec![0, 1],
            removed_uncovered: Vec::new(),
            admitted: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let Row {
            case,
            tier,
            extras,
            removed_positions,
            removed_uncovered,
            admitted,
        } = row;
        // A router of its own per row: a resource is covered by at most one subscription, so
        // rows are independent accounts rather than one.
        let router = emulator();
        let web_acl = create_web_acl(&router, case, &format!("removal-acl-{index}")).await;
        let (distribution_id, distribution) =
            create_distribution(&router, case, &format!("removal-distribution-{index}")).await;
        associate_web_acl(&router, case, &distribution_id, &web_acl).await;

        let mut held = vec![distribution.clone(), web_acl.clone()];
        held.extend(extras.iter().cloned());
        let created = pricing(&router, "CreateSubscription", &create_body(tier, &held), None).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: a subscription over the real pair must be created, got {} {} {}",
            created.status, created.code, created.body
        );
        let arn = created.body["arn"].as_str().unwrap_or_default().to_string();
        assert!(
            !arn.is_empty(),
            "case {case:?}: the created subscription reports no arn: {}",
            created.body
        );
        assert!(
            !created.etag.is_empty(),
            "case {case:?}: the created subscription reports no ETag: {}",
            created.body
        );

        let mut removed: Vec<String> = removed_positions
            .iter()
            .map(|position| held[*position].clone())
            .collect();
        removed.extend(removed_uncovered.iter().cloned());
        let retained: Vec<String> = held
            .iter()
            .filter(|resource| !removed.contains(resource))
            .cloned()
            .collect();

        let answered = pricing(
            &router,
            "DisassociateResourcesFromSubscription",
            &json!({"arn": arn, "resourceArns": removed}),
            Some(&created.etag),
        )
        .await;

        if *admitted {
            assert_eq!(
                answered.status, 200,
                "case {case:?}: the removal must be admitted, got {} {} {}",
                answered.status, answered.code, answered.body
            );
            assert_eq!(
                covered(&answered.body),
                retained,
                "case {case:?}: expected the retained set {retained:?}, got {}",
                answered.body
            );
            // A removal that took something off IS a write; one that took nothing off is not.
            let (expected_status, moved) = if retained == held {
                ("ACTIVE", false)
            } else {
                ("SYNC_IN_PROGRESS", true)
            };
            assert_eq!(
                answered.body["status"].as_str(),
                Some(expected_status),
                "case {case:?}: expected the status {expected_status:?}, got {}",
                answered.body
            );
            assert_eq!(
                answered.etag != created.etag,
                moved,
                "case {case:?}: expected the token to move: {moved}; it was {:?} and is {:?}",
                created.etag,
                answered.etag
            );
        } else {
            assert_eq!(
                answered.status, 400,
                "case {case:?}: the removal must be refused, got {} {} {}",
                answered.status, answered.code, answered.body
            );
            assert_eq!(
                answered.code, VALIDATION_EXCEPTION,
                "case {case:?}: expected {VALIDATION_EXCEPTION}, got {} {}",
                answered.code, answered.body
            );
            let expected = incompatible_with_tier(tier);
            assert_eq!(
                answered.body["message"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected the message {expected:?}, got {}",
                answered.body
            );
            assert!(
                !answered.body["message"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with(NOT_ELIGIBLE_PREFIX),
                "case {case:?}: a refusal about the resulting SET must not be worded as the \
                 per-resource one, got {}",
                answered.body
            );
        }

        // THE INVARIANT, whichever way the call went: what the subscription is left covering
        // is a set this service would sell — the required pair, with the distribution fronted
        // by the web ACL the subscription covers, as CloudFront itself reports it.
        let read = pricing(&router, "GetSubscription", &json!({"arn": arn}), None).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the subscription must still be readable, got {} {} {}",
            read.status, read.code, read.body
        );
        let stored = covered(&read.body);
        let expected_stored = if *admitted { &retained } else { &held };
        assert_eq!(
            &stored, expected_stored,
            "case {case:?}: expected the stored set {expected_stored:?}, got {stored:?}"
        );
        let fronting = fronting_web_acl(&router, case, &distribution_id).await;
        assert_eq!(
            fronting, web_acl,
            "case {case:?}: CloudFront must still report {web_acl:?} as fronting the covered \
             distribution, got {fronting:?}"
        );
        assert!(
            stored.contains(&distribution) && stored.contains(&fronting),
            "case {case:?}: the subscription must still cover its distribution {distribution:?} \
             and the web ACL {fronting:?} fronting it, got {stored:?}"
        );

        // A refused removal is INERT: the record is exactly the one the caller held a token
        // for, so the same token still admits a call.
        if !*admitted {
            assert_eq!(
                read.etag, created.etag,
                "case {case:?}: a refused removal must not mint a new token; it was {:?} and \
                 is {:?}",
                created.etag, read.etag
            );
            assert_eq!(
                read.body, created.body,
                "case {case:?}: a refused removal must change nothing, got {}",
                read.body
            );
        }
    }
}

/// The chain a removal would have to walk to strip the web ACL fronting a still-covered
/// distribution, link by link: the set it starts from is not a set this service sells, the
/// second web ACL cannot join a stored subscription either, and the removal of the one web
/// ACL a subscription covers is refused — so the state the chain ends in is unreachable.
#[tokio::test]
async fn no_writer_leaves_a_cloudfront_subscription_covering_a_second_web_acl() {
    let router = emulator();
    let case = "two web ACLs, one of them fronting the distribution";

    let fronting = create_web_acl(&router, case, "chain-acl-fronting").await;
    let other = create_web_acl(&router, case, "chain-acl-other").await;
    let (distribution_id, distribution) =
        create_distribution(&router, case, "chain-distribution").await;
    associate_web_acl(&router, case, &distribution_id, &fronting).await;

    // LINK 1 — the set the chain starts from: the real pair plus a SECOND web ACL. The
    // family's composition admits exactly one resource of each kind it requires, so this is
    // not a set this service sells, and the refused create stores nothing.
    let refused = pricing(
        &router,
        "CreateSubscription",
        &create_body(
            FREE_TIER,
            &[distribution.clone(), fronting.clone(), other.clone()],
        ),
        None,
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "case {case:?}: a set naming two web ACLs must be refused, got {} {} {}",
        refused.status, refused.code, refused.body
    );
    assert_eq!(
        refused.code, VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {} {}",
        refused.code, refused.body
    );
    let expected = incompatible_with_tier(FREE_TIER);
    assert_eq!(
        refused.body["message"].as_str(),
        Some(expected.as_str()),
        "case {case:?}: expected the message {expected:?}, got {}",
        refused.body
    );
    let listed = pricing(&router, "ListSubscriptions", &json!({}), None).await;
    assert_eq!(
        listed.body["subscriptionSummaries"]
            .as_array()
            .map_or(0, Vec::len),
        0,
        "case {case:?}: the refused create must have stored nothing, got {}",
        listed.body
    );

    // The pair alone IS such a set.
    let created = pricing(
        &router,
        "CreateSubscription",
        &create_body(FREE_TIER, &[distribution.clone(), fronting.clone()]),
        None,
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the real pair must be sold, got {} {} {}",
        created.status, created.code, created.body
    );
    let arn = created.body["arn"].as_str().unwrap_or_default().to_string();
    assert!(
        !arn.is_empty(),
        "case {case:?}: the created subscription reports no arn: {}",
        created.body
    );

    // LINK 2 — the second web ACL cannot be added to the stored subscription either: the
    // addition is weighed on the set it would leave covered, which the composition refuses.
    let added = pricing(
        &router,
        "AssociateResourcesToSubscription",
        &json!({"arn": arn, "resourceArns": [other.clone()]}),
        Some(&created.etag),
    )
    .await;
    assert_eq!(
        added.status, 400,
        "case {case:?}: adding a second web ACL must be refused, got {} {} {}",
        added.status, added.code, added.body
    );
    assert_eq!(
        added.code, VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {} {}",
        added.code, added.body
    );
    assert_eq!(
        added.body["message"].as_str(),
        Some(expected.as_str()),
        "case {case:?}: expected the message {expected:?}, got {}",
        added.body
    );

    // LINK 3 — so the only web ACL the subscription covers is the one fronting its
    // distribution, and a removal naming it is refused.
    let removal = pricing(
        &router,
        "DisassociateResourcesFromSubscription",
        &json!({"arn": arn, "resourceArns": [fronting.clone()]}),
        Some(&created.etag),
    )
    .await;
    assert_eq!(
        removal.status, 400,
        "case {case:?}: removing the fronting web ACL must be refused, got {} {} {}",
        removal.status, removal.code, removal.body
    );
    assert_eq!(
        removal.code, VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {} {}",
        removal.code, removal.body
    );
    assert_eq!(
        removal.body["message"].as_str(),
        Some(expected.as_str()),
        "case {case:?}: expected the message {expected:?}, got {}",
        removal.body
    );

    // Nothing was written by either refusal, and the subscription still covers the real pair.
    let read = pricing(&router, "GetSubscription", &json!({"arn": arn}), None).await;
    assert_eq!(
        read.body, created.body,
        "case {case:?}: the refused calls must have changed nothing, got {}",
        read.body
    );
    assert_eq!(
        read.etag, created.etag,
        "case {case:?}: a refused call must not mint a new token; it was {:?} and is {:?}",
        created.etag, read.etag
    );
    assert_eq!(
        covered(&read.body),
        vec![distribution.clone(), fronting.clone()],
        "case {case:?}: expected the subscription to cover the pair, got {}",
        read.body
    );
    let fronting_now = fronting_web_acl(&router, case, &distribution_id).await;
    assert_eq!(
        fronting_now, fronting,
        "case {case:?}: CloudFront must still report {fronting:?} as fronting the covered \
         distribution, got {fronting_now:?}"
    );
}
