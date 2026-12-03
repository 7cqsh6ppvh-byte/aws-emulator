// SPDX-License-Identifier: CC0-1.0

//! How LONG an `AccessLogSettings$Format` may be.
//!
//! A module of its own beside [`super::access_log_settings`] — which states what a settings
//! block has to SAY — because this one bound is the only part of the member's rules that the
//! model does not carry: `AccessLogSettings$Format` is typed `StringWithLengthBetween1And1024`
//! (`smithy_query(query="shape", shape="AccessLogSettings")`), while the service stores a
//! format of up to [`MAX_ACCESS_LOG_FORMAT_CHARS`] characters and refuses one character more.
//! So the bound is the SERVICE's, and both API Gateway planes configure the same
//! `AccessLogSettings`, so the bound and the sentence it is refused with are the tree's one
//! statement of them ([`::service_common::api_gateway_access_logs`]); what this module adds is
//! this plane's own wording around that sentence. Every writer of a settings block reaches it
//! through [`super::access_log_settings::validate_access_log_settings`], which weighs this
//! rule beside the others.

use super::*;

/// The longest access log format API Gateway stores, in characters.
///
/// The ceiling is the service's rather than the model's — see this module's documentation —
/// and it is the tree's one statement of it
/// ([`::service_common::api_gateway_access_logs::MAX_FORMAT_CHARACTERS`]), so the two API
/// Gateway planes cannot store a format of different lengths.
pub const MAX_ACCESS_LOG_FORMAT_CHARS: usize =
    ::service_common::api_gateway_access_logs::MAX_FORMAT_CHARACTERS;

/// How a format past [`MAX_ACCESS_LOG_FORMAT_CHARS`] is refused: the clause this service
/// states the errors found in a format under, then the fixed sentence naming the ceiling
/// ([`::service_common::api_gateway_access_logs::format_too_long`]). Nothing of the request is
/// interpolated — the rejected format is not quoted back and its length is not named.
pub fn access_log_format_too_long_message() -> String {
    format!(
        "{}{}",
        access_log_settings::ACCESS_LOG_FORMAT_ERRORS_PREFIX,
        ::service_common::api_gateway_access_logs::format_too_long()
    )
}

/// `Ok(())`, or the refusal for a `format` longer than the service stores.
///
/// Measured as the shared statement of the bound measures it
/// ([`::service_common::api_gateway_access_logs::format_within_the_quota`]): in the characters
/// the format spells rather than in the bytes it is encoded in, so a format written in
/// multi-byte characters is held to the same count as one written in ASCII.
pub fn validate_access_log_format_length(format: &str) -> Result<(), String> {
    ::service_common::api_gateway_access_logs::format_within_the_quota(format)
        .map_err(|_| access_log_format_too_long_message())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a format is stored up to the ceiling and refused past it, in characters, with
    /// the ceiling's own fixed sentence.
    #[test]
    fn a_format_is_held_to_the_services_own_ceiling_in_characters() {
        // The rows span the published bound: well inside it, exactly on it, and one character
        // past it — in a single-byte and in a multi-byte padding, which the same count covers.
        let padded = |chars: usize, filler: char| -> String {
            ::std::iter::repeat_n(filler, chars).collect()
        };
        let cases: [(&str, String, bool); 6] = [
            ("a short format", padded(16, 'x'), true),
            ("the empty format", String::new(), true),
            (
                "a format of exactly the ceiling",
                padded(MAX_ACCESS_LOG_FORMAT_CHARS, 'x'),
                true,
            ),
            (
                "a format one character past the ceiling",
                padded(MAX_ACCESS_LOG_FORMAT_CHARS + 1, 'x'),
                false,
            ),
            (
                "a multi-byte format of exactly the ceiling",
                padded(MAX_ACCESS_LOG_FORMAT_CHARS, 'é'),
                true,
            ),
            (
                "a multi-byte format one character past it",
                padded(MAX_ACCESS_LOG_FORMAT_CHARS + 1, 'é'),
                false,
            ),
        ];
        for (case, format, accepted) in cases {
            let weighed = validate_access_log_format_length(&format);
            assert_eq!(
                weighed.is_ok(),
                accepted,
                "case {case:?}: expected accepted {accepted}, got {weighed:?}"
            );
            if !accepted {
                assert_eq!(
                    weighed,
                    Err(access_log_format_too_long_message()),
                    "case {case:?}: expected the ceiling's own sentence, got {weighed:?}"
                );
            }
        }
    }

    /// The refusal is reported under the clause every error found in a format is reported
    /// under, the same one the other rules of the member use.
    #[test]
    fn the_refusal_is_reported_under_the_one_clause() {
        let message = access_log_format_too_long_message();
        assert!(
            message.starts_with(access_log_settings::ACCESS_LOG_FORMAT_ERRORS_PREFIX),
            "expected {message:?} to open with the errors clause"
        );
    }
}
