// SPDX-License-Identifier: CC0-1.0

//! How this service states a MAP member its own modelled `@length` refuses, end to end over
//! the wire.
//!
//! RULE: a clause about a collection member's own `@length` quotes the collection the request
//! carried, rendered as the kind of collection it is — a list in brackets, a MAP in braces as
//! `{<key>=<value>, …}` over every entry submitted, joined by `", "`, in key order — however
//! many entries that collection holds, the one holding none included. So the value half of
//! such a clause follows the MEMBER, not the entry count: a map one entry past its maximum is
//! echoed as fully as the empty map is.
//!
//! The recorded case this was derived from carries 201 two-letter keys under
//! `AddTagsToStream` and is one row of the table below. The rows differ along what the rule
//! generalises over: how many entries the map holds (none, one past the maximum, well past
//! it), how long its keys and values are (at the modelled bounds), what its values are (text,
//! and the empty string the model admits), which order the pairs were handed over in, and
//! which operation carried the map.
//!
//! Every case drives the real awsJson1_1 request path (`POST /` with `X-Amz-Target:
//! Kinesis_20131202.<Operation>` through `MultiServiceRouter::dispatch`), so the statuses,
//! codes and messages asserted here are the ones a client sees.

use serde_json::{json, Value};

use crate::channel_lifecycle::{role_arn, stream_configuration};
use crate::stream_tags::{error_code, error_message, stream_arn, tag_map, Emulator, REGION};

/// The error code a constraint refusal of this service answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The `@length` minimum of `TagMap`, the shape every `Tags` member of this service targets
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#TagMap")` -> len 1..200).
const TAG_MAP_MIN: usize = 1;

/// The `@length` maximum of that same map (same call).
const TAG_MAP_MAX: usize = 200;

/// The `@length` maximum of its key (same call -> `key` target `TagKey`, len 1..128).
const TAG_KEY_MAX: usize = 128;

/// The `@length` maximum of its value (same call -> `value` target `TagValue`, len 0..256).
const TAG_VALUE_MAX: usize = 256;

/// One case: its name, the entries the request's `Tags` member carries, and the requirement
/// the clause it earns names.
type Row = (&'static str, Vec<(String, String)>, String);

/// AWS's envelope around the one clause these refusals carry.
fn envelope(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The clause a map-length violation of a `Tags` member earns: the map as submitted, the
/// member's path, and the requirement in the framework's own words.
fn clause(rendered: &str, requirement: &str) -> String {
    format!("Value '{rendered}' at 'tags' failed to satisfy constraint: {requirement}")
}

/// `entries` as this service's clauses render a map: `{<key>=<value>, …}` in KEY order,
/// whatever order the request carried them in.
fn rendered_map(entries: &[(String, String)]) -> String {
    let mut sorted: Vec<&(String, String)> = entries.iter().collect();
    sorted.sort_by(|left, right| left.0.cmp(&right.0));
    let rendered: Vec<String> = sorted
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    format!("{{{}}}", rendered.join(", "))
}

/// `count` entries, each key `<prefix><index>` padded out to `key_length` characters and each
/// carrying `value` — so a row states how many entries it holds and how long its keys and
/// values are.
fn entries(count: usize, prefix: &str, key_length: usize, value: &str) -> Vec<(String, String)> {
    (0..count)
        .map(|index| {
            let seed = format!("{prefix}{index}");
            let key = if seed.len() >= key_length {
                seed
            } else {
                format!("{}{}", "k".repeat(key_length - seed.len()), seed)
            };
            (key, value.to_string())
        })
        .collect()
}

/// One operation carrying a `TagMap`, and a request for it that is valid APART from that map,
/// so a refusal of it holds exactly the clause the case is about.
fn requests(tags: &Value, resource: &str, source_stream: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "AddTagsToStream",
            json!({ "StreamName": "tag-map-bound", "Tags": tags }),
        ),
        (
            "CreateStream",
            json!({ "StreamName": "tag-map-bound", "ShardCount": 1, "Tags": tags }),
        ),
        (
            "TagResource",
            json!({ "ResourceARN": resource, "Tags": tags }),
        ),
        (
            "CreateChannel",
            json!({
                "ChannelName": "tag-map-bound",
                "ServiceExecutionRoleARN": role_arn("channel-delivery"),
                "StreamConfigurationList": [stream_configuration(source_stream, "JSON", None)],
                "Tags": tags,
            }),
        ),
    ]
}

/// A map outside its modelled `@length` is refused with the WHOLE map quoted, over every
/// operation of this service that carries one — and the entry count only decides which bound
/// the clause names, never whether it carries a value at all.
#[tokio::test]
async fn a_map_outside_its_length_is_quoted_whole() {
    let emulator = Emulator::new();
    let resource = stream_arn(REGION, "tag-map-bound");
    let source_stream = stream_arn(REGION, "tag-map-source");
    let one_past = TAG_MAP_MAX + 1;

    // (case, the entries the request carries, the requirement its clause names)
    let rows: Vec<Row> = vec![
        (
            // The lower bound: a map with NO entry is the one the walk's own summary
            // determines completely, and it is quoted as the map it is.
            "no entries at all",
            Vec::new(),
            format!("Member must have length greater than or equal to {TAG_MAP_MIN}"),
        ),
        (
            "one entry past the maximum",
            entries(one_past, "t", 2, "v"),
            format!("Member must have length less than or equal to {TAG_MAP_MAX}"),
        ),
        (
            // Well past the bound, so the rendering is not a property of being one over it.
            "fifty entries past the maximum",
            entries(TAG_MAP_MAX + 50, "t", 4, "v"),
            format!("Member must have length less than or equal to {TAG_MAP_MAX}"),
        ),
        (
            // The empty value the model admits (`TagValue` is len 0..256) renders as the
            // entry whose value half is empty, not as an entry dropped from the map.
            "one entry past the maximum carrying empty values",
            entries(one_past, "t", 3, ""),
            format!("Member must have length less than or equal to {TAG_MAP_MAX}"),
        ),
        (
            // Keys and values at their own declared maxima, so the quoted map is the longest
            // one this member admits.
            "one entry past the maximum at the key and value maxima",
            entries(one_past, "t", TAG_KEY_MAX, &"v".repeat(TAG_VALUE_MAX)),
            format!("Member must have length less than or equal to {TAG_MAP_MAX}"),
        ),
        (
            // The same entries handed over in DESCENDING key order: a clause states a map in
            // KEY order, which is the order the expectation below renders whichever order the
            // pairs reached the body in.
            "one entry past the maximum built from descending keys",
            entries(one_past, "t", 5, "v").into_iter().rev().collect(),
            format!("Member must have length less than or equal to {TAG_MAP_MAX}"),
        ),
        (
            // Keys carrying the punctuation the member documents as valid, so the rendering
            // does not depend on the keys being alphanumeric.
            "one entry past the maximum with punctuated keys",
            entries(one_past, "a_b.c/d=e+f-g%h@", 20, "v"),
            format!("Member must have length less than or equal to {TAG_MAP_MAX}"),
        ),
    ];

    for (case, submitted, requirement) in rows {
        let expected = envelope(&clause(&rendered_map(&submitted), &requirement));
        let tags = tag_map(&submitted);
        for (operation, body) in requests(&tags, &resource, &source_stream) {
            let case = format!("{case} on {operation}");
            let (status, response) = emulator.call(operation, &body).await;
            assert_eq!(
                status, 400,
                "case {case}: expected the constraint refusal, got {status} with body {response}"
            );
            assert_eq!(
                error_code(&response),
                VALIDATION_EXCEPTION,
                "case {case}: expected {VALIDATION_EXCEPTION}, got {response}"
            );
            let message = error_message(&response);
            assert_eq!(
                message, expected,
                "case {case}: expected the map quoted whole as {expected:?}, got {message:?}"
            );
        }
    }
}

/// A map INSIDE its modelled `@length` breaks no length constraint of its own, so no clause
/// about it reaches the caller whatever the operation then answers: the bound's upper edge
/// contrasted with the row one past it above.
#[tokio::test]
async fn a_map_at_its_length_maximum_earns_no_clause_about_it() {
    let emulator = Emulator::new();
    let resource = stream_arn(REGION, "tag-map-at-bound");
    let source_stream = stream_arn(REGION, "tag-map-source");
    let tags = tag_map(&entries(TAG_MAP_MAX, "t", 2, "v"));

    for (operation, body) in requests(&tags, &resource, &source_stream) {
        let case = format!("a map at the maximum on {operation}");
        let (status, response) = emulator.call(operation, &body).await;
        let message = if status == 200 {
            String::new()
        } else {
            error_message(&response)
        };
        assert!(
            !message.contains("at 'tags' failed to satisfy constraint"),
            "case {case}: expected no clause about the tag map, got {status} with {message:?}"
        );
    }
}
