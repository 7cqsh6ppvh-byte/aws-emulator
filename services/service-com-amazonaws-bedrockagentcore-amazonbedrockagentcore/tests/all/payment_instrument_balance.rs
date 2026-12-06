// SPDX-License-Identifier: CC0-1.0

//! `GetPaymentInstrumentBalance`, the PAYMENTS plane's balance read.
//!
//! RULE: a balance read answers from the instrument this plane holds — the manager the
//! request names has to be one the account holds (else the plane's own denial), the id has
//! to name an instrument that manager owns on the connector the request named (else the
//! modelled 404 naming the id that resolved to nothing), and the balance reported is the one
//! this emulator holds for that wallet in the token asked for, on the chain asked for, with
//! that token's decimal places and the network family that chain belongs to.
//!
//! The rows differ along what the rule generalises over: which chain the balance is read on
//! (every value `BlockchainChainId` declares), which network the wallet itself was created
//! on, which optional headers the request carries, and — for the refusals — whether the id
//! names no instrument at all, one of another manager, one on another connector, or one
//! under a manager this account no longer holds.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, so the wire shape (routes, status codes, `restJson1` bodies, modelled error codes)
//! is exercised, not just the handler functions.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as agentcorecontrol;

/// The role a payment manager runs under, in the form `RoleArn` publishes as its pattern.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/AgentCorePayments";

/// Two `PaymentConnectorId`s of the modelled form
/// (`^([0-9a-z_][-]?){1,100}-[0-9a-z]{10}$`, length 12..211).
const CONNECTOR: &str = "connector-0123456789";
const OTHER_CONNECTOR: &str = "wallets-9z8y7x6w5v";

/// `PaymentInstrumentType`'s one value (source: `smithy_query(query="shape",
/// shape="PaymentInstrumentType")`).
const INSTRUMENT_TYPE: &str = "EMBEDDED_CRYPTO_WALLET";

/// `InstrumentBalanceToken`'s one value, and the decimal places `TokenBalance` documents for
/// it ("6 for USDC", "USDC base units where 1 USDC = 1000000").
const TOKEN: &str = "USDC";
const TOKEN_DECIMALS: i64 = 6;

/// A `paymentInstrumentId` of the modelled form that no create here ever minted
/// (`^payment-instrument-[0-9a-zA-Z-]{15}$`).
const GHOST_INSTRUMENT_ID: &str = "payment-instrument-00000000ghost12";

/// A manager of the modelled form that no create ever made.
const GHOST_MANAGER_ARN: &str =
    "arn:aws-us-gov:bedrock-agentcore:us-gov-west-1:000000000000:payment-manager/ghost-9z8y7x6w5v";

/// The header each optional `@httpHeader` member of the plane is carried in.
const USER_ID_HEADER: &str = "X-Amzn-Bedrock-AgentCore-Payments-User-Id";
const AGENT_NAME_HEADER: &str = "X-Amzn-Bedrock-AgentCore-Payments-Agent-Name";

/// The emulator plus the two managers a case reads under, and the shared engine so a case
/// can reach the far side of a clock-owed transition without waiting for it.
struct Fixture {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
    manager: String,
    other_manager: String,
}

/// The emulator, with request authentication off so a test signs nothing.
///
/// The AgentCore CONTROL plane is mounted beside this service because it OWNS payment
/// managers: a case that needs one creates a real manager through `CreatePaymentManager`
/// rather than naming an ARN nothing holds.
async fn emulator() -> Fixture {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(agentcorecontrol::EmulatedService::new(Arc::clone(&engine)));
    let manager = create_payment_manager(&router, "balances").await;
    let other_manager = create_payment_manager(&router, "otherbalances").await;
    Fixture {
        router,
        engine,
        manager,
        other_manager,
    }
}

/// Create one payment manager through the control plane and answer the `paymentManagerArn`
/// it minted. `CreatePaymentManager` is `POST /payments/managers`, answering 202.
async fn create_payment_manager(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = send(
        router,
        "/payments/managers",
        json!({"name": name, "authorizerType": "AWS_IAM", "roleArn": ROLE_ARN}),
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 202,
        "the fixture payment manager must be created, got {status} with {created:?}"
    );
    created["paymentManagerArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreatePaymentManager reported no ARN: {created:?}"))
        .to_string()
}

/// Send one POST of the payments plane, with the optional user and agent headers when a case
/// carries them.
async fn send(
    router: &MultiServiceRouter,
    path: &str,
    body: Value,
    user_id: Option<&str>,
    agent_name: Option<&str>,
) -> (u16, Value) {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://bedrock-agentcore.us-east-1.amazonaws.com{path}"
        ))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/bedrock-agentcore/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .header("content-type", "application/json");
    if let Some(user_id) = user_id {
        request = request.header(USER_ID_HEADER, user_id);
    }
    if let Some(agent_name) = agent_name {
        request = request.header(AGENT_NAME_HEADER, agent_name);
    }
    let request = request
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// `CreatePaymentInstrument`: `POST /payments/createPaymentInstrument`, answering 201.
async fn create_instrument(
    router: &MultiServiceRouter,
    manager: &str,
    connector: &str,
    network: &str,
) -> String {
    let (status, created) = send(
        router,
        "/payments/createPaymentInstrument",
        json!({
            "paymentManagerArn": manager,
            "paymentConnectorId": connector,
            "paymentInstrumentType": INSTRUMENT_TYPE,
            "paymentInstrumentDetails": {"embeddedCryptoWallet": {
                "network": network,
                "linkedAccounts": [{"email": {"emailAddress": "wallet.owner@example.com"}}],
            }},
        }),
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 201,
        "the fixture payment instrument must be created, got {status} with {created:?}"
    );
    created["paymentInstrument"]["paymentInstrumentId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreatePaymentInstrument reported no id: {created:?}"))
        .to_string()
}

/// `GetPaymentInstrumentBalance`: `POST /payments/getPaymentInstrumentBalance`.
async fn balance(
    router: &MultiServiceRouter,
    manager: &str,
    connector: &str,
    instrument: &str,
    chain: &str,
    user_id: Option<&str>,
    agent_name: Option<&str>,
) -> (u16, Value) {
    send(
        router,
        "/payments/getPaymentInstrumentBalance",
        json!({
            "paymentManagerArn": manager,
            "paymentConnectorId": connector,
            "paymentInstrumentId": instrument,
            "chain": chain,
            "token": TOKEN,
        }),
        user_id,
        agent_name,
    )
    .await
}

/// `ListPaymentInstruments`: `POST /payments/listPaymentInstruments`, so a balance read can
/// be checked against the instrument the plane itself reports.
async fn list_instruments(router: &MultiServiceRouter, manager: &str) -> (u16, Value) {
    send(
        router,
        "/payments/listPaymentInstruments",
        json!({"paymentManagerArn": manager}),
        None,
        None,
    )
    .await
}

fn error_code(body: &Value) -> &str {
    body.get("__type").and_then(Value::as_str).unwrap_or("")
}

fn message(body: &Value) -> &str {
    body.get("message").and_then(Value::as_str).unwrap_or("")
}

/// A balance read reports the balance this plane holds for the instrument it addressed, in
/// the token asked for and on the chain asked for, with the network family that chain
/// belongs to.
///
/// Rows span every value of `BlockchainChainId` (BASE | BASE_SEPOLIA | ETHEREUM | SOLANA |
/// SOLANA_DEVNET, source: `smithy_query(query="shape", shape="BlockchainChainId")`) against
/// the two `CryptoWalletNetwork` values a wallet can be created on, and carry the optional
/// user and agent headers on some rows and not others.
#[tokio::test]
async fn a_balance_read_reports_the_held_balance_for_the_chain_it_asks_about() {
    let Fixture {
        router, manager, ..
    } = emulator().await;

    // (the chain read, the network family it belongs to)
    let chains = [
        ("BASE", "ETHEREUM"),
        ("BASE_SEPOLIA", "ETHEREUM"),
        ("ETHEREUM", "ETHEREUM"),
        ("SOLANA", "SOLANA"),
        ("SOLANA_DEVNET", "SOLANA"),
    ];

    for wallet_network in ["ETHEREUM", "SOLANA"] {
        let instrument = create_instrument(&router, &manager, CONNECTOR, wallet_network).await;
        for (chain, network) in chains {
            let case = format!("a {wallet_network} wallet read on {chain}");
            // Half the rows carry the plane's optional headers, half carry none.
            let (user_id, agent_name) = if chain.starts_with("BASE") {
                (Some("balance-reader"), Some("checkout-agent"))
            } else {
                (None, None)
            };
            let (status, body) = balance(
                &router,
                &manager,
                CONNECTOR,
                &instrument,
                chain,
                user_id,
                agent_name,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with {body:?}"
            );
            assert_eq!(
                body["paymentInstrumentId"].as_str(),
                Some(instrument.as_str()),
                "case {case:?}: expected the instrument read to be reported, got {body:?}"
            );
            let reported = &body["tokenBalance"];
            assert_eq!(
                reported["chain"].as_str(),
                Some(chain),
                "case {case:?}: expected the chain asked about, got {reported:?}"
            );
            assert_eq!(
                reported["network"].as_str(),
                Some(network),
                "case {case:?}: expected the network family {network:?}, got {reported:?}"
            );
            assert_eq!(
                reported["token"].as_str(),
                Some(TOKEN),
                "case {case:?}: expected the token asked about, got {reported:?}"
            );
            assert_eq!(
                reported["decimals"].as_i64(),
                Some(TOKEN_DECIMALS),
                "case {case:?}: expected {TOKEN_DECIMALS} decimal places, got {reported:?}"
            );
            // Nothing in this emulator moves funds into or out of an embedded wallet, so the
            // amount a held instrument reports is the zero base units it was created with —
            // and it is reported as a string, the smallest denomination of the token.
            assert_eq!(
                reported["amount"].as_str(),
                Some("0"),
                "case {case:?}: expected the balance this plane holds, got {reported:?}"
            );
        }
    }
}

/// The instrument a balance read reports on is the one the plane itself holds: every
/// instrument the listing reports answers a balance read, and the read names that same id
/// back.
#[tokio::test]
async fn every_listed_instrument_answers_a_balance_read() {
    let Fixture {
        router, manager, ..
    } = emulator().await;
    let first = create_instrument(&router, &manager, CONNECTOR, "ETHEREUM").await;
    let second = create_instrument(&router, &manager, OTHER_CONNECTOR, "SOLANA").await;

    let (status, listed) = list_instruments(&router, &manager).await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from ListPaymentInstruments, got {status} with {listed:?}"
    );
    let page = listed["paymentInstruments"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        page.len(),
        2,
        "expected both created instruments to be listed, got {listed:?}"
    );

    for summary in &page {
        let id = summary["paymentInstrumentId"].as_str().unwrap_or_default();
        let connector = summary["paymentConnectorId"].as_str().unwrap_or_default();
        let (status, body) = balance(
            &router,
            &manager,
            connector,
            id,
            "BASE",
            None,
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {id:?}: expected HTTP 200 from GetPaymentInstrumentBalance, got {status} with \
             {body:?}"
        );
        assert_eq!(
            body["paymentInstrumentId"].as_str(),
            Some(id),
            "case {id:?}: expected the balance read to name the instrument listed, got {body:?}"
        );
    }
    assert!(
        first != second,
        "the fixture must create two distinct instruments, got {first:?} twice"
    );
}

/// A balance read of an instrument this plane holds none of is refused 404
/// `ResourceNotFoundException`, and the sentence names the id that resolved to nothing.
///
/// Rows differ along WHY the id addresses no instrument of the request: nothing ever created
/// it, it belongs to another manager, or it draws on another connector.
#[tokio::test]
async fn a_balance_read_of_an_instrument_this_plane_holds_none_of_is_refused_404() {
    let Fixture {
        router,
        manager,
        other_manager,
        ..
    } = emulator().await;
    let held = create_instrument(&router, &manager, CONNECTOR, "ETHEREUM").await;
    let elsewhere = create_instrument(&router, &other_manager, CONNECTOR, "ETHEREUM").await;

    // (case, the manager read under, the connector named, the instrument named)
    let cases: Vec<(&str, &str, &str, &str)> = vec![
        (
            "an id nothing ever created",
            manager.as_str(),
            CONNECTOR,
            GHOST_INSTRUMENT_ID,
        ),
        (
            "an instrument of another manager",
            manager.as_str(),
            CONNECTOR,
            elsewhere.as_str(),
        ),
        (
            "an instrument drawn on another connector",
            manager.as_str(),
            OTHER_CONNECTOR,
            held.as_str(),
        ),
    ];

    for (case, read_under, connector, instrument) in cases {
        let (status, body) = balance(
            &router,
            read_under,
            connector,
            instrument,
            "BASE",
            None,
            None,
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body:?}"
        );
        assert_eq!(
            message(&body),
            format!("Payment instrument not found: {instrument}"),
            "case {case:?}: expected the refusal to name the instrument, got {:?}",
            message(&body)
        );
    }
}

/// A balance read under a payment manager the account does not hold is denied in the
/// payments plane's own sentence, before any instrument is looked up — so a manager the
/// clock has already removed answers the denial rather than reporting on the instruments it
/// used to own.
///
/// Rows differ along why the manager is not held: it was never created, or its deletion has
/// been accepted and the removal the clock owed it has come due.
#[tokio::test]
async fn a_balance_read_under_a_manager_the_account_does_not_hold_is_denied() {
    let Fixture {
        router,
        engine,
        manager,
        ..
    } = emulator().await;
    let held = create_instrument(&router, &manager, CONNECTOR, "ETHEREUM").await;

    // A manager no create ever made.
    let (status, body) = balance(
        &router,
        GHOST_MANAGER_ARN,
        CONNECTOR,
        GHOST_INSTRUMENT_ID,
        "BASE",
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 403,
        "case \"a manager nothing created\": expected HTTP 403, got {status} with {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "AccessDeniedException",
        "case \"a manager nothing created\": expected AccessDeniedException, got {body:?}"
    );
    assert_eq!(
        message(&body),
        "Payment manager not found",
        "case \"a manager nothing created\": expected the plane's own sentence, got {:?}",
        message(&body)
    );

    // The manager the instrument belongs to is deleted through the plane that owns it, and
    // the removal the clock owes it is made due by moving that owed instant into the past —
    // nothing sleeps for it.
    let manager_id = manager
        .rsplit('/')
        .next()
        .expect("the manager ARN names its id")
        .to_string();
    let (status, deleted) = delete_payment_manager(&router, &manager_id).await;
    assert_eq!(
        status, 202,
        "the fixture manager must accept its deletion, got {status} with {deleted:?}"
    );
    age_manager_removal(&engine, &manager_id, Duration::from_secs(3600));

    let (status, body) = balance(
        &router,
        &manager,
        CONNECTOR,
        &held,
        "BASE",
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 403,
        "case \"a manager the clock has removed\": expected HTTP 403, got {status} with {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "AccessDeniedException",
        "case \"a manager the clock has removed\": expected AccessDeniedException, got {body:?}"
    );
    assert_eq!(
        message(&body),
        "Payment manager not found",
        "case \"a manager the clock has removed\": expected the plane's own sentence, got {:?}",
        message(&body)
    );
}

/// `DeletePaymentManager`: `DELETE /payments/managers/{paymentManagerId}`, answering 202.
async fn delete_payment_manager(
    router: &MultiServiceRouter,
    payment_manager_id: &str,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("DELETE")
        .uri(format!(
            "https://bedrock-agentcore.us-east-1.amazonaws.com/payments/managers/{payment_manager_id}"
        ))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/bedrock-agentcore/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .body(bytes::Bytes::new())
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Move the instant a deleted payment manager's removal is owed at `by` further into the
/// past, so a case reaches the far side of that span without waiting for it.
fn age_manager_removal(engine: &engine::InMemoryEngine, payment_manager_id: &str, by: Duration) {
    let state = agentcorecontrol::state::service_state(engine).expect("the control plane state");
    let mut store = state.lock();
    let manager = store
        .payment_managers
        .get_mut(payment_manager_id)
        .expect("the payment manager that was just deleted");
    manager.removal_due_at = manager.removal_due_at.map(|due| due - by);
}
