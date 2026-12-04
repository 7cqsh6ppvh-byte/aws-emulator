Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 937b45c346b5e33afdfba3cf183c13affb62373f

# DeleteInstanceOnboardingJob removes the instance's onboarding record but leaves its integrations behind, so a later onboarding resurrects them

_Filed: 2026-12-04T06:19:53Z_
_Operation: DeleteInstanceOnboardingJob | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `937b45c346b5e33afdfba3cf183c13affb62373f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate holds a Connect instance's integrations in a map of their own (`RegionStore::instance_integrations`) that hangs off the instance's onboarding record: the record is what makes the instance "configured", and the crate states once — in `delete_instance_config`'s own documentation — that removing that record takes the integrations with it, "so an instance onboarded again later starts out holding none".

`DeleteConnectInstanceConfig` implements that: it removes BOTH maps' entries for the instance (`instance_onboarding.remove(..)` followed by `instance_integrations.remove(..)`).

`DeleteInstanceOnboardingJob` removes the very same onboarding record — the same `store.instance_onboarding.remove(connect_instance_id)` call — and does not touch `instance_integrations`. After it succeeds the instance has no onboarding record at all (exactly the state `DeleteConnectInstanceConfig` leaves), so a later `StartInstanceOnboardingJob` mints a brand-new record through `StoredInstanceOnboarding::starting`; yet `ListConnectInstanceIntegrations` then reports the integrations stored against the configuration that was deleted. The integrations of a deleted configuration outlive their owner, and the newly onboarded instance does not "start out holding none".

The instance-wide communication limits do not have this problem only because they are a FIELD of the onboarding record (`StoredInstanceOnboarding::communication_limits`) and so go with it; the integrations are the one thing held on the configuration that lives outside that record, and the onboarding-job delete is the one of the two record removals that forgets them. The fix is the line `delete_instance_config` already has.

## Evidence

The rule, stated by the sibling remover of the same record — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:3787-3792:

```
    /// Deleting the configuration takes with it everything held ON that
    /// configuration: the instance's onboarding record (so the instance is no longer
    /// a campaign target and no reader reports a config for it), the instance-wide
    /// communication limits that record carries, and the instance's integrations —
    /// which belong to the configured instance, so an instance onboarded again later
    /// starts out holding none.
```

and again in the module doc — src/state.rs:45-49:

```
//! `DeleteConnectInstanceConfig` is the other end of onboarding: it removes an
//! instance's record from the onboarding store together with everything held on that
//! configuration — its communication limits and its integrations — so the instance is
//! no longer onboarded and no reader reports a configuration for it.
```

The sibling's code, which clears both maps — src/state.rs:3831-3832:

```
        store.instance_onboarding.remove(connect_instance_id);
        store.instance_integrations.remove(connect_instance_id);
```

The path this operation takes, removing the same record and nothing else — src/state.rs:3755-3758 (reached from src/ops/delete_instance_onboarding_job.rs:192-194, `state.lock().delete_instance_onboarding(&region, &input.connect_instance_id, now)`):

```
        if let Some(store) = self.regions.get_mut(region) {
            store.instance_onboarding.remove(connect_instance_id);
        }
        DeleteOnboardingOutcome::Deleted
```

That the integrations are a separate map keyed by instance id, not part of the record — src/state.rs:3020-3029:

```
/// `instance_integrations` is the third: the integrations of each Connect instance,
/// which `PutConnectInstanceIntegration` writes and
/// `ListConnectInstanceIntegrations` projects, so the list reports what the puts
/// stored and nothing else.
#[derive(Debug, Default)]
struct RegionStore {
    campaigns: HashMap<String, StoredCampaign>,
    order: Vec<(u64, String)>,
    instance_onboarding: HashMap<String, StoredInstanceOnboarding>,
    instance_integrations: HashMap<String, Vec<StoredIntegration>>,
}
```

Reachability of a FAILED job on an instance that already holds integrations: `start_instance_onboarding` re-starts the job in place whenever the config differs, writing the new config, the computed `failure_code` and the due instant together — src/state.rs:3702-3706:

```
        if let Some(existing) = store.instance_onboarding.get_mut(connect_instance_id) {
            if !existing.is_on_config(&encryption_config) {
                existing.start_job(encryption_config, failure_code, now);
            }
            return Some(existing.clone());
        }
```

Test coverage: `tests/all/onboarding_job_deletion.rs` pins only the status rule and that a REFUSED delete writes nothing (its header: "a refused delete WRITES NOTHING: `GetInstanceOnboardingJobStatus` reports the same status afterwards, `GetConnectInstanceConfig` still answers", lines 15-17) — grepping that suite for `integration` returns no matches, so nothing pins the surviving integrations as intended. The integration lifecycle suites (`tests/all/connect_instance_integrations.rs`, `tests/all/connect_instance_integration_deletion.rs`) never drive `DeleteInstanceOnboardingJob`.

## Steps to Reproduce

1. Register a Connect instance in the Amazon Connect registry, then `PUT /v2/connect-instance/{id}/onboarding` with `{"encryptionConfig": {"enabled": false}}` and wait out `ONBOARDING_JOB_DURATION` so the job reports `SUCCEEDED`.
2. `PUT /v2/connect-instance/{id}/integrations` with `{"integrationConfig": {"lambda": {"functionArn": "arn:aws:lambda:us-east-1:000000000000:function:f"}}}` — HTTP 200.
3. `GET /v2/connect-instance/{id}/integrations` — the lambda integration is listed.
4. `PUT /v2/connect-instance/{id}/onboarding` again with `{"encryptionConfig": {"enabled": true, "encryptionType": "KMS", "keyArn": "arn:aws:kms:us-east-1:000000000000:key/00000000-0000-0000-0000-000000000000"}}` (a key KMS holds no record of); wait out `ONBOARDING_JOB_DURATION` and confirm `GET /v2/connect-instance/{id}/onboarding` reports `FAILED` with `KMS_KEY_NOT_FOUND`.
5. `DELETE /v2/connect-instance/{id}/onboarding` — HTTP 200; the instance now has no onboarding record at all.
6. `PUT /v2/connect-instance/{id}/onboarding` with `{"encryptionConfig": {"enabled": false}}` and wait out `ONBOARDING_JOB_DURATION`: a brand-new onboarding record, so per state.rs:3790-3792 the instance should "start out holding none".
7. `GET /v2/connect-instance/{id}/integrations` — the lambda integration put against the DELETED configuration is listed again.
8. Contrast: replace step 5 with `DELETE /v2/connect-instance/{id}/config` (no campaigns on the instance), re-onboard, and the same listing is empty — the two removals of the same record disagree.
