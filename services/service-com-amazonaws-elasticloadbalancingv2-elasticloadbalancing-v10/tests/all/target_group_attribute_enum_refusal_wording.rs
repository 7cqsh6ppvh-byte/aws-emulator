// SPDX-License-Identifier: CC0-1.0

//! WHAT a refusal says when a target group attribute is written at a value outside the set
//! that attribute admits.
//!
//! RULE under test: **a value outside a target group attribute's own set is refused with HTTP
//! 400 `ValidationError` in the sentence Elastic Load Balancing words for THAT attribute, and
//! nothing of the request is applied.** For the sticky-session kind and the routing algorithm
//! that sentence names the attribute in prose and lists the values it admits in brackets —
//! `'Stickiness type' must be one of [app_cookie, lb_cookie, source_ip]` — and echoes back no
//! value; every other attribute keeps the sentence the attribute domains share, which quotes
//! the key, its values and the value sent.
//!
//! `ModifyTargetGroupAttributes` takes a free-form `Key`/`Value` collection
//! (`smithy_query(query="operation",operation="ModifyTargetGroupAttributes")` models
//! `InvalidConfigurationRequestException` and `TargetGroupNotFoundException` only), so a
//! value-level refusal is this API's own `ValidationError` and its wording is recorded
//! behaviour.
//!
//! The rows span what the rule generalises over: the two attributes worded that way and one
//! that is not, an enumerated attribute and a boolean one, several ways a value can fall
//! outside a set (a value nothing admits, one differing only in case, the empty value, and a
//! value that belongs to ANOTHER family's bracket — which is a configuration refusal of its
//! own rather than a bad value), and the values each attribute does admit, which are accepted
//! and read back.

use crate::provisioning_loop::{
    action, attribute_sequence, call, create_http_target_group, emulator, p,
};
use crate::trust_store_lifecycle::message;

/// The error code this service answers an input its own documented rules refuse with.
const VALIDATION_ERROR: &str = "ValidationError";

/// The modelled refusal for a collection no target group of this shape can hold
/// (`awsQueryError` code `InvalidConfigurationRequest`).
const INVALID_CONFIGURATION: &str = "InvalidConfigurationRequest";

/// The sticky-session kind attribute.
const STICKINESS_TYPE: &str = "stickiness.type";

/// The routing algorithm attribute.
const ALGORITHM: &str = "load_balancing.algorithm.type";

/// What a row expects of the write.
enum Expected {
    /// The value is stored, and a read reports it.
    Applied,
    /// The write is refused with this code and this exact sentence.
    Refused(&'static str, &'static str),
}

/// One row: the attribute the write names, the value it carries, and what must happen.
struct Row {
    case: &'static str,
    key: &'static str,
    value: &'static str,
    expected: Expected,
}

/// The sentence the sticky-session kind is refused in, as Elastic Load Balancing words it.
const STICKINESS_SENTENCE: &str = "'Stickiness type' must be one of [app_cookie, lb_cookie, source_ip]";

/// The sentence the routing algorithm is refused in, as Elastic Load Balancing words it.
const ALGORITHM_SENTENCE: &str =
    "'Load balancer algorithm' must be one of [round_robin, weighted_random, least_outstanding_requests]";

const ROWS: &[Row] = &[
    Row {
        case: "a sticky-session kind nothing admits",
        key: STICKINESS_TYPE,
        value: "not-a-stickiness-type",
        expected: Expected::Refused(VALIDATION_ERROR, STICKINESS_SENTENCE),
    },
    Row {
        case: "a sticky-session kind differing from an admitted one only in case",
        key: STICKINESS_TYPE,
        value: "LB_COOKIE",
        expected: Expected::Refused(VALIDATION_ERROR, STICKINESS_SENTENCE),
    },
    Row {
        case: "a sticky-session kind written as the empty value",
        key: STICKINESS_TYPE,
        value: "",
        expected: Expected::Refused(VALIDATION_ERROR, STICKINESS_SENTENCE),
    },
    // A value the attribute's documentation brackets to ANOTHER family of load balancer is a
    // good value on its own, so it is not this sentence: it is the modelled refusal for a
    // configuration no target group of this protocol can hold.
    Row {
        case: "a sticky-session kind this protocol's target group cannot carry",
        key: STICKINESS_TYPE,
        value: "source_ip",
        expected: Expected::Refused(
            INVALID_CONFIGURATION,
            "Stickiness type 'source_ip' is not supported for target groups with the HTTP \
             protocol",
        ),
    },
    Row {
        case: "a sticky-session kind this protocol's target group carries",
        key: STICKINESS_TYPE,
        value: "app_cookie",
        expected: Expected::Applied,
    },
    Row {
        case: "a routing algorithm nothing admits",
        key: ALGORITHM,
        value: "not-an-algorithm",
        expected: Expected::Refused(VALIDATION_ERROR, ALGORITHM_SENTENCE),
    },
    Row {
        case: "a routing algorithm differing from an admitted one only in case",
        key: ALGORITHM,
        value: "Round_Robin",
        expected: Expected::Refused(VALIDATION_ERROR, ALGORITHM_SENTENCE),
    },
    Row {
        case: "a routing algorithm the attribute admits",
        key: ALGORITHM,
        value: "least_outstanding_requests",
        expected: Expected::Applied,
    },
    // The attributes beside them keep the sentence the domains share, which quotes the key,
    // the values and the value sent: an enumerated attribute of three values…
    Row {
        case: "an enumerated attribute worded in the shared sentence",
        key: "load_balancing.cross_zone.enabled",
        value: "maybe",
        expected: Expected::Refused(
            VALIDATION_ERROR,
            "The value of 'load_balancing.cross_zone.enabled' must be 'true' or 'false' or \
             'use_load_balancer_configuration', but was 'maybe'",
        ),
    },
    // …and a boolean one, which is the two-value case of it.
    Row {
        case: "a boolean attribute worded in the shared sentence",
        key: "stickiness.enabled",
        value: "yes",
        expected: Expected::Refused(
            VALIDATION_ERROR,
            "The value of 'stickiness.enabled' must be 'true' or 'false', but was 'yes'",
        ),
    },
];

#[tokio::test]
async fn an_attribute_value_outside_its_set_is_refused_in_that_attributes_own_words() {
    let (router, _engine) = emulator();
    let group = create_http_target_group(&router, "attr-wording-tg").await;

    for row in ROWS {
        // What the group carries for the attribute before the write, so a refused write can be
        // shown to have applied nothing.
        let carried = reported(&router, &group, row.key).await;
        let mut form = action("ModifyTargetGroupAttributes");
        form.push(p("TargetGroupArn", &group));
        form.push(p("Attributes.member.1.Key", row.key));
        form.push(p("Attributes.member.1.Value", row.value));
        let reply = call(&router, &form).await;
        match row.expected {
            Expected::Applied => {
                assert_eq!(
                    reply.status, 200,
                    "case {:?}: expected the value to be applied, got {} code {} body {}",
                    row.case,
                    reply.status,
                    reply.error_code(),
                    reply.body
                );
                let read = reported(&router, &group, row.key).await;
                assert_eq!(
                    read.as_deref(),
                    Some(row.value),
                    "case {:?}: expected a read to report the value written, got {read:?}",
                    row.case
                );
            }
            Expected::Refused(code, sentence) => {
                assert_eq!(
                    (reply.status, reply.error_code().as_str()),
                    (400, code),
                    "case {:?}: expected 400 {code}, got {} code {} body {}",
                    row.case,
                    reply.status,
                    reply.error_code(),
                    reply.body
                );
                let read = message(&reply);
                assert_eq!(
                    read, sentence,
                    "case {:?}: expected the refusal to state {sentence:?}, got {read:?}",
                    row.case
                );
                let now = reported(&router, &group, row.key).await;
                assert_eq!(
                    now, carried,
                    "case {:?}: a refused write must apply nothing, expected the attribute at \
                     {carried:?}, got {now:?}",
                    row.case
                );
            }
        }
    }
}

#[tokio::test]
async fn the_attributes_own_sentence_quotes_no_value_the_request_sent() {
    let (router, _engine) = emulator();
    let group = create_http_target_group(&router, "attr-wording-echo-tg").await;

    // Two requests differing only in the value sent must read the same sentence back: the
    // refusal is about the SET the attribute admits, not about the value, so nothing of the
    // caller's own appears in it.
    let mut sentences = Vec::new();
    for value in ["sim2real-one", "sim2real-another"] {
        let mut form = action("ModifyTargetGroupAttributes");
        form.push(p("TargetGroupArn", &group));
        form.push(p("Attributes.member.1.Key", STICKINESS_TYPE));
        form.push(p("Attributes.member.1.Value", value));
        let reply = call(&router, &form).await;
        let read = message(&reply);
        assert!(
            !read.contains(value),
            "case the value {value:?}: the refusal must not echo it, got {read:?}"
        );
        sentences.push(read);
    }
    assert_eq!(
        sentences[0], sentences[1],
        "two values outside the set must read the same sentence, got {sentences:?}"
    );
}

/// The value a target group reports for one attribute, read where a client reads it.
async fn reported(
    router: &smithy_server_runtime::MultiServiceRouter,
    group: &str,
    key: &str,
) -> Option<String> {
    let mut form = action("DescribeTargetGroupAttributes");
    form.push(p("TargetGroupArn", group));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup: DescribeTargetGroupAttributes must answer 200, got {} {}",
        reply.status, reply.body
    );
    attribute_sequence(&reply.body)
        .into_iter()
        .find(|(reported, _)| reported == key)
        .map(|(_, value)| value)
}
