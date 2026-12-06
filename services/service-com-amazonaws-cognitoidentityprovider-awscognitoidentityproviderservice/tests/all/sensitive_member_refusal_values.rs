// SPDX-License-Identifier: CC0-1.0

//! WHICH value a constraint refusal of this service quotes, for a member the model marks as
//! one whose value is not to be disclosed.
//!
//! The rule: a clause quotes the value the request carried at the refused member, EXCEPT
//! where the model marks that member's value `@sensitive` — there the clause names the
//! member and the requirement alone, `Value at '<member path>' failed to satisfy constraint:
//! <requirement>`, and the submitted value appears nowhere in the response. The one marked
//! member whose value Amazon Cognito quotes anyway is the app client ID, which identifies
//! the client a call ran against and authenticates nothing: its recorded refusals state it.
//!
//! The rows span what the rule generalises over: whether the model marks the member, the
//! shape the member targets (`UsernameType`, `SecretHashType`, `TokenModelType`,
//! `PasswordType`, `SessionType`, `AttributeValueType` marked; `AttributeNameType`,
//! `GroupNameType`, `UserPoolIdType`, `ClientIdType` — the exception — read from
//! `smithy_query(query="shape",shape="UsernameType,SecretHashType,TokenModelType,\
//! PasswordType,SessionType,AttributeValueType,AttributeNameType,GroupNameType,\
//! UserPoolIdType,ClientIdType")`), the constraint class (an expression, a length maximum, a
//! length minimum), the operation carrying the member, where the member sits (a top-level
//! member and a member inside a list element), and the length of the value a clause declines
//! to quote. A member the request left out, and one submitted EMPTY, are the boundary: there
//! is no value to withhold at either, and each keeps the half it is stated with.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service, reached
//! through the test crate root rather than copied.

use serde_json::{json, Value};

use super::log_delivery_configuration::{call, error_code, error_message, router};

/// A `ClientId` every row that is not about that member carries: within `@length` 1..128
/// and inside the `^[\w+]+$` the model declares for it.
const WELL_FORMED_CLIENT_ID: &str = "1h57kf5cpq17m0eml12EXAMPLE";

/// A `Username` every row that is not about that member carries.
const WELL_FORMED_USERNAME: &str = "jane.doe";

/// A `UserPoolId` inside `UserPoolIdType`'s `@length` 1..55 and its `^[\w-]+_[0-9a-zA-Z]+$`.
const WELL_FORMED_POOL_ID: &str = "us-east-1_examplepool";

/// An `EventId` inside `EventIdType`'s `@length` 1..50 and its `^[\w+-]+$`.
const WELL_FORMED_EVENT_ID: &str = "11112222-3333-4444-5555-666677778888";

/// A `ConfirmationCode` inside `ConfirmationCodeType`'s rules.
const WELL_FORMED_CODE: &str = "123456";

/// A `Password` inside `PasswordType`'s `^[\S]+$`.
const WELL_FORMED_PASSWORD: &str = "Passw0rd!2024";

/// The error this service answers a request its modelled constraints refuse.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The envelope the framework states one broken constraint in.
fn one_validation_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The envelope the framework states SEVERAL broken constraints in: the count it announces
/// and the clauses joined the way it joins them, in the order this endpoint states them.
fn validation_errors(clauses: &[String]) -> String {
    format!(
        "{} validation errors detected: {}",
        clauses.len(),
        clauses.join("; ")
    )
}

/// The clause a refused member whose value is quoted earns: the value the request carried,
/// the member, the requirement.
fn clause(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The clause a refused member whose value this service WITHHOLDS earns: the member and the
/// requirement, and no value at all.
fn withheld_clause(path: &str, requirement: &str) -> String {
    format!("Value at '{path}' failed to satisfy constraint: {requirement}")
}

/// The clause an ABSENT member earns: there was no value to quote.
fn absent_clause(path: &str, requirement: &str) -> String {
    format!("Value null at '{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement half of a `@pattern` clause: the expression as this service quotes one,
/// which is the modelled text without the whole-value anchors.
fn must_match(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The requirement half of a length MAXIMUM clause.
fn at_most(bound: usize) -> String {
    format!("Member must have length less than or equal to {bound}")
}

/// The requirement half of a length MINIMUM clause.
fn at_least(bound: usize) -> String {
    format!("Member must have length greater than or equal to {bound}")
}

/// The expression `UsernameType` declares, as a clause quotes it.
const USERNAME_EXPRESSION: &str = r"[\p{L}\p{M}\p{S}\p{N}\p{P}]+";

/// The expression `TokenModelType` declares, as a clause quotes it.
const TOKEN_EXPRESSION: &str = "[A-Za-z0-9-_=.]+";

/// The expression `SecretHashType` declares, as a clause quotes it.
const SECRET_HASH_EXPRESSION: &str = r"[\w+=/]+";

/// The expression this API publishes for a member carrying a user's password, which is not
/// the `^[\S]+$` the model declares for `PasswordType`: the recorded refusal of a password
/// outside it quotes this source, anchors and all.
const PASSWORD_EXPRESSION: &str = r"^[\S]+.*[\S]+$";

/// One row: the request a member's own constraint refuses, the message the refusal states,
/// and the submitted text no response may carry.
struct Row {
    case: &'static str,
    operation: &'static str,
    body: Value,
    expected_message: String,
    /// The value the request carried at the refused member when the clause must NOT quote
    /// it, so the row also asserts the whole response body carries it nowhere.
    withheld_value: Option<String>,
}

#[tokio::test]
async fn a_clause_withholds_the_value_of_a_member_the_model_marks_sensitive() {
    let router = router();

    let over_long_username = "u".repeat(129);
    let over_long_secret_hash = "a".repeat(129);
    // A bearer token in the three-part form a signed JWT travels in, carrying the `+` and
    // `/` of standard base64, which `TokenModelType`'s expression admits nowhere.
    let malformed_access_token = "eyJhbGciOiJSUzI1NiIs+header/.eyJzdWIiOiJqYW5l+/.c2lnbmF0dXJl+/";
    // A feedback token of the same shape: standard base64 rather than the URL-safe alphabet.
    let malformed_feedback_token = "ZmVlZGJhY2s+dG9rZW4vdmFsdWU=";

    let rows = vec![
        Row {
            case: "a username past its length maximum, on an administrative read",
            operation: "AdminGetUser",
            body: json!({ "UserPoolId": WELL_FORMED_POOL_ID, "Username": over_long_username }),
            expected_message: one_validation_error(&withheld_clause("username", &at_most(128))),
            withheld_value: Some(over_long_username.clone()),
        },
        Row {
            case: "a username carrying a space, outside its expression, on a group attachment",
            operation: "AdminAddUserToGroup",
            body: json!({
                "UserPoolId": WELL_FORMED_POOL_ID,
                "Username": "jane doe",
                "GroupName": "readers",
            }),
            expected_message: one_validation_error(&withheld_clause(
                "username",
                &must_match(USERNAME_EXPRESSION),
            )),
            withheld_value: Some("jane doe".to_string()),
        },
        Row {
            case: "a username past its length maximum, on a read of the user's auth factors",
            operation: "AdminGetUserAuthFactors",
            body: json!({ "UserPoolId": WELL_FORMED_POOL_ID, "Username": over_long_username }),
            expected_message: one_validation_error(&withheld_clause("username", &at_most(128))),
            withheld_value: Some(over_long_username.clone()),
        },
        Row {
            case: "a username carrying a space, on a listing of the user's auth events",
            operation: "AdminListUserAuthEvents",
            body: json!({ "UserPoolId": WELL_FORMED_POOL_ID, "Username": "jane doe" }),
            expected_message: one_validation_error(&withheld_clause(
                "username",
                &must_match(USERNAME_EXPRESSION),
            )),
            withheld_value: Some("jane doe".to_string()),
        },
        Row {
            case: "an auth-event feedback token in standard base64, outside its expression",
            operation: "UpdateAuthEventFeedback",
            body: json!({
                "UserPoolId": WELL_FORMED_POOL_ID,
                "Username": WELL_FORMED_USERNAME,
                "EventId": WELL_FORMED_EVENT_ID,
                "FeedbackToken": malformed_feedback_token,
                "FeedbackValue": "Valid",
            }),
            expected_message: one_validation_error(&withheld_clause(
                "feedbackToken",
                &must_match(TOKEN_EXPRESSION),
            )),
            withheld_value: Some(malformed_feedback_token.to_string()),
        },
        Row {
            case: "a secret hash carrying a space, outside its expression",
            operation: "ConfirmForgotPassword",
            body: json!({
                "ClientId": WELL_FORMED_CLIENT_ID,
                "Username": WELL_FORMED_USERNAME,
                "ConfirmationCode": WELL_FORMED_CODE,
                "Password": WELL_FORMED_PASSWORD,
                "SecretHash": "not a secret hash",
            }),
            expected_message: one_validation_error(&withheld_clause(
                "secretHash",
                &must_match(SECRET_HASH_EXPRESSION),
            )),
            withheld_value: Some("not a secret hash".to_string()),
        },
        Row {
            case: "a secret hash past its length maximum",
            operation: "ConfirmForgotPassword",
            body: json!({
                "ClientId": WELL_FORMED_CLIENT_ID,
                "Username": WELL_FORMED_USERNAME,
                "ConfirmationCode": WELL_FORMED_CODE,
                "Password": WELL_FORMED_PASSWORD,
                "SecretHash": over_long_secret_hash.clone(),
            }),
            expected_message: one_validation_error(&withheld_clause("secretHash", &at_most(128))),
            withheld_value: Some(over_long_secret_hash.clone()),
        },
        Row {
            case: "a bearer access token outside its expression, on a read of the user",
            operation: "GetUser",
            body: json!({ "AccessToken": malformed_access_token }),
            expected_message: one_validation_error(&withheld_clause(
                "accessToken",
                &must_match(TOKEN_EXPRESSION),
            )),
            withheld_value: Some(malformed_access_token.to_string()),
        },
        Row {
            case: "a bearer access token outside its expression, on a read of the auth factors",
            operation: "GetUserAuthFactors",
            body: json!({ "AccessToken": malformed_access_token }),
            expected_message: one_validation_error(&withheld_clause(
                "accessToken",
                &must_match(TOKEN_EXPRESSION),
            )),
            withheld_value: Some(malformed_access_token.to_string()),
        },
        Row {
            case: "a password carrying a space, outside its expression",
            operation: "SignUp",
            body: json!({
                "ClientId": WELL_FORMED_CLIENT_ID,
                "Username": WELL_FORMED_USERNAME,
                "Password": "two words",
            }),
            expected_message: one_validation_error(&withheld_clause(
                "password",
                &must_match(PASSWORD_EXPRESSION),
            )),
            withheld_value: Some("two words".to_string()),
        },
        Row {
            case: "an auth session under its length minimum",
            operation: "RespondToAuthChallenge",
            body: json!({
                "ClientId": WELL_FORMED_CLIENT_ID,
                "ChallengeName": "SMS_MFA",
                "Session": "abcde",
            }),
            expected_message: one_validation_error(&withheld_clause("session", &at_least(20))),
            withheld_value: Some("abcde".to_string()),
        },
        Row {
            case: "a user attribute's VALUE past its length maximum, inside a list element",
            operation: "SignUp",
            body: json!({
                "ClientId": WELL_FORMED_CLIENT_ID,
                "Username": WELL_FORMED_USERNAME,
                "UserAttributes": [{ "Name": "email", "Value": "v".repeat(2049) }],
            }),
            // The ceiling on an attribute VALUE is a check against the pool's schema rather
            // than a clause about a member position, so this service states it per ATTRIBUTE
            // — the attribute the request named and the maximum its value may have, and the
            // rejected value nowhere (`attribute_write_value_rules.rs` holds that rule's own
            // rows). The row stays here because the member is a marked one: whichever
            // sentence refuses it, the submitted value must appear nowhere in the response,
            // which is what `withheld_value` below asserts.
            expected_message: "The value of the attribute email must have a length less than \
                               or equal to 2048 characters"
                .to_string(),
            withheld_value: Some("v".repeat(2049)),
        },
        Row {
            case: "an app client id carrying spaces, the one marked member a clause quotes",
            operation: "ConfirmForgotPassword",
            body: json!({
                "ClientId": "not a client id",
                "Username": WELL_FORMED_USERNAME,
                "ConfirmationCode": WELL_FORMED_CODE,
                "Password": WELL_FORMED_PASSWORD,
            }),
            expected_message: one_validation_error(&clause(
                "not a client id",
                "clientId",
                &must_match(r"[\w+]+"),
            )),
            withheld_value: None,
        },
        Row {
            case: "a group name carrying a space, which the model marks nowhere",
            operation: "AdminAddUserToGroup",
            body: json!({
                "UserPoolId": WELL_FORMED_POOL_ID,
                "Username": WELL_FORMED_USERNAME,
                "GroupName": "the readers",
            }),
            expected_message: one_validation_error(&clause(
                "the readers",
                "groupName",
                &must_match(USERNAME_EXPRESSION),
            )),
            withheld_value: None,
        },
        Row {
            case: "a user attribute's NAME past its length maximum, which the model does not mark",
            operation: "SignUp",
            body: json!({
                "ClientId": WELL_FORMED_CLIENT_ID,
                "Username": WELL_FORMED_USERNAME,
                "UserAttributes": [{ "Name": "n".repeat(33), "Value": "jane@example" }],
            }),
            expected_message: one_validation_error(&clause(
                &"n".repeat(33),
                "userAttributes.1.member.name",
                &at_most(32),
            )),
            withheld_value: None,
        },
        Row {
            case: "an absent required member, which has no value to withhold",
            operation: "AdminGetUser",
            body: json!({ "UserPoolId": WELL_FORMED_POOL_ID }),
            expected_message: one_validation_error(&absent_clause(
                "username",
                "Member must not be null",
            )),
            withheld_value: None,
        },
        Row {
            case: "a marked member submitted EMPTY, which has no value to withhold either",
            operation: "AdminGetUser",
            body: json!({ "UserPoolId": WELL_FORMED_POOL_ID, "Username": "" }),
            // The empty string breaks both of the member's constraints, so the refusal
            // states a clause for each — the floor the value with no text falls short of
            // ahead of the expression it does not match (`empty_value_constraint_clause.rs`).
            expected_message: validation_errors(&[
                withheld_clause("username", &at_least(1)),
                withheld_clause("username", &must_match(USERNAME_EXPRESSION)),
            ]),
            withheld_value: None,
        },
    ];

    for row in rows {
        let (status, payload) = call(&router, row.operation, &row.body).await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, INVALID_PARAMETER),
            "case {:?}: expected a 400 {INVALID_PARAMETER}, got {status} with {payload}",
            row.case
        );
        let message = error_message(&payload);
        assert_eq!(
            message, row.expected_message,
            "case {:?}: expected {:?}, got {message:?}",
            row.case, row.expected_message
        );
        if let Some(withheld) = row.withheld_value.as_deref() {
            let rendered = payload.to_string();
            assert!(
                !rendered.contains(withheld),
                "case {:?}: the whole response must carry the submitted value nowhere, got \
                 {rendered:?}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn a_password_members_clause_quotes_the_expression_this_api_publishes() {
    let router = router();

    // The expression a clause advertises follows the SHAPE the refused member targets, so
    // every member of this model that carries a password states the one expression this API
    // publishes for a password — not the `^[\S]+$` the model declares for `PasswordType`.
    // The rows span those members and the operations that carry them, from
    // `smithy_query(query="operation",operation="SignUp,ConfirmForgotPassword,\
    // AdminSetUserPassword,AdminCreateUser,ChangePassword")`.
    //
    // A token a row carries is well formed rather than real: a request is refused for its
    // own broken rule before any handler reads it.
    let access_token = "eyJhbGciOiJSUzI1NiIs.eyJzdWIiOiJqYW5lIn0.c2lnbmF0dXJl";
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a password carrying a space on a self-service sign-up",
            "SignUp",
            json!({
                "ClientId": WELL_FORMED_CLIENT_ID,
                "Username": WELL_FORMED_USERNAME,
                "Password": "two words",
            }),
            "password",
        ),
        (
            "a password carrying a space on a confirmed reset",
            "ConfirmForgotPassword",
            json!({
                "ClientId": WELL_FORMED_CLIENT_ID,
                "Username": WELL_FORMED_USERNAME,
                "ConfirmationCode": WELL_FORMED_CODE,
                "Password": "two words",
            }),
            "password",
        ),
        (
            "a password carrying a space on an administrative set",
            "AdminSetUserPassword",
            json!({
                "UserPoolId": WELL_FORMED_POOL_ID,
                "Username": WELL_FORMED_USERNAME,
                "Password": "two words",
            }),
            "password",
        ),
        (
            "a temporary password carrying a space on an administrative create",
            "AdminCreateUser",
            json!({
                "UserPoolId": WELL_FORMED_POOL_ID,
                "Username": WELL_FORMED_USERNAME,
                "TemporaryPassword": "two words",
            }),
            "temporaryPassword",
        ),
        (
            "a proposed password carrying a space on a change",
            "ChangePassword",
            json!({
                "AccessToken": access_token,
                "ProposedPassword": "two words",
            }),
            "proposedPassword",
        ),
        (
            "a previous password carrying a space on a change",
            "ChangePassword",
            json!({
                "AccessToken": access_token,
                "ProposedPassword": WELL_FORMED_PASSWORD,
                "PreviousPassword": "two words",
            }),
            "previousPassword",
        ),
    ];

    for (case, operation, body, path) in rows {
        let (status, payload) = call(&router, operation, &body).await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, INVALID_PARAMETER),
            "case {case:?}: expected a 400 {INVALID_PARAMETER}, got {status} with {payload}"
        );
        let expected =
            one_validation_error(&withheld_clause(path, &must_match(PASSWORD_EXPRESSION)));
        let message = error_message(&payload);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_withheld_clause_states_the_bound_however_long_the_submitted_value_was() {
    let router = router();

    // The length of the submitted value decides nothing: a clause about a marked member
    // states the member and the requirement whether the value was one character past the
    // bound or far past every ceiling a clause could quote at, and the response carries no
    // prefix of it either — which is also what keeps a request from amplifying itself into
    // an arbitrarily long refusal.
    for (case, length) in [
        ("one character past the bound", 129_usize),
        ("far past any quoting ceiling", 300_000),
    ] {
        let submitted = "u".repeat(length);
        let (status, payload) = call(
            &router,
            "AdminGetUser",
            &json!({ "UserPoolId": WELL_FORMED_POOL_ID, "Username": submitted.clone() }),
        )
        .await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, INVALID_PARAMETER),
            "case {case:?}: expected a 400 {INVALID_PARAMETER}, got {status} with {payload}"
        );
        let expected = one_validation_error(&withheld_clause("username", &at_most(128)));
        let message = error_message(&payload);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains("uuuuuuuu"),
            "case {case:?}: no prefix of the submitted value is quoted, got {message:?}"
        );
    }
}
