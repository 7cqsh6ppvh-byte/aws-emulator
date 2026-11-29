// SPDX-License-Identifier: CC0-1.0

//! The telemetry query SESSION record: what a started session holds, how many of them
//! the store keeps, and how a listing walks the ones one caller owns.
//!
//! `StartTelemetryQuerySession`'s model doc reads "A session provides a logical grouping
//! for one or more telemetry queries. The returned session ID is required when starting
//! queries via StartTelemetryQuery", and `ListTelemetryQuerySessions`'s reads "Returns a
//! list of telemetry query sessions owned by the caller". So a session is a record of
//! THIS store, minted by a start, owned by the principal that started it, and addressed
//! afterwards by the id the backend minted for it — which is why the record below is
//! keyed by that id and carries the owner beside it.
//!
//! `StopTelemetryQuerySession`'s doc reads "Terminates the specified session. After a
//! session is stopped it cannot be reused", so a session is either OPEN or terminated: the
//! sessions a caller holds — the ones a listing reports and the ones a name identifies a
//! session among — are the open ones, while the record of a terminated session stays in
//! the store so the id keeps resolving to the session it named.
//!
//! It lives beside the store rather than in one operation's file because the start that
//! mints a session, the stop that terminates it and the listing that reports it read the
//! same record, and because the quota, the id form and the page cursor are properties of
//! the STORE rather than of a single request.

/// How many sessions the store holds before `StartTelemetryQuerySession` refuses with its
/// modelled `ServiceQuotaExceededException`.
///
/// CloudWatchOmni publishes an adjustable quota on concurrent query sessions PER ACCOUNT,
/// and this emulator models neither Service Quotas nor an account's adjustments, so this
/// is the emulator's OWN bound rather than a claim about any account's limit — the same
/// reason [`super::SPACE_QUOTA`] is the emulator's own. One emulator serves one account,
/// so the bound is on the store as a whole rather than on one caller's share of it: it is
/// what stops
/// [`super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState::query_sessions`]
/// growing without end however many principals call, and with it the per-request work
/// [`query_sessions_after`] and [`query_session_named`] do under the store lock, which is
/// linear in the number of stored sessions. A terminated session is still a record the
/// store holds, so it counts against this bound like any other.
///
/// [`query_sessions_after`]: super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState::query_sessions_after
/// [`query_session_named`]: super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState::query_session_named
pub const QUERY_SESSION_QUOTA: usize = 10_000;

/// A telemetry query session as persisted.
///
/// The model declares no session structure beyond `SessionSummary` — the id, the name and
/// the two activity instants — so the record holds that member set plus the owner a
/// listing is scoped by and the start order a page cursor resumes from.
#[derive(Debug, Clone)]
pub struct StoredQuerySession {
    /// Start order, so a listing and its pages are stable as the store grows.
    pub seq: u64,
    /// The id the backend minted for this session, which is what a caller addresses it
    /// by ([`mint_query_session_id`]).
    pub session_id: String,
    /// The human-readable name the start carried, when it carried one. A start may name
    /// no session, and such a session has no name to report.
    pub session_name: Option<String>,
    /// The principal that started the session ([`super::caller_principal`]), which is the
    /// caller a listing reports it to.
    pub owner: String,
    /// When the session was started.
    pub created_at: ::aws_smithy_types::DateTime,
    /// The most recent activity in the session; the start instant until something moves
    /// it, because starting the session is the first activity in it.
    pub last_activity_at: ::aws_smithy_types::DateTime,
    /// When the session was terminated, or `None` while it is still open.
    ///
    /// `StopTelemetryQuerySession`'s model doc reads "Terminates the specified session.
    /// After a session is stopped it cannot be reused", so a stop is a TRANSITION of the
    /// record rather than its removal: the id stays a session the caller holds, and this
    /// is what says the session is no longer open to further queries.
    pub stopped_at: Option<::aws_smithy_types::DateTime>,
}

impl super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState {
    /// Whether this session is still OPEN — started, and not terminated since.
    ///
    /// A terminated session is what a caller no longer holds: `StopTelemetryQuerySession`
    /// reads "Terminates the specified session. After a session is stopped it cannot be
    /// reused", so the sessions a caller holds are the open ones, which is what both the
    /// name lookup and the listing below walk.
    fn is_open(stored: &StoredQuerySession) -> bool {
        stored.stopped_at.is_none()
    }

    /// The OPEN session `owner` holds under `session_name`, or `None` when that caller
    /// holds none under it.
    ///
    /// A session's name identifies it among the sessions ONE caller holds open, so the
    /// lookup is scoped by owner: two callers naming a session the same thing are naming
    /// two different sessions. A terminated session holds its name no longer, so the name
    /// it was started under is a caller's to take again.
    ///
    /// Linear in the number of stored sessions, which [`QUERY_SESSION_QUOTA`] bounds.
    pub fn query_session_named(
        &self,
        owner: &str,
        session_name: &str,
    ) -> Option<&StoredQuerySession> {
        self.query_sessions.values().find(|stored| {
            stored.owner == owner
                && Self::is_open(stored)
                && stored
                    .session_name
                    .as_deref()
                    .is_some_and(|name| name == session_name)
        })
    }

    /// Terminate the session `owner` holds under `session_id`, reporting whether that
    /// caller held one.
    ///
    /// A stop is a transition of the record: the session stops being open to further
    /// queries at `at`, and terminating it is the last activity in it. `false` means the
    /// caller holds no session under that id — an id nothing was ever minted under and an
    /// id another caller holds are the same answer, since a session belongs to the
    /// principal that started it.
    ///
    /// Terminating a session that is already terminated changes nothing and still reports
    /// `true`: the operation is `@idempotent`, so the stop that found the session already
    /// stopped leaves the instant the FIRST one recorded.
    ///
    /// Linear in the number of stored sessions, which [`QUERY_SESSION_QUOTA`] bounds.
    pub fn stop_query_session(
        &mut self,
        owner: &str,
        session_id: &str,
        at: ::aws_smithy_types::DateTime,
    ) -> bool {
        let Some(stored) = self
            .query_sessions
            .get_mut(session_id)
            .filter(|stored| stored.owner == owner)
        else {
            return false;
        };
        if stored.stopped_at.is_none() {
            stored.stopped_at = Some(at);
            stored.last_activity_at = at;
        }
        true
    }

    /// Every OPEN session `owner` holds, in start order, skipping everything at or before
    /// `after_seq`.
    ///
    /// A terminated session is not one the caller holds any more, so it is not among the
    /// sessions reported; the record itself stays in the store, which is what lets a stop
    /// repeated on it answer the same success rather than reporting it gone.
    ///
    /// Linear in the number of stored sessions, which [`QUERY_SESSION_QUOTA`] bounds.
    pub fn query_sessions_after(&self, owner: &str, after_seq: u64) -> Vec<&StoredQuerySession> {
        let mut selected: Vec<&StoredQuerySession> = self
            .query_sessions
            .values()
            .filter(|stored| stored.owner == owner)
            .filter(|stored| Self::is_open(stored))
            .filter(|stored| stored.seq > after_seq)
            .collect();
        selected.sort_by_key(|stored| stored.seq);
        selected
    }
}

/// How a `ResourceNotFoundException` of this service names the telemetry query session
/// kind in its `resourceType`, which the model calls "Not always present".
///
/// The kind is named as this service's operations name it, the way the other kinds carry
/// their own names ([`super::VIEW_RESOURCE_TYPE`],
/// [`super::ACCESS_PROFILE_RESOURCE_TYPE`]).
pub const QUERY_SESSION_RESOURCE_TYPE: &str = "TelemetryQuerySession";

/// The name prefix a session name is reserved under.
///
/// `StartTelemetryQuerySessionRequest$sessionName`'s model doc: "A human-readable name
/// for the session. Names under `/aws/` are reserved for service integrations" — the
/// member's `@pattern` admits such a name, so the reservation is a rule of the service
/// rather than of the shape, and this is where it is stated.
pub const RESERVED_SESSION_NAME_PREFIX: &str = "/aws/";

/// The whole text a start under a name the caller may not use is refused with.
///
/// Recorded behavior: wholly FIXED text, a sentence with a trailing period, naming the
/// member that was wrong and withholding the name the request carried — so the refusal
/// states which parameter to fix and nothing about what the namespace holds.
pub const SESSION_NAME_NOT_VALID_MESSAGE: &str = "The specified session name is not valid.";

/// Why `session_name` may not name a caller's session, or `None` when it may.
///
/// The modelled length and pattern are refused before a handler runs, so what is left is
/// the reservation the member's doc states: a name in the reserved namespace belongs to a
/// service integration and a caller may not take one.
pub fn session_name_rejection(session_name: &str) -> Option<String> {
    session_name
        .starts_with(RESERVED_SESSION_NAME_PREFIX)
        .then(|| SESSION_NAME_NOT_VALID_MESSAGE.to_string())
}

/// A fresh session id.
///
/// The model states no format for it beyond `@length(1..64)` and `^[a-z0-9-]+$` on
/// `StartTelemetryQuerySessionResponse$sessionId`; every other id this backend mints and
/// documents no prefix for is a v4 UUID, and a canonical lowercase UUID is 36 characters
/// drawn from exactly that character class, so that is what this mints.
pub fn mint_query_session_id() -> String {
    super::fresh_uuid()
}

/// The prefix a session-list page token carries, so a token minted for one collection
/// cannot be replayed against another.
const QUERY_SESSION_PAGE_TOKEN_PREFIX: &str = "telemetry-query-sessions:";

/// Mint the opaque `nextToken` that resumes a session listing after `seq`.
pub fn encode_query_session_page_token(seq: u64) -> String {
    super::encode_page_token(QUERY_SESSION_PAGE_TOKEN_PREFIX, seq)
}

/// Read a session-list `nextToken` back, or `None` when it is not one this service minted
/// for a session listing.
pub fn decode_query_session_page_token(token: &str) -> Option<u64> {
    super::decode_page_token(QUERY_SESSION_PAGE_TOKEN_PREFIX, token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState as State;

    /// A stored session of `owner`, named `session_name`, at start order `seq`.
    fn stored(seq: u64, owner: &str, session_name: Option<&str>) -> StoredQuerySession {
        let at = ::aws_smithy_types::DateTime::from_secs(1_767_225_600 + seq as i64);
        StoredQuerySession {
            seq,
            session_id: format!("00000000-0000-4000-8000-{seq:012}"),
            session_name: session_name.map(str::to_string),
            owner: owner.to_string(),
            created_at: at,
            last_activity_at: at,
            stopped_at: None,
        }
    }

    /// A store holding `sessions`, keyed by id the way the handlers key them.
    fn store_of(sessions: Vec<StoredQuerySession>) -> State {
        let mut store = State::default();
        for session in sessions {
            store
                .query_sessions
                .insert(session.session_id.clone(), session);
        }
        store
    }

    #[test]
    fn a_name_in_the_reserved_namespace_is_not_a_callers_to_take() {
        // Rows span the `sessionName` class the model admits (`@length(1..128)`,
        // `^([a-zA-Z0-9_-]+|/aws/[a-zA-Z0-9_-]+(/[a-zA-Z0-9_-]+)?)$`): the reservation is
        // on the `/aws/` namespace, in both the forms that pattern allows, and on nothing
        // else.
        for (case, session_name, reserved) in [
            ("a plain name", "nightly-error-scan", false),
            ("the shortest name the model admits", "s", false),
            ("a digits-only name", "20260101", false),
            ("a name that merely mentions aws", "aws-nightly-scan", false),
            ("a name holding the prefix later on", "nightly-aws-scan", false),
            ("a one-segment reserved name", "/aws/incident-detection", true),
            ("a two-segment reserved name", "/aws/incident-detection/triage", true),
            ("the shortest reserved name the pattern allows", "/aws/a", true),
        ] {
            let rejection = session_name_rejection(session_name);
            assert_eq!(
                rejection.is_some(),
                reserved,
                "case {case:?}: expected a refusal of {reserved}, got {rejection:?}"
            );
            if let Some(reason) = rejection {
                assert_eq!(
                    reason, SESSION_NAME_NOT_VALID_MESSAGE,
                    "case {case:?}: the refusal states the rule once, got {reason:?}"
                );
            }
        }

        // Both published length bounds, which the rows above cannot carry as literals.
        assert_eq!(
            session_name_rejection(&"s".repeat(128)),
            None,
            "the longest name the model admits is a caller's to take"
        );
        assert_eq!(
            session_name_rejection(&format!("/aws/{}", "s".repeat(123))),
            Some(SESSION_NAME_NOT_VALID_MESSAGE.to_string()),
            "the longest reserved name the model admits is still reserved"
        );
    }

    #[test]
    fn a_listing_reports_one_callers_sessions_in_start_order() {
        // Rows differ along what a caller's sessions can differ in: how many there are,
        // whether they are named, and how many belong to another caller — because the
        // rule is "the sessions this caller holds, in the order they started".
        for (case, sessions, owner, expected) in [
            ("a caller holding none", vec![], "mine", vec![]),
            (
                "one named session",
                vec![stored(1, "mine", Some("first"))],
                "mine",
                vec![1],
            ),
            (
                "sessions inserted out of start order",
                vec![
                    stored(3, "mine", Some("third")),
                    stored(1, "mine", None),
                    stored(2, "mine", Some("second")),
                ],
                "mine",
                vec![1, 2, 3],
            ),
            (
                "another caller's sessions interleaved",
                vec![
                    stored(1, "theirs", Some("first")),
                    stored(2, "mine", Some("first")),
                    stored(3, "theirs", None),
                    stored(4, "mine", None),
                ],
                "mine",
                vec![2, 4],
            ),
            (
                "a caller with nothing of its own in a full store",
                vec![stored(1, "theirs", Some("first"))],
                "mine",
                vec![],
            ),
        ] {
            let store = store_of(sessions);
            let actual: Vec<u64> = store
                .query_sessions_after(owner, 0)
                .iter()
                .map(|stored| stored.seq)
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the start order {expected:?}, got {actual:?}"
            );
        }
    }

    #[test]
    fn a_name_identifies_a_session_only_among_its_own_callers() {
        let store = store_of(vec![
            stored(1, "mine", Some("shared-name")),
            stored(2, "theirs", Some("theirs-only")),
            stored(3, "mine", None),
        ]);
        // (case, owner, name, whether that caller holds a session under it)
        for (case, owner, name, expected) in [
            ("the caller's own name", "mine", "shared-name", true),
            ("another caller's name", "mine", "theirs-only", false),
            ("a name nobody holds", "mine", "absent", false),
            ("the other caller's own name", "theirs", "theirs-only", true),
            ("the other caller asking for mine", "theirs", "shared-name", false),
        ] {
            let found = store.query_session_named(owner, name).is_some();
            assert_eq!(
                found, expected,
                "case {case:?}: expected a hit of {expected}, got {found}"
            );
        }
    }

    #[test]
    fn a_stop_terminates_the_callers_own_session_and_repeats_on_it() {
        // Rows differ along what a stop can address: the caller's own named session, its
        // own unnamed one, a session another caller holds, and an id nobody holds —
        // because a session belongs to the principal that started it.
        for (case, session_id, owner, expected) in [
            (
                "the caller's own named session",
                "00000000-0000-4000-8000-000000000001",
                "mine",
                true,
            ),
            (
                "the caller's own unnamed session",
                "00000000-0000-4000-8000-000000000002",
                "mine",
                true,
            ),
            (
                "a session another caller holds",
                "00000000-0000-4000-8000-000000000003",
                "mine",
                false,
            ),
            (
                "an id nobody holds",
                "00000000-0000-4000-8000-000000000009",
                "mine",
                false,
            ),
            (
                "the other caller stopping its own",
                "00000000-0000-4000-8000-000000000003",
                "theirs",
                true,
            ),
        ] {
            let mut store = store_of(vec![
                stored(1, "mine", Some("named")),
                stored(2, "mine", None),
                stored(3, "theirs", Some("theirs-only")),
            ]);
            let stop_at = ::aws_smithy_types::DateTime::from_secs(1_767_312_000);
            let stopped = store.stop_query_session(owner, session_id, stop_at);
            assert_eq!(
                stopped, expected,
                "case {case:?}: expected the stop to find {expected}, got {stopped}"
            );

            let record = store.query_sessions.get(session_id);
            let marked = record.and_then(|stored| stored.stopped_at);
            assert_eq!(
                marked.is_some(),
                expected,
                "case {case:?}: only the session a stop found is terminated, got {marked:?}"
            );
            if expected {
                let record = record.expect("the stopped session is still held");
                assert_eq!(
                    (record.stopped_at, record.last_activity_at),
                    (Some(stop_at), stop_at),
                    "case {case:?}: terminating a session is the last activity in it, got \
                     {record:?}"
                );
                // The repeat: @idempotent, so it finds the same session and leaves the
                // instant the first stop recorded.
                let later = ::aws_smithy_types::DateTime::from_secs(1_767_312_600);
                assert!(
                    store.stop_query_session(owner, session_id, later),
                    "case {case:?}: a repeated stop on its own session still finds it"
                );
                let record = store
                    .query_sessions
                    .get(session_id)
                    .expect("the stopped session is still held");
                assert_eq!(
                    (record.stopped_at, record.last_activity_at),
                    (Some(stop_at), stop_at),
                    "case {case:?}: a repeated stop changes nothing, got {record:?}"
                );
            }
        }
    }

    /// The id [`stored`] mints for start order `seq`, so a test can address that record
    /// the way a request does.
    fn session_id_of(seq: u64) -> String {
        format!("00000000-0000-4000-8000-{seq:012}")
    }

    #[test]
    fn a_terminated_session_is_no_longer_one_the_caller_holds() {
        // Rows differ along WHICH of the caller's sessions are terminated — none, the
        // first, the middle, the last, several, all of them — because the rule is about
        // the sessions a stop terminated and no others.
        for (case, stopped_seqs, expected_open) in [
            ("none stopped", vec![], vec![1, 2, 3]),
            ("the first stopped", vec![1], vec![2, 3]),
            ("the middle stopped", vec![2], vec![1, 3]),
            ("the last stopped", vec![3], vec![1, 2]),
            ("the first and the last stopped", vec![1, 3], vec![2]),
            ("all of them stopped", vec![1, 2, 3], vec![]),
        ] {
            let mut store = store_of(vec![
                stored(1, "mine", Some("first")),
                stored(2, "mine", None),
                stored(3, "mine", Some("third")),
                stored(4, "theirs", Some("first")),
            ]);
            let stop_at = ::aws_smithy_types::DateTime::from_secs(1_767_312_000);
            for seq in &stopped_seqs {
                assert!(
                    store.stop_query_session("mine", &session_id_of(*seq), stop_at),
                    "case {case:?}: the caller's session {seq} is its own to stop"
                );
            }

            let open: Vec<u64> = store
                .query_sessions_after("mine", 0)
                .iter()
                .map(|stored| stored.seq)
                .collect();
            assert_eq!(
                open, expected_open,
                "case {case:?}: the sessions the caller holds are the open ones, in start \
                 order, got {open:?}"
            );
            // Every record is still in the store, which is what lets a stop repeated on a
            // terminated session answer the same success.
            for seq in &stopped_seqs {
                assert!(
                    store.stop_query_session("mine", &session_id_of(*seq), stop_at),
                    "case {case:?}: the terminated session {seq} is still the caller's \
                     record"
                );
            }
            // A terminated session holds its name no longer, so the name is free again —
            // while another caller's session of the same name is untouched.
            let holds_first = store.query_session_named("mine", "first").is_some();
            assert_eq!(
                holds_first,
                !stopped_seqs.contains(&1),
                "case {case:?}: expected the caller to hold a session named \"first\" of \
                 {}, got {holds_first}",
                !stopped_seqs.contains(&1)
            );
            assert!(
                store.query_session_named("theirs", "first").is_some(),
                "case {case:?}: another caller's session must survive this caller's stops"
            );
            assert_eq!(
                store
                    .query_sessions_after("theirs", 0)
                    .iter()
                    .map(|stored| stored.seq)
                    .collect::<Vec<u64>>(),
                vec![4],
                "case {case:?}: another caller still holds its own open session"
            );
        }
    }

    #[test]
    fn a_page_cursor_resumes_after_the_session_it_names() {
        let store = store_of(vec![
            stored(1, "mine", Some("first")),
            stored(2, "mine", Some("second")),
            stored(3, "mine", Some("third")),
        ]);
        for (case, after_seq, expected) in [
            ("from the start", 0, vec![1, 2, 3]),
            ("after the first", 1, vec![2, 3]),
            ("after the last", 3, vec![]),
        ] {
            let actual: Vec<u64> = store
                .query_sessions_after("mine", after_seq)
                .iter()
                .map(|stored| stored.seq)
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            let token = encode_query_session_page_token(after_seq);
            assert_eq!(
                decode_query_session_page_token(&token),
                Some(after_seq),
                "case {case:?}: the token {token:?} must read back as the cursor it carries"
            );
        }
        assert_eq!(
            decode_query_session_page_token(&crate::state::encode_view_page_token(1)),
            None,
            "a token minted for another collection must not resume a session listing"
        );
    }
}
