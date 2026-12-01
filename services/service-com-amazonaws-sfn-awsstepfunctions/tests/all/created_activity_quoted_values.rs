// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the VALUE half of the clauses `CreateActivity` refuses a request
//! with, driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.CreateActivity`) through the production
//! `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request observes in
//! `$.message`.
//!
//! The rule under test is the one `created_machine_quoted_values` pins for the other create:
//! a constraint clause quotes the value the request carried at the member it is about IN
//! FULL — however long that value is and at whatever depth the member sits — because the
//! clause is the only place a refusal reports the offending input back, so a caller that
//! compares the echo against what it sent has to find its own bytes there and no rendering
//! of the server's own (a prefix plus a byte count) may stand in for them. The rule is a
//! property of this SERVICE's refusals rather than of one operation, which is why this suite
//! drives the OTHER create that carries the same bounded members.
//!
//! The rows span every length-bounded member of this operation whose clause states its value,
//! each probed at both ends of its modelled bound and far past the maximum, because the
//! divergence this pins only appears once a value is longer than the framework's own echo
//! ceiling and is sensitive to where the cut would fall.
//!
//! The harness (`Emulator`) is the one `state_machine_lifecycle` builds and `failure` is
//! `error_messages`' own; `tests/all/main.rs` is this binary's crate root, so each is reached
//! through `crate::`.

use serde_json::{json, Value};

use crate::error_messages::failure;
use crate::state_machine_lifecycle::Emulator;

/// The operation every row below calls.
const OPERATION: &str = "CreateActivity";

/// Every length-bounded member of `CreateActivity` whose rejected value a clause STATES, with
/// the maximum its target shape declares and the path a clause reports it at.
///
/// Read off the model rather than derived here, because the point of a row is that the number
/// the clause states is the member's modelled bound:
/// `smithy_query(query="operation",operation="CreateActivity")` reports `name` targeting
/// `Name` `@length` 1..80, `tags` targeting `TagList` and `encryptionConfiguration` targeting
/// `EncryptionConfiguration`, and `smithy_query(query="shape",shape="Tag,KmsKeyId")` reports a
/// tag's `key` 1..128, its `value` 0..256 and `kmsKeyId` 1..2048.
///
/// `(case, the member path a clause reports, the modelled maximum, the value's leading text)`
const QUOTED_MEMBERS: &[(&str, &str, usize, &str)] = &[
    (
        "the name a create gives the activity",
        "name",
        80,
        "created-activity-name-",
    ),
    (
        "a tag key, inside the list the request carries",
        "tags.1.member.key",
        128,
        "created-activity-tag-key-",
    ),
    (
        "a tag value, inside the list the request carries",
        "tags.1.member.value",
        256,
        "created-activity-tag-value-",
    ),
    (
        "the key an encryption configuration names, one structure deep",
        "encryptionConfiguration.kmsKeyId",
        2048,
        "alias/created-activity-",
    ),
];

/// The two renderings the framework's own walk writes in place of a value it will not quote
/// whole — a prefix followed by `... [<n> bytes]` — neither of which is text this API emits.
const SERVER_RENDERINGS: [&str; 2] = ["... [", " bytes]"];

/// `prefix`, padded with `filler` or cut, to exactly `characters` characters.
fn padded_with(prefix: &str, characters: usize, filler: char) -> String {
    let mut value = prefix.to_string();
    value.truncate(characters);
    while value.chars().count() < characters {
        value.push(filler);
    }
    value
}

/// `prefix`, padded to exactly `characters` ASCII characters.
fn padded(prefix: &str, characters: usize) -> String {
    padded_with(prefix, characters, 'k')
}

/// The request one row sends: `value` at `member`, beside whatever else the operation needs so
/// the only constraint the request breaks is the one under test.
fn request(member: &str, value: &str) -> Value {
    let mut body = json!({ "name": "quoted-activity" });
    match member {
        "name" => body["name"] = json!(value),
        "tags.1.member.key" => {
            body["tags"] = json!([{ "key": value, "value": "quoted-activity" }]);
        }
        "tags.1.member.value" => {
            body["tags"] = json!([{ "key": "quoted-activity", "value": value }]);
        }
        "encryptionConfiguration.kmsKeyId" => {
            body["encryptionConfiguration"] = json!({
                "type": "CUSTOMER_MANAGED_KMS_KEY",
                "kmsKeyId": value,
            });
        }
        other => panic!("case {other:?}: no request shape is stated for that member"),
    }
    body
}

/// The whole message a `@length` bound broken by `value` at `member` is refused with.
fn broken_bound(value: &str, member: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: {requirement}"
    )
}

/// One row's refusal: a 400 `ValidationException` whose message is the clause quoting `value`
/// whole, with neither of the server's own renderings anywhere in it.
async fn refuses_quoting_whole(
    emulator: &Emulator,
    case: &str,
    member: &str,
    requirement: &str,
    value: &str,
) {
    let body = request(member, value);
    let (status, code, message) = failure(emulator, case, OPERATION, &body).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} {code:?} with \
         {message:?}"
    );
    let expected = broken_bound(value, member, requirement);
    assert_eq!(
        message, expected,
        "case {case:?}: expected the clause to quote the whole submitted value ({expected:?}), \
         got {message:?}"
    );
    for rendering in SERVER_RENDERINGS {
        assert!(
            !message.contains(rendering),
            "case {case:?}: expected no {rendering:?} rendering of the value, got {message:?}"
        );
    }
}

/// A clause about a `@length` maximum quotes the whole submitted value at every
/// length-bounded member of this operation whose clause states one.
///
/// Each member is probed one character past its modelled maximum — the smallest value that
/// bound refuses — and far past it, because the framework's own echo ceiling is 256 bytes: a
/// member whose maximum is below it diverges only on the long row, and a fix that merely
/// raised that ceiling would pass one length and fail the other.
#[tokio::test]
async fn a_length_clause_of_a_created_activity_quotes_the_whole_submitted_value() {
    let emulator = Emulator::new();

    for (case, member, max, prefix) in QUOTED_MEMBERS {
        let requirement = format!("Member must have length less than or equal to {max}");
        for characters in [max + 1, max + 1 + 1_777] {
            let case = format!("{case} of {characters} characters");
            let value = padded(prefix, characters);
            refuses_quoting_whole(&emulator, &case, member, &requirement, &value).await;
        }
    }
}

/// The same clause quotes the value whole at the other end of the bound: a member declared
/// `@length` 1.. refuses the EMPTY value, and states it.
///
/// `tags.1.member.value` is not a row: `Tag$value` is bounded 0..256, so the empty string is a
/// value it admits — which is the control that makes this test about the bound rather than
/// about emptiness.
#[tokio::test]
async fn a_minimum_length_clause_of_a_created_activity_states_the_value_it_refused() {
    let emulator = Emulator::new();

    // (case, the member path, the requirement a broken minimum states)
    let rows = [
        (
            "an empty name",
            "name",
            "Member must have length greater than or equal to 1",
        ),
        (
            "an empty tag key",
            "tags.1.member.key",
            "Member must have length greater than or equal to 1",
        ),
        (
            "an empty key in an encryption configuration",
            "encryptionConfiguration.kmsKeyId",
            "Member must have length greater than or equal to 1",
        ),
    ];

    for (case, member, requirement) in rows {
        refuses_quoting_whole(&emulator, case, member, requirement, "").await;
    }
}

/// The clause quotes the whole value whatever FORM that value takes, at one length well past
/// the framework's echo ceiling.
///
/// The rows differ along what the value is made of — the ARN and alias forms `kmsKeyId`
/// accepts, one repeated character, and characters outside ASCII, whose encoding is where a
/// cut taken on bytes rather than on characters shows — because the rule is about the value
/// the request carried and not about the shape of any one recorded identifier.
#[tokio::test]
async fn a_rejected_key_reference_is_quoted_whole_whatever_form_it_takes() {
    let emulator = Emulator::new();
    /// One character past `KmsKeyId`'s modelled maximum is enough to be refused; these rows
    /// sit far past the framework's 256-byte echo ceiling as well.
    const CHARACTERS: usize = 2_049;
    const REQUIREMENT: &str = "Member must have length less than or equal to 2048";

    // (case, the value's leading text, the character it is padded with)
    let forms = [
        (
            "a key ARN carrying a long key id",
            "arn:aws:kms:us-west-2:000000000000:key/",
            '7',
        ),
        ("an alias of one repeated character", "alias/", 'k'),
        ("an alias carrying path separators", "alias/one/two/", '/'),
        ("a value of one repeated character", "", 'z'),
    ];

    for (case, prefix, filler) in forms {
        let value = padded_with(prefix, CHARACTERS, filler);
        refuses_quoting_whole(
            &emulator,
            case,
            "encryptionConfiguration.kmsKeyId",
            REQUIREMENT,
            &value,
        )
        .await;
    }

    // Outside ASCII: the value is longer than the maximum in characters and in UTF-8 bytes
    // alike, so it is refused either way, and nothing of it may be cut.
    let outside_ascii = padded_with("alias/", CHARACTERS, 'é');
    refuses_quoting_whole(
        &emulator,
        "an alias carrying characters outside ASCII",
        "encryptionConfiguration.kmsKeyId",
        REQUIREMENT,
        &outside_ascii,
    )
    .await;
}

/// A request breaking the bound of TWO members has both clauses quote their own submitted
/// value whole: the restoring is per clause, not a property of a refusal that states one.
///
/// The envelope's count word and separator are the framework's own, so what is asserted here
/// is the two values and the absence of the server's renderings rather than the whole
/// sentence.
#[tokio::test]
async fn every_clause_of_one_refused_create_quotes_its_own_submitted_value() {
    let emulator = Emulator::new();
    let name = padded("two-clause-activity-name-", 300);
    let key = padded("alias/two-clause-activity-", 3_000);
    let body = json!({
        "name": &name,
        "encryptionConfiguration": {
            "type": "CUSTOMER_MANAGED_KMS_KEY",
            "kmsKeyId": &key,
        },
    });
    let case = "a create breaking the bound of its name and of its key reference";
    let (status, code, message) = failure(&emulator, case, OPERATION, &body).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} {code:?} with \
         {message:?}"
    );
    for (member, value) in [
        ("name", &name),
        ("encryptionConfiguration.kmsKeyId", &key),
    ] {
        assert!(
            message.contains(value.as_str()),
            "case {case:?}: expected the whole value submitted at {member:?} back in the \
             refusal, got {message:?}"
        );
    }
    for rendering in SERVER_RENDERINGS {
        assert!(
            !message.contains(rendering),
            "case {case:?}: expected no {rendering:?} rendering of a value, got {message:?}"
        );
    }
}
