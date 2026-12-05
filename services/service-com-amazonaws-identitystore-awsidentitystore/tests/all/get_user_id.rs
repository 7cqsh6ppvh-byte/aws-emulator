// SPDX-License-Identifier: CC0-1.0

//! `GetUserId`: resolving a user's primary identifiers from a NON-primary unique
//! identifier, driven end to end over HTTP.
//!
//! Every case goes through the same front door a client uses — `POST /` with
//! `X-Amz-Target: AWSIdentityStore.GetUserId` and an `awsJson1_1` body — through the
//! production `MultiServiceRouter`, reusing the harness of
//! [`crate::identity_store_lifecycle`]. The only setup that cannot be made through that
//! door — the `ExternalIds` an identity provider provisions, and the instant a record
//! was created — goes through the harness's single state seam; every answer a case
//! asserts on still comes back over HTTP, so a response that is not computed from
//! persisted state cannot pass.
//!
//! The suites are TABLES. The rule under test is: `GetUserId` reports the stored
//! `UserId` / `UserArn` of the user whose attribute the request's `AlternateIdentifier`
//! names, refuses an identifier the service resolves no user by with
//! `ValidationException` (400), answers `ResourceNotFoundException` when the
//! identity store holds no such user, and persists nothing. The rows differ along what
//! that rule generalises over: which identifier form is sent, how the `AttributePath`
//! is spelled, the value's length and character class, the `AttributeValue`'s document
//! type, which identity store is named, and — for an identifier the service keeps no
//! uniqueness index for — how many users carry it and when each of them was created.

use std::time::{Duration, UNIX_EPOCH};

use aws_smithy_types::{Document, Number};
use serde_json::{json, Value};
use service_com_amazonaws_identitystore_awsidentitystore as identitystore;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    emulator, emulator_with_engine, error_message, ok, refused, string, with_store_mut,
    MISSING_STORE, NOT_FOUND, STORE,
};
use crate::identity_store_lifecycle::{assert_resource_arn, assert_uuid};

/// Which stored attribute a row resolves its user by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    UserName,
    EmailValue,
}

/// The `AttributePath` spellings a row sends, with the attribute each one selects.
///
/// The two paths come from the modelled doc of `GetUserIdRequest$AlternateIdentifier`
/// (`smithy_query(query="doc",shape="GetUserIdRequest",member="AlternateIdentifier")`):
/// "For the unique attribute, the only valid paths are `userName` and `emails.value`."
/// The re-cased spellings are rows of the same path, because SCIM attribute NAMES are
/// case-insensitive (RFC 7643 §2.1), the schema these attributes come from.
const PATH_ROWS: &[(&str, By)] = &[
    ("userName", By::UserName),
    ("UserName", By::UserName),
    ("USERNAME", By::UserName),
    ("emails.value", By::EmailValue),
    ("Emails.Value", By::EmailValue),
];

/// The bounds of the modelled `UserName` length (1..128, from
/// `smithy_query(query="shape",shape="UserName")`).
const USER_NAME_MIN_LEN: usize = 1;
const USER_NAME_MAX_LEN: usize = 128;

/// `UserName` values spanning the modelled `UserName` constraints: the shortest value
/// admitted, the longest, and one row per character class the pattern
/// `^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$` admits (letters with marks, symbols, numbers,
/// punctuation). None of them is the `alice` the issue's recording used.
fn user_name_rows() -> Vec<(&'static str, String)> {
    vec![
        ("minimum length", "x".repeat(USER_NAME_MIN_LEN)),
        ("maximum length", "y".repeat(USER_NAME_MAX_LEN)),
        ("letters with marks", "José-Ängström".to_string()),
        ("symbols", "€£+=~".to_string()),
        ("numbers", "0123456789".to_string()),
        ("punctuation", "a.b_c!d%e".to_string()),
    ]
}

/// A `UniqueAttribute` identifier naming `path` = `value`.
fn unique_attribute(path: &str, value: Value) -> Value {
    json!({ "UniqueAttribute": { "AttributePath": path, "AttributeValue": value } })
}

/// A `GetUserId` request body.
fn get_user_id(store: &str, identifier: Value) -> Value {
    json!({ "IdentityStoreId": store, "AlternateIdentifier": identifier })
}

/// Create a user carrying `user_name` and, when given, one email, and return its
/// `(UserId, UserArn)` as `CreateUser` minted them.
///
/// `Emails` is `length 1..1` in the model, so a user carries at most one.
async fn create_user(
    router: &MultiServiceRouter,
    store: &str,
    user_name: &str,
    email: Option<&str>,
    case: &str,
) -> (String, String) {
    let mut body = json!({ "IdentityStoreId": store, "UserName": user_name });
    if let Some(email) = email {
        body["Emails"] = json!([{ "Value": email, "Type": "work", "Primary": true }]);
    }
    let created = ok(router, "CreateUser", body, case).await;
    (
        string(&created, "UserId", case),
        string(&created, "UserArn", case),
    )
}

#[tokio::test]
async fn a_user_is_resolved_by_every_documented_unique_attribute_path() {
    let router = emulator();

    for (index, (value_case, user_name)) in user_name_rows().into_iter().enumerate() {
        // A value for each supported attribute of the SAME user, so a row differs only
        // in which attribute the request names.
        let email = format!("row{index}.{value_case}@example.test").replace(' ', "-");
        let create_case = format!("create a user with a {value_case} UserName");
        let (user_id, user_arn) =
            create_user(&router, STORE, &user_name, Some(&email), &create_case).await;

        for (path, by) in PATH_ROWS {
            let case = format!("{value_case} UserName resolved by {path}");
            let value = match by {
                By::UserName => user_name.clone(),
                By::EmailValue => email.clone(),
            };
            let got = ok(
                &router,
                "GetUserId",
                get_user_id(STORE, unique_attribute(path, json!(value))),
                &case,
            )
            .await;

            let resolved_id = string(&got, "UserId", &case);
            let resolved_arn = string(&got, "UserArn", &case);
            assert_eq!(
                resolved_id, user_id,
                "case {case:?}: expected the stored UserId {user_id:?}, got {resolved_id:?}"
            );
            assert_eq!(
                resolved_arn, user_arn,
                "case {case:?}: expected the stored UserArn {user_arn:?}, got {resolved_arn:?}"
            );
            assert_eq!(
                string(&got, "IdentityStoreId", &case),
                STORE,
                "case {case:?}: expected the identity store that was named, got {got}"
            );
            assert_uuid(&resolved_id, "UserId", &case);
            assert_resource_arn(&resolved_arn, "user", &resolved_id, &case);

            // Round trip: the resolved id names that very user when read back through
            // `DescribeUser`, so the answer is the persisted record and not a value
            // built from the request.
            let described = ok(
                &router,
                "DescribeUser",
                json!({ "IdentityStoreId": STORE, "UserId": resolved_id.clone() }),
                &case,
            )
            .await;
            assert_eq!(
                string(&described, "UserName", &case),
                user_name,
                "case {case:?}: expected the resolved id to name the user that was created, \
                 got {described}"
            );
        }
    }
}

#[tokio::test]
async fn resolution_is_stable_and_scoped_to_one_identity_store() {
    let router = emulator();
    // The answer depends on which store the request names — and repeating a read
    // answers the same thing. A second store of this account is the other side of that
    // scope: the same `UserName` claimed in each resolves to that store's OWN user.
    let user_name = "shared-name";
    let elsewhere_store = "d-1b2c3d4e5f";
    let (here, here_arn) = create_user(
        &router,
        STORE,
        user_name,
        Some("here@example.test"),
        "one store",
    )
    .await;
    let (elsewhere, elsewhere_arn) = create_user(
        &router,
        elsewhere_store,
        user_name,
        Some("elsewhere@example.test"),
        "another store",
    )
    .await;
    assert_ne!(
        here, elsewhere,
        "expected two stores to mint two users for the same UserName, got {here} twice"
    );

    for (store, expected_id, expected_arn) in [
        (STORE, &here, &here_arn),
        (elsewhere_store, &elsewhere, &elsewhere_arn),
    ] {
        for attempt in 0..3 {
            let case = format!("{store} attempt {attempt}");
            let got = ok(
                &router,
                "GetUserId",
                get_user_id(store, unique_attribute("userName", json!(user_name))),
                &case,
            )
            .await;
            assert_eq!(
                &string(&got, "UserId", &case),
                expected_id,
                "case {case:?}: expected the user of that store, got {got}"
            );
            assert_eq!(
                &string(&got, "UserArn", &case),
                expected_arn,
                "case {case:?}: expected the stored UserArn, got {got}"
            );
        }
    }

    // The same lookup addressed to a store this emulator does not serve is refused,
    // every time.
    for attempt in 0..3 {
        let case = format!("another account's store, attempt {attempt}");
        let body = refused(
            &router,
            "GetUserId",
            get_user_id(MISSING_STORE, unique_attribute("userName", json!(user_name))),
            NOT_FOUND,
            "ResourceNotFoundException",
            &case,
        )
        .await;
        assert_eq!(
            body.get("ResourceType").and_then(Value::as_str),
            Some("IDENTITY_STORE"),
            "case {case:?}: expected the store to be the missing resource, got {body}"
        );
    }
}

#[tokio::test]
async fn the_single_winner_of_a_duplicate_user_name_is_the_one_resolved() {
    let router = emulator();
    // A `UserName` is a uniqueness claim, so a second create naming it conflicts and
    // the name still resolves to the FIRST user — the single winner.
    for (index, user_name) in ["winner-one", "winner-two"].into_iter().enumerate() {
        let case = format!("duplicate {user_name}");
        let email = format!("winner{index}@example.test");
        let (winner, winner_arn) =
            create_user(&router, STORE, user_name, Some(&email), &case).await;

        refused(
            &router,
            "CreateUser",
            json!({ "IdentityStoreId": STORE, "UserName": user_name }),
            409,
            "ConflictException",
            &case,
        )
        .await;

        let got = ok(
            &router,
            "GetUserId",
            get_user_id(STORE, unique_attribute("userName", json!(user_name))),
            &case,
        )
        .await;
        assert_eq!(
            string(&got, "UserId", &case),
            winner,
            "case {case:?}: expected the winning create's UserId, got {got}"
        );
        assert_eq!(
            string(&got, "UserArn", &case),
            winner_arn,
            "case {case:?}: expected the winning create's UserArn, got {got}"
        );
    }
}

#[tokio::test]
async fn an_identifier_no_user_carries_is_reported_as_not_found() {
    let router = emulator();
    let case = "setup";
    create_user(&router, STORE, "present", Some("present@example.test"), case).await;

    // Rows: which identifier form misses, and how — an absent user name, an absent
    // email, and an external id (no modelled operation of this service sets
    // `ExternalIds`, so none ever matches).
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "unknown userName",
            STORE,
            unique_attribute("userName", json!("absent")),
        ),
        (
            "unknown emails.value",
            STORE,
            unique_attribute("emails.value", json!("absent@example.test")),
        ),
        (
            // A `userName` differing from a stored one only in case is the SAME identity
            // name and resolves to that user (pinned in the casing suite of
            // `identity_store_lifecycle`), so what misses here is a name no stored user
            // holds under ANY casing.
            "a userName no user holds under any casing",
            STORE,
            unique_attribute("userName", json!("PRESENCE")),
        ),
        (
            "external id",
            STORE,
            json!({ "ExternalId": { "Issuer": "https://idp.example.test", "Id": "ext-1" } }),
        ),
    ];

    for (case, store, identifier) in rows {
        let body = refused(
            &router,
            "GetUserId",
            get_user_id(store, identifier),
            NOT_FOUND,
            "ResourceNotFoundException",
            case,
        )
        .await;
        // The modelled `ResourceType` for a user, so a client can tell WHAT was missing.
        assert_eq!(
            body.get("ResourceType").and_then(Value::as_str),
            Some("USER"),
            "case {case:?}: expected ResourceType USER on the refusal, got {body}"
        );
    }

    // An identifier naming no store this emulator serves is a different missing resource:
    // the STORE, not the user the identifier names.
    let body = refused(
        &router,
        "GetUserId",
        get_user_id(MISSING_STORE, unique_attribute("userName", json!("present"))),
        NOT_FOUND,
        "ResourceNotFoundException",
        "another account's store",
    )
    .await;
    assert_eq!(
        body.get("ResourceType").and_then(Value::as_str),
        Some("IDENTITY_STORE"),
        "case \"another account's store\": expected the store to be the missing \
         resource, got {body}"
    );
}

#[tokio::test]
async fn an_identifier_the_service_resolves_no_user_by_is_refused() {
    let router = emulator();
    let case = "setup";
    let (user_id, _) =
        create_user(&router, STORE, "refusals", Some("refusals@example.test"), case).await;

    // Rows: an `AttributePath` that is not one of the two documented unique attributes
    // (including a group's path and sub-paths of the supported ones), and an
    // `AttributeValue` whose document type is not the string these attributes hold.
    // Every path below satisfies the modelled `AttributePath` pattern, so each refusal
    // comes from the operation rather than from the boundary validator.
    let rows: Vec<(&str, Value)> = vec![
        ("a group's displayName", unique_attribute("displayName", json!("refusals"))),
        ("the primary identifier", unique_attribute("id", json!(user_id.clone()))),
        ("a name sub-attribute", unique_attribute("name.givenName", json!("refusals"))),
        ("another email sub-attribute", unique_attribute("emails.type", json!("work"))),
        ("an external-id sub-attribute", unique_attribute("externalIds.id", json!("ext-1"))),
        ("the emails list itself", unique_attribute("emails", json!("refusals@example.test"))),
        ("a sub-path of userName", unique_attribute("userName.value", json!("refusals"))),
        ("a numeric userName value", unique_attribute("userName", json!(17))),
        ("a boolean userName value", unique_attribute("userName", json!(true))),
        ("a list userName value", unique_attribute("userName", json!(["refusals"]))),
        (
            "an object emails.value",
            unique_attribute("emails.value", json!({ "Value": "refusals@example.test" })),
        ),
        ("a null emails.value", unique_attribute("emails.value", Value::Null)),
    ];

    for (case, identifier) in rows {
        refused(
            &router,
            "GetUserId",
            get_user_id(STORE, identifier),
            400,
            "ValidationException",
            case,
        )
        .await;
    }
}

#[tokio::test]
async fn resolving_a_user_id_persists_nothing() {
    let router = emulator();
    // `GetUserId` is `@readonly`: a read of a store nothing has written to must not
    // write — it reports the user it holds none of, however often it is made, and the
    // store still holds nothing afterwards (a `ListUsers` of it is empty), so a CREATE
    // addressed to it afterwards is the FIRST user that store holds.
    let probe_stores: Vec<String> = (0..4)
        .map(|index| format!("d-{:010x}", 0xf000_0000u64 + index as u64))
        .collect();
    for store in &probe_stores {
        for attempt in 0..2 {
            let case = format!("read {attempt} of {store}");
            let refusal = refused(
                &router,
                "GetUserId",
                get_user_id(store, unique_attribute("userName", json!("nobody"))),
                NOT_FOUND,
                "ResourceNotFoundException",
                &case,
            )
            .await;
            assert_eq!(
                refusal.get("ResourceType").and_then(Value::as_str),
                Some("USER"),
                "case {case:?}: expected the USER to be the missing resource in a store \
                 that is served, got {refusal}"
            );
        }
        let case = format!("the store {store} still holds nothing");
        let listed = ok(
            &router,
            "ListUsers",
            json!({ "IdentityStoreId": store.clone() }),
            &case,
        )
        .await;
        assert_eq!(
            listed["Users"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: expected the reads to have written nothing, got {listed}"
        );
        let case = format!("create in {store} after the reads");
        let created = ok(
            &router,
            "CreateUser",
            json!({ "IdentityStoreId": store.clone(), "UserName": "first" }),
            &case,
        )
        .await;
        let resolved = ok(
            &router,
            "GetUserId",
            get_user_id(store, unique_attribute("userName", json!("first"))),
            &case,
        )
        .await;
        assert_eq!(
            string(&resolved, "UserId", &case),
            string(&created, "UserId", &case),
            "case {case:?}: expected the created user to resolve in the store it was \
             created in, got {resolved}"
        );
    }

    // A SUCCESSFUL read persists nothing either: the user resolved in the store that
    // DOES exist still resolves to the same ids, and that store still holds just the
    // one user — so a resolution neither minted nor touched a record.
    let store = STORE;
    let case = "a successful read, repeated";
    create_user(&router, store, "first", None, case).await;
    let resolved = ok(
        &router,
        "GetUserId",
        get_user_id(store, unique_attribute("userName", json!("first"))),
        case,
    )
    .await;
    let user_id = string(&resolved, "UserId", case);
    for attempt in 0..2 {
        let case = format!("{case} {attempt}");
        let again = ok(
            &router,
            "GetUserId",
            get_user_id(store, unique_attribute("userName", json!("first"))),
            &case,
        )
        .await;
        assert_eq!(
            string(&again, "UserId", &case),
            user_id,
            "case {case:?}: expected the same UserId on every read, got {again}"
        );
    }
    // Nothing was created by those reads: a second user named `first` in that store is
    // still the first duplicate, so the uniqueness claim is held by exactly one record.
    refused(
        &router,
        "CreateUser",
        json!({ "IdentityStoreId": store, "UserName": "first" }),
        409,
        "ConflictException",
        case,
    )
    .await;
}

/// A document of the JSON TYPE a row sends, for asking the service what it CALLS that
/// type. The crate's kind renderer matches on the type alone, so a representative value
/// of each one is what it is asked about — and the expected noun is therefore never
/// written out in this suite.
///
/// Shared with the suite of the SIBLING resolver of the same modelled union
/// ([`crate::get_group_id`]), which holds that resolver to the same refusal.
pub(crate) fn document_type_of(value: &Value) -> Document {
    match value {
        Value::Null => Document::Null,
        Value::Bool(flag) => Document::Bool(*flag),
        Value::Number(_) => Document::Number(Number::PosInt(0)),
        Value::String(text) => Document::String(text.clone()),
        Value::Array(_) => Document::Array(Vec::new()),
        Value::Object(_) => Document::Object(Default::default()),
    }
}

/// The `AttributeValue` values that are NOT the string a unique attribute holds: every
/// JSON type other than a string, in two or more forms each, so what a refusal reports
/// turns on the value's TYPE and not on its size, nesting, sign or truth.
///
/// Shared with [`crate::get_group_id`], so both resolvers of the union are driven with
/// the same set of non-string values.
pub(crate) fn non_string_value_rows() -> Vec<(&'static str, Value)> {
    vec![
        ("an empty array", json!([])),
        ("an array of one string", json!(["value"])),
        ("an array of objects", json!([{ "Value": "value" }])),
        ("an empty object", json!({})),
        ("an object carrying the value", json!({ "Value": "value" })),
        ("a nested object", json!({ "Value": { "Inner": "value" } })),
        ("a whole number", json!(17)),
        ("a negative fraction", json!(-0.5)),
        ("true", json!(true)),
        ("false", json!(false)),
        ("null", Value::Null),
    ]
}

/// The noun a refusal uses for the JSON type that arrived: the text after the clause's
/// `got `, which is how a message that has to say what arrived ends.
pub(crate) fn reported_kind(message: &str, case: &str) -> String {
    let (_, kind) = message.rsplit_once(", got ").unwrap_or_else(|| {
        panic!("case {case:?}: expected a message naming what arrived, got {message:?}")
    });
    kind.to_string()
}

/// The `AttributePath` spellings a refusal is driven with, each with the canonical
/// spelling of the attribute it names — the catalog entry, because SCIM attribute names
/// are case-insensitive (RFC 7643 §2.1) while the message reports the attribute the
/// service resolved, not the casing the request sent.
const REFUSAL_PATH_ROWS: &[(&str, &str)] = &[
    ("userName", "userName"),
    ("USERNAME", "userName"),
    ("emails.value", "emails.value"),
    ("Emails.Value", "emails.value"),
];

#[tokio::test]
async fn a_non_string_attribute_value_is_refused_in_the_service_s_one_noun_for_that_json_type() {
    let router = emulator();
    let setup = "setup";
    let (user_id, _) = create_user(&router, STORE, "kinds", Some("kinds@example.test"), setup).await;

    for (value_case, value) in non_string_value_rows() {
        // What this service calls the JSON type that arrived, asked of the crate's one
        // renderer rather than spelled out here, so a refusal cannot answer a second
        // noun for a type.
        let expected_kind =
            identitystore::state::attribute_value_kind(&document_type_of(&value));

        for (sent_path, resolved_path) in REFUSAL_PATH_ROWS {
            let case = format!("{value_case} sent as {sent_path}");
            let refusal = refused(
                &router,
                "GetUserId",
                get_user_id(STORE, unique_attribute(sent_path, value.clone())),
                400,
                "ValidationException",
                &case,
            )
            .await;
            let message = error_message(&refusal);
            let expected = format!(
                "AlternateIdentifier.UniqueAttribute.AttributeValue must be a string for \
                 AttributePath {resolved_path}, got {expected_kind}"
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected the refusal to read {expected:?}, got {message:?}"
            );
        }

        // One JSON type, one noun, whichever operation refused: the sibling WRITE path
        // reports the same type with the same word. An explicit JSON `null` is how an
        // update REMOVES an attribute, so that row has no refusal to compare against.
        if value.is_null() {
            continue;
        }
        let case = format!("{value_case} written by UpdateUser");
        let refusal = refused(
            &router,
            "UpdateUser",
            json!({
                "IdentityStoreId": STORE,
                "UserId": user_id.clone(),
                "Operations": [{ "AttributePath": "displayName", "AttributeValue": value }],
            }),
            400,
            "ValidationException",
            &case,
        )
        .await;
        let written_kind = reported_kind(&error_message(&refusal), &case);
        assert_eq!(
            written_kind, expected_kind,
            "case {case:?}: expected both operations to call that JSON type \
             {expected_kind:?}, got {written_kind:?} from the write path"
        );
    }
}

/// Which identifier a row of the earliest-match table below resolves by: the two
/// `GetUserId` lookups this service keeps no uniqueness index for, so each can match
/// more than one stored user.
///
/// `userName` is not one of them — it IS the store's uniqueness claim, so it resolves to
/// a single user (`the_single_winner_of_a_duplicate_user_name_is_the_one_resolved`).
#[derive(Clone, Copy, Debug)]
enum NotIndexed {
    /// An `ExternalId` pair (issuer, then id) an identity provider assigned.
    ExternalId(&'static str, &'static str),
    /// The `emails.value` unique attribute: `Emails` carries no uniqueness claim, so
    /// two users can be created with one address.
    EmailValue(&'static str),
}

impl NotIndexed {
    /// The `AlternateIdentifier` a lookup by this identifier sends.
    fn identifier(self) -> Value {
        match self {
            Self::ExternalId(issuer, id) => {
                json!({ "ExternalId": { "Issuer": issuer, "Id": id } })
            }
            Self::EmailValue(value) => unique_attribute("emails.value", json!(value)),
        }
    }

    /// The email a user that carries this identifier is CREATED with, when the
    /// identifier is an email.
    fn email(self) -> Option<&'static str> {
        match self {
            Self::EmailValue(value) => Some(value),
            Self::ExternalId(..) => None,
        }
    }

    /// The external id pair a user that carries this identifier is PROVISIONED with,
    /// when the identifier is one.
    fn external(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::ExternalId(issuer, id) => Some((issuer, id)),
            Self::EmailValue(_) => None,
        }
    }
}

/// Record `seconds` after the epoch as the stored `CreatedAt` of the user `user_id`, and
/// `external` as the pair an identity provider assigned it.
///
/// The creation time is CHOSEN by the row, so which user is the earliest is the row's own
/// layout rather than a function of how fast the test runs; the external id is the
/// provisioning this API models no operation for. Both go through the harness's single
/// state seam — the users themselves are created over HTTP and every answer asserted
/// below comes back over HTTP.
fn provision_user(
    engine: &engine::InMemoryEngine,
    store: &str,
    user_id: &str,
    external: Option<(&str, &str)>,
    seconds: u64,
) {
    with_store_mut(engine, store, |record| {
        let user = record
            .users
            .get_mut(user_id)
            .unwrap_or_else(|| panic!("the store {store} holds the user {user_id}"));
        user.created_at = UNIX_EPOCH + Duration::from_secs(seconds);
        if let Some((issuer, id)) = external {
            user.external_ids
                .push(identitystore::ops::types::ExternalId {
                    issuer: issuer.to_string(),
                    id: id.to_string(),
                });
        }
    });
}

#[tokio::test]
async fn an_identifier_several_users_carry_resolves_them_in_creation_order() {
    // Neither `emails.value` nor an `ExternalId` pair is a uniqueness claim this service
    // indexes, so more than one user can carry one — and the user a lookup answers is
    // then the EARLIEST-created match, ties broken by `UserId`, which is also how the
    // `GetGroupId` side of this identifier resolves (`crate::get_group_id`).
    //
    // Rows differ along which of the two identifiers is sent, how many users carry it,
    // and when each of them was created relative to the order they were created in.
    let rows: &[(&str, NotIndexed, &[u64])] = &[
        (
            "one user carries the external id",
            NotIndexed::ExternalId("https://idp.example.com", "user-0001"),
            &[500],
        ),
        (
            "three users carry the external id, the earliest created last",
            NotIndexed::ExternalId("urn:ietf:params:scim:schemas:core:2.0", "u-9999"),
            &[300, 200, 100],
        ),
        (
            "four users carry the external id, created in one clock tick",
            NotIndexed::ExternalId("ADFS", "S-1-5-21-7"),
            &[800, 800, 800, 800],
        ),
        (
            "three users carry the email, the earliest created second",
            NotIndexed::EmailValue("shared@example.test"),
            &[400, 100, 250],
        ),
        (
            "two users carry the email, tied",
            NotIndexed::EmailValue("tied@example.test"),
            &[600, 600],
        ),
    ];

    for (case, identifier, creation_seconds) in rows {
        let (router, engine) = emulator_with_engine();

        // A decoy that carries neither: created earliest of all, so a lookup that
        // matched nothing in particular would answer it.
        let (decoy, _) = create_user(
            &router,
            STORE,
            &format!("decoy-{case}").replace(' ', "-"),
            Some("decoy@example.test"),
            case,
        )
        .await;
        provision_user(&engine, STORE, &decoy, None, 0);

        let mut matches: Vec<(u64, String, String)> = Vec::new();
        for (index, seconds) in creation_seconds.iter().enumerate() {
            let user_name = format!("match-{index}-{case}").replace(' ', "-");
            let (user_id, user_arn) =
                create_user(&router, STORE, &user_name, identifier.email(), case).await;
            provision_user(&engine, STORE, &user_id, identifier.external(), *seconds);
            matches.push((*seconds, user_id, user_arn));
        }

        // The order the matches must be answered in, computed from what was stored and
        // not from the order it was stored in: creation time first, then the minted
        // `UserId`.
        let mut expected = matches.clone();
        expected.sort_by(|left, right| (left.0, &left.1).cmp(&(right.0, &right.1)));

        // The earliest match is answered, the same answer on every call; delete it and
        // the next-earliest is answered; once none is left the lookup is the modelled
        // not-found.
        for (rank, (seconds, user_id, user_arn)) in expected.iter().enumerate() {
            let case = format!("{case}, match of rank {rank} created at {seconds}");
            for attempt in 0..3 {
                let case = format!("{case}, attempt {attempt}");
                let resolved = ok(
                    &router,
                    "GetUserId",
                    get_user_id(STORE, identifier.identifier()),
                    &case,
                )
                .await;
                assert_eq!(
                    (
                        string(&resolved, "UserId", &case),
                        string(&resolved, "UserArn", &case),
                    ),
                    (user_id.clone(), user_arn.clone()),
                    "case {case:?}: expected the earliest-created user still carrying the \
                     identifier, got {resolved}"
                );
            }

            ok(
                &router,
                "DeleteUser",
                json!({ "IdentityStoreId": STORE, "UserId": user_id }),
                &case,
            )
            .await;
        }

        let refusal = refused(
            &router,
            "GetUserId",
            get_user_id(STORE, identifier.identifier()),
            NOT_FOUND,
            "ResourceNotFoundException",
            case,
        )
        .await;
        assert_eq!(
            refusal.get("ResourceType").and_then(Value::as_str),
            Some("USER"),
            "case {case:?}: expected the USER to be the missing resource once no user \
             carries the identifier, got {refusal}"
        );

        // The decoy is untouched by the deletes: it still resolves by its own email.
        let resolved = ok(
            &router,
            "GetUserId",
            get_user_id(STORE, unique_attribute("emails.value", json!("decoy@example.test"))),
            case,
        )
        .await;
        assert_eq!(
            string(&resolved, "UserId", case),
            decoy,
            "case {case:?}: expected the decoy to be untouched, got {resolved}"
        );
    }
}
