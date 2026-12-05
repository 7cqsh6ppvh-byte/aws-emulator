// SPDX-License-Identifier: CC0-1.0

//! An Amazon SNS topic tagged by a CLIENT'S OWN SDK, discovered through this API.
//!
//! THE RULE: `GetResources` reports the tagged resources of the Region the request is scoped
//! to, and a `TagFilters` entry "restrict[s] the output to only those resources that have tags
//! with the specified keys and, if included, the specified values"
//! (`GetResourcesInput$TagFilters`). An Amazon SNS topic holds its own tag set, so a tag that
//! service holds for a topic — written by the topic's own create or by its tag plane — is a row
//! of that index under the ARN that service minted, is selected by a filter naming that key and
//! one of the values the topic carries, is NOT selected by a filter naming a value the topic
//! does not carry, and leaves the selection once the key is taken off. A filter nothing in the
//! account satisfies answers the modelled success with an EMPTY `ResourceTagMappingList`
//! ("`GetResources` does not return untagged resources", and nothing is invented for a value no
//! resource holds).
//!
//! What this suite adds over its sibling ([`crate::sns_tagged_resource_index`], which spells the
//! wire out by hand) is the WRITER: every tag below is written by an AWS SDK client over the
//! in-process callback into this emulator, so the request is serialized and signed by the SDK
//! exactly as a client's is. A tag the index reads out of a hand-written form body but not out
//! of an SDK's would be invisible to every real client.
//!
//! The table spans what the rule generalises over: how many tags the create declares, the
//! punctuation a tag key and value admit, an empty value (`Tag$Value` is "[t]he optional value
//! portion of the tag"), a FIFO topic, and — in the second test — a tag written AFTER the create
//! through that service's own tag plane. Every read is PAGINATED the way a client's paginator
//! reads it: the `PaginationToken` of one answer is the next request's until it comes back
//! empty.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

// The router carrying this API beside Amazon SNS over ONE engine, which is this crate's one
// copy of that arrangement.
use crate::sns_tagged_resource_index::emulator;

/// The Region every call below is addressed in, and so the Region the topics live in.
const REGION: &str = "us-east-1";

/// The SigV4 signing name this API is routed on.
const TAGGING: &str = "tagging";

/// How many pages one paginated read may take before the walk is called broken, so a token that
/// never empties fails the case instead of hanging the suite.
const MAX_PAGES: usize = 50;

/// An Amazon SNS client over the in-process callback into this emulator: the SDK's own
/// serializer and signer, reaching the same router the tagging calls below reach.
fn sns(router: &MultiServiceRouter) -> ::aws_sdk_sns::Client {
    let callback = EmbeddedEmulator::from_router(router.clone());
    let config = ::aws_sdk_sns::Config::builder()
        .behavior_version(::aws_sdk_sns::config::BehaviorVersion::latest())
        .region(::aws_sdk_sns::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://sns.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_sns::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_sns::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_sns::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_sns::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_sns::Client::from_conf(config)
}

/// One modelled tag, as the SDK's own builder renders it.
fn tag(key: &str, value: &str) -> ::aws_sdk_sns::types::Tag {
    ::aws_sdk_sns::types::Tag::builder()
        .key(key)
        .value(value)
        .build()
        .expect("a tag carrying a key and a value")
}

/// The `Authorization` header that routes a tagging call to this API in [`REGION`].
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{TAGGING}/\
         aws4_request, SignedHeaders=host, Signature=0"
    )
}

/// One `GetResources` request over this API's JSON wire, answered as its status and body.
async fn get_resources(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            "ResourceGroupsTaggingAPI_20170126.GetResources",
        )
        .header("authorization", authorization())
        .body(bytes::Bytes::from(request.to_string()))
        .expect("build the request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let body: Value = serde_json::from_slice(response.body()).unwrap_or_else(|error| {
        panic!(
            "GetResources answered a body that is not JSON ({error}): {}",
            String::from_utf8_lossy(response.body())
        )
    });
    (status, body)
}

/// The `(ARN -> tags)` index one PAGINATED `GetResources` read reports: the `PaginationToken` of
/// one answer is carried into the next request until it comes back empty, which is how a
/// client's paginator walks this operation. Every page is asserted to be the modelled success,
/// so a filter that selects nothing is read as the empty list it is and not as a refusal.
async fn index(
    router: &MultiServiceRouter,
    case: &str,
    request: &Value,
) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut found: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut token = String::new();
    for page in 0..MAX_PAGES {
        let mut sent = request.clone();
        if !token.is_empty() {
            sent["PaginationToken"] = json!(token);
        }
        let (status, body) = get_resources(router, &sent).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetResources {sent} must answer 200, got {status} with {body}"
        );
        let mappings = body["ResourceTagMappingList"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: a GetResources answer with no ResourceTagMappingList: {body}"
                )
            })
            .clone();
        for mapping in mappings {
            let arn = mapping["ResourceARN"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a mapping with no ResourceARN: {mapping}")
                })
                .to_string();
            let tags = mapping["Tags"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: a mapping with no Tags: {mapping}"))
                .iter()
                .map(|held| {
                    (
                        held["Key"].as_str().unwrap_or_default().to_string(),
                        held["Value"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect();
            found.insert(arn, tags);
        }
        token = body["PaginationToken"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if token.is_empty() {
            return found;
        }
        assert!(
            page + 1 < MAX_PAGES,
            "case {case:?}: GetResources {request} never stopped paginating; it answered a token \
             on all {MAX_PAGES} pages"
        );
    }
    found
}

/// One row: the case, the topic's name, the tags its create declares, and a value of the row's
/// first key that the topic does NOT carry.
struct Row {
    case: &'static str,
    name: &'static str,
    tags: &'static [(&'static str, &'static str)],
    never_applied: &'static str,
}

/// The rows span how many tags a create carries, the characters a tag admits (the `+ - = . _ : /
/// @` and space of the tag-restrictions reference), an empty value, and a FIFO topic — whose name
/// carries the suffix that service requires of it.
const ROWS: &[Row] = &[
    Row {
        case: "one tag",
        name: "sdk-tagged-one",
        tags: &[("sim2real", "east")],
        never_applied: "west",
    },
    Row {
        case: "several tags",
        name: "sdk-tagged-several",
        tags: &[("owner", "payments"), ("stage", "prod"), ("tier", "gold")],
        never_applied: "billing",
    },
    Row {
        case: "the punctuation a tag admits",
        name: "sdk-tagged-punctuated",
        tags: &[("owner:team/sub_unit.name", "a b+c=d.e_f:g/h@i-j")],
        never_applied: "a b+c=d.e_f:g/h@i-k",
    },
    Row {
        case: "an empty value",
        name: "sdk-tagged-empty-value",
        tags: &[("unset", "")],
        never_applied: "set",
    },
    Row {
        case: "a FIFO topic",
        name: "sdk-tagged-fifo.fifo",
        tags: &[("sim2real", "fifo")],
        never_applied: "standard",
    },
];

/// THE DISCOVERY RULE, written through an SDK: each row's topic is created with its tags, is
/// selected by a filter naming the first key and that key's own value, is NOT selected by that
/// key with a value it never carried, and leaves the selection once that key is taken off.
#[tokio::test]
async fn tags_an_sdk_client_wrote_are_discovered_filtered_and_withdrawn() {
    let router = emulator();
    let client = sns(&router);

    for row in ROWS {
        let case = row.case;
        let mut create = client.create_topic().name(row.name);
        if row.name.ends_with(".fifo") {
            create = create.attributes("FifoTopic", "true");
        }
        for (key, value) in row.tags {
            create = create.tags(tag(key, value));
        }
        let created = create
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateTopic({}) {error:?}", row.name));
        let arn = created
            .topic_arn()
            .unwrap_or_else(|| panic!("case {case:?}: CreateTopic answered no TopicArn"))
            .to_string();

        let expected: BTreeMap<String, String> = row
            .tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();

        // The whole tag set the topic now carries is what the index reports for it, selected by
        // the row's first key and that key's own value.
        let (key, value) = row.tags[0];
        let matching = json!({ "TagFilters": [{ "Key": key, "Values": [value] }] });
        let selected = index(&router, case, &matching).await;
        let reported = selected.get(&arn).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the index to select {arn} by {key}={value}, got \
                 {selected:?}"
            )
        });
        assert_eq!(
            reported, &expected,
            "case {case:?}: expected {arn} to carry {expected:?}, got {reported:?}"
        );

        // A value of the same key the topic never carried selects nothing of it.
        let never = json!({ "TagFilters": [{ "Key": key, "Values": [row.never_applied] }] });
        let other = index(&router, case, &never).await;
        assert!(
            !other.contains_key(&arn),
            "case {case:?}: the value {:?} must select nothing of {arn}, got {other:?}",
            row.never_applied
        );

        // The same SDK takes the key off, and the filter that selected the topic stops
        // selecting it.
        client
            .untag_resource()
            .resource_arn(&arn)
            .tag_keys(key)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: UntagResource({arn}) {error:?}"));
        let withdrawn = index(&router, case, &matching).await;
        assert!(
            !withdrawn.contains_key(&arn),
            "case {case:?}: expected {arn} to leave the selection of {key}={value} once the key \
             was removed, got {withdrawn:?}"
        );
    }
}

/// The same rule over a tag written AFTER the create, through that service's own tag plane: one
/// tag set per topic, whichever call wrote it, so a filter naming the added key selects the
/// topic and reports the create's tags beside it.
#[tokio::test]
async fn a_tag_the_sdk_added_after_the_create_is_discovered_too() {
    let router = emulator();
    let client = sns(&router);

    let created = client
        .create_topic()
        .name("sdk-tagged-after-create")
        .tags(tag("sim2real", "created"))
        .send()
        .await
        .expect("CreateTopic");
    let arn = created
        .topic_arn()
        .expect("CreateTopic answered no TopicArn")
        .to_string();

    client
        .tag_resource()
        .resource_arn(&arn)
        .tags(tag("owner", "platform"))
        .send()
        .await
        .expect("TagResource");

    let case = "a tag added after the create";
    let both: BTreeMap<String, String> = [
        ("owner".to_string(), "platform".to_string()),
        ("sim2real".to_string(), "created".to_string()),
    ]
    .into_iter()
    .collect();
    for (key, value) in [("owner", "platform"), ("sim2real", "created")] {
        let selected = index(
            &router,
            case,
            &json!({ "TagFilters": [{ "Key": key, "Values": [value] }] }),
        )
        .await;
        let reported = selected.get(&arn).unwrap_or_else(|| {
            panic!("case {case:?}: expected {key}={value} to select {arn}, got {selected:?}")
        });
        assert_eq!(
            reported, &both,
            "case {case:?}: expected {arn} to carry {both:?}, got {reported:?}"
        );
    }

    // Both keys AND-ed select it too; a second filter the topic does not satisfy selects
    // nothing of it ("If you specify more than one filter in a single request, the response
    // returns only those resources that satisfy all filters").
    let anded = index(
        &router,
        case,
        &json!({ "TagFilters": [
            { "Key": "owner", "Values": ["platform"] },
            { "Key": "sim2real", "Values": ["created"] }
        ] }),
    )
    .await;
    assert!(
        anded.contains_key(&arn),
        "case {case:?}: expected both filters AND-ed to select {arn}, got {anded:?}"
    );
    let partly = index(
        &router,
        case,
        &json!({ "TagFilters": [
            { "Key": "owner", "Values": ["platform"] },
            { "Key": "sim2real", "Values": ["elsewhere"] }
        ] }),
    )
    .await;
    assert!(
        !partly.contains_key(&arn),
        "case {case:?}: a filter the topic does not satisfy must exclude it, got {partly:?}"
    );
}

/// A filter NOTHING in the account satisfies answers the modelled success with an EMPTY
/// `ResourceTagMappingList`: the filter restricts the answer to resources that hold the key
/// with one of the given values, so a value no resource holds selects no resource — not a row
/// invented to make the answer non-empty, and not a refusal.
#[tokio::test]
async fn a_filter_no_resource_satisfies_answers_an_empty_list() {
    let router = emulator();
    let client = sns(&router);

    let created = client
        .create_topic()
        .name("sdk-tagged-only-topic")
        .tags(tag("sim2real", "held"))
        .send()
        .await
        .expect("CreateTopic");
    let arn = created
        .topic_arn()
        .expect("CreateTopic answered no TopicArn")
        .to_string();

    // Columns: the case, and the filter list. Each names something the account does not hold:
    // the held key with another value, another key with the held value, both unheld, and a key
    // the account holds AND-ed with one it does not.
    let rows: &[(&str, Value)] = &[
        (
            "the held key with a value nothing carries",
            json!({ "TagFilters": [{ "Key": "sim2real", "Values": ["never-applied"] }] }),
        ),
        (
            "a key nothing carries with the held value",
            json!({ "TagFilters": [{ "Key": "sim2real-absent", "Values": ["held"] }] }),
        ),
        (
            "neither the key nor the value is held",
            json!({ "TagFilters": [{ "Key": "sim2real-absent", "Values": ["never-applied"] }] }),
        ),
        (
            "several values, none of them held",
            json!({ "TagFilters": [{
                "Key": "sim2real",
                "Values": ["never-applied", "nor-this-one", "held-elsewhere"]
            }] }),
        ),
        (
            "a held filter AND-ed with one nothing satisfies",
            json!({ "TagFilters": [
                { "Key": "sim2real", "Values": ["held"] },
                { "Key": "sim2real-absent" }
            ] }),
        ),
    ];

    for (case, request) in rows {
        let (status, body) = get_resources(&router, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetResources {request} must answer 200, got {status} with {body}"
        );
        let mappings = body["ResourceTagMappingList"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: a GetResources answer with no ResourceTagMappingList: {body}"
                )
            });
        assert!(
            mappings.is_empty(),
            "case {case:?}: expected GetResources {request} to select nothing, got {mappings:?}"
        );
        assert_eq!(
            body["PaginationToken"], json!(""),
            "case {case:?}: an answer with nothing more to serve must end the walk, got {body}"
        );
    }

    // And the one tag the account DOES hold still selects its topic, so the empty answers above
    // are the filter's work and not an index that reports nothing at all.
    let held = index(
        &router,
        "the held tag",
        &json!({ "TagFilters": [{ "Key": "sim2real", "Values": ["held"] }] }),
    )
    .await;
    assert!(
        held.contains_key(&arn),
        "the held tag must still select {arn}, got {held:?}"
    );
}
