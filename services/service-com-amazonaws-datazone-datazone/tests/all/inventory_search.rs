// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `Search`: the DataZone INVENTORY search.
//!
//! Every case drives the service the way a client does — a real `restJson1` request
//! through the router, with only the response body as evidence — and reuses the `Emulator`
//! harness from [`crate::harness`], so a handler answering from a hardcoded value instead
//! of from the store would fail here.
//!
//! The rule under test, asserted over a TABLE of inputs rather than one request: a search
//! answers the domain's inventory of the requested scope, keeping the entries owned by
//! `owningProjectIdentifier` (when named) that satisfy `filters` and carry every term of
//! `searchText` in some attribute the search looks at, ordered by the attribute `sort`
//! names (ascending unless `DESCENDING`, with the resource's id as the tiebreak) and by
//! that id when the request sorts on nothing, cut to `maxResults` with a `nextToken` that
//! resumes after the entry the page ended on, and reporting every match in
//! `totalMatchCount`. A token the service never issued is refused as bad input.

use crate::harness::{Answer, Emulator};
use serde_json::{json, Value};

/// Where `Search` is bound: `POST /v2/domains/{domainIdentifier}/search` (smithy_query
/// operation="Search").
fn search_uri(domain: &str) -> String {
    format!("/v2/domains/{domain}/search")
}

/// The items a search answered, each as the union member it is tagged with and the body
/// under it.
fn items(answer: &Answer) -> Vec<(String, Value)> {
    answer
        .body
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|item| {
            let object = item
                .as_object()
                .expect("every search result item is a tagged union member")
                .clone();
            let (tag, body) = object
                .into_iter()
                .next()
                .expect("a union member carries exactly one tag");
            (tag, body)
        })
        .collect()
}

/// The ids of the items a search answered, in the order answered. An asset reports its own
/// id as `identifier` and every other kind of entry as `id` (smithy_query query="closure"
/// operation="Search").
fn item_ids(answer: &Answer) -> Vec<String> {
    items(answer)
        .into_iter()
        .map(|(_, body)| {
            body.get("id")
                .or_else(|| body.get("identifier"))
                .and_then(Value::as_str)
                .unwrap_or("<absent>")
                .to_string()
        })
        .collect()
}

/// The names of the items a search answered, in the order answered.
fn item_names(answer: &Answer) -> Vec<String> {
    items(answer)
        .into_iter()
        .map(|(_, body)| {
            body.get("name")
                .and_then(Value::as_str)
                .unwrap_or("<absent>")
                .to_string()
        })
        .collect()
}

/// The names of the items a search answered, sorted, so a case asserting WHICH entries
/// matched does not also assert their order.
fn matched_names(answer: &Answer) -> Vec<String> {
    let mut names = item_names(answer);
    names.sort();
    names
}

/// `totalMatchCount` as answered, or `None` when the answer carried none.
fn total(answer: &Answer) -> Option<i64> {
    answer.body.get("totalMatchCount").and_then(Value::as_i64)
}

/// Send one search.
async fn search(dz: &Emulator, domain: &str, body: Value) -> Answer {
    dz.call("POST", &search_uri(domain), Some(body)).await
}

/// A `filters` clause nested `depth` `and` levels deep around one equality: the shape a
/// search has to decide about before it walks the tree.
fn nested_clause(depth: usize) -> Value {
    let mut clause = json!({ "filter": { "attribute": "name", "value": "a glossary" } });
    for _ in 0..depth {
        clause = json!({ "and": [clause] });
    }
    clause
}

/// An available domain with one project in it: what every case needs before it can store
/// anything searchable.
async fn domain_with_project(dz: &Emulator, name: &str) -> (String, String) {
    let domain = dz.available_domain(name).await;
    let project = dz.project(&domain, &format!("{name} owner")).await;
    (domain, project)
}

/// Create one glossary and answer its id.
async fn glossary(
    dz: &Emulator,
    domain: &str,
    project: &str,
    name: &str,
    description: Option<&str>,
) -> String {
    let mut body = json!({ "name": name, "owningProjectIdentifier": project });
    if let Some(description) = description {
        body["description"] = json!(description);
    }
    let created = dz
        .call("POST", &format!("/v2/domains/{domain}/glossaries"), Some(body))
        .await;
    assert_eq!(
        created.status, 201,
        "creating glossary {name:?}: expected 201, got {} {:?}",
        created.status, created.body
    );
    created.s("id")
}

/// Create one glossary term and answer its id.
async fn term(dz: &Emulator, domain: &str, glossary_id: &str, name: &str) -> String {
    let created = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/glossary-terms"),
            Some(json!({ "glossaryIdentifier": glossary_id, "name": name })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "creating term {name:?}: expected 201, got {} {:?}",
        created.status, created.body
    );
    created.s("id")
}

/// Create one asset and answer its id.
async fn asset(
    dz: &Emulator,
    domain: &str,
    project: &str,
    name: &str,
    description: Option<&str>,
) -> String {
    let mut body = json!({
        "name": name,
        "owningProjectIdentifier": project,
        // A type in the `amazon.datazone.` namespace is one the service defines itself.
        "typeIdentifier": "amazon.datazone.RelationalTable",
    });
    if let Some(description) = description {
        body["description"] = json!(description);
    }
    let created = dz
        .call("POST", &format!("/v2/domains/{domain}/assets"), Some(body))
        .await;
    assert_eq!(
        created.status, 201,
        "creating asset {name:?}: expected 201, got {} {:?}",
        created.status, created.body
    );
    created.s("id")
}

#[tokio::test]
async fn a_search_pages_every_entry_of_the_scope_exactly_once() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "search-paging").await;
    let mut created: Vec<String> = Vec::new();
    for index in 0..7 {
        created.push(glossary(&dz, &domain, &project, &format!("glossary-{index}"), None).await);
    }
    created.sort();

    // The rows differ along the page size: one entry at a time, a size that does not
    // divide the inventory, exactly the inventory, and the modelled maximum.
    for page_size in [1usize, 2, 3, 7, 50] {
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let mut body = json!({ "searchScope": "GLOSSARY", "maxResults": page_size });
            if let Some(token) = &token {
                body["nextToken"] = json!(token);
            }
            let answer = search(&dz, &domain, body).await;
            assert_eq!(
                answer.status, 200,
                "case page size {page_size}: expected 200, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                total(&answer),
                Some(created.len() as i64),
                "case page size {page_size}: totalMatchCount must count every match, got {:?}",
                total(&answer)
            );
            let page = item_ids(&answer);
            assert!(
                page.len() <= page_size,
                "case page size {page_size}: a page must not exceed maxResults, got {page:?}"
            );
            seen.extend(page.clone());
            pages += 1;
            assert!(
                pages <= created.len() + 1,
                "case page size {page_size}: paging never finished, seen {seen:?}"
            );
            match answer.body.get("nextToken").and_then(Value::as_str) {
                Some(next) => {
                    assert_eq!(
                        page.len(),
                        page_size,
                        "case page size {page_size}: a page handing out a token must be full, got {page:?}"
                    );
                    token = Some(next.to_string());
                }
                None => break,
            }
        }
        let mut sorted = seen.clone();
        sorted.sort();
        let distinct = {
            let mut distinct = sorted.clone();
            distinct.dedup();
            distinct
        };
        assert_eq!(
            sorted, distinct,
            "case page size {page_size}: no glossary may be paged twice, got {seen:?}"
        );
        assert_eq!(
            sorted, created,
            "case page size {page_size}: every glossary must be paged once, got {seen:?}"
        );
    }
}

#[tokio::test]
async fn a_search_sorts_on_the_attribute_it_names_and_places_a_new_entry_in_order() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "search-sorting").await;
    // Created OUT of name order, so an answer in name order cannot be the store's own.
    for name in ["delta", "alpha", "charlie"] {
        glossary(&dz, &domain, &project, name, None).await;
    }

    // The rows differ along the sort asked for: none, the name ascending by default and
    // explicitly, the name descending, and the special creation-time attribute.
    let cases: Vec<(&str, Value, Option<Vec<&str>>)> = vec![
        (
            "sorted by name, no order named",
            json!({ "searchScope": "GLOSSARY", "sort": { "attribute": "name" } }),
            Some(vec!["alpha", "charlie", "delta"]),
        ),
        (
            "sorted by name ASCENDING",
            json!({
                "searchScope": "GLOSSARY",
                "sort": { "attribute": "name", "order": "ASCENDING" },
            }),
            Some(vec!["alpha", "charlie", "delta"]),
        ),
        (
            "sorted by name DESCENDING",
            json!({
                "searchScope": "GLOSSARY",
                "sort": { "attribute": "name", "order": "DESCENDING" },
            }),
            Some(vec!["delta", "charlie", "alpha"]),
        ),
        (
            // The special create-time attribute: the order the glossaries were created in.
            "sorted by creationTime",
            json!({ "searchScope": "GLOSSARY", "sort": { "attribute": "creationTime" } }),
            Some(vec!["delta", "alpha", "charlie"]),
        ),
        (
            // A search that sorts on nothing still answers every entry; its order is the
            // store's own, so this row asserts the SET rather than the sequence.
            "no sort at all",
            json!({ "searchScope": "GLOSSARY" }),
            None,
        ),
    ];
    for (label, body, expected) in cases {
        let answer = search(&dz, &domain, body).await;
        assert_eq!(
            answer.status, 200,
            "case {label:?}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        match expected {
            Some(order) => assert_eq!(
                item_names(&answer),
                order,
                "case {label:?}: expected {order:?}, got {:?}",
                item_names(&answer)
            ),
            None => assert_eq!(
                matched_names(&answer),
                vec!["alpha", "charlie", "delta"],
                "case {label:?}: expected every glossary, got {:?}",
                matched_names(&answer)
            ),
        }
    }

    // A glossary created now takes its place IN that order rather than at the end.
    glossary(&dz, &domain, &project, "bravo", None).await;
    let sorted = search(
        &dz,
        &domain,
        json!({ "searchScope": "GLOSSARY", "sort": { "attribute": "name" } }),
    )
    .await;
    assert_eq!(
        item_names(&sorted),
        vec!["alpha", "bravo", "charlie", "delta"],
        "a new glossary must be placed in name order, got {:?}",
        item_names(&sorted)
    );

    // And paging a sorted search hands the same sequence out page by page.
    let mut paged: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut body = json!({
            "searchScope": "GLOSSARY",
            "sort": { "attribute": "name" },
            "maxResults": 2,
        });
        if let Some(token) = &token {
            body["nextToken"] = json!(token);
        }
        let answer = search(&dz, &domain, body).await;
        assert_eq!(
            answer.status, 200,
            "paging a sorted search: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        paged.extend(item_names(&answer));
        match answer.body.get("nextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => break,
        }
        assert!(
            paged.len() <= 4,
            "paging a sorted search never finished, got {paged:?}"
        );
    }
    assert_eq!(
        paged,
        vec!["alpha", "bravo", "charlie", "delta"],
        "the pages of a sorted search must concatenate into its order, got {paged:?}"
    );
}

#[tokio::test]
async fn free_text_keeps_only_the_entries_carrying_every_term() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "search-text").await;
    let orders = asset(
        &dz,
        &domain,
        &project,
        "orders",
        Some("the orders fact table"),
    )
    .await;
    asset(
        &dz,
        &domain,
        &project,
        "daily order report",
        Some("aggregates per day"),
    )
    .await;
    asset(
        &dz,
        &domain,
        &project,
        "customers",
        Some("the customers dimension table"),
    )
    .await;

    // The rows differ along what the rule generalises over: one term or several, the
    // attribute a term is found in, a term found inside a longer word, a LEXICAL text
    // (wrapped in double quotes, so each keyword must stand as a word), a text nothing
    // carries, a search restricted by `searchIn`, and no text at all.
    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "one term, found in a name and a description",
            json!({ "searchScope": "ASSET", "searchText": "orders" }),
            vec!["orders"],
        ),
        (
            "two terms, both found in one description",
            json!({ "searchScope": "ASSET", "searchText": "fact table" }),
            vec!["orders"],
        ),
        (
            "a term found in two entries' descriptions",
            json!({ "searchScope": "ASSET", "searchText": "table" }),
            vec!["customers", "orders"],
        ),
        (
            "a term found inside a longer word",
            json!({ "searchScope": "ASSET", "searchText": "order" }),
            vec!["daily order report", "orders"],
        ),
        (
            "the same term as a LEXICAL keyword, which must stand as a word",
            json!({ "searchScope": "ASSET", "searchText": "\"order\"" }),
            vec!["daily order report"],
        ),
        (
            "two terms carried by different entries, so neither matches",
            json!({ "searchScope": "ASSET", "searchText": "orders customers" }),
            vec![],
        ),
        (
            "a term nothing carries",
            json!({ "searchScope": "ASSET", "searchText": "shipments" }),
            vec![],
        ),
        (
            // `searchIn` names the attributes the text is looked for in, so a term only
            // the descriptions carry is not found when the search looks at names alone.
            "restricted to the name attribute",
            json!({
                "searchScope": "ASSET",
                "searchText": "table",
                "searchIn": [{ "attribute": "name" }],
            }),
            vec![],
        ),
        (
            "upper case terms still match, the index is case-insensitive",
            json!({ "searchScope": "ASSET", "searchText": "CUSTOMERS" }),
            vec!["customers"],
        ),
        (
            "no text at all, so every entry of the scope matches",
            json!({ "searchScope": "ASSET" }),
            vec!["customers", "daily order report", "orders"],
        ),
    ];
    for (label, body, expected) in cases {
        let answer = search(&dz, &domain, body).await;
        assert_eq!(
            answer.status, 200,
            "case {label:?}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            matched_names(&answer),
            expected,
            "case {label:?}: expected {expected:?}, got {:?}",
            matched_names(&answer)
        );
        assert_eq!(
            total(&answer),
            Some(expected.len() as i64),
            "case {label:?}: totalMatchCount must count the matches, got {:?}",
            total(&answer)
        );
    }

    // A deleted asset is out of the inventory: the search that found it finds nothing,
    // and a search that matched it among others keeps the others.
    let deleted = dz
        .call("DELETE", &format!("/v2/domains/{domain}/assets/{orders}"), None)
        .await;
    assert_eq!(
        deleted.status, 204,
        "deleting the matching asset: expected 204, got {} {:?}",
        deleted.status, deleted.body
    );
    for (label, text, expected) in [
        ("the text that matched only the deleted asset", "orders", vec![]),
        (
            "a text that matched it among others",
            "table",
            vec!["customers"],
        ),
    ] {
        let answer = search(
            &dz,
            &domain,
            json!({ "searchScope": "ASSET", "searchText": text }),
        )
        .await;
        assert_eq!(
            matched_names(&answer),
            expected,
            "case {label:?}: expected {expected:?} after the delete, got {:?}",
            matched_names(&answer)
        );
    }
}

#[tokio::test]
async fn a_next_token_this_service_never_issued_is_refused() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "search-tokens").await;
    for index in 0..3 {
        glossary(&dz, &domain, &project, &format!("glossary-{index}"), None).await;
    }

    // The rows differ along the shape of the token: a word, punctuation, one character,
    // and a string that looks like an identifier. None of them is a token this service
    // handed out, and each satisfies `PaginationToken`'s modelled 1..8192 length.
    for token in ["notatoken", "!!!", "0", "dzd_glossary-1", "zzzzzzzz"] {
        let answer = search(
            &dz,
            &domain,
            json!({ "searchScope": "GLOSSARY", "nextToken": token }),
        )
        .await;
        assert_eq!(
            answer.status, 400,
            "case {token:?}: expected 400, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "ValidationException",
            "case {token:?}: expected ValidationException, got {:?}",
            answer.error_code
        );
        // A pagination token is opaque, so the refusal says only that it cannot be read.
        assert_eq!(
            answer.s("message"),
            service_com_amazonaws_datazone_datazone::state::MALFORMED_PAGINATION_TOKEN_MESSAGE,
            "case {token:?}: expected the service's wording for an unreadable token, got {:?}",
            answer.s("message")
        );
    }

    // The token the service DID issue is accepted and resumes the search.
    let first = search(
        &dz,
        &domain,
        json!({ "searchScope": "GLOSSARY", "maxResults": 2 }),
    )
    .await;
    let issued = first
        .body
        .get("nextToken")
        .and_then(Value::as_str)
        .expect("a page that left an entry over hands out a token")
        .to_string();
    let resumed = search(
        &dz,
        &domain,
        json!({ "searchScope": "GLOSSARY", "maxResults": 2, "nextToken": issued }),
    )
    .await;
    assert_eq!(
        resumed.status, 200,
        "a token this service issued must be accepted, got {} {:?}",
        resumed.status, resumed.body
    );
    assert_eq!(
        item_ids(&resumed).len(),
        1,
        "the second page of three glossaries must carry the last one, got {:?}",
        item_ids(&resumed)
    );
}

#[tokio::test]
async fn filters_and_the_owning_project_narrow_the_search() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "search-filters").await;
    let other_project = dz.project(&domain, "other owner").await;
    glossary(&dz, &domain, &project, "finance terms", Some("money")).await;
    glossary(&dz, &domain, &project, "ops terms", Some("runbooks")).await;
    glossary(&dz, &domain, &other_project, "shared terms", Some("money")).await;

    // The rows differ along the filter asked for: a single equality, an `or` and an `and`
    // of clauses, a containment test, a numeric comparison against a special timestamp
    // attribute, an attribute no entry carries, and the project-narrowing member.
    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "owned by one project",
            json!({ "searchScope": "GLOSSARY", "owningProjectIdentifier": project.clone() }),
            vec!["finance terms", "ops terms"],
        ),
        (
            "an equality on the name",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "filter": { "attribute": "name", "value": "ops terms" } },
            }),
            vec!["ops terms"],
        ),
        (
            "an or of two equalities",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "or": [
                    { "filter": { "attribute": "name", "value": "finance terms" } },
                    { "filter": { "attribute": "name", "value": "shared terms" } },
                ] },
            }),
            vec!["finance terms", "shared terms"],
        ),
        (
            "a containment test on the description",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "filter": {
                    "attribute": "description",
                    "value": "money",
                    "operator": "TEXT_SEARCH",
                } },
            }),
            vec!["finance terms", "shared terms"],
        ),
        (
            "an and of a containment test and an owner equality",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "and": [
                    { "filter": {
                        "attribute": "description",
                        "value": "money",
                        "operator": "TEXT_SEARCH",
                    } },
                    { "filter": { "attribute": "owningProjectId", "value": other_project.clone() } },
                ] },
            }),
            vec!["shared terms"],
        ),
        (
            "an equality on the status every glossary is created in",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "filter": { "attribute": "status", "value": "ENABLED" } },
            }),
            vec!["finance terms", "ops terms", "shared terms"],
        ),
        (
            "an equality on a status none of them is in",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "filter": { "attribute": "status", "value": "DISABLED" } },
            }),
            vec![],
        ),
        (
            // The special create-time attribute, compared as the number of milliseconds
            // it is held as: everything was created after the epoch.
            "created at or after the epoch",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "filter": {
                    "attribute": "creationTime",
                    "intValue": 0,
                    "operator": "GE",
                } },
            }),
            vec!["finance terms", "ops terms", "shared terms"],
        ),
        (
            "created after an instant far in the future",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "filter": {
                    "attribute": "creationTime",
                    "intValue": 9_999_999_999_999i64,
                    "operator": "GT",
                } },
            }),
            vec![],
        ),
        (
            "an attribute no entry of this scope carries",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "filter": { "attribute": "externalIdentifier", "value": "x" } },
            }),
            vec![],
        ),
        (
            // Another scope's inventory is its own: this domain stores no asset, so an
            // asset search answers nothing while the glossaries are there.
            "another scope entirely",
            json!({ "searchScope": "ASSET" }),
            vec![],
        ),
        (
            // `CreateDataProduct` is not served yet, so this domain holds no data
            // product: the scope is searchable and answers an empty page.
            "the data product scope, which this store holds none of",
            json!({ "searchScope": "DATA_PRODUCT" }),
            vec![],
        ),
    ];
    for (label, body, expected) in cases {
        let answer = search(&dz, &domain, body).await;
        assert_eq!(
            answer.status, 200,
            "case {label:?}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            matched_names(&answer),
            expected,
            "case {label:?}: expected {expected:?}, got {:?}",
            matched_names(&answer)
        );
        assert_eq!(
            total(&answer),
            Some(expected.len() as i64),
            "case {label:?}: totalMatchCount must count the matches, got {:?}",
            total(&answer)
        );
    }
}

#[tokio::test]
async fn a_glossary_term_search_reports_the_terms_of_the_glossary_it_is_narrowed_to() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "search-terms").await;
    let other_project = dz.project(&domain, "other term owner").await;
    let first = glossary(&dz, &domain, &project, "first glossary", None).await;
    let second = glossary(&dz, &domain, &other_project, "second glossary", None).await;
    term(&dz, &domain, &first, "revenue").await;
    term(&dz, &domain, &first, "margin").await;
    term(&dz, &domain, &second, "latency").await;

    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "every term of the domain",
            json!({ "searchScope": "GLOSSARY_TERM" }),
            vec!["latency", "margin", "revenue"],
        ),
        (
            "the terms of one glossary",
            json!({
                "searchScope": "GLOSSARY_TERM",
                "filters": { "filter": { "attribute": "glossaryId", "value": first.clone() } },
            }),
            vec!["margin", "revenue"],
        ),
        (
            // A term has no owning project of its own, so the project that owns it is the
            // one that owns its glossary.
            "the terms whose glossary another project owns",
            json!({
                "searchScope": "GLOSSARY_TERM",
                "owningProjectIdentifier": other_project.clone(),
            }),
            vec!["latency"],
        ),
        (
            "a free text over the terms",
            json!({ "searchScope": "GLOSSARY_TERM", "searchText": "rev" }),
            vec!["revenue"],
        ),
    ];
    for (label, body, expected) in cases {
        let answer = search(&dz, &domain, body).await;
        assert_eq!(
            answer.status, 200,
            "case {label:?}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            matched_names(&answer),
            expected,
            "case {label:?}: expected {expected:?}, got {:?}",
            matched_names(&answer)
        );
    }

    // Each item is reported as the GLOSSARY_TERM member of the result union, carrying the
    // glossary it is an entry of.
    let all = search(&dz, &domain, json!({ "searchScope": "GLOSSARY_TERM" })).await;
    for (tag, body) in items(&all) {
        assert_eq!(
            tag, "glossaryTermItem",
            "a glossary term must be reported as glossaryTermItem, got {tag:?}"
        );
        assert_eq!(
            body.get("domainId").and_then(Value::as_str),
            Some(domain.as_str()),
            "every term must report its domain, got {body:?}"
        );
        assert!(
            body.get("glossaryId").and_then(Value::as_str) == Some(first.as_str())
                || body.get("glossaryId").and_then(Value::as_str) == Some(second.as_str()),
            "every term must report the glossary it belongs to, got {body:?}"
        );
    }
}

#[tokio::test]
async fn additional_attributes_are_reported_only_when_the_search_asks_for_them() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "search-attributes").await;
    let created = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets"),
            Some(json!({
                "name": "orders",
                "owningProjectIdentifier": project,
                "typeIdentifier": "amazon.datazone.RelationalTable",
                "description": "the orders fact table",
                "formsInput": [{
                    "formName": "RelationalTableForm",
                    "typeIdentifier": "amazon.datazone.RelationalTableFormType",
                    "content": "{\"columns\":[]}",
                }],
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "creating the asset: expected 201, got {} {:?}",
        created.status, created.body
    );

    // A search that asks for nothing extra reports no additionalAttributes at all.
    let plain = search(
        &dz,
        &domain,
        json!({ "searchScope": "ASSET", "searchText": "orders" }),
    )
    .await;
    let (_, body) = items(&plain)
        .into_iter()
        .next()
        .expect("the matching asset is reported");
    assert!(
        body.get("additionalAttributes").is_none(),
        "a search asking for nothing extra must report no additionalAttributes, got {body:?}"
    );

    // One that asks for the forms and the match rationale reports both, and the rationale
    // says WHERE each term was found.
    let detailed = search(
        &dz,
        &domain,
        json!({
            "searchScope": "ASSET",
            "searchText": "orders",
            "additionalAttributes": ["FORMS", "TEXT_MATCH_RATIONALE"],
        }),
    )
    .await;
    let (_, body) = items(&detailed)
        .into_iter()
        .next()
        .expect("the matching asset is reported");
    let additional = body
        .get("additionalAttributes")
        .cloned()
        .unwrap_or(Value::Null);
    let forms = additional
        .get("formsOutput")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        forms
            .first()
            .and_then(|form| form.get("formName"))
            .and_then(Value::as_str),
        Some("RelationalTableForm"),
        "expected the asset's stored form, got {additional:?}"
    );
    assert_eq!(
        additional.get("readOnlyFormsOutput"),
        Some(&json!([])),
        "an asset whose type defines no read-only form reports an empty list, got {additional:?}"
    );
    let text_matches = additional
        .get("matchRationale")
        .and_then(Value::as_array)
        .and_then(|rationale| rationale.first())
        .and_then(|item| item.get("textMatches"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let matched_name = text_matches
        .iter()
        .find(|item| item.get("attribute").and_then(Value::as_str) == Some("name"))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        matched_name.get("text").and_then(Value::as_str),
        Some("orders"),
        "the rationale must quote the text the term was found in, got {text_matches:?}"
    );
    assert_eq!(
        matched_name.get("matchOffsets"),
        Some(&json!([{ "startOffset": 0, "endOffset": 6 }])),
        "the rationale must report where the term was found, got {matched_name:?}"
    );
    // The term is in the description too, at the offset it stands at there.
    let matched_description = text_matches
        .iter()
        .find(|item| item.get("attribute").and_then(Value::as_str) == Some("description"))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        matched_description.get("matchOffsets"),
        Some(&json!([{ "startOffset": 4, "endOffset": 10 }])),
        "expected the offset of the term in the description, got {matched_description:?}"
    );
}

#[tokio::test]
async fn a_search_this_service_cannot_answer_is_refused_on_the_member_to_fix() {
    let dz = Emulator::new();
    let (domain, project) = domain_with_project(&dz, "search-refusals").await;
    glossary(&dz, &domain, &project, "a glossary", None).await;

    // Each row names a member the service cannot act on: a scope, sort, operator or
    // additional attribute that is no member of the enum the model declares for it.
    let refused: Vec<(&str, Value)> = vec![
        (
            "a searchScope that is no member of InventorySearchScope",
            json!({ "searchScope": "LISTING" }),
        ),
        (
            "a sort attribute no entry of the scope carries",
            json!({ "searchScope": "GLOSSARY", "sort": { "attribute": "nosuchattribute" } }),
        ),
        (
            "a sort order that is no member of SortOrder",
            json!({
                "searchScope": "GLOSSARY",
                "sort": { "attribute": "name", "order": "RANDOM" },
            }),
        ),
        (
            "a filter operator that is no member of FilterOperator",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "filter": {
                    "attribute": "name",
                    "value": "a glossary",
                    "operator": "NE",
                } },
            }),
        ),
        (
            "an unknown operator nested inside an and clause",
            json!({
                "searchScope": "GLOSSARY",
                "filters": { "and": [
                    { "filter": { "attribute": "name", "value": "a glossary" } },
                    { "filter": { "attribute": "status", "value": "ENABLED", "operator": "LIKE" } },
                ] },
            }),
        ),
        (
            "an additionalAttributes member the model does not declare",
            json!({ "searchScope": "GLOSSARY", "additionalAttributes": ["EVERYTHING"] }),
        ),
        (
            // A clause tree is walked to evaluate it, so one nested deeper than this
            // service walks is refused rather than driving that walk as deep as the
            // request says.
            "a filter clause tree nested deeper than the service walks",
            json!({ "searchScope": "GLOSSARY", "filters": nested_clause(64) }),
        ),
    ];
    for (label, body) in refused {
        let answer = search(&dz, &domain, body).await;
        assert_eq!(
            answer.status, 400,
            "case {label:?}: expected 400, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "ValidationException",
            "case {label:?}: expected ValidationException, got {:?}",
            answer.error_code
        );
    }

    // A clause tree within that depth is evaluated as written.
    let within = search(
        &dz,
        &domain,
        json!({ "searchScope": "GLOSSARY", "filters": nested_clause(10) }),
    )
    .await;
    assert_eq!(
        within.status, 200,
        "a clause nested within the depth the service walks: expected 200, got {} {:?}",
        within.status, within.body
    );
    assert_eq!(
        item_names(&within),
        vec!["a glossary"],
        "a nested clause must still keep the entry it names, got {:?}",
        item_names(&within)
    );

    // A domain this store serves none of is a domain the caller holds no permission on,
    // so the search is DENIED rather than answered as an empty inventory — and that is
    // decided before the request's own members are looked at.
    for (label, body) in [
        ("a well-formed search", json!({ "searchScope": "GLOSSARY" })),
        ("a search carrying a bad token", json!({ "searchScope": "GLOSSARY", "nextToken": "notatoken" })),
    ] {
        let denied = search(&dz, "dzd_nosuchdomain000", body).await;
        assert_eq!(
            denied.status, 403,
            "case {label:?}: expected 403, got {} {:?}",
            denied.status, denied.body
        );
        assert_eq!(
            denied.error_code, "AccessDeniedException",
            "case {label:?}: expected AccessDeniedException, got {:?}",
            denied.error_code
        );
    }
}
