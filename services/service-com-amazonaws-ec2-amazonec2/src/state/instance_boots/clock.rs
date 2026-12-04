// SPDX-License-Identifier: CC0-1.0

//! The one in-process CLOCK that brings a launched instance's guest up.
//!
//! A guest BOOT is owed to the clock, not to a call: an instance's operating system starts a
//! moment after the instance starts running, and it RUNS the instance's user data when it does
//! ([`super::super::guest_user_data`]) — a program whose whole point is to act on the account
//! without anybody asking it to. A client that launches an instance and then waits for what its
//! program does — an object it writes, a tag it puts on its own machine, a server it starts —
//! makes no further call of this service, so a boot materialised only by the NEXT reader of this
//! store would never be materialised at all, and every API call that client made would report
//! success while nothing ever ran.
//!
//! So this starts ONE bounded in-process task per store, which waits for the earliest boot the
//! store owes, materialises what is then due ([`super::super::ComAmazonawsEc2Amazonec2State::materialize_due_transitions`],
//! the same call every operation makes) and stands down as soon as nothing is owed.
//!
//! It does not change WHEN anything happens: that call applies only what a stored due instant
//! has already made due, so a caller reading before that instant still sees the instance
//! `pending` with no guest up, and two reads at the same instant still answer identically. The
//! task waits for the clock so that no request ever has to.
//!
//! At most one clock runs per store (the store carries the claim), it is bounded by
//! [`MAX_BOOT_WAKE_UPS`] wake-ups, and every wake-up waits — even for an instant already past —
//! so a boot nothing can retire yet cannot cost a CPU-bound spin. With no async runtime to spawn
//! onto there is no clock, and what the clock owes is materialised by the next operation
//! instead; the router always runs on one.
//!
//! Starting it is also where the stores a guest's own programs CALL are attached to this store
//! ([`super::super::guest_aws_cli::objects`]): the boot runs that program under this store's own
//! guard, with no engine in hand, so what it can reach has to be attached by the paths that make
//! the boot owed — which are exactly the paths that start this clock.

use ::std::time::{Duration, SystemTime};

use super::super::ComAmazonawsEc2Amazonec2State as Ec2State;

/// How many times one clock wakes up before it stands down.
///
/// THE EMULATOR's number: the bound on what one clock can cost this process, far above the one
/// or two wake-ups a launch's own boot needs. A boot still owed when the cap is reached is
/// materialised by the next operation, exactly as it is on an engine with no runtime at all.
pub const MAX_BOOT_WAKE_UPS: usize = 32;

/// The least one wake-up waits, so a boot the clock cannot retire yet — an instance whose own
/// move to `running` is not due — costs a wait rather than a spin.
pub const MIN_BOOT_WAIT: Duration = Duration::from_millis(100);

/// The most one wake-up waits, so a clock that is running at all comes back to a store whose
/// instants have moved since.
pub const MAX_BOOT_WAIT: Duration = Duration::from_secs(5);

/// The claim on this store's guest-boot clock, and the task holding it.
#[derive(Debug, Default)]
pub struct GuestBootClock {
    /// Whether a clock is driving this store's boots.
    running: bool,
    /// Which claim is the current one, so a clock that ended on the wake-up cap cannot release
    /// a claim a later one is holding.
    generation: u64,
    /// The task holding the current claim, kept so the clock it replaces is aborted rather than
    /// merely forgotten.
    clock: Option<::tokio::task::JoinHandle<()>>,
}

/// Materialise what the clock already owes this store's guests, and start the one bounded task
/// that waits for the next boot to fall due.
///
/// Called by the paths that make a boot owed — every operation this service serves, through its
/// front door, and the capacity change of another service that launches an instance of this
/// account — never only by a read: what the task materialises is what the stored instants have
/// already made due, so what a caller sees does not depend on whether anybody called.
///
/// Call it with NO guard of this store held: it takes that guard itself, for the attachment and
/// the claim, and releases it before it returns.
pub fn drive_guest_boots<Eng: Send + Sync + 'static>(engine: &Eng) {
    let Some(state) = super::super::service_state(engine) else {
        return;
    };
    // The stores a guest's own programs call, attached while the engine is in hand (see the
    // module docs). Done whether or not there is a runtime to drive a clock on, because a boot
    // the next operation materialises runs the same program.
    state.lock().attach_guest_object_stores(engine);
    let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
        return;
    };
    let Some(generation) = claim_clock(&mut state.lock()) else {
        return;
    };
    let claimed = ::engine::ServiceState::clone(&state);
    let handle = runtime.spawn(async move {
        // `true` only if the wake-up cap is what ended the loop; a clock that ran out of work has
        // already released its claim inside the one critical section that observed it.
        let mut capped = true;
        for _ in 0..MAX_BOOT_WAKE_UPS {
            let Some(wait) = next_boot_wait_or_release(&mut state.lock(), generation) else {
                capped = false;
                break;
            };
            // Every wake-up waits, even for an instant already past: that is what keeps the
            // backstop above from ever costing a CPU-bound spin, and it hands the runtime back
            // between wake-ups.
            ::tokio::time::sleep(wait).await;
            state.lock().materialize_due_transitions();
        }
        if capped {
            // Only THIS clock's claim, so a clock started since is left holding its own.
            release_clock(&mut state.lock(), generation);
        }
    });
    set_clock(&mut claimed.lock(), generation, handle);
}

/// Claim the single guest-boot clock of this store: the claim's GENERATION when the caller may
/// start one, `None` when one already runs.
fn claim_clock(store: &mut Ec2State) -> Option<u64> {
    if store.guest_boot_clock.running {
        return None;
    }
    store.guest_boot_clock.running = true;
    store.guest_boot_clock.generation = store.guest_boot_clock.generation.wrapping_add(1);
    Some(store.guest_boot_clock.generation)
}

/// Release the claim `generation` took — and ONLY that one, so a clock that ended on the
/// wake-up cap cannot clear a claim a clock started since is holding.
///
/// The task's own handle goes with the claim: a clock that has stood down is finished, so the
/// record holds a handle only while a clock is really driving this store.
fn release_clock(store: &mut Ec2State, generation: u64) {
    if store.guest_boot_clock.generation == generation {
        store.guest_boot_clock.running = false;
        store.guest_boot_clock.clock = None;
    }
}

/// Keep the running clock's task handle, aborting the one it replaces — and only while
/// `generation` is still the CURRENT claim, so a starter whose own task has already stood down
/// installs nothing and aborts nothing.
fn set_clock(store: &mut Ec2State, generation: u64, handle: ::tokio::task::JoinHandle<()>) {
    if store.guest_boot_clock.generation != generation {
        handle.abort();
        return;
    }
    if let Some(previous) = store.guest_boot_clock.clock.replace(handle) {
        previous.abort();
    }
}

/// How long the clock waits before its next pass, or `None` — having RELEASED its claim — when
/// this store owes no guest boot at all.
///
/// Observing "nothing is owed" and standing down happen in ONE critical section, which is what
/// makes the hand-over race-free: a launch holds this same guard to store the instance BEFORE it
/// tries to claim the clock, so either this call sees that instance's owed boot and the running
/// clock keeps it, or the launch's claim finds the flag cleared and starts a clock of its own.
fn next_boot_wait_or_release(store: &mut Ec2State, generation: u64) -> Option<Duration> {
    let now = SystemTime::now();
    let mut soonest: Option<Duration> = None;
    for instance in store.instances.values() {
        // An instance on its way out, or already gone, has no guest to bring up.
        if instance.state.is_terminating() {
            continue;
        }
        let Some(due) = instance.boot_due else {
            continue;
        };
        let wait = due.duration_since(now).unwrap_or_default();
        soonest = Some(soonest.map_or(wait, |held: Duration| held.min(wait)));
    }
    match soonest {
        Some(wait) => Some(wait.clamp(MIN_BOOT_WAIT, MAX_BOOT_WAIT)),
        None => {
            release_clock(store, generation);
            None
        }
    }
}
