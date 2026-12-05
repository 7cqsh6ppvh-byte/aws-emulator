// SPDX-License-Identifier: CC0-1.0

//! What a client POLLING a queue's depth learns about an inbound-mail pipeline: the count
//! `GetQueueAttributes` reports for a queue subscribed to the topic an Amazon SES receipt rule's
//! `SNSAction` publishes to — through the WHOLE mounted service set, the one
//! `core/router/src/lib.rs` assembles for the binary.
//!
//! The RULE under test: **`ApproximateNumberOfMessages` is "the approximate number of messages
//! available for retrieval from the queue"
//! (`smithy_query(query="doc",shape="QueueAttributeName",member="ApproximateNumberOfMessages")`),
//! so it is derived from the messages the queue itself holds available at that instant and from
//! nothing else: it is zero before anything is enqueued, it rises by one for each notification a
//! delivery hands the queue — a notification the receipt rule's `SNSAction` published and Amazon
//! SNS fanned out, which the queue is handed as a service's delivery rather than as a client's
//! own send — and it is zero again once a consumer has taken and deleted them. It is never a
//! constant, and never a counter a delivery path leaves untouched.**
//!
//! Three crates have to agree for the rule to hold — Amazon SES receives the mail its active
//! receipt rule set applies to and publishes it, Amazon SNS fans the notification out to the
//! subscribed queue, and Amazon SQS holds the message and reports the depth a consumer polls —
//! so the suite lives here: a crate-local suite only ever sees one side of it.
//!
//! The rows differ along what the rule generalises over:
//!
//! * HOW MANY messages the pipeline receives, and so the count the attribute reports (one, two,
//!   three) — the attribute is a COUNT, and one message is only its smallest non-zero case;
//! * WHAT the subscribed queue's policy grants: the documented grant for the delivery, and the
//!   same grant scoped by condition to the publishing topic (`aws:SourceArn`);
//! * WHERE the mailboxes sit relative to the account's verified domain identity: in the domain
//!   itself, and in a SUBDOMAIN of it — "a verified domain covers the mailboxes in it and in its
//!   subdomains", which is the shape an inbound-mail pipeline addressed at a per-run subdomain of
//!   a verified domain has.
//!
//! Every row reads the depth before anything is sent, so the count it then reports is one it
//! reached rather than one it started at; and every row reads it again after its consumer has
//! deleted what arrived, so the count is shown to FALL as well as rise. Nothing here waits for a
//! span of time: a row polls for the CONDITION it expects under a generous deadline
//! (`depth_reaching`), and stops as soon as the queue reports it.
//!
//! `ses_receipt_rule_sns_action_notifies_its_subscribed_queue` pins what the published
//! NOTIFICATION says about the received message; what is pinned here is the DEPTH COUNTER a
//! client polls to learn whether the mail reached its target at all.

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{
    drain_until, given_topic_with_subscriber, Grant,
};
use crate::query_wire::element;
use crate::ses_delivery_event_advances_the_subscribed_queue::{depth, depth_reaching};
use crate::ses_receipt_rule_sns_action_notifies_its_subscribed_queue::{
    field, given_verified_identity, ses,
};
use crate::ses_send_events_reach_a_subscribed_queue::{router, REGION};

/// The domain identity this account holds, and therefore the domain it both sends from and
/// receives mail for.
const DOMAIN: &str = "inbound-depth.example.com";

/// A SUBDOMAIN of that domain, which the domain identity covers without being verified itself:
/// "a verified domain covers the mailboxes in it and in its subdomains".
const SUBDOMAIN: &str = "run-7f3a.inbound-depth.example.com";

/// The `notificationType` a notification about a message this account RECEIVED carries.
const RECEIVED: &str = "Received";

/// `ReceiptRule$Name` of the one rule each row's active set holds.
const RULE: &str = "publish-every-recipient";

/// The text body every send carries.
const BODY_TEXT: &str = "inbound depth probe body";

/// Where this row's mailboxes sit relative to the verified domain identity.
#[derive(Debug, Clone, Copy)]
enum Mailboxes {
    /// In the verified domain itself.
    InTheVerifiedDomain,
    /// In a subdomain of it, which the domain identity covers.
    InASubdomainOfIt,
}

impl Mailboxes {
    /// The domain this row's sender and recipient are mailboxes of.
    fn domain(self) -> &'static str {
        match self {
            Self::InTheVerifiedDomain => DOMAIN,
            Self::InASubdomainOfIt => SUBDOMAIN,
        }
    }

    /// The mailbox every send of this row is from.
    fn sender(self) -> String {
        format!("postmaster@{}", self.domain())
    }

    /// The mailbox every send of this row is addressed to — which the account receives mail for,
    /// so the active rule set is applied to it.
    fn recipient(self) -> String {
        format!("inbox@{}", self.domain())
    }
}

/// The rule set `rule_set` of this account, made ACTIVE, holding ONE enabled rule that states no
/// recipient condition at all — "if this field is not specified, this rule matches all recipients
/// on all verified domains" — and publishes to `topic`.
async fn given_active_rule_set(
    router: &MultiServiceRouter,
    case: &str,
    rule_set: &str,
    topic: &str,
) {
    ses(
        router,
        case,
        "CreateReceiptRuleSet",
        &[field("RuleSetName", rule_set)],
    )
    .await;
    ses(
        router,
        case,
        "CreateReceiptRule",
        &[
            field("RuleSetName", rule_set),
            field("Rule.Name", RULE),
            field("Rule.Enabled", "true"),
            field("Rule.ScanEnabled", "false"),
            field("Rule.Actions.member.1.SNSAction.TopicArn", topic),
        ],
    )
    .await;
    ses(
        router,
        case,
        "SetActiveReceiptRuleSet",
        &[field("RuleSetName", rule_set)],
    )
    .await;

    // The set a received message is evaluated against, read back from the service itself: a row
    // asserting on a queue's depth proves nothing about a rule the account does not hold.
    let active = ses(router, case, "DescribeActiveReceiptRuleSet", &[]).await;
    let held = crate::query_wire::elements(&active, "Name");
    assert!(
        held.iter().any(|name| name == RULE),
        "case {case:?}: the active rule set must hold {RULE}, got {held:?}"
    );
}

/// One classic `SendEmail` of `mailboxes`, answering the `MessageId` it was accepted under.
async fn send(
    router: &MultiServiceRouter,
    case: &str,
    mailboxes: Mailboxes,
    subject: &str,
) -> String {
    let answered = ses(
        router,
        case,
        "SendEmail",
        &[
            field("Source", mailboxes.sender()),
            field("Destination.ToAddresses.member.1", mailboxes.recipient()),
            field("Message.Subject.Data", subject),
            field("Message.Body.Text.Data", BODY_TEXT),
        ],
    )
    .await;
    let message_id = element(&answered, "MessageId");
    assert!(
        !message_id.is_empty(),
        "case {case:?}: an accepted send must answer a MessageId, got {answered}"
    );
    message_id
}

/// The `mail.messageId` each arrived notification names, sorted so a row compares the SET that
/// arrived rather than the order the deliveries happened to be made in.
fn carried_message_ids(case: &str, notifications: &[Value]) -> Vec<String> {
    let mut ids: Vec<String> = notifications
        .iter()
        .map(|notification| {
            assert_eq!(
                notification["notificationType"].as_str(),
                Some(RECEIVED),
                "case {case:?}: each arrived notification is about a message this account \
                 received, got {notification}"
            );
            notification["mail"]["messageId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    ids.sort();
    ids
}

/// One row: what it is called, the names its topic, queue and rule set are made under, how many
/// messages the pipeline receives, how the queue's policy grants the delivery, and where its
/// mailboxes sit.
struct Row {
    case: &'static str,
    name: &'static str,
    messages: usize,
    grant: Grant,
    mailboxes: Mailboxes,
}

/// The rows: the count the attribute has to report, the grant the delivery is made under, and the
/// mailboxes the pipeline is addressed at.
const ROWS: &[Row] = &[
    Row {
        case: "one received message, the documented grant, mailboxes in the verified domain",
        name: "inbound-depth-one",
        messages: 1,
        grant: Grant::Unscoped,
        mailboxes: Mailboxes::InTheVerifiedDomain,
    },
    Row {
        case: "two received messages, the grant scoped to the publishing topic, mailboxes in a \
               subdomain of the verified domain",
        name: "inbound-depth-two",
        messages: 2,
        grant: Grant::ScopedToTopic,
        mailboxes: Mailboxes::InASubdomainOfIt,
    },
    Row {
        case: "three received messages, the grant scoped to the publishing topic, mailboxes in \
               the verified domain",
        name: "inbound-depth-three",
        messages: 3,
        grant: Grant::ScopedToTopic,
        mailboxes: Mailboxes::InTheVerifiedDomain,
    },
    Row {
        case: "one received message addressed at a subdomain of the verified domain, the \
               documented grant",
        name: "inbound-depth-subdomain",
        messages: 1,
        grant: Grant::Unscoped,
        mailboxes: Mailboxes::InASubdomainOfIt,
    },
];

/// RULE: the depth a queue reports is the number of messages it holds available, so a queue fed
/// by a receipt rule's `SNSAction` reports one for each notification delivered to it, and none
/// again once its consumer has deleted them.
#[tokio::test]
async fn the_reported_depth_counts_the_notifications_an_inbound_mail_pipeline_delivered() {
    let (router, _engine) = router();
    // ONE domain identity for the whole suite: it is the account's, not a row's, and a verified
    // domain covers the mailboxes of its subdomains as well as its own.
    given_verified_identity(&router, "the receiving account", DOMAIN).await;

    for row in ROWS {
        let case = row.case;
        let (topic, url) =
            given_topic_with_subscriber(&router, case, REGION, row.name, row.grant).await;
        given_active_rule_set(&router, case, row.name, &topic).await;

        // Nothing has been received, so the queue holds nothing: the count a client polls starts
        // at zero rather than at the number it will reach.
        let before = depth(&router, case, &url).await;
        assert_eq!(
            before, "0",
            "case {case:?}: a queue nothing has been delivered to must report no available \
             message, got {before:?}"
        );

        let mut sent: Vec<String> = Vec::new();
        for index in 0..row.messages {
            let subject = format!("{case} #{index}");
            sent.push(send(&router, case, row.mailboxes, &subject).await);
        }
        sent.sort();

        let reported = depth_reaching(&router, case, &url, row.messages).await;
        assert_eq!(
            reported,
            row.messages.to_string(),
            "case {case:?}: the queue subscribed to the rule's topic must report {} available \
             message(s), got {reported:?}",
            row.messages
        );

        // The messages behind that count are the notifications the pipeline published, and
        // nothing else: the ids they name are the ids the sends were accepted under.
        let arrived = drain_until(&router, case, REGION, &url, row.messages).await;
        assert_eq!(
            arrived.len(),
            row.messages,
            "case {case:?}: the queue must hand over the {} notification(s) it counted, got {:?}",
            row.messages,
            arrived
        );
        assert_eq!(
            carried_message_ids(case, &arrived),
            sent,
            "case {case:?}: the arrived notifications must name the messages the sends were \
             accepted under, got {arrived:?}"
        );

        // And the count FALLS with the set it is derived from: the consumer deleted what it took,
        // so the queue holds nothing available again.
        let after = depth_reaching(&router, case, &url, 0).await;
        assert_eq!(
            after, "0",
            "case {case:?}: a queue whose consumer deleted every message must report no \
             available message again, got {after:?}"
        );
    }
}
