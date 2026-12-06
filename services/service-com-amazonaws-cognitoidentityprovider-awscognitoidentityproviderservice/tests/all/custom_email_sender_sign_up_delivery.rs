// SPDX-License-Identifier: CC0-1.0

//! The sign-up code a pool's custom email sender is handed, read by the function a client
//! really deploys for this trigger: a forwarder that puts the event it was handed on a queue.
//!
//! The rule pinned here: on a pool whose `LambdaConfig` carries a `CustomEmailSender` — "this
//! trigger routes all email notifications from a user pool to a Lambda function"
//! (`LambdaConfigType$CustomEmailSender`, this service's model) — that function is the WHOLE
//! delivery path of the medium. So:
//!
//! * every registration that owes a confirmation hands its code to that function, encrypted
//!   under the pool's own key ("Amazon Cognito uses the key to encrypt codes and temporary
//!   passwords sent to `CustomEmailSender` and `CustomSMSSender`",
//!   `LambdaConfigType$KMSKeyID`), and the code the function was handed is the credential
//!   `ConfirmSignUp` accepts — a holder of the pool's key recovers it out of the delivered
//!   message alone, and nothing else of the pool reports that code;
//! * a registration whose code could NOT be handed over — the invocation did not reach the
//!   function at all — delivered nothing, because there is no other channel the message could
//!   have travelled on. Such a sign-up answers the trigger's own failure
//!   (`UnexpectedLambdaException`, "an unexpected exception with Lambda") rather than
//!   announcing a delivery, and nobody can confirm the account it registered.
//!
//! Beside them, the rule the confirmation of such a registration is held to on a pool that
//! ALIASES the address: "if your user pool configures the email as an alias and the email
//! already belongs to an existing alias, this request returns an `AliasExistsException` error"
//! (`ConfirmSignUp` in this service's model). So a second registrant that presents an address
//! another CONFIRMED user already holds is handed its own code all the same — the registration
//! is accepted and the code delivered — and the confirmation that would take the alias is the
//! call that is refused.
//!
//! The delivered rows differ along what the registration's address is to the pool: an address
//! no user holds, the same address once its holder has confirmed it (the collision), and a
//! fresh address after it. Every row drives the same sign-up against the same pool, so the
//! only thing that differs is the address — and each row asserts both halves: the delivery the
//! function received, and what the code it carried then did.
//!
//! The trigger function here is a `python3.12` one that forwards the event's `triggerSource`,
//! `userName` and `code` to a queue and decrypts nothing, which is how a client that wants the
//! code OUTSIDE the function writes one — so the message this service wrote is read by its
//! holder of the key rather than by the function, and the code is never read out of anything
//! but that message. It is deployed through the one spelling of a trigger function's
//! deployment this crate has (`crate::custom_email_sender_node_handler::Deployment`).

use std::sync::Arc;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use crate::custom_email_sender_node_handler::{
    cognito, create_runtime_function, kms, next_report, ok, opened_code, refusal, router, sqs,
    Deployment, GOOD_PASSWORD, REGION,
};

/// How many decimal digits a sign-up's confirmation code carries.
const VERIFICATION_CODE_DIGITS: usize = 6;

/// The `triggerSource` every delivered row carries: the trigger's own name and the stage that
/// issued the code.
const SIGN_UP_SOURCE: &str = "CustomEmailSender_SignUp";

/// The one sentence `ConfirmSignUp` refuses a value that would take another user's alias with
/// (`AliasExistsException`).
const ALIAS_TAKEN_MESSAGE: &str = "An account with the given email already exists.";

/// The one sentence a code that is not the outstanding one is refused with
/// (`CodeMismatchException`).
const MISMATCH_MESSAGE: &str = "Invalid verification code provided, please try again.";

/// How Amazon Cognito states that a trigger's invocation produced no answer from the function:
/// the trigger's name, then the error the invocation itself failed with.
const INVOCATION_FAILED_PREFIX: &str = "CustomEmailSender invocation failed due to error ";

/// The deployment of the forwarder: a `python3.12` function reading the queue out of its own
/// environment.
fn forwarder_deployment(queue_url: &str) -> Deployment<'_> {
    Deployment {
        runtime: "python3.12",
        module: "sender.py",
        handler: "sender.handler",
        variables: json!({ "CODE_QUEUE": queue_url }),
    }
}

/// The handler the trigger function runs: it forwards what it was handed to a queue and
/// decrypts nothing, so the code travels on exactly as this service wrote it.
const FORWARDER: &str = r#"
import json, os, boto3

_sqs = boto3.client("sqs")


def handler(event, context):
    _sqs.send_message(
        QueueUrl=os.environ["CODE_QUEUE"],
        MessageBody=json.dumps({
            "source": event["triggerSource"],
            "user": event["userName"],
            "code": event["request"].get("code"),
        }),
    )
    return event
"#;

/// What `AdminGetUser` reports `attribute` as for `username`, or `<absent>`.
async fn attribute_of(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    username: &str,
    attribute: &str,
) -> String {
    let read = ok(
        router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    read["UserAttributes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|held| held["Name"].as_str() == Some(attribute))
        .and_then(|held| held["Value"].as_str())
        .unwrap_or("<absent>")
        .to_string()
}

/// What `AdminGetUser` reports as `username`'s status.
async fn status_of(router: &MultiServiceRouter, user_pool_id: &str, username: &str) -> String {
    let read = ok(
        router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    read["UserStatus"].as_str().unwrap_or("<absent>").to_string()
}

/// The pool every row of a test registers in: it auto-verifies and ALIASES `email`, and routes
/// that medium's messages to `function_arn` with `key_arn` wrapping the codes.
async fn sender_pool(
    router: &MultiServiceRouter,
    pool_name: &str,
    client_name: &str,
    function_arn: &str,
    key_arn: &str,
) -> (String, String) {
    let pool = ok(
        router,
        "CreateUserPool",
        &json!({
            "PoolName": pool_name,
            "AutoVerifiedAttributes": ["email"],
            "AliasAttributes": ["email"],
            "LambdaConfig": {
                "CustomEmailSender": { "LambdaVersion": "V1_0", "LambdaArn": function_arn },
                "KMSKeyID": key_arn,
            },
        }),
    )
    .await;
    let user_pool_id = pool["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {pool}"))
        .to_string();
    let client = ok(
        router,
        "CreateUserPoolClient",
        &json!({ "UserPoolId": user_pool_id, "ClientName": client_name }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {client}"))
        .to_string();
    (user_pool_id, client_id)
}

/// What a row expects of the confirmation the delivered code is presented to.
#[derive(Clone, Copy, Debug)]
enum Confirms {
    /// The code completes the registration.
    Accepted,
    /// The confirmation would take an alias another CONFIRMED user holds, so it is refused
    /// `AliasExistsException` and the account stays unconfirmed.
    AliasTaken,
}

/// One row: who registers, at which address, and what the delivered code then does.
struct Row {
    /// The case every assertion of this row names.
    case: &'static str,
    /// The name the registration is made under.
    username: &'static str,
    /// Which address it presents: `None` for one of this row's own, `Some(user)` for the
    /// address `user` already holds.
    shares_with: Option<&'static str>,
    /// What the confirmation of this registration earns.
    confirms: Confirms,
}

/// RULE: every sign-up that owes a confirmation on a pool configuring a `CustomEmailSender`
/// hands its code to that function encrypted under the pool's key, and that code is the one
/// `ConfirmSignUp` accepts — including the registration whose address another user already
/// holds, whose confirmation is then the call refused `AliasExistsException`.
#[tokio::test]
async fn every_sign_up_hands_its_code_to_the_pools_custom_email_sender() {
    let rows = [
        Row {
            case: "an address no user of the pool holds",
            username: "holder",
            shares_with: None,
            confirms: Confirms::Accepted,
        },
        Row {
            case: "an address a CONFIRMED user holds as its verified alias",
            username: "twin-of-a-confirmed-user",
            shares_with: Some("holder"),
            confirms: Confirms::AliasTaken,
        },
        Row {
            case: "an address of its own again, after the collision",
            username: "later-holder",
            shares_with: None,
            confirms: Confirms::Accepted,
        },
    ];

    let router = router();
    let queue = sqs(
        &router,
        "CreateQueue",
        &json!({ "QueueName": "sign-up-codes" }),
    )
    .await;
    let queue_url = queue["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateQueue must mint a URL, got {queue}"))
        .to_string();
    let created = kms(
        &router,
        "CreateKey",
        &json!({ "Description": "the custom sender's key" }),
    )
    .await;
    let key_arn = created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateKey must mint a key ARN, got {created}"))
        .to_string();
    let function_arn = create_runtime_function(
        &router,
        "sign-up-code-forwarder",
        &forwarder_deployment(&queue_url),
        FORWARDER,
    )
    .await;
    let (user_pool_id, client_id) = sender_pool(
        &router,
        "custom-sender-alias-pool",
        "alias-app",
        &function_arn,
        &key_arn,
    )
    .await;

    let mut delivered: Vec<String> = Vec::new();
    for row in &rows {
        let case = row.case;
        let address = match row.shares_with {
            Some(holder) => format!("{holder}@example.test"),
            None => format!("{}@example.test", row.username),
        };

        // The registration is accepted whatever the address is to the pool, and it reports the
        // delivery of the address's own code.
        let registered = ok(
            &router,
            "SignUp",
            &json!({
                "ClientId": client_id,
                "Username": row.username,
                "Password": GOOD_PASSWORD,
                "UserAttributes": [{ "Name": "email", "Value": address }],
            }),
        )
        .await;
        assert_eq!(
            (
                registered["UserConfirmed"].as_bool(),
                registered["CodeDeliveryDetails"]["DeliveryMedium"].as_str(),
                registered["CodeDeliveryDetails"]["AttributeName"].as_str(),
            ),
            (Some(false), Some("EMAIL"), Some("email")),
            "case {case:?}: expected an unconfirmed registration owing an emailed code, got \
             {registered}"
        );

        // The delivery the function received: this stage's own trigger source, the account the
        // registration stored, and the code — which is readable only by a holder of the pool's
        // key, out of the message this service wrote.
        let report = next_report(&router, case, &queue_url).await;
        assert_eq!(
            (report["source"].as_str(), report["user"].as_str()),
            (Some(SIGN_UP_SOURCE), Some(row.username)),
            "case {case:?}: expected the sign-up's own delivery for this account, got {report}"
        );
        let encrypted = report["code"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: expected a code in the delivery, got {report}")
        });
        let code = opened_code(&router, case, encrypted, &key_arn).await;
        assert!(
            code.len() == VERIFICATION_CODE_DIGITS
                && code.chars().all(|digit| digit.is_ascii_digit()),
            "case {case:?}: expected the {VERIFICATION_CODE_DIGITS} digits a confirmation code \
             carries, got {code:?}"
        );
        assert!(
            !delivered.contains(&code),
            "case {case:?}: expected a code of this registration's own, got one already \
             delivered ({code:?})"
        );
        delivered.push(code.clone());

        // And what that code does at the confirmation is decided by the address, not by the
        // delivery: the code is the right one either way.
        let (status, answered) = cognito(
            &router,
            "ConfirmSignUp",
            &json!({
                "ClientId": client_id,
                "Username": row.username,
                "ConfirmationCode": code,
            }),
        )
        .await;
        match row.confirms {
            Confirms::Accepted => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the delivered code to confirm the account, got \
                     {status} with {answered}"
                );
                assert_eq!(
                    attribute_of(&router, &user_pool_id, row.username, "email_verified").await,
                    "true",
                    "case {case:?}: expected the confirmation to verify the address"
                );
            }
            Confirms::AliasTaken => {
                assert_eq!(
                    (status, refusal(&answered)),
                    (
                        400,
                        (
                            "AliasExistsException".to_string(),
                            ALIAS_TAKEN_MESSAGE.to_string()
                        )
                    ),
                    "case {case:?}: expected the confirmation that would take the alias to be \
                     refused, got {status} with {answered}"
                );
                assert_eq!(
                    attribute_of(&router, &user_pool_id, row.username, "email_verified").await,
                    "false",
                    "case {case:?}: expected the refused confirmation to verify nothing"
                );
            }
        }
    }
}

/// Cognito and the key service over one shared engine, with NO Lambda beside them: an
/// emulator in which the function a pool's `LambdaConfig` names cannot be reached at all.
///
/// The invocation is then not refused BY Lambda — there is nothing to refuse it — so what the
/// dispatch gets back is no answer from the function at all, which is the state this test is
/// about. Amazon SQS is mounted so the test can see that NOTHING was delivered, by the queue a
/// reachable function would have forwarded to staying empty.
fn router_without_lambda() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// RULE, at the boundary of the same rule: a code that could NOT be handed to the pool's
/// custom sender was not delivered at all, because that function is the whole delivery path of
/// the medium. So the sign-up answers the trigger's own failure instead of announcing a
/// delivery — and the account it registered stays unconfirmable, since nobody was handed the
/// code a confirmation answers.
#[tokio::test]
async fn a_sign_up_whose_custom_sender_was_never_reached_announces_no_delivery() {
    let router = router_without_lambda();
    let queue = sqs(
        &router,
        "CreateQueue",
        &json!({ "QueueName": "never-reached-codes" }),
    )
    .await;
    let queue_url = queue["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateQueue must mint a URL, got {queue}"))
        .to_string();
    let created = kms(
        &router,
        "CreateKey",
        &json!({ "Description": "the custom sender's key" }),
    )
    .await;
    let key_arn = created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateKey must mint a key ARN, got {created}"))
        .to_string();
    // A well-formed function ARN of this account: the pool's configuration names a function,
    // and what makes it unreachable is that this emulator serves no Lambda at all.
    let function_arn = format!(
        "arn:aws:lambda:{REGION}:{}:function:unreachable-sender",
        engine::emulator_account_id()
    );
    let (user_pool_id, client_id) = sender_pool(
        &router,
        "unreachable-sender-pool",
        "unreachable-app",
        &function_arn,
        &key_arn,
    )
    .await;

    let (status, answered) = cognito(
        &router,
        "SignUp",
        &json!({
            "ClientId": client_id,
            "Username": "unreachable",
            "Password": GOOD_PASSWORD,
            "UserAttributes": [{ "Name": "email", "Value": "unreachable@example.test" }],
        }),
    )
    .await;
    let (class, message) = refusal(&answered);
    assert_eq!(
        (status, class.as_str()),
        (400, "UnexpectedLambdaException"),
        "expected the trigger's own failure rather than a reported delivery, got {status} with \
         {answered}"
    );
    assert!(
        message.starts_with(INVOCATION_FAILED_PREFIX) && message.ends_with('.'),
        "expected the sentence of an invocation that produced no answer, got {message:?}"
    );
    assert!(
        answered.get("CodeDeliveryDetails").is_none(),
        "a refused sign-up announces no delivery, got {answered}"
    );

    // Nothing was delivered anywhere: the queue a reachable function would have forwarded to
    // is empty, so there is no code in anybody's hands.
    let drained = sqs(
        &router,
        "ReceiveMessage",
        &json!({ "QueueUrl": queue_url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    assert!(
        drained.get("Messages").is_none(),
        "expected nothing to have been delivered, got {drained}"
    );

    // And the account the registration stored cannot be confirmed by anyone: a confirmation
    // answers the code the message would have carried, and no message was sent.
    assert_eq!(
        status_of(&router, &user_pool_id, "unreachable").await,
        "UNCONFIRMED",
        "expected the registered account to still owe its confirmation"
    );
    let (status, refused) = cognito(
        &router,
        "ConfirmSignUp",
        &json!({
            "ClientId": client_id,
            "Username": "unreachable",
            "ConfirmationCode": "135790",
        }),
    )
    .await;
    assert_eq!(
        (status, refusal(&refused)),
        (
            400,
            (
                "CodeMismatchException".to_string(),
                MISMATCH_MESSAGE.to_string()
            )
        ),
        "expected a confirmation of the undelivered code to be refused, got {status} with \
         {refused}"
    );
    assert_eq!(
        status_of(&router, &user_pool_id, "unreachable").await,
        "UNCONFIRMED",
        "expected the account to stay unconfirmed"
    );
}
