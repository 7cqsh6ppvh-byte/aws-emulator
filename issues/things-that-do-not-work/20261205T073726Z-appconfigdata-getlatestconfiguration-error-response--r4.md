Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 8a8db093f17b121a42d1b4ba81166bf318628d54

# The chain withdrawal deadline is written from the session clone read BEFORE the control-plane read, so concurrent polls of one chain keep minting a fresh deadline and the ResourceNotFoundException the edit owes never falls due

_Filed: 2026-12-05T07:37:26Z_
_Operation: GetLatestConfiguration | Class: error-response_

> _Note: this issue was identified against the code base at commit `8a8db093f17b121a42d1b4ba81166bf318628d54`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

GetLatestConfiguration reads the session under the store lock in STEP 1, releases that lock to read the AppConfig control plane, and re-takes it in STEP 4 to record the rotation. When the control plane can no longer resolve the session's triple, STEP 4 records the withdrawal deadline by passing `session.withdrawal_due_at` — a field of the STALE clone taken in STEP 1, before the lock was ever released — as the `carried` argument of `withdraw_chain`.

`withdraw_chain` mints a FRESH deadline (`now + WITHDRAWAL_SPAN`) precisely when `carried` is `None`, and its own doc states the invariant this is supposed to preserve: only the FIRST poll of a chain to find the triple withdrawn may mint one, "so polling faster cannot postpone the refusal". Because the decision is made from a value read outside the lock the write happens under, two polls of the same chain whose STEP 1 both ran before either reached STEP 4 each see `withdrawal_due_at == None`, and each therefore mints a fresh deadline and writes it onto EVERY entry of the chain (`write_chain_withdrawal` overwrites, it does not keep the earlier instant). The chain's deadline moves forward by the length of the in-flight window on every such overlap, so a client with two polls continuously in flight — which this crate explicitly supports, since every token a chain minted stays usable for its whole lifetime — pushes the deadline forward indefinitely and the session keeps being served the withdrawn configuration with 200 instead of converging on the modelled `ResourceNotFoundException`.

The fresh value is available at the very place the stale one is used: STEP 4 already calls `state.session(&token)` two lines earlier, under the `&mut` guard it holds, and uses the entry it gets back only for the expiry check — the deadline the chain currently carries is read off that same entry (and `write_chain_withdrawal` keeps it identical on every entry of the chain), so nothing but the stale clone is needed to be correct here.

This is NOT the gap of the open issue 20261202T200843Z (`...getlatestconfiguration-wrong-behavior--r2`): that one is about the STEP 4 lookup answering `Corrupted` instead of `Expired` for a missing entry. Here the entry is present, the poll succeeds, and what is wrong is the instant written into it — the documented 404 for a resource the control plane no longer holds is answered 200 instead.

## Evidence

THE STALE READ — services/service-com-amazonaws-appconfigdata-appconfigdata/src/ops/get_latest_configuration.rs:372-373 and :425-426 take and release the lock:
```
        let session = {
            let state = state.lock();
...
            session
        };
```
then :464-475 read the control plane with no guard held, and :534-543 re-take it:
```
        let next_poll_configuration_token = {
            let mut state = state.lock();
            match state.session(&token) {
                None => return Err(bad_configuration_token("Corrupted")),
                Some(current) => {
                    if let Some(expired) = expiry_refusal(current, now) {
                        return Err(expired);
                    }
                }
            }
```
and :563-571 decide the deadline from the STEP 1 clone rather than from `current`:
```
            next_session.withdrawal_due_at = match resolution {
                Resolution::Live(_) => {
                    state.restore_chain(&session.chain);
                    None
                }
                Resolution::FromBinding(_) => {
                    Some(state.withdraw_chain(&session.chain, session.withdrawal_due_at, now))
                }
            };
```

THE RULE THE CODE BREAKS — src/state.rs:495-498, the doc of the function being called:
```
    /// The instant recorded is `carried` — the deadline the poll found on the session it
    /// answered — and only a poll that finds none, the first of its chain to find the
    /// triple withdrawn, makes a fresh one one [`WITHDRAWAL_SPAN`] out. So polling faster
    /// cannot postpone the refusal.
```
and its body, src/state.rs:499-508, which mints a fresh instant on exactly the `None` the stale clone can wrongly report:
```
    pub fn withdraw_chain(
        &mut self,
        chain: &str,
        carried: Option<SystemTime>,
        now: SystemTime,
    ) -> SystemTime {
        let due = carried.unwrap_or_else(|| withdrawal_deadline(now));
        self.write_chain_withdrawal(chain, Some(due));
        due
    }
```
with the write that clobbers an earlier deadline, src/state.rs:518-525:
```
    fn write_chain_withdrawal(&mut self, chain: &str, due: Option<SystemTime>) {
        for session in self.sessions.values_mut() {
            if session.chain == chain {
                session.withdrawal_due_at = due;
            }
        }
    }
```

THE SAME INVARIANT ASSERTED TWICE MORE IN THIS CRATE — src/state.rs:200-202 (`Session::withdrawal_due_at`):
```
    /// A poll served from the binding carries the deadline it found on, never a fresh one,
    /// so the withdrawal falls due however often the chain is polled
```
and src/state.rs:119-121 (`WITHDRAWAL_SPAN`):
```
/// due ([`Session::withdrawal_due_at`]). The withdrawal is then a transition the CLOCK makes
/// due, so the poll after it is refused whether or not anybody asked in between.
```
and the handler's own header, src/ops/get_latest_configuration.rs:17-18:
```
//! the refusal due, one [`crate::state::WITHDRAWAL_SPAN`] later — a transition the CLOCK
//! makes, so it falls due whether or not anybody polls again
```

TEST COVERAGE — the convergence is pinned only by SEQUENTIAL polls: tests/all/deletion_does_not_break_a_bound_session.rs drives one poll at a time (`AfterRemoval::SessionRefused { resource_type: "Environment" }` etc., rows at :192-223), and tests/all/zz_timing.rs asserts the refusal after the span has elapsed. No test issues two overlapping polls of one chain, so the branch that re-mints the deadline from a stale `None` is unexercised.

## Steps to Reproduce

1. Boot the emulator with AppConfigData and the AppConfig control plane on one shared engine (as tests/all/configuration_session_poll.rs::Emulator does).
2. Through AppConfig: create an application, an environment and a hosted configuration profile, write a hosted configuration version and deploy it until GetDeployment reports COMPLETE.
3. StartConfigurationSession over that triple -> InitialConfigurationToken T1; poll it once to obtain T2, so the chain holds two live token entries.
4. Through AppConfig, DeleteEnvironment (or delete the configuration profile) so the session's triple no longer resolves. From now on every poll takes the `Resolution::FromBinding` branch at src/ops/get_latest_configuration.rs:493-494.
5. Issue GetLatestConfiguration(T1) and GetLatestConfiguration(T2) so that both are in flight at once — each must pass src/ops/get_latest_configuration.rs:372-426 (STEP 1, which clones `withdrawal_due_at`) before either reaches :534 (STEP 4), i.e. while both are inside `crate::state::served_configuration` with no guard of the session store held.
6. Observed: both polls are served 200 from the binding, and both call `withdraw_chain(chain, None, now)` because each cloned `withdrawal_due_at == None`; the later writer's `write_chain_withdrawal` overwrites the earlier deadline on every entry of the chain, so the instant the refusal falls due moves forward instead of staying where the first withdrawn poll put it.
7. Repeat step 5 continuously (always start the next poll before the previous one reaches STEP 4). Observed: the chain's `withdrawal_due_at` keeps advancing and every poll is answered 200 with the withdrawn configuration's bytes, indefinitely.
8. Expected, per src/state.rs:495-498 and src/state.rs:200-202: the deadline the FIRST withdrawn poll recorded stands, so WITHDRAWAL_SPAN after that poll every poll of the chain — whichever of its live tokens is presented — is refused 404 ResourceNotFoundException naming the resource that is gone.
9. Control that must keep passing: the sequential rows of tests/all/deletion_does_not_break_a_bound_session.rs and tests/all/zz_timing.rs, where one poll at a time reads the deadline the previous one wrote and the chain converges on the refusal.
