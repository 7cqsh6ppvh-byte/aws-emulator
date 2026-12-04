// SPDX-License-Identifier: CC0-1.0

//! What the rule set attached to an ingress endpoint does with a message that endpoint
//! accepted.
//!
//! A rule set is "a list of rules that are evaluated in order. Each rule is evaluated
//! sequentially for each email" (the model's `RuleSet` doc), and a rule is evaluated PER
//! ENVELOPE RECIPIENT: "for each envelope recipient of an email, if all conditions match and
//! none of the 'unless conditions' match, then all of the actions are executed sequentially. If
//! no conditions are provided, the rule always applies" (`smithy_query(query="shape",
//! shape="Rule")`). `DropAction` "terminates the evaluation of rules in the rule set", so a
//! rule that drops ends the walk for the recipient it was evaluated for.
//!
//! The ACTION this emulator performs is `ArchiveAction`, "the action to archive the email by
//! delivering the email to an Amazon SES archive": it writes the message into the archive its
//! `TargetArchive` names, which is the one thing that puts mail in an archive — and therefore
//! the only thing that gives `StartArchiveSearch`, `GetArchiveSearchResults` and
//! `GetArchiveMessageContent` anything to report. ONE copy per archive per message, however
//! many recipients the rule was evaluated for: the message is one message, and an archive holds
//! it once.
//!
//! An action this emulator does NOT perform — one that relays, sends, bounces, writes to S3,
//! publishes to SNS, delivers to a mailbox or to Q Business, invokes Lambda, adds a header or
//! replaces the recipients — performs nothing and is reported as such on a log line. Nothing
//! here claims it ran: the message is still accepted, exactly as a rule set whose action failed
//! with the `CONTINUE` failure policy leaves it accepted, and an action naming a resource that
//! is not there is handled by its own `ActionFailurePolicy` ("a policy that states what to do in
//! the case of failure. The action will fail if there are configuration errors. For example, the
//! specified archive has been deleted").
//!
//! A rule condition this emulator cannot EVALUATE holds for no message, the same way a traffic
//! policy's does ([`super::traffic_policy_decision`]): an Add On's verdict, an SPF/DKIM or DMARC
//! verdict, since nothing evaluated one; a client-certificate attribute, because the core owns
//! the handshake and presents the handler no client certificate; and an IP condition, because a
//! native handler is handed the connection and not the address it came from.

use std::collections::BTreeSet;

use super::received_message::{DeliveredMessage, ReadMessage};
use super::*;
use crate::ops::types::{
    ArchiveAction, Rule, RuleAction, RuleBooleanToEvaluate, RuleCondition, RuleNumberToEvaluate,
    RuleStringToEvaluate,
};

/// What one delivery wrote, for the wire that accepted it to log.
#[derive(Debug, Clone, Default)]
pub struct DeliveryOutcome {
    /// The `ArchivedMessageId` of every copy the rule set archived, one per archive.
    pub archived_message_ids: Vec<String>,
    /// The kinds of action the rule set asked for that this emulator performs nothing for, in
    /// the order they were met.
    pub actions_not_performed: Vec<&'static str>,
    /// Whether a rule's `DropAction` terminated the evaluation for at least one recipient.
    pub dropped: bool,
}

/// Run the rule set attached to the endpoint `delivery` arrived at, over every recipient the
/// traffic policy admitted.
///
/// The one writer of [`ComAmazonawsMailmanagerMailmanagersvcState::archived_messages`]: mail
/// enters an archive by ARRIVING, and the rule set's `ArchiveAction` is what puts it there.
pub fn deliver_message(
    store: &mut ComAmazonawsMailmanagerMailmanagersvcState,
    delivery: &DeliveredMessage,
    now_millis: i64,
) -> DeliveryOutcome {
    let mut outcome = DeliveryOutcome::default();
    let Some(endpoint) = store.ingress_points.get(&delivery.ingress_point_id) else {
        return outcome;
    };
    let Some(rule_set) = store.rule_sets.get(&endpoint.rule_set_id) else {
        return outcome;
    };
    // Cloned out of the store, so evaluating the rules borrows nothing while an archived copy
    // is written back into it, and a rule set changed underneath this delivery cannot make one
    // message be evaluated against two different rule sets.
    let rules = rule_set.rules.clone();
    let source_arn = rule_set.rule_set_arn.clone();
    let read = ReadMessage::read(&delivery.raw);
    // Which archives this message has already been written into: an `ArchiveAction` reached
    // again, for another recipient or from another rule, delivers the same message to the same
    // archive and must not store a second copy of it.
    let mut archived_into: BTreeSet<String> = BTreeSet::new();

    for recipient in &delivery.recipients {
        for rule in &rules {
            if !rule_applies(store, rule, delivery, &read, recipient) {
                continue;
            }
            let mut dropped = false;
            for action in &rule.actions {
                match action {
                    RuleAction::Drop(_) => {
                        dropped = true;
                    }
                    RuleAction::Archive(archive) => {
                        let archived = archive_message(
                            store,
                            archive,
                            delivery,
                            &read,
                            &source_arn,
                            now_millis,
                            &mut archived_into,
                        );
                        match archived {
                            ArchiveActionOutcome::Archived(Some(archived_message_id)) => {
                                outcome.archived_message_ids.push(archived_message_id);
                            }
                            ArchiveActionOutcome::Archived(None) => {}
                            ArchiveActionOutcome::Failed => {
                                ::tracing::warn!(
                                    target_archive = %archive.target_archive,
                                    "an Archive action of this rule set names no archive this \
                                     store serves: the message was not archived"
                                );
                                // "A policy that states what to do in the case of failure":
                                // `DROP` ends the evaluation for this recipient, and `CONTINUE`
                                // — the absence of a policy included — leaves it running.
                                if archive.action_failure_policy.as_deref()
                                    == Some(ACTION_FAILURE_POLICY_DROP)
                                {
                                    dropped = true;
                                }
                            }
                        }
                    }
                    other => {
                        let kind = action_kind(other);
                        ::tracing::info!(
                            action = kind,
                            "this emulator performs no action of this kind: the message is \
                             accepted and the action does nothing"
                        );
                        outcome.actions_not_performed.push(kind);
                    }
                }
                if dropped {
                    break;
                }
            }
            // A drop terminates the evaluation of the rule set for the recipient it was
            // reached for; the next recipient is evaluated from the first rule again.
            if dropped {
                outcome.dropped = true;
                break;
            }
        }
    }
    outcome
}

/// What an `ArchiveAction` did.
enum ArchiveActionOutcome {
    /// The message is in the archive: the id of the copy this action wrote, or `None` where
    /// this message was already archived there.
    Archived(Option<String>),
    /// The action named no archive this store serves, so nothing was archived.
    Failed,
}

/// The `ActionFailurePolicy` that stops a rule set when an action fails; see
/// `crate::ops::types::ACTION_FAILURE_POLICY_VALUES`.
pub const ACTION_FAILURE_POLICY_DROP: &str = "DROP";

/// Write `delivery` into the archive `action` names, unless it is already there.
///
/// `ArchiveAction$TargetArchive` is a `NameOrArn`, so the value is resolved as an `ArchiveId`,
/// as an archive ARN and as an `ArchiveName`, in that order — every handle this service hands
/// out for an archive. An archive that is not [`ARCHIVE_STATE_ACTIVE`] takes no mail: it is
/// "marked for deletion … No further modifications can be made in this state".
fn archive_message(
    store: &mut ComAmazonawsMailmanagerMailmanagersvcState,
    action: &ArchiveAction,
    delivery: &DeliveredMessage,
    read: &ReadMessage,
    source_arn: &str,
    now_millis: i64,
    archived_into: &mut BTreeSet<String>,
) -> ArchiveActionOutcome {
    let Some(archive_id) = resolve_target_archive(store, &action.target_archive) else {
        return ArchiveActionOutcome::Failed;
    };
    if !archived_into.insert(archive_id.clone()) {
        return ArchiveActionOutcome::Archived(None);
    }
    let archived_message_id = store.mint_archived_message_id(now_millis);
    let record = ArchivedMessageRecord {
        archived_message_id: archived_message_id.clone(),
        archive_id: archive_id.clone(),
        received_at_millis: now_millis,
        metadata: read.row(delivery, source_arn),
        content: Some(read.content()),
    };
    store
        .archived_messages
        .insert(archived_message_id.clone(), record);
    evict_past_the_archive_bound(store, &archive_id);
    ArchiveActionOutcome::Archived(Some(archived_message_id))
}

/// The `ArchiveId` of the archive `target` names and that is ready to take mail, or `None` for
/// a value naming no such archive.
fn resolve_target_archive(
    store: &ComAmazonawsMailmanagerMailmanagersvcState,
    target: &str,
) -> Option<String> {
    let by_id = store.archives.get(target);
    let resolved = by_id.or_else(|| {
        store
            .archives
            .values()
            .find(|archive| archive.archive_arn == target || archive.archive_name == target)
    })?;
    (resolved.archive_state == ARCHIVE_STATE_ACTIVE).then(|| resolved.archive_id.clone())
}

/// Drop the oldest messages of `archive_id` while it holds more than
/// [`MAX_ARCHIVED_MESSAGES_PER_ARCHIVE`].
///
/// The live window this store keeps per archive: the message that has just arrived is the one
/// kept, and the oldest is the one dropped, so an archive a sender keeps delivering to holds
/// the most recent mail rather than growing without limit.
fn evict_past_the_archive_bound(
    store: &mut ComAmazonawsMailmanagerMailmanagersvcState,
    archive_id: &str,
) {
    let mut held: Vec<(i64, String)> = store
        .archived_messages
        .values()
        .filter(|message| message.archive_id == archive_id)
        .map(|message| {
            (
                message.received_at_millis,
                message.archived_message_id.clone(),
            )
        })
        .collect();
    if held.len() <= MAX_ARCHIVED_MESSAGES_PER_ARCHIVE {
        return;
    }
    // Oldest first, and two messages received in the same millisecond are ordered by their id,
    // so the window drops one stable sequence of messages.
    held.sort();
    let over = held.len() - MAX_ARCHIVED_MESSAGES_PER_ARCHIVE;
    for (_received_at, archived_message_id) in held.into_iter().take(over) {
        store.archived_messages.remove(&archived_message_id);
    }
}

/// Whether `rule` applies to `recipient`: every condition holds and no "unless condition"
/// does.
///
/// "An empty list of conditions means that all emails match, but are still subject to any
/// 'unless conditions'" (`Rule$Conditions`), and "none of the conditions can match the email
/// for the actions to be executed" (`Rule$Unless`).
fn rule_applies(
    store: &ComAmazonawsMailmanagerMailmanagersvcState,
    rule: &Rule,
    delivery: &DeliveredMessage,
    read: &ReadMessage,
    recipient: &str,
) -> bool {
    let matched = rule
        .conditions
        .as_deref()
        .unwrap_or_default()
        .iter()
        .all(|condition| condition_holds(store, condition, delivery, read, recipient));
    let excluded = rule
        .unless
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(|condition| condition_holds(store, condition, delivery, read, recipient));
    matched && !excluded
}

/// Whether one rule condition holds for `recipient`.
///
/// The conditions this emulator cannot evaluate are listed in this module's own documentation,
/// and each of them holds for no message.
fn condition_holds(
    store: &ComAmazonawsMailmanagerMailmanagersvcState,
    condition: &RuleCondition,
    delivery: &DeliveredMessage,
    read: &ReadMessage,
    recipient: &str,
) -> bool {
    match condition {
        RuleCondition::StringExpression(expression) => {
            let subject = match &expression.evaluate {
                RuleStringToEvaluate::Attribute(attribute) => {
                    string_attribute(attribute, delivery, read, recipient)
                }
                RuleStringToEvaluate::MimeHeaderAttribute(header) => {
                    read.header(header).map(str::to_string)
                }
                RuleStringToEvaluate::Analysis(_)
                | RuleStringToEvaluate::ClientCertificateAttribute(_) => None,
            };
            // An attribute the message does not carry is evaluated as the empty value only for
            // `NOT_EQUALS`, where "the message does not have this" is the condition holding;
            // every other operator compares against something that is not there and holds for
            // nothing.
            match subject {
                Some(subject) => super::traffic_policy_decision::string_condition_holds(
                    &expression.operator,
                    &subject,
                    &expression.values,
                ),
                None => expression.operator == RULE_STRING_OPERATOR_NOT_EQUALS,
            }
        }
        RuleCondition::BooleanExpression(expression) => {
            let held = match &expression.evaluate {
                RuleBooleanToEvaluate::Attribute(attribute) => {
                    boolean_attribute(attribute, delivery, read)
                }
                RuleBooleanToEvaluate::IsInAddressList(is_in) => {
                    let addresses =
                        attribute_addresses(&is_in.attribute, delivery, read, recipient);
                    Some(addresses.iter().any(|address| {
                        super::traffic_policy_decision::address_in_any_list(
                            store,
                            &is_in.address_lists,
                            address,
                        )
                    }))
                }
                RuleBooleanToEvaluate::Analysis(_) => None,
            };
            match (held, expression.operator.as_str()) {
                (Some(held), RULE_BOOLEAN_OPERATOR_IS_TRUE) => held,
                (Some(held), RULE_BOOLEAN_OPERATOR_IS_FALSE) => !held,
                _ => false,
            }
        }
        RuleCondition::NumberExpression(expression) => {
            let RuleNumberToEvaluate::Attribute(attribute) = &expression.evaluate;
            if attribute != RULE_NUMBER_ATTRIBUTE_MESSAGE_SIZE {
                return false;
            }
            // "MESSAGE_SIZE": the size of the message this delivery carried, in bytes.
            let size = delivery.raw.len() as f64;
            match expression.operator.as_str() {
                RULE_NUMBER_OPERATOR_EQUALS => size == expression.value,
                RULE_NUMBER_OPERATOR_NOT_EQUALS => size != expression.value,
                RULE_NUMBER_OPERATOR_LESS_THAN => size < expression.value,
                RULE_NUMBER_OPERATOR_GREATER_THAN => size > expression.value,
                RULE_NUMBER_OPERATOR_LESS_THAN_OR_EQUAL => size <= expression.value,
                RULE_NUMBER_OPERATOR_GREATER_THAN_OR_EQUAL => size >= expression.value,
                _ => false,
            }
        }
        RuleCondition::IpExpression(_)
        | RuleCondition::VerdictExpression(_)
        | RuleCondition::DmarcExpression(_) => false,
    }
}

/// The value of one `RuleStringEmailAttribute` for this delivery, or `None` for an attribute
/// the delivery does not carry.
///
/// `MAIL_FROM` and `RECIPIENT` are read off the SMTP envelope the sender stated — the recipient
/// being the one this evaluation is for, because a rule is evaluated per envelope recipient —
/// and `HELO` is the name it greeted with. The rest are HEADER fields of the document, each the
/// field RFC 5322 gives that name: `SENDER` is the `Sender` field ("the mailbox of the agent
/// responsible for the actual transmission", RFC 5322 section 3.6.2) and `FROM` the `From`
/// field, which is why the model declares both.
fn string_attribute(
    attribute: &str,
    delivery: &DeliveredMessage,
    read: &ReadMessage,
    recipient: &str,
) -> Option<String> {
    match attribute {
        RULE_STRING_ATTRIBUTE_MAIL_FROM => Some(delivery.mail_from.clone()),
        RULE_STRING_ATTRIBUTE_HELO => delivery.helo.clone(),
        RULE_STRING_ATTRIBUTE_RECIPIENT => Some(recipient.to_string()),
        RULE_STRING_ATTRIBUTE_SENDER => read.header("Sender").map(str::to_string),
        RULE_STRING_ATTRIBUTE_FROM => read.header("From").map(str::to_string),
        RULE_STRING_ATTRIBUTE_SUBJECT => read.header("Subject").map(str::to_string),
        RULE_STRING_ATTRIBUTE_TO => read.header("To").map(str::to_string),
        RULE_STRING_ATTRIBUTE_CC => read.header("Cc").map(str::to_string),
        _ => None,
    }
}

/// The MAIL ADDRESSES one `RuleAddressListEmailAttribute` carries, for a condition that asks
/// whether any of them is in an address list.
///
/// The envelope attributes carry exactly one address each; a header field may carry several
/// ("the email addresses in the To header"), and each of them is read with the workspace's one
/// reader of an address list field (`mailparse::addrparse`), so a condition over `TO` or `CC`
/// is answered about the addresses the field names rather than about its text.
fn attribute_addresses(
    attribute: &str,
    delivery: &DeliveredMessage,
    read: &ReadMessage,
    recipient: &str,
) -> Vec<String> {
    match attribute {
        RULE_STRING_ATTRIBUTE_RECIPIENT => vec![recipient.to_string()],
        RULE_STRING_ATTRIBUTE_MAIL_FROM => vec![delivery.mail_from.clone()],
        RULE_STRING_ATTRIBUTE_SENDER
        | RULE_STRING_ATTRIBUTE_FROM
        | RULE_STRING_ATTRIBUTE_TO
        | RULE_STRING_ATTRIBUTE_CC => {
            let field = match attribute {
                RULE_STRING_ATTRIBUTE_SENDER => "Sender",
                RULE_STRING_ATTRIBUTE_FROM => "From",
                RULE_STRING_ATTRIBUTE_TO => "To",
                _ => "Cc",
            };
            read.header(field)
                .map(header_addresses)
                .unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// The addresses a header field lists, read with `mailparse::addrparse`; a field this reader
/// cannot read names no address.
fn header_addresses(value: &str) -> Vec<String> {
    let Ok(parsed) = ::mailparse::addrparse(value) else {
        return Vec::new();
    };
    let mut addresses = Vec::new();
    for entry in parsed.iter() {
        match entry {
            ::mailparse::MailAddr::Single(single) => addresses.push(single.addr.clone()),
            ::mailparse::MailAddr::Group(group) => {
                addresses.extend(group.addrs.iter().map(|single| single.addr.clone()));
            }
        }
    }
    addresses
}

/// The value of one `RuleBooleanEmailAttribute` for this delivery, or `None` for one this
/// emulator cannot answer.
///
/// `TLS` is whether the session carrying the message was encrypted. `TLS_WRAPPED` is whether it
/// was encrypted from its FIRST byte, which is never true of this plane: SMTP is greeting-first
/// and the address serves SUBMISSION, whose encryption is negotiated in band with `STARTTLS`
/// (`super::ingress_smtp`). `READ_RECEIPT_REQUESTED` is whether the document asks for a
/// disposition notification, which is the `Disposition-Notification-To` field (RFC 8098 section
/// 2.1) or the earlier `Return-Receipt-To` a sender may use instead.
fn boolean_attribute(
    attribute: &str,
    delivery: &DeliveredMessage,
    read: &ReadMessage,
) -> Option<bool> {
    match attribute {
        RULE_BOOLEAN_ATTRIBUTE_TLS => Some(delivery.over_tls),
        RULE_BOOLEAN_ATTRIBUTE_TLS_WRAPPED => Some(delivery.tls_wrapped),
        RULE_BOOLEAN_ATTRIBUTE_READ_RECEIPT_REQUESTED => Some(
            read.header("Disposition-Notification-To").is_some()
                || read.header("Return-Receipt-To").is_some(),
        ),
        _ => None,
    }
}

/// The name of the action kind `action` is, for the log line that says this emulator performed
/// nothing for it. The modelled member name of each `RuleAction` variant.
fn action_kind(action: &RuleAction) -> &'static str {
    match action {
        RuleAction::Drop(_) => "Drop",
        RuleAction::Relay(_) => "Relay",
        RuleAction::Archive(_) => "Archive",
        RuleAction::WriteToS3(_) => "WriteToS3",
        RuleAction::Send(_) => "Send",
        RuleAction::AddHeader(_) => "AddHeader",
        RuleAction::ReplaceRecipient(_) => "ReplaceRecipient",
        RuleAction::DeliverToMailbox(_) => "DeliverToMailbox",
        RuleAction::DeliverToQBusiness(_) => "DeliverToQBusiness",
        RuleAction::PublishToSns(_) => "PublishToSns",
        RuleAction::Bounce(_) => "Bounce",
        RuleAction::InvokeLambda(_) => "InvokeLambda",
    }
}

/// The `RuleStringEmailAttribute` values; see
/// `crate::ops::types::RULE_STRING_EMAIL_ATTRIBUTE_VALUES`, generated from the model's enum.
/// The `RuleAddressListEmailAttribute` values are the same names minus `HELO` and `SUBJECT`,
/// so [`attribute_addresses`] reads them from these too.
const RULE_STRING_ATTRIBUTE_MAIL_FROM: &str = "MAIL_FROM";
/// See [`RULE_STRING_ATTRIBUTE_MAIL_FROM`].
const RULE_STRING_ATTRIBUTE_HELO: &str = "HELO";
/// See [`RULE_STRING_ATTRIBUTE_MAIL_FROM`].
const RULE_STRING_ATTRIBUTE_RECIPIENT: &str = "RECIPIENT";
/// See [`RULE_STRING_ATTRIBUTE_MAIL_FROM`].
const RULE_STRING_ATTRIBUTE_SENDER: &str = "SENDER";
/// See [`RULE_STRING_ATTRIBUTE_MAIL_FROM`].
const RULE_STRING_ATTRIBUTE_FROM: &str = "FROM";
/// See [`RULE_STRING_ATTRIBUTE_MAIL_FROM`].
const RULE_STRING_ATTRIBUTE_SUBJECT: &str = "SUBJECT";
/// See [`RULE_STRING_ATTRIBUTE_MAIL_FROM`].
const RULE_STRING_ATTRIBUTE_TO: &str = "TO";
/// See [`RULE_STRING_ATTRIBUTE_MAIL_FROM`].
const RULE_STRING_ATTRIBUTE_CC: &str = "CC";

/// The `RuleStringOperator` value under which an attribute the message does not carry is a
/// condition that HOLDS; see [`condition_holds`].
const RULE_STRING_OPERATOR_NOT_EQUALS: &str = "NOT_EQUALS";

/// The `RuleBooleanEmailAttribute` values; see
/// `crate::ops::types::RULE_BOOLEAN_EMAIL_ATTRIBUTE_VALUES`.
const RULE_BOOLEAN_ATTRIBUTE_TLS: &str = "TLS";
/// See [`RULE_BOOLEAN_ATTRIBUTE_TLS`].
const RULE_BOOLEAN_ATTRIBUTE_TLS_WRAPPED: &str = "TLS_WRAPPED";
/// See [`RULE_BOOLEAN_ATTRIBUTE_TLS`].
const RULE_BOOLEAN_ATTRIBUTE_READ_RECEIPT_REQUESTED: &str = "READ_RECEIPT_REQUESTED";

/// The `RuleBooleanOperator` values; see `crate::ops::types::RULE_BOOLEAN_OPERATOR_VALUES`.
const RULE_BOOLEAN_OPERATOR_IS_TRUE: &str = "IS_TRUE";
/// See [`RULE_BOOLEAN_OPERATOR_IS_TRUE`].
const RULE_BOOLEAN_OPERATOR_IS_FALSE: &str = "IS_FALSE";

/// The one `RuleNumberEmailAttribute` value the model declares.
const RULE_NUMBER_ATTRIBUTE_MESSAGE_SIZE: &str = "MESSAGE_SIZE";

/// The `RuleNumberOperator` values; see `crate::ops::types::RULE_NUMBER_OPERATOR_VALUES`.
const RULE_NUMBER_OPERATOR_EQUALS: &str = "EQUALS";
/// See [`RULE_NUMBER_OPERATOR_EQUALS`].
const RULE_NUMBER_OPERATOR_NOT_EQUALS: &str = "NOT_EQUALS";
/// See [`RULE_NUMBER_OPERATOR_EQUALS`].
const RULE_NUMBER_OPERATOR_LESS_THAN: &str = "LESS_THAN";
/// See [`RULE_NUMBER_OPERATOR_EQUALS`].
const RULE_NUMBER_OPERATOR_GREATER_THAN: &str = "GREATER_THAN";
/// See [`RULE_NUMBER_OPERATOR_EQUALS`].
const RULE_NUMBER_OPERATOR_LESS_THAN_OR_EQUAL: &str = "LESS_THAN_OR_EQUAL";
/// See [`RULE_NUMBER_OPERATOR_EQUALS`].
const RULE_NUMBER_OPERATOR_GREATER_THAN_OR_EQUAL: &str = "GREATER_THAN_OR_EQUAL";
