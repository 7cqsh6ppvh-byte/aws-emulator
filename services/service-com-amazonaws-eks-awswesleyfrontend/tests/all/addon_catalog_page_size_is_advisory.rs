// SPDX-License-Identifier: CC0-1.0

//! The add-on version catalog's page members are ADVISORY, whatever the request's
//! filters select.
//!
//! RULE under test: **a listing that never pages applies no bound to its page members —
//! it answers every `maxResults`, inside the range its model shape prints and outside it
//! at either end, and every `nextToken`, with the COMPLETE selection the request's
//! filters name and no `nextToken` of its own.** A page member can only narrow an answer
//! that has a page after the first; where there is none, it names no page to cut, so it
//! is neither a bound to refuse a request by nor a count to truncate by.
//!
//! `tests/all/addon_versions.rs` holds the UNFILTERED catalog to that rule, and
//! `tests/all/listing_page_size_contract.rs` says which listings of this service are in
//! the other half of it (the ones that DO page, which refuse a page size outside their
//! published bounds). What this suite adds is the other axis: the answer is independent of
//! the page members for EVERY selection the catalog can be asked for, so the rows below
//! are the cross product of which filter member narrows the listing (none, each of the
//! owner, publisher, type, name and Kubernetes-version members, two members together, and
//! a name the catalog does not publish at all, which selects nothing) and what the request
//! asks for the page (the published minimum, a size between the bounds, the documented
//! maximum, one past it, far past it, the largest a page size can be spelled as, one below
//! the minimum, a negative one, a token this service never minted, and a token beside an
//! out-of-range size).
//!
//! Nothing here hard-codes the catalog's contents: the add-on name, type, publisher and
//! Kubernetes version each filter row uses are read out of the catalog itself, so the rows
//! keep asserting the rule as the published tables grow.

use service_com_amazonaws_eks_awswesleyfrontend::state::{
    ADDON_OWNER_AWS, ADDON_OWNER_MARKETPLACE, MAX_LIST_MAX_RESULTS, MIN_LIST_MAX_RESULTS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::addon_versions::{
    addons, compatibilities_of, describe_addon_versions, string_member, versions_of,
};
use crate::wire::emulator;

/// A name the published catalog does not carry, so the selection it names is EMPTY — an
/// add-on name that matches nothing is an empty listing rather than an error, and the page
/// members have to leave that answer alone too.
const UNPUBLISHED_ADDON_NAME: &str = "no-such-add-on-in-this-catalog";

/// A page token this service never minted, in the form a client that kept a stale one
/// would send it.
const FOREIGN_TOKEN: &str = "not-a-token-this-service-minted";

/// What a request can ask for the PAGE: a case name and the query members that ask it.
///
/// The sizes span the published range and both sides of it: the two bounds the member's
/// documentation prints ("This value can be between 1 and 100"), a size between them, one
/// past the maximum, far past it, the largest value an integer page size can be spelled
/// as, one below the minimum and a negative size. The last two rows are the token member,
/// alone and beside an out-of-range size.
fn page_requests() -> Vec<(String, String)> {
    let mut requests: Vec<(String, String)> = [
        ("the published minimum", MIN_LIST_MAX_RESULTS),
        ("a page size between the bounds", 2),
        ("the documented maximum", MAX_LIST_MAX_RESULTS),
        ("one past the documented maximum", MAX_LIST_MAX_RESULTS + 1),
        ("far past the documented maximum", 10 * MAX_LIST_MAX_RESULTS),
        (
            "the largest page size an integer member spells",
            i64::from(i32::MAX),
        ),
        ("one below the documented minimum", MIN_LIST_MAX_RESULTS - 1),
        ("a negative page size", -MIN_LIST_MAX_RESULTS),
    ]
    .into_iter()
    .map(|(case, page_size)| {
        (
            format!("{case} (maxResults={page_size})"),
            format!("maxResults={page_size}"),
        )
    })
    .collect();

    requests.push((
        "a token this service never minted".to_string(),
        format!("nextToken={FOREIGN_TOKEN}"),
    ));
    requests.push((
        "a token beside a page size past the documented maximum".to_string(),
        format!(
            "nextToken={FOREIGN_TOKEN}&maxResults={}",
            MAX_LIST_MAX_RESULTS + 1
        ),
    ));
    requests
}

/// Which selections of the catalog the rule is asserted over: a case name and the filter
/// members that select it, every value read out of the catalog itself.
async fn filter_selections(router: &MultiServiceRouter) -> Vec<(String, String)> {
    let whole = describe_addon_versions(router, "").await;
    assert_eq!(
        whole.status, 200,
        "setup DescribeAddonVersions with no members at all: expected HTTP 200, got {whole:?}"
    );
    let catalog = addons(&whole);
    let first = catalog.first().unwrap_or_else(|| {
        panic!(
            "setup: the catalog must publish at least one add-on, got {:?}",
            whole.body
        )
    });

    let addon_name = string_member(first, "addonName");
    let addon_type = string_member(first, "type");
    let publisher = string_member(first, "publisher");
    let build = versions_of(first)
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("setup: the add-on {addon_name:?} must publish a build"));
    let kubernetes_version = compatibilities_of(&build)
        .first()
        .map(|compatibility| string_member(compatibility, "clusterVersion"))
        .unwrap_or_else(|| {
            panic!("setup: a published build must report a compatibility, got {build:?}")
        });

    vec![
        ("no filter at all".to_string(), String::new()),
        (
            "one owner".to_string(),
            format!("owners={ADDON_OWNER_AWS}"),
        ),
        (
            "the Marketplace owner".to_string(),
            format!("owners={ADDON_OWNER_MARKETPLACE}"),
        ),
        (
            "one publisher".to_string(),
            format!("publishers={publisher}"),
        ),
        ("one type".to_string(), format!("types={addon_type}")),
        (
            "one add-on by name".to_string(),
            format!("addonName={addon_name}"),
        ),
        (
            "one Kubernetes version".to_string(),
            format!("kubernetesVersion={kubernetes_version}"),
        ),
        (
            "an owner and a Kubernetes version together".to_string(),
            format!("owners={ADDON_OWNER_AWS}&kubernetesVersion={kubernetes_version}"),
        ),
        (
            "a name the catalog does not publish".to_string(),
            format!("addonName={UNPUBLISHED_ADDON_NAME}"),
        ),
    ]
}

/// Join a selection's filter members with what a request asks for the page.
fn query(filter: &str, page: &str) -> String {
    if filter.is_empty() {
        page.to_string()
    } else {
        format!("{filter}&{page}")
    }
}

#[tokio::test]
async fn every_selection_is_served_whole_whatever_the_page_members_ask_for() {
    let router = emulator();

    for (selection, filter) in filter_selections(&router).await {
        // The same selection asked for with NO page member at all is what every row of
        // this selection is held to: the page members are the only difference between the
        // requests, so they are the only thing an unequal answer could come from.
        let baseline = describe_addon_versions(&router, &filter).await;
        assert_eq!(
            baseline.status, 200,
            "case {selection:?} with no page member: expected HTTP 200, got {baseline:?}"
        );
        let whole = baseline.body["addons"].clone();

        for (page, members) in page_requests() {
            let case = format!("{selection} asking for {page}");
            let answer = describe_addon_versions(&router, &query(&filter, &members)).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: a listing with no page after the first applies no bound to \
                 its page members, so expected HTTP 200, got {answer:?}"
            );
            assert_eq!(
                answer.body["addons"], whole,
                "case {case:?}: expected the whole selection {whole:?}, got {:?}",
                answer.body["addons"]
            );
            assert!(
                answer
                    .body
                    .get("nextToken")
                    .is_none_or(serde_json::Value::is_null),
                "case {case:?}: expected no nextToken, got {:?}",
                answer.body.get("nextToken")
            );
        }
    }
}

#[tokio::test]
async fn the_rows_select_different_listings() {
    let router = emulator();

    // What makes the rule's rows rows: the filter members really do narrow the catalog, so
    // the invariance asserted above is over DIFFERENT listings and not over one answer
    // served to every request. A name the catalog publishes selects that add-on alone, and
    // a name it does not publish selects nothing.
    let whole = addons(&describe_addon_versions(&router, "").await);
    let first = whole
        .first()
        .unwrap_or_else(|| panic!("setup: the catalog must publish at least one add-on"));
    let addon_name = string_member(first, "addonName");

    let by_name = describe_addon_versions(&router, &format!("addonName={addon_name}")).await;
    assert_eq!(
        addons(&by_name)
            .iter()
            .map(|addon| string_member(addon, "addonName"))
            .collect::<Vec<_>>(),
        vec![addon_name.clone()],
        "case \"one add-on by name\": expected the one add-on named, got {:?}",
        by_name.body["addons"]
    );

    let unpublished =
        describe_addon_versions(&router, &format!("addonName={UNPUBLISHED_ADDON_NAME}")).await;
    assert_eq!(
        unpublished.status, 200,
        "case \"a name the catalog does not publish\": expected HTTP 200, got {unpublished:?}"
    );
    assert!(
        addons(&unpublished).is_empty(),
        "case \"a name the catalog does not publish\": expected an empty listing, got {:?}",
        unpublished.body["addons"]
    );
}
