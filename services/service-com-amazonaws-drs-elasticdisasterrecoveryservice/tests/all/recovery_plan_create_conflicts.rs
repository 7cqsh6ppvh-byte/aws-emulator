// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the two conflicts `CreateRecoveryPlan` refuses: a name a
//! live plan of the Region already holds, and a `clientToken` already spent on a
//! request with other parameters.
//!
//! Every test drives the service the way the router does — one buffered
//! `http::Request` per call through `MultiServiceRouter::dispatch` — so what is
//! asserted is the wire behaviour (status, error code, JSON body), not a handler's
//! Rust return value. The harness (the router, `call_in`, `Answer`, the plan helpers)
//! is the one `replication_configuration_template_lifecycle` and
//! `recovery_plan_lifecycle` build; the engine is read directly only to COUNT stored
//! plans, which no operation of this service reports.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! 1. A Recovery Plan's `name` is a key within its Region: a create under a name a live
//!    plan of that Region holds is 409 `ConflictException` naming that name, creates
//!    nothing — the enumeration still reports exactly one plan under it — and the same
//!    name is free in every other Region.
//! 2. The name a deleted plan held is free again: a later create under it is served and
//!    mints a NEW plan, which reads back under that name in the executable status.
//! 3. `clientToken` is modelled `@idempotencyToken`, so it names ONE request: a create
//!    carrying a token already spent on a request with other parameters is 409
//!    `ConflictException` with fixed text and creates nothing, while a create repeating
//!    the whole request it was spent on still reports the plan that token minted. A
//!    token is spent within the Region it was carried in.
//! 4. A request a reuse was refused for is served under a fresh token, and reads back
//!    as what it asked for.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::recovery_plan_lifecycle::{
    arn_of, create, get, name_of_length, plan_of, stored_plans, text,
};
use crate::replication_configuration_template_lifecycle::{call_in, drs_with_engine, Answer};

/// The Region most rows sign for. A plan's name is a key within its Region, so the rows
/// about another Region sign for one of these others.
const REGION: &str = "eu-west-1";

/// The whole message a create under a name a live plan of the Region holds is refused
/// with: fixed text but for the `name` the REQUEST asked for.
fn name_taken_message(name: &str) -> String {
    format!("A recovery plan with name '{name}' already exists.")
}

/// The whole message a create carrying a `clientToken` already spent on a request with
/// other parameters is refused with: fixed text, naming nothing of the request.
pub(crate) const TOKEN_REUSED_MESSAGE: &str = "Idempotency token was already used with different request parameters";

/// `POST /CreateRecoveryPlan`, whatever it answers.
async fn try_create(router: &MultiServiceRouter, region: &str, body: &Value) -> Answer {
    call_in(router, region, "CreateRecoveryPlan", body).await
}

/// `POST /DeleteRecoveryPlan` for one plan's ARN.
async fn delete(router: &MultiServiceRouter, region: &str, plan_arn: &str) -> Answer {
    call_in(
        router,
        region,
        "DeleteRecoveryPlan",
        &json!({"recoveryPlanArn": plan_arn}),
    )
    .await
}

/// The ARNs `ListRecoveryPlans` reports for the plans named `name`.
async fn listed_under(router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let answer = call_in(router, REGION, "ListRecoveryPlans", &json!({})).await;
    assert_eq!(
        answer.status, 200,
        "listing the plans named {name:?}: expected 200, got {answer:?}"
    );
    answer
        .member("recoveryPlans")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected recoveryPlans, got {answer:?}"))
        .iter()
        .filter(|summary| summary.get("name").and_then(Value::as_str) == Some(name))
        .map(|summary| {
            summary
                .get("recoveryPlanArn")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("expected a recoveryPlanArn, got {summary}"))
                .to_string()
        })
        .collect()
}

/// Assert that `answer` is the modelled conflict refusal carrying `message`.
fn assert_conflict(case: &str, answer: &Answer, message: &str) {
    assert_eq!(
        answer.status, 409,
        "case {case}: expected 409, got {answer:?}"
    );
    assert_eq!(
        answer.error_code.as_deref(),
        Some("ConflictException"),
        "case {case}: expected ConflictException, got {answer:?}"
    );
    assert_eq!(
        text(answer, "message"),
        message,
        "case {case}: wrong message in {answer:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule 1 — a plan's name is a key within its Region
// ---------------------------------------------------------------------------

/// A create under a name a live plan of the Region holds is refused and creates
/// nothing, whatever else the request carries. The rows differ along what the rule
/// generalises over: the form and length of the name (`RecoveryPlanName` is length
/// 1..256, pattern `^[a-zA-Z0-9][a-zA-Z0-9 _-]*$`), and what else the second create
/// states — the same members, other members, a fresh `clientToken`, or none.
#[tokio::test]
async fn a_create_under_a_live_plans_name_is_refused_as_a_conflict() {
    let longest_name = name_of_length(256);
    // (case, the name both creates ask for, what the second create adds to it)
    let cases: Vec<(&str, &str, Value)> = vec![
        ("a one-character name, nothing else added", "A", json!({})),
        (
            "every separator the name pattern allows",
            "dr plan_1-a",
            json!({}),
        ),
        ("a name starting with a digit", "0rder of recovery", json!({})),
        (
            "the longest name the model allows",
            longest_name.as_str(),
            json!({}),
        ),
        (
            "a second create carrying another description and other tags",
            "Nightly DR",
            json!({"description": "a different description", "tags": {"env": "dev"}}),
        ),
        (
            "a second create carrying a fresh client token",
            "Tokened",
            json!({"clientToken": "a-token-of-its-own"}),
        ),
        (
            "a second create carrying the empty token, which names no request",
            "Emptily tokened",
            json!({"clientToken": ""}),
        ),
    ];

    for (case, name, extra) in &cases {
        // One engine per row, so the only plan in the Region is the one the row minted.
        let (router, engine) = drs_with_engine();
        let first = create(
            &router,
            REGION,
            &json!({"name": name, "description": "the first plan", "tags": {"env": "prod"}}),
        )
        .await;
        let taken = arn_of(&first);

        let mut body = json!({"name": name});
        if let (Some(target), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
            for (member, value) in extra {
                target.insert(member.clone(), value.clone());
            }
        }
        let refused = try_create(&router, REGION, &body).await;
        assert_conflict(case, &refused, &name_taken_message(name));

        // The refusal created nothing: the store holds the one plan, the enumeration
        // reports it alone under that name, and it still reads back as it was.
        assert_eq!(
            stored_plans(&engine),
            1,
            "case {case}: a refused create must create nothing"
        );
        assert_eq!(
            listed_under(&router, name).await,
            vec![taken.clone()],
            "case {case}: the Region must hold exactly one plan under {name:?}"
        );
        let read = get(&router, REGION, &taken).await;
        assert_eq!(
            read.status, 200,
            "case {case}: the plan that holds the name must survive the refusal, got \
             {read:?}"
        );
        assert_eq!(
            plan_of(&read).get("description"),
            Some(&json!("the first plan")),
            "case {case}: the refused create must not have touched the stored plan, got \
             {read:?}"
        );
    }
}

/// The name is a key within ONE Region: the same name is free in every other Region, and
/// each plan minted under it carries the Region its create was signed for. The rows are
/// pairs of distinct Regions.
#[tokio::test]
async fn the_same_name_is_free_in_another_region() {
    let account = engine::EMULATOR_ACCOUNT_ID;
    let pairs: [(&str, &str); 3] = [
        (REGION, "us-east-1"),
        ("us-west-2", "ap-southeast-2"),
        ("eu-central-1", REGION),
    ];

    for (first_region, second_region) in pairs {
        let (router, engine) = drs_with_engine();
        let name = "Shared across Regions";
        let case = format!("{first_region} then {second_region}");

        let first = create(&router, first_region, &json!({"name": name})).await;
        let second = create(&router, second_region, &json!({"name": name})).await;
        for (region, answer) in [(first_region, &first), (second_region, &second)] {
            assert!(
                arn_of(answer).starts_with(&format!("arn:aws:drs:{region}:{account}:recovery-plan/")),
                "case {case}: a plan's ARN carries the Region its create signed for, got \
                 {answer:?}"
            );
        }
        assert_ne!(
            arn_of(&first),
            arn_of(&second),
            "case {case}: each Region mints its own plan"
        );
        assert_eq!(
            stored_plans(&engine),
            2,
            "case {case}: both creates are served"
        );

        // And within EITHER Region the name is still a key.
        for region in [first_region, second_region] {
            let refused = try_create(&router, region, &json!({"name": name})).await;
            assert_conflict(&case, &refused, &name_taken_message(name));
        }
        assert_eq!(
            stored_plans(&engine),
            2,
            "case {case}: neither refusal created anything"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2 — a deleted plan's name is free again
// ---------------------------------------------------------------------------

/// Deleting the plan that holds a name frees it: a later create under that name is
/// served, mints a plan that is NOT the deleted one, and that plan reads back under the
/// name it asked for in the executable status. The rows differ along the form of the
/// name and what the re-create carries.
#[tokio::test]
async fn a_deleted_plans_name_is_free_for_a_later_create() {
    let longest_name = name_of_length(256);
    let cases: Vec<(&str, &str, Value)> = vec![
        ("a plain name", "Nightly DR", json!({})),
        ("a one-character name", "A", json!({})),
        (
            "the longest name the model allows",
            longest_name.as_str(),
            json!({}),
        ),
        (
            "a re-create carrying a description and tags",
            "dr plan_1-a",
            json!({"description": "the second plan", "tags": {"env": "prod"}}),
        ),
    ];

    for (case, name, extra) in &cases {
        let (router, engine) = drs_with_engine();
        let first = arn_of(&create(&router, REGION, &json!({"name": name})).await);

        let removed = delete(&router, REGION, &first).await;
        assert_eq!(
            removed.status, 200,
            "case {case}: expected the plan to delete, got {removed:?}"
        );
        assert_eq!(
            stored_plans(&engine),
            0,
            "case {case}: the delete must take the plan out of the store"
        );

        let mut body = json!({"name": name});
        if let (Some(target), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
            for (member, value) in extra {
                target.insert(member.clone(), value.clone());
            }
        }
        let again = create(&router, REGION, &body).await;
        let second = arn_of(&again);
        assert_ne!(
            second, first,
            "case {case}: the re-create mints a new plan, never the deleted one's ARN"
        );

        let read = get(&router, REGION, &second).await;
        assert_eq!(
            read.status, 200,
            "case {case}: the re-created plan must read back, got {read:?}"
        );
        assert_eq!(
            plan_of(&read).get("name").and_then(Value::as_str),
            Some(*name),
            "case {case}: the plan must read back under the name asked for, got {read:?}"
        );
        assert_eq!(
            plan_of(&read).get("status").and_then(Value::as_str),
            Some("ACTIVE"),
            "case {case}: a plan holding no steps is executable, got {read:?}"
        );
        // The deleted plan's ARN addresses nothing, so the name is held by ONE plan.
        assert_eq!(
            listed_under(&router, name).await,
            vec![second],
            "case {case}: the Region must hold exactly one plan under {name:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3 — a token names ONE request
// ---------------------------------------------------------------------------

/// A create carrying a `clientToken` already spent on a request with other parameters is
/// refused and creates nothing, while a create repeating that whole request still
/// reports the plan the token minted. The rows differ along WHICH parameter differs —
/// the name, the description (absent, empty or another value), or the tags (absent,
/// empty or another set) — and along the form of the token.
#[tokio::test]
async fn a_token_spent_on_other_parameters_is_refused_as_a_conflict() {
    let longest_token = "t".repeat(64);
    // (case, the token both creates carry, the request it is spent on, the request that
    //  reuses it)
    let cases: Vec<(&str, &str, Value, Value)> = vec![
        (
            "another name",
            "reuse-1",
            json!({"name": "Spent on this"}),
            json!({"name": "Asked for that"}),
        ),
        (
            "a description the first request did not carry",
            "reuse-2",
            json!({"name": "Described later"}),
            json!({"name": "Described later", "description": "added afterwards"}),
        ),
        (
            "the empty description, which the model's length 0..1024 allows",
            "reuse-3",
            json!({"name": "Emptied", "description": "the description it was spent on"}),
            json!({"name": "Emptied", "description": ""}),
        ),
        (
            "another description",
            "reuse-4",
            json!({"name": "Re-described", "description": "the first"}),
            json!({"name": "Re-described", "description": "the second"}),
        ),
        (
            "tags the first request did not carry",
            "reuse-5",
            json!({"name": "Tagged later"}),
            json!({"name": "Tagged later", "tags": {"env": "prod"}}),
        ),
        (
            "the empty tag set",
            "reuse-6",
            json!({"name": "Untagged", "tags": {"env": "prod"}}),
            json!({"name": "Untagged", "tags": {}}),
        ),
        (
            "another tag value under the same key",
            "reuse-7",
            json!({"name": "Re-tagged", "tags": {"env": "prod"}}),
            json!({"name": "Re-tagged", "tags": {"env": "dev"}}),
        ),
        (
            "a token of the greatest modelled length",
            longest_token.as_str(),
            json!({"name": "Longest token", "description": "the first"}),
            json!({"name": "Longest token", "description": "the second"}),
        ),
    ];

    for (case, token, spent_on, reuse) in &cases {
        let (router, engine) = drs_with_engine();
        let mut first_body = spent_on.clone();
        first_body["clientToken"] = json!(token);
        let first = create(&router, REGION, &first_body).await;
        let minted = plan_of(&first).clone();

        let mut reuse_body = reuse.clone();
        reuse_body["clientToken"] = json!(token);
        let refused = try_create(&router, REGION, &reuse_body).await;
        assert_conflict(case, &refused, TOKEN_REUSED_MESSAGE);
        assert_eq!(
            stored_plans(&engine),
            1,
            "case {case}: a refused reuse must create nothing"
        );

        // The plan the token DID mint is untouched, and a repeat of the whole request it
        // was spent on still reports it — the refusal did not spend the token twice.
        let read = get(&router, REGION, &arn_of(&first)).await;
        assert_eq!(
            plan_of(&read),
            &minted,
            "case {case}: the plan the token minted must read back unchanged, got {read:?}"
        );
        let replay = create(&router, REGION, &first_body).await;
        assert_eq!(
            plan_of(&replay),
            &minted,
            "case {case}: a repeat of the request the token was spent on must report the \
             plan it minted, got {replay:?}"
        );
        assert_eq!(
            stored_plans(&engine),
            1,
            "case {case}: the replay must create nothing"
        );
    }
}

/// Two creates carrying NO token, or the empty token which names no request, are two
/// requests rather than a reuse: each is served under its own name. The rows are the
/// token forms that name no request.
#[tokio::test]
async fn a_token_that_names_no_request_is_never_a_reuse() {
    let cases: [(&str, Option<&str>); 2] = [("no token", None), ("the empty token", Some(""))];

    for (case, token) in cases {
        let (router, engine) = drs_with_engine();
        for (index, name) in ["First of the pair", "Second of the pair"]
            .into_iter()
            .enumerate()
        {
            let mut body = json!({"name": name, "description": format!("plan {index}")});
            if let Some(token) = token {
                body["clientToken"] = json!(token);
            }
            let answer = try_create(&router, REGION, &body).await;
            assert_eq!(
                answer.status, 201,
                "case {case}, plan {index}: expected 201, got {answer:?}"
            );
        }
        assert_eq!(
            stored_plans(&engine),
            2,
            "case {case}: a token that names no request mints each create its own plan"
        );
    }
}

/// A token is spent within the Region it was carried in: the same token and the same
/// parameters, signed for another Region, repeat nothing and mint a plan of that
/// Region's own — while the repeat in the Region the token WAS spent in still reports
/// the plan it minted. The rows are pairs of distinct Regions.
#[tokio::test]
async fn a_token_spent_in_another_region_is_not_a_repeat() {
    let account = engine::EMULATOR_ACCOUNT_ID;
    let pairs: [(&str, &str); 3] = [
        (REGION, "us-east-1"),
        ("us-west-2", "ap-southeast-2"),
        ("eu-central-1", REGION),
    ];

    for (spent_region, other_region) in pairs {
        let (router, engine) = drs_with_engine();
        let case = format!("{spent_region} then {other_region}");
        let body = json!({"name": "One request in two Regions", "clientToken": "cross-region-1"});

        let spent = create(&router, spent_region, &body).await;
        let other = create(&router, other_region, &body).await;
        assert_ne!(
            arn_of(&other),
            arn_of(&spent),
            "case {case}: a token spent in another Region repeats nothing"
        );
        assert!(
            arn_of(&other)
                .starts_with(&format!("arn:aws:drs:{other_region}:{account}:recovery-plan/")),
            "case {case}: the plan must be minted in the Region the create signed for, \
             got {other:?}"
        );
        assert_eq!(
            stored_plans(&engine),
            2,
            "case {case}: each Region mints its own plan"
        );

        // And in the Region the token WAS spent in, the same request is still that
        // request: it reports the plan the token minted there.
        let replay = create(&router, spent_region, &body).await;
        assert_eq!(
            arn_of(&replay),
            arn_of(&spent),
            "case {case}: the repeat must report the plan the token minted in its own \
             Region, got {replay:?}"
        );
        assert_eq!(
            stored_plans(&engine),
            2,
            "case {case}: the replay must create nothing"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 4 — a refused request is served under a fresh token
// ---------------------------------------------------------------------------

/// The request a reuse was refused for is served once it carries a token of its own, and
/// reads back as what it asked for; the plan the spent token minted is still the only
/// other plan. The rows differ along the fresh token's form, including the absent and the
/// empty token, which name no request at all.
#[tokio::test]
async fn the_refused_request_is_served_under_a_fresh_token() {
    let longest_token = "t".repeat(64);
    let fresh: Vec<(&str, Option<&str>)> = vec![
        ("a plain fresh token", Some("fresh-1")),
        (
            "a fresh token of the greatest modelled length",
            Some(longest_token.as_str()),
        ),
        ("no token at all", None),
        ("the empty token, which names no request", Some("")),
    ];

    for (case, token) in &fresh {
        let (router, engine) = drs_with_engine();
        let spent = create(
            &router,
            REGION,
            &json!({"name": "The plan the token minted", "clientToken": "spent-1"}),
        )
        .await;

        let mut asked_for = json!({"name": "The plan the caller asked for"});
        let mut reuse = asked_for.clone();
        reuse["clientToken"] = json!("spent-1");
        let refused = try_create(&router, REGION, &reuse).await;
        assert_conflict(case, &refused, TOKEN_REUSED_MESSAGE);
        assert_eq!(
            listed_under(&router, "The plan the caller asked for").await,
            Vec::<String>::new(),
            "case {case}: the refused reuse must create nothing"
        );

        if let Some(token) = token {
            asked_for["clientToken"] = json!(token);
        }
        let served = create(&router, REGION, &asked_for).await;
        let arn = arn_of(&served);
        assert_ne!(
            arn,
            arn_of(&spent),
            "case {case}: the fresh request mints its own plan"
        );
        let read = get(&router, REGION, &arn).await;
        assert_eq!(
            plan_of(&read).get("name").and_then(Value::as_str),
            Some("The plan the caller asked for"),
            "case {case}: the plan must read back as what the request asked for, got \
             {read:?}"
        );
        assert_eq!(
            plan_of(&read).get("status").and_then(Value::as_str),
            Some("ACTIVE"),
            "case {case}: a plan holding no steps is executable, got {read:?}"
        );
        assert_eq!(
            stored_plans(&engine),
            2,
            "case {case}: the Region holds the plan the token minted and the one asked for"
        );
    }
}
