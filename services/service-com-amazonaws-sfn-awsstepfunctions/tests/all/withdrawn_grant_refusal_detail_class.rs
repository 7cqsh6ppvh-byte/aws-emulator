// SPDX-License-Identifier: CC0-1.0

//! WHICH class a refusal of this service is of once a grant that used to cover the call has
//! been WITHDRAWN — the document carrying it deleted, or replaced by one that says something
//! else.
//!
//! RULE: a call this service refuses on the policies in force is answered HTTP 400
//! `AccessDeniedException` whose message is IAM's one sentence — the principal that signed, the
//! action it asked for, the resource it asked for it on and the clause saying which of IAM's
//! rules withheld the grant — and that sentence closes with the pointer at the decision's
//! authorization detail exactly where the decision turned on WHICH RESOURCES a grant about the
//! very action asked for is scoped to: a document in force states an `Allow` SPELLING that
//! action, no statement of those documents is about this request, and the decision was taken on
//! a workflow resource the account holds. The class is therefore a question about the documents
//! IN FORCE AT THE INSTANT OF THE CALL and about nothing else — in particular not about how a
//! grant that once covered the call went away: a caller whose document was DELETED, and one
//! whose document was replaced by a grant of another service's action, each hold nothing that
//! spells the action, so there is no statement about it for a record to be read about and the
//! refusal states its decision and stops there; a caller whose replacement document still
//! spells the action but names ANOTHER workflow of the account is refused the sentence closed by
//! the pointer. A refused call also leaves the service exactly as it was, so a refused start
//! mints no execution, and the identical calls are served again the moment the grant is put
//! back.
//!
//! The pointer's own wording, and the one reader of each class in this crate, live in
//! `refusal_points_at_its_authorization_detail.rs`; the table of document SHAPES the class is
//! decided from is `refusal_detail_pointer_denial_class.rs`. What this suite adds is the
//! SERIES: one role's session, one unchanged pair of calls, and a document granted, deleted,
//! restored, re-scoped and restored again — the revocation drill a client runs against a
//! least-privilege role — so a refusal whose class is decided by the grant the call before it
//! was served under, or by a document the gate stored and never read again, fails here.
//!
//! The legs differ along what the rule generalises over: WHAT is in force (the grant itself, no
//! document at all, the same actions spelled on another workflow, only another service's
//! action), HOW the grant went away (deleted, and replaced), in which DIRECTION the change goes
//! (taken away, put back, re-scoped) and how MANY identical calls one state of the role decides
//! — the revoked state is asked twice running, since a class decided from the call before it
//! would show there. Each leg asks TWO operations addressed by the same state machine's ARN — a
//! start, which mints an execution, and a read of the machine itself — so the rule is not about
//! one operation, and each leg reads back what the service holds afterwards.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::identity_policy_authorization::{
    allowing, assert_refusal, message, no_grant, not_authorized, Emulator, ACCESS_DENIED,
    ACCESS_DENIED_STATUS, ACCOUNT_KEY,
};
use crate::refusal_points_at_its_authorization_detail::assert_points_at_its_detail;
use crate::state_machine_lifecycle::{error_code, string, HELLO_DEFINITION, REGION, ROLE_ARN};

/// The two actions the legs' calls ask for: the operation names of this service under its own
/// action namespace, which is what a statement grants and what a refusal names.
const START_ACTION: &str = "states:StartExecution";
const DESCRIBE_ACTION: &str = "states:DescribeStateMachine";

/// An action of ANOTHER service, as the replacement document that takes the grant away without
/// leaving the role able to do nothing at all names it.
const OTHER_SERVICE_ACTION: &str = "logs:PutLogEvents";

/// The role whose session makes every call below — the identity a function's own calls are made
/// as — and whose one inline document every leg rewrites.
const ROLE: &str = "withdrawn-grant-runner";

/// The state machine every call addresses, and another one of the account: what a re-scoped
/// grant names instead, and whose own executions are read after every leg.
const ADDRESSED: &str = "withdrawn-grant-addressed";
const ELSEWHERE: &str = "withdrawn-grant-elsewhere";

/// WHAT one leg puts in force on the role before it asks the identical calls again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InForce {
    /// The grant the calls need: both actions, on the state machine they address.
    TheGrant,
    /// NO document at all — the inline policy deleted, which is how a grant is revoked rather
    /// than rewritten.
    NoDocument,
    /// Both actions SPELLED, on the other state machine of the account.
    OnAnotherMachine,
    /// Another service's action alone: a document that says nothing about either action asked
    /// for.
    AnotherServiceOnly,
}

impl InForce {
    /// The document this leg puts in force, or `None` where it leaves the role holding none.
    fn document(self, addressed: &str, elsewhere: &str) -> Option<Value> {
        match self {
            Self::TheGrant => Some(allowing(&[START_ACTION, DESCRIBE_ACTION], &[addressed])),
            Self::OnAnotherMachine => {
                Some(allowing(&[START_ACTION, DESCRIBE_ACTION], &[elsewhere]))
            }
            Self::AnotherServiceOnly => Some(allowing(&[OTHER_SERVICE_ACTION], &["*"])),
            Self::NoDocument => None,
        }
    }
}

/// How the calls of one leg are answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answered {
    /// Served, because what is in force allows them.
    Served,
    /// Refused with the sentence stating the decision and nothing after it.
    DecisionAlone,
    /// Refused with that sentence closed by the pointer at the decision's authorization detail.
    PointsAtItsDetail,
}

/// One leg of the series: what it puts in force, and how the two calls are then answered.
struct Leg {
    case: &'static str,
    in_force: InForce,
    answered: Answered,
}

/// The legs, taken IN ORDER against the one role, the one session and the one state machine:
/// each changes what is in force and asks the SAME two calls again.
const LEGS: &[Leg] = &[
    Leg {
        case: "the positive control: the grant in force serves both calls",
        in_force: InForce::TheGrant,
        answered: Answered::Served,
    },
    Leg {
        // The class the recorded refusal of a revoked grant is of: the document that carried
        // it is gone, so nothing in force spells the action.
        case: "the inline document deleted refuses the next call",
        in_force: InForce::NoDocument,
        answered: Answered::DecisionAlone,
    },
    Leg {
        case: "the identical calls refused again with the document still gone",
        in_force: InForce::NoDocument,
        answered: Answered::DecisionAlone,
    },
    Leg {
        case: "the grant put back serves the identical calls again",
        in_force: InForce::TheGrant,
        answered: Answered::Served,
    },
    Leg {
        // The class the sibling recording is of, which must KEEP its pointer: a grant about
        // the very actions asked for, scoped to another workflow of the account.
        case: "the grant re-scoped to another workflow points at its detail",
        in_force: InForce::OnAnotherMachine,
        answered: Answered::PointsAtItsDetail,
    },
    Leg {
        case: "the grant replaced by another service's action alone",
        in_force: InForce::AnotherServiceOnly,
        answered: Answered::DecisionAlone,
    },
    Leg {
        case: "the grant put back a second time serves them again",
        in_force: InForce::TheGrant,
        answered: Answered::Served,
    },
];

/// One of the two calls a leg makes, each addressed by the state machine's own ARN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    /// A start, which mints an execution of the machine it addresses.
    Start,
    /// A read of the state machine itself.
    Describe,
}

impl Call {
    /// The operation this call names.
    fn operation(self) -> &'static str {
        match self {
            Self::Start => "StartExecution",
            Self::Describe => "DescribeStateMachine",
        }
    }

    /// The IAM action it performs, which is what its refusal names.
    fn action(self) -> &'static str {
        match self {
            Self::Start => START_ACTION,
            Self::Describe => DESCRIBE_ACTION,
        }
    }

    /// The request it makes: `name` is the execution name a start asks for, unused by the read.
    fn request(self, machine: &str, name: &str) -> Value {
        match self {
            Self::Start => json!({ "stateMachineArn": machine, "name": name }),
            Self::Describe => json!({ "stateMachineArn": machine }),
        }
    }
}

/// A state machine of the account, created as the account's own credential — which no identity
/// policy governs — and answered as its ARN.
async fn machine(emulator: &Emulator, name: &str) -> String {
    let (status, created) = emulator
        .call_as(
            ACCOUNT_KEY,
            "CreateStateMachine",
            &json!({ "name": name, "definition": HELLO_DEFINITION, "roleArn": ROLE_ARN }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected the fixture machine to be created, got {status} with {created:?}"
    );
    string(&created, "stateMachineArn")
}

/// The executions `machine` holds, read as the account's own credential: what a refused start
/// must not have added to.
async fn held_executions(emulator: &Emulator, machine: &str) -> BTreeSet<String> {
    let (status, listed) = emulator
        .call_as(
            ACCOUNT_KEY,
            "ListExecutions",
            &json!({ "stateMachineArn": machine }),
        )
        .await;
    assert_eq!(
        status, 200,
        "expected the account's own listing to be served, got {status} with {listed:?}"
    );
    listed
        .get("executions")
        .and_then(Value::as_array)
        .map(|executions| {
            executions
                .iter()
                .map(|execution| string(execution, "executionArn"))
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: what is in force at the instant of the call decides whether a refusal closes with the
/// pointer at its decision's authorization detail — a document SPELLING the action asked for
/// which is about no resource this request addresses closes it, a deleted document and one about
/// another service's action do not — whichever way the grant that used to cover the call went
/// away, whichever of the two operations asks for it, and however many times in a row.
#[tokio::test]
async fn what_is_in_force_at_the_call_decides_the_refusals_class_not_how_the_grant_went_away() {
    let emulator = Emulator::new();
    let addressed = machine(&emulator, ADDRESSED).await;
    let elsewhere = machine(&emulator, ELSEWHERE).await;
    // The session starts out holding the grant, which the first leg is the control for.
    let caller = emulator
        .assumed_role(
            ROLE,
            &InForce::TheGrant
                .document(&addressed, &elsewhere)
                .expect("the grant is a document"),
        )
        .await;

    let mut holds_document = true;
    let mut started: Vec<String> = Vec::new();
    let mut pointed_at: Vec<String> = Vec::new();

    for (index, leg) in LEGS.iter().enumerate() {
        match leg.in_force.document(&addressed, &elsewhere) {
            Some(document) => {
                emulator.put_role_policy(ROLE, &document).await;
                holds_document = true;
            }
            None => {
                // Deleting the one inline document is what takes the grant away; a leg that
                // asks the same calls again under the SAME absent document deletes nothing.
                if holds_document {
                    emulator.delete_role_policy(ROLE).await;
                    holds_document = false;
                }
            }
        }

        for call in [Call::Start, Call::Describe] {
            let case = format!("{} [{}]", leg.case, call.operation());
            let name = format!("run-{index}");
            let (status, answer) = emulator
                .call_as(
                    &caller.access_key_id,
                    call.operation(),
                    &call.request(&addressed, &name),
                )
                .await;
            match leg.answered {
                Answered::Served => {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: expected the call to be served while the grant stands, \
                         got {status} with {answer:?}"
                    );
                    match call {
                        Call::Start => {
                            let minted = string(&answer, "executionArn");
                            assert!(
                                !started.contains(&minted),
                                "case {case:?}: a served start is a NEW execution, but \
                                 {minted:?} is one an earlier leg started ({started:?})"
                            );
                            started.push(minted);
                        }
                        Call::Describe => assert_eq!(
                            answer.get("stateMachineArn").and_then(Value::as_str),
                            Some(addressed.as_str()),
                            "case {case:?}: expected the read to answer the addressed machine, \
                             got {answer:?}"
                        ),
                    }
                }
                Answered::DecisionAlone | Answered::PointsAtItsDetail => {
                    assert_eq!(
                        (status, error_code(&answer).as_str()),
                        (ACCESS_DENIED_STATUS, ACCESS_DENIED),
                        "case {case:?}: expected the call to be refused, got {status} with \
                         {answer:?}"
                    );
                    let action = call.action();
                    let sentence =
                        not_authorized(&caller.arn, action, &addressed, &no_grant(action));
                    let stated = message(&answer);
                    if leg.answered == Answered::PointsAtItsDetail {
                        pointed_at.push(assert_points_at_its_detail(
                            &case, &stated, &sentence, REGION,
                        ));
                    } else {
                        assert_refusal(&case, &stated, &sentence);
                    }
                }
            }
        }

        // And what the service HOLDS after the leg: exactly the executions its served legs
        // started, and none at all on the machine a re-scoped grant named instead.
        let wanted: BTreeSet<String> = started.iter().cloned().collect();
        let held = held_executions(&emulator, &addressed).await;
        assert_eq!(
            held, wanted,
            "case {:?}: expected the addressed machine to hold exactly {wanted:?}, got {held:?}",
            leg.case
        );
        let nowhere = held_executions(&emulator, &elsewhere).await;
        assert!(
            nowhere.is_empty(),
            "case {:?}: no call addresses the other machine, so it holds no execution, got \
             {nowhere:?}",
            leg.case
        );
    }

    let served = LEGS
        .iter()
        .filter(|leg| leg.answered == Answered::Served)
        .count();
    assert_eq!(
        started.len(),
        served,
        "expected one execution per served leg, got {started:?}"
    );
    let distinct: BTreeSet<&String> = pointed_at.iter().collect();
    assert_eq!(
        distinct.len(),
        pointed_at.len(),
        "expected every refusal of that class to name its own authorization id, got \
         {pointed_at:?}"
    );
    assert!(
        !pointed_at.is_empty(),
        "the series must reach the class that points at its detail, got {pointed_at:?}"
    );
}
