// SPDX-License-Identifier: CC0-1.0

//! WHAT a refusal says when a rule condition carries a value longer than that condition's
//! field may match on.
//!
//! RULE under test: **a condition value past the maximum its field publishes is refused with
//! HTTP 400 `ValidationError` worded around the condition's own `Field` and that maximum —
//! `Condition value for '<field>' cannot contain more than <max> characters` — whichever
//! member of the condition carried the value, and nothing is stored.** A rule carries up to
//! five conditions, so the FIELD is what tells the caller which of them was rejected; the
//! value itself is the caller's own and is not quoted back.
//!
//! The two maxima are the members' own: "The maximum length of each string is 128 characters",
//! stated by `RuleCondition$Values`, `HostHeaderConditionConfig$Values`,
//! `PathPatternConditionConfig$Values`, `HttpHeaderConditionConfig$Values`,
//! `QueryStringConditionConfig$Values` and the `RegexValues` members beside them, and "[t]he
//! maximum length is 40 characters" for `HttpHeaderConditionConfig$HttpHeaderName` — the field
//! a condition matches ON rather than a value it matches against
//! (`smithy_query(query="shape",shape="HttpHeaderConditionConfig")`).
//!
//! The rows span what the rule generalises over: each documented field that carries a matched
//! value, each spelling that can carry one (the top-level member the model gives some fields
//! and the field's own configuration shape), the wildcard values and the regular expressions
//! beside them, a query string's key and its value, and the header name with its own smaller
//! maximum. Each row is driven at the maximum it admits and at one character past it, and the
//! last row is driven again through the `ModifyRule` that REPLACES a stored rule's conditions,
//! because the clauses are the same wherever a rule's conditions are set.
//!
//! `control_plane_request_legality.rs` pins that the same bound decides whether the rule is
//! STORED; what is new here is the sentence the caller reads.

use crate::listener_rules::{create_listener, create_load_balancer, create_rule, Form};
use crate::provisioning_loop::{action, call, create_http_target_group, emulator, p, Reply};
use crate::trust_store_lifecycle::message;

/// The error code this service answers an input its own documented rules refuse with.
const VALIDATION_ERROR: &str = "ValidationError";

/// The maximum length of a string a rule condition matches a request against, from every
/// member that carries one.
const VALUE_CHARS: usize = 128;

/// The maximum length of the HTTP header NAME a condition matches on.
const HEADER_NAME_CHARS: usize = 40;

/// The sentence Elastic Load Balancing refuses an over-long condition value with: the
/// condition's own `Field` and the maximum that field publishes, with no value quoted back.
fn expected_message(field: &str, limit: usize) -> String {
    format!("Condition value for '{field}' cannot contain more than {limit} characters")
}

/// A value of `length` characters that every field below admits at any length: no wildcard, so
/// the per-rule wildcard quota never decides a row, and one label separator, which a
/// `host-header` value must carry — so a row is refused for its LENGTH and never for the form
/// of the value it holds.
fn filler(length: usize) -> String {
    format!("{}.a", "a".repeat(length.saturating_sub(2)))
}

/// One row: the case, the `Field` the refusal must name, how to write a condition of that
/// field carrying a value of a given length, and the maximum that value publishes.
struct Row {
    case: &'static str,
    field: &'static str,
    fields: fn(usize) -> Form,
    limit: usize,
}

const ROWS: &[Row] = &[
    Row {
        case: "a path-pattern value, in the top-level spelling",
        field: "path-pattern",
        fields: |length| {
            vec![
                p("Conditions.member.1.Field", "path-pattern"),
                p("Conditions.member.1.Values.member.1", &filler(length)),
            ]
        },
        limit: VALUE_CHARS,
    },
    Row {
        case: "a path-pattern value, in the field's own configuration",
        field: "path-pattern",
        fields: |length| {
            vec![
                p("Conditions.member.1.Field", "path-pattern"),
                p(
                    "Conditions.member.1.PathPatternConfig.Values.member.1",
                    &filler(length),
                ),
            ]
        },
        limit: VALUE_CHARS,
    },
    Row {
        case: "a host-header value",
        field: "host-header",
        fields: |length| {
            vec![
                p("Conditions.member.1.Field", "host-header"),
                p(
                    "Conditions.member.1.HostHeaderConfig.Values.member.1",
                    &filler(length),
                ),
            ]
        },
        limit: VALUE_CHARS,
    },
    Row {
        case: "a host-header regular expression",
        field: "host-header",
        fields: |length| {
            vec![
                p("Conditions.member.1.Field", "host-header"),
                p(
                    "Conditions.member.1.HostHeaderConfig.RegexValues.member.1",
                    &filler(length),
                ),
            ]
        },
        limit: VALUE_CHARS,
    },
    Row {
        case: "an http-header value",
        field: "http-header",
        fields: |length| {
            vec![
                p("Conditions.member.1.Field", "http-header"),
                p(
                    "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
                    "x-probe",
                ),
                p(
                    "Conditions.member.1.HttpHeaderConfig.Values.member.1",
                    &filler(length),
                ),
            ]
        },
        limit: VALUE_CHARS,
    },
    Row {
        case: "the http-header name, which publishes its own maximum",
        field: "http-header",
        fields: |length| {
            vec![
                p("Conditions.member.1.Field", "http-header"),
                p(
                    "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
                    &filler(length),
                ),
                p("Conditions.member.1.HttpHeaderConfig.Values.member.1", "on"),
            ]
        },
        limit: HEADER_NAME_CHARS,
    },
    Row {
        case: "a query-string value",
        field: "query-string",
        fields: |length| {
            vec![
                p("Conditions.member.1.Field", "query-string"),
                p(
                    "Conditions.member.1.QueryStringConfig.Values.member.1.Key",
                    "probe",
                ),
                p(
                    "Conditions.member.1.QueryStringConfig.Values.member.1.Value",
                    &filler(length),
                ),
            ]
        },
        limit: VALUE_CHARS,
    },
    Row {
        case: "a query-string key",
        field: "query-string",
        fields: |length| {
            vec![
                p("Conditions.member.1.Field", "query-string"),
                p(
                    "Conditions.member.1.QueryStringConfig.Values.member.1.Key",
                    &filler(length),
                ),
                p(
                    "Conditions.member.1.QueryStringConfig.Values.member.1.Value",
                    "probe",
                ),
            ]
        },
        limit: VALUE_CHARS,
    },
];

/// The action every rule below carries, so a row is judged on its conditions alone.
fn forward(target_group: &str) -> Form {
    vec![
        p("Actions.member.1.Type", "forward"),
        p("Actions.member.1.TargetGroupArn", target_group),
    ]
}

#[tokio::test]
async fn an_over_long_condition_value_is_refused_naming_its_field_and_maximum() {
    let (router, _engine) = emulator();
    let group = create_http_target_group(&router, "cond-msg-tg").await;
    let balancer = create_load_balancer(&router, "cond-msg-lb").await;
    let listener = create_listener(&router, &balancer, &group, 80).await;

    let mut priority = 0;
    for row in ROWS {
        // Each published maximum is driven at the length it admits and at one past it: the
        // first proves the row is refused for its LENGTH rather than for the value's form, the
        // second is the refusal this suite is about.
        for (length, accepted) in [(row.limit, true), (row.limit + 1, false)] {
            priority += 1;
            let mut fields = (row.fields)(length);
            fields.extend(forward(&group));
            let reply = create_rule(&router, &listener, &priority.to_string(), &fields).await;
            if accepted {
                assert_eq!(
                    reply.status, 200,
                    "case {} at {length} characters: expected the published maximum to be \
                     accepted, got {} code {} body {}",
                    row.case,
                    reply.status,
                    reply.error_code(),
                    reply.body
                );
                continue;
            }
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, VALIDATION_ERROR),
                "case {} at {length} characters: expected 400 {VALIDATION_ERROR}, got {} code \
                 {}",
                row.case,
                reply.status,
                reply.error_code()
            );
            let read = message(&reply);
            assert_eq!(
                read,
                expected_message(row.field, row.limit),
                "case {} at {length} characters: expected the refusal to name the condition's \
                 field and its maximum, got {read:?}",
                row.case
            );
            // The value the request carried is the caller's own and is not quoted back.
            assert!(
                !read.contains(&filler(length)),
                "case {} at {length} characters: the refusal must not echo the value, got \
                 {read:?}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn the_same_sentence_refuses_a_modification_that_replaces_the_conditions() {
    let (router, _engine) = emulator();
    let group = create_http_target_group(&router, "cond-msg-mod-tg").await;
    let balancer = create_load_balancer(&router, "cond-msg-mod-lb").await;
    let listener = create_listener(&router, &balancer, &group, 80).await;

    // A stored rule, whose conditions the modification below replaces.
    let mut fields = vec![
        p("Conditions.member.1.Field", "path-pattern"),
        p("Conditions.member.1.Values.member.1", "/api"),
    ];
    fields.extend(forward(&group));
    let created = create_rule(&router, &listener, "1", &fields).await;
    assert_eq!(
        created.status, 200,
        "setup: the rule to modify must be created, got {} {}",
        created.status, created.body
    );
    let rule = created
        .text("RuleArn")
        .unwrap_or_else(|| panic!("setup: no RuleArn in {}", created.body));

    // Every field is judged by the same clauses wherever a rule's conditions are SET, so the
    // modification states the same sentence for the same value.
    for row in ROWS {
        let mut fields = action("ModifyRule");
        fields.push(p("RuleArn", &rule));
        fields.extend((row.fields)(row.limit + 1));
        let reply = call(&router, &fields).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, VALIDATION_ERROR),
            "case {}: expected 400 {VALIDATION_ERROR} from the modification, got {} code {}",
            row.case,
            reply.status,
            reply.error_code()
        );
        let read = message(&reply);
        assert_eq!(
            read,
            expected_message(row.field, row.limit),
            "case {}: expected the modification's refusal to name the condition's field and \
             its maximum, got {read:?}",
            row.case
        );
    }

    // And the refused modifications changed nothing: the rule still matches what it was
    // created with.
    let mut described = action("DescribeRules");
    described.push(p("RuleArns.member.1", &rule));
    let read: Reply = call(&router, &described).await;
    assert!(
        read.body.contains("/api"),
        "the refused modifications must leave the rule's condition as created, got {}",
        read.body
    );
}
