Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 651135b49fea19905577d11cbca330c9c55975b3

# GetConnectInstanceConfig resolves the instance on the onboarding half alone, so it disagrees with the two siblings its own refusal class names

_Filed: 2026-11-29T18:15:50Z_
_Operation: GetConnectInstanceConfig | Class: validation_

> _Note: this issue was identified against the code base at commit `651135b49fea19905577d11cbca330c9c55975b3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` defines the "this service holds no Campaigns configuration for that Connect instance" refusal as ONE sentence shared by exactly three operations — `GetConnectInstanceConfig`, `PutConnectInstanceIntegration` and `DeleteConnectInstanceIntegration` — and says in so many words that the three "cannot disagree about an instance this service holds no configuration for".

Two of those three resolve the instance through BOTH halves of being usable by Campaigns: the account's Amazon Connect registry (`crate::state::connect_instance_registry_refusal`, the crate's own helper, which its doc calls "The one place that half is decided") and this service's own onboarding store (`is_onboarded`). `GetConnectInstanceConfig` calls only the second: `connect_instance_registry_refusal` appears nowhere in `src/ops/get_connect_instance_config.rs` (a grep over `src/ops` finds it in exactly five handlers — create_campaign, list_connect_instance_integrations, put_connect_instance_integration, delete_connect_instance_integration, start_instance_onboarding_job).

So once Amazon Connect's own `DeleteInstance` drops an instance id — the only call that drops one, per the helper's doc — the three operations the crate documents as agreeing answer oppositely for the same instance: `PutConnectInstanceIntegration` and `DeleteConnectInstanceIntegration` answer HTTP 404 `ResourceNotFoundException` with `ConnectInstanceConfig not found <id>.`, while `GetConnectInstanceConfig` answers HTTP 200 and projects the stored `InstanceConfig` — the encryption config and the service-linked role of an instance the account no longer holds. The read is the one surface a caller uses to decide whether the instance is set up for Campaigns, so it reports a configuration that every writer hanging off that same configuration refuses to touch.

This is NOT the gap already filed for the two communication-limits operations (20261126T214053Z-connectcampaignsv2-putinstancecommunicationlimits-validation): that issue is scoped to `GetInstanceCommunicationLimits` / `PutInstanceCommunicationLimits` and the USABILITY sentence (`INSTANCE_NOT_FOUND_MESSAGE`); this one is a different operation and the CONFIGURATION sentence (`instance_config_not_found_message`). No comment, doc or test in the crate states a reason for the config READ to be exempt from the half both config WRITERS apply.

## Evidence

The crate names the three operations that share this one refusal and asserts they cannot disagree — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:2203-2209:

```
/// Composed from the request, so the refusal names the instance the caller asked
/// about, as the recorded responses of this class do. The one text shared by every
/// operation whose wire states it — the READ of `/v2/connect-instance/{id}/config`
/// (`GetConnectInstanceConfig`) and the two that write an instance's integrations
/// (`PutConnectInstanceIntegration` and `DeleteConnectInstanceIntegration`), which hang
/// off that same stored configuration — so two of them cannot disagree about an
/// instance this service holds no configuration for.
```

The registry half is a shared helper that claims to be the one place it is decided — src/state.rs:2456-2461:

```
/// The one place that half is decided, so the operations that merely require a usable
/// instance cannot disagree about a request they all refuse. The other half — whether
/// a finished onboarding job has enabled the instance for Campaigns in the request's
/// region — is this service's own store's answer
/// ([`ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State::is_onboarded`]),
/// and both refuse with the same text.
```

The two config WRITERS ask it, and answer the very sentence above on that arm — src/ops/put_connect_instance_integration.rs:244-261:

```
        match crate::state::connect_instance_registry_refusal(
            &*self.engine,
            &input.connect_instance_id,
        ) {
            None => {}
            Some(crate::state::ConnectInstanceRefusal::NoSuchInstance) => {
                ...
                        ResourceNotFoundException {
                            message: crate::state::instance_config_not_found_message(
                                &input.connect_instance_id,
                            ),
```

and src/ops/delete_connect_instance_integration.rs:238-255 is the same block with the same sentence.

The config READ never asks it. src/ops/get_connect_instance_config.rs:161-182 is the whole of its instance resolution — the onboarding half alone:

```
        let region = crate::state::request_region(ctx);
        let store = state.lock();
        // A config exists once the instance's onboarding job has SUCCEEDED, so an
        // instance that was never onboarded and one whose job is still IN_PROGRESS
        // are both "no config" — the same 404 either way. `onboarded_instance` is the
        // same predicate `CreateCampaign`'s gate asks, so the two cannot disagree.
        let config = store
            .onboarded_instance(&region, &input.connect_instance_id, now)
            .map(crate::state::StoredInstanceOnboarding::to_config);
        let Some(config) = config else {
```

Note that this comment claims parity with `CreateCampaign`'s gate, but `CreateCampaign` asks BOTH halves — src/ops/create_campaign.rs:281-284 calls `connect_instance_registry_refusal` before src/ops/create_campaign.rs:316 asks `is_onboarded`.

Test coverage, both sides. The refusal-message suite tables all three operations under the SAME sentence — tests/all/instance_refusal_messages.rs:118-174 gives `GetConnectInstanceConfig` `refusal: Refusal::Config` (line 124), `PutConnectInstanceIntegration` `refusal: Refusal::Config` (line 165) and `DeleteConnectInstanceIntegration` `refusal: Refusal::Config` (line 174), with tests/all/instance_refusal_messages.rs:73 defining that sentence as `format!("ConnectInstanceConfig not found {instance}.")`.

The registry-gate suite, which is the only one that drives the registry-ONLY case (onboarded, then removed from the registry), omits the read — tests/all/connect_instance_registry_gate.rs:99-102:

```
/// The class is every operation that needs a USABLE instance: starting an onboarding
/// job, creating a campaign, and the instance-integration operations. The status and the
/// code are the class's; which sentence each one states is a fact of its own wire, and
/// `instance_refusal_messages.rs` tables all of them.
```

and its rows (tests/all/connect_instance_registry_gate.rs:107 onwards) are StartInstanceOnboardingJob, CreateCampaign and the three integration operations — `GetConnectInstanceConfig` is not among them, which is why the divergence is invisible today: every case the refusal-message suite drives already fails the onboarding half.

## Steps to Reproduce

1. Register a Connect instance through the Amazon Connect emulator (`CreateInstance`) so the account's registry holds `instance-1`.
2. `PUT /v2/connect-instance/instance-1/onboarding` with `{"encryptionConfig": {"enabled": false}}` and wait out `crate::state::ONBOARDING_JOB_DURATION` so the job reaches SUCCEEDED.
3. `GET /v2/connect-instance/instance-1/config` — 200 with the `connectInstanceConfig`, as expected while both halves of usability hold.
4. Drop the instance from the registry with Amazon Connect's `DeleteInstance` (the only call that drops an instance id, per src/state.rs:2449-2451).
5. `PUT /v2/connect-instance/instance-1/integrations` with a well-formed `integrationConfig`: 404 `ResourceNotFoundException`, message `ConnectInstanceConfig not found instance-1.` — the registry half refusing, via put_connect_instance_integration.rs:244.
6. `POST /v2/connect-instance/instance-1/integrations/delete` with a well-formed `integrationIdentifier`: 404 with the same sentence, via delete_connect_instance_integration.rs:238.
7. `GET /v2/connect-instance/instance-1/config`: 200, still projecting the stored `encryptionConfig` and `serviceLinkedRoleArn` — the same instance, the same documented refusal class, the opposite answer from the two operations state.rs:2203-2209 says it cannot disagree with.
