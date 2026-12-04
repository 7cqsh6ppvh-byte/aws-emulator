Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: deebf575903a561393c2c15a19645faf56c87937

# DeleteInstanceOnboardingJob resolves the instance on the onboarding half alone, so it removes the onboarding record of an instance every sibling instance mutator refuses at the registry gate

_Filed: 2026-12-04T00:00:19Z_
_Operation: DeleteInstanceOnboardingJob | Class: validation_

> _Note: this issue was identified against the code base at commit `deebf575903a561393c2c15a19645faf56c87937`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::connect_instance_registry_refusal` is documented as "The one place that half is decided, so the operations that merely require a usable instance cannot disagree about a request they all refuse" (src/state.rs:2513-2518), and eight handlers of this crate ask it before touching the store. `DeleteInstanceOnboardingJob` is not one of them: `grep -n 'connect_instance_registry_refusal(' src/ops/*.rs` names create_campaign.rs:309, list_campaigns.rs:185, list_connect_instance_integrations.rs:180, put_connect_instance_integration.rs:245, delete_connect_instance_integration.rs:238, put_instance_communication_limits.rs:229, get_instance_communication_limits.rs:171 and start_instance_onboarding_job.rs:262 — delete_instance_onboarding_job.rs is absent. Its whole instance resolution is the `state.lock().delete_instance_onboarding(..)` call (src/ops/delete_instance_onboarding_job.rs:192-194), which gates on this service's own onboarding store alone (src/state.rs:3693-3702).

That leaves it the only WRITE of its own refusal family that skips the half the family is defined by, and the divergence is observable: once Amazon Connect's `DeleteInstance` has dropped the id — the only call that drops one, per the helper's doc — `StartInstanceOnboardingJob` on that id answers 404 (start_instance_onboarding_job.rs:262-286), `PutConnectInstanceIntegration`, `DeleteConnectInstanceIntegration`, `PutInstanceCommunicationLimits` and `GetInstanceCommunicationLimits` all answer 404 at the registry gate, while `DELETE /v2/connect-instance/{id}/onboarding` answers HTTP 200, removes the record and writes the `"accepted"` audit line for an instance the account no longer holds.

The sibling DELETE on the same instance states the rule this one skips in words: "an id the account's Amazon Connect registry no longer holds has no integrations to delete, however this service's own onboarding store still reads" (delete_connect_instance_integration.rs:233-237) — the same sentence applies verbatim to a job of an instance the registry no longer holds. The operation's own doc also states a purpose the omission makes unreachable: "clearing that record here is what lets the instance be onboarded afresh" (delete_instance_onboarding_job.rs:12-15) — for an id the registry no longer holds, a fresh onboarding is refused at the registry gate, so the 200 clears a record no later call can make use of.

This is NOT the already-open `DeleteConnectInstanceConfig` gap (20261202T043646Z) nor the `GetInstanceOnboardingJobStatus` one (20261203T193436Z): different operation, different refusal sentence (`onboarding_job_not_found_message`) and a different model error set (`InvalidStateException`/`ResourceNotFoundException`). It is, however, the second writer of the very record that issue's operation removes — `store.instance_onboarding.remove(connect_instance_id)` at src/state.rs:3700 and at src/state.rs:3775 — so the two removals of one record disagree about whether the instance has to exist. No comment, doc or test in the crate states a reason for this operation to be exempt: the registry-gate suite simply does not drive it (tests/all/connect_instance_registry_gate.rs:127-131), while the audit suite groups it with the other instance mutators as "a call that is asked to change a Connect instance" (tests/all/instance_mutation_audit.rs:10-15, row at :556).

## Evidence

The shared gate's own claim — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:2513-2518:
```
/// The one place that half is decided, so the operations that merely require a usable
/// instance cannot disagree about a request they all refuse. The other half — whether
/// a finished onboarding job has enabled the instance for Campaigns in the request's
/// region — is this service's own store's answer
/// ([`ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State::is_onboarded`]),
/// and both refuse with the same text.
```

The handler that skips it — src/ops/delete_instance_onboarding_job.rs:187-194 (the whole of its instance resolution; `grep -n connect_instance_registry_refusal src/ops/delete_instance_onboarding_job.rs` → no match):
```
        let now = std::time::SystemTime::now();
        // An onboarding job belongs to the region it was started in, so the delete
        // resolves it in the region this request was signed for and never removes
        // another region's record.
        let region = crate::state::request_region(ctx);
        let outcome = state
            .lock()
            .delete_instance_onboarding(&region, &input.connect_instance_id, now);
```
and the store call it delegates to, which asks this service's own map alone — src/state.rs:3693-3702:
```
        let Some(record) = self.instance_onboarding(region, connect_instance_id) else {
            return DeleteOnboardingOutcome::NoSuchJob;
        };
        if record.status_at(now) != ONBOARDING_STATUS_FAILED {
            return DeleteOnboardingOutcome::NotFailed;
        }
        if let Some(store) = self.regions.get_mut(region) {
            store.instance_onboarding.remove(connect_instance_id);
        }
```

The sibling DELETE on the same instance, which states the rule this one skips — src/ops/delete_connect_instance_integration.rs:233-241:
```
        // An integration belongs to an instance that is USABLE by Campaigns, which
        // takes both halves of that. The registry half first, with no guard of this
        // service's store held (the lock order that read requires): an id the account's
        // Amazon Connect registry no longer holds has no integrations to delete,
        // however this service's own onboarding store still reads.
        match crate::state::connect_instance_registry_refusal(
            &*self.engine,
            &input.connect_instance_id,
        ) {
```

The operation whose resource this job is, refusing the same id it writes nothing for — src/ops/start_instance_onboarding_job.rs:252-261:
```
        // Onboarding configures an EXISTING Amazon Connect instance for Campaigns, so
        // an id the caller's Connect account does not hold names nothing to onboard:
        // the call is refused with the error the model declares for a resource that was
        // not found, and no onboarding record is written — ... The registry is Amazon Connect's own, read
        // through the shared engine by the one helper every operation of this refusal
        // class asks;
```

This handler's own stated purpose, which the omission makes unreachable — src/ops/delete_instance_onboarding_job.rs:12-15:
```
//! A job settles FAILED when the dependency it needs is not one the service can use —
//! the KMS key its encryption config names (see
//! `crate::state::onboarding_encryption_failure`) — so clearing that record here is
//! what lets the instance be onboarded afresh.
```

Test coverage, both sides. The only suite that drives the registry-ONLY state (a record held for an id the registry no longer holds) omits this operation from its class — tests/all/connect_instance_registry_gate.rs:127-131:
```
/// The class is every operation that needs a USABLE instance: starting an onboarding
/// job, creating a campaign, the instance-integration operations, and the two on the
/// instance's communication limits.
```
while the audit suite does count this call as one that changes a Connect instance — tests/all/instance_mutation_audit.rs:10-15 ("a call that is asked to change a Connect instance leaves EXACTLY ONE structured record ...") with its `DeleteInstanceOnboardingJob` rows at tests/all/instance_mutation_audit.rs:343, :354, :365 and :556. tests/all/onboarding_job_deletion.rs drives only instances the registry still holds, which is why the divergence is invisible today.

## Steps to Reproduce

1. Register a Connect instance through the Amazon Connect emulator (`CreateInstance`) so the account's registry holds `instance-1`.
2. Create a KMS key and schedule its deletion (or use any identifier KMS resolves to nothing), then `PUT /v2/connect-instance/instance-1/onboarding` with `{"encryptionConfig": {"enabled": true, "encryptionType": "KMS", "keyArn": "<that key>"}}` so the job settles FAILED (src/state.rs:2536-2564).
3. Wait out `crate::state::ONBOARDING_JOB_DURATION` and confirm `GET /v2/connect-instance/instance-1/onboarding` reports status FAILED.
4. Drop the instance from the registry with Amazon Connect's `DeleteInstance`.
5. `PUT /v2/connect-instance/instance-1/onboarding` (re-onboard) → HTTP 404 `ResourceNotFoundException`, refused at the registry gate (start_instance_onboarding_job.rs:262-286).
6. `GET /v2/connect-instance/instance-1/communication-limits` → HTTP 404 with `INSTANCE_NOT_FOUND_MESSAGE` (get_instance_communication_limits.rs:171).
7. `DELETE /v2/connect-instance/instance-1/onboarding` → HTTP 200: the onboarding record is removed and an `"accepted"` audit line is written for a Connect instance the account no longer holds, from the only instance-changing call in the crate that never reads the registry.
