// SPDX-License-Identifier: CC0-1.0

//! The `ValidationData` a registration carries, over the wire, driven exactly as an SDK
//! drives it (`POST /` with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: **a `ValidationData` pair is "temporary user attributes that
//! contribute to the outcomes of your pre sign-up Lambda trigger"
//! (`smithy_query(query="doc",shape="AdminCreateUserRequest",member="ValidationData")`) — it
//! is handed to that trigger and never stored as an attribute of the account, so its value is
//! not held to the maximum a STORED attribute value has, and a registration carrying a longer
//! one is served and creates the account.** The same value submitted as a `UserAttributes`
//! pair, which the account does keep, is held to that maximum
//! (`AttributeValueType`, `@length` 0..2048) and refused.
//!
//! The rows span what the rule generalises over: the length of the value (the declared
//! maximum, one past it, and far past it), how many pairs the list carries, and the operation
//! that submits it — the administrative create and the self-service registration, the two
//! operations the model gives a `ValidationData` member
//! (`smithy_query(query="operation",operation="AdminCreateUser,SignUp")`).
//!
//! Each served registration is read back through `AdminGetUser`, so each row asserts the
//! account a LATER caller sees: its `Username`, the generated `sub` among its
//! `UserAttributes`, its `UserStatus`, that it is enabled and that it carries no attribute
//! named by the validation pairs.
//!
//! The pools, app clients and users are real: they come from `CreateUserPool`,
//! `CreateUserPoolClient`, `AdminCreateUser` and `SignUp`. Each assertion names its case and
//! reports the value it saw.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{call, error_code, ok, pool, router};

/// The maximum a STORED attribute value may have
/// (`smithy_query(query="shape",shape="AttributeValueType")`), which a validation value is
/// NOT held to.
const ATTRIBUTE_VALUE_MAXIMUM: usize = 2048;

/// The error code a refused parameter of this service carries.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The status an administratively created account is in until its temporary password is
/// changed (`UserStatusType`).
const FORCE_CHANGE_PASSWORD: &str = "FORCE_CHANGE_PASSWORD";

/// A password satisfying a default pool's password policy, which the self-service
/// registration needs.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// The name of the one validation pair every row carries, and of the second pair the
/// multi-pair rows carry.
const FIRST_PAIR: &str = "pre-sign-up-context";
const SECOND_PAIR: &str = "pre-sign-up-origin";

/// One row: how long each validation value is and how many pairs the list carries.
struct Row {
    case: &'static str,
    /// The length of each validation value.
    length: usize,
    /// How many pairs the submitted list carries.
    pairs: usize,
}

/// The rows: the declared maximum, one past it and far past it, over one pair and two.
const ROWS: &[Row] = &[
    Row {
        case: "a validation value at the maximum a stored attribute value may have",
        length: ATTRIBUTE_VALUE_MAXIMUM,
        pairs: 1,
    },
    Row {
        case: "one character past that maximum",
        length: ATTRIBUTE_VALUE_MAXIMUM + 1,
        pairs: 1,
    },
    Row {
        case: "far past that maximum",
        length: ATTRIBUTE_VALUE_MAXIMUM * 4,
        pairs: 1,
    },
    Row {
        case: "two pairs, each past that maximum",
        length: ATTRIBUTE_VALUE_MAXIMUM + 500,
        pairs: 2,
    },
];

/// The `ValidationData` list a row submits: `pairs` pairs, each value `length` characters.
fn validation_data(row: &Row) -> Value {
    let value: String = "v".repeat(row.length);
    let names = [FIRST_PAIR, SECOND_PAIR];
    Value::Array(
        names
            .iter()
            .take(row.pairs)
            .map(|name| json!({ "Name": name, "Value": value }))
            .collect(),
    )
}

/// The user `AdminGetUser` reports, asserted as the account the registration created.
async fn assert_created(
    router: &MultiServiceRouter,
    case: &str,
    user_pool_id: &str,
    username: &str,
    expected_status: &str,
) {
    let read = ok(
        router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    assert_eq!(
        read["Username"].as_str(),
        Some(username),
        "case {case:?}: expected the read to name the created user, got {read}"
    );
    assert_eq!(
        read["Enabled"].as_bool(),
        Some(true),
        "case {case:?}: a created account is enabled, got {read}"
    );
    assert_eq!(
        read["UserStatus"].as_str(),
        Some(expected_status),
        "case {case:?}: expected the status {expected_status:?}, got {read}"
    );
    assert!(
        read["UserCreateDate"].as_f64().is_some() && read["UserLastModifiedDate"].as_f64().is_some(),
        "case {case:?}: a created account carries both server timestamps, got {read}"
    );
    let attributes: Vec<(&str, &str)> = read["UserAttributes"]
        .as_array()
        .map(|pairs| {
            pairs
                .iter()
                .filter_map(|pair| {
                    Some((pair["Name"].as_str()?, pair["Value"].as_str().unwrap_or("")))
                })
                .collect()
        })
        .unwrap_or_default();
    assert!(
        attributes
            .iter()
            .any(|(name, value)| *name == "sub" && !value.is_empty()),
        "case {case:?}: a created account carries the generated sub, got {read}"
    );
    // The validation pairs are the trigger's, not the account's: nothing the request
    // submitted under `ValidationData` is an attribute of the user it created.
    for name in [FIRST_PAIR, SECOND_PAIR] {
        assert!(
            !attributes.iter().any(|(stored, _)| *stored == name),
            "case {case:?}: a validation pair is no stored attribute, got {read}"
        );
    }
}

#[tokio::test]
async fn an_administrative_create_serves_a_validation_value_past_the_attribute_maximum() {
    let router = router();
    let user_pool_id = pool(&router, "a pool whose creates carry validation data", None).await;

    for (at, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let username = format!("validated-user-{at}");
        let (status, payload) = call(
            &router,
            "AdminCreateUser",
            &json!({
                "UserPoolId": user_pool_id,
                "Username": username,
                "MessageAction": "SUPPRESS",
                "ValidationData": validation_data(row),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create to be served, got {status} with {payload}"
        );
        assert!(
            payload["User"]["Username"].as_str() == Some(username.as_str()),
            "case {case:?}: the create answers the user it created, got {payload}"
        );
        assert_created(
            &router,
            case,
            &user_pool_id,
            &username,
            FORCE_CHANGE_PASSWORD,
        )
        .await;
    }
}

#[tokio::test]
async fn a_self_service_registration_serves_a_validation_value_past_the_attribute_maximum() {
    let router = router();
    let user_pool_id = pool(&router, "a pool whose sign-ups carry validation data", None).await;
    let client = ok(
        &router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "registering-client",
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("a minted client id, got {client}"))
        .to_string();

    for (at, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let username = format!("registered-user-{at}");
        let (status, payload) = call(
            &router,
            "SignUp",
            &json!({
                "ClientId": client_id,
                "Username": username,
                "Password": GOOD_PASSWORD,
                "ValidationData": validation_data(row),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the registration to be served, got {status} with {payload}"
        );
        assert!(
            payload["UserSub"]
                .as_str()
                .is_some_and(|sub| !sub.is_empty()),
            "case {case:?}: the registration answers the account's sub, got {payload}"
        );
        // A self-service registration leaves the account UNCONFIRMED, which is the status
        // the administrative read reports for it.
        assert_created(&router, case, &user_pool_id, &username, "UNCONFIRMED").await;
    }
}

#[tokio::test]
async fn the_same_value_as_a_stored_attribute_is_still_held_to_the_attribute_maximum() {
    let router = router();
    let user_pool_id = pool(&router, "a pool whose creates carry attributes", None).await;

    // The control for the other half of the rule: the value the rows above are served with,
    // submitted as a pair the ACCOUNT would keep, is refused for the maximum its shape
    // declares — and the account is not created.
    for (case, length, served) in [
        ("an attribute value at the declared maximum", ATTRIBUTE_VALUE_MAXIMUM, true),
        ("one character past the declared maximum", ATTRIBUTE_VALUE_MAXIMUM + 1, false),
        ("far past the declared maximum", ATTRIBUTE_VALUE_MAXIMUM * 4, false),
    ] {
        let username = format!("attributed-user-{length}");
        let (status, payload) = call(
            &router,
            "AdminCreateUser",
            &json!({
                "UserPoolId": user_pool_id,
                "Username": username,
                "MessageAction": "SUPPRESS",
                "UserAttributes": [{ "Name": "name", "Value": "n".repeat(length) }],
            }),
        )
        .await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be served, got {status} with {payload}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&payload)),
            (400, INVALID_PARAMETER),
            "case {case:?}: expected a 400 {INVALID_PARAMETER}, got {status} with {payload}"
        );
        let (status, payload) = call(
            &router,
            "AdminGetUser",
            &json!({ "UserPoolId": user_pool_id, "Username": username }),
        )
        .await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, "UserNotFoundException"),
            "case {case:?}: a refused create stores no account, got {status} with {payload}"
        );
    }
}
