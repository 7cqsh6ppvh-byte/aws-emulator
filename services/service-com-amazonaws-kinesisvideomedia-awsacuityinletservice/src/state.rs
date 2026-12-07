// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-kinesisvideomedia-awsacuityinletservice service.
//!
//! The service's whole surface is one operation, `GetMedia`, which READS the chunks a
//! producer previously wrote to a Kinesis video stream. So the durable thing this
//! service owns is the per-stream fragment log, plus the continuation cursors a
//! `GetMedia` response hands back so the next call resumes exactly where the last one
//! stopped.
//!
//! The STREAM itself is not this service's resource: a Kinesis video stream is created
//! by the Kinesis Video Streams control plane (`CreateStream`), reported by it
//! (`DescribeStream`) and removed by it (`DeleteStream`), and a data plane reached
//! through `GetDataEndpoint` reads THAT stream. So a request's `StreamName` /
//! `StreamARN` is resolved in that service's registry in the shared engine
//! ([`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::resolve_stream`]), whose
//! record decides the stream's identity — which is what makes a just-created stream
//! readable here (with an empty payload until something is produced to it), a removed
//! one a missing resource, and a stream created again under a removed one's name a
//! stream with no media of its own.
//!
//! The producer side of the media is this service's ingest plane
//! ([`crate::service::put_media`], `POST /putMedia`), and it writes through
//! [`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::ingest_fragment`] — the
//! one entry point of a produced fragment. That entry point records the fragment on
//! BOTH read planes of the stream: this service's media log, which `GetMedia` streams,
//! and the Kinesis Video Archived Media archive, which `ListFragments` /
//! `GetMediaForFragmentList` report; one write, one fragment number and one set of
//! timestamps, so the two planes cannot disagree about what was ingested.
//! [`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::put_fragment`] is the
//! media-log half of it, which a test seeding only this plane calls. `GetMedia` itself
//! never appends a fragment and never creates a stream.
//!
//! One concern of that state lives in its own file beside this one, because it is a rule of
//! its own rather than a thing produced to a stream: the per-stream rate a `GetMedia` caller
//! is served at, which this operation publishes for itself ([`read_rate`]).

mod read_rate;

pub use read_rate::*;

use std::collections::{BTreeMap, HashMap};
use std::time::{Instant, SystemTime};

use ::service_com_amazonaws_kinesisvideo_kinesisvideo_20170930::state as control_plane;
use ::service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader::state as archive;

/// The content type a Kinesis video stream reports when nothing else is known about
/// its media: Kinesis Video Streams stores producer fragments as Matroska, and
/// `GetMedia` answers `Content-Type: video/webm` for such a stream.
pub const DEFAULT_CONTENT_TYPE: &str = "video/webm";

/// One persisted fragment — what the service documentation calls a "chunk": the media
/// bytes the producer wrote plus the metadata Kinesis Video Streams records alongside
/// them.
#[derive(Debug, Clone)]
pub struct Fragment {
    /// The stream-scoped fragment number, a decimal string (the modelled
    /// `FragmentNumberString` is `^[0-9]+$`, 1..128), increasing with write order.
    pub fragment_number: String,
    /// When the producer says the fragment was captured.
    pub producer_timestamp: SystemTime,
    /// When this service accepted the fragment.
    pub server_timestamp: SystemTime,
    /// The opaque media bytes of the chunk, exactly as the producer wrote them.
    pub chunk: Vec<u8>,
}

/// A stream's persisted media log.
#[derive(Debug, Clone)]
pub struct MediaStream {
    /// The `StreamARN` of the stream whose media this is, and the key the log is held
    /// under: the identity the control plane minted for THIS incarnation of the stream.
    pub arn: String,
    /// The `StreamName` that stream is registered under. Carried for attribution only;
    /// a request is resolved through the registry, never through this field.
    pub name: String,
    /// The content type `GetMedia` reports for this stream's media.
    pub content_type: String,
    /// The fragments this log still holds, oldest first. `GetMedia` emits a contiguous
    /// run of these, so the index of a fragment in this vector IS the stream cursor —
    /// WHICH chunks a read delivers. The order they are written into that read's payload
    /// is the one `GetMedia` documents for the stream it returns, by fragment number
    /// ([`crate::ops::get_media`]), which this order is not whenever a session named
    /// instants an earlier one already covered.
    ///
    /// The ingest plane ([`crate::service::put_media`]) keeps it so within one session —
    /// a Cluster captured before the one that connection submitted ahead of it is refused
    /// rather than appended — while a fragment of a NEW session, whose timecodes may name
    /// instants an earlier session already covered, takes its place in this order where it
    /// is written
    /// ([`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::ingest_fragment`]).
    ///
    /// Capture order is the only order this vector has, so the other stamp a fragment
    /// carries — the instant this service RECEIVED it — does not run with the index, and
    /// neither does the fragment NUMBER, which is minted in that same receive order: the
    /// fragment received last sits wherever its capture instant puts it. A reader
    /// resolving a cursor from either of those takes the LOWEST index of the fragments it
    /// has to deliver, so the contiguous run it emits leaves none of them behind
    /// ([`crate::ops::get_media`]).
    pub fragments: Vec<Fragment>,
    /// The number the next fragment written to this stream gets: the stream's minting
    /// high-water mark, which counts over the stream's whole lifetime and not over what
    /// this log currently holds — dropping fragments off either end does not lower it, so
    /// no number ever names two chunks of one stream.
    pub next_fragment_number: u64,
    /// A short, stable id used to build this stream's continuation tokens. The stream
    /// NAME cannot be used for that: a name is up to 256 characters while a
    /// `ContinuationToken` is at most 128.
    pub id: u64,
    /// How many fragments this log has dropped off its oldest end
    /// ([`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::ingest_fragment`]
    /// bounds what one stream holds). It is what makes a cursor OUTLIVE a drop: a
    /// position in this log is `dropped` plus an index into [`Self::fragments`], and a
    /// drop off the oldest end raises this count by exactly as much as it lowers every
    /// held fragment's index, so a cursor keeps naming the fragment it was minted for.
    pub dropped: u64,
    /// The continuation cursors this log has handed out, keyed by the absolute position
    /// (see [`Self::dropped`]) of the first fragment the cursor resumes with and valued by
    /// the text of the token that names it.
    ///
    /// Held WITH the media they index, because every mutation of [`Self::fragments`] moves
    /// them: a fragment INSERTED in capture order, and a fragment evicted from inside the
    /// log, both renumber the fragments behind them, as any mutation of a position-indexed
    /// log does. Each of those renumbers these cursors too ([`Self::insert_fragment`],
    /// [`Self::remove_fragment`]), so a token keeps naming the fragment it was minted for
    /// and the session it resumes neither repeats a chunk it already delivered nor skips
    /// one.
    ///
    /// Keyed by position, so re-reading the same fragments answers the token already minted
    /// there, and this log holds at most one cursor per fragment it still holds plus the one
    /// that resumes at its end — which is what bounds the cursors by the media they
    /// describe.
    cursors: BTreeMap<u64, String>,
    /// The last cursor id handed out over this log; the next one is one higher. It is the
    /// number a continuation token's text carries
    /// ([`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::record_continuation`]).
    ///
    /// Minted from `1` upwards and never reused, so a token's text names the cursor it was
    /// minted for whatever the positions in this log have done since — and an id this log
    /// handed out but no longer holds is how a live log recognises a cursor of its own whose
    /// fragment has gone ([`Self::minted_cursor_is_gone`]).
    next_cursor_id: u64,
    /// When this log was last written, as a sequence number this store hands out: higher
    /// is more recent. It is what picks the log to drop when the store is holding as many
    /// as it may ([`MAX_STORED_STREAM_LOGS`]).
    pub written_at: u64,
}

impl MediaStream {
    /// Store `fragment` at `index`, keeping every cursor already handed out naming the
    /// fragment it was minted for.
    ///
    /// An insert renumbers the fragment at `index` and the ones behind it, as any insert
    /// into a position-indexed log does, so the cursors past that point are renumbered with
    /// them. A cursor sitting EXACTLY at `index` stays where it is: it names the first
    /// fragment still to deliver, the fragment just stored is now that one, and the one the
    /// cursor named follows it — so the session it resumes delivers both and repeats
    /// neither. That is also what hands a newly produced fragment to a reader whose cursor
    /// sits at the end of the log, where a session that delivered everything stops.
    fn insert_fragment(&mut self, index: usize, fragment: Fragment) {
        self.fragments.insert(index, fragment);
        self.renumber_cursors_past(index, |position| position.saturating_add(1));
    }

    /// Drop the fragment at `index`, together with the cursor that named it, and answer it.
    ///
    /// The cursor AT that fragment goes with the media it named: the session it would have
    /// resumed can no longer be served from where it stopped, which a live log still
    /// recognises as a cursor of its own that has fallen behind what it holds
    /// ([`Self::minted_cursor_is_gone`]). Every cursor behind it keeps naming its own
    /// fragment — off the oldest end by the count [`Self::dropped`] absorbs, from inside
    /// the log by renumbering the cursors past the gap the removal closed.
    fn remove_fragment(&mut self, index: usize) -> Fragment {
        let gone = self.fragments.remove(index);
        self.cursors.remove(&self.position_of(index));
        if index == 0 {
            // The log's oldest end moved: every held fragment is one index closer to it,
            // which is exactly what this count absorbs, so no cursor is renumbered.
            self.dropped = self.dropped.saturating_add(1);
        } else {
            self.renumber_cursors_past(index, |position| position.saturating_sub(1));
        }
        gone
    }

    /// Renumber with `moved` every cursor PAST the position `index` names — the cursors of
    /// the fragments a mutation at `index` shifted, and only those: a cursor at or before
    /// that position names a fragment the mutation left where it was.
    ///
    /// Two cursors never land on one position, because the mutation that moves them leaves
    /// the position they move into free: an insert at `index` vacates the one after it, and a
    /// removal there vacates `index` itself (the cursor that named the fragment which went is
    /// forgotten with it).
    fn renumber_cursors_past(&mut self, index: usize, moved: impl Fn(u64) -> u64) {
        let pivot = self.position_of(index);
        // Nothing this log handed out sits behind the mutation, which is every cursor of a
        // plain append — the ingest an in-order producer makes.
        if self
            .cursors
            .keys()
            .next_back()
            .is_none_or(|furthest| *furthest <= pivot)
        {
            return;
        }
        self.cursors = std::mem::take(&mut self.cursors)
            .into_iter()
            .map(|(position, token)| {
                if position > pivot {
                    (moved(position), token)
                } else {
                    (position, token)
                }
            })
            .collect();
    }

    /// The absolute position (see [`Self::dropped`]) the index `index` into this log names.
    fn position_of(&self, index: usize) -> u64 {
        self.dropped.saturating_add(index as u64)
    }

    /// The token that resumes this log at `index`: the one already minted there, or a newly
    /// minted one when no cursor has been handed out at that position yet.
    ///
    /// A cursor past the end of the log names no chunk, so `index` is clamped to the log:
    /// the caller resolved it against this same log, and the clamp keeps a future caller
    /// from minting a token that resumes nowhere.
    fn cursor_at(&mut self, index: usize) -> String {
        let position = self.position_of(index.min(self.fragments.len()));
        if let Some(held) = self.cursors.get(&position) {
            return held.clone();
        }
        let minted = self.next_cursor_id;
        self.next_cursor_id = minted.saturating_add(1);
        let token = continuation_token_text(self.id, minted);
        self.cursors.insert(position, token.clone());
        token
    }

    /// The INDEX into this log the cursor `token` resumes at, or `None` when no cursor this
    /// log holds is named by that text.
    ///
    /// A cursor exactly at the end of the log is live — it is where the next fragment will
    /// land, so it resumes with an empty payload.
    fn cursor_index(&self, token: &str) -> Option<usize> {
        let position = self
            .cursors
            .iter()
            .find(|(_, held)| held.as_str() == token)
            .map(|(position, _)| *position)?;
        let index = usize::try_from(position.saturating_sub(self.dropped)).unwrap_or(usize::MAX);
        (index <= self.fragments.len()).then_some(index)
    }

    /// Whether `token` is a cursor THIS log handed out that it no longer holds — a cursor
    /// whose fragment has gone ([`Self::remove_fragment`] is the one thing that forgets
    /// one), as against text no cursor of this log was ever minted under, which names
    /// nothing at all.
    fn minted_cursor_is_gone(&self, token: &str) -> bool {
        continuation_cursor_id(token, self.id)
            .is_some_and(|id| (1..self.next_cursor_id).contains(&id))
            && !self.cursors.values().any(|held| held == token)
    }
}

/// The most fragments one stream's media log holds.
///
/// A ceiling on the STORE, not an AWS limit: this emulator holds a stream's media in the
/// process's memory, and a producer may keep ingesting for as long as the emulator runs,
/// so a log that only ever grew would consume the host. It is the same count one ingest
/// request may submit ([`crate::service::matroska::MAX_CLUSTERS_PER_REQUEST`]), so a
/// stream always holds at least a whole session's worth of media.
pub const MAX_STORED_FRAGMENTS_PER_STREAM: usize = 1024;

/// The most media bytes one stream's media log holds, for the same reason.
///
/// One second of the media rate `GetMedia`'s documentation states ("up to 25 megabytes
/// per second"), which is also what bounds one read session and one ingest request — so
/// a stream's whole retained log can still be read back in one session.
pub const MAX_STORED_MEDIA_BYTES_PER_STREAM: usize = 25_000_000;

/// The most stream media logs this store holds at once.
///
/// A ceiling on the STORE for the same reason as the two above, and their global
/// counterpart: those bound what ONE stream holds, while a producer may keep addressing new
/// streams for as long as the emulator runs — and because a log is keyed by the stream's ARN
/// (see [`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::streams`]), a stream
/// deleted and created again under one name leaves the previous incarnation's log behind,
/// which no identifier resolves to any more but which would stay resident. Retained media is
/// therefore bounded by this count times [`MAX_STORED_MEDIA_BYTES_PER_STREAM`] rather than
/// by how many streams have been written to.
///
/// When a new log would take the store past it, the log written longest ago goes, together
/// with the cursors that named it: its stream then reads as a stream nothing has been
/// produced to, which is a state every client already handles (a created stream reads empty)
/// and never a missing resource — the stream itself is the control plane's record, which
/// this store neither holds nor removes.
///
/// What goes is the MEDIA. Where the stream's fragment numbering had got to is kept
/// ([`MAX_REMEMBERED_FRAGMENT_NUMBER_MARKS`]), because that number identifies media the
/// stream's other read plane still holds.
pub const MAX_STORED_STREAM_LOGS: usize = 64;

/// The most dropped logs' fragment-number marks this store remembers at once.
///
/// A mark is a stream's ARN and two integers rather than any of its media, so this ceiling
/// sits far above [`MAX_STORED_STREAM_LOGS`]: it is the most streams the Kinesis Video
/// Streams control plane holds at once (that service's own `MAX_STREAMS`), hence the most
/// streams a producer can still be addressing, so every stream that can be produced to
/// again keeps its numbering. Past it the mark whose log was dropped longest ago goes,
/// which is the one likeliest to belong to a stream the control plane no longer holds — a
/// stream nothing can address any more, since its ARN carries the creation instant of an
/// incarnation that is gone.
pub const MAX_REMEMBERED_FRAGMENT_NUMBER_MARKS: usize = control_plane::MAX_STREAMS;

/// The most streams this store meters a `GetMedia` read rate for at once
/// ([`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::read_rates`]).
///
/// A budget is a stream's ARN, a capacity and a count rather than any of its media, so this
/// ceiling sits where [`MAX_REMEMBERED_FRAGMENT_NUMBER_MARKS`] does and for the same reason:
/// it is the most streams the Kinesis Video Streams control plane holds at once, hence the
/// most streams a client can be reading, so every stream that can be read keeps its own rate.
/// At the ceiling the budgets that decide nothing go first — a stream whose capacity has
/// refilled whole and which holds no open session is in exactly the position a stream nothing
/// has read is ([`MediaReadRate::is_idle`]).
pub const MAX_METERED_READ_STREAMS: usize = control_plane::MAX_STREAMS;

/// One fragment as a producer submitted it: the bytes and the facts an ingest records
/// about them, which the two read planes then report.
///
/// Carried as one value because a fragment's bytes and its timestamps are one fact about
/// one fragment: splitting them across an argument list is how a plane ends up recording
/// media under another fragment's instant.
#[derive(Debug, Clone)]
pub struct ProducedFragment {
    /// The media bytes of the fragment, exactly as the producer wrote them.
    pub chunk: Vec<u8>,
    /// When the producer says the fragment was captured.
    pub producer_timestamp: SystemTime,
    /// When this service accepted the fragment.
    pub server_timestamp: SystemTime,
    /// The playback span the fragment covers, which only the archive read plane reports
    /// (`Fragment$FragmentLengthInMilliseconds`).
    pub duration_millis: u64,
}

/// Where a stream's fragment numbering had got to when this store dropped its media log.
///
/// A fragment number is STREAM-scoped and increases with write order over the stream's
/// whole lifetime, so a number minted for a stream must never be minted for it again: the
/// stream is the control plane's record, which a dropped log neither removes nor
/// re-creates, and the stream's archive read plane still holds the fragments that took the
/// earlier numbers. Dropping a log therefore gives up the media — what the ceiling is for
/// — and keeps these two numbers.
#[derive(Debug, Clone)]
struct RetiredLog {
    /// The number the next fragment written to the stream gets: the dropped log's
    /// [`MediaStream::next_fragment_number`].
    next_fragment_number: u64,
    /// The write sequence the dropped log carried, so the mark whose log was dropped
    /// longest ago is the first to be forgotten when the store is remembering as many as
    /// [`MAX_REMEMBERED_FRAGMENT_NUMBER_MARKS`] allows.
    retired_at: u64,
}

/// Per-service state for com-amazonaws-kinesisvideomedia-awsacuityinletservice. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsKinesisvideomediaAwsacuityinletserviceState {
    /// Per-stream fragment logs, keyed by the `StreamARN` the control plane minted for
    /// the stream. NOT a stream registry: an entry here is the media this service holds
    /// for a stream, and a stream with no entry is one nothing has been produced to —
    /// not a stream that does not exist.
    ///
    /// Keyed by the ARN rather than by the `StreamName`, because a name is reusable
    /// while the ARN carries the stream's creation instant: a stream deleted and
    /// created again under one name is a different stream, and must not inherit the
    /// previous incarnation's media or its cursors.
    ///
    /// How many entries this map holds is bounded by [`MAX_STORED_STREAM_LOGS`], as what
    /// one entry holds is bounded by [`MAX_STORED_FRAGMENTS_PER_STREAM`] and
    /// [`MAX_STORED_MEDIA_BYTES_PER_STREAM`] — so the media this store retains is bounded
    /// however many streams a producer addresses.
    pub streams: HashMap<String, MediaStream>,
    /// The fragment-number mark of every stream whose media log this store has dropped
    /// ([`MAX_STORED_STREAM_LOGS`]), keyed by the `StreamARN` that log was held under: the
    /// numbering a log of that stream created again resumes from, so a dropped log costs
    /// the stream its media and never its numbering ([`RetiredLog`]).
    ///
    /// Bounded by [`MAX_REMEMBERED_FRAGMENT_NUMBER_MARKS`], as every other thing this
    /// store grows per stream is bounded.
    retired_logs: HashMap<String, RetiredLog>,
    /// The last log id handed out; `0` means none has been, so an id is always at least
    /// `1` and never collides with the "no log yet" id a log-less stream reports.
    next_stream_id: u64,
    /// The last write sequence number handed out ([`MediaStream::written_at`]), which
    /// orders the logs by how recently each was written.
    next_write_sequence: u64,
    /// What each stream has left of the rate its `GetMedia` calls are served at, keyed by the
    /// `StreamARN` the control plane minted for the stream — the identity this operation's
    /// published rate is stated per ([`MediaReadRate`]).
    ///
    /// Held beside the media logs rather than on one, because a rate is metered for every
    /// registered stream a client reads and a log exists only for a stream something has been
    /// produced to: a read of a stream with no media is metered like any other, and a read
    /// never creates a log.
    ///
    /// Bounded by [`MAX_METERED_READ_STREAMS`], as every other thing this store grows per
    /// stream is bounded.
    read_rates: HashMap<String, MediaReadRate>,
}

impl ComAmazonawsKinesisvideomediaAwsacuityinletserviceState {
    /// The media log of the registered stream `stream_arn` identifies, created empty
    /// when this is the first time it is named.
    ///
    /// Private: a log is not a stream. A stream EXISTS because the control plane
    /// registered it, so nothing outside this store creates a log — the one writer is
    /// [`put_fragment`](Self::put_fragment), which resolves the registered stream
    /// first.
    fn log_mut(&mut self, stream_arn: &str, stream_name: &str) -> &mut MediaStream {
        // Ids are handed out from 1, so the `0` a stream with no log reports can never
        // be a live log's id, and two streams never share a continuation-token prefix.
        let fresh_id = self.next_stream_id.saturating_add(1);
        // The numbering a log created here starts from. A live log carries its own, so the
        // mark is read only where one is being created, which is also the only place a
        // mark can be held: a log this store dropped gave up the stream's MEDIA, never the
        // point its numbering had reached, so the next fragment of a stream whose log went
        // carries the number AFTER the last one minted for that stream and one number
        // never names two of its chunks. A stream no mark is held for has had nothing
        // produced to it, and its numbering starts at 1.
        let mut next_fragment_number = 1;
        if !self.streams.contains_key(stream_arn) {
            self.next_stream_id = fresh_id;
            // A log this store does not hold yet is one more log, so the global ceiling is
            // enforced here — the one place the number of logs grows.
            self.drop_logs_beyond_the_ceiling();
            // Spent as the log is created, since that log carries the numbering from here.
            next_fragment_number = self
                .retired_logs
                .remove(stream_arn)
                .map_or(1, |retired| retired.next_fragment_number);
        }
        // Stamped on every write, so the log dropped when the ceiling is reached is the one
        // whose producer stopped writing longest ago.
        self.next_write_sequence = self.next_write_sequence.saturating_add(1);
        let written_at = self.next_write_sequence;
        let log = self
            .streams
            .entry(stream_arn.to_string())
            .or_insert_with(|| MediaStream {
                arn: stream_arn.to_string(),
                name: stream_name.to_string(),
                content_type: DEFAULT_CONTENT_TYPE.to_string(),
                fragments: Vec::new(),
                next_fragment_number,
                id: fresh_id,
                dropped: 0,
                cursors: BTreeMap::new(),
                next_cursor_id: 1,
                written_at,
            });
        log.written_at = written_at;
        log
    }

    /// Make room for one more media log: while the store holds as many as
    /// [`MAX_STORED_STREAM_LOGS`] allows, drop the one written longest ago and the cursors
    /// that named it.
    ///
    /// A loop rather than a single removal, so a ceiling lowered between builds settles on
    /// the first write instead of leaving the store over it forever. The log's cursors go
    /// with it, because they are held on the log itself ([`MediaStream::cursors`]): a cursor
    /// into media that is gone resolves to no position, and with the log gone nothing is
    /// left to recognise such a cursor as one minted for this stream
    /// ([`cursor_names_a_dropped_fragment`](Self::cursor_names_a_dropped_fragment)), so the
    /// next call presenting it is answered as the bad argument a token this service cannot
    /// place is.
    ///
    /// The dropped log's fragment NUMBERING is kept
    /// ([`remember_fragment_numbering`](Self::remember_fragment_numbering)): the media goes,
    /// but the numbers it used already name media, so the stream's next fragment takes the
    /// number after them.
    fn drop_logs_beyond_the_ceiling(&mut self) {
        while self.streams.len() >= MAX_STORED_STREAM_LOGS {
            let Some(oldest) = self
                .streams
                .values()
                .min_by_key(|stream| stream.written_at)
                .map(|stream| stream.arn.clone())
            else {
                return;
            };
            let Some(dropped) = self.streams.remove(&oldest) else {
                return;
            };
            self.remember_fragment_numbering(&dropped);
        }
    }

    /// Remember where `dropped`'s fragment numbering had got to, so a producer addressing
    /// that stream again is minted the number after the last one the stream used instead of
    /// one that already names a chunk of it.
    fn remember_fragment_numbering(&mut self, dropped: &MediaStream) {
        self.retired_logs.insert(
            dropped.arn.clone(),
            RetiredLog {
                next_fragment_number: dropped.next_fragment_number,
                retired_at: dropped.written_at,
            },
        );
        // One more remembered mark, so the ceiling on them is enforced here — the one place
        // their number grows.
        while self.retired_logs.len() > MAX_REMEMBERED_FRAGMENT_NUMBER_MARKS {
            let Some(stalest) = self
                .retired_logs
                .iter()
                .min_by_key(|(_, retired)| retired.retired_at)
                .map(|(arn, _)| arn.clone())
            else {
                return;
            };
            self.retired_logs.remove(&stalest);
        }
    }

    /// Append `chunk` to the media log of the stream `stream_name`/`stream_arn` names,
    /// and answer the fragment number it was stored under.
    ///
    /// The media-log half of a produced fragment: the writer of the chunk run `GetMedia`
    /// streams. The stream it addresses is resolved in the control-plane registry
    /// exactly as a read resolves it, so media is only ever written to a stream that
    /// EXISTS, under the identity that stream is registered with. `None` when the
    /// registry holds no such stream — the producer side of `ResourceNotFoundException`.
    ///
    /// The ingest plane writes through
    /// [`ingest_fragment`](Self::ingest_fragment) instead, which records the same
    /// fragment on the archive read plane as well.
    pub fn put_fragment<Eng: Send + Sync + 'static>(
        &mut self,
        engine: &Eng,
        stream_name: Option<&str>,
        stream_arn: Option<&str>,
        chunk: Vec<u8>,
        producer_timestamp: SystemTime,
        server_timestamp: SystemTime,
    ) -> Option<String> {
        let (name, arn) = registered_stream(engine, stream_name, stream_arn)?;
        let stream = self.log_mut(&arn, &name);
        let fragment_number = stream.next_fragment_number.to_string();
        stream.next_fragment_number += 1;
        // At the end of the log, which is where a cursor that delivered everything sits, so
        // this write is the chunk such a cursor resumes with.
        let at = stream.fragments.len();
        stream.insert_fragment(
            at,
            Fragment {
                fragment_number: fragment_number.clone(),
                producer_timestamp,
                server_timestamp,
                chunk,
            },
        );
        Some(fragment_number)
    }

    /// Record one produced fragment on every read plane of the stream
    /// `stream_name`/`stream_arn` names, and answer the fragment number it was stored
    /// under.
    ///
    /// This is the ingest plane's one write. A fragment a producer submits is readable
    /// two ways — as a chunk of the live stream (`GetMedia`, this service's own log) and
    /// as an archived fragment (`ListFragments`, `GetMediaForFragmentList`, the Kinesis
    /// Video Archived Media archive) — and those are two VIEWS of one ingested fragment,
    /// not two fragments: both are written here, from the same bytes, under the same
    /// minted fragment number and the same producer and server timestamps. A read plane
    /// that reported a fragment the other did not would be reporting media nothing
    /// produced.
    ///
    /// The ARCHIVED view is written only while the stream RETAINS data: media is
    /// persisted for later reading for as long as the control plane's
    /// `DataRetentionInHours` says, and a stream at `0` persists none of it, so its
    /// fragments are the live stream's alone ([`archive_fragment`]).
    ///
    /// The fragment number the ingest minted, or `None` when the control-plane registry
    /// holds no such stream — the producer side of `ResourceNotFoundException`.
    ///
    /// What one stream HOLDS is bounded here, at the one site that grows it: this
    /// emulator keeps a stream's media in memory and a producer may ingest for as long as
    /// the emulator runs, so once a log is at
    /// [`MAX_STORED_FRAGMENTS_PER_STREAM`] or [`MAX_STORED_MEDIA_BYTES_PER_STREAM`] the
    /// oldest fragments are dropped to make room for the newest. The two read planes then
    /// report the fragments the stream still holds, which is what they already do for a
    /// stream nothing has been produced to; a cursor a reader holds survives the drop
    /// ([`MediaStream::dropped`]).
    pub fn ingest_fragment<Eng: Send + Sync + 'static>(
        &mut self,
        engine: &Eng,
        stream_name: Option<&str>,
        stream_arn: Option<&str>,
        produced: ProducedFragment,
    ) -> Option<String> {
        let registered = registered_stream_record(engine, stream_name, stream_arn)?;
        let stream = self.log_mut(&registered.arn, &registered.name);
        let fragment_number = stream.next_fragment_number.to_string();
        stream.next_fragment_number += 1;
        // The log is ordered by the instant the producer captured each fragment at, which
        // is the order its readers resolve a cursor in ([`MediaStream::fragments`]). A
        // producer may open a new session whose timecodes name instants an earlier session
        // already covered — a RELATIVE session restarts its offsets at 0 — so the fragment
        // takes its place in that order rather than the end of the vector, AFTER every
        // fragment captured at the same instant, so fragments of one instant stay in the
        // order they were received.
        let position = stream
            .fragments
            .iter()
            .rposition(|held| held.producer_timestamp <= produced.producer_timestamp)
            .map_or(0, |last| last + 1);
        // Written through the log's own insert, which renumbers the cursors the fragments
        // behind this position carry: an insert moves them, so a cursor that was not moved
        // with them would name a different fragment than the one it was minted for.
        stream.insert_fragment(
            position,
            Fragment {
                fragment_number: fragment_number.clone(),
                producer_timestamp: produced.producer_timestamp,
                server_timestamp: produced.server_timestamp,
                chunk: produced.chunk.clone(),
            },
        );
        // Bound what the stream holds, told where the fragment just stored sits: the
        // eviction makes room for THIS write, so that fragment is never what it takes. The
        // cursors that named the fragments which just went are dropped with them, and the
        // rest renumbered, by the log's own removal: a continuation store that outlived the
        // media would be the one piece of per-fragment bookkeeping this ceiling did not
        // bound.
        drop_oldest_beyond_the_ceiling(stream, position);
        archive_fragment(
            engine,
            &registered,
            archive::StoredFragment::new(
                fragment_number.clone(),
                produced.producer_timestamp,
                produced.server_timestamp,
                produced.duration_millis,
                produced.chunk,
            ),
        );
        Some(fragment_number)
    }

    /// The fragment number the NEXT fragment received on the stream
    /// `stream_name`/`stream_arn` names will carry.
    ///
    /// A fragment number is minted when the service RECEIVES the fragment, which is why
    /// the acknowledgement stream reports one for a fragment it has not stored yet —
    /// including the acknowledgement of a FAULT found in that fragment, which names the
    /// fragment it was found in. Reading it mints nothing and consumes nothing: the next
    /// fragment stored still takes this number, and a stream nothing has been produced to
    /// yet is not created by the read.
    ///
    /// A stream whose log this store dropped reports the numbering that log had reached,
    /// not `1`: the drop took the media, and the numbers it used still name media on the
    /// stream's archive read plane.
    pub fn received_fragment_number<Eng: Send + Sync + 'static>(
        &self,
        engine: &Eng,
        stream_name: Option<&str>,
        stream_arn: Option<&str>,
    ) -> Option<String> {
        let registered = registered_stream_record(engine, stream_name, stream_arn)?;
        Some(self.next_fragment_number(&registered.arn).to_string())
    }

    /// The number the next fragment of the stream `stream_arn` names will be minted under:
    /// its live log's mark, the mark kept for a log this store dropped, or `1` for a stream
    /// nothing has been produced to.
    fn next_fragment_number(&self, stream_arn: &str) -> u64 {
        self.streams
            .get(stream_arn)
            .map(|stream| stream.next_fragment_number)
            .or_else(|| {
                self.retired_logs
                    .get(stream_arn)
                    .map(|retired| retired.next_fragment_number)
            })
            .unwrap_or(1)
    }

    /// The media log held for the stream `arn` identifies, or `None` when nothing has
    /// been produced to that stream.
    pub fn log_by_arn(&self, arn: &str) -> Option<&MediaStream> {
        self.streams.get(arn)
    }

    /// The one stream a `GetMedia` request addresses.
    ///
    /// A stream EXISTS because the Kinesis Video Streams control plane created it, so
    /// the identifier is resolved in that service's registry in the shared engine, and
    /// its record is what the stream's name and ARN are read from — so both planes
    /// answer to the one identity, a stream created a moment ago is readable here, and
    /// a stream the control plane no longer holds is not. The FRAGMENTS are this
    /// service's own log for that stream, empty for a registered stream nothing has
    /// been produced to, and that emptiness is what an empty payload is computed from.
    ///
    /// `None` when the registry holds no stream for this identifier — the one condition
    /// `ResourceNotFoundException` documents ("The stream with the given name does not
    /// exist").
    ///
    /// The control-plane store is locked while this service's own store is already
    /// locked (the caller holds that guard); the control plane never reads this
    /// service's state, so there is no cycle between the two.
    pub fn resolve_stream<Eng: Send + Sync + 'static>(
        &self,
        engine: &Eng,
        stream_name: Option<&str>,
        stream_arn: Option<&str>,
    ) -> Option<ResolvedStream<'_>> {
        let (name, arn) = registered_stream(engine, stream_name, stream_arn)?;
        let log = self.streams.get(&arn);
        Some(ResolvedStream {
            content_type: log.map_or_else(
                || DEFAULT_CONTENT_TYPE.to_string(),
                |held| held.content_type.clone(),
            ),
            id: log.map_or(0, |held| held.id),
            fragments: log.map_or(&[][..], |held| held.fragments.as_slice()),
            next_fragment_number: self.next_fragment_number(&arn),
            name,
            arn,
        })
    }

    /// Whether `token` is a cursor this service MINTED for the stream `stream_arn`
    /// identifies that names a fragment the log has since dropped.
    ///
    /// A token is minted from the log's own id and a cursor id that log never reuses
    /// ([`record_continuation`](Self::record_continuation)), so a live log can still tell a
    /// cursor of its own that has fallen behind what it holds from a token that was never
    /// minted here: the first names a fragment of this stream that is gone, the second names
    /// nothing at all. The cursor itself is no longer held: it went with the fragment it
    /// named ([`MediaStream::remove_fragment`]), which is what keeps the cursors bounded by
    /// the media they describe.
    ///
    /// `false` for a stream this store holds no log for: with no log there is no id to
    /// recognise a token of this stream by, so such a token is indistinguishable from one
    /// this service never minted.
    pub fn cursor_names_a_dropped_fragment(&self, token: &str, stream_arn: &str) -> bool {
        self.streams
            .get(stream_arn)
            .is_some_and(|stream| stream.minted_cursor_is_gone(token))
    }

    /// The token that resumes the stream `stream_arn` identifies at
    /// `next_fragment_index`, recording the cursor on that stream's log so the next request
    /// resolves it from state.
    ///
    /// Recorded at the POSITION the index names, so re-reading the same fragments answers
    /// the same token instead of growing the store on every call. The text satisfies the
    /// modelled `ContinuationToken` (`^[a-zA-Z0-9_\.\-]+$`, 1..128).
    ///
    /// `next_fragment_index` is an index into the log AS IT IS NOW. What the log records is
    /// the absolute position that index names, and every mutation of the log renumbers the
    /// cursors the fragments it moved carry ([`MediaStream::cursors`]), so the token keeps
    /// naming the same fragment after an earlier-captured fragment is inserted ahead of it
    /// and after older ones are dropped.
    ///
    /// A stream this store holds no log for has no chunk to hand a token out with, so
    /// nothing is recorded for it and the text answered carries a cursor id no log mints:
    /// presenting it is the undecodable token it is. Unreachable from a read, which mints
    /// one token per chunk it emits and so always has a log.
    pub fn record_continuation(
        &mut self,
        stream_arn: &str,
        stream_id: u64,
        next_fragment_index: usize,
    ) -> String {
        self.streams.get_mut(stream_arn).map_or_else(
            || continuation_token_text(stream_id, 0),
            |stream| stream.cursor_at(next_fragment_index),
        )
    }

    /// The INDEX a previously minted token resumes at in the log of the stream
    /// `stream_arn` identifies.
    ///
    /// `None` when the token was never minted here, was minted for another stream, or
    /// names a position past that stream's log: a cursor names a position in one
    /// stream's fragment log, so both bindings are enforced here rather than left to
    /// each caller. A cursor exactly at the end of the log is live — it is where the
    /// next fragment will land, so it resumes with an empty payload.
    ///
    /// A token whose own fragment has since been DROPPED is no longer held at all
    /// ([`MediaStream::remove_fragment`]), so it resolves to nothing here rather than
    /// silently resuming somewhere else; that it named a fragment of this stream which is
    /// gone is what
    /// [`cursor_names_a_dropped_fragment`](Self::cursor_names_a_dropped_fragment) answers.
    pub fn continuation(&self, token: &str, stream_arn: &str) -> Option<usize> {
        self.streams.get(stream_arn)?.cursor_index(token)
    }

    /// Meter one `GetMedia` call of the stream `stream_arn` identifies, arriving at `at`:
    /// whether that stream serves it, taking the connection and the call's capacity for it
    /// when it does ([`MediaReadRate::arriving`]).
    ///
    /// Keyed by the stream's ARN, which is what this operation's published rate is stated per
    /// ("per stream"), and resolved in the registry before it is metered — so the rate is
    /// accounted on the stream's one identity whichever identifier the request named, and a
    /// read of a stream nothing has been produced to is metered like any other.
    ///
    /// Every call this ADMITS must give its connection back with
    /// [`finished_read`](Self::finished_read) once the session has been answered, or the
    /// stream is held to be serving it for ever.
    pub fn arriving_read(&mut self, stream_arn: &str, at: Instant) -> ReadAdmission {
        if let Some(metered) = self.read_rates.get_mut(stream_arn) {
            return metered.arriving(at);
        }
        if self.read_rates.len() >= MAX_METERED_READ_STREAMS {
            // Only the budgets still being spent decide anything; see
            // [`MAX_METERED_READ_STREAMS`].
            self.read_rates.retain(|_, metered| !metered.is_idle(at));
        }
        let mut metered = MediaReadRate::fresh(at);
        let admission = metered.arriving(at);
        if self.read_rates.len() < MAX_METERED_READ_STREAMS {
            self.read_rates.insert(stream_arn.to_string(), metered);
        }
        admission
    }

    /// Give back the connection an admitted read held on the stream `stream_arn` identifies:
    /// its session has been answered, so it is no longer one of the sessions a later read is
    /// served beside ([`MediaReadRate::finished`]).
    ///
    /// A stream whose budget the ceiling has since dropped holds no connection to give back,
    /// which is the position a stream nothing has read is in.
    pub fn finished_read(&mut self, stream_arn: &str) {
        if let Some(metered) = self.read_rates.get_mut(stream_arn) {
            metered.finished();
        }
    }

    /// Refill every metered stream's read capacity as of `at`, as the published rate refills
    /// it on the clock ([`MediaReadRate::refilled`]).
    ///
    /// The capacity a stream has is computed from the time since its last admitted read and
    /// nothing here sleeps for it, so this is the state a client that paused between two
    /// reads would have found, reached without pausing — which is what lets a case walk a
    /// TABLE of reads against one stream as that client would, instead of sleeping through
    /// the rate. It spends nothing and serves nothing: a read is metered by
    /// [`arriving_read`](Self::arriving_read) alone, and the sessions each stream is
    /// answering stay where they are.
    pub fn refill_read_rates(&mut self, at: Instant) {
        for metered in self.read_rates.values_mut() {
            metered.refilled(at);
        }
    }
}

/// The fixed head every continuation token this service mints carries.
const CONTINUATION_TOKEN_PREFIX: &str = "kvm";

/// The text of the cursor `cursor_id` of the log `stream_id`: the one spelling of a
/// continuation token, so what is minted and what is recognised later cannot drift apart.
/// It satisfies the modelled `ContinuationToken` (`^[a-zA-Z0-9_\.\-]+$`, 1..128).
fn continuation_token_text(stream_id: u64, cursor_id: u64) -> String {
    format!("{CONTINUATION_TOKEN_PREFIX}-{stream_id}-{cursor_id}")
}

/// The cursor id `token` names, when it is one [`continuation_token_text`] would have
/// minted for the log `stream_id`; `None` for any other text, including a token minted for
/// another log of this store and an id written in another way than this service writes it.
fn continuation_cursor_id(token: &str, stream_id: u64) -> Option<u64> {
    let stated = token.strip_prefix(&format!("{CONTINUATION_TOKEN_PREFIX}-{stream_id}-"))?;
    let cursor_id: u64 = stated.parse().ok()?;
    (cursor_id.to_string() == stated).then_some(cursor_id)
}

/// The one stream a `GetMedia` request addresses: its IDENTITY as the Kinesis Video
/// Streams control plane holds it, with the fragments this service owns for it.
///
/// Read through
/// [`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::resolve_stream`] on every
/// call, so a stream the control plane created or removed since the last read is
/// observed by the next one rather than by a copy taken earlier.
#[derive(Debug)]
pub struct ResolvedStream<'a> {
    /// The stream's `StreamName`.
    pub name: String,
    /// The stream's `StreamARN`, which is also the key its media log is held under.
    pub arn: String,
    /// The content type `GetMedia` reports for this stream's media.
    pub content_type: String,
    /// The short, stable id this stream's continuation tokens are built from; `0` for a
    /// stream with no log yet, which carries no fragment and so mints no token (a live
    /// log's id is always at least `1`).
    pub id: u64,
    /// This stream's fragment log, oldest first; empty for a registered stream nothing
    /// has been produced to.
    pub fragments: &'a [Fragment],
    /// The number the stream's NEXT fragment will be minted under, over the stream's whole
    /// lifetime: every number below it has already named a fragment of this stream, whether
    /// or not [`Self::fragments`] still holds that fragment. `1` for a stream nothing has
    /// been produced to.
    pub next_fragment_number: u64,
}

impl ResolvedStream<'_> {
    /// Whether `fragment_number` names a fragment this stream MINTED whose media the log
    /// no longer holds — as against a number no fragment of this stream was ever stored
    /// under, which names nothing on the stream at all.
    ///
    /// A fragment number is minted in write order from `1`
    /// ([`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::put_fragment`]), so the
    /// numbers this stream has used are exactly the decimal spellings below
    /// [`Self::next_fragment_number`]; one of those the log does not hold is a fragment
    /// that has been dropped off its oldest end. The spelling must be the canonical one
    /// the service mints, since a differently written value is a value no fragment of any
    /// stream answers to.
    #[must_use]
    pub fn names_a_dropped_fragment(&self, fragment_number: &str) -> bool {
        let Ok(number) = fragment_number.parse::<u64>() else {
            return false;
        };
        number >= 1
            && number < self.next_fragment_number
            && number.to_string() == fragment_number
            && !self
                .fragments
                .iter()
                .any(|fragment| fragment.fragment_number == fragment_number)
    }
}

/// The `StreamName` and `StreamARN` the Kinesis Video Streams control plane registry
/// holds for this identifier pair, or `None` when it holds no such stream.
///
/// The registry is that service's state in the SHARED engine, so a stream a client
/// created through `CreateStream` is the very record read here — no copy of it is kept
/// on this side.
///
/// The registry's clock is settled first, so a stream whose removal the control plane
/// already owed (`DeleteStream` fixes that instant) is gone here too: that removal was
/// due at the same instant whether or not anybody called, so it changes nothing a later
/// caller would not have seen anyway.
///
/// The record's `Status` is not read: a stream is resolved whatever status the control
/// plane holds it in, so whether a read of a stream that is still creating (or already
/// marked for deletion) should be refused belongs with the stream-state work on the
/// control plane, not here.
fn registered_stream<Eng: Send + Sync + 'static>(
    engine: &Eng,
    stream_name: Option<&str>,
    stream_arn: Option<&str>,
) -> Option<(String, String)> {
    let stream = registered_stream_record(engine, stream_name, stream_arn)?;
    Some((stream.name, stream.arn))
}

/// The resource an IAM decision about a media call is taken on: the `StreamARN` of the
/// stream the request addresses.
///
/// The control-plane registry holds the one ARN both planes address a stream by, so that
/// ARN is what a policy's `Resource` element is matched against whenever the identifier
/// resolves. For an identifier the registry does not hold there is no ARN to state — a
/// stream's ARN carries the creation instant the control plane assigned it, which an
/// unregistered name has none of — so the decision is taken on the identifier the request
/// carried, which is everything the request said about the resource. Either way the
/// decision is taken before anything about the stream is reported, so a caller IAM refuses
/// learns nothing about whether the stream is there.
pub fn addressed_stream_resource<Eng: Send + Sync + 'static>(
    engine: &Eng,
    stream_name: Option<&str>,
    stream_arn: Option<&str>,
) -> String {
    registered_stream(engine, stream_name, stream_arn)
        .map(|(_, arn)| arn)
        .or_else(|| stream_arn.or(stream_name).map(str::to_string))
        .unwrap_or_default()
}

/// What the Kinesis Video Streams control plane holds for one stream: its identity, and
/// the two configured values a read plane reports about the stream itself rather than
/// about its media.
///
/// Read on every call, never cached, for the reason [`registered_stream`] gives.
#[derive(Debug, Clone)]
struct RegisteredStream {
    /// The registered `StreamName`.
    name: String,
    /// The registered `StreamARN`.
    arn: String,
    /// The stream's `MediaType`, empty when the stream was created without one.
    media_type: String,
    /// The stream's retention AS OF THIS CALL, in hours.
    data_retention_in_hours: u32,
}

/// The stream the control-plane registry holds for this identifier pair, or `None` when
/// it holds none. The one resolver behind every read and every write here — see
/// [`registered_stream`] for why the registry, and not a copy of it, decides.
fn registered_stream_record<Eng: Send + Sync + 'static>(
    engine: &Eng,
    stream_name: Option<&str>,
    stream_arn: Option<&str>,
) -> Option<RegisteredStream> {
    let registry = control_plane::service_state(engine)?;
    let mut registry = registry.lock();
    registry.settle_clock();
    let stream = registry.resolve(stream_name, stream_arn).ok()?;
    Some(RegisteredStream {
        name: stream.stream_name.clone(),
        arn: stream.stream_arn.clone(),
        media_type: stream.media_type.clone().unwrap_or_default(),
        data_retention_in_hours: u32::try_from(stream.data_retention_in_hours).unwrap_or_default(),
    })
}

/// Record one ingested fragment in the Kinesis Video Archived Media archive of
/// `registered`, so the archive read plane reports the fragment this service's media log
/// just took.
///
/// The archive entry is created on first ingest and re-created whenever the stream's
/// registered ARN has changed, because an ARN carries the stream's creation instant: a
/// stream deleted and created again under one name is a different stream and must not
/// inherit the previous incarnation's fragments. The stream's `MediaType` and retention
/// are re-read from the registry on every ingest, so the archive reports what the
/// control plane holds now.
///
/// NOTHING is archived for a stream the registry holds with a `DataRetentionInHours` of
/// `0`: media is persisted for later reading only while a stream retains data, so such a
/// stream's fragments live on this service's own log alone — which still takes them, and
/// still serves them to a real-time `GetMedia` read — and in no archive.
///
/// The archive store is locked while this service's own store is already locked (the
/// caller holds that guard); the archive read plane never reads this service's state, so
/// there is no cycle between the two. A missing archive store is not an error here: the
/// fragment is still on this service's own log, and an emulator assembled without the
/// archive plane has no reader for it.
///
/// What the archive HOLDS is bounded by the archive crate itself, inside its
/// `append_fragment` — the one site that grows it — so the two planes' ceilings are each
/// stated by the store they bound rather than by this writer.
fn archive_fragment<Eng: Send + Sync + 'static>(
    engine: &Eng,
    registered: &RegisteredStream,
    fragment: archive::StoredFragment,
) {
    if registered.data_retention_in_hours == 0 {
        return;
    }
    let Some(store) = archive::service_state(engine) else {
        return;
    };
    let mut store = store.lock();
    let held = store
        .streams
        .get(&registered.name)
        .is_some_and(|held| held.arn == registered.arn);
    if held {
        if let Some(stream) = store.streams.get_mut(&registered.name) {
            stream.media_type = registered.media_type.clone();
            stream.data_retention_in_hours = registered.data_retention_in_hours;
        }
    } else {
        store.put_stream(archive::ArchivedStream {
            name: registered.name.clone(),
            arn: registered.arn.clone(),
            data_retention_in_hours: registered.data_retention_in_hours,
            media_type: registered.media_type.clone(),
            archive_content_type: archive::ARCHIVE_CONTENT_TYPE.to_string(),
            codec_private_data: None,
            fragments: Vec::new(),
        });
    }
    store.append_fragment(&registered.name, fragment);
}

/// Drop the oldest fragments of `stream` until the log is inside the ceilings
/// [`MAX_STORED_FRAGMENTS_PER_STREAM`] and [`MAX_STORED_MEDIA_BYTES_PER_STREAM`] set,
/// counting what went in [`MediaStream::dropped`] so a cursor still names the fragment it
/// was minted for.
///
/// The fragment the write just stored, which `just_stored` is the index of, is never
/// dropped, however large it is: the eviction is what makes ROOM for that write, and a
/// stream that holds nothing a producer just wrote would report media it never took —
/// the ingest plane acknowledges it `PERSISTED` and the stream's archive read plane
/// reports it, so `GetMedia` must serve it too. The log is ordered by capture instant,
/// not by write order, so that fragment is not always the LAST element: a reconnecting
/// session names instants an earlier session already covered, and its fragment can take
/// any position, the oldest end included. One fragment of its own is therefore the floor,
/// and the per-request ceiling
/// ([`crate::service::matroska::MAX_INGESTED_BYTES_PER_REQUEST`]) is what bounds that one.
///
/// What goes is the oldest fragment that is not that one: while it sits at the oldest end
/// itself, the fragment BEHIND it goes instead, and that removal does not move the oldest
/// end — so [`MediaStream::dropped`] counts only what left the front. Either way the
/// removal is the log's own ([`MediaStream::remove_fragment`]), so the cursor that named
/// the fragment which went goes with it and every other cursor keeps naming its own
/// fragment.
fn drop_oldest_beyond_the_ceiling(stream: &mut MediaStream, mut just_stored: usize) {
    let mut bytes: usize = stream
        .fragments
        .iter()
        .map(|fragment| fragment.chunk.len())
        .sum();
    while stream.fragments.len() > MAX_STORED_FRAGMENTS_PER_STREAM
        || (bytes > MAX_STORED_MEDIA_BYTES_PER_STREAM && stream.fragments.len() > 1)
    {
        // Both ceilings above leave at least two fragments held whenever they bind, so
        // there is always one to drop that the write did not just store. A ceiling low
        // enough to leave only that one is the floor, and the loop stops there rather
        // than dropping it.
        let at = usize::from(just_stored == 0);
        if at >= stream.fragments.len() {
            break;
        }
        let dropped = stream.remove_fragment(at);
        bytes = bytes.saturating_sub(dropped.chunk.len());
        if at == 0 {
            // The log's oldest end moved: one fragment left the front, so every held
            // fragment is one index closer to it, the just-stored one included.
            just_stored = just_stored.saturating_sub(1);
        }
    }
}

/// `t` as milliseconds since the Unix epoch (negative before it), the unit Kinesis
/// Video Streams reports its `AWS_KINESISVIDEO_*_TIMESTAMP` MKV tags in.
pub fn epoch_millis(t: SystemTime) -> i64 {
    match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

/// The ONE sentence this service answers a `None` from [`service_state`] with, for either
/// route of this endpoint.
///
/// An emulator assembled without this service's store cannot serve a read or take an
/// ingest, and that is a fault of the emulator itself: it is neither a limit the caller
/// reached nor anything wrong with the request, so both routes state it as this service's
/// own internal failure — the modelled read through
/// [`crate::scaffolded::Scaffolded::internal_failure`], the ingest front end through its
/// own error envelope ([`crate::service::put_media`]) — and neither claims the operation
/// is unimplemented.
pub const STORE_UNAVAILABLE_MESSAGE: &str = "The media store is unavailable.";

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a server error carrying [`STORE_UNAVAILABLE_MESSAGE`], never with a
/// fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsKinesisvideomediaAwsacuityinletserviceState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsKinesisvideomediaAwsacuityinletserviceState>)
}
