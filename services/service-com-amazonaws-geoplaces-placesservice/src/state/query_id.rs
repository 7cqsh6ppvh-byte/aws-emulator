// SPDX-License-Identifier: CC0-1.0

//! The opaque `QueryId` a Suggest query-term suggestion hands out, and everything
//! it carries.
//!
//! "QueryId can be used to complete a follow up query through the SearchText API.
//! The QueryId retains context from the original Suggest request such as filters,
//! political view and language" (`SuggestQueryResult$QueryId`), and "if passed in
//! the request, the SearchText API will preform a SearchText query with the
//! improved query terms for the original query made to the suggest API"
//! (`SearchTextRequest$QueryId`). So an id stands for a whole QUERY — the term to
//! match AND the shaping the minting request gave it: which places it admits,
//! whose attribution they carry, and which language they are rendered in. All of
//! it travels inside the id, so the SearchText call the id is handed to runs the
//! query as the Suggest request shaped it, and nothing is written into state by
//! the read that minted it.

use super::*;

/// What a `QueryId` names, so an id minted for one purpose is not read as
/// another kind of opaque token.
const QUERY_ID_KIND: &str = "SuggestQuery";

/// Separator between the entries of the context retained inside a `QueryId`. A
/// record separator cannot appear in a member name, a country code, a language tag
/// or a coordinate, so the entries always split cleanly.
const CONTEXT_SEPARATOR: char = '\u{1e}';

/// Separator between a retained entry's member name and its value.
const CONTEXT_ASSIGNMENT: char = '=';

/// Separator between the values of a retained list: the codes of a country list,
/// the corners of a bounding box, the coordinates of a position.
const CONTEXT_LIST_SEPARATOR: char = ',';

/// Separator between a retained circle's centre and its radius.
const CONTEXT_RADIUS_SEPARATOR: char = '/';

/// The member each retained entry belongs to, as the model names it
/// (`SuggestFilter$IncludeCountries`, `SuggestRequest$BiasPosition`,
/// `SuggestFilter$BoundingBox`, `SuggestFilter$Circle`,
/// `SuggestRequest$PoliticalView`, `SuggestRequest$Language`).
const RETAINED_INCLUDE_COUNTRIES: &str = "IncludeCountries";
/// See [`RETAINED_INCLUDE_COUNTRIES`].
const RETAINED_BIAS_POSITION: &str = "BiasPosition";
/// See [`RETAINED_INCLUDE_COUNTRIES`].
const RETAINED_BOUNDING_BOX: &str = "BoundingBox";
/// See [`RETAINED_INCLUDE_COUNTRIES`].
const RETAINED_CIRCLE: &str = "Circle";
/// See [`RETAINED_INCLUDE_COUNTRIES`].
const RETAINED_POLITICAL_VIEW: &str = "PoliticalView";
/// See [`RETAINED_INCLUDE_COUNTRIES`].
const RETAINED_LANGUAGE: &str = "Language";

/// The number of codes a country filter may name (`CountryCodeList`,
/// `len 1..100`): a decoded id carrying more than the model lets a request send is
/// not an id this service minted, and the bound caps the filtering work one id can
/// ask for.
const COUNTRY_CODE_LIST_MAX: usize = 100;

/// The characters a `QueryId` may carry (`SearchTextRequest$QueryId`,
/// `len 1..500`): an id longer than a request may send is not one this service
/// minted, and the ceiling bounds the decoding work one id can ask for before any
/// of it is done.
const QUERY_ID_MAX: usize = 500;

/// The metres a search circle's radius may name (`FilterCircle$Radius`,
/// `range 1..21000000`).
const CIRCLE_RADIUS_RANGE: std::ops::RangeInclusive<i64> = 1..=21_000_000;

/// The number of coordinates a position carries (`Position`, `len 2..2`).
const POSITION_LENGTH: usize = 2;

/// The number of coordinates a bounding box carries (`BoundingBox`, `len 4..4`).
const BOUNDING_BOX_LENGTH: usize = 4;

/// The shaping a Suggest request gave the query one of its `QueryId`s stands for:
/// "the QueryId retains context from the original Suggest request such as filters,
/// political view and language" (`SuggestQueryResult$QueryId`).
///
/// Every member of that request which decides WHICH places the query admits
/// (`Filter.IncludeCountries` and the search area the request named), whose
/// attribution they are reported under (`PoliticalView`) and which language their
/// text is rendered in (`Language`) is retained; the members that shape only the
/// response the MINTING call returned (its page size, the extra features it asked
/// for) belong to that call, not to the query.
#[derive(Debug, Clone, Default)]
pub struct QueryContext {
    /// `Filter.IncludeCountries`: "a list of countries that all results must be
    /// in", as the minting request named them.
    pub include_countries: Option<Vec<String>>,
    /// The validated `BiasPosition` the minting request ranked and measured from.
    pub bias_position: Option<[f64; 2]>,
    /// `Filter.BoundingBox`: the box the minting request stayed inside.
    pub bounding_box: Option<Vec<f64>>,
    /// `Filter.Circle`: the circle the minting request stayed within.
    pub circle: Option<FilterCircle>,
    /// `PoliticalView`, as the alpha-3 code the results are attributed under.
    pub political_view: Option<String>,
    /// `Language`: the BCP 47 tag the results are rendered in.
    pub language: Option<String>,
}

impl QueryContext {
    /// Does the retained context name a search area — one of the three
    /// alternative ways a request says WHERE ([`AREA_GROUP`])?
    pub fn names_area(&self) -> bool {
        self.bias_position.is_some() || self.bounding_box.is_some() || self.circle.is_some()
    }

    /// The retained context as the entries that travel inside a `QueryId`, in the
    /// order this structure declares them.
    fn entries(&self) -> Vec<String> {
        let mut entries = Vec::new();
        if let Some(countries) = non_empty(self.include_countries.as_deref()) {
            entries.push(entry(RETAINED_INCLUDE_COUNTRIES, &joined(countries)));
        }
        if let Some(position) = self.bias_position {
            entries.push(entry(RETAINED_BIAS_POSITION, &coordinates(&position)));
        }
        if let Some(bounding_box) = self.bounding_box.as_deref() {
            entries.push(entry(RETAINED_BOUNDING_BOX, &coordinates(bounding_box)));
        }
        if let Some(circle) = &self.circle {
            entries.push(entry(
                RETAINED_CIRCLE,
                &format!(
                    "{}{CONTEXT_RADIUS_SEPARATOR}{}",
                    coordinates(&circle.center),
                    circle.radius
                ),
            ));
        }
        if let Some(political_view) = &self.political_view {
            entries.push(entry(RETAINED_POLITICAL_VIEW, political_view));
        }
        if let Some(language) = &self.language {
            entries.push(entry(RETAINED_LANGUAGE, language));
        }
        entries
    }
}

/// One retained entry: the member it belongs to and the value it carries.
fn entry(member: &str, value: &str) -> String {
    format!("{member}{CONTEXT_ASSIGNMENT}{value}")
}

/// A list of values as one retained entry's value.
fn joined(values: &[String]) -> String {
    values.join(&CONTEXT_LIST_SEPARATOR.to_string())
}

/// Coordinates as one retained entry's value, each written so it reads back as the
/// same double.
fn coordinates(values: &[f64]) -> String {
    joined(&values.iter().map(f64::to_string).collect::<Vec<_>>())
}

/// The coordinates one retained entry's value spells, or `None` when it spells
/// something that is no list of doubles or holds a count no coordinate member of
/// this model declares.
fn decode_coordinates(value: &str, length: usize) -> Option<Vec<f64>> {
    let values: Vec<f64> = value
        .split(CONTEXT_LIST_SEPARATOR)
        .map(|coordinate| coordinate.parse::<f64>().ok())
        .collect::<Option<Vec<f64>>>()?;
    (values.len() == length && values.iter().all(|coordinate| coordinate.is_finite()))
        .then_some(values)
}

/// The shaping one `QueryId` retained, or `None` when the id carries entries no
/// Suggest request could have shaped a query with — which makes it an id this
/// service never minted.
fn decode_context(encoded: &str) -> Option<QueryContext> {
    let mut context = QueryContext::default();
    if encoded.is_empty() {
        return Some(context);
    }
    for entry in encoded.split(CONTEXT_SEPARATOR) {
        let (member, value) = entry.split_once(CONTEXT_ASSIGNMENT)?;
        match member {
            RETAINED_INCLUDE_COUNTRIES if context.include_countries.is_none() => {
                let codes: Vec<String> = value
                    .split(CONTEXT_LIST_SEPARATOR)
                    .map(str::to_string)
                    .collect();
                // A retained list is the list a request could have sent: no longer
                // than `CountryCodeList` allows, with no repeated code (the list
                // is `uniqueItems`), and every code satisfying the modeled
                // `CountryCode` pattern.
                if codes.len() > COUNTRY_CODE_LIST_MAX
                    || codes.iter().any(|code| !is_country_code(code))
                    || (1..codes.len()).any(|index| codes[index..].contains(&codes[index - 1]))
                {
                    return None;
                }
                context.include_countries = Some(codes);
            }
            RETAINED_BIAS_POSITION if context.bias_position.is_none() => {
                // A retained coordinate was held to the coordinate contract when
                // the minting request sent it, so one outside it is no area this
                // service ever shaped a query with.
                let position = decode_coordinates(value, POSITION_LENGTH)?;
                context.bias_position =
                    Some(check_position(RETAINED_BIAS_POSITION, &position).ok()?);
            }
            RETAINED_BOUNDING_BOX if context.bounding_box.is_none() => {
                let corners = decode_coordinates(value, BOUNDING_BOX_LENGTH)?;
                check_bounding_box(RETAINED_BOUNDING_BOX, &corners).ok()?;
                context.bounding_box = Some(corners);
            }
            RETAINED_CIRCLE if context.circle.is_none() => {
                let (center, radius) = value.split_once(CONTEXT_RADIUS_SEPARATOR)?;
                let center = decode_coordinates(center, POSITION_LENGTH)?;
                check_position(RETAINED_CIRCLE, &center).ok()?;
                let radius: i64 = radius.parse().ok()?;
                if !CIRCLE_RADIUS_RANGE.contains(&radius) {
                    return None;
                }
                context.circle = Some(FilterCircle { center, radius });
            }
            RETAINED_POLITICAL_VIEW if context.political_view.is_none() => {
                // A view is retained as the alpha-3 code the results are
                // attributed under, so one that names no country is no view this
                // service resolved.
                context.political_view = Some(country_alpha3(value)?.to_string());
            }
            RETAINED_LANGUAGE if context.language.is_none() => {
                // A tag outside the modeled `LanguageTag` length is one no
                // request could have asked for.
                check_language(Some(value)).ok()?;
                context.language = Some(value.to_string());
            }
            _ => return None,
        }
    }
    Some(context)
}

/// What a `QueryId` resolves back to: the query a SearchText call handed the id
/// runs.
#[derive(Debug, Clone, Default)]
pub struct SuggestedQuery {
    /// The kind of term the id was minted for
    /// (`SuggestQueryResult$QueryType`).
    pub query_type: String,
    /// The term to match: the "improved query terms for the original query made to
    /// the suggest API" (`SearchTextRequest$QueryId`).
    pub term: String,
    /// The shaping the Suggest request that minted the id gave the query.
    pub context: QueryContext,
}

/// Encode the opaque `QueryId` of a query-term suggestion: the kind of term
/// (`SuggestQueryResult$QueryType`), the term itself, and the context the Suggest
/// request that minted it shaped the query with.
pub fn encode_query_id(query_type: &str, term: &str, context: &QueryContext) -> String {
    hex::encode(format!(
        "{QUERY_ID_KIND}{TOKEN_SEPARATOR}{query_type}{TOKEN_SEPARATOR}{term}{TOKEN_SEPARATOR}{}",
        context.entries().join(&CONTEXT_SEPARATOR.to_string())
    ))
}

/// Decode a `QueryId` back to the query it names — the term and the context it
/// retained — refusing one this service never minted.
///
/// A minted id carries a query TERM — a category or a business chain the catalog
/// holds — so one carrying more text than a free-form query may itself hold
/// ([`QUERY_TEXT_MAX`]) is not an id this service issued, and the work of running
/// the query it names is bounded by the same ceiling as a `QueryText`.
pub fn decode_query_id(query_id: &str) -> Option<SuggestedQuery> {
    if query_id.len() > QUERY_ID_MAX {
        return None;
    }
    let decoded = String::from_utf8(hex::decode(query_id).ok()?).ok()?;
    let mut fields = decoded.split(TOKEN_SEPARATOR);
    let (Some(kind), Some(query_type), Some(term), Some(context), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return None;
    };
    if kind != QUERY_ID_KIND || term.is_empty() || term.chars().count() > QUERY_TEXT_MAX {
        return None;
    }
    Some(SuggestedQuery {
        query_type: query_type.to_string(),
        term: term.to_string(),
        context: decode_context(context)?,
    })
}
