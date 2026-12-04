// SPDX-License-Identifier: CC0-1.0

//! WHICH common controls an objective of the Control Catalog publishes, and WHOSE text
//! each of them carries.
//!
//! The rule under test: **the common-control library is an Amazon Web Services-owned
//! read-only publication, so an objective's page holds exactly the common controls the
//! publication puts under that objective, each served under the publication's own opaque
//! identifier and carrying the name and paragraph the publication holds for THAT
//! identifier** — `ListCommonControls` returns "a paginated list of common controls from
//! the Amazon Web Services Control Catalog" whose filter only "narrows the results to a
//! specific objective", and `CommonControlSummary`'s `Arn`, `Name` and `Description` are
//! `@required`, the latter two describing that common control
//! (`smithy_query(query="operation", operation="ListCommonControls",
//! model_path="services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json")`).
//! A row served under an identifier of the emulator's own making resolves nowhere for a
//! client joining on the published one, and a row carrying a NEIGHBOUR's name or paragraph
//! misreports the control behind a mapping, so membership and text-keyed-to-the-ARN are
//! one rule.
//!
//! The rows below span what the rule generalises over: the objective (four, in two
//! different domains), the SIZE of its published set (three, five and seven rows), whether
//! the publication's wording for a row is held by this project (a row with a published
//! name, a row with a published name and paragraph, and a row served under a published
//! identifier with wording in the library's voice), the listing the row is read through
//! (its objective's filter and the whole unfiltered library) and the page size the listing
//! is walked with.
//!
//! This suite lives here, beside the other suites of the assembled emulator, because the
//! owning crate declares its suites in a hand-written `tests/all.rs`, which a fix may not
//! edit; the router's `tests/all/` picks a new suite up with nothing to declare. The
//! session, the ARN form, the page sizes and the paginated walk come from the sibling
//! `controlcatalog_published_asset_library` suite rather than a second copy of them.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::controlcatalog_published_asset_library::{
    catalog_arn, emulator, listed_by_arn, PAGE_SIZES,
};

/// One common control the publication puts under an objective: its published identifier,
/// the name the publication holds for that identifier (`None` when this project does not
/// hold it) and the paragraph it holds for it (`None` when this project does not hold it).
///
/// Source: the Control Catalog's own published common-control library, as a recorded
/// `ListCommonControls` page carries it — the opaque identifier each row's ARN holds, the
/// name published under it, and, where the recording quotes it, the paragraph. Nothing is
/// written here that the publication's own response does not carry: a row whose wording
/// this project does not hold is pinned for MEMBERSHIP only, and still has to carry some
/// name and paragraph, which the tests below require separately.
struct PublishedRow {
    identifier: &'static str,
    name: Option<&'static str>,
    description: Option<&'static str>,
}

/// One objective of the publication and the whole set of common controls published under
/// it.
struct PublishedSet {
    objective: &'static str,
    objective_name: &'static str,
    domain: &'static str,
    domain_name: &'static str,
    rows: &'static [PublishedRow],
}

/// The published identifier of the domain the continuity and recovery objectives belong to.
const BUSINESS_CONTINUITY_AND_RECOVERY: &str = "33mjpzadrlwo1by3c1012ai5i";
/// The published identifier of the domain the asset objective belongs to.
const ASSET_MANAGEMENT: &str = "d4msesd9vvmzmmuvlv06m92uq";

/// The published sets this project holds the identity of.
const PUBLISHED_SETS: &[PublishedSet] = &[
    PublishedSet {
        objective: "3s5p8yvz8hb972himz4wdvag5",
        objective_name: "Crisis and emergency management",
        domain: BUSINESS_CONTINUITY_AND_RECOVERY,
        domain_name: "Business continuity and recovery",
        rows: &[
            PublishedRow {
                identifier: "7s3t061xlrf2pg0ku4uc9ies2",
                name: Some("Emergency planning"),
                description: None,
            },
            PublishedRow {
                identifier: "v4vb6zir7567vnkcna9ioze",
                name: Some("Emergency communications systems"),
                description: None,
            },
            PublishedRow {
                identifier: "djyqf4shcydocdojrlplpu7jj",
                name: Some("Emergency training"),
                description: None,
            },
            PublishedRow {
                identifier: "4jj2lwgcq96fupk1uakercj4k",
                name: None,
                description: None,
            },
            PublishedRow {
                identifier: "f23qb01nmegwilcco67p4dv7k",
                name: None,
                description: None,
            },
        ],
    },
    PublishedSet {
        objective: "8fub2rjbldjmrseky5zqny6b0",
        objective_name: "Disaster recovery",
        domain: BUSINESS_CONTINUITY_AND_RECOVERY,
        domain_name: "Business continuity and recovery",
        rows: &[
            PublishedRow {
                identifier: "44eolncpedpd3w78z60ick63v",
                name: Some("Disaster recovery and planning"),
                description: None,
            },
            PublishedRow {
                identifier: "23cq38u90eg87yoc8ctsc25qv",
                name: Some("High availability architecture"),
                description: None,
            },
            PublishedRow {
                identifier: "dchokxd0zjgz3nmih9mal12jw",
                name: Some("Fault tolerance and redundancy"),
                description: None,
            },
        ],
    },
    PublishedSet {
        objective: "9l3arklghxiyc6ehiknf70gti",
        objective_name: "Business continuity",
        domain: BUSINESS_CONTINUITY_AND_RECOVERY,
        domain_name: "Business continuity and recovery",
        rows: &[
            PublishedRow {
                identifier: "3rcyajov1qp7dmyuxhty4la9z",
                name: Some("Business continuity and planning"),
                description: None,
            },
            PublishedRow {
                identifier: "4ac15bmhrj54hzbgrl8dq36go",
                name: Some("Business impact analysis"),
                description: None,
            },
            PublishedRow {
                identifier: "5nzyjix1vm9734750ghlfxew7",
                name: Some("Backup and recovery procedures"),
                description: None,
            },
        ],
    },
    PublishedSet {
        objective: "ad11p1961s8erra9m185wa1nn",
        objective_name: "Asset inventory management",
        domain: ASSET_MANAGEMENT,
        domain_name: "Asset management",
        rows: &[
            PublishedRow {
                identifier: "1ukpmkewk4i92tjmhsvewi4y7",
                name: Some("Inventory of authorized assets and automated discovery"),
                description: None,
            },
            PublishedRow {
                identifier: "d4s7ik8fgv8082v3x31hifzcc",
                name: Some("Asset inventory reconciliation and audit"),
                description: None,
            },
            PublishedRow {
                identifier: "c0qrxhefhmxkbq22tiejp3enn",
                name: Some("Unauthorized asset management"),
                description: None,
            },
            PublishedRow {
                identifier: "1tejgq26c0djpzgskw31uscm4",
                name: Some("Asset inventory analysis and reporting"),
                description: None,
            },
            PublishedRow {
                identifier: "5u2qgwuw3z1y0lrof60yf6264",
                name: Some("Asset tracking"),
                description: None,
            },
            PublishedRow {
                identifier: "ec1fxlvgtcxlf2nzremqcca7r",
                name: Some("Asset status tracking"),
                description: Some(
                    "Track and monitor asset status, including whether they are \
                     operational, in maintenance, or out of service.",
                ),
            },
            PublishedRow {
                identifier: "eg1hxxu2e77a7w2wv79quwaxl",
                name: Some("Asset ownership"),
                description: Some(
                    "Define asset owners, including who has responsibility for managing \
                     each asset.",
                ),
            },
        ],
    },
];

/// The body that narrows `ListCommonControls` to one objective ARN.
fn objective_filter(objective_arn: &str) -> String {
    format!(r#"{{"CommonControlFilter":{{"Objectives":[{{"Arn":"{objective_arn}"}}]}}}}"#)
}

/// A member of a served row, as a string, or a panic naming the case.
fn member<'a>(row: &'a Value, path: &[&str], case: &str) -> &'a str {
    let mut cursor = row;
    for step in path {
        cursor = &cursor[*step];
    }
    cursor
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: {path:?} is missing or not a string in {row:?}"))
}

/// Walk the whole library, keyed by ARN.
async fn whole_library(
    router: &MultiServiceRouter,
    page_size: Option<u32>,
    case: &str,
) -> BTreeMap<String, Value> {
    listed_by_arn(
        router,
        "/common-controls",
        "CommonControls",
        page_size,
        "{}",
        case,
    )
    .await
}

/// An objective's page holds EXACTLY the common controls published under it — every
/// published identifier, and no identifier the publication does not put there — each
/// carrying its published name and naming the objective and domain that own it, at every
/// page size and identically through the unfiltered library.
#[tokio::test]
async fn every_published_objective_serves_exactly_its_published_common_control_set() {
    let router = emulator();

    for page_size in PAGE_SIZES {
        let library_case = format!("library maxResults={page_size:?}");
        let whole = whole_library(&router, page_size, &library_case).await;
        assert!(
            !whole.is_empty(),
            "case {library_case}: the catalog must publish its common controls"
        );

        for set in PUBLISHED_SETS {
            let objective_arn = catalog_arn("objective", set.objective);
            let domain_arn = catalog_arn("domain", set.domain);
            let case = format!("objective {} maxResults={page_size:?}", set.objective);
            let served = listed_by_arn(
                &router,
                "/common-controls",
                "CommonControls",
                page_size,
                &objective_filter(&objective_arn),
                &case,
            )
            .await;

            let expected: BTreeSet<String> = set
                .rows
                .iter()
                .map(|row| catalog_arn("common-control", row.identifier))
                .collect();
            let actual: BTreeSet<String> = served.keys().cloned().collect();
            assert_eq!(
                actual, expected,
                "case {case}: expected exactly the published common controls {expected:?}, \
                 got {actual:?}"
            );

            for row in set.rows {
                let arn = catalog_arn("common-control", row.identifier);
                let case = format!("{} under {case}", row.identifier);
                let entry = served
                    .get(&arn)
                    .unwrap_or_else(|| panic!("case {case}: {arn} is served, so it resolves"));

                if let Some(name) = row.name {
                    assert_eq!(
                        member(entry, &["Name"], &case),
                        name,
                        "case {case}: expected the published name {name:?}, got {:?}",
                        entry["Name"]
                    );
                }
                if let Some(description) = row.description {
                    assert_eq!(
                        member(entry, &["Description"], &case),
                        description,
                        "case {case}: expected the published paragraph {description:?}, \
                         got {:?}",
                        entry["Description"]
                    );
                }
                assert!(
                    !member(entry, &["Name"], &case).is_empty()
                        && !member(entry, &["Description"], &case).is_empty(),
                    "case {case}: a published common control carries a name and a \
                     paragraph, got {entry:?}"
                );
                assert_eq!(
                    member(entry, &["Objective", "Arn"], &case),
                    objective_arn,
                    "case {case}: expected the objective filtered on, got {:?}",
                    entry["Objective"]
                );
                assert_eq!(
                    member(entry, &["Objective", "Name"], &case),
                    set.objective_name,
                    "case {case}: expected the objective's published name {:?}, got {:?}",
                    set.objective_name,
                    entry["Objective"]
                );
                assert_eq!(
                    member(entry, &["Domain", "Arn"], &case),
                    domain_arn,
                    "case {case}: expected the owning domain {domain_arn}, got {:?}",
                    entry["Domain"]
                );
                assert_eq!(
                    member(entry, &["Domain", "Name"], &case),
                    set.domain_name,
                    "case {case}: expected the domain's published name {:?}, got {:?}",
                    set.domain_name,
                    entry["Domain"]
                );
                assert_eq!(
                    whole.get(&arn),
                    Some(entry),
                    "case {case}: the filtered and the unfiltered listing must report one \
                     record"
                );
            }
        }
    }
}

/// A published name or paragraph is served under the ARN the publication holds it for, and
/// under NO other ARN of the library: a row carrying a neighbour's text would answer the
/// same wording twice while every ARN still resolved.
#[tokio::test]
async fn published_common_control_text_is_served_under_its_own_arn_only() {
    let router = emulator();
    let case = "the published library";
    let whole = whole_library(&router, None, case).await;

    for set in PUBLISHED_SETS {
        for row in set.rows {
            let arn = catalog_arn("common-control", row.identifier);
            let case = format!("common control {}", row.identifier);
            for (member_name, published) in [("Name", row.name), ("Description", row.description)] {
                let Some(published) = published else {
                    continue;
                };
                let carriers: Vec<&String> = whole
                    .iter()
                    .filter(|(_, entry)| {
                        entry.get(member_name).and_then(Value::as_str) == Some(published)
                    })
                    .map(|(served_arn, _)| served_arn)
                    .collect();
                assert_eq!(
                    carriers,
                    vec![&arn],
                    "case {case}: the published {member_name} {published:?} must be served \
                     under {arn} and under no other ARN, got {carriers:?}"
                );
            }
        }
    }
}
