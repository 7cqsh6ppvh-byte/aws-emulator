// SPDX-License-Identifier: CC0-1.0

//! How a WRITE of one payment connector words a connector nothing resolves, end to end
//! over HTTP.
//!
//! ONE RULE: a connector is addressed only through the manager that holds it
//! (`/payments/managers/{paymentManagerId}/connectors/{paymentConnectorId}`), so an
//! operation that MUTATES the connector that route addresses — the ones the model leaves
//! without `@readonly`, `DeletePaymentConnector` (`DELETE`) and `UpdatePaymentConnector`
//! (`PATCH`) — reports a connector nothing resolves as the modelled 404
//! `ResourceNotFoundException` naming BOTH ids the path carried, each under the label this
//! surface names it with: the fixed text "Payment connector not found: connectorId=", the
//! `paymentConnectorId` from the request URI, the fixed text ", managerId=", and the
//! `paymentManagerId` from the request URI. The `@readonly` read of the same pair
//! (`GetPaymentConnector`) keeps its own unlabelled sentence, so a client branching on one
//! wording is never answered the other.
//!
//! Sources: `smithy_query(query="operation",operation="DeletePaymentConnector,\
//! UpdatePaymentConnector,GetPaymentConnector")` — the three routes, their `@httpLabel`
//! `@required` `paymentManagerId` / `paymentConnectorId`, the `@readonly` trait on the read
//! alone, and the modelled `ResourceNotFoundException` (httpError 404) — and, for the id
//! shapes the rows span, `PaymentConnectorId` (`length 12..211`, pattern
//! `^([0-9a-z_][-]?){1,100}-[0-9a-z]{10}$`) and `PaymentManagerId` (`length 12..211`,
//! pattern `^([0-9a-z][-]?){1,100}-[0-9a-z]{10}$`). The model states no message text, so
//! the wording is the recorded one.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The Region every request in this suite is signed for.
const REGION: &str = "us-east-1";

/// An IAM role ARN inside the modelled `RoleArn` pattern
/// `^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/.+$`.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/PaymentManagerRole";

/// `PaymentConnectorType`'s value `CoinbaseCDP` and the `CredentialsProviderConfiguration`
/// union member that vendor's configuration is carried in
/// (`smithy_query shape=CredentialsProviderConfiguration`).
const TYPE_COINBASE_CDP: &str = "CoinbaseCDP";
const MEMBER_COINBASE_CDP: &str = "coinbaseCDP";

/// A Coinbase CDP `apiKeySecret` in the key format that vendor issues one in: the base64 of
/// an Ed25519 private key, which `CreatePaymentCredentialProvider` refuses a managed value
/// outside of.
const CDP_API_KEY_SECRET: &str =
    "YWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjYWJjZA==";

/// One answer: the HTTP status, the error code `restJson1` puts in `__type`, and the parsed
/// body.
struct Answer {
    status: u16,
    code: String,
    body: Value,
}

impl Answer {
    fn message(&self) -> String {
        text(&self.body, "message")
    }
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// This service and Secrets Manager over one shared engine, the shape
/// `core/router/src/lib.rs` mounts them in, so a credential provider a connector names is
/// one this account really holds.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        Self { router }
    }

    /// One `restJson1` request of this service, signed for [`REGION`].
    async fn call(&self, method: &str, uri: &str, body: Option<&Value>) -> Answer {
        let payload = body.map_or_else(Bytes::new, |value| {
            Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
        });
        let mut request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
                     aws4_request, SignedHeaders=host, Signature=abc"
                ),
            )
            .header("host", "bedrock-agentcore-control.us-east-1.amazonaws.com");
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let request = request.body(payload).expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body: Value = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        Answer {
            status,
            code: body
                .get("__type")
                .and_then(Value::as_str)
                .unwrap_or("<no __type>")
                .rsplit('#')
                .next()
                .unwrap_or_default()
                .to_string(),
            body,
        }
    }

    /// `CreatePaymentManager`: `POST /payments/managers`, and the id it minted.
    async fn create_manager(&self, name: &str) -> String {
        let created = self
            .call(
                "POST",
                "/payments/managers",
                Some(&json!({"name": name, "authorizerType": "AWS_IAM", "roleArn": ROLE_ARN})),
            )
            .await;
        assert_eq!(
            created.status, 202,
            "setup: the payment manager {name:?} must be created, got {} ({})",
            created.status, created.body
        );
        text(&created.body, "paymentManagerId")
    }

    /// `CreatePaymentCredentialProvider` for Coinbase CDP, and the ARN the created provider
    /// reports — the only place a configuration's `credentialProviderArn` comes from.
    async fn create_credential_provider(&self, name: &str) -> String {
        let created = self
            .call(
                "POST",
                "/identities/CreatePaymentCredentialProvider",
                Some(&json!({
                    "name": name,
                    "credentialProviderVendor": TYPE_COINBASE_CDP,
                    "providerConfigurationInput": {"coinbaseCdpConfiguration": {
                        "apiKeyId": format!("{name}-api-key"),
                        "apiKeySecret": CDP_API_KEY_SECRET,
                        "walletSecret": "d2FsbGV0LXNlY3JldA==",
                    }},
                })),
            )
            .await;
        assert_eq!(
            created.status, 201,
            "setup: the credential provider {name:?} must be created, got {} ({})",
            created.status, created.body
        );
        text(&created.body, "credentialProviderArn")
    }

    /// `CreatePaymentConnector`: `POST /payments/managers/{paymentManagerId}/connectors`,
    /// and the id it minted.
    async fn create_connector(&self, payment_manager_id: &str, name: &str, arn: &str) -> String {
        let created = self
            .call(
                "POST",
                &format!("/payments/managers/{payment_manager_id}/connectors"),
                Some(&json!({
                    "name": name,
                    "type": TYPE_COINBASE_CDP,
                    "credentialProviderConfigurations": [
                        {MEMBER_COINBASE_CDP: {"credentialProviderArn": arn}}
                    ],
                })),
            )
            .await;
        assert_eq!(
            created.status, 202,
            "setup: the connector {name:?} must be created, got {} ({})",
            created.status, created.body
        );
        text(&created.body, "paymentConnectorId")
    }

    /// `GetPaymentConnector`: `GET
    /// /payments/managers/{paymentManagerId}/connectors/{paymentConnectorId}`.
    async fn get_connector(&self, payment_manager_id: &str, payment_connector_id: &str) -> Answer {
        self.call(
            "GET",
            &format!("/payments/managers/{payment_manager_id}/connectors/{payment_connector_id}"),
            None,
        )
        .await
    }

    /// `DeletePaymentConnector`: `DELETE
    /// /payments/managers/{paymentManagerId}/connectors/{paymentConnectorId}`, with no
    /// `clientToken`, so nothing but the path decides the answer.
    async fn delete_connector(
        &self,
        payment_manager_id: &str,
        payment_connector_id: &str,
    ) -> Answer {
        self.call(
            "DELETE",
            &format!("/payments/managers/{payment_manager_id}/connectors/{payment_connector_id}"),
            None,
        )
        .await
    }

    /// `UpdatePaymentConnector`: `PATCH
    /// /payments/managers/{paymentManagerId}/connectors/{paymentConnectorId}`, carrying the
    /// smallest body the operation accepts and no `clientToken`, so nothing but the path
    /// decides the answer.
    async fn update_connector(
        &self,
        payment_manager_id: &str,
        payment_connector_id: &str,
    ) -> Answer {
        self.call(
            "PATCH",
            &format!("/payments/managers/{payment_manager_id}/connectors/{payment_connector_id}"),
            Some(&json!({"description": "never applied"})),
        )
        .await
    }
}

/// The sentence a WRITE of one connector owes: the pair the path addressed it by, under the
/// labels this surface names them with.
fn scoped_not_found(payment_connector_id: &str, payment_manager_id: &str) -> String {
    format!(
        "Payment connector not found: connectorId={payment_connector_id}, \
         managerId={payment_manager_id}"
    )
}

/// Assert one refusal: the modelled status, the error code and the message, naming the case
/// and the values actually answered.
fn assert_refusal(case: &str, operation: &str, answer: &Answer, expected: &str) {
    assert_eq!(
        (answer.status, answer.code.as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?} ({operation}): a connector that is not there is the modelled 404 \
         ResourceNotFoundException, got {} {:?} with {}",
        answer.status,
        answer.code,
        answer.body
    );
    assert_eq!(
        answer.message(),
        expected,
        "case {case:?} ({operation}): expected {expected:?}, got {:?}",
        answer.message()
    );
}

/// THE RULE: every write of one connector reports a gap in the pair it was addressed by,
/// naming both ids under their labels, whichever half of the pair resolved to nothing.
///
/// The rows differ along WHICH half is the gap (the connector, the manager, both, and a
/// connector this account holds addressed through a manager it does not), and along the
/// shape of the two ids (the shortest each pattern admits, an underscore stem — which
/// `PaymentConnectorId` admits where `PaymentManagerId` does not — interior hyphens, an
/// all-digit stem, a stored id's stem with a different suffix, and the longest stem the
/// `{1,100}` repetition admits). `DeletePaymentConnector` and `UpdatePaymentConnector` must
/// answer every row identically.
#[tokio::test]
async fn a_write_of_a_connector_nothing_resolves_names_the_pair_it_was_addressed_by() {
    let emulator = Emulator::new();
    let manager_id = emulator.create_manager("scopedManager").await;
    let provider_arn = emulator.create_credential_provider("coinbase-scoped").await;
    let stored_connector = emulator
        .create_connector(&manager_id, "storedConnector", &provider_arn)
        .await;

    // A neighbour of each stored id: the same stem with a different final character, which
    // both patterns admit and nothing was created under.
    let neighbour = |id: &str| {
        let (head, last) = id.split_at(id.len() - 1);
        format!("{head}{}", if last == "a" { "b" } else { "a" })
    };

    let longest_connector = format!("{}-0123456789", "c".repeat(100));
    let longest_manager = format!("{}-0123456789", "m".repeat(100));

    // (case, the manager the path carries, the connector the path carries)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "the shortest connector id the model admits, under a manager that is there",
            manager_id.clone(),
            "a-0123456789".to_string(),
        ),
        (
            "a connector id whose stem carries an underscore",
            manager_id.clone(),
            "my_connector-0123456789".to_string(),
        ),
        (
            "a connector id carrying interior hyphens",
            manager_id.clone(),
            "ab-cd-ef-0123456789".to_string(),
        ),
        (
            "the stored connector's stem with a different suffix",
            manager_id.clone(),
            neighbour(&stored_connector),
        ),
        (
            "the longest connector stem the pattern admits",
            manager_id.clone(),
            longest_connector.clone(),
        ),
        (
            "a connector this account DOES hold, addressed through a manager it does not",
            "nosuchmanager-0123456789".to_string(),
            stored_connector.clone(),
        ),
        (
            "the stored manager's stem with a different suffix",
            neighbour(&manager_id),
            stored_connector.clone(),
        ),
        (
            "the shortest manager id the model admits, and a connector nothing holds",
            "a-0123456789".to_string(),
            longest_connector,
        ),
        (
            "a manager id whose stem is all digits",
            "90210manager-0123456789".to_string(),
            "90210connector-0123456789".to_string(),
        ),
        (
            "the longest manager stem the pattern admits",
            longest_manager,
            "nosuchconnector-0123456789".to_string(),
        ),
    ];

    for (case, manager, connector) in rows {
        let expected = scoped_not_found(&connector, &manager);

        let deleted = emulator.delete_connector(&manager, &connector).await;
        assert_refusal(case, "DeletePaymentConnector", &deleted, &expected);

        let updated = emulator.update_connector(&manager, &connector).await;
        assert_refusal(case, "UpdatePaymentConnector", &updated, &expected);

        assert_eq!(
            deleted.message(),
            updated.message(),
            "case {case:?}: both writes of the pair report the gap in one sentence, so the \
             asking operation cannot appear in it, got {:?} against {:?}",
            deleted.message(),
            updated.message()
        );
    }

    // None of the refusals touched the connector this manager really holds: it still reads
    // back, in a status of its own create rather than going away.
    let held = emulator.get_connector(&manager_id, &stored_connector).await;
    assert_eq!(
        (held.status, text(&held.body, "paymentConnectorId")),
        (200, stored_connector.clone()),
        "case \"the connector this manager holds\": the refusals above changed nothing, got {} \
         with {}",
        held.status,
        held.body
    );
    assert!(
        // `PaymentConnectorStatus`'s members for a create that has not settled and one
        // that has (`smithy_query shape=PaymentConnectorStatus`).
        ["CREATING", "READY"].contains(&text(&held.body, "status").as_str()),
        "case \"the connector this manager holds\": it must still be in a status of its own \
         create, got {}",
        held.body
    );
}

/// The READ of the same pair keeps its own unlabelled sentence: the labelled, manager-scoped
/// form belongs to the writes, so a client branching on one wording is never answered the
/// other.
///
/// The rows differ along which half of the pair is the gap — the connector, the manager, or
/// both.
#[tokio::test]
async fn a_read_of_the_same_pair_keeps_its_unlabelled_sentence() {
    let emulator = Emulator::new();
    let manager_id = emulator.create_manager("readManager").await;
    let absent_manager = "absentmanager-0123456789";

    let rows = [
        (
            "a connector this manager does not hold",
            manager_id.as_str(),
            "nosuchconnector-0123456789",
        ),
        (
            "a manager this account does not hold",
            absent_manager,
            "nosuchconnector-0123456789",
        ),
        (
            "an underscore connector stem under a manager that is not there",
            absent_manager,
            "no_such_connector-9876543210",
        ),
    ];

    for (case, manager, connector) in rows {
        let read = emulator.get_connector(manager, connector).await;
        assert_refusal(
            case,
            "GetPaymentConnector",
            &read,
            &format!("Payment connector not found: {connector}"),
        );

        let written = emulator.delete_connector(manager, connector).await;
        assert_ne!(
            read.message(),
            written.message(),
            "case {case:?}: the read's sentence must stay the unlabelled one the write scopes, \
             got {:?} from both",
            read.message()
        );
        assert_eq!(
            written.message(),
            scoped_not_found(connector, manager),
            "case {case:?}: the write must scope the pair, got {:?}",
            written.message()
        );
    }
}
