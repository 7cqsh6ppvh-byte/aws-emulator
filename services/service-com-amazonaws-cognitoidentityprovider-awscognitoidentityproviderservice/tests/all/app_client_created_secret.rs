// SPDX-License-Identifier: CC0-1.0

//! Which of an app client's secrets a read renders, driven through the router
//! exactly as an SDK drives it.
//!
//! The rule: `UserPoolClientType.ClientSecret` is "the app client secret" (this
//! service's model) — ONE value, the credential the CREATE established — while
//! an app client under rotation holds up to two of them
//! (`AddUserPoolClientSecret` "supports up to 2 active secrets per app client
//! for zero-downtime credential rotation workflows"). So a read keeps naming the
//! secret the client was created with however many are added beside it; an app
//! client that no longer holds that secret reports no `ClientSecret` at all, and
//! an app client created with none never reports one. Every secret the client
//! holds still authenticates it, and a deleted one no longer does: the set of
//! active credentials is what `ListUserPoolClientSecrets` reports.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::attribute_write_value_rules::{call, error_code, ok, pool, router};

/// The authentication flow the machine-to-machine grant runs over, which is how
/// a stored secret is proved from outside the state.
const CLIENT_TOKEN_FLOW: &str = "ALLOW_CLIENT_TOKEN_AUTH";

/// A value no app client of these rows holds, inside `ClientSecretType`'s
/// modelled length.
const UNHELD_SECRET: &str = "unheldsecret000000000000001";

/// What an app client was created with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreatedWith {
    /// `GenerateSecret`: the service mints the client's own secret.
    Generated,
    /// A `ClientSecret` the create supplied.
    Supplied(&'static str),
    /// Neither, which is a public app client.
    Public,
}

/// A created app client: its id, and the secret the create established — the one
/// a read renders — or `None` for a public one.
struct Client {
    user_pool_id: String,
    client_id: String,
    created_secret: Option<String>,
}

/// Create one app client of `user_pool_id`, configured for the
/// machine-to-machine grant so its secrets can be proved through it.
async fn app_client(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    name: &str,
    created_with: CreatedWith,
) -> Client {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    body.insert("ClientName".to_string(), json!(name));
    body.insert("ExplicitAuthFlows".to_string(), json!([CLIENT_TOKEN_FLOW]));
    match created_with {
        CreatedWith::Generated => {
            body.insert("GenerateSecret".to_string(), json!(true));
        }
        CreatedWith::Supplied(secret) => {
            body.insert("ClientSecret".to_string(), json!(secret));
        }
        CreatedWith::Public => {}
    }
    let created = ok(router, "CreateUserPoolClient", &Value::Object(body)).await;
    Client {
        user_pool_id: user_pool_id.to_string(),
        client_id: created["UserPoolClient"]["ClientId"]
            .as_str()
            .expect("a minted client id")
            .to_string(),
        created_secret: created["UserPoolClient"]["ClientSecret"]
            .as_str()
            .map(ToString::to_string),
    }
}

/// Add one secret to `client` and answer `(its id, its value)`.
async fn add_secret(
    router: &MultiServiceRouter,
    client: &Client,
    supplied: Option<&str>,
) -> (String, String) {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(client.user_pool_id));
    body.insert("ClientId".to_string(), json!(client.client_id));
    if let Some(secret) = supplied {
        body.insert("ClientSecret".to_string(), json!(secret));
    }
    let payload = ok(router, "AddUserPoolClientSecret", &Value::Object(body)).await;
    let descriptor = &payload["ClientSecretDescriptor"];
    let value = match supplied {
        // "The ClientSecretValue is not included in the response" for a secret
        // the caller supplied (`AddUserPoolClientSecret.ClientSecret`), so the
        // value is the one the request sent.
        Some(secret) => secret.to_string(),
        None => descriptor["ClientSecretValue"]
            .as_str()
            .unwrap_or_else(|| panic!("a generated secret is answered once: {payload}"))
            .to_string(),
    };
    (
        descriptor["ClientSecretId"]
            .as_str()
            .expect("a minted secret id")
            .to_string(),
        value,
    )
}

/// The `ClientSecret` `DescribeUserPoolClient` renders for `client`.
async fn described_secret(router: &MultiServiceRouter, client: &Client) -> Option<String> {
    ok(
        router,
        "DescribeUserPoolClient",
        &json!({ "UserPoolId": client.user_pool_id, "ClientId": client.client_id }),
    )
    .await["UserPoolClient"]["ClientSecret"]
        .as_str()
        .map(ToString::to_string)
}

/// How many secrets `client` holds, as the listing reports them.
async fn listed_secrets(router: &MultiServiceRouter, client: &Client) -> usize {
    listed_ids(router, client).await.len()
}

/// The `ClientSecretId`s `client` holds, oldest first.
async fn listed_ids(router: &MultiServiceRouter, client: &Client) -> Vec<String> {
    ok(
        router,
        "ListUserPoolClientSecrets",
        &json!({ "UserPoolId": client.user_pool_id, "ClientId": client.client_id }),
    )
    .await["ClientSecrets"]
        .as_array()
        .map(|secrets| {
            secrets
                .iter()
                .map(|secret| {
                    secret["ClientSecretId"]
                        .as_str()
                        .expect("a listed secret carries an id")
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Delete the secret `client_secret_id` names from `client`.
async fn delete_secret(router: &MultiServiceRouter, client: &Client, client_secret_id: &str) {
    ok(
        router,
        "DeleteUserPoolClientSecret",
        &json!({
            "UserPoolId": client.user_pool_id,
            "ClientId": client.client_id,
            "ClientSecretId": client_secret_id,
        }),
    )
    .await;
}

/// Whether the machine-to-machine grant of `client` accepts `secret`, which is
/// what makes a stored secret an active credential.
async fn grant_accepts(router: &MultiServiceRouter, client: &Client, secret: &str) -> bool {
    let (status, payload) = call(
        router,
        "GetClientToken",
        &json!({ "ClientId": client.client_id, "Secret": secret }),
    )
    .await;
    if status == 200 {
        return true;
    }
    assert_eq!(
        (status, error_code(&payload)),
        (400, "NotAuthorizedException"),
        "a refused grant is a 400 NotAuthorizedException, got {status} with {payload}"
    );
    false
}

#[tokio::test]
async fn a_read_renders_the_secret_the_create_established_until_that_secret_is_deleted() {
    let router = router();
    let user_pool_id = pool(&router, "created-secret", json!({})).await;

    // The rows span what a create can establish: a generated secret, one the
    // create supplied, and none at all.
    for (index, created_with) in [
        CreatedWith::Generated,
        CreatedWith::Supplied("createsecret000000000000001"),
        CreatedWith::Public,
    ]
    .into_iter()
    .enumerate()
    {
        let case = format!("{created_with:?}");
        let client = app_client(
            &router,
            &user_pool_id,
            &format!("rotating-{index}"),
            created_with,
        )
        .await;
        let created = client.created_secret.clone();
        assert_eq!(
            described_secret(&router, &client).await,
            created,
            "case {case:?}: a read renders the secret the create established"
        );

        // A secret ADDED beside it is an active credential of the app client and
        // is listed, but it is not the client's own `ClientSecret`.
        let (added_id, added) = add_secret(&router, &client, None).await;
        assert_eq!(
            described_secret(&router, &client).await,
            created,
            "case {case:?}: an added secret does not become the client's ClientSecret"
        );
        assert!(
            grant_accepts(&router, &client, &added).await,
            "case {case:?}: the added secret {added:?} must authenticate the app client"
        );
        if let Some(created) = created.as_deref() {
            assert!(
                grant_accepts(&router, &client, created).await,
                "case {case:?}: the created secret must stay active beside the added one"
            );
        }
        assert!(
            !grant_accepts(&router, &client, UNHELD_SECRET).await,
            "case {case:?}: a value the app client does not hold authorizes no grant"
        );
        assert_eq!(
            listed_secrets(&router, &client).await,
            if created.is_some() { 2 } else { 1 },
            "case {case:?}: the listing reports every secret the client holds"
        );

        // An app client created with NO secret renders none however many it is
        // given: the secrets it holds are read through the listing.
        let Some(created_value) = created.clone() else {
            let (second_id, second) = add_secret(&router, &client, None).await;
            assert_eq!(
                listed_secrets(&router, &client).await,
                2,
                "case {case:?}: both added secrets are listed"
            );
            assert_eq!(
                described_secret(&router, &client).await,
                None,
                "case {case:?}: a client created public renders no ClientSecret"
            );
            delete_secret(&router, &client, &second_id).await;
            assert!(
                !grant_accepts(&router, &client, &second).await,
                "case {case:?}: a deleted secret authorizes no grant"
            );
            assert_eq!(
                described_secret(&router, &client).await,
                None,
                "case {case:?}: and it still renders none"
            );
            continue;
        };

        // Dropping the ADDED secret leaves the client's own one rendering.
        delete_secret(&router, &client, &added_id).await;
        assert!(
            !grant_accepts(&router, &client, &added).await,
            "case {case:?}: a deleted secret authorizes no grant"
        );
        assert_eq!(
            described_secret(&router, &client).await,
            created,
            "case {case:?}: dropping another secret does not change the rendered one"
        );

        // Dropping the secret the CREATE established leaves the client with no
        // `ClientSecret` at all, while the secret it still holds keeps
        // authenticating it. The id of the created secret is the only one listed
        // before the replacement is added.
        let created_id = listed_ids(&router, &client).await;
        let created_id = created_id
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: the created secret is listed"))
            .clone();
        let (_, replacement) = add_secret(&router, &client, None).await;
        delete_secret(&router, &client, &created_id).await;
        let rendered = described_secret(&router, &client).await;
        assert_eq!(
            rendered, None,
            "case {case:?}: a client that no longer holds its created secret renders none, \
             got {rendered:?}"
        );
        assert!(
            grant_accepts(&router, &client, &replacement).await,
            "case {case:?}: the secret the client still holds keeps authenticating it"
        );
        assert!(
            !grant_accepts(&router, &client, &created_value).await,
            "case {case:?}: the deleted secret no longer authenticates the app client"
        );
    }
}
