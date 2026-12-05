Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: b44ff9f76dc880ac28df33bba318ad742bf2db6a

# The onboarding store's region ceiling is answered with the instance-ceiling refusal, naming a ceiling that was not hit

_Filed: 2026-12-04T11:12:00Z_
_Operation: StartInstanceOnboardingJob | Class: error-response_

> _Note: this issue was identified against the code base at commit `b44ff9f76dc880ac28df33bba318ad742bf2db6a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`start_instance_onboarding` collapses TWO different ceilings into one `None`: the per-region instance ceiling (`MAX_ONBOARDED_INSTANCES` = 1_000) and the store-wide region ceiling (`MAX_REGIONS` = 64, enforced by `region_mut`, the one path that gives a region its first record). `StartInstanceOnboardingJob` maps that single `None` to one refusal whose message states the instance ceiling unconditionally, so a request that was refused because the store already holds 64 regions is told "The maximum number of onboarded Connect instances (1000) already exist" while the store may hold as few as 64 instances — a state the store is not in.

The crate contradicts itself here twice over. First, the method's own doc states what `None` means in two places and the two statements disagree: the return-value paragraph says `None` means the region is full of instances, while the body's comment says the region ceiling also returns it. Second, the sibling bounded write of this same crate — `put_instance_integration` — keeps its two ceilings APART for exactly this reason, and its refusal type documents the rule the onboarding path breaks: "the sentence that names the one actually hit — so the refusal never describes a state the store is not in".

The defect is which ceiling the refusal describes, not the value of either ceiling: the fix is to report the two conditions apart (as `IntegrationPutRefused` already does) so the sentence names the ceiling that actually stopped the call, and to make the method's two statements of `None` agree.

## Evidence

The handler states one ceiling for both conditions — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/ops/start_instance_onboarding_job.rs:327-353:

```
        let Some(stored) = store.start_instance_onboarding(
            &region,
            &input.connect_instance_id,
            input.encryption_config,
            failure_code,
            now,
        ) else {
            // The store is bounded: past its ceiling the call is refused rather than
            // growing the process without limit. ...
            return Err(StartInstanceOnboardingJobErrorModeled::ConflictException(
                ConflictException {
                    message: format!(
                        "The maximum number of onboarded Connect instances ({}) already exist",
                        crate::state::MAX_ONBOARDED_INSTANCES
                    ),
```

The store method's two statements of that same `None` disagree — src/state.rs:3689-3690:

```
    /// `None` means the region already holds [`MAX_ONBOARDED_INSTANCES`] instances
    /// and nothing was written.
```

versus src/state.rs:3699-3708:

```
        // Past the region ceiling there is no room for a region's first onboarding
        // record, which the caller answers exactly as it answers a full store.
        let store = self.region_mut(region)?;
        ...
        if store.instance_onboarding.len() >= MAX_ONBOARDED_INSTANCES {
            return None;
        }
```

The region ceiling is a different thing being full, and is 64 rather than 1_000 — src/state.rs:3077-3085:

```
    /// `None` when the region has no records and the store already holds
    /// [`MAX_REGIONS`] regions: the caller chooses the region it signs for, so a new
    /// region is taken only while there is room for one, and a refusal creates
    /// nothing. A region already in the store is always handed back.
    fn region_mut(&mut self, region: &str) -> Option<&mut RegionStore> {
        if !self.regions.contains_key(region) && self.regions.len() >= MAX_REGIONS {
            return None;
        }
```

and src/state.rs:2491 / 2480: `pub const MAX_REGIONS: usize = 64;` / `pub const MAX_ONBOARDED_INSTANCES: usize = 1_000;`.

The rule this path breaks, stated by the sibling bounded write of the same crate — src/state.rs:2929-2932:

```
/// Two ceilings, kept apart because each is a different thing being full, and
/// [`Self::message`] carries the sentence that names the one actually hit — so the
/// refusal never describes a state the store is not in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationPutRefused {
```

Test coverage of this operation's refusals: tests/all/instance_onboarding.rs, tests/all/instance_onboarding_requires_a_connect_instance.rs and tests/all/instance_mutation_audit.rs drive the start call's accepted and refused paths; none drives either ceiling, so neither sentence is pinned.

## Steps to Reproduce

1. Read src/ops/start_instance_onboarding_job.rs:334-353: the single `None` arm answers `ConflictException` worded "The maximum number of onboarded Connect instances ({MAX_ONBOARDED_INSTANCES}) already exist".
2. Read src/state.rs:3689-3690 and then src/state.rs:3699-3701: the first says `None` means the region holds `MAX_ONBOARDED_INSTANCES` instances, the second says the region CEILING (`region_mut`, src/state.rs:3081-3085) returns it too.
3. Sign `PUT /v2/connect-instance/{id}/onboarding` for 64 distinct credential-scope regions, onboarding one registered instance in each (so the store holds 64 regions and 64 instances).
4. Sign the same call for a 65th region: `region_mut` returns `None`, and the response is HTTP 409 "The maximum number of onboarded Connect instances (1000) already exist" although the store holds 64 — the refusal describes a state the store is not in, which src/state.rs:2929-2932 states a refusal of this crate never does.
