// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the VALUE half of the clauses `CreateStateMachine` refuses a
//! request with, driven over this service's own wire protocol (`awsJson1_0`, `POST /`
//! with `X-Amz-Target: AWSStepFunctions.CreateStateMachine`) through the production
//! `MultiServiceRouter`, so what is asserted is what a signed AWS SDK request observes in
//! `$.message`.
//!
//! The rule under test: a constraint clause quotes the value the request carried at the
//! member it is about IN FULL — however long that value is, whatever form it takes and at
//! whatever depth the member sits — because the clause is the only place a refusal reports
//! the offending input back, so a caller that compares the echo against what it sent has to
//! find its own bytes there and no rendering of the server's own (a prefix plus a byte
//! count) may stand in for them.
//!
//! The rows span every length-bounded member of this operation whose clause STATES its
//! value — a member the model marks `@sensitive` states none, which is `refusal_vocabulary`'s
//! own rule — each probed at its modelled maximum plus one and far past it, and then the
//! FORMS one such value takes, because the divergence this pins only appears once a value is
//! longer than the framework's own echo ceiling and is sensitive to where the cut would fall.
//!
//! The harness (`Emulator`) is the one `state_machine_lifecycle` builds and `failure` is
//! `error_messages`' own; `tests/all/main.rs` is this binary's crate root, so each is reached
//! through `crate::`.

use serde_json::{json, Value};

use crate::error_messages::failure;
use crate::state_machine_lifecycle::{Emulator, HELLO_DEFINITION, ROLE_ARN};

/// The operation every row below calls.
const OPERATION: &str = "CreateStateMachine";

/// Every length-bounded member of `CreateStateMachine` whose rejected value a clause
/// STATES, with the maximum its target shape declares and the path a clause reports it at.
///
/// Read off the model rather than derived here, because the point of a row is that the
/// number the clause states is the member's modelled bound:
/// `smithy_query(query="operation",operation="CreateStateMachine")` reports `name`
/// targeting `Name` `@length` 1..80, `roleArn` targeting `Arn` 1..256, `tags` targeting
/// `TagList` and `encryptionConfiguration` targeting `EncryptionConfiguration`, and
/// `smithy_query(query="shape",shape="Tag,KmsKeyId")` reports a tag's `key` 1..128, its
/// `value` 0..256 and `kmsKeyId` 1..2048. The two members the model marks `@sensitive`
/// (`definition`, `versionDescription`) are not rows: their clause states no value at all.
///
/// `(case, the member path a clause reports, the modelled maximum, the value's leading text)`
const QUOTED_MEMBERS: &[(&str, &str, usize, &str)] = &[
    (
        "the role a created machine would assume",
        "roleArn",
        256,
        "arn:aws:iam::000000000000:role/created-machine-path/padding-",
    ),
    (
        "the name a create gives the machine",
        "name",
        80,
        "created-machine-name-",
    ),
    (
        "a tag key, inside the list the request carries",
        "tags.1.member.key",
        128,
        "created-machine-tag-key-",
    ),
    (
        "a tag value, inside the list the request carries",
        "tags.1.member.value",
        256,
        "created-machine-tag-value-",
    ),
    (
        "the key an encryption configuration names, one structure deep",
        "encryptionConfiguration.kmsKeyId",
        2048,
        "arn:aws:kms:us-west-2:000000000000:key/created-machine-",
    ),
];

/// The two renderings the framework's own walk writes in place of a value it will not
/// quote whole — a prefix followed by `... [<n> bytes]` — neither of which is text this
/// API emits.
const SERVER_RENDERINGS: [&str; 2] = ["... [", " bytes]"];

/// `prefix`, padded with `filler` or cut, to exactly `characters` ASCII characters.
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
    padded_with(prefix, characters, 'q')
}

/// The request one row sends: `value` at `member`, beside whatever else the operation needs
/// so the only constraint the request breaks is the one under test.
fn request(member: &str, value: &str) -> Value {
    let mut body = json!({
        "name": "quoted-create",
        "definition": HELLO_DEFINITION,
        "roleArn": ROLE_ARN,
    });
    match member {
        "roleArn" => body["roleArn"] = json!(value),
        "name" => body["name"] = json!(value),
        "tags.1.member.key" => {
            body["tags"] = json!([{ "key": value, "value": "quoted-create" }]);
        }
        "tags.1.member.value" => {
            body["tags"] = json!([{ "key": "quoted-create", "value": value }]);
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

/// The whole message a `@length` maximum broken by `value` at `member` is refused with.
fn over_maximum(value: &str, member: &str, max: usize) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: Member must have length less than or equal to {max}"
    )
}

/// One row's refusal: a 400 `ValidationException` whose message is the clause quoting
/// `value` whole, with neither of the server's own renderings anywhere in it.
async fn refuses_quoting_whole(
    emulator: &Emulator,
    case: &str,
    member: &str,
    max: usize,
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
    let expected = over_maximum(value, member, max);
    assert_eq!(
        message, expected,
        "case {case:?}: expected the clause to quote the whole submitted value \
         ({expected:?}), got {message:?}"
    );
    assert!(
        message.contains(value),
        "case {case:?}: expected the submitted value back in the clause, got {message:?}"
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
/// bound refuses — and far past it, because the framework's own echo ceiling is 256 bytes:
/// a member whose maximum is below it diverges only on the long row, and a fix that merely
/// raised that ceiling would pass one length and fail the other.
#[tokio::test]
async fn a_length_clause_of_a_create_quotes_the_whole_submitted_value() {
    let emulator = Emulator::new();

    for (case, member, max, prefix) in QUOTED_MEMBERS {
        for characters in [max + 1, max + 1 + 1_777] {
            let case = format!("{case} of {characters} characters");
            let value = padded(prefix, characters);
            refuses_quoting_whole(&emulator, &case, member, *max, &value).await;
        }
    }
}

/// The same clause quotes the whole value whatever FORM that value takes, at one length
/// well past the framework's echo ceiling.
///
/// The rows differ along what the value is made of — path segments, the symbols an IAM role
/// path admits, one repeated character, and characters outside ASCII, whose encoding is
/// where a cut taken on bytes rather than on characters shows — because the rule is about
/// the value the request carried and not about the shape of any one recorded ARN.
#[tokio::test]
async fn a_rejected_role_arn_is_quoted_whole_whatever_form_it_takes() {
    let emulator = Emulator::new();
    /// One character past `Arn`'s modelled maximum is enough to be refused; these rows sit
    /// far past the framework's 256-byte echo ceiling as well.
    const CHARACTERS: usize = 1_024;

    // (case, the value's leading text, the character it is padded with)
    let forms = [
        (
            "a role ARN carrying several path segments",
            "arn:aws:iam::000000000000:role/boundary-path/boundary-path/deeper/",
            '/',
        ),
        (
            "a role ARN carrying the symbols a role path admits",
            "arn:aws:iam::000000000000:role/_+=,.@-/probe/",
            '-',
        ),
        ("a value of one repeated character", "", 'z'),
    ];

    for (case, prefix, filler) in forms {
        let value = padded_with(prefix, CHARACTERS, filler);
        refuses_quoting_whole(&emulator, case, "roleArn", 256, &value).await;
    }

    // Outside ASCII: the value is longer than the maximum in characters and in UTF-8 bytes
    // alike, so it is refused either way, and nothing of it may be cut.
    let outside_ascii = padded_with("arn:aws:iam::000000000000:role/", CHARACTERS, 'é');
    refuses_quoting_whole(
        &emulator,
        "a role ARN carrying characters outside ASCII",
        "roleArn",
        256,
        &outside_ascii,
    )
    .await;
}

/// A request breaking the bound of TWO members has both clauses quote their own submitted
/// value whole: the restoring is per clause, not a property of a refusal that states one.
///
/// The envelope's count word and separator are the framework's own, so what is asserted
/// here is the two values and the absence of the server's renderings rather than the whole
/// sentence.
#[tokio::test]
async fn every_clause_of_one_refusal_quotes_its_own_submitted_value() {
    let emulator = Emulator::new();
    let role = padded(
        "arn:aws:iam::000000000000:role/two-clause-probe/padding-",
        300,
    );
    let name = padded("two-clause-probe-name-", 300);
    let body = json!({
        "name": &name,
        "definition": HELLO_DEFINITION,
        "roleArn": &role,
    });
    let case = "a create breaking the bound of its name and of its role";
    let (status, code, message) = failure(&emulator, case, OPERATION, &body).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected a 400 ValidationException, got {status} {code:?} with \
         {message:?}"
    );
    for (member, value) in [("roleArn", &role), ("name", &name)] {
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
