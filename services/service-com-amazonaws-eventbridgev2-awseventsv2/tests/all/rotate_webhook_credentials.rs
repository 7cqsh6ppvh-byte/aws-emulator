// SPDX-License-Identifier: CC0-1.0

//! `RotateWebhookCredentials`: the credential a webhook EventSource authenticates its
//! provider with, re-staked in AWS Secrets Manager.
//!
//! RULE 1 — a rotation WRITES a new credential into the secret the EventSource already
//! holds and leaves that secret's identity alone: "The ARN of the AWS Secrets Manager
//! secret that holds the credential. It doesn't change when the credential is rotated"
//! (`RotateWebhookCredentialsResponse$SecretArn`). The value is the one the request
//! supplied, or one the service generates — "If you supply Credential, EventBridge uses
//! that value. Otherwise, EventBridge generates one" — and for HTTP Basic "only the
//! password changes. The username does not change".
//!
//! RULE 2 — the request's `Credential` must match how the EventSource authenticates: "If
//! you set a member that does not match the authentication type, EventBridge returns
//! InvalidInputException".
//!
//! RULE 3 — a rotation is idempotent on its `ClientToken`: "A retry with the same
//! ClientToken within 8 hours returns the same result and does not rotate again", and the
//! same token carrying another credential is the `IdempotentParameterMismatchException`
//! the operation models. A revoked EventSource takes no rotation at all
//! (`InvalidStateException`), and rotating one EventSource "too many times in 24 hours"
//! is refused with `LimitExceededException`.
//!
//! Every assertion about what the credential IS is made where the credential lives: on the
//! secret Secrets Manager holds, which is mounted beside this service on one engine.
//!
//! The rows span what the rules generalise over: all three authentication types, a supplied
//! credential and a generated one, and one case per class of refusal.

use engine::InMemoryEngine;
use serde_json::json;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::revoke_resource::RevokeResource;
use eventsv2::ops::rotate_webhook_credentials::RotateWebhookCredentials;
use eventsv2::ops::types::{
    RevokeResourceInput, RotateWebhookCredentialsInput, WebhookAuthConfiguration, WebhookCredential,
};

use crate::modelled_input_refusal::{
    fresh_client_token, refusal, rendered, INVALID_INPUT_EXCEPTION,
};
use crate::webhook_event_source::{basic_http, hmac, static_token, webhook, Webhooks};

/// The error shapes a refused rotation answers with.
const IDEMPOTENT_PARAMETER_MISMATCH_EXCEPTION: &str = "IdempotentParameterMismatchException";
const INVALID_STATE_EXCEPTION: &str = "InvalidStateException";
const LIMIT_EXCEEDED_EXCEPTION: &str = "LimitExceededException";

/// A rotation of `event_source_arn`, carrying `credential` and a fresh token.
fn rotate(
    event_source_arn: &str,
    credential: Option<WebhookCredential>,
) -> RotateWebhookCredentialsInput {
    RotateWebhookCredentialsInput {
        event_source_arn: event_source_arn.to_string(),
        credential,
        client_token: Some(fresh_client_token()),
    }
}

#[tokio::test]
async fn a_rotation_stakes_a_new_credential_and_keeps_the_secret() {
    let wire = Webhooks::new();

    // (case, how the source authenticates, the credential a rotation supplies or `None`
    // for one the service generates, the member the secret holds the value under)
    let rows: Vec<(&str, WebhookAuthConfiguration, Option<WebhookCredential>, &str)> = vec![
        (
            "a static token the rotation supplies",
            static_token(Some("the-first-token")),
            Some(WebhookCredential::StaticTokenSecretValue(
                "the-rotated-token".to_string(),
            )),
            "StaticTokenSecretValue",
        ),
        (
            "a static token the service generates",
            static_token(Some("the-first-token")),
            None,
            "StaticTokenSecretValue",
        ),
        (
            "an HTTP Basic password the rotation supplies",
            basic_http(Some(("provider", "the-first-password"))),
            Some(WebhookCredential::BasicHttpPassword(
                "the-rotated-password".to_string(),
            )),
            "BasicHttpPassword",
        ),
        (
            "an HTTP Basic password the service generates",
            basic_http(Some(("provider", "the-first-password"))),
            None,
            "BasicHttpPassword",
        ),
        (
            "an HMAC key the rotation supplies",
            hmac(Some("the-first-signing-key")),
            Some(WebhookCredential::HmacSecretValue(
                "the-rotated-signing-key".to_string(),
            )),
            "HmacSecretValue",
        ),
        (
            "an HMAC key the service generates",
            hmac(Some("the-first-signing-key")),
            None,
            "HmacSecretValue",
        ),
    ];

    for (index, (case, auth, credential, member)) in rows.into_iter().enumerate() {
        let name = format!("rotated-webhook-{index}");
        let is_basic = matches!(auth, WebhookAuthConfiguration::BasicHttpAuthConfiguration(_));
        let (arn, secret_arn) = wire.webhook_source(case, &name, webhook(auth)).await;
        let before = wire.credential(case, &secret_arn).await;
        let supplied = credential.as_ref().map(|credential| match credential {
            WebhookCredential::StaticTokenSecretValue(value)
            | WebhookCredential::BasicHttpPassword(value)
            | WebhookCredential::HmacSecretValue(value) => value.clone(),
        });

        let rotated = wire
            .ok::<RotateWebhookCredentials<InMemoryEngine>>(case, &rotate(&arn, credential))
            .await;
        assert_eq!(
            rotated.secret_arn, secret_arn,
            "case {case:?}: a rotation leaves the SecretArn unchanged"
        );

        let after = wire.credential(case, &secret_arn).await;
        let held = after[member]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the secret holds {member}, got {after}"))
            .to_string();
        match supplied {
            Some(supplied) => assert_eq!(
                held, supplied,
                "case {case:?}: the secret must hold the supplied credential, got {held:?}"
            ),
            None => assert_ne!(
                Some(held.as_str()),
                before[member].as_str(),
                "case {case:?}: a generated credential must replace the one that was there"
            ),
        }
        if is_basic {
            assert_eq!(
                after["Username"], before["Username"],
                "case {case:?}: only the password changes; the username does not"
            );
        }
    }
}

#[tokio::test]
async fn a_retry_with_the_same_token_does_not_rotate_again() {
    let wire = Webhooks::new();

    // (case, the credential both calls carry)
    let rows: Vec<(&str, Option<WebhookCredential>)> = vec![
        (
            "a retry of a supplied credential",
            Some(WebhookCredential::StaticTokenSecretValue(
                "the-retried-token".to_string(),
            )),
        ),
        ("a retry of a generated credential", None),
    ];

    for (index, (case, credential)) in rows.into_iter().enumerate() {
        let name = format!("replayed-rotation-{index}");
        let (arn, secret_arn) = wire
            .webhook_source(case, &name, webhook(static_token(Some("the-first-token"))))
            .await;
        let token = fresh_client_token();
        let request = RotateWebhookCredentialsInput {
            event_source_arn: arn.clone(),
            credential: credential.clone(),
            client_token: Some(token.clone()),
        };

        let first = wire
            .ok::<RotateWebhookCredentials<InMemoryEngine>>(case, &request)
            .await;
        let after_first = wire.credential(case, &secret_arn).await;
        let again = wire
            .ok::<RotateWebhookCredentials<InMemoryEngine>>(case, &request)
            .await;
        assert_eq!(
            again.secret_arn, first.secret_arn,
            "case {case:?}: a retry answers the same SecretArn"
        );
        assert_eq!(
            wire.credential(case, &secret_arn).await,
            after_first,
            "case {case:?}: a retry must not rotate again, so the credential is unchanged"
        );

        // The SAME token with a DIFFERENT credential is a different request.
        let (status, body) = wire
            .call::<RotateWebhookCredentials<InMemoryEngine>>(&RotateWebhookCredentialsInput {
                event_source_arn: arn.clone(),
                credential: Some(WebhookCredential::StaticTokenSecretValue(
                    "another-token-entirely".to_string(),
                )),
                client_token: Some(token),
            })
            .await;
        assert_eq!(
            status, 409,
            "case {case:?}: a reused token with other parameters must answer 409, got {status} \
             with {:?}",
            rendered(&body)
        );
        let (code, message) = refusal(case, &body);
        assert_eq!(
            (code.as_str(), message.as_str()),
            (
                IDEMPOTENT_PARAMETER_MISMATCH_EXCEPTION,
                eventsv2::state::IDEMPOTENT_PARAMETER_MISMATCH_MESSAGE
            ),
            "case {case:?}: expected the idempotency mismatch, got {code:?} {message:?}"
        );
        assert_eq!(
            wire.credential(case, &secret_arn).await,
            after_first,
            "case {case:?}: a refused rotation writes nothing"
        );
    }
}

#[tokio::test]
async fn a_credential_of_another_authentication_type_is_refused() {
    let wire = Webhooks::new();

    // (case, how the source authenticates, the credential member a rotation states, the
    // whole `Message` the refusal carries)
    let rows: Vec<(&str, WebhookAuthConfiguration, WebhookCredential, &str)> = vec![
        (
            "an HMAC key for a static-token source",
            static_token(None),
            WebhookCredential::HmacSecretValue("a-signing-key".to_string()),
            "Credential.HmacSecretValue does not match this EventSource's authentication type; \
             expected Credential.StaticTokenSecretValue",
        ),
        (
            "a static token for an HTTP Basic source",
            basic_http(None),
            WebhookCredential::StaticTokenSecretValue("a-token".to_string()),
            "Credential.StaticTokenSecretValue does not match this EventSource's authentication \
             type; expected Credential.BasicHttpPassword",
        ),
        (
            "an HTTP Basic password for an HMAC source",
            hmac(None),
            WebhookCredential::BasicHttpPassword("a-password".to_string()),
            "Credential.BasicHttpPassword does not match this EventSource's authentication type; \
             expected Credential.HmacSecretValue",
        ),
    ];

    for (index, (case, auth, credential, message)) in rows.into_iter().enumerate() {
        let name = format!("mismatched-credential-{index}");
        let (arn, secret_arn) = wire.webhook_source(case, &name, webhook(auth)).await;
        let before = wire.credential(case, &secret_arn).await;

        let (status, body) = wire
            .call::<RotateWebhookCredentials<InMemoryEngine>>(&rotate(&arn, Some(credential)))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: the rotation must answer 400, got {status} with {:?}",
            rendered(&body)
        );
        let (code, answered) = refusal(case, &body);
        assert_eq!(
            (code.as_str(), answered.as_str()),
            (INVALID_INPUT_EXCEPTION, message),
            "case {case:?}: expected {INVALID_INPUT_EXCEPTION} {message:?}"
        );
        assert_eq!(
            wire.credential(case, &secret_arn).await,
            before,
            "case {case:?}: a refused rotation writes nothing"
        );
    }
}

#[tokio::test]
async fn a_revoked_event_source_takes_no_rotation() {
    let wire = Webhooks::new();
    let case = "a revoked webhook source";
    let (arn, secret_arn) = wire
        .webhook_source(case, "revoked-webhook", webhook(static_token(None)))
        .await;
    let before = wire.credential(case, &secret_arn).await;

    wire.ok::<RevokeResource<InMemoryEngine>>(
        case,
        &RevokeResourceInput { arn: arn.clone() },
    )
    .await;

    let (status, body) = wire
        .call::<RotateWebhookCredentials<InMemoryEngine>>(&rotate(&arn, None))
        .await;
    assert_eq!(
        status, 409,
        "case {case:?}: the rotation must answer 409, got {status} with {:?}",
        rendered(&body)
    );
    let (code, message) = refusal(case, &body);
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            INVALID_STATE_EXCEPTION,
            eventsv2::ops::rotate_webhook_credentials::REVOKED_EVENT_SOURCE_MESSAGE
        ),
        "case {case:?}: expected the revoked-source refusal, got {code:?} {message:?}"
    );
    assert_eq!(
        wire.credential(case, &secret_arn).await,
        before,
        "case {case:?}: a refused rotation writes nothing"
    );
}

#[tokio::test]
async fn rotating_past_the_documented_window_is_refused() {
    let wire = Webhooks::new();
    let case = "one source rotated to its ceiling";
    let allowed = eventsv2::state::MAX_ROTATIONS_PER_WINDOW;
    let (arn, secret_arn) = wire
        .webhook_source(case, "rate-limited-webhook", webhook(static_token(None)))
        .await;

    for rotation in 0..allowed {
        let answered = wire
            .ok::<RotateWebhookCredentials<InMemoryEngine>>(
                &format!("{case}: rotation {rotation}"),
                &rotate(&arn, None),
            )
            .await;
        assert_eq!(
            answered.secret_arn, secret_arn,
            "case {case:?}: rotation {rotation} must answer the same SecretArn"
        );
    }
    let before = wire.credential(case, &secret_arn).await;

    let (status, body) = wire
        .call::<RotateWebhookCredentials<InMemoryEngine>>(&rotate(&arn, None))
        .await;
    assert_eq!(
        status, 400,
        "case {case:?}: rotation {allowed} must be refused, got {status} with {:?}",
        rendered(&body)
    );
    let (code, message) = refusal(case, &body);
    assert_eq!(
        code, LIMIT_EXCEEDED_EXCEPTION,
        "case {case:?}: expected {LIMIT_EXCEEDED_EXCEPTION}, got {code:?} with {message:?}"
    );
    assert_eq!(
        message,
        format!(
            "this event source's credential may be rotated {allowed} times in 24 hours; retry \
             later"
        ),
        "case {case:?}: expected the rate refusal of this class, got {message:?}"
    );
    assert_eq!(
        wire.credential(case, &secret_arn).await,
        before,
        "case {case:?}: a refused rotation writes nothing"
    );

    // Another source of the same account is counted on its own: the rate is per
    // EventSource.
    let other = "a second source, counted on its own";
    let (second, second_secret) = wire
        .webhook_source(other, "rate-limited-webhook-two", webhook(static_token(None)))
        .await;
    let answered = wire
        .ok::<RotateWebhookCredentials<InMemoryEngine>>(other, &rotate(&second, None))
        .await;
    assert_eq!(
        answered.secret_arn, second_secret,
        "case {other:?}: the second source's own rotation is served"
    );
}

#[tokio::test]
async fn an_arn_no_webhook_source_answers_to_is_not_found() {
    let wire = Webhooks::new();
    let case = "a webhook ARN this service never minted";
    // Of the form `WebhookEventSourceArn`'s modelled `@pattern` admits, so the refusal is
    // about the resource rather than about the value.
    let arn = "arn:aws:events:us-west-2:000000000000:event-sourcev2/webhook/absent/\
                abcdefghijklmnopqrstuvwxy"
        .to_string();
    let (status, body) = wire
        .call::<RotateWebhookCredentials<InMemoryEngine>>(&rotate(&arn, None))
        .await;
    assert_eq!(
        status, 404,
        "case {case:?}: the rotation must answer 404, got {status} with {:?}",
        rendered(&body)
    );
    let (code, message) = refusal(case, &body);
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            "ResourceNotFoundException",
            format!("EventSource not found: {arn}").as_str()
        ),
        "case {case:?}: expected the EventSource not-found refusal, got {code:?} {message:?}"
    );

    // Nothing was created anywhere by a refused rotation.
    let (status, listed) = wire.secrets("ListSecrets", &json!({})).await;
    assert_eq!(
        status, 200,
        "ListSecrets must answer 200, got {status} with {listed}"
    );
    assert_eq!(
        listed["SecretList"].as_array().map_or(0, Vec::len),
        0,
        "a refused rotation must create no secret, got {listed}"
    );
}
