// SPDX-License-Identifier: CC0-1.0

//! Whether the traffic policy attached to an ingress endpoint ADMITS one recipient, which is
//! the decision the endpoint's SMTP socket answers every `RCPT TO` with.
//!
//! A traffic policy is "a container for policy statements" (the model's `TrafficPolicy` doc),
//! each statement carrying "the list of conditions to apply to incoming messages for filtering
//! email traffic" and "the action that informs a traffic policy resource to either allow or
//! block the email if it matches a condition in the policy statement"
//! (`smithy_query(query="shape",shape="PolicyStatement")`). So one statement is a conjunction —
//! every condition of it has to hold for the statement to address the traffic — the statements
//! are evaluated in the order they were created in, and the FIRST one that addresses the
//! traffic decides with its own `Action`. A message no statement addresses falls to the
//! policy's `DefaultAction`, which "instructs the traffic policy to either Allow or Deny
//! (block) messages that fall outside of (or not addressed by) the conditions of your policy
//! statements".
//!
//! WHAT A CONDITION CAN BE ASKED ABOUT is the model's: `IngressStringEmailAttribute` and
//! `IngressAddressListEmailAttribute` both declare exactly one value, `RECIPIENT`, so the
//! subject of a policy decision is the recipient the sender just named — which is why the
//! decision is made per `RCPT TO` rather than per message.
//!
//! A condition this emulator cannot EVALUATE holds for no traffic rather than for all of it
//! (the same reading an archive-search filter condition gets,
//! [`ArchivedMessageRecord::admitted_by`]): an Add On's verdict, which no add-on produced
//! because this emulator runs none; an IP condition, because a native handler of this emulator
//! is handed the connection and not the address it came from; and a TLS-version condition,
//! because the core owns the handshake and reports no negotiated version to the handler. Such a
//! statement therefore never decides, and the traffic falls through to the next statement and
//! then to the default action — it is never ADMITTED by a condition nothing evaluated.

use super::*;
use crate::ops::types::{
    IngressBooleanToEvaluate, IngressStringToEvaluate, PolicyCondition, PolicyStatement,
};

/// What a policy decides about one recipient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipientVerdict {
    /// The recipient is accepted, which the wire answers `250`.
    Allow,
    /// The recipient is refused, which the wire answers `550` with the fixed text AWS words
    /// this refusal in ([`super::ingress_smtp::DELIVERY_NOT_AUTHORIZED`]).
    Deny,
}

/// The `AcceptAction` value that admits traffic; see `crate::ops::types::ACCEPT_ACTION_VALUES`,
/// generated from the model's enum.
pub const ACCEPT_ACTION_ALLOW: &str = "ALLOW";

/// The one `IngressStringEmailAttribute` and `IngressAddressListEmailAttribute` value the model
/// declares: the recipient the sender named.
pub const INGRESS_ATTRIBUTE_RECIPIENT: &str = "RECIPIENT";

/// The `IngressStringOperator` values; see `crate::ops::types::INGRESS_STRING_OPERATOR_VALUES`.
pub const INGRESS_STRING_OPERATOR_EQUALS: &str = "EQUALS";
/// See [`INGRESS_STRING_OPERATOR_EQUALS`].
pub const INGRESS_STRING_OPERATOR_NOT_EQUALS: &str = "NOT_EQUALS";
/// See [`INGRESS_STRING_OPERATOR_EQUALS`].
pub const INGRESS_STRING_OPERATOR_STARTS_WITH: &str = "STARTS_WITH";
/// See [`INGRESS_STRING_OPERATOR_EQUALS`].
pub const INGRESS_STRING_OPERATOR_ENDS_WITH: &str = "ENDS_WITH";
/// See [`INGRESS_STRING_OPERATOR_EQUALS`].
pub const INGRESS_STRING_OPERATOR_CONTAINS: &str = "CONTAINS";

/// The `IngressBooleanOperator` values; see
/// `crate::ops::types::INGRESS_BOOLEAN_OPERATOR_VALUES`.
pub const INGRESS_BOOLEAN_OPERATOR_IS_TRUE: &str = "IS_TRUE";
/// See [`INGRESS_BOOLEAN_OPERATOR_IS_TRUE`].
pub const INGRESS_BOOLEAN_OPERATOR_IS_FALSE: &str = "IS_FALSE";

/// What `policy` decides about `recipient`: the first statement whose every condition holds
/// decides with its own action, and the policy's default action decides for a recipient no
/// statement addresses.
///
/// `store` is read because a boolean condition may ask whether the recipient is in an ADDRESS
/// LIST, which is another resource of this same store.
pub fn recipient_verdict(
    store: &ComAmazonawsMailmanagerMailmanagersvcState,
    policy: &TrafficPolicyRecord,
    recipient: &str,
) -> RecipientVerdict {
    let addressed = policy
        .policy_statements
        .iter()
        .find(|statement| statement_addresses(store, statement, recipient));
    let action = match addressed {
        Some(statement) => statement.action.as_str(),
        None => policy.default_action.as_str(),
    };
    match action == ACCEPT_ACTION_ALLOW {
        true => RecipientVerdict::Allow,
        false => RecipientVerdict::Deny,
    }
}

/// Whether `policy` admits a message of `bytes`.
///
/// `MaxMessageSizeBytes` is "the maximum message size in bytes of email which is allowed in by
/// this traffic policy—anything larger will be blocked", so a policy that names one blocks a
/// larger message and a policy that names none applies no ceiling of its own.
pub fn admits_message_size(policy: &TrafficPolicyRecord, bytes: usize) -> bool {
    policy.max_message_size_bytes.is_none_or(|limit| {
        usize::try_from(limit).is_ok_and(|limit| bytes <= limit)
    })
}

/// Whether every condition of `statement` holds for `recipient`, which is what makes the
/// statement the one that decides.
///
/// `PolicyStatement$Conditions` is `@length(min: 1)`, so a statement always carries at least
/// one condition and "every condition holds" is never vacuously true.
fn statement_addresses(
    store: &ComAmazonawsMailmanagerMailmanagersvcState,
    statement: &PolicyStatement,
    recipient: &str,
) -> bool {
    !statement.conditions.is_empty()
        && statement
            .conditions
            .iter()
            .all(|condition| condition_holds(store, condition, recipient))
}

/// Whether one condition holds for `recipient`.
///
/// The conditions this emulator cannot evaluate are listed in this module's own documentation,
/// and each of them holds for no traffic.
fn condition_holds(
    store: &ComAmazonawsMailmanagerMailmanagersvcState,
    condition: &PolicyCondition,
    recipient: &str,
) -> bool {
    match condition {
        PolicyCondition::StringExpression(expression) => {
            let IngressStringToEvaluate::Attribute(attribute) = &expression.evaluate else {
                return false;
            };
            if attribute != INGRESS_ATTRIBUTE_RECIPIENT {
                return false;
            }
            string_condition_holds(&expression.operator, recipient, &expression.values)
        }
        PolicyCondition::BooleanExpression(expression) => {
            let IngressBooleanToEvaluate::IsInAddressList(is_in) = &expression.evaluate else {
                return false;
            };
            if is_in.attribute != INGRESS_ATTRIBUTE_RECIPIENT {
                return false;
            }
            let listed = address_in_any_list(store, &is_in.address_lists, recipient);
            match expression.operator.as_str() {
                INGRESS_BOOLEAN_OPERATOR_IS_TRUE => listed,
                INGRESS_BOOLEAN_OPERATOR_IS_FALSE => !listed,
                _ => false,
            }
        }
        PolicyCondition::IpExpression(_)
        | PolicyCondition::Ipv6Expression(_)
        | PolicyCondition::TlsExpression(_) => false,
    }
}

/// Whether `recipient` stands in the relation `operator` names to any of `values`.
///
/// `IngressStringOperator` declares `EQUALS`, `NOT_EQUALS`, `STARTS_WITH`, `ENDS_WITH` and
/// `CONTAINS`. Several values are processed as an OR, except for `NOT_EQUALS`, where the
/// condition holds only when the subject differs from EVERY value — the reading the model
/// states for the rule-set counterpart of this operator ("For all operators, except for
/// NOT_EQUALS, if multiple values are given, the values are processed as an OR",
/// `RuleStringExpression$Values`), and one operator cannot mean two things across the two
/// surfaces that declare it.
///
/// The comparison ignores CASE: the subject is a mail address, whose domain is a DNS name and
/// therefore case-insensitive, and this is the comparison this store already applies to an
/// address-list member ([`member_address_key`]). An operator outside the modelled set holds for
/// nothing.
pub fn string_condition_holds(operator: &str, subject: &str, values: &[String]) -> bool {
    let subject = subject.to_lowercase();
    let mut folded = values.iter().map(|value| value.to_lowercase());
    match operator {
        INGRESS_STRING_OPERATOR_EQUALS => folded.any(|value| subject == value),
        INGRESS_STRING_OPERATOR_NOT_EQUALS => folded.all(|value| subject != value),
        INGRESS_STRING_OPERATOR_STARTS_WITH => folded.any(|value| subject.starts_with(&value)),
        INGRESS_STRING_OPERATOR_ENDS_WITH => folded.any(|value| subject.ends_with(&value)),
        INGRESS_STRING_OPERATOR_CONTAINS => folded.any(|value| subject.contains(&value)),
        _ => false,
    }
}

/// Whether `address` is a member of any address list `address_lists` names.
///
/// `IngressIsInAddressList$AddressLists` carries the lists "that will be used for evaluation"
/// as `AddressListArn` values, so each entry is resolved by ARN against the address lists this
/// store holds; an ARN naming a list that is not there resolves to no membership, so a
/// condition over a deleted list admits nobody. Membership is the stored key of the address
/// ([`member_address_key`]), so the list admits an address however the sender spelled its
/// domain, and a list entry that is a bare DOMAIN admits every mailbox in that domain — which
/// is why an address list holds "a list of emails and domains" (the model's `AddressList` doc).
///
/// Shared with the rule-set side ([`super::rule_set_execution`]), whose own
/// `RuleIsInAddressList` asks the same question of more attributes, so one reading answers the
/// membership for both.
pub fn address_in_any_list(
    store: &ComAmazonawsMailmanagerMailmanagersvcState,
    address_lists: &[String],
    address: &str,
) -> bool {
    let key = member_address_key(address);
    let domain_key = address
        .rsplit_once('@')
        .map(|(_local, domain)| member_address_key(domain));
    address_lists.iter().any(|arn| {
        store
            .address_lists
            .values()
            .filter(|list| &list.address_list_arn == arn)
            .any(|list| {
                list.members.contains_key(&key)
                    || domain_key
                        .as_ref()
                        .is_some_and(|domain| list.members.contains_key(domain))
            })
    })
}
