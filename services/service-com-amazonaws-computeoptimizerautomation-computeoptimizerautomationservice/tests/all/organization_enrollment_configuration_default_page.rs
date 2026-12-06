// SPDX-License-Identifier: CC0-1.0

//! The page `ListOrganizationEnrollmentConfigurations` serves a request that
//! names no `maxResults`.
//!
//! The rule: a listing serves a request carrying no `maxResults` the page size
//! that operation's OWN `maxResults` member documents as its default, so the
//! page holds `min(that default, what the request selects)` items and carries a
//! `nextToken` exactly while items remain past it — and that default is not a
//! cap, so a request that names a size is served that size whatever the default
//! is. This member documents a thousand ("The maximum number of organization
//! enrollment configurations to return in a single response. If you don't
//! specify a value, the default is 1,000" —
//! `smithy_query(query="shape",shape="ListOrganizationEnrollmentConfigurationsRequest")`),
//! ten times what most of this service's listings document, and the store it
//! pages over holds at most that many configurations
//! ([`state::MAX_ORGANIZATION_ENROLLMENT_CONFIGURATIONS`]), so a defaulted
//! request is served every configuration its `targetType` selects.
//!
//! The rows span what the rule generalises over: the number of stored
//! configurations (none, one, more than the hundred the sibling listings
//! default to, and the store filled to its documented maximum), the target type
//! each configuration is stored on (member accounts, organizational units and
//! the organization root), the selection the request makes (each
//! `OrganizationTargetType` and none at all), and the page size a request names
//! (none, the smallest any model admits, a size inside every modelled range,
//! the default the sibling listings document, one short of what is stored,
//! exactly what is stored, and the largest page this member's `@range` admits).
//!
//! [`crate::documented_default_page_size`] drives this listing beside the other
//! three defaults of this service, one store size each; this suite is about this
//! operation across the whole span above. Every case drives the service the way a
//! client does — an awsJson1_0 `POST /` through the same [`MultiServiceRouter`]
//! the emulator binary mounts — using the harness `automation_rule_lifecycle`
//! owns.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_rule_lifecycle::{call_ok, emulator_with_engine, is_next_token};

/// The default this operation's own `maxResults` member documents, spelled out
/// here rather than imported from the crate, so the constant the handler reads
/// cannot be what makes these cases pass.
const DOCUMENTED_DEFAULT: usize = 1_000;

/// The largest page the member's `range(min: 1, max: 1000)` admits.
const MODELLED_CEILING: i32 = 1_000;

/// The default most `maxResults` members of this service document, and the page
/// every other paginated listing here serves a request naming none — a size this
/// listing must serve when a request NAMES it, and must not fall back to when a
/// request names nothing.
const SHARED_DEFAULT: i32 = 100;

/// Both `OrganizationRuleMode` values
/// (`smithy_query(query="shape",shape="OrganizationRuleMode")`). The seeded
/// configurations alternate between them, so the mode each row reports is not
/// one constant.
const RULE_MODES: [&str; 2] = ["AnyAllowed", "NoneAllowed"];

/// The `OrganizationTargetType` values
/// (`smithy_query(query="shape",shape="OrganizationTargetType")`).
const TARGET_TYPE_ACCOUNT: &str = "Account";
const TARGET_TYPE_ORGANIZATIONAL_UNIT: &str = "OrganizationalUnit";

/// The page size the totals are walked at: neither default nor one, so the
/// sequence a case compares its defaulted page against is known independently of
/// the page the default sizes.
const WALK_PAGE_SIZE: i32 = 7;

/// A ceiling on the pages of one walk, so a non-advancing token fails a case
/// instead of hanging it.
const MAX_PAGES: usize = 2_000;

/// `n` distinct member-account target ids in the modelled `AccountId` form
/// (`^[0-9]{12}$`), none of them the account this emulator serves — that one is
/// the organization's management account, which no configuration may target.
fn account_target_ids(n: usize) -> Vec<String> {
    (0..n)
        .map(|index| format!("{:012}", 700_000_000_000u64 + index as u64))
        .collect()
}

/// `n` distinct node target ids in the modelled `OrganizationalUnitId` form
/// (`^(r-[0-9a-z]{4,32}|ou-[0-9a-z]{4,32}-[a-z0-9]{8,32})$`): the organization
/// root first — a configuration stored on it is reported under
/// `OrganizationalUnit` as well — then organizational units.
fn node_target_ids(n: usize) -> Vec<String> {
    (0..n)
        .map(|index| {
            if index == 0 {
                "r-abcd".to_string()
            } else {
                format!("ou-abcd-{index:08}")
            }
        })
        .collect()
}

/// The rule mode the `index`-th seeded configuration carries.
fn rule_mode(index: usize) -> &'static str {
    RULE_MODES[index % RULE_MODES.len()]
}

/// A router holding one organization enrollment configuration on each of
/// `accounts` member accounts and on each of `nodes` organization nodes, every
/// one of them stored over the wire through
/// `PutOrganizationEnrollmentConfiguration`.
async fn emulator_with_configurations(accounts: usize, nodes: usize) -> MultiServiceRouter {
    let (router, _engine) = emulator_with_engine();
    for (index, account_id) in account_target_ids(accounts).into_iter().enumerate() {
        put_configuration(&router, &json!({"accountId": account_id}), rule_mode(index)).await;
    }
    for (index, node_id) in node_target_ids(nodes).into_iter().enumerate() {
        put_configuration(
            &router,
            &json!({"organizationalUnitId": node_id}),
            rule_mode(index),
        )
        .await;
    }
    router
}

/// Store `mode` on `target`.
async fn put_configuration(router: &MultiServiceRouter, target: &Value, mode: &str) {
    call_ok(
        router,
        "PutOrganizationEnrollmentConfiguration",
        &json!({"target": target, "organizationRuleMode": mode}),
        "seed-configurations",
    )
    .await;
}

/// How many of the `accounts` account configurations and `nodes` node
/// configurations a request selecting `target_type` reports: `Account` the ones
/// on accounts, `OrganizationalUnit` the ones on OUs and on the root, and a
/// request naming no target type "returns configurations for every target type".
fn selected(target_type: Option<&str>, accounts: usize, nodes: usize) -> usize {
    match target_type {
        None => accounts + nodes,
        Some(wanted) if wanted == TARGET_TYPE_ACCOUNT => accounts,
        Some(_) => nodes,
    }
}

/// The three selections the listing admits: each `OrganizationTargetType`, and
/// no target type at all.
fn selections() -> [(&'static str, Option<&'static str>); 3] {
    [
        ("no-target-type", None),
        ("target-type-Account", Some(TARGET_TYPE_ACCOUNT)),
        (
            "target-type-OrganizationalUnit",
            Some(TARGET_TYPE_ORGANIZATIONAL_UNIT),
        ),
    ]
}

/// One page of the listing: `target_type` selects, `max_results` sizes (a case
/// naming `None` sends no member at all, which is what the documented default is
/// about) and `next_token` resumes.
async fn list_page(
    router: &MultiServiceRouter,
    target_type: Option<&str>,
    max_results: Option<i32>,
    next_token: Option<&str>,
    case: &str,
) -> Value {
    let mut request = json!({});
    if let Some(target_type) = target_type {
        request["targetType"] = json!(target_type);
    }
    if let Some(max_results) = max_results {
        request["maxResults"] = json!(max_results);
    }
    if let Some(next_token) = next_token {
        request["nextToken"] = json!(next_token);
    }
    call_ok(
        router,
        "ListOrganizationEnrollmentConfigurations",
        &request,
        case,
    )
    .await
}

/// The configurations one response reports.
fn items_of(body: &Value) -> Vec<Value> {
    body.get("organizationEnrollmentConfigurations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `nextToken` one response carries, asserting its modelled form.
fn token_of(body: &Value, case: &str) -> Option<String> {
    let token = body.get("nextToken").and_then(Value::as_str)?;
    assert!(
        is_next_token(token),
        "case {case:?}: nextToken must match ^[A-Za-z0-9+/=]+$, got {token:?}"
    );
    Some(token.to_string())
}

/// Every configuration a selection reports, walked at [`WALK_PAGE_SIZE`] — a
/// size that is neither default, so the sequence a case compares its defaulted
/// page against is not the computation under test.
async fn walk_every_configuration(
    router: &MultiServiceRouter,
    target_type: Option<&str>,
    case: &str,
) -> Vec<Value> {
    let limit = usize::try_from(WALK_PAGE_SIZE).expect("the walk page size is a positive count");
    let mut walked: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let page = list_page(
            router,
            target_type,
            Some(WALK_PAGE_SIZE),
            token.as_deref(),
            case,
        )
        .await;
        let items = items_of(&page);
        assert!(
            items.len() <= limit,
            "case {case:?}: a page holds at most maxResults={WALK_PAGE_SIZE} configurations, got {}",
            items.len()
        );
        walked.extend(items);
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case {case:?}: the walk must terminate, walked {} configurations over {pages} pages",
            walked.len()
        );
        token = token_of(&page, case);
        if token.is_none() {
            return walked;
        }
    }
}

/// A request naming no `maxResults` is served the page this member documents:
/// every configuration its target type selects while fewer than a thousand are
/// stored — which the store's own maximum guarantees — and no continuation token
/// with them.
#[tokio::test]
async fn an_absent_max_results_is_served_the_thousand_configurations_the_member_documents() {
    // (case, configurations stored on accounts, configurations stored on nodes).
    // The last row fills the store to the maximum it holds, which is the
    // thousand this member documents, so a defaulted page covers it whole.
    let stores: [(&str, usize, usize); 4] = [
        ("an-empty-store", 0, 0),
        ("one-configuration", 1, 0),
        ("more-than-the-sibling-listings-default-page", 80, 70),
        (
            "the-store-at-its-documented-maximum",
            state::MAX_ORGANIZATION_ENROLLMENT_CONFIGURATIONS / 2,
            state::MAX_ORGANIZATION_ENROLLMENT_CONFIGURATIONS
                - state::MAX_ORGANIZATION_ENROLLMENT_CONFIGURATIONS / 2,
        ),
    ];

    for (store, accounts, nodes) in stores {
        let router = emulator_with_configurations(accounts, nodes).await;
        for (selection, target_type) in selections() {
            let case = format!("{store}/{selection}");
            let every = walk_every_configuration(&router, target_type, &case).await;
            let total = every.len();
            assert_eq!(
                total,
                selected(target_type, accounts, nodes),
                "case {case:?}: the fixture must leave this selection {} configurations, got \
                 {total}",
                selected(target_type, accounts, nodes)
            );

            let defaulted = list_page(&router, target_type, None, None, &case).await;
            let served = items_of(&defaulted);
            assert_eq!(
                served.len(),
                total.min(DOCUMENTED_DEFAULT),
                "case {case:?}: a request naming no maxResults must be served \
                 min({DOCUMENTED_DEFAULT}, {total}) configurations, got {}",
                served.len()
            );
            assert_eq!(
                served,
                every[..served.len()].to_vec(),
                "case {case:?}: the defaulted page must be the front of the sequence this listing \
                 pages, got {served:?}"
            );
            assert_eq!(
                token_of(&defaulted, &case).is_some(),
                total > served.len(),
                "case {case:?}: a token belongs on the defaulted page exactly while \
                 configurations remain past it, got {defaulted}"
            );
        }
    }
}

/// The documented default is what an ABSENT `maxResults` takes, not a cap: a
/// request that names a size is served that size — including the hundred the
/// sibling listings default to, and the largest page this member's range admits
/// — and carries a token exactly while configurations remain.
#[tokio::test]
async fn a_named_max_results_is_served_as_asked_rather_than_the_documented_default() {
    let (accounts, nodes) = (80usize, 70usize);
    let router = emulator_with_configurations(accounts, nodes).await;

    for (selection, target_type) in selections() {
        let total = selected(target_type, accounts, nodes);
        let asked_total = i32::try_from(total).expect("the fixture stores a small count");
        // (case, the maxResults the request names)
        let sizes: [(&str, i32); 6] = [
            ("the-smallest-page-the-range-admits", 1),
            ("inside-every-modelled-range", WALK_PAGE_SIZE),
            ("the-default-the-sibling-listings-document", SHARED_DEFAULT),
            ("one-short-of-what-is-stored", asked_total - 1),
            ("exactly-what-is-stored", asked_total),
            ("the-modelled-ceiling", MODELLED_CEILING),
        ];

        for (named, max_results) in sizes {
            let case = format!("{selection}/{named}");
            let page = list_page(&router, target_type, Some(max_results), None, &case).await;
            let served = items_of(&page).len();
            let asked = usize::try_from(max_results).expect("every case names a positive size");
            assert_eq!(
                served,
                total.min(asked),
                "case {case:?}: maxResults={max_results} must be served min({asked}, {total}) \
                 configurations, got {served}"
            );
            assert_eq!(
                token_of(&page, &case).is_some(),
                total > served,
                "case {case:?}: a token belongs on the page exactly while configurations remain, \
                 got {page}"
            );
        }
    }
}

/// The defaulted page and the pages of a walk report the SAME configurations:
/// resuming with the token a sub-default page minted reaches exactly the
/// configurations the defaulted page carries past that point, each once.
#[tokio::test]
async fn a_walk_in_small_pages_reports_what_one_defaulted_page_carries() {
    let (accounts, nodes) = (80usize, 70usize);
    let router = emulator_with_configurations(accounts, nodes).await;

    for (selection, target_type) in selections() {
        let case = format!("{selection}/resumed");
        let defaulted = items_of(&list_page(&router, target_type, None, None, &case).await);
        let walked = walk_every_configuration(&router, target_type, &case).await;
        assert_eq!(
            walked, defaulted,
            "case {case:?}: the pages of a walk must report what one defaulted page carries, got \
             {} walked against {} on the defaulted page",
            walked.len(),
            defaulted.len()
        );

        // The first small page, then its token: the rest of the sequence must be
        // exactly what the defaulted page carries past that page.
        let first = list_page(&router, target_type, Some(1), None, &case).await;
        let token = token_of(&first, &case).expect("configurations remain past a one-item page");
        let resumed = walk_resumed(&router, target_type, &token, &case).await;
        assert_eq!(
            resumed,
            defaulted[1..].to_vec(),
            "case {case:?}: the resumed walk must report every configuration past the first, got \
             {} against {}",
            resumed.len(),
            defaulted.len() - 1
        );
    }
}

/// The configurations reached by resuming at `token`, walked at
/// [`WALK_PAGE_SIZE`].
async fn walk_resumed(
    router: &MultiServiceRouter,
    target_type: Option<&str>,
    token: &str,
    case: &str,
) -> Vec<Value> {
    let mut walked: Vec<Value> = Vec::new();
    let mut next = Some(token.to_string());
    let mut pages = 0usize;
    while let Some(token) = next {
        let page = list_page(
            router,
            target_type,
            Some(WALK_PAGE_SIZE),
            Some(&token),
            case,
        )
        .await;
        walked.extend(items_of(&page));
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case {case:?}: the resumed walk must terminate, walked {} configurations over \
             {pages} pages",
            walked.len()
        );
        next = token_of(&page, case);
    }
    walked
}
