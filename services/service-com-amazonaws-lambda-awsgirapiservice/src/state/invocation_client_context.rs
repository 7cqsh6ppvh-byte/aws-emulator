// SPDX-License-Identifier: CC0-1.0

//! What an invocation's `ClientContext` carries, and WHY a value that carries no client
//! context at all is refused.
//!
//! Every operation that takes one — `Invoke`, `InvokeWithResponseStream` — documents the
//! member as "up to 3,583 bytes of base64-encoded data about the invoking client to pass to
//! the function in the context object", and the object the handler then reads
//! (`context.client_context`) has named members on it. So the value a caller sends is TWO
//! things at once: base64, and a JSON OBJECT once decoded. A value that is neither carries no
//! client context for the runtime to build that object from, so the invocation is refused
//! before the handler runs, with the modelled `InvalidRequestContentException`.
//!
//! The two failures are ONE refusal with ONE message ([`INVALID_CLIENT_CONTEXT_MESSAGE`]):
//! what the caller is told is what the member has to be, which is the same sentence whether
//! the value never decoded or decoded to something that is no object.

/// What an invocation whose `ClientContext` is no base64-encoded JSON object is refused with.
///
/// Fixed text with no variable part: it states what the member must be, so a value that is
/// not base64 and one whose base64 decodes to something that is not a JSON object are told
/// the same thing — and nothing of the value itself is echoed back.
pub const INVALID_CLIENT_CONTEXT_MESSAGE: &str =
    "Client context must be a valid Base64-encoded JSON object.";

/// The client context DOCUMENT `encoded` carries, as the text the runtime builds
/// `context.client_context` from — and `None` when it carries none, which is what
/// [`INVALID_CLIENT_CONTEXT_MESSAGE`] is answered for.
///
/// A document is carried when the value is base64, its bytes are text, and that text is a
/// JSON OBJECT: an array, a bare literal, a number or a string are JSON that no client
/// context's members can be read off.
#[must_use]
pub fn client_context_document(encoded: &str) -> Option<String> {
    let bytes =
        ::base64::Engine::decode(&::base64::engine::general_purpose::STANDARD, encoded).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let document = ::serde_json::from_str::<::serde_json::Value>(&text).ok()?;
    document.is_object().then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The base64 of `text`, as a caller encodes a client context document.
    fn encoded(text: &str) -> String {
        ::base64::Engine::encode(&::base64::engine::general_purpose::STANDARD, text)
    }

    /// RULE: the value carries a client context exactly when it is base64 whose bytes are a
    /// JSON object; every other value carries none.
    ///
    /// The rows span what the rule generalises over: the base64 itself (characters no
    /// alphabet holds, padding that does not add up, the empty value), and — for a value that
    /// does decode — which JSON type it decoded to, including each type that is not an object
    /// and bytes that are no text at all.
    #[test]
    fn a_client_context_is_base64_whose_bytes_are_a_json_object() {
        let objects: &[(&str, &str)] = &[
            ("an empty object", "{}"),
            ("the documented members", r#"{"custom":{"k":"v"},"env":{},"client":{}}"#),
            ("an object with whitespace around it", " \n{\"custom\":{}}\n "),
            ("an object carrying text outside the basic plane", r#"{"env":{"k":"✓"}}"#),
        ];
        for (case, document) in objects {
            let carried = client_context_document(&encoded(document));
            assert_eq!(
                carried.as_deref(),
                Some(*document),
                "case {case:?}: expected the decoded document back, got {carried:?}"
            );
        }

        let refused: &[(&str, String)] = &[
            ("characters no base64 alphabet holds", "not base64!!".to_string()),
            ("base64 whose padding does not add up", "QQ".to_string()),
            ("no value at all", String::new()),
            ("base64 of text that is no JSON", encoded("not json")),
            ("base64 of a JSON array", encoded("[1,2]")),
            ("base64 of a JSON string", encoded(r#""client""#)),
            ("base64 of a JSON number", encoded("12")),
            ("base64 of a JSON literal", encoded("null")),
            ("base64 of an object left open", encoded(r#"{"custom":"#)),
            (
                "base64 of bytes that are no text",
                ::base64::Engine::encode(
                    &::base64::engine::general_purpose::STANDARD,
                    [0xff_u8, 0xfe, 0x00],
                ),
            ),
        ];
        for (case, value) in refused {
            let carried = client_context_document(value);
            assert!(
                carried.is_none(),
                "case {case:?}: expected no client context, got {carried:?}"
            );
        }
    }
}
