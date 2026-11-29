// SPDX-License-Identifier: CC0-1.0

//! Tag discovery of an Amazon SNS topic on a STARTED emulator, in each Region a client signs
//! for: the binary's own process, reached over real HTTPS with SigV4-signed calls.
//!
//! The rule: a topic the owning service holds a tag for is a row of the tagging index of the
//! Region the topic LIVES in — the Region its own ARN carries, which is the one the call that
//! created it was signed for — so `GetResources` with a `TagFilters` naming that key and value
//! reports the topic's ARN there, reports it in no other Region, does not report it for a value
//! the topic never carried, and stops reporting it once SNS's own `UntagResource` takes the key
//! off ("Returns all the tagged or previously tagged resources that are located in the specified
//! Amazon Web Services Region for the account" and "GetResources does not return untagged
//! resources", that operation's documentation).
//!
//! The Region is the dimension this suite spans, because it is the one a client chooses and the
//! one the two services have to agree on: the topic's ARN is minted for the Region its create was
//! signed for, and the index is read in the Region its own read was signed for. A suite that only
//! ever signs for the emulator's default Region cannot tell the Region a request named from the
//! fallback a request without one gets, so every Region below is read through the whole cycle —
//! create, discover, discover elsewhere, discover by another value, withdraw.
//!
//! Every read of the index is PAGINATED the way a client's paginator reads it (the
//! `PaginationToken` of one answer is the next request's, and an empty one ends the walk), and
//! taken in a poll loop that looks again until the condition holds: the suite waits for the
//! CONDITION, never for a fixed time.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
// The form encoder and the XML reader the sibling suite over these two services already owns,
// so a body built here is escaped exactly as that suite's and an answer is scraped one way.
use crate::sns_topic_tags_reach_the_tagging_index::{element, plus_encode};

/// The SigV4 signing names the emulator routes a request to a service by.
const TAGGING: &str = "tagging";
const SNS: &str = "sns";

/// The API version every awsQuery envelope below names: the version the SNS model declares.
const SNS_VERSION: &str = "2010-03-31";

/// How long a poll loop keeps looking before it gives up. Generous on purpose: it bounds a
/// condition owed at most one short span, so a loaded or slow host still settles well inside it.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop waits between looks — short relative to the span it waits out, so the
/// loop observes the change rather than the deadline.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// How many pages one paginated read may take before the walk is called broken, so a token that
/// never empties fails the case instead of hanging the suite.
const MAX_PAGES: usize = 50;

/// One row of the table: the case, the Region the topic is created and discovered in, the Region
/// the same query must NOT report it from, the topic's name, and the tag its create declares.
struct Row {
    case: &'static str,
    region: &'static str,
    elsewhere: &'static str,
    name: &'static str,
    key: &'static str,
    value: &'static str,
}

/// The Regions the cycle is read in: the emulator's default one, and two others — so a Region a
/// request NAMES is distinguished from the one a request without a scope falls back to.
const ROWS: &[Row] = &[
    Row {
        case: "the default Region",
        region: "us-east-1",
        elsewhere: "us-west-2",
        name: "sns-signed-region-default",
        key: "sim2real-default",
        value: "east",
    },
    Row {
        case: "another Region of the same partition",
        region: "us-west-2",
        elsewhere: "us-east-1",
        name: "sns-signed-region-west",
        key: "sim2real-west",
        value: "west",
    },
    Row {
        case: "a Region on another continent",
        region: "eu-central-1",
        elsewhere: "us-west-2",
        name: "sns-signed-region-frankfurt",
        key: "sim2real-frankfurt",
        value: "frankfurt",
    },
];

/// A value no topic of the estate was ever tagged with, so the filter carrying it selects
/// nothing.
const NEVER_APPLIED: &str = "never-applied";

/// THE DISCOVERY CYCLE, per Region: the topic is created there, discovered there by its tag,
/// absent from another Region's answer and from a filter naming a value it never carried, and
/// withdrawn once SNS's own `UntagResource` removes the key.
#[test]
fn a_started_emulator_discovers_a_topic_by_its_tag_in_each_signed_region() {
    let emulator = Started::start();

    for row in ROWS {
        let case = row.case;
        let arn = create_topic(&emulator, row);
        assert!(
            arn.starts_with(&format!("arn:aws:sns:{}:", row.region)),
            "case {case:?}: a topic created in {} must carry that Region in its ARN, got {arn}",
            row.region
        );

        // The index is read again until it reports the topic, the way a client that has just
        // tagged a resource reads it: the wait is on the CONDITION.
        let matching = json!({ "TagFilters": [{ "Key": row.key, "Values": [row.value] }] });
        let tags = poll_until(
            case,
            &format!("{arn} selected in {} by {}={}", row.region, row.key, row.value),
            || {
                let index = discovered(&emulator, row.region, &matching, case);
                index.get(&arn).cloned().ok_or(index)
            },
            &emulator,
        );
        let expected: BTreeMap<String, String> =
            [(row.key.to_string(), row.value.to_string())].into_iter().collect();
        assert_eq!(
            tags, expected,
            "case {case:?}: expected {arn} to carry {expected:?}, got {tags:?}"
        );

        // The same query, signed for another Region, reports nothing about this topic: the
        // answer is scoped to the Region the resource lives in.
        let other = discovered(&emulator, row.elsewhere, &matching, case);
        assert!(
            !other.contains_key(&arn),
            "case {case:?}: {} must not report {arn}, got {other:?}",
            row.elsewhere
        );

        // A value the topic never carried selects nothing, in the Region it does live in.
        let never = discovered(
            &emulator,
            row.region,
            &json!({ "TagFilters": [{ "Key": row.key, "Values": [NEVER_APPLIED] }] }),
            case,
        );
        assert!(
            !never.contains_key(&arn),
            "case {case:?}: the value {NEVER_APPLIED:?} must select nothing, got {never:?}"
        );

        // SNS's own untag takes the key off, so the query that selected the topic stops
        // selecting it.
        untag_topic(&emulator, row, &arn);
        let withdrawn = poll_until(
            case,
            &format!("{arn} withdrawn from the index of {}", row.region),
            || {
                let index = discovered(&emulator, row.region, &matching, case);
                if index.contains_key(&arn) {
                    Err(index)
                } else {
                    Ok(index)
                }
            },
            &emulator,
        );
        assert!(
            !withdrawn.contains_key(&arn),
            "case {case:?}: expected {arn} to be gone, got {withdrawn:?}"
        );
    }
}

/// Look again until `settled` answers `Ok`, or [`POLL_DEADLINE`] passes; the last answer it saw
/// names the failure, with the emulator's own log beside it.
fn poll_until<T, E: std::fmt::Debug, F: FnMut() -> Result<T, E>>(
    case: &str,
    what: &str,
    mut settled: F,
    emulator: &Started,
) -> T {
    let giving_up_at = Instant::now() + POLL_DEADLINE;
    loop {
        let last = match settled() {
            Ok(value) => return value,
            Err(seen) => seen,
        };
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: {what} never settled; the last answer was {last:?}; the log:\n{}",
            emulator.log()
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The `(ARN -> tags)` index one PAGINATED `GetResources` read reports in `region`: every page is
/// taken, the `PaginationToken` of one answer carried into the next request until it comes back
/// empty, which is how a client's paginator walks this operation.
fn discovered(
    emulator: &Started,
    region: &str,
    request: &Value,
    case: &str,
) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut index: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut token = String::new();
    for page in 0..MAX_PAGES {
        let mut sent = request.clone();
        if !token.is_empty() {
            sent["PaginationToken"] = json!(token);
        }
        let (status, text) = emulator.call_in_region(
            region,
            TAGGING,
            "POST",
            "/",
            &[
                ("content-type", "application/x-amz-json-1.1"),
                (
                    "x-amz-target",
                    "ResourceGroupsTaggingAPI_20170126.GetResources",
                ),
            ],
            sent.to_string().into_bytes(),
        );
        assert_eq!(
            status, 200,
            "case {case:?}: GetResources {sent} in {region} must answer 200, got {status} with \
             {text}; the log:\n{}",
            emulator.log()
        );
        let body: Value = serde_json::from_str(&text).unwrap_or_else(|error| {
            panic!("case {case:?}: GetResources answered no JSON ({error}): {text}")
        });
        let mappings = body["ResourceTagMappingList"].as_array().unwrap_or_else(|| {
            panic!("case {case:?}: a GetResources answer with no ResourceTagMappingList: {body}")
        });
        for mapping in mappings {
            let arn = mapping["ResourceARN"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a mapping with no ResourceARN: {mapping}"))
                .to_string();
            let tags = mapping["Tags"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: a mapping with no Tags: {mapping}"))
                .iter()
                .map(|tag| {
                    (
                        tag["Key"].as_str().unwrap_or_default().to_string(),
                        tag["Value"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect();
            index.insert(arn, tags);
        }
        token = body["PaginationToken"].as_str().unwrap_or_default().to_string();
        if token.is_empty() {
            return index;
        }
        assert!(
            page + 1 < MAX_PAGES,
            "case {case:?}: GetResources {request} in {region} never stopped paginating; it \
             answered a token on all {MAX_PAGES} pages"
        );
    }
    index
}

/// A topic created through Amazon SNS's own `CreateTopic` in the row's Region, carrying the row's
/// one tag, with the ARN that service minted for it.
fn create_topic(emulator: &Started, row: &Row) -> String {
    let fields = [
        ("Name", row.name),
        ("Tags.member.1.Key", row.key),
        ("Tags.member.1.Value", row.value),
    ];
    let body = form_body("CreateTopic", &fields);
    let (status, created) = emulator.call_in_region(
        row.region,
        SNS,
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {:?}: CreateTopic({}) in {} must answer 200, got {status} with {created}; the \
         log:\n{}",
        row.case,
        row.name,
        row.region,
        emulator.log()
    );
    element(&created, "TopicArn")
        .unwrap_or_else(|| panic!("case {:?}: no <TopicArn> in {created}", row.case))
}

/// Remove the row's key from the topic through Amazon SNS's own tag plane.
fn untag_topic(emulator: &Started, row: &Row, arn: &str) {
    let fields = [("ResourceArn", arn), ("TagKeys.member.1", row.key)];
    let body = form_body("UntagResource", &fields);
    let (status, answered) = emulator.call_in_region(
        row.region,
        SNS,
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {:?}: UntagResource({arn}) must answer 200, got {status} with {answered}; the \
         log:\n{}",
        row.case,
        emulator.log()
    );
}

/// One awsQuery form body: the action, the version the model declares, and each field encoded the
/// way an AWS SDK's own form wire encodes it.
fn form_body(action: &str, fields: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={SNS_VERSION}");
    for (name, value) in fields {
        body.push('&');
        body.push_str(&plus_encode(name));
        body.push('=');
        body.push_str(&plus_encode(value));
    }
    body
}
