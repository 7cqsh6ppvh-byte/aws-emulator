// SPDX-License-Identifier: CC0-1.0

//! What `VerifyUserAttribute` needs and what it does to the alias it confirms,
//! driven through the router exactly as a signed-in user's own client drives it.
//!
//! Two rules, each asserted over the class it generalises over rather than over
//! the one value a recording carried:
//!
//! * "When successful, the user's attribute becomes verified and the attribute
//!   `email_verified` or `phone_number_verified` becomes `true`" (this
//!   operation's own doc), and such a flag records whether the value of its OWN
//!   attribute was confirmed — so there has to be a value for it to vouch for. A
//!   verification of an attribute the user holds no value for is refused FOR THE
//!   ATTRIBUTE rather than reported as something about the code, whichever
//!   attribute a verified flag belongs to and whatever code is presented, while
//!   a value the user does hold is judged on the code it was presented with.
//! * An alias value names ONE user of the pool, and an `email` is its holder's
//!   alias while that holder's verified flag vouches for it. So confirming the
//!   value a user ALREADY HOLDS takes the alias: the other holder is demoted out
//!   of verified status and the value resolves the user that confirmed it. A
//!   verification that WRITES a value the pool was holding pending — an update
//!   the pool verifies before storing — cannot take a value another user already
//!   holds as its active alias, and is refused with the one sentence every
//!   refused alias write carries.
//!
//! The code a pool sends travels out of band, so no response carries it: the
//! rows read the outstanding code out of the emulator's own state, exactly as
//! this crate's other code-answering suites do.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;
use cognito_idp::state;

/// A request's SigV4 credential scope is what routes an administrative call to
/// this service. The signature is never checked here: the suite turns request
/// authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// This service's regional endpoint host, which a signed call is addressed to.
const ENDPOINT_HOST: &str = "cognito-idp.us-east-1.amazonaws.com";

/// The emulator's own address, which is how a signed-in user's own client calls
/// the self-service operations the model marks `@optionalAuth`.
const EMULATOR_HOST: &str = "127.0.0.1:9297";

/// A password satisfying a default pool's password policy.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// The sentence a verification of an attribute the user holds no value for
/// carries: AWS's fixed text around the attribute the request named.
fn not_set(attribute: &str) -> String {
    format!("Unable to verify attribute: {attribute} no value set to verify")
}

/// The sentence every write refused because the value already names another
/// account of the pool carries.
const ALIAS_EXISTS: &str = "User account already exists for the alias.";

/// One emulator with just this service mounted, beside the engine its state is
/// read out of.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.set_request_authentication(false);
    (router, engine)
}

/// Dispatch `operation` with `body`, signed or addressed to the emulator's own
/// address, and answer its status and JSON body.
async fn dispatch(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
    signed: bool,
) -> (u16, Value) {
    let host = if signed { ENDPOINT_HOST } else { EMULATOR_HOST };
    let mut request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        );
    if signed {
        request = request.header("authorization", AUTHORIZATION);
    }
    let response = router
        .dispatch(
            request
                .body(Bytes::from(body.to_string()))
                .expect("the request is well formed"),
        )
        .await;
    let status = response.status().as_u16();
    let payload = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, payload)
}

/// Call the signed `operation`, requiring success, and answer its response body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = dispatch(router, operation, body, true).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// The `__type` of an error body, which is the wire error code.
fn error_code(payload: &Value) -> &str {
    payload
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
}

/// The `message` of an error body.
fn error_message(payload: &Value) -> &str {
    payload
        .get("message")
        .or_else(|| payload.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
}

/// A pool named `name` carrying `configuration`, and one app client of it that
/// signs users in by password.
async fn pool_with_client(
    router: &MultiServiceRouter,
    name: &str,
    configuration: Value,
) -> (String, String) {
    let mut body = configuration
        .as_object()
        .cloned()
        .unwrap_or_else(|| panic!("a pool configuration is a JSON object: {configuration}"));
    body.insert("PoolName".to_string(), json!(name));
    let created = ok(router, "CreateUserPool", &Value::Object(body)).await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string();
    let client = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": format!("{name}-app"),
            "ExplicitAuthFlows": [
                "ALLOW_ADMIN_USER_PASSWORD_AUTH",
                "ALLOW_USER_PASSWORD_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
            ],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .expect("a minted client id")
        .to_string();
    (user_pool_id, client_id)
}

/// Create `username` holding `attributes`, with a permanent password so it is
/// `CONFIRMED` and can sign itself in.
async fn user(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    username: &str,
    attributes: &[(&str, &str)],
) {
    let listed: Vec<Value> = attributes
        .iter()
        .map(|(name, value)| json!({ "Name": name, "Value": value }))
        .collect();
    ok(
        router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "UserAttributes": listed,
        }),
    )
    .await;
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
}

/// Sign `username` in and answer its access token.
async fn access_token(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    client_id: &str,
    username: &str,
) -> String {
    ok(
        router,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await["AuthenticationResult"]["AccessToken"]
        .as_str()
        .expect("a sign-in issues an access token")
        .to_string()
}

/// The value `username` holds for `name`, read back through `AdminGetUser`.
async fn stored(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    username: &str,
    name: &str,
) -> Option<String> {
    let read = ok(
        router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    read["UserAttributes"]
        .as_array()?
        .iter()
        .find(|attribute| attribute["Name"] == json!(name))
        .and_then(|attribute| attribute["Value"].as_str())
        .map(ToString::to_string)
}

/// The code outstanding for `attribute`'s verification, read out of the
/// emulator's own state: the real service delivers it out of band, so no
/// response carries it.
fn outstanding_code(
    engine: &Arc<engine::InMemoryEngine>,
    user_pool_id: &str,
    username: &str,
    attribute: &str,
) -> String {
    let purpose = state::CodePurpose::AttributeVerification(attribute.to_string());
    let service_state = state::service_state(&**engine).expect("this service's state");
    let guard = service_state.lock();
    guard
        .pool(user_pool_id)
        .and_then(|pool| pool.user(username))
        .and_then(|user| user.outstanding_code(&purpose))
        .map(|code| code.code.clone())
        .unwrap_or_else(|| panic!("a sent message leaves a code outstanding for {attribute}"))
}

/// One row of the unset-attribute table: the attribute a verification names and
/// what the refusal reports.
struct UnsetRow {
    case: &'static str,
    attribute: &'static str,
    code: &'static str,
    expected_code: &'static str,
}

/// The rows span both attributes a verified flag belongs to — neither of which
/// the user holds a value for — and the codes a caller can present for them,
/// beside the control row: an attribute the user DOES hold, which is judged on
/// the code instead.
const UNSET_ROWS: &[UnsetRow] = &[
    UnsetRow {
        case: "a phone number the user does not hold",
        attribute: "phone_number",
        code: "123456",
        expected_code: "InvalidParameterException",
    },
    UnsetRow {
        case: "the same phone number with another code",
        attribute: "phone_number",
        code: "000000",
        expected_code: "InvalidParameterException",
    },
    UnsetRow {
        case: "an email address the user does not hold",
        attribute: "email",
        code: "123456",
        expected_code: "InvalidParameterException",
    },
];

#[tokio::test]
async fn verifying_an_attribute_the_user_holds_no_value_for_is_refused_for_the_attribute() {
    let (router, engine) = emulator();
    let (user_pool_id, client_id) = pool_with_client(&router, "unset-attribute", json!({})).await;
    // The user holds a phone number for neither row and an email for none of
    // them: a profile with no addressing value at all.
    user(&router, &user_pool_id, "ada", &[("name", "Ada")]).await;
    let token = access_token(&router, &user_pool_id, &client_id, "ada").await;

    for row in UNSET_ROWS {
        let case = row.case;
        let (status, payload) = dispatch(
            &router,
            "VerifyUserAttribute",
            &json!({
                "AccessToken": token.clone(),
                "AttributeName": row.attribute,
                "Code": row.code,
            }),
            false,
        )
        .await;
        let expected_message = not_set(row.attribute);
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (400, row.expected_code, expected_message.as_str()),
            "case {case:?}: expected the refusal for the unset attribute, got {status} with \
             {payload}"
        );
        // Nothing was written: no flag vouches for a value the user does not
        // hold.
        let flag = format!("{}_verified", row.attribute);
        let written = stored(&router, &user_pool_id, "ada", &flag).await;
        assert_eq!(
            written, None,
            "case {case:?}: the refusal must write no {flag}, got {written:?}"
        );
    }

    // The control: a value the user DOES hold is judged on the code it was
    // presented with, so the refusal above is about the missing value.
    ok(
        &router,
        "AdminUpdateUserAttributes",
        &json!({
            "UserPoolId": user_pool_id.clone(),
            "Username": "ada",
            "UserAttributes": [{ "Name": "phone_number", "Value": "+15550100" }],
        }),
    )
    .await;
    let sent = dispatch(
        &router,
        "GetUserAttributeVerificationCode",
        &json!({ "AccessToken": token.clone(), "AttributeName": "phone_number" }),
        false,
    )
    .await;
    assert_eq!(
        sent.0, 200,
        "asking for the code of a held value must succeed, got {sent:?}"
    );
    let code = outstanding_code(&engine, &user_pool_id, "ada", "phone_number");
    let wrong: String = code
        .chars()
        .map(|digit| if digit == '1' { '2' } else { '1' })
        .collect();
    let (status, payload) = dispatch(
        &router,
        "VerifyUserAttribute",
        &json!({
            "AccessToken": token.clone(),
            "AttributeName": "phone_number",
            "Code": wrong,
        }),
        false,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload)),
        (400, "CodeMismatchException"),
        "a held value is judged on the code, got {status} with {payload}"
    );
    // And the right code confirms it.
    let (status, payload) = dispatch(
        &router,
        "VerifyUserAttribute",
        &json!({
            "AccessToken": token,
            "AttributeName": "phone_number",
            "Code": code,
        }),
        false,
    )
    .await;
    assert_eq!(
        status, 200,
        "the code the pool sent must confirm the value, got {status} with {payload}"
    );
    let flag = stored(&router, &user_pool_id, "ada", "phone_number_verified").await;
    assert_eq!(
        flag.as_deref(),
        Some("true"),
        "an accepted code confirms the value, got {flag:?}"
    );
}

/// A pool that aliases `email`, verifies it itself, and — where
/// `verify_before_update` — holds a new value pending until the user confirms
/// it.
async fn alias_pool(
    router: &MultiServiceRouter,
    name: &str,
    verify_before_update: bool,
) -> (String, String) {
    let mut configuration = json!({
        "AliasAttributes": ["email"],
        "AutoVerifiedAttributes": ["email"],
    });
    if verify_before_update {
        configuration["UserAttributeUpdateSettings"] =
            json!({ "AttributesRequireVerificationBeforeUpdate": ["email"] });
    }
    pool_with_client(router, name, configuration).await
}

#[tokio::test]
async fn confirming_the_value_a_user_already_holds_takes_the_alias_from_its_other_holder() {
    let (router, engine) = emulator();
    // The pool stores a written value straight away, so the verification below
    // confirms the value the user ALREADY holds.
    let (user_pool_id, client_id) = alias_pool(&router, "alias-move", false).await;
    let shared = "shared@example.test";
    // The second account holds the address UNCONFIRMED, which is no alias of
    // anyone, so the pool admits it beside the holder that has confirmed it.
    user(&router, &user_pool_id, "ada", &[("email", shared)]).await;
    user(
        &router,
        &user_pool_id,
        "holder",
        &[("email", shared), ("email_verified", "true")],
    )
    .await;
    let token = access_token(&router, &user_pool_id, &client_id, "ada").await;
    assert_eq!(
        ok(
            &router,
            "AdminGetUser",
            &json!({ "UserPoolId": user_pool_id.clone(), "Username": shared })
        )
        .await["Username"],
        json!("holder"),
        "before the verification the alias resolves the holder that confirmed it"
    );

    // The pool sends the code for the stored value, and answering it confirms
    // that value.
    let (status, sent) = dispatch(
        &router,
        "GetUserAttributeVerificationCode",
        &json!({ "AccessToken": token.clone(), "AttributeName": "email" }),
        false,
    )
    .await;
    assert_eq!(
        status, 200,
        "asking for the code must succeed, got {status} with {sent}"
    );
    let code = outstanding_code(&engine, &user_pool_id, "ada", "email");
    let (status, payload) = dispatch(
        &router,
        "VerifyUserAttribute",
        &json!({
            "AccessToken": token,
            "AttributeName": "email",
            "Code": code,
        }),
        false,
    )
    .await;
    assert_eq!(
        status, 200,
        "confirming the value the user holds must succeed, got {status} with {payload}"
    );

    // The alias MOVED: the user that confirmed it holds it verified, the
    // previous holder is demoted, and the address now resolves the new holder.
    for (username, expected) in [("ada", "true"), ("holder", "false")] {
        let flag = stored(&router, &user_pool_id, username, "email_verified").await;
        assert_eq!(
            flag.as_deref(),
            Some(expected),
            "{username}'s email_verified must read {expected:?}, got {flag:?}"
        );
    }
    let resolved = ok(
        &router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id.clone(), "Username": shared }),
    )
    .await;
    assert_eq!(
        resolved["Username"],
        json!("ada"),
        "the alias must resolve the user that confirmed it, got {resolved}"
    );
    // The previous holder keeps its own stored value — only the flag moved.
    let held = stored(&router, &user_pool_id, "holder", "email").await;
    assert_eq!(
        held.as_deref(),
        Some(shared),
        "the previous holder keeps the value it stored, got {held:?}"
    );
}

#[tokio::test]
async fn an_alias_another_user_has_confirmed_is_not_one_a_pending_update_may_take() {
    let (router, engine) = emulator();
    // This pool holds a new value PENDING until the user verifies it, so the
    // verification below is the WRITE of that value.
    let (user_pool_id, client_id) = alias_pool(&router, "alias-pending", true).await;
    let shared = "shared@example.test";
    user(
        &router,
        &user_pool_id,
        "holder",
        &[("email", shared), ("email_verified", "true")],
    )
    .await;
    user(
        &router,
        &user_pool_id,
        "ada",
        &[("email", "ada@example.test"), ("email_verified", "true")],
    )
    .await;
    let token = access_token(&router, &user_pool_id, &client_id, "ada").await;

    // The update is accepted and held pending: the stored value stands until the
    // code is answered.
    ok(
        &router,
        "AdminUpdateUserAttributes",
        &json!({
            "UserPoolId": user_pool_id.clone(),
            "Username": "ada",
            "UserAttributes": [{ "Name": "email", "Value": shared }],
        }),
    )
    .await;
    let held = stored(&router, &user_pool_id, "ada", "email").await;
    assert_eq!(
        held.as_deref(),
        Some("ada@example.test"),
        "the pending update leaves the stored value alone, got {held:?}"
    );

    // Answering the code would WRITE a value the other user has confirmed, so it
    // is refused.
    let code = outstanding_code(&engine, &user_pool_id, "ada", "email");
    let (status, payload) = dispatch(
        &router,
        "VerifyUserAttribute",
        &json!({
            "AccessToken": token,
            "AttributeName": "email",
            "Code": code,
        }),
        false,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (400, "AliasExistsException", ALIAS_EXISTS),
        "expected the alias refusal, got {status} with {payload}"
    );

    // Nothing moved: the holder keeps the alias, the verifying user keeps its own
    // address, and the value still resolves its holder.
    let holder_flag = stored(&router, &user_pool_id, "holder", "email_verified").await;
    assert_eq!(
        holder_flag.as_deref(),
        Some("true"),
        "the holder must keep the alias it confirmed, got {holder_flag:?}"
    );
    let held = stored(&router, &user_pool_id, "ada", "email").await;
    assert_eq!(
        held.as_deref(),
        Some("ada@example.test"),
        "the refused verification must leave the stored value alone, got {held:?}"
    );
    let resolved = ok(
        &router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": shared }),
    )
    .await;
    assert_eq!(
        resolved["Username"],
        json!("holder"),
        "the alias must still resolve its holder, got {resolved}"
    );
}
