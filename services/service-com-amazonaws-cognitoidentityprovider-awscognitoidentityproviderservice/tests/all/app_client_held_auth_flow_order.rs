// SPDX-License-Identifier: CC0-1.0

//! The ORDER an app client's `ExplicitAuthFlows` read back in, over the wire, driven
//! through the router exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: **`ExplicitAuthFlows` is a SET of values of one enumerated type, so
//! an app client HOLDS it in that type's own declaration order and every READ of the app
//! client — `DescribeUserPoolClient` and the response of an update — states that order,
//! however the request that configured it sequenced the flows; only the CREATE's own
//! response, which is the configuration it was handed, states the submitted sequence.** The
//! declared order is
//! `smithy_query(query="shape",shape="ExplicitAuthFlowsType")` — `ADMIN_NO_SRP_AUTH`,
//! `CUSTOM_AUTH_FLOW_ONLY`, `USER_PASSWORD_AUTH`, `ALLOW_ADMIN_USER_PASSWORD_AUTH`,
//! `ALLOW_CUSTOM_AUTH`, `ALLOW_USER_PASSWORD_AUTH`, `ALLOW_USER_SRP_AUTH`,
//! `ALLOW_REFRESH_TOKEN_AUTH`, `ALLOW_USER_AUTH`, `ALLOW_TOKEN_EXCHANGE_DELEGATION`,
//! `ALLOW_TOKEN_EXCHANGE_IMPERSONATION` — with the machine-to-machine flow this crate's
//! overlay model adds behind them.
//!
//! The rows span what the rule generalises over: how many flows are configured, the
//! sequence they are submitted in (declared order, reversed, and an order no sort of the
//! text produces), whether a legacy flow value is among them, a flow named twice, and the
//! app client a request names no flow for at all.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service, reached
//! through the test crate root rather than copied.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{ok, router};

/// One row: the flows a write submits, and the order the app client holds them in.
struct Row {
    case: &'static str,
    /// The `ExplicitAuthFlows` the create and the update carry, or `None` for a write that
    /// names none.
    submitted: Option<&'static [&'static str]>,
    /// The order every READ of the app client states, which for a write naming no flow is
    /// the documented default set in the same declared order.
    held: &'static [&'static str],
}

/// The rows, spanning the sequences one set can be submitted in.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "two flows submitted in the reverse of the declared order",
            submitted: Some(&["ALLOW_CUSTOM_AUTH", "ALLOW_ADMIN_USER_PASSWORD_AUTH"]),
            held: &["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_CUSTOM_AUTH"],
        },
        Row {
            case: "the same two flows submitted in the declared order",
            submitted: Some(&["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_CUSTOM_AUTH"]),
            held: &["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_CUSTOM_AUTH"],
        },
        Row {
            case: "three flows whose declared order is no sort of their text",
            submitted: Some(&[
                "ALLOW_REFRESH_TOKEN_AUTH",
                "ALLOW_USER_AUTH",
                "ALLOW_USER_PASSWORD_AUTH",
            ]),
            held: &[
                "ALLOW_USER_PASSWORD_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
                "ALLOW_USER_AUTH",
            ],
        },
        Row {
            case: "a legacy flow value beside a current one",
            submitted: Some(&["ALLOW_USER_SRP_AUTH", "ADMIN_NO_SRP_AUTH"]),
            held: &["ADMIN_NO_SRP_AUTH", "ALLOW_USER_SRP_AUTH"],
        },
        Row {
            case: "one flow, which has one order",
            submitted: Some(&["ALLOW_USER_AUTH"]),
            held: &["ALLOW_USER_AUTH"],
        },
        Row {
            case: "a flow named twice is held in that value's one place",
            submitted: Some(&[
                "ALLOW_CUSTOM_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
                "ALLOW_CUSTOM_AUTH",
            ]),
            held: &[
                "ALLOW_CUSTOM_AUTH",
                "ALLOW_CUSTOM_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
            ],
        },
        Row {
            case: "no flow at all: the documented default set, in the declared order",
            submitted: None,
            held: &[
                "ALLOW_CUSTOM_AUTH",
                "ALLOW_USER_SRP_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
            ],
        },
    ]
}

/// A pool for one row, in the plan that includes every flow these rows configure:
/// `ALLOW_USER_AUTH` documents "the Essentials tier or higher"
/// (`smithy_query(query="shape",shape="UserPoolClientType")`, member `ExplicitAuthFlows`).
async fn pool_id(router: &MultiServiceRouter, case: &str) -> String {
    let created = ok(
        router,
        "CreateUserPool",
        &json!({ "PoolName": "held-auth-flow-order-pool", "UserPoolTier": "ESSENTIALS" }),
    )
    .await;
    created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted pool id: {created}"))
        .to_string()
}

/// The app client `client_id` of `user_pool_id` as `DescribeUserPoolClient` reports it.
async fn described(
    router: &MultiServiceRouter,
    case: &str,
    user_pool_id: &str,
    client_id: &str,
) -> Value {
    let payload = ok(
        router,
        "DescribeUserPoolClient",
        &json!({ "UserPoolId": user_pool_id, "ClientId": client_id }),
    )
    .await;
    payload
        .get("UserPoolClient")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the read must carry an app client: {payload}"))
}

/// The request body a create or an update of one row carries.
fn write_body(user_pool_id: &str, submitted: Option<&[&str]>) -> Value {
    let mut body = json!({ "UserPoolId": user_pool_id });
    if let (Some(target), Some(flows)) = (body.as_object_mut(), submitted) {
        target.insert("ExplicitAuthFlows".to_string(), json!(flows));
    }
    body
}

#[tokio::test]
async fn a_read_of_an_app_client_states_its_flows_in_the_declared_order() {
    let router = router();
    for row in rows() {
        let case = row.case;
        let user_pool_id = pool_id(&router, case).await;

        let mut create = write_body(&user_pool_id, row.submitted);
        if let Some(target) = create.as_object_mut() {
            target.insert("ClientName".to_string(), json!("held-order-client"));
        }
        let created = ok(&router, "CreateUserPoolClient", &create).await["UserPoolClient"].clone();
        let client_id = created["ClientId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a minted client id: {created}"))
            .to_string();

        // The create's own response is the configuration it was handed, so a request that
        // named the flows gets its own sequence back.
        let expected_create = match row.submitted {
            Some(submitted) => json!(submitted),
            None => json!(row.held),
        };
        assert_eq!(
            created["ExplicitAuthFlows"], expected_create,
            "case {case:?}: the create must answer the configuration it was handed, got {}",
            created["ExplicitAuthFlows"]
        );

        // Every READ of that app client states the order it is HELD in.
        let read = described(&router, case, &user_pool_id, &client_id).await;
        assert_eq!(
            read["ExplicitAuthFlows"],
            json!(row.held),
            "case {case:?}: a read must state the declared order, got {}",
            read["ExplicitAuthFlows"]
        );

        // An update that configures the same set leaves the same held order, and its own
        // response is the stored app client.
        let mut update = write_body(&user_pool_id, row.submitted);
        if let Some(target) = update.as_object_mut() {
            target.insert("ClientId".to_string(), json!(client_id.clone()));
        }
        let updated = ok(&router, "UpdateUserPoolClient", &update).await["UserPoolClient"].clone();
        let expected_update = match row.submitted {
            // An update that names no flow configures the app client with none at all,
            // which is reported as no member rather than as an empty collection.
            None => Value::Null,
            Some(_) => json!(row.held),
        };
        assert_eq!(
            updated["ExplicitAuthFlows"], expected_update,
            "case {case:?}: the update's response must state the held order, got {}",
            updated["ExplicitAuthFlows"]
        );
        let read_again = described(&router, case, &user_pool_id, &client_id).await;
        assert_eq!(
            read_again["ExplicitAuthFlows"], expected_update,
            "case {case:?}: the read after the update must state the held order, got {}",
            read_again["ExplicitAuthFlows"]
        );
    }
}

#[tokio::test]
async fn configuring_one_set_in_another_sequence_moves_nothing() {
    let router = router();
    // One set, written twice in two sequences: the stored app client reads back identically,
    // so the order carries nothing of the request.
    let case = "one set submitted in two sequences";
    let user_pool_id = pool_id(&router, case).await;
    let created = ok(
        &router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "stable-order-client",
            "ExplicitAuthFlows": ["ALLOW_CUSTOM_AUTH", "ALLOW_ADMIN_USER_PASSWORD_AUTH"],
        }),
    )
    .await["UserPoolClient"]
        .clone();
    let client_id = created["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted client id: {created}"))
        .to_string();

    let first = described(&router, case, &user_pool_id, &client_id).await;
    ok(
        &router,
        "UpdateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_CUSTOM_AUTH"],
        }),
    )
    .await;
    let second = described(&router, case, &user_pool_id, &client_id).await;
    assert_eq!(
        first["ExplicitAuthFlows"], second["ExplicitAuthFlows"],
        "case {case:?}: the held order must not follow the request, got {} then {}",
        first["ExplicitAuthFlows"], second["ExplicitAuthFlows"]
    );
}
