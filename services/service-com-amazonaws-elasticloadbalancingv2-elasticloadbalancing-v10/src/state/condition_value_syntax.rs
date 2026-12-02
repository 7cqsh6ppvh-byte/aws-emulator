// SPDX-License-Identifier: CC0-1.0

//! The FORM each rule condition's values are written in: which characters one may hold, and
//! the shape the field it matches on gives it.
//!
//! A condition value is matched against something a request carries, and each field brackets
//! its values to the grammar of the thing it matches:
//!
//! * a `host-header` value is a HOST NAME, "case-insensitive, can be up to 128 characters in
//!   length, and can contain any of the following characters: A-Z, a-z, 0-9, - . * ?", and
//!   "[y]ou must include at least one '.' character" — so a single label is no host name this
//!   condition can be written on (documented host condition, `rule-condition-types`);
//! * an `http-request-method` value is a METHOD, whose "allowed characters are A-Z, hyphen (-)
//!   and underscore (_)", with the comparison "case sensitive" and no wildcard documented for
//!   it — so a method written in lower case, or with a wildcard in it, matches no request;
//! * the NAME an `http-header` condition matches on is a header field name, which is the token
//!   grammar RFC 7230 §3.2.6 states (`HttpHeaderConditionConfig$HttpHeaderName`), and never the
//!   `Host` header: that header is what the `host-header` field is for, so naming it here is
//!   refused rather than matched on.
//!
//! A value outside its field's grammar is one no request could ever carry, so Elastic Load
//! Balancing refuses it where a rule is SET rather than storing a condition that can never be
//! met — exactly as it refuses a `source-ip` value that is no address block
//! ([`super::source_ip_conditions`]) and a `RegexValues` expression that compiles nowhere
//! ([`super::condition_regex`]). One reading serves every operation that sets a rule's
//! conditions, reached from [`super::check_rule_conditions`].
//!
//! The values are read through the ONE reading of a condition's two spellings
//! ([`super::reported_condition`]), so a value given directly in `Values` and the same value
//! given inside the field's own configuration shape are judged by the same clauses.

use crate::ops::types::RuleCondition;

/// The `RuleCondition$Field` values whose grammar is stated here, from that member's own
/// documented list.
const HOST_HEADER_FIELD: &str = "host-header";
const HTTP_REQUEST_METHOD_FIELD: &str = "http-request-method";
const HTTP_HEADER_FIELD: &str = "http-header";

/// The separator a host name's labels are written with, and what a `host-header` value must
/// carry at least one of.
const LABEL_SEPARATOR: char = '.';

/// The header name an `http-header` condition may not match on, in the spelling the refusal
/// states it in: the `Host` header is what the `host-header` field matches, so a condition
/// naming it here names a field this service matches on elsewhere.
const RESERVED_HEADER_NAME: &str = "host";

/// The characters a `host-header` value may hold besides letters and digits: the two a host
/// name is written with, and the two wildcards every condition value may carry ("* (matches 0
/// or more characters)" and "? (matches exactly 1 character)").
const HOST_NAME_CHARACTERS: [char; 4] = ['-', LABEL_SEPARATOR, '*', '?'];

/// The characters an `http-request-method` value may hold besides the upper-case letters: the
/// two the documented set names beside them.
const METHOD_CHARACTERS: [char; 2] = ['-', '_'];

/// The characters an HTTP header field name may hold besides letters and digits: the `tchar`
/// punctuation of RFC 7230 §3.2.6's token grammar.
const HEADER_NAME_CHARACTERS: [char; 15] = [
    '!', '#', '$', '%', '&', '\'', '*', '+', '-', '.', '^', '_', '`', '|', '~',
];

/// The refusal a condition value outside its field's grammar earns, in Elastic Load
/// Balancing's own wording: the fixed sentence, and the one value of the request it is about,
/// reported exactly as it arrived so the caller can see which of its values was read.
#[must_use]
pub fn invalid_condition_character_message(value: &str) -> String {
    format!("Condition value '{value}' contains a character that is not valid")
}

/// The refusal an `http-header` condition naming the `Host` header earns, in Elastic Load
/// Balancing's own wording: fixed text naming the header this condition may not match on,
/// whatever case the request spelled it in.
#[must_use]
pub fn reserved_header_name_message() -> String {
    format!("You cannot specify '{RESERVED_HEADER_NAME}' as an HTTP header name")
}

/// Whether `value` is a host name a `host-header` condition can be written on: every character
/// inside the documented set, and at least one label separator in it.
#[must_use]
pub fn names_a_host_pattern(value: &str) -> bool {
    value.contains(LABEL_SEPARATOR)
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || HOST_NAME_CHARACTERS.contains(&character))
}

/// Whether `value` is an HTTP method an `http-request-method` condition can be written on:
/// upper-case letters and the two characters the documented set names beside them, and nothing
/// else — a lower-case letter is a character the set does not hold, and no wildcard is
/// documented for this field.
#[must_use]
pub fn names_a_request_method(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_uppercase() || METHOD_CHARACTERS.contains(&character))
}

/// Whether `value` is an HTTP header field name — the token grammar RFC 7230 §3.2.6 states,
/// which is what `HttpHeaderConditionConfig$HttpHeaderName` carries.
#[must_use]
pub fn names_a_header_field(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || HEADER_NAME_CHARACTERS.contains(&character))
}

/// Refuse the first condition of `conditions` whose value is outside the grammar its field
/// brackets its values to.
///
/// Every value of every condition is judged: the values of one condition are alternatives, so
/// one that can match nothing is a value the caller meant something by.
pub fn check_condition_value_syntax(conditions: &[RuleCondition]) -> Result<(), String> {
    for condition in conditions {
        // Read through the one reading of a condition's two spellings, so a value given
        // directly and the same value given inside the field's own configuration shape are
        // judged alike.
        let reported = super::reported_condition(condition);
        let field = reported.field.clone().unwrap_or_default();
        match field.as_str() {
            HOST_HEADER_FIELD => {
                for value in reported
                    .host_header_config
                    .and_then(|config| config.values)
                    .unwrap_or_default()
                {
                    if !names_a_host_pattern(&value) {
                        return Err(invalid_condition_character_message(&value));
                    }
                }
            }
            HTTP_REQUEST_METHOD_FIELD => {
                for value in reported
                    .http_request_method_config
                    .and_then(|config| config.values)
                    .unwrap_or_default()
                {
                    if !names_a_request_method(&value) {
                        return Err(invalid_condition_character_message(&value));
                    }
                }
            }
            HTTP_HEADER_FIELD => {
                let Some(name) = reported
                    .http_header_config
                    .and_then(|config| config.http_header_name)
                else {
                    continue;
                };
                // The reserved name is judged before the grammar: `Host` is a well-formed
                // header name, and what it earns is the refusal about the field it belongs to.
                if name.eq_ignore_ascii_case(RESERVED_HEADER_NAME) {
                    return Err(reserved_header_name_message());
                }
                if !names_a_header_field(&name) {
                    return Err(invalid_condition_character_message(&name));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! The reading of ONE value. What a rule's conditions are refused for end to end is pinned
    //! in `tests/all/rule_condition_value_syntax.rs`.

    use super::*;

    /// RULE: a `host-header` value is a host name — the documented character set, with at
    /// least one label separator.
    #[test]
    fn a_host_header_value_is_a_dotted_name_inside_the_documented_set() {
        // The rows span what the rule generalises over: the forms a host pattern takes, each
        // wildcard, a numeric final label, a single label, and one character outside the set.
        let rows: &[(&str, bool)] = &[
            ("example.com", true),
            ("shop.example.com", true),
            ("example.123", true),
            ("*.example.com", true),
            ("a?.example.com", true),
            ("my-shop.example.com", true),
            ("localhost", false),
            ("example", false),
            ("*", false),
            ("exa mple.com", false),
            ("example.com/path", false),
            ("user@example.com", false),
            ("", false),
        ];
        for (value, expected) in rows {
            let read = names_a_host_pattern(value);
            assert_eq!(
                read, *expected,
                "case {value:?}: expected it to read as a host pattern={expected}, got {read}"
            );
        }
    }

    /// RULE: an `http-request-method` value holds upper-case letters, hyphens and underscores,
    /// and nothing else.
    #[test]
    fn a_request_method_value_holds_only_the_documented_characters() {
        // The rows span what the rule generalises over: a documented method, one outside the
        // registry that is still well formed, the two punctuation characters, lower case, a
        // wildcard, a digit and the empty value.
        let rows: &[(&str, bool)] = &[
            ("GET", true),
            ("POST", true),
            ("PURGE", true),
            ("CUSTOM-METHOD", true),
            ("CUSTOM_METHOD", true),
            ("get", false),
            ("Get", false),
            ("G*", false),
            ("GET?", false),
            ("METHOD1", false),
            ("", false),
        ];
        for (value, expected) in rows {
            let read = names_a_request_method(value);
            assert_eq!(
                read, *expected,
                "case {value:?}: expected it to read as a method={expected}, got {read}"
            );
        }
    }

    /// RULE: the name an `http-header` condition matches on is an RFC 7230 token.
    #[test]
    fn a_header_name_is_a_token() {
        // The rows span what the rule generalises over: the ordinary spellings, each token
        // punctuation character this set admits, and the separators it does not.
        let rows: &[(&str, bool)] = &[
            ("X-Env", true),
            ("x-env", true),
            ("X-Custom_Header", true),
            ("X-*", true),
            ("X.Y", true),
            ("X Y", false),
            ("X:Y", false),
            ("X/Y", false),
            ("X(Y)", false),
            ("", false),
        ];
        for (value, expected) in rows {
            let read = names_a_header_field(value);
            assert_eq!(
                read, *expected,
                "case {value:?}: expected it to read as a header name={expected}, got {read}"
            );
        }
    }
}
