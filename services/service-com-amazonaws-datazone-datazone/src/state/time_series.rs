// SPDX-License-Identifier: CC0-1.0

//! Time series data points: the points `PostTimeSeriesDataPoints` imports for an entity,
//! the series they make up, and the views every operation that reports one renders it
//! with.
//!
//! A data point is imported "for the specified asset" (smithy_query query="doc"
//! shape="PostTimeSeriesDataPoints"), so the series lives ON the asset
//! ([`super::Asset::time_series`]) and goes with it when the asset is deleted. A series is
//! addressed by a FORM NAME — every operation here takes one — and holds the points of
//! that form in instant order, so a window selects a span of it and a page resumes inside
//! it.
//!
//! Every one of these operations applies to the `ASSET` member of
//! `TimeSeriesEntityType` only: the catalog's record of an entity is not where its series
//! lives, so a call addressing a listing is refused on that member
//! ([`entity_type_scope_message`]) rather than answered from the published entity.
//!
//! A FORM is a resource of the entity: it comes into being when data points are imported
//! under its name and is gone once the form is deleted, so a read addressing a form name
//! the entity has no series for is a miss ([`time_series_form_not_found_message`]) rather
//! than an empty answer.

use std::collections::BTreeMap;

use super::{date_time, Asset, Domain, ENTITY_TYPE_ASSET, SERVICE_FORM_TYPE_NAMESPACE};

/// The `TimeSeriesEntityType` member that addresses the catalog's record of an entity
/// rather than the entity itself (model enum
/// `com.amazonaws.datazone#TimeSeriesEntityType`: ASSET | LISTING). The other member is
/// [`ENTITY_TYPE_ASSET`], and it is the only one these operations apply to.
pub const TIME_SERIES_ENTITY_TYPE_LISTING: &str = "LISTING";

/// `contentSummary`'s modelled `@length` ceiling (smithy_query
/// shape="TimeSeriesDataPointSummaryFormOutput" member="contentSummary": max 20000),
/// which is a fraction of what `content` itself admits (max 500000) — so the summary a
/// listing reports is the stored content cut to this many characters.
pub const CONTENT_SUMMARY_MAX_LEN: usize = 20_000;

/// How many time series FORMS this emulator keeps for one entity.
///
/// AWS publishes no quota for this, so it is a CHOSEN bound: it exists so an import loop
/// cannot grow the emulator's heap without limit, and a post past it is refused with the
/// quota error the operation models rather than silently dropping a stored point.
pub const MAX_TIME_SERIES_FORMS_PER_ENTITY: usize = 50;

/// How many data points this emulator keeps in ONE form's series, bounded for the same
/// reason and refused the same way as [`MAX_TIME_SERIES_FORMS_PER_ENTITY`].
pub const MAX_TIME_SERIES_DATA_POINTS_PER_FORM: usize = 500;

/// How many forms ONE post may list (`TimeSeriesDataPointFormInputList` carries no modelled
/// length).
///
/// AWS publishes no quota for this either, so it is a CHOSEN bound, and it is read BEFORE
/// the request's forms are resolved: resolving one form reads the form type's stored model
/// and parses the form's content, so this is what keeps the work one request can ask for
/// bounded, whatever the list it sends. Refused with the same quota error as the bounds
/// above.
pub const MAX_TIME_SERIES_FORMS_PER_POST: usize = 100;

/// The `ServiceQuotaExceededException` message a post listing more forms than
/// [`MAX_TIME_SERIES_FORMS_PER_POST`] is refused with: the emulator's own bound and the
/// number the request asked for, so the caller can see by how much.
#[must_use]
pub fn too_many_posted_forms_message(asked: usize) -> String {
    format!(
        "this emulator imports at most {MAX_TIME_SERIES_FORMS_PER_POST} time series data \
         points in one call, and this request lists {asked}"
    )
}

/// The key one data point is filed under inside its form's series: the instant the point
/// carries, then the point's own id.
///
/// So one walk of a series is in instant order, two points imported for the same instant
/// both stand (a series is a log, not a map keyed by time), and a pagination token can
/// resume strictly past the point a page ended on.
pub type TimeSeriesCursor = (i64, String);

/// One stored time series data point: the content of one `TimeSeriesDataPointFormInput`,
/// plus the id this emulator minted for it and the provenance of the post that imported
/// it.
#[derive(Debug, Clone)]
pub struct TimeSeriesDataPoint {
    /// The minted `DataPointIdentifier` — what `GetTimeSeriesDataPoint` addresses this
    /// point by.
    pub id: String,
    /// The name of the time series form this point belongs to, which is also the key its
    /// series is filed under on the entity.
    pub form_name: String,
    pub type_identifier: String,
    /// The revision of the form type the point's content is an instance of: the one the
    /// request pinned, else the revision the stored form type is at
    /// ([`resolved_data_point`]).
    pub type_revision: String,
    /// The instant the point carries, in epoch milliseconds — the `timestamp` the
    /// request set, which is what a window selects on and what a read reports.
    pub timestamp_ms: i64,
    pub content: Option<String>,
    /// The `clientToken` of the `PostTimeSeriesDataPoints` that imported this point, so a
    /// replay of that request answers with the points it already imported instead of
    /// importing a second copy of them.
    pub client_token: Option<String>,
    /// This point's position in the `forms` list of the post that imported it, so a
    /// replayed post answers with its forms in the order it sent them.
    pub posted_index: usize,
}

impl TimeSeriesDataPoint {
    /// Where this point sits in its form's series.
    #[must_use]
    pub fn cursor(&self) -> TimeSeriesCursor {
        (self.timestamp_ms, self.id.clone())
    }

    /// This point as the modelled `TimeSeriesDataPointFormOutput` — the full form, with
    /// its content — which is what the post that imports one and
    /// `GetTimeSeriesDataPoint` both report.
    #[must_use]
    pub fn form_output(&self) -> crate::ops::types::TimeSeriesDataPointFormOutput {
        crate::ops::types::TimeSeriesDataPointFormOutput {
            form_name: self.form_name.clone(),
            type_identifier: self.type_identifier.clone(),
            type_revision: Some(self.type_revision.clone()),
            timestamp: date_time(self.timestamp_ms),
            content: self.content.clone(),
            id: Some(self.id.clone()),
        }
    }

    /// This point as the modelled `TimeSeriesDataPointSummaryFormOutput` — the form with
    /// its content SUMMARISED ([`CONTENT_SUMMARY_MAX_LEN`]) — which is what a listing of
    /// the series and the latest-points member of an entity read both report.
    #[must_use]
    pub fn summary_output(&self) -> crate::ops::types::TimeSeriesDataPointSummaryFormOutput {
        crate::ops::types::TimeSeriesDataPointSummaryFormOutput {
            form_name: self.form_name.clone(),
            type_identifier: self.type_identifier.clone(),
            type_revision: Some(self.type_revision.clone()),
            timestamp: date_time(self.timestamp_ms),
            content_summary: self.content.as_deref().map(content_summary),
            id: Some(self.id.clone()),
        }
    }

    /// Whether this point is the one `posted` describes: the same form, the same form
    /// type at the same revision, the same instant and the same content.
    ///
    /// What decides whether a repeated `clientToken` is a REPLAY of the post that imported
    /// this point, or a different request reusing the token.
    #[must_use]
    pub fn records(&self, posted: &PostedDataPoint) -> bool {
        self.form_name == posted.form_name
            && self.type_identifier == posted.type_identifier
            && self.type_revision == posted.type_revision
            && self.timestamp_ms == posted.timestamp_ms
            && self.content == posted.content
    }
}

/// The content of one `TimeSeriesDataPointFormInput` after the domain's form types have
/// been consulted: everything a stored point carries except the identity this emulator
/// mints for it.
#[derive(Debug, Clone)]
pub struct PostedDataPoint {
    pub form_name: String,
    pub type_identifier: String,
    pub type_revision: String,
    pub timestamp_ms: i64,
    pub content: Option<String>,
}

/// The time series of ONE entity: every form's series, keyed by the form name the
/// operations address it with.
#[derive(Debug, Clone, Default)]
pub struct EntityTimeSeries {
    /// form name -> that form's points, keyed by [`TimeSeriesCursor`] so each series is
    /// held in instant order. Bounded by [`MAX_TIME_SERIES_FORMS_PER_ENTITY`] and
    /// [`MAX_TIME_SERIES_DATA_POINTS_PER_FORM`], which the post that imports a point
    /// applies.
    forms: BTreeMap<String, BTreeMap<TimeSeriesCursor, TimeSeriesDataPoint>>,
}

impl EntityTimeSeries {
    /// How many forms this entity has a series for — what
    /// [`MAX_TIME_SERIES_FORMS_PER_ENTITY`] bounds.
    #[must_use]
    pub fn form_count(&self) -> usize {
        self.forms.len()
    }

    /// How many points the series of `form_name` holds — what
    /// [`MAX_TIME_SERIES_DATA_POINTS_PER_FORM`] bounds. Zero for a form this entity has
    /// no series for.
    #[must_use]
    pub fn point_count(&self, form_name: &str) -> usize {
        self.forms.get(form_name).map_or(0, BTreeMap::len)
    }

    /// Whether this entity has a series for `form_name` at all.
    #[must_use]
    pub fn has_form(&self, form_name: &str) -> bool {
        self.forms.contains_key(form_name)
    }

    /// The points of `form_name`, OLDEST first. The series is keyed by the instant each
    /// point carries, so walking it forwards is chronological and walking it backwards is
    /// newest-first.
    pub fn points(
        &self,
        form_name: &str,
    ) -> impl DoubleEndedIterator<Item = &TimeSeriesDataPoint> + '_ {
        self.forms.get(form_name).into_iter().flat_map(BTreeMap::values)
    }

    /// The point `id` of the series `form_name`, when this entity holds it.
    ///
    /// A linear walk of one form's series, deliberately: the series is bounded by
    /// [`MAX_TIME_SERIES_DATA_POINTS_PER_FORM`], so one lookup rule shared by every
    /// handler is worth more than a second index to keep in step.
    #[must_use]
    pub fn point(&self, form_name: &str, id: &str) -> Option<&TimeSeriesDataPoint> {
        self.points(form_name).find(|point| point.id == id)
    }

    /// The LATEST point of every form this entity has a series for, in form-name order:
    /// "the latest data point that was imported into the time series form for the asset"
    /// (smithy_query shape="GetAssetOutput"
    /// member="latestTimeSeriesDataPointFormsOutput"), as the summary form each is
    /// reported with.
    #[must_use]
    pub fn latest_forms(&self) -> Vec<crate::ops::types::TimeSeriesDataPointSummaryFormOutput> {
        self.forms
            .values()
            .filter_map(|series| series.values().next_back())
            .map(TimeSeriesDataPoint::summary_output)
            .collect()
    }

    /// The points one `clientToken` imported, in the order that post listed them.
    #[must_use]
    pub fn posted_with_token(&self, token: &str) -> Vec<&TimeSeriesDataPoint> {
        let mut posted: Vec<&TimeSeriesDataPoint> = self
            .forms
            .values()
            .flat_map(BTreeMap::values)
            .filter(|point| point.client_token.as_deref() == Some(token))
            .collect();
        posted.sort_by_key(|point| point.posted_index);
        posted
    }

    /// File `point` in the series of its own form.
    ///
    /// The cursor carries the point's minted id, which is unique within the process, so
    /// this never replaces a stored point.
    pub fn import(&mut self, point: TimeSeriesDataPoint) {
        self.forms
            .entry(point.form_name.clone())
            .or_default()
            .insert(point.cursor(), point);
    }

    /// Delete the whole series of `form_name` — "deletes the specified time series form
    /// for the specified asset" (smithy_query query="doc"
    /// shape="DeleteTimeSeriesDataPoints") — and answer how many points went with it.
    pub fn remove_form(&mut self, form_name: &str) -> usize {
        self.forms
            .remove(form_name)
            .map_or(0, |series| series.len())
    }
}

/// The `latestTimeSeriesDataPointFormsOutput` an asset read reports: the latest data
/// point of every time series form the asset has one for
/// ([`EntityTimeSeries::latest_forms`]), or `None` for an asset nothing has been imported
/// for, so the member is omitted rather than reported as an empty list.
///
/// Shared by every operation that reports an asset (`GetAsset`, `CreateAssetRevision`) so
/// a read and a revision cannot describe one asset's series differently.
#[must_use]
pub fn latest_data_point_forms(
    asset: &Asset,
) -> Option<Vec<crate::ops::types::TimeSeriesDataPointSummaryFormOutput>> {
    let latest = asset.time_series.latest_forms();
    (!latest.is_empty()).then_some(latest)
}

/// The `ResourceNotFoundException` message a time series call is refused with when the
/// domain holds no entity the request addresses — one never created, or one a delete has
/// removed.
///
/// Recorded behaviour, and fixed text naming the KIND of entity only: nothing the caller
/// sent appears in it, so the answer is the same on every repeated call. Distinct from
/// [`super::ASSET_NOT_FOUND_MESSAGE`], which is what the operations that address an asset
/// as their own resource answer.
pub const TIME_SERIES_ENTITY_NOT_FOUND_MESSAGE: &str =
    "Requested asset cannot be found in domain";

/// The `ValidationException` message a call addressing an entity type it does not apply to
/// is refused with: the operation's own name and the `TimeSeriesEntityType` member it is
/// confined to.
///
/// Recorded behaviour, shared by every time series operation — each names itself, which is
/// why the operation appears in it. Both parts come from the service (the operation called
/// and a member of a modelled enum), so nothing the caller sent appears in it.
#[must_use]
pub fn entity_type_scope_message(operation: &str) -> String {
    format!("{operation} can only apply to scope={ENTITY_TYPE_ASSET}.")
}

/// The `ResourceNotFoundException` message a call addressing a time series form the entity
/// has no series for is refused with.
///
/// Recorded behaviour: the sentence names the `formName` the request asked for and the
/// entity it asked under, which is what tells one miss from another — a form is a resource
/// OF the entity, so a form name nothing has been imported under, or one a delete has
/// removed, names no series there.
#[must_use]
pub fn time_series_form_not_found_message(form_name: &str, entity_id: &str) -> String {
    format!("The given formName={form_name} not exist under entityId={entity_id}.")
}

/// The `ResourceNotFoundException` message a read of a data point the entity's series
/// does not hold is refused with.
///
/// Recorded behaviour: the sentence names all three parts of the address a data point is
/// read by — the point, the entity and the form — so it says which read missed, and it is
/// what a read answers whether the point was never imported, was already deleted, or
/// belongs to another form's series.
#[must_use]
pub fn time_series_data_point_not_found_message(
    point_id: &str,
    entity_id: &str,
    form_name: &str,
) -> String {
    format!(
        "The given dataPoint={point_id} not found with entityId={entity_id} and formName={form_name}."
    )
}

/// The `ValidationException` message a form naming a form type no domain holds and the
/// service does not define is refused with.
///
/// Recorded behaviour: the type is named the way this service names a form type in the
/// dependency graph ([`super::graph_object`]'s `<tag>#<domainId>#<identifier>`, with the
/// [`super::GRAPH_TAG_FORM_TYPE`] tag), and the sentence says that this object is not
/// registered.
#[must_use]
pub fn form_type_not_registered_message(domain_id: &str, form_type_name: &str) -> String {
    format!(
        "Type {}#{domain_id}#{form_type_name} is not registered",
        super::GRAPH_TAG_FORM_TYPE
    )
}

/// `content` as the modelled `contentSummary`: the content itself when it fits, else its
/// first [`CONTENT_SUMMARY_MAX_LEN`] characters, so the summary satisfies the member's own
/// `@length` however long the stored content is.
#[must_use]
pub fn content_summary(content: &str) -> String {
    content.chars().take(CONTENT_SUMMARY_MAX_LEN).collect()
}

/// The pagination token a page of a series ends with: the cursor of the last point it
/// reported, rendered the way every other listing in this service renders a cursor
/// ([`super::encode_page_token`]).
#[must_use]
pub fn encode_data_point_token(cursor: &TimeSeriesCursor) -> String {
    super::encode_page_token(&format!("{}\u{0}{}", cursor.0, cursor.1))
}

/// The cursor a `nextToken` resumes after, or `None` when the token is not one this
/// service issued.
#[must_use]
pub fn decode_data_point_token(token: &str) -> Option<TimeSeriesCursor> {
    let decoded = super::decode_page_token(token)?;
    let (instant, id) = decoded.split_once('\u{0}')?;
    Some((instant.parse::<i64>().ok()?, id.to_string()))
}

/// The entity whose time series the request addresses, when the domain holds it.
///
/// Only an ASSET has a series: every time series operation applies to
/// [`ENTITY_TYPE_ASSET`] alone ([`entity_type_scope_message`]), which each refuses before
/// reaching this, so the identifier addresses an asset of the domain. Shared by every one
/// of them so none resolves an entity differently; a `None` is refused with
/// [`TIME_SERIES_ENTITY_NOT_FOUND_MESSAGE`].
#[must_use]
pub fn time_series_entity<'a>(domain: &'a Domain, entity_id: &str) -> Option<&'a Asset> {
    domain.assets.get(entity_id)
}

/// [`time_series_entity`], for a call that WRITES the series (a post, or the delete of a
/// form).
#[must_use]
pub fn time_series_entity_mut<'a>(domain: &'a mut Domain, entity_id: &str) -> Option<&'a mut Asset> {
    domain.assets.get_mut(entity_id)
}

/// What one `TimeSeriesDataPointFormInput` is stored as, or the message it is refused
/// with.
///
/// A data point's form is an instance of a metadata form TYPE, so the type the form names
/// has to be one that is registered: `typeIdentifier` is a `FormTypeIdentifier`, resolved
/// to the form type's own name by [`super::form_type_reference_name`], and that name has
/// to belong either to a form type the domain holds — every domain holds the ones the
/// service defines ([`super::managed_form_types`]) — or to the service's own namespace
/// ([`SERVICE_FORM_TYPE_NAMESPACE`]), whose types are registered everywhere. A pinned
/// `typeRevision` is checked against the revision the stored form type is at, the way an
/// asset's `typeRevision` is ([`super::asset_type_revision`]); a request that pins none
/// takes that stored revision, or the first revision of a type in the service's namespace
/// that no store holds, which carries no stored revision to read.
///
/// A form's `content` is an INSTANCE of that revision of the form type, so it is checked
/// against the schema that revision's model declares: a document carrying a member the
/// form type does not declare is refused ([`super::content_schema_refusal`]) rather than
/// imported.
///
/// Shared by the post that imports a point and by the replay check that decides whether a
/// repeated `clientToken` is the same request, so the two cannot read one form
/// differently.
pub fn resolved_data_point(
    domain: &Domain,
    form: &crate::ops::types::TimeSeriesDataPointFormInput,
) -> Result<PostedDataPoint, String> {
    let timestamp_ms = form.timestamp.to_millis().map_err(|_| {
        format!(
            "timestamp of form {} is not an instant this service can record",
            form.form_name
        )
    })?;
    let type_name = super::form_type_reference_name(&form.type_identifier);
    let type_revision = match domain.form_types.get(type_name) {
        Some(form_type) => {
            let stored_revision = form_type
                .latest_revision()
                .map(super::FormTypeRevision::revision_string)
                .unwrap_or_else(|| super::FIRST_REVISION.to_string());
            let type_revision = match form.type_revision.as_deref() {
                Some(pinned) => {
                    if form_type.revision(pinned).is_none() {
                        return Err(format!(
                            "typeRevision {pinned} is not a revision of form type {}, which is at revision {stored_revision}",
                            form.type_identifier
                        ));
                    }
                    pinned.to_string()
                }
                None => stored_revision,
            };
            // The form's content is an INSTANCE of that revision of the form type, so the
            // model that revision declares is the schema it is checked against: a content
            // document carrying a member the type does not declare is refused here, before
            // the point is imported ([`super::content_schema_refusal`]).
            if let (Some(content), Some(revision)) =
                (form.content.as_deref(), form_type.revision(&type_revision))
            {
                if let Some(refusal) = super::content_schema_refusal(
                    &form_type.name,
                    &revision.model_smithy,
                    content,
                ) {
                    return Err(refusal);
                }
            }
            type_revision
        }
        // A form type in the service's namespace that no store holds is registered all
        // the same, so there is no stored revision to check a pin against or to fall back
        // on: the pin is taken as given, and a request that pins none takes the first
        // revision.
        None if form.type_identifier.starts_with(SERVICE_FORM_TYPE_NAMESPACE) => form
            .type_revision
            .clone()
            .unwrap_or_else(|| super::FIRST_REVISION.to_string()),
        None => return Err(form_type_not_registered_message(&domain.id, type_name)),
    };
    Ok(PostedDataPoint {
        form_name: form.form_name.clone(),
        type_identifier: form.type_identifier.clone(),
        type_revision,
        timestamp_ms,
        content: form.content.clone(),
    })
}
