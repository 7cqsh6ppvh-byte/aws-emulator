// SPDX-License-Identifier: CC0-1.0

//! The dynamic client registration configuration a user pool holds, over the wire
//! through the router exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`), read back through
//! `DescribeUserPoolClient`'s pool-level counterpart `DescribeUserPool`.
//!
//! The rule under test: a user pool holds the `DcrConfiguration` a write carried,
//! with every member that write left out at the value its own documentation gives
//! it, and every read of the pool renders that STORED configuration. "If you omit
//! this parameter, Amazon Cognito keeps the existing configuration. If you include
//! it, Amazon Cognito replaces the existing configuration with the one that you
//! provide. Members that you omit revert to their default values, and an omitted
//! `EnableStatus` turns dynamic client registration on"
//! (`smithy_query(query="doc",shape="UpdateUserPoolRequest",member="DcrConfiguration")`),
//! and a pool no write has configured registration for reports no configuration at
//! all.
//!
//! Each table row names the case it asserts and every assertion reports the value
//! it actually saw.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{ok, router};

/// The `EnableStatus` a configuration that names none is stored with, and the
/// value that turns registration off: `StatusType` is `Enabled | Disabled`
/// (`smithy_query(query="shape",shape="StatusType")`).
const ENABLED: &str = "Enabled";
const DISABLED: &str = "Disabled";

/// The grant types authenticated registration permits for a configuration that
/// names none, in the order its documentation names them: "If you don't set this
/// value, authenticated registration permits the `code` and `client_credentials`
/// grant types" (`DcrConfigurationType.AuthenticatedGrantTypes`).
const DEFAULT_AUTHENTICATED_GRANTS: [&str; 2] = ["code", "client_credentials"];

/// The grant types open registration permits for a configuration that names none:
/// "If you don't set this value, open registration permits only the `code` grant
/// type" (`DcrConfigurationType.OpenDcrGrantTypes`).
const DEFAULT_OPEN_GRANTS: [&str; 1] = ["code"];

/// A pool created with `members` beyond its name, and its minted id beside the
/// `UserPool` the create itself answered with.
async fn created_pool(
    router: &MultiServiceRouter,
    case: &str,
    pool_name: &str,
    members: &Value,
) -> (String, Value) {
    let mut body = Map::new();
    body.insert("PoolName".to_string(), json!(pool_name));
    for (member, value) in members.as_object().expect("the members are an object") {
        body.insert(member.clone(), value.clone());
    }
    let created = ok(router, "CreateUserPool", &Value::Object(body)).await["UserPool"].clone();
    let id = created["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a created pool carries an Id: {created}"))
        .to_string();
    (id, created)
}

/// The `UserPool` `DescribeUserPool` renders for `user_pool_id`.
async fn described_pool(router: &MultiServiceRouter, user_pool_id: &str) -> Value {
    ok(
        router,
        "DescribeUserPool",
        &json!({ "UserPoolId": user_pool_id }),
    )
    .await["UserPool"]
        .clone()
}

/// The complete configuration a write carrying `requested` is stored with: the
/// members it named, and each member it left out at its documented default.
fn effective(requested: &Value) -> Value {
    let named = requested.as_object().expect("a configuration is an object");
    let mut stored = Map::new();
    stored.insert(
        "EnableStatus".to_string(),
        named
            .get("EnableStatus")
            .cloned()
            .unwrap_or_else(|| json!(ENABLED)),
    );
    stored.insert(
        "OpenDcrEnabled".to_string(),
        named
            .get("OpenDcrEnabled")
            .cloned()
            .unwrap_or_else(|| json!(false)),
    );
    stored.insert(
        "AuthenticatedGrantTypes".to_string(),
        named
            .get("AuthenticatedGrantTypes")
            .cloned()
            .unwrap_or_else(|| json!(DEFAULT_AUTHENTICATED_GRANTS)),
    );
    stored.insert(
        "OpenDcrGrantTypes".to_string(),
        named
            .get("OpenDcrGrantTypes")
            .cloned()
            .unwrap_or_else(|| json!(DEFAULT_OPEN_GRANTS)),
    );
    if let Some(scopes) = named.get("AllowedScopes") {
        stored.insert("AllowedScopes".to_string(), scopes.clone());
    }
    Value::Object(stored)
}

/// The configurations under test. The rows differ along what the rule generalises
/// over: how much of the configuration the request names (nothing, one member,
/// every member), which value each named member takes, and whether a collection
/// it names is empty.
fn configurations() -> Vec<(&'static str, Value)> {
    vec![
        (
            "a configuration naming no member at all",
            json!({}),
        ),
        (
            "registration turned off",
            json!({ "EnableStatus": DISABLED }),
        ),
        (
            "open registration turned on",
            json!({ "OpenDcrEnabled": true }),
        ),
        (
            "every member named",
            json!({
                "EnableStatus": ENABLED,
                "OpenDcrEnabled": true,
                "AuthenticatedGrantTypes": ["client_credentials"],
                "OpenDcrGrantTypes": ["code", "client_credentials"],
                "AllowedScopes": ["api.example.com/read", "aws.cognito.signin.user.admin"],
            }),
        ),
        (
            "grant types named as empty lists, which permit no registration",
            json!({
                "AuthenticatedGrantTypes": [],
                "OpenDcrGrantTypes": [],
            }),
        ),
    ]
}

#[tokio::test]
async fn a_pool_reports_the_registration_configuration_a_create_stored() {
    let router = router();

    for (index, (case, requested)) in configurations().into_iter().enumerate() {
        let expected = effective(&requested);
        let (user_pool_id, created) = created_pool(
            &router,
            case,
            &format!("dcr-create-{index}"),
            &json!({ "DcrConfiguration": requested }),
        )
        .await;

        assert_eq!(
            created.get("DcrConfiguration"),
            Some(&expected),
            "case {case:?}: the create must answer with DcrConfiguration {expected}, got {:?}",
            created.get("DcrConfiguration")
        );

        // The answer is the STORED pool, so a later read renders the same thing.
        let described = described_pool(&router, &user_pool_id).await;
        assert_eq!(
            described.get("DcrConfiguration"),
            Some(&expected),
            "case {case:?}: DescribeUserPool must render DcrConfiguration {expected}, got {:?}",
            described.get("DcrConfiguration")
        );
    }
}

#[tokio::test]
async fn a_pool_no_write_configured_registration_for_reports_none() {
    let router = router();
    let case = "a pool created with no DcrConfiguration member";
    let (user_pool_id, created) =
        created_pool(&router, case, "dcr-absent", &json!({})).await;

    assert!(
        created.get("DcrConfiguration").is_none(),
        "case {case:?}: the create must report no DcrConfiguration, got {:?}",
        created.get("DcrConfiguration")
    );
    let described = described_pool(&router, &user_pool_id).await;
    assert!(
        described.get("DcrConfiguration").is_none(),
        "case {case:?}: the read must report no DcrConfiguration, got {:?}",
        described.get("DcrConfiguration")
    );

    // The pool itself is there and reports the rest of its configuration, so the
    // omission is the member projection and not an empty answer.
    assert_eq!(
        described["Id"], json!(user_pool_id),
        "case {case:?}: the read must render the pool, got {described}"
    );
}

#[tokio::test]
async fn an_update_replaces_the_configuration_it_names_and_keeps_the_one_it_omits() {
    let router = router();
    let case = "a pool whose registration configuration is rewritten";
    let first = json!({ "EnableStatus": DISABLED, "OpenDcrEnabled": true });
    let (user_pool_id, _) = created_pool(
        &router,
        case,
        "dcr-update",
        &json!({ "DcrConfiguration": first }),
    )
    .await;
    assert_eq!(
        described_pool(&router, &user_pool_id)
            .await
            .get("DcrConfiguration"),
        Some(&effective(&first)),
        "case {case:?}: the create must store the configuration it carried"
    );

    // An update that names NO configuration keeps the stored one, whatever else
    // it changes.
    ok(
        &router,
        "UpdateUserPool",
        &json!({ "UserPoolId": user_pool_id, "PoolName": "dcr-update-renamed" }),
    )
    .await;
    let kept = described_pool(&router, &user_pool_id).await;
    assert_eq!(
        kept.get("DcrConfiguration"),
        Some(&effective(&first)),
        "case {case:?}: an update naming no DcrConfiguration must keep the stored one, got {:?}",
        kept.get("DcrConfiguration")
    );

    // An update that DOES name one replaces it member for member: the members the
    // request leaves out revert to their defaults rather than keeping the values
    // the pool held.
    for (row, requested) in configurations().into_iter() {
        let expected = effective(&requested);
        ok(
            &router,
            "UpdateUserPool",
            &json!({ "UserPoolId": user_pool_id, "DcrConfiguration": requested }),
        )
        .await;
        let described = described_pool(&router, &user_pool_id).await;
        assert_eq!(
            described.get("DcrConfiguration"),
            Some(&expected),
            "case {row:?}: an update must replace the configuration with {expected}, got {:?}",
            described.get("DcrConfiguration")
        );
    }
}
