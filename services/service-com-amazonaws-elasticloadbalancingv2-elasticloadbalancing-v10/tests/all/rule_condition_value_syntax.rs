// SPDX-License-Identifier: CC0-1.0

//! The FORM a rule condition's value must be written in to be stored at all.
//!
//! The rule under test: **a condition value is admitted only when it is written in the
//! grammar of the thing its field matches on, and the name an `http-header` condition matches
//! on is never the `Host` header.** Each field states its own grammar:
//!
//! * a `host-header` value is a host name — "A-Z, a-z, 0-9, - . * ?", and "[y]ou must include
//!   at least one '.' character" — so a single label is no host name a condition can be
//!   written on;
//! * an `http-request-method` value is a method, whose allowed characters are "A-Z, hyphen (-)
//!   and underscore (_)", compared case-sensitively and with no wildcard documented for it;
//! * the name an `http-header` condition matches on is a header field name (the token grammar
//!   of RFC 7230 §3.2.6, `HttpHeaderConditionConfig$HttpHeaderName`), at most 40 characters,
//!   and may not be the `Host` header, which the `host-header` field is for.
//!
//! A value outside its field's grammar matches no request a client could send, so the
//! operations that SET a rule's conditions refuse it with this API's own `ValidationError`
//! (HTTP 400) and store nothing. Every row is driven through `CreateRule` and through the
//! `ModifyRule` that replaces a stored rule's conditions, because the clauses are the same
//! wherever a rule's conditions are set, and after every refusal the listener's rules are read
//! again to prove nothing was stored or changed.
//!
//! The rows span what the rule generalises over: for each field, the accepted spellings
//! (including a numeric final label, each wildcard, a method outside the registry and the two
//! punctuation characters) and one row per way a value can fall outside the grammar (a single
//! label, a character no set holds, a separator, lower case, a wildcard where none is
//! documented), plus the header name at the published maximum and one past it, and the
//! reserved header name in two cases.

use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::{
    http_header_name_length_message, invalid_condition_character_message,
    reserved_header_name_message, HTTP_HEADER_NAME_CHARS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::listener_rules::{
    add_rule, create_listener, create_load_balancer, create_rule, fixed_response, rules_of, Form,
};
use crate::provisioning_loop::{action, call, create_http_target_group, emulator, p, Reply};
use crate::trust_store_lifecycle::message;

/// The error code this service answers an input its own documented rules refuse with.
const VALIDATION_ERROR: &str = "ValidationError";

/// What a row expects of the call: the rule is stored, or it is refused with this message.
enum Expected {
    Stored,
    Refused(Message),
}

/// Which refusal a row expects, built where the row is judged so each one states the value the
/// request carried.
enum Message {
    /// A value outside the characters its field admits.
    Character(&'static str),
    /// A header name longer than the published maximum.
    NameTooLong,
    /// The header name the `host-header` field is for.
    ReservedName,
}

impl Message {
    fn text(&self) -> String {
        match self {
            Self::Character(value) => invalid_condition_character_message(value),
            Self::NameTooLong => http_header_name_length_message(),
            Self::ReservedName => reserved_header_name_message(),
        }
    }
}

/// One row: the case, the condition the request carries, and what must happen to it.
struct Row {
    case: &'static str,
    fields: Form,
    expected: Expected,
}

/// A `host-header` condition on `value`, given through the field's own configuration shape.
fn host_header(value: &str) -> Form {
    vec![
        p("Conditions.member.1.Field", "host-header"),
        p("Conditions.member.1.HostHeaderConfig.Values.member.1", value),
    ]
}

/// A `host-header` condition on `value`, given through the top-level spelling the model gives
/// that field, so both spellings are judged by the same clauses.
fn host_header_top_level(value: &str) -> Form {
    vec![
        p("Conditions.member.1.Field", "host-header"),
        p("Conditions.member.1.Values.member.1", value),
    ]
}

/// An `http-request-method` condition on `value`.
fn request_method(value: &str) -> Form {
    vec![
        p("Conditions.member.1.Field", "http-request-method"),
        p(
            "Conditions.member.1.HttpRequestMethodConfig.Values.member.1",
            value,
        ),
    ]
}

/// An `http-header` condition matching on the header `name`.
fn header_named(name: &str) -> Form {
    vec![
        p("Conditions.member.1.Field", "http-header"),
        p("Conditions.member.1.HttpHeaderConfig.HttpHeaderName", name),
        p("Conditions.member.1.HttpHeaderConfig.Values.member.1", "on"),
    ]
}

/// A header name of exactly `length` characters, inside the token grammar.
fn name_of(length: usize) -> String {
    format!("X-{}", "a".repeat(length.saturating_sub(2)))
}

/// Every row of the table.
fn rows() -> Vec<Row> {
    let longest = name_of(HTTP_HEADER_NAME_CHARS);
    let past_it = name_of(HTTP_HEADER_NAME_CHARS + 1);
    let mut rows = vec![
        // The host names a condition may be written on.
        Row {
            case: "a two-label host name",
            fields: host_header("example.com"),
            expected: Expected::Stored,
        },
        Row {
            case: "a numeric final label",
            fields: host_header("example.123"),
            expected: Expected::Stored,
        },
        Row {
            case: "a leading wildcard",
            fields: host_header("*.example.com"),
            expected: Expected::Stored,
        },
        Row {
            case: "a single-character wildcard and a hyphen",
            fields: host_header("my-shop?.example.com"),
            expected: Expected::Stored,
        },
        Row {
            case: "a host name through the top-level spelling",
            fields: host_header_top_level("shop.example.com"),
            expected: Expected::Stored,
        },
        // And the values that are no host name.
        Row {
            case: "a single label",
            fields: host_header("localhost"),
            expected: Expected::Refused(Message::Character("localhost")),
        },
        Row {
            case: "a single label through the top-level spelling",
            fields: host_header_top_level("localhost"),
            expected: Expected::Refused(Message::Character("localhost")),
        },
        Row {
            case: "a wildcard alone",
            fields: host_header("*"),
            expected: Expected::Refused(Message::Character("*")),
        },
        Row {
            case: "a host name with a path on it",
            fields: host_header("example.com/admin"),
            expected: Expected::Refused(Message::Character("example.com/admin")),
        },
        Row {
            case: "a character the set does not hold",
            fields: host_header("user@example.com"),
            expected: Expected::Refused(Message::Character("user@example.com")),
        },
        Row {
            case: "a space in a host name",
            fields: host_header("exa mple.com"),
            expected: Expected::Refused(Message::Character("exa mple.com")),
        },
        // The methods a condition may be written on.
        Row {
            case: "a documented method",
            fields: request_method("GET"),
            expected: Expected::Stored,
        },
        Row {
            case: "a method outside the registry",
            fields: request_method("PURGE"),
            expected: Expected::Stored,
        },
        Row {
            case: "a digit in a method",
            fields: request_method("CUSTOM-METHOD_2"),
            expected: Expected::Refused(Message::Character("CUSTOM-METHOD_2")),
        },
        Row {
            case: "a method carrying a hyphen and an underscore",
            fields: request_method("CUSTOM-METHOD_X"),
            expected: Expected::Stored,
        },
        // And the values that are no method.
        Row {
            case: "a method in lower case",
            fields: request_method("get"),
            expected: Expected::Refused(Message::Character("get")),
        },
        Row {
            case: "a method in mixed case",
            fields: request_method("Get"),
            expected: Expected::Refused(Message::Character("Get")),
        },
        Row {
            case: "a wildcard in a method",
            fields: request_method("G*"),
            expected: Expected::Refused(Message::Character("G*")),
        },
        Row {
            case: "a single-character wildcard in a method",
            fields: request_method("GE?"),
            expected: Expected::Refused(Message::Character("GE?")),
        },
        // The header names a condition may match on.
        Row {
            case: "an ordinary header name",
            fields: header_named("X-Env"),
            expected: Expected::Stored,
        },
        Row {
            case: "a header name in lower case",
            fields: header_named("x-env"),
            expected: Expected::Stored,
        },
        Row {
            case: "a header name carrying token punctuation",
            fields: header_named("X-*"),
            expected: Expected::Stored,
        },
        // And the names it may not.
        Row {
            case: "a separator in a header name",
            fields: header_named("X Env"),
            expected: Expected::Refused(Message::Character("X Env")),
        },
        Row {
            case: "a colon in a header name",
            fields: header_named("X:Env"),
            expected: Expected::Refused(Message::Character("X:Env")),
        },
        Row {
            case: "the reserved header name",
            fields: header_named("Host"),
            expected: Expected::Refused(Message::ReservedName),
        },
        Row {
            case: "the reserved header name in lower case",
            fields: header_named("host"),
            expected: Expected::Refused(Message::ReservedName),
        },
    ];
    // The published maximum of the header NAME, driven at the bound and one past it.
    rows.push(Row {
        case: "a header name at the published maximum",
        fields: header_named(&longest),
        expected: Expected::Stored,
    });
    rows.push(Row {
        case: "a header name one character past it",
        fields: header_named(&past_it),
        expected: Expected::Refused(Message::NameTooLong),
    });
    rows
}

/// Replace the conditions of the rule `rule_arn` names with `fields`.
async fn modify_rule(router: &MultiServiceRouter, rule_arn: &str, fields: &Form) -> Reply {
    let mut form = action("ModifyRule");
    form.push(p("RuleArn", rule_arn));
    form.extend(fields.iter().cloned());
    call(router, &form).await
}

/// Judge one answer against what the row expects of it.
fn judge(case: &str, operation: &str, reply: &Reply, expected: &Expected) {
    match expected {
        Expected::Stored => assert_eq!(
            reply.status, 200,
            "case {case:?} on {operation}: expected the condition to be accepted, got {} code \
             {} body {}",
            reply.status,
            reply.error_code(),
            reply.body
        ),
        Expected::Refused(refusal) => {
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, VALIDATION_ERROR),
                "case {case:?} on {operation}: expected 400 {VALIDATION_ERROR}, got {} code {} \
                 body {}",
                reply.status,
                reply.error_code(),
                reply.body
            );
            assert_eq!(
                message(reply),
                refusal.text(),
                "case {case:?} on {operation}: expected the message {:?}, got {}",
                refusal.text(),
                reply.body
            );
        }
    }
}

/// RULE: a condition value is stored only when it is written in the grammar its field states,
/// on the create that first stores a rule's conditions and on the modification that replaces
/// them.
#[tokio::test]
async fn a_condition_value_is_stored_only_in_the_form_its_field_states() {
    let (router, _engine) = emulator();
    let load_balancer = create_load_balancer(&router, "cond-syntax-lb").await;
    let group = create_http_target_group(&router, "cond-syntax-tg").await;
    let listener = create_listener(&router, &load_balancer, &group, 80).await;
    // One rule to MODIFY, so the same clauses are asserted on both operations.
    let existing = add_rule(
        &router,
        "the rule a modification replaces the conditions of",
        &listener,
        1,
        &[host_header("keep.example.com"), fixed_response("404")].concat(),
    )
    .await;

    for (index, row) in rows().iter().enumerate() {
        let priority = i32::try_from(index + 10).expect("a rule priority");
        let fields = [row.fields.clone(), fixed_response("404")].concat();
        let before = rules_of(&router, row.case, &listener).await;

        let created = create_rule(&router, &listener, &priority.to_string(), &fields).await;
        judge(row.case, "CreateRule", &created, &row.expected);
        if matches!(row.expected, Expected::Refused(_)) {
            let after = rules_of(&router, row.case, &listener).await;
            assert_eq!(
                after, before,
                "case {:?} on CreateRule: a refused create stores nothing, got {after:?}",
                row.case
            );
        }

        let modified = modify_rule(&router, &existing, &fields).await;
        judge(row.case, "ModifyRule", &modified, &row.expected);
    }
}
