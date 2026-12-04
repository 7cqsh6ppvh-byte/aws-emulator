// SPDX-License-Identifier: CC0-1.0

//! A page walk whose sequence SHRINKS between two of its pages.
//!
//! The rule: a `nextToken` names the ITEM the previous page stopped after — by
//! the position the store gave it, which it keeps while the store holds it, or
//! by the key the sequence is ordered on — rather than a count of the items
//! currently in front of it. So an item that LEAVES a listing's sequence between
//! two pages of one walk leaves every item after it exactly where the token
//! already names it. Walking a listing while it loses items therefore reports
//! every item that is still in the sequence when the walk reaches it, in order,
//! each exactly once — never ending with a live item that no page reported,
//! which a client reads as the authoritative end of the result set.
//!
//! The rows span the two ways an item leaves a sequence a STORE of this service
//! holds in the order it received its items, each over several page sizes,
//! several positions of the item removed (one the walk has already served, the
//! one the cursor stopped at, one still ahead of it) and several pages of the
//! walk to remove it after:
//!
//! * a rule deleted by `DeleteAutomationRule`, out of the creation-ordered rule
//!   store `ListAutomationRules` pages — unfiltered and with a filter that
//!   selects a subset of it;
//! * a member account's analysis output dropping out of the caller's retrieval
//!   scope on `DisassociateAccounts`, out of the sequences
//!   `ListRecommendedActions` and `ListAutomationRulePreview` page.
//!
//! The listings whose sequence is ordered by a KEY of their items — the account
//! listing and the organization enrollment configurations — are walked across a
//! write by [`crate::page_walk_across_writes`], which owns that half of the
//! rule.
//!
//! Every case drives the service the way a client does — an awsJson1_0 `POST /`
//! through the same [`MultiServiceRouter`] the emulator binary mounts — using
//! the harness `automation_rule_lifecycle` owns.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_rule_lifecycle::{
    call_ok, create_rule, emulator_with_engine, is_next_token, member, string_member,
};
use crate::recommended_actions::{action_id, record, stored, MEMBER_ACCOUNT_ID};

/// A ceiling on the pages of one walk, so a token that never advances fails the
/// case instead of hanging it.
const MAX_PAGES: usize = 100;

/// The two `AutomationRuleStatus` values the create takes
/// (`smithy_query(query="shape",shape="AutomationRuleStatus")`), so a filtered
/// walk has rules it selects and rules it does not.
const RULE_STATUSES: [&str; 2] = ["Active", "Inactive"];

/// The `RecommendedActionType` value the recorded fixtures carry
/// (`smithy_query(query="shape",shape="RecommendedActionType")`).
const ACTION_TYPE: &str = "UpgradeEbsVolumeType";

/// What a case removes from a listing's sequence in the middle of one walk, as
/// the call that removes it.
enum Removal {
    /// `DeleteAutomationRule` on one stored rule.
    Rule { rule_arn: String, revision: i64 },
    /// `DisassociateAccounts` on one member account, which takes that account's
    /// analysis output out of the caller's retrieval scope.
    Accounts { account_ids: Vec<String> },
}

impl Removal {
    /// Perform the removal over the wire.
    async fn apply(&self, router: &MultiServiceRouter, case: &str) {
        match self {
            Removal::Rule { rule_arn, revision } => {
                call_ok(
                    router,
                    "DeleteAutomationRule",
                    &json!({"ruleArn": rule_arn, "ruleRevision": revision}),
                    case,
                )
                .await;
            }
            Removal::Accounts { account_ids } => {
                call_ok(
                    router,
                    "DisassociateAccounts",
                    &json!({"accountIds": account_ids}),
                    case,
                )
                .await;
            }
        }
    }
}

/// One paginated listing, as the walk below drives it.
struct Listing<'a> {
    operation: &'a str,
    /// Everything but `maxResults` and `nextToken`: the selection the walk is
    /// taken over, which every page of one walk repeats.
    request: Value,
    /// The output member the page lands in.
    items: &'a str,
    /// The member that identifies one reported item.
    id: &'a str,
}

/// Walk `listing` to its end at `page_size`, applying `removal` right after page
/// `remove_after_page`, and answer the ids the walk reported in order together
/// with the ids it had already reported when the removal happened.
///
/// The walk also pins what every page of any walk must satisfy: a page holds at
/// most `page_size` items, a page that carries a token is FULL (it was cut by
/// the page size, not by the end of the sequence), and every token it mints is a
/// `NextToken` the model admits.
async fn walk_across(
    router: &MultiServiceRouter,
    listing: &Listing<'_>,
    page_size: i32,
    removal: &Removal,
    remove_after_page: usize,
    case: &str,
) -> (Vec<String>, Vec<String>) {
    let limit = usize::try_from(page_size).expect("a page size is a positive count");
    let mut reported: Vec<String> = Vec::new();
    let mut reported_before_removal: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;

    loop {
        let mut request = listing.request.clone();
        request["maxResults"] = json!(page_size);
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let body = call_ok(router, listing.operation, &request, case).await;
        let page: Vec<String> = member(&body, listing.items)
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|item| string_member(item, listing.id))
            .collect();
        assert!(
            page.len() <= limit,
            "case {case:?}: a page holds at most {limit} items, got {} in {body}",
            page.len()
        );
        reported.extend_from_slice(&page);
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case {case:?}: the walk must terminate, got {} items over {pages} pages",
            reported.len()
        );

        token = member(&body, "nextToken").as_str().map(str::to_string);
        if let Some(token) = &token {
            assert!(
                is_next_token(token),
                "case {case:?}: a minted token must match ^[A-Za-z0-9+/=]+$, got {token:?}"
            );
            assert_eq!(
                page.len(),
                limit,
                "case {case:?}: page {pages} carries a token, so it was cut by the page size and \
                 must hold {limit} items, got {}",
                page.len()
            );
        }

        if pages == remove_after_page {
            reported_before_removal = reported.clone();
            removal.apply(router, case).await;
        }
        if token.is_none() {
            break;
        }
    }

    assert!(
        pages > remove_after_page,
        "case {case:?}: the walk must RESUME after the removal for the case to be about resuming \
         across it, got {pages} pages with the removal after page {remove_after_page}"
    );
    (reported, reported_before_removal)
}

/// What a walk across a removal must report: every item of `sequence` — the
/// sequence the walk was taken over, in its order — except the ones `removed`
/// took out before the walk reached them.
fn expected_across(
    sequence: &[String],
    removed: &BTreeSet<String>,
    reported_before_removal: &[String],
) -> Vec<String> {
    sequence
        .iter()
        .filter(|id| !removed.contains(*id) || reported_before_removal.contains(id))
        .cloned()
        .collect()
}

/// Assert the walk reported exactly the items that remained, in order and each
/// once.
fn assert_walk_whole(reported: &[String], expected: &[String], case: &str) {
    assert_eq!(
        reported,
        expected,
        "case {case:?}: a removal mid-walk hides no later item, so the walk must report \
         {expected:?}, in that order and each once, got {reported:?}"
    );
    let distinct: BTreeSet<&String> = reported.iter().collect();
    assert_eq!(
        distinct.len(),
        reported.len(),
        "case {case:?}: no item is served twice by one walk, got {reported:?}"
    );
}

// ---------------------------------------------------------------------------
// A rule deleted between two pages of one ListAutomationRules walk
// ---------------------------------------------------------------------------

/// One `ListAutomationRules` case: how many rules the walk is taken over, the
/// page size, which rule is deleted and after which page.
struct RuleCase {
    case: &'static str,
    rules: usize,
    page_size: i32,
    /// The rule deleted, by its index in creation order.
    deleted: usize,
    remove_after_page: usize,
    /// Select only the rules whose status is this one, or walk every rule.
    status_filter: Option<&'static str>,
}

/// Deleting a rule between two pages of one `ListAutomationRules` walk hides no
/// other rule from that walk.
///
/// The rows span the positions a deleted rule can hold relative to the cursor —
/// a rule the walk has already reported (the first, and one in the middle), the
/// rule the cursor itself names, and one still ahead of the walk — at page sizes
/// of one, two and three, deleting after the first page and later in the walk,
/// and over a filtered selection as well as the whole store.
#[tokio::test]
async fn deleting_a_rule_mid_walk_hides_no_other_rule_from_the_walk() {
    let cases: [RuleCase; 9] = [
        RuleCase {
            case: "the-first-rule-already-served-at-a-page-of-one",
            rules: 3,
            page_size: 1,
            deleted: 0,
            remove_after_page: 1,
            status_filter: None,
        },
        RuleCase {
            case: "the-first-rule-already-served-at-a-page-of-two",
            rules: 5,
            page_size: 2,
            deleted: 0,
            remove_after_page: 1,
            status_filter: None,
        },
        RuleCase {
            case: "a-middle-rule-already-served",
            rules: 5,
            page_size: 2,
            deleted: 1,
            remove_after_page: 1,
            status_filter: None,
        },
        RuleCase {
            case: "the-rule-the-cursor-names",
            rules: 5,
            page_size: 2,
            deleted: 2,
            remove_after_page: 1,
            status_filter: None,
        },
        RuleCase {
            case: "a-rule-still-ahead-of-the-walk",
            rules: 5,
            page_size: 1,
            deleted: 4,
            remove_after_page: 1,
            status_filter: None,
        },
        RuleCase {
            case: "the-first-rule-deleted-later-in-the-walk",
            rules: 6,
            page_size: 1,
            deleted: 0,
            remove_after_page: 3,
            status_filter: None,
        },
        RuleCase {
            case: "the-last-rule-of-a-two-rule-sequence",
            rules: 2,
            page_size: 1,
            deleted: 1,
            remove_after_page: 1,
            status_filter: None,
        },
        RuleCase {
            case: "a-selected-rule-of-a-filtered-walk",
            rules: 6,
            page_size: 1,
            deleted: 0,
            remove_after_page: 1,
            status_filter: Some(RULE_STATUSES[0]),
        },
        RuleCase {
            case: "a-rule-the-filter-drops-anyway",
            rules: 6,
            page_size: 2,
            deleted: 1,
            remove_after_page: 1,
            status_filter: Some(RULE_STATUSES[0]),
        },
    ];

    for case in cases {
        let (router, _engine) = emulator_with_engine();

        // The rules, in creation order, alternating between the two modelled
        // statuses so a filtered walk selects a subset of the store.
        let mut created: Vec<(String, i64, &str)> = Vec::with_capacity(case.rules);
        for index in 0..case.rules {
            let status = RULE_STATUSES[index % RULE_STATUSES.len()];
            let (rule_arn, revision) = create_rule(
                &router,
                &format!("removal-walk-{index}"),
                status,
                &json!([]),
                case.case,
            )
            .await;
            created.push((rule_arn, revision, status));
        }

        let mut request = json!({});
        if let Some(status) = case.status_filter {
            request["filters"] = json!([{"name": "Status", "values": [status]}]);
        }
        let listing = Listing {
            operation: "ListAutomationRules",
            request,
            items: "automationRules",
            id: "ruleArn",
        };

        // The sequence the walk is taken over: the rules the request selects, in
        // creation order.
        let sequence: Vec<String> = created
            .iter()
            .filter(|(_, _, status)| case.status_filter.is_none_or(|wanted| wanted == *status))
            .map(|(rule_arn, _, _)| rule_arn.clone())
            .collect();
        let (deleted_arn, deleted_revision, _) = created
            .get(case.deleted)
            .expect("the case names a rule it created")
            .clone();
        let removal = Removal::Rule {
            rule_arn: deleted_arn.clone(),
            revision: deleted_revision,
        };

        let (reported, before) = walk_across(
            &router,
            &listing,
            case.page_size,
            &removal,
            case.remove_after_page,
            case.case,
        )
        .await;

        let removed: BTreeSet<String> = [deleted_arn.clone()].into_iter().collect();
        assert_walk_whole(
            &reported,
            &expected_across(&sequence, &removed, &before),
            case.case,
        );

        // And the store agrees: every rule the walk reported but the deleted one
        // is still there to be read, and the deleted one is gone.
        let whole = call_ok(
            &router,
            "ListAutomationRules",
            &json!({"maxResults": 100}),
            case.case,
        )
        .await;
        let live: BTreeSet<String> = member(&whole, "automationRules")
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|rule| string_member(rule, "ruleArn"))
            .collect();
        assert!(
            !live.contains(&deleted_arn),
            "case {:?}: the deleted rule must be gone from the store, got {live:?}",
            case.case
        );
        for rule_arn in &sequence {
            if *rule_arn == deleted_arn {
                continue;
            }
            assert!(
                live.contains(rule_arn) && reported.contains(rule_arn),
                "case {:?}: {rule_arn} is still stored, so the walk must have reported it; got \
                 {reported:?}",
                case.case
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Analysis output leaving the caller's scope between two pages of one walk
// ---------------------------------------------------------------------------

/// The two listings that page the recorded analysis output: the listing of the
/// actions themselves, and the preview of what a rule would act on, which pages
/// the very same selection.
fn action_listing(operation: &'static str) -> Listing<'static> {
    match operation {
        "ListRecommendedActions" => Listing {
            operation,
            request: json!({}),
            items: "recommendedActions",
            id: "recommendedActionId",
        },
        "ListAutomationRulePreview" => Listing {
            operation,
            // An `OrganizationRule` preview must name an organization scope, and
            // a scope that includes nothing spans the organization, so the
            // selection it pages is every action the caller may retrieve of the
            // requested type.
            request: json!({
                "ruleType": "OrganizationRule",
                "organizationScope": {},
                "recommendedActionTypes": [ACTION_TYPE],
            }),
            items: "previewResults",
            id: "recommendedActionId",
        },
        other => panic!("{other:?} is not one of the listings over recorded analysis output"),
    }
}

/// Disassociating a member account between two pages of one walk over the
/// recorded analysis output hides none of the caller's own recommended actions
/// from that walk.
///
/// The sequence these listings page is the analysis output the caller may
/// RETRIEVE, judged per call, so a disassociation takes every action of that
/// member account out of the sequence at once — several items leaving it from
/// the middle rather than one. Both listings over that selection are rows, at
/// page sizes of one, two and three, with the disassociation on the first page
/// of the walk and later in it.
#[tokio::test]
async fn disassociating_an_account_mid_walk_hides_no_remaining_action_from_the_walk() {
    // (case, the listing, how many actions, the page size, after which page the
    // member account is disassociated)
    let cases: [(&str, &'static str, usize, i32, usize); 7] = [
        ("actions-at-a-page-of-one", "ListRecommendedActions", 6, 1, 1),
        ("actions-at-a-page-of-two", "ListRecommendedActions", 6, 2, 1),
        ("actions-at-a-page-of-three", "ListRecommendedActions", 7, 3, 1),
        (
            "actions-disassociated-later-in-the-walk",
            "ListRecommendedActions",
            8,
            1,
            3,
        ),
        (
            "a-preview-at-a-page-of-two",
            "ListAutomationRulePreview",
            6,
            2,
            1,
        ),
        (
            "a-preview-at-a-page-of-three",
            "ListAutomationRulePreview",
            7,
            3,
            1,
        ),
        (
            "a-preview-disassociated-later-in-the-walk",
            "ListAutomationRulePreview",
            8,
            1,
            3,
        ),
    ];

    for (case, operation, actions, page_size, remove_after_page) in cases {
        let (router, engine) = emulator_with_engine();

        // The recorded analysis output, alternating between the caller's own
        // account and one member account, so the accounts the disassociation
        // removes sit BETWEEN the caller's own in the record order.
        let mut sequence: Vec<String> = Vec::with_capacity(actions);
        let mut member_actions: BTreeSet<String> = BTreeSet::new();
        let mut inventory = Vec::with_capacity(actions);
        for index in 0..actions {
            let account_id = if index % 2 == 0 {
                engine::EMULATOR_ACCOUNT_ID
            } else {
                MEMBER_ACCOUNT_ID
            };
            inventory.push(stored(
                index,
                &format!("vol-{index:06}"),
                account_id,
                "us-east-1",
                14,
                ACTION_TYPE,
                Some("gp2"),
                false,
                &[("env", "prod")],
            ));
            sequence.push(action_id(index));
            if account_id == MEMBER_ACCOUNT_ID {
                member_actions.insert(action_id(index));
            }
        }
        record(&engine, inventory);

        let listing = action_listing(operation);
        let removal = Removal::Accounts {
            account_ids: vec![MEMBER_ACCOUNT_ID.to_string()],
        };

        let (reported, before) = walk_across(
            &router,
            &listing,
            page_size,
            &removal,
            remove_after_page,
            case,
        )
        .await;

        assert_walk_whole(
            &reported,
            &expected_across(&sequence, &member_actions, &before),
            case,
        );
    }
}
