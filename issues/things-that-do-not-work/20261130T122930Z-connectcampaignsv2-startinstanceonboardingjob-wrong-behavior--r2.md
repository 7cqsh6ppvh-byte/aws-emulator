Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 01fac2ba01941daa85c43971fdd2de46d0ed7fc6

# A repeat StartInstanceOnboardingJob overwrites the stored encryptionConfig but discards the failure code the handler just computed for it, so the record pairs one call's key with another call's outcome

_Filed: 2026-11-30T12:29:30Z_
_Operation: StartInstanceOnboardingJob | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `01fac2ba01941daa85c43971fdd2de46d0ed7fc6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`StartInstanceOnboardingJob`'s handler resolves the KMS key the request's `encryptionConfig` names on EVERY call — including a repeat call for an instance that already has an onboarding record — and hands the resulting `InstanceOnboardingJobFailureCode` to the store. For an instance that already has a record, `ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State::start_instance_onboarding` replaces that record's `encryption_config` with the one the repeat call carried and RETURNS without touching `failure_code` (or `settles_at`): the freshly computed `failure_code` argument is silently dropped on that branch.

The result is a record whose encryption config and whose onboarding outcome come from two different calls, which contradicts the field's own documentation in the same file (`"exactly as the call that started the job supplied it"`). It is wire-observable in both directions:

* Onboard an instance with `{"enabled": false}` (service key) so the job settles `SUCCEEDED`, then repeat the call with `{"enabled": true, "encryptionType": "KMS", "keyArn": <an ARN KMS holds no key under>}`. The handler computes `KMS_KEY_NOT_FOUND` for that config at start_instance_onboarding_job.rs:313 and the store throws it away, so `GetInstanceOnboardingJobStatus` still answers `SUCCEEDED` with no `failureCode` and `GetConnectInstanceConfig` answers HTTP 200 publishing an `encryptionConfig` naming a key the service itself just determined it cannot encrypt with.
* Conversely, a record that settled `FAILED` with `KMS_KEY_NOT_FOUND` and is then retried with a key KMS really holds takes the good key into the record and stays `FAILED` carrying a code attributable to a key the record no longer names.

The store's own comment admits half of this ("does not re-run the job's dependency check either — and takes the request's encryption config"), which is exactly the gap: it takes the new config while keeping the old config's verdict. This is NOT the already-fixed StartInstanceOnboardingJob issue 20261028T224733Z (server-fault refusal paths leaving no audit record) — nothing here is about the audit trail.

## Evidence

The handler computes the outcome from THIS request's config on every call, and says so — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/ops/start_instance_onboarding_job.rs:308-325:

```
        // What the job will settle on, decided HERE: the onboarding puts the instance's
        // campaign data on the key the config names, so the job that does it either
        // finds a key it can use or ends on the failure code of the one it was given.
        // KMS's store is read before this service's own is locked, so no two store
        // guards are ever held at once.
        let failure_code = crate::state::onboarding_encryption_failure(
            &*self.engine,
            &region,
            &input.encryption_config,
        );
        let mut store = state.lock();
        let Some(stored) = store.start_instance_onboarding(
            &region,
            &input.connect_instance_id,
            input.encryption_config,
            failure_code,
            now,
        ) else {
```

The store drops that `failure_code` for an existing record while taking the new config — src/state.rs:3586-3590:

```
        let store = self.region_mut(region)?;
        if let Some(existing) = store.instance_onboarding.get_mut(connect_instance_id) {
            existing.encryption_config = encryption_config;
            return Some(existing.clone());
        }
```

The other side of the inconsistency, in the same file. The record's `encryption_config` is documented as the STARTING call's — src/state.rs:2240-2242:

```
    /// What the instance's campaign data is encrypted with, exactly as the call
    /// that started the job supplied it.
    pub encryption_config: EncryptionConfig,
```

and its `failure_code` is documented as the verdict on exactly that config — src/state.rs:2246-2257:

```
    /// The `InstanceOnboardingJobFailureCode` this job settles on, or `None` for a job
    /// that settles `SUCCEEDED`.
    ///
    /// It is what makes a record's job a FAILED one: [`Self::status_at`] reports that
    /// status exactly while this member is set and the job has settled, and
    /// [`Self::to_job_status`] reports the code beside it, so a job's status and its
    /// failure code cannot disagree. The call that STARTS the job decides it — that is
    /// when the service resolves the dependencies the onboarding needs (see
    /// [`onboarding_encryption_failure`]) — so the outcome a reader reports is the
    /// outcome of the job that ran and not of whatever those dependencies look like
    /// when somebody happens to poll.
```

After the repeat the record violates the first of those two sentences: `encryption_config` is the LAST call's, `failure_code`/`settles_at` the first call's. `GetConnectInstanceConfig` projects the new config verbatim — src/state.rs:2328-2334 (`to_config` → `encryption_config: self.encryption_config.clone()`) — while `GetInstanceOnboardingJobStatus` reports the old verdict — src/state.rs:2311-2320 (`to_job_status` reads `self.failure_code`).

The dependency check the repeat bypasses is the crate's own helper and is purely a read of KMS's store, so the repeat path is skipping a helper the crate already calls on the same line — src/state.rs:2508-2521:

```
pub fn onboarding_encryption_failure<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    encryption_config: &EncryptionConfig,
) -> Option<String> {
```

Test coverage. `tests/all/instance_onboarding.rs:239-284` (`repeating_the_start_call_keeps_the_job_and_takes_the_new_config`) pins the repeat: `"repeating the call must not restart the job"` (line 263) and `"What it does take is the config it carried: the call is the instance's config."` (line 266). That suite is built with `router_with_engine()` — no KMS mounted — and `onboarding_encryption_failure` documents `"None when KMS's store cannot be read at all"` (src/state.rs:2501-2503), so no row there ever exercises a repeat whose new key resolves differently from the first. The suite that DOES mount KMS, `tests/all/onboarding_job_failure.rs` (`router_with_kms`, lines 23-25 and 37), only ever starts a job once per instance: its documented recovery path is `"it is the one status DeleteInstanceOnboardingJob clears: the delete answers an empty HTTP 200, the record is gone, and the instance can be onboarded afresh"` (lines 18-21). So neither suite covers a repeat start over a resolvable key store, which is why the mismatch is invisible today.

## Steps to Reproduce

1. Mount AWS KMS beside this service on the one engine, as `tests/all/onboarding_job_failure.rs::router_with_kms` does.
2. Register a Connect instance in the account's Amazon Connect registry so `StartInstanceOnboardingJob` resolves it (`register_connect_instance("us-east-1", "instance-1")`).
3. `PUT /v2/connect-instance/instance-1/onboarding` with `{"encryptionConfig": {"enabled": false}}` and wait out `crate::state::ONBOARDING_JOB_DURATION`.
4. `GET /v2/connect-instance/instance-1/onboarding` — `SUCCEEDED`, as expected (the service's own key always resolves).
5. `PUT /v2/connect-instance/instance-1/onboarding` again with `{"encryptionConfig": {"enabled": true, "encryptionType": "KMS", "keyArn": "arn:aws:kms:us-east-1:000000000000:key/11111111-2222-3333-4444-555555555555"}}` — an ARN KMS holds no key under. The handler computes `KMS_KEY_NOT_FOUND` at src/ops/start_instance_onboarding_job.rs:313; src/state.rs:3587-3590 drops it.
6. `GET /v2/connect-instance/instance-1/onboarding` — still `SUCCEEDED` with no `failureCode`, for a config whose key the service just failed to resolve.
7. `GET /v2/connect-instance/instance-1/config` — HTTP 200 publishing `encryptionConfig` with that nonexistent `keyArn` as the instance's Campaigns configuration.
8. Mirror case: start a job with a `keyArn` KMS holds no key under so it settles `FAILED`/`KMS_KEY_NOT_FOUND`; mint a usable symmetric-encryption key with KMS's `CreateKey` and repeat the start with that key's ARN. `GET /v2/connect-instance/{id}/onboarding` still reports `FAILED` with `KMS_KEY_NOT_FOUND`, while the record now holds the usable key.
