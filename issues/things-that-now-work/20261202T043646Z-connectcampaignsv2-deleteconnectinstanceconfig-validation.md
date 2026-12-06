Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 00ad914b78a6054a7e565f266ce720c1d305fdbe

# DeleteConnectInstanceConfig resolves the instance on the onboarding half alone, so the one cascading delete in the crate is the only instance write that skips the Connect-registry gate

_Filed: 2026-12-02T04:36:46Z_
_Operation: DeleteConnectInstanceConfig | Class: validation_

> _Note: this issue was identified against the code base at commit `00ad914b78a6054a7e565f266ce720c1d305fdbe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` defines "this Connect instance is not onboarded to Campaigns" as ONE refusal sentence (`INSTANCE_NOT_ONBOARDED_MESSAGE`) and names exactly two operations whose wire states it: the campaign LISTING and the removal of an instance's CONFIGURATION. The listing resolves the instance through BOTH halves of being usable by Campaigns — the account's Amazon Connect registry (`crate::state::connect_instance_registry_refusal`, whose own doc calls itself "The one place that half is decided") and this service's onboarding store (`is_onboarded`) — and answers that one sentence on either arm. `DeleteConnectInstanceConfig` asks only the second: `connect_instance_registry_refusal` appears nowhere in its handler (a grep over `src/ops` finds it in eight handlers, and this is not one of them); its whole instance resolution is the `delete_instance_config` call, which gates on `onboarded_instance` alone.

So once Amazon Connect's own `DeleteInstance` drops an instance id — the only call that drops one, per the helper's doc — the two operations the crate names as sharing that sentence answer oppositely for the same instance: the filtered `ListCampaigns` answers HTTP 400 `ValidationException` `Instance is not onboarded`, while `DeleteConnectInstanceConfig` answers HTTP 200 and carries the delete out.

It is also the one instance-scoped WRITE in the crate that does not ask the registry: `StartInstanceOnboardingJob`, `PutConnectInstanceIntegration`, `DeleteConnectInstanceIntegration` and `PutInstanceCommunicationLimits` all refuse such an id at the registry gate before touching the store. And this write is the destructive one: with `campaignDeletionPolicy=DELETE_ALL` it removes the onboarding record, the instance's communication limits, every integration of the instance AND every campaign the instance owns (`delete_instance_config` -> `remove_instance_campaigns`) for a Connect instance the account no longer holds.

This is NOT the already-open `GetConnectInstanceConfig` gap (20261129T181550Z-connectcampaignsv2-getconnectinstanceconfig-validation): that issue is scoped to the config READ and the CONFIGURATION sentence (`instance_config_not_found_message`); this is a different operation, a different sentence (`INSTANCE_NOT_ONBOARDED_MESSAGE`) and a different co-sentence sibling (`ListCampaigns`). No comment, doc or test in the crate states a reason for the config REMOVAL to be exempt from the half its co-sentence sibling and every other instance write apply — the registry-gate suite simply does not drive it.

## Evidence

The crate names the two operations that share this refusal sentence and says which rule resolves each — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:2042-2055:

```
/// What this service answers when a request addresses a Connect instance that is not
/// onboarded to Campaigns in the region it was signed for: the instance is reported as
/// not onboarded, which is what a caller has to change before the call means anything.
///
/// Two operations' wire states it: the campaign LISTING, whose instance filter is
/// resolved before anything is listed (so an instance with no campaigns and one that is
/// no campaign target at all are not answered alike, at HTTP 400 under the modelled
/// `ValidationException`), and the removal of an instance's CONFIGURATION, which has
/// nothing to remove for such an instance (at HTTP 404 under the modelled
/// `ResourceNotFoundException`).
...
pub const INSTANCE_NOT_ONBOARDED_MESSAGE: &str = "Instance is not onboarded";
```

The registry half is a shared helper that claims to be the one place it is decided — src/state.rs:2473-2478:

```
/// The one place that half is decided, so the operations that merely require a usable
/// instance cannot disagree about a request they all refuse. The other half — whether
/// a finished onboarding job has enabled the instance for Campaigns in the request's
/// region — is this service's own store's answer
/// ([`ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State::is_onboarded`]),
/// and both refuse with the same text.
```

The co-sentence sibling asks it, and answers that very sentence on the registry arm — src/ops/list_campaigns.rs:184-195:

```
        if let Some(wanted) = instance_id.as_deref() {
            match crate::state::connect_instance_registry_refusal(&*self.engine, wanted) {
                None => {}
                Some(crate::state::ConnectInstanceRefusal::NoSuchInstance) => {
                    return Err(ListCampaignsErrorModeled::ValidationException(
                        ValidationException {
                            message: crate::state::INSTANCE_NOT_ONBOARDED_MESSAGE.to_string(),
```

...and again on the onboarding arm at src/ops/list_campaigns.rs:218-222, so both halves answer alike.

The config REMOVAL never asks it. src/ops/delete_connect_instance_config.rs:241-248 is the whole of its instance resolution:

```
        let now = ::std::time::SystemTime::now();
        let region = crate::state::request_region(ctx);
        let deleted = state.lock().delete_instance_config(
            &region,
            &input.connect_instance_id,
            policy,
            now,
        );
```

and the only arm that can report an absent instance is the onboarding half — src/ops/delete_connect_instance_config.rs:252-271:

```
            crate::state::InstanceConfigDeletion::NotConfigured => {
                // The instance holds no configuration at `now` — the same predicate
                // `GetConnectInstanceConfig` projects through, ...
                        ResourceNotFoundException {
                            message: crate::state::INSTANCE_NOT_ONBOARDED_MESSAGE.to_string(),
```

with src/state.rs:3713-3718 showing that predicate is `onboarded_instance` alone:

```
        if self
            .onboarded_instance(region, connect_instance_id, now)
            .is_none()
        {
            return InstanceConfigDeletion::NotConfigured;
        }
```

The delete it then performs is the cascading one — src/state.rs:3724-3732:

```
        if policy.deletes_campaigns() {
            self.remove_instance_campaigns(region, connect_instance_id);
        }
        ...
        store.instance_onboarding.remove(connect_instance_id);
        store.instance_integrations.remove(connect_instance_id);
```

Every other instance-scoped write asks the registry first: `grep -n 'connect_instance_registry_refusal(' src/ops/*.rs` names create_campaign.rs:283, list_campaigns.rs:185, list_connect_instance_integrations.rs:180, put_connect_instance_integration.rs:245, delete_connect_instance_integration.rs:238, put_instance_communication_limits.rs:229, get_instance_communication_limits.rs:171 and start_instance_onboarding_job.rs:262 — delete_connect_instance_config.rs is absent.

Test coverage, both sides. The registry-gate suite is the only one that drives the registry-ONLY case (onboarded, then removed from the registry), and its class omits this operation — tests/all/connect_instance_registry_gate.rs:127-131:

```
/// The class is every operation that needs a USABLE instance: starting an onboarding
/// job, creating a campaign, the instance-integration operations, and the two on the
/// instance's communication limits. The status and the
/// code are the class's; which sentence each one states is a fact of its own wire, and
/// `instance_refusal_messages.rs` tables all of them.
```

and its rows (tests/all/connect_instance_registry_gate.rs:137-204) are StartInstanceOnboardingJob, CreateCampaign, PutConnectInstanceIntegration, DeleteConnectInstanceIntegration, ListConnectInstanceIntegrations, PutInstanceCommunicationLimits and GetInstanceCommunicationLimits. The config-deletion suite (tests/all/connect_instance_config_deletion.rs) drives only instances whose onboarding half already fails, which is why the divergence is invisible today.

## Steps to Reproduce

1. Register a Connect instance through the Amazon Connect emulator (`CreateInstance`) so the account's registry holds `instance-1`.
2. `PUT /v2/connect-instance/instance-1/onboarding` with `{"encryptionConfig": {"enabled": false}}`, then wait out `crate::state::ONBOARDING_JOB_DURATION` so the job reaches SUCCEEDED.
3. `PUT /v2/campaigns` with `connectInstanceId: "instance-1"` and a minimal `channelSubtypeConfig` — 200, the instance owns a campaign.
4. Drop the instance from the registry with Amazon Connect's `DeleteInstance` (the only call that drops an instance id, per src/state.rs:2466-2467).
5. `POST /v2/campaigns-summary` with `{"filters": {"instanceIdFilter": {"value": "instance-1", "operator": "Eq"}}}` — 400 `ValidationException`, message `Instance is not onboarded` (list_campaigns.rs:190, the registry arm).
6. `PUT /v2/connect-instance/instance-1/integrations` with a well-formed `integrationConfig` — 404 `ResourceNotFoundException` (put_connect_instance_integration.rs:245, the registry arm). Same for `PUT /v2/connect-instance/instance-1/communication-limits`.
7. `DELETE /v2/connect-instance/instance-1/config?campaignDeletionPolicy=DELETE_ALL` — 200. The onboarding record, the instance's communication limits, its integrations and the campaign created in step 3 are all gone, for a Connect instance the account no longer holds, from the one operation state.rs:2046-2051 names as stating the same `Instance is not onboarded` refusal as the listing in step 5.
