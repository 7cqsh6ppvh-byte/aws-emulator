Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: f23a69c7a9c288936dda20198234b379a7e4ae0e

# GetInstanceOnboardingJobStatus never reads the Connect registry, although StartInstanceOnboardingJob's own comment names it as a reader the gate keeps honest

_Filed: 2026-12-03T19:34:36Z_
_Operation: GetInstanceOnboardingJobStatus | Class: validation_

> _Note: this issue was identified against the code base at commit `f23a69c7a9c288936dda20198234b379a7e4ae0e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetInstanceOnboardingJobStatus` resolves the instance from this service's onboarding store alone: it calls `store.instance_onboarding(&region, &input.connect_instance_id)` and never asks `crate::state::connect_instance_registry_refusal`. Six sibling operations of this crate do ask it on every call — including `GetInstanceCommunicationLimits`, which is a pure read of the SAME stored record (`StoredInstanceOnboarding`) and reads the registry before projecting its `communication_limits` member.

The crate justifies the omission with a claim that is false in its own code. `StartInstanceOnboardingJob` states that refusing an unregistered id at onboarding time "is what keeps every reader of that record (`GetInstanceOnboardingJobStatus`, `GetConnectInstanceConfig`, `CreateCampaign`'s gate) reporting only on instances the account really has". It does not: the registry is Amazon Connect's own store, reached live through the shared engine, and the crate's own suite exercises exactly the case where the two halves disagree — a finished onboarding record for an id the registry does not hold. In that state `GetInstanceOnboardingJobStatus` answers HTTP 200 with `status: SUCCEEDED` for an instance the account does not have, while `GetInstanceCommunicationLimits` on the same record answers 404.

(The same root cause on `GetConnectInstanceConfig` and `DeleteConnectInstanceConfig` is already filed separately; this is the third reader of that record, and the one the quoted comment names by hand.)

## Evidence

The claim, in this crate:

services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/ops/start_instance_onboarding_job.rs:252-258
```
// Onboarding configures an EXISTING Amazon Connect instance for Campaigns, so
// an id the caller's Connect account does not hold names nothing to onboard:
// the call is refused with the error the model declares for a resource that was
// not found, and no onboarding record is written — which is what keeps every
// reader of that record (`GetInstanceOnboardingJobStatus`,
// `GetConnectInstanceConfig`, `CreateCampaign`'s gate) reporting only on
// instances the account really has.
```

The code under it — the named reader, with no registry read anywhere in the file:

services/.../src/ops/get_instance_onboarding_job_status.rs:163-178
```
        let store = state.lock();
        let Some(stored) = store.instance_onboarding(&region, &input.connect_instance_id) else {
            ... onboarding_job_not_found_message ...
        };

        Ok(GetInstanceOnboardingJobStatusOutput {
            connect_instance_onboarding_job_status: Some(stored.to_job_status(now)),
        })
```
(`grep -n connect_instance_registry_refusal src/ops/get_instance_onboarding_job_status.rs` → no match.)

The sibling read of the SAME record that does apply the check:

services/.../src/ops/get_instance_communication_limits.rs:166-174
```
        // Reporting the limits takes an instance that is USABLE by Campaigns, the same
        // two halves the write of the same member asks. The registry half first, ...
        match crate::state::connect_instance_registry_refusal(
            &*self.engine,
            &input.connect_instance_id,
        ) {
```
and both read the identical record: state.rs:2315-2320 documents `StoredInstanceOnboarding::communication_limits` as living on the onboarding record that `GetInstanceOnboardingJobStatus` reports the status of.

That the two halves really can disagree, from the crate's own suite:

services/.../tests/all/connect_instance_registry_gate.rs:456-460
```
async fn an_onboarding_record_alone_does_not_make_an_instance_usable() {
    // The other way the halves can disagree: this service holds a FINISHED onboarding
    // record for an id the account's registry never held at all. The registry owns
    // whether the instance exists, so every operation of the class refuses it.
```
and that suite's class table (lines 132-204) lists StartInstanceOnboardingJob, CreateCampaign, PutConnectInstanceIntegration, DeleteConnectInstanceIntegration, ListConnectInstanceIntegrations, PutInstanceCommunicationLimits and GetInstanceCommunicationLimits — `GetInstanceOnboardingJobStatus` is absent, so nothing pins its answer in that state.

## Steps to Reproduce

1. Register a Connect instance in the Amazon Connect registry (Connect `CreateInstance`) and onboard it: PUT /v2/connect-instance/{id}/onboarding with {"encryptionConfig":{"enabled":false}}.
2. Poll GET /v2/connect-instance/{id}/onboarding until it reports status SUCCEEDED.
3. Delete the instance from the Amazon Connect registry (Connect `DeleteInstance`), leaving this service's onboarding record in place — the state tests/all/connect_instance_registry_gate.rs::an_onboarding_record_alone_does_not_make_an_instance_usable constructs.
4. GET /v2/connect-instance/{id}/communication-limits → HTTP 404 with INSTANCE_NOT_FOUND_MESSAGE, because that handler re-reads the registry (get_instance_communication_limits.rs:171).
5. GET /v2/connect-instance/{id}/onboarding → HTTP 200 reporting connectInstanceOnboardingJobStatus.status = SUCCEEDED for an instance the account no longer holds, contradicting start_instance_onboarding_job.rs:255-258.
