// SPDX-License-Identifier: CC0-1.0

//! The EventBridge events this service publishes as a group's capacity changes.
//!
//! # The rule this module implements
//!
//! Amazon EC2 Auto Scaling is an event SOURCE, not only a control plane a client polls:
//! every instance a group LAUNCHES, and every instance it SCALES IN, is published onto the
//! account's default event bus ([`DEFAULT_EVENT_BUS`]) under the `source` this service owns
//! ([`EVENT_SOURCE`]) and the `detail-type` of that lifecycle step
//! ([`INSTANCE_LAUNCH_SUCCESSFUL`], [`INSTANCE_TERMINATE_SUCCESSFUL`]), carrying the
//! scaling activity that moved it in the event's `detail` and naming the group and the
//! instance in the envelope's `resources`. A rule on that bus whose `EventPattern` matches
//! then delivers it to the rule's targets, so a client that reacts to a scale-out or a
//! scale-in through EventBridge observes it without calling this service again — and a
//! rule whose pattern does not match receives nothing, which is only distinguishable from
//! "nothing was ever published" because the publication happens.
//!
//! A step the group SET OUT to take and did not carry through is announced too, under that
//! step's own unsuccessful detail-type ([`INSTANCE_LAUNCH_UNSUCCESSFUL`],
//! [`INSTANCE_TERMINATE_UNSUCCESSFUL`], chosen by [`StepOutcome`]): a launch that never
//! brought the instance into service is as much a fact about that instance as one that did,
//! and a client watching the group through the event stream can only tell the two apart if
//! both are published. That holds whether the step moved an instance and lost it (a launch a
//! lifecycle hook abandoned, [`super::lifecycle_actions`]) or placed nothing at all (a
//! capacity change whose launch the account's own stores could not satisfy,
//! [`AutoScalingState::record_failed_lifecycle_step`]) — otherwise a client waiting on the
//! failure of a capacity change waits for an event that is never published, which is worse
//! than being told the launch failed.
//!
//! The model's own `AutoScalingNotificationTypes` catalog
//! (`autoscaling:EC2_INSTANCE_LAUNCH`, `autoscaling:EC2_INSTANCE_TERMINATE` and their
//! `_ERROR` counterparts, [`super::AUTO_SCALING_NOTIFICATION_TYPES`]) is this service's own
//! statement that an instance launch and an instance termination are the events it
//! announces, each of them either way; the bus carries them under the detail types above.
//!
//! # How a lifecycle step becomes an event
//!
//! Nothing here decides WHEN an instance moves: the stored due instant does
//! ([`super::LIFECYCLE_TRANSITION`], materialised by
//! [`super::AutoScalingState::materialize_due`]). The ONE place a launch or a termination
//! records its scaling activity also queues the event that reports it
//! ([`super::AutoScalingState::record_instance_lifecycle_change`] for a step that moves an
//! instance, [`super::AutoScalingState::record_failed_lifecycle_step`] for one that moved
//! none), due at the instant that
//! activity completes — so a step is queued exactly once however it was asked for (a
//! capacity change, a launch request, an instance refresh's replacement, a forced delete of
//! the group) and none can be published twice. The queue is bounded
//! ([`MAX_PENDING_EVENTS`], oldest dropped first) because every step appends to it.
//!
//! A queued event is published with no lock held ([`publish_pending`]): EventBridge is
//! reached the way every emulated service reaches another, through the framework's
//! in-process callback. A publication that could not be made is owed again
//! ([`AutoScalingState::requeue_unpublished_event`]) — the step happened, and the envelope
//! reporting it is the only report of it the rules watching the group ever get — for a bounded
//! number of attempts, after which it is given up on with a log: an emulator with no
//! EventBridge mounted has nowhere to publish, and the operation's own answer stands either
//! way.
//!
//! The SAME drain publishes the Amazon SNS notifications the step owes, onto the topics the
//! group's own notification configurations selected for it when it was recorded
//! ([`super::sns_notifications`], [`PendingLifecycleEvent::notification_topics`]): one
//! lifecycle step is announced once, to the bus and to the configured topics together, so
//! the two reports of it cannot disagree and neither can be published twice.
//!
//! WHICH call publishes: none of them. A door that changes a group's capacity starts the
//! clock pump ([`drive_lifecycle_clock`]) and answers its caller; the pump waits for the
//! earliest instant the store owes something at, materialises what is then due and
//! publishes what that produced, until nothing is owed. That is what a client watching a
//! group through EventBridge needs: it makes no further Auto Scaling call, so an event
//! published only by the next reader would never be published at all. The pump changes WHEN
//! nothing — it materialises only what the stored due instant has already made due, exactly
//! as a reading door does. The capacity a launch could not place is one of those owed
//! instants ([`group_due_instants`], from [`super::StoredGroup::launch_retry_due`]): a group
//! maintains the capacity it is configured for, so the attempt that reaches it once the
//! client has repaired what blocked it is owed on the clock too, and the step it publishes
//! needs no call from anybody either.

use std::collections::VecDeque;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{AutoScalingState, StoredGroup, ACTIVITY_CANCELLED, ACTIVITY_SUCCESSFUL};

/// The `source` of every event Amazon EC2 Auto Scaling publishes.
///
/// EventBridge names the publishing service in an event's `source` as `aws.<service>`, and
/// this service's namespace is the one its ARNs carry.
pub const EVENT_SOURCE: &str = "aws.autoscaling";

/// The `detail-type` of the event published when a group has LAUNCHED an instance.
pub const INSTANCE_LAUNCH_SUCCESSFUL: &str = "EC2 Instance Launch Successful";

/// The `detail-type` of the event published when a launch the group SET OUT TO MAKE did not
/// bring the instance into service.
///
/// The step is announced either way — what differs is which of the two detail types reports
/// it ([`StepOutcome`]), exactly as this service's own notification catalog carries an event
/// and its `_ERROR` counterpart for the same step
/// ([`super::AUTO_SCALING_NOTIFICATION_TYPES`]).
pub const INSTANCE_LAUNCH_UNSUCCESSFUL: &str = "EC2 Instance Launch Unsuccessful";

/// The `detail-type` of the event published when a group has TERMINATED one.
pub const INSTANCE_TERMINATE_SUCCESSFUL: &str = "EC2 Instance Terminate Successful";

/// The `detail-type` of the event published when a termination the group set out to make did
/// not take the instance out of service.
pub const INSTANCE_TERMINATE_UNSUCCESSFUL: &str = "EC2 Instance Terminate Unsuccessful";

/// The event bus this service publishes onto.
///
/// The events an AWS service generates go to the account's default event bus, which is the
/// bus a rule carrying no `EventBusName` is created on.
pub const DEFAULT_EVENT_BUS: &str = "default";

/// Amazon EC2 itself, as one end of the move a lifecycle step made: where an instance a
/// group launched from cold came FROM, and where one it scaled in went TO.
///
/// Fixed text naming a place an instance can be, never a value of the request: WHICH two of
/// those places one step moves between is read off the step and the group's own state
/// ([`InstanceMove`]).
pub const LIFECYCLE_ENDPOINT_EC2: &str = "EC2";

/// The group itself, as the end of a move that brings an instance into service — and the
/// start of one that takes it out.
pub const LIFECYCLE_ENDPOINT_AUTO_SCALING_GROUP: &str = "AutoScalingGroup";

/// The group's WARM POOL, as the third such place: the pool holds "a pool of
/// pre-initialized EC2 instances" of the group ([`super::warm_pools`]), so an instance the
/// group takes into service out of its pool comes from there rather than from Amazon EC2,
/// and one the pool prepares goes there rather than into the group.
pub const LIFECYCLE_ENDPOINT_WARM_POOL: &str = "WarmPool";

/// One PLACE an instance of a group can stand, which is one end of the move a lifecycle
/// step makes with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleEndpoint {
    /// Amazon EC2 itself, outside the group altogether.
    Ec2,
    /// In service in the group.
    AutoScalingGroup,
    /// Prepared in the group's warm pool.
    WarmPool,
}

impl LifecycleEndpoint {
    /// This place as an event's `detail.Origin` / `detail.Destination` names it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Ec2 => LIFECYCLE_ENDPOINT_EC2,
            Self::AutoScalingGroup => LIFECYCLE_ENDPOINT_AUTO_SCALING_GROUP,
            Self::WarmPool => LIFECYCLE_ENDPOINT_WARM_POOL,
        }
    }
}

/// The two ENDS of the move one lifecycle step makes with one instance: where the instance
/// is coming FROM and where it is going TO.
///
/// What a consumer branches on — an EventBridge rule whose pattern filters `detail.Origin`
/// or `detail.Destination` — so it is read off the step and the group's own state for that
/// instance ([`AutoScalingState::instance_move`]) and never off anything in the request: a
/// group that launches an instance from cold takes it from Amazon EC2 into itself, a group
/// that draws on its warm pool takes the same instance from that pool, and a group that
/// takes one out of service hands it back to Amazon EC2 from wherever it stood.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceMove {
    /// Where the instance came from.
    pub origin: LifecycleEndpoint,
    /// Where it is going.
    pub destination: LifecycleEndpoint,
}

impl InstanceMove {
    /// The move a step of `kind` makes for an instance whose two ends this store cannot
    /// name: the plain move of that direction, between Amazon EC2 and the group.
    ///
    /// What a step that moved no instance at all reports (a launch the account could not
    /// place has no instance to read a place off), and the floor under a step whose
    /// instance the group no longer holds.
    #[must_use]
    pub fn of_step(kind: InstanceLifecycle) -> Self {
        match kind {
            InstanceLifecycle::Launched => Self {
                origin: LifecycleEndpoint::Ec2,
                destination: LifecycleEndpoint::AutoScalingGroup,
            },
            InstanceLifecycle::Terminated => Self {
                origin: LifecycleEndpoint::AutoScalingGroup,
                destination: LifecycleEndpoint::Ec2,
            },
        }
    }

    /// The move a step of `kind` makes for an instance that ARRIVED where it now stands
    /// from `arrived_from` and is standing in `standing_in`.
    ///
    /// A step that brings an instance IN ends where the instance now stands and starts
    /// where it came from, so a member the group took out of its warm pool reports that
    /// pool as its origin. A step that takes one OUT starts where it stands and ends in
    /// Amazon EC2, which is where an instance leaving a group goes.
    #[must_use]
    pub fn of_instance(
        kind: InstanceLifecycle,
        arrived_from: LifecycleEndpoint,
        standing_in: LifecycleEndpoint,
    ) -> Self {
        match kind {
            InstanceLifecycle::Launched => Self {
                origin: arrived_from,
                destination: standing_in,
            },
            InstanceLifecycle::Terminated => Self {
                origin: standing_in,
                destination: LifecycleEndpoint::Ec2,
            },
        }
    }
}

/// How many lifecycle events the queue holds at once.
///
/// This module's OWN ceiling, not an AWS quota: the queue lives in memory and every
/// lifecycle step appends to it, so without a bound a client scaling without end could grow
/// it without end. The oldest event is dropped first, so the steps the live groups just
/// took are the ones that survive. It is far above what a realistic burst produces (one
/// capacity change contributes one event per instance it moves).
pub const MAX_PENDING_EVENTS: usize = 4_000;

/// How many entries one `PutEvents` request carries.
///
/// The bound the service this publishes to declares: its `PutEventsRequestEntryList` is
/// `@length(min: 1, max: 10)`, so a drain holding more events than that is published in
/// several requests rather than one the service would refuse.
pub(crate) const MAX_PUT_EVENTS_ENTRIES: usize = 10;

/// How long after a publication that could not be made the next attempt at it is owed.
///
/// THE EMULATOR's number, not an AWS quota: a publication this emulator could not make is
/// owed again rather than lost ([`AutoScalingState::requeue_unpublished_event`]), and the
/// wait is what keeps a bus that is briefly unreachable from being asked again inside one
/// drain. It is short next to any budget a client polls on, so a retry that succeeds is still
/// a prompt publication.
const PUBLICATION_RETRY: Duration = Duration::from_millis(250);

/// How many attempts one event's publication is given before this emulator gives up on it.
///
/// THE EMULATOR's number too: an event nothing can ever publish — an emulator with no
/// EventBridge mounted at all — must not be owed for ever, so the attempts are bounded and
/// the last failure is logged. It is far above what a transient failure costs (one).
const MAX_PUBLISH_ATTEMPTS: u8 = 8;

/// How many events ONE drain publishes.
///
/// The queue itself is bounded ([`MAX_PENDING_EVENTS`]), but one pass draining all of it
/// would fan out to a rule's targets that many times: this caps one pass, and
/// [`publish_pending`] repeats the pass until nothing is due, so nothing waits for a later
/// wake-up.
const MAX_PUBLISHED_PER_DRAIN: usize = 50;

/// The shortest wait one wake-up of the clock pump makes.
///
/// A due instant already in the past is retired on the NEXT wake-up, not on this one's
/// instant, so the pump always hands the runtime back and a wake-up that retires nothing
/// cannot turn the loop into a spin. It is far below [`super::LIFECYCLE_TRANSITION`], so it
/// never delays a publication noticeably.
const MIN_CLOCK_WAIT: Duration = Duration::from_millis(5);

/// The longest wait one wake-up makes before it looks at the store again.
///
/// Every instant a group's capacity change owes falls due within a few spans of the one
/// before it, so a wait is never near this value; it is a backstop, so a due instant far in
/// the future (a capacity change holding for a long cooldown) cannot park the pump
/// indefinitely.
const MAX_CLOCK_WAIT: Duration = Duration::from_secs(5);

/// How many wake-ups one pump makes before it stands down.
///
/// A backstop, not a budget: what the store owes is already finite (a group holds at most
/// [`super::MAX_GROUP_CAPACITY`] instances and the group map is bounded), and every wake-up
/// either retires a due instant or publishes what one produced. The cap guarantees
/// termination even if a later change left a due instant that materialising does not clear,
/// and the next write starts a fresh pump.
const MAX_CLOCK_WAKE_UPS: usize = 10_000;

/// Whether the lifecycle step a group set out to take CARRIED THROUGH.
///
/// A step the group started is reported either way: a launch that brought the instance into
/// service and one that never did are both facts about that instance, and a client watching
/// the group through the event stream has to be able to tell them apart. So the outcome
/// decides which `detail-type` the step is published under
/// ([`InstanceLifecycle::detail_type`]), which event of this service's own notification
/// catalog it is published as ([`InstanceLifecycle::notification_event`]) and the terminal
/// status code the activity that recorded it ends in ([`Self::status_code`]) — nothing else
/// about the announcement changes, because it is the same step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    /// The instance made the move the step was taking it through.
    Completed,
    /// The group attempted the step and the instance did not make the move — a launch a
    /// lifecycle hook abandoned, or a termination that did not happen
    /// ([`super::lifecycle_actions`]).
    Unsuccessful,
}

impl StepOutcome {
    /// The terminal `ScalingActivityStatusCode` the activity of a step with this outcome
    /// ends in, which is also the `StatusCode` the event reporting it carries.
    ///
    /// A step that carried through is [`ACTIVITY_SUCCESSFUL`]. One that did not is
    /// [`ACTIVITY_CANCELLED`] — the code this service records for a launch whose "instance
    /// … was taken back before it reached service", which is what a step the group gave up
    /// on is.
    #[must_use]
    pub fn status_code(self) -> &'static str {
        match self {
            Self::Completed => ACTIVITY_SUCCESSFUL,
            Self::Unsuccessful => ACTIVITY_CANCELLED,
        }
    }
}

/// Which lifecycle step a group took with one of its instances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceLifecycle {
    /// The group launched the instance.
    Launched,
    /// The group terminated it.
    Terminated,
}

impl InstanceLifecycle {
    /// The `detail-type` the event reporting this step carries, for a step with `outcome`.
    #[must_use]
    pub fn detail_type(self, outcome: StepOutcome) -> &'static str {
        match (self, outcome) {
            (Self::Launched, StepOutcome::Completed) => INSTANCE_LAUNCH_SUCCESSFUL,
            (Self::Launched, StepOutcome::Unsuccessful) => INSTANCE_LAUNCH_UNSUCCESSFUL,
            (Self::Terminated, StepOutcome::Completed) => INSTANCE_TERMINATE_SUCCESSFUL,
            (Self::Terminated, StepOutcome::Unsuccessful) => INSTANCE_TERMINATE_UNSUCCESSFUL,
        }
    }

    /// The event type of this service's own notification catalog
    /// ([`super::AUTO_SCALING_NOTIFICATION_TYPES`]) that a group's notification
    /// configurations select this step by, and that the notification reporting it carries.
    ///
    /// The catalog carries each step's event and its `_ERROR` counterpart, which is the same
    /// distinction the detail types above draw: a step that did not carry through is the
    /// `_ERROR` event of that step.
    #[must_use]
    pub fn notification_event(self, outcome: StepOutcome) -> &'static str {
        match (self, outcome) {
            (Self::Launched, StepOutcome::Completed) => {
                super::sns_notifications::EC2_INSTANCE_LAUNCH
            }
            (Self::Launched, StepOutcome::Unsuccessful) => {
                super::sns_notifications::EC2_INSTANCE_LAUNCH_ERROR
            }
            (Self::Terminated, StepOutcome::Completed) => {
                super::sns_notifications::EC2_INSTANCE_TERMINATE
            }
            (Self::Terminated, StepOutcome::Unsuccessful) => {
                super::sns_notifications::EC2_INSTANCE_TERMINATE_ERROR
            }
        }
    }

    /// The `Activity$Description` the scaling activity for this step carries, naming the
    /// instance it moved — the one wording for it in this crate, so the activity log and
    /// the event agree about what happened.
    #[must_use]
    pub fn description(self, instance_id: &str) -> String {
        match self {
            Self::Launched => format!("Launching a new EC2 instance: {instance_id}"),
            Self::Terminated => format!("Terminating EC2 instance: {instance_id}"),
        }
    }

    /// What the group's own convergence on its desired capacity DID for this step, as the
    /// clause the activity's cause carries for it: the step the group took, and the
    /// capacities it moved the group between.
    ///
    /// The fixed text names the step and why the group took it — the difference between the
    /// capacity it wants and the capacity it holds — and the variable parts are the two
    /// capacities, read from the group's own state.
    #[must_use]
    pub fn convergence_sentence(self, from: i32, to: i32) -> String {
        let (step, direction) = match self {
            Self::Launched => ("an instance was started", "increasing"),
            Self::Terminated => ("an instance was taken out of service", "shrinking"),
        };
        format!(
            "{step} in response to a difference between desired and actual capacity, \
             {direction} the capacity from {from} to {to}."
        )
    }
}

/// One lifecycle step of one instance, for the activity it records and the event it
/// publishes.
#[derive(Debug, Clone)]
pub struct InstanceLifecycleChange<'a> {
    /// Which step the group took.
    pub kind: InstanceLifecycle,
    /// The group it took it with.
    pub group_name: &'a str,
    /// That group's ARN, which the event's envelope names it by.
    pub group_arn: &'a str,
    /// The instance that moved.
    pub instance_id: &'a str,
    /// `Activity$Cause`: what asked for the change.
    pub cause: &'a str,
    /// When the step started, which is the activity's `StartTime`.
    pub start_time: SystemTime,
    /// When it completes — the activity's `EndTime`, and the instant the event that
    /// reports it is published at.
    pub due: SystemTime,
}

/// One lifecycle event waiting to be published, rendered against the activity and the
/// placement the store held when the step was recorded.
#[derive(Debug, Clone)]
pub struct PendingLifecycleEvent {
    /// WHICH step it reports, which is what the `detail-type` it is published under and
    /// the notification event it is published as are both read from.
    pub kind: InstanceLifecycle,
    /// Whether that step CARRIED THROUGH, the other half of both of those readings
    /// ([`StepOutcome`]): a step is queued as one that is going to complete and re-marked
    /// where it turns out not to have ([`AutoScalingState::settle_held_step`]).
    pub outcome: StepOutcome,
    /// The two ENDS of the move this step made with the instance — the event's
    /// `detail.Origin` and `detail.Destination` — read from the group's own state for the
    /// instance when the step was recorded ([`AutoScalingState::instance_move`]).
    pub instance_move: InstanceMove,
    /// The Amazon SNS topics the group's notification configurations selected this step
    /// for when it was recorded, which is where its notifications go
    /// ([`super::sns_notifications`]). Empty for a group configured for no topic, or for
    /// none that asked about this step.
    pub notification_topics: Vec<String>,
    /// The group the step belongs to.
    pub group_name: String,
    /// That group's ARN, carried in the envelope's `resources`.
    pub group_arn: String,
    /// The Region the group lives in, which is the Region the event is published in.
    pub region: String,
    /// The instance that moved, named in `detail.EC2InstanceId` and in `resources`.
    pub instance_id: String,
    /// The Availability Zone the group placed it in, when the record holds one.
    pub availability_zone: Option<String>,
    /// The subnet the account's Amazon EC2 store placed it in, when the group placed it in
    /// one.
    pub subnet_id: Option<String>,
    /// The scaling activity that moved it.
    pub activity_id: String,
    /// That activity's `Description`.
    pub description: String,
    /// That activity's `Cause`.
    pub cause: String,
    /// That activity's `StatusMessage`: why a step that did NOT carry through did not, and
    /// `None` for one that did — "an activity that did not fail carries no status message".
    pub status_message: Option<String>,
    /// That activity's terminal `ScalingActivityStatusCode`, which is the `StatusCode` the
    /// event reports.
    ///
    /// The step's OUTCOME decides which detail-type it is published under
    /// ([`StepOutcome`]); which terminal code the activity ends in is the activity's own —
    /// a step the group could not make the attempt for and one the attempt was taken back
    /// from are both unsuccessful and end in different codes
    /// ([`super::BlockedLaunch`]) — so the event carries the code the activity carries and
    /// a read of the same instant cannot disagree with it.
    pub status_code: &'static str,
    /// That activity's `StartTime`.
    pub start_time: SystemTime,
    /// WHEN the step completed: the event's `time`, its `detail.EndTime`, and the instant
    /// from which it may be published.
    pub due: SystemTime,
    /// How many times this event's publication has been ATTEMPTED and did not reach the bus.
    ///
    /// Zero for an event that has not been attempted yet, which is what every step queues
    /// ([`AutoScalingState::record_instance_lifecycle_change`] and the two other doors that
    /// queue one): the count is the publisher's own bookkeeping
    /// ([`AutoScalingState::requeue_unpublished_event`]) and says nothing about the step.
    pub attempts: u8,
    /// The instant the NEXT attempt at publishing it is owed at, for an event whose
    /// publication could not be made, and `None` while none has failed.
    ///
    /// Separate from `due` because the two say different things: `due` is WHEN THE STEP
    /// happened — the event's own `time`, which no retry may move — and this is when this
    /// emulator may try to publish it again.
    pub retry_at: Option<SystemTime>,
}

impl PendingLifecycleEvent {
    /// The `detail-type` this event is published under: the step it reports and how that
    /// step turned out, together.
    #[must_use]
    pub fn detail_type(&self) -> &'static str {
        self.kind.detail_type(self.outcome)
    }

    /// The event of this service's own notification catalog it is published as, read the
    /// same way.
    #[must_use]
    pub fn notification_event(&self) -> &'static str {
        self.kind.notification_event(self.outcome)
    }

    /// The resources the envelope names: everything the event is about — the group, and the
    /// instance that moved where the step had one.
    ///
    /// A step the group set out to take and made no attempt for names no instance (nothing
    /// was ever minted for it), so the envelope names the group alone rather than an ARN
    /// that resolves nowhere.
    #[must_use]
    pub fn resources(&self) -> Vec<String> {
        let mut resources = vec![self.group_arn.clone()];
        if !self.instance_id.is_empty() {
            resources.push(instance_arn(&self.region, &self.instance_id));
        }
        resources
    }

    /// What a batch that could not be delivered is named by in the log: the instance the step
    /// moved, or the group for a step that moved none.
    #[must_use]
    pub fn subject(&self) -> String {
        if self.instance_id.is_empty() {
            self.group_name.clone()
        } else {
            self.instance_id.clone()
        }
    }
}

/// One lifecycle step a group SET OUT to take and did not carry through at all: the terminal
/// scaling activity it records, and the event that reports it.
///
/// The counterpart of [`InstanceLifecycleChange`] for a step that moved no instance into (or
/// out of) service — a launch the group could not place, whichever of the two terminal codes
/// the reason ends it in ([`super::BlockedLaunch`]).
#[derive(Debug, Clone)]
pub struct FailedLifecycleStep<'a> {
    /// Which step the group set out to take.
    pub kind: InstanceLifecycle,
    /// The group it was taking it with.
    pub group_name: &'a str,
    /// That group's ARN, which the event's envelope names it by.
    pub group_arn: &'a str,
    /// The ATTEMPT the step made, where one was made: the instance the account's Amazon EC2
    /// store minted and took back, which the activity's description names
    /// ([`super::GroupLaunchOutcome::unplaced_steps`]). `None` for a step no instance was
    /// ever minted for.
    pub instance_id: Option<&'a str>,
    /// `Activity$Description`: what the step set out to do.
    pub description: String,
    /// `Activity$StatusMessage`: why it did not.
    pub status_message: String,
    /// The terminal `ScalingActivityStatusCode` that reason ends the activity in.
    pub status_code: &'static str,
    /// `Activity$Cause`: what asked for the change the step belonged to.
    pub cause: &'a str,
    /// When the step was taken, which is the whole of the activity's span: a step that moved
    /// nothing ended the instant it was made, so the event it owes is due at once.
    pub at: SystemTime,
}

impl AutoScalingState {
    /// The two ENDS of the move a step of `kind` makes with `instance_id` of `group_name`.
    ///
    /// THE ONE reading of a step's `Origin` and `Destination`, so the event announcing a
    /// hold ([`super::lifecycle_actions`]) and the event reporting the settled step cannot
    /// disagree about which move the instance is on. It is read off the group's OWN state
    /// for that instance — where the instance arrived from
    /// ([`super::StoredInstance::arrived_from`]) and which of the group's two collections it
    /// stands in — rather than off the step's direction alone, because a group draws on its
    /// warm pool as well as on Amazon EC2: a member the group took out of its pool is on the
    /// move from that pool, while one it launched from cold is on the move from Amazon EC2.
    ///
    /// An instance this store no longer holds (one a step has already taken out of the
    /// group's record) names no place, so such a step reports the plain move of its
    /// direction ([`InstanceMove::of_step`]).
    pub(crate) fn instance_move(
        &self,
        group_name: &str,
        instance_id: &str,
        kind: InstanceLifecycle,
    ) -> InstanceMove {
        let Some(group) = self.groups.get(group_name) else {
            return InstanceMove::of_step(kind);
        };
        let standing = group
            .instances
            .iter()
            .map(|instance| (instance, LifecycleEndpoint::AutoScalingGroup))
            .chain(
                group
                    .warm_pool_instances()
                    .iter()
                    .map(|instance| (instance, LifecycleEndpoint::WarmPool)),
            )
            .find(|(instance, _)| instance.instance_id == instance_id);
        match standing {
            Some((instance, standing_in)) => {
                InstanceMove::of_instance(kind, instance.arrived_from, standing_in)
            }
            None => InstanceMove::of_step(kind),
        }
    }

    /// Record the scaling activity ONE lifecycle step of a group produces and queue the
    /// event that reports it.
    ///
    /// THE ONE place a launch or a termination of a group's instance is written down, so
    /// the activity a client reads and the event a bus carries are one fact: the activity
    /// is appended through [`Self::record_activity`] (completing at `change.due`) and the
    /// event is queued for that same instant. Answers the activity's id, which is what a
    /// caller that reports the step further needs.
    ///
    /// `engine` is the shared engine the caller holds: the subnet the event names is the
    /// one the account's own Amazon EC2 store placed the instance in, read from there
    /// rather than guessed from the group's `VPCZoneIdentifier`.
    pub(crate) fn record_instance_lifecycle_change<Eng: Send + Sync + 'static>(
        &mut self,
        engine: &Eng,
        change: &InstanceLifecycleChange<'_>,
    ) -> String {
        let description = change.kind.description(change.instance_id);
        // WHEN the step completes. A step a lifecycle hook is holding the instance at is not
        // a fact at the end of the transient span: the hold is what it is waiting on, so the
        // activity stays in progress and the event stays unpublished until the hold
        // resolves. The hold's own latest deadline stands in until then
        // ([`super::lifecycle_actions`] re-dates both the moment it resolves), so a step is
        // never owed at an instant the hold could still be running at.
        let held = self.held_step_deadline(change);
        let due = held.unwrap_or(change.due);
        let activity_id = self.record_activity(
            engine,
            &super::ActivityRecord {
                group_name: change.group_name,
                group_arn: change.group_arn,
                description: description.clone(),
                cause: change.cause.to_string(),
                start_time: change.start_time,
                completes_at: Some(due),
                // A step a hook is holding the instance at is paused at that hold, which
                // the vocabulary has its own milestone for. Otherwise the milestone is the
                // one the step is at as its activity is written: a launch has placed the
                // instance, so the transition it records is under way, while a termination
                // has only been taken on — the instance is still running — so it is reported
                // as the step it has begun.
                milestone: match (held.is_some(), change.kind) {
                    (true, _) => super::ActivityMilestone::MidLifecycleAction,
                    (false, InstanceLifecycle::Terminated) => super::ActivityMilestone::Begun,
                    (false, InstanceLifecycle::Launched) => super::ActivityMilestone::InProgress,
                },
                // The instance that moved, whose placement the activity reports.
                instance_id: Some(change.instance_id),
            },
        );
        if held.is_some() {
            self.remember_held_step(change, &activity_id);
        }
        let region = self
            .groups
            .get(change.group_name)
            .map(|group| group.region.clone())
            .unwrap_or_else(|| super::DEFAULT_REGION.to_string());
        let availability_zone = self.instance_zone(change.group_name, change.instance_id);
        let subnet_id = super::ec2_instances::subnet_of(engine, change.instance_id);
        // The topics the group is configured to be told about THIS step, read while the
        // group's own record is in hand: a configuration removed later did select the step
        // that happened under it, and a group that is deleted still owes the terminations
        // its delete performed.
        let notification_topics = self
            .groups
            .get(change.group_name)
            .map(|group| {
                group.notification_topics(
                    change
                        .kind
                        .notification_event(StepOutcome::Completed),
                )
            })
            .unwrap_or_default();
        // The two ends of the move this step is making, read off the group's own state for
        // the instance while that state still says where it came from and where it stands.
        let instance_move = self.instance_move(change.group_name, change.instance_id, change.kind);
        self.queue_lifecycle_event(PendingLifecycleEvent {
            kind: change.kind,
            // The step is under way: it is queued as one that is going to complete, and the
            // one place a step that did NOT complete is settled re-marks it
            // ([`Self::settle_held_step`]).
            outcome: StepOutcome::Completed,
            instance_move,
            notification_topics,
            group_name: change.group_name.to_string(),
            group_arn: change.group_arn.to_string(),
            region,
            instance_id: change.instance_id.to_string(),
            availability_zone,
            subnet_id,
            activity_id: activity_id.clone(),
            description,
            cause: change.cause.to_string(),
            // A step that is under way has not failed at anything, so it states no reason.
            status_message: None,
            // And it is going to complete, so the code the activity will end in is the one
            // that outcome gives it; the one place a step that did NOT complete is settled
            // re-marks both ([`Self::settle_held_step`]).
            status_code: StepOutcome::Completed.status_code(),
            start_time: change.start_time,
            due,
            // Nothing has been attempted for it yet.
            attempts: 0,
            retry_at: None,
        });
        activity_id
    }

    /// Record the terminal scaling activity of ONE lifecycle step the group set out to take
    /// and did not carry through, and queue the event that reports it.
    ///
    /// THE ONE place a step that moved nothing is written down, exactly as
    /// [`Self::record_instance_lifecycle_change`] is the one place a step that moved an
    /// instance is: the activity is appended ([`Self::record_failed_activity`]) and the event
    /// reporting it is queued for the same instant, under that step's UNSUCCESSFUL
    /// detail-type ([`StepOutcome::Unsuccessful`]). A step the group set out to take is a
    /// fact about the group either way, so a client watching it through the event stream
    /// learns that the capacity it asked for did not arrive instead of waiting for an event
    /// that never comes.
    ///
    /// Answers the activity's id, which the event names in its `detail.ActivityId`.
    ///
    /// `engine` is the shared engine the caller holds: the subnet the event names is the one
    /// the account's own Amazon EC2 store placed the attempt in, read from there.
    pub(crate) fn record_failed_lifecycle_step<Eng: Send + Sync + 'static>(
        &mut self,
        engine: &Eng,
        step: &FailedLifecycleStep<'_>,
    ) -> String {
        // Where the instance this step was about is: the placement of the instance itself
        // when the group HOLDS it, and otherwise the placement the launch was made for
        // ([`AutoScalingState::group_placement_details`]) — an attempt Amazon EC2 took back
        // before it reached service never became a member of the group, so the group's own
        // configuration is what says where that launch was going, exactly as it does for a
        // launch no attempt was ever minted for.
        let held_instance = step
            .instance_id
            .filter(|instance_id| self.instance_zone(step.group_name, instance_id).is_some());
        let details = match held_instance {
            Some(instance_id) => {
                self.instance_placement_details(engine, step.group_name, instance_id)
            }
            None => self.group_placement_details(engine, step.group_name),
        };
        let activity_id = self.record_failed_activity(
            step.group_name,
            step.group_arn,
            step.description.clone(),
            step.status_message.clone(),
            step.status_code,
            step.cause.to_string(),
            step.at,
            details,
        );
        let region = self
            .groups
            .get(step.group_name)
            .map(|group| group.region.clone())
            .unwrap_or_else(|| super::DEFAULT_REGION.to_string());
        // The topics the group's configurations asked to be told about THIS step, which for a
        // step that did not carry through is the `_ERROR` event of it
        // ([`InstanceLifecycle::notification_event`]).
        let notification_topics = self
            .groups
            .get(step.group_name)
            .map(|group| {
                group.notification_topics(step.kind.notification_event(StepOutcome::Unsuccessful))
            })
            .unwrap_or_default();
        let availability_zone = step
            .instance_id
            .and_then(|instance_id| self.instance_zone(step.group_name, instance_id));
        let subnet_id = step
            .instance_id
            .and_then(|instance_id| super::ec2_instances::subnet_of(engine, instance_id));
        // The ends of the move the step SET OUT to make: an attempt the account took back
        // left no instance in the group to read a place off, so this is the plain move of
        // that direction ([`InstanceMove::of_step`]) unless the group still holds the
        // instance the attempt minted.
        let instance_move = step.instance_id.map_or_else(
            || InstanceMove::of_step(step.kind),
            |instance_id| self.instance_move(step.group_name, instance_id, step.kind),
        );
        self.queue_lifecycle_event(PendingLifecycleEvent {
            kind: step.kind,
            outcome: StepOutcome::Unsuccessful,
            instance_move,
            notification_topics,
            group_name: step.group_name.to_string(),
            group_arn: step.group_arn.to_string(),
            region,
            // The attempt the step made, where one was made at all: a step that minted no
            // instance names none rather than an id that resolves nowhere.
            instance_id: step.instance_id.unwrap_or_default().to_string(),
            availability_zone,
            subnet_id,
            activity_id: activity_id.clone(),
            description: step.description.clone(),
            cause: step.cause.to_string(),
            status_message: Some(step.status_message.clone()),
            status_code: step.status_code,
            start_time: step.at,
            // The step is already over, so the event it owes is due at once.
            due: step.at,
            // Nothing has been attempted for it yet.
            attempts: 0,
            retry_at: None,
        });
        activity_id
    }

    /// Queue one lifecycle event for publication, keeping the queue bounded.
    ///
    /// Public to the crate because a door that terminates a group's instances WITHOUT
    /// recording an activity per instance — a forced delete, whose one activity reports the
    /// whole group — still owes the events those terminations produce.
    pub(crate) fn queue_lifecycle_event(&mut self, event: PendingLifecycleEvent) {
        while self.pending_lifecycle_events.len() >= MAX_PENDING_EVENTS {
            self.pending_lifecycle_events.pop_front();
            ::tracing::warn!(
                "the queue of Auto Scaling instance lifecycle events waiting to be \
                 published to EventBridge is full at {MAX_PENDING_EVENTS}; the oldest event \
                 was dropped"
            );
        }
        self.pending_lifecycle_events.push_back(event);
    }

    /// Queue `event` AGAIN because the publication of it could not be made, owed at the next
    /// attempt's instant — or give up on it, with a log, once its attempts have run out.
    ///
    /// A publication this emulator could not make is still OWED: the event was taken out of
    /// the queue to be published and the request for it failed, so dropping it there is the
    /// one outcome a client cannot recover from — the step happened, the group reports it,
    /// and the envelope reporting it would never reach the rules watching the group, so an
    /// automation waiting on that envelope waits for ever. So it goes back on the queue,
    /// which is what makes the next wake-up of the clock pump try again
    /// ([`drive_lifecycle_clock`]).
    ///
    /// The attempt is owed at `retry_at`, and the attempts are bounded
    /// ([`MAX_PUBLISH_ATTEMPTS`]) so an event nothing can ever publish is not owed for ever.
    /// It is the NEXT DRAIN that makes it — a later wake-up of the clock pump, or a later
    /// door that arms one — and no wake-up is added for it: what this emulator owes itself
    /// must not change when the group's own moves are materialised (see
    /// [`Self::next_clock_due_at`]).
    ///
    /// Nothing about the event itself is rewritten — a retry publishes the step as it
    /// happened, at the `time` it happened — except the topics it has already been announced
    /// to: the group's own notification configurations are told about the step by the drain
    /// that reached them ([`super::sns_notifications`]), whatever the bus answered, so what the
    /// retry owes is the BUS publication alone and no topic can be told twice.
    pub(crate) fn requeue_unpublished_event(
        &mut self,
        mut event: PendingLifecycleEvent,
        retry_at: SystemTime,
    ) {
        event.attempts = event.attempts.saturating_add(1);
        if event.attempts >= MAX_PUBLISH_ATTEMPTS {
            ::tracing::warn!(
                subject = %event.subject(),
                detail_type = event.detail_type(),
                attempts = event.attempts,
                "an Auto Scaling instance lifecycle event could not be published to \
                 EventBridge after every attempt, and is given up on"
            );
            return;
        }
        event.retry_at = Some(retry_at);
        event.notification_topics.clear();
        self.queue_lifecycle_event(event);
    }

    /// Take at most `limit` of the queued events the clock has made due at `now`, oldest
    /// first.
    ///
    /// Taking them out under the lock is what stops two concurrent drains from publishing
    /// one event twice. An event whose step has not completed yet stays queued: the step is
    /// not a fact until its own instant — and so does one whose next publication attempt is
    /// not owed yet ([`Self::requeue_unpublished_event`]).
    fn take_due_lifecycle_events(
        &mut self,
        now: SystemTime,
        limit: usize,
    ) -> Vec<PendingLifecycleEvent> {
        let mut taken = Vec::new();
        let mut kept = VecDeque::with_capacity(self.pending_lifecycle_events.len());
        while let Some(event) = self.pending_lifecycle_events.pop_front() {
            if taken.len() < limit && publication_owed_at(&event, now) {
                taken.push(event);
            } else {
                kept.push_back(event);
            }
        }
        self.pending_lifecycle_events = kept;
        taken
    }

    /// How many events are queued for publication — reporting only, for a reader that has
    /// to tell "nothing moved" from "nothing was published".
    #[must_use]
    pub fn pending_lifecycle_event_count(&self) -> usize {
        self.pending_lifecycle_events.len()
    }

    /// How many publication ATTEMPTS the events still queued have already cost — reporting
    /// only, for a reader that has to tell an event nothing has tried to publish yet from one
    /// whose publication could not be made ([`Self::requeue_unpublished_event`]).
    #[must_use]
    pub fn pending_lifecycle_publication_attempts(&self) -> u32 {
        self.pending_lifecycle_events
            .iter()
            .map(|event| u32::from(event.attempts))
            .sum()
    }

    /// The earliest instant at which this store owes something, if any — the instant the
    /// clock pump waits for.
    ///
    /// Every instant the clock already holds: a queued event's own completion, a capacity
    /// change held for a cooldown, the transient lifecycle state of an instance, and the
    /// next step of a running instance refresh. They are exactly what
    /// [`Self::materialize_due`] retires.
    ///
    /// The next attempt at a publication that could not be made is NOT one of them
    /// ([`Self::requeue_unpublished_event`]): it is work this emulator owes ITSELF rather than
    /// a move of the group, and reporting it here would wake the pump for it — which would
    /// materialise everything else the store owes on that cadence instead of on the
    /// group's own instants. The next drain attempts it.
    #[must_use]
    pub fn next_clock_due_at(&self) -> Option<SystemTime> {
        self.pending_lifecycle_events
            .iter()
            .map(|event| event.due)
            .chain(self.groups.values().flat_map(group_due_instants))
            .chain(
                self.instance_refreshes
                    .iter()
                    .filter_map(|refresh| refresh.next_step_due),
            )
            // And what the holds a group's lifecycle hooks have taken owe: the deadline each
            // one resolves itself at, and the publication of each announcement
            // ([`super::lifecycle_actions`]).
            .chain(self.lifecycle_action_timeouts())
            // And the next minute each collecting group owes CloudWatch
            // ([`super::group_metrics`]): a client watching a group through those series makes
            // no further Auto Scaling call, so a datapoint published only by the next reader
            // would never be published at all.
            .chain(self.group_metric_due_instants())
            // And the span a group whose delete is in progress is waiting out: its record
            // goes away once Amazon EC2 has ended the instances the delete terminated
            // ([`super::group_deletion`]), which is that service's clock rather than a call
            // from anybody.
            .chain(self.deleting_group_due_at(SystemTime::now()))
            .min()
    }

    /// What the clock pump waits for next, or `None` — having RELEASED its claim — when
    /// this store owes nothing more.
    ///
    /// Observing "nothing is owed" and standing down happen in ONE critical section, which
    /// is what makes the hand-over race-free: a write stores its change (and so its due
    /// instant) under this same lock BEFORE it tries to claim the pump, so either this call
    /// sees that instant and the running pump keeps it, or the write's claim finds the flag
    /// already cleared and starts a pump of its own.
    ///
    /// An event the clock has ALREADY made due is owed at `now` rather than at some later
    /// instant, so a queued publication keeps the pump awake on its next wake-up: one pass
    /// publishes at most [`MAX_PUBLISHED_PER_DRAIN`] of them, and the rest are owed another
    /// wake-up rather than the next call.
    pub fn next_lifecycle_due_or_release_pump(
        &mut self,
        now: SystemTime,
        generation: u64,
    ) -> Option<SystemTime> {
        if self
            .pending_lifecycle_events
            .iter()
            .any(|event| publication_owed_at(event, now))
            || self.owes_lifecycle_action_event(now)
            // A group that has just begun collecting owes its first datapoints at once, and
            // has no schedule for the chain above to report yet.
            || self.owes_group_metrics(now)
        {
            return Some(now);
        }
        match self.next_clock_due_at() {
            Some(due) => Some(due),
            None => {
                self.release_lifecycle_clock_pump(generation);
                None
            }
        }
    }

    /// Claim the single clock pump for this store: the claim's GENERATION when the caller
    /// may start one, `None` when one is really running.
    ///
    /// The generation is what makes a release safe: a pump releases its own claim and never
    /// a later pump's (see [`Self::release_lifecycle_clock_pump`]).
    ///
    /// The claim is TAKEN OVER from a pump whose task has already ended while still holding
    /// it. A pump releases its claim itself on the two ends it can see coming — nothing owed,
    /// and the wake-up cap — so a claim still held by a task that is over belongs to a pump
    /// that ended on neither: one wake-up's work panicked, or the task was cancelled. Without
    /// the take-over that claim is held for as long as this store lives, and because the claim
    /// is what stops a second pump from starting, no later call could ever start one again —
    /// so every lifecycle event this store went on to owe would stay queued, unpublished, for
    /// the life of the process.
    ///
    /// A granted claim takes the OLD handle out with it, so the window between this call and
    /// the new handle being installed ([`Self::set_lifecycle_clock_pump`]) holds no handle at
    /// all: a call that reaches this one inside that window sees a held claim and no ended
    /// task, and starts nothing. One pump runs at a time.
    pub fn start_lifecycle_clock_pump(&mut self) -> Option<u64> {
        let ended = self
            .lifecycle_clock_pump
            .as_ref()
            .is_some_and(::tokio::task::JoinHandle::is_finished);
        if self.lifecycle_clock_pump_running && !ended {
            return None;
        }
        if ended && self.lifecycle_clock_pump_running {
            ::tracing::warn!(
                "the Auto Scaling lifecycle clock pump this store holds the claim for has ended \
                 without releasing it; the claim is taken over so the events it owes are still \
                 published"
            );
        }
        // The task this handle names has ended, or has released its claim and is ending, so
        // nothing is lost by dropping it; the abort is what makes that true in the second
        // case as well.
        if let Some(previous) = self.lifecycle_clock_pump.take() {
            previous.abort();
        }
        self.lifecycle_clock_pump_running = true;
        self.lifecycle_clock_pump_generation = self.lifecycle_clock_pump_generation.wrapping_add(1);
        Some(self.lifecycle_clock_pump_generation)
    }

    /// Release the claim `generation` took, and the handle with it — and ONLY that one.
    ///
    /// A pump that ended on the wake-up cap must not clear a claim a pump started since is
    /// holding, or two pumps would run against one store. The claim and the handle are
    /// dropped together, so a released claim never leaves a stale handle behind for the
    /// take-over above to read.
    pub fn release_lifecycle_clock_pump(&mut self, generation: u64) {
        if self.lifecycle_clock_pump_generation == generation {
            self.lifecycle_clock_pump_running = false;
            self.lifecycle_clock_pump = None;
        }
    }

    /// Keep the running pump's task handle, aborting the one it replaces — but only while
    /// `generation` is still the LIVE claim.
    ///
    /// The handle is stored after the task is spawned, and a pump that ran out of work
    /// releases its claim before this runs, so a start call may have claimed and stored its
    /// own pump in between: storing this handle then would abort that LIVE pump and leave
    /// the claim held by nobody. A handle whose claim has moved on belongs to a task that
    /// has already ended, so it is simply dropped. While the claim IS this pump's, the
    /// replaced handle is aborted rather than merely forgotten, which is what guarantees no
    /// earlier pump task runs beside the one holding the claim.
    pub fn set_lifecycle_clock_pump(
        &mut self,
        generation: u64,
        handle: ::tokio::task::JoinHandle<()>,
    ) {
        // A claim that is no longer the current one, or no longer held at all (the task has
        // already run out of work and released it), installs nothing: the handle and the
        // claim are written together, so the store never holds one without the other.
        if self.lifecycle_clock_pump_generation != generation || !self.lifecycle_clock_pump_running
        {
            return;
        }
        if let Some(previous) = self.lifecycle_clock_pump.replace(handle) {
            previous.abort();
        }
    }
}

/// Whether the publication of `event` is owed at `now`: its step has completed, and the next
/// attempt at publishing it is not held for later ([`PendingLifecycleEvent::retry_at`]).
fn publication_owed_at(event: &PendingLifecycleEvent, now: SystemTime) -> bool {
    publication_owed_at_instant(event) <= now
}

/// The instant the publication of `event` is owed at: its step's own completion, or the next
/// attempt's instant for one whose publication could not be made.
fn publication_owed_at_instant(event: &PendingLifecycleEvent) -> SystemTime {
    event.retry_at.unwrap_or(event.due).max(event.due)
}

/// The instants one group's own record is waiting on.
fn group_due_instants(group: &StoredGroup) -> Vec<SystemTime> {
    group
        .pending_capacity
        .as_ref()
        .map(|pending| pending.due)
        .into_iter()
        .chain(
            group
                .instances
                .iter()
                .filter_map(|instance| instance.transition_due),
        )
        .chain(
            // What the group's health check owes each member a failed check has recorded
            // unhealthy, which the same clock makes due ([`super::instance_health`]) — and
            // only where that check will ACT when the instant arrives, through the one
            // reading of it ([`super::instance_health::health_check_action_due_at`]): a debt
            // the check defers (a member parked in `Standby`, one already leaving the group)
            // and one a group that has suspended its `ReplaceUnhealthy` process is not acting
            // on name no instant at which anything happens, so the clock does not wait on
            // them.
            group
                .instances
                .iter()
                .filter_map(|instance| {
                    super::instance_health::health_check_action_due_at(group, instance)
                }),
        )
        .chain(
            // And the next ATTEMPT a group whose last launch Amazon EC2 took back is waiting
            // for ([`StoredGroup::launch_retry_due`]): a group maintains the capacity it is
            // configured for, so that attempt is owed at its own instant whether or not
            // anybody calls — a client watching the group through the event stream makes no
            // further Auto Scaling call, so a retry the next reader performed would never be
            // performed at all. Only a group that still owes a launch names an instant, and
            // only once it has one, so a shortfall nothing is waiting on keeps the clock
            // where it is.
            group
                .owes_launch
                .then_some(group.launch_retry_due)
                .flatten(),
        )
        .chain(
            // The transient states of the instances the group's warm pool holds, which
            // the same clock owes.
            group
                .warm_pool_instances()
                .iter()
                .filter_map(|instance| instance.transition_due),
        )
        .chain(
            // And the preparation of the instances that pool is SHORT of, owed from the
            // instant the change that left it short was made — only where that preparation
            // will ACT when the instant arrives, through the one reading of it
            // ([`StoredGroup::warm_pool_preparation_due_at`]), exactly as the health check
            // above names only the instants it acts on: a pool a client configured and then
            // left alone is brought to its size with no further call from anybody, while one
            // nothing can be launched into names no instant to wait on.
            group.warm_pool_preparation_due_at(),
        )
        .collect()
}

/// The `detail` of an instance lifecycle event: the scaling activity that moved the
/// instance, as the store holds it.
///
/// Every member is read off the queued step, which was itself read off the activity this
/// service recorded, so the event reports the activity a `DescribeScalingActivities` of the
/// same instant reports and never a second, invented copy of it. The activity has reached a
/// terminal state by the instant the event is published — that is what the event reports —
/// so its status is the code the step's own outcome ends it in
/// ([`StepOutcome::status_code`]) and it carries no status message.
///
/// Beside the activity, the detail names the two ENDS of the move the step made — `Origin`
/// and `Destination` — so a consumer branches on the direction (a rule pattern on
/// `detail.Origin`, say) instead of reading the step out of the description. They come from
/// the group's own state for the instance at the instant the step was recorded
/// ([`AutoScalingState::instance_move`]), never from the request.
fn lifecycle_event_detail(event: &PendingLifecycleEvent) -> ::serde_json::Value {
    let mut placement = ::serde_json::Map::new();
    if let Some(zone) = event.availability_zone.as_ref() {
        placement.insert(
            "Availability Zone".to_string(),
            ::serde_json::Value::String(zone.clone()),
        );
    }
    if let Some(subnet_id) = event.subnet_id.as_ref() {
        placement.insert(
            "Subnet ID".to_string(),
            ::serde_json::Value::String(subnet_id.clone()),
        );
    }
    let mut detail = ::serde_json::Map::new();
    detail.insert(
        "StatusCode".to_string(),
        ::serde_json::Value::String(event.status_code.to_string()),
    );
    detail.insert(
        "Description".to_string(),
        ::serde_json::Value::String(event.description.clone()),
    );
    detail.insert(
        "AutoScalingGroupName".to_string(),
        ::serde_json::Value::String(event.group_name.clone()),
    );
    detail.insert(
        "ActivityId".to_string(),
        ::serde_json::Value::String(event.activity_id.clone()),
    );
    detail.insert(
        "Details".to_string(),
        ::serde_json::Value::Object(placement),
    );
    // The request that carried the activity out is the activity itself, which is how the
    // envelope reports it: one id for the activity and for the request behind it.
    detail.insert(
        "RequestId".to_string(),
        ::serde_json::Value::String(event.activity_id.clone()),
    );
    // Why the step did not do what it set out to, for one that did not: the activity's own
    // `StatusMessage`. A step that carried through has nothing to state, which the member
    // reports as the empty text the successful events of this service already carry.
    detail.insert(
        "StatusMessage".to_string(),
        ::serde_json::Value::String(event.status_message.clone().unwrap_or_default()),
    );
    detail.insert(
        "EC2InstanceId".to_string(),
        ::serde_json::Value::String(event.instance_id.clone()),
    );
    detail.insert(
        "StartTime".to_string(),
        ::serde_json::Value::String(super::millisecond_text(event.start_time)),
    );
    detail.insert(
        "EndTime".to_string(),
        ::serde_json::Value::String(super::millisecond_text(event.due)),
    );
    detail.insert(
        "Cause".to_string(),
        ::serde_json::Value::String(event.cause.clone()),
    );
    // Which WAY the instance moved, so a consumer can branch on direction without parsing
    // the description: the two endpoints of the step, as the group's own state named them
    // when it was recorded.
    detail.insert(
        "Origin".to_string(),
        ::serde_json::Value::String(event.instance_move.origin.name().to_string()),
    );
    detail.insert(
        "Destination".to_string(),
        ::serde_json::Value::String(event.instance_move.destination.name().to_string()),
    );
    ::serde_json::Value::Object(detail)
}

/// `at` as the epoch milliseconds the event's `time` carries.
pub(crate) fn epoch_millis(at: SystemTime) -> i64 {
    i64::try_from(
        at.duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or_default()
}

/// The ARN of the Amazon EC2 instance an event is about, which the envelope's `resources`
/// names beside the group's: the event names every resource it is about, which is what a
/// rule filtering on `resources` reads.
pub(crate) fn instance_arn(region: &str, instance_id: &str) -> String {
    ::engine::emulator_arn("ec2", region, &format!("instance/{instance_id}"))
}

/// Publish every lifecycle event this store has made due, and leave none due behind.
///
/// Called with NO lock held: each pass takes its events out in one critical section, so
/// nothing is published twice, and the in-process `PutEvents` and `Publish` calls run
/// outside it. The passes repeat until nothing is due — one pass is capped
/// ([`MAX_PUBLISHED_PER_DRAIN`]) so no single call is unbounded, and the loop is what
/// guarantees the tail of a burst goes out with it. Nothing about the answer an operation
/// gives changes either way.
///
/// An event whose publication could NOT be made goes back on the queue, owed at the next
/// attempt's instant ([`AutoScalingState::requeue_unpublished_event`]): the step happened and
/// the envelope reporting it is still owed to the rules watching the group, so a request that
/// failed is retried by a later drain rather than taken as the end of that event. The group's
/// own notification configurations are told about the step either way, by the drain that
/// reached them.
pub(super) async fn publish_pending<Eng: Send + Sync + 'static>(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    engine: &Eng,
) {
    let Some(state) = super::service_state(engine) else {
        return;
    };
    loop {
        let (due, due_actions) = {
            let mut guard = state.lock();
            let now = SystemTime::now();
            (
                guard.take_due_lifecycle_events(now, MAX_PUBLISHED_PER_DRAIN),
                guard.take_due_lifecycle_action_events(now, MAX_PUBLISHED_PER_DRAIN),
            )
        };
        if due.is_empty() && due_actions.is_empty() {
            return;
        }
        if !due_actions.is_empty() {
            // The holds a group's lifecycle hooks have taken, announced on the same bus by
            // the same drain: a client waiting for a hook's event makes no further call
            // either ([`super::lifecycle_actions`]).
            super::lifecycle_actions::publish(callback, &due_actions).await;
        }
        if due.is_empty() {
            continue;
        }
        let unpublished = publish_batch(callback, &due).await;
        // The same steps, to the topics the group's own notification configurations asked
        // to be told about them: one step is announced once, to the bus and to those topics
        // together — and a step whose publication the bus did not take is still announced to
        // the topics by THIS drain, which is the only report those subscribers get. The
        // re-queued event carries no topic ([`AutoScalingState::requeue_unpublished_event`]),
        // so the attempt that reaches the bus cannot tell them twice.
        let notifications: Vec<super::sns_notifications::PendingNotification> = due
            .iter()
            .flat_map(super::sns_notifications::owed_for_lifecycle_event)
            .collect();
        super::sns_notifications::publish(callback, &notifications).await;
        if unpublished.is_empty() {
            continue;
        }
        // The publications that could not be made are still owed: each goes back on the
        // queue for the next attempt, which the clock pump waits for like everything else
        // this store owes.
        let retry_at = SystemTime::now() + PUBLICATION_RETRY;
        let mut guard = state.lock();
        for (_, event) in due
            .into_iter()
            .enumerate()
            .filter(|(index, _)| unpublished.contains(index))
        {
            guard.requeue_unpublished_event(event, retry_at);
        }
        return;
    }
}

/// One event this service is publishing, reduced to what the publication itself needs.
///
/// THE ONE shape every event of this service reaches the bus as, so the two kinds it
/// publishes — the instance lifecycle steps of this module and the held lifecycle actions of
/// [`super::lifecycle_actions`] — go out through one request loop rather than through two
/// copies of it that can drift apart.
pub(crate) struct OutboundEvent {
    /// The Region the event is published in, which is the Region the group lives in.
    pub region: String,
    /// The `detail-type` it carries.
    pub detail_type: &'static str,
    /// WHEN it happened, which is the event's own `time` rather than the instant the queue
    /// was drained: `PutEventsRequestEntry$Time` is "the time stamp of the event, per
    /// RFC3339. If no time stamp is provided, the time stamp of the PutEvents call is used."
    pub time: SystemTime,
    /// Every resource the event is about, which is what a rule filtering on `resources`
    /// reads.
    pub resources: Vec<String>,
    /// The rendered `detail`.
    pub detail: String,
    /// What a batch that could not be delivered is named by in the log: an event that was
    /// not delivered is otherwise invisible.
    pub subject: String,
}

/// Publish `events` onto the account's default event bus, in `PutEvents` requests of at most
/// [`MAX_PUT_EVENTS_ENTRIES`] entries, each addressed to the Region the event belongs to.
///
/// Answers the INDICES of the events the publication could not be made for, so a caller that
/// still owes them can owe them again ([`AutoScalingState::requeue_unpublished_event`]) —
/// every index is an index into `events`. A failure is logged as well, naming the subjects of
/// the batch that did not reach the bus, and nothing about the answer an operation gives
/// changes either way: an emulator with no EventBridge mounted has nowhere to publish, and a
/// client's call is served regardless.
pub(crate) async fn publish_events(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    events: &[OutboundEvent],
) -> ::std::collections::BTreeSet<usize> {
    let mut unpublished = ::std::collections::BTreeSet::new();
    let mut regions: Vec<&str> = events.iter().map(|event| event.region.as_str()).collect();
    regions.sort_unstable();
    regions.dedup();
    for region in regions {
        let client = ::service_common::eventbridge_client::eventbridge_client(callback, region);
        // Carried with its index, so the answer names the events of the batch that failed
        // rather than their position inside one region's window.
        let of_region: Vec<(usize, &OutboundEvent)> = events
            .iter()
            .enumerate()
            .filter(|(_, event)| event.region == region)
            .collect();
        for window in of_region.chunks(MAX_PUT_EVENTS_ENTRIES) {
            let mut request = client.put_events();
            for (_, event) in window {
                let mut entry = ::aws_sdk_eventbridge::types::PutEventsRequestEntry::builder()
                    .event_bus_name(DEFAULT_EVENT_BUS)
                    .source(EVENT_SOURCE)
                    .detail_type(event.detail_type)
                    .time(::aws_sdk_eventbridge::primitives::DateTime::from_millis(
                        epoch_millis(event.time),
                    ))
                    .detail(&event.detail);
                for resource in &event.resources {
                    entry = entry.resources(resource);
                }
                request = request.entries(entry.build());
            }
            if let Err(error) = request.send().await {
                let withheld: Vec<&str> = window
                    .iter()
                    .map(|(_, event)| event.subject.as_str())
                    .collect();
                ::tracing::warn!(
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    region,
                    subjects = ?withheld,
                    "Auto Scaling events could not be published to EventBridge"
                );
                unpublished.extend(window.iter().map(|(index, _)| *index));
            }
        }
    }
    unpublished
}

/// Publish one pass of the instance lifecycle steps, through the one request loop every
/// event of this service goes out by ([`publish_events`]) — answering the indices into
/// `events` of the ones the publication could not be made for.
async fn publish_batch(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    events: &[PendingLifecycleEvent],
) -> ::std::collections::BTreeSet<usize> {
    let outbound: Vec<OutboundEvent> = events
        .iter()
        .map(|event| OutboundEvent {
            region: event.region.clone(),
            detail_type: event.detail_type(),
            time: event.due,
            // The event names every resource it is about: the group, and the instance that
            // moved where the step moved one ([`PendingLifecycleEvent::resources`]).
            resources: event.resources(),
            detail: lifecycle_event_detail(event).to_string(),
            subject: event.subject(),
        })
        .collect();
    publish_events(callback, &outbound).await
}

/// Publish the lifecycle events the CLOCK owes, as they fall due, with no further call from
/// anybody.
///
/// Amazon EC2 Auto Scaling announces a scale-out and a scale-in as they happen, which is
/// the whole point of the event path: a client that reacts to a group through EventBridge
/// makes no further Auto Scaling call, so an event published only by the next reader would
/// never be published at all. This starts ONE in-process task that waits for the earliest
/// due instant the store holds, materialises what is then due
/// ([`AutoScalingState::materialize_due`], the same call every operation makes) and
/// publishes what that produced, until nothing is owed.
///
/// It does not change WHEN anything happens: `materialize_due` applies only what a stored
/// due instant has already made due, so a caller reading before that instant still sees the
/// transient state, and two reads at the same instant still answer identically. The task
/// waits for the clock so that no request ever has to.
///
/// At most one pump runs per store (the store carries the claim), it is bounded by
/// [`MAX_CLOCK_WAKE_UPS`] wake-ups, and it exits as soon as the store owes nothing. With no
/// async runtime to spawn onto there is no pump, and what the clock owes is materialised by
/// the next operation instead.
pub fn drive_lifecycle_clock<Eng: Send + Sync + 'static>(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    engine: &::std::sync::Arc<Eng>,
) {
    let Some(state) = super::service_state(&**engine) else {
        return;
    };
    // What the transitions of this store owe is also handed over by whoever SERVES the
    // consumer waiting for it — a client watching a group through a queue calls Amazon SQS
    // and nothing else — so this records HOW before it starts a pump of its own
    // ([`super::owed_lifecycle_deliveries`]). The record is what keeps a publication from
    // depending on this one task surviving.
    super::owed_lifecycle_deliveries::record_owed_deliveries(engine);
    // The instances a capacity change LAUNCHED come up on Amazon EC2's own clock, and the guest
    // of each runs the launch template's user data when it does. That is work no later call of
    // either service is needed for, and this service's pass is what launched them, so the clock
    // that brings those guests up is (re)started here beside this one — through the seam the
    // service that OWNS instances publishes for it, with no store guard held.
    ::service_com_amazonaws_ec2_amazonec2::state::drive_guest_boots(&**engine);
    let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
        return;
    };
    let Some(generation) = state.lock().start_lifecycle_clock_pump() else {
        return;
    };
    let callback = ctx.callback().clone();
    let engine = ::std::sync::Arc::clone(engine);
    let pumped = ::engine::ServiceState::clone(&state);
    let handle = runtime.spawn(async move {
        // `true` only if the wake-up cap below is what ended the loop; a pump that ran out
        // of work has already released its claim inside the one critical section that
        // observed it (`next_lifecycle_due_or_release_pump`).
        let mut capped = true;
        for _ in 0..MAX_CLOCK_WAKE_UPS {
            let now = SystemTime::now();
            let Some(due) = state
                .lock()
                .next_lifecycle_due_or_release_pump(now, generation)
            else {
                capped = false;
                break;
            };
            // Every wake-up waits, even for an instant already past: that is what keeps the
            // backstop above from ever costing a CPU-bound spin, and it hands the runtime
            // back between wake-ups.
            let wait = due
                .duration_since(now)
                .unwrap_or_default()
                .clamp(MIN_CLOCK_WAIT, MAX_CLOCK_WAIT);
            ::tokio::time::sleep(wait).await;
            state.lock().materialize_due(&*engine, SystemTime::now());
            // The instances this wake-up launched have guests of their own to bring up, for the
            // reason the start above gives: this pass is what launched them.
            ::service_com_amazonaws_ec2_amazonec2::state::drive_guest_boots(&*engine);
            // The instances this wake-up moved are registered with the load balancers their
            // group is attached to: one brought into service is registered and one the clock
            // retired has left the group, with no further call from anybody. A wake-up can
            // have moved an instance of any group, so every group is settled — one group at
            // a time ([`super::settle_every_group_load_balancers`]). The guard above is a
            // temporary, so none is held here.
            super::settle_every_group_load_balancers(&*engine);
            publish_pending(&callback, &*engine).await;
        }
        if capped {
            // Only THIS pump's claim, so a pump started since is left holding its own.
            state.lock().release_lifecycle_clock_pump(generation);
        }
    });
    // The handle is kept so the pump it replaces is aborted rather than merely forgotten:
    // that is what guarantees no earlier pump task runs beside the one holding the claim.
    // It is stored under THIS pump's generation, so a handle whose claim has moved on
    // (a pump that already stood down and a later start that claimed it) is dropped
    // instead of aborting the live one.
    pumped
        .lock()
        .set_lifecycle_clock_pump(generation, handle);
}
