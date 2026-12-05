// SPDX-License-Identifier: CC0-1.0

//! Which attribute VALUES a user pool folds on the way in, and which it stores as written.
//!
//! RULE: a pool whose `UsernameConfiguration.CaseSensitive` is `false` "enables case
//! insensitivity for all username input" (`UsernameConfigurationType.CaseSensitive`, this
//! service's model), so every value of that pool's username namespace is stored folded and
//! read back folded: the username itself, and the `preferred_username` that is a name its
//! holder signs in with under another attribute. Every other attribute keeps the case the
//! write submitted — an `email` and a `phone_number` are addresses a message is delivered to
//! rather than names, so such a pool COMPARES them without case without rewriting them — and
//! a pool that compares usernames case-sensitively folds nothing at all.
//!
//! The rows span what the rule generalises over: the pool's case setting, WHICH attribute
//! carries the mixed-case value (the folded name, the two contact values, a standard profile
//! attribute and a custom one), and WHICH writer stored it — the self-service registration,
//! the administrative create, the administrative update and the self-service update — read
//! back through both readers of a stored profile, `AdminGetUser` and the `GetUser` an access
//! token of the user itself makes.
//!
//! Nothing here asserts a value baked into the service: the pool ids, the client ids and the
//! usernames all come back from the state the setup calls created.

use std::collections::BTreeMap;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// This service's SigV4 signing name, the 4th field of a credential scope.
const SIGNING_NAME: &str = "cognito-idp";

/// The local name of this service's Smithy shape, which is the `X-Amz-Target` prefix.
const TARGET_PREFIX: &str = "AWSCognitoIdentityProviderService";

/// This service's real regional endpoint host.
const ENDPOINT_HOST: &str = "cognito-idp.us-east-1.amazonaws.com";

/// A password satisfying a default pool's password policy.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// The attribute whose value lies in the pool's username namespace, so a case-insensitive
/// pool folds it.
const PREFERRED_USERNAME: &str = "preferred_username";

/// The mixed-case values every row writes: a name, two contact values, a standard profile
/// attribute and a custom one.
const MIXED_PREFERRED_USERNAME: &str = "MiXeD-Nick";
const MIXED_EMAIL: &str = "Mixed.Case@Example.com";
const MIXED_PHONE_NUMBER: &str = "+12065550100";
const MIXED_NICKNAME: &str = "MiXeD-Display";
const MIXED_CUSTOM: &str = "MiXeD-Label";

/// The custom attribute the pools below declare, named as a write names one.
const CUSTOM_ATTRIBUTE: &str = "custom:label";

/// One emulator with just this service mounted, serving unauthenticated requests so a test
/// signs nothing.
fn router() -> MultiServiceRouter {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(engine));
    router.set_request_authentication(false);
    router
}

/// Dispatch `operation` with `body` and return the status and JSON response body.
async fn dispatch(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", ENDPOINT_HOST)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/us-east-1/{SIGNING_NAME}/aws4_request, \
                 SignedHeaders=host;x-amz-date, Signature=0000"
            ),
        );
    let response = router
        .dispatch(
            request
                .body(Bytes::from(body.to_string()))
                .expect("the request is well formed"),
        )
        .await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let payload = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, payload)
}

/// Call `operation`, requiring success, and return its response body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = dispatch(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// A pool whose usernames are compared as `case_sensitive` says, with an app client that
/// admits the sign-in these rows make, and the custom attribute they write.
async fn pool_with_client(
    router: &MultiServiceRouter,
    name: &str,
    case_sensitive: bool,
) -> (String, String) {
    let created = ok(
        router,
        "CreateUserPool",
        &json!({
            "PoolName": name,
            "UsernameConfiguration": { "CaseSensitive": case_sensitive },
            "Schema": [
                { "Name": "label", "AttributeDataType": "String", "Mutable": true },
            ],
        }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string();
    let client = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": format!("{name}-app"),
            "ExplicitAuthFlows": ["ALLOW_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {client}"))
        .to_string();
    (user_pool_id, client_id)
}

/// The mixed-case attributes every row submits, as the wire carries them.
fn mixed_attributes() -> Vec<Value> {
    vec![
        json!({ "Name": PREFERRED_USERNAME, "Value": MIXED_PREFERRED_USERNAME }),
        json!({ "Name": "email", "Value": MIXED_EMAIL }),
        json!({ "Name": "phone_number", "Value": MIXED_PHONE_NUMBER }),
        json!({ "Name": "nickname", "Value": MIXED_NICKNAME }),
        json!({ "Name": CUSTOM_ATTRIBUTE, "Value": MIXED_CUSTOM }),
    ]
}

/// A user's attribute list as a name-to-value map.
fn attribute_map(list: &Value) -> BTreeMap<String, String> {
    let mut stored = BTreeMap::new();
    for attribute in list.as_array().into_iter().flatten() {
        let name = attribute["Name"].as_str().unwrap_or_default().to_string();
        let value = attribute["Value"].as_str().unwrap_or_default().to_string();
        stored.insert(name, value);
    }
    stored
}

/// Which writer stored the mixed-case values a row reads back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writer {
    /// A self-service registration.
    SignUp,
    /// An administrative create.
    AdminCreateUser,
    /// An administrative create with the values written by a later administrative update.
    AdminUpdate,
    /// An administrative create with the values written by the user itself.
    SelfUpdate,
}

/// Store the account `username` with the mixed-case values, through `writer`, and answer the
/// access token of a sign-in of it (which is what `GetUser` reads a profile with).
async fn stored_user(
    router: &MultiServiceRouter,
    writer: Writer,
    user_pool_id: &str,
    client_id: &str,
    username: &str,
) -> String {
    match writer {
        Writer::SignUp => {
            ok(
                router,
                "SignUp",
                &json!({
                    "ClientId": client_id,
                    "Username": username,
                    "Password": GOOD_PASSWORD,
                    "UserAttributes": mixed_attributes(),
                }),
            )
            .await;
        }
        Writer::AdminCreateUser => {
            ok(
                router,
                "AdminCreateUser",
                &json!({
                    "UserPoolId": user_pool_id,
                    "Username": username,
                    "MessageAction": "SUPPRESS",
                    "UserAttributes": mixed_attributes(),
                }),
            )
            .await;
        }
        Writer::AdminUpdate | Writer::SelfUpdate => {
            ok(
                router,
                "AdminCreateUser",
                &json!({
                    "UserPoolId": user_pool_id,
                    "Username": username,
                    "MessageAction": "SUPPRESS",
                }),
            )
            .await;
        }
    }
    // Every row signs the account in, which needs a password it owes no change for.
    ok(
        router,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    if writer == Writer::AdminUpdate {
        ok(
            router,
            "AdminUpdateUserAttributes",
            &json!({
                "UserPoolId": user_pool_id,
                "Username": username,
                "UserAttributes": mixed_attributes(),
            }),
        )
        .await;
    }
    let signed_in = ok(
        router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    let access_token = signed_in["AuthenticationResult"]["AccessToken"]
        .as_str()
        .unwrap_or_else(|| panic!("the sign-in must mint an access token, got {signed_in}"))
        .to_string();
    if writer == Writer::SelfUpdate {
        ok(
            router,
            "UpdateUserAttributes",
            &json!({
                "AccessToken": access_token,
                "UserAttributes": mixed_attributes(),
            }),
        )
        .await;
    }
    access_token
}

/// RULE: a case-insensitive pool stores the values of its username namespace folded and every
/// other attribute as written; a case-sensitive pool stores all of them as written. Asserted
/// over every writer of a profile and both readers of one.
#[tokio::test]
async fn a_case_insensitive_pool_folds_the_values_of_its_username_namespace() {
    let router = router();
    let (insensitive, insensitive_client) =
        pool_with_client(&router, "folding-insensitive", false).await;
    let (sensitive, sensitive_client) = pool_with_client(&router, "folding-sensitive", true).await;

    let writers = [
        (Writer::SignUp, "a self-service registration"),
        (Writer::AdminCreateUser, "an administrative create"),
        (Writer::AdminUpdate, "an administrative attribute update"),
        (Writer::SelfUpdate, "the user's own attribute update"),
    ];
    let pools = [
        (true, "a case-insensitive pool", &insensitive, &insensitive_client),
        (false, "a case-sensitive pool", &sensitive, &sensitive_client),
    ];

    for (index, (writer, wording)) in writers.into_iter().enumerate() {
        for (folds, pool_wording, user_pool_id, client_id) in &pools {
            let case = format!("{pool_wording}, {wording}");
            // A mixed-case submitted name: a case-insensitive pool holds the account under
            // the folded one, which is the name every read reports.
            let submitted = format!("MiXeD-User-{index}");
            let token =
                stored_user(&router, writer, user_pool_id, client_id, &submitted).await;

            // What each attribute must be stored as: the name folded only where the pool
            // folds its username namespace, every other value as the write submitted it.
            let preferred = if *folds {
                MIXED_PREFERRED_USERNAME.to_lowercase()
            } else {
                MIXED_PREFERRED_USERNAME.to_string()
            };
            let expected = [
                (PREFERRED_USERNAME, preferred.as_str()),
                ("email", MIXED_EMAIL),
                ("phone_number", MIXED_PHONE_NUMBER),
                ("nickname", MIXED_NICKNAME),
                (CUSTOM_ATTRIBUTE, MIXED_CUSTOM),
            ];
            let expected_username = if *folds {
                submitted.to_lowercase()
            } else {
                submitted.clone()
            };

            // Both readers of a stored profile: the administrative read, and the one the
            // account's own access token makes.
            let administrative = ok(
                &router,
                "AdminGetUser",
                &json!({ "UserPoolId": user_pool_id, "Username": submitted }),
            )
            .await;
            let own = ok(&router, "GetUser", &json!({ "AccessToken": token })).await;
            for (reader, payload) in [
                ("AdminGetUser", &administrative),
                ("GetUser", &own),
            ] {
                assert_eq!(
                    payload["Username"].as_str(),
                    Some(expected_username.as_str()),
                    "case {case:?}: expected {reader} to report the username as \
                     {expected_username:?}, got {payload}"
                );
                let stored = attribute_map(&payload["UserAttributes"]);
                for (name, want) in expected {
                    assert_eq!(
                        stored.get(name).map(String::as_str),
                        Some(want),
                        "case {case:?}: expected {reader} to report {name} as {want:?}, got \
                         {stored:?}"
                    );
                }
            }
        }
    }
}
