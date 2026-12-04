// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHAT a subscription confirmation token identifies, and for what the
//! `ConfirmationWasAuthenticated` attribute reports.
//!
//! Three rules, each asserted over a table of inputs:
//!
//! * `ConfirmationWasAuthenticated` is "`true` if the subscription confirmation request was
//!   authenticated" (`GetSubscriptionAttributesResponse$Attributes` doc) — a property of the
//!   request that CONFIRMED the subscription, so it follows that request's
//!   `AuthenticateOnUnsubscribe` ("disallows unauthenticated unsubscribes of the
//!   subscription", `ConfirmSubscriptionInput$AuthenticateOnUnsubscribe` doc) and is false for
//!   a subscription confirmed without it, whatever confirming happened;
//! * a confirmation token identifies the subscription that minted it, independently of the
//!   `TopicArn` the `ConfirmSubscription` presenting it names, and that subscription's ARN is
//!   what the call reports;
//! * a token that resolves to a subscription this service no longer holds is the modelled
//!   lookup miss of that subscription (HTTP 404 / `NotFound`), while a value that resolves to
//!   no subscription at all is bad input (HTTP 400 / `InvalidParameter`).
//!
//! The rows differ along what the rules generalise over: which protocol's subscriber confirms
//! and the form of its endpoint, how the confirming call spells the flag (both words, both
//! cases, and naming it neither way), which topic's ARN a token is presented beside, and how
//! the subscription behind a token stopped existing.
//!
//! AWS sends the token to the ENDPOINT, in the `SubscriptionConfirmation` message it posts or
//! mails there, so no response of this service carries it: the token is read out of the
//! subscription record it was minted for.
//!
//! Every call goes over the wire through the router the emulator serves in production, so
//! nothing but persisted state carries information between calls.

use super::topics_subscriptions_publish::{attribute_map, Answer, Sns};

/// The sentence AWS refuses a `ConfirmSubscription` whose token resolves to a subscription
/// that is gone with, stated here as the recorded response words it rather than read from the
/// crate, so the test pins the text and not just the constant.
const SUBSCRIPTION_DOES_NOT_EXIST: &str = "Subscription does not exist";

/// The sentence AWS refuses a value that is no confirmation token of this service with.
const INVALID_TOKEN: &str = "Invalid token";

/// Subscribe `endpoint` over `protocol`, asking for the ARN in every case.
async fn subscribe(sns: &Sns, case: &str, topic: &str, protocol: &str, endpoint: &str) -> String {
    let answer = sns
        .call(
            "Subscribe",
            &[
                ("TopicArn", topic),
                ("Protocol", protocol),
                ("Endpoint", endpoint),
                ("ReturnSubscriptionArn", "true"),
            ],
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected Subscribe to answer 200, got {} / {}",
        answer.status, answer.body
    );
    answer
        .element("SubscriptionArn")
        .unwrap_or_else(|| panic!("case {case:?}: no SubscriptionArn in {}", answer.body))
}

/// The confirmation token the subscription under `arn` holds, read from persisted state.
fn token_of(sns: &Sns, case: &str, arn: &str) -> String {
    let state = sns.state();
    let guard = state.lock();
    guard
        .subscriptions
        .get(arn)
        .unwrap_or_else(|| panic!("case {case:?}: no subscription record under {arn}"))
        .confirmation_token
        .clone()
        .unwrap_or_else(|| {
            panic!("case {case:?}: a subscription awaiting confirmation must hold a token")
        })
}

/// Whether the record under `arn` requires an authenticated unsubscribe — the standing the
/// delete itself gates on, which the reported attribute has to agree with.
fn requires_authenticated_unsubscribe(sns: &Sns, arn: &str) -> Option<bool> {
    let state = sns.state();
    let guard = state.lock();
    guard
        .subscriptions
        .get(arn)
        .map(|held| held.authenticate_on_unsubscribe)
}

/// How many subscriptions this account holds in all.
fn held(sns: &Sns) -> usize {
    sns.state().lock().subscriptions.len()
}

/// The attributes `GetSubscriptionAttributes` reports for `arn`.
async fn attributes_of(
    sns: &Sns,
    case: &str,
    arn: &str,
) -> std::collections::HashMap<String, String> {
    let answer = sns
        .call("GetSubscriptionAttributes", &[("SubscriptionArn", arn)])
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the attribute read to answer 200, got {} / {}",
        answer.status, answer.body
    );
    attribute_map(&answer)
}

/// One `ConfirmSubscription` call.
async fn confirm(sns: &Sns, params: &[(&str, &str)]) -> Answer {
    sns.call("ConfirmSubscription", params).await
}

/// What confirmed a row's subscription.
#[derive(Debug, Clone, Copy)]
enum Confirmation {
    /// SNS confirms it itself: such a subscription is sent no token at all, so the account's
    /// own `Subscribe` call is the request that confirmed it.
    ByTheSubscribeCall,
    /// The token sent to the endpoint is presented, with `AuthenticateOnUnsubscribe` spelled as
    /// given — `None` where the call names it neither way.
    ByItsToken(Option<&'static str>),
}

/// One row of the attribute table: how the subscription is made and confirmed, and the
/// `ConfirmationWasAuthenticated` that confirmation earns.
struct AuthenticationCase {
    case: &'static str,
    protocol: &'static str,
    endpoint: &'static str,
    confirmation: Confirmation,
    authenticated: bool,
}

/// The rows differ along the protocol whose subscriber confirms, the form of its endpoint, and
/// how the confirming call spells `AuthenticateOnUnsubscribe`: both words, both cases, and
/// naming it neither way. A flag's value is a boolean carried as a string, so either case of
/// either word is the same value.
const AUTHENTICATIONS: &[AuthenticationCase] = &[
    AuthenticationCase {
        case: "an https subscription confirmed asking for authenticated unsubscribes",
        protocol: "https",
        endpoint: "https://example.test/protected",
        confirmation: Confirmation::ByItsToken(Some("true")),
        authenticated: true,
    },
    AuthenticationCase {
        case: "an https subscription confirmed asking for them in upper case",
        protocol: "https",
        endpoint: "https://deep.example.test/a/b/c",
        confirmation: Confirmation::ByItsToken(Some("TRUE")),
        authenticated: true,
    },
    AuthenticationCase {
        case: "an http subscription confirmed naming the flag false",
        protocol: "http",
        endpoint: "http://example.test/unprotected",
        confirmation: Confirmation::ByItsToken(Some("false")),
        authenticated: false,
    },
    AuthenticationCase {
        case: "an http subscription confirmed naming it false in mixed case",
        protocol: "http",
        endpoint: "http://10.0.0.1:8080/notify?x=1",
        confirmation: Confirmation::ByItsToken(Some("False")),
        authenticated: false,
    },
    AuthenticationCase {
        case: "an email subscription confirmed naming the flag neither way",
        protocol: "email",
        endpoint: "ops@example.test",
        confirmation: Confirmation::ByItsToken(None),
        authenticated: false,
    },
    AuthenticationCase {
        case: "an email-json subscription confirmed asking for authenticated unsubscribes",
        protocol: "email-json",
        endpoint: "first.last+tag@mail.example.co.uk",
        confirmation: Confirmation::ByItsToken(Some("true")),
        authenticated: true,
    },
    AuthenticationCase {
        case: "a queue subscription SNS confirms itself",
        protocol: "sqs",
        endpoint: "arn:aws:sqs:us-east-1:000000000000:orders",
        confirmation: Confirmation::ByTheSubscribeCall,
        authenticated: true,
    },
    AuthenticationCase {
        case: "a function subscription SNS confirms itself",
        protocol: "lambda",
        endpoint: "arn:aws:lambda:us-east-1:000000000000:function:fanout",
        confirmation: Confirmation::ByTheSubscribeCall,
        authenticated: true,
    },
];

/// `ConfirmationWasAuthenticated` reports whether the request that CONFIRMED the subscription
/// was an authenticated one: it follows the confirming call's `AuthenticateOnUnsubscribe`,
/// reads false for a subscription confirmed without it, reads false while nothing has
/// confirmed the subscription at all, and agrees with the standing the delete gates on.
#[tokio::test]
async fn confirmation_was_authenticated_follows_the_confirming_request() {
    let sns = Sns::new();

    for (index, row) in AUTHENTICATIONS.iter().enumerate() {
        let case = row.case;
        let topic = sns.topic(&format!("confirmation-authenticated-{index:02}")).await;
        let arn = subscribe(&sns, case, &topic, row.protocol, row.endpoint).await;

        if let Confirmation::ByItsToken(flag) = row.confirmation {
            // Nothing has confirmed it yet, so there is no confirmation request to have been
            // authenticated.
            let pending = attributes_of(&sns, case, &arn).await;
            assert_eq!(
                pending.get("ConfirmationWasAuthenticated").map(String::as_str),
                Some("false"),
                "case {case:?}: a subscription awaiting confirmation has had no authenticated \
                 confirmation request, got {pending:?}"
            );

            let token = token_of(&sns, case, &arn);
            let mut params: Vec<(&str, &str)> =
                vec![("TopicArn", topic.as_str()), ("Token", token.as_str())];
            if let Some(flag) = flag {
                params.push(("AuthenticateOnUnsubscribe", flag));
            }
            let answer = confirm(&sns, &params).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the confirmation to answer 200, got {} / {}",
                answer.status, answer.body
            );
        }

        let attributes = attributes_of(&sns, case, &arn).await;
        assert_eq!(
            attributes.get("PendingConfirmation").map(String::as_str),
            Some("false"),
            "case {case:?}: the subscription must be confirmed by now, got {attributes:?}"
        );
        let expected = if row.authenticated { "true" } else { "false" };
        assert_eq!(
            attributes
                .get("ConfirmationWasAuthenticated")
                .map(String::as_str),
            Some(expected),
            "case {case:?}: expected ConfirmationWasAuthenticated={expected}, got {attributes:?}"
        );
        // The attribute is the one way a client reads whether the subscription is protected
        // against an unauthenticated unsubscribe, so it agrees with what the delete reads.
        if let Confirmation::ByItsToken(_) = row.confirmation {
            assert_eq!(
                requires_authenticated_unsubscribe(&sns, &arn),
                Some(row.authenticated),
                "case {case:?}: the reported attribute must be the standing the delete gates on"
            );
        }
    }
}

/// A token is presented beside ONE of the account's topics: the one its own subscription is of,
/// or another one entirely. Which ARN is named must make no difference.
const NAMED_TOPICS: &[(&str, usize)] = &[
    ("the token's own topic", 0),
    ("the next topic's ARN", 2),
    ("a third topic's ARN", 1),
];

/// A confirmation token confirms the subscription that minted it whatever `TopicArn` is
/// presented beside it, reports that subscription's ARN, and leaves every other subscription
/// awaiting its own token.
#[tokio::test]
async fn a_token_confirms_its_own_subscription_whatever_topic_arn_is_named() {
    let sns = Sns::new();

    // One pending subscription per topic, each with a token of its own.
    let mut pending: Vec<(String, String, String)> = Vec::new();
    for (index, (protocol, endpoint)) in [
        ("https", "https://example.test/one"),
        ("http", "http://example.test/two"),
        ("email", "three@example.test"),
    ]
    .iter()
    .enumerate()
    {
        let case = format!("{protocol} -> {endpoint}");
        let topic = sns.topic(&format!("token-identity-{index:02}")).await;
        let arn = subscribe(&sns, &case, &topic, protocol, endpoint).await;
        let token = token_of(&sns, &case, &arn);
        pending.push((topic, arn, token));
    }

    for (confirmed, (case, named)) in NAMED_TOPICS.iter().enumerate() {
        let (_, arn, token) = &pending[confirmed];
        let named_topic = pending[*named].0.clone();
        let before = held(&sns);
        let answer = confirm(
            &sns,
            &[("TopicArn", named_topic.as_str()), ("Token", token.as_str())],
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.element("SubscriptionArn").as_deref(),
            Some(arn.as_str()),
            "case {case:?}: expected the ARN of the subscription the token was minted for, \
             got {}",
            answer.body
        );
        assert_eq!(
            held(&sns),
            before,
            "case {case:?}: confirming must not add a subscription record"
        );
        let attributes = attributes_of(&sns, case, arn).await;
        assert_eq!(
            attributes.get("PendingConfirmation").map(String::as_str),
            Some("false"),
            "case {case:?}: the token's own subscription must be confirmed, got {attributes:?}"
        );
        // Every subscription whose own token has not been presented is still awaiting it.
        for (other, (_, other_arn, _)) in pending.iter().enumerate().skip(confirmed + 1) {
            let other_attributes = attributes_of(&sns, case, other_arn).await;
            assert_eq!(
                other_attributes
                    .get("PendingConfirmation")
                    .map(String::as_str),
                Some("true"),
                "case {case:?}: subscription {other} must still await its own token, got \
                 {other_attributes:?}"
            );
        }
    }
}

/// How a row's subscription stops existing before its token is replayed.
#[derive(Debug, Clone, Copy)]
enum Removal {
    /// The subscription's own delete.
    Unsubscribe,
    /// Its topic's delete, which takes every subscription of the topic with it.
    DeleteTopic,
    /// Nothing is removed: the value presented was never a token of this service.
    NeverMinted,
}

/// One row of the lookup table: how the subscription behind the token stopped existing, and
/// the status, code and sentence replaying the token then earns.
struct ReplayCase {
    case: &'static str,
    protocol: &'static str,
    endpoint: &'static str,
    removal: Removal,
    status: u16,
    code: &'static str,
    message: &'static str,
}

/// The rows differ along how the subscription behind the token stopped existing — its own
/// delete, its topic's delete — beside the control: a value this service never minted a token
/// for, which resolves to no subscription at all and is bad input rather than a lookup miss.
const REPLAYS: &[ReplayCase] = &[
    ReplayCase {
        case: "a token whose subscription was unsubscribed",
        protocol: "https",
        endpoint: "https://example.test/gone",
        removal: Removal::Unsubscribe,
        status: 404,
        code: "NotFound",
        message: SUBSCRIPTION_DOES_NOT_EXIST,
    },
    ReplayCase {
        case: "a token whose subscription went with its topic",
        protocol: "http",
        endpoint: "http://example.test/with-the-topic",
        removal: Removal::DeleteTopic,
        status: 404,
        code: "NotFound",
        message: SUBSCRIPTION_DOES_NOT_EXIST,
    },
    ReplayCase {
        case: "an email subscription that was unsubscribed",
        protocol: "email",
        endpoint: "gone@example.test",
        removal: Removal::Unsubscribe,
        status: 404,
        code: "NotFound",
        message: SUBSCRIPTION_DOES_NOT_EXIST,
    },
    ReplayCase {
        case: "a value this service never minted a token for",
        protocol: "https",
        endpoint: "https://example.test/never-minted",
        removal: Removal::NeverMinted,
        status: 400,
        code: "InvalidParameter",
        message: INVALID_TOKEN,
    },
];

/// A token is REUSABLE while its subscription exists — replaying it answers the same ARN and
/// creates nothing — and once that subscription is gone it is refused as the subscription that
/// does not exist, which is a different class from a value that was never a token at all.
/// Nothing is recreated by any refused replay.
#[tokio::test]
async fn a_token_is_reusable_until_its_subscription_is_gone_then_a_lookup_miss() {
    let sns = Sns::new();
    // A topic that outlives every row, so a token can be presented beside an existing topic's
    // ARN even where the row deleted its own topic.
    let standing = sns.topic("token-replay-standing").await;

    for (index, row) in REPLAYS.iter().enumerate() {
        let case = row.case;
        let topic = sns.topic(&format!("token-replay-{index:02}")).await;
        let arn = subscribe(&sns, case, &topic, row.protocol, row.endpoint).await;
        let token = token_of(&sns, case, &arn);

        // Confirmed, then confirmed AGAIN: the same ARN, and no second subscription.
        for attempt in ["the confirmation", "the replay of the same token"] {
            let before = held(&sns);
            let answer = confirm(
                &sns,
                &[("TopicArn", topic.as_str()), ("Token", token.as_str())],
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: {attempt} must answer 200, got {} / {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.element("SubscriptionArn").as_deref(),
                Some(arn.as_str()),
                "case {case:?}: {attempt} must answer the subscription's own ARN, got {}",
                answer.body
            );
            assert_eq!(
                held(&sns),
                before,
                "case {case:?}: {attempt} must create no second subscription"
            );
        }

        // The value the row replays, and the topic ARN it is presented beside: a row that
        // deleted its own topic names the standing one, since a topic the account holds no
        // record of is a lookup miss of the TOPIC.
        let presented = match row.removal {
            Removal::Unsubscribe => {
                let answer = sns
                    .call("Unsubscribe", &[("SubscriptionArn", arn.as_str())])
                    .await;
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: Unsubscribe must answer 200, got {} / {}",
                    answer.status, answer.body
                );
                (topic.clone(), token.clone())
            }
            Removal::DeleteTopic => {
                let answer = sns.call("DeleteTopic", &[("TopicArn", topic.as_str())]).await;
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: DeleteTopic must answer 200, got {} / {}",
                    answer.status, answer.body
                );
                (standing.clone(), token.clone())
            }
            Removal::NeverMinted => {
                // A value of a token's own material and width that this service never minted.
                let mut characters: Vec<char> = token.chars().collect();
                characters[0] = if characters[0] == '0' { '1' } else { '0' };
                (topic.clone(), characters.into_iter().collect())
            }
        };
        let (named_topic, value) = presented;

        let before = held(&sns);
        let answer = confirm(
            &sns,
            &[("TopicArn", named_topic.as_str()), ("Token", value.as_str())],
        )
        .await;
        assert_eq!(
            answer.status, row.status,
            "case {case:?}: expected HTTP {}, got {} / {}",
            row.status, answer.status, answer.body
        );
        assert_eq!(
            answer.code(),
            row.code,
            "case {case:?}: expected the {} code, got {}",
            row.code,
            answer.body
        );
        assert_eq!(
            answer.element("Message").as_deref(),
            Some(row.message),
            "case {case:?}: expected exactly {:?}, got {}",
            row.message,
            answer.body
        );
        assert!(
            answer.element("SubscriptionArn").is_none(),
            "case {case:?}: a refused confirmation must report no subscription, got {}",
            answer.body
        );
        assert_eq!(
            held(&sns),
            before,
            "case {case:?}: a refused replay must recreate nothing"
        );
        if !matches!(row.removal, Removal::NeverMinted) {
            assert!(
                !sns.state().lock().subscriptions.contains_key(&arn),
                "case {case:?}: the removed subscription must stay removed"
            );
        }
    }
}
