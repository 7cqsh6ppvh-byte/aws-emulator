// SPDX-License-Identifier: CC0-1.0

//! `UpdateUser`, driven end to end over HTTP.
//!
//! Every case goes through the front door a client uses: `POST /` with
//! `X-Amz-Target: AWSIdentityStore.UpdateUser` and an `awsJson1_1` body
//! (OPERATIONS.md, "Wire protocol"), dispatched by the production
//! [`MultiServiceRouter`], and every assertion about what was stored is read back
//! through `DescribeUser`. Nothing reaches into the state struct, so a response that
//! is not computed from persisted state cannot pass.
//!
//! The suites are TABLES. The rule under test is: each `AttributeOperation` applies to
//! the attribute its `AttributePath` names — WITH an `AttributeValue` it sets it (a
//! multi-valued attribute wholesale), WITHOUT one it removes it — the operations apply
//! in request order, the stored revision moves on, and a path or value the model does
//! not admit is refused without changing anything. The rows differ along the axes that
//! rule generalises over: which attribute, its type (string, enum, object,
//! sub-attribute, list), the entry count of a list, the case of the path and of the
//! members inside a value, and the form of the identifiers.
//!
//! The wire harness (`emulator`, `ok`, `refused`, …) is [`crate::harness`]'s, shared
//! rather than copied: every call still goes through the production
//! [`MultiServiceRouter`] front door and nothing reaches into the state struct.
//!
//! One suite — [`a_multi_valued_attribute_designates_at_most_one_primary_entry`] — also
//! drives `CreateUser`'s own multi-valued members, because the rule it asserts is a rule
//! about the ENTRIES of such an attribute and so belongs to both doors that write one.
//!
//! One suite — [`a_released_user_name_claim_is_only_ever_this_users_own`] — SEEDS a
//! store state the API itself cannot reach (an index entry recording a user other than
//! the one holding the name) before driving the operation; everything it then asserts
//! still goes over the wire. Its own doc says why.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_identitystore_awsidentitystore as identitystore;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, emulator, error_message, ok, refused, string, Precondition, MISSING_STORE, NOT_FOUND,
    PRECONDITION_ROWS, STORE,
};

/// The emulator's account id, as it appears in an identity store's ARN — the other
/// form the modelled `IdentityStoreId` pattern admits.
const ACCOUNT: &str = "000000000000";

/// The longest a `SensitiveStringType` attribute may be (modelled length 1..1024,
/// `smithy_query(query="shape",shape="User")`).
const TEXT_MAX_LEN: usize = 1024;

/// The longest a `UserName` may be (modelled length 1..128).
const USER_NAME_MAX_LEN: usize = 128;

// The characters the two modelled string classes divide on, from the model's own patterns
// (`smithy_query(query="shape",shape="UserName,SensitiveStringType")`): `UserName` admits
// letters, marks, symbols, numbers and punctuation and NOTHING else, while the sensitive
// text shape every other string attribute targets admits those plus tab, newline, carriage
// return and exactly three space characters — U+0020, U+00A0 and U+3000.

/// A control character neither class admits.
const BELL: char = '\u{7}';

/// U+2000 EN QUAD: a space character, but not one of the three either class lists.
const EN_QUAD: char = '\u{2000}';

/// U+00A0 NO-BREAK SPACE: admitted by the sensitive text class, not by `UserName`.
const NO_BREAK_SPACE: char = '\u{a0}';

/// U+3000 IDEOGRAPHIC SPACE: admitted by the sensitive text class, not by `UserName`.
const IDEOGRAPHIC_SPACE: char = '\u{3000}';

/// Every attribute of a `User` an `UpdateUser` can set, as `DescribeUser` names it in
/// its response (from the modelled `User` shape). A case that updates one of these
/// must leave every other one absent on a user created without it.
///
/// `UserStatus` is deliberately NOT here: every stored user HAS a status (a created one
/// is `ENABLED`), so it is never absent and the rows that change it assert it directly.
const UPDATABLE_MEMBERS: &[&str] = &[
    "UserName",
    "Name",
    "DisplayName",
    "NickName",
    "ProfileUrl",
    "Emails",
    "Addresses",
    "PhoneNumbers",
    "UserType",
    "Title",
    "PreferredLanguage",
    "Locale",
    "Timezone",
    "Photos",
    "Website",
    "Birthdate",
    "Roles",
];

/// Whether `got` carries everything `expected` does.
///
/// Equality for scalars; for an object every key of `expected` must be present in
/// `got` with a value that in turn contains it. A member the model gives a default (an
/// `Email`'s `Primary`) may come back on a response that did not send it, which is why
/// this is containment rather than equality — that nothing was invented is asserted by
/// [`assert_only_member`].
fn contains(expected: &Value, got: &Value) -> bool {
    match (expected, got) {
        (Value::Object(expected), Value::Object(got)) => expected
            .iter()
            .all(|(key, value)| got.get(key).is_some_and(|actual| contains(value, actual))),
        (Value::Array(expected), Value::Array(got)) => {
            expected.len() == got.len()
                && expected
                    .iter()
                    .zip(got)
                    .all(|(value, actual)| contains(value, actual))
        }
        _ => expected == got,
    }
}

/// Assert `member` of `described` carries `expected`.
fn assert_member(described: &Value, member: &str, expected: &Value, case: &str) {
    let actual = described.get(member).unwrap_or(&Value::Null);
    assert!(
        contains(expected, actual),
        "case {case:?}: expected {member} to be {expected}, got {actual}"
    );
}

/// Assert `member` of `described` is absent.
fn assert_absent(described: &Value, member: &str, case: &str) {
    let actual = described.get(member).unwrap_or(&Value::Null);
    assert!(
        actual.is_null(),
        "case {case:?}: expected no {member}, got {actual}"
    );
}

/// Assert the only attributes the described user carries are `kept`: an update sets
/// what it names and invents nothing else.
fn assert_only_member(described: &Value, kept: &[&str], case: &str) {
    for member in UPDATABLE_MEMBERS {
        if kept.contains(member) {
            continue;
        }
        assert_absent(described, member, case);
    }
}

/// A `UserName` for one row: the modelled `UserName` pattern
/// (`^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$`) admits letters, marks, symbols, numbers and
/// punctuation but NOT whitespace, so a case's spaces become hyphens.
fn user_name(case: &str, index: usize) -> String {
    format!("user-{}-{index}", case.replace(' ', "-"))
}

/// Create a user carrying `members`, and return its `UserId`.
async fn create_user(router: &MultiServiceRouter, members: Value, case: &str) -> String {
    let mut body = members;
    body["IdentityStoreId"] = json!(STORE);
    let created = ok(router, "CreateUser", body, case).await;
    assert_eq!(
        string(&created, "Revision", case),
        "1",
        "case {case:?}: a created user is at its first revision"
    );
    string(&created, "UserId", case)
}

/// `DescribeUser`'s report of `user`.
async fn describe(router: &MultiServiceRouter, user: &str, case: &str) -> Value {
    ok(
        router,
        "DescribeUser",
        json!({ "IdentityStoreId": STORE, "UserId": user }),
        case,
    )
    .await
}

/// One `UpdateUser` that must succeed, returning the revision it reports.
async fn update(
    router: &MultiServiceRouter,
    user: &str,
    operations: Value,
    case: &str,
) -> (String, Value) {
    let updated = ok(
        router,
        "UpdateUser",
        json!({ "IdentityStoreId": STORE, "UserId": user, "Operations": operations }),
        case,
    )
    .await;
    assert_eq!(
        string(&updated, "UserId", case),
        user.to_ascii_lowercase(),
        "case {case:?}: expected the updated user's id back, got {updated}"
    );
    assert_eq!(
        string(&updated, "UserArn", case),
        format!("arn:aws:identitystore:::user/{}", user.to_ascii_lowercase()),
        "case {case:?}: expected the user's ARN back, got {updated}"
    );
    let revision = string(&updated, "Revision", case);
    assert!(
        !revision.is_empty() && revision.bytes().all(|byte| byte.is_ascii_digit()),
        "case {case:?}: expected a decimal ResourceRevision, got {revision:?}"
    );
    (revision, updated)
}

/// One operation setting `path` to `value`.
fn set(path: &str, value: Value) -> Value {
    json!([{ "AttributePath": path, "AttributeValue": value }])
}

/// A string of `len` copies of `fill` — a value at or past a modelled length bound.
fn text(fill: char, len: usize) -> String {
    std::iter::repeat_n(fill, len).collect()
}

/// A set operation stores the attribute its path names, and `DescribeUser` reports it.
///
/// The rows differ along the attribute's type (string, enum, object, sub-attribute,
/// list), the number of entries in a list, the case of the path and of the member names
/// inside the value, and the length of a string against its modelled bounds.
#[tokio::test]
async fn a_set_operation_stores_the_attribute_its_path_names() {
    let router = emulator();
    let name = json!({
        "Formatted": "Ada Lovelace",
        "FamilyName": "Lovelace",
        "GivenName": "Ada",
        "MiddleName": "Byron",
        "HonorificPrefix": "Dr.",
        "HonorificSuffix": "FRS",
    });
    // (case, AttributePath, AttributeValue, the DescribeUser member it lands in, what
    // that member must then carry)
    let rows: Vec<(&str, &str, Value, &str, Value)> = vec![
        (
            "user name",
            "userName",
            json!("renamed-ada"),
            "UserName",
            json!("renamed-ada"),
        ),
        (
            "display name",
            "displayName",
            json!("Ada Lovelace"),
            "DisplayName",
            json!("Ada Lovelace"),
        ),
        (
            "display name, path in the model's case",
            "DisplayName",
            json!("Ada L"),
            "DisplayName",
            json!("Ada L"),
        ),
        (
            "display name, path in lower case",
            "displayname",
            json!("Ada"),
            "DisplayName",
            json!("Ada"),
        ),
        (
            "display name at the modelled minimum length",
            "displayName",
            json!("A"),
            "DisplayName",
            json!("A"),
        ),
        (
            "display name at the modelled maximum length",
            "displayName",
            json!(text('a', TEXT_MAX_LEN)),
            "DisplayName",
            json!(text('a', TEXT_MAX_LEN)),
        ),
        (
            "user name at the modelled maximum length",
            "userName",
            json!(text('u', USER_NAME_MAX_LEN)),
            "UserName",
            json!(text('u', USER_NAME_MAX_LEN)),
        ),
        (
            "nick name",
            "nickName",
            json!("Ada"),
            "NickName",
            json!("Ada"),
        ),
        (
            "profile url",
            "profileUrl",
            json!("https://example.invalid/ada"),
            "ProfileUrl",
            json!("https://example.invalid/ada"),
        ),
        (
            "user type",
            "userType",
            json!("Employee"),
            "UserType",
            json!("Employee"),
        ),
        (
            "title",
            "title",
            json!("Countess"),
            "Title",
            json!("Countess"),
        ),
        (
            "preferred language",
            "preferredLanguage",
            json!("en-GB"),
            "PreferredLanguage",
            json!("en-GB"),
        ),
        (
            "locale",
            "locale",
            json!("en-GB"),
            "Locale",
            json!("en-GB"),
        ),
        (
            "timezone",
            "timezone",
            json!("Europe/London"),
            "Timezone",
            json!("Europe/London"),
        ),
        (
            "website",
            "website",
            json!("https://example.invalid"),
            "Website",
            json!("https://example.invalid"),
        ),
        (
            "birthdate",
            "birthdate",
            json!("1815-12-10"),
            "Birthdate",
            json!("1815-12-10"),
        ),
        // `UserStatus` is a modelled enum, so each of its values is a row
        // (`USER_STATUS_VALUES`: DISABLED, ENABLED).
        (
            "user status, enabled",
            "userStatus",
            json!("ENABLED"),
            "UserStatus",
            json!("ENABLED"),
        ),
        (
            "user status, disabled",
            "userStatus",
            json!("DISABLED"),
            "UserStatus",
            json!("DISABLED"),
        ),
        (
            "name, every sub-attribute at once",
            "name",
            name.clone(),
            "Name",
            name.clone(),
        ),
        (
            "name, member names in lower case",
            "name",
            json!({ "givenname": "Ada", "familyname": "Lovelace" }),
            "Name",
            json!({ "GivenName": "Ada", "FamilyName": "Lovelace" }),
        ),
        (
            "name sub-attribute, given name",
            "name.givenName",
            json!("Ada"),
            "Name",
            json!({ "GivenName": "Ada" }),
        ),
        (
            "name sub-attribute, family name",
            "name.familyName",
            json!("Lovelace"),
            "Name",
            json!({ "FamilyName": "Lovelace" }),
        ),
        (
            "name sub-attribute, honorific prefix",
            "name.honorificPrefix",
            json!("Dr."),
            "Name",
            json!({ "HonorificPrefix": "Dr." }),
        ),
        (
            "emails",
            "emails",
            json!([{ "Value": "ada@example.invalid", "Type": "work", "Primary": true }]),
            "Emails",
            json!([{ "Value": "ada@example.invalid", "Type": "work", "Primary": true }]),
        ),
        (
            "phone numbers",
            "phoneNumbers",
            json!([{ "Value": "+1 (555) 0100", "Type": "mobile", "Primary": true }]),
            "PhoneNumbers",
            json!([{ "Value": "+1 (555) 0100", "Type": "mobile", "Primary": true }]),
        ),
        (
            "phone numbers, member names in lower case",
            "phoneNumbers",
            json!([{ "value": "+1 (555) 0101", "type": "work", "primary": false }]),
            "PhoneNumbers",
            json!([{ "Value": "+1 (555) 0101", "Type": "work", "Primary": false }]),
        ),
        (
            "addresses",
            "addresses",
            json!([{
                "StreetAddress": "12 High Street",
                "Locality": "London",
                "Region": "England",
                "PostalCode": "SW1A-1AA",
                "Country": "GB",
                "Formatted": "12 High Street, London",
                "Type": "home",
                "Primary": true,
            }]),
            "Addresses",
            json!([{
                "StreetAddress": "12 High Street",
                "Locality": "London",
                "Region": "England",
                "PostalCode": "SW1A-1AA",
                "Country": "GB",
                "Formatted": "12 High Street, London",
                "Type": "home",
                "Primary": true,
            }]),
        ),
        (
            "roles",
            "roles",
            json!([{ "Value": "Researcher", "Type": "work", "Primary": true }]),
            "Roles",
            json!([{ "Value": "Researcher", "Type": "work", "Primary": true }]),
        ),
        (
            "photos, one entry",
            "photos",
            json!([{ "Value": "https://example.invalid/ada.png" }]),
            "Photos",
            json!([{ "Value": "https://example.invalid/ada.png" }]),
        ),
        // `User$Photos` is modelled `length 1..3`, so three entries is its upper bound.
        (
            "photos, three entries at the modelled maximum",
            "photos",
            json!([
                { "Value": "https://example.invalid/1.png", "Type": "jpg", "Primary": true },
                { "Value": "https://example.invalid/2.png", "Display": "second" },
                { "Value": "https://example.invalid/3.gif" },
            ]),
            "Photos",
            json!([
                { "Value": "https://example.invalid/1.png", "Type": "jpg", "Primary": true },
                { "Value": "https://example.invalid/2.png", "Display": "second" },
                { "Value": "https://example.invalid/3.gif" },
            ]),
        ),
    ];

    for (index, (case, path, value, member, expected)) in rows.iter().enumerate() {
        let created_name = user_name(case, index);
        let user = create_user(&router, json!({ "UserName": created_name }), case).await;
        let (revision, _) = update(&router, &user, set(path, value.clone()), case).await;
        assert_eq!(
            revision, "2",
            "case {case:?}: expected the revision after one update on a fresh user"
        );

        let described = describe(&router, &user, case).await;
        assert_member(&described, member, expected, case);
        assert_eq!(
            string(&described, "Revision", case),
            revision,
            "case {case:?}: expected DescribeUser to report the revision UpdateUser answered"
        );
        // The user was created with a `UserName` and nothing else, so only that member
        // and the updated one may be present: an update reports state, it does not
        // synthesise a profile.
        assert_only_member(&described, &["UserName", member], case);
        if *member != "UserName" {
            assert_member(&described, "UserName", &json!(created_name), case);
        }
        let created_at = described["CreatedAt"].as_f64().unwrap_or_default();
        let updated_at = described["UpdatedAt"].as_f64().unwrap_or_default();
        assert!(
            updated_at >= created_at,
            "case {case:?}: expected UpdatedAt ({updated_at}) at or after CreatedAt ({created_at})"
        );
    }
}

/// An operation with no `AttributeValue` — or an explicit `null`, or an empty array for
/// a multi-valued attribute — removes the attribute, and `DescribeUser` then omits it.
#[tokio::test]
async fn an_operation_without_a_value_removes_the_attribute() {
    let router = emulator();
    // (case, AttributePath, the value to store first, the removing AttributeValue —
    // `None` for an operation that carries none at all, the DescribeUser member)
    let rows: Vec<(&str, &str, Value, Option<Value>, &str)> = vec![
        (
            "display name, no AttributeValue",
            "displayName",
            json!("Ada Lovelace"),
            None,
            "DisplayName",
        ),
        (
            "display name, explicit null",
            "displayName",
            json!("Ada Lovelace"),
            Some(Value::Null),
            "DisplayName",
        ),
        (
            "nick name",
            "nickName",
            json!("Ada"),
            None,
            "NickName",
        ),
        (
            "user name",
            "userName",
            json!("ada-to-be-removed"),
            None,
            "UserName",
        ),
        (
            "the whole name object",
            "name",
            json!({ "GivenName": "Ada", "FamilyName": "Lovelace" }),
            None,
            "Name",
        ),
        (
            "emails, no AttributeValue",
            "emails",
            json!([{ "Value": "ada@example.invalid" }]),
            None,
            "Emails",
        ),
        (
            "phone numbers, explicit null",
            "phoneNumbers",
            json!([{ "Value": "+1 (555) 0100" }]),
            Some(Value::Null),
            "PhoneNumbers",
        ),
        (
            "photos",
            "photos",
            json!([{ "Value": "https://example.invalid/ada.png" }]),
            None,
            "Photos",
        ),
        (
            "roles",
            "roles",
            json!([{ "Value": "Researcher" }]),
            None,
            "Roles",
        ),
        (
            "addresses",
            "addresses",
            json!([{ "Locality": "London" }]),
            None,
            "Addresses",
        ),
    ];

    for (index, (case, path, stored, removal, member)) in rows.iter().enumerate() {
        let user = create_user(&router, json!({ "UserName": user_name(case, index) }), case).await;
        update(&router, &user, set(path, stored.clone()), case).await;
        let described = describe(&router, &user, case).await;
        assert_member(&described, member, stored, &format!("{case}: stored first"));

        let operation = match removal {
            Some(value) => json!([{ "AttributePath": path, "AttributeValue": value }]),
            None => json!([{ "AttributePath": path }]),
        };
        let (revision, _) = update(&router, &user, operation, case).await;
        assert_eq!(
            revision, "3",
            "case {case:?}: expected a removal to move the revision on like any update"
        );
        let described = describe(&router, &user, case).await;
        assert_absent(&described, member, case);
    }

    // Removing ONE sub-attribute leaves its siblings alone; removing the last one
    // leaves no name at all.
    let case = "sub-attribute removal";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;
    update(
        &router,
        &user,
        set("name", json!({ "GivenName": "Ada", "FamilyName": "Lovelace" })),
        case,
    )
    .await;
    update(&router, &user, json!([{ "AttributePath": "name.givenName" }]), case).await;
    let described = describe(&router, &user, case).await;
    assert_member(&described, "Name", &json!({ "FamilyName": "Lovelace" }), case);
    assert_absent(&described["Name"], "GivenName", case);

    update(
        &router,
        &user,
        json!([{ "AttributePath": "name.familyName" }]),
        case,
    )
    .await;
    let described = describe(&router, &user, case).await;
    assert_absent(&described, "Name", "the last sub-attribute removed");
}

/// Several operations in one request all apply, in request order.
#[tokio::test]
async fn operations_apply_in_request_order() {
    let router = emulator();
    let case = "a set, an overriding set, a set and a removal";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;

    let (revision, _) = update(
        &router,
        &user,
        json!([
            { "AttributePath": "displayName", "AttributeValue": "First" },
            { "AttributePath": "nickName", "AttributeValue": "Nick" },
            { "AttributePath": "displayName", "AttributeValue": "Second" },
            { "AttributePath": "nickName" },
            { "AttributePath": "name.givenName", "AttributeValue": "Ada" },
            { "AttributePath": "name.familyName", "AttributeValue": "Lovelace" },
        ]),
        case,
    )
    .await;
    // One call is one revision, however many operations it carries.
    assert_eq!(
        revision, "2",
        "case {case:?}: expected one update to move the revision on once"
    );

    let described = describe(&router, &user, case).await;
    assert_member(&described, "DisplayName", &json!("Second"), case);
    assert_absent(&described, "NickName", case);
    assert_member(
        &described,
        "Name",
        &json!({ "GivenName": "Ada", "FamilyName": "Lovelace" }),
        case,
    );
}

/// `Revision` is a precondition: the update applies only while it matches, and every
/// successful update moves the stored revision on.
#[tokio::test]
async fn the_revision_is_a_precondition_and_moves_on_with_every_update() {
    let router = emulator();
    let case = "revision precondition";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;

    // A matching revision applies.
    let conditional = ok(
        &router,
        "UpdateUser",
        json!({
            "IdentityStoreId": STORE,
            "UserId": user,
            "Revision": "1",
            "Operations": [{ "AttributePath": "displayName", "AttributeValue": "First" }],
        }),
        case,
    )
    .await;
    assert_eq!(
        string(&conditional, "Revision", case),
        "2",
        "case {case:?}: expected the revision after the update"
    );

    // The same request again is stale: the user is no longer at revision 1.
    for stale in ["1", "9999"] {
        let refusal = refused(
            &router,
            "UpdateUser",
            json!({
                "IdentityStoreId": STORE,
                "UserId": user,
                "Revision": stale,
                "Operations": [{ "AttributePath": "displayName", "AttributeValue": "Second" }],
            }),
            409,
            "ConflictException",
            stale,
        )
        .await;
        assert_eq!(
            refusal.get("Reason").and_then(Value::as_str),
            Some("CONCURRENT_MODIFICATION"),
            "case {stale:?}: expected the modelled ConflictExceptionReason, got {refusal}"
        );
        let described = describe(&router, &user, stale).await;
        assert_member(&described, "DisplayName", &json!("First"), stale);
        assert_eq!(
            string(&described, "Revision", stale),
            "2",
            "case {stale:?}: a refused update changes nothing"
        );
    }

    // No `Revision` at all applies unconditionally, and each update moves it on.
    for expected in ["3", "4", "5"] {
        let (revision, _) = update(
            &router,
            &user,
            set("displayName", json!(format!("Name {expected}"))),
            expected,
        )
        .await;
        assert_eq!(
            revision, expected,
            "case {expected:?}: expected each update to move the revision on by one"
        );
    }

    // And the current revision is a precondition that still holds.
    let conditional = ok(
        &router,
        "UpdateUser",
        json!({
            "IdentityStoreId": STORE,
            "UserId": user,
            "Revision": "5",
            "Operations": [{ "AttributePath": "displayName" }],
        }),
        case,
    )
    .await;
    assert_eq!(
        string(&conditional, "Revision", case),
        "6",
        "case {case:?}: expected the current revision to be an accepted precondition"
    );
    assert_absent(&describe(&router, &user, case).await, "DisplayName", case);
}

/// A path the model does not admit, or a value of the wrong type or outside the length
/// the model gives that member, is refused with `ValidationException` — and the stored
/// user is left exactly as it was, even when an earlier operation of the same request
/// would have applied.
#[tokio::test]
async fn an_invalid_operation_is_refused_and_changes_nothing() {
    let router = emulator();
    let case = "invalid operations";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;
    update(&router, &user, set("displayName", json!("Ada Lovelace")), case).await;
    let before = describe(&router, &user, case).await;

    // (case, the Operations list)
    let rows: Vec<(&str, Value)> = vec![
        ("a path no user attribute has", set("nosuchattribute", json!("x"))),
        ("a sub-attribute of a list", set("emails.value", json!("x"))),
        // Attributes the identity store owns: the ids, the ARN, the revision and the
        // audit timestamps are minted by the service, never set by the caller.
        ("the user id", set("userId", json!("x"))),
        ("the user ARN", set("userArn", json!("x"))),
        ("the revision", set("revision", json!("7"))),
        ("the identity store id", set("identityStoreId", json!("d-0000000001"))),
        ("the creation timestamp", set("createdAt", json!("2020-01-01"))),
        ("the external ids", set("externalIds", json!([{ "Issuer": "idp", "Id": "x" }]))),
        // The wrong JSON type for the attribute.
        ("a number where a string belongs", set("displayName", json!(7))),
        ("an array where a string belongs", set("displayName", json!(["Ada"]))),
        ("an object where a string belongs", set("displayName", json!({ "x": "y" }))),
        ("a string where an object belongs", set("name", json!("Ada Lovelace"))),
        ("a string where a list belongs", set("emails", json!("ada@example.invalid"))),
        ("a number where a boolean belongs", set("emails", json!([{ "Value": "a@b.invalid", "Primary": 1 }]))),
        // Outside the modelled length of the member.
        ("an empty string", set("displayName", json!(""))),
        (
            "a string one past the modelled maximum",
            set("displayName", json!(text('a', TEXT_MAX_LEN + 1))),
        ),
        (
            "a user name one past the modelled maximum",
            set("userName", json!(text('u', USER_NAME_MAX_LEN + 1))),
        ),
        // Past the modelled maximum number of entries: `User$PhoneNumbers` is
        // `length 1..1` and `User$Photos` is `length 1..3`.
        (
            "two phone numbers where the model allows one",
            set(
                "phoneNumbers",
                json!([{ "Value": "+1 (555) 0100" }, { "Value": "+1 (555) 0101" }]),
            ),
        ),
        (
            "four photos where the model allows three",
            set(
                "photos",
                json!([
                    { "Value": "https://example.invalid/1.png" },
                    { "Value": "https://example.invalid/2.png" },
                    { "Value": "https://example.invalid/3.png" },
                    { "Value": "https://example.invalid/4.png" },
                ]),
            ),
        ),
        // Members the shape does not declare, and a required one left out.
        (
            "a member the entry shape does not declare",
            set("emails", json!([{ "Value": "a@b.invalid", "Nickname": "work" }])),
        ),
        (
            "a member the name shape does not declare",
            set("name", json!({ "GivenName": "Ada", "Surname": "Lovelace" })),
        ),
        (
            "a photo entry without its required Value",
            set("photos", json!([{ "Type": "png" }])),
        ),
        (
            "one entry member spelled twice in different cases",
            set("emails", json!([{ "Value": "a@b.invalid", "value": "c@d.invalid" }])),
        ),
        (
            "a number where a list belongs",
            set("phoneNumbers", json!(7)),
        ),
        // The model types these members as lists, so a lone entry still needs its
        // array.
        (
            "a lone entry with no array around it",
            set("emails", json!({ "Value": "ada@example.invalid" })),
        ),
        // Each of these members is modelled with a minimum length of 1, so an empty
        // array is not a value it admits (removal omits the AttributeValue instead).
        ("an empty array where the model requires one entry", set("emails", json!([]))),
        ("an empty array of photos", set("photos", json!([]))),
        (
            "a boolean where a list belongs",
            set("roles", json!(true)),
        ),
        // Outside the modelled enum.
        ("a user status the model does not declare", set("userStatus", json!("ACTIVE"))),
        // An invalid operation after a valid one: nothing is written.
        (
            "a valid operation followed by an invalid one",
            json!([
                { "AttributePath": "nickName", "AttributeValue": "Ada" },
                { "AttributePath": "displayName", "AttributeValue": 7 },
            ]),
        ),
    ];

    for (row, operations) in &rows {
        refused(
            &router,
            "UpdateUser",
            json!({ "IdentityStoreId": STORE, "UserId": user, "Operations": operations }),
            400,
            "ValidationException",
            row,
        )
        .await;
        let after = describe(&router, &user, row).await;
        assert_eq!(
            after, before,
            "case {row:?}: expected a refused update to leave the user unchanged"
        );
    }
}

/// An update naming a user that store does not hold, or an identifier naming no store
/// this emulator serves, is not found.
#[tokio::test]
async fn an_update_of_a_user_that_does_not_exist_is_not_found() {
    let router = emulator();
    let case = "not found";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;

    // (case, IdentityStoreId, UserId, the ResourceType of what is missing)
    let rows: Vec<(&str, String, String, &str)> = vec![
        (
            "a user id the store does not hold",
            STORE.to_string(),
            "a1b2c3d4-5678-90ab-cdef-1111eeee2222".to_string(),
            "USER",
        ),
        (
            "that user id in ARN form",
            STORE.to_string(),
            "arn:aws:identitystore:::user/a1b2c3d4-5678-90ab-cdef-1111eeee2222".to_string(),
            "USER",
        ),
        (
            // The identifier names a store of ANOTHER account, which is no store this
            // emulator serves, so THAT is the resource the refusal names.
            "a store of another account",
            MISSING_STORE.to_string(),
            user.clone(),
            "IDENTITY_STORE",
        ),
    ];

    for (row, store, identifier, expected_type) in &rows {
        let refusal = refused(
            &router,
            "UpdateUser",
            json!({
                "IdentityStoreId": store,
                "UserId": identifier,
                "Operations": [{ "AttributePath": "displayName", "AttributeValue": "Ada" }],
            }),
            NOT_FOUND,
            "ResourceNotFoundException",
            row,
        )
        .await;
        assert_eq!(
            refusal.get("ResourceType").and_then(Value::as_str),
            Some(*expected_type),
            "case {row:?}: expected the modelled ResourceType of the missing resource, \
             got {refusal}"
        );
    }

    // The store the refused update named is still no store this emulator serves: a
    // refusal creates nothing.
    refused(
        &router,
        "DescribeUser",
        json!({ "IdentityStoreId": MISSING_STORE, "UserId": user }),
        NOT_FOUND,
        "ResourceNotFoundException",
        "the store is still not served",
    )
    .await;
}

/// `UserName` is a uniqueness claim: an update cannot take one another user holds, and
/// a user that gives its name up releases it.
#[tokio::test]
async fn a_user_name_an_update_takes_stays_unique() {
    let router = emulator();
    let case = "user name uniqueness";
    let held = "ada-lovelace";
    let first = create_user(&router, json!({ "UserName": held }), "first").await;
    let second = create_user(&router, json!({ "UserName": "charles-babbage" }), "second").await;

    let refusal = refused(
        &router,
        "UpdateUser",
        json!({
            "IdentityStoreId": STORE,
            "UserId": second,
            "Operations": [{ "AttributePath": "userName", "AttributeValue": held }],
        }),
        409,
        "ConflictException",
        case,
    )
    .await;
    assert_eq!(
        refusal.get("Reason").and_then(Value::as_str),
        Some("UNIQUENESS_CONSTRAINT_VIOLATION"),
        "case {case:?}: expected the modelled ConflictExceptionReason, got {refusal}"
    );
    let described = describe(&router, &second, case).await;
    assert_member(&described, "UserName", &json!("charles-babbage"), case);
    assert_eq!(
        string(&described, "Revision", case),
        "1",
        "case {case:?}: a refused update changes nothing"
    );

    // Taking the name it already holds is not a conflict with itself.
    update(
        &router,
        &second,
        set("userName", json!("charles-babbage")),
        "its own name",
    )
    .await;

    // Once the first user gives the name up, the second can take it.
    update(&router, &first, json!([{ "AttributePath": "userName" }]), "released").await;
    update(&router, &second, set("userName", json!(held)), "reclaimed").await;
    assert_member(
        &describe(&router, &second, "reclaimed").await,
        "UserName",
        &json!(held),
        "reclaimed",
    );
    assert_absent(
        &describe(&router, &first, "released").await,
        "UserName",
        "released",
    );
}

/// Every form of identifier the modelled patterns admit names the same user and the
/// same store, so an update sent with any of them lands on one record.
#[tokio::test]
async fn any_accepted_identifier_form_names_the_same_user() {
    let router = emulator();
    let case = "identifier forms";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;

    // (case, IdentityStoreId, UserId, the display name this form sets)
    let rows: Vec<(&str, String, String, &str)> = vec![
        ("bare id", STORE.to_string(), user.clone(), "First"),
        (
            "user ARN",
            STORE.to_string(),
            format!("arn:aws:identitystore:::user/{user}"),
            "Second",
        ),
        (
            "upper-case user id",
            STORE.to_string(),
            user.to_ascii_uppercase(),
            "Third",
        ),
        (
            "identity store ARN",
            format!("arn:aws:identitystore::{ACCOUNT}:identitystore/{STORE}"),
            user.clone(),
            "Fourth",
        ),
    ];

    for (row, store, identifier, display_name) in &rows {
        let updated = ok(
            &router,
            "UpdateUser",
            json!({
                "IdentityStoreId": store,
                "UserId": identifier,
                "Operations": [{ "AttributePath": "displayName", "AttributeValue": display_name }],
            }),
            row,
        )
        .await;
        assert_eq!(
            string(&updated, "UserId", row),
            user,
            "case {row:?}: expected every form to name the one user"
        );
        assert_eq!(
            string(&updated, "IdentityStoreId", row),
            STORE,
            "case {row:?}: expected the store's own id back, got {updated}"
        );
        let described = describe(&router, &user, row).await;
        assert_member(&described, "DisplayName", &json!(display_name), row);
    }

    // Four updates of one user, so its revision moved on four times from the create.
    assert_eq!(
        string(&describe(&router, &user, case).await, "Revision", case),
        "5",
        "case {case:?}: expected every form to have updated the same record"
    );
}

/// `ListUsers`' report of `user`: the second reader of a stored user, so a case asserts
/// what was stored rather than what one response path happens to render.
async fn listed(router: &MultiServiceRouter, user: &str, case: &str) -> Value {
    let page = ok(
        router,
        "ListUsers",
        json!({ "IdentityStoreId": STORE }),
        case,
    )
    .await;
    page["Users"]
        .as_array()
        .and_then(|users| users.iter().find(|listed| listed["UserId"] == json!(user)))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected ListUsers to report {user}, got {page}"))
}

/// An element of a multi-valued attribute reports exactly the sub-attributes it carries.
///
/// A sub-attribute the stored element does not carry is ABSENT from every response that
/// reports that element — `Primary` included, whose modelled `@default` of `false`
/// (`smithy_query(query="shape",shape="Email,Address,PhoneNumber,Photo,Role")`) is a
/// value the service never materialises, so a caller can tell an element that was never
/// given a `Primary` from one explicitly given `false`.
///
/// Each row is driven through BOTH writers of such an element — `CreateUser`, and the
/// `UpdateUser` whose `AttributeValue` replaces the attribute wholesale — and read back
/// through both readers, `DescribeUser` and `ListUsers`. The rows differ along which
/// attribute carries the element, which sub-attributes it supplies, how many entries the
/// list has, and whether a `Primary` is supplied at all (absent, explicitly `false`,
/// explicitly `true`).
#[tokio::test]
async fn an_element_reports_only_the_sub_attributes_it_carries() {
    let router = emulator();
    // (case, AttributePath, the DescribeUser member it lands in, the element(s)
    // CreateUser seeds, the element(s) the replacing UpdateUser supplies)
    let rows: Vec<(&str, &str, &str, Value, Value)> = vec![
        (
            "an email replaced by its value alone",
            "emails",
            "Emails",
            json!([{ "Value": "ada@example.invalid", "Type": "work", "Primary": false }]),
            json!([{ "Value": "ada.lovelace@example.invalid" }]),
        ),
        (
            "a phone number replaced by its value alone",
            "phoneNumbers",
            "PhoneNumbers",
            json!([{ "Value": "+1 (555) 0100", "Type": "work", "Primary": false }]),
            json!([{ "Value": "+1 (555) 0199" }]),
        ),
        (
            "a phone number whose replacement sets Primary false",
            "phoneNumbers",
            "PhoneNumbers",
            json!([{ "Value": "+1 (555) 0101", "Primary": true }]),
            json!([{ "Value": "+1 (555) 0198", "Primary": false }]),
        ),
        (
            "an email whose replacement sets Primary true",
            "emails",
            "Emails",
            json!([{ "Value": "grace@example.invalid" }]),
            json!([{ "Value": "grace.hopper@example.invalid", "Primary": true }]),
        ),
        (
            "an address replaced by one of its eight sub-attributes",
            "addresses",
            "Addresses",
            json!([{
                "StreetAddress": "12 High Street",
                "Locality": "London",
                "Region": "England",
                "PostalCode": "SW1A-1AA",
                "Country": "GB",
                "Formatted": "12 High Street, London",
                "Type": "home",
                "Primary": true,
            }]),
            json!([{ "Locality": "Cambridge" }]),
        ),
        (
            "a role replaced by value and type",
            "roles",
            "Roles",
            json!([{ "Value": "Researcher", "Type": "work", "Primary": true }]),
            json!([{ "Value": "Analyst", "Type": "work" }]),
        ),
        // `User$Photos` is modelled `length 1..3`, so a replacement may differ from the
        // seeded element in its entry count as well as in its sub-attributes.
        (
            "three photos replaced by one carrying only its required value",
            "photos",
            "Photos",
            json!([
                {
                    "Value": "https://example.invalid/1.png",
                    "Type": "jpg",
                    "Display": "first",
                    "Primary": false,
                },
                { "Value": "https://example.invalid/2.png", "Primary": true },
                { "Value": "https://example.invalid/3.gif" },
            ]),
            json!([{ "Value": "https://example.invalid/4.png" }]),
        ),
    ];

    for (index, (case, path, member, seeded, replacement)) in rows.iter().enumerate() {
        let mut body = json!({ "UserName": user_name(case, index) });
        body[*member] = seeded.clone();
        let user = create_user(&router, body, case).await;

        // The create side first: an element carries what it was given, no more and no
        // less, so an explicit `Primary` survives and an unsupplied one never appears.
        let described = describe(&router, &user, case).await;
        assert_eq!(
            described.get(*member).unwrap_or(&Value::Null),
            seeded,
            "case {case:?}: expected CreateUser to store {member} as {seeded}, got {described}"
        );

        update(&router, &user, set(path, replacement.clone()), case).await;
        let described = describe(&router, &user, case).await;
        assert_eq!(
            described.get(*member).unwrap_or(&Value::Null),
            replacement,
            "case {case:?}: expected the replaced {member} to be exactly {replacement}, \
             got {described}"
        );
        let listed = listed(&router, &user, case).await;
        assert_eq!(
            listed.get(*member).unwrap_or(&Value::Null),
            replacement,
            "case {case:?}: expected ListUsers to report {member} as {replacement}, got {listed}"
        );
    }
}

/// A string value an update writes has to satisfy every constraint the member it writes
/// declares — the `@pattern` of that member's shape as much as its `@length` — because an
/// `AttributeValue` is an untyped `document` the request boundary checks nothing about. A
/// value the member's own character class excludes is refused with `ValidationException`
/// and the stored user is left exactly as it was.
///
/// The rows differ along what that rule generalises over: which attribute is written (the
/// user's name, a plain text attribute, a sub-attribute, a member inside an object value,
/// a member inside a list element), which of the two modelled string shapes that member
/// targets, and which character puts the value outside that shape's class — a control
/// character neither class admits, a space character neither class lists, and the ordinary
/// whitespace only the sensitive text class admits.
#[tokio::test]
async fn a_value_the_members_modelled_pattern_excludes_is_refused() {
    let router = emulator();
    let case = "pattern-checked attribute values";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;
    update(&router, &user, set("displayName", json!("Ada Lovelace")), case).await;
    let before = describe(&router, &user, case).await;

    // (case, the Operations list)
    let rows: Vec<(&str, Value)> = vec![
        // `UserName`'s class admits no whitespace at all, so each of the space characters
        // the sensitive text class does admit is outside it.
        (
            "a user name carrying a space",
            set("userName", json!("ada lovelace")),
        ),
        (
            "a user name carrying a no-break space",
            set("userName", json!(format!("ada{NO_BREAK_SPACE}lovelace"))),
        ),
        (
            "a user name carrying an ideographic space",
            set("userName", json!(format!("ada{IDEOGRAPHIC_SPACE}lovelace"))),
        ),
        (
            "a user name carrying a tab",
            set("userName", json!("ada\tlovelace")),
        ),
        (
            "a user name carrying a control character",
            set("userName", json!(format!("ada{BELL}lovelace"))),
        ),
        // The sensitive text class admits those spaces and still excludes control
        // characters and every other space character.
        (
            "a display name carrying a control character",
            set("displayName", json!(format!("Ada{BELL}Lovelace"))),
        ),
        (
            "a title carrying a space character the class omits",
            set("title", json!(format!("Countess{EN_QUAD}of Lovelace"))),
        ),
        (
            "a nick name carrying a control character",
            set("nickName", json!(format!("{BELL}Ada"))),
        ),
        (
            "a birthdate carrying a space character the class omits",
            set("birthdate", json!(format!("1815{EN_QUAD}12-10"))),
        ),
        // A sub-attribute of the name, written through its own path and through the whole
        // object, is the same member either way.
        (
            "a name sub-attribute carrying a control character",
            set("name.givenName", json!(format!("Ada{BELL}"))),
        ),
        (
            "a name object member carrying a control character",
            set("name", json!({ "GivenName": format!("Ada{BELL}"), "FamilyName": "Lovelace" })),
        ),
        (
            "a name object member carrying a space character the class omits",
            set("name", json!({ "Formatted": format!("Ada{EN_QUAD}Lovelace") })),
        ),
        // The members inside a list element target the same sensitive text shape.
        (
            "an email value carrying a control character",
            set("emails", json!([{ "Value": format!("ada{BELL}@example.invalid") }])),
        ),
        (
            "an email type carrying a space character the class omits",
            set(
                "emails",
                json!([{ "Value": "ada@example.invalid", "Type": format!("w{EN_QUAD}rk") }]),
            ),
        ),
        (
            "a phone number value carrying a control character",
            set("phoneNumbers", json!([{ "Value": format!("+1 (555) 0100{BELL}") }])),
        ),
        (
            "an address locality carrying a control character",
            set("addresses", json!([{ "Locality": format!("Lond{BELL}n") }])),
        ),
        (
            "a role type carrying a space character the class omits",
            set("roles", json!([{ "Value": "Researcher", "Type": format!("w{EN_QUAD}rk") }])),
        ),
        (
            "a photo value carrying a control character",
            set("photos", json!([{ "Value": format!("https://example.invalid/{BELL}.png") }])),
        ),
        (
            "a second photo whose value carries a control character",
            set(
                "photos",
                json!([
                    { "Value": "https://example.invalid/1.png" },
                    { "Value": format!("https://example.invalid/2{BELL}.png") },
                ]),
            ),
        ),
        // An operation this service can apply, followed by one it cannot: nothing is
        // written.
        (
            "a valid operation followed by one outside the class",
            json!([
                { "AttributePath": "nickName", "AttributeValue": "Ada" },
                { "AttributePath": "userName", "AttributeValue": "ada lovelace" },
            ]),
        ),
    ];

    for (row, operations) in &rows {
        let refusal = refused(
            &router,
            "UpdateUser",
            json!({ "IdentityStoreId": STORE, "UserId": user, "Operations": operations }),
            400,
            "ValidationException",
            row,
        )
        .await;
        let message = error_message(&refusal);
        assert!(
            message.contains("failed to satisfy constraint"),
            "case {row:?}: expected a constraint clause, got {message:?}"
        );
        let after = describe(&router, &user, row).await;
        assert_eq!(
            after, before,
            "case {row:?}: expected a refused update to leave the user unchanged"
        );
    }
}

/// The same classes from the other side: the check applied is the MODEL's class and not a
/// narrower one, so every character class the member's pattern names is stored and reported
/// back unchanged.
///
/// The rows differ along which attribute is written, which shape it targets, and which part
/// of that shape's class the value exercises: the five classes `UserName` names, and the
/// whitespace the sensitive text shape adds — tab, newline, carriage return and all three
/// space characters it lists.
#[tokio::test]
async fn every_character_the_members_modelled_pattern_admits_is_stored() {
    let router = emulator();
    // A `UserName` drawn from each class the modelled pattern names: a letter (`\p{L}`), a
    // combining mark (`\p{M}`), a currency symbol (`\p{S}`), a digit (`\p{N}`) and
    // punctuation (`\p{P}`).
    let classes = "Ada\u{301}$1-.".to_string();
    // Every whitespace character the sensitive text class lists, at once.
    let spaces = format!("Ada\tB\nC\rD E{NO_BREAK_SPACE}F{IDEOGRAPHIC_SPACE}G");

    // (case, AttributePath, AttributeValue, the DescribeUser member it lands in, what that
    // member must then carry)
    let rows: Vec<(&str, &str, Value, &str, Value)> = vec![
        (
            "a user name of every class its pattern names",
            "userName",
            json!(classes),
            "UserName",
            json!(classes),
        ),
        (
            "a display name carrying every space character its class lists",
            "displayName",
            json!(spaces),
            "DisplayName",
            json!(spaces),
        ),
        (
            "a title carrying the two spaces the model spells out",
            "title",
            json!(format!("Countess{NO_BREAK_SPACE}of{IDEOGRAPHIC_SPACE}Lovelace")),
            "Title",
            json!(format!("Countess{NO_BREAK_SPACE}of{IDEOGRAPHIC_SPACE}Lovelace")),
        ),
        (
            "a name sub-attribute carrying a no-break space",
            "name.formatted",
            json!(format!("Ada{NO_BREAK_SPACE}Lovelace")),
            "Name",
            json!({ "Formatted": format!("Ada{NO_BREAK_SPACE}Lovelace") }),
        ),
        (
            "an email entry whose members carry a tab and a newline",
            "emails",
            json!([{ "Value": "ada@example.invalid", "Type": "work\tand\nhome" }]),
            "Emails",
            json!([{ "Value": "ada@example.invalid", "Type": "work\tand\nhome" }]),
        ),
    ];

    for (index, (case, path, value, member, expected)) in rows.iter().enumerate() {
        let created_name = user_name(case, index);
        let user = create_user(&router, json!({ "UserName": created_name }), case).await;
        update(&router, &user, set(path, value.clone()), case).await;
        let described = describe(&router, &user, case).await;
        assert_member(&described, member, expected, case);
    }
}

/// One member, one value set: a value `CreateUser` refuses for one of its string members is
/// refused by the `UpdateUser` that writes that same member, and with the SAME clause — the
/// length bound and the character class belong to the member, not to the operation that
/// writes it.
///
/// The rows differ along which member is written, which of the two modelled shapes it
/// targets, and which constraint of that shape the value fails: the character class, the
/// length maximum and the length minimum.
#[tokio::test]
async fn an_update_refuses_a_value_the_create_of_the_same_member_refuses() {
    let router = emulator();
    // (case, the CreateUser member, the AttributePath an UpdateUser names it by, value)
    let rows: Vec<(&str, &str, &str, String)> = vec![
        (
            "a user name carrying a space",
            "UserName",
            "userName",
            "ada lovelace".to_string(),
        ),
        (
            "a user name carrying a control character",
            "UserName",
            "userName",
            format!("ada{BELL}"),
        ),
        (
            "a display name carrying a control character",
            "DisplayName",
            "displayName",
            format!("Ada{BELL}Lovelace"),
        ),
        (
            "a title carrying a space character the class omits",
            "Title",
            "title",
            format!("Countess{EN_QUAD}"),
        ),
        (
            "a user name one past the modelled maximum length",
            "UserName",
            "userName",
            text('u', USER_NAME_MAX_LEN + 1),
        ),
        (
            "a display name one past the modelled maximum length",
            "DisplayName",
            "displayName",
            text('a', TEXT_MAX_LEN + 1),
        ),
        (
            "a display name below the modelled minimum length",
            "DisplayName",
            "displayName",
            String::new(),
        ),
    ];

    for (index, (case, member, path, value)) in rows.iter().enumerate() {
        let user = create_user(&router, json!({ "UserName": user_name(case, index) }), case).await;
        let before = describe(&router, &user, case).await;

        // The create side: the same value at the same member, refused at the request
        // boundary because a create carries it in a modelled string member.
        let mut create = json!({
            "IdentityStoreId": STORE,
            "UserName": user_name(case, index + rows.len()),
        });
        create[*member] = json!(value);
        let created = refused(&router, "CreateUser", create, 400, "ValidationException", case).await;

        let updated = refused(
            &router,
            "UpdateUser",
            json!({
                "IdentityStoreId": STORE,
                "UserId": user,
                "Operations": set(path, json!(value)),
            }),
            400,
            "ValidationException",
            case,
        )
        .await;

        let (on_create, on_update) = (error_message(&created), error_message(&updated));
        assert_eq!(
            on_update, on_create,
            "case {case:?}: expected the update to be refused as the create is, \
             with {on_create:?}, got {on_update:?}"
        );
        // Every one of these members is `@sensitive`, so neither refusal echoes what was
        // sent.
        assert!(
            value.is_empty() || !on_update.contains(value.as_str()),
            "case {case:?}: expected no fragment of the rejected value in {on_update:?}"
        );
        let after = describe(&router, &user, case).await;
        assert_eq!(
            after, before,
            "case {case:?}: expected the refused update to leave the user unchanged"
        );
    }
}

/// The value the row before this one's row set, so a refused call has something to have
/// left alone.
const BEFORE_THE_ROW: &str = "the display name before the row";

/// What a row that is applied sets.
const THE_ROWS_OWN_VALUE: &str = "the display name the row itself set";

/// Create a user and update it once, so it has a current revision and a stale one.
/// Returns its id and the revision it is now at.
async fn user_at_its_second_revision(
    router: &MultiServiceRouter,
    case: &str,
) -> (String, u64) {
    let user = create_user(router, json!({ "UserName": user_name(case, 0) }), case).await;
    let (settled, _) = update(router, &user, set("displayName", json!(BEFORE_THE_ROW)), case).await;
    let current: u64 = settled
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: expected a decimal revision, got {settled:?}"));
    (user, current)
}

/// An `UpdateUser` precondition names the NUMBER its value spells, not one spelling of
/// it.
///
/// The rows differ along the value sent for one and the same user at one and the same
/// revision: the current revision in three spellings (bare, with a leading zero, and
/// zero-padded to the modelled maximum length), no value at all, and five numbers that
/// are not the current revision, including both published length bounds.
#[tokio::test]
async fn an_update_applies_only_when_the_revision_value_names_the_current_revision() {
    for (case, precondition) in PRECONDITION_ROWS {
        let router = emulator();
        let (user, current) = user_at_its_second_revision(&router, case).await;

        let mut request = json!({
            "IdentityStoreId": STORE,
            "UserId": user.clone(),
            "Operations": set("displayName", json!(THE_ROWS_OWN_VALUE)),
        });
        if let Some(member) = precondition.member(current) {
            request["Revision"] = json!(member);
        }

        if precondition.holds() {
            let updated = ok(&router, "UpdateUser", request, case).await;
            let revision = string(&updated, "Revision", case);
            assert_eq!(
                revision,
                (current + 1).to_string(),
                "case {case:?}: expected the applied update to report revision {}, got {revision:?}",
                current + 1
            );
            let described = describe(&router, &user, case).await;
            assert_member(&described, "DisplayName", &json!(THE_ROWS_OWN_VALUE), case);
            let stored = string(&described, "Revision", case);
            assert_eq!(
                stored, revision,
                "case {case:?}: expected DescribeUser to report revision {revision:?}, \
                 got {stored:?}"
            );
        } else {
            refused(
                &router,
                "UpdateUser",
                request,
                409,
                "ConflictException",
                case,
            )
            .await;
            // A refused update is not a write: the attribute and the revision are the
            // ones the user already had.
            let described = describe(&router, &user, case).await;
            assert_member(&described, "DisplayName", &json!(BEFORE_THE_ROW), case);
            let stored = string(&described, "Revision", case);
            assert_eq!(
                stored,
                current.to_string(),
                "case {case:?}: expected the user to stay at revision {current}, got {stored:?}"
            );
        }
    }
}

/// One `Revision` value held against one user gets one answer whichever operation takes
/// it: `UpdateUser` and `DeleteUser` document the same member with the same meaning, so
/// a value the delete accepts the update applies, and a value the delete refuses the
/// update refuses.
#[tokio::test]
async fn the_update_and_the_delete_read_one_revision_value_the_same_way() {
    for (case, precondition) in PRECONDITION_ROWS {
        if matches!(precondition, Precondition::Absent) {
            // The unconditional row carries no value to agree about.
            continue;
        }
        let router = emulator();
        let (user, current) = user_at_its_second_revision(&router, case).await;
        let member = precondition
            .member(current)
            .expect("every row but the absent one sends a value");

        let update_request = json!({
            "IdentityStoreId": STORE,
            "UserId": user.clone(),
            "Revision": member.clone(),
            "Operations": set("displayName", json!(THE_ROWS_OWN_VALUE)),
        });
        let delete_request = json!({
            "IdentityStoreId": STORE,
            "UserId": user.clone(),
            "Revision": member.clone(),
        });

        if precondition.holds() {
            ok(&router, "UpdateUser", update_request, case).await;
            // The applied update moved the revision on, so the same value no longer
            // names the user's revision — the delete of a user at `current + 1` takes
            // the same spelling of THAT revision.
            let next = precondition
                .member(current + 1)
                .expect("every row but the absent one sends a value");
            ok(
                &router,
                "DeleteUser",
                json!({ "IdentityStoreId": STORE, "UserId": user.clone(), "Revision": next }),
                case,
            )
            .await;
            let (status, _, body) = call(
                &router,
                "DescribeUser",
                json!({ "IdentityStoreId": STORE, "UserId": user.clone() }),
            )
            .await;
            assert_eq!(
                status, NOT_FOUND,
                "case {case:?}: expected the deleted user to be gone, got {status} with {body}"
            );
        } else {
            refused(
                &router,
                "UpdateUser",
                update_request,
                409,
                "ConflictException",
                case,
            )
            .await;
            refused(
                &router,
                "DeleteUser",
                delete_request,
                409,
                "ConflictException",
                case,
            )
            .await;
            let described = describe(&router, &user, case).await;
            let stored = string(&described, "Revision", case);
            assert_eq!(
                stored,
                current.to_string(),
                "case {case:?}: expected both refusals to leave the user at revision \
                 {current}, got {stored:?}"
            );
        }
    }
}

/// Who the store's `UserName` index records as the holder of the name a write gives up,
/// at the moment that write is made.
#[derive(Clone, Copy, Debug)]
enum Holder {
    /// The user making the write: the state every sequence of API calls leaves behind.
    TheWritingUser,
    /// Another user of the same identity store — a claim this write must leave alone.
    AnotherUser,
    /// Nobody: the index records no holder for that name.
    Nobody,
}

/// How a user gives its `UserName` up. Three writes, one rule: each releases the claim
/// the writing user holds on the name it had.
#[derive(Clone, Copy, Debug)]
enum Release {
    /// `UpdateUser` sets `userName` to a name nothing holds.
    RenamedTo(&'static str),
    /// `UpdateUser` removes the `userName` attribute altogether.
    NameRemoved,
    /// `DeleteUser` removes the user, and with it the name it held.
    UserDeleted,
}

/// Which user the identity store resolves `user_name` to, as `GetUserId` answers it over
/// the wire: the store's `UserName` index is what that lookup reads, so this is the
/// claim as a client can see it. `None` when the store resolves no user by the name.
async fn holder_of_user_name(
    router: &MultiServiceRouter,
    user_name: &str,
    case: &str,
) -> Option<String> {
    let (status, code, body) = call(
        router,
        "GetUserId",
        json!({
            "IdentityStoreId": STORE,
            "AlternateIdentifier": {
                "UniqueAttribute": {
                    "AttributePath": "userName",
                    "AttributeValue": user_name,
                },
            },
        }),
    )
    .await;
    match status {
        200 => Some(string(&body, "UserId", case)),
        NOT_FOUND => {
            assert!(
                code.ends_with("ResourceNotFoundException"),
                "case {case:?}: expected a name no user holds to answer \
                 ResourceNotFoundException, got {code:?} with {body}"
            );
            None
        }
        other => panic!(
            "case {case:?}: expected GetUserId to answer 200 or {NOT_FOUND}, \
             got {other} {code} with {body}"
        ),
    }
}

/// A router that keeps a handle on the engine it was built on.
///
/// [`crate::harness::emulator`] hands out none on purpose, and every other case in this
/// file drives the service through its front door alone. The table below needs ONE
/// precondition no sequence of API calls produces — a `UserName` index entry recording a
/// user other than the one that holds the name — which is exactly the state a claim
/// release has to defend against, so it is seeded through this service's own public
/// state module and everything asserted afterwards goes over the wire.
fn emulator_keeping_its_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(identitystore::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// Record `holder` as the holder of the store's claim on `user_name`, or drop the claim
/// when `holder` is `None`.
fn record_user_name_holder(
    engine: &engine::InMemoryEngine,
    user_name: &str,
    holder: Option<&str>,
    case: &str,
) {
    let state = identitystore::state::service_state(engine)
        .unwrap_or_else(|| panic!("case {case:?}: the engine holds this service's state"));
    let mut state = state.lock();
    let store = state
        .resolve_recorded_store_mut(STORE)
        .unwrap_or_else(|| panic!("case {case:?}: the store has a record once a user exists"));
    match holder {
        Some(holder) => {
            store
                .user_name_index
                .insert(user_name.to_string(), holder.to_string());
        }
        None => {
            store.user_name_index.remove(user_name);
        }
    }
}

/// A write that gives a `UserName` up releases the claim the WRITING user holds on it
/// and never another user's: the index entry is dropped only while it still records that
/// user as the name's holder, so a store can never end up with two users holding one
/// name — nor with a name nothing holds while a user still stores it.
///
/// The rows differ along what that rule generalises over: which write gives the name up
/// (a rename, a removal of the attribute, a delete of the user) and who the index
/// records as the released name's holder when it does (the writing user, another user of
/// the same store, nobody).
#[tokio::test]
async fn a_released_user_name_claim_is_only_ever_this_users_own() {
    let releases = [
        ("renamed", Release::RenamedTo("renamed-ada-lovelace")),
        // A second rename row whose new name is of another character class: the modelled
        // `UserName` pattern admits letters, marks, symbols, numbers and punctuation
        // (`smithy_query(query="shape",shape="UserName")`).
        (
            "renamed to digits and punctuation",
            Release::RenamedTo("0123456789.!-renamed"),
        ),
        ("the name removed", Release::NameRemoved),
        ("the user deleted", Release::UserDeleted),
    ];
    let holders = [
        ("this user holds the claim", Holder::TheWritingUser),
        ("another user holds the claim", Holder::AnotherUser),
        ("nobody holds the claim", Holder::Nobody),
    ];

    for (release_case, release) in releases {
        for (holder_case, holder) in holders {
            let case = format!("{release_case}, {holder_case}");
            let (router, engine) = emulator_keeping_its_engine();
            let held = user_name(&case, 0);
            // The user that gives the name up, and a second user of the same store
            // created WITHOUT a `UserName`, so it claims nothing of its own.
            let writer = create_user(&router, json!({ "UserName": held }), &case).await;
            let other = create_user(&router, json!({ "DisplayName": "Charles" }), &case).await;

            match holder {
                Holder::TheWritingUser => {}
                Holder::AnotherUser => {
                    record_user_name_holder(&engine, &held, Some(&other), &case);
                }
                Holder::Nobody => record_user_name_holder(&engine, &held, None, &case),
            }

            match release {
                Release::RenamedTo(renamed) => {
                    update(&router, &writer, set("userName", json!(renamed)), &case).await;
                    assert_member(
                        &describe(&router, &writer, &case).await,
                        "UserName",
                        &json!(renamed),
                        &case,
                    );
                    // The claim the rename TAKES is keyed by the user's own id, so the
                    // new name resolves to the user that now holds it.
                    assert_eq!(
                        holder_of_user_name(&router, renamed, &case).await.as_deref(),
                        Some(writer.as_str()),
                        "case {case:?}: expected the new name to resolve to the renamed user"
                    );
                }
                Release::NameRemoved => {
                    update(
                        &router,
                        &writer,
                        json!([{ "AttributePath": "userName" }]),
                        &case,
                    )
                    .await;
                    assert_absent(&describe(&router, &writer, &case).await, "UserName", &case);
                }
                Release::UserDeleted => {
                    ok(
                        &router,
                        "DeleteUser",
                        json!({ "IdentityStoreId": STORE, "UserId": writer.clone() }),
                        &case,
                    )
                    .await;
                }
            }

            // The claim on the released name: another user's survives the write, and the
            // writing user's own is freed by it.
            let resolved = holder_of_user_name(&router, &held, &case).await;
            let expected = match holder {
                Holder::AnotherUser => Some(other.clone()),
                Holder::TheWritingUser | Holder::Nobody => None,
            };
            assert_eq!(
                resolved, expected,
                "case {case:?}: expected the released name to resolve to {expected:?}, \
                 got {resolved:?}"
            );

            // And the claim is what a later create is held to: a name still claimed
            // conflicts, a name truly released can be taken.
            let request = json!({ "IdentityStoreId": STORE, "UserName": held });
            if expected.is_some() {
                let refusal =
                    refused(&router, "CreateUser", request, 409, "ConflictException", &case).await;
                assert_eq!(
                    refusal.get("Reason").and_then(Value::as_str),
                    Some("UNIQUENESS_CONSTRAINT_VIOLATION"),
                    "case {case:?}: expected the modelled ConflictExceptionReason, got {refusal}"
                );
            } else {
                let created = ok(&router, "CreateUser", request, &case).await;
                let taken = string(&created, "UserId", &case);
                assert_eq!(
                    holder_of_user_name(&router, &held, &case).await.as_deref(),
                    Some(taken.as_str()),
                    "case {case:?}: expected the freed name to resolve to the user that took it"
                );
            }
        }
    }
}

/// A well-formed `ResourceId` no create minted: the modelled pattern demands a
/// hexadecimal UUID (`smithy_query(query="shape",shape="ResourceId")`), so a request
/// carrying this one reaches the handler and names no resource once it is there.
const ABSENT_RESOURCE_ID: &str = "a1b2c3d4-5678-90ab-cdef-eeeeeeee1111";

/// What the refusal of one operation this service cannot apply must say.
///
/// The sentence belongs to the reason the operation was refused, so a cell of the table
/// below is only passing if the answer is the OPERATION's refusal rather than some other
/// 400 the request could have earned.
#[derive(Debug, Clone, Copy)]
enum Expected {
    /// The sentence AWS builds from an `AttributePath` an update does not own
    /// (`identitystore::state::unsupported_attribute_path_message`).
    UnsupportedPath(&'static str),
    /// A value-level refusal, which names the attribute path whose value it read.
    PathIsNamed(&'static str),
    /// The reserved-name rule, which states the rule and echoes nothing a caller sent
    /// (`identitystore::state::reserved_identity_name_message`).
    ReservedName,
}

impl Expected {
    /// Assert `message` is the sentence this refusal is worded with.
    fn assert(self, message: &str, case: &str) {
        match self {
            Self::UnsupportedPath(path) => {
                let sentence = identitystore::state::unsupported_attribute_path_message(path);
                assert_eq!(
                    message, sentence,
                    "case {case:?}: expected the refusal of the path {path:?}, got {message:?}"
                );
            }
            Self::PathIsNamed(path) => assert!(
                message.contains(path),
                "case {case:?}: expected a refusal naming {path:?}, got {message:?}"
            ),
            Self::ReservedName => {
                let sentence = identitystore::state::reserved_identity_name_message();
                assert_eq!(
                    message, sentence,
                    "case {case:?}: expected the reserved-name rule, got {message:?}"
                );
            }
        }
    }
}

/// Every `Operations` list that is invalid on the request's own face, with the sentence
/// each is refused with.
///
/// Rows differ along WHY the list cannot be applied: a path no user attribute has, a path
/// into a multi-valued attribute, a path the service mints rather than the caller, the
/// wrong JSON type for the member, a value outside the member's modelled `@length`, a
/// value outside its modelled enum, a name the API reserves, more entries than the
/// member admits, and an invalid operation standing after a valid one.
fn request_only_invalid_operations() -> Vec<(&'static str, Value, Expected)> {
    vec![
        (
            "a path no user attribute has",
            set("nosuchattribute", json!("x")),
            Expected::UnsupportedPath("nosuchattribute"),
        ),
        (
            "a path into a multi-valued attribute",
            set("emails.value", json!("x")),
            Expected::UnsupportedPath("emails.value"),
        ),
        (
            "a path the service mints",
            set("revision", json!("7")),
            Expected::UnsupportedPath("revision"),
        ),
        (
            "a number where a string belongs",
            set("displayName", json!(7)),
            Expected::PathIsNamed("displayName"),
        ),
        (
            "an object where a list belongs",
            set("emails", json!({ "Value": "ada@example.invalid" })),
            Expected::PathIsNamed("emails"),
        ),
        (
            "a string below the modelled minimum length",
            set("displayName", json!("")),
            Expected::PathIsNamed("displayName"),
        ),
        (
            "a string one past the modelled maximum length",
            set("displayName", json!(text('a', TEXT_MAX_LEN + 1))),
            Expected::PathIsNamed("displayName"),
        ),
        (
            "a user status outside the modelled enum",
            set("userStatus", json!("ACTIVE")),
            Expected::PathIsNamed("userStatus"),
        ),
        (
            "four photos where the model admits three",
            set(
                "photos",
                json!([
                    { "Value": "https://example.invalid/1.png" },
                    { "Value": "https://example.invalid/2.png" },
                    { "Value": "https://example.invalid/3.png" },
                    { "Value": "https://example.invalid/4.png" },
                ]),
            ),
            Expected::PathIsNamed("photos"),
        ),
        (
            "a user name this API reserves",
            set("userName", json!(identitystore::state::RESERVED_IDENTITY_NAMES[0])),
            Expected::ReservedName,
        ),
        (
            "an invalid operation after a valid one",
            json!([
                { "AttributePath": "nickName", "AttributeValue": "Ada" },
                { "AttributePath": "whatever", "AttributeValue": "x" },
            ]),
            Expected::UnsupportedPath("whatever"),
        ),
    ]
}

/// An operation this service CAN apply, for the rows that ask what a request answers
/// when only its identifiers are at fault.
fn a_valid_operation() -> Value {
    set("nickName", json!("Ada"))
}

/// One row of the identifier axis: what an `UpdateUser` request names BESIDE its
/// `Operations`.
#[derive(Debug)]
struct IdentifierContext<'a> {
    /// What the row is called in an assertion.
    case: &'a str,
    /// The `IdentityStoreId` the request is addressed to.
    identity_store_id: &'a str,
    /// The `UserId` it names, in either of the forms the modelled pattern admits.
    user_id: &'a str,
    /// The `Revision` precondition it carries, if any.
    precondition: Option<Precondition>,
    /// The status and error code this request answers when its `Operations` are ones the
    /// service CAN apply — `None` for the request that is then applied.
    own_refusal: Option<(u16, &'a str)>,
}

impl IdentifierContext<'_> {
    /// This row's request, carrying `operations`, against a user at revision `current`.
    fn request(&self, operations: &Value, current: u64) -> Value {
        let mut body = json!({
            "IdentityStoreId": self.identity_store_id,
            "UserId": self.user_id,
            "Operations": operations,
        });
        if let Some(value) = self.precondition.and_then(|row| row.member(current)) {
            body["Revision"] = json!(value);
        }
        body
    }
}

/// An operation list this service cannot apply is refused from the REQUEST ALONE, before
/// any identifier of that request is resolved against state.
///
/// The rule: a refusal that follows from the request by itself — an `AttributePath` this
/// service does not own, or an `AttributeValue` the written member's modelled shape does
/// not admit — is resolved before any state is read, so it is answered as the
/// `ValidationException` it earns whether or not the identity store, the user and the
/// `Revision` precondition the same request names resolve.
///
/// The table's two axes are WHY the operation cannot be applied
/// ([`request_only_invalid_operations`]) and WHAT the rest of the request names: the
/// stored user, a user id the store does not hold, that id in ARN form, a store of
/// another account, a `Revision` the user is not at and the longest one the model admits,
/// and a request wrong in every one of those ways at once. Each identifier axis is first
/// shown to earn its OWN refusal when the operations are valid, so no cell passes because
/// everything answers the same error.
#[tokio::test]
async fn an_operation_this_service_cannot_apply_is_refused_before_any_identifier_resolves() {
    let router = emulator();
    let case = "request-only refusals";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;
    // One applied update, so the user has a revision it is no longer at for the stale
    // precondition rows to name.
    let (revision, _) = update(&router, &user, set("displayName", json!("Ada Lovelace")), case).await;
    let current: u64 = revision
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: expected a decimal revision, got {revision:?}"));
    let before = describe(&router, &user, case).await;
    let absent_arn = format!("arn:aws:identitystore:::user/{ABSENT_RESOURCE_ID}");

    // What the rest of the request names beside its `Operations`.
    let contexts: Vec<IdentifierContext> = vec![
        IdentifierContext {
            case: "the stored user and no precondition",
            identity_store_id: STORE,
            user_id: &user,
            precondition: None,
            own_refusal: None,
        },
        IdentifierContext {
            case: "a user id the store does not hold",
            identity_store_id: STORE,
            user_id: ABSENT_RESOURCE_ID,
            precondition: None,
            own_refusal: Some((NOT_FOUND, "ResourceNotFoundException")),
        },
        IdentifierContext {
            case: "that user id in ARN form",
            identity_store_id: STORE,
            user_id: &absent_arn,
            precondition: None,
            own_refusal: Some((NOT_FOUND, "ResourceNotFoundException")),
        },
        IdentifierContext {
            case: "a store of another account",
            identity_store_id: MISSING_STORE,
            user_id: &user,
            precondition: None,
            own_refusal: Some((NOT_FOUND, "ResourceNotFoundException")),
        },
        IdentifierContext {
            case: "a revision the user is not at",
            identity_store_id: STORE,
            user_id: &user,
            precondition: Some(Precondition::Stale),
            own_refusal: Some((409, "ConflictException")),
        },
        IdentifierContext {
            case: "the longest revision the model admits",
            identity_store_id: STORE,
            user_id: &user,
            precondition: Some(Precondition::LongestAllowed),
            own_refusal: Some((409, "ConflictException")),
        },
        IdentifierContext {
            case: "a missing store, a missing user and a stale revision at once",
            identity_store_id: MISSING_STORE,
            user_id: ABSENT_RESOURCE_ID,
            precondition: Some(Precondition::Stale),
            own_refusal: Some((NOT_FOUND, "ResourceNotFoundException")),
        },
    ];

    // Each identifier axis earns its own refusal when the operations are valid: that is
    // the answer the rule REPLACES when the request is invalid on its own face.
    for context in &contexts {
        let Some((status, error)) = context.own_refusal else {
            continue;
        };
        let case = format!("{}, with an operation the service can apply", context.case);
        refused(
            &router,
            "UpdateUser",
            context.request(&a_valid_operation(), current),
            status,
            error,
            &case,
        )
        .await;
    }

    // The rule: whatever the identifiers name, the operation's own refusal is the answer.
    for context in &contexts {
        for (operations_case, operations, expected) in request_only_invalid_operations() {
            let case = format!("{operations_case}, against {}", context.case);
            let refusal = refused(
                &router,
                "UpdateUser",
                context.request(&operations, current),
                400,
                "ValidationException",
                &case,
            )
            .await;
            expected.assert(&error_message(&refusal), &case);
        }
    }

    // Nothing was written by any of it: neither the attributes nor the revision moved.
    let after = describe(&router, &user, case).await;
    assert_eq!(
        after, before,
        "case {case:?}: expected every refused update to leave the user unchanged"
    );
}

/// The two operations that take the IDENTICAL `AttributeOperation` input answer one
/// request-only refusal the same way.
///
/// The rule: the refusal an `AttributePath` neither resource owns earns is resolved from
/// the request alone, so `UpdateUser` and `UpdateGroup` both answer it — with the one
/// sentence AWS builds from the requested path — against an id no create minted.
#[tokio::test]
async fn both_update_operations_refuse_an_unowned_path_against_an_id_no_create_minted() {
    let router = emulator();
    // Paths NEITHER a user nor a group has: an attribute of no resource, a path into a
    // multi-valued attribute, the service-minted revision and the provider-issued
    // external ids.
    for path in [
        "nosuchattribute",
        "emails.value",
        "revision",
        "externalIds",
    ] {
        let mut messages = Vec::new();
        for (operation, identifier_member) in
            [("UpdateUser", "UserId"), ("UpdateGroup", "GroupId")]
        {
            let case = format!("{path} against {operation}");
            let mut body = json!({
                "IdentityStoreId": STORE,
                "Operations": [{ "AttributePath": path, "AttributeValue": "x" }],
            });
            body[identifier_member] = json!(ABSENT_RESOURCE_ID);
            let refusal =
                refused(&router, operation, body, 400, "ValidationException", &case).await;
            messages.push(error_message(&refusal));
        }
        let sentence = identitystore::state::unsupported_attribute_path_message(path);
        for message in &messages {
            assert_eq!(
                *message, sentence,
                "case {path:?}: expected both updates to refuse the path alike, got {message:?}"
            );
        }
    }
}

/// The sentence a request designating more than one of a user's photos primary is
/// refused with: the rule as the model states it on the sub-attribute that makes the
/// designation — "Only one photo can be designated as primary per user"
/// (`smithy_query(query="shape",shape="Photo")`, member `Primary`).
const ONE_PRIMARY_PHOTO: &str = "Only one photo can be designated as primary per user";

/// A photo entry for one row: `Photo$Value` is the shape's only required member, so each
/// entry carries one, and `primary` says which `Primary` sub-attribute it sends — `None`
/// for an entry that names none at all.
fn photo(index: usize, primary: Option<bool>) -> Value {
    let mut entry = json!({ "Value": format!("https://example.invalid/{index}.png") });
    if let Some(primary) = primary {
        entry["Primary"] = json!(primary);
    }
    entry
}

/// The photo lists a request may NOT store: more than one entry designating itself the
/// user's primary photo.
///
/// The rows differ along what the rule generalises over — how many entries the list
/// carries (two and three, the modelled maximum), WHICH of them designate primary
/// (adjacent, the first and the last, every one), and whether a non-primary entry sits
/// between them (absent `Primary` and an explicit `false`).
fn more_than_one_primary_photo() -> Vec<(&'static str, Value)> {
    vec![
        (
            "two photos, both designating primary",
            json!([photo(1, Some(true)), photo(2, Some(true))]),
        ),
        (
            "three photos, the first and the last designating primary",
            json!([photo(1, Some(true)), photo(2, None), photo(3, Some(true))]),
        ),
        (
            "three photos, the first two designating primary",
            json!([photo(1, Some(true)), photo(2, Some(true)), photo(3, None)]),
        ),
        (
            "three photos, all designating primary",
            json!([
                photo(1, Some(true)),
                photo(2, Some(true)),
                photo(3, Some(true))
            ]),
        ),
        (
            "two primaries with an explicitly non-primary photo between them",
            json!([
                photo(1, Some(true)),
                photo(2, Some(false)),
                photo(3, Some(true))
            ]),
        ),
    ]
}

/// The photo lists a request MAY store: at most one entry designates primary.
///
/// The rows span the other side of the same bound — exactly one designation, none at
/// all, and every entry explicitly not primary — over one, two and three entries.
fn at_most_one_primary_photo() -> Vec<(&'static str, Value)> {
    vec![
        (
            "one photo designating primary",
            json!([photo(1, Some(true))]),
        ),
        (
            "three photos, exactly one designating primary",
            json!([photo(1, Some(true)), photo(2, None), photo(3, None)]),
        ),
        (
            "three photos, the last designating primary",
            json!([photo(1, None), photo(2, Some(false)), photo(3, Some(true))]),
        ),
        (
            "three photos, none designating primary",
            json!([photo(1, None), photo(2, None), photo(3, None)]),
        ),
        (
            "two photos, each explicitly not primary",
            json!([photo(1, Some(false)), photo(2, Some(false))]),
        ),
    ]
}

/// At most ONE entry of a multi-valued attribute of a user designates itself the primary
/// one, at BOTH doors that write such an attribute: `UpdateUser`'s `photos` operation and
/// `CreateUser$Photos`.
///
/// The rule: the entries of one multi-valued attribute of a user designate at most one
/// primary, so a request supplying two is refused with `ValidationException` and stores
/// nothing, while a list designating one or none is stored and reported. `Photos` is the
/// attribute the rows are driven over because it is the only one the model lets carry
/// more than one entry (`length 1..3`; the others are `length 1..1`), and those
/// single-entry attributes are driven too — one primary each, which is still accepted.
#[tokio::test]
async fn a_multi_valued_attribute_designates_at_most_one_primary_entry() {
    let router = emulator();
    let case = "one primary per attribute";

    // The update door, against a user that already holds a photo of its own, so a
    // refused update is shown to have changed nothing.
    let held = json!([{ "Value": "https://example.invalid/held.png", "Primary": true }]);
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;
    update(&router, &user, set("photos", held.clone()), case).await;
    let before = describe(&router, &user, case).await;

    for (row, photos) in &more_than_one_primary_photo() {
        let refusal = refused(
            &router,
            "UpdateUser",
            json!({
                "IdentityStoreId": STORE,
                "UserId": user,
                "Operations": set("photos", photos.clone()),
            }),
            400,
            "ValidationException",
            row,
        )
        .await;
        let message = error_message(&refusal);
        assert_eq!(
            message, ONE_PRIMARY_PHOTO,
            "case {row:?}: expected the refusal to state the rule, got {message:?}"
        );
        let after = describe(&router, &user, row).await;
        assert_eq!(
            after, before,
            "case {row:?}: expected a refused update to leave the user unchanged"
        );
    }

    // The members inside an `AttributeValue` are matched without regard to case, so a
    // designation spelled `primary` is the same designation and is counted as one.
    let lower_case = refused(
        &router,
        "UpdateUser",
        json!({
            "IdentityStoreId": STORE,
            "UserId": user,
            "Operations": set(
                "photos",
                json!([
                    { "value": "https://example.invalid/1.png", "primary": true },
                    { "value": "https://example.invalid/2.png", "primary": true },
                ]),
            ),
        }),
        400,
        "ValidationException",
        case,
    )
    .await;
    assert_eq!(
        error_message(&lower_case),
        ONE_PRIMARY_PHOTO,
        "case {case:?}: expected a lower-cased Primary to designate a primary photo too"
    );

    // The create door refuses the same lists — and stores nothing: the `UserName` the
    // refused create would have claimed is still free, so a later create takes it.
    for (index, (row, photos)) in more_than_one_primary_photo().iter().enumerate() {
        let claimed = user_name(row, index);
        let refusal = refused(
            &router,
            "CreateUser",
            json!({
                "IdentityStoreId": STORE,
                "UserName": claimed.clone(),
                "Photos": photos.clone(),
            }),
            400,
            "ValidationException",
            row,
        )
        .await;
        let message = error_message(&refusal);
        assert_eq!(
            message, ONE_PRIMARY_PHOTO,
            "case {row:?}: expected the create door to state the same rule, got {message:?}"
        );
        let created = create_user(&router, json!({ "UserName": claimed }), row).await;
        assert_absent(&describe(&router, &created, row).await, "Photos", row);
    }

    // A list designating at most one primary is stored by both doors and reported as it
    // was sent.
    for (index, (row, photos)) in at_most_one_primary_photo().iter().enumerate() {
        let updated = create_user(
            &router,
            json!({ "UserName": user_name(row, 100 + index) }),
            row,
        )
        .await;
        update(&router, &updated, set("photos", photos.clone()), row).await;
        assert_member(
            &describe(&router, &updated, row).await,
            "Photos",
            photos,
            row,
        );

        let created = create_user(
            &router,
            json!({ "UserName": user_name(row, 200 + index), "Photos": photos.clone() }),
            row,
        )
        .await;
        assert_member(
            &describe(&router, &created, row).await,
            "Photos",
            photos,
            row,
        );
    }

    // Every other multi-valued attribute of a user is modelled `length 1..1`, so one
    // designation is the most it can carry — and that one is still stored by both doors.
    // (case, the AttributePath, the member DescribeUser reports it as, the entries)
    let single_entry: Vec<(&str, &str, &str, Value)> = vec![
        (
            "one primary email address",
            "emails",
            "Emails",
            json!([{ "Value": "ada@example.invalid", "Primary": true }]),
        ),
        (
            "one primary phone number",
            "phoneNumbers",
            "PhoneNumbers",
            json!([{ "Value": "+1 (555) 0100", "Primary": true }]),
        ),
        (
            "one primary address",
            "addresses",
            "Addresses",
            json!([{ "Locality": "London", "Primary": true }]),
        ),
        (
            "one primary role",
            "roles",
            "Roles",
            json!([{ "Value": "Researcher", "Primary": true }]),
        ),
    ];
    for (index, (row, path, member, entries)) in single_entry.iter().enumerate() {
        let updated = create_user(
            &router,
            json!({ "UserName": user_name(row, 300 + index) }),
            row,
        )
        .await;
        update(&router, &updated, set(path, entries.clone()), row).await;
        assert_member(
            &describe(&router, &updated, row).await,
            member,
            entries,
            row,
        );

        let mut body = json!({ "UserName": user_name(row, 400 + index) });
        body[member] = entries.clone();
        let created = create_user(&router, body, row).await;
        assert_member(
            &describe(&router, &created, row).await,
            member,
            entries,
            row,
        );
    }
}

// ---------------------------------------------------------------------------
// `User$Extensions`, the map member of the modelled `User` that
// `UpdateUserRequest$Operations` points at ("for more information on the attributes that
// can be added, replaced, or removed, see User"). Two `AttributePath` forms name it and
// the modelled pattern admits both: `extensions` names the WHOLE map, and the
// three-colon form names ONE entry by its `ExtensionName`.
// ---------------------------------------------------------------------------

/// The extension name the model's own `Extensions` doc calls the supported one
/// (`smithy_query(query="doc",shape="CreateUserRequest",member="Extensions")`).
const ENTERPRISE: &str = "aws:identitystore:enterprise";

/// A second name the modelled `ExtensionName` pattern admits
/// (`^aws:identitystore:[a-z]{1,20}$`,
/// `smithy_query(query="shape",shape="ExtensionName")`), so a case can tell the entry an
/// operation named from the entries it did not. It is not a name the report behind these
/// cases cited.
const DIRECTORY: &str = "aws:identitystore:directory";

/// The lower bound of the part the modelled `ExtensionName` pattern leaves free:
/// `[a-z]{1,20}`.
const EXTENSION_SUFFIX_MIN_LEN: usize = 1;

/// The upper bound of that same free part.
const EXTENSION_SUFFIX_MAX_LEN: usize = 20;

/// The most extensions one user carries: `User$Extensions` is modelled `length 1..10`,
/// as is `CreateUserRequest$Extensions`.
const MAX_EXTENSIONS: usize = 10;

/// An extension name whose free part is `len` letters.
fn extension_name_of(len: usize) -> String {
    format!("aws:identitystore:{}", text('e', len))
}

/// `count` distinct extension names: the free part is one letter, which the modelled
/// pattern admits.
fn extension_names(count: usize) -> Vec<String> {
    ('a'..='z')
        .take(count)
        .map(|letter| format!("aws:identitystore:{letter}"))
        .collect()
}

/// The `Extensions` map a case expects or sends, keyed by extension name.
fn extensions(entries: &[(&str, Value)]) -> Value {
    Value::Object(
        entries
            .iter()
            .map(|(name, data)| ((*name).to_string(), data.clone()))
            .collect(),
    )
}

/// One operation naming `path`, carrying `value` only when the row gives one — an
/// operation WITHOUT an `AttributeValue` is what removes an attribute.
fn operation(path: &str, value: Option<&Value>) -> Value {
    match value {
        Some(value) => json!([{ "AttributePath": path, "AttributeValue": value }]),
        None => json!([{ "AttributePath": path }]),
    }
}

/// `DescribeUser`'s report of the extensions stored under `names`.
///
/// `User$Extensions` is "a map of explicitly requested attribute extensions", so a read
/// names the ones it wants and a name the user does not carry is simply not reported —
/// which is how a removal is observed.
async fn described_extensions(
    router: &MultiServiceRouter,
    user: &str,
    names: &[String],
    case: &str,
) -> Value {
    let described = ok(
        router,
        "DescribeUser",
        json!({ "IdentityStoreId": STORE, "UserId": user, "Extensions": names }),
        case,
    )
    .await;
    described
        .get("Extensions")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Assert the extensions the user carries under `names` are exactly `expected`; an empty
/// `expected` means the member is reported absent ("not populated if the user has no
/// requested extensions").
async fn assert_extensions(
    router: &MultiServiceRouter,
    user: &str,
    names: &[String],
    expected: &Value,
    case: &str,
) {
    let actual = described_extensions(router, user, names, case).await;
    if expected.as_object().is_some_and(|map| map.is_empty()) {
        assert!(
            actual.is_null(),
            "case {case:?}: expected no Extensions, got {actual}"
        );
    } else {
        assert_eq!(
            &actual, expected,
            "case {case:?}: expected Extensions {expected}, got {actual}"
        );
    }
}

/// An operation whose `AttributePath` is an `ExtensionName` sets or removes THAT entry of
/// the user's `Extensions`, leaving the other entries where they are.
///
/// The rows differ along which name the path spells (both published bounds of the free
/// part included), whether the operation carries a value at all, and the JSON type of the
/// extension's data — which the model types as an unconstrained `document`, so every type
/// is stored as it arrived.
#[tokio::test]
async fn an_operation_naming_one_extension_sets_or_removes_it() {
    let router = emulator();
    let shortest = extension_name_of(EXTENSION_SUFFIX_MIN_LEN);
    let longest = extension_name_of(EXTENSION_SUFFIX_MAX_LEN);
    let names = vec![
        ENTERPRISE.to_string(),
        DIRECTORY.to_string(),
        shortest.clone(),
        longest.clone(),
    ];
    let stored = json!({ "CostCenter": "4100" });
    // (case, the AttributePath, the AttributeValue it carries, the extensions the user
    // must then report)
    let rows: Vec<(&str, &str, Option<Value>, Value)> = vec![
        (
            "replace the stored extension wholesale",
            ENTERPRISE,
            Some(json!({ "Division": "Research" })),
            extensions(&[(ENTERPRISE, json!({ "Division": "Research" }))]),
        ),
        (
            "add a second extension beside it",
            DIRECTORY,
            Some(json!({ "Ou": "engineering" })),
            extensions(&[
                (ENTERPRISE, json!({ "CostCenter": "4100" })),
                (DIRECTORY, json!({ "Ou": "engineering" })),
            ]),
        ),
        ("remove the stored extension", ENTERPRISE, None, json!({})),
        (
            "remove it with an explicit null",
            ENTERPRISE,
            Some(Value::Null),
            json!({}),
        ),
        (
            "remove a name the user does not carry",
            DIRECTORY,
            None,
            extensions(&[(ENTERPRISE, json!({ "CostCenter": "4100" }))]),
        ),
        (
            "the shortest name the pattern admits, holding a string",
            shortest.as_str(),
            Some(json!("tier one")),
            extensions(&[
                (ENTERPRISE, json!({ "CostCenter": "4100" })),
                (shortest.as_str(), json!("tier one")),
            ]),
        ),
        (
            "the longest name the pattern admits, holding an array",
            longest.as_str(),
            Some(json!([1, 2, 3])),
            extensions(&[
                (ENTERPRISE, json!({ "CostCenter": "4100" })),
                (longest.as_str(), json!([1, 2, 3])),
            ]),
        ),
        (
            "extension data nested several levels deep",
            DIRECTORY,
            Some(json!({ "Ou": { "Path": ["eng", "research"], "Depth": 2, "Primary": true } })),
            extensions(&[
                (ENTERPRISE, json!({ "CostCenter": "4100" })),
                (
                    DIRECTORY,
                    json!({ "Ou": { "Path": ["eng", "research"], "Depth": 2, "Primary": true } }),
                ),
            ]),
        ),
        (
            "extension data that is a bare number",
            DIRECTORY,
            Some(json!(42)),
            extensions(&[
                (ENTERPRISE, json!({ "CostCenter": "4100" })),
                (DIRECTORY, json!(42)),
            ]),
        ),
        (
            "extension data that is a bare boolean",
            DIRECTORY,
            Some(json!(false)),
            extensions(&[
                (ENTERPRISE, json!({ "CostCenter": "4100" })),
                (DIRECTORY, json!(false)),
            ]),
        ),
    ];

    for (index, (case, path, value, expected)) in rows.iter().enumerate() {
        let user = create_user(
            &router,
            json!({
                "UserName": user_name(case, index),
                "Extensions": extensions(&[(ENTERPRISE, stored.clone())]),
            }),
            case,
        )
        .await;
        let (revision, _) = update(&router, &user, operation(path, value.as_ref()), case).await;
        assert_eq!(
            revision, "2",
            "case {case:?}: expected the update to move the revision on"
        );
        assert_extensions(&router, &user, &names, expected, case).await;
    }
}

/// An operation whose `AttributePath` is `extensions` replaces the WHOLE map, exactly as
/// an operation naming a multi-valued attribute replaces all of its entries: an entry the
/// new map does not name is gone, and an operation carrying no value removes the map.
///
/// The rows differ along the case of the path, how many entries the new map carries, and
/// whether the operation carries a value.
#[tokio::test]
async fn an_operation_naming_the_extensions_map_replaces_all_of_it() {
    let router = emulator();
    let names = vec![ENTERPRISE.to_string(), DIRECTORY.to_string()];
    let before = extensions(&[
        (ENTERPRISE, json!({ "CostCenter": "4100" })),
        (DIRECTORY, json!({ "Ou": "engineering" })),
    ]);
    // (case, the AttributePath, the AttributeValue, the extensions the user must then
    // report)
    let rows: Vec<(&str, &str, Option<Value>, Value)> = vec![
        (
            "one extension replaces both",
            "extensions",
            Some(extensions(&[(ENTERPRISE, json!({ "CostCenter": "5200" }))])),
            extensions(&[(ENTERPRISE, json!({ "CostCenter": "5200" }))]),
        ),
        (
            "the path in the model's case",
            "Extensions",
            Some(extensions(&[(DIRECTORY, json!({ "Ou": "research" }))])),
            extensions(&[(DIRECTORY, json!({ "Ou": "research" }))]),
        ),
        (
            "the path upper-cased",
            "EXTENSIONS",
            Some(extensions(&[(DIRECTORY, json!({ "Ou": "research" }))])),
            extensions(&[(DIRECTORY, json!({ "Ou": "research" }))]),
        ),
        (
            "both entries replaced in one operation",
            "extensions",
            Some(extensions(&[
                (ENTERPRISE, json!({ "CostCenter": "5200" })),
                (DIRECTORY, json!({ "Ou": "research" })),
            ])),
            extensions(&[
                (ENTERPRISE, json!({ "CostCenter": "5200" })),
                (DIRECTORY, json!({ "Ou": "research" })),
            ]),
        ),
        ("no value removes the whole map", "extensions", None, json!({})),
        (
            "an explicit null removes the whole map",
            "extensions",
            Some(Value::Null),
            json!({}),
        ),
    ];

    for (index, (case, path, value, expected)) in rows.iter().enumerate() {
        let user = create_user(
            &router,
            json!({ "UserName": user_name(case, index), "Extensions": before.clone() }),
            case,
        )
        .await;
        let (revision, _) = update(&router, &user, operation(path, value.as_ref()), case).await;
        assert_eq!(
            revision, "2",
            "case {case:?}: expected the update to move the revision on"
        );
        assert_extensions(&router, &user, &names, expected, case).await;
    }
}

/// The map takes as many entries as the model allows and no more: `User$Extensions` is
/// `length 1..10`, so a request that would leave the user carrying an eleventh is refused
/// whichever path form it uses, and the stored map is untouched.
#[tokio::test]
async fn the_extensions_map_is_bounded_by_the_modelled_length() {
    let router = emulator();
    let case = "the extensions bound";
    let filled = extension_names(MAX_EXTENSIONS);
    let full: Vec<(&str, Value)> = filled
        .iter()
        .map(|name| (name.as_str(), json!({ "Ou": name })))
        .collect();
    let expected = extensions(&full);
    let user = create_user(
        &router,
        json!({
            "UserName": user_name(case, 0),
            "Extensions": extensions(&[(ENTERPRISE, json!({ "CostCenter": "4100" }))]),
        }),
        case,
    )
    .await;

    // The published maximum is accepted, and replaces what was there.
    update(&router, &user, set("extensions", expected.clone()), case).await;
    assert_extensions(&router, &user, &filled, &expected, case).await;
    assert_extensions(
        &router,
        &user,
        &[ENTERPRISE.to_string()],
        &json!({}),
        "the replaced entry is gone",
    )
    .await;

    // One past it is refused, whether the request sends the whole map or names one more
    // entry on a user already holding the maximum.
    let eleventh = extension_names(MAX_EXTENSIONS + 1);
    let overflowing: Vec<(&str, Value)> = eleventh
        .iter()
        .map(|name| (name.as_str(), json!({ "Ou": name })))
        .collect();
    let rows: Vec<(&str, Value)> = vec![
        (
            "a map one entry past the modelled maximum",
            set("extensions", extensions(&overflowing)),
        ),
        (
            "one more entry on a user already at the maximum",
            set(
                eleventh.last().expect("the row carries a name"),
                json!({ "Ou": "one too many" }),
            ),
        ),
    ];
    for (row, operations) in &rows {
        refused(
            &router,
            "UpdateUser",
            json!({ "IdentityStoreId": STORE, "UserId": user, "Operations": operations }),
            400,
            "ValidationException",
            row,
        )
        .await;
        assert_extensions(&router, &user, &filled, &expected, row).await;
    }
}

/// A path that is not an attribute of a user, and a value the modelled `Extensions` map
/// does not admit, are refused with `ValidationException` — and the stored user is left
/// exactly as it was.
///
/// The rows differ along which half of the operation is at fault: the path (a three-colon
/// form that is no `ExtensionName`, a path INTO the map or into one extension, which AWS
/// resolves with JMESPath) and the value (its JSON type, its entry count, and keys
/// outside the modelled `ExtensionName`).
#[tokio::test]
async fn an_operation_the_extensions_map_does_not_admit_is_refused() {
    let router = emulator();
    let case = "extensions refusals";
    let names = vec![ENTERPRISE.to_string(), DIRECTORY.to_string()];
    let stored = extensions(&[(ENTERPRISE, json!({ "CostCenter": "4100" }))]);
    let user = create_user(
        &router,
        json!({ "UserName": user_name(case, 0), "Extensions": stored.clone() }),
        case,
    )
    .await;
    let before = describe(&router, &user, case).await;
    let past_the_free_part = extension_name_of(EXTENSION_SUFFIX_MAX_LEN + 1);

    // (case, the Operations list)
    let rows: Vec<(&str, Value)> = vec![
        // The map is a map: the model types the member as one, so nothing else is
        // repaired into it.
        (
            "the map sent as an array",
            set("extensions", json!([{ "Ou": "engineering" }])),
        ),
        ("the map sent as a string", set("extensions", json!("enterprise"))),
        ("the map sent as a number", set("extensions", json!(7))),
        ("the map sent as a boolean", set("extensions", json!(true))),
        // The member is modelled with a minimum length of 1, so an empty map is not a
        // value it admits: removal omits the AttributeValue instead.
        (
            "an empty map where the model requires one entry",
            set("extensions", json!({})),
        ),
        // Keys outside the modelled `ExtensionName` (`^aws:identitystore:[a-z]{1,20}$`),
        // which is the key type a create of the member is held to as well.
        (
            "a key that is a bare name",
            set("extensions", extensions(&[("enterprise", json!({}))])),
        ),
        (
            "a key in another case",
            set(
                "extensions",
                extensions(&[("aws:identitystore:Enterprise", json!({}))]),
            ),
        ),
        (
            "a key whose free part is empty",
            set("extensions", extensions(&[("aws:identitystore:", json!({}))])),
        ),
        (
            "a key one letter past the free part's maximum",
            set(
                "extensions",
                extensions(&[(past_the_free_part.as_str(), json!({}))]),
            ),
        ),
        (
            "a key carrying a digit",
            set(
                "extensions",
                extensions(&[("aws:identitystore:en1", json!({}))]),
            ),
        ),
        (
            "a key under another namespace",
            set("extensions", extensions(&[("aws:sso:enterprise", json!({}))])),
        ),
        // Paths: a three-colon form the modelled `AttributePath` admits but that names no
        // extension, and a path INTO the map or into one extension's data.
        ("a three-colon path under no namespace", set("foo:bar:baz", json!({}))),
        (
            "an extension path in another case",
            set("aws:identitystore:Enterprise", json!({ "CostCenter": "5200" })),
        ),
        (
            "an extension path one letter past the maximum",
            set(past_the_free_part.as_str(), json!({ "CostCenter": "5200" })),
        ),
        (
            "a sub-attribute of the extensions map",
            set("extensions.enterprise", json!({ "CostCenter": "5200" })),
        ),
        (
            "a sub-attribute of one extension",
            set("aws:identitystore:enterprise.costcenter", json!("5200")),
        ),
        // An operation the map does not admit after one that would have applied: nothing
        // is written.
        (
            "a valid operation followed by an invalid one",
            json!([
                { "AttributePath": DIRECTORY, "AttributeValue": { "Ou": "engineering" } },
                { "AttributePath": "extensions", "AttributeValue": [] },
            ]),
        ),
    ];

    for (row, operations) in &rows {
        refused(
            &router,
            "UpdateUser",
            json!({ "IdentityStoreId": STORE, "UserId": user, "Operations": operations }),
            400,
            "ValidationException",
            row,
        )
        .await;
        assert_extensions(&router, &user, &names, &stored, row).await;
        assert_eq!(
            describe(&router, &user, row).await,
            before,
            "case {row:?}: expected a refused update to leave the user unchanged"
        );
    }
}

/// An operation naming an extension changes the extensions and NOTHING else, and an
/// operation naming another attribute leaves the extensions alone.
#[tokio::test]
async fn an_extension_operation_leaves_the_users_other_attributes_alone() {
    let router = emulator();
    let case = "extensions beside the other attributes";
    let kept = ["UserName", "DisplayName", "Emails"];
    let emails = json!([{ "Value": "ada@example.invalid" }]);
    let user = create_user(
        &router,
        json!({
            "UserName": user_name(case, 0),
            "DisplayName": "Ada Lovelace",
            "Emails": emails.clone(),
            "Extensions": extensions(&[(ENTERPRISE, json!({ "CostCenter": "4100" }))]),
        }),
        case,
    )
    .await;
    let names = vec![ENTERPRISE.to_string(), DIRECTORY.to_string()];

    let (revision, _) = update(
        &router,
        &user,
        set(DIRECTORY, json!({ "Ou": "engineering" })),
        case,
    )
    .await;
    assert_eq!(
        revision, "2",
        "case {case:?}: expected the extension update to move the revision on"
    );
    let described = describe(&router, &user, case).await;
    assert_member(&described, "DisplayName", &json!("Ada Lovelace"), case);
    assert_member(&described, "Emails", &emails, case);
    assert_only_member(&described, &kept, case);

    // An update of ANOTHER attribute leaves both extensions where they are.
    update(&router, &user, set("displayName", json!("Ada L")), case).await;
    assert_extensions(
        &router,
        &user,
        &names,
        &extensions(&[
            (ENTERPRISE, json!({ "CostCenter": "4100" })),
            (DIRECTORY, json!({ "Ou": "engineering" })),
        ]),
        case,
    )
    .await;
}

/// Every member of the modelled `Name` object, from
/// `smithy_query(query="shape",shape="Name")`. All six are optional, so an object
/// carrying none of them says nothing about the user's name.
const NAME_MEMBERS: &[&str] = &[
    "Formatted",
    "FamilyName",
    "GivenName",
    "MiddleName",
    "HonorificPrefix",
    "HonorificSuffix",
];

/// A `Name` object carrying exactly `members`.
fn name_object(members: &[(&str, &str)]) -> Value {
    Value::Object(
        members
            .iter()
            .map(|(member, value)| ((*member).to_string(), json!(value)))
            .collect(),
    )
}

/// A value for one `Name` member: letters and spaces, which the modelled
/// `SensitiveStringType` pattern admits.
fn name_member_value(member: &str) -> String {
    format!("the {member} of Ada")
}

/// Assert the reported `Name` carries exactly `expected` — the members the request
/// supplied and no other.
fn assert_name(reported: &Value, expected: Option<&Value>, case: &str) {
    match expected {
        None => assert_absent(reported, "Name", case),
        Some(expected) => {
            assert_member(reported, "Name", expected, case);
            for member in NAME_MEMBERS {
                if expected.get(member).is_none() {
                    assert_absent(&reported["Name"], member, case);
                }
            }
        }
    }
}

/// A `Name` whose every member is absent is no name at all: `CreateUser` stores no name
/// for it and both readers report the member absent rather than as an empty object,
/// while an object carrying ANY member is stored and reported as it was supplied.
///
/// The rows differ along what the rule generalises over: whether the create carries a
/// `Name` member at all or an object with no members, and which of the modelled members
/// a non-empty object carries — each one of the catalog alone, including the members no
/// other suite drives, and all six at once. Every row is read back through BOTH readers,
/// `DescribeUser` and `ListUsers`.
#[tokio::test]
async fn a_created_name_with_no_members_is_no_name_at_all() {
    let router = emulator();
    // (case, the `Name` the create sends — `None` for a request carrying no `Name` at
    // all, the `Name` both readers must then report — `None` for no `Name` member)
    let mut rows: Vec<(String, Option<Value>, Option<Value>)> = vec![
        ("no Name member at all".to_string(), None, None),
        ("an empty Name object".to_string(), Some(json!({})), None),
    ];
    let full: Vec<(&str, String)> = NAME_MEMBERS
        .iter()
        .map(|member| (*member, name_member_value(member)))
        .collect();
    for (member, value) in &full {
        let object = name_object(&[(member, value)]);
        rows.push((
            format!("{member} alone"),
            Some(object.clone()),
            Some(object),
        ));
    }
    let every_member: Vec<(&str, &str)> = full
        .iter()
        .map(|(member, value)| (*member, value.as_str()))
        .collect();
    let every_member = name_object(&every_member);
    rows.push((
        "every modelled member".to_string(),
        Some(every_member.clone()),
        Some(every_member),
    ));

    for (index, (case, sent, expected)) in rows.iter().enumerate() {
        let case = case.as_str();
        let mut body = json!({ "UserName": user_name(case, index) });
        if let Some(sent) = sent {
            body["Name"] = sent.clone();
        }
        let user = create_user(&router, body, case).await;
        let described = describe(&router, &user, case).await;
        assert_name(
            &described,
            expected.as_ref(),
            &format!("{case}, read back through DescribeUser"),
        );
        let listed = listed(&router, &user, case).await;
        assert_name(
            &listed,
            expected.as_ref(),
            &format!("{case}, read back through ListUsers"),
        );
    }
}

/// One `AttributeOperation` sequence, naming a door onto the user's `Name` that leaves it
/// with no member at all.
#[derive(Debug, Clone, Copy)]
enum EmptyNameDoor {
    /// A create carrying an object with no members.
    Created,
    /// A stored name replaced wholesale by an object with no members.
    Replaced,
    /// A stored name removed by an operation carrying no value.
    Removed,
    /// A stored name's LAST sub-attribute removed.
    LastSubAttribute,
}

/// One end state is reported one way, whichever door produced it: a user whose name
/// carries no member reports no `Name` member whether the create stored the empty
/// object, an update replaced the name with one, an update removed the whole attribute,
/// or an update removed its last sub-attribute.
#[tokio::test]
async fn an_empty_name_is_reported_the_same_way_whichever_door_produced_it() {
    let router = emulator();
    let rows = [
        ("created with an object carrying no members", EmptyNameDoor::Created),
        ("a stored name replaced by one", EmptyNameDoor::Replaced),
        ("the whole name removed", EmptyNameDoor::Removed),
        ("the last sub-attribute removed", EmptyNameDoor::LastSubAttribute),
    ];
    let mut reports: Vec<(&str, Value)> = Vec::new();

    for (index, (case, door)) in rows.iter().enumerate() {
        let seeded = match door {
            EmptyNameDoor::Created => json!({}),
            EmptyNameDoor::Replaced | EmptyNameDoor::Removed => {
                name_object(&[("GivenName", "Ada"), ("FamilyName", "Lovelace")])
            }
            EmptyNameDoor::LastSubAttribute => name_object(&[("GivenName", "Ada")]),
        };
        let user = create_user(
            &router,
            json!({ "UserName": user_name(case, index), "Name": seeded.clone() }),
            case,
        )
        .await;
        // A seeded name with a member of its own IS a name, so each door starts from a
        // reported one and the case is about the state it ends in.
        if !matches!(door, EmptyNameDoor::Created) {
            assert_member(
                &describe(&router, &user, case).await,
                "Name",
                &seeded,
                &format!("{case}: the seeded name"),
            );
        }
        match door {
            EmptyNameDoor::Created => {}
            EmptyNameDoor::Replaced => {
                update(&router, &user, set("name", json!({})), case).await;
            }
            EmptyNameDoor::Removed => {
                update(&router, &user, json!([{ "AttributePath": "name" }]), case).await;
            }
            EmptyNameDoor::LastSubAttribute => {
                update(
                    &router,
                    &user,
                    json!([{ "AttributePath": "name.givenName" }]),
                    case,
                )
                .await;
            }
        }

        let described = describe(&router, &user, case).await;
        assert_absent(&described, "Name", case);
        assert_absent(&listed(&router, &user, case).await, "Name", case);
        reports.push((case, described.get("Name").cloned().unwrap_or(Value::Null)));
    }

    let (first_case, first) = reports[0].clone();
    for (case, report) in &reports {
        assert_eq!(
            report, &first,
            "case {case:?}: expected the same Name report as {first_case:?}, got {report:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// One rule for every CONTAINER-valued `AttributeValue`: a container the operation does
// carry holds between one and the modelled maximum length of the member being set,
// because the model gives each of those members a minimum of 1 and removal is the
// valueless operation. Both doors a container arrives through — the multi-valued list
// attributes and the `Extensions` map — answer from the one statement of it, so the
// cases below drive it through each of them and hold both to one status, one code and
// one sentence.
// ---------------------------------------------------------------------------

/// The most entries `User$Emails`, `User$Addresses`, `User$PhoneNumbers` and `User$Roles`
/// admit: each of those members is modelled `length 1..1`
/// (`smithy_query(query="shape",shape="User")`).
const SINGLE_ENTRY_MAX: usize = 1;

/// The most entries `User$Photos` admits: modelled `length 1..3` ("Users can have up to 3
/// photos").
const PHOTOS_MAX: usize = 3;

/// `count` entries of an `Email` / `PhoneNumber` / `Role` list.
fn contact_entries(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|index| json!({ "Value": format!("entry-{index}") }))
            .collect(),
    )
}

/// `count` entries of an `Address` list.
fn address_entries(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|index| json!({ "Locality": format!("town-{index}") }))
            .collect(),
    )
}

/// `count` entries of a `Photos` list. `Photo$Value` is the shape's only required member.
fn photo_entries(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|index| json!({ "Value": format!("https://example.invalid/{index}.png") }))
            .collect(),
    )
}

/// An `Extensions` map of `count` entries, keyed by names the modelled `ExtensionName`
/// pattern admits.
fn extension_map(count: usize) -> Value {
    let names = extension_names(count);
    let entries: Vec<(&str, Value)> = names
        .iter()
        .map(|name| (name.as_str(), json!({ "Ou": name })))
        .collect();
    extensions(&entries)
}

/// The sentence a caller is refused with when the container it sent carries a number of
/// entries the modelled length of the member being set does not admit.
fn outside_the_modelled_entry_count(path: &str, count: usize, max: usize) -> String {
    format!(
        "the AttributeValue for {path} carries {count} entries, outside the 1..{max} \
         the model allows: omit the AttributeValue to remove the attribute"
    )
}

/// A container whose entry count the modelled length of the member does not admit is
/// refused with one status, one code and one sentence, whichever door it arrived through,
/// and the stored user is left exactly as it was.
///
/// The rows differ along the door the container arrives through (a multi-valued list
/// attribute, the `Extensions` map), which bound it is outside (none at all, one past the
/// maximum), the maximum the member declares (one, three, ten), and the spelling of the
/// path the refusal echoes back.
#[tokio::test]
async fn a_container_outside_the_modelled_entry_count_is_refused_the_same_way_at_every_door() {
    let router = emulator();
    let case = "container entry counts";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;
    update(&router, &user, set("displayName", json!("Ada Lovelace")), case).await;
    let before = describe(&router, &user, case).await;

    // (case, AttributePath, AttributeValue, the entries it carries, the modelled maximum
    // of the member that path names)
    let rows: Vec<(&str, &str, Value, usize, usize)> = vec![
        // The multi-valued list attributes: the lower bound, and the upper bound of both
        // a member modelled `1..1` and the one modelled `1..3`.
        (
            "an empty array of emails",
            "emails",
            contact_entries(0),
            0,
            SINGLE_ENTRY_MAX,
        ),
        (
            "two emails where the model allows one",
            "emails",
            contact_entries(SINGLE_ENTRY_MAX + 1),
            SINGLE_ENTRY_MAX + 1,
            SINGLE_ENTRY_MAX,
        ),
        (
            "two phone numbers where the model allows one",
            "phoneNumbers",
            contact_entries(SINGLE_ENTRY_MAX + 1),
            SINGLE_ENTRY_MAX + 1,
            SINGLE_ENTRY_MAX,
        ),
        (
            "an empty array of addresses",
            "addresses",
            address_entries(0),
            0,
            SINGLE_ENTRY_MAX,
        ),
        (
            "two addresses where the model allows one",
            "addresses",
            address_entries(SINGLE_ENTRY_MAX + 1),
            SINGLE_ENTRY_MAX + 1,
            SINGLE_ENTRY_MAX,
        ),
        (
            "two roles where the model allows one",
            "roles",
            contact_entries(SINGLE_ENTRY_MAX + 1),
            SINGLE_ENTRY_MAX + 1,
            SINGLE_ENTRY_MAX,
        ),
        (
            "an empty array of photos",
            "photos",
            photo_entries(0),
            0,
            PHOTOS_MAX,
        ),
        (
            "four photos where the model allows three",
            "photos",
            photo_entries(PHOTOS_MAX + 1),
            PHOTOS_MAX + 1,
            PHOTOS_MAX,
        ),
        // The path the refusal echoes is the one the request spelled, whichever case it
        // used.
        (
            "an empty array of emails, path in the model's case",
            "Emails",
            contact_entries(0),
            0,
            SINGLE_ENTRY_MAX,
        ),
        // The `Extensions` map: the same two bounds and the same sentence, with the
        // maximum that member declares.
        (
            "an empty extensions map",
            "extensions",
            extension_map(0),
            0,
            MAX_EXTENSIONS,
        ),
        (
            "eleven extensions where the model allows ten",
            "extensions",
            extension_map(MAX_EXTENSIONS + 1),
            MAX_EXTENSIONS + 1,
            MAX_EXTENSIONS,
        ),
        (
            "an empty extensions map, path in the model's case",
            "Extensions",
            extension_map(0),
            0,
            MAX_EXTENSIONS,
        ),
    ];

    for (row, path, value, count, max) in &rows {
        let refusal = refused(
            &router,
            "UpdateUser",
            json!({
                "IdentityStoreId": STORE,
                "UserId": user,
                "Operations": set(path, value.clone()),
            }),
            400,
            "ValidationException",
            row,
        )
        .await;
        let message = error_message(&refusal);
        let expected = outside_the_modelled_entry_count(path, *count, *max);
        assert_eq!(
            message, expected,
            "case {row:?}: expected the refusal {expected:?}, got {message:?}"
        );
        let after = describe(&router, &user, row).await;
        assert_eq!(
            after, before,
            "case {row:?}: expected a refused update to leave the user unchanged"
        );
    }
}

/// A container carrying between one and the modelled maximum number of entries is
/// accepted at every door and read back entry for entry, so the one bound both doors
/// consult refuses nothing it has to admit.
///
/// The rows differ along the door the container arrives through, the maximum its member
/// declares and which bound of that maximum the count sits on.
#[tokio::test]
async fn a_container_inside_the_modelled_entry_count_is_accepted_at_every_door() {
    let router = emulator();

    // (case, AttributePath, AttributeValue, the DescribeUser member it lands in)
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "one email, the only count the model allows",
            "emails",
            contact_entries(SINGLE_ENTRY_MAX),
            "Emails",
        ),
        (
            "one phone number",
            "phoneNumbers",
            contact_entries(SINGLE_ENTRY_MAX),
            "PhoneNumbers",
        ),
        (
            "one address",
            "addresses",
            address_entries(SINGLE_ENTRY_MAX),
            "Addresses",
        ),
        (
            "one role",
            "roles",
            contact_entries(SINGLE_ENTRY_MAX),
            "Roles",
        ),
        (
            "one photo, the modelled minimum",
            "photos",
            photo_entries(1),
            "Photos",
        ),
        (
            "three photos, the modelled maximum",
            "photos",
            photo_entries(PHOTOS_MAX),
            "Photos",
        ),
        (
            "one extension, the modelled minimum",
            "extensions",
            extension_map(1),
            "Extensions",
        ),
        (
            "ten extensions, the modelled maximum",
            "extensions",
            extension_map(MAX_EXTENSIONS),
            "Extensions",
        ),
    ];

    for (index, (case, path, value, member)) in rows.iter().enumerate() {
        let user = create_user(&router, json!({ "UserName": user_name(case, index) }), case).await;
        let (revision, _) = update(&router, &user, set(path, value.clone()), case).await;
        assert_eq!(
            revision, "2",
            "case {case:?}: expected the accepted update to move the revision on"
        );
        // `Extensions` is reported only for the names a read asks for ("a map of
        // explicitly requested attribute extensions"); a list attribute comes back with
        // the user.
        if *member == "Extensions" {
            let names: Vec<String> = value
                .as_object()
                .unwrap_or_else(|| panic!("case {case:?}: the row sends an Extensions map"))
                .keys()
                .cloned()
                .collect();
            assert_extensions(&router, &user, &names, value, case).await;
        } else {
            let described = describe(&router, &user, case).await;
            assert_member(&described, member, value, case);
        }
    }
}
