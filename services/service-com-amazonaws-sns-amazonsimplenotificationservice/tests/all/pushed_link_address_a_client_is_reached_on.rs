// SPDX-License-Identifier: CC0-1.0

//! The SELF-SERVICE unsubscribe link of a document POSTED to a subscribed URL, when the address
//! a client reaches this emulator at is NOT the address this process is published at.
//!
//! The RULE asserted here: every link a delivered Amazon SNS document carries — the
//! `SubscribeURL` a confirmation request states and the `UnsubscribeURL` a notification carries,
//! "a URL that you can use to unsubscribe the endpoint from this topic. If you visit this URL,
//! Amazon SNS unsubscribes the endpoint" (Amazon SNS Developer Guide, "Parsing message formats")
//! — names ONE authority, and that authority is the `host:port` A CLIENT REACHES THIS EMULATOR
//! AT: the address the call that produced the document arrived on, where that names an interface
//! this process listens on (the address a front end re-addressing traffic here states its client
//! dialled, else the `Host` the call carries), and the address this process is SERVED at for a
//! call that reached one of AWS's own hosts instead. The PORT is part of it because such a
//! member is DIALLED by whoever holds the document: a link dropping it names the default `https`
//! port, which this process does not answer on, so the one-click action the member exists for
//! would reach nothing. Following the link AT THE ADDRESS IT NAMES, with no credential — which
//! is all the endpoint's owner holds — is answered with this API's own `UnsubscribeResponse`
//! document, ends the subscription the link names, and has that endpoint POSTed exactly ONE
//! final cancellation, whose `x-amz-sns-*` headers name that message, topic and subscription and
//! whose `Token` restores it ("if the token is valid, the action creates a new subscription",
//! `ConfirmSubscription`) — while a subscription its OWNER ended with a signed `Unsubscribe`
//! earns no such POST, because "if the Unsubscribe call does not require authentication and the
//! requester is not the subscription owner, a final cancellation message is delivered to the
//! endpoint" (`Unsubscribe`).
//!
//! The recipient here is an ENDPOINT THIS EMULATOR SERVES — a subscribed `https` URL, which is a
//! Lambda function URL of this same emulator whose handler records every request it was POSTed
//! on an Amazon SQS queue — so the document is read back from outside the endpoint and its link
//! is followed exactly as a client that was handed it dials it.
//!
//! The rows differ along what the rule generalises over: WHICH statement of the client's address
//! the publishing call carries (a front end's, then the `Host` of a client dialling this process
//! directly, then one of AWS's own hosts, which names no address of this process), and the FORM
//! of that address (a loopback literal with a port, the loopback name with one, an IPv6 literal).
//! Every row publishes a base OTHER than the address its client reached, which is what a front
//! end re-addressing traffic to this process makes of every call, so each row says which of the
//! two addresses the announcement follows.
//!
//! `announced_link_address.rs` spans the form of the PUBLISHED base for the same subscriber and
//! reads the sibling `SigningCertURL` — the member such a subscriber FETCHES itself, announced on
//! the host alone — beside those links;
//! `announced_address_a_client_is_reached_on.rs` spans the same arrival dimension for a document
//! a client of this emulator reads out of a queue.
//!
//! Nothing here waits a span out: every wait LOOKS for the POST or the listing it is about and
//! leaves the moment it is there.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::https_subscription_delivery::{
    given_function_url, recorded_for, Recorded, SINK_HANDLER,
};
use crate::lambda_subscription_dead_letter::given_queue;
use crate::lambda_subscription_delivery::{
    emulator_served_at, fetch, given_function_running, sns_reached_at, Emulator,
};
use crate::signing_certificate_address::https_authority;
use crate::sqs_subscription_delivery::element;

/// The subscription protocol under test: the endpoint is a URL, POSTed to over HTTPS.
const HTTPS_PROTOCOL: &str = "https";

/// The XML namespace every answer of this API's own version carries, which is what a client
/// reading the answer to a followed link resolves its root element in.
const SNS_NAMESPACE: &str = "http://sns.amazonaws.com/doc/2010-03-31/";

/// The kinds of document one subscription's endpoint is POSTed, as the `Type` member of each
/// and the `x-amz-sns-message-type` header name them.
const SUBSCRIPTION_CONFIRMATION: &str = "SubscriptionConfirmation";
const NOTIFICATION: &str = "Notification";
const UNSUBSCRIBE_CONFIRMATION: &str = "UnsubscribeConfirmation";

/// How long a wait for a POST, or for the listing to report what a call did, lasts before the
/// case fails — the span after which a wait reports that what it looked for never arrived,
/// rather than a span anything here waits out.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);

/// How often such a wait looks again.
const LOOK_INTERVAL: Duration = Duration::from_millis(25);

/// One row: the base this process publishes, how the publishing call states the address its
/// client reached this emulator at, and the authority every link of the delivered documents must
/// then name.
struct Row {
    case: &'static str,
    /// The base URL the data port is published at.
    served_at: &'static str,
    /// The `Host` the call carries.
    reached: &'static str,
    /// The address a front end states its client dialled, for a call that came through one.
    forwarded: Option<&'static str>,
    /// The authority — `host:port` — every link of the delivered documents names.
    announced: &'static str,
}

/// The rows: a front end's statement of the client's address, the `Host` of a client dialling
/// this process directly in three forms, and one of AWS's own hosts — which names no address of
/// this process, so the announcement stays on the base this process is served at.
const ROWS: &[Row] = &[
    Row {
        case: "a front end re-addressing the publish here, stating the client's own address",
        served_at: "https://127.0.0.1:9297",
        reached: "127.0.0.1:9297",
        forwarded: Some("127.0.0.1:46327"),
        announced: "127.0.0.1:46327",
    },
    Row {
        case: "a client dialling this process on an address other than the published base",
        served_at: "https://127.0.0.1:9297",
        reached: "127.0.0.1:46327",
        forwarded: None,
        announced: "127.0.0.1:46327",
    },
    Row {
        case: "the loopback name on a port of its own",
        served_at: "https://localhost:43677",
        reached: "localhost:38211",
        forwarded: None,
        announced: "localhost:38211",
    },
    Row {
        case: "an IPv6 loopback literal carrying a port",
        served_at: "https://[::1]:9297",
        reached: "[::1]:38211",
        forwarded: None,
        announced: "[::1]:38211",
    },
    Row {
        case: "a publish that reached one of AWS's own hosts, announced the served address",
        served_at: "https://127.0.0.1:43677",
        reached: "sns.us-east-1.amazonaws.com",
        forwarded: None,
        announced: "127.0.0.1:43677",
    },
];

/// The value of `member` in `document`, with a failing case for a document carrying none.
fn member_of(case: &str, document: &Value, member: &str) -> String {
    document[member]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the document to carry {member}, got {document}")
        })
        .to_string()
}

/// The root element of the XML `document`, named `{namespace}local` the way an XML reader that
/// resolves namespaces names it — which is what a client holding a link judges the answer by.
fn root_element(document: &str) -> String {
    let mut rest = document.trim_start();
    while let Some(after) = rest.strip_prefix("<?").or_else(|| rest.strip_prefix("<!")) {
        rest = match after.find('>') {
            Some(at) => after[at + 1..].trim_start(),
            None => "",
        };
    }
    let Some(tag) = rest
        .strip_prefix('<')
        .and_then(|open| open.split_once('>').map(|(tag, _rest)| tag))
    else {
        return String::new();
    };
    let local = tag
        .split([' ', '\t', '\n', '\r', '/'])
        .next()
        .unwrap_or_default();
    let namespace = tag
        .split_once("xmlns=\"")
        .and_then(|(_before, rest)| rest.split_once('"'))
        .map(|(value, _rest)| value)
        .unwrap_or_default();
    format!("{{{namespace}}}{local}")
}

/// Everything the endpoint recorded on one path, held across the phases of a row: BOTH
/// subscriptions of a row address ONE endpoint, as a client subscribing one webhook to several
/// topics does, so every POST is recorded on one queue and a phase reads its own by the TOPIC and
/// the kind of document it names — leaving the rest in hand for a later phase rather than
/// dropping it.
struct Capture {
    /// The queue the endpoint's handler records on.
    url: String,
    /// The path whose requests this row is about.
    path: String,
    /// Every request recorded on that path so far.
    seen: Vec<Recorded>,
}

impl Capture {
    fn new(url: &str, path: &str) -> Self {
        Self {
            url: url.to_string(),
            path: path.to_string(),
            seen: Vec::new(),
        }
    }

    /// Take whatever the endpoint has recorded right now, without waiting for anything to
    /// arrive.
    async fn look(&mut self, emulator: &Emulator) {
        self.seen
            .extend(recorded_for(emulator, &self.url, &self.path, 0).await);
    }

    /// The first request recorded whose document is of `message_type` and names `topic`, looked
    /// for until it is there.
    async fn until_posted(
        &mut self,
        emulator: &Emulator,
        case: &str,
        message_type: &str,
        topic: &str,
    ) -> Recorded {
        let giving_up_at = Instant::now() + SETTLE_DEADLINE;
        loop {
            self.look(emulator).await;
            if let Some(found) = self.posted(case, message_type, topic).first().cloned() {
                return found;
            }
            assert!(
                Instant::now() < giving_up_at,
                "case {case:?}: expected a {message_type} POST naming {topic:?} at {:?}, the \
                 endpoint recorded {:?}",
                self.path,
                self.seen
            );
            ::tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }

    /// Every request recorded so far whose document is of `message_type` and names `topic`.
    fn posted(&self, case: &str, message_type: &str, topic: &str) -> Vec<Recorded> {
        self.of_type(case, message_type)
            .into_iter()
            .filter(|recorded| {
                recorded.document(case)["TopicArn"].as_str() == Some(topic)
            })
            .collect()
    }

    /// Every request recorded so far whose document is of `message_type`, whichever topic it
    /// names: what the count of final cancellations across a row's two subscriptions is read
    /// off.
    fn of_type(&self, case: &str, message_type: &str) -> Vec<Recorded> {
        self.seen
            .iter()
            .filter(|recorded| {
                recorded.document(case)["Type"].as_str() == Some(message_type)
            })
            .cloned()
            .collect()
    }
}

/// The subscription ARNs the topic's own listing reports
/// (`ListSubscriptionsByTopicResponse$Subscriptions`), which is what a client reads the effect of
/// an unsubscribe and of a restoration off.
async fn listed(emulator: &Emulator, row: &Row, topic: &str) -> Vec<String> {
    let reported = sns_reached_at(
        emulator,
        row.reached,
        row.forwarded,
        "ListSubscriptionsByTopic",
        &[("TopicArn", topic)],
    )
    .await;
    reported
        .split("<SubscriptionArn>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</SubscriptionArn>"))
        .map(|(arn, _rest)| arn.to_string())
        .collect()
}

/// Wait until the topic's listing reports `subscription` (or stops reporting it), which is the
/// effect of a call this row made, looked for as a client polling for it does.
async fn until_listed(
    emulator: &Emulator,
    row: &Row,
    topic: &str,
    subscription: &str,
    expected: bool,
) {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reported = listed(emulator, row, topic).await;
        if reported.iter().any(|arn| arn == subscription) == expected {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected the listing of {topic:?} to report {subscription:?} \
             ({expected}), got {reported:?}",
            case = row.case
        );
        ::tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Subscribe the recording endpoint to `topic` over `https`, take the confirmation request its
/// endpoint is POSTed, and confirm the subscription with the token that request carried — the
/// only path a subscription to a URL has to `ConfirmSubscription`. Its ARN, beside the
/// confirmation request's own document.
async fn subscribed_and_confirmed(
    emulator: &Emulator,
    capture: &mut Capture,
    row: &Row,
    topic: &str,
    endpoint: &str,
) -> (String, Value) {
    let case = row.case;
    let subscription = element(
        &sns_reached_at(
            emulator,
            row.reached,
            row.forwarded,
            "Subscribe",
            &[
                ("TopicArn", topic),
                ("Protocol", HTTPS_PROTOCOL),
                ("Endpoint", endpoint),
                ("ReturnSubscriptionArn", "true"),
            ],
        )
        .await,
        "SubscriptionArn",
    );
    let request = capture
        .until_posted(emulator, case, SUBSCRIPTION_CONFIRMATION, topic)
        .await;
    let document = request.document(case);
    let token = member_of(case, &document, "Token");
    let confirmed = sns_reached_at(
        emulator,
        row.reached,
        row.forwarded,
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
    until_listed(emulator, row, topic, &subscription, true).await;
    (subscription, document)
}

/// RULE: the links of a document POSTed to a subscribed URL name the address a CLIENT reaches
/// this emulator at — the one the publishing call arrived on where that names an interface this
/// process listens on, else the one this process is served at — port included; a credential-less
/// visit to the `UnsubscribeURL` there is answered with this API's own `UnsubscribeResponse`
/// document, ends the subscription it names, and draws exactly ONE final cancellation to the
/// endpoint, whose headers name that message, topic and subscription and whose token restores
/// the subscription — while the subscription its owner ended with a signed `Unsubscribe` draws
/// none.
#[tokio::test]
async fn the_link_a_pushed_notification_carries_names_the_address_its_client_reaches() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = emulator_served_at(row.served_at);
        let (capture_url, _capture_arn) =
            given_queue(&emulator, &format!("pushed-link-capture-{index}")).await;
        let function = format!("pushed-link-sink-{index}");
        given_function_running(
            &emulator,
            &function,
            &SINK_HANDLER.replace("{queue_url}", &capture_url),
        )
        .await;
        let sink = given_function_url(&emulator, &function).await;
        let path = "/take/pushed-link";
        let endpoint = format!("{sink}{path}");
        let mut capture = Capture::new(&capture_url, path);

        // Two topics, one endpoint: the subscription whose OWNER ends it, and the subscription
        // its endpoint's owner ends by following the link it was handed.
        let owned_topic = element(
            &sns_reached_at(
                &emulator,
                row.reached,
                row.forwarded,
                "CreateTopic",
                &[("Name", &format!("pushed-link-owned-{index}"))],
            )
            .await,
            "TopicArn",
        );
        let visited_topic = element(
            &sns_reached_at(
                &emulator,
                row.reached,
                row.forwarded,
                "CreateTopic",
                &[("Name", &format!("pushed-link-visited-{index}"))],
            )
            .await,
            "TopicArn",
        );
        let (owned, _confirmation_of_the_owned) =
            subscribed_and_confirmed(&emulator, &mut capture, row, &owned_topic, &endpoint).await;
        let (visited, confirmation) =
            subscribed_and_confirmed(&emulator, &mut capture, row, &visited_topic, &endpoint)
                .await;

        // The link the confirmation request stated is announced on the address this client
        // reaches: both documents a subscriber is handed name that ONE authority.
        let subscribe_url = member_of(case, &confirmation, "SubscribeURL");
        assert_eq!(
            https_authority(case, "SubscribeURL", &subscribe_url),
            row.announced,
            "case {case:?}: SubscribeURL must name the address this client reaches this emulator \
             at, port included ({announced:?}), got {subscribe_url:?}",
            announced = row.announced
        );

        // The OWNER's own signed call: the subscription is deleted, which its topic's listing
        // then reports, and nothing is POSTed for it — the count below is what asserts that.
        sns_reached_at(
            &emulator,
            row.reached,
            row.forwarded,
            "Unsubscribe",
            &[("SubscriptionArn", &owned)],
        )
        .await;
        until_listed(&emulator, row, &owned_topic, &owned, false).await;

        // The notification of a publish, and the link it announces for the endpoint's owner.
        let message = "the body whose notification announces the link";
        let message_id = element(
            &sns_reached_at(
                &emulator,
                row.reached,
                row.forwarded,
                "Publish",
                &[("TopicArn", &visited_topic), ("Message", message)],
            )
            .await,
            "MessageId",
        );
        let notification = capture
            .until_posted(&emulator, case, NOTIFICATION, &visited_topic)
            .await
            .document(case);
        assert_eq!(
            (
                notification["MessageId"].as_str(),
                notification["Message"].as_str(),
            ),
            (Some(message_id.as_str()), Some(message)),
            "case {case:?}: expected the notification of {message_id:?}, got {notification}"
        );
        let unsubscribe_url = member_of(case, &notification, "UnsubscribeURL");
        assert_eq!(
            https_authority(case, "UnsubscribeURL", &unsubscribe_url),
            row.announced,
            "case {case:?}: UnsubscribeURL must name the address this client reaches this \
             emulator at, port included ({announced:?}), got {unsubscribe_url:?}",
            announced = row.announced
        );
        assert!(
            unsubscribe_url.ends_with(&format!("?Action=Unsubscribe&SubscriptionArn={visited}")),
            "case {case:?}: the link must write the call that ends {visited:?}, got \
             {unsubscribe_url:?}"
        );

        // FOLLOWED as its endpoint's owner does: at exactly the address it announces, with no
        // credential of any kind — the one caller such a link exists for.
        let (status, answered) = fetch(&emulator, &unsubscribe_url).await;
        assert_eq!(
            (status, root_element(&answered)),
            (200, format!("{{{SNS_NAMESPACE}}}UnsubscribeResponse")),
            "case {case:?}: following {unsubscribe_url:?} must answer this API's own unsubscribe \
             document, got {status} / {answered}"
        );
        until_listed(&emulator, row, &visited_topic, &visited, false).await;

        // Exactly ONE final cancellation, for the subscription the credential-less visit ended:
        // the count spans both subscriptions, so a POST made for the owner's own call fails this
        // case just as a missing one does.
        let cancellation = capture
            .until_posted(&emulator, case, UNSUBSCRIBE_CONFIRMATION, &visited_topic)
            .await;
        capture.look(&emulator).await;
        let every_cancellation = capture.of_type(case, UNSUBSCRIBE_CONFIRMATION);
        assert_eq!(
            every_cancellation.len(),
            1,
            "case {case:?}: expected exactly one {UNSUBSCRIBE_CONFIRMATION} POST across both \
             subscriptions, got {every_cancellation:?}"
        );
        let document = cancellation.document(case);
        let posted_message_id = member_of(case, &document, "MessageId");
        assert_eq!(
            (
                cancellation.header("x-amz-sns-message-type"),
                cancellation.header("x-amz-sns-message-id"),
                cancellation.header("x-amz-sns-topic-arn"),
                cancellation.header("x-amz-sns-subscription-arn"),
            ),
            (
                Some(UNSUBSCRIBE_CONFIRMATION),
                Some(posted_message_id.as_str()),
                Some(visited_topic.as_str()),
                Some(visited.as_str()),
            ),
            "case {case:?}: expected the cancellation's headers to name that message, topic and \
             subscription, got {:?} with {document}",
            cancellation.headers
        );

        // Its own link is announced at the same address, and the token it carries is the undo the
        // message exists for: following it restores the subscription the visit ended, which the
        // topic's listing then reports again.
        let restore_url = member_of(case, &document, "SubscribeURL");
        assert_eq!(
            https_authority(case, "SubscribeURL", &restore_url),
            row.announced,
            "case {case:?}: the cancellation's SubscribeURL must name the address this client \
             reaches this emulator at, port included ({announced:?}), got {restore_url:?}",
            announced = row.announced
        );
        let (status, restored) = fetch(&emulator, &restore_url).await;
        assert_eq!(
            status, 200,
            "case {case:?}: following {restore_url:?} must restore {visited:?}, got {status} / \
             {restored}"
        );
        assert_eq!(
            element(&restored, "SubscriptionArn"),
            visited,
            "case {case:?}: following {restore_url:?} must answer {visited:?}, got {restored}"
        );
        until_listed(&emulator, row, &visited_topic, &visited, true).await;
    }
}
