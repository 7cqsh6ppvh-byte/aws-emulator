// SPDX-License-Identifier: CC0-1.0

//! A continuation token is usable only under the FILTER SCOPE that issued it — driven
//! over HTTP through the same router the production emulator serves with (the harness in
//! `tests/all/harness.rs`).
//!
//! The rule under test. A `nextToken` names the position one listing reached, and a
//! listing is the set of items the request SELECTS: the resources it names narrow that
//! set, and so do the filters it applies. Two requests whose filters differ therefore
//! page two different sequences, and a position in one names no position in the other —
//! so a token replayed under other filters is refused with the service's fixed pagination
//! refusal, rather than matched against the other sequence and answered with a page that
//! resumes in the middle of it, silently leaving out every item of it before the match.
//! The other half of the rule: the scope is the filter SET, so a token stays usable when
//! the same selection is spelled differently — a filter's values are OR-joined, which
//! makes their order and a repeat of one of them no part of what is selected.
//!
//! The rows span both paginated listings of this service whose result set a FILTER
//! narrows — `ListDeploymentPatternVersions` over the seeded catalogue and
//! `ListDeployments` over created deployments — and, per listing, the ways two scopes
//! differ: no filter against a filter, one filter set against another, and one filter set
//! against a different spelling of itself.
//!
//! `tests/all/pagination_token_scope.rs` drives the same rule for the RESOURCES a request
//! narrows by; what belongs here is the filter.

use serde_json::{json, Map, Value};
use service_com_amazonaws_launchwizard_launchwizard::state::INVALID_NEXT_TOKEN_MESSAGE;

use crate::deployment_lifecycle::create;
use crate::deployment_update::{error_message, one_pattern_per_workload};
use crate::harness::{one_page, Harness};

/// The HTTP status a refused pagination token carries (`ValidationException`,
/// `errorKind: client`, `httpError: 400`).
const STATUS: u16 = 400;
/// See [`STATUS`].
const CODE: &str = "ValidationException";

/// `maxResults` is `@range(min: 1, max: 100)`, so this is the largest page the shape
/// allows — enough to hold any of the sets below whole.
const WHOLE_SET: usize = 100;

/// The one `DeploymentPatternVersionFilterKey` the model declares.
const UPDATE_FROM_VERSION: &str = "updateFromVersion";
/// A `DeploymentFilterKey` the model declares — the one the `ListDeployments` rows filter
/// by, so a row needs no deployment to reach a particular status first.
const WORKLOAD_NAME: &str = "WORKLOAD_NAME";

/// One listing a request filters, and the request bodies the rows page it with.
struct Filtered {
    path: &'static str,
    items: &'static str,
    /// The scopes a token is replayed across: a label and the request body that selects
    /// it. Every ordered pair of them is a row.
    scopes: Vec<(String, Value)>,
    /// Bodies that spell the SAME selection as `scopes[1]` differently — a token issued
    /// under that scope has to stay usable under each of them.
    respellings: Vec<(String, Value)>,
}

/// `body` with `member` set to `value`.
fn with(body: &Value, member: &str, value: Value) -> Value {
    let mut object = body
        .as_object()
        .expect("a request body is an object")
        .clone();
    object.insert(member.to_string(), value);
    Value::Object(object)
}

/// A scope's request body with the paging members a row drives.
fn request(scope: &Value, page_size: usize, token: Option<&str>) -> Value {
    let mut request: Map<String, Value> = scope
        .as_object()
        .cloned()
        .expect("a paginated request body is an object");
    request.insert("maxResults".to_string(), json!(page_size));
    if let Some(token) = token {
        request.insert("nextToken".to_string(), json!(token));
    }
    Value::Object(request)
}

/// One filter over `values`, under `name`.
fn filter(name: &str, values: &[&str]) -> Value {
    json!([{"name": name, "values": values}])
}

/// The version names one unfiltered page of a pattern reports, newest first.
async fn published(harness: &Harness, case: &str, body: &Value) -> Vec<String> {
    let (items, _) = one_page(
        harness,
        case,
        "/listDeploymentPatternVersions",
        request(body, WHOLE_SET, None),
        "deploymentPatternVersions",
    )
    .await;
    items
        .iter()
        .map(|summary| {
            summary["deploymentPatternVersionName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a version carries no name: {summary}"))
                .to_string()
        })
        .collect()
}

/// The catalogue's version listings: per pattern, one row whose two scopes are no filter
/// against a filter, and one whose two scopes are two different filter sets.
async fn version_listings(harness: &Harness) -> Vec<Filtered> {
    let mut listings = Vec::new();
    for (workload, pattern) in one_pattern_per_workload(harness).await {
        let case = format!("{workload}/{pattern}");
        let base = json!({"workloadName": workload, "deploymentPatternName": pattern});
        let versions = published(harness, &case, &base).await;
        assert!(
            versions.len() >= 3,
            "case {case:?}: a pattern must publish enough versions for two filter scopes to \
             select differently, got {versions:?}"
        );
        // The versions an update can move a deployment onto from the two OLDEST published
        // versions: a filter over either of them selects fewer versions than no filter.
        let oldest = versions[versions.len() - 1].as_str();
        let older = versions[versions.len() - 2].as_str();
        listings.push(Filtered {
            path: "/listDeploymentPatternVersions",
            items: "deploymentPatternVersions",
            scopes: vec![
                (format!("{case} unfiltered"), base.clone()),
                (
                    format!("{case} filtered from {oldest}"),
                    with(&base, "filters", filter(UPDATE_FROM_VERSION, &[oldest])),
                ),
            ],
            // The same filter SET, spelled with one of its values repeated — which changes
            // nothing about what an OR-joined values list selects.
            respellings: vec![(
                format!("{case} filtered from {oldest} twice over"),
                with(
                    &base,
                    "filters",
                    filter(UPDATE_FROM_VERSION, &[oldest, oldest]),
                ),
            )],
        });
        listings.push(Filtered {
            path: "/listDeploymentPatternVersions",
            items: "deploymentPatternVersions",
            scopes: vec![
                (
                    format!("{case} filtered from {oldest} and {older}"),
                    with(
                        &base,
                        "filters",
                        filter(UPDATE_FROM_VERSION, &[oldest, older]),
                    ),
                ),
                (
                    format!("{case} filtered from {older}"),
                    with(&base, "filters", filter(UPDATE_FROM_VERSION, &[older])),
                ),
            ],
            // One filter set spelled with its values in the other order.
            respellings: vec![(
                format!("{case} filtered from {older}, value restated"),
                with(
                    &base,
                    "filters",
                    filter(UPDATE_FROM_VERSION, &[older, older]),
                ),
            )],
        });
    }
    listings
}

/// The deployment listing: deployments created across two workloads, so a `WORKLOAD_NAME`
/// filter selects a strict subset of them.
///
/// Nothing here waits on a deployment's lifecycle — a created deployment is reported by
/// the listing straight away, and no row filters by status.
async fn deployment_listing(harness: &Harness) -> Filtered {
    let pairs = one_pattern_per_workload(harness).await;
    let (first_workload, first_pattern) = pairs
        .first()
        .cloned()
        .expect("the catalogue holds a pattern");
    let (other_workload, other_pattern) = pairs
        .get(1)
        .cloned()
        .expect("the catalogue holds a second workload");
    // Two deployments of one workload and one of another, so the filtered scope holds
    // more than one item (a token is only issued over such a set) and the unfiltered one
    // holds more.
    for (index, (workload, pattern)) in [
        (&first_workload, &first_pattern),
        (&first_workload, &first_pattern),
        (&other_workload, &other_pattern),
    ]
    .into_iter()
    .enumerate()
    {
        let case = format!("{workload}/{pattern}");
        create(
            harness,
            &case,
            workload,
            pattern,
            &format!("filter-scope-{index}"),
        )
        .await;
    }
    let base = json!({});
    Filtered {
        path: "/listDeployments",
        items: "deployments",
        scopes: vec![
            ("deployments unfiltered".to_string(), base.clone()),
            (
                format!("deployments of {first_workload}"),
                with(&base, "filters", filter(WORKLOAD_NAME, &[&first_workload])),
            ),
        ],
        respellings: vec![(
            format!("deployments of {first_workload}, value restated"),
            with(
                &base,
                "filters",
                filter(WORKLOAD_NAME, &[&first_workload, &first_workload]),
            ),
        )],
    }
}

/// Every filtered listing this suite drives, with the deployment listing's rows created.
async fn filtered_listings(harness: &Harness) -> Vec<Filtered> {
    let mut listings = version_listings(harness).await;
    listings.push(deployment_listing(harness).await);
    listings
}

/// The first page of one scope at a page size of one, and the token it handed back.
async fn first_page(harness: &Harness, case: &str, listing: &Filtered, scope: &Value) -> String {
    let (_, token) = one_page(
        harness,
        case,
        listing.path,
        request(scope, 1, None),
        listing.items,
    )
    .await;
    token.unwrap_or_else(|| panic!("case {case:?}: a set longer than one page must hand back a token"))
}

/// The whole of one scope's set, which the rows say which item a token must resume after
/// out of.
async fn whole_set(harness: &Harness, case: &str, listing: &Filtered, scope: &Value) -> Vec<Value> {
    let (whole, _) = one_page(
        harness,
        case,
        listing.path,
        request(scope, WHOLE_SET, None),
        listing.items,
    )
    .await;
    assert!(
        whole.len() >= 2,
        "case {case:?}: a token is only issued over a set of more than one item, got {}",
        whole.len()
    );
    whole
}

#[tokio::test]
async fn a_token_is_refused_under_a_filter_scope_other_than_the_one_that_issued_it() {
    let harness = Harness::new();
    for listing in &filtered_listings(&harness).await {
        for (index, (issuer_label, issuer)) in listing.scopes.iter().enumerate() {
            let case = format!("{} {issuer_label}", listing.path);
            let whole = whole_set(&harness, &case, listing, issuer).await;
            let token = first_page(&harness, &case, listing, issuer).await;

            // The scope that issued it accepts it, resuming at the very next item.
            let resumed = format!("{case} resumed in its own scope");
            let (second, _) = one_page(
                &harness,
                &resumed,
                listing.path,
                request(issuer, 1, Some(&token)),
                listing.items,
            )
            .await;
            assert_eq!(
                second,
                whole[1..2].to_vec(),
                "case {resumed:?}: expected the item after the one the page ended on, got \
                 {second:?}"
            );

            for (other_index, (other_label, other)) in listing.scopes.iter().enumerate() {
                if other_index == index {
                    continue;
                }
                let case = format!(
                    "{}: a token issued for {issuer_label} replayed on {other_label}",
                    listing.path
                );
                let body = harness
                    .refused(
                        &case,
                        listing.path,
                        request(other, 1, Some(&token)),
                        STATUS,
                        CODE,
                    )
                    .await;
                let message = error_message(&body);
                assert_eq!(
                    message, INVALID_NEXT_TOKEN_MESSAGE,
                    "case {case:?}: expected the fixed pagination refusal, got {message:?}"
                );
                assert!(
                    !message.contains(token.as_str()),
                    "case {case:?}: the refusal echoes the rejected token, got {message:?}"
                );
                assert!(
                    body.get(listing.items).is_none(),
                    "case {case:?}: a refused request must report no items, got {body}"
                );

                // Nothing of the other scope's set was skipped: its own first page still
                // starts at its own first item.
                let (other_first, _) = one_page(
                    &harness,
                    &case,
                    listing.path,
                    request(other, 1, None),
                    listing.items,
                )
                .await;
                let other_whole = whole_set(&harness, &case, listing, other).await;
                assert_eq!(
                    other_first,
                    other_whole[..1].to_vec(),
                    "case {case:?}: the other scope must still page from its first item, got \
                     {other_first:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_token_stays_usable_when_the_same_filter_set_is_spelled_differently() {
    let harness = Harness::new();
    for listing in &filtered_listings(&harness).await {
        let (issuer_label, issuer) = listing
            .scopes
            .get(1)
            .expect("a filtered scope issues the token");
        let case = format!("{} {issuer_label}", listing.path);
        let whole = whole_set(&harness, &case, listing, issuer).await;
        let token = first_page(&harness, &case, listing, issuer).await;
        for (label, respelling) in &listing.respellings {
            let case = format!("{}: the token replayed on {label}", listing.path);
            let (page, _) = one_page(
                &harness,
                &case,
                listing.path,
                request(respelling, 1, Some(&token)),
                listing.items,
            )
            .await;
            assert_eq!(
                page,
                whole[1..2].to_vec(),
                "case {case:?}: one selection spelled two ways is one listing, so the token must \
                 resume after the item the page ended on, got {page:?}"
            );
        }
    }
}
