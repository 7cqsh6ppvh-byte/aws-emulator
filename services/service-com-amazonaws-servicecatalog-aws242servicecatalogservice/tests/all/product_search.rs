// SPDX-License-Identifier: CC0-1.0

//! `SearchProducts` — the END-USER search over a catalog — over the wire as awsJson1_1
//! requests through the same `MultiServiceRouter` the production emulator mounts.
//!
//! The rule under test: a product search reports the product view of every stored product
//! the calling principal reaches through a LAUNCH PATH, narrowed by the `Filters` map
//! (values under one key widen, two keys narrow), ordered by `SortBy`/`SortOrder`, cut
//! into pages by `PageSize`/`PageToken`, and described by aggregations over the WHOLE
//! matched result rather than over one page.
//!
//! Each suite drives a table whose rows differ along what the rule generalises over — the
//! filter key, the number of values under one key, the number of keys, the sort field and
//! its order, the page size — and every assertion is about STORED state: the products are
//! read back through the end-user read of one product (`DescribeProduct`), so a search
//! cannot report a view that read does not.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_portfolio, emulator, error_code, grant_principal_on_portfolio,
    harness_principal_arn, message, seed_launch_path,
};

/// How long a poll keeps looking for a condition the emulator's clock owes before it
/// gives up. Generous: it bounds nothing this suite asserts, only how long a wait may
/// take on a loaded host.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Create one product whose searchable attributes this suite varies, and answer the id
/// the service minted.
///
/// The shared seeder (`harness::create_product_of_type`) fixes the owner and carries
/// neither a description nor a distributor, and those are exactly the attributes a search
/// selects and aggregates on — so this suite spells the create that varies them, and
/// nothing else.
#[allow(clippy::too_many_arguments)]
async fn create_searchable_product(
    router: &MultiServiceRouter,
    name: &str,
    owner: &str,
    description: &str,
    distributor: Option<&str>,
    product_type: &str,
    token: &str,
) -> String {
    // The first version's `Type` is the `ProvisioningArtifactType` of the product type:
    // the two enums share every name but `MARKETPLACE`'s
    // (`smithy_query query="shape" shape="ProvisioningArtifactType"`).
    let artifact_type = match product_type {
        "MARKETPLACE" => "MARKETPLACE_AMI",
        shared => shared,
    };
    let mut request = json!({
        "Name": name,
        "Owner": owner,
        "Description": description,
        "ProductType": product_type,
        "ProvisioningArtifactParameters": {
            "Name": "v1",
            "Type": artifact_type,
            // The accepted `Info` keys are the model's own:
            // `ProvisioningArtifactProperties$Info` documents
            // "Keys accepted: [ LoadTemplateFromURL, ImportFromPhysicalId ]".
            "Info": {"LoadTemplateFromURL": "https://example.invalid/template.json"},
        },
        "IdempotencyToken": token,
    });
    if let Some(distributor) = distributor {
        request["Distributor"] = Value::String(distributor.to_string());
    }
    let (status, created) = call(router, "CreateProduct", &request).await;
    assert_eq!(
        status, 200,
        "CreateProduct {name:?}: expected 200, got {status} with {created}"
    );
    created["ProductViewDetail"]["ProductViewSummary"]["ProductId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateProduct {name:?}: no ProductId in {created}"))
        .to_string()
}

/// The catalog every suite in this file searches: three products an end user can reach,
/// and two it cannot.
struct Catalog {
    /// The portfolio that grants this caller access.
    portfolio_id: String,
    /// `alpha-database`, owner `data-team`, distributor `acme-corp`.
    database: String,
    /// `beta-queue`, owner `platform-team`, distributor `acme-corp`, a MARKETPLACE
    /// product.
    queue: String,
    /// `gamma-analytics`, owner `data-team`, no distributor, a Terraform product whose
    /// DESCRIPTION carries the word a search for `alpha` finds.
    analytics: String,
    /// A product no portfolio carries, so no launch path reaches it.
    unportfolioed: String,
    /// A product a portfolio carries that grants this caller nothing, so no launch path
    /// reaches it either.
    ungranted: String,
}

impl Catalog {
    /// The products this caller can reach, which is what an unfiltered search reports.
    fn in_view(&self) -> BTreeSet<String> {
        BTreeSet::from([
            self.database.clone(),
            self.queue.clone(),
            self.analytics.clone(),
        ])
    }
}

/// Seed the catalog [`Catalog`] describes.
async fn seed_catalog(router: &MultiServiceRouter) -> Catalog {
    let portfolio_id = create_portfolio(router, "search-portfolio", "acme", &[], "tok-sp-port").await;
    let database = create_searchable_product(
        router,
        "alpha-database",
        "data-team",
        "a managed relational store",
        Some("acme-corp"),
        "CLOUD_FORMATION_TEMPLATE",
        "tok-sp-db",
    )
    .await;
    let queue = create_searchable_product(
        router,
        "beta-queue",
        "platform-team",
        "a managed queue",
        Some("acme-corp"),
        "MARKETPLACE",
        "tok-sp-queue",
    )
    .await;
    let analytics = create_searchable_product(
        router,
        "gamma-analytics",
        "data-team",
        "charts over the ALPHA metrics",
        None,
        "TERRAFORM_OPEN_SOURCE",
        "tok-sp-analytics",
    )
    .await;
    for product_id in [&database, &queue, &analytics] {
        seed_launch_path(router, product_id, &portfolio_id).await;
    }

    // Out of view two ways: a product no portfolio carries, and a product in a portfolio
    // that grants this caller nothing. Both halves of a launch path are needed, so either
    // one missing keeps the product out of the end-user search.
    let unportfolioed = create_searchable_product(
        router,
        "delta-unlisted",
        "data-team",
        "a managed relational store",
        Some("acme-corp"),
        "CLOUD_FORMATION_TEMPLATE",
        "tok-sp-unlisted",
    )
    .await;
    let ungranted = create_searchable_product(
        router,
        "epsilon-ungranted",
        "data-team",
        "a managed relational store",
        Some("acme-corp"),
        "CLOUD_FORMATION_TEMPLATE",
        "tok-sp-ungranted",
    )
    .await;
    let closed_portfolio =
        create_portfolio(router, "closed-portfolio", "acme", &[], "tok-sp-closed").await;
    let (status, body) = call(
        router,
        "AssociateProductWithPortfolio",
        &json!({"ProductId": ungranted, "PortfolioId": closed_portfolio}),
    )
    .await;
    assert_eq!(
        status, 200,
        "AssociateProductWithPortfolio({ungranted}, {closed_portfolio}): expected 200, got \
         {status} with {body}"
    );

    Catalog {
        portfolio_id,
        database,
        queue,
        analytics,
        unportfolioed,
        ungranted,
    }
}

/// Run one search and answer its body, asserting it succeeded.
async fn search(router: &MultiServiceRouter, case: &str, request: &Value) -> Value {
    let (status, found) = call(router, "SearchProducts", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: SearchProducts expected 200, got {status} with {found}"
    );
    found
}

/// The product ids a search reported, in the order it reported them.
fn reported_ids(case: &str, body: &Value) -> Vec<String> {
    body["ProductViewSummaries"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no ProductViewSummaries list in {body}"))
        .iter()
        .map(|summary| {
            summary["ProductId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a summary with no ProductId: {summary}"))
                .to_string()
        })
        .collect()
}

/// The names a search reported, in the order it reported them.
fn reported_names(case: &str, body: &Value) -> Vec<String> {
    body["ProductViewSummaries"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no ProductViewSummaries list in {body}"))
        .iter()
        .map(|summary| {
            summary["Name"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a summary with no Name: {summary}"))
                .to_string()
        })
        .collect()
}

/// One aggregation of a search, as a value -> count map.
fn aggregation(case: &str, body: &Value, aggregation_type: &str) -> BTreeMap<String, i64> {
    let values = body["ProductViewAggregations"][aggregation_type]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: no {aggregation_type} aggregation in {body}")
        });
    values
        .iter()
        .map(|pair| {
            let value = pair["Value"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: an aggregation with no Value: {pair}"))
                .to_string();
            let count = pair["ApproximateCount"].as_i64().unwrap_or_else(|| {
                panic!("case {case:?}: an aggregation with no ApproximateCount: {pair}")
            });
            (value, count)
        })
        .collect()
}

/// RULE: a search reports the product view of every product the caller reaches through a
/// launch path, and nothing else — and the view it reports is the one the end-user read of
/// that product reports.
#[tokio::test]
async fn a_search_reports_the_products_a_launch_path_reaches() {
    let router = emulator();
    let catalog = seed_catalog(&router).await;

    let found = search(&router, "an unfiltered search", &json!({})).await;
    let reported: BTreeSet<String> = reported_ids("an unfiltered search", &found)
        .into_iter()
        .collect();
    assert_eq!(
        reported,
        catalog.in_view(),
        "case \"an unfiltered search\": expected the products on a launch path, got {found}"
    );
    for (case, out_of_view) in [
        ("a product no portfolio carries", &catalog.unportfolioed),
        ("a product in a portfolio granting nothing", &catalog.ungranted),
    ] {
        assert!(
            !reported.contains(out_of_view),
            "case {case:?}: expected {out_of_view} out of the end-user search, got {reported:?}"
        );
    }

    // The search reports the very view the end-user read of that one product reports: one
    // product, one view, whichever operation reads it.
    for (case, product_id) in [
        ("the database product", &catalog.database),
        ("the queue product", &catalog.queue),
        ("the analytics product", &catalog.analytics),
    ] {
        let (status, described) = call(&router, "DescribeProduct", &json!({"Id": product_id})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeProduct expected 200, got {status} with {described}"
        );
        let searched = found["ProductViewSummaries"]
            .as_array()
            .expect("the search reported a list")
            .iter()
            .find(|summary| summary["ProductId"].as_str() == Some(product_id.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: {product_id} is missing from {found}"));
        assert_eq!(
            searched, &described["ProductViewSummary"],
            "case {case:?}: the search must report the stored product view, got {searched}"
        );
    }

    // The grant is what brings a product into the search: with the ungranted portfolio
    // opened to this caller, the same search reports it.
    let closed_portfolio_product = catalog.ungranted.clone();
    let (status, listed) = call(
        &router,
        "ListPortfoliosForProduct",
        &json!({"ProductId": closed_portfolio_product}),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListPortfoliosForProduct: expected 200, got {status} with {listed}"
    );
    let closed_portfolio = listed["PortfolioDetails"][0]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("the product must sit in one portfolio: {listed}"))
        .to_string();
    grant_principal_on_portfolio(&router, &closed_portfolio, &harness_principal_arn(), "IAM").await;
    let found = search(&router, "after the grant", &json!({})).await;
    let reported: BTreeSet<String> = reported_ids("after the grant", &found).into_iter().collect();
    let mut expected = catalog.in_view();
    expected.insert(closed_portfolio_product.clone());
    assert_eq!(
        reported, expected,
        "case \"after the grant\": the granted product must come into view, got {found}"
    );

    // And the product in no portfolio at all is still out of view: the grant above was
    // about one portfolio, not about the catalog.
    assert!(
        !reported.contains(&catalog.unportfolioed),
        "case \"after the grant\": a product no portfolio carries stays out of view, got \
         {reported:?}"
    );
}

/// Copy `source_product_id`, into the product `into` names or into a product of its own
/// named `target_name`, and answer the product it copied into — polling for the CONDITION
/// the clock owes rather than waiting a fixed time.
///
/// A copy is how a product comes to exist with a SOURCE (what the `SourceProductId` filter
/// selects on) and how one comes to carry more than one version (what `VersionCount`
/// orders by), so both suites that need either drive this.
async fn copy_product(
    router: &MultiServiceRouter,
    source_product_id: &str,
    into: Option<&str>,
    target_name: &str,
    token: &str,
) -> String {
    let (status, described) = call(
        router,
        "DescribeProductAsAdmin",
        &json!({"Id": source_product_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeProductAsAdmin({source_product_id}): expected 200, got {status} with {described}"
    );
    let source_arn = described["ProductViewDetail"]["ProductARN"]
        .as_str()
        .unwrap_or_else(|| panic!("the stored product {source_product_id} has no ARN: {described}"))
        .to_string();
    let mut request = json!({
        "SourceProductArn": source_arn,
        "IdempotencyToken": token,
    });
    match into {
        Some(target) => request["TargetProductId"] = Value::String(target.to_string()),
        None => request["TargetProductName"] = Value::String(target_name.to_string()),
    }
    let (status, copied) = call(router, "CopyProduct", &request).await;
    assert_eq!(
        status, 200,
        "CopyProduct({source_product_id}): expected 200, got {status} with {copied}"
    );
    let copy_token = copied["CopyProductToken"]
        .as_str()
        .unwrap_or_else(|| panic!("CopyProduct({source_product_id}): no token in {copied}"))
        .to_string();
    let started = Instant::now();
    loop {
        let (status, reported) = call(
            router,
            "DescribeCopyProductStatus",
            &json!({"CopyProductToken": copy_token}),
        )
        .await;
        assert_eq!(
            status, 200,
            "DescribeCopyProductStatus: expected 200, got {status} with {reported}"
        );
        let copy_status = reported["CopyProductStatus"].as_str().unwrap_or_default();
        if copy_status == "SUCCEEDED" {
            return reported["TargetProductId"]
                .as_str()
                .unwrap_or_else(|| panic!("the finished copy names no target: {reported}"))
                .to_string();
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "the copy must reach SUCCEEDED, last reported {copy_status:?} with {reported}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: every `ProductViewFilterBy` key narrows a search to the products it selects —
/// `FullTextSearch` by a term appearing anywhere in the product view's text, the
/// attribute keys by the value the product's attribute IS — values under one key widen
/// the key's own selection, and two keys narrow each other.
#[tokio::test]
async fn filters_narrow_a_search_to_the_products_they_select() {
    let router = emulator();
    let catalog = seed_catalog(&router).await;

    // One product that came from another, so the key naming a product's SOURCE selects
    // something: a copy's lineage is what that filter reads.
    let copy = copy_product(
        &router,
        &catalog.database,
        None,
        "zeta-database-copy",
        "tok-sp-copy",
    )
    .await;
    seed_launch_path(&router, &copy, &catalog.portfolio_id).await;

    let database = catalog.database.clone();
    let queue = catalog.queue.clone();
    let analytics = catalog.analytics.clone();
    let mut everything = catalog.in_view();
    everything.insert(copy.clone());

    // Rows differ along the filter key, the number of values under it, the number of keys
    // and the case of the value.
    let rows: Vec<(&str, Value, BTreeSet<String>)> = vec![
        ("no filter map at all", json!({}), everything.clone()),
        ("an empty filter map", json!({"Filters": {}}), everything.clone()),
        (
            "a full-text term in a product's name",
            json!({"Filters": {"FullTextSearch": ["alpha"]}}),
            // `alpha-database` by its name and `gamma-analytics` by its description: the
            // term is matched anywhere in the view's text, and the copy — which carries
            // the source's description under a name of its own — carries it nowhere.
            BTreeSet::from([database.clone(), analytics.clone()]),
        ),
        (
            "a full-text term in UPPER case",
            json!({"Filters": {"FullTextSearch": ["ALPHA"]}}),
            BTreeSet::from([database.clone(), analytics.clone()]),
        ),
        (
            "a full-text term in a product's owner",
            json!({"Filters": {"FullTextSearch": ["platform-team"]}}),
            BTreeSet::from([queue.clone()]),
        ),
        (
            "a full-text term in a product's distributor",
            json!({"Filters": {"FullTextSearch": ["acme-corp"]}}),
            BTreeSet::from([database.clone(), queue.clone(), copy.clone()]),
        ),
        (
            "two full-text terms, which widen the key",
            json!({"Filters": {"FullTextSearch": ["beta", "gamma"]}}),
            BTreeSet::from([queue.clone(), analytics.clone()]),
        ),
        (
            "a full-text term nothing carries",
            json!({"Filters": {"FullTextSearch": ["no-such-product"]}}),
            BTreeSet::new(),
        ),
        (
            "an empty full-text term, which narrows nothing",
            json!({"Filters": {"FullTextSearch": [""]}}),
            everything.clone(),
        ),
        (
            "one owner",
            json!({"Filters": {"Owner": ["platform-team"]}}),
            BTreeSet::from([queue.clone()]),
        ),
        (
            "two owners, which widen the key",
            json!({"Filters": {"Owner": ["platform-team", "data-team"]}}),
            everything.clone(),
        ),
        (
            "an owner in the wrong case, which is another owner",
            json!({"Filters": {"Owner": ["DATA-TEAM"]}}),
            BTreeSet::new(),
        ),
        (
            "part of an owner, which is not that owner",
            json!({"Filters": {"Owner": ["data"]}}),
            BTreeSet::new(),
        ),
        (
            "one product type",
            json!({"Filters": {"ProductType": ["MARKETPLACE"]}}),
            BTreeSet::from([queue.clone()]),
        ),
        (
            "two product types, which widen the key",
            json!({"Filters": {"ProductType": ["MARKETPLACE", "TERRAFORM_OPEN_SOURCE"]}}),
            BTreeSet::from([queue.clone(), analytics.clone()]),
        ),
        (
            "a product type nothing in view carries",
            json!({"Filters": {"ProductType": ["EXTERNAL"]}}),
            BTreeSet::new(),
        ),
        (
            "the product a copy came from",
            json!({"Filters": {"SourceProductId": [database.clone()]}}),
            BTreeSet::from([copy.clone()]),
        ),
        (
            "a product nothing was copied from",
            json!({"Filters": {"SourceProductId": [analytics.clone()]}}),
            BTreeSet::new(),
        ),
        (
            "two keys, which narrow each other",
            json!({"Filters": {
                "Owner": ["data-team"],
                "ProductType": ["TERRAFORM_OPEN_SOURCE"],
            }}),
            BTreeSet::from([analytics.clone()]),
        ),
        (
            "two keys selecting disjoint products",
            json!({"Filters": {"Owner": ["data-team"], "FullTextSearch": ["queue"]}}),
            BTreeSet::new(),
        ),
    ];
    for (case, request, expected) in rows {
        let found = search(&router, case, &request).await;
        let reported: BTreeSet<String> = reported_ids(case, &found).into_iter().collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {found}"
        );
    }

    // A key the model does not list names no search this operation can run, and a filter
    // map carrying more values than one search may take is refused before any product is
    // matched.
    let too_many_values: Vec<String> = (0..21).map(|i| format!("term-{i}")).collect();
    for (case, request) in [
        (
            "a filter key the model does not list",
            json!({"Filters": {"Vendor": ["acme-corp"]}}),
        ),
        (
            "more filter values than one search may carry",
            json!({"Filters": {"FullTextSearch": too_many_values}}),
        ),
    ] {
        let (status, refused) = call(&router, "SearchProducts", &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "InvalidParametersException",
            "case {case:?}: unexpected error in {refused}"
        );
        assert!(
            !message(&refused).is_empty(),
            "case {case:?}: the refusal must say what was wrong, got {refused}"
        );
    }
}

/// RULE: `SortBy` orders a search's result by that field of the product view and
/// `SortOrder` picks the direction, while a search naming no sort field reports the
/// result in a stable order of its own.
#[tokio::test]
async fn a_search_orders_its_result_by_the_field_it_names() {
    let router = emulator();
    let catalog = seed_catalog(&router).await;

    // A copy into a product that already carries a version is how a product comes to
    // carry two, so the version count a search orders by differs across this catalog:
    // `alpha-database` ends up with two versions and every other product with one.
    let copied_into = copy_product(
        &router,
        &catalog.unportfolioed,
        Some(&catalog.database),
        "",
        "tok-sp-version",
    )
    .await;
    assert_eq!(
        copied_into, catalog.database,
        "the copy must land in the product the request named, got {copied_into}"
    );

    // Rows differ along the sort field and the order. Each row's expectation is read off
    // the seeded catalog: `alpha-database` was created FIRST and carries TWO versions,
    // `gamma-analytics` was created LAST and carries one.
    let by_name_ascending = vec![
        "alpha-database".to_string(),
        "beta-queue".to_string(),
        "gamma-analytics".to_string(),
    ];
    let mut by_name_descending = by_name_ascending.clone();
    by_name_descending.reverse();
    for (case, order, expected) in [
        ("Title ascending", "ASCENDING", by_name_ascending.clone()),
        ("Title descending", "DESCENDING", by_name_descending.clone()),
    ] {
        let found = search(
            &router,
            case,
            &json!({"SortBy": "Title", "SortOrder": order}),
        )
        .await;
        assert_eq!(
            reported_names(case, &found),
            expected,
            "case {case:?}: expected {expected:?}, got {found}"
        );
    }

    // `VersionCount` orders by how many versions a product carries, so the product with
    // the second version sorts last ascending and first descending.
    for (case, order, expected_edge) in [
        ("VersionCount ascending", "ASCENDING", false),
        ("VersionCount descending", "DESCENDING", true),
    ] {
        let found = search(
            &router,
            case,
            &json!({"SortBy": "VersionCount", "SortOrder": order}),
        )
        .await;
        let ids = reported_ids(case, &found);
        let position = if expected_edge { ids.first() } else { ids.last() };
        assert_eq!(
            position,
            Some(&catalog.database),
            "case {case:?}: the product with two versions must sort at the {} end, got {ids:?}",
            if expected_edge { "first" } else { "last" }
        );
    }

    // `CreationDate` orders by when a product was created: the first product seeded comes
    // before the last one ascending, and after it descending.
    for (case, order, database_first) in [
        ("CreationDate ascending", "ASCENDING", true),
        ("CreationDate descending", "DESCENDING", false),
    ] {
        let found = search(
            &router,
            case,
            &json!({"SortBy": "CreationDate", "SortOrder": order}),
        )
        .await;
        let ids = reported_ids(case, &found);
        let database = ids
            .iter()
            .position(|id| *id == catalog.database)
            .unwrap_or_else(|| panic!("case {case:?}: the database product is missing: {ids:?}"));
        let analytics = ids
            .iter()
            .position(|id| *id == catalog.analytics)
            .unwrap_or_else(|| panic!("case {case:?}: the analytics product is missing: {ids:?}"));
        assert_eq!(
            database < analytics,
            database_first,
            "case {case:?}: expected the product created first at index < the one created last = \
             {database_first}, got {ids:?}"
        );
    }

    // No sort field: "the results are not sorted", and the order is the store's own, so
    // two identical searches report one order.
    let first = reported_ids("no sort field", &search(&router, "no sort field", &json!({})).await);
    let again = reported_ids(
        "no sort field, again",
        &search(&router, "no sort field, again", &json!({})).await,
    );
    assert_eq!(
        first, again,
        "case \"no sort field\": an unsorted search must report a stable order, got {first:?} then \
         {again:?}"
    );
}

/// RULE: `PageSize` bounds one page of a search's result and the `NextPageToken` it
/// answers resumes the SAME result after that page, so walking the pages reports every
/// matched product exactly once and a token comes back only while more remain.
#[tokio::test]
async fn a_search_pages_through_its_result() {
    let router = emulator();
    let catalog = seed_catalog(&router).await;
    let in_view = catalog.in_view();

    // Rows differ along the page size, including the two edges a bound has: one per page
    // and a page larger than the whole result.
    for (case, page_size) in [
        ("one per page", 1),
        ("two per page", 2),
        ("the page size equals the count", 3),
        ("a page larger than the result", 10),
        ("the modelled maximum", 100),
    ] {
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut request = json!({"SortBy": "Title", "PageSize": page_size});
            if let Some(token) = &token {
                request["PageToken"] = Value::String(token.clone());
            }
            let found = search(&router, case, &request).await;
            let page = reported_ids(case, &found);
            assert!(
                page.len() <= page_size as usize,
                "case {case:?}: PageSize {page_size} is a bound, got {} entries",
                page.len()
            );
            seen.extend(page);
            pages += 1;
            assert!(
                pages <= in_view.len() + 1,
                "case {case:?}: paging must terminate, saw {seen:?}"
            );
            match found["NextPageToken"].as_str() {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
        }
        let unique: BTreeSet<String> = seen.iter().cloned().collect();
        assert_eq!(
            unique, in_view,
            "case {case:?}: paging must report every matched product, got {seen:?}"
        );
        assert_eq!(
            seen.len(),
            unique.len(),
            "case {case:?}: paging must report each product once, got {seen:?}"
        );
    }

    // A filtered search pages over the FILTERED result: the token resumes the caller's
    // own result, not the store.
    let found = search(
        &router,
        "a filtered first page",
        &json!({"Filters": {"Owner": ["data-team"]}, "SortBy": "Title", "PageSize": 1}),
    )
    .await;
    let first = reported_ids("a filtered first page", &found);
    let token = found["NextPageToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a filtered search with more to come must hand back a token: {found}"))
        .to_string();
    let found = search(
        &router,
        "a filtered second page",
        &json!({
            "Filters": {"Owner": ["data-team"]},
            "SortBy": "Title",
            "PageSize": 1,
            "PageToken": token,
        }),
    )
    .await;
    let second = reported_ids("a filtered second page", &found);
    assert_eq!(
        [first.clone(), second.clone()].concat(),
        vec![catalog.database.clone(), catalog.analytics.clone()],
        "case \"a filtered page walk\": expected the owner's two products in name order, got \
         {first:?} then {second:?}"
    );
    assert!(
        found["NextPageToken"].is_null(),
        "case \"a filtered second page\": no token comes back once the result is exhausted, got \
         {found}"
    );

    // A token this service did not mint names no position in any result.
    for (case, token) in [
        ("a token that is not ours", "bogus"),
        ("a token that is hex of nothing numeric", "6162"),
    ] {
        let (status, refused) = call(&router, "SearchProducts", &json!({"PageToken": token})).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "InvalidParametersException",
            "case {case:?}: unexpected error in {refused}"
        );
        assert_eq!(
            message(&refused),
            "PageToken is not a valid page token.",
            "case {case:?}: unexpected message in {refused}"
        );
    }
}

/// One aggregation row: the search, and the counts each aggregation type must report for
/// the result it selects.
struct AggregationRow {
    case: &'static str,
    request: Value,
    /// The expected `Owner` aggregation, as a value -> count map.
    owners: BTreeMap<String, i64>,
    /// The expected `ProductType` aggregation.
    product_types: BTreeMap<String, i64>,
    /// The expected `Vendor` aggregation — the distributors of the matched products.
    vendors: BTreeMap<String, i64>,
}

/// RULE: the aggregations describe the WHOLE result the filters selected — one entry per
/// distinct value of the attribute, counting the products that carry it — whatever page
/// the request asked for.
#[tokio::test]
async fn aggregations_count_the_whole_matched_result() {
    let router = emulator();
    let _catalog = seed_catalog(&router).await;

    // Rows differ along the filter the result was selected by, which is what the counts
    // are over.
    let rows: Vec<AggregationRow> = vec![
        AggregationRow {
            case: "the whole catalog in view",
            request: json!({}),
            owners: BTreeMap::from([
                ("data-team".to_string(), 2),
                ("platform-team".to_string(), 1),
            ]),
            product_types: BTreeMap::from([
                ("CLOUD_FORMATION_TEMPLATE".to_string(), 1),
                ("MARKETPLACE".to_string(), 1),
                ("TERRAFORM_OPEN_SOURCE".to_string(), 1),
            ]),
            vendors: BTreeMap::from([("acme-corp".to_string(), 2)]),
        },
        AggregationRow {
            case: "one owner's products",
            request: json!({"Filters": {"Owner": ["data-team"]}}),
            owners: BTreeMap::from([("data-team".to_string(), 2)]),
            product_types: BTreeMap::from([
                ("CLOUD_FORMATION_TEMPLATE".to_string(), 1),
                ("TERRAFORM_OPEN_SOURCE".to_string(), 1),
            ]),
            vendors: BTreeMap::from([("acme-corp".to_string(), 1)]),
        },
        AggregationRow {
            case: "a filter nothing matches",
            request: json!({"Filters": {"FullTextSearch": ["no-such-product"]}}),
            owners: BTreeMap::new(),
            product_types: BTreeMap::new(),
            vendors: BTreeMap::new(),
        },
    ];
    for row in rows {
        let case = row.case;
        let found = search(&router, case, &row.request).await;
        for (aggregation_type, expected) in [
            ("Owner", row.owners),
            ("ProductType", row.product_types),
            ("Vendor", row.vendors),
        ] {
            let reported = aggregation(case, &found, aggregation_type);
            assert_eq!(
                reported, expected,
                "case {case:?}: unexpected {aggregation_type} aggregation, got {found}"
            );
        }
    }

    // One page of a result reports the aggregations of the WHOLE result, so paging
    // through a search does not change what it says about the catalog.
    let whole = search(&router, "the whole result", &json!({"SortBy": "Title"})).await;
    let page = search(
        &router,
        "one page of it",
        &json!({"SortBy": "Title", "PageSize": 1}),
    )
    .await;
    assert_eq!(
        reported_ids("one page of it", &page).len(),
        1,
        "case \"one page of it\": PageSize 1 bounds the page, got {page}"
    );
    assert_eq!(
        page["ProductViewAggregations"], whole["ProductViewAggregations"],
        "case \"one page of it\": a page must report the whole result's aggregations, got {page}"
    );
}
