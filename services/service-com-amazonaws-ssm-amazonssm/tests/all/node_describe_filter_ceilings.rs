// SPDX-License-Identifier: CC0-1.0

//! The CEILINGS a managed-node describe holds its filter criteria to, beyond the shape
//! constraints the model declares.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — so what is asserted is
//! what a client sees. Nothing is seeded: both refusals are about the REQUEST, and each is
//! answered before any node is looked at, so a report that is served is served over the
//! nodes this endpoint holds (none).
//!
//! The two rules under test:
//!
//! 1. One describe narrows by at most five TAG KEYS — one per `tag:{keyname}` filter and one
//!    per value of a `tag-key` filter, each value of which IS a tag key. A request naming
//!    more is refused `ValidationException` stating the count it came to and the ceiling,
//!    while the filter list's own modelled length admits forty entries. Only the string
//!    filter list carries a tag key at all: the legacy list's key is an enumerated type with
//!    no tag form in it.
//! 2. A node runs ONE SSM Agent build (`InstanceInformation$AgentVersion`), so the
//!    agent-version filter of the node INFORMATION describe selects nodes running one of
//!    them: a filter carrying more than one value states no single build to select by and is
//!    refused `InvalidInstanceInformationFilterValue`.

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, router};

/// The ceiling on the tag keys one describe narrows by, written out here independently of
/// the service: AWS states it in the refusal itself (`Max: 5`).
const MAX_TAG_KEYS: usize = 5;

/// `n` distinct `tag:{keyname}` filters, which name `n` tag keys between them.
fn tag_filters(n: usize) -> Value {
    Value::Array(
        (0..n)
            .map(|index| json!({ "Key": format!("tag:Key{index}"), "Values": ["value"] }))
            .collect(),
    )
}

/// One `tag-key` filter naming `n` tag keys by its values.
fn tag_key_filter(n: usize) -> Value {
    let keys: Vec<String> = (0..n).map(|index| format!("Key{index}")).collect();
    json!([{ "Key": "tag-key", "Values": keys }])
}

/// RULE 1: the tag keys one property describe narrows by are bounded at [`MAX_TAG_KEYS`],
/// counted over both tag forms and over either filter list.
///
/// The rows differ along WHICH form names the keys (`tag:{keyname}` filters, the values of a
/// `tag-key` filter, both at once) and HOW MANY they name — the ceiling, one past it, and
/// well past it.
#[tokio::test]
async fn a_property_describe_narrows_by_at_most_five_tag_keys() {
    let router = router();

    // (case, the member carrying the filters, the filters, the tag keys they name)
    let rows: Vec<(&str, &str, Value, usize)> = vec![
        (
            "as many tag filters as the ceiling admits",
            "FiltersWithOperator",
            tag_filters(MAX_TAG_KEYS),
            MAX_TAG_KEYS,
        ),
        (
            "one tag filter past the ceiling",
            "FiltersWithOperator",
            tag_filters(MAX_TAG_KEYS + 1),
            MAX_TAG_KEYS + 1,
        ),
        (
            "well past the ceiling",
            "FiltersWithOperator",
            tag_filters(MAX_TAG_KEYS + 7),
            MAX_TAG_KEYS + 7,
        ),
        (
            "the keys named by one tag-key filter's values, at the ceiling",
            "FiltersWithOperator",
            tag_key_filter(MAX_TAG_KEYS),
            MAX_TAG_KEYS,
        ),
        (
            "the keys named by one tag-key filter's values, past the ceiling",
            "FiltersWithOperator",
            tag_key_filter(MAX_TAG_KEYS + 1),
            MAX_TAG_KEYS + 1,
        ),
        (
            "both forms at once, which sum past the ceiling",
            "FiltersWithOperator",
            {
                let mut filters = tag_filters(3).as_array().cloned().unwrap_or_default();
                filters.push(json!({ "Key": "tag-key", "Values": ["Owner", "Purpose", "Env"] }));
                Value::Array(filters)
            },
            6,
        ),
    ];

    for (case, member, filters, named) in rows {
        let (status, body) = call(
            &router,
            "DescribeInstanceProperties",
            &json!({ member: filters }),
        )
        .await;
        if named <= MAX_TAG_KEYS {
            assert_eq!(
                status, 200,
                "case {case:?}: {named} tag keys is within the ceiling, got {status} with {body}"
            );
            assert!(
                body["InstanceProperties"].is_array(),
                "case {case:?}: expected a report carrying InstanceProperties, got {body}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&body)),
            (400, "ValidationException".to_string()),
            "case {case:?}: expected the describe refused, got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("The number of tag keys was {named}. Max: {MAX_TAG_KEYS}."),
            "case {case:?}: expected the refusal to state the count and the ceiling, got {body}"
        );
    }
}

/// RULE 2: the agent-version filter of the node information describe carries ONE value.
///
/// The rows differ along how many values the filter carries, which of the operation's two
/// filter lists carries it, and — for the one-value rows — the form of the version itself.
/// The other keys of the same list stay multi-valued, which is what makes the rule about the
/// agent version rather than about filters.
#[tokio::test]
async fn the_agent_version_filter_of_a_node_information_describe_takes_one_value() {
    let router = router();

    // (case, the member carrying the filter, the filter, whether it is served)
    let rows: Vec<(&str, &str, Value, bool)> = vec![
        (
            "one version",
            "Filters",
            json!([{ "Key": "AgentVersion", "Values": ["3.2.1234.0"] }]),
            true,
        ),
        (
            "one version of another form",
            "Filters",
            json!([{ "Key": "AgentVersion", "Values": ["3.1.1.0"] }]),
            true,
        ),
        (
            "two versions",
            "Filters",
            json!([{ "Key": "AgentVersion", "Values": ["3.2.1234.0", "3.1.1.0"] }]),
            false,
        ),
        (
            "three versions",
            "Filters",
            json!([{
                "Key": "AgentVersion",
                "Values": ["3.2.1234.0", "3.1.1.0", "3.3.2746.0"],
            }]),
            false,
        ),
        (
            "two versions on the legacy list",
            "InstanceInformationFilterList",
            json!([{ "key": "AgentVersion", "valueSet": ["3.2.1234.0", "3.1.1.0"] }]),
            false,
        ),
        (
            "one version on the legacy list",
            "InstanceInformationFilterList",
            json!([{ "key": "AgentVersion", "valueSet": ["3.2.1234.0"] }]),
            true,
        ),
        (
            "another key of the same list, multi-valued, which stays served",
            "Filters",
            json!([{ "Key": "PingStatus", "Values": ["Online", "ConnectionLost"] }]),
            true,
        ),
        (
            "another key of the legacy list, multi-valued",
            "InstanceInformationFilterList",
            json!([{ "key": "PlatformTypes", "valueSet": ["Linux", "Windows"] }]),
            true,
        ),
    ];

    for (case, member, filters, served) in rows {
        let (status, body) = call(
            &router,
            "DescribeInstanceInformation",
            &json!({ member: filters }),
        )
        .await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the describe served, got {status} with {body}"
            );
            assert!(
                body["InstanceInformationList"].is_array(),
                "case {case:?}: expected a report carrying InstanceInformationList, got {body}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&body)),
            (400, "InvalidInstanceInformationFilterValue".to_string()),
            "case {case:?}: expected the describe refused, got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            "AgentVersion filter may contain only one value.",
            "case {case:?}: expected the refusal to name the filter, got {body}"
        );
    }
}
