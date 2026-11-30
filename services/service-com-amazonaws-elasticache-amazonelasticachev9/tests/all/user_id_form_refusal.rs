// SPDX-License-Identifier: CC0-1.0

//! What ElastiCache answers a `UserId` the member's modelled form excludes, over the wire.
//!
//! The rules under test, which split along what the call DOES with the id:
//!
//! * an operation that NAMES a user refuses a value the member's modelled `@pattern` excludes as
//!   the bad parameter value the API models for it — HTTP 400, `InvalidParameterValue` —
//!   carrying the sentence the service words for that member, not the generic
//!   constraint-validation code no operation of this service declares. A client branching on the
//!   modelled `InvalidParameterValueException` has to match the malformed-identifier case, or
//!   its repair logic is dead code.
//! * the READ that resolves one does not hold the id to that form at all: it looks the id up and
//!   answers the `UserNotFoundFault` it models — HTTP 404, `UserNotFound`, `User <UserId> not
//!   found.` — for any id the account holds no user for, whatever its shape. That is what makes
//!   a read the way a client establishes that a user is ABSENT: `DescribeUsers` models no
//!   `InvalidParameterValue` at all, so an id refused under that code is outside the error set a
//!   delete-until-gone loop or a rejected-create cleanup path treats as "nothing is there".
//!
//! `UserId` is the member this API expresses that way: it targets a shape carrying
//! `@pattern("^[a-zA-Z][a-zA-Z0-9\\-]*$")` (`smithy_query(query="shape", shape="UserId")`), and
//! the sentence ElastiCache words for it states the identifier grammar in its own prose,
//! interpolating nothing — so a client reads the same sentence whichever id it sent.
//!
//! The table is two-dimensional. One axis is HOW the value misses the pattern — each clause of
//! it, one at a time, plus the two forms a caller reaches for most (another product's
//! underscored style, and a dotted name); the other is WHICH operation carries the member, so
//! the one wording is pinned on every operation taking it rather than on the one a probe
//! happened to send. A value the pattern ADMITS is judged by the user instead, which is what
//! places this refusal ahead of the resolution rather than making these operations refuse
//! everything.
//!
//! Every assertion goes over the wire through the same router the production emulator mounts,
//! with the shared [`crate::harness`] request builder and XML reader. The sentence is written
//! out here on purpose: a test that built it from the constant the service reads would pass
//! whatever that constant said.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{assert_refusal, params, Emulator};

/// The sentence ElastiCache refuses a malformed user id with: wholly fixed text for the error
/// class, naming neither the member nor the value.
const USER_ID_FORM: &str = "User id must begin with a letter; must contain only ASCII letters, \
                            digits, and hyphens; and must not end with a hyphen or contain two \
                            consecutive hyphens.";

/// Every way a value can miss the form the member's pattern states: the leading character, the
/// character set, and the two spellings borrowed from other products.
const MALFORMED: &[(&str, &str)] = &[
    ("a leading digit", "9abc"),
    ("a leading hyphen", "-abc"),
    ("an underscore", "u_abc"),
    ("a leading underscore", "_abc"),
    ("a dot", "user.one"),
    ("a space", "user one"),
    ("a character outside ASCII", "caf\u{e9}-user"),
    ("a colon", "user:one"),
];

/// Every operation that NAMES a user through a `UserId` member of its own, with the rest of a
/// request that operation needs so the call reaches the member rather than being refused for
/// something it is missing.
///
/// `DescribeUsers` is deliberately absent: that operation RESOLVES the id instead of naming a
/// user, and what it answers for an id outside the form is
/// [`the_read_resolves_a_user_id_whatever_its_form`]'s subject.
const OPERATIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "CreateUser",
        &[
            ("UserName", "form-row"),
            ("Engine", "redis"),
            ("AccessString", "on ~* +@all"),
            ("NoPasswordRequired", "true"),
        ],
    ),
    ("ModifyUser", &[("AccessString", "on ~* +@all")]),
    ("DeleteUser", &[]),
];

/// The user id both halves of the positive control use: letters, a digit and a hyphen, which
/// the pattern admits.
const WELL_FORMED: &str = "form-row-9";

#[tokio::test]
async fn a_user_id_outside_the_modelled_pattern_is_the_modelled_bad_parameter_value() {
    let emulator = Emulator::new();

    for &(action, rest) in OPERATIONS {
        for &(how, value) in MALFORMED {
            let case = format!("{action} with {how} ({value:?})");
            let mut pairs = params(&[("UserId", value)]);
            pairs.extend(params(rest));
            let refused = emulator.call(action, &pairs).await;
            assert_refusal(&case, &refused, 400, "InvalidParameterValue", USER_ID_FORM);
        }
    }
}

#[tokio::test]
async fn a_create_the_form_rule_refuses_stores_no_user() {
    let emulator = Emulator::new();

    // The account starts with the one user ElastiCache gives it, and every refused create must
    // leave it holding exactly that one: the refusal comes before any state is written.
    for &(how, value) in MALFORMED {
        let case = format!("a create with {how} ({value:?})");
        let mut pairs = params(&[("UserId", value)]);
        pairs.extend(params(OPERATIONS[0].1));
        let refused = emulator.call(OPERATIONS[0].0, &pairs).await;
        assert_refusal(&case, &refused, 400, "InvalidParameterValue", USER_ID_FORM);

        let page = emulator.call("DescribeUsers", &params(&[])).await;
        assert_eq!(
            page.all("UserId"),
            vec![state::DEFAULT_USER_ID],
            "case {case:?}: a refused create must store no user, got {}",
            page.body
        );
    }
}

#[tokio::test]
async fn the_read_resolves_a_user_id_whatever_its_form() {
    let emulator = Emulator::new();

    // Every id the form excludes is an id the account holds no user for, and the read says so:
    // the modelled not-found, naming the id exactly as the request sent it.
    for &(how, value) in MALFORMED {
        let case = format!("DescribeUsers with {how} ({value:?})");
        let answered = emulator
            .call("DescribeUsers", &params(&[("UserId", value)]))
            .await;
        assert_refusal(
            &case,
            &answered,
            404,
            "UserNotFound",
            &format!("User {value} not found."),
        );
    }

    // The account's own users are not what decides that: a read of a malformed id answers the
    // same not-found while the account holds users the read DOES report, and the probes leave
    // what it holds untouched.
    let mut pairs = params(&[("UserId", WELL_FORMED)]);
    pairs.extend(params(OPERATIONS[0].1));
    let created = emulator.call("CreateUser", &pairs).await;
    assert_eq!(
        created.status, 200,
        "the control user must be stored, got {} {}",
        created.status, created.body
    );
    for &(how, value) in MALFORMED {
        let case = format!("DescribeUsers with {how} ({value:?}) beside a stored user");
        let answered = emulator
            .call("DescribeUsers", &params(&[("UserId", value)]))
            .await;
        assert_refusal(
            &case,
            &answered,
            404,
            "UserNotFound",
            &format!("User {value} not found."),
        );
    }
    let page = emulator.call("DescribeUsers", &params(&[])).await;
    assert_eq!(
        page.all("UserId"),
        vec![state::DEFAULT_USER_ID, WELL_FORMED],
        "the reads of malformed ids must have changed nothing the account holds, got {}",
        page.body
    );

    // The one thing left of the member's own window: `UserId` is `@length(min: 1)`, so a member
    // that arrived with no value at all names no user to resolve, and it is the bad parameter
    // value this service words for a parameter that arrived empty.
    let blank = emulator
        .call("DescribeUsers", &params(&[("UserId", "")]))
        .await;
    assert_refusal(
        "DescribeUsers with a blank id",
        &blank,
        400,
        "InvalidParameterValue",
        "The parameter UserId must be provided and must not be blank.",
    );
}

#[tokio::test]
async fn an_id_the_pattern_admits_is_judged_by_the_user_instead() {
    let emulator = Emulator::new();

    // Before the create: the operations that RESOLVE the id report the user absent rather than
    // the form rule, so the refusals above are about the value's form and not about the
    // operation refusing every request.
    for action in ["ModifyUser", "DeleteUser", "DescribeUsers"] {
        let case = format!("{action} for a well-formed id the account does not hold");
        let mut pairs = params(&[("UserId", WELL_FORMED)]);
        if action == "ModifyUser" {
            pairs.extend(params(&[("AccessString", "on ~* +@all")]));
        }
        let answered = emulator.call(action, &pairs).await;
        assert_refusal(
            &case,
            &answered,
            404,
            "UserNotFound",
            &format!("User {WELL_FORMED} not found."),
        );
    }

    // And the create stores it, so an id the pattern admits round-trips through the reader.
    let mut pairs = params(&[("UserId", WELL_FORMED)]);
    pairs.extend(params(OPERATIONS[0].1));
    let created = emulator.call("CreateUser", &pairs).await;
    assert_eq!(
        created.status, 200,
        "an id the pattern admits must be stored, got {} {}",
        created.status, created.body
    );
    let stored = emulator
        .call("DescribeUsers", &params(&[("UserId", WELL_FORMED)]))
        .await;
    assert_eq!(
        (stored.status, stored.text("UserId")),
        (200, Some(WELL_FORMED)),
        "the stored user must read back under its id, got {} {}",
        stored.status,
        stored.body
    );
}
