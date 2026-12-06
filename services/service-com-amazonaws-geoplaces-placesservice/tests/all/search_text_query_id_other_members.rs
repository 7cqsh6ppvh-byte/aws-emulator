// SPDX-License-Identifier: CC0-1.0

//! What a SearchText request that names its query by a `QueryId` may carry BESIDE
//! the id.
//!
//! The model states exactly ONE exclusivity for the id — "Exactly one of the
//! following fields must be set: `QueryText` or `QueryId`"
//! (`SearchTextRequest$QueryId`) — so `QueryText` is the only member a `QueryId`
//! request may not also set, and every OTHER member of `SearchTextRequest` keeps
//! the meaning its own documentation gives it: the page size it asks for
//! (`SearchTextRequest$MaxResults`, "an optional limit for the number of results
//! returned in a single call"), the page it resumes at
//! (`SearchTextRequest$NextToken`), the countries results must be in
//! (`SearchTextFilter$IncludeCountries`), the extra per-result values it asks for
//! (`SearchTextRequest$AdditionalFeatures`), the language results are rendered in,
//! the political view they are attributed under, the tier the call is charged in
//! and the travel mode that shapes relevance.
//!
//! Each test is a TABLE whose rows differ along WHICH member accompanies the id —
//! and, for each, along what that member does to the answer — rather than along one
//! request, and every row is sent both ways: by the id, and by the query term the id
//! carries. The emulator is driven as real HTTP through the same router the front
//! door serves, reusing the harness in [`crate::places_catalog`].

use serde_json::{json, Value};

use crate::catalog_coverage_and_position_resolution::{
    assert_refusal, REASON_FIELD_VALIDATION_FAILED,
};
use crate::places_catalog::{
    assert_success, items, place_ids, text, Emulator, PRICING_BUCKET_HEADER, WORLD_BOX,
};
use crate::search_text_resumed_query::minted_query;

/// SearchText's route (`POST /v2/search-text`, this crate's `OPERATIONS.md`).
const SEARCH_TEXT: &str = "/v2/search-text";

/// The query whose Suggest-minted id every row resumes: a category term the seeded
/// catalog holds places for in more than one country, so a row that filters by
/// country has something to exclude.
const QUERY: &str = "coffee shop";

/// The refusal a request that named its query BOTH ways carries — the ONE
/// exclusivity `SearchTextRequest$QueryId` states.
const ONLY_ONE_QUERY: &str = "Only one of the following fields may be set: 'QueryId', 'QueryText'.";

/// A search area that excludes nothing, so a row's own member is the only thing
/// selecting its answer. SearchText requires exactly one member of the area group
/// however the query is named (`SearchTextRequest$BiasPosition`), which
/// [`crate::search_text_resumed_query`] covers.
pub(crate) fn world_area() -> Value {
    json!({"Filter": {"BoundingBox": WORLD_BOX}})
}

/// `base` with the members of `extra` written over it, merging `Filter` member by
/// member so a row's filter and the search area can live in the same request.
pub(crate) fn merged(base: &Value, extra: &Value) -> Value {
    let mut body = base.clone();
    let members = body.as_object_mut().expect("an object body");
    for (name, value) in extra.as_object().expect("an object fragment") {
        match (members.get_mut(name), value.as_object()) {
            (Some(Value::Object(held)), Some(added)) => {
                for (nested, value) in added {
                    held.insert(nested.clone(), value.clone());
                }
            }
            _ => {
                members.insert(name.clone(), value.clone());
            }
        }
    }
    body
}

/// What a member does to the places the answer holds, relative to the whole answer
/// the same query gives with no member of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    /// Every place of the answer, in the same order: a member that shapes how a
    /// result is RENDERED, priced or ranked selects none of them away.
    EveryMatch,
    /// The first `n` places of the answer: the page a `MaxResults` sized.
    FirstPage(usize),
    /// The places from the `n`th on: the page a `NextToken` resumes at.
    PageFrom(usize),
    /// Only the places in the named country (`Address.Country.Code3`), which is
    /// fewer than the whole answer.
    OnlyIn(&'static str),
}

/// A row of the member table: the member set beside the query, and what it does.
struct MemberRow {
    case: &'static str,
    /// The request members this row adds beside the one that names the query.
    member: Value,
    effect: Effect,
}

/// `Address.Country.Code3` of one result item.
pub(crate) fn country(item: &Value) -> String {
    item.get("Address")
        .and_then(|address| address.get("Country"))
        .map(|country| text(country, "Code3"))
        .unwrap_or_default()
}

/// Every member `SearchTextRequest` declares beside the pair that names the query,
/// as `smithy_query` (query=shape, shape=SearchTextRequest) lists them:
/// `MaxResults`, `BiasPosition`, `Filter` (`BoundingBox`, `Circle`,
/// `IncludeCountries`), `AdditionalFeatures`, `Language`, `PoliticalView`,
/// `IntendedUse`, `NextToken`, `TravelMode` and `Key`.
///
/// The search-area group (`BiasPosition`, `Filter.BoundingBox`, `Filter.Circle`)
/// carries a rule of its own and is covered by
/// [`crate::search_text_resumed_query`]; `Key` is bound to the query string
/// (`@httpQuery("key")`) and carries authorization rather than any part of the
/// query, so it is no member of a request body. `token` is a `NextToken` the same
/// query issued for a page of one.
fn rows(token: &str) -> Vec<MemberRow> {
    vec![
        MemberRow {
            // `SearchTextAdditionalFeature`, the enum the list targets, is
            // `TimeZone | Phonemes | Access | Contact | CrossReferences`.
            case: "additional-features",
            member: json!({"AdditionalFeatures": ["Contact", "TimeZone", "Access"]}),
            effect: Effect::EveryMatch,
        },
        MemberRow {
            case: "language",
            member: json!({"Language": "fr"}),
            effect: Effect::EveryMatch,
        },
        MemberRow {
            case: "political-view",
            member: json!({"PoliticalView": "FR"}),
            effect: Effect::EveryMatch,
        },
        MemberRow {
            // `SearchTextIntendedUse` is `SingleUse | Storage`.
            case: "intended-use-single-use",
            member: json!({"IntendedUse": "SingleUse"}),
            effect: Effect::EveryMatch,
        },
        MemberRow {
            case: "intended-use-storage",
            member: json!({"IntendedUse": "Storage"}),
            effect: Effect::EveryMatch,
        },
        MemberRow {
            // `SearchTextTravelMode` is `Car | Scooter | Truck`.
            case: "travel-mode",
            member: json!({"TravelMode": "Truck"}),
            effect: Effect::EveryMatch,
        },
        MemberRow {
            case: "max-results-one",
            member: json!({"MaxResults": 1}),
            effect: Effect::FirstPage(1),
        },
        MemberRow {
            case: "max-results-two",
            member: json!({"MaxResults": 2}),
            effect: Effect::FirstPage(2),
        },
        MemberRow {
            case: "next-token",
            member: json!({"MaxResults": 1, "NextToken": token}),
            effect: Effect::PageFrom(1),
        },
        MemberRow {
            // `CountryCodeList` takes "either their alpha-2 or alpha-3 character
            // codes" (`SearchTextFilter$IncludeCountries`).
            case: "include-countries-alpha-3",
            member: json!({"Filter": {"IncludeCountries": ["USA"]}}),
            effect: Effect::OnlyIn("USA"),
        },
        MemberRow {
            case: "include-countries-alpha-2",
            member: json!({"Filter": {"IncludeCountries": ["FR"]}}),
            effect: Effect::OnlyIn("FRA"),
        },
    ]
}

/// A resumed query carries every member the model gives its own meaning, and each
/// of them means the same thing beside a `QueryId` as beside the query term the id
/// stands for: the request is ANSWERED, and the id and the term answer identically,
/// member for member.
#[tokio::test]
async fn a_resumed_query_keeps_every_member_the_model_states_no_exclusivity_for() {
    let emulator = Emulator::new();
    let (query_id, term) = minted_query(&emulator, QUERY).await;
    let area = world_area();

    // The whole answer: the query with no member of its own beside the search area
    // every SearchText request names. Each row below is read against it.
    let whole = emulator
        .post_ok(
            "whole-answer",
            SEARCH_TEXT,
            &merged(&json!({"QueryId": query_id}), &area),
        )
        .await;
    let all = place_ids(&whole);
    assert!(
        all.len() > 2,
        "case whole-answer: expected the resumed query {term:?} to answer with several places, \
         got {all:?}"
    );
    assert!(
        whole.get("NextToken").is_none(),
        "case whole-answer: expected the default page to hold the whole answer, got {whole}"
    );

    // A `NextToken` the same query issued, so the row that resumes a page has one
    // that belongs to it.
    let first_page = emulator
        .post_ok(
            "first-page",
            SEARCH_TEXT,
            &merged(&merged(&json!({"QueryId": query_id}), &area), &json!({"MaxResults": 1})),
        )
        .await;
    let token = text(&first_page, "NextToken");
    assert!(
        !token.is_empty(),
        "case first-page: expected a NextToken after a page of one out of {} places, got \
         {first_page}",
        all.len()
    );

    for row in rows(&token) {
        let body = merged(&merged(&json!({"QueryId": query_id}), &area), &row.member);
        let by_id = emulator.post(SEARCH_TEXT, &body).await;
        assert_success(row.case, &by_id);

        // The same request with the query named by the TERM the id carries: a
        // `QueryId` "will preform a SearchText query with the improved query terms
        // for the original query" (`SearchTextRequest$QueryId`), so nothing about
        // the rest of the request may depend on which member named the query.
        let twin = merged(&merged(&json!({"QueryText": term}), &area), &row.member);
        let by_text = emulator.post(SEARCH_TEXT, &twin).await;
        assert_success(row.case, &by_text);
        assert_eq!(
            by_id.json(),
            by_text.json(),
            "case {}: expected the id and the term it carries to answer identically, got {} \
             for the id and {} for the term",
            row.case,
            by_id.json(),
            by_text.json()
        );
        assert_eq!(
            by_id.header(PRICING_BUCKET_HEADER),
            by_text.header(PRICING_BUCKET_HEADER),
            "case {}: expected the same pricing tier whichever member named the query, got {:?} \
             for the id and {:?} for the term",
            row.case,
            by_id.header(PRICING_BUCKET_HEADER),
            by_text.header(PRICING_BUCKET_HEADER)
        );

        let answered = by_id.json();
        let ids = place_ids(&answered);
        match row.effect {
            Effect::EveryMatch => assert_eq!(
                ids, all,
                "case {}: expected the whole answer, expected {all:?}, got {ids:?}",
                row.case
            ),
            Effect::FirstPage(size) => {
                let expected: Vec<String> = all.iter().take(size).cloned().collect();
                assert_eq!(
                    ids, expected,
                    "case {}: expected the first {size} places of the answer, expected \
                     {expected:?}, got {ids:?}",
                    row.case
                );
            }
            Effect::PageFrom(skipped) => {
                let expected: Vec<String> = all.iter().skip(skipped).take(1).cloned().collect();
                assert_eq!(
                    ids, expected,
                    "case {}: expected the page after the first {skipped}, expected \
                     {expected:?}, got {ids:?}",
                    row.case
                );
            }
            Effect::OnlyIn(code) => {
                assert!(
                    !ids.is_empty() && ids.len() < all.len(),
                    "case {}: expected some but not all of the {} matches, got {ids:?}",
                    row.case,
                    all.len()
                );
                for item in items(&answered) {
                    assert_eq!(
                        country(&item),
                        code,
                        "case {}: expected every place to be in {code}, got {:?} for {:?}",
                        row.case,
                        country(&item),
                        text(&item, "Title")
                    );
                }
                for id in &ids {
                    assert!(
                        all.contains(id),
                        "case {}: expected every place the filter keeps to be a match of the \
                         query, got {id:?}",
                        row.case
                    );
                }
            }
        }
    }
}

/// The members that shape how a result is RENDERED or priced do so on a resumed
/// query too: the extra values asked for are reported, the political view asked for
/// is echoed, and a request that declares `IntendedUse: Storage` is charged in
/// another tier than one that does not — none of which is dropped because an id
/// named the query.
#[tokio::test]
async fn a_resumed_query_renders_and_prices_by_the_members_it_carries() {
    let emulator = Emulator::new();
    let (query_id, _) = minted_query(&emulator, QUERY).await;
    let area = world_area();
    let resumed = |extra: Value| merged(&merged(&json!({"QueryId": query_id}), &area), &extra);

    // `AdditionalFeatures` is "a list of optional additional parameters, such as
    // time zone, that can be requested for each result": what it asks for is
    // reported, and what it does not ask for is not.
    let asked = emulator
        .post_ok(
            "additional-features",
            SEARCH_TEXT,
            &resumed(json!({"AdditionalFeatures": ["Contact", "TimeZone"]})),
        )
        .await;
    for (feature, member) in [("Contact", "Contacts"), ("TimeZone", "TimeZone")] {
        assert!(
            items(&asked)
                .iter()
                .any(|item| item.get(member).is_some()),
            "case additional-features: expected {member:?} on a result when the resumed query \
             asks for {feature:?}, got {asked}"
        );
    }
    let unasked = emulator
        .post_ok("no-additional-features", SEARCH_TEXT, &resumed(json!({})))
        .await;
    for member in ["Contacts", "TimeZone"] {
        assert!(
            items(&unasked).iter().all(|item| item.get(member).is_none()),
            "case no-additional-features: expected no {member:?} when the resumed query asks \
             for none, got {unasked}"
        );
    }

    // A `PoliticalView` is echoed on every result in the alpha-3 form the items
    // model (`CountryCode3`), whichever accepted form it was asked with.
    for (case, requested, expected) in [("alpha-2", "FR", "FRA"), ("alpha-3", "JPN", "JPN")] {
        let viewed = emulator
            .post_ok(case, SEARCH_TEXT, &resumed(json!({"PoliticalView": requested})))
            .await;
        let returned = items(&viewed);
        assert!(
            !returned.is_empty(),
            "case {case}: expected a political view to leave the resumed query's results, \
             got {viewed}"
        );
        for item in returned {
            assert_eq!(
                text(&item, "PoliticalView"),
                expected,
                "case {case}: expected the view echoed as {expected}, got {:?}",
                text(&item, "PoliticalView")
            );
        }
    }

    // "When storing SearchText responses, you must set this field to Storage …
    // These requests will be charged at a higher rate" (`SearchTextRequest`
    // `$IntendedUse`): the tier a storing request is charged in is not the tier a
    // single-use one is.
    let single_use = emulator.post(SEARCH_TEXT, &resumed(json!({}))).await;
    assert_success("intended-use-default", &single_use);
    let declared = emulator
        .post(SEARCH_TEXT, &resumed(json!({"IntendedUse": "SingleUse"})))
        .await;
    assert_success("intended-use-single-use", &declared);
    let storage = emulator
        .post(SEARCH_TEXT, &resumed(json!({"IntendedUse": "Storage"})))
        .await;
    assert_success("intended-use-storage", &storage);
    assert_eq!(
        single_use.header(PRICING_BUCKET_HEADER),
        declared.header(PRICING_BUCKET_HEADER),
        "case intended-use-default: expected an absent IntendedUse to be charged like \
         SingleUse, got {:?} and {:?}",
        single_use.header(PRICING_BUCKET_HEADER),
        declared.header(PRICING_BUCKET_HEADER)
    );
    assert_ne!(
        storage.header(PRICING_BUCKET_HEADER),
        single_use.header(PRICING_BUCKET_HEADER),
        "case intended-use-storage: expected a storing resumed query to be charged in another \
         tier than a single-use one, got {:?} for both",
        storage.header(PRICING_BUCKET_HEADER)
    );
}

/// `QueryText` is the ONLY member a `QueryId` may not accompany: a request that
/// names its query both ways is refused on that pair alone — the refusal names
/// `QueryText` and nothing else, whatever else the request carries — while the same
/// request without `QueryText` is answered.
///
/// The rows are the members of [`rows`], each sent with the id alone and with the
/// id beside a `QueryText`, so no row's outcome can come from matching one
/// request's shape.
#[tokio::test]
async fn only_query_text_is_refused_beside_a_query_id() {
    let emulator = Emulator::new();
    let (query_id, term) = minted_query(&emulator, QUERY).await;
    let area = world_area();
    // A token the same query issued, so the `NextToken` row is not refused for the
    // token instead of the pair.
    let first_page = emulator
        .post_ok(
            "first-page",
            SEARCH_TEXT,
            &merged(&merged(&json!({"QueryId": query_id}), &area), &json!({"MaxResults": 1})),
        )
        .await;
    let token = text(&first_page, "NextToken");

    let expected_fields = [("QueryText".to_string(), ONLY_ONE_QUERY.to_string())];
    for row in rows(&token) {
        let with_id = merged(&merged(&json!({"QueryId": query_id}), &area), &row.member);
        assert_success(row.case, &emulator.post(SEARCH_TEXT, &with_id).await);

        let both = merged(&with_id, &json!({"QueryText": term}));
        let refused = emulator.post(SEARCH_TEXT, &both).await;
        assert_refusal(
            row.case,
            &refused,
            REASON_FIELD_VALIDATION_FAILED,
            ONLY_ONE_QUERY,
            &expected_fields,
        );
    }
}
