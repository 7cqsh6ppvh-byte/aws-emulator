// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for HOW LONG A CLIENT TOKEN STAYS REPLAYABLE.
//!
//! The rule under test: the window a client token is replayable for is the
//! lifetime the token member of the operation that RECORDED it documents, and
//! the operation's own window where the model documents none, so a token inside
//! its window still ties the request it was first used with — a differing
//! request under it is refused `IdempotentParameterMismatchException` (409) and
//! another operation's `IdempotencyTokenInUseException` (409) — while a token
//! past it is as good as unseen and the call under it is served afresh, acting
//! on the store and recording the request it was now used with.
//!
//! The rows span the class rather than one request: every kind of tokened
//! operation this service has a differing request pair for (the two association
//! operations and a rule create), both error channels a live token answers
//! through (the same operation with different parameters, and a different
//! operation), the two windows this service's members document (the 30 minutes
//! `AssociateAccountsRequest$clientToken` states and the window every other
//! member leaves unstated), each judged just inside and just past its own
//! bound, and ONE age judged against both windows at once, where the two must
//! disagree.
//!
//! Every case drives the service the way a client does — an awsJson1_0 `POST /`
//! through the same router the emulator binary mounts, using the harness
//! [`crate::automation_rule_lifecycle`] owns. The AGE of a ledger entry is set
//! in the store, because no wire call can place one in the past and no test may
//! wait for a window to pass.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::account_association::stored_enrollment;
use crate::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator_with_engine, member, minimal_rule, string_member,
};

/// Member account ids, each matching `AccountId`'s modelled `^[0-9]{12}$`, that
/// are not the calling account.
const MEMBER_A: &str = "111111111111";
const MEMBER_B: &str = "222222222222";

/// A client token in the modelled `ClientToken` form (`^[a-zA-Z0-9_-]{1,64}$`).
/// Every case runs on its own fresh store, so one spelling serves them all.
const TOKEN: &str = "token-lifetime-case";

/// How far from a window's bound a case places a ledger entry. Generous slack
/// in both directions, so a case about what is inside or past a window never
/// depends on how fast the host runs between two calls.
const MARGIN: Duration = Duration::from_secs(60);

/// Every operation of this service whose input carries an `@idempotencyToken`
/// member, from the model: the `clientToken` member of each
/// `<Operation>Request` shape
/// (`smithy_query(query="shape",shape="AssociateAccountsRequest,CreateAutomationRuleRequest,…")`).
const TOKENED_OPERATIONS: &[&str] = &[
    "AssociateAccounts",
    "CreateAutomationRule",
    "DeleteAutomationRule",
    "DeleteOrganizationEnrollmentConfiguration",
    "DisassociateAccounts",
    "PutOrganizationEnrollmentConfiguration",
    "RollbackAutomationEvent",
    "StartAutomationEvent",
    "TagResource",
    "UntagResource",
    "UpdateAutomationRule",
    "UpdateEnrollmentConfiguration",
];

/// The window `AssociateAccounts` documents for its token: "Valid for 30
/// minutes after creation"
/// (`smithy_query(query="doc",shape="AssociateAccountsRequest",member="clientToken")`).
const DOCUMENTED_ASSOCIATE_WINDOW: Duration = Duration::from_secs(30 * 60);

/// `request` with [`TOKEN`] as its `clientToken`.
fn with_token(request: &Value) -> Value {
    let mut tokened = request.clone();
    tokened["clientToken"] = json!(TOKEN);
    tokened
}

/// Age the ledger entry of `token` to `age`, which is what the clock eventually
/// does to every entry: the window's bound passes an entry that was perfectly
/// replayable when it was recorded. No wire call can do this — an entry is
/// stamped with the instant of the call that recorded it.
fn age_token(engine: &Arc<engine::InMemoryEngine>, token: &str, age: Duration) {
    let service_state =
        state::service_state(&**engine).expect("the engine bears this service's state");
    let mut guard = service_state.lock();
    let record = guard
        .idempotency
        .get_mut(token)
        .unwrap_or_else(|| panic!("the ledger holds the token {token}"));
    record.recorded_at = SystemTime::now()
        .checked_sub(age)
        .expect("an age the clock can represent");
}

/// Re-stamp `account_id`'s stored `lastUpdatedTimestamp` to `secs`, so a later
/// write to that account is visible as a MOVED instant without the test
/// watching a clock.
fn restamp_enrollment(engine: &Arc<engine::InMemoryEngine>, account_id: &str, secs: i64) {
    let service_state =
        state::service_state(&**engine).expect("the engine bears this service's state");
    let mut guard = service_state.lock();
    let enrollment = guard
        .enrollments
        .get_mut(account_id)
        .unwrap_or_else(|| panic!("the store holds a configuration for {account_id}"));
    enrollment.last_updated_timestamp = Some(DateTime::from_secs(secs));
}

/// The stored update instant of `account_id`, in whole seconds.
fn stamped_secs(engine: &Arc<engine::InMemoryEngine>, account_id: &str) -> i64 {
    stored_enrollment(engine, account_id)
        .last_updated_timestamp
        .expect("a stored configuration carries the instant that wrote it")
        .secs()
}

/// The `organizationRuleMode` `ListAccounts` reports for `account_id`, or
/// `None` while the service knows no such account — the wire reader of what an
/// association or a disassociation persisted.
async fn reported_rule_mode(
    router: &MultiServiceRouter,
    account_id: &str,
    case: &str,
) -> Option<String> {
    let listed = call_ok(router, "ListAccounts", &json!({"maxResults": 1000}), case).await;
    member(&listed, "accounts")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|account| string_member(account, "accountId") == account_id)
        .map(|account| string_member(&account, "organizationRuleMode"))
}

/// One pair of requests to ONE tokened operation that the service acts on
/// differently, so the pair is a parameter mismatch under one token for exactly
/// as long as that token is live.
struct Pair {
    case: &'static str,
    operation: &'static str,
    first: Value,
    second: Value,
}

/// The pairs, one per kind of tokened request this service serves a differing
/// spelling of: the accounts an association names, the accounts a
/// disassociation names, and the name a rule create gives the rule.
fn differing_pairs() -> Vec<Pair> {
    vec![
        Pair {
            case: "associate-a-different-account-list",
            operation: "AssociateAccounts",
            first: json!({"accountIds": [MEMBER_A]}),
            second: json!({"accountIds": [MEMBER_B]}),
        },
        Pair {
            case: "disassociate-a-different-account-list",
            operation: "DisassociateAccounts",
            first: json!({"accountIds": [MEMBER_A]}),
            second: json!({"accountIds": [MEMBER_A, MEMBER_B]}),
        },
        Pair {
            case: "create-a-differently-named-rule",
            operation: "CreateAutomationRule",
            first: minimal_rule("token-window-rule-one"),
            second: minimal_rule("token-window-rule-two"),
        },
    ]
}

/// A reused token ties the request it was first used with while it is live, and
/// nothing at all once its window has passed.
///
/// Inside the window the differing request is refused and the first request
/// still replays; past it the differing request is SERVED and the ledger now
/// ties the token to that request, so the first request has become the
/// mismatch.
#[tokio::test]
async fn a_reused_token_is_a_mismatch_while_it_is_live_and_fresh_once_its_window_has_passed() {
    for pair in differing_pairs() {
        let window = state::idempotency_ttl(pair.operation);

        let case = format!("{}-inside-the-window", pair.case);
        let (router, engine) = emulator_with_engine();
        call_ok(&router, pair.operation, &with_token(&pair.first), &case).await;
        age_token(&engine, TOKEN, window - MARGIN);
        let refused = call(&router, pair.operation, &with_token(&pair.second)).await;
        assert_refused(
            refused,
            409,
            "IdempotentParameterMismatchException",
            &case,
        );
        // The entry is untouched, so the request it holds is still replayed.
        call_ok(&router, pair.operation, &with_token(&pair.first), &case).await;

        let case = format!("{}-past-the-window", pair.case);
        let (router, engine) = emulator_with_engine();
        call_ok(&router, pair.operation, &with_token(&pair.first), &case).await;
        age_token(&engine, TOKEN, window + MARGIN);
        let (status, body) = call(&router, pair.operation, &with_token(&pair.second)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a token past its window is unseen, so the differing request must be \
             served, got {status} and {body}"
        );
        // Served as a fresh call, which recorded the token for the request it
        // was now used with: the FIRST request is the differing one now.
        let refused = call(&router, pair.operation, &with_token(&pair.first)).await;
        assert_refused(
            refused,
            409,
            "IdempotentParameterMismatchException",
            &case,
        );
    }
}

/// One token first used by one operation and then by another, with the ages the
/// reuse is judged at.
struct CrossUse {
    case: &'static str,
    recorded_by: &'static str,
    reused_by: &'static str,
    /// The `organizationRuleMode` the reusing operation leaves on [`MEMBER_A`]
    /// once it is served.
    served_rule_mode: &'static str,
    /// `(what a failing assertion calls it, the age of the entry, whether the
    /// reuse is served)`.
    ages: Vec<(&'static str, Duration, bool)>,
}

/// The window a reused token is judged by is the one the RECORDING operation's
/// member documents — not the reusing operation's, and not one window for the
/// whole service.
///
/// The last row of each case ages the entry to the same 31 minutes: past the
/// window `AssociateAccounts` documents, and well inside the one every other
/// member leaves unstated, so the two cases must answer that age differently.
#[tokio::test]
async fn the_window_a_reused_token_is_judged_by_is_the_recording_operations() {
    let thirty_one_minutes = Duration::from_secs(31 * 60);
    let documented = state::idempotency_ttl("AssociateAccounts");
    let undocumented = state::idempotency_ttl("DisassociateAccounts");
    let cases = vec![
        CrossUse {
            case: "associate-then-disassociate",
            recorded_by: "AssociateAccounts",
            reused_by: "DisassociateAccounts",
            served_rule_mode: state::ORGANIZATION_RULE_MODE_NONE_ALLOWED,
            ages: vec![
                ("inside-the-window", documented - MARGIN, false),
                ("past-the-window", documented + MARGIN, true),
                ("thirty-one-minutes", thirty_one_minutes, true),
            ],
        },
        CrossUse {
            case: "disassociate-then-associate",
            recorded_by: "DisassociateAccounts",
            reused_by: "AssociateAccounts",
            served_rule_mode: state::ORGANIZATION_RULE_MODE_ANY_ALLOWED,
            ages: vec![
                ("inside-the-window", undocumented - MARGIN, false),
                ("past-the-window", undocumented + MARGIN, true),
                ("thirty-one-minutes", thirty_one_minutes, false),
            ],
        },
    ];

    for cross_use in cases {
        for (age_case, age, served) in cross_use.ages {
            let case = format!("{}-{age_case}", cross_use.case);
            let (router, engine) = emulator_with_engine();
            let request = with_token(&json!({"accountIds": [MEMBER_A]}));
            call_ok(&router, cross_use.recorded_by, &request, &case).await;
            age_token(&engine, TOKEN, age);
            let (status, body) = call(&router, cross_use.reused_by, &request).await;
            if served {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the recording operation's window has passed, so another \
                     operation may take the token, got {status} and {body}"
                );
                assert_eq!(
                    reported_rule_mode(&router, MEMBER_A, &case).await.as_deref(),
                    Some(cross_use.served_rule_mode),
                    "case {case:?}: the served call must have acted on the store"
                );
            } else {
                assert_refused(
                    (status, body),
                    409,
                    "IdempotencyTokenInUseException",
                    &case,
                );
            }
        }
    }
}

/// The SAME request under the same token: replayed while the token is live, and
/// applied again once its window has passed.
///
/// The association is removed in between by a call of its own, so re-applying
/// it is observable — the account's organization rule mode goes back to
/// `AnyAllowed` and its stored update instant moves — while a replay stores
/// nothing at all.
#[tokio::test]
async fn the_same_request_is_replayed_inside_the_window_and_applied_again_past_it() {
    for (case, age, applied_again) in [
        (
            "inside-the-window",
            DOCUMENTED_ASSOCIATE_WINDOW - MARGIN,
            false,
        ),
        (
            "past-the-window",
            DOCUMENTED_ASSOCIATE_WINDOW + MARGIN,
            true,
        ),
    ] {
        let (router, engine) = emulator_with_engine();
        let request = with_token(&json!({"accountIds": [MEMBER_A]}));
        call_ok(&router, "AssociateAccounts", &request, case).await;
        // Removed by a call carrying no token of this ledger, so the retry
        // below is judged by the window alone.
        call_ok(
            &router,
            "DisassociateAccounts",
            &json!({"accountIds": [MEMBER_A]}),
            case,
        )
        .await;
        let stamped_before = stamped_secs(&engine, MEMBER_A) - 3_600;
        restamp_enrollment(&engine, MEMBER_A, stamped_before);

        age_token(&engine, TOKEN, age);
        let answer = call_ok(&router, "AssociateAccounts", &request, case).await;

        let reported: Vec<String> = member(&answer, "accountIds")
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|id| id.as_str().unwrap_or_default().to_string())
            .collect();
        let expected_ids: Vec<String> = if applied_again {
            vec![MEMBER_A.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            reported, expected_ids,
            "case {case:?}: the answer reports the accounts the STORE holds as associated, got \
             {answer}"
        );

        let expected_mode = if applied_again {
            state::ORGANIZATION_RULE_MODE_ANY_ALLOWED
        } else {
            state::ORGANIZATION_RULE_MODE_NONE_ALLOWED
        };
        assert_eq!(
            reported_rule_mode(&router, MEMBER_A, case).await.as_deref(),
            Some(expected_mode),
            "case {case:?}: a replay stores nothing, while a call past the window associates the \
             account again"
        );

        let stamped_after = stamped_secs(&engine, MEMBER_A);
        if applied_again {
            assert!(
                stamped_after > stamped_before,
                "case {case:?}: re-applying the association must re-stamp the account, which was \
                 last updated at {stamped_before}, got {stamped_after}"
            );
        } else {
            assert_eq!(
                stamped_after, stamped_before,
                "case {case:?}: a replay must leave the stored instant where it was"
            );
        }
    }
}

/// Every tokened operation's replay window is the lifetime its OWN token member
/// documents: the documented 30 minutes for the one member that states a
/// number, and the service's own bound for every member that states none.
#[test]
fn every_tokened_operations_window_is_the_one_its_own_member_documents() {
    for operation in TOKENED_OPERATIONS {
        let expected = if *operation == "AssociateAccounts" {
            DOCUMENTED_ASSOCIATE_WINDOW
        } else {
            state::DEFAULT_IDEMPOTENCY_TTL
        };
        assert_eq!(
            state::idempotency_ttl(operation),
            expected,
            "case {operation:?}: the replay window is the one this operation's clientToken \
             documents, got {:?}",
            state::idempotency_ttl(operation)
        );
    }
    // An operation that carries no client token at all is given no window of
    // its own either, so nothing outside the catalog above is accidentally
    // shortened.
    assert_eq!(
        state::idempotency_ttl("ListAccounts"),
        state::DEFAULT_IDEMPOTENCY_TTL,
        "case \"an-operation-with-no-client-token\": only a documented lifetime narrows the \
         window, got {:?}",
        state::idempotency_ttl("ListAccounts")
    );
}
