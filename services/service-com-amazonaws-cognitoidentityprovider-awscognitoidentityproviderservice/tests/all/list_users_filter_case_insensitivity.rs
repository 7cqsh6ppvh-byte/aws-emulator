// SPDX-License-Identifier: CC0-1.0

//! How `ListUsers` compares the value half of its `Filter`, over the wire, driven through
//! the router exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: **a server-side filter compares an attribute's VALUE ignoring case,
//! except for the two attributes the documented catalog marks case-sensitive.** That catalog
//! is `ListUsers.Filter` (`smithy_query(query="doc",shape="ListUsersRequest",\
//! member="Filter")`): "you can only search for the following standard attributes:
//! `username` (case-sensitive), `email`, `phone_number`, `name`, `given_name`,
//! `family_name`, `preferred_username`, `cognito:user_status` (called Status in the Console)
//! (case-insensitive), `status` (called Enabled in the Console) (case-sensitive), `sub`" —
//! so `username` and `status` compare by their text and every other searchable attribute
//! matches whatever case its value is stored in. A pool configured case-insensitive loosens
//! the one marked attribute it owns, the username
//! (`UsernameConfigurationType.CaseSensitive`).
//!
//! The rows span what the rule generalises over: the catalog's entries that a stored value
//! can differ in case at (the two marked ones included), the comparison (`=` and `^=`),
//! which side carries the upper case, and a value that selects nobody whatever the case.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service, reached
//! through the test crate root rather than copied.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{ok, router};

/// The user every matching row selects, stored with mixed-case values.
const MARY: &str = "Mary.Major";

/// A second user, so a row that selects nobody and a row that selects one user are told
/// apart by more than an empty listing.
const DIEGO: &str = "diego.ramirez";

/// One row: the filter, and the usernames it selects in the listing's order.
struct Row {
    case: &'static str,
    filter: &'static str,
    selects: &'static [&'static str],
}

/// The rows, one per entry of the documented searchable catalog and then some.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "email, lower-cased where the stored value is mixed",
            filter: "email = \"mary.major@example.com\"",
            selects: &[MARY],
        },
        Row {
            case: "email, upper-cased where the stored value is mixed",
            filter: "email = \"MARY.MAJOR@EXAMPLE.COM\"",
            selects: &[MARY],
        },
        Row {
            case: "email as stored",
            filter: "email = \"Mary.Major@Example.com\"",
            selects: &[MARY],
        },
        Row {
            case: "a prefix of email in another case",
            filter: "email ^= \"MARY.\"",
            selects: &[MARY],
        },
        Row {
            case: "family_name in another case",
            filter: "family_name = \"MAJOR\"",
            selects: &[MARY],
        },
        Row {
            case: "given_name in another case",
            filter: "given_name = \"mARY\"",
            selects: &[MARY],
        },
        Row {
            case: "name, whose value holds a space, in another case",
            filter: "name = \"mary major\"",
            selects: &[MARY],
        },
        Row {
            case: "preferred_username in another case",
            filter: "preferred_username = \"mmajor\"",
            selects: &[MARY],
        },
        Row {
            case: "a prefix of preferred_username in another case",
            filter: "preferred_username ^= \"MM\"",
            selects: &[MARY],
        },
        Row {
            case: "phone_number, whose value has no case to differ in",
            filter: "phone_number = \"+15550100\"",
            selects: &[MARY],
        },
        Row {
            case: "cognito:user_status in another case, which the catalog marks \
                   case-insensitive",
            filter: "cognito:user_status = \"force_change_password\"",
            selects: &[MARY, DIEGO],
        },
        Row {
            case: "the username in another case, which the catalog marks case-sensitive",
            filter: "username = \"mary.major\"",
            selects: &[],
        },
        Row {
            case: "the username as stored",
            filter: "username = \"Mary.Major\"",
            selects: &[MARY],
        },
        Row {
            case: "the sign-in state in another case, which the catalog marks \
                   case-sensitive",
            filter: "status = \"enabled\"",
            selects: &[],
        },
        Row {
            case: "the sign-in state as the console labels it",
            filter: "status = \"Enabled\"",
            selects: &[MARY, DIEGO],
        },
        Row {
            case: "a value no user holds in any case",
            filter: "email = \"NOBODY@EXAMPLE.COM\"",
            selects: &[],
        },
        Row {
            case: "a family_name only the second user holds, in another case",
            filter: "family_name = \"ramirez\"",
            selects: &[DIEGO],
        },
    ]
}

/// A pool whose usernames are case-SENSITIVE, so the username rows are judged by the
/// documented default rather than by a pool that loosened it.
async fn pool_with_users(router: &MultiServiceRouter, case: &str) -> String {
    let created = ok(
        router,
        "CreateUserPool",
        &json!({
            "PoolName": "filter-case-pool",
            "UsernameConfiguration": { "CaseSensitive": true },
        }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted pool id: {created}"))
        .to_string();

    for (username, attributes) in [
        (
            MARY,
            json!([
                { "Name": "email", "Value": "Mary.Major@Example.com" },
                { "Name": "family_name", "Value": "Major" },
                { "Name": "given_name", "Value": "Mary" },
                { "Name": "name", "Value": "Mary Major" },
                { "Name": "preferred_username", "Value": "MMajor" },
                { "Name": "phone_number", "Value": "+15550100" },
            ]),
        ),
        (
            DIEGO,
            json!([
                { "Name": "email", "Value": "diego@example.com" },
                { "Name": "family_name", "Value": "Ramirez" },
            ]),
        ),
    ] {
        ok(
            router,
            "AdminCreateUser",
            &json!({
                "UserPoolId": user_pool_id,
                "Username": username,
                "UserAttributes": attributes,
                "MessageAction": "SUPPRESS",
            }),
        )
        .await;
    }
    user_pool_id
}

/// The usernames `ListUsers` reported, in the order it reported them.
fn names_of(payload: &Value, case: &str) -> Vec<String> {
    payload["Users"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: Users must be a list, got {payload}"))
        .iter()
        .map(|entry| {
            entry["Username"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: an entry names a user, got {entry}"))
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn an_attribute_value_filter_matches_without_case() {
    let router = router();
    let user_pool_id = pool_with_users(&router, "the fixture's pool").await;

    for row in rows() {
        let case = row.case;
        let payload = ok(
            &router,
            "ListUsers",
            &json!({ "UserPoolId": user_pool_id, "Filter": row.filter }),
        )
        .await;
        let actual = names_of(&payload, case);
        let expected: Vec<String> = row.selects.iter().map(|name| (*name).to_string()).collect();
        assert_eq!(
            actual, expected,
            "case {case:?} (filter {:?}): expected {expected:?}, got {actual:?}",
            row.filter
        );
    }
}

#[tokio::test]
async fn a_matching_entry_carries_the_stored_user() {
    let router = router();
    let case = "a differently-cased email selects the stored user";
    let user_pool_id = pool_with_users(&router, case).await;

    // The entry a case-insensitive match reports is the STORED user: its own attributes, in
    // the status and the sign-in state the create left it in — so a client that searched by
    // a differently-cased value reads back exactly what a direct read of that user reports.
    let found = ok(
        &router,
        "ListUsers",
        &json!({
            "UserPoolId": user_pool_id,
            "Filter": "email = \"mary.major@example.com\"",
        }),
    )
    .await["Users"][0]
        .clone();
    let read = ok(
        &router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": MARY }),
    )
    .await;
    for member in ["Username", "Enabled", "UserStatus"] {
        assert_eq!(
            found.get(member),
            read.get(member),
            "case {case:?}: the entry's {member} must be the stored user's, got {:?}",
            found.get(member)
        );
    }
    assert_eq!(
        found.get("Attributes"),
        read.get("UserAttributes"),
        "case {case:?}: the entry must carry the stored attributes, got {:?}",
        found.get("Attributes")
    );
}

#[tokio::test]
async fn the_user_id_is_searched_without_case_too() {
    let router = router();
    let case = "sub, the user's own id, in another case";
    // `sub` is in the documented catalog and carries no case-sensitivity note, so a filter
    // naming the id in another case selects the user it identifies. The id is the one the
    // create minted, read back off the stored user rather than written here.
    let user_pool_id = pool_with_users(&router, case).await;
    let read = ok(
        &router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": MARY }),
    )
    .await;
    let sub = read["UserAttributes"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the attributes are a list, got {read}"))
        .iter()
        .find(|attribute| attribute["Name"] == json!("sub"))
        .and_then(|attribute| attribute["Value"].as_str())
        .unwrap_or_else(|| panic!("case {case:?}: the user holds a sub, got {read}"))
        .to_string();

    for (label, value) in [
        ("as stored", sub.clone()),
        ("upper-cased", sub.to_uppercase()),
    ] {
        let payload = ok(
            &router,
            "ListUsers",
            &json!({
                "UserPoolId": user_pool_id,
                "Filter": format!("sub = \"{value}\""),
            }),
        )
        .await;
        let actual = names_of(&payload, label);
        assert_eq!(
            actual,
            vec![MARY.to_string()],
            "case {case:?} ({label}, {value:?}): expected the user it identifies, got {actual:?}"
        );
    }
}

#[tokio::test]
async fn a_case_insensitive_pool_also_searches_its_usernames_without_case() {
    let router = router();
    let case = "a case-insensitive pool";
    // `UsernameConfigurationType.CaseSensitive` false makes the username the pool holds
    // comparable without case too, which is the one marked attribute a pool can loosen.
    let created = ok(
        &router,
        "CreateUserPool",
        &json!({
            "PoolName": "filter-case-insensitive-pool",
            "UsernameConfiguration": { "CaseSensitive": false },
        }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted pool id: {created}"))
        .to_string();
    ok(
        &router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": "Mary.Major",
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;

    for (label, filter) in [
        ("the username in upper case", "username = \"MARY.MAJOR\""),
        ("the username as submitted", "username = \"Mary.Major\""),
        ("a prefix of the username in another case", "username ^= \"MARY\""),
    ] {
        let payload = ok(
            &router,
            "ListUsers",
            &json!({ "UserPoolId": user_pool_id, "Filter": filter }),
        )
        .await;
        let actual = names_of(&payload, label);
        assert_eq!(
            actual.len(),
            1,
            "case {label:?} (filter {filter:?}): expected the one stored user, got {actual:?}"
        );
    }
}
