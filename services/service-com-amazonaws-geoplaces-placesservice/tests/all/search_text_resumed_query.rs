// SPDX-License-Identifier: CC0-1.0

//! What a SearchText request that resumes a Suggest query may carry beside its
//! `QueryId`.
//!
//! The model states ONE exclusivity for the id — "Exactly one of the following
//! fields must be set: `QueryText` or `QueryId`" (`SearchTextRequest$QueryId`) —
//! so every other member of the request keeps the meaning its own documentation
//! gives it: the search area the request names
//! (`SearchTextRequest$BiasPosition`: "Exactly one of the following fields must be
//! set: `BiasPosition`, `Filter.BoundingBox`, or `Filter.Circle`") and the page
//! size it may ask for (`SearchTextRequest$MaxResults`: "An optional limit for the
//! number of results returned in a single call").
//!
//! The search-area group is required of the REQUEST, and a request names it
//! itself unless the query it resumes arrives already placed: an id "retains
//! context from the original Suggest request such as filters"
//! (`SuggestQueryResult$QueryId`), so a `QueryId` minted for a request that named
//! a search area carries that area and places the resumed query with it — which is
//! what [`crate::suggest_query_id_retained_context`] covers. Every id minted in
//! THIS suite is minted for a request that named no area, so each of its requests
//! names one itself, and a request that names none is refused.
//!
//! Each test is a TABLE whose rows differ along what its rule generalises over —
//! which KIND of search area the request names and how wide it is, which members
//! of the area group are set, the page size asked for, and how the query is NAMED
//! (by its text or by an id standing for it) — rather than along one request. The
//! emulator is driven as real HTTP through the same router the front door serves,
//! reusing the harness in [`crate::places_catalog`].

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_geoplaces_placesservice::state::decode_query_id;

use crate::catalog_coverage_and_position_resolution::{
    any_circle, assert_refusal, REASON_FIELD_VALIDATION_FAILED,
};
use crate::places_catalog::{
    assert_success, distance, items, place_ids, position, text, Emulator, WORLD_BOX,
};

/// SearchText's route (`POST /v2/search-text`, this crate's `OPERATIONS.md`).
const SEARCH_TEXT: &str = "/v2/search-text";

/// Suggest's route, which mints the `QueryId` SearchText resumes.
const SUGGEST: &str = "/v2/suggest";

/// The published bounds of `SearchTextRequest$MaxResults` (`range 1..100`); the
/// upper one is also the maximum length of `SearchTextResultItemList`
/// (`len 0..100`).
const MAX_RESULTS_MIN: i64 = 1;
/// See [`MAX_RESULTS_MIN`].
const MAX_RESULTS_MAX: i64 = 100;

/// The members of the search-area group, in the order `SearchTextRequest`
/// declares them — the order a group refusal names them in.
const AREA_GROUP: [&str; 3] = ["BiasPosition", "Filter.BoundingBox", "Filter.Circle"];

/// The refusal the area group carries on SearchText, which requires exactly one
/// of its members.
const EXACTLY_ONE_AREA: &str = "Exactly one of the following fields must be set: 'BiasPosition', \
                                'Filter.BoundingBox', 'Filter.Circle'.";

/// A `QueryId` Suggest minted for `query`, and the query TERM the id carries: the
/// query a SearchText request that hands the id back runs, so the same query named
/// the other way is `QueryText: term`.
pub(crate) async fn minted_query(emulator: &Emulator, query: &str) -> (String, String) {
    let suggested = emulator
        .post_ok("mint", SUGGEST, &json!({"QueryText": query}))
        .await;
    let query_id = items(&suggested)
        .iter()
        .filter_map(|item| item.get("Query").map(|query| text(query, "QueryId")))
        .find(|id| !id.is_empty())
        .unwrap_or_else(|| {
            panic!("case mint: expected Suggest to mint a QueryId for {query:?}, got {suggested}")
        });
    let resumed = decode_query_id(&query_id).unwrap_or_else(|| {
        panic!("case mint: expected {query_id:?} to be an id this service issued")
    });
    (query_id, resumed.term)
}

/// `base` with the members of `area` written beside it: the search area a
/// SearchText request has to name, added to a body that names the query.
pub(crate) fn with_area(base: &Value, area: &Value) -> Value {
    let mut body = base.clone();
    let members = body.as_object_mut().expect("an object body");
    for (name, value) in area.as_object().expect("an object search area") {
        members.insert(name.clone(), value.clone());
    }
    body
}

/// What a row expects of the places a search area admits, relative to the answer
/// the same query gives over a search area that excludes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admits {
    /// Every place the query matches, because the area excludes none of them.
    Everything,
    /// Only the places inside the area: some of the wide answer, never a place
    /// outside it.
    OnlyInside,
}

/// A row of the search-area table: the area a resumed query carries, and the
/// places it admits.
struct AreaRow {
    case: &'static str,
    area: Value,
    admits: Admits,
}

/// A resumed query is ANSWERED with the search area the model requires of every
/// SearchText request, and that area selects its results: a `QueryId` "will
/// preform a SearchText query with the improved query terms for the original
/// query" (`SearchTextRequest$QueryId`), so the id and the term it carries answer
/// identically, area for area.
///
/// The rows differ along the KIND of area (a bias position, a bounding box, a
/// circle) and along its WIDTH (one that excludes nothing, one drawn around a
/// single match), which is what the area rule generalises over.
#[tokio::test]
async fn a_resumed_query_is_answered_with_each_search_area_the_model_requires() {
    let emulator = Emulator::new();
    let (query_id, term) = minted_query(&emulator, "coffee shop").await;

    // The whole answer, over a search area that excludes nothing: the baseline
    // every row below is compared against.
    let world_box = json!({"Filter": {"BoundingBox": WORLD_BOX}});
    let wide = emulator
        .post_ok(
            "world-box",
            SEARCH_TEXT,
            &with_area(&json!({"QueryId": query_id}), &world_box),
        )
        .await;
    let wide_ids = place_ids(&wide);
    assert!(
        wide_ids.len() > 2,
        "case world-box: expected the resumed query {term:?} to answer with several places, \
         got {wide_ids:?}"
    );
    let anchor = position(&items(&wide)[0]);
    assert_eq!(
        anchor.len(),
        2,
        "case world-box: expected the first result to carry a [lng, lat] Position, got {anchor:?}"
    );
    let anchor_id = wide_ids[0].clone();
    // A box and a circle drawn around that one place: about 200 m of margin in
    // each direction, so the area admits the place it is drawn around and excludes
    // the matches elsewhere in the catalog.
    let margin = 0.002;
    let narrow_box = json!([
        anchor[0] - margin,
        anchor[1] - margin,
        anchor[0] + margin,
        anchor[1] + margin,
    ]);

    let rows = vec![
        AreaRow {
            case: "world-box",
            area: world_box.clone(),
            admits: Admits::Everything,
        },
        AreaRow {
            case: "whole-earth-circle",
            area: json!({"Filter": {"Circle": any_circle()}}),
            admits: Admits::Everything,
        },
        AreaRow {
            // A bias ranks results, it does not exclude them.
            case: "bias-at-a-match",
            area: json!({"BiasPosition": anchor}),
            admits: Admits::Everything,
        },
        AreaRow {
            case: "box-around-one-match",
            area: json!({"Filter": {"BoundingBox": narrow_box}}),
            admits: Admits::OnlyInside,
        },
        AreaRow {
            case: "circle-around-one-match",
            area: json!({"Filter": {"Circle": {"Center": anchor, "Radius": 500}}}),
            admits: Admits::OnlyInside,
        },
    ];

    let wide_set: BTreeSet<String> = wide_ids.iter().cloned().collect();
    for row in rows {
        let by_id = emulator
            .post_ok(
                row.case,
                SEARCH_TEXT,
                &with_area(&json!({"QueryId": query_id}), &row.area),
            )
            .await;
        let by_text = emulator
            .post_ok(
                row.case,
                SEARCH_TEXT,
                &with_area(&json!({"QueryText": term}), &row.area),
            )
            .await;
        let ids = place_ids(&by_id);
        assert_eq!(
            ids,
            place_ids(&by_text),
            "case {}: expected the id and the term it carries to answer with the same places, \
             got {ids:?} for the id and {:?} for the term",
            row.case,
            place_ids(&by_text)
        );
        assert!(
            !ids.is_empty(),
            "case {}: expected the resumed query to answer with places, got none",
            row.case
        );
        match row.admits {
            // An area that excludes nothing answers with every match. A bias
            // RANKS the matches (it is the reference point proximity is measured
            // from) rather than selecting them, so the comparison is over the set
            // of places, not the order they are served in.
            Admits::Everything => assert_eq!(
                ids.iter().cloned().collect::<BTreeSet<String>>(),
                wide_set,
                "case {}: expected an area that excludes nothing to admit every match, \
                 expected {wide_ids:?}, got {ids:?}",
                row.case
            ),
            Admits::OnlyInside => {
                assert!(
                    ids.len() < wide_ids.len() && ids.contains(&anchor_id),
                    "case {}: expected only the places inside the area, including \
                     {anchor_id:?}, out of {} matches, got {ids:?}",
                    row.case,
                    wide_ids.len()
                );
                for id in &ids {
                    assert!(
                        wide_set.contains(id),
                        "case {}: expected every place the area admits to be a match of the \
                         query, got {id:?}",
                        row.case
                    );
                }
            }
        }
    }

    // A bias is the point `Distance` is measured from, so a resumed query that
    // carries one reports the distance of each place from it: zero for the place
    // the bias sits on, more for the ones further away.
    let biased = emulator
        .post_ok(
            "bias-at-a-match",
            SEARCH_TEXT,
            &with_area(&json!({"QueryId": query_id}), &json!({"BiasPosition": anchor})),
        )
        .await;
    let distances: Vec<i64> = items(&biased).iter().map(distance).collect();
    assert_eq!(
        distances.first().copied(),
        Some(0),
        "case bias-at-a-match: expected the place the bias sits on to be reported at distance 0, \
         got {distances:?}"
    );
    assert!(
        distances.iter().any(|metres| *metres > 0),
        "case bias-at-a-match: expected the places away from the bias to carry their distance, \
         got {distances:?}"
    );
}

/// A row of the area-group table: which members of the group the request sets.
struct GroupRow {
    case: &'static str,
    /// `BiasPosition`, `Filter.BoundingBox`, `Filter.Circle`, in the group's order.
    set: [bool; 3],
}

/// "Exactly one of the following fields must be set: `BiasPosition`,
/// `Filter.BoundingBox`, or `Filter.Circle`" (`SearchTextRequest$BiasPosition`) is
/// stated for the REQUEST, so it holds however the request names its query: the
/// same combination of the group is refused — or answered — whether the query is
/// named by its text or by an id standing for it. The id every row here resumes
/// was minted for a request that named no area, so it places the query with
/// nothing and the request answers for the group itself.
///
/// The rows are every combination of the group a request can carry (none, each one
/// on its own, each pair, all three), each sent both ways, so no row's outcome can
/// come from matching one request's shape.
#[tokio::test]
async fn the_search_area_group_is_required_however_the_query_is_named() {
    let emulator = Emulator::new();
    let (query_id, term) = minted_query(&emulator, "coffee shop").await;

    let rows = [
        GroupRow {
            case: "none",
            set: [false, false, false],
        },
        GroupRow {
            case: "bias-only",
            set: [true, false, false],
        },
        GroupRow {
            case: "box-only",
            set: [false, true, false],
        },
        GroupRow {
            case: "circle-only",
            set: [false, false, true],
        },
        GroupRow {
            case: "bias-and-box",
            set: [true, true, false],
        },
        GroupRow {
            case: "bias-and-circle",
            set: [true, false, true],
        },
        GroupRow {
            case: "box-and-circle",
            set: [false, true, true],
        },
        GroupRow {
            case: "all-three",
            set: [true, true, true],
        },
    ];

    for row in rows {
        for (naming, query) in [
            ("query-text", json!({"QueryText": term})),
            ("query-id", json!({"QueryId": query_id})),
        ] {
            let case = format!("{naming}-{}", row.case);
            let mut area = json!({});
            let members = area.as_object_mut().expect("an object search area");
            if row.set[0] {
                members.insert("BiasPosition".to_string(), json!([-122.3493, 47.6205]));
            }
            let mut filter = json!({});
            let filter_members = filter.as_object_mut().expect("an object filter");
            if row.set[1] {
                filter_members.insert("BoundingBox".to_string(), json!(WORLD_BOX));
            }
            if row.set[2] {
                filter_members.insert("Circle".to_string(), any_circle());
            }
            if !filter_members.is_empty() {
                members.insert("Filter".to_string(), filter);
            }

            let call = emulator.post(SEARCH_TEXT, &with_area(&query, &area)).await;
            let present: Vec<&str> = AREA_GROUP
                .iter()
                .zip(row.set)
                .filter(|(_, set)| *set)
                .map(|(member, _)| *member)
                .collect();
            if present.len() == 1 {
                assert_success(&case, &call);
                continue;
            }
            // A request that set NONE of them could have satisfied the rule through
            // any one of them, so all three are named.
            let named = if present.is_empty() {
                AREA_GROUP.to_vec()
            } else {
                present
            };
            let fields: Vec<(String, String)> = named
                .iter()
                .map(|member| ((*member).to_string(), EXACTLY_ONE_AREA.to_string()))
                .collect();
            assert_refusal(
                &case,
                &call,
                REASON_FIELD_VALIDATION_FAILED,
                EXACTLY_ONE_AREA,
                &fields,
            );
        }
    }
}

/// `MaxResults` is "an optional limit for the number of results returned in a
/// single call" (`SearchTextRequest$MaxResults`) on a resumed query as on any
/// other: the page it asks for is the page it gets, the `NextToken` resumes after
/// it, and paging the whole answer at any size yields that answer once.
///
/// The rows differ along the page SIZE asked for — the published floor, a size in
/// between, one short of the whole answer, exactly it, and one past it — which is
/// what the page-size rule generalises over.
#[tokio::test]
async fn a_resumed_query_pages_at_the_max_results_it_asks_for() {
    let emulator = Emulator::new();
    let (query_id, term) = minted_query(&emulator, "coffee shop").await;
    let area = json!({"Filter": {"BoundingBox": WORLD_BOX}});

    // The whole answer, read at the published ceiling of `MaxResults`.
    let whole = emulator
        .post_ok(
            "ceiling",
            SEARCH_TEXT,
            &with_area(
                &json!({"QueryId": query_id, "MaxResults": MAX_RESULTS_MAX}),
                &area,
            ),
        )
        .await;
    let all = place_ids(&whole);
    assert!(
        all.len() > 2,
        "case ceiling: expected the resumed query {term:?} to answer with several places, \
         got {all:?}"
    );
    assert!(
        whole.get("NextToken").is_none(),
        "case ceiling: expected no NextToken when the page holds the whole answer, got {whole}"
    );

    let total = all.len() as i64;
    for size in [MAX_RESULTS_MIN, 2, total - 1, total, total + 1] {
        let case = format!("page-size-{size}");
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let mut body = with_area(&json!({"QueryId": query_id, "MaxResults": size}), &area);
            if let Some(token) = &token {
                body.as_object_mut()
                    .expect("an object body")
                    .insert("NextToken".to_string(), json!(token));
            }
            let page = emulator.post_ok(&case, SEARCH_TEXT, &body).await;
            let ids = place_ids(&page);
            let expected = (size as usize).min(all.len() - seen.len());
            assert_eq!(
                ids.len(),
                expected,
                "case {case}: expected a page of {expected} after {} items, got {ids:?}",
                seen.len()
            );
            seen.extend(ids);
            token = page
                .get("NextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
            pages += 1;
            assert!(
                pages <= all.len() + 1,
                "case {case}: expected paging to finish within {} pages, got {pages}",
                all.len() + 1
            );
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            seen, all,
            "case {case}: expected paging to yield the whole answer once, expected {all:?}, \
             got {seen:?}"
        );

        // The same page, for the same query named by its text: a page size means
        // the same thing whichever member names the query.
        let by_text = emulator
            .post_ok(
                &case,
                SEARCH_TEXT,
                &with_area(&json!({"QueryText": term, "MaxResults": size}), &area),
            )
            .await;
        let first_page: Vec<String> = all.iter().take(size as usize).cloned().collect();
        assert_eq!(
            place_ids(&by_text),
            first_page,
            "case {case}: expected the term to page like the id it was minted for, \
             expected {first_page:?}, got {:?}",
            place_ids(&by_text)
        );
    }
}

/// A row of the page-size bound table: the `MaxResults` a resumed query asks for,
/// and the rule it breaks — `None` when the value is inside the published range
/// and the request is answered.
struct BoundRow {
    case: &'static str,
    max_results: i64,
    refusal: Option<&'static str>,
}

/// `SearchTextRequest$MaxResults` is `range 1..100` on a resumed query as on any
/// other: a value inside the range is applied, and one outside it is refused on
/// the bound it broke — never on the member that named the query.
///
/// The rows are each published bound and one value past each of them.
#[tokio::test]
async fn a_resumed_query_holds_max_results_to_its_published_range() {
    let emulator = Emulator::new();
    let (query_id, _) = minted_query(&emulator, "coffee shop").await;
    let area = json!({"Filter": {"BoundingBox": WORLD_BOX}});

    let rows = [
        BoundRow {
            case: "below-the-floor",
            max_results: MAX_RESULTS_MIN - 1,
            refusal: Some("'MaxResults' must not be less than 1"),
        },
        BoundRow {
            case: "at-the-floor",
            max_results: MAX_RESULTS_MIN,
            refusal: None,
        },
        BoundRow {
            case: "at-the-ceiling",
            max_results: MAX_RESULTS_MAX,
            refusal: None,
        },
        BoundRow {
            case: "above-the-ceiling",
            max_results: MAX_RESULTS_MAX + 1,
            refusal: Some("'MaxResults' must not be greater than 100"),
        },
    ];

    for row in rows {
        let body = with_area(
            &json!({"QueryId": query_id, "MaxResults": row.max_results}),
            &area,
        );
        let call = emulator.post(SEARCH_TEXT, &body).await;
        match row.refusal {
            None => {
                assert_success(row.case, &call);
                let ids = place_ids(&call.json());
                assert!(
                    !ids.is_empty() && ids.len() <= row.max_results as usize,
                    "case {}: expected at most {} places and at least one, got {ids:?}",
                    row.case,
                    row.max_results
                );
            }
            Some(expected) => assert_refusal(
                row.case,
                &call,
                REASON_FIELD_VALIDATION_FAILED,
                expected,
                &[("MaxResults".to_string(), expected.to_string())],
            ),
        }
    }
}
