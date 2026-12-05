// SPDX-License-Identifier: CC0-1.0

//! The SESSION a multicast group and a FUOTA task each schedule: the record one holds, the
//! lifecycle status that goes with it, the window a session may open in, and the two
//! sentences a session start is refused with.
//!
//! Part of [`crate::state`] — the two resource records themselves live there, and this
//! module holds what SCHEDULING one of them is. Every write here replaces one
//! `Option`-shaped field on an already-created record (a group holds at most one session, a
//! task at most one start time), so a caller cannot grow the store by scheduling: the store
//! stays bounded by the group and task ceilings their creates enforce
//! ([`MAX_MULTICAST_GROUPS`], [`MAX_FUOTA_TASKS`]), and nothing here allocates from a
//! request value or can panic on one.

use super::*;

impl MulticastGroup {
    /// Record `session` as this group's scheduled session.
    ///
    /// Two things move together, which is why one function does them: the session itself,
    /// and the lifecycle status, which leaves [`MULTICAST_GROUP_STATUS_PENDING`] for
    /// [`MULTICAST_GROUP_STATUS_SESSION_WAITING`] the moment a session is waiting to
    /// start. The group's own `DefaultSessionParameters` are NOT overwritten: they are
    /// the plan the group falls back to, and what its reader reports while a session is
    /// scheduled is [`Self::reported_session_parameters`] — the accepted session's
    /// channel, which is what the next downlink will actually transmit on.
    pub fn schedule_session(&mut self, session: MulticastSession) {
        self.status = MULTICAST_GROUP_STATUS_SESSION_WAITING.to_string();
        self.session = Some(session);
    }

    /// End the session scheduled on this group, with the status that went with it.
    ///
    /// The group stops running a session: [`MULTICAST_GROUP_STATUS_PENDING`] again, and its
    /// own `DefaultSessionParameters` reported again — which is why the schedule never
    /// overwrote them. What the cancel does NOT do is take the session SLOT away: a group a
    /// start has been accepted for keeps one, CLEARED, which is what its session reader
    /// answers from afterwards ([`Self::reported_session`]). Idempotent, so a group with
    /// nothing to cancel is left in the state it was in rather than refused — and a group
    /// no start was ever accepted for still has no slot to clear.
    pub fn cancel_session(&mut self) {
        self.status = MULTICAST_GROUP_STATUS_PENDING.to_string();
        self.cleared_session = self.cleared_session || self.session.is_some();
        self.session = None;
    }

    /// The `DefaultSessionParameters` this group's reader reports: the channel of the
    /// session scheduled on it, and the group's own stored plan when none is.
    ///
    /// A group always has a plan to report (the create completes it from its RF region,
    /// [`complete_default_session_parameters`]); a scheduled session SHADOWS it for as
    /// long as it stands, because the parameters that matter to a caller polling the
    /// group are the ones its next downlink session carries.
    #[must_use]
    pub fn reported_session_parameters(&self) -> Option<DefaultSessionParametersMulticast> {
        match self.session.as_ref() {
            Some(session) => Some(DefaultSessionParametersMulticast {
                dl_dr: Some(session.dl_dr),
                dl_freq: Some(session.dl_freq),
            }),
            None => self.lorawan.default_session_parameters.clone(),
        }
    }

    /// Whether a multicast session is OPEN on this group at `now` — the one state in which
    /// the group's devices are listening for a multicast downlink.
    #[must_use]
    pub fn session_is_open(&self, now: SystemTime) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.is_open(now))
    }

    /// The `MulticastGroupStatus` this group reports at `now`.
    ///
    /// The stored status is what the group's own operations wrote, and the CLOCK owes the
    /// rest of the lifecycle: a scheduled session opens by itself once its start instant
    /// arrives, so a group whose session is open reports
    /// [`MULTICAST_GROUP_STATUS_IN_SESSION`] with nobody having called, and one whose
    /// session has since closed reports [`MULTICAST_GROUP_STATUS_PENDING`] — the state a
    /// group with no session open is in, the same one a cancel leaves it in. Derived rather
    /// than stored, so reporting it changes nothing a later caller sees.
    #[must_use]
    pub fn reported_status(&self, now: SystemTime) -> String {
        match self.session.as_ref() {
            Some(session) if session.is_open(now) => MULTICAST_GROUP_STATUS_IN_SESSION.to_string(),
            Some(session) if now >= session.end_time() => {
                MULTICAST_GROUP_STATUS_PENDING.to_string()
            }
            _ => self.status.clone(),
        }
    }

    /// The whole multicast session slot of this group, as its session reader reports it.
    ///
    /// Two different things live in this one block, and they are reported on different
    /// terms. The CHANNEL (`DlDr`/`DlFreq`) is the group's downlink channel, which a group
    /// always has, so it is reported whether or not a session is scheduled and is the very
    /// channel the group's own reader reports as its `DefaultSessionParameters` —
    /// [`Self::reported_session_parameters`], so the two reads of one group cannot
    /// disagree: the scheduled session's channel while one stands, and the group's own
    /// stored plan when none does. The SCHEDULE (`SessionStartTime`, `SessionTimeout` and
    /// the class-B `PingSlotPeriod`) belongs to the session SLOT, which only an accepted
    /// start creates, so a group no start was ever accepted for reports none of those rather
    /// than an instant no start ever asked for.
    ///
    /// Every scheduled member is the one the accepted `StartMulticastGroupSession` carried,
    /// so the read answers from the schedule rather than restating a request: the instant
    /// the session opens goes back out in the `@timestampFormat("date-time")` form its
    /// member declares, and `PingSlotPeriod` is reported only where the session carries one,
    /// because only a class-B session does.
    ///
    /// A slot a cancel CLEARED is the third state, between the two: the group holds no
    /// session to report a schedule of, but the slot the accepted start created is still
    /// there, so the schedule goes out CLEARED —
    /// [`MULTICAST_SESSION_CLEARED_START_TIME_SECS`] and
    /// [`MULTICAST_SESSION_CLEARED_TIMEOUT`] — rather than absent.
    #[must_use]
    pub fn reported_session(&self) -> LoRaWANMulticastSession {
        let channel = self.reported_session_parameters().unwrap_or_default();
        let session = self.session.as_ref();
        let schedule_slot = session.is_some() || self.cleared_session;
        LoRaWANMulticastSession {
            dl_dr: channel.dl_dr,
            dl_freq: channel.dl_freq,
            session_start_time: schedule_slot.then(|| {
                session.map_or_else(
                    || {
                        ::aws_smithy_types::DateTime::from_secs(
                            MULTICAST_SESSION_CLEARED_START_TIME_SECS,
                        )
                    },
                    |session| ::aws_smithy_types::DateTime::from(session.start_time),
                )
            }),
            session_timeout: schedule_slot.then(|| {
                session.map_or(MULTICAST_SESSION_CLEARED_TIMEOUT, |session| {
                    session.session_timeout
                })
            }),
            ping_slot_period: session.and_then(|session| session.ping_slot_period),
        }
    }
}

/// The `SessionStartTime` a CLEARED session slot reports: the zero instant (zero seconds
/// from the epoch), which is what a cleared start time is — no instant at all, rendered in
/// the `@timestampFormat("date-time")` form `LoRaWANMulticastSession$SessionStartTime`
/// declares.
///
/// RECORDED: the session read of a group whose session has been cancelled answers the zero
/// instant here and [`MULTICAST_SESSION_CLEARED_TIMEOUT`] beside it, with the channel back
/// on the group's own plan — the slot the accepted start created, with the schedule taken
/// out of it.
pub const MULTICAST_SESSION_CLEARED_START_TIME_SECS: i64 = 0;

/// The `SessionTimeout` a CLEARED session slot reports: the shortest session the model
/// admits, which is as close to no session length as that member can carry —
/// `SessionTimeout` is an integer in 60..172800 (`smithy_query(query="shape",
/// shape="LoRaWANMulticastSession")`), so its floor is the cleared value and zero is not a
/// value it may hold.
pub const MULTICAST_SESSION_CLEARED_TIMEOUT: i32 = 60;

/// The multicast session one group has scheduled: when the downlink session opens, how
/// long it stays open, and the channel it transmits on.
///
/// Every member is a value `StartMulticastGroupSession` requires, so none is optional
/// here — except `PingSlotPeriod`, which only a class-B session carries.
#[derive(Debug, Clone)]
pub struct MulticastSession {
    pub dl_dr: i32,
    pub dl_freq: i32,
    pub start_time: SystemTime,
    pub session_timeout: i32,
    pub ping_slot_period: Option<i32>,
}

impl MulticastSession {
    /// The instant this session CLOSES: the instant it opens at plus the `SessionTimeout`
    /// it was scheduled with, which the model counts in SECONDS — `SessionTimeout` is an
    /// integer in 60..172800 (`smithy_query(query="shape",
    /// shape="LoRaWANMulticastSession")`), one minute to the same 48 hours the schedule
    /// window itself spans.
    ///
    /// The conversion and the addition are both total, so neither a stored session nor a
    /// request value can panic here: the modelled floor is positive, so a negative value
    /// could only come from a model that dropped the range and is read as no session length
    /// at all, and an instant the platform's clock type cannot represent a close for is read
    /// as closing the moment it opens rather than as a session that never ends.
    #[must_use]
    pub fn end_time(&self) -> SystemTime {
        self.start_time
            .checked_add(Duration::from_secs(
                u64::try_from(self.session_timeout).unwrap_or(0),
            ))
            .unwrap_or(self.start_time)
    }

    /// Whether this session is OPEN at `now`: the clock has reached the instant it was
    /// scheduled to open at and has not yet reached the instant it closes at.
    #[must_use]
    pub fn is_open(&self, now: SystemTime) -> bool {
        now >= self.start_time && now < self.end_time()
    }
}

/// The `MulticastGroupStatus` a group carries while the session scheduled on it is OPEN:
/// what a group reports from its session's start instant until that session's
/// `SessionTimeout` has elapsed, which is the state its devices are reachable by a
/// multicast downlink in.
///
/// `MulticastGroupStatus` is a plain string in the model, like
/// [`MULTICAST_GROUP_STATUS_PENDING`] and [`MULTICAST_GROUP_STATUS_SESSION_WAITING`], so
/// this token is the service's own name for that lifecycle state and sits beside the other
/// two.
pub const MULTICAST_GROUP_STATUS_IN_SESSION: &str = "In_Session";

/// The `MulticastGroupStatus` a group carries once a multicast session has been accepted
/// for it and is waiting for its start time: the value a recorded `GetMulticastGroup`
/// reports after a `StartMulticastGroupSession` inside the schedule window.
pub const MULTICAST_GROUP_STATUS_SESSION_WAITING: &str = "Session_Waiting";

/// The sentence this service refuses a multicast session start time outside the schedule
/// window with: one wholly fixed text, interpolating neither the requested instant nor the
/// bounds.
///
/// RECORDED: a `StartMulticastGroupSession` whose start time lies one minute ahead is
/// answered 400 `ValidationException` with exactly this sentence, while a start ten
/// minutes ahead is accepted (204). The sentence is the service's own statement of the
/// window, which is why the two bounds below are read off it rather than chosen.
pub const MULTICAST_SESSION_WINDOW_MESSAGE: &str =
    "start time should be between 3 minutes and 48 hours from now";

/// The soonest a multicast session may be scheduled to start, and the furthest ahead: the
/// two bounds the service itself states in [`MULTICAST_SESSION_WINDOW_MESSAGE`], the
/// sentence it refuses a start time outside them with. Nothing else decides them — a
/// service that names "between 3 minutes and 48 hours from now" in its own refusal is
/// stating the window it enforces.
pub const MULTICAST_SESSION_MIN_LEAD: Duration = Duration::from_secs(3 * 60);
pub const MULTICAST_SESSION_MAX_LEAD: Duration = Duration::from_secs(48 * 60 * 60);

/// Whether `start` is inside the schedule window a multicast session must open in, as of
/// `now`: no sooner than [`MULTICAST_SESSION_MIN_LEAD`] and no later than
/// [`MULTICAST_SESSION_MAX_LEAD`] from now.
///
/// A start time in the past is outside it, which is what the comparison on the lead
/// already says: an instant before `now` has no lead at all.
#[must_use]
pub fn multicast_session_start_is_schedulable(start: SystemTime, now: SystemTime) -> bool {
    match start.duration_since(now) {
        Ok(lead) => lead >= MULTICAST_SESSION_MIN_LEAD && lead <= MULTICAST_SESSION_MAX_LEAD,
        // `start` is at or before `now`, so its lead is below any floor.
        Err(_) => false,
    }
}

impl FuotaTask {
    /// Record `start` as this task's FUOTA session start.
    ///
    /// The start time and the lifecycle status move together: a task whose session is
    /// scheduled leaves [`FUOTA_TASK_STATUS_PENDING`] for
    /// [`FUOTA_TASK_STATUS_SESSION_WAITING`].
    pub fn schedule_session(&mut self, start: SystemTime) {
        self.start_time = Some(start);
        self.status = FUOTA_TASK_STATUS_SESSION_WAITING.to_string();
    }
}

/// The `FuotaTaskStatus` a task carries once its FUOTA session has been scheduled and is
/// waiting for its start time. One of the modelled values
/// [`crate::ops::types::FUOTA_TASK_STATUS_VALUES`] lists.
pub const FUOTA_TASK_STATUS_SESSION_WAITING: &str = "FuotaSession_Waiting";

/// The sentence this service refuses a FUOTA task start time that is not ahead of now
/// with: one wholly fixed text, interpolating neither the instant nor the task.
pub const FUOTA_START_TIME_NOT_IN_FUTURE_MESSAGE: &str = "startTime should be in future";

/// The `ConflictException` body for a FUOTA task whose session start time is already set,
/// which is what a second `StartFuotaTask` on one task conflicts with: the sentence this
/// service words for that state, carrying the resource kind and the requested `Id`, and
/// both optional members carrying those same two values.
pub fn fuota_task_start_time_already_set(id: &str) -> ConflictException {
    ConflictException {
        message: Some(format!(
            "Can not complete step because startTime is already set for resource type \
             {FUOTA_TASK_RESOURCE_TYPE}, resource Id {id}"
        )),
        resource_id: Some(id.to_string()),
        resource_type: Some(FUOTA_TASK_RESOURCE_TYPE.to_string()),
    }
}

/// The `ValidationException` body for a request that left a member out of a nested block
/// this service requires in full, whatever the model marks `@required`: the service's own
/// constraint sentence for that error class, whose only variable part is the name of the
/// omitted member as the model spells it.
///
/// It is a different sentence from [`missing_parameter`] because the service words these
/// two refusals differently, and this is the one a recorded refusal of an omitted session
/// member carries. One function, so every operation that requires a member the model
/// leaves optional refuses its absence alike.
pub fn member_must_have_value(member: &str) -> ValidationException {
    ValidationException {
        message: Some(format!(
            "1 validation error detected: Value '{member}' at 'null' failed to satisfy \
             constraint: Member must have non-null and nonempty value"
        )),
    }
}
