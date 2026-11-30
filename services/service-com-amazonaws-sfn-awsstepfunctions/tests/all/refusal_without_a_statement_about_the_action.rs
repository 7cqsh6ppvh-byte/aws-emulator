// SPDX-License-Identifier: CC0-1.0

//! Where a `states:` refusal ENDS when no statement about the action asked for explains its
//! decision.
//!
//! Driven end to end over each service's own wire protocol through the production
//! `MultiServiceRouter` with Step Functions, IAM and STS mounted on ONE engine — the harness
//! `identity_policy_authorization` builds — so the documents the decision reads are the ones
//! IAM's own handlers wrote and the key a call signs with is one IAM or STS minted.
//!
//! RULE: a call this service refuses on the policies in force is answered HTTP 400
//! `AccessDeniedException` whose message is IAM's one sentence — the principal, the action, the
//! resource and the clause naming the rule that withheld the grant — and that sentence is the
//! WHOLE message wherever no statement about the action asked for explains the decision:
//! nothing in force spells that action, or a statement about the request denied it explicitly,
//! whose clause already names the kind of statement that refused the call. Nothing is appended
//! to it, and no authorization id is handed to the caller, so two refusals of one such call are
//! worded identically. The one class that DOES close with the pointer at its decision's
//! authorization detail — a grant SPELLING the action asked for, read and found not to cover
//! the request — is the last row here and is pinned, with the pointer's own wording, in
//! `refusal_points_at_its_authorization_detail.rs`.
//!
//! The rows differ along what the rule generalises over: which action the call asks for (an
//! operation's own, and the `states:RevealSecrets` a capability member asks for BESIDE it),
//! which operation asks it (a test of a state, a delete of an activity, a read of one), which
//! of IAM's clauses refused it (nothing allowing the action, and an explicit `Deny`), HOW the
//! deny was reached (a statement naming the action, and one narrowed by a `Condition` over the
//! tag the addressed resource carries), which resource the decision names (every resource of
//! this service in the Region, and one activity's ARN), the KIND of caller (an identity holding
//! a long-term key and an assumed-role session) and the Region the call was made for. Each
//! refusing document also grants something, and the differently tagged sibling activity is
//! deleted under the very document that refuses the guarded one, so what the rows pin is the
//! decision and not a caller that may do nothing at all.

use serde_json::{json, Value};

use crate::identity_policy_authorization::{
    allowing, assert_refusal, assert_refusal_pointing_at_its_detail, every_resource,
    every_resource_in, message, no_grant, not_authorized, Emulator, Principal, ACCESS_DENIED,
    ACCESS_DENIED_STATUS, ACCOUNT_KEY, EVERY_TYPE,
};
use crate::state_machine_lifecycle::{error_code, string, ACCOUNT, REGION};

/// The clause a call a statement about it explicitly denied is refused with.
const EXPLICIT_IDENTITY_DENY: &str = "with an explicit deny in an identity-based policy";

/// A SECOND Region a row signs for: which Region a call was made for decides the resource its
/// refusal names, and decides nothing about where that refusal ends.
const OTHER_REGION: &str = "eu-central-1";

/// The ONE state a `TestState` row asks about: a `Pass` state whose result is fixed, so a row
/// that is served reports what the state did rather than anything of the caller.
const PASS_STATE: &str = r#"{"Type": "Pass", "Result": {"ok": true}, "End": true}"#;

/// The tag the rows' resource-tag condition is written over, and the two values the fixture
/// activities carry for it: one guarded by the condition and one outside it.
const TAG_KEY: &str = "env";
const GUARDED_VALUE: &str = "production";
const FREE_VALUE: &str = "staging";

/// WHO a row's call is signed as.
#[derive(Debug, Clone, Copy)]
enum Who {
    /// An identity holding a long-term access key of its own.
    User,
    /// A session of an IAM role, as a client that assumed a least-privilege role signs.
    Session,
}

/// How a row's call is answered.
#[derive(Debug, Clone, Copy)]
enum Answered {
    /// Refused with the sentence alone — nothing after it.
    DecisionAlone,
    /// Refused with the sentence closed by the pointer at its decision's authorization detail.
    PointsAtItsDetail,
    /// Served, because the documents in force allow it.
    Served,
}

/// One call the rule is taken over.
struct Row {
    case: &'static str,
    who: Who,
    /// The identity document put in force on that caller before the call.
    document: Value,
    operation: &'static str,
    request: Value,
    /// The Region the call is signed for.
    region: &'static str,
    /// The action the refusal names, which is the one the documents are asked about.
    action: &'static str,
    /// The resource the refusal names: the ARN the request addresses.
    resource: String,
    /// The clause closing the sentence.
    reason: String,
    answered: Answered,
}

/// A document allowing every action of this service and DENYING `action` on a resource that
/// carries the tag `TAG_KEY` with the value `value` — the `aws:ResourceTag/<key>` family, the
/// tags of the resource a request addresses.
fn denying_tagged(action: &str, value: &str) -> Value {
    let tag = format!("aws:ResourceTag/{TAG_KEY}");
    json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": "states:*", "Resource": "*" },
            {
                "Effect": "Deny",
                "Action": action,
                "Resource": "*",
                "Condition": { "StringEquals": { tag: value } },
            },
        ]
    })
}

/// An activity of the account carrying one value of the rows' tag, created as the account's own
/// credential — which no identity policy governs — and answered by its ARN.
async fn tagged_activity(emulator: &Emulator, name: &str, value: &str) -> String {
    let (status, created) = emulator
        .call_as(
            ACCOUNT_KEY,
            "CreateActivity",
            &json!({ "name": name, "tags": [{ "key": TAG_KEY, "value": value }] }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected the fixture activity to be created, got {status} with \
         {created:?}"
    );
    string(&created, "activityArn")
}

/// The rows, built from the fixtures the account holds: `guarded` is the activity the
/// resource-tag condition denies calls on, `free` the one outside it, and `elsewhere` a state
/// machine ARN the control row's grant is scoped to and no row addresses.
fn rows(guarded: &str, free: &str, elsewhere: &str) -> Vec<Row> {
    let test_state = json!({ "definition": PASS_STATE, "input": "{}" });
    let revealing = json!({ "definition": PASS_STATE, "input": "{}", "revealSecrets": true });
    vec![
        Row {
            case: "a test of a state by a user whose documents name no action of this service",
            who: Who::User,
            document: allowing(&["s3:GetObject"], &["*"]),
            operation: "TestState",
            request: test_state.clone(),
            region: REGION,
            action: "states:TestState",
            resource: every_resource(EVERY_TYPE),
            reason: no_grant("states:TestState"),
            answered: Answered::DecisionAlone,
        },
        Row {
            case: "the same test made for another Region",
            who: Who::User,
            document: allowing(&["s3:GetObject"], &["*"]),
            operation: "TestState",
            request: test_state.clone(),
            region: OTHER_REGION,
            action: "states:TestState",
            resource: every_resource_in(OTHER_REGION, EVERY_TYPE),
            reason: no_grant("states:TestState"),
            answered: Answered::DecisionAlone,
        },
        Row {
            // The capability action a member of the request asks for BESIDE the operation's
            // own: the document spells the operation's action and says nothing of this one.
            case: "a revealing test by a user allowed the test and not the reveal",
            who: Who::User,
            document: allowing(&["states:TestState"], &["*"]),
            operation: "TestState",
            request: revealing.clone(),
            region: REGION,
            action: "states:RevealSecrets",
            resource: every_resource(EVERY_TYPE),
            reason: no_grant("states:RevealSecrets"),
            answered: Answered::DecisionAlone,
        },
        Row {
            case: "the same revealing test by an assumed-role session",
            who: Who::Session,
            document: allowing(&["states:TestState"], &["*"]),
            operation: "TestState",
            request: revealing,
            region: REGION,
            action: "states:RevealSecrets",
            resource: every_resource(EVERY_TYPE),
            reason: no_grant("states:RevealSecrets"),
            answered: Answered::DecisionAlone,
        },
        Row {
            // The explicit clause, reached through a `Condition` over the tag the addressed
            // activity carries rather than through a statement naming that activity.
            case: "a delete of the guarded activity a resource-tag condition denies",
            who: Who::Session,
            document: denying_tagged("states:DeleteActivity", GUARDED_VALUE),
            operation: "DeleteActivity",
            request: json!({ "activityArn": guarded }),
            region: REGION,
            action: "states:DeleteActivity",
            resource: guarded.to_string(),
            reason: EXPLICIT_IDENTITY_DENY.to_string(),
            answered: Answered::DecisionAlone,
        },
        Row {
            // The same condition written over every action of this service, asked of a READ by
            // the other kind of caller: the clause is the deny's whichever statement reached it.
            case: "a read of the guarded activity every action of which is denied on its tag",
            who: Who::User,
            document: denying_tagged("states:*", GUARDED_VALUE),
            operation: "DescribeActivity",
            request: json!({ "activityArn": guarded }),
            region: REGION,
            action: "states:DescribeActivity",
            resource: guarded.to_string(),
            reason: EXPLICIT_IDENTITY_DENY.to_string(),
            answered: Answered::DecisionAlone,
        },
        Row {
            // The sibling the condition does not reach, under the SAME document: what the
            // guarded row was refused by is the tag of the resource it addressed.
            case: "a delete of the activity outside the condition under the same document",
            who: Who::Session,
            document: denying_tagged("states:DeleteActivity", GUARDED_VALUE),
            operation: "DeleteActivity",
            request: json!({ "activityArn": free }),
            region: REGION,
            action: "states:DeleteActivity",
            resource: free.to_string(),
            reason: EXPLICIT_IDENTITY_DENY.to_string(),
            answered: Answered::Served,
        },
        Row {
            // The OTHER class, for the line's sake: a grant SPELLING the action asked for,
            // scoped to one state machine, which the test of a state is not about.
            case: "a test of a state by a user whose grant of it names another resource",
            who: Who::User,
            document: allowing(&["states:TestState", "states:RevealSecrets"], &[elsewhere]),
            operation: "TestState",
            request: test_state,
            region: REGION,
            action: "states:TestState",
            resource: every_resource(EVERY_TYPE),
            reason: no_grant("states:TestState"),
            answered: Answered::PointsAtItsDetail,
        },
    ]
}

/// The name of the IAM entities the rows sign as.
const USER: &str = "trailer-user";
const ROLE: &str = "trailer-role";

/// RULE: a refusal no statement about the action asked for explains — nothing in force spells
/// that action, or a statement about the request denied it explicitly — is answered IAM's
/// sentence and NOTHING after it, whichever action was asked for, by whichever operation, on
/// whichever resource, for whichever kind of caller and in whichever Region; and the refusal of
/// a caller holding a grant that spells the action is the one that closes with the pointer at
/// its decision's authorization detail.
#[tokio::test]
async fn a_refusal_no_statement_about_the_action_explains_states_its_decision_alone() {
    let emulator = Emulator::new();
    let guarded = tagged_activity(&emulator, "trailer-guarded", GUARDED_VALUE).await;
    let free = tagged_activity(&emulator, "trailer-free", FREE_VALUE).await;
    let elsewhere = format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:trailer-elsewhere");

    let user: Principal = emulator
        .user(USER, &allowing(&["s3:GetObject"], &["*"]))
        .await;
    let session: Principal = emulator
        .assumed_role(ROLE, &allowing(&["s3:GetObject"], &["*"]))
        .await;

    for row in rows(&guarded, &free, &elsewhere) {
        let case = row.case;
        let principal = match row.who {
            Who::User => {
                emulator.put_user_policy(USER, &row.document).await;
                &user
            }
            Who::Session => {
                emulator.put_role_policy(ROLE, &row.document).await;
                &session
            }
        };
        let (status, answer) = emulator
            .call_as_in_region(
                &principal.access_key_id,
                row.region,
                row.operation,
                &row.request,
            )
            .await;
        if matches!(row.answered, Answered::Served) {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the call the documents allow to be served, got {status} \
                 with {answer:?}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED),
            "case {case:?}: expected {ACCESS_DENIED_STATUS} {ACCESS_DENIED}, got {status} with \
             {answer:?}"
        );
        let sentence = not_authorized(&principal.arn, row.action, &row.resource, &row.reason);
        let stated = message(&answer);
        match row.answered {
            Answered::DecisionAlone => assert_refusal(case, &stated, &sentence),
            Answered::PointsAtItsDetail => {
                assert_refusal_pointing_at_its_detail(case, &stated, &sentence);
            }
            Answered::Served => unreachable!("a served row is answered above"),
        }
    }
}

/// RULE: a refusal of this class hands the caller no authorization id, so every character of it
/// is a fact of the request and of the documents in force: the same call refused again is
/// answered the IDENTICAL message, and granting the action the decision named serves the next
/// call.
#[tokio::test]
async fn a_refusal_of_this_class_is_worded_identically_every_time_and_a_grant_lifts_it() {
    let emulator = Emulator::new();
    let user = "trailer-repeated";
    let principal = emulator
        .user(user, &allowing(&["states:TestState"], &["*"]))
        .await;
    let revealing = json!({ "definition": PASS_STATE, "input": "{}", "revealSecrets": true });
    let expected = not_authorized(
        &principal.arn,
        "states:RevealSecrets",
        &every_resource(EVERY_TYPE),
        &no_grant("states:RevealSecrets"),
    );

    let mut stated: Vec<String> = Vec::new();
    for attempt in 1..=3 {
        let case = format!("the repeated revealing test, attempt {attempt}");
        let (status, answer) = emulator
            .call_as(&principal.access_key_id, "TestState", &revealing)
            .await;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED),
            "case {case:?}: expected the revealing test to be refused, got {status} with \
             {answer:?}"
        );
        let message = message(&answer);
        assert_refusal(&case, &message, &expected);
        stated.push(message);
    }
    assert!(
        stated.windows(2).all(|pair| pair[0] == pair[1]),
        "case \"the repeated revealing test\": expected every refusal to be worded identically, \
         got {stated:?}"
    );

    // The action the decision named, granted: the identical call is served, and what it reports
    // is what the state did.
    emulator
        .put_user_policy(
            user,
            &allowing(&["states:TestState", "states:RevealSecrets"], &["*"]),
        )
        .await;
    let (status, answer) = emulator
        .call_as(&principal.access_key_id, "TestState", &revealing)
        .await;
    assert_eq!(
        status, 200,
        "case \"the granted revealing test\": expected the call to be served, got {status} with \
         {answer:?}"
    );
    assert_eq!(
        answer.get("status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case \"the granted revealing test\": expected the state's own outcome, got {answer:?}"
    );
}
