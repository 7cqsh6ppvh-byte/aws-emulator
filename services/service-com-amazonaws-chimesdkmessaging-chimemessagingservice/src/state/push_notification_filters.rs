// SPDX-License-Identifier: CC0-1.0

//! What a `FilterRule` this service cannot parse is refused with.
//!
//! A `FilterRule` selects which of a channel's messages its member is notified about by
//! matching the message's own attributes — the model states that pairing on
//! `SendChannelMessage`'s `MessageAttributes`, "used for message filtering along with a
//! FilterRule defined in the PushNotificationPreferences" — and the member itself states the
//! rule's form: "The simple JSON object used to send a subset of a push notification to the
//! requested member". So the service PARSES a rule it is given, and a rule that is not JSON
//! is refused on the input with the modelled `BadRequestException` (HTTP 400, `Code`
//! `BadRequest`), BEFORE anything is written — so no later read of the membership reports
//! preferences the service could never filter with.
//!
//! The refusal states that the rule is invalid and then WHY, in the parser's reading of the
//! first position at which the rule stopped being JSON, closed with a full stop. The form is
//! the one Amazon Chime SDK Messaging itself answers for a rule that is not JSON (observed in
//! the AWS wire recordings this behaviour was implemented against): the clause, the reading,
//! and nothing else — this service names no line, column or source, so the rule, which is
//! `@sensitive` on the wire, is not echoed back.
//!
//! Only the SENTENCE is this service's. The reading inside it — what the parse stopped on,
//! what could have stood there, and the construct it was still inside — is
//! [`::service_common::json_parse_fault`], the family's one reading of where a JSON document
//! a caller submitted stopped parsing, so this service and every other one that reports it
//! cannot disagree about the same document.

use ::serde_json::Value;

use crate::ops::types::ChannelMembershipPreferences;

/// The clause every refusal of an unreadable `FilterRule` opens with, before the parser's
/// reading of it.
pub const INVALID_FILTER_RULE: &str = "Filter rule is invalid: ";

/// How many bytes of `FilterRule` one membership may hold here.
///
/// The bound is this EMULATOR's own rather than a modelled one: `FilterRule` is modelled
/// `@length(min: 1)` with no maximum
/// (`smithy_query(query="shape",shape="FilterRule")`), so nothing refuses a rule of any size
/// before a handler runs, and a membership that kept one would hold it for as long as the
/// membership lives. 16 KiB is far above any rule that selects on a message's attributes —
/// a message of this service is itself 4 KB at most (`SendChannelMessage`'s `Type`
/// documentation) — so the bound refuses only a rule that was never going to filter
/// anything, and it keeps one caller from growing this store without limit.
pub const MAX_FILTER_RULE_BYTES: usize = 16 * 1024;

/// The `Message` the push-notification preferences in a request are refused with, and
/// `None` when this service can read every one of them.
///
/// `AllowNotifications` outside its catalog is refused by the boundary validator before any
/// handler runs, so the `FilterRule` — modelled as free text with no maximum length — is the
/// one member left to read: it is refused past what this emulator holds
/// ([`MAX_FILTER_RULE_BYTES`]), and read by PARSING it.
///
/// Stated here rather than in the handler, so the operation that WRITES a membership's
/// preferences and any later reader of them agree on which rules a membership can hold.
#[must_use]
pub fn push_notification_preferences_refusal(
    preferences: &ChannelMembershipPreferences,
) -> Option<String> {
    let filter_rule = preferences
        .push_notifications
        .as_ref()?
        .filter_rule
        .as_deref()?;
    if filter_rule.len() > MAX_FILTER_RULE_BYTES {
        return Some(format!(
            "this emulator holds at most {MAX_FILTER_RULE_BYTES} bytes of FilterRule per \
             channel membership"
        ));
    }
    let error = ::serde_json::from_str::<Value>(filter_rule).err()?;
    // The clause, the parser's reading of the rule, and the full stop that ends the
    // service's sentence — the reading itself carries none.
    Some(format!(
        "{INVALID_FILTER_RULE}{}.",
        reading(filter_rule, &error)
    ))
}

/// The parser's reading of the first position at which `filter_rule` stopped being JSON.
///
/// A bare word where a value belongs is reported as the TOKEN it is, because `null`, `true`
/// and `false` are the only bare words a JSON document carries; every other fault — a
/// character where a value belongs, a document that ran out inside one of its constructs —
/// is reported as [`::service_common::json_parse_fault::unexpected_input`] reads it. Both
/// readings come from the shared module, so the position they are read at, the classes a
/// value may belong to and the construct a parse was inside are stated in one place for the
/// whole family.
fn reading(filter_rule: &str, error: &::serde_json::Error) -> String {
    match ::service_common::json_parse_fault::unrecognized_token(filter_rule, error) {
        Some((token, _line, _column)) => format!(
            "Unrecognized token '{token}': was expecting ({})",
            ::service_common::json_parse_fault::VALUE_CLASSES
        ),
        None => ::service_common::json_parse_fault::unexpected_input(filter_rule, error),
    }
}
