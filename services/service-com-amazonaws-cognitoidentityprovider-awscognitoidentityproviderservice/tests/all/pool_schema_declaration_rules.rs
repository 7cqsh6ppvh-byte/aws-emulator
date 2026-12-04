// SPDX-License-Identifier: CC0-1.0

//! What a user pool's SCHEMA declares and what that makes of a request, driven
//! through the router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! Three rules, each asserted over a table that spans the class it generalises
//! over rather than the one value a recording carried:
//!
//! * An attribute the pool's schema marks REQUIRED always holds a value, so a
//!   DELETION that names it is refused — reporting the attribute by the path the
//!   schema holds it under, which for the OpenID Connect claims whose values the
//!   specification structures is the member of that structure they name
//!   (`name` is `name.formatted`, `given_name` is `name.givenName`) and for
//!   every other attribute is its own name. Both deletions — the administrative
//!   one and the self-service one — answer the same sentence, and the user keeps
//!   the value.
//! * A schema entry whose `DeveloperOnlyAttribute` is true is held under the
//!   developer namespace of the custom prefix (`dev:custom:<name>`), whether a
//!   create declares it or an add appends it, and it "can only be modified by an
//!   administrator. Users won't be able to modify this attribute using their
//!   access token" (`SchemaAttributeType.DeveloperOnlyAttribute` in this
//!   service's model): the administrative write stores a value for it, while the
//!   self-service write and the self-service deletion are refused.
//! * A `StringAttributeConstraints` / `NumberAttributeConstraints` bound is a
//!   NUMBER written as text (`MaxLength` "must be a number less than or equal to
//!   `2^1023`, represented as a string", this service's model), so the pool
//!   stores the number that text names — a value written with leading zeros reads
//!   back without them — and text that names no number at all declares no bound
//!   and is refused, by the create that configures a schema and by the add that
//!   grows one.
//!
//! Every pool, app client, user and access token is real: they come from
//! `CreateUserPool`, `CreateUserPoolClient`, `AdminCreateUser`,
//! `AdminSetUserPassword` and `InitiateAuth`.

use serde_json::{json, Value};

use crate::attribute_write_value_rules::{
    access_token, attribute_list, call, client, confirmed_user, dispatch, error_code,
    error_message, ok, pool, router, stored_attribute, INVALID_PARAMETER,
};

/// The error code a write no caller of its kind may make carries.
const NOT_AUTHORIZED: &str = "NotAuthorizedException";

/// One row of the required-attribute table: the attribute the pool's schema
/// marks required and the PATH the schema holds it under, which the refusal
/// names.
///
/// The rows span the two shapes a standard attribute's path has — the members of
/// the structured OpenID Connect claims (the components of `name`, and the
/// postal address) and the flat claims, whose path is the claim itself — rather
/// than one attribute.
struct RequiredRow {
    attribute: &'static str,
    path: &'static str,
}

const REQUIRED_ROWS: &[RequiredRow] = &[
    RequiredRow {
        attribute: "name",
        path: "name.formatted",
    },
    RequiredRow {
        attribute: "given_name",
        path: "name.givenName",
    },
    RequiredRow {
        attribute: "family_name",
        path: "name.familyName",
    },
    RequiredRow {
        attribute: "middle_name",
        path: "name.middleName",
    },
    RequiredRow {
        attribute: "address",
        path: "address.formatted",
    },
    RequiredRow {
        attribute: "email",
        path: "email",
    },
    RequiredRow {
        attribute: "nickname",
        path: "nickname",
    },
];

#[tokio::test]
async fn deleting_a_required_attribute_is_refused_by_the_path_the_schema_holds_it_under() {
    let router = router();

    for (index, row) in REQUIRED_ROWS.iter().enumerate() {
        let case = row.attribute;
        // One pool per row, each declaring that row's attribute required.
        let user_pool_id = pool(
            &router,
            &format!("required-{index}"),
            json!({
                "Schema": [{
                    "Name": row.attribute,
                    "AttributeDataType": "String",
                    "Mutable": true,
                    "Required": true,
                }],
            }),
        )
        .await;
        let client_id = client(&router, &user_pool_id).await;
        let held = format!("{case}-value@example.test");
        confirmed_user(
            &router,
            &user_pool_id,
            "ada",
            &[(row.attribute, held.as_str())],
        )
        .await;
        let token = access_token(&router, &client_id, "ada").await;
        let expected = format!(
            "Invalid user attributes: {}: The attribute {} is required",
            row.path, row.path
        );

        for (stage, (status, payload)) in [
            (
                "AdminDeleteUserAttributes",
                call(
                    &router,
                    "AdminDeleteUserAttributes",
                    &json!({
                        "UserPoolId": user_pool_id.clone(),
                        "Username": "ada",
                        "UserAttributeNames": [row.attribute],
                    }),
                )
                .await,
            ),
            (
                "DeleteUserAttributes",
                dispatch(
                    &router,
                    "DeleteUserAttributes",
                    &json!({
                        "AccessToken": token.clone(),
                        "UserAttributeNames": [row.attribute],
                    }),
                    false,
                )
                .await,
            ),
        ] {
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (400, INVALID_PARAMETER, expected.as_str()),
                "case {case:?}: {stage} must name the required attribute by its schema path, \
                 got {status} with {payload}"
            );
        }

        // The refused deletions left the value exactly as it was.
        let stored = stored_attribute(&router, &user_pool_id, "ada", row.attribute).await;
        assert_eq!(
            stored.as_deref(),
            Some(held.as_str()),
            "case {case:?}: a refused deletion must leave the value stored, got {stored:?}"
        );
    }
}

/// The schema entries `DescribeUserPool` reports for `user_pool_id`, as
/// `(Name, DeveloperOnlyAttribute)` pairs.
async fn described_schema(
    router: &smithy_server_runtime::MultiServiceRouter,
    user_pool_id: &str,
) -> Vec<(String, bool)> {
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
                entry["DeveloperOnlyAttribute"].as_bool().unwrap_or(false),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_developer_only_attribute_is_named_for_its_namespace_and_is_no_users_to_write() {
    let router = router();
    // One attribute declared by the CREATE and one appended by the ADD, so the
    // rule holds for both writers of a pool's schema.
    let user_pool_id = pool(
        &router,
        "developer-only",
        json!({
            "Schema": [
                { "Name": "plan", "DeveloperOnlyAttribute": true },
                { "Name": "tier" },
            ],
        }),
    )
    .await;
    ok(
        &router,
        "AddCustomAttributes",
        &json!({
            "UserPoolId": user_pool_id,
            "CustomAttributes": [{ "Name": "quota", "DeveloperOnlyAttribute": true }],
        }),
    )
    .await;

    let schema = described_schema(&router, &user_pool_id).await;
    for (expected, developer_only) in [
        ("dev:custom:plan", true),
        ("dev:custom:quota", true),
        ("custom:tier", false),
    ] {
        let entry = schema.iter().find(|(name, _)| name == expected);
        assert_eq!(
            entry,
            Some(&(expected.to_string(), developer_only)),
            "the schema must hold {expected:?} with DeveloperOnlyAttribute \
             {developer_only}, got {schema:?}"
        );
    }

    let client_id = client(&router, &user_pool_id).await;
    confirmed_user(&router, &user_pool_id, "ada", &[("dev:custom:plan", "gold")]).await;
    let token = access_token(&router, &client_id, "ada").await;

    // The administrator's write reaches a developer-only attribute.
    ok(
        &router,
        "AdminUpdateUserAttributes",
        &json!({
            "UserPoolId": user_pool_id.clone(),
            "Username": "ada",
            "UserAttributes": attribute_list(&[("dev:custom:plan", "platinum")]),
        }),
    )
    .await;
    let stored = stored_attribute(&router, &user_pool_id, "ada", "dev:custom:plan").await;
    assert_eq!(
        stored.as_deref(),
        Some("platinum"),
        "the administrative write must store the developer-only value, got {stored:?}"
    );

    // The user's own write does not — neither the update nor the deletion — and
    // the value it would have changed stays as the administrator left it.
    for (case, operation, body) in [
        (
            "the self-service update of a developer-only attribute",
            "UpdateUserAttributes",
            json!({
                "AccessToken": token.clone(),
                "UserAttributes": attribute_list(&[("dev:custom:plan", "free")]),
            }),
        ),
        (
            "the self-service deletion of a developer-only attribute",
            "DeleteUserAttributes",
            json!({
                "AccessToken": token.clone(),
                "UserAttributeNames": ["dev:custom:plan"],
            }),
        ),
        (
            "the self-service update of the attribute an add appended",
            "UpdateUserAttributes",
            json!({
                "AccessToken": token.clone(),
                "UserAttributes": attribute_list(&[("dev:custom:quota", "10")]),
            }),
        ),
    ] {
        let (status, payload) = dispatch(&router, operation, &body, false).await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, NOT_AUTHORIZED),
            "case {case:?}: must be refused as the unauthorized write it is, got {status} \
             with {payload}"
        );
        assert_eq!(
            error_message(&payload),
            "A client attempted to write unauthorized attribute",
            "case {case:?}: expected the unauthorized-write sentence, got {}",
            error_message(&payload)
        );
    }
    let stored = stored_attribute(&router, &user_pool_id, "ada", "dev:custom:plan").await;
    assert_eq!(
        stored.as_deref(),
        Some("platinum"),
        "a refused self-service write must leave the value stored, got {stored:?}"
    );

    // The custom attribute the same pool holds IS the user's own to write, so
    // the refusals above are about the developer namespace and not about every
    // custom attribute.
    let (status, payload) = dispatch(
        &router,
        "UpdateUserAttributes",
        &json!({
            "AccessToken": token,
            "UserAttributes": attribute_list(&[("custom:tier", "silver")]),
        }),
        false,
    )
    .await;
    assert_eq!(
        status, 200,
        "a custom attribute is the user's own to write, got {status} with {payload}"
    );
}

/// One row of the schema-constraint table: the data type the attribute declares,
/// the two bound members of that type, and what the pool stores for each.
struct ConstraintRow {
    case: &'static str,
    data_type: &'static str,
    /// The constraints structure the request declares, under the member name the
    /// data type carries.
    declared: Value,
    /// The constraints the pool must report back.
    stored: Value,
}

/// The rows span both constraints structures and the forms a bound's text takes:
/// a plain decimal, one written with leading zeros (which names the same number),
/// a padded zero, and a fractional numeric bound of a `Number` attribute.
fn constraint_rows() -> Vec<ConstraintRow> {
    vec![
        ConstraintRow {
            case: "a string attribute's bounds as plain decimals",
            data_type: "String",
            declared: json!({ "MinLength": "1", "MaxLength": "64" }),
            stored: json!({ "MinLength": "1", "MaxLength": "64" }),
        },
        ConstraintRow {
            case: "a string attribute's bounds written with leading zeros",
            data_type: "String",
            declared: json!({ "MinLength": "0000000001", "MaxLength": "00064" }),
            stored: json!({ "MinLength": "1", "MaxLength": "64" }),
        },
        ConstraintRow {
            case: "a padded zero, which names zero",
            data_type: "String",
            declared: json!({ "MinLength": "000", "MaxLength": "2048" }),
            stored: json!({ "MinLength": "0", "MaxLength": "2048" }),
        },
        ConstraintRow {
            case: "a number attribute's bounds written with leading zeros",
            data_type: "Number",
            declared: json!({ "MinValue": "007", "MaxValue": "0100" }),
            stored: json!({ "MinValue": "7", "MaxValue": "100" }),
        },
        ConstraintRow {
            case: "a number attribute's fractional bound, which is already the number",
            data_type: "Number",
            declared: json!({ "MinValue": "1.5", "MaxValue": "99.25" }),
            stored: json!({ "MinValue": "1.5", "MaxValue": "99.25" }),
        },
        ConstraintRow {
            case: "a number attribute's signed and fractional bounds, written padded",
            data_type: "Number",
            declared: json!({ "MinValue": "-0010", "MaxValue": "+007.5" }),
            stored: json!({ "MinValue": "-10", "MaxValue": "7.5" }),
        },
    ]
}

/// The constraints member a schema entry of `data_type` carries.
fn constraints_member(data_type: &str) -> &'static str {
    if data_type == "Number" {
        "NumberAttributeConstraints"
    } else {
        "StringAttributeConstraints"
    }
}

#[tokio::test]
async fn a_declared_schema_constraint_is_stored_as_the_number_its_text_names() {
    let router = router();

    for (index, row) in constraint_rows().into_iter().enumerate() {
        let case = row.case;
        let member = constraints_member(row.data_type);
        let user_pool_id = pool(
            &router,
            &format!("constraints-{index}"),
            json!({
                "Schema": [{
                    "Name": "bounded",
                    "AttributeDataType": row.data_type,
                    member: row.declared.clone(),
                }],
            }),
        )
        .await;
        let read = ok(
            &router,
            "DescribeUserPool",
            &json!({ "UserPoolId": user_pool_id }),
        )
        .await;
        let entry = read["UserPool"]["SchemaAttributes"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: a pool reports its schema: {read}"))
            .iter()
            .find(|entry| entry["Name"] == json!("custom:bounded"))
            .unwrap_or_else(|| panic!("case {case:?}: the declared attribute is in the schema: {read}"))
            .clone();
        assert_eq!(
            entry[member], row.stored,
            "case {case:?}: the pool must store {}, got {entry}",
            row.stored
        );
    }
}

/// The texts that name no number, and so declare no bound at all. Each is inside
/// the modelled length of a constraint member (0..131072), so what refuses them
/// is the service rather than the constraint walk.
const NOT_A_NUMBER: [&str; 6] = ["", " ", "sixty-four", "64 characters", "-", "1.2.3"];

#[tokio::test]
async fn a_schema_constraint_that_names_no_number_is_refused_by_both_writers_of_a_schema() {
    let router = router();
    // The pool the ADD grows, created with a schema that declares nothing of its
    // own.
    let grown = pool(&router, "constraint-refusals", json!({})).await;

    for (index, declared) in NOT_A_NUMBER.into_iter().enumerate() {
        let case = format!("MinLength {declared:?}");
        let attribute = json!({
            "Name": format!("bad{index}"),
            "AttributeDataType": "String",
            "StringAttributeConstraints": { "MinLength": declared, "MaxLength": "64" },
        });

        let (status, payload) = call(
            &router,
            "CreateUserPool",
            &json!({
                "PoolName": format!("rejected-{index}"),
                "Schema": [attribute.clone()],
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, INVALID_PARAMETER),
            "case {case:?}: CreateUserPool must refuse a bound that names no number, got \
             {status} with {payload}"
        );

        let (status, payload) = call(
            &router,
            "AddCustomAttributes",
            &json!({ "UserPoolId": grown.clone(), "CustomAttributes": [attribute] }),
        )
        .await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, INVALID_PARAMETER),
            "case {case:?}: AddCustomAttributes must refuse it too, got {status} with {payload}"
        );
    }

    // Nothing the refused calls named was stored: the pool the adds were refused
    // on still holds only the attributes it was created with.
    let schema = described_schema(&router, &grown).await;
    for (index, _) in NOT_A_NUMBER.into_iter().enumerate() {
        let refused = format!("custom:bad{index}");
        assert!(
            !schema.iter().any(|(name, _)| *name == refused),
            "a refused add must store nothing, got {schema:?}"
        );
    }
}
