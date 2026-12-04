// SPDX-License-Identifier: CC0-1.0

//! The TAG SET of a network: how it is written, read and removed, driven over HTTP against
//! one running emulator.
//!
//! The rules under test, each asserted over a SET of tag sets rather than over one:
//!
//! * a tag set this API wrote is what EVERY reader of the network reports — the tag reader
//!   (`ListTagsForResource`) and both readers of the network itself (`GetNetwork`,
//!   `ListNetworks`) — so no reader can disagree with another about what the network holds;
//! * a write of tags adds or replaces exactly the keys it names and leaves every other key
//!   as it was, and a removal removes exactly the keys it names and succeeds whether or not
//!   the network held them;
//! * a create applies the tags the request asked for to the tag set the network comes into
//!   being with;
//! * a request naming a network by an ARN this endpoint did not mint for a network of this
//!   account is refused as the resource not being found, whatever the ARN's shape.
//!
//! Every case goes through the real router — route resolution, restJson1 deserialization,
//! modelled-constraint validation, the handler and response serialization — so what it
//! asserts is the wire behaviour a client sees.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_wickr_wickradminapi::state::{
    NETWORK_GONE_MESSAGE, NETWORK_TAGS_MAX, NETWORK_TAG_RESOURCE_ARN,
};
use smithy_server_runtime::MultiServiceRouter;

/// The status the model declares for `ResourceNotFoundError` (`@httpError(404)`).
const NOT_FOUND_STATUS: u16 = 404;

/// The status the model declares for `ValidationError` (`@httpError(422)`), which a
/// field-level refusal a handler returns travels at.
const VALIDATION_STATUS: u16 = 422;

/// The error shape this API names for a network it cannot resolve, as the restJson1
/// discriminator spells it.
const NOT_FOUND_SHAPE: &str = "ResourceNotFoundError";

/// The longest a `TagKey` may be: `NetworkTags`'s key targets `TagKey`, `@length(1, 128)`
/// (`smithy_query(query="shape",shape="NetworkTags")`).
const TAG_KEY_MAX_CHARS: usize = 128;

/// The longest a `TagValue` may be: `NetworkTags`'s value targets `TagValue`,
/// `@length(0, 256)` (same source).
const TAG_VALUE_MAX_CHARS: usize = 256;

/// A fresh emulator holding only this service, over its own engine, so one test's networks
/// are invisible to another's.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature is not the subject here; what a tag set does on the wire is.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_wickr_wickradminapi::EmulatedService::new(
        engine,
    ));
    router
}

/// One request/response round trip: the status and the parsed body.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("serialize the request body"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "admin.wickr.us-east-1.amazonaws.com")
        // The SigV4 credential scope is how the router picks the service, and the region
        // the network's ARN is built in.
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260102/us-east-1/wickr/aws4_request, \
             SignedHeaders=host, Signature=00",
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("build the request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).into_owned()))
    };
    (status, body)
}

/// `value` percent-encoded for one path segment or one query value: every byte outside the
/// unreserved set is escaped, which is what a client does for an `@httpLabel` that is not
/// greedy (the ARN's own `/` must not read as a path separator) and for an `@httpQuery`
/// value (so a `+` is never read as a space).
fn escaped(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// The `/tags/{arn}` path for `arn`.
fn tags_path(arn: &str) -> String {
    format!("/tags/{}", escaped(arn))
}

/// One created network: its id and the ARN it reports for itself.
struct Created {
    network_id: String,
    network_arn: String,
}

/// Create a network named `name`, optionally with `tags`, and answer its id and ARN.
async fn create_network(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    tags: Option<Value>,
) -> Created {
    let mut request = Map::new();
    request.insert("networkName".to_string(), json!(name));
    request.insert("accessLevel".to_string(), json!("STANDARD"));
    if let Some(tags) = tags {
        request.insert("tags".to_string(), tags);
    }
    let (status, body) = call(router, "POST", "/networks", Some(Value::Object(request))).await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: CreateNetwork expected a success, got {status} with {body}"
    );
    let network_id = body["networkId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no networkId in {body}"))
        .to_string();

    let (status, read) = call(router, "GET", &format!("/networks/{network_id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetNetwork after the create expected 200, got {status} with {read}"
    );
    let network_arn = read["networkArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no networkArn in {read}"))
        .to_string();
    Created {
        network_id,
        network_arn,
    }
}

/// The tag set every reader of `created` reports, read through all three readers and
/// asserted to agree. The returned set is the one they agree on.
async fn agreed_tag_set(
    router: &MultiServiceRouter,
    case: &str,
    created: &Created,
) -> BTreeMap<String, String> {
    let (status, tags_body) = call(router, "GET", &tags_path(&created.network_arn), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTagsForResource expected 200, got {status} with {tags_body}"
    );

    let (status, read) = call(
        router,
        "GET",
        &format!("/networks/{}", created.network_id),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetNetwork expected 200, got {status} with {read}"
    );

    let (status, listing) = call(router, "GET", "/networks", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListNetworks expected 200, got {status} with {listing}"
    );
    let listed = listing["networks"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a networks list, got {listing}"))
        .iter()
        .find(|network| network["networkId"].as_str() == Some(created.network_id.as_str()))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: {} is missing from the listing {listing}",
                created.network_id
            )
        })
        .clone();

    let by_reader = [
        ("ListTagsForResource", &tags_body["tags"]),
        ("GetNetwork", &read["tags"]),
        ("ListNetworks", &listed["tags"]),
    ];
    let mut agreed: Option<BTreeMap<String, String>> = None;
    for (reader, value) in by_reader {
        let object = value
            .as_object()
            .unwrap_or_else(|| panic!("case {case:?} via {reader}: expected a tag map, got {value}"));
        let set: BTreeMap<String, String> = object
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    value
                        .as_str()
                        .unwrap_or_else(|| {
                            panic!("case {case:?} via {reader}: {key} is not a string: {value}")
                        })
                        .to_string(),
                )
            })
            .collect();
        match &agreed {
            None => agreed = Some(set),
            Some(first) => assert_eq!(
                &set, first,
                "case {case:?}: the readers of a network's tags disagree: {reader} reports \
                 {set:?}, an earlier reader reported {first:?}"
            ),
        }
    }
    agreed.expect("three readers were asked")
}

/// The set a network holds once `applied` has been written over the one entry the service
/// sets itself: the ARN entry, with anything the write named taking that key's value.
fn expected_set(network_arn: &str, applied: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut set: BTreeMap<String, String> = [(
        NETWORK_TAG_RESOURCE_ARN.to_string(),
        network_arn.to_string(),
    )]
    .into_iter()
    .collect();
    for (key, value) in applied {
        set.insert((*key).to_string(), (*value).to_string());
    }
    set
}

/// `pairs` as a `NetworkTags` request body member.
fn tags_member(pairs: &[(&str, &str)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), json!(value)))
            .collect(),
    )
}

/// One row of the tagging table: what the case is called and the pairs it writes.
struct Writing {
    case: &'static str,
    pairs: Vec<(String, String)>,
}

/// The tag sets the rules below are asserted over. They differ along what a tag set can
/// differ along: how many pairs it carries, how long a key and a value are (each at the
/// published maximum of `TagKey` and `TagValue`), whether a value is empty (`TagValue`'s
/// published minimum is 0), whether the characters are multi-byte, and whether the write
/// names the key the service set itself.
fn writing() -> Vec<Writing> {
    vec![
        Writing {
            case: "one pair",
            pairs: vec![("env".to_string(), "prod".to_string())],
        },
        Writing {
            case: "several pairs",
            pairs: vec![
                ("env".to_string(), "prod".to_string()),
                ("owner".to_string(), "platform".to_string()),
                ("cost-centre".to_string(), "4711".to_string()),
            ],
        },
        Writing {
            case: "an empty value",
            pairs: vec![("retired".to_string(), String::new())],
        },
        Writing {
            case: "a key at the published maximum",
            pairs: vec![("k".repeat(TAG_KEY_MAX_CHARS), "at-the-bound".to_string())],
        },
        Writing {
            case: "a value at the published maximum",
            pairs: vec![("long".to_string(), "v".repeat(TAG_VALUE_MAX_CHARS))],
        },
        Writing {
            case: "a multi-byte key and value",
            pairs: vec![("abteilung".to_string(), "betrieb-üü".to_string())],
        },
        Writing {
            case: "the service-set key named by the write",
            pairs: vec![(
                NETWORK_TAG_RESOURCE_ARN.to_string(),
                "named-by-the-caller".to_string(),
            )],
        },
    ]
}

/// `pairs` as the borrowed form the helpers above take.
fn borrowed(pairs: &[(String, String)]) -> Vec<(&str, &str)> {
    pairs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect()
}

/// RULE: a tag set written through `TagResource` is what every reader of the network
/// reports.
#[tokio::test]
async fn a_written_tag_set_is_what_every_reader_reports() {
    let router = emulator();
    for Writing { case, pairs } in writing() {
        let created = create_network(&router, case, "tagged-net", None).await;
        let applied = borrowed(&pairs);

        let (status, body) = call(
            &router,
            "POST",
            &tags_path(&created.network_arn),
            Some(json!({ "tags": tags_member(&applied) })),
        )
        .await;
        assert!(
            (200..300).contains(&status),
            "case {case:?}: TagResource expected a success, got {status} with {body}"
        );

        let reported = agreed_tag_set(&router, case, &created).await;
        let expected = expected_set(&created.network_arn, &applied);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the readers to report {expected:?}, got {reported:?}"
        );
    }
}

/// RULE: a write adds or replaces exactly the keys it names and leaves every other key as
/// it was.
#[tokio::test]
async fn a_write_touches_only_the_keys_it_names() {
    let router = emulator();
    let case = "a second write over a set of three";
    let created = create_network(&router, case, "merged-net", None).await;

    let first = [("env", "staging"), ("owner", "platform"), ("tier", "gold")];
    let (status, body) = call(
        &router,
        "POST",
        &tags_path(&created.network_arn),
        Some(json!({ "tags": tags_member(&first) })),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: the first TagResource expected a success, got {status} with {body}"
    );

    // The second write replaces one key's value, adds one key and names neither of the
    // other two.
    let second = [("env", "prod"), ("region-note", "single")];
    let (status, body) = call(
        &router,
        "POST",
        &tags_path(&created.network_arn),
        Some(json!({ "tags": tags_member(&second) })),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: the second TagResource expected a success, got {status} with {body}"
    );

    let reported = agreed_tag_set(&router, case, &created).await;
    let expected = expected_set(
        &created.network_arn,
        &[
            ("env", "prod"),
            ("owner", "platform"),
            ("tier", "gold"),
            ("region-note", "single"),
        ],
    );
    assert_eq!(
        reported, expected,
        "case {case:?}: expected {expected:?}, got {reported:?}"
    );
}

/// One row of the removal table: the case, the keys to remove, and the set left behind.
struct Removing {
    case: &'static str,
    removing: Vec<&'static str>,
    left: Vec<(&'static str, &'static str)>,
}

/// RULE: a removal removes exactly the keys it names and succeeds whether or not the
/// network held them.
///
/// The rows differ along how many keys are removed, whether a named key is one the network
/// holds, and whether the key named is the one the service set itself.
#[tokio::test]
async fn a_removal_removes_exactly_the_keys_it_names() {
    let rows = vec![
        Removing {
            case: "one key of three",
            removing: vec!["owner"],
            left: vec![("env", "staging"), ("tier", "gold")],
        },
        Removing {
            case: "two keys of three",
            removing: vec!["owner", "tier"],
            left: vec![("env", "staging")],
        },
        Removing {
            case: "every key the write added",
            removing: vec!["env", "owner", "tier"],
            left: vec![],
        },
        Removing {
            case: "a key the network does not hold",
            removing: vec!["never-written"],
            left: vec![("env", "staging"), ("owner", "platform"), ("tier", "gold")],
        },
        Removing {
            case: "a held key beside one the network does not hold",
            removing: vec!["env", "never-written"],
            left: vec![("owner", "platform"), ("tier", "gold")],
        },
    ];

    let router = emulator();
    for Removing {
        case,
        removing,
        left,
    } in rows
    {
        let created = create_network(&router, case, "untagged-net", None).await;
        let written = [("env", "staging"), ("owner", "platform"), ("tier", "gold")];
        let (status, body) = call(
            &router,
            "POST",
            &tags_path(&created.network_arn),
            Some(json!({ "tags": tags_member(&written) })),
        )
        .await;
        assert!(
            (200..300).contains(&status),
            "case {case:?}: TagResource expected a success, got {status} with {body}"
        );

        let query = removing
            .iter()
            .map(|key| format!("tagKeys={}", escaped(key)))
            .collect::<Vec<_>>()
            .join("&");
        let (status, body) = call(
            &router,
            "DELETE",
            &format!("{}?{query}", tags_path(&created.network_arn)),
            None,
        )
        .await;
        assert!(
            (200..300).contains(&status),
            "case {case:?}: UntagResource expected a success, got {status} with {body}"
        );

        let reported = agreed_tag_set(&router, case, &created).await;
        let expected = expected_set(&created.network_arn, &left);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }
}

/// RULE: the service-set entry is part of the tag set like any other entry, so a removal
/// that names its key removes it and the readers stop reporting it.
#[tokio::test]
async fn the_service_set_entry_is_removable_like_any_other() {
    let router = emulator();
    let case = "the service-set key removed";
    let created = create_network(&router, case, "bare-net", None).await;

    let (status, body) = call(
        &router,
        "DELETE",
        &format!(
            "{}?tagKeys={}",
            tags_path(&created.network_arn),
            escaped(NETWORK_TAG_RESOURCE_ARN)
        ),
        None,
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: UntagResource expected a success, got {status} with {body}"
    );

    let reported = agreed_tag_set(&router, case, &created).await;
    assert!(
        reported.is_empty(),
        "case {case:?}: expected an empty tag set, got {reported:?}"
    );
}

/// One row of the create table: the case, the `tags` member the create carries, and the
/// pairs that member applies to the set the network comes into being with.
type CreateRow = (&'static str, Option<Value>, Vec<(&'static str, &'static str)>);

/// RULE: a create applies the tags the request asked for to the set the network comes into
/// being with.
///
/// The rows span what a create can carry for the member: no member at all, an empty set,
/// one pair, several, and a pair naming the key the service sets itself.
#[tokio::test]
async fn a_create_applies_the_tags_it_was_given() {
    let rows: Vec<CreateRow> = vec![
        ("no tags member", None, vec![]),
        ("an empty tag set", Some(json!({})), vec![]),
        (
            "one pair",
            Some(tags_member(&[("env", "prod")])),
            vec![("env", "prod")],
        ),
        (
            "several pairs",
            Some(tags_member(&[("env", "prod"), ("owner", "platform")])),
            vec![("env", "prod"), ("owner", "platform")],
        ),
        (
            "the service-set key named by the create",
            Some(tags_member(&[(NETWORK_TAG_RESOURCE_ARN, "named")])),
            vec![(NETWORK_TAG_RESOURCE_ARN, "named")],
        ),
    ];

    let router = emulator();
    for (case, tags, applied) in rows {
        let created = create_network(&router, case, "born-tagged", tags).await;
        let reported = agreed_tag_set(&router, case, &created).await;
        let expected = expected_set(&created.network_arn, &applied);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }
}

/// RULE: a network carries at most the tags the model's own bound on a tag map allows, so a
/// write that would take it past the bound is refused and nothing is written.
///
/// The rows walk the bound: the write that fills it exactly, the write that goes one past
/// it, and a write past it that only REPLACES keys the network already holds — which does
/// not grow the set and so is not refused.
#[tokio::test]
async fn a_write_past_the_bound_is_refused_and_writes_nothing() {
    let router = emulator();
    let case = "the bound filled exactly";
    let created = create_network(&router, case, "capped-net", None).await;

    // Filling the bound exactly: `NETWORK_TAGS_MAX` keys of the caller's own, written in
    // request-sized batches, since one request may carry at most that many entries anyway.
    let filling: Vec<(String, String)> = (0..NETWORK_TAGS_MAX)
        .map(|index| (format!("key-{index}"), index.to_string()))
        .collect();
    let (status, body) = call(
        &router,
        "POST",
        &tags_path(&created.network_arn),
        Some(json!({ "tags": tags_member(&borrowed(&filling)) })),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: TagResource at the bound expected a success, got {status} with {body}"
    );
    let at_the_bound = agreed_tag_set(&router, case, &created).await;
    let expected = expected_set(&created.network_arn, &borrowed(&filling));
    assert_eq!(
        at_the_bound, expected,
        "case {case:?}: expected the full set reported, got {at_the_bound:?}"
    );

    // One past the bound: refused as a field-level validation failure naming the member,
    // with the set left exactly as it was.
    let case = "one key past the bound";
    let (status, answer) = call(
        &router,
        "POST",
        &tags_path(&created.network_arn),
        Some(json!({ "tags": tags_member(&[("one-too-many", "x")]) })),
    )
    .await;
    assert_eq!(
        status, VALIDATION_STATUS,
        "case {case:?}: expected {VALIDATION_STATUS}, got {status} with {answer}"
    );
    let refused_field = answer["reasons"][0]["field"].as_str().unwrap_or_default();
    assert_eq!(
        refused_field, "tags",
        "case {case:?}: expected the refusal to name the tags member, got {answer}"
    );
    let reported = agreed_tag_set(&router, case, &created).await;
    assert_eq!(
        reported, at_the_bound,
        "case {case:?}: a refused write must leave the set as it was, expected \
         {at_the_bound:?}, got {reported:?}"
    );

    // A write of more keys than the bound that only REPLACES keys the network holds does
    // not grow the set, so the bound is on what the store ends up holding and not on the
    // request.
    let case = "a replacing write of the whole set";
    let replacing: Vec<(String, String)> = filling
        .iter()
        .map(|(key, _)| (key.clone(), "replaced".to_string()))
        .collect();
    let (status, body) = call(
        &router,
        "POST",
        &tags_path(&created.network_arn),
        Some(json!({ "tags": tags_member(&borrowed(&replacing)) })),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: TagResource expected a success, got {status} with {body}"
    );
    let reported = agreed_tag_set(&router, case, &created).await;
    let expected = expected_set(&created.network_arn, &borrowed(&replacing));
    assert_eq!(
        reported, expected,
        "case {case:?}: expected {expected:?}, got {reported:?}"
    );
}

/// RULE: a request naming a network by an ARN this endpoint did not mint for a network of
/// this account is refused as the resource not being found.
///
/// The rows span how an ARN can fail to name a network here while still being a
/// `NetworkResourceArn`: an id no create minted, the ARN of a network that was deleted,
/// another region, another account and another partition. Every row is asserted on all
/// three operations that take the ARN, so no one of them answers a missing network
/// differently.
#[tokio::test]
async fn an_arn_naming_no_network_of_this_account_is_not_found() {
    let router = emulator();
    let live = create_network(&router, "a live network", "live-net", None).await;
    let doomed = create_network(&router, "a network to delete", "gone-net", None).await;
    let (status, body) = call(
        &router,
        "DELETE",
        &format!("/networks/{}", doomed.network_id),
        None,
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "DeleteNetwork expected a success, got {status} with {body}"
    );

    // Each row is the live network's own ARN with exactly one segment changed, so what the
    // row varies is the segment and nothing else.
    let segments: Vec<&str> = live.network_arn.split(':').collect();
    assert_eq!(
        segments.len(),
        6,
        "a network ARN has six colon-separated segments, got {:?}",
        live.network_arn
    );
    let rearranged = |partition: &str, region: &str, account: &str, resource: &str| {
        format!(
            "arn:{partition}:{}:{region}:{account}:{resource}",
            segments[2]
        )
    };
    let cases: Vec<(&str, String)> = vec![
        (
            "an id no create minted",
            rearranged(segments[1], segments[3], segments[4], "network/99999999"),
        ),
        ("a network that was deleted", doomed.network_arn.clone()),
        (
            "another region",
            rearranged(segments[1], "eu-west-2", segments[4], segments[5]),
        ),
        (
            "another account",
            rearranged(segments[1], segments[3], "111122223333", segments[5]),
        ),
        (
            "another partition",
            rearranged("aws-us-gov", segments[3], segments[4], segments[5]),
        ),
    ];

    for (case, arn) in cases {
        let requests: Vec<(&str, &str, &str, Option<Value>)> = vec![
            ("ListTagsForResource", "GET", "", None),
            (
                "TagResource",
                "POST",
                "",
                Some(json!({ "tags": tags_member(&[("env", "prod")]) })),
            ),
            ("UntagResource", "DELETE", "?tagKeys=env", None),
        ];
        for (operation, method, query, body) in requests {
            let (status, answer) =
                call(&router, method, &format!("{}{query}", tags_path(&arn)), body).await;
            assert_eq!(
                status, NOT_FOUND_STATUS,
                "case {case:?} via {operation}: expected {NOT_FOUND_STATUS}, got {status} with \
                 {answer}"
            );
            let shape = answer["__type"].as_str().unwrap_or_default();
            assert_eq!(
                shape, NOT_FOUND_SHAPE,
                "case {case:?} via {operation}: expected the {NOT_FOUND_SHAPE} shape, got \
                 {shape:?} in {answer}"
            );
            let message = answer["message"].as_str().unwrap_or_default();
            assert_eq!(
                message, NETWORK_GONE_MESSAGE,
                "case {case:?} via {operation}: expected the fixed sentence \
                 {NETWORK_GONE_MESSAGE:?}, got {message:?}"
            );
        }
    }

    // The live network is untouched by every refusal above: nothing was written to it.
    let reported = agreed_tag_set(&router, "the live network", &live).await;
    let expected = expected_set(&live.network_arn, &[]);
    assert_eq!(
        reported, expected,
        "the live network must be untouched: expected {expected:?}, got {reported:?}"
    );
}
