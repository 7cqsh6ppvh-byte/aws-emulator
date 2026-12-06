// SPDX-License-Identifier: CC0-1.0

//! What a Suggest-minted `QueryId` RETAINS of the request it was minted for, and
//! what a SearchText request that hands the id back is therefore answered with.
//!
//! "QueryId can be used to complete a follow up query through the SearchText API.
//! The QueryId retains context from the original Suggest request such as filters,
//! political view and language" (`SuggestQueryResult$QueryId`), and the id "will
//! preform a SearchText query with the improved query terms for the original query
//! made to the suggest API" (`SearchTextRequest$QueryId`). So an id stands for the
//! whole query the minting request asked: the term to match AND the shaping that
//! request gave it — which places it admits (`Filter.IncludeCountries` and the
//! search area it named), whose attribution they carry (`PoliticalView`) and which
//! language their text is rendered in (`Language`). Resuming the id runs THAT
//! query; the resuming request's own members, where it sets them, keep the meaning
//! their own documentation gives them.
//!
//! Each test is a TABLE whose rows differ along WHICH part of the shaping the id
//! carries — a country filter, each kind of search area, a political view in either
//! accepted form, a language — rather than along one request, and every row is read
//! against the same query named by its TERM and shaped the same way, and against
//! the unshaped query the id would stand for if the shaping were dropped. The
//! emulator is driven as real HTTP through the same router the front door serves,
//! reusing the harness in [`crate::places_catalog`].

use serde_json::{json, Value};

use crate::places_catalog::{
    assert_member_refusal, assert_success, distance, items, place_ids, position, text, Emulator,
};
use crate::search_text_query_id_other_members::{country, merged, world_area};
use crate::shared_search_area::metres_between;

/// Suggest's route, which mints the `QueryId` (`POST /v2/suggest`, this crate's
/// `OPERATIONS.md`).
const SUGGEST: &str = "/v2/suggest";

/// SearchText's route, which resumes it (`POST /v2/search-text`).
const SEARCH_TEXT: &str = "/v2/search-text";

/// The query every row mints an id for unless it names another: a category term
/// the seeded catalog holds places for in more than one country, so a retained
/// country filter has something to exclude.
const QUERY: &str = "coffee shop";

/// A query whose matches the catalog holds names for in other languages, so a
/// retained `Language` has something to render.
const LOCALIZED_QUERY: &str = "tourist attraction";

/// A box around one city's downtown: an area narrower than the catalog, which some
/// but not all of the query's matches sit inside.
const DOWNTOWN_BOX: [f64; 4] = [-122.36, 47.60, -122.33, 47.62];

/// A box around another country's city, for a resume that names a search area of
/// its own instead of the one its id retained.
const OTHER_CITY_BOX: [f64; 4] = [2.2, 48.8, 2.45, 48.92];

/// The anchor a circle is drawn around and a bias is measured from.
const ANCHOR: [f64; 2] = [-122.349_358, 47.620_506];

/// A circle around [`ANCHOR`], in metres (`FilterCircle$Radius`).
fn anchor_circle() -> Value {
    json!({"Center": ANCHOR, "Radius": 2_000_i64})
}

/// The `QueryId` Suggest mints for `query` under `shape`, and the TERM it stands
/// for — the `Title` the suggestion reports, which is the query a SearchText
/// request naming the term by hand would send.
async fn minted(emulator: &Emulator, case: &str, query: &str, shape: &Value) -> (String, String) {
    let body = merged(&json!({"QueryText": query}), shape);
    let call = emulator.post(SUGGEST, &body).await;
    assert_success(case, &call);
    let suggested = call.json();
    items(&suggested)
        .iter()
        .find_map(|item| {
            let id = item.get("Query").map(|result| text(result, "QueryId"))?;
            (!id.is_empty()).then(|| (id, text(item, "Title")))
        })
        .unwrap_or_else(|| {
            panic!("case {case}: expected Suggest to mint a QueryId for {query:?}, got {suggested}")
        })
}

/// A SearchText answer, required to be a success.
async fn searched(emulator: &Emulator, case: &str, body: &Value) -> Value {
    let call = emulator.post(SEARCH_TEXT, body).await;
    assert_success(case, &call);
    call.json()
}

/// A row of the retained-context table: the members the Suggest request shaped its
/// query with, and the members the resuming request names of its own.
struct ShapeRow {
    case: &'static str,
    /// The query the id is minted for.
    query: &'static str,
    /// What the minting request shaped the query with — the context the id has to
    /// retain.
    shape: Value,
    /// What the resuming request names beside the id: a search area, for a row
    /// whose shaping retained none (SearchText requires exactly one member of the
    /// area group, `SearchTextRequest$BiasPosition`).
    resume: Value,
    /// Does the shaping change the answer? Only the row that shapes NOTHING leaves
    /// the unshaped query's answer untouched.
    shapes_the_answer: bool,
}

/// Every part of the shaping the model names, one row each, plus the kinds of
/// search area a request can name and a row that shapes nothing at all.
fn shape_rows() -> Vec<ShapeRow> {
    vec![
        ShapeRow {
            case: "nothing-shaped",
            query: QUERY,
            shape: json!({}),
            resume: world_area(),
            shapes_the_answer: false,
        },
        ShapeRow {
            case: "include-countries-alpha-3",
            query: QUERY,
            shape: json!({"Filter": {"IncludeCountries": ["FRA"]}}),
            resume: world_area(),
            shapes_the_answer: true,
        },
        ShapeRow {
            // "Countries are represented by either their alpha-2 or alpha-3
            // character codes" (`SuggestFilter$IncludeCountries`).
            case: "include-countries-alpha-2",
            query: QUERY,
            shape: json!({"Filter": {"IncludeCountries": ["US"]}}),
            resume: world_area(),
            shapes_the_answer: true,
        },
        ShapeRow {
            case: "include-countries-several",
            query: QUERY,
            shape: json!({"Filter": {"IncludeCountries": ["FRA", "USA"]}}),
            resume: world_area(),
            shapes_the_answer: false,
        },
        ShapeRow {
            case: "political-view-alpha-3",
            query: QUERY,
            shape: json!({"PoliticalView": "IND"}),
            resume: world_area(),
            shapes_the_answer: true,
        },
        ShapeRow {
            case: "political-view-alpha-2",
            query: QUERY,
            shape: json!({"PoliticalView": "FR"}),
            resume: world_area(),
            shapes_the_answer: true,
        },
        ShapeRow {
            case: "language",
            query: LOCALIZED_QUERY,
            shape: json!({"Language": "en"}),
            resume: world_area(),
            shapes_the_answer: true,
        },
        ShapeRow {
            // "If there is no data for the result in the requested language, data
            // will be returned in the default language for the entry"
            // (`SuggestRequest$Language`), and a tag is matched by lookup, so a
            // tag with a region subtag selects the language's own text.
            case: "language-with-region-subtag",
            query: LOCALIZED_QUERY,
            shape: json!({"Language": "en-GB"}),
            resume: world_area(),
            shapes_the_answer: true,
        },
        ShapeRow {
            // The retained search area PLACES the resumed query, so the resuming
            // request names none of the area group itself.
            case: "bounding-box",
            query: QUERY,
            shape: json!({"Filter": {"BoundingBox": DOWNTOWN_BOX}}),
            resume: json!({}),
            shapes_the_answer: true,
        },
        ShapeRow {
            case: "circle",
            query: QUERY,
            shape: json!({"Filter": {"Circle": anchor_circle()}}),
            resume: json!({}),
            shapes_the_answer: true,
        },
        ShapeRow {
            case: "bias-position",
            query: QUERY,
            shape: json!({"BiasPosition": ANCHOR}),
            resume: json!({}),
            shapes_the_answer: true,
        },
        ShapeRow {
            case: "every-part-at-once",
            query: LOCALIZED_QUERY,
            shape: json!({
                "Filter": {"IncludeCountries": ["FRA"], "BoundingBox": OTHER_CITY_BOX},
                "PoliticalView": "FR",
                "Language": "en",
            }),
            resume: json!({}),
            shapes_the_answer: true,
        },
    ]
}

/// A resumed query is the query the Suggest request asked, SHAPED AS IT SHAPED IT:
/// the id answers exactly as the term it stands for answers under the same shaping,
/// and — for every row that shaped anything — not as the unshaped term does.
#[tokio::test]
async fn a_query_id_resumes_the_query_as_the_suggest_request_shaped_it() {
    let emulator = Emulator::new();

    for row in shape_rows() {
        let (query_id, term) = minted(&emulator, row.case, row.query, &row.shape).await;

        // The id alone (plus whatever area the row's shaping did not retain): the
        // query as the id carries it.
        let by_id = searched(
            &emulator,
            row.case,
            &merged(&json!({"QueryId": query_id}), &row.resume),
        )
        .await;
        assert!(
            !items(&by_id).is_empty(),
            "case {}: expected the resumed query {term:?} to answer with places, got {by_id}",
            row.case
        );

        // The same query named by its TERM and shaped the same way by hand: what
        // the id stands for.
        let by_term = searched(
            &emulator,
            row.case,
            &merged(&merged(&json!({"QueryText": term}), &row.shape), &row.resume),
        )
        .await;
        assert_eq!(
            by_id, by_term,
            "case {}: expected the id to answer as the term it stands for shaped by {}, \
             got {by_id} for the id and {by_term} for the term",
            row.case, row.shape
        );

        // The term with NO shaping: the answer the id would give if the context it
        // retains were dropped.
        let unshaped = searched(
            &emulator,
            row.case,
            &merged(&json!({"QueryText": term}), &world_area()),
        )
        .await;
        if row.shapes_the_answer {
            assert_ne!(
                by_id, unshaped,
                "case {}: expected the shaping {} to reach the resumed query, got the \
                 unshaped answer {unshaped}",
                row.case, row.shape
            );
        } else {
            assert_eq!(
                by_id, unshaped,
                "case {}: expected a shaping that excludes nothing to answer as the \
                 unshaped query, expected {unshaped}, got {by_id}",
                row.case
            );
        }
    }
}

/// A row of the retained-filter table: the country codes the minting request
/// filtered by, and the alpha-3 code every place the resumed query answers with
/// must carry.
struct CountryRow {
    case: &'static str,
    codes: Value,
    expected: &'static str,
}

/// "A list of countries that all results must be in"
/// (`SuggestFilter$IncludeCountries`) reaches the resumed query: every place it
/// answers with is in one of the countries the minting request named, and the
/// places the filter excludes are places the same query answers with unfiltered.
///
/// The rows differ along the FORM the codes were named in (alpha-2, alpha-3) and
/// along which country they select, which is what the filter rule generalises over.
#[tokio::test]
async fn a_resumed_query_admits_only_the_countries_the_minting_request_named() {
    let emulator = Emulator::new();
    let rows = [
        CountryRow {
            case: "alpha-3-france",
            codes: json!(["FRA"]),
            expected: "FRA",
        },
        CountryRow {
            case: "alpha-2-france",
            codes: json!(["FR"]),
            expected: "FRA",
        },
        CountryRow {
            case: "alpha-3-united-states",
            codes: json!(["USA"]),
            expected: "USA",
        },
        CountryRow {
            case: "alpha-2-united-states",
            codes: json!(["US"]),
            expected: "USA",
        },
    ];

    // The whole answer, with no country filter anywhere: what each row's filter
    // selects out of.
    let (unfiltered_id, term) = minted(&emulator, "unfiltered", QUERY, &json!({})).await;
    let unfiltered = searched(
        &emulator,
        "unfiltered",
        &merged(&json!({"QueryId": unfiltered_id}), &world_area()),
    )
    .await;
    let everywhere = place_ids(&unfiltered);

    for row in rows {
        let shape = json!({"Filter": {"IncludeCountries": row.codes}});
        let (query_id, filtered_term) = minted(&emulator, row.case, QUERY, &shape).await;
        assert_eq!(
            filtered_term, term,
            "case {}: expected the same query term however the minting request was \
             filtered, expected {term:?}, got {filtered_term:?}",
            row.case
        );

        let answered = searched(
            &emulator,
            row.case,
            &merged(&json!({"QueryId": query_id}), &world_area()),
        )
        .await;
        let found = items(&answered);
        assert!(
            !found.is_empty(),
            "case {}: expected the resumed query to answer with places in {}, got {answered}",
            row.case,
            row.expected
        );
        for item in &found {
            assert_eq!(
                country(item),
                row.expected,
                "case {}: expected every place to be in {}, got {:?} for {:?}",
                row.case,
                row.expected,
                country(item),
                text(item, "Title")
            );
        }
        let ids = place_ids(&answered);
        assert!(
            ids.len() < everywhere.len() && ids.iter().all(|id| everywhere.contains(id)),
            "case {}: expected the filter to keep some but not all of the {} matches, \
             got {ids:?}",
            row.case,
            everywhere.len()
        );
    }
}

/// What a retained search area does to the places a resumed query answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admits {
    /// Only the places inside the area: some, but not all, of the wide answer.
    OnlyInside,
    /// Every place of the wide answer, each measured from the position the query
    /// was biased towards — a bias ranks and measures, it excludes nothing.
    EveryMatchMeasured,
}

/// A row of the retained-area table: the area the minting request named, and what
/// it admits.
struct AreaRow {
    case: &'static str,
    shape: Value,
    admits: Admits,
}

/// The search area the minting request named travels inside the id: a resumed query
/// runs INSIDE that area without the resuming request naming one, which is the
/// group requirement satisfied ("Exactly one of the following fields must be set:
/// BiasPosition, Filter.BoundingBox, or Filter.Circle",
/// `SearchTextRequest$BiasPosition`) by the area the id carries.
///
/// The rows are each KIND of area the group models — a box, a circle, a bias
/// position — which is what the area rule generalises over.
#[tokio::test]
async fn a_resumed_query_runs_inside_the_search_area_the_minting_request_named() {
    let emulator = Emulator::new();
    let rows = [
        AreaRow {
            case: "bounding-box",
            shape: json!({"Filter": {"BoundingBox": DOWNTOWN_BOX}}),
            admits: Admits::OnlyInside,
        },
        AreaRow {
            case: "circle",
            shape: json!({"Filter": {"Circle": anchor_circle()}}),
            admits: Admits::OnlyInside,
        },
        AreaRow {
            case: "bias-position",
            shape: json!({"BiasPosition": ANCHOR}),
            admits: Admits::EveryMatchMeasured,
        },
    ];

    // The whole answer, over an area that excludes nothing.
    let (wide_id, _) = minted(&emulator, "wide", QUERY, &json!({})).await;
    let wide = searched(
        &emulator,
        "wide",
        &merged(&json!({"QueryId": wide_id}), &world_area()),
    )
    .await;
    let everywhere = place_ids(&wide);

    for row in rows {
        let (query_id, _) = minted(&emulator, row.case, QUERY, &row.shape).await;
        // The resuming request names NO member of the area group: the area the id
        // retained is the one the query runs inside.
        let answered = searched(&emulator, row.case, &json!({"QueryId": query_id})).await;
        let found = items(&answered);
        assert!(
            !found.is_empty(),
            "case {}: expected the retained area to place the resumed query, got {answered}",
            row.case
        );
        let ids = place_ids(&answered);
        match row.admits {
            Admits::OnlyInside => {
                assert!(
                    ids.len() < everywhere.len() && ids.iter().all(|id| everywhere.contains(id)),
                    "case {}: expected some but not all of the {} matches, got {ids:?}",
                    row.case,
                    everywhere.len()
                );
                for item in &found {
                    let at = position(item);
                    assert!(
                        inside(&row.shape, &at),
                        "case {}: expected every place to sit inside {}, got {at:?} for {:?}",
                        row.case,
                        row.shape,
                        text(item, "Title")
                    );
                }
            }
            Admits::EveryMatchMeasured => {
                assert_eq!(
                    ids.len(),
                    everywhere.len(),
                    "case {}: expected a bias to exclude nothing out of {} matches, got {ids:?}",
                    row.case,
                    everywhere.len()
                );
                assert!(
                    found.iter().any(|item| distance(item) > 0),
                    "case {}: expected the resumed query to be measured from the retained \
                     bias, got {answered}",
                    row.case
                );
            }
        }
    }
}

/// Is `at` inside the area a row's shaping named? A box contains a position when
/// the position is within both of its spans; a circle, when it is no farther from
/// the centre than its radius (measured on the sphere, as the service measures).
fn inside(shape: &Value, at: &[f64]) -> bool {
    let filter = shape.get("Filter").cloned().unwrap_or(json!({}));
    let numbers = |value: Option<&Value>| -> Vec<f64> {
        value
            .and_then(Value::as_array)
            .map(|values| values.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default()
    };
    let corners = numbers(filter.get("BoundingBox"));
    if corners.len() == 4 {
        return at.len() == 2
            && at[0] >= corners[0]
            && at[0] <= corners[2]
            && at[1] >= corners[1]
            && at[1] <= corners[3];
    }
    if let Some(circle) = filter.get("Circle") {
        let center = numbers(circle.get("Center"));
        let radius = circle.get("Radius").and_then(Value::as_f64).unwrap_or(0.0);
        return at.len() == 2
            && center.len() == 2
            && metres_between([center[0], center[1]], [at[0], at[1]]) <= radius;
    }
    true
}

/// A row of the retained view-and-language table: what the minting request asked
/// for, and the alpha-3 political view every result of the resumed query is
/// attributed under (`None` for a row that asked for no view).
struct RenderRow {
    case: &'static str,
    shape: Value,
    query: &'static str,
    view: Option<&'static str>,
}

/// A resumed query is attributed under the political view, and rendered in the
/// language, the minting request asked for: "the political view applies to the
/// results of the request" (`SuggestRequest$PoliticalView`) and `Language` names
/// "language codes for the results to be rendered in", and the id retains both.
///
/// The rows differ along the FORM the view was named in (alpha-2, alpha-3), along
/// the language asked for, and along asking for one of them alone or both at once.
#[tokio::test]
async fn a_resumed_query_is_attributed_and_rendered_as_the_minting_request_asked() {
    let emulator = Emulator::new();
    let rows = [
        RenderRow {
            case: "view-alpha-3",
            shape: json!({"PoliticalView": "IND"}),
            query: QUERY,
            view: Some("IND"),
        },
        RenderRow {
            case: "view-alpha-2",
            shape: json!({"PoliticalView": "FR"}),
            query: QUERY,
            view: Some("FRA"),
        },
        RenderRow {
            case: "language-only",
            shape: json!({"Language": "en"}),
            query: LOCALIZED_QUERY,
            view: None,
        },
        RenderRow {
            case: "view-and-language",
            shape: json!({"PoliticalView": "JPN", "Language": "es"}),
            query: LOCALIZED_QUERY,
            view: Some("JPN"),
        },
    ];

    for row in rows {
        let (query_id, term) = minted(&emulator, row.case, row.query, &row.shape).await;
        let answered = searched(
            &emulator,
            row.case,
            &merged(&json!({"QueryId": query_id}), &world_area()),
        )
        .await;
        let found = items(&answered);
        assert!(
            !found.is_empty(),
            "case {}: expected the resumed query to answer with places, got {answered}",
            row.case
        );

        for item in &found {
            match row.view {
                Some(expected) => assert_eq!(
                    text(item, "PoliticalView"),
                    expected,
                    "case {}: expected every result attributed under {expected}, got {:?} \
                     for {:?}",
                    row.case,
                    text(item, "PoliticalView"),
                    text(item, "Title")
                ),
                None => assert!(
                    item.get("PoliticalView").is_none(),
                    "case {}: expected no attribution on a query minted under no view, \
                     got {:?}",
                    row.case,
                    item.get("PoliticalView")
                ),
            }
        }

        // The language the id retained is the language the results are rendered
        // in: the same term asked for in that language reports the same text, and
        // the term asked for in no language reports the entries' own.
        let titles: Vec<String> = found.iter().map(|item| text(item, "Title")).collect();
        let rendered = searched(
            &emulator,
            row.case,
            &merged(&merged(&json!({"QueryText": term}), &row.shape), &world_area()),
        )
        .await;
        let expected: Vec<String> = items(&rendered)
            .iter()
            .map(|item| text(item, "Title"))
            .collect();
        assert_eq!(
            titles, expected,
            "case {}: expected the retained rendering {}, expected {expected:?}, got {titles:?}",
            row.case, row.shape
        );
        if row.shape.get("Language").is_some() {
            let own = searched(
                &emulator,
                row.case,
                &merged(&json!({"QueryText": term}), &world_area()),
            )
            .await;
            let defaults: Vec<String> = items(&own)
                .iter()
                .map(|item| text(item, "Title"))
                .collect();
            assert_ne!(
                titles, defaults,
                "case {}: expected the retained language to render the results, got the \
                 entries' own text {defaults:?}",
                row.case
            );
        }
    }
}

/// A row of the precedence table: the member the resuming request names of its own,
/// and the member the id retained for the same dimension.
struct OverrideRow {
    case: &'static str,
    /// The member the MINTING request shaped the query with.
    shape: Value,
    /// The member the RESUMING request names instead.
    resume: Value,
}

/// A member the resuming request names of its own governs its own dimension: the
/// model states one exclusivity for a `QueryId` — "Exactly one of the following
/// fields must be set: QueryText or QueryId" (`SearchTextRequest$QueryId`) — so
/// every other member keeps the meaning its own documentation gives it, and the
/// context the id retained applies where the request names no such member.
///
/// The rows are each dimension a request can name twice — the countries, the search
/// area, the political view, the language — so none of them is answered from the
/// id where the caller said otherwise.
#[tokio::test]
async fn the_resuming_request_s_own_members_shape_the_query_over_the_retained_ones() {
    let emulator = Emulator::new();
    let rows = [
        OverrideRow {
            case: "include-countries",
            shape: json!({"Filter": {"IncludeCountries": ["FRA"]}}),
            resume: json!({"Filter": {"IncludeCountries": ["USA"]}}),
        },
        OverrideRow {
            case: "bounding-box",
            shape: json!({"Filter": {"BoundingBox": DOWNTOWN_BOX}}),
            resume: json!({"Filter": {"BoundingBox": OTHER_CITY_BOX}}),
        },
        OverrideRow {
            case: "circle-over-a-box",
            shape: json!({"Filter": {"BoundingBox": OTHER_CITY_BOX}}),
            resume: json!({"Filter": {"Circle": anchor_circle()}}),
        },
        OverrideRow {
            case: "political-view",
            shape: json!({"PoliticalView": "IND"}),
            resume: json!({"PoliticalView": "JPN"}),
        },
        OverrideRow {
            case: "language",
            shape: json!({"Language": "en"}),
            resume: json!({"Language": "es"}),
        },
    ];

    for row in rows {
        let query = if row.case == "language" {
            LOCALIZED_QUERY
        } else {
            QUERY
        };
        let (query_id, term) = minted(&emulator, row.case, query, &row.shape).await;
        // A row that overrides a dimension OTHER than the search area still has to
        // name an area, and names the one that excludes nothing.
        let area = if row.resume.get("Filter").is_some_and(|filter| {
            filter.get("BoundingBox").is_some() || filter.get("Circle").is_some()
        }) {
            json!({})
        } else {
            world_area()
        };

        let by_id = searched(
            &emulator,
            row.case,
            &merged(&merged(&json!({"QueryId": query_id}), &row.resume), &area),
        )
        .await;
        // What the resuming request asked for, named by the term by hand: the
        // request's own member, and nothing of the shaping it replaced.
        let by_term = searched(
            &emulator,
            row.case,
            &merged(&merged(&json!({"QueryText": term}), &row.resume), &area),
        )
        .await;
        assert_eq!(
            by_id, by_term,
            "case {}: expected the request's own {} to govern, got {by_id} for the id and \
             {by_term} for the term",
            row.case, row.resume
        );
        assert!(
            !items(&by_id).is_empty(),
            "case {}: expected the overridden query to answer with places, got {by_id}",
            row.case
        );

        // And it really replaced the retained one: the answer is not the one the
        // retained member would have given.
        let retained = searched(
            &emulator,
            row.case,
            &merged(&merged(&json!({"QueryText": term}), &row.shape), &world_area()),
        )
        .await;
        assert_ne!(
            by_id, retained,
            "case {}: expected the request's own {} to answer differently from the \
             retained {}, got {by_id} for both",
            row.case, row.resume, row.shape
        );
    }
}

/// A row of the malformed-context table: the retained context an id spells, and
/// whether a Suggest request could have shaped a query with it — a context one
/// could is resumed, and one no request could is refused.
struct ContextRow {
    case: &'static str,
    retained: String,
    refused: bool,
}

/// The published bounds of `LanguageTag` (`len 2..35`), the member a retained
/// `Language` carries.
const LANGUAGE_TAG_MIN: usize = 2;
/// See [`LANGUAGE_TAG_MIN`].
const LANGUAGE_TAG_MAX: usize = 35;

/// The published bounds of `FilterCircle$Radius` (`range 1..21000000`), in metres.
const CIRCLE_RADIUS_MIN: i64 = 1;
/// See [`CIRCLE_RADIUS_MIN`].
const CIRCLE_RADIUS_MAX: i64 = 21_000_000;

/// The published ceiling of `SearchTextRequest$QueryId` (`len 1..500`).
const QUERY_ID_MAX: usize = 500;

/// The refusal an id this service never issued carries, as
/// [`crate::catalog_coverage_and_position_resolution`] reads it too.
const INVALID_ID: &str = "'QueryId' must be a valid ID.";

/// A `QueryId` carries the retained context as DATA the service reads back, so an
/// id spelling a context no Suggest request could have shaped a query with is an id
/// this service never issued: it is refused, never resumed as if it shaped nothing.
///
/// The rows differ along WHICH part of the context is unaskable — a member no
/// request declares, a coordinate list of the wrong length, a coordinate outside
/// the coordinate contract, a language tag under the published floor, a country code
/// naming no country — with a well-formed context as the row that is answered.
#[tokio::test]
async fn an_id_whose_retained_context_no_request_could_ask_for_is_refused() {
    let emulator = Emulator::new();
    // A `QueryId` is opaque to a caller; these are built the way a minted one is,
    // which is what lets a row spell a context no mint produces.
    let id_carrying = |retained: &str| {
        hex::encode(format!(
            "SuggestQuery\u{1f}Category\u{1f}Coffee Shop\u{1f}{retained}"
        ))
    };

    let rows = [
        ContextRow {
            case: "well-formed",
            retained: "IncludeCountries=FRA\u{1e}PoliticalView=FRA\u{1e}Language=fr".to_string(),
            refused: false,
        },
        ContextRow {
            case: "nothing-retained",
            retained: String::new(),
            refused: false,
        },
        ContextRow {
            case: "a-member-no-request-declares",
            retained: "TravelMode=Truck".to_string(),
            refused: true,
        },
        ContextRow {
            case: "no-value-at-all",
            retained: "Language".to_string(),
            refused: true,
        },
        ContextRow {
            // `BoundingBox` is `len 4..4` and `Position` is `len 2..2`.
            case: "a-box-of-three-corners",
            retained: "BoundingBox=-122.36,47.60,-122.33".to_string(),
            refused: true,
        },
        ContextRow {
            case: "a-bias-of-one-coordinate",
            retained: "BiasPosition=-122.36".to_string(),
            refused: true,
        },
        ContextRow {
            // Latitude is within [-90, 90] in WGS 84 format.
            case: "a-bias-off-the-globe",
            retained: "BiasPosition=-122.36,91".to_string(),
            refused: true,
        },
        ContextRow {
            case: "a-language-at-the-floor",
            retained: format!("Language={}", "a".repeat(LANGUAGE_TAG_MIN)),
            refused: false,
        },
        ContextRow {
            case: "a-language-under-the-floor",
            retained: format!("Language={}", "a".repeat(LANGUAGE_TAG_MIN - 1)),
            refused: true,
        },
        ContextRow {
            case: "a-language-at-the-ceiling",
            retained: format!("Language={}", "a".repeat(LANGUAGE_TAG_MAX)),
            refused: false,
        },
        ContextRow {
            case: "a-language-past-the-ceiling",
            retained: format!("Language={}", "a".repeat(LANGUAGE_TAG_MAX + 1)),
            refused: true,
        },
        ContextRow {
            // A `PoliticalView` is "the alpha-2 or alpha-3 character code" of a
            // country, so a code ISO 3166-1 assigns to none names no view.
            case: "a-view-naming-no-country",
            retained: "PoliticalView=ZZZ".to_string(),
            refused: true,
        },
        ContextRow {
            // `CountryCode` is `pattern ^([A-Z]{2}|[A-Z]{3})$`.
            case: "a-country-code-of-four-letters",
            retained: "IncludeCountries=FRAN".to_string(),
            refused: true,
        },
        ContextRow {
            case: "a-country-code-in-lower-case",
            retained: "IncludeCountries=fra".to_string(),
            refused: true,
        },
        ContextRow {
            // `CountryCodeList` is `uniqueItems`.
            case: "the-same-country-twice",
            retained: "IncludeCountries=FRA,USA,FRA".to_string(),
            refused: true,
        },
        ContextRow {
            // `FilterCircle$Radius` is `range 1..21000000` metres.
            case: "a-circle-at-the-radius-floor",
            retained: format!("Circle=-122.349358,47.620506/{}", CIRCLE_RADIUS_MIN),
            refused: false,
        },
        ContextRow {
            case: "a-circle-under-the-radius-floor",
            retained: format!("Circle=-122.349358,47.620506/{}", CIRCLE_RADIUS_MIN - 1),
            refused: true,
        },
        ContextRow {
            case: "a-circle-at-the-radius-ceiling",
            retained: format!("Circle=-122.349358,47.620506/{}", CIRCLE_RADIUS_MAX),
            refused: false,
        },
        ContextRow {
            case: "a-circle-past-the-radius-ceiling",
            retained: format!("Circle=-122.349358,47.620506/{}", CIRCLE_RADIUS_MAX + 1),
            refused: true,
        },
        ContextRow {
            case: "the-same-member-twice",
            retained: "Language=fr\u{1e}Language=es".to_string(),
            refused: true,
        },
    ];

    for row in rows {
        let query_id = id_carrying(&row.retained);
        let body = merged(&json!({"QueryId": query_id}), &world_area());
        let call = emulator.post(SEARCH_TEXT, &body).await;
        if row.refused {
            assert_member_refusal(row.case, &call, "QueryId", INVALID_ID);
        } else {
            assert_success(row.case, &call);
            assert!(
                !items(&call.json()).is_empty(),
                "case {}: expected the id to resume the query it carries, got {}",
                row.case,
                call.json()
            );
        }
    }

    // An id longer than a `QueryId` may be (`SearchTextRequest$QueryId`,
    // `len 1..500`) is refused on that published bound, before any of it is read
    // back: every row above is read back only because its id fits that ceiling.
    let past_the_ceiling = "a".repeat(QUERY_ID_MAX + 1);
    let call = emulator
        .post(
            SEARCH_TEXT,
            &merged(&json!({"QueryId": past_the_ceiling}), &world_area()),
        )
        .await;
    assert_member_refusal(
        "past-the-id-ceiling",
        &call,
        "QueryId",
        &format!("'QueryId' must have a length of at most {QUERY_ID_MAX}"),
    );
}
