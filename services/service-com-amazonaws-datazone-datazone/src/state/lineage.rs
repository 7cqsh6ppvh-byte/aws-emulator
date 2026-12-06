// SPDX-License-Identifier: CC0-1.0

//! Data lineage events: the record a posted event keeps, the reading of the OpenLineage
//! run event a post carries, and the processing the clock owes it.
//!
//! An event is posted as a PAYLOAD rather than as modelled members ("The data lineage
//! event that you want to post. Only open-lineage run event are supported as events.",
//! smithy_query query="doc" shape="PostLineageEventInput" member="event"), so the members
//! the service reads out of it are read HERE — the one place that decides whether a
//! payload is a run event at all, and what that event says. The pieces it reads are
//! exactly the ones the model reports back for an event
//! (`OpenLineageRunEventSummary`: `eventType`, `runId`, `job`, `inputs`, `outputs` —
//! smithy_query shape="OpenLineageRunEventSummary"), so nothing is kept that the service
//! does not report.
//!
//! Processing is ASYNCHRONOUS: the post records an event the service has accepted and not
//! yet processed, so a read straight after it reports a non-terminal
//! `LineageEventProcessingStatus` and the event carries the instant its next status is
//! due; [`settle_lineage_events`] is what moves it on once that instant has passed, and no
//! handler ever sleeps for it.
//!
//! What the terminal status reports HERE is the event record: the payload was read as a run
//! event and is stored, so every operation addressed by the event's own identifier serves
//! it. Reaching it is also what builds the lineage NODES the event contributes to
//! ([`super::record_lineage_nodes`]), which is the other half of processing it: the graph a
//! node operation reports holds exactly the nodes the processed events named.

use super::{date_time, Domain};

/// The `LineageEventProcessingStatus` members this emulator uses (model enum
/// `com.amazonaws.datazone#LineageEventProcessingStatus`: REQUESTED | PROCESSING | SUCCESS
/// | FAILED).
///
/// `REQUESTED` is the status an accepted event carries, `PROCESSING` the one it is being
/// read in, and `SUCCESS` where a processed event lands. `FAILED` reports processing that
/// went wrong: an event this emulator stores has already been read in full by
/// [`posted_lineage_event`] — a payload it cannot read is refused by the post itself — so
/// no stored event is ever in it, and it is not named here.
pub const LINEAGE_EVENT_PROCESSING_STATUS_REQUESTED: &str = "REQUESTED";
pub const LINEAGE_EVENT_PROCESSING_STATUS_PROCESSING: &str = "PROCESSING";
pub const LINEAGE_EVENT_PROCESSING_STATUS_SUCCESS: &str = "SUCCESS";

/// The span this emulator gives one step of a lineage event's processing: how long after
/// the post its next status is due (`REQUESTED` -> `PROCESSING`, then `PROCESSING` ->
/// `SUCCESS`).
///
/// AWS does not document how long processing takes, so this is a CHOSEN span. It is
/// deliberately non-zero: a caller that reads the event straight after posting it must
/// still observe the non-terminal status the real service reports.
pub const LINEAGE_EVENT_SETTLE_MS: i64 = 3_000;

/// The most lineage events this emulator stores in one domain.
///
/// A CHOSEN ceiling, not a published quota: `PostLineageEvent` is a caller-driven growth
/// site, so the per-domain event map has to be bounded or a post loop grows the emulator's
/// heap without limit. The refusal past it is the `ServiceQuotaExceededException` the
/// operation already models.
pub const MAX_LINEAGE_EVENTS_PER_DOMAIN: usize = 500;

/// The most BYTES of posted payloads this emulator keeps in one domain.
///
/// The event count alone does not bound the heap: a payload is up to the 300000 bytes the
/// model admits (smithy_query shape="LineageEvent"), so what has to be capped is the
/// PRODUCT of how many events a domain keeps and how large each one is. A CHOSEN ceiling,
/// with the same refusal as the count.
pub const MAX_LINEAGE_EVENT_BYTES_PER_DOMAIN: usize = 2 * 1024 * 1024;

/// Whether recording a payload of `payload_len` bytes would take `domain` past either
/// ceiling on the lineage events it keeps, and the message naming the one it would.
///
/// Answered BEFORE anything is stored, so a refused post records nothing at all.
#[must_use]
pub fn lineage_store_full(domain: &Domain, payload_len: usize) -> Option<String> {
    if domain.lineage_events.len() >= MAX_LINEAGE_EVENTS_PER_DOMAIN {
        return Some(format!(
            "this emulator stores at most {MAX_LINEAGE_EVENTS_PER_DOMAIN} lineage events in one domain"
        ));
    }
    let stored: usize = domain
        .lineage_events
        .values()
        .map(|event| event.event.len())
        .sum();
    (stored.saturating_add(payload_len) > MAX_LINEAGE_EVENT_BYTES_PER_DOMAIN).then(|| {
        format!(
            "this emulator stores at most {MAX_LINEAGE_EVENT_BYTES_PER_DOMAIN} bytes of lineage events in one domain"
        )
    })
}

/// A node an OpenLineage run event names: the namespace it lives in and its name, which is
/// the pair the model reports one with (`NameIdentifier`, smithy_query
/// shape="NameIdentifier").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageName {
    pub namespace: Option<String>,
    pub name: String,
}

impl LineageName {
    /// This pair as the modelled `NameIdentifier`, so the post that read it and every
    /// later read report one spelling of it.
    #[must_use]
    pub fn identifier(&self) -> crate::ops::types::NameIdentifier {
        crate::ops::types::NameIdentifier {
            name: Some(self.name.clone()),
            namespace: self.namespace.clone(),
        }
    }
}

/// What the service read out of a posted OpenLineage RUN event: the members the model
/// reports back for it (smithy_query shape="OpenLineageRunEventSummary").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEventSummary {
    /// The event's `eventType`, a member of `OpenLineageRunState` (smithy_query
    /// shape="OpenLineageRunState"). `None` for a run event that states none, which the
    /// OpenLineage run event schema leaves optional.
    pub event_type: Option<String>,
    /// The `runId` of the run the event is about.
    pub run_id: String,
    /// The job the run belongs to.
    pub job: LineageName,
    /// The datasets the run read, in the order the event listed them.
    pub inputs: Vec<LineageName>,
    /// The datasets the run wrote, in the order the event listed them.
    pub outputs: Vec<LineageName>,
}

impl RunEventSummary {
    /// This summary as the modelled `EventSummary` union, whose one member is the run
    /// event summary (smithy_query shape="EventSummary").
    #[must_use]
    pub fn event_summary(&self) -> crate::ops::types::EventSummary {
        crate::ops::types::EventSummary::openLineageRunEventSummary(
            crate::ops::types::OpenLineageRunEventSummary {
                event_type: self.event_type.clone(),
                run_id: Some(self.run_id.clone()),
                job: Some(self.job.identifier()),
                inputs: Some(self.inputs.iter().map(LineageName::identifier).collect()),
                outputs: Some(self.outputs.iter().map(LineageName::identifier).collect()),
            },
        )
    }
}

/// One stored lineage event: the payload as posted, what the service read out of it, and
/// where its processing has got to.
#[derive(Debug, Clone)]
pub struct LineageEvent {
    /// The event's own `LineageEventIdentifier`, minted by
    /// [`super::ComAmazonawsDatazoneDatazoneState::mint_id`] — fourteen
    /// lowercase-alphanumeric characters, which is what the model's `^[a-z0-9]{14}$`
    /// pattern admits (smithy_query shape="LineageEventIdentifier").
    pub id: String,
    pub domain_id: String,
    /// The payload the post carried, byte for byte: `GetLineageEvent` serves the event
    /// back as its own payload, so what a reader gets is what the poster sent, and a
    /// repeat of a post is recognised by comparing against it.
    pub event: Vec<u8>,
    /// The `eventTime` the event states, as epoch milliseconds.
    pub event_time_ms: i64,
    pub summary: RunEventSummary,
    /// One of the [`LINEAGE_EVENT_PROCESSING_STATUS_REQUESTED`] … constants.
    pub processing_status: String,
    /// When the next status of an event still being processed is due. `None` once it has
    /// reached a terminal status.
    pub status_due_ms: Option<i64>,
    pub created_by: String,
    pub created_at_ms: i64,
    /// The `@idempotencyToken` the post carried, so a replay of that post answers with
    /// this event instead of recording a second one.
    pub client_token: Option<String>,
    /// When the event's processing reached its terminal status: the instant the clock OWED
    /// that step, not the instant a caller happened to settle it, so what the processing
    /// produced reports a clock-derived time. `None` while the event is still being
    /// processed.
    pub processing_completed_at_ms: Option<i64>,
    /// Whether the lineage NODES this event contributes have been recorded
    /// ([`super::record_lineage_nodes`]).
    ///
    /// Building the graph is the last step of processing the event, so it is owed once the
    /// processing status is terminal; this is what makes it happen EXACTLY once, however
    /// many times the clock is settled afterwards.
    pub nodes_recorded: bool,
}

impl LineageEvent {
    /// When this event was posted, as the modelled `CreatedAt` timestamp.
    #[must_use]
    pub fn created_at(&self) -> ::aws_smithy_types::DateTime {
        date_time(self.created_at_ms)
    }

    /// The instant the event itself states, as the modelled `Timestamp`.
    #[must_use]
    pub fn event_time(&self) -> ::aws_smithy_types::DateTime {
        date_time(self.event_time_ms)
    }

    /// Whether this event IS the one `payload` posts: an `@idempotencyToken` identifies one
    /// request, so a repeat carrying the same payload is that same request and a repeat
    /// carrying another payload is a second one. Compared byte for byte, which is the
    /// identity of the payload the poster sent.
    #[must_use]
    pub fn records(&self, payload: &[u8]) -> bool {
        self.event == payload
    }

    /// This event's position in the one total order a listing of lineage events pages
    /// over: the instant the event itself states, then its own id.
    ///
    /// The instant is the ordering a listing of lineage events is windowed and sorted by
    /// — `timestampAfter`/`timestampBefore` bound "the after timestamp of a lineage
    /// event" and "the before timestamp of a lineage event", and `sortOrder` is the only
    /// ordering member the operation takes (smithy_query
    /// operation="ListLineageEvents") — so the field is not the caller's to pick. Two
    /// events stating the same millisecond are ordered by id after it, which is what
    /// makes the key TOTAL, so a page's token (which carries this key) resumes after
    /// exactly one of them.
    ///
    /// Formed by [`super::instant_order_key`], the one place the bias and padding that
    /// make the text order of such a key its numeric order are written — a run event may
    /// state an instant before the epoch, which is what that bias is for.
    #[must_use]
    pub fn order_key(&self) -> String {
        super::instant_order_key(self.event_time_ms, &self.id)
    }

    /// This event as the modelled `LineageEventSummary` a listing reports it with.
    ///
    /// Every member is read off the stored record, so a listing and `GetLineageEvent`
    /// cannot describe one event differently.
    #[must_use]
    pub fn item(&self) -> crate::ops::types::LineageEventSummary {
        crate::ops::types::LineageEventSummary {
            id: Some(self.id.clone()),
            domain_id: Some(self.domain_id.clone()),
            processing_status: Some(self.processing_status.clone()),
            event_time: Some(self.event_time()),
            event_summary: Some(self.summary.event_summary()),
            created_by: Some(self.created_by.clone()),
            created_at: Some(self.created_at()),
        }
    }
}

/// The event `PostLineageEvent` records: accepted, with its first processing step already
/// due at `due_ms`.
///
/// The one place a lineage event is created, so no later path can shape the record
/// differently.
#[must_use]
pub fn accepted_lineage_event(
    id: String,
    domain_id: String,
    posted: PostedLineageEvent,
    created_by: String,
    client_token: Option<String>,
    now: i64,
    due_ms: i64,
) -> LineageEvent {
    LineageEvent {
        id,
        domain_id,
        event: posted.event,
        event_time_ms: posted.event_time_ms,
        summary: posted.summary,
        processing_status: LINEAGE_EVENT_PROCESSING_STATUS_REQUESTED.to_string(),
        status_due_ms: Some(due_ms),
        created_by,
        created_at_ms: now,
        client_token,
        // The nodes a run event contributes are built by its PROCESSING, which has not
        // started yet: a freshly accepted event has contributed none and has completed
        // nothing.
        nodes_recorded: false,
        processing_completed_at_ms: None,
    }
}

/// Move every lineage event of `domain` to the status the clock already owes it at `now`:
/// an accepted event starts being processed, and one being processed succeeds.
///
/// What the move reports is the event RECORD — read as a run event, stored, and served by
/// every operation addressed by its identifier. The NODES the event contributes are
/// recorded by [`super::ComAmazonawsDatazoneDatazoneState::settle_clock`] once this has
/// moved the event to its terminal status, in a pass of its own because a node this store
/// does not hold yet needs a minted id.
///
/// Writes exactly what was already owed at this instant whether or not anybody called,
/// which is what lets a reporting operation reach it. An event several spans behind
/// catches up in one pass, one status at a time, so the event a late reader sees is the
/// event a punctual one would have seen.
pub fn settle_lineage_events(domain: &mut Domain, now: i64) {
    for event in domain.lineage_events.values_mut() {
        while let Some(due_at) = event.status_due_ms.filter(|due| *due <= now) {
            match event.processing_status.as_str() {
                LINEAGE_EVENT_PROCESSING_STATUS_REQUESTED => {
                    event.processing_status =
                        LINEAGE_EVENT_PROCESSING_STATUS_PROCESSING.to_string();
                    event.status_due_ms = Some(due_at + LINEAGE_EVENT_SETTLE_MS);
                }
                LINEAGE_EVENT_PROCESSING_STATUS_PROCESSING => {
                    event.processing_status = LINEAGE_EVENT_PROCESSING_STATUS_SUCCESS.to_string();
                    event.status_due_ms = None;
                    // The instant this step was DUE, which is when processing finished
                    // whether or not anybody called then.
                    event.processing_completed_at_ms = Some(due_at);
                }
                // No terminal status owes the clock anything.
                _ => event.status_due_ms = None,
            }
        }
    }
}

/// A payload `PostLineageEvent` has read as an OpenLineage run event: the payload itself,
/// the instant it states, and what the service read out of it.
#[derive(Debug, Clone)]
pub struct PostedLineageEvent {
    pub event: Vec<u8>,
    pub event_time_ms: i64,
    pub summary: RunEventSummary,
}

/// The payload member an OpenLineage run event states its instant in.
const EVENT_TIME: &str = "eventTime";

/// The payload member an OpenLineage run event states its run state in, targeting
/// `OpenLineageRunState` (smithy_query shape="OpenLineageRunState").
const EVENT_TYPE: &str = "eventType";

/// The payload members that make an OpenLineage event a RUN event: the run it reports and
/// the job that run belongs to. An event reporting a dataset or a job alone carries no
/// `run`, which is what distinguishes it.
const RUN: &str = "run";
const RUN_ID: &str = "runId";
const JOB: &str = "job";

/// The payload members an OpenLineage run event lists the datasets a run read and wrote in.
const INPUTS: &str = "inputs";
const OUTPUTS: &str = "outputs";

/// The members a `NameIdentifier` is read from: an OpenLineage job and dataset each carry
/// a name and the namespace it is unique in.
const NAME: &str = "name";
const NAMESPACE: &str = "namespace";

/// Read `payload` as the OpenLineage RUN event a post carries, or say why it is not one.
///
/// The one reading of a posted payload: what makes a payload servable is that it is an
/// OpenLineage run event — a JSON object reporting a `run` with a `runId`, the `job` that
/// run belongs to, and the instant the event happened at — so a payload that is not JSON,
/// reports another kind of event, or leaves out one of those members is refused by
/// [`NOT_OPEN_LINEAGE_EVENT_MESSAGE`], and nothing is recorded for it.
pub fn posted_lineage_event(payload: &[u8]) -> Result<PostedLineageEvent, String> {
    let document: ::serde_json::Value = ::serde_json::from_slice(payload)
        .map_err(|_| NOT_OPEN_LINEAGE_EVENT_MESSAGE.to_string())?;
    let object = document
        .as_object()
        .ok_or_else(|| NOT_OPEN_LINEAGE_EVENT_MESSAGE.to_string())?;

    // A RUN event is the one OpenLineage event that reports a run AND the job it belongs
    // to: a dataset event reports a dataset and a job event a job alone, so neither
    // carries the pair, and such a payload is refused as an event this operation does not
    // serve rather than as a malformed one.
    let run_id = object
        .get(RUN)
        .and_then(::serde_json::Value::as_object)
        .and_then(|run| run.get(RUN_ID))
        .and_then(::serde_json::Value::as_str)
        .filter(|run_id| !run_id.is_empty())
        .ok_or_else(|| NOT_OPEN_LINEAGE_EVENT_MESSAGE.to_string())?
        .to_string();
    let job = object
        .get(JOB)
        .and_then(lineage_name)
        .ok_or_else(|| NOT_OPEN_LINEAGE_EVENT_MESSAGE.to_string())?;

    // The instant the event happened at: a run event states one, so a payload that
    // states none — or states one no instant can be read from — is not a run event this
    // service can record.
    let event_time_ms = object
        .get(EVENT_TIME)
        .and_then(::serde_json::Value::as_str)
        .and_then(event_time_ms)
        .ok_or_else(|| NOT_OPEN_LINEAGE_EVENT_MESSAGE.to_string())?;

    // `eventType` targets a modelled enum, so a value outside its member set is one the
    // service cannot report back and the payload is not a run event it can record. A
    // payload that states none is admitted: the OpenLineage run event schema leaves the
    // member optional.
    let event_type = match object.get(EVENT_TYPE) {
        None | Some(::serde_json::Value::Null) => None,
        Some(stated) => {
            let stated = stated
                .as_str()
                .filter(|state| crate::ops::types::OPEN_LINEAGE_RUN_STATE_VALUES.contains(state))
                .ok_or_else(|| NOT_OPEN_LINEAGE_EVENT_MESSAGE.to_string())?;
            Some(stated.to_string())
        }
    };

    Ok(PostedLineageEvent {
        event: payload.to_vec(),
        event_time_ms,
        summary: RunEventSummary {
            event_type,
            run_id,
            job,
            inputs: lineage_names(object.get(INPUTS)),
            outputs: lineage_names(object.get(OUTPUTS)),
        },
    })
}

/// The node a payload object names, when it names one: a non-empty `name`, and the
/// `namespace` it is unique in when the event states one.
fn lineage_name(value: &::serde_json::Value) -> Option<LineageName> {
    let object = value.as_object()?;
    let name = object
        .get(NAME)
        .and_then(::serde_json::Value::as_str)
        .filter(|name| !name.is_empty())?;
    Some(LineageName {
        namespace: object
            .get(NAMESPACE)
            .and_then(::serde_json::Value::as_str)
            .filter(|namespace| !namespace.is_empty())
            .map(str::to_string),
        name: name.to_string(),
    })
}

/// The nodes a payload member lists, in the order the event listed them. A member the
/// event omits lists none, and an entry that names no node is not one — the datasets a
/// run read and wrote are reported back by name, so an entry with no name is nothing to
/// report.
fn lineage_names(value: Option<&::serde_json::Value>) -> Vec<LineageName> {
    value
        .and_then(::serde_json::Value::as_array)
        .map(|entries| entries.iter().filter_map(lineage_name).collect())
        .unwrap_or_default()
}

/// The epoch-millisecond instant an OpenLineage `eventTime` states, or `None` when no
/// instant can be read from it.
///
/// OpenLineage states an event's instant as an ISO-8601 date-time: either in UTC (`Z`) or
/// at an offset from it, so both renderings are read and either is the same instant.
fn event_time_ms(stated: &str) -> Option<i64> {
    let instant = ::aws_smithy_types::DateTime::from_str(
        stated,
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .or_else(|_| {
        ::aws_smithy_types::DateTime::from_str(
            stated,
            ::aws_smithy_types::date_time::Format::DateTimeWithOffset,
        )
    })
    .ok()?;
    instant.to_millis().ok()
}

/// The `ValidationException` message a post whose payload is not an OpenLineage RUN event
/// is refused with.
///
/// "Only open-lineage run event are supported as events" (smithy_query query="doc"
/// shape="PostLineageEventInput" member="event"): the service reads the payload as a run
/// event and refuses EVERY payload that is not one by this one sentence — a payload that is
/// not JSON, one that reports another kind of OpenLineage event, and one that leaves out a
/// member a run event has to state. Recorded behaviour, and fixed text: nothing the caller
/// sent appears in it, so the answer is the same for every payload it refuses.
pub const NOT_OPEN_LINEAGE_EVENT_MESSAGE: &str =
    "Event not supported. Only OpenLineage JobRun events are supported.";

/// The `ConflictException` message a post is refused with when its `clientToken` already
/// stands for a DIFFERENT event.
///
/// An `@idempotencyToken` identifies ONE request, so the same token carrying another
/// payload is a second request claiming an identity that is taken. Recorded behaviour, and
/// fixed text: nothing the caller sent appears in it.
pub const LINEAGE_EVENT_CONFLICT_MESSAGE: &str =
    "Conflict exception occurred while processing Lineage Event.";
