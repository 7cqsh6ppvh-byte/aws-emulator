// SPDX-License-Identifier: CC0-1.0

//! The two members a read of this service's own resources never carries, over the
//! wire through the router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: a member AWS answers only for a resource ANOTHER service
//! or Amazon Cognito itself owns is absent from a read of a resource this service
//! holds, rather than reported with an invented value.
//!
//! * `ResourceServerType.ManagedBy` "is reserved for resource servers that Amazon
//!   Cognito manages. Resource servers that you create don't have this value"
//!   (`smithy_query(query="shape",shape="ResourceServerType")`), and every
//!   resource server here was created through `CreateResourceServer`.
//! * `UserPoolClientType.ClientSecretArn` is the Secrets Manager secret's ARN
//!   "when Amazon Cognito manages the secret in Secrets Manager", which AWS
//!   "returns instead of `ClientSecret`" for such an app client
//!   (`smithy_query(query="shape",shape="UserPoolClientType")`); this service holds
//!   every app client's secrets itself and publishes none there, so the secret is
//!   what a read carries and the ARN is absent.
//!
//! Each row names the case it asserts and every assertion reports the value it
//! actually saw.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{ok, router};

/// A `ClientSecretType`-shaped secret a create may name itself (`@length 24..64`,
/// `@pattern ^[\w+]+$`).
const PRESENTED_SECRET: &str = "presentedclientsecretvalue01";

/// A created pool's id.
async fn pool(router: &MultiServiceRouter, pool_name: &str) -> String {
    let created = ok(router, "CreateUserPool", &json!({ "PoolName": pool_name })).await;
    created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("a created pool carries an Id: {created}"))
        .to_string()
}

/// The app client `CreateUserPoolClient` mints for `members`.
async fn created_client(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    client_name: &str,
    members: &Value,
) -> Value {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    body.insert("ClientName".to_string(), json!(client_name));
    for (member, value) in members.as_object().expect("the members are an object") {
        body.insert(member.clone(), value.clone());
    }
    ok(router, "CreateUserPoolClient", &Value::Object(body)).await["UserPoolClient"].clone()
}

/// Assert `client` carries no `ClientSecretArn`, and that its secret is reported
/// exactly when the configuration asked for one.
fn assert_no_secret_arn(case: &str, path: &str, client: &Value, holds_a_secret: bool) {
    assert!(
        client.get("ClientSecretArn").is_none(),
        "case {case:?}: {path} must carry no ClientSecretArn, got {:?} in {client}",
        client.get("ClientSecretArn")
    );
    let secret = client.get("ClientSecret").and_then(Value::as_str);
    assert_eq!(
        secret.is_some(),
        holds_a_secret,
        "case {case:?}: {path} must report a ClientSecret only for a confidential client, \
         got {secret:?}"
    );
}

#[tokio::test]
async fn an_app_client_whose_secret_this_service_holds_reports_no_secret_arn() {
    let router = router();
    let user_pool_id = pool(&router, "client-secret-arn").await;

    // The rows differ along how the app client came by its secret: none at all, a
    // generated one, one the request named, and a second one added later.
    let rows: &[(&str, Value, bool)] = &[
        ("a public app client", json!({}), false),
        (
            "a confidential app client holding a generated secret",
            json!({ "GenerateSecret": true }),
            true,
        ),
        (
            "an app client created with the secret the request named",
            json!({ "ClientSecret": PRESENTED_SECRET }),
            true,
        ),
    ];

    for (index, (case, members, holds_a_secret)) in rows.iter().enumerate() {
        let created = created_client(
            &router,
            &user_pool_id,
            &format!("secret-arn-{index}"),
            members,
        )
        .await;
        assert_no_secret_arn(case, "CreateUserPoolClient", &created, *holds_a_secret);

        let client_id = created["ClientId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a created client carries a ClientId: {created}"))
            .to_string();
        let described = ok(
            &router,
            "DescribeUserPoolClient",
            &json!({ "UserPoolId": user_pool_id, "ClientId": client_id }),
        )
        .await["UserPoolClient"]
            .clone();
        assert_no_secret_arn(case, "DescribeUserPoolClient", &described, *holds_a_secret);

        // Adding a secret through the rotation path leaves the ARN absent too: the
        // secret this service hands back is its own, not one it published
        // elsewhere.
        if *holds_a_secret {
            ok(
                &router,
                "AddUserPoolClientSecret",
                &json!({ "UserPoolId": user_pool_id, "ClientId": client_id }),
            )
            .await;
            let rotated = ok(
                &router,
                "DescribeUserPoolClient",
                &json!({ "UserPoolId": user_pool_id, "ClientId": client_id }),
            )
            .await["UserPoolClient"]
                .clone();
            assert_no_secret_arn(
                case,
                "DescribeUserPoolClient after a secret was added",
                &rotated,
                true,
            );
        }
    }
}

#[tokio::test]
async fn a_resource_server_this_service_created_reports_no_manager() {
    let router = router();
    let user_pool_id = pool(&router, "resource-server-managed-by").await;

    // The rows differ along the form of the resource server: an API-friendly
    // identifier with no scope, and a URL identifier carrying scopes.
    let rows: &[(&str, &str, Value)] = &[
        ("an identifier with no scope", "solar-system-data", json!([])),
        (
            "a URL identifier carrying scopes",
            "https://solar-system-data-api.example.com",
            json!([
                { "ScopeName": "read", "ScopeDescription": "read access" },
                { "ScopeName": "write", "ScopeDescription": "write access" },
            ]),
        ),
    ];

    for (case, identifier, scopes) in rows {
        let created = ok(
            &router,
            "CreateResourceServer",
            &json!({
                "UserPoolId": user_pool_id,
                "Identifier": identifier,
                "Name": "example api",
                "Scopes": scopes,
            }),
        )
        .await["ResourceServer"]
            .clone();
        assert!(
            created.get("ManagedBy").is_none(),
            "case {case:?}: CreateResourceServer must carry no ManagedBy, got {:?} in {created}",
            created.get("ManagedBy")
        );

        let described = ok(
            &router,
            "DescribeResourceServer",
            &json!({ "UserPoolId": user_pool_id, "Identifier": identifier }),
        )
        .await["ResourceServer"]
            .clone();
        assert!(
            described.get("ManagedBy").is_none(),
            "case {case:?}: DescribeResourceServer must carry no ManagedBy, got {:?} in {described}",
            described.get("ManagedBy")
        );
        // The resource server itself is there, so the omission is the member
        // projection and not an empty answer.
        assert_eq!(
            described.get("Identifier"),
            Some(&json!(identifier)),
            "case {case:?}: the read must render the resource server, got {described}"
        );
    }

    let listed = ok(
        &router,
        "ListResourceServers",
        &json!({ "UserPoolId": user_pool_id }),
    )
    .await["ResourceServers"]
        .clone();
    let entries = listed
        .as_array()
        .unwrap_or_else(|| panic!("a listing carries ResourceServers: {listed}"));
    assert_eq!(
        entries.len(),
        rows.len(),
        "case \"a listing of the pool's resource servers\": expected {} entries, got {listed}",
        rows.len()
    );
    for entry in entries {
        assert!(
            entry.get("ManagedBy").is_none(),
            "case \"a listing of the pool's resource servers\": an entry must carry no \
             ManagedBy, got {entry}"
        );
    }
}
