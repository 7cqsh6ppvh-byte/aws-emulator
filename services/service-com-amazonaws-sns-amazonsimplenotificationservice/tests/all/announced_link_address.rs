// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS the links SNS delivers to a subscriber name, and whether the client holding one
//! of them can reach it.
//!
//! The RULES asserted here, about the two members of a delivered document that write a CALL:
//!
//! * the `SubscribeURL` a confirmation request states — "to confirm the subscription, visit the
//!   SubscribeURL included in this message" — and the `UnsubscribeURL` a notification carries,
//!   "a URL that you can use to unsubscribe the endpoint from this topic. If you visit this
//!   URL, Amazon SNS unsubscribes the endpoint" (Amazon SNS Developer Guide, "Parsing message
//!   formats"), name the address this emulator is SERVED at — `host:port`. Such a member is
//!   DIALLED by whoever holds the document: the owner of the subscribed endpoint performs the
//!   one-click action it writes with an ordinary HTTP client, from outside this process. An
//!   address without the port names the default `https` port, which this process does not
//!   answer on, so the action the member exists for would reach nothing.
//! * following one of those links AT THE ADDRESS IT STATES performs the call it writes, in the
//!   REGION the link was minted for: AWS writes that region into the link's own host
//!   (`sns.<region>.amazonaws.com`), and this emulator serves every region at one address, so
//!   the region such a call addresses is the one the resource it names belongs to rather than
//!   an account default — a visit carries no credential scope to read one from
//!   (`signing_certificate_address.rs` spans the regions a topic may live in).
//!
//! The sibling `SigningCertURL` is the member a document's own SUBSCRIBER fetches rather than
//! one its owner follows, and for a document POSTed to an endpoint this emulator serves it is
//! announced on that same host on the DEFAULT `https` port, the form AWS publishes that
//! document at: its fetch is made inside this process, where a request is resolved by the host
//! it names. It is asserted here beside the links, because what makes the announcement one
//! address and not two is that both name this process's own host.
//!
//! The rows differ along the FORM of the address this emulator is published at — a loopback
//! literal on the well-known data port, the loopback name on an OS-assigned port, an IPv6
//! literal on a third — which is what the announcement follows. A process served on NO port
//! is the last row: there the fallback is Amazon SNS's own endpoint host for the topic's
//! region, which every reader inside the process resolves. Each row drives one subscription
//! through all three documents SNS delivers it — the confirmation request `Subscribe` POSTs,
//! the notification of a publish, and the final cancellation of an anonymous unsubscribe — so
//! every link one subscriber is handed is asserted, and each is then FOLLOWED at exactly the
//! address it states, as a client that was handed it dials it
//! (`sqs_subscription_delivery::anonymous_get`). The REGION half of the rule is spanned where
//! the rows already differ along the region a topic lives in
//! (`signing_certificate_address.rs`), which follows the same links of a document delivered
//! into a queue.
//!
//! Nothing here waits a span out: the POSTs are collected by looking until they are there
//! (`https_subscription_delivery::recorded_for`), and every other step is a call this suite
//! makes itself.

use serde_json::Value;

use crate::https_subscription_delivery::{recorded_for, Recorded, SINK_HANDLER};
use crate::lambda_subscription_dead_letter::given_queue;
use crate::lambda_subscription_delivery::{
    emulator, emulator_served_at, fetch, given_function_running, publish, sns, subscribe, Emulator,
};
use crate::sqs_subscription_delivery::element;

/// The subscription protocol under test: the endpoint is a URL, POSTed to over HTTPS.
const HTTPS_PROTOCOL: &str = "https";

/// One row: the base URL this emulator is published at — `None` for a process served on no
/// port at all.
struct ServedRow {
    case: &'static str,
    served_at: Option<&'static str>,
}

/// The rows differ along the form of the address this process is served at, which is what the
/// announced address follows.
fn served_rows() -> Vec<ServedRow> {
    vec![
        ServedRow {
            case: "a loopback address on the well-known data port",
            served_at: Some("https://127.0.0.1:9297"),
        },
        ServedRow {
            case: "the loopback name on an OS-assigned port",
            served_at: Some("https://localhost:43677"),
        },
        ServedRow {
            case: "an IPv6 loopback literal on a port of its own",
            served_at: Some("https://[::1]:38100"),
        },
        ServedRow {
            case: "a process served on no port at all",
            served_at: None,
        },
    ]
}

/// The authority `url` addresses: what follows its `https://` up to the path, which is the
/// `host[:port]` a client that was handed it would dial. A failing case for a value that is no
/// `https` URL at all, which is no address.
fn authority_of(case: &str, member: &str, url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be an https URL, got {url:?}"));
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The value of `member` in `document`, with a failing case for a document that carries none.
fn member_of(case: &str, document: &Value, member: &str) -> String {
    document[member]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the document to carry {member}, got {document}")
        })
        .to_string()
}

/// Assert every member of `links` names `announced` — the address a client dials this emulator
/// at — and that the `SigningCertURL` beside them names `announced_host`, that same host on
/// the default `https` port.
fn assert_announced_at(
    case: &str,
    announced: &str,
    announced_host: &str,
    document: &Value,
    links: &[&str],
) {
    for member in links {
        let url = member_of(case, document, member);
        assert_eq!(
            authority_of(case, member, &url).as_str(),
            announced,
            "case {case:?}: {member} must name the address this emulator is served at, port \
             included ({announced:?}), got {url:?}"
        );
    }
    let certificate = member_of(case, document, "SigningCertURL");
    assert_eq!(
        authority_of(case, "SigningCertURL", &certificate).as_str(),
        announced_host,
        "case {case:?}: SigningCertURL must name this emulator's own host on the default https \
         port ({announced_host:?}), got {certificate:?}"
    );
}

/// The ONE document a case expects at this point, with the whole batch named when the endpoint
/// recorded anything else.
fn only_posted(case: &str, what: &str, collected: &[Recorded]) -> Value {
    assert_eq!(
        collected.len(),
        1,
        "case {case:?}: expected exactly one {what} POST, got {collected:?}"
    );
    collected[0].document(case)
}

/// RULE: every link a delivered document carries names the address this emulator is SERVED at
/// — `host:port` — and following one at exactly that address performs the call it writes, in
/// the region the link was minted for: the confirmation's `SubscribeURL` confirms the
/// subscription, the notification's `UnsubscribeURL` ends it, and the cancellation's own
/// `SubscribeURL` restores it. The `SigningCertURL` announced beside them names the same host
/// on the default `https` port and answers the certificate there.
#[tokio::test]
async fn every_link_a_subscriber_is_handed_names_the_served_address_and_answers_there() {
    for (index, row) in served_rows().iter().enumerate() {
        let case = row.case;
        let emulator: Emulator = match row.served_at {
            Some(base) => emulator_served_at(base),
            None => emulator(),
        };
        let (capture_url, _capture_arn) =
            given_queue(&emulator, &format!("announced-capture-{index}")).await;
        let function = format!("announced-sink-{index}");
        given_function_running(
            &emulator,
            &function,
            &SINK_HANDLER.replace("{queue_url}", &capture_url),
        )
        .await;
        let sink =
            crate::https_subscription_delivery::given_function_url(&emulator, &function).await;
        let topic = element(
            &sns(
                &emulator,
                "CreateTopic",
                &[("Name", &format!("announced-links-{index}"))],
            )
            .await,
            "TopicArn",
        );
        // The address every link of this row must name: the one this process is served at,
        // and for a process served on nothing Amazon SNS's own endpoint host for the topic's
        // region, which is also what the certificate's own host is then read against.
        let announced = match row.served_at {
            Some(base) => base
                .strip_prefix("https://")
                .expect("the published base is an https URL")
                .to_string(),
            None => {
                let region = topic
                    .split(':')
                    .nth(3)
                    .unwrap_or_else(|| panic!("case {case:?}: {topic:?} is no ARN"));
                format!("sns.{region}.amazonaws.com")
            }
        };
        let announced_host = host_of(&announced);
        let path = "/take/announced";
        let subscription =
            subscribe(&emulator, &topic, HTTPS_PROTOCOL, &format!("{sink}{path}")).await;

        // The confirmation request `Subscribe` POSTs, and the link that confirms the
        // subscription: following it at the address it states performs that call, which is the
        // only path a subscription to a URL has to `ConfirmSubscription`.
        let confirmation = only_posted(
            case,
            "SubscriptionConfirmation",
            &recorded_for(&emulator, &capture_url, path, 1).await,
        );
        assert_announced_at(
            case,
            &announced,
            &announced_host,
            &confirmation,
            &["SubscribeURL"],
        );
        let certificate_url = member_of(case, &confirmation, "SigningCertURL");
        let (status, certificate) = fetch(&emulator, &certificate_url).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the announced address must answer the certificate at \
             {certificate_url:?}, got {status} / {certificate}"
        );
        assert!(
            certificate.starts_with("-----BEGIN CERTIFICATE-----"),
            "case {case:?}: {certificate_url:?} must serve a PEM certificate, got {certificate}"
        );
        let subscribe_url = member_of(case, &confirmation, "SubscribeURL");
        let (status, answered) = fetch(&emulator, &subscribe_url).await;
        assert_eq!(
            status, 200,
            "case {case:?}: following {subscribe_url:?} must confirm the subscription, got \
             {status} / {answered}"
        );
        assert_eq!(
            element(&answered, "SubscriptionArn"),
            subscription,
            "case {case:?}: the visited SubscribeURL must answer {subscription:?}, got {answered}"
        );

        // The notification of a publish carries the link that ends THAT subscription, on the
        // same announced address, and following it there ends it.
        let message = "the body of a subscription confirmed through its own link";
        let message_id = publish(&emulator, &topic, &[("Message", message)]).await;
        let notification = only_posted(
            case,
            "Notification",
            &recorded_for(&emulator, &capture_url, path, 1).await,
        );
        assert_eq!(
            (
                notification["MessageId"].as_str(),
                notification["Message"].as_str(),
            ),
            (Some(message_id.as_str()), Some(message)),
            "case {case:?}: expected the notification of {message_id:?}, got {notification}"
        );
        assert_announced_at(
            case,
            &announced,
            &announced_host,
            &notification,
            &["UnsubscribeURL"],
        );
        let unsubscribe_url = member_of(case, &notification, "UnsubscribeURL");
        assert!(
            unsubscribe_url.contains(&subscription),
            "case {case:?}: expected the link of this subscription, got {unsubscribe_url:?}"
        );
        let (status, answered) = fetch(&emulator, &unsubscribe_url).await;
        assert_eq!(
            (status, answered.contains("UnsubscribeResponse")),
            (200, true),
            "case {case:?}: following {unsubscribe_url:?} must end the subscription, got \
             {status} / {answered}"
        );
        // The CALL the link writes really happened: the subscription it named is gone from the
        // topic's own listing, which is what a client reads the effect of an unsubscribe off.
        assert!(
            !listed(&emulator, &topic).await.contains(&subscription),
            "case {case:?}: the visited UnsubscribeURL must end {subscription:?}, which the \
             topic's listing then does not report, got {:?}",
            listed(&emulator, &topic).await
        );

        // Because whoever followed that link authenticated nobody, the endpoint is sent the
        // final cancellation — whose own SubscribeURL, on the same address, restores what the
        // visit ended.
        let cancellation = only_posted(
            case,
            "UnsubscribeConfirmation",
            &recorded_for(&emulator, &capture_url, path, 1).await,
        );
        assert_eq!(
            cancellation["Type"].as_str(),
            Some("UnsubscribeConfirmation"),
            "case {case:?}: expected the cancellation of {subscription:?}, got {cancellation}"
        );
        assert_announced_at(
            case,
            &announced,
            &announced_host,
            &cancellation,
            &["SubscribeURL"],
        );
        let restore_url = member_of(case, &cancellation, "SubscribeURL");
        let (status, answered) = fetch(&emulator, &restore_url).await;
        assert_eq!(
            status, 200,
            "case {case:?}: following {restore_url:?} must restore the subscription, got \
             {status} / {answered}"
        );
        assert_eq!(
            element(&answered, "SubscriptionArn"),
            subscription,
            "case {case:?}: the restored subscription must be {subscription:?}, got {answered}"
        );
        // Restored means LISTED again: the subscription the cancellation named is the topic's
        // once more, which is what makes the token's own call the undo it exists for.
        assert!(
            listed(&emulator, &topic).await.contains(&subscription),
            "case {case:?}: the restored {subscription:?} must be reported by the topic's \
             listing, got {:?}",
            listed(&emulator, &topic).await
        );
    }
}

/// The subscription ARNs the topic's own listing reports
/// (`ListSubscriptionsByTopicResponse$Subscriptions`), which is what a client reads the effect
/// of an unsubscribe and of a restoration off.
async fn listed(emulator: &Emulator, topic: &str) -> Vec<String> {
    let reported = sns(
        emulator,
        "ListSubscriptionsByTopic",
        &[("TopicArn", topic)],
    )
    .await;
    reported
        .split("<SubscriptionArn>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</SubscriptionArn>"))
        .map(|(arn, _)| arn.to_string())
        .collect()
}

/// The HOST of an `host[:port]` authority, which is the address with its port dropped — an
/// IPv6 literal keeping the brackets its own colons live in.
fn host_of(authority: &str) -> String {
    ::service_common::data_plane_addressing::host_only(authority).to_string()
}
