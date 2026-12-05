// SPDX-License-Identifier: CC0-1.0

//! The error DOCUMENT an api that migrated off the AWS Query protocol answers a refused call
//! with: the query envelope's error half, carried as JSON.
//!
//! An api whose model declares a JSON protocol with the `awsQueryCompatible` modifier beside
//! it (Amazon SQS is this tree's) still takes a request in the legacy query form — an
//! `application/x-www-form-urlencoded` body whose `Action` field names the operation — and
//! answers it the query ENVELOPE, serialized as JSON, because the migration preserves that
//! protocol's error CODES and not its XML:
//!
//! ```json
//! {"Error":{"Type":"Sender","Code":"MissingParameter","Message":"…"},"RequestId":"…"}
//! ```
//!
//! TWO components write that document for one api — the service itself, and the API Gateway
//! data plane that words a refusal of a call it withholds in that api's own voice rather than
//! placing it — so the document is written HERE, once: a second copy is a second chance for
//! the two to disagree about the member names or the fault side, which is exactly what a
//! client reading `$.Error.Code` off either would then see.
//!
//! The document is built by the maintained JSON coder ([`::serde_json`]), so every value it
//! carries — a class, a sentence naming a resource a caller configured — is encoded rather
//! than pasted into text.

/// The member the document carries the refusal under, and the three members of that refusal:
/// the fault side, the class and the sentence.
const ERROR_MEMBER: &str = "Error";
const TYPE_MEMBER: &str = "Type";
const CODE_MEMBER: &str = "Code";
const MESSAGE_MEMBER: &str = "Message";

/// The member that names the request the document answers, a sibling of the `Error`.
const REQUEST_ID_MEMBER: &str = "RequestId";

/// The two fault sides a refusal states: the CALLER's, and the service's own.
const SENDER_FAULT: &str = "Sender";
const RECEIVER_FAULT: &str = "Receiver";

/// The lowest HTTP status that is the service's own fault rather than the caller's.
const FIRST_SERVER_FAULT_STATUS: u16 = 500;

/// The fault side a document states for `status`: the CALLER's below 500, the service's at
/// 500 and above — the same reading every renderer of this envelope applies.
#[must_use]
pub fn fault_of(status: u16) -> &'static str {
    match status >= FIRST_SERVER_FAULT_STATUS {
        true => RECEIVER_FAULT,
        false => SENDER_FAULT,
    }
}

/// The document a refused call is answered with, as its bytes: the fault side `status`
/// states, the class and the sentence, beside the request the answer names.
#[must_use]
pub fn error_document(status: u16, code: &str, message: &str, request_id: &str) -> String {
    ::serde_json::json!({
        ERROR_MEMBER: {
            TYPE_MEMBER: fault_of(status),
            CODE_MEMBER: code,
            MESSAGE_MEMBER: message,
        },
        REQUEST_ID_MEMBER: request_id,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The document states the fault side the status says, the class, the sentence and the
    /// request — and the coder encodes a value that would otherwise end a member.
    #[test]
    fn the_document_states_the_fault_class_sentence_and_request() {
        for (case, status, fault) in [
            ("a refusal the caller caused", 400u16, SENDER_FAULT),
            ("one the service caused", 500, RECEIVER_FAULT),
        ] {
            let sentence = "Access to the resource \"q\" is denied.";
            let document = error_document(status, "AccessDenied", sentence, "r-1");
            let parsed: ::serde_json::Value =
                ::serde_json::from_str(&document).expect("the document is JSON");
            assert_eq!(
                (
                    parsed["Error"]["Type"].as_str(),
                    parsed["Error"]["Code"].as_str(),
                    parsed["Error"]["Message"].as_str(),
                    parsed["RequestId"].as_str(),
                ),
                (
                    Some(fault),
                    Some("AccessDenied"),
                    Some(sentence),
                    Some("r-1")
                ),
                "case {case:?}: expected the fault {fault}, the class, the sentence and the \
                 request, got {document}"
            );
        }
    }
}
