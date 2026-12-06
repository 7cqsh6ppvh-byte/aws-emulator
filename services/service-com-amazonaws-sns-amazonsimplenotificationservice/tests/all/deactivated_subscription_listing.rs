// SPDX-License-Identifier: CC0-1.0

//! What the subscription LISTINGS report about a subscription an `Unsubscribe` ended, and what
//! brings it back.
//!
//! RULE: an `Unsubscribe` whose requester is not the subscription's owner does not end the
//! subscription outright — "a final cancellation message is delivered to the endpoint, so that
//! the endpoint owner can easily resubscribe to the topic if the Unsubscribe request was
//! unintended" (`Unsubscribe`), and "if the token is valid, the action creates a new
//! subscription" (`ConfirmSubscription`) — so while this service still HOLDS that subscription
//! for the token that message carried, both subscription listings report it, with `Deleted`
//! where its ARN was, and presenting that token reports it under its own ARN again. A
//! subscription nothing holds — the one its OWNER ended, and the one whose endpoint no such
//! message could be POSTed to at all — is reported by neither listing.
//!
//! The rows differ along what the rule generalises over:
//!
//! * WHO ended the subscription: the endpoint's owner following the `UnsubscribeURL` a delivered
//!   notification announced, a client posting the same call with no credential, and the
//!   subscription's own owner posting it signed;
//! * WHAT the subscription's endpoint is: a URL, which such a message is POSTed to, and a QUEUE,
//!   which it is not — the reading that the listing follows what is held rather than what the
//!   requester presented;
//! * WHICH listing reports it: the topic's own (`ListSubscriptionsByTopic`) and the account-wide
//!   one (`ListSubscriptions`), which must agree about every subscription they share.
//!
//! The tests after the table add the rest of what the entry is: the ORDER it is reported in (a
//! topic holding a live subscription beside a deactivated one reports both, each where it always
//! was, so a reader walking the pages sees one sequence), the MEMBERS it carries (the record the
//! subscription still is, under a word that is no ARN a caller may act on), and what DELETING
//! the topic does to it ("deletes a topic and all its subscriptions").
//!
//! Nothing here waits a span out: every POST is collected by looking until it is there
//! (`https_subscription_delivery::recorded_for`), and every other step is a call this suite
//! makes itself.

use crate::https_subscription_delivery::{given_function_url, recorded_for, Recorded, SINK_HANDLER};
use crate::lambda_subscription_dead_letter::given_queue;
use crate::lambda_subscription_delivery::{
    emulator, fetch, given_function_running, publish, sns, sns_signed, sns_unsigned, subscribe,
    Emulator,
};
use crate::sqs_subscription_delivery::element;

/// The subscription protocol whose endpoint is a URL, POSTed to over HTTPS.
const HTTPS_PROTOCOL: &str = "https";

/// The protocol whose endpoint is a QUEUE, which no final cancellation is POSTed to.
const QUEUE_PROTOCOL: &str = "sqs";

/// The value a listing carries in place of the ARN of a subscription this service still holds
/// for the token that restores it. Recorded behavior: the topic of a subscription a
/// credential-less unsubscribe ended reports this word where its ARN was — a value on the wire,
/// so it is written here as the text it is rather than read from the code under test.
const DELETED_LISTED: &str = "Deleted";

/// The `Type` of the message a deactivated subscription's endpoint is POSTed, which carries the
/// token that restores it.
const UNSUBSCRIBE_CONFIRMATION: &str = "UnsubscribeConfirmation";

/// How a row's requester ENDS the subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// By following the `UnsubscribeURL` a delivered notification announced, with no credential
    /// at all — the caller such a link exists for.
    VisitedLink,
    /// By posting the same call with no credential.
    UnsignedCall,
    /// By posting it signed, as the subscription's owner.
    OwnersCall,
}

/// One row of the rule.
struct Row {
    case: &'static str,
    /// The subscription's protocol, which decides what kind of endpoint it has.
    protocol: &'static str,
    /// The path on the recording endpoint this row's subscription addresses, for the rows whose
    /// endpoint is a URL: what tells one row's POSTs from another's.
    path: &'static str,
    ending: Ending,
    /// What both listings must report in place of the subscription's ARN once it has ended, and
    /// `None` when the subscription is reported by neither listing any more.
    listed_as: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "a credential-less visit to the link a notification announced",
        protocol: HTTPS_PROTOCOL,
        path: "/take/visited",
        ending: Ending::VisitedLink,
        listed_as: Some(DELETED_LISTED),
    },
    Row {
        case: "an unsubscribe posted with no credential",
        protocol: HTTPS_PROTOCOL,
        path: "/take/unsigned",
        ending: Ending::UnsignedCall,
        listed_as: Some(DELETED_LISTED),
    },
    Row {
        case: "the owner's own signed unsubscribe",
        protocol: HTTPS_PROTOCOL,
        path: "/take/owned",
        ending: Ending::OwnersCall,
        listed_as: None,
    },
    Row {
        // The same credential-less call on a subscription whose endpoint is a QUEUE: there is no
        // URL such a message could be POSTed to, so no token travels anywhere and nothing holds
        // the subscription.
        case: "an unsubscribe posted with no credential on a queue subscription",
        protocol: QUEUE_PROTOCOL,
        path: "",
        ending: Ending::UnsignedCall,
        listed_as: None,
    },
];

/// The text of the `<name>` element of `xml`, empty when it carries none.
fn text_of(xml: &str, name: &str) -> String {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    xml.split_once(open.as_str())
        .and_then(|(_before, rest)| rest.split_once(close.as_str()))
        .map(|(value, _rest)| value.to_string())
        .unwrap_or_default()
}

/// The `SubscriptionArn` of every member a listing response reports for `topic`, in document
/// order.
///
/// Read per MEMBER rather than off the first element, because the account-wide listing reports
/// every topic's subscriptions and a row is only ever about its own topic's.
fn listed_for(body: &str, topic: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<member") {
        rest = &rest[start..];
        let Some(open) = rest.find('>') else { break };
        rest = &rest[open + 1..];
        let Some(end) = rest.find("</member>") else {
            break;
        };
        let member = &rest[..end];
        if text_of(member, "TopicArn") == topic {
            found.push(text_of(member, "SubscriptionArn"));
        }
        rest = &rest[end + "</member>".len()..];
    }
    found
}

/// The content of the FIRST `<member>` element of `body`, and `None` when it holds none.
///
/// A list member's open tag carries the envelope's own default namespace, so the opening is
/// matched up to its first `>` rather than as a bare `<member>`.
fn first_member(body: &str) -> Option<String> {
    let rest = body.split_once("<member")?.1;
    let rest = rest.split_once('>')?.1;
    rest.split_once("</member>")
        .map(|(member, _rest)| member.to_string())
}

/// What the TOPIC's own listing reports for `topic`.
async fn listed_by_topic(emulator: &Emulator, topic: &str) -> Vec<String> {
    let reported = sns(
        emulator,
        "ListSubscriptionsByTopic",
        &[("TopicArn", topic)],
    )
    .await;
    listed_for(&reported, topic)
}

/// What the ACCOUNT-WIDE listing reports for `topic`, walking every page it hands back.
async fn listed_by_account(emulator: &Emulator, topic: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let params: Vec<(&str, &str)> = match token.as_deref() {
            Some(next) => vec![("NextToken", next)],
            None => Vec::new(),
        };
        let reported = sns(emulator, "ListSubscriptions", &params).await;
        found.extend(listed_for(&reported, topic));
        let next = text_of(&reported, "NextToken");
        if next.is_empty() {
            return found;
        }
        token = Some(next);
    }
}

/// Assert both listings report exactly `expected` for `topic`: what a subscription looks like in
/// a list does not depend on which listing selected it.
async fn assert_listed(emulator: &Emulator, case: &str, topic: &str, expected: &[&str], when: &str) {
    let by_topic = listed_by_topic(emulator, topic).await;
    assert_eq!(
        by_topic,
        expected,
        "case {case:?}: {when}, the topic's own listing must report {expected:?}, got {by_topic:?}"
    );
    let by_account = listed_by_account(emulator, topic).await;
    assert_eq!(
        by_account,
        expected,
        "case {case:?}: {when}, the account-wide listing must report {expected:?} for this \
         topic, got {by_account:?}"
    );
}

/// Subscribe this row's endpoint to `topic` and confirm it: a URL subscription confirms through
/// the token its endpoint is POSTed, and a queue subscription is confirmed by SNS itself. The
/// subscription's ARN.
async fn given_confirmed(
    emulator: &Emulator,
    capture_url: &str,
    row: &Row,
    topic: &str,
    endpoint: &str,
) -> String {
    let case = row.case;
    let subscription = subscribe(emulator, topic, row.protocol, endpoint).await;
    if row.protocol != HTTPS_PROTOCOL {
        return subscription;
    }
    let requests = recorded_for(emulator, capture_url, row.path, 1).await;
    assert_eq!(
        requests.len(),
        1,
        "case {case:?}: expected the confirmation request at {:?}, got {requests:?}",
        row.path
    );
    let token = token_of(case, &requests[0]);
    let confirmed = sns(
        emulator,
        "ConfirmSubscription",
        &[("TopicArn", topic), ("Token", &token)],
    )
    .await;
    assert_eq!(
        element(&confirmed, "SubscriptionArn"),
        subscription,
        "case {case:?}: the confirmation request's token must confirm {subscription:?}, got \
         {confirmed}"
    );
    subscription
}

/// The `Token` the POSTed document `recorded` carries, with a failing case for a document that
/// carries none — the token is the whole reason such a message exists.
fn token_of(case: &str, recorded: &Recorded) -> String {
    let document = recorded.document(case);
    document["Token"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a Token in {document}"))
        .to_string()
}

/// The `UnsubscribeURL` the notification of a publish to `topic` announces to this row's
/// endpoint.
async fn announced_link(emulator: &Emulator, capture_url: &str, row: &Row, topic: &str) -> String {
    let case = row.case;
    publish(emulator, topic, &[("Message", "the body announcing the link")]).await;
    let notifications = recorded_for(emulator, capture_url, row.path, 1).await;
    assert_eq!(
        notifications.len(),
        1,
        "case {case:?}: expected the notification POST at {:?}, got {notifications:?}",
        row.path
    );
    let document = notifications[0].document(case);
    document["UnsubscribeURL"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the notification announces no link: {document}"))
        .to_string()
}

/// Drive one row of [`ROWS`] end to end: a confirmed subscription, ended the way that row's
/// requester ends it, and what both listings then report — plus, for a row whose subscription is
/// still held, the token that restores it.
///
/// `index` is what keeps one row's topic, queue and endpoint path apart from another's.
async fn drive(emulator: &Emulator, capture_url: &str, sink: &str, index: usize, row: &Row) {
    let case = row.case;
    let topic = element(
        &sns(
            emulator,
            "CreateTopic",
            &[("Name", &format!("deleted-listing-{index}"))],
        )
        .await,
        "TopicArn",
    );
    let endpoint = if row.protocol == HTTPS_PROTOCOL {
        format!("{sink}{}", row.path)
    } else {
        let (_url, arn) = given_queue(emulator, &format!("deleted-listing-queue-{index}")).await;
        arn
    };
    let subscription = given_confirmed(emulator, capture_url, row, &topic, &endpoint).await;
    assert_listed(
        emulator,
        case,
        &topic,
        &[subscription.as_str()],
        "while the subscription is live",
    )
    .await;

    // Ended the way this row's requester ends it, which is the only thing that differs.
    match row.ending {
        Ending::VisitedLink => {
            let link = announced_link(emulator, capture_url, row, &topic).await;
            let (status, answered) = fetch(emulator, &link).await;
            assert_eq!(
                status, 200,
                "case {case:?}: following {link:?} must perform the unsubscribe it writes, \
                 got {status} / {answered}"
            );
        }
        Ending::UnsignedCall => {
            let (status, answered) = sns_unsigned(
                emulator,
                "Unsubscribe",
                &[("SubscriptionArn", &subscription)],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the unsubscribe of {subscription:?} must answer 200, got \
                 {status} / {answered}"
            );
        }
        Ending::OwnersCall => {
            let (status, answered) = sns_signed(
                emulator,
                "Unsubscribe",
                &[("SubscriptionArn", &subscription)],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the unsubscribe of {subscription:?} must answer 200, got \
                 {status} / {answered}"
            );
        }
    }

    let expected: Vec<&str> = row.listed_as.into_iter().collect();
    assert_listed(
        emulator,
        case,
        &topic,
        &expected,
        "once the subscription has ended",
    )
    .await;

    if row.listed_as.is_none() {
        return;
    }
    // The token the final cancellation carried is what the entry stands for: presenting it
    // restores the subscription that was ended, under its own ARN, in both listings.
    let cancellations = recorded_for(emulator, capture_url, row.path, 1).await;
    assert_eq!(
        cancellations.len(),
        1,
        "case {case:?}: expected the final cancellation at {:?}, got {cancellations:?}",
        row.path
    );
    assert_eq!(
        (
            cancellations[0].header("x-amz-sns-message-type"),
            cancellations[0].document(case)["Type"].as_str(),
        ),
        (
            Some(UNSUBSCRIBE_CONFIRMATION),
            Some(UNSUBSCRIBE_CONFIRMATION),
        ),
        "case {case:?}: expected the final cancellation of {subscription:?}, got {:?}",
        cancellations[0].headers
    );
    let token = token_of(case, &cancellations[0]);
    let restored = sns(
        emulator,
        "ConfirmSubscription",
        &[("TopicArn", &topic), ("Token", &token)],
    )
    .await;
    assert_eq!(
        element(&restored, "SubscriptionArn"),
        subscription,
        "case {case:?}: the cancellation's token must restore {subscription:?}, got {restored}"
    );
    assert_listed(
        emulator,
        case,
        &topic,
        &[subscription.as_str()],
        "once the token has restored it",
    )
    .await;
}

/// The recording endpoint every row's URL subscription addresses, and the queue it records on.
async fn given_sink(emulator: &Emulator, name: &str) -> (String, String) {
    let (capture_url, _capture_arn) = given_queue(emulator, &format!("{name}-capture")).await;
    let function = format!("{name}-sink");
    given_function_running(
        emulator,
        &function,
        &SINK_HANDLER.replace("{queue_url}", &capture_url),
    )
    .await;
    let sink = given_function_url(emulator, &function).await;
    (capture_url, sink)
}

/// RULE: a subscription a requester other than its owner ended is still reported by both
/// listings, with `Deleted` in place of its ARN, while the token the final cancellation carried
/// can restore it — and presenting that token reports it under its own ARN again.
#[tokio::test]
async fn an_ended_subscription_is_listed_while_its_token_can_restore_it() {
    let emulator = emulator();
    let (capture_url, sink) = given_sink(&emulator, "deleted-held").await;
    for (index, row) in ROWS
        .iter()
        .enumerate()
        .filter(|(_index, row)| row.listed_as.is_some())
    {
        drive(&emulator, &capture_url, &sink, index, row).await;
    }
}

/// RULE: the other half — a subscription NOTHING holds is reported by neither listing: the one
/// its owner ended, and the one whose endpoint no final cancellation could be POSTed to at all.
#[tokio::test]
async fn a_subscription_nothing_holds_is_listed_by_nobody() {
    let emulator = emulator();
    let (capture_url, sink) = given_sink(&emulator, "deleted-unheld").await;
    for (index, row) in ROWS
        .iter()
        .enumerate()
        .filter(|(_index, row)| row.listed_as.is_none())
    {
        drive(&emulator, &capture_url, &sink, index, row).await;
    }
}

/// RULE: a topic reports its live and its deactivated subscriptions as ONE sequence, each record
/// where it always was — the order every subscription listing reports, oldest first — so the
/// entry of an ended subscription does not move the records a reader has already paged past.
#[tokio::test]
async fn a_topic_reports_its_live_and_its_ended_subscriptions_in_one_order() {
    let emulator = emulator();
    let (capture_url, sink) = given_sink(&emulator, "deleted-order").await;
    let topic = element(
        &sns(&emulator, "CreateTopic", &[("Name", "deleted-order")]).await,
        "TopicArn",
    );

    // Two subscriptions of one topic, in this order: the OLDER is the URL one a credential-less
    // visit ends, and the newer is a queue nothing of that ending touches.
    let case = "a live subscription beside the ended one older than it";
    let first = Row {
        case,
        protocol: HTTPS_PROTOCOL,
        path: "/take/order-first",
        ending: Ending::VisitedLink,
        listed_as: Some(DELETED_LISTED),
    };
    let second = Row {
        case,
        protocol: QUEUE_PROTOCOL,
        path: "",
        ending: Ending::OwnersCall,
        listed_as: None,
    };
    let older = given_confirmed(
        &emulator,
        &capture_url,
        &first,
        &topic,
        &format!("{sink}{}", first.path),
    )
    .await;
    let (_queue_url, queue_arn) = given_queue(&emulator, "deleted-order-live").await;
    let newer = given_confirmed(&emulator, &capture_url, &second, &topic, &queue_arn).await;
    assert_listed(
        &emulator,
        case,
        &topic,
        &[older.as_str(), newer.as_str()],
        "while both subscriptions are live",
    )
    .await;

    let link = announced_link(&emulator, &capture_url, &first, &topic).await;
    let (status, answered) = fetch(&emulator, &link).await;
    assert_eq!(
        status, 200,
        "case {case:?}: following {link:?} must perform the unsubscribe it writes, got {status} \
         / {answered}"
    );
    assert_listed(
        &emulator,
        case,
        &topic,
        &[DELETED_LISTED, newer.as_str()],
        "once the older subscription has ended",
    )
    .await;

    // And its own token puts it back where it was rather than at the end of the listing.
    let cancellations = recorded_for(&emulator, &capture_url, first.path, 1).await;
    assert_eq!(
        cancellations.len(),
        1,
        "case {case:?}: expected the final cancellation at {:?}, got {cancellations:?}",
        first.path
    );
    let token = token_of(case, &cancellations[0]);
    let restored = sns(
        &emulator,
        "ConfirmSubscription",
        &[("TopicArn", &topic), ("Token", &token)],
    )
    .await;
    assert_eq!(
        element(&restored, "SubscriptionArn"),
        older,
        "case {case:?}: the cancellation's token must restore {older:?}, got {restored}"
    );
    assert_listed(
        &emulator,
        case,
        &topic,
        &[older.as_str(), newer.as_str()],
        "once the token has restored it",
    )
    .await;
}

/// The members a deactivated subscription is reported with, which is the record it still is.
#[tokio::test]
async fn an_ended_subscriptions_entry_reports_the_record_it_still_is() {
    let emulator = emulator();
    let (capture_url, sink) = given_sink(&emulator, "deleted-members").await;
    let topic = element(
        &sns(&emulator, "CreateTopic", &[("Name", "deleted-members")]).await,
        "TopicArn",
    );
    let case = "the entry of an ended subscription";
    let row = Row {
        case,
        protocol: HTTPS_PROTOCOL,
        path: "/take/members",
        ending: Ending::UnsignedCall,
        listed_as: Some(DELETED_LISTED),
    };
    let endpoint = format!("{sink}{}", row.path);
    let subscription = given_confirmed(&emulator, &capture_url, &row, &topic, &endpoint).await;
    let (status, answered) = sns_unsigned(
        &emulator,
        "Unsubscribe",
        &[("SubscriptionArn", &subscription)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the unsubscribe must answer 200, got {status} / {answered}"
    );

    // Everything but the ARN is the subscription as it was: a reader of the listing can still
    // tell WHICH endpoint of which topic ended, which is what the entry is for.
    let reported = sns(
        &emulator,
        "ListSubscriptionsByTopic",
        &[("TopicArn", &topic)],
    )
    .await;
    let member = first_member(&reported)
        .unwrap_or_else(|| panic!("case {case:?}: expected one listed subscription, got {reported}"));
    assert_eq!(
        (
            text_of(&member, "SubscriptionArn").as_str(),
            text_of(&member, "TopicArn").as_str(),
            text_of(&member, "Protocol").as_str(),
            text_of(&member, "Endpoint").as_str(),
        ),
        (
            DELETED_LISTED,
            topic.as_str(),
            HTTPS_PROTOCOL,
            endpoint.as_str(),
        ),
        "case {case:?}: expected the record the ended subscription still is, got {member}"
    );
    assert!(
        !text_of(&member, "Owner").is_empty(),
        "case {case:?}: expected the owning account, got {member}"
    );
    // The entry names a STATE and not a resource, so the word it carries is no ARN a caller may
    // act on: handing it back is bad input, as the sentinel of an unconfirmed subscription is.
    let (status, refused) = sns_signed(
        &emulator,
        "Unsubscribe",
        &[("SubscriptionArn", DELETED_LISTED)],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: an unsubscribe of the listed state must be refused as bad input, got \
         {status} / {refused}"
    );
}

/// RULE: "deletes a topic and all its subscriptions" (`DeleteTopic`) — so the subscriptions a
/// non-owner's unsubscribe only deactivated go with the topic as well: nothing can restore a
/// subscription of a topic that is gone, so the account-wide listing reports none of them.
#[tokio::test]
async fn a_deleted_topic_takes_its_ended_subscriptions_with_it() {
    let emulator = emulator();
    let (capture_url, sink) = given_sink(&emulator, "deleted-topic").await;
    let topic = element(
        &sns(&emulator, "CreateTopic", &[("Name", "deleted-topic")]).await,
        "TopicArn",
    );
    let case = "the ended subscription of a topic that is then deleted";
    let row = Row {
        case,
        protocol: HTTPS_PROTOCOL,
        path: "/take/deleted-topic",
        ending: Ending::UnsignedCall,
        listed_as: Some(DELETED_LISTED),
    };
    let subscription = given_confirmed(
        &emulator,
        &capture_url,
        &row,
        &topic,
        &format!("{sink}{}", row.path),
    )
    .await;
    let (status, answered) = sns_unsigned(
        &emulator,
        "Unsubscribe",
        &[("SubscriptionArn", &subscription)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the unsubscribe must answer 200, got {status} / {answered}"
    );
    assert_listed(
        &emulator,
        case,
        &topic,
        &[DELETED_LISTED],
        "once the subscription has ended",
    )
    .await;

    sns(&emulator, "DeleteTopic", &[("TopicArn", &topic)]).await;
    let by_account = listed_by_account(&emulator, &topic).await;
    assert!(
        by_account.is_empty(),
        "case {case:?}: a deleted topic's ended subscription is held by nobody, got \
         {by_account:?}"
    );
}
