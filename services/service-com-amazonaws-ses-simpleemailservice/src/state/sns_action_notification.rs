// SPDX-License-Identifier: CC0-1.0

//! The notification Amazon SES publishes to the Amazon SNS topic a receipt rule's `SNSAction`
//! names — what a subscriber of that topic receives.
//!
//! `SNSAction` says what the action does: "when included in a receipt rule, this action
//! publishes a notification to Amazon Simple Notification Service (Amazon SNS). This action
//! includes a complete copy of the email content in the Amazon SNS notifications. Amazon SNS
//! notifications for all other actions simply provide information about the email. They do not
//! include the email content itself." So the notification carries the `mail` and `receipt`
//! objects every Amazon SES receipt report is made of ([`super::receipt_event`]) — the
//! receipt's `action` naming this action and the encoding it carries — and, because this is the
//! action that includes it, the message's own bytes beside them.
//!
//! `SNSAction$Encoding` says how those bytes are carried: "the encoding to use for the email
//! within the Amazon SNS notification. UTF-8 is easier to use, but may not preserve all special
//! characters when a message was encoded with a different encoding format. Base64 preserves all
//! special characters. The default value is UTF-8." A stored rule always carries one of them
//! ([`crate::state::DEFAULT_SNS_ACTION_ENCODING`] for an action that named none).
//!
//! Every value is READ off the message the account received; nothing is asserted.

use ::serde_json::{json, Value};

use super::receipt_event::ReceivedMessage;

/// The `notificationType` a notification about a message this account RECEIVED carries, which
/// is how a subscriber of a topic several kinds of Amazon SES notification reach tells them
/// apart.
pub const RECEIVED_NOTIFICATION_TYPE: &str = "Received";

/// The `type` the receipt's action object carries for an `SNSAction` — the action that
/// "publishes the email content within a notification to Amazon SNS" — which is how a
/// subscriber tells which action of the rule published it.
pub const SNS_ACTION_TYPE: &str = "SNS";

/// The `SNSActionEncoding` that "preserves all special characters", which carries the message
/// as the base64 of its bytes; the other value carries its text
/// (`smithy_query(query="shape", shape="SNSActionEncoding")` enumerates exactly the two).
pub const ENCODING_BASE64: &str = "Base64";

/// The largest message this action publishes: "you can only publish emails that are 150 KB or
/// less (including the header) to Amazon SNS. Larger emails bounce" (`SNSAction`).
///
/// The bound is on the message as it stands when the action runs — header block included — and
/// a message past it is published nowhere ([`notification`] reports none for it), because the
/// notification this action makes is the one that carries the message itself.
pub const MAX_NOTIFIED_MESSAGE_BYTES: usize = 150 * 1024;

/// The `SNSAction` this notification is published for, as the receipt's action object reports
/// it.
#[derive(Debug, Clone, Copy)]
pub struct NotifyingAction<'a> {
    /// `SNSAction$TopicArn`.
    pub topic_arn: &'a str,
    /// `SNSAction$Encoding`, as the stored rule carries it.
    pub encoding: &'a str,
}

/// The notification document `action` publishes for `message`, or `None` for a message past
/// [`MAX_NOTIFIED_MESSAGE_BYTES`], which this action publishes nowhere.
#[must_use]
pub fn notification(message: &ReceivedMessage<'_>, action: &NotifyingAction<'_>) -> Option<Value> {
    if message.raw.len() > MAX_NOTIFIED_MESSAGE_BYTES {
        ::tracing::warn!(
            message_id = message.message_id,
            bytes = message.raw.len(),
            ceiling = MAX_NOTIFIED_MESSAGE_BYTES,
            "this message is larger than the one an SNSAction publishes, so no notification \
             carrying it is published"
        );
        return None;
    }
    Some(json!({
        "notificationType": RECEIVED_NOTIFICATION_TYPE,
        "mail": super::receipt_event::mail(message),
        "receipt": super::receipt_event::receipt(message, taken(action)),
        "content": content(message.raw, action.encoding),
    }))
}

/// The receipt's `action` object for an `SNSAction`: what the action IS, and the members of the
/// action the rule carries — the topic it publishes to and the encoding it carries the message
/// in.
fn taken(action: &NotifyingAction<'_>) -> Value {
    json!({
        "type": SNS_ACTION_TYPE,
        "topicArn": action.topic_arn,
        "encoding": action.encoding,
    })
}

/// The message's bytes as the notification's `content` carries them under `encoding`.
///
/// `Base64` "preserves all special characters", so the bytes are carried as their base64;
/// every other value is the member's documented default, so the bytes are carried as the text
/// they spell — a byte sequence that is not UTF-8 reads as the replacement character, which is
/// exactly what "may not preserve all special characters when a message was encoded with a
/// different encoding format" says of that encoding.
fn content(raw: &[u8], encoding: &str) -> String {
    if encoding == ENCODING_BASE64 {
        ::aws_smithy_types::base64::encode(raw)
    } else {
        String::from_utf8_lossy(raw).into_owned()
    }
}
