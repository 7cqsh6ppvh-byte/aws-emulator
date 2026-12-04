// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for WHAT a tagging mutation of a resource share reports.
//!
//! The rule under test, asserted over a table rather than one case: a tagging mutation
//! answers with the entries it CHANGED, derived from the stored tag set it met — a tag
//! call reports one entry per pair it attached, carrying the key and the value the
//! request supplied, and an untag call reports one entry per named key the target was
//! carrying, carrying that key and no value, because the tag it named is gone. A pair the
//! target already carried identically attaches nothing and a key it never carried deletes
//! nothing, so neither is reported, and what the target ends up carrying is read back
//! through `GetResourceShares`. Every entry of either report also names its own
//! structure, as this endpoint's tagging reports do.
//!
//! The rows span what the rule generalises over: the COUNT of entries one call changes,
//! how much of the request the stored set already satisfied (all of it, some of it, none
//! of it), the value's form (`Tag$value` "can be an empty string"), case-sensitive keys
//! ("Key names are case sensitive" — `Tag$key`) and a repeat of the same call.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

// Every suite in this crate calls the service the one way: through `tests/all/harness.rs`.
use super::harness::*;

/// One mutation of a share's tag set, and what the response must report for it.
enum Step {
    /// `TagResource` with these pairs.
    Add(Vec<(&'static str, &'static str)>),
    /// `UntagResource` with these keys.
    Remove(Vec<&'static str>),
}

/// A row of the report table: the pairs the share starts with, and the mutations to
/// drive through it in order.
struct ReportCase {
    case: &'static str,
    initial: Vec<(&'static str, &'static str)>,
    steps: Vec<Step>,
}

/// The entries a response reported under `member`, as `(key, value)` pairs where a
/// missing `value` reads as `None` — the shape of a deleted entry. Every entry must name
/// its own structure, which is what tells one of these reports from the modelled tag
/// pairs a resource's own state carries.
fn reported(case: &str, member: &str, body: &Value) -> Vec<(String, Option<String>)> {
    body.get(member)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: response carried no {member}, got {body:?}"))
        .iter()
        .map(|entry| {
            assert_eq!(
                entry.get("__type").and_then(Value::as_str),
                Some("Tag"),
                "case {case:?}: a {member} entry names its own structure, got {entry:?}"
            );
            (
                entry
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: a {member} entry carries no key, got {entry:?}")
                    })
                    .to_string(),
                entry
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_tagging_mutation_reports_the_entries_it_changed() {
    let router = emulator();

    let cases = vec![
        ReportCase {
            case: "one new pair, then the key back off",
            initial: vec![],
            steps: vec![
                Step::Add(vec![("cost-center", "42")]),
                Step::Remove(vec!["cost-center"]),
            ],
        },
        ReportCase {
            case: "several pairs in one call, some keys back off",
            initial: vec![("env", "test")],
            steps: vec![
                Step::Add(vec![("a", "1"), ("b", "2"), ("c", "3")]),
                Step::Remove(vec!["a", "c"]),
            ],
        },
        ReportCase {
            case: "a pair the share already carries attaches nothing",
            initial: vec![("team", "platform")],
            steps: vec![
                Step::Add(vec![("team", "platform")]),
                Step::Add(vec![("team", "platform"), ("owner", "")]),
            ],
        },
        ReportCase {
            case: "overwriting a key the share carries attaches the new pair",
            initial: vec![("team", "platform")],
            steps: vec![Step::Add(vec![("team", "network")])],
        },
        ReportCase {
            case: "keys differing only in case are separate tags",
            initial: vec![("Team", "platform")],
            steps: vec![
                Step::Add(vec![("team", "network")]),
                Step::Remove(vec!["Team"]),
            ],
        },
        ReportCase {
            case: "removing a key the share never carried deletes nothing",
            initial: vec![("team", "platform")],
            steps: vec![
                Step::Remove(vec!["absent"]),
                Step::Remove(vec!["absent", "team"]),
            ],
        },
        ReportCase {
            case: "a repeated removal reports nothing the second time",
            initial: vec![("team", "platform")],
            steps: vec![Step::Remove(vec!["team"]), Step::Remove(vec!["team"])],
        },
        ReportCase {
            case: "a key named twice in one call is one entry",
            initial: vec![],
            steps: vec![
                Step::Add(vec![("env", "test"), ("env", "prod")]),
                Step::Remove(vec!["env", "env"]),
            ],
        },
    ];

    for (index, ReportCase {
        case,
        initial,
        steps,
    }) in cases.into_iter().enumerate()
    {
        let initial_tags: Vec<Value> = initial
            .iter()
            .map(|(key, value)| json!({ "key": key, "value": value }))
            .collect();
        let created = create_ok(
            &router,
            case,
            &json!({ "name": format!("tag-report-{index}"), "tags": initial_tags }),
        )
        .await;
        let arn = arn_of(case, &created);

        // The stored tag set as the test tracks it, so each step's expected report is
        // derived from the state that mutation MEETS rather than from the request alone.
        let mut carried: BTreeMap<String, String> = initial
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();

        for (position, step) in steps.iter().enumerate() {
            let label = format!("{case}/step {position}");
            match step {
                Step::Add(pairs) => {
                    // A key named twice in one call attaches one pair, the last value
                    // winning, so the request collapses to a map before it is compared.
                    let named: BTreeMap<String, String> = pairs
                        .iter()
                        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                        .collect();
                    let expected: Vec<(String, Option<String>)> = named
                        .iter()
                        .filter(|(key, value)| carried.get(key.as_str()) != Some(*value))
                        .map(|(key, value)| (key.clone(), Some(value.clone())))
                        .collect();

                    let tags: Vec<Value> = pairs
                        .iter()
                        .map(|(key, value)| json!({ "key": key, "value": value }))
                        .collect();
                    let (status, body) =
                        tag_resource(&router, &json!({ "resourceShareArn": arn, "tags": tags }))
                            .await;
                    assert_eq!(
                        status, 200,
                        "case {label:?}: TagResource expected 200, got {status} with {body:?}"
                    );
                    assert_eq!(
                        reported(&label, "tagsCreated", &body),
                        expected,
                        "case {label:?}: expected the pairs the call attached, got {body:?}"
                    );
                    carried.extend(named);
                }
                Step::Remove(keys) => {
                    let expected: Vec<(String, Option<String>)> = keys
                        .iter()
                        .filter(|key| carried.contains_key(**key))
                        .map(|key| (*key).to_string())
                        .collect::<BTreeSet<String>>()
                        .into_iter()
                        .map(|key| (key, None))
                        .collect();

                    let (status, body) = untag_resource(
                        &router,
                        &json!({ "resourceShareArn": arn, "tagKeys": keys }),
                    )
                    .await;
                    assert_eq!(
                        status, 200,
                        "case {label:?}: UntagResource expected 200, got {status} with {body:?}"
                    );
                    assert_eq!(
                        reported(&label, "deletedTags", &body),
                        expected,
                        "case {label:?}: expected the keys the call detached, each with no \
                         value, got {body:?}"
                    );
                    for key in keys {
                        carried.remove(*key);
                    }
                }
            }
        }

        // The reports are of real mutations: the share carries exactly what the steps
        // left on it, read back through the operation that reports a share's tag set.
        let (status, listed) = get_shares(
            &router,
            &json!({ "resourceOwner": "SELF", "resourceShareArns": [arn] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the read-back expected 200, got {status} with {listed:?}"
        );
        assert_eq!(
            tags_of(case, &only_share(case, &listed)),
            carried.into_iter().collect::<Vec<(String, String)>>(),
            "case {case:?}: the share must carry what the mutations reported, got {listed:?}"
        );
    }
}
