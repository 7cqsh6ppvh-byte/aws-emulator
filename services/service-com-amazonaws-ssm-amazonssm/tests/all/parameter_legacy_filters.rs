// SPDX-License-Identifier: CC0-1.0

//! What the DEPRECATED `Filters` member of `DescribeParameters` narrows by.
//!
//! RULE under test: **the deprecated `Filters` member carries no `Option`, so the
//! comparison is fixed by the key it names — a `Name` entry selects every parameter whose
//! name BEGINS WITH one of its values, while a `Type` or `KeyId` entry compares the whole
//! held value — and a request carrying both members is served the parameters satisfying
//! every entry of both.** A name is a hierarchy, so a caller narrowing a tree of parameters
//! through this member supplies the head of the names it wants; a parameter's type and the
//! KMS key it names are single attribute values, so a value that merely begins with one of
//! them (`String` against a `StringList` parameter) names a different value rather than a
//! narrower one. The modelled shapes state no comparison for this member at all, so the
//! prefix half is RECORDED behaviour (corpus `simparity-wire-aws-v1`, fixture
//! `ssm-describe-parameters-filters-maxresults-and-pagination`): a describe filtered by one
//! `Name` entry is served every parameter under the hierarchy that value names, and an
//! emulator comparing it whole answers an empty page for a Parameter Store that holds them.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router — through the crate's one test harness (`all/parameter_store.rs`).
//! Every read follows the writes that created the parameters, so a page that is not
//! computed from persisted state cannot pass.
//!
//! The first suite is a table whose rows differ along what the rule generalises over: the
//! filter key, how many values the entry carries, how much of a name a value spells (a
//! whole name, a hierarchy level, the head of a level, the separator alone), which member
//! carries the entry, and whether a `ParameterFilters` entry narrows beside it. The second
//! suite pages one such filtered listing, so the prefix selection and the page cut are
//! exercised together.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, router};

/// One parameter the suites below write.
struct Seeded {
    /// The name as the put writes it, which is the name every read reports.
    name: &'static str,
    /// A `ParameterType` value.
    type_: &'static str,
}

/// The store every case is cut from: two hierarchies under one prefix, a third hierarchy
/// whose first level merely BEGINS with that prefix, a top-level name, and both plaintext
/// parameter types — written in an order that is not their name order.
const SEEDED: &[Seeded] = &[
    Seeded { name: "/Legacy/web/port", type_: "String" },
    Seeded { name: "/Legacy/db/user", type_: "StringList" },
    Seeded { name: "/Legacy/alpha", type_: "String" },
    Seeded { name: "/LegacyOther/one", type_: "String" },
    Seeded { name: "Legacy-top", type_: "String" },
    Seeded { name: "/Legacy/db/password", type_: "String" },
];

/// Every seeded parameter in the order a listing reports it: ascending canonical name (the
/// name without its leading separator, which is how the store is keyed), so `Legacy-top`
/// leads — `-` sorts before the `/` separator — while each is reported under the name its
/// put wrote.
const EVERY_NAME: &[&str] = &[
    "Legacy-top",
    "/Legacy/alpha",
    "/Legacy/db/password",
    "/Legacy/db/user",
    "/Legacy/web/port",
    "/LegacyOther/one",
];

/// The deprecated `Filters` member narrows by the attribute its key names, under the
/// comparison that key fixes: a `Name` entry by name prefix, a `Type` entry by whole value.
#[tokio::test]
async fn the_deprecated_filters_member_selects_names_by_prefix() {
    let router = router();
    seed(&router).await;

    // (case, the filter members of the request, the names the filtered listing holds, in
    // listing order)
    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        ("no filter at all", json!({}), EVERY_NAME.to_vec()),
        (
            "a Name entry spelling one hierarchy level",
            json!({ "Filters": [{ "Key": "Name", "Values": ["/Legacy/db"] }] }),
            vec!["/Legacy/db/password", "/Legacy/db/user"],
        ),
        (
            "a Name entry spelling the common prefix, which reaches every level under it",
            json!({ "Filters": [{ "Key": "Name", "Values": ["/Legacy/"] }] }),
            vec![
                "/Legacy/alpha",
                "/Legacy/db/password",
                "/Legacy/db/user",
                "/Legacy/web/port",
            ],
        ),
        (
            "a Name entry spelling the head of a level, which is a prefix and not a level",
            json!({ "Filters": [{ "Key": "Name", "Values": ["/Legacy"] }] }),
            EVERY_NAME.to_vec(),
        ),
        (
            "a Name entry spelling a whole name, which that name begins with",
            json!({ "Filters": [{ "Key": "Name", "Values": ["/Legacy/alpha"] }] }),
            vec!["/Legacy/alpha"],
        ),
        (
            "a Name entry spelled without the leading separator, which is the same name",
            json!({ "Filters": [{ "Key": "Name", "Values": ["Legacy/db"] }] }),
            vec!["/Legacy/db/password", "/Legacy/db/user"],
        ),
        (
            "a Name entry spelling the separator alone, which every name is under",
            json!({ "Filters": [{ "Key": "Name", "Values": ["/"] }] }),
            EVERY_NAME.to_vec(),
        ),
        (
            "a Name entry carrying two values, which selects what either reaches",
            json!({ "Filters": [{ "Key": "Name", "Values": ["/Legacy/web", "Legacy-top"] }] }),
            vec!["Legacy-top", "/Legacy/web/port"],
        ),
        (
            "a Name entry nothing begins with",
            json!({ "Filters": [{ "Key": "Name", "Values": ["/NothingHere"] }] }),
            vec![],
        ),
        (
            "a Type entry, which compares the whole value rather than a prefix",
            json!({ "Filters": [{ "Key": "Type", "Values": ["StringList"] }] }),
            vec!["/Legacy/db/user"],
        ),
        (
            "a Type entry whose value is the head of another type's value",
            json!({ "Filters": [{ "Key": "Type", "Values": ["String"] }] }),
            vec![
                "Legacy-top",
                "/Legacy/alpha",
                "/Legacy/db/password",
                "/Legacy/web/port",
                "/LegacyOther/one",
            ],
        ),
        (
            "a Name entry and a Type entry, which narrow together",
            json!({
                "Filters": [
                    { "Key": "Name", "Values": ["/Legacy/db"] },
                    { "Key": "Type", "Values": ["String"] },
                ],
            }),
            vec!["/Legacy/db/password"],
        ),
        (
            "a deprecated entry beside a ParameterFilters entry",
            json!({
                "Filters": [{ "Key": "Name", "Values": ["/Legacy/"] }],
                "ParameterFilters": [{ "Key": "Name", "Option": "Contains", "Values": ["/db/"] }],
            }),
            vec!["/Legacy/db/password", "/Legacy/db/user"],
        ),
        (
            "a ParameterFilters Name entry naming no option, which compares the whole name",
            json!({ "ParameterFilters": [{ "Key": "Name", "Values": ["/Legacy/db"] }] }),
            vec![],
        ),
    ];

    for (case, body, expected) in cases {
        let (status, listing) = call(&router, "DescribeParameters", &body).await;
        assert_eq!(
            (status, reported_names(&listing)),
            (200, owned(&expected)),
            "case {case:?}: expected the filtered listing {expected:?}, got {status} {listing}"
        );
    }
}

/// A filtered listing of the deprecated member pages like any other: each page carries the
/// next slice of the entries the prefix selects, and the page fetched with the token the
/// previous one handed out continues strictly after that page's last entry.
#[tokio::test]
async fn a_prefix_filtered_listing_pages_through_every_entry_it_selects() {
    let router = router();
    seed(&router).await;

    let expected = vec![
        "/Legacy/alpha",
        "/Legacy/db/password",
        "/Legacy/db/user",
        "/Legacy/web/port",
    ];
    for page_size in [1, 2, 3, expected.len() as i64, expected.len() as i64 + 1] {
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // One request per page, plus one: a token that never advanced would loop.
        for page_number in 0..=expected.len() + 1 {
            let mut body = json!({
                "Filters": [{ "Key": "Name", "Values": ["/Legacy/"] }],
                "MaxResults": page_size,
            });
            if let Some(token) = &token {
                body["NextToken"] = json!(token);
            }
            let (status, page) = call(&router, "DescribeParameters", &body).await;
            assert_eq!(
                status, 200,
                "case page size {page_size}: page {page_number} must be served, got \
                 {status} {page}"
            );
            let names = reported_names(&page);
            assert!(
                names.len() as i64 <= page_size,
                "case page size {page_size}: page {page_number} carries at most \
                 {page_size} entries, got {names:?}"
            );
            walked.extend(names);
            match page["NextToken"].as_str() {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
        }
        assert_eq!(
            walked,
            owned(&expected),
            "case page size {page_size}: paging must walk every entry the prefix selects, \
             got {walked:?}"
        );
    }
}

/// The `Name` of every entry a page reported, in the order it reported them.
fn reported_names(page: &Value) -> Vec<String> {
    page["Parameters"]
        .as_array()
        .unwrap_or_else(|| panic!("a served page carries a Parameters list, got {page}"))
        .iter()
        .map(|entry| {
            entry["Name"]
                .as_str()
                .unwrap_or_else(|| panic!("every entry carries a Name, got {entry}"))
                .to_string()
        })
        .collect()
}

/// `expected` as owned strings, to compare against what a page reported.
fn owned(expected: &[&str]) -> Vec<String> {
    expected.iter().map(|name| (*name).to_string()).collect()
}

/// Write the parameters of [`SEEDED`], in the order it holds them.
async fn seed(router: &MultiServiceRouter) {
    for seeded in SEEDED {
        let body = json!({
            "Name": seeded.name,
            "Type": seeded.type_,
            "Value": "seeded",
        });
        let (status, written) = call(router, "PutParameter", &body).await;
        assert_eq!(
            status, 200,
            "expected {body} to be written, got {status} {written}"
        );
    }
}
