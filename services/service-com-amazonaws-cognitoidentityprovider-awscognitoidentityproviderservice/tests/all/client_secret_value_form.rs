// SPDX-License-Identifier: CC0-1.0

//! The `ClientSecret` value an `AddUserPoolClientSecret` request supplies, over the wire,
//! driven exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: **a client secret the caller supplies is stored as the opaque
//! credential it is — "the client secret value you want to use"
//! (`smithy_query(query="operation",operation="AddUserPoolClientSecret")`) — so a value
//! carrying characters outside the expression that member's shape publishes is served and
//! stored byte for byte, while the LENGTH bounds the shape declares (`ClientSecretType`,
//! `@length` 24..64) still refuse a value outside them.** What makes the value a credential
//! rather than a form is what it is for: a later grant authenticates the app client by
//! comparing the secret it presents with the stored one, so the bytes the add stored are the
//! bytes the grant has to be given.
//!
//! The rows span what the rule generalises over: the character outside `^[\w+]+$` the value
//! carries (a hyphen, a dot, a slash, an equals sign, an at sign, a colon, a space and a
//! letter outside ASCII), a control row of word characters only, and the length — the two
//! published bounds and one past each.
//!
//! Each served value is read back through two implemented operations:
//! `ListUserPoolClientSecrets`, which reports every secret the app client holds, and
//! `GetClientToken`, whose machine-to-machine grant is authorized by the STORED secret, so a
//! value the add changed on its way into the store fails here.
//!
//! The pools, app clients and secrets are real: they come from `CreateUserPool`,
//! `CreateUserPoolClient` and `AddUserPoolClientSecret`. Each assertion names its case and
//! reports the value it saw.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{call, error_code, ok, pool, router};

/// The `ExplicitAuthFlows` value that configures an app client for the machine-to-machine
/// grant, which is the surface a stored secret authorizes.
const CLIENT_TOKEN_AUTH_FLOW: &str = "ALLOW_CLIENT_TOKEN_AUTH";

/// The error code a refused parameter of this service carries.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The published length bounds of `ClientSecretType`
/// (`smithy_query(query="shape",shape="ClientSecretType")`).
const SHORTEST: usize = 24;
const LONGEST: usize = 64;

/// A value of `length` characters that ENDS in `tail`, so the characters a row is about are
/// in the submitted value whatever its length.
fn secret_of(length: usize, tail: &str) -> String {
    let padding = length.saturating_sub(tail.chars().count());
    let mut value: String = "a".repeat(padding);
    value.push_str(tail);
    value
}

/// One row: the tail the value carries and whether the add is served.
struct Row {
    case: &'static str,
    /// The characters the value ends in, which is what takes it outside the published
    /// expression.
    tail: &'static str,
    /// How many characters the whole value has.
    length: usize,
    /// Whether the add is SERVED, or refused for the length bounds.
    served: bool,
}

/// The rows: every character class a caller may put in a secret, each at a length the shape
/// admits, plus the two published bounds and one past each.
const ROWS: &[Row] = &[
    Row {
        case: "word characters only, which the published expression admits",
        tail: "+word_1",
        length: 32,
        served: true,
    },
    Row {
        case: "a hyphen",
        tail: "-x",
        length: 32,
        served: true,
    },
    Row {
        case: "a dot",
        tail: ".x",
        length: 32,
        served: true,
    },
    Row {
        case: "a slash",
        tail: "/x",
        length: 32,
        served: true,
    },
    Row {
        case: "an equals sign",
        tail: "==",
        length: 32,
        served: true,
    },
    Row {
        case: "an at sign",
        tail: "@x",
        length: 32,
        served: true,
    },
    Row {
        case: "a colon",
        tail: ":x",
        length: 32,
        served: true,
    },
    Row {
        case: "a space",
        tail: " x",
        length: 32,
        served: true,
    },
    Row {
        case: "a letter outside ASCII",
        tail: "é",
        length: 32,
        served: true,
    },
    Row {
        case: "the shortest value the published bounds admit",
        tail: "-x",
        length: SHORTEST,
        served: true,
    },
    Row {
        case: "the longest value the published bounds admit",
        tail: "-x",
        length: LONGEST,
        served: true,
    },
    Row {
        case: "one character under the shortest",
        tail: "-x",
        length: SHORTEST - 1,
        served: false,
    },
    Row {
        case: "one character past the longest",
        tail: "-x",
        length: LONGEST + 1,
        served: false,
    },
];

/// A pool and one app client of it, configured for the machine-to-machine grant.
struct Fixture {
    user_pool_id: String,
    client_id: String,
}

/// Create the pool `case` is about and one app client of it holding a generated secret.
async fn fixture(router: &MultiServiceRouter, case: &str) -> Fixture {
    let user_pool_id = pool(router, case, None).await;
    let client = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "rotating-client",
            "GenerateSecret": true,
            "ExplicitAuthFlows": [CLIENT_TOKEN_AUTH_FLOW],
        }),
    )
    .await;
    Fixture {
        client_id: client["UserPoolClient"]["ClientId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a minted client id, got {client}"))
            .to_string(),
        user_pool_id,
    }
}

/// Whether the machine-to-machine grant of `client_id` accepts `secret`, which is how a
/// stored secret is read back: the grant is authorized by the STORED value.
async fn grant_accepts(router: &MultiServiceRouter, client_id: &str, secret: &str) -> bool {
    let (status, payload) = call(
        router,
        "GetClientToken",
        &json!({ "ClientId": client_id, "Secret": secret }),
    )
    .await;
    if status == 200 {
        assert!(
            payload["ClientAuthenticationResult"]["AccessToken"]
                .as_str()
                .is_some_and(|token| !token.is_empty()),
            "an accepted grant mints an access token, got {payload}"
        );
        return true;
    }
    assert_eq!(
        (status, error_code(&payload)),
        (400, "NotAuthorizedException"),
        "a refused grant is a 400 NotAuthorizedException, got {status} with {payload}"
    );
    false
}

/// The `ClientSecretId`s `ListUserPoolClientSecrets` reports for an app client.
async fn listed(router: &MultiServiceRouter, fixture: &Fixture) -> Vec<String> {
    let page = ok(
        router,
        "ListUserPoolClientSecrets",
        &json!({ "UserPoolId": fixture.user_pool_id, "ClientId": fixture.client_id }),
    )
    .await;
    page["ClientSecrets"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry["ClientSecretId"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_supplied_client_secret_is_stored_as_given_whatever_characters_it_carries() {
    for (at, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let router = router();
        let fixture = fixture(&router, &format!("secret-form-pool-{at}")).await;
        let before = listed(&router, &fixture).await;
        assert_eq!(
            before.len(),
            1,
            "case {case:?}: the created client holds the one secret its create generated, got \
             {before:?}"
        );

        let secret = secret_of(row.length, row.tail);
        assert_eq!(
            secret.chars().count(),
            row.length,
            "case {case:?}: the row's value must be {} characters, got {:?}",
            row.length,
            secret
        );
        let (status, payload) = call(
            &router,
            "AddUserPoolClientSecret",
            &json!({
                "UserPoolId": fixture.user_pool_id,
                "ClientId": fixture.client_id,
                "ClientSecret": secret,
            }),
        )
        .await;

        if !row.served {
            assert_eq!(
                (status, error_code(&payload)),
                (400, INVALID_PARAMETER),
                "case {case:?}: expected a 400 {INVALID_PARAMETER}, got {status} with {payload}"
            );
            // A refused add stores nothing, so the client still holds just its first secret
            // and the refused value authenticates nothing.
            let after = listed(&router, &fixture).await;
            assert_eq!(
                after, before,
                "case {case:?}: a refused add stores no secret, expected {before:?}, got \
                 {after:?}"
            );
            assert!(
                !grant_accepts(&router, &fixture.client_id, &secret).await,
                "case {case:?}: a refused value authorizes no grant"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?}: expected the add to be served, got {status} with {payload}"
        );
        // "This identifier follows the format <client-id>--<epoch-create-time>"
        // (`ClientSecretDescriptorType.ClientSecretId`), and a secret the CALLER supplied is
        // not echoed back: "for custom secrets that you provide, this field is not included
        // in the response" (`ClientSecretValue`).
        let descriptor = &payload["ClientSecretDescriptor"];
        let id = descriptor["ClientSecretId"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: the add must answer a ClientSecretId, got {payload}")
        });
        assert!(
            id.starts_with(&format!("{}--", fixture.client_id)),
            "case {case:?}: expected a ClientSecretId naming the app client, got {id:?}"
        );
        assert!(
            descriptor["ClientSecretCreateDate"].as_f64().is_some(),
            "case {case:?}: the descriptor must carry a ClientSecretCreateDate, got {descriptor}"
        );
        assert!(
            descriptor["ClientSecretValue"].is_null(),
            "case {case:?}: a supplied secret is not echoed back, got {descriptor}"
        );

        // The listing reports BOTH secrets the app client now holds, the added one as a
        // second entry.
        let after = listed(&router, &fixture).await;
        assert_eq!(
            after.len(),
            2,
            "case {case:?}: expected both secrets listed, got {after:?}"
        );
        assert!(
            after.contains(&id.to_string()),
            "case {case:?}: expected the added secret {id:?} among {after:?}"
        );

        // The bytes the request carried are the bytes the grant authenticates with: no
        // trimming, no re-encoding, and a value one character different is not the secret.
        assert!(
            grant_accepts(&router, &fixture.client_id, &secret).await,
            "case {case:?}: the stored secret {secret:?} must authenticate the app client"
        );
        let near_miss = secret_of(row.length, "zz");
        assert!(
            !grant_accepts(&router, &fixture.client_id, &near_miss).await,
            "case {case:?}: a value the app client does not hold ({near_miss:?}) authorizes no \
             grant"
        );
    }
}

#[tokio::test]
async fn both_secrets_of_a_rotation_stay_active_whatever_form_each_carries() {
    let router = router();
    let fixture = fixture(&router, "a pool whose client rotates its secret").await;
    // The create's generated secret is the one the client already holds; the add supplies a
    // value outside the published expression beside it, which is the rotation this rule
    // exists for.
    let described = ok(
        &router,
        "DescribeUserPoolClient",
        &json!({ "UserPoolId": fixture.user_pool_id, "ClientId": fixture.client_id }),
    )
    .await;
    let generated = described["UserPoolClient"]["ClientSecret"]
        .as_str()
        .unwrap_or_else(|| panic!("the created client holds a secret, got {described}"))
        .to_string();

    let supplied = secret_of(40, "rotation-2026/01+");
    ok(
        &router,
        "AddUserPoolClientSecret",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "ClientId": fixture.client_id,
            "ClientSecret": supplied,
        }),
    )
    .await;

    for (case, secret) in [
        ("the secret the create generated", generated.as_str()),
        ("the secret the add supplied", supplied.as_str()),
    ] {
        assert!(
            grant_accepts(&router, &fixture.client_id, secret).await,
            "case {case:?}: every secret the client holds authenticates it, {secret:?} did not"
        );
    }
    let listed = listed(&router, &fixture).await;
    assert_eq!(
        listed.len(),
        2,
        "case \"a rotating client holds two secrets\": got {listed:?}"
    );
    // The listing "never reveals the actual secret value in ClientSecretValue"
    // (`ListUserPoolClientSecrets` in this service's model).
    let page = ok(
        &router,
        "ListUserPoolClientSecrets",
        &json!({ "UserPoolId": fixture.user_pool_id, "ClientId": fixture.client_id }),
    )
    .await;
    assert!(
        page["ClientSecrets"]
            .as_array()
            .is_some_and(|entries| entries
                .iter()
                .all(|entry| entry["ClientSecretValue"].is_null())),
        "case \"the listing reveals no secret value\": got {page}"
    );
}
