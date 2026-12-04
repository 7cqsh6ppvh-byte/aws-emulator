// SPDX-License-Identifier: CC0-1.0

//! What a constraint refusal of this service states for a member the model marks
//! `@sensitive`.
//!
//! The RULE: a refusal clause never words the value of such a member into the response —
//! it names the input position and the requirement alone (`Value at '<path>' failed to
//! satisfy constraint: <requirement>`), which is the framework's own rendering for a
//! violation whose value it withheld. The echo is the one place a service reports the
//! offending input back, so every OTHER member keeps it, and a member that was absent
//! keeps the `null` an absent member is stated as: the two readings a withheld clause must
//! not be confused with.
//!
//! The rows span what the rule generalises over rather than one request: both operations
//! whose input carries credentials and all three of their credential lists, the element
//! position inside a list, the constraint CLASS the member breaks (its `@length` minimum
//! and its maximum), the length of the value sent, and how many clauses one refusal
//! carries. The negative control is the member sitting BESIDE the secret in the same
//! structure, whose value is quoted, and the positive controls are the published bounds
//! of `SecretId`'s own `@length`, which are served.
//!
//! Source of the members under test: `smithy_query(query="shape",
//! shape="ApplicationCredential,SecretId",
//! model_path="services/service-com-amazonaws-ssmsap-ssmsap/smithy-model/com-amazonaws-ssmsap-ssmsap.json")`
//! — `ApplicationCredential$SecretId` targets `SecretId`, `@sensitive` with `@length(min:
//! 1, max: 100)`, beside `DatabaseName` (`@length(min: 1, max: 100)`, not sensitive) and
//! `CredentialType` (the enum `[ADMIN]`).
//!
//! Every case goes through the real router (the harness `tests/all/application_lifecycle.rs`
//! owns), so the restJson1 routing, the boundary constraint walk and this service's refusal
//! wording all run exactly as they do in the emulator binary.

use serde_json::{json, Value};

use crate::application_lifecycle::{rendered, settle, Emulator, Reply};
use crate::validation_message_rendering::{message, VALIDATION_EXCEPTION};

/// An `ApplicationId` inside its modelled length and pattern, so a row's own credential is
/// the only member that fails.
const APPLICATION_ID: &str = "HDB-TEST";

/// An instance id inside `InstanceId`'s modelled pattern, so `Instances` is satisfied.
const INSTANCE_ID: &str = "i-0123456789abcdef0";

/// The `DatabaseName` a well-formed credential names.
const DATABASE: &str = "HDB";

/// The one value `CredentialType` admits.
const CREDENTIAL_TYPE: &str = "ADMIN";

/// How every secret these rows send begins, so a response disclosing any PREFIX of one —
/// an elided echo included — is caught and not just a response quoting it whole.
const SECRET_MARKER: &str = "sap-hana-admin-secret-arn";

/// `SecretId`'s modelled `@length` bounds.
const SECRET_MIN: usize = 1;
const SECRET_MAX: usize = 100;

/// A secret of `length` bytes, beginning with [`SECRET_MARKER`].
fn secret(length: usize) -> String {
    let mut value = String::from(SECRET_MARKER);
    value.truncate(length);
    while value.len() < length {
        value.push('x');
    }
    value
}

/// One credential, as the input shape declares it.
fn credential(database: &str, secret: &str) -> Value {
    json!({
        "DatabaseName": database,
        "CredentialType": CREDENTIAL_TYPE,
        "SecretId": secret,
    })
}

/// A `RegisterApplication` body carrying `credentials`, with every other required member
/// satisfied.
fn registration(credentials: Vec<Value>) -> Value {
    json!({
        "ApplicationId": APPLICATION_ID,
        "ApplicationType": "HANA",
        "Instances": [INSTANCE_ID],
        "SapInstanceNumber": "00",
        "Sid": "HDB",
        "Credentials": credentials,
    })
}

/// An `UpdateApplicationSettings` body carrying `credentials` under the list member
/// `member`.
fn settings(member: &str, credentials: Vec<Value>) -> Value {
    json!({
        "ApplicationId": APPLICATION_ID,
        member: credentials,
    })
}

/// Assert `reply` is the modelled constraint refusal — HTTP 400 `ValidationException` —
/// and answer its message.
fn refusal(case: &str, reply: &Reply) -> String {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected 400, got {}: {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.code(),
        VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?}",
        reply.code()
    );
    message(reply)
}

/// Assert nothing of `sent` — not the value, not a prefix of it — reached the response at
/// all, headers' error code and body alike.
fn assert_discloses_nothing(case: &str, reply: &Reply, sent: &str) {
    let answered = rendered(reply);
    // A value shorter than the marker is a PREFIX of it, which any text can carry by
    // chance; what is asserted of every row either way is that the marker is absent, so a
    // disclosed secret — whole or elided to a prefix — is caught.
    if sent.len() >= SECRET_MARKER.len() {
        assert!(
            !answered.contains(sent),
            "case {case:?}: expected the secret to be withheld, got {answered:?}"
        );
    }
    assert!(
        !answered.contains(SECRET_MARKER),
        "case {case:?}: expected no part of the secret in the response, got {answered:?}"
    );
}

/// One refused request: a label, the operation's URI path, the body, the secret it carried,
/// the input position the clause names and the requirement it reports.
struct WithheldCase {
    label: &'static str,
    path: &'static str,
    body: Value,
    sent: String,
    member: String,
    requirement: String,
}

/// The requirement a value longer than `SecretId`'s maximum states.
fn too_long() -> String {
    format!("Member must have length less than or equal to {SECRET_MAX}")
}

/// The requirement a value shorter than `SecretId`'s minimum states.
fn too_short() -> String {
    format!("Member must have length greater than or equal to {SECRET_MIN}")
}

/// The rows: both operations that take credentials, all three credential list members, the
/// element position, both `@length` bounds and several value lengths.
fn withheld_cases() -> Vec<WithheldCase> {
    let past_max = secret(SECRET_MAX + 1);
    let far_past_max = secret(400);
    vec![
        WithheldCase {
            label: "a secret one byte past the maximum, the only credential",
            path: "/register-application",
            body: registration(vec![credential(DATABASE, &past_max)]),
            sent: past_max.clone(),
            member: "credentials.1.member.secretId".to_string(),
            requirement: too_long(),
        },
        WithheldCase {
            label: "a secret far past the maximum, so the framework would elide its echo",
            path: "/register-application",
            body: registration(vec![credential(DATABASE, &far_past_max)]),
            sent: far_past_max,
            member: "credentials.1.member.secretId".to_string(),
            requirement: too_long(),
        },
        WithheldCase {
            label: "an empty secret, which breaks the minimum instead",
            path: "/register-application",
            body: registration(vec![credential(DATABASE, "")]),
            sent: String::new(),
            member: "credentials.1.member.secretId".to_string(),
            requirement: too_short(),
        },
        WithheldCase {
            label: "a bad secret at the second position, after a well-formed credential",
            path: "/register-application",
            body: registration(vec![
                credential(DATABASE, &secret(SECRET_MAX)),
                credential("SYSTEMDB", &past_max),
            ]),
            sent: past_max.clone(),
            member: "credentials.2.member.secretId".to_string(),
            requirement: too_long(),
        },
        WithheldCase {
            label: "the credentials an update ADDS",
            path: "/update-application-settings",
            body: settings(
                "CredentialsToAddOrUpdate",
                vec![credential(DATABASE, &past_max)],
            ),
            sent: past_max.clone(),
            member: "credentialsToAddOrUpdate.1.member.secretId".to_string(),
            requirement: too_long(),
        },
        WithheldCase {
            label: "the credentials an update REMOVES, at the second position",
            path: "/update-application-settings",
            body: settings(
                "CredentialsToRemove",
                vec![
                    credential(DATABASE, &secret(SECRET_MIN)),
                    credential("SYSTEMDB", &past_max),
                ],
            ),
            sent: past_max,
            member: "credentialsToRemove.2.member.secretId".to_string(),
            requirement: too_long(),
        },
        WithheldCase {
            label: "an empty secret in an update's added credentials",
            path: "/update-application-settings",
            body: settings("CredentialsToAddOrUpdate", vec![credential(DATABASE, "")]),
            sent: String::new(),
            member: "credentialsToAddOrUpdate.1.member.secretId".to_string(),
            requirement: too_short(),
        },
    ]
}

/// RULE: a clause about a member the model marks `@sensitive` names the input position and
/// the requirement and NO value, so nothing the member carried reaches the response.
#[tokio::test]
async fn a_refusal_of_a_sensitive_member_states_no_value() {
    let emulator = Emulator::new();

    for case in withheld_cases() {
        let WithheldCase {
            label,
            path,
            body,
            sent,
            member,
            requirement,
        } = case;
        let reply = emulator.send(path, body).await;
        let actual = refusal(label, &reply);
        let expected = format!(
            "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
             {requirement}"
        );
        assert_eq!(
            actual, expected,
            "case {label:?}: expected {expected:?}, got {actual:?}"
        );
        assert_discloses_nothing(label, &reply, &sent);
        // Nor is a value the caller DID send reported as the `null` an absent member is
        // stated as: the member was there, only its value is withheld.
        assert!(
            !actual.contains("Value null"),
            "case {label:?}: a member the request carried is not an absent one, got {actual:?}"
        );
    }
}

/// RULE, the other side: the echo is dropped only for the member the model does not
/// disclose — the member BESIDE it in the same structure element still quotes the value it
/// was sent, under its own full path.
#[tokio::test]
async fn a_member_beside_the_secret_still_quotes_its_value() {
    let emulator = Emulator::new();
    let long_database = "d".repeat(101);

    // (label, path, body, the whole expected message)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a database name past its maximum, registering",
            "/register-application",
            registration(vec![credential(&long_database, &secret(SECRET_MAX))]),
            format!(
                "1 validation error detected: Value '{long_database}' at \
                 'credentials.1.member.databaseName' failed to satisfy constraint: Member \
                 must have length less than or equal to 100"
            ),
        ),
        (
            "an empty database name, updating",
            "/update-application-settings",
            settings(
                "CredentialsToAddOrUpdate",
                vec![credential("", &secret(SECRET_MAX))],
            ),
            "1 validation error detected: Value '' at \
             'credentialsToAddOrUpdate.1.member.databaseName' failed to satisfy constraint: \
             Member must have length greater than or equal to 1"
                .to_string(),
        ),
    ];

    for (label, path, body, expected) in rows {
        let reply = emulator.send(path, body).await;
        let actual = refusal(label, &reply);
        assert_eq!(
            actual, expected,
            "case {label:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: a refusal carrying BOTH clauses words them in one envelope — the sensitive
/// member's without a value, its neighbour's with one — so the withholding is per member
/// and not per message.
#[tokio::test]
async fn one_envelope_withholds_only_the_sensitive_clause() {
    let emulator = Emulator::new();
    let long_database = "d".repeat(101);
    let sent = secret(SECRET_MAX + 1);

    let reply = emulator
        .send(
            "/register-application",
            registration(vec![credential(&long_database, &sent)]),
        )
        .await;
    let label = "a long database name and a long secret in one credential";
    let actual = refusal(label, &reply);
    assert!(
        actual.starts_with("2 validation errors detected: "),
        "case {label:?}: expected the plural envelope over two clauses, got {actual:?}"
    );
    for clause in [
        format!(
            "Value '{long_database}' at 'credentials.1.member.databaseName' failed to satisfy \
             constraint: Member must have length less than or equal to 100"
        ),
        "Value at 'credentials.1.member.secretId' failed to satisfy constraint: Member must \
         have length less than or equal to 100"
            .to_string(),
    ] {
        assert!(
            actual.contains(&clause),
            "case {label:?}: expected the clause {clause:?}, got {actual:?}"
        );
    }
    assert_eq!(
        actual.matches("; ").count(),
        1,
        "case {label:?}: expected the two clauses joined with a single `; `, got {actual:?}"
    );
    assert_discloses_nothing(label, &reply, &sent);
}

/// RULE, the bounds: a secret INSIDE `SecretId`'s modelled `@length` is not refused for it
/// — at each published bound — so what the rows above pin is the refusal's wording and not
/// a credential this service will not take.
#[tokio::test]
async fn a_secret_inside_its_modelled_length_is_served() {
    let emulator = Emulator::new();

    for (label, length) in [
        ("the shortest secret the model admits", SECRET_MIN),
        ("a secret inside both bounds", 40),
        ("the longest secret the model admits", SECRET_MAX),
    ] {
        let sent = secret(length);
        let reply = emulator
            .send(
                "/register-application",
                registration(vec![credential(DATABASE, &sent)]),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {label:?}: expected 200, got {}: {:?}",
            reply.status, reply.body
        );
        // And a served registration reports nothing of the secret either: what the record
        // names of a credential is the database it reaches and its type.
        assert_discloses_nothing(label, &reply, &sent);

        // The registration is asynchronous, and the next row registers the same
        // application id: waiting the clock out leaves the store in its terminal state
        // before it does.
        settle().await;
        let reply = emulator
            .send(
                "/deregister-application",
                json!({ "ApplicationId": APPLICATION_ID }),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {label:?}: expected 200 from DeregisterApplication, got {reply:?}"
        );
        settle().await;
    }
}
