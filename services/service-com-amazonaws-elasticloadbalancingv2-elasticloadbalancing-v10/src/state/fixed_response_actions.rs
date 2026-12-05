// SPDX-License-Identifier: CC0-1.0

//! What a FIXED-RESPONSE action's own configuration admits: the MEDIA TYPE the custom
//! response is returned under.
//!
//! `FixedResponseActionConfig$ContentType` is "[t]he content type" with a closed list beside
//! it — "Valid Values: text/plain | text/css | text/html | application/javascript |
//! application/json"
//! (`smithy_query(query="shape",shape="FixedResponseActionConfig")`) — and the model declares
//! that list as documentation rather than as an enum or a pattern, so the boundary validator
//! passes every string and this is where the catalogue is read. A value outside it names a
//! representation the load balancer would never return, so the action is refused and nothing
//! is stored for it.
//!
//! Judged wherever an action is SET — a rule's actions and a listener's default actions, on
//! the create that first stores them and on the modification that replaces them — so one
//! reading of the catalogue serves every operation that takes a fixed response, and a
//! configuration one operation refuses cannot be reached through another.

use crate::ops::types::Action;

/// Every media type a fixed-response action may return its custom response under, from the
/// "Valid Values" list that member's own documentation carries.
///
/// Listed in the order the service's own refusal states them in, so the catalogue that
/// decides membership is also the one the refusal is worded from
/// ([`fixed_response_content_type_message`]); the order carries no other meaning, since the
/// list is read as a SET. [`super::DEFAULT_FIXED_RESPONSE_CONTENT_TYPE`], the value an action
/// naming none is reported and served under, is one of these.
pub const FIXED_RESPONSE_CONTENT_TYPES: &[&str] = &[
    "text/html",
    "application/json",
    "application/javascript",
    "text/css",
    "text/plain",
];

/// The refusal a fixed-response action naming a media type outside that catalogue earns, in
/// Elastic Load Balancing's own wording.
///
/// Fixed text around the CATALOGUE rather than around the value the request carried: the rule
/// is which media types the member takes, and that list is what the caller has to choose from
/// — the same shape as the refusals the forward action's own members earn
/// ([`super::TARGET_GROUP_WEIGHT_MESSAGE`]).
pub fn fixed_response_content_type_message() -> String {
    let catalogue: Vec<String> = FIXED_RESPONSE_CONTENT_TYPES
        .iter()
        .map(|value| format!("'{value}'"))
        .collect();
    format!("The ContentType must be one of:{}.", catalogue.join(", "))
}

/// Enforce that catalogue on every fixed-response configuration `actions` carries: a content
/// type the configuration STATES is one of the media types the member admits.
///
/// A configuration that states none has no value to judge — it is reported and served under
/// the documented default ([`super::DEFAULT_FIXED_RESPONSE_CONTENT_TYPE`]), which is read in
/// one place only, so an unstated content type is never refused here.
///
/// Read off the configuration a request CARRIES rather than off the action's `Type`, because
/// the configuration is what would be stored and later returned to a client: an action
/// carrying one under any type would answer under that media type if it answered at all.
/// Nothing ahead of this refuses a configuration carried under another type — the model
/// brackets the member to the `fixed-response` type in documentation only — so judging the
/// configuration as carried is what keeps a value outside the catalogue out of the store
/// whichever type the request spelled it under.
pub fn check_fixed_response_actions(actions: &[Action]) -> Result<(), String> {
    for action in actions {
        let Some(content_type) = action
            .fixed_response_config
            .as_ref()
            .and_then(|config| config.content_type.as_deref())
        else {
            continue;
        };
        if !FIXED_RESPONSE_CONTENT_TYPES.contains(&content_type) {
            return Err(fixed_response_content_type_message());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::FixedResponseActionConfig;

    /// A fixed-response action returning `content_type`, or one naming none when it is `None`.
    fn fixed_response(content_type: Option<&str>) -> Vec<Action> {
        vec![Action {
            r#type: "fixed-response".to_string(),
            fixed_response_config: Some(FixedResponseActionConfig {
                status_code: "200".to_string(),
                message_body: Some("x".to_string()),
                content_type: content_type.map(str::to_string),
            }),
            ..Action::default()
        }]
    }

    /// RULE: a content type a fixed-response configuration states is one of the media types
    /// the member's documented catalogue admits, and a configuration stating none has no value
    /// to judge.
    ///
    /// The rows span what the rule generalises over: EVERY documented value (including the one
    /// that is also the default), media types of other classes, a documented value in another
    /// case and with parameters appended, a value of no media-type form at all, the empty
    /// value, and a configuration naming no content type.
    #[test]
    fn a_stated_content_type_is_one_the_member_admits() {
        let mut rows: Vec<(String, Option<&str>, bool)> = FIXED_RESPONSE_CONTENT_TYPES
            .iter()
            .map(|value| (format!("the documented value {value:?}"), Some(*value), true))
            .collect();
        rows.extend(
            [
                ("an image media type", Some("image/png"), false),
                ("another image media type", Some("image/svg+xml"), false),
                ("a binary media type", Some("application/octet-stream"), false),
                ("an XML media type", Some("application/xml"), false),
                ("a documented value in another case", Some("TEXT/HTML"), false),
                (
                    "a documented value with a charset parameter",
                    Some("text/html; charset=utf-8"),
                    false,
                ),
                ("a value of no media type form at all", Some("html"), false),
                ("the empty value", Some(""), false),
                ("no content type stated at all", None, true),
            ]
            .map(|(case, value, accepted)| (case.to_string(), value, accepted)),
        );

        for (case, content_type, accepted) in &rows {
            let answer = check_fixed_response_actions(&fixed_response(*content_type));
            assert_eq!(
                answer.is_ok(),
                *accepted,
                "case {case:?}: expected accepted={accepted}, got {answer:?}"
            );
            if !accepted {
                assert_eq!(
                    answer.as_ref().err().cloned(),
                    Some(fixed_response_content_type_message()),
                    "case {case:?}: expected the refusal a content type outside the catalogue \
                     earns, got {answer:?}"
                );
            }
        }

        // An action carrying no fixed-response configuration at all has nothing to judge.
        let forward = vec![Action {
            r#type: super::super::FORWARD_ACTION_TYPE.to_string(),
            ..Action::default()
        }];
        assert!(
            check_fixed_response_actions(&forward).is_ok(),
            "case \"a forward action\": expected accepted, got a refusal"
        );
    }

    /// The refusal states the catalogue the way Elastic Load Balancing states it: the fixed
    /// text, then every admitted media type quoted and comma-joined.
    #[test]
    fn the_refusal_states_every_admitted_media_type() {
        let message = fixed_response_content_type_message();
        assert_eq!(
            message,
            "The ContentType must be one of:'text/html', 'application/json', \
             'application/javascript', 'text/css', 'text/plain'.",
            "the refusal must state the catalogue as the service states it, got {message:?}"
        );
        for value in FIXED_RESPONSE_CONTENT_TYPES {
            assert!(
                message.contains(&format!("'{value}'")),
                "case {value:?}: the refusal must name every admitted media type, got {message:?}"
            );
        }
    }
}
