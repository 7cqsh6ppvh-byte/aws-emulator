// SPDX-License-Identifier: CC0-1.0

//! The SELF-SERVICE unsubscribe a delivered notification announces, on the emulator a client
//! STARTS: the built binary, on its own port, with request authentication on, reached over TLS
//! with SigV4-signed calls — and, for the link itself, with no credential at all.
//!
//! The endpoint is a Lambda function URL this same emulator published, whose handler records
//! every request it was sent on an Amazon SQS queue, so what SNS POSTed is read back out of that
//! queue from outside the endpoint, exactly as a client observes a webhook.
//!
//! RULE: an `Unsubscribe` whose requester is NOT the subscription's owner — "if the Unsubscribe
//! call does not require authentication and the requester is not the subscription owner, a final
//! cancellation message is delivered to the endpoint, so that the endpoint owner can easily
//! resubscribe to the topic if the Unsubscribe request was unintended" (`Unsubscribe`), which is
//! the caller the `UnsubscribeURL` a delivered notification carries exists for — is ANSWERED,
//! deletes the subscription, and has that endpoint POSTed exactly ONE final cancellation, whose
//! `x-amz-sns-*` headers name that message, topic and subscription and whose `Token`
//! `ConfirmSubscription` accepts ("if the token is valid, the action creates a new
//! subscription"), restoring the subscription the visit ended. Until that token is presented the
//! subscription is still HELD for it, so the topic's listing reports it with `Deleted` where its
//! ARN was. An `Unsubscribe` the OWNER signed deletes the subscription and POSTs none: the owner
//! asked for it, so nothing holds it and the listing reports it no more.
//!
//! The rows differ along what the rule generalises over:
//!
//! * the REQUESTER — one subscription is ended by its owner's signed call and the other by an
//!   anonymous visit to the link it was handed, and the cancellations the endpoint recorded
//!   across both are counted together, so a POST made for the owner's own call fails the case
//!   just as a missing one does;
//! * the REGION the subscription lives in — the account's default and another, driven over the
//!   same started process, because this emulator serves every region at ONE address while the
//!   links it announces are the calls AWS writes on a regional endpoint, so the region such a
//!   visit acts in is the one the resource it names belongs to.
//!
//! Both rows of a round subscribe the SAME endpoint, as a client subscribing one webhook to
//! several topics does.
//!
//! The owning crate's `https_subscription_delivery` and `announced_link_address` suites span the
//! rest — the protocols, the endpoint kinds, a subscription that requires authentication for
//! deletion, and the address every announced link names — on a router they assemble with
//! authentication off. The emulator a client runs is a different configuration of the same code:
//! the credentials are verified, each call arrives over its own TLS connection, the link is
//! DIALLED at the address it announces from outside the process, and one process serves every
//! call — so a self-service unsubscribe that works in process and not on the started emulator is
//! a failure this suite reports rather than one only a client sees. The harness that starts the
//! binary is the shared one ([`crate::cfn_deployed_pipeline_on_a_started_emulator::Started`])
//! and the recording endpoint is the shared wiring
//! ([`crate::sns_https_delivery_on_a_started_emulator::given_sink`]).
//!
//! Nothing here waits a span out: every wait LOOKS for the condition it is about and leaves the
//! moment it holds, and the absence this suite asserts — no cancellation for the signed call —
//! is read off the records collected up to the cancellation the anonymous visit DID earn, which
//! is an arrival and not a deadline.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{form_encode, opt_element};
use crate::sns_https_delivery_on_a_started_emulator::{given_sink, parsed, sqs, Recorded};

/// How long a wait for a POST to reach the endpoint and its record to reach the capture queue
/// lasts before the case fails — the span after which a wait reports that what it looked for
/// never arrived, rather than a span anything here waits out.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How often such a wait looks again.
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How long the client waits on one `ReceiveMessage`, in seconds — "the duration (in seconds)
/// for which the call waits for a message to arrive in the queue before returning"
/// (`ReceiveMessageRequest$WaitTimeSeconds`): the wait a client makes for a delivery it cannot
/// otherwise be told about.
const WAIT_TIME_SECONDS: u64 = 1;

/// The API version every call of this service's query wire names.
const SNS_VERSION: &str = "2010-03-31";

/// What a topic's listing reports in place of the ARN of a subscription a credential-less
/// visit to its unsubscribe link ended: the subscription is still held, against the token that
/// cancellation carries, so it is still reported — under the state it is in.
const DELETED_LISTED: &str = "Deleted";

/// The kinds of document this scenario is about, as the `Type` member of a delivered envelope
/// and the `x-amz-sns-message-type` header name them.
const SUBSCRIPTION_CONFIRMATION: &str = "SubscriptionConfirmation";
const NOTIFICATION: &str = "Notification";
const UNSUBSCRIBE_CONFIRMATION: &str = "UnsubscribeConfirmation";

/// The XML namespace every answer of this API's own version carries, which is what a client
/// reading the answer to a followed link resolves its root element in.
const SNS_NAMESPACE: &str = "http://sns.amazonaws.com/doc/2010-03-31/";

/// One round of the rule: the region every SNS call of it is signed for and addressed to, and the
/// path on the recording endpoint its two subscriptions address.
struct Round {
    case: &'static str,
    region: &'static str,
    path: &'static str,
}

/// The rows differ along the region the subscriptions live in: the account's default, which is
/// what a client that configured nothing addresses, and another one, which is where the links a
/// delivery announces are the only statement of the region the call they write acts in.
const ROUNDS: &[Round] = &[
    Round {
        case: "a subscription of the account's default region",
        region: "us-east-1",
        path: "/take/default-region",
    },
    Round {
        case: "a subscription of a region other than the account's default",
        region: "us-west-2",
        path: "/take/other-region",
    },
];

/// One SNS query-wire call signed for, and addressed to, `region`, with the status and body text
/// it was answered.
fn sns_call(
    emulator: &Started,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={SNS_VERSION}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    emulator.call_in_region(
        region,
        "sns",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    )
}

/// The same call, which must be ANSWERED, as the XML text it answered.
fn sns(emulator: &Started, region: &str, action: &str, members: &[(&str, &str)]) -> String {
    let (status, text) = sns_call(emulator, region, action, members);
    assert_eq!(
        status, 200,
        "SNS {action} in {region} must answer 200, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    text
}

/// Everything the endpoint recorded, consumed as it is read: a reader of the capture queue
/// deletes every message it took, so one POST is counted exactly once however long the case runs.
struct Capture<'a> {
    emulator: &'a Started,
    /// The queue the endpoint's handler records on.
    url: String,
    /// The path whose requests this round is about — the endpoint its subscriptions address.
    path: String,
    /// Every request recorded on that path so far, in the order they were read.
    seen: Vec<Recorded>,
}

impl<'a> Capture<'a> {
    fn new(emulator: &'a Started, url: &str, path: &str) -> Self {
        Self {
            emulator,
            url: url.to_string(),
            path: path.to_string(),
            seen: Vec::new(),
        }
    }

    /// Take whatever is on the capture queue right now, keeping the requests addressed to the
    /// path this round's endpoint subscribes.
    fn look(&mut self) {
        let received = sqs(
            self.emulator,
            "ReceiveMessage",
            &json!({
                "QueueUrl": self.url,
                "MaxNumberOfMessages": 10,
                "WaitTimeSeconds": WAIT_TIME_SECONDS,
            }),
        );
        for message in received["Messages"].as_array().cloned().unwrap_or_default() {
            sqs(
                self.emulator,
                "DeleteMessage",
                &json!({
                    "QueueUrl": self.url,
                    "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
                }),
            );
            let captured = parsed(message["Body"].as_str().unwrap_or_default());
            let recorded = Recorded {
                path: captured["path"].as_str().unwrap_or_default().to_string(),
                headers: captured["headers"].clone(),
                body: captured["body"].as_str().unwrap_or_default().to_string(),
            };
            if recorded.path == self.path {
                self.seen.push(recorded);
            }
        }
    }

    /// The first request recorded whose document is of `message_type` and names `topic` — looked
    /// for until it is there.
    fn until_posted(&mut self, case: &str, message_type: &str, topic: &str) -> Recorded {
        let giving_up_at = Instant::now() + SETTLE_DEADLINE;
        loop {
            if let Some(found) = self.posted(message_type, topic).first().cloned() {
                return found;
            }
            assert!(
                Instant::now() < giving_up_at,
                "case {case:?}: expected a {message_type} POST naming {topic:?} at {:?}, the \
                 endpoint recorded {:?}; the log:\n{}",
                self.path,
                self.seen,
                self.emulator.log()
            );
            std::thread::sleep(LOOK_INTERVAL);
            self.look();
        }
    }

    /// Every request recorded so far whose document is of `message_type` and names `topic`.
    fn posted(&self, message_type: &str, topic: &str) -> Vec<Recorded> {
        self.seen
            .iter()
            .filter(|recorded| {
                let document = recorded.document();
                document["Type"].as_str() == Some(message_type)
                    && document["TopicArn"].as_str() == Some(topic)
            })
            .cloned()
            .collect()
    }

    /// Every request recorded so far whose document is of `message_type`, whichever topic it
    /// names: what the count of final cancellations across both rows is read off.
    fn posted_of_any_topic(&self, message_type: &str) -> Vec<Recorded> {
        self.seen
            .iter()
            .filter(|recorded| recorded.document()["Type"].as_str() == Some(message_type))
            .cloned()
            .collect()
    }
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

/// The subscription ARNs the topic's own listing reports
/// (`ListSubscriptionsByTopicResponse$Subscriptions`), which is what a client reads the effect of
/// an unsubscribe and of a restoration off.
fn listed(emulator: &Started, region: &str, topic: &str) -> Vec<String> {
    let reported = sns(
        emulator,
        region,
        "ListSubscriptionsByTopic",
        &[("TopicArn", topic)],
    );
    reported
        .split("<SubscriptionArn>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</SubscriptionArn>"))
        .map(|(arn, _rest)| arn.to_string())
        .collect()
}

/// The topic's listing, looked at until it reports exactly `expected` — the effect of a call this
/// scenario made, waited for as a client polling for it does.
fn until_listed(emulator: &Started, case: &str, region: &str, topic: &str, expected: &[&str]) {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reported = listed(emulator, region, topic);
        if reported
            .iter()
            .map(String::as_str)
            .eq(expected.iter().copied())
        {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected the listing of {topic:?} to report {expected:?}, got \
             {reported:?}; the log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// The topic `name` holds in `region`.
fn given_topic(emulator: &Started, case: &str, region: &str, name: &str) -> String {
    let created = sns(emulator, region, "CreateTopic", &[("Name", name)]);
    let topic = opt_element(&created, "TopicArn").unwrap_or_default();
    assert!(
        topic.contains(region),
        "case {case:?}: CreateTopic({name:?}) must answer the ARN of a topic of {region:?}, got \
         {created}"
    );
    topic
}

/// Subscribe the recording endpoint to `topic` over `https`, take the confirmation request its
/// endpoint is POSTed, and confirm the subscription with the token that request carried — the
/// only path a subscription to a URL has to `ConfirmSubscription`. The subscription's ARN.
fn subscribed_and_confirmed(
    emulator: &Started,
    capture: &mut Capture<'_>,
    round: &Round,
    topic: &str,
    endpoint: &str,
) -> String {
    let case = round.case;
    let subscribed = sns(
        emulator,
        round.region,
        "Subscribe",
        &[
            ("TopicArn", topic),
            ("Protocol", "https"),
            ("Endpoint", endpoint),
            ("ReturnSubscriptionArn", "true"),
        ],
    );
    let subscription = opt_element(&subscribed, "SubscriptionArn").unwrap_or_default();
    assert!(
        subscription.starts_with(topic),
        "case {case:?}: Subscribe must answer the ARN of a subscription of {topic:?}, got \
         {subscribed}"
    );
    let confirmation = capture.until_posted(case, SUBSCRIPTION_CONFIRMATION, topic);
    let document = confirmation.document();
    let token = document["Token"].as_str().unwrap_or_default().to_string();
    assert!(
        !token.is_empty(),
        "case {case:?}: the confirmation request of {topic:?} must carry a Token, got {document}"
    );
    let confirmed = sns(
        emulator,
        round.region,
        "ConfirmSubscription",
        &[("TopicArn", topic), ("Token", &token)],
    );
    assert_eq!(
        opt_element(&confirmed, "SubscriptionArn").as_deref(),
        Some(subscription.as_str()),
        "case {case:?}: the confirmation request's token must confirm {subscription:?}, got \
         {confirmed}"
    );
    until_listed(
        emulator,
        case,
        round.region,
        topic,
        &[subscription.as_str()],
    );
    subscription
}

/// RULE: on the emulator a client starts, an anonymous visit to the `UnsubscribeURL` a delivered
/// notification announces is answered with the API's own `UnsubscribeResponse` document, ends the
/// subscription, and has the endpoint POSTed exactly one `UnsubscribeConfirmation` whose
/// `x-amz-sns-*` headers name that message, topic and subscription and whose `Token` restores it
/// — while the subscription the OWNER ended with a signed `Unsubscribe` earns no such POST.
#[test]
fn only_the_anonymous_unsubscribe_link_posts_a_cancellation_on_a_started_emulator() {
    let emulator = Started::start();
    let (capture_url, sink) = given_sink(&emulator, "the self-service unsubscribe link");

    for (index, round) in ROUNDS.iter().enumerate() {
        let case = round.case;
        let endpoint = format!("{sink}{}", round.path);
        let mut capture = Capture::new(&emulator, &capture_url, round.path);

        // Two topics, one endpoint: the subscription whose owner ends it, and the subscription
        // its endpoint's owner ends by following the link it was handed.
        let owned_topic = given_topic(
            &emulator,
            case,
            round.region,
            &format!("started-unsubscribe-owned-{index}"),
        );
        let visited_topic = given_topic(
            &emulator,
            case,
            round.region,
            &format!("started-unsubscribe-visited-{index}"),
        );
        let owned =
            subscribed_and_confirmed(&emulator, &mut capture, round, &owned_topic, &endpoint);
        let visited =
            subscribed_and_confirmed(&emulator, &mut capture, round, &visited_topic, &endpoint);

        // The OWNER's own call, signed with the credentials this emulator published: the
        // subscription is deleted — which its topic's listing then reports — and the endpoint is
        // sent nothing, which the count below is what asserts.
        let (status, answered) = sns_call(
            &emulator,
            round.region,
            "Unsubscribe",
            &[("SubscriptionArn", &owned)],
        );
        assert_eq!(
            status, 200,
            "case {case:?}: the owner's signed Unsubscribe of {owned:?} must answer 200, got \
             {status} with {answered}; the log:\n{}",
            emulator.log()
        );
        until_listed(&emulator, case, round.region, &owned_topic, &[]);
        capture.look();

        // The notification of a publish, and the link it announces for the endpoint's owner.
        let message = "the body whose notification announces the link";
        let published = sns(
            &emulator,
            round.region,
            "Publish",
            &[("TopicArn", &visited_topic), ("Message", message)],
        );
        let message_id = opt_element(&published, "MessageId").unwrap_or_default();
        let notification = capture.until_posted(case, NOTIFICATION, &visited_topic);
        let document = notification.document();
        assert_eq!(
            (document["MessageId"].as_str(), document["Message"].as_str()),
            (Some(message_id.as_str()), Some(message)),
            "case {case:?}: expected the notification of {message_id:?}, got {document}"
        );
        let link = document["UnsubscribeURL"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the notification announces no UnsubscribeURL, got {document}")
            })
            .to_string();
        assert!(
            link.contains(&visited),
            "case {case:?}: expected the link of {visited:?}, got {link:?}"
        );

        // FOLLOWED as its endpoint's owner does: dialled at exactly the address it announces,
        // from outside this process, with no credential of any kind — the one caller such a link
        // exists for, even here where every other request's signature is verified.
        let authority = link
            .strip_prefix("https://")
            .and_then(|rest| rest.split(['/', '?']).next())
            .unwrap_or_default();
        assert_eq!(
            authority,
            emulator.authority(),
            "case {case:?}: the announced link must name the address this emulator is served at, \
             port included, got {link:?}"
        );
        let visit = emulator
            .client()
            .get(&link)
            .send()
            .unwrap_or_else(|error| panic!("case {case:?}: nothing answered at {link:?}: {error}"));
        let status = visit.status().as_u16();
        let body = visit.text().unwrap_or_default();
        let unsubscribe_document = format!("{{{SNS_NAMESPACE}}}UnsubscribeResponse");
        assert_eq!(
            (status, root_element(&body).as_str()),
            (200, unsubscribe_document.as_str()),
            "case {case:?}: following {link:?} must answer the API's own unsubscribe document, \
             got {status} with {body}; the log:\n{}",
            emulator.log()
        );
        // The subscription the visit ended is still HELD, against the token the cancellation
        // carries, so the topic reports it under that state rather than dropping it
        // ([`DELETED_LISTED`]) — while the one its owner ended is reported by nobody.
        until_listed(
            &emulator,
            case,
            round.region,
            &visited_topic,
            &[DELETED_LISTED],
        );

        // Exactly ONE final cancellation, for the subscription the anonymous visit ended: the
        // count spans both rows, so the owner's own call having POSTed one would fail here too.
        let cancellation = capture.until_posted(case, UNSUBSCRIBE_CONFIRMATION, &visited_topic);
        let every_cancellation = capture.posted_of_any_topic(UNSUBSCRIBE_CONFIRMATION);
        assert_eq!(
            every_cancellation.len(),
            1,
            "case {case:?}: expected exactly one {UNSUBSCRIBE_CONFIRMATION} POST across both \
             subscriptions, got {every_cancellation:?}"
        );
        let document = cancellation.document();
        let posted_message_id = document["MessageId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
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

        // Its token is the undo the message exists for: it restores the subscription the visit
        // ended, which the topic's listing then reports again.
        let token = document["Token"].as_str().unwrap_or_default().to_string();
        assert!(
            !token.is_empty(),
            "case {case:?}: the cancellation must carry a Token, got {document}"
        );
        let restored = sns(
            &emulator,
            round.region,
            "ConfirmSubscription",
            &[("TopicArn", &visited_topic), ("Token", &token)],
        );
        assert_eq!(
            opt_element(&restored, "SubscriptionArn").as_deref(),
            Some(visited.as_str()),
            "case {case:?}: the cancellation's token must restore {visited:?}, got {restored}"
        );
        until_listed(
            &emulator,
            case,
            round.region,
            &visited_topic,
            &[visited.as_str()],
        );
    }
}
