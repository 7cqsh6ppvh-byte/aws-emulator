// SPDX-License-Identifier: CC0-1.0

//! WHAT a refusal of this service names, driven through the router exactly as an
//! SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! Three rules, each asserted over a table that spans the class it generalises
//! over rather than the one value a recording carried:
//!
//! * A schema bound that names no number declares nothing to bound by, and the
//!   refusal names the constraints STRUCTURE it was declared in —
//!   `StringAttributeConstraintsType` holds "the minimum and maximum length
//!   values of an attribute that is of the string type" and
//!   `NumberAttributeConstraintsType` "the minimum and maximum values of an
//!   attribute that is of the number type"
//!   (`smithy_query(query="shape",shape="StringAttributeConstraintsType,NumberAttributeConstraintsType")`)
//!   — beside the attribute it was declared for, by the name the pool's schema
//!   STORES that attribute under: a standard attribute by its own name, a custom
//!   one under `custom:` and a developer-only one under the developer namespace
//!   of that prefix, which is the name `DescribeUserPool` reports. Both writers
//!   of a schema answer it, each naming the attribute as IT stores it, and a
//!   bound that does name a number — up to the 131072 characters the member's own
//!   `@length` admits — is stored instead of refused.
//! * The classic hosted UI logo's ceiling refusal is one fixed sentence: nothing
//!   of the request is quoted into it, it is the same at the pool-level default
//!   and at an app client's own level, and the logo the level already holds stays
//!   published.
//! * A verification of an attribute the signed-in user holds no value for is
//!   refused for that ATTRIBUTE, naming the `AttributeName` the request asked
//!   for, before the presented code is judged at all — while an attribute the
//!   user does hold reaches the code check and answers its own modelled error.
//!
//! Every pool, app client, user and access token is real: they come from
//! `CreateUserPool`, `CreateUserPoolClient`, `AddCustomAttributes`,
//! `AdminCreateUser`, `AdminSetUserPassword` and `InitiateAuth`, and every
//! refusal is read back through `DescribeUserPool`, `GetUICustomization` or
//! `AdminGetUser`.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::attribute_write_value_rules::{
    access_token, attribute_list, call, client, confirmed_user, dispatch, error_code,
    error_message, ok, pool, router, stored_attribute, INVALID_PARAMETER,
};

/// The most characters a schema constraint bound may carry: `MinLength`,
/// `MaxLength`, `MinValue` and `MaxValue` all target `StringType` with
/// `@length(min: 0, max: 131072)`
/// (`smithy_query(query="shape",shape="StringAttributeConstraintsType")`).
const MAX_BOUND_CHARACTERS: usize = 131_072;

/// One row of the schema-bound table: the entry a schema write declares and what
/// its refusal names.
struct BoundRow {
    case: &'static str,
    /// The schema entry both writers are handed.
    declared: Value,
    /// The constraints structure the refusal names.
    expected_shape: &'static str,
    /// The stored name a CREATE's refusal names it by: a create "can add custom
    /// attributes and modify the properties of default attributes"
    /// (`CreateUserPool.Schema`), so a standard attribute keeps its own name.
    created_as: &'static str,
    /// The stored name an ADD's refusal names it by: every attribute it appends
    /// is a custom attribute of the pool.
    added_as: &'static str,
}

/// The rows span what the rule generalises over: which constraints structure
/// carried the bound (both of them), which bound member it was (the minimum and
/// the maximum of each), what the text was that names no number (the empty
/// string, blank text, words, a sign alone and a dotted version), and which
/// namespace the pool stores the attribute in (custom, developer-only, a name
/// that already carries the prefix, and a standard attribute).
fn bound_rows() -> Vec<BoundRow> {
    vec![
        BoundRow {
            case: "an empty MinLength on a custom string attribute",
            declared: json!({
                "Name": "dept",
                "AttributeDataType": "String",
                "Mutable": true,
                "StringAttributeConstraints": { "MinLength": "", "MaxLength": "64" },
            }),
            expected_shape: "StringAttributeConstraintsType",
            created_as: "custom:dept",
            added_as: "custom:dept",
        },
        BoundRow {
            case: "a MaxLength written in words, on an attribute that declares no data type",
            declared: json!({
                "Name": "region",
                "StringAttributeConstraints": { "MaxLength": "sixty-four" },
            }),
            expected_shape: "StringAttributeConstraintsType",
            created_as: "custom:region",
            added_as: "custom:region",
        },
        BoundRow {
            case: "blank text as the MinLength of a developer-only attribute",
            declared: json!({
                "Name": "plan",
                "DeveloperOnlyAttribute": true,
                "AttributeDataType": "String",
                "StringAttributeConstraints": { "MinLength": " " },
            }),
            expected_shape: "StringAttributeConstraintsType",
            created_as: "dev:custom:plan",
            added_as: "dev:custom:plan",
        },
        BoundRow {
            case: "a dotted version as the MinLength of a name that already carries the prefix",
            declared: json!({
                "Name": "custom:tier",
                "AttributeDataType": "String",
                "StringAttributeConstraints": { "MinLength": "1.2.3" },
            }),
            expected_shape: "StringAttributeConstraintsType",
            created_as: "custom:tier",
            added_as: "custom:tier",
        },
        BoundRow {
            case: "an empty MinValue on a number attribute",
            declared: json!({
                "Name": "age",
                "AttributeDataType": "Number",
                "NumberAttributeConstraints": { "MinValue": "", "MaxValue": "120" },
            }),
            expected_shape: "NumberAttributeConstraintsType",
            created_as: "custom:age",
            added_as: "custom:age",
        },
        BoundRow {
            case: "a sign alone as the MaxValue of a number attribute",
            declared: json!({
                "Name": "score",
                "AttributeDataType": "Number",
                "NumberAttributeConstraints": { "MaxValue": "-" },
            }),
            expected_shape: "NumberAttributeConstraintsType",
            created_as: "custom:score",
            added_as: "custom:score",
        },
        BoundRow {
            case: "a MinLength that names no number on a STANDARD attribute",
            declared: json!({
                "Name": "email",
                "AttributeDataType": "String",
                "StringAttributeConstraints": { "MinLength": "none" },
            }),
            expected_shape: "StringAttributeConstraintsType",
            created_as: "email",
            added_as: "custom:email",
        },
    ]
}

/// The schema entries `DescribeUserPool` reports for `user_pool_id`, keyed by the
/// name the pool stores each attribute under.
async fn described_schema(router: &MultiServiceRouter, user_pool_id: &str) -> Vec<(String, Value)> {
    let read = ok(
        router,
        "DescribeUserPool",
        &json!({ "UserPoolId": user_pool_id }),
    )
    .await;
    read["UserPool"]["SchemaAttributes"]
        .as_array()
        .unwrap_or_else(|| panic!("a pool reports its schema: {read}"))
        .iter()
        .map(|entry| {
            (
                entry["Name"].as_str().unwrap_or_default().to_string(),
                entry.clone(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_schema_bound_that_names_no_number_is_refused_by_its_structure_and_the_stored_name() {
    let router = router();
    // The pool the ADD grows, created with a schema that declares nothing of its
    // own.
    let grown = pool(&router, "bound-refusals", json!({})).await;

    for (index, row) in bound_rows().into_iter().enumerate() {
        let case = row.case;
        let (status, payload) = call(
            &router,
            "CreateUserPool",
            &json!({
                "PoolName": format!("bound-refused-{index}"),
                "Schema": [row.declared.clone()],
            }),
        )
        .await;
        let created_expected = format!(
            "Invalid {} for schema attribute {}",
            row.expected_shape, row.created_as
        );
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (400, INVALID_PARAMETER, created_expected.as_str()),
            "case {case:?}: CreateUserPool must name the structure and the stored name, got \
             {status} with {payload}"
        );

        let (status, payload) = call(
            &router,
            "AddCustomAttributes",
            &json!({ "UserPoolId": grown.clone(), "CustomAttributes": [row.declared] }),
        )
        .await;
        let added_expected = format!(
            "Invalid {} for schema attribute {}",
            row.expected_shape, row.added_as
        );
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (400, INVALID_PARAMETER, added_expected.as_str()),
            "case {case:?}: AddCustomAttributes must name it as IT stores it, got {status} \
             with {payload}"
        );
    }

    // Nothing the refused adds named reached the schema.
    let schema = described_schema(&router, &grown).await;
    for row in bound_rows() {
        assert!(
            !schema.iter().any(|(name, _)| *name == row.added_as),
            "case {:?}: a refused add must store nothing, got {:?}",
            row.case,
            schema.iter().map(|(name, _)| name).collect::<Vec<_>>()
        );
    }
}

#[tokio::test]
async fn a_bound_that_names_a_number_is_stored_up_to_the_length_its_member_admits() {
    let router = router();

    // A bound AT the member's published maximum length, naming the number 1: the
    // text is a bound the schema stores, so the refusal above is about text that
    // names no number rather than about long text.
    let padded = format!("{}1", "0".repeat(MAX_BOUND_CHARACTERS - 1));
    let user_pool_id = pool(
        &router,
        "bound-at-the-ceiling",
        json!({
            "Schema": [{
                "Name": "dept",
                "AttributeDataType": "String",
                "StringAttributeConstraints": { "MinLength": padded, "MaxLength": "64" },
            }],
        }),
    )
    .await;
    let schema = described_schema(&router, &user_pool_id).await;
    let stored = schema
        .iter()
        .find(|(name, _)| name == "custom:dept")
        .map(|(_, entry)| entry["StringAttributeConstraints"].clone())
        .unwrap_or(Value::Null);
    assert_eq!(
        stored,
        json!({ "MinLength": "1", "MaxLength": "64" }),
        "a bound at the member's maximum length must be stored as the number it names, got \
         {stored}"
    );

    // One character PAST that maximum is the member's own modelled length, so the
    // framework's constraint refusal answers it instead.
    let over_long = format!("{}1", "0".repeat(MAX_BOUND_CHARACTERS));
    let (status, payload) = call(
        &router,
        "CreateUserPool",
        &json!({
            "PoolName": "bound-past-the-ceiling",
            "Schema": [{
                "Name": "dept",
                "AttributeDataType": "String",
                "StringAttributeConstraints": { "MinLength": over_long, "MaxLength": "64" },
            }],
        }),
    )
    .await;
    let code = error_code(&payload).to_string();
    let message = error_message(&payload);
    let opening: String = message.chars().take(60).collect();
    assert_eq!(
        (status, code.as_str()),
        (400, INVALID_PARAMETER),
        "a bound past the member's maximum length must be refused, got {status} with {opening:?}"
    );
    assert!(
        message.starts_with("1 validation error detected"),
        "a bound past the member's maximum length keeps the modelled-constraint refusal, got \
         {opening:?}"
    );
}

/// The most bytes the classic hosted UI logo may carry: the 100 KB ceiling the
/// hosted UI customization is published with, counted over the file's own bytes.
const MAX_LOGO_BYTES: usize = 100 * 1024;

/// A PNG file of `bytes` bytes: the signature every PNG begins with, then filler.
fn png_of(bytes: usize) -> String {
    let signature: &[u8] = b"\x89PNG\r\n\x1a\n";
    let mut logo = signature[..signature.len().min(bytes)].to_vec();
    logo.resize(bytes, b'p');
    ::aws_smithy_types::base64::encode(logo.as_slice())
}

/// The `ImageUrl` the level named by `client_id` publishes, or `None` where it
/// publishes none.
async fn published_logo(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    client_id: Option<&str>,
) -> Option<String> {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    if let Some(client_id) = client_id {
        body.insert("ClientId".to_string(), json!(client_id));
    }
    ok(router, "GetUICustomization", &Value::Object(body)).await["UICustomization"]["ImageUrl"]
        .as_str()
        .map(ToString::to_string)
}

#[tokio::test]
async fn the_logo_ceiling_refusal_is_the_same_sentence_at_every_level() {
    let router = router();
    let user_pool_id = pool(&router, "logo-sentence", json!({})).await;
    let client_id = client(&router, &user_pool_id).await;

    // The two levels a classic hosted UI customization is set at: the pool-level
    // default, which "applies to all user pool app clients that don't have
    // client-level settings" (`UICustomizationType.ClientId`), and an app
    // client's own.
    for (case, level) in [
        ("the pool-level default", None),
        ("an app client's own level", Some(client_id.as_str())),
    ] {
        let mut accepted = Map::new();
        accepted.insert("UserPoolId".to_string(), json!(user_pool_id));
        if let Some(level) = level {
            accepted.insert("ClientId".to_string(), json!(level));
        }
        accepted.insert("ImageFile".to_string(), json!(png_of(MAX_LOGO_BYTES)));
        let (status, payload) =
            call(&router, "SetUICustomization", &Value::Object(accepted.clone())).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a logo at the ceiling is stored, got {status} with {payload}"
        );
        let held = published_logo(&router, &user_pool_id, level).await;
        assert!(
            held.is_some(),
            "case {case:?}: the level must publish the logo it holds, got {held:?}"
        );

        // One byte past the ceiling, and two bytes past it: the sentence carries
        // nothing of either request.
        for over in [1_usize, 2] {
            let mut refused = accepted.clone();
            refused.insert(
                "ImageFile".to_string(),
                json!(png_of(MAX_LOGO_BYTES + over)),
            );
            let (status, payload) =
                call(&router, "SetUICustomization", &Value::Object(refused)).await;
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (
                    400,
                    INVALID_PARAMETER,
                    "The image must be less than 100KB."
                ),
                "case {case:?} ({over} bytes over): expected the published-size sentence, got \
                 {status} with {payload}"
            );
            let after = published_logo(&router, &user_pool_id, level).await;
            assert_eq!(
                after, held,
                "case {case:?} ({over} bytes over): a refused logo must leave the stored one \
                 published, got {after:?}"
            );
        }
    }
}

/// One row of the unset-attribute table: the user a verification is made for,
/// the attribute it names, and whether that user holds a value for it.
struct VerificationRow {
    case: &'static str,
    username: &'static str,
    attribute: &'static str,
    /// Whether the user holds a value for `attribute`, which decides whether the
    /// call reaches the code check at all.
    holds_a_value: bool,
}

/// The rows span both attributes a verified flag belongs to (`email` and
/// `phone_number`, the two values of `VerifiedAttributeType`), a user holding
/// another addressing value and a user holding none, and the control: the
/// attribute the user DOES hold, which is judged on the code instead.
const VERIFICATION_ROWS: &[VerificationRow] = &[
    VerificationRow {
        case: "a phone number a user holding an email does not hold",
        username: "ada",
        attribute: "phone_number",
        holds_a_value: false,
    },
    VerificationRow {
        case: "an email a user holding a phone number does not hold",
        username: "grace",
        attribute: "email",
        holds_a_value: false,
    },
    VerificationRow {
        case: "a phone number a user holding neither does not hold",
        username: "edsger",
        attribute: "phone_number",
        holds_a_value: false,
    },
    VerificationRow {
        case: "the email the user does hold",
        username: "ada",
        attribute: "email",
        holds_a_value: true,
    },
];

#[tokio::test]
async fn verifying_an_unset_attribute_names_the_attribute_the_request_asked_for() {
    let router = router();
    let user_pool_id = pool(&router, "unset-verification", json!({})).await;
    let client_id = client(&router, &user_pool_id).await;
    // Three profiles: one holding only an email, one holding only a phone number,
    // and one holding neither.
    for (username, held) in [
        ("ada", vec![("email", "ada@example.test")]),
        ("grace", vec![("phone_number", "+12065550100")]),
        ("edsger", vec![("name", "Edsger")]),
    ] {
        confirmed_user(&router, &user_pool_id, username, &held).await;
    }

    for row in VERIFICATION_ROWS {
        let case = row.case;
        let token = access_token(&router, &client_id, row.username).await;
        let (status, payload) = dispatch(
            &router,
            "VerifyUserAttribute",
            &json!({
                "AccessToken": token,
                "AttributeName": row.attribute,
                "Code": "482913",
            }),
            false,
        )
        .await;

        if row.holds_a_value {
            // The control: a value the user holds reaches the code check, so the
            // refusals above are about the missing value rather than the code.
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (
                    400,
                    "ExpiredCodeException",
                    "Invalid code provided, please request a code again."
                ),
                "case {case:?}: a held value is judged on the code, got {status} with {payload}"
            );
            continue;
        }

        let expected = format!(
            "Unable to verify attribute: {} no value set to verify",
            row.attribute
        );
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (400, INVALID_PARAMETER, expected.as_str()),
            "case {case:?}: the refusal must name the attribute asked for, got {status} with \
             {payload}"
        );
        // The refusal left nothing behind: neither a value for the attribute nor
        // a flag vouching for one.
        for name in [
            row.attribute.to_string(),
            format!("{}_verified", row.attribute),
        ] {
            let written = stored_attribute(&router, &user_pool_id, row.username, &name).await;
            assert_eq!(
                written, None,
                "case {case:?}: the refusal must write no {name}, got {written:?}"
            );
        }
    }

    // The attribute a refused verification named is still one an administrator
    // can add, and the verification then reaches the code check: the refusal
    // gated nothing but itself.
    ok(
        &router,
        "AdminUpdateUserAttributes",
        &json!({
            "UserPoolId": user_pool_id.clone(),
            "Username": "ada",
            "UserAttributes": attribute_list(&[("phone_number", "+12065550199")]),
        }),
    )
    .await;
    let token = access_token(&router, &client_id, "ada").await;
    let (status, payload) = dispatch(
        &router,
        "VerifyUserAttribute",
        &json!({
            "AccessToken": token,
            "AttributeName": "phone_number",
            "Code": "482913",
        }),
        false,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (
            400,
            "ExpiredCodeException",
            "Invalid code provided, please request a code again."
        ),
        "once the value is stored the same request reaches the code check, got {status} with \
         {payload}"
    );
}
