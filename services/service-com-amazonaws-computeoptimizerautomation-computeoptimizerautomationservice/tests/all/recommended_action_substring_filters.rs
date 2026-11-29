// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the recommended-action filter names whose matching is
//! documented as a SUBSTRING search over a composite of the action rather than
//! equality against one field.
//!
//! Every assertion drives the service the way a client does — an awsJson1_0
//! `POST /` through the same [`MultiServiceRouter`] the emulator binary mounts —
//! so a response that is not computed from persisted state fails here.
//!
//! The rule under test
//! (`smithy_query(query="doc",shape="RecommendedActionFilter",member="values")`):
//! `CurrentResourceDetailsEbsVolumeType` matches when a requested value appears
//! anywhere in the current resource details of the action, "which include the
//! volume type, size, IOPS, and throughput", and `ResourceTagsKey` and
//! `ResourceTagsValue` both match when it appears anywhere in the tags of the
//! resource, "every tag key and tag value". Matching is case sensitive and a
//! partial value also matches; wildcards aren't supported, so an asterisk or a
//! question mark in a value matches only that literal character.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::ops::types::{
    EbsVolume, EbsVolumeConfiguration, RecommendedAction, ResourceDetails, Tag,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_rule_lifecycle::{call_ok, emulator_with_engine, member};
use crate::recommended_actions::{action_id, record, stored};

/// The filter name that searches the action's current resource details.
const DETAILS_FILTER: &str = "CurrentResourceDetailsEbsVolumeType";

/// The two filter names that search the resource's tags. Both search every tag
/// KEY and every tag VALUE, so the two select alike and every case below is
/// driven through each of them.
const TAG_FILTERS: &[&str] = &["ResourceTagsKey", "ResourceTagsValue"];

/// One analysed volume these cases select over, written as the data the two
/// composites comprise.
struct Analysed {
    /// Which fixture this is; its `recommendedActionId` is derived from it.
    index: usize,
    /// `(volume type, sizeInGib, iops, throughput)` of the CURRENT resource, or
    /// `None` for an action the store holds no current resource details for —
    /// which no value of the details filter may select.
    volume: Option<(&'static str, i32, i32, Option<i32>)>,
    /// The resource's tags, as `(key, value)` pairs.
    tags: &'static [(&'static str, &'static str)],
}

/// The recorded actions every case selects over: volume types sharing a prefix,
/// sizes, IOPS and throughputs that contain one another's digits, a volume
/// carrying no throughput at all, an action carrying no current resource details
/// at all, tags whose keys and values each contain another case's value, a tag
/// pair differing from another only in case, and an untagged resource.
const FIXTURES: &[Analysed] = &[
    Analysed {
        index: 1,
        volume: Some(("gp2", 200, 3_000, Some(125))),
        tags: &[("environment", "production")],
    },
    Analysed {
        index: 2,
        volume: Some(("gp3", 150, 3_000, Some(250))),
        tags: &[("team", "search"), ("environment", "staging")],
    },
    Analysed {
        index: 3,
        volume: Some(("io1", 1_000, 5_000, None)),
        tags: &[],
    },
    Analysed {
        index: 4,
        volume: Some(("io2", 80, 2_400, Some(125))),
        tags: &[("Environment", "Production")],
    },
    Analysed {
        index: 5,
        volume: None,
        tags: &[("cost-center", "1000")],
    },
];

/// The fields of the current resource details the details filter searches: "the
/// volume type, size, IOPS, and throughput", each as the text it goes on the
/// wire as, so a numeric field is searched by its decimal rendering. An action
/// the store holds no such details for comprises no field at all.
fn detail_fields(analysed: &Analysed) -> Vec<String> {
    let Some((volume_type, size_in_gib, iops, throughput)) = analysed.volume else {
        return Vec::new();
    };
    let mut fields = vec![
        volume_type.to_string(),
        size_in_gib.to_string(),
        iops.to_string(),
    ];
    if let Some(throughput) = throughput {
        fields.push(throughput.to_string());
    }
    fields
}

/// The fields the two tag filters search: EVERY tag key and EVERY tag value of
/// the resource.
fn tag_fields(analysed: &Analysed) -> Vec<String> {
    analysed
        .tags
        .iter()
        .flat_map(|(key, value)| [(*key).to_string(), (*value).to_string()])
        .collect()
}

/// The fields the filter called `name` searches on `analysed`.
fn searched_fields(name: &str, analysed: &Analysed) -> Vec<String> {
    if name == DETAILS_FILTER {
        detail_fields(analysed)
    } else {
        tag_fields(analysed)
    }
}

/// The ids the rule says `name=[value]` selects: every fixture one of whose
/// searched fields CONTAINS `value`, in record order.
fn selected_by_the_rule(name: &str, value: &str) -> Vec<String> {
    FIXTURES
        .iter()
        .filter(|analysed| {
            searched_fields(name, analysed)
                .iter()
                .any(|field| field.contains(value))
        })
        .map(|analysed| action_id(analysed.index))
        .collect()
}

/// One fixture as the store holds it, built on the crate's one
/// recommended-action fixture builder with the two composites these cases vary
/// overridden.
fn recorded(analysed: &Analysed) -> RecommendedAction {
    RecommendedAction {
        current_resource_details: analysed.volume.map(
            |(volume_type, size_in_gib, iops, throughput)| {
                ResourceDetails::ebsVolume(EbsVolume {
                    configuration: Some(EbsVolumeConfiguration {
                        r#type: Some(volume_type.to_string()),
                        size_in_gib: Some(size_in_gib),
                        iops: Some(iops),
                        throughput,
                    }),
                })
            },
        ),
        resource_tags: Some(
            analysed
                .tags
                .iter()
                .map(|(key, value)| Tag {
                    key: (*key).to_string(),
                    value: (*value).to_string(),
                })
                .collect(),
        ),
        ..stored(
            analysed.index,
            &format!("vol-{:04}", analysed.index),
            engine::EMULATOR_ACCOUNT_ID,
            "us-east-1",
            14,
            "UpgradeEbsVolumeType",
            Some("gp2"),
            false,
            &[],
        )
    }
}

/// The `recommendedActionId`s one `ListRecommendedActions` response reports, in
/// the order it reported them.
fn ids(body: &Value) -> Vec<String> {
    member(body, "recommendedActions")
        .as_array()
        .expect("recommendedActions is a list")
        .iter()
        .map(|action| {
            action
                .get("recommendedActionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// `ListRecommendedActions` for one filter.
async fn listed(
    router: &MultiServiceRouter,
    name: &str,
    value: &str,
    case: &str,
) -> Vec<String> {
    let listed = call_ok(
        router,
        "ListRecommendedActions",
        &json!({"filters": [{"name": name, "values": [value]}]}),
        case,
    )
    .await;
    ids(&listed)
}

/// The expected selections of the details filter, written out: a partial volume
/// type, a whole one, values occurring in the size, the IOPS and the throughput,
/// a value spanning several of those, a value differing only in case, and values
/// nothing carries.
///
/// The ids are fixture indexes, which is the order the store holds them in.
const DETAIL_CASES: &[(&str, &[usize])] = &[
    // "gp matches both gp2 and gp3 volumes".
    ("gp", &[1, 2]),
    ("gp3", &[2]),
    ("io", &[3, 4]),
    // The size, which only a search over the whole details can reach.
    ("200", &[1]),
    // "100 matches any volume whose size, IOPS, or throughput contains 100".
    ("100", &[3]),
    // The throughput, carried by two of the volumes.
    ("125", &[1, 4]),
    ("250", &[2]),
    // The IOPS.
    ("5000", &[3]),
    ("40", &[4]),
    // An infix of several numeric fields at once.
    ("00", &[1, 2, 3, 4]),
    // Matching is case sensitive.
    ("GP2", &[]),
    // The details filter searches the details, not the tags.
    ("production", &[]),
    ("9999", &[]),
    // Wildcards aren't supported: the character matches only itself.
    ("gp?", &[]),
    ("gp*", &[]),
];

/// The expected selections of the two tag filters, written out: a value held as
/// a tag VALUE, one held as a tag KEY, partial forms of each, values differing
/// only in case, a digit value no volume configuration may answer, and values
/// nothing carries. Both tag filter names are driven over every row.
const TAG_CASES: &[(&str, &[usize])] = &[
    // "a ResourceTagsKey value of test matches a resource that has a tag value
    // of test".
    ("production", &[1]),
    ("Production", &[4]),
    // A partial tag key.
    ("env", &[1, 2]),
    ("Environment", &[4]),
    ("team", &[2]),
    // A whole tag value, and a partial one.
    ("search", &[2]),
    ("sta", &[2]),
    // An infix shared by two resources' tag values.
    ("ion", &[1, 4]),
    // A tag value of digits: the tag filters search the tags, not the volume
    // configuration, whose size carries these digits too.
    ("1000", &[5]),
    ("cost", &[5]),
    // The tag filters search the tags, not the details.
    ("gp2", &[]),
    ("nothing-is-tagged-this", &[]),
    ("env?", &[]),
];

/// A partial or cross-field value selects the rows the model says it selects,
/// for each of the three filter names documented as a substring search, and the
/// two tag names select alike.
#[tokio::test]
async fn a_partial_or_cross_field_value_selects_the_documented_rows() {
    let (router, engine) = emulator_with_engine();
    record(&engine, FIXTURES.iter().map(recorded).collect());

    for (value, expected) in DETAIL_CASES {
        let case = format!("{DETAILS_FILTER}={value}");
        let expected: Vec<String> = expected.iter().map(|index| action_id(*index)).collect();
        let got = listed(&router, DETAILS_FILTER, value, &case).await;
        assert_eq!(
            got, expected,
            "case {case:?}: expected {expected:?}, got {got:?}"
        );
        // The hand-written expectation and the rule stated over the fixtures
        // must be the same selection, so neither can drift alone.
        assert_eq!(
            selected_by_the_rule(DETAILS_FILTER, value),
            expected,
            "case {case:?}: the table row must state the rule's own selection"
        );
    }

    for name in TAG_FILTERS {
        for (value, expected) in TAG_CASES {
            let case = format!("{name}={value}");
            let expected: Vec<String> = expected.iter().map(|index| action_id(*index)).collect();
            let got = listed(&router, name, value, &case).await;
            assert_eq!(
                got, expected,
                "case {case:?}: expected {expected:?}, got {got:?}"
            );
            assert_eq!(
                selected_by_the_rule(name, value),
                expected,
                "case {case:?}: the table row must state the rule's own selection"
            );
        }
    }
}

/// For EVERY substring of every field either composite comprises — each field's
/// prefixes, suffixes and whole text — the selection is exactly the rows holding
/// that substring, and the two tag filter names select the same rows.
#[tokio::test]
async fn every_substring_of_every_searched_field_selects_the_rows_holding_it() {
    let (router, engine) = emulator_with_engine();
    record(&engine, FIXTURES.iter().map(recorded).collect());

    for name in [DETAILS_FILTER, TAG_FILTERS[0]] {
        // Every field this filter searches, broken into the partial values a
        // client may send for it: each prefix, each suffix and the whole field.
        let mut values: BTreeSet<String> = BTreeSet::new();
        for analysed in FIXTURES {
            for field in searched_fields(name, analysed) {
                for length in 1..=field.chars().count() {
                    values.insert(field.chars().take(length).collect());
                    values.insert(field.chars().skip(field.chars().count() - length).collect());
                }
            }
        }
        // Plus one value no field holds, so a filter that selected everything
        // would be caught.
        values.insert("no-field-carries-this".to_string());

        for value in &values {
            let case = format!("{name}={value}");
            let expected = selected_by_the_rule(name, value);
            let got = listed(&router, name, value, &case).await;
            assert_eq!(
                got, expected,
                "case {case:?}: expected {expected:?}, got {got:?}"
            );
            if name != DETAILS_FILTER {
                let other = TAG_FILTERS
                    .iter()
                    .find(|other| **other != name)
                    .expect("the two tag filter names");
                let also = listed(&router, other, value, &case).await;
                assert_eq!(
                    also, got,
                    "case {case:?}: both tag filter names search every key and value, so {other} \
                     must select the same rows, got {also:?} against {got:?}"
                );
            }
        }
    }
}

/// `ListRecommendedActionSummaries` totals the actions a substring filter
/// selects: the aggregate row's count and savings are those of exactly the
/// actions `ListRecommendedActions` reports for the same filter.
#[tokio::test]
async fn the_summary_row_totals_what_a_substring_filter_selects() {
    let (router, engine) = emulator_with_engine();
    record(&engine, FIXTURES.iter().map(recorded).collect());

    // One row per filter name, each selecting a different subset by a partial or
    // cross-field value.
    let cases: Vec<(&str, &str)> = vec![
        (DETAILS_FILTER, "gp"),
        (DETAILS_FILTER, "100"),
        (DETAILS_FILTER, "125"),
        (DETAILS_FILTER, "nothing-carries-this"),
        (TAG_FILTERS[0], "production"),
        (TAG_FILTERS[0], "env"),
        (TAG_FILTERS[1], "ion"),
        (TAG_FILTERS[1], "1000"),
    ];

    for (name, value) in cases {
        let case = format!("summary-of-{name}={value}");
        let filters = json!([{"name": name, "values": [value]}]);
        let selected = listed(&router, name, value, &case).await;
        assert_eq!(
            selected,
            selected_by_the_rule(name, value),
            "case {case:?}: the listing must select what the rule says"
        );

        let summarised = call_ok(
            &router,
            "ListRecommendedActionSummaries",
            &json!({"filters": filters}),
            &case,
        )
        .await;
        let rows = member(&summarised, "recommendedActionSummaries")
            .as_array()
            .expect("recommendedActionSummaries is a list")
            .clone();
        assert_eq!(
            rows.len(),
            1,
            "case {case:?}: one account-wide aggregate row is reported, got {summarised}"
        );
        let total = member(&rows[0], "total");
        let count = member(total, "recommendedActionCount")
            .as_i64()
            .unwrap_or(-1);
        let expected_count = i64::try_from(selected.len()).expect("a small fixture set");
        assert_eq!(
            count, expected_count,
            "case {case:?}: expected the {expected_count} selected actions to be counted, \
             got {summarised}"
        );

        // The estimates of exactly those actions, as the listing reported them.
        let estimate = member(total, "estimatedMonthlySavings");
        for (figure, per_action) in [
            ("beforeDiscountSavings", 12.5_f64),
            ("afterDiscountSavings", 9.75_f64),
        ] {
            let got = member(estimate, figure).as_f64().unwrap_or(f64::NAN);
            let expected = per_action * selected.len() as f64;
            assert!(
                (got - expected).abs() < 1e-9,
                "case {case:?}: expected {figure} {expected}, got {got}"
            );
        }
    }
}
