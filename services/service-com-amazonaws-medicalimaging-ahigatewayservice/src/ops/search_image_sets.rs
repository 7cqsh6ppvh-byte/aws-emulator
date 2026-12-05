// SPDX-License-Identifier: CC0-1.0

//! @op SearchImageSets
//!
//! Reports, from persisted state, the image sets of ONE data store whose stored
//! attributes satisfy EVERY filter the search criteria carry, in the order the criteria
//! ask for, one `maxResults`-sized page at a time with an opaque token that resumes the
//! walk where the previous page stopped.
//!
//! A REPORTING operation, so it writes nothing of its own: a search reports each image
//! set's `lastAccessedAt` from state without moving it, because searching an image set
//! is not an access of the DICOM content it holds. Like every handler it calls
//! [`crate::state::ComAmazonawsMedicalimagingAhigatewayserviceState::advance_clock`]
//! first, which materialises only a transition the CLOCK already owed at that instant.
//!
//! # What a filter means
//!
//! A filter names one searchable attribute and the operator to compare it with, and the
//! filters are ANDed: an image set is reported only when every one of them holds of it.
//!
//! * `EQUAL` takes exactly ONE attribute value — the input documents the criteria as
//!   "filters by applying a maximum of 1 item to SearchByAttribute" — and holds when the
//!   image set's stored attribute equals it. An attribute the image set does not carry
//!   equals nothing, so it matches no `EQUAL` filter.
//! * `BETWEEN` takes a lower bound and an upper bound of the SAME date-or-time attribute
//!   — "All date range queries must be input as (lowerBound, upperBound)" — and holds
//!   when the stored attribute lies in the inclusive range they bound. The operator is
//!   documented as the one "for `imageSetDateTime`", so a range over an attribute that
//!   is not a date or a time, bounds naming two different attributes, and a lower bound
//!   past its upper bound are each refused with the modelled `ValidationException`
//!   (HTTP 400) rather than answered with an empty page.
//!
//! A study date and time bound that names no `DICOMStudyTime` bounds the whole study
//! DATE, which is what makes a one-day range expressible with the date alone. The check
//! that two bounds state a usable range reads a bound exactly as the range's evaluation
//! does, so a range is refused as out of order only when no study date and time could lie
//! in it: a time-less lower bound starts at the first instant of its date and a time-less
//! upper bound runs to the last instant of its own, so bounds of one date state a range
//! whenever either of them names no time.
//!
//! # The order, and where a page resumes
//!
//! "By default, SearchImageSets uses the updatedAt field for sorting in descending order
//! from newest to oldest" — so a request naming no `sort` is served that order, and the
//! response always echoes the sort it was served in. The image set identifier breaks a
//! tie, so the order is total and a page boundary is stable however the underlying map
//! iterates. The token carries the FULL sort key the next page starts at (see
//! [`crate::state::encode_keyed_page_token`]) and is marked with the data store, the
//! order it was minted under AND the filters it was minted under, so a token honoured
//! under another sort or another set of filters — which would silently skip or repeat
//! image sets — is refused instead. The key itself is read back only when it is spelled
//! as this service writes one for that sort field ([`SortKey::parse`]): resuming at a key
//! no key writer ever wrote would walk past every image set the search matched and end the
//! caller's walk having reported none of them, which is the same skip the marker check
//! exists to prevent.
//!
//! Only the image sets the data store still HOLDS are searchable: a retired one keeps
//! nothing but the properties `GetImageSet` reports of a tombstone, so there is no
//! content left for a search to match or report.
//!
//! ---
//!
//! # Modeled contract for `SearchImageSets`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-medicalimaging-ahigatewayservice/smithy-model/com-amazonaws-medicalimaging-ahigatewayservice.json")
//! ```
//!
//! Search image sets based on defined input attributes. SearchImageSets accepts a single
//! search query parameter and returns a paginated response of all image sets that have the
//! matching criteria. All date range queries must be input as (lowerBound, upperBound). By
//! default, SearchImageSets uses the updatedAt field for sorting in descending order from
//! newest to oldest.
//!
//! ## Input
//!
//! * `datastoreId` (DatastoreId, pattern ^[0-9a-z]{32}$) **required** — The identifier of the
//!   data store where the image sets reside.
//! * `maxResults` (Integer) — The maximum number of results that can be returned in a search.
//! * `nextToken` (NextToken, len 1..8192, pattern ^\p{ASCII}{0,8192}$) — The token used for
//!   pagination of results returned in the response. Use the token returned from the previous
//!   request to continue results where the previous request ended.
//! * `searchCriteria` (SearchCriteria) — The search criteria that filters by applying a
//!   maximum of 1 item to SearchByAttribute.
//!
//! ## Output
//!
//! * `imageSetsMetadataSummaries` (ImageSetsMetadataSummaries) **required** — The model
//!   containing the image set results.
//! * `nextToken` (NextToken, len 1..8192, pattern ^\p{ASCII}{0,8192}$) — The token for
//!   pagination results.
//! * `sort` (Sort) — The sort order for image set search results.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — The user does not have sufficient access to perform
//!   this action.
//! * `ConflictException` (HTTP 409) — Updating or deleting a resource can cause an
//!   inconsistent state.
//! * `InternalServerException` (HTTP 500) — An unexpected error occurred during processing of
//!   the request.
//! * `ResourceNotFoundException` (HTTP 404) — The request references a resource which does
//!   not exist.
//! * `ThrottlingException` (HTTP 429) — The request was denied due to throttling.
//! * `ValidationException` (HTTP 400) — The input fails to satisfy the constraints set by the
//!   service.

use std::cmp::Ordering;
use std::time::SystemTime;

#[allow(unused_imports)]
use super::types::*;

use crate::state::ImageSet;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `SearchImageSetsError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-medicalimaging-ahigatewayservice.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `SearchImageSetsError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.medicalimaging#SearchImageSets")]
#[derive(Debug)]
pub enum SearchImageSetsErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::search_image_sets::SearchImageSetsError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type SearchImageSetsError = crate::scaffolded::Scaffolded<SearchImageSetsErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<SearchImageSetsErrorModeled> for SearchImageSetsError {
    fn from(modeled: SearchImageSetsErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `SearchImageSets` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct SearchImageSets<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> SearchImageSets<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for SearchImageSets<Eng>
{
    type Input = SearchImageSetsInput;
    type Output = SearchImageSetsOutput;
    type Error = SearchImageSetsError;

    const NAME: &'static str = "SearchImageSets";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::SEARCH_IMAGE_SETS_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::SEARCH_IMAGE_SETS_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let region = crate::state::request_region(ctx);
        let now = ::std::time::SystemTime::now();

        // The criteria are read BEFORE any state: a filter this service cannot evaluate
        // is a client error whatever the data store holds, and an empty page would dress
        // a request it never understood as an answer.
        let criteria = input.search_criteria.as_ref();
        let predicates = criteria
            .and_then(|criteria| criteria.filters.as_deref())
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(position, filter)| Predicate::from_filter(position, filter))
            .collect::<Result<Vec<Predicate>, String>>()
            .map_err(invalid_request)?;
        let sort = EffectiveSort::from_criteria(criteria.and_then(|criteria| criteria.sort.as_ref()))
            .map_err(invalid_request)?;

        // The token is this service's own opaque handle, marked with the data store, the
        // ORDER and the FILTERS the position belongs to; only one this service minted for
        // that collection can be honoured, and anything else is a client error rather
        // than an empty page. This search is served on the RUNTIME plane, which words the
        // refusal as its pagination diagnostic — the operation asked for, and the
        // wrapping schema read out of the supplied token's own bytes
        // ([`crate::state::invalid_page_token_diagnostic`]).
        let filters_marker = page_token_filters_segment(&predicates);
        let resume_from = match input.next_token.as_deref() {
            None => None,
            Some(token) => Some(
                sort.decode_page_token(&input.datastore_id, &filters_marker, token)
                    .ok_or_else(|| {
                        invalid_request(crate::state::invalid_page_token_diagnostic(
                            Self::NAME,
                            token,
                        ))
                    })?,
            ),
        };

        // The page-size rule is the service's one ([`crate::state::list_page_size`]), so
        // every listing bounds a page the same way.
        let page_size = crate::state::list_page_size(input.max_results);

        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            SearchImageSetsErrorModeled::InternalServerException(InternalServerException {
                message: "the medical-imaging state store is unavailable".to_string(),
            })
        })?;
        let mut store = state.lock();
        store.advance_clock(now);

        // Reached in the region this request was addressed to: a data store exists in
        // ONE region, so one held in another is not found here at all
        // (`crate::state::ComAmazonawsMedicalimagingAhigatewayserviceState::datastore_in`).
        let datastore = store.datastore_in(&region, &input.datastore_id).ok_or_else(|| {
            SearchImageSetsErrorModeled::ResourceNotFoundException(ResourceNotFoundException {
                // Constant, and stated by resource KIND: the requested id is not
                // reflected back (`crate::state::DATASTORE_NOT_FOUND_MESSAGE`).
                message: crate::state::DATASTORE_NOT_FOUND_MESSAGE.to_string(),
            })
        })?;

        // Every image set the data store still holds that satisfies every filter, paired
        // with the key the requested order ranks it by. A tombstone takes part in no
        // further work ([`crate::state::Datastore::held_image_sets`]).
        let mut matched: Vec<(SortKey, &ImageSet)> = datastore
            .held_image_sets()
            .filter(|image_set| {
                predicates
                    .iter()
                    .all(|predicate| predicate.matches(image_set))
            })
            .map(|image_set| (sort.key_of(image_set), image_set))
            .collect();
        // Total order over the whole result: the requested field, the image set
        // identifier to break a tie — sorted here rather than trusting the order the
        // records are held in, so a page boundary is stable.
        matched.sort_by(|left, right| {
            (&left.0, left.1.image_set_id.as_str()).cmp(&(&right.0, right.1.image_set_id.as_str()))
        });
        if sort.order == SortOrder::Descending {
            matched.reverse();
        }

        // Resume at the first image set the walk reaches at or past the token's position.
        // Comparing the position — not an index into a page already served — is what
        // keeps the walk correct when the collection changed between pages: an image set
        // minted after the token can neither displace one never seen nor repeat one
        // served, and one deleted since does not strand the resume point.
        let start = match &resume_from {
            None => 0,
            Some((cursor_key, cursor_id)) => matched
                .iter()
                .position(|(key, image_set)| {
                    sort.reaches(
                        (key, image_set.image_set_id.as_str()),
                        (cursor_key, cursor_id.as_str()),
                    )
                })
                .unwrap_or(matched.len()),
        };

        let end = start.saturating_add(page_size).min(matched.len());
        let image_sets_metadata_summaries: Vec<ImageSetsMetadataSummary> = matched[start..end]
            .iter()
            .map(|(_, image_set)| summary_of(image_set))
            .collect();

        // A token only when a further page exists, so a caller's walk terminates on the
        // page that exhausts the result.
        let next_token = matched.get(end).map(|(key, image_set)| {
            sort.encode_page_token(
                &input.datastore_id,
                &filters_marker,
                key,
                &image_set.image_set_id,
            )
        });

        Ok(SearchImageSetsOutput {
            image_sets_metadata_summaries,
            // The order the result was served in, which is the default one when the
            // request named none.
            sort: Some(sort.reported()),
            next_token,
        })
    }
}

/// The modelled `ValidationException` (HTTP 400) for a request this handler cannot
/// evaluate, worded through this service's one envelope.
fn invalid_request(message: String) -> SearchImageSetsError {
    SearchImageSetsErrorModeled::ValidationException(ValidationException { message }).into()
}

/// What one image set reports in a search result.
///
/// Every member comes from the record: the version is the image set's LATEST, the
/// timestamps are the image set's own creation, that version's last change and the last
/// access of the content the image set holds, and the DICOM attributes are the ones the
/// image set holds.
fn summary_of(image_set: &ImageSet) -> ImageSetsMetadataSummary {
    ImageSetsMetadataSummary {
        image_set_id: image_set.image_set_id.clone(),
        version: i32::try_from(image_set.latest_version.version_id).ok(),
        created_at: Some(crate::state::to_date_time(image_set.created_at)),
        updated_at: Some(crate::state::to_date_time(image_set.latest_version.updated_at)),
        // The same instant `GetImageSet` reports for this image set, read from state:
        // a search does not touch the content it describes, so it records no access.
        last_accessed_at: Some(crate::state::to_date_time(image_set.last_accessed_at)),
        storage_tier: Some(crate::state::DEFAULT_STORAGE_TIER.to_string()),
        dicom_tags: Some(image_set.dicom_tags.clone()),
        is_primary: Some(image_set.is_primary),
    }
}

/// `SortField`, exactly the values the model declares
/// (`smithy_query(query="shape",shape="SortField")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortField {
    UpdatedAt,
    CreatedAt,
    StudyDateAndTime,
}

impl SortField {
    /// The wire form of this field.
    fn as_wire(self) -> &'static str {
        match self {
            Self::UpdatedAt => "updatedAt",
            Self::CreatedAt => "createdAt",
            Self::StudyDateAndTime => "DICOMStudyDateAndTime",
        }
    }

    /// Parse a wire field, or `None` when the string names no modelled value.
    fn from_wire(value: &str) -> Option<Self> {
        match value {
            "updatedAt" => Some(Self::UpdatedAt),
            "createdAt" => Some(Self::CreatedAt),
            "DICOMStudyDateAndTime" => Some(Self::StudyDateAndTime),
            _ => None,
        }
    }
}

/// `SortOrder`, exactly the values the model declares
/// (`smithy_query(query="shape",shape="SortOrder")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortOrder {
    Ascending,
    Descending,
}

impl SortOrder {
    /// The wire form of this order.
    fn as_wire(self) -> &'static str {
        match self {
            Self::Ascending => "ASC",
            Self::Descending => "DESC",
        }
    }

    /// Parse a wire order, or `None` when the string names no modelled value.
    fn from_wire(value: &str) -> Option<Self> {
        match value {
            "ASC" => Some(Self::Ascending),
            "DESC" => Some(Self::Descending),
            _ => None,
        }
    }
}

/// The order a search walks, which is the one the response reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EffectiveSort {
    field: SortField,
    order: SortOrder,
}

impl EffectiveSort {
    /// The sort the request asks for, or the documented default — "By default,
    /// SearchImageSets uses the updatedAt field for sorting in descending order from
    /// newest to oldest" — when it names none.
    ///
    /// A value outside either enum is refused rather than silently defaulted: the
    /// boundary validator already states the enum, so reaching here with another value
    /// means a caller got past it, and answering a sort nobody asked for would order the
    /// result by something the caller never named.
    fn from_criteria(sort: Option<&Sort>) -> Result<Self, String> {
        let Some(sort) = sort else {
            return Ok(Self {
                field: SortField::UpdatedAt,
                order: SortOrder::Descending,
            });
        };
        let field = SortField::from_wire(&sort.sort_field).ok_or_else(|| {
            crate::state::handler_requirement_error(
                "searchCriteria.sort.sortField",
                Some(&sort.sort_field),
                "Member must satisfy enum value set [updatedAt, createdAt, DICOMStudyDateAndTime]",
            )
        })?;
        let order = SortOrder::from_wire(&sort.sort_order).ok_or_else(|| {
            crate::state::handler_requirement_error(
                "searchCriteria.sort.sortOrder",
                Some(&sort.sort_order),
                "Member must satisfy enum value set [ASC, DESC]",
            )
        })?;
        Ok(Self { field, order })
    }

    /// This sort as the response reports it.
    fn reported(self) -> Sort {
        Sort {
            sort_field: self.field.as_wire().to_string(),
            sort_order: self.order.as_wire().to_string(),
        }
    }

    /// The key this sort ranks `image_set` by.
    fn key_of(self, image_set: &ImageSet) -> SortKey {
        match self.field {
            SortField::UpdatedAt => instant_key(image_set.latest_version.updated_at),
            SortField::CreatedAt => instant_key(image_set.created_at),
            SortField::StudyDateAndTime => SortKey::Text(study_rank(
                image_set.dicom_tags.dicom_study_date.as_deref(),
                image_set.dicom_tags.dicom_study_time.as_deref(),
            )),
        }
    }

    /// Whether `candidate` is at or past `cursor` IN THE ORDER THIS SORT WALKS — which is
    /// what makes the same resume rule serve both directions.
    fn reaches(self, candidate: (&SortKey, &str), cursor: (&SortKey, &str)) -> bool {
        match self.order {
            SortOrder::Ascending => candidate >= cursor,
            SortOrder::Descending => candidate <= cursor,
        }
    }

    /// The marker every token this search mints carries: this operation's own prefix, the
    /// data store the position belongs to, the ORDER it is a position in, and the FILTERS
    /// the result it is a position in was narrowed by (`filters`, as
    /// [`page_token_filters_segment`] spells them).
    ///
    /// A hex string this service never issued, one minted for another collection, one
    /// minted against another data store, one minted under another sort and one minted
    /// under another set of filters are all refused rather than honoured as a resume point
    /// — a position in one order is not a position in another, and filters decide which
    /// image sets are in the result at all, so a position among the ones one conjunction
    /// selects is not a position among the ones another selects.
    fn page_token_marker(self, datastore_id: &str, filters: &str) -> String {
        format!(
            "ahi-image-set-search-v1:{datastore_id}:{}:{}:{filters}:",
            self.field.as_wire(),
            self.order.as_wire()
        )
    }

    /// Encode the sort key the next page starts at as this search's opaque `nextToken`.
    fn encode_page_token(
        self,
        datastore_id: &str,
        filters: &str,
        key: &SortKey,
        image_set_id: &str,
    ) -> String {
        crate::state::encode_keyed_page_token(
            &self.page_token_marker(datastore_id, filters),
            &key.as_text(),
            image_set_id,
        )
    }

    /// Decode a token [`EffectiveSort::encode_page_token`] produced for this data store,
    /// this order and these filters, or `None` when it was not one.
    fn decode_page_token(
        self,
        datastore_id: &str,
        filters: &str,
        token: &str,
    ) -> Option<(SortKey, String)> {
        let (key, image_set_id) = crate::state::decode_keyed_page_token(
            &self.page_token_marker(datastore_id, filters),
            token,
        )?;
        Some((SortKey::parse(self.field, &key)?, image_set_id))
    }
}

/// Where one image set sits in the requested order.
///
/// Two variants because the sort fields rank by two different things — an instant, or a
/// DICOM study date and time — and within one request every key is the same variant, so
/// the two are never compared against each other.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum SortKey {
    /// Seconds and nanoseconds since the epoch, compared as numbers.
    Instant(i64, u32),
    /// A study date and time, compared as text — which for the fixed-width numeric forms
    /// the model documents (`yyMMdd` and `HHmmss.FFFFFF`) is chronological order.
    Text(String),
}

impl SortKey {
    /// This key as the text a `nextToken` carries.
    fn as_text(&self) -> String {
        match self {
            Self::Instant(secs, nanos) => format!("{secs}.{nanos}"),
            Self::Text(text) => text.clone(),
        }
    }

    /// The key [`SortKey::as_text`] wrote, read back for the field it was minted under,
    /// or `None` when the text is not one this service would have written for that field.
    fn parse(field: SortField, text: &str) -> Option<Self> {
        match field {
            // An instant is read back through the service's own reader
            // (`crate::state::parse_page_token_instant`), so a pair of numbers spelled any
            // other way than this service writes it is not honoured as a position.
            SortField::UpdatedAt | SortField::CreatedAt => {
                let (secs, nanos) = crate::state::parse_page_token_instant(text)?;
                Some(Self::Instant(i64::try_from(secs).ok()?, nanos))
            }
            // A study rank is the stored DATE and the stored TIME joined by
            // [`STUDY_RANK_SEPARATOR`] ([`study_rank`]), so a text carrying no separator at
            // all is no rank this service ever wrote and is not honoured as a position —
            // resuming at one would walk past every image set the search matched. Either
            // half may hold any text a stored DICOM attribute holds, so the separator's
            // presence is the whole of what the writer guarantees.
            SortField::StudyDateAndTime => text
                .contains(STUDY_RANK_SEPARATOR)
                .then(|| Self::Text(text.to_string())),
        }
    }
}

/// The separator between a study date and its time in a [`SortKey::Text`].
///
/// A control character, which sorts below every character either member can hold, so
/// comparing the joined text compares the date first and only then the time — the
/// ordering of the pair, not of two strings glued together.
const STUDY_RANK_SEPARATOR: char = '\u{1f}';

/// The rank of a STORED study date and time. An image set carrying neither ranks below
/// every image set carrying either, because an absent value is the lowest — which is also
/// how a stored time is placed against a bound ([`place_against_bound`]), so the order a
/// search walks and the ranges it evaluates agree about a record holding no time.
fn study_rank(study_date: Option<&str>, study_time: Option<&str>) -> String {
    format!(
        "{}{STUDY_RANK_SEPARATOR}{}",
        study_date.unwrap_or_default(),
        study_time.unwrap_or_default()
    )
}

/// One study date and time a filter compares AGAINST, as canonical text.
///
/// A value naming no `DICOMStudyTime` is compared by date alone — it stands for the whole
/// date — which is not the comparison a value naming a time states, and the model admits
/// the empty time (`DICOMStudyTime` carries no minimum length), so the two spell different
/// text rather than digesting to one marker for filters that select different image sets.
/// The date is length-prefixed, so no date can spell another value's text by sliding a
/// separator into itself.
fn study_bound_canonical(value: &DICOMStudyDateAndTime) -> String {
    let date = &value.dicom_study_date;
    match value.dicom_study_time.as_deref() {
        None => format!("{} {date} whole-date", date.len()),
        Some(time) => format!("{} {date} at {} {time}", date.len(), time.len()),
    }
}

/// The key an instant ranks by, to full nanosecond precision.
fn instant_key(instant: SystemTime) -> SortKey {
    let (secs, nanos) = instant_pair(instant);
    SortKey::Instant(secs, nanos)
}

/// A modelled timestamp as the pair an instant is compared by.
fn date_time_key(at: &::aws_smithy_types::DateTime) -> (i64, u32) {
    (at.secs(), at.subsec_nanos())
}

/// How this search's collection marker spells the FILTERS the criteria narrowed the
/// result with: a digest of their canonical text
/// ([`crate::state::page_token_filter_digest`]), or the unfiltered spelling
/// ([`crate::state::UNFILTERED_PAGE_TOKEN_SEGMENT`]) when the criteria carry none.
///
/// Canonical means the text depends only on WHICH image sets the filters select, not on
/// how the caller wrote them: the filters are ANDed, so they are sorted and de-duplicated
/// first — two requests stating the same conjunction in another order walk the same
/// result and must share a marker, while a request stating a different conjunction walks
/// another result and must not.
fn page_token_filters_segment(predicates: &[Predicate]) -> String {
    if predicates.is_empty() {
        return crate::state::UNFILTERED_PAGE_TOKEN_SEGMENT.to_string();
    }
    let mut canonical: Vec<String> = predicates.iter().map(Predicate::canonical).collect();
    canonical.sort();
    canonical.dedup();
    crate::state::page_token_filter_digest(&canonical.join("\n"))
}

/// One attribute value as canonical text: the member it names, then the length of its
/// value and the value itself.
///
/// Length-prefixed, so no two different values can spell the same text by sliding a
/// separator into one of them. A timestamp is spelled as the pair it is COMPARED by
/// ([`date_time_key`]), because two spellings of one instant select the same image sets.
fn attribute_canonical(value: &SearchByAttributeValue) -> String {
    let (member, text) = match value {
        SearchByAttributeValue::DICOMPatientId(wanted) => ("DICOMPatientId", wanted.clone()),
        SearchByAttributeValue::DICOMAccessionNumber(wanted) => {
            ("DICOMAccessionNumber", wanted.clone())
        }
        SearchByAttributeValue::DICOMStudyId(wanted) => ("DICOMStudyId", wanted.clone()),
        SearchByAttributeValue::DICOMStudyInstanceUID(wanted) => {
            ("DICOMStudyInstanceUID", wanted.clone())
        }
        SearchByAttributeValue::DICOMSeriesInstanceUID(wanted) => {
            ("DICOMSeriesInstanceUID", wanted.clone())
        }
        SearchByAttributeValue::createdAt(wanted) => {
            ("createdAt", instant_canonical(date_time_key(wanted)))
        }
        SearchByAttributeValue::updatedAt(wanted) => {
            ("updatedAt", instant_canonical(date_time_key(wanted)))
        }
        SearchByAttributeValue::DICOMStudyDateAndTime(wanted) => {
            ("DICOMStudyDateAndTime", study_bound_canonical(wanted))
        }
        SearchByAttributeValue::isPrimary(wanted) => ("isPrimary", wanted.to_string()),
    };
    format!("{member} {} {text}", text.len())
}

/// An instant's comparison pair as canonical text.
fn instant_canonical(key: (i64, u32)) -> String {
    format!("{}.{}", key.0, key.1)
}

/// The text `SearchImageSets` refuses a `BETWEEN` filter that does not carry exactly two
/// values with.
///
/// AWS's own sentence for the arity of the operator, and the whole of it is fixed text: it
/// names neither the filter's position in `searchCriteria.filters` nor anything the
/// request carried, because what it states is how many values the operator takes rather
/// than a constraint the model puts on one member.
const BETWEEN_ARITY_MESSAGE: &str = "Two values need to be provided for operator BETWEEN.";

/// One filter, as the comparison it stands for.
#[derive(Debug, Clone)]
enum Predicate {
    /// The stored attribute must EQUAL this value.
    Equal(SearchByAttributeValue),
    /// The stored attribute must lie in this inclusive range.
    Between(RangeFilter),
}

impl Predicate {
    /// Read the filter at `position` of the criteria, or state why it cannot be
    /// evaluated.
    ///
    /// `position` is the 0-based offset of the filter in `searchCriteria.filters`; a
    /// refusal names it the way every refusal about a list element in this service names
    /// one (`crate::state::list_element_path`), with the faulting member of the filter
    /// appended.
    fn from_filter(position: usize, filter: &SearchFilter) -> Result<Self, String> {
        let element_path = crate::state::list_element_path("searchCriteria.filters", position);
        let values_path = format!("{element_path}.values");
        match filter.operator.as_str() {
            "EQUAL" => {
                // "filters by applying a maximum of 1 item to SearchByAttribute": an
                // equality holds of one value, so two of them state no comparison.
                let [value] = filter.values.as_slice() else {
                    return Err(crate::state::handler_requirement_error(
                        &values_path,
                        None,
                        "Member must hold exactly 1 search attribute value when the operator is EQUAL",
                    ));
                };
                Ok(Self::Equal(value.clone()))
            }
            "BETWEEN" => {
                // "All date range queries must be input as (lowerBound, upperBound)", and
                // a range carries exactly those two values — which this service refuses
                // with its own fixed sentence naming the operator and how many values it
                // needs, rather than through the constraint-clause envelope: the arity of
                // an operator is a rule of the FILTER rather than a constraint the model
                // puts on the list member ([`BETWEEN_ARITY_MESSAGE`]).
                let [lower, upper] = filter.values.as_slice() else {
                    return Err(BETWEEN_ARITY_MESSAGE.to_string());
                };
                let range = RangeFilter::new(lower, upper).ok_or_else(|| {
                    crate::state::handler_requirement_error(
                        &values_path,
                        None,
                        "Member must bound one date or time attribute when the operator is BETWEEN",
                    )
                })?;
                if !range.is_ordered() {
                    return Err(crate::state::handler_requirement_error(
                        &values_path,
                        None,
                        "Member must hold the lower bound before the upper bound",
                    ));
                }
                Ok(Self::Between(range))
            }
            other => Err(crate::state::handler_requirement_error(
                &format!("{element_path}.operator"),
                Some(other),
                "Member must satisfy enum value set [EQUAL, BETWEEN]",
            )),
        }
    }

    /// This filter as the canonical text its collection marker is digested from: the
    /// comparison it stands for and the attribute value(s) it compares against, so two
    /// requests spell the same text exactly when their filters select the same image sets.
    fn canonical(&self) -> String {
        match self {
            Self::Equal(value) => format!("EQUAL {}", attribute_canonical(value)),
            Self::Between(range) => format!("BETWEEN {}", range.canonical()),
        }
    }

    /// Whether this filter holds of `image_set`.
    fn matches(&self, image_set: &ImageSet) -> bool {
        let tags = &image_set.dicom_tags;
        match self {
            // An attribute the image set does not carry equals nothing.
            Self::Equal(value) => match value {
                SearchByAttributeValue::DICOMPatientId(wanted) => {
                    tags.dicom_patient_id.as_deref() == Some(wanted.as_str())
                }
                SearchByAttributeValue::DICOMAccessionNumber(wanted) => {
                    tags.dicom_accession_number.as_deref() == Some(wanted.as_str())
                }
                SearchByAttributeValue::DICOMStudyId(wanted) => {
                    tags.dicom_study_id.as_deref() == Some(wanted.as_str())
                }
                SearchByAttributeValue::DICOMStudyInstanceUID(wanted) => {
                    tags.dicom_study_instance_uid.as_deref() == Some(wanted.as_str())
                }
                SearchByAttributeValue::DICOMSeriesInstanceUID(wanted) => {
                    tags.dicom_series_instance_uid.as_deref() == Some(wanted.as_str())
                }
                SearchByAttributeValue::createdAt(wanted) => {
                    date_time_key(wanted) == instant_pair(image_set.created_at)
                }
                SearchByAttributeValue::updatedAt(wanted) => {
                    date_time_key(wanted) == instant_pair(image_set.latest_version.updated_at)
                }
                SearchByAttributeValue::DICOMStudyDateAndTime(wanted) => {
                    compare_study(tags, wanted) == Some(Ordering::Equal)
                }
                SearchByAttributeValue::isPrimary(wanted) => image_set.is_primary == *wanted,
            },
            Self::Between(range) => range.contains(image_set),
        }
    }
}

/// An inclusive range over ONE ordered attribute — the only attributes a range can bound,
/// the operator being documented as the one "for `imageSetDateTime`".
#[derive(Debug, Clone)]
enum RangeFilter {
    CreatedAt {
        lower: (i64, u32),
        upper: (i64, u32),
    },
    UpdatedAt {
        lower: (i64, u32),
        upper: (i64, u32),
    },
    StudyDateAndTime {
        lower: DICOMStudyDateAndTime,
        upper: DICOMStudyDateAndTime,
    },
}

impl RangeFilter {
    /// The range two bounds state, or `None` when they do not state one: bounds naming
    /// two different attributes, or an attribute that is not a date or a time and so has
    /// no range to lie in.
    fn new(lower: &SearchByAttributeValue, upper: &SearchByAttributeValue) -> Option<Self> {
        match (lower, upper) {
            (
                SearchByAttributeValue::createdAt(lower),
                SearchByAttributeValue::createdAt(upper),
            ) => Some(Self::CreatedAt {
                lower: date_time_key(lower),
                upper: date_time_key(upper),
            }),
            (
                SearchByAttributeValue::updatedAt(lower),
                SearchByAttributeValue::updatedAt(upper),
            ) => Some(Self::UpdatedAt {
                lower: date_time_key(lower),
                upper: date_time_key(upper),
            }),
            (
                SearchByAttributeValue::DICOMStudyDateAndTime(lower),
                SearchByAttributeValue::DICOMStudyDateAndTime(upper),
            ) => Some(Self::StudyDateAndTime {
                lower: lower.clone(),
                upper: upper.clone(),
            }),
            _ => None,
        }
    }

    /// This range as the canonical text its collection marker is digested from: the
    /// attribute it bounds and each bound, spelled as the value it is COMPARED by and
    /// length-prefixed where that value is text, so two ranges spell the same text exactly
    /// when they admit the same image sets.
    fn canonical(&self) -> String {
        match self {
            Self::CreatedAt { lower, upper } => format!(
                "createdAt {} {}",
                instant_canonical(*lower),
                instant_canonical(*upper)
            ),
            Self::UpdatedAt { lower, upper } => format!(
                "updatedAt {} {}",
                instant_canonical(*lower),
                instant_canonical(*upper)
            ),
            Self::StudyDateAndTime { lower, upper } => {
                let lower = study_bound_canonical(lower);
                let upper = study_bound_canonical(upper);
                format!(
                    "DICOMStudyDateAndTime {} {lower} {} {upper}",
                    lower.len(),
                    upper.len()
                )
            }
        }
    }

    /// Whether the bounds are in the order the documentation requires, `(lowerBound,
    /// upperBound)`.
    ///
    /// For a study date and time that is decided by the SAME placement the range is
    /// evaluated with ([`place_against_bound`]): the bounds state a usable range exactly
    /// when the earliest study date and time the lower bound admits is one the upper bound
    /// admits too. A bound naming no `DICOMStudyTime` bounds the whole of its date, so a
    /// time-less lower bound starts at the first instant of its date and a time-less upper
    /// bound runs to the last instant of its own — which is why two bounds of the same date
    /// state a range whenever either of them names no time, and are placed by time only
    /// when both do.
    fn is_ordered(&self) -> bool {
        match self {
            Self::CreatedAt { lower, upper } | Self::UpdatedAt { lower, upper } => lower <= upper,
            Self::StudyDateAndTime { lower, upper } => {
                place_against_bound(
                    &lower.dicom_study_date,
                    lower.dicom_study_time.as_deref(),
                    upper,
                ) != Ordering::Greater
            }
        }
    }

    /// Whether `image_set`'s stored attribute lies in this range. An image set carrying no
    /// study date lies in no study-date range: there is nothing to place against the
    /// bounds.
    fn contains(&self, image_set: &ImageSet) -> bool {
        match self {
            Self::CreatedAt { lower, upper } => {
                (*lower..=*upper).contains(&instant_pair(image_set.created_at))
            }
            Self::UpdatedAt { lower, upper } => (*lower..=*upper)
                .contains(&instant_pair(image_set.latest_version.updated_at)),
            Self::StudyDateAndTime { lower, upper } => {
                let tags = &image_set.dicom_tags;
                matches!(
                    compare_study(tags, lower),
                    Some(Ordering::Greater | Ordering::Equal)
                ) && matches!(
                    compare_study(tags, upper),
                    Some(Ordering::Less | Ordering::Equal)
                )
            }
        }
    }
}

/// The instant an image set's timestamp is compared by.
fn instant_pair(instant: SystemTime) -> (i64, u32) {
    let at = crate::state::to_date_time(instant);
    (at.secs(), at.subsec_nanos())
}

/// Where the study date and time an image set holds sits against `bound`, or `None` when
/// the image set holds no study date and so cannot be placed against one.
///
/// A bound that names no `DICOMStudyTime` bounds the whole study DATE: only the dates are
/// compared, so every study of that date is inside it whatever its time.
fn compare_study(tags: &DICOMTags, bound: &DICOMStudyDateAndTime) -> Option<Ordering> {
    let stored_date = tags.dicom_study_date.as_deref()?;
    Some(place_against_bound(
        stored_date,
        tags.dicom_study_time.as_deref(),
        bound,
    ))
}

/// Where the study date and time `(candidate_date, candidate_time)` sits against `bound` —
/// the ONE placement every study-date-and-time comparison this operation makes goes
/// through, so the check that decides whether a range is usable and the evaluation of that
/// range cannot read the same pair of bounds differently.
///
/// A bound that names no `DICOMStudyTime` bounds the whole study DATE: only the dates are
/// compared, so every time of that date is inside it. A candidate with no time is placed
/// at the start of its date — which is both where a stored study carrying no time sits and
/// the earliest study a time-less LOWER BOUND admits, so the candidate may be either a
/// stored pair or a lower bound's own value.
fn place_against_bound(
    candidate_date: &str,
    candidate_time: Option<&str>,
    bound: &DICOMStudyDateAndTime,
) -> Ordering {
    let by_date = candidate_date.cmp(bound.dicom_study_date.as_str());
    if by_date != Ordering::Equal {
        return by_date;
    }
    let Some(bound_time) = bound.dicom_study_time.as_deref() else {
        return Ordering::Equal;
    };
    candidate_time.unwrap_or_default().cmp(bound_time)
}
