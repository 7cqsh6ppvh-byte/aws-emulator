Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: aac429aa1f785e48f53d540a18cc437e9038b5c9

# ListCampaigns' instance filter resolves only the onboarding half, so it lists the campaigns of an instance CreateCampaign refuses as no campaign target

_Filed: 2026-11-29T19:11:24Z_
_Operation: ListCampaigns | Class: validation_

> _Note: this issue was identified against the code base at commit `aac429aa1f785e48f53d540a18cc437e9038b5c9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A filtered `ListCampaigns` is documented — in the handler's own `@op` header, in the comment above the check, and in the refusal sentence's definition in `crate::state` — as resolving whether the filtered Connect instance is a CAMPAIGN TARGET before listing anything, so that "an instance with no campaigns and one that is no campaign target at all are not answered alike".

But this crate defines "a campaign target" as an instance usable by Campaigns, which takes BOTH halves: one the account's Amazon Connect registry holds, AND one a finished onboarding job has enabled in the request's region. `CreateCampaign` asks both — `crate::state::connect_instance_registry_refusal` first, then `is_onboarded`. The listing asks only the second one: `connect_instance_registry_refusal` appears nowhere in `src/ops/list_campaigns.rs`.

The comment above the listing's check nevertheless claims parity with that gate: "the same one `CreateCampaign`'s gate and `GetConnectInstanceConfig`'s projection read, so the three cannot disagree about which instances those are." They do disagree. Once Amazon Connect's own `DeleteInstance` drops an instance id that this service had already onboarded (the only call that drops one, per the helper's doc), the onboarding record stays in this service's store, so `is_onboarded` still answers true and the filtered listing answers HTTP 200 with that instance's campaign summaries — the very "this instance exists and merely has these campaigns" answer the handler's header says it exists to avoid — while `CreateCampaign` for the same id answers HTTP 404 `ResourceNotFoundException` on the registry half.

No comment, doc or test in the crate states a reason for the listing to be exempt from the half that the definition of "campaign target" it cites is half of. This is not the already-filed gap on the communication-limits operations (20261126T214053Z, scoped to `GetInstanceCommunicationLimits`/`PutInstanceCommunicationLimits` and the usability sentence) nor the one on the config read (20261129T181550Z, scoped to `GetConnectInstanceConfig` and the configuration sentence): this is a different operation, a different refusal sentence (`INSTANCE_NOT_ONBOARDED_MESSAGE`, HTTP 400 `ValidationException`) and a different documented rule (campaign-target resolution before listing).

## Evidence

The listing's own header states the rule in campaign-target terms — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/ops/list_campaigns.rs:9-13:

```
//! A FILTERED listing resolves the Connect instance its `filters.instanceIdFilter`
//! names before listing anything: an instance that is not onboarded to Campaigns in the
//! region the request was signed for is no campaign target, so the call is refused with
//! the modelled `ValidationException` (HTTP 400) rather than answered with an empty
//! page that would read as "this instance has no campaigns".
```

The refusal sentence's own definition says the same, in the same words — src/state.rs:2029-2034:

```
/// Two operations' wire states it: the campaign LISTING, whose instance filter is
/// resolved before anything is listed (so an instance with no campaigns and one that is
/// no campaign target at all are not answered alike, at HTTP 400 under the modelled
/// `ValidationException`), and the removal of an instance's CONFIGURATION, which has
/// nothing to remove for such an instance (at HTTP 404 under the modelled
/// `ResourceNotFoundException`).
```

What "a campaign target" IS, as `CreateCampaign` defines it — src/ops/create_campaign.rs:271-273:

```
        // A campaign target is an instance that is USABLE by Campaigns, which takes
        // both halves of that: one the account's Amazon Connect registry holds, AND one
        // a finished onboarding job has enabled for Campaigns in the request's region.
```

and it asks both halves — src/ops/create_campaign.rs:281-284 calls the registry helper:

```
        match crate::state::connect_instance_registry_refusal(
            &*self.engine,
            &input.connect_instance_id,
        ) {
```

before src/ops/create_campaign.rs:316 asks the other half (`store.is_onboarded(&region, &input.connect_instance_id, ...)`).

The registry half is a shared helper that claims to be the one place it is decided — src/state.rs:2456-2461:

```
/// The one place that half is decided, so the operations that merely require a usable
/// instance cannot disagree about a request they all refuse. The other half — whether
/// a finished onboarding job has enabled the instance for Campaigns in the request's
/// region — is this service's own store's answer
/// ([`ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State::is_onboarded`]),
/// and both refuse with the same text.
```

and only `DeleteInstance` drops an id from it — src/state.rs:2449-2451: "Amazon Connect mints and drops every instance id — `CreateInstance` is the only call that mints one and `DeleteInstance` the only one that drops it".

The listing asks only the onboarding half, while asserting parity with that gate — src/ops/list_campaigns.rs:175-193 is the whole of its resolution:

```
        // A FILTERED listing resolves the instance it filters by BEFORE listing
        // anything: an instance that is not onboarded to Campaigns in this region is no
        // campaign target, so there is no set of its campaigns to report — not even an
        // empty one, which would tell a caller probing for campaigns that the instance
        // is a target and merely has none. The store's own onboarding predicate answers
        // it (`is_onboarded`), the same one `CreateCampaign`'s gate and
        // `GetConnectInstanceConfig`'s projection read, so the three cannot disagree
        // about which instances those are.
        if let Some(wanted) = instance_id.as_deref() {
            if !store.is_onboarded(&region, wanted, ::std::time::SystemTime::now()) {
                return Err(ListCampaignsErrorModeled::ValidationException(
                    ValidationException {
                        message: crate::state::INSTANCE_NOT_ONBOARDED_MESSAGE.to_string(),
```

Test coverage, both sides. The filter suite drives five reasons the filtered instance is not onboarded and none of them is "dropped from the registry after onboarding" — tests/all/campaign_listing_instance_filter.rs:15-18:

```
//! The rows differ along what the rule generalises over: WHY the filtered instance is
//! not onboarded (unknown to Amazon Connect, registered but never onboarded, its
//! onboarding job still in progress, onboarded only through another region's endpoint,
```

its `Setup` enum (tests/all/campaign_listing_instance_filter.rs:69-84) is `Unknown` / `Registered` / `InProgress` / `OnboardedElsewhere` / config-deleted — every one of which already fails the onboarding half, which is why the divergence is invisible today.

The suite that DOES drive the registry-only case (onboard, then drop from the registry) omits the listing from its class — tests/all/connect_instance_registry_gate.rs:99-102:

```
/// The class is every operation that needs a USABLE instance: starting an onboarding
/// job, creating a campaign, and the instance-integration operations. The status and the
/// code are the class's; which sentence each one states is a fact of its own wire, and
/// `instance_refusal_messages.rs` tables all of them.
```

and its rows (tests/all/connect_instance_registry_gate.rs:107-149ff) are `StartInstanceOnboardingJob`, `CreateCampaign`, `PutConnectInstanceIntegration` and `DeleteConnectInstanceIntegration` — `ListCampaigns` is not among them.

## Steps to Reproduce

1. Register a Connect instance through the Amazon Connect emulator (`CreateInstance`) so the account's registry holds `instance-1`.
2. `PUT /v2/connect-instance/instance-1/onboarding` with `{"encryptionConfig": {"enabled": false}}` and wait out `crate::state::ONBOARDING_JOB_DURATION` so the job reaches SUCCEEDED.
3. `PUT /v2/campaigns` with `connectInstanceId=instance-1` and a name: 200, a campaign is minted against the instance.
4. `POST /v2/campaigns-summary` with `{"filters": {"instanceIdFilter": {"value": "instance-1", "operator": "Eq"}}}`: 200 with that campaign in `campaignSummaryList`, as expected while both halves of usability hold.
5. Drop the instance from the registry with Amazon Connect's `DeleteInstance` (the only call that drops an instance id, per src/state.rs:2449-2451).
6. `PUT /v2/campaigns` with `connectInstanceId=instance-1` again: 404 `ResourceNotFoundException` — the registry half refusing, via src/ops/create_campaign.rs:281.
7. Repeat the filtered `POST /v2/campaigns-summary` from step 4: still 200, still listing that instance's campaigns — the same instance, the same documented 'is this a campaign target?' question, the opposite answer from the gate src/ops/list_campaigns.rs:179-182 says it cannot disagree with, and exactly the "this instance has no campaigns / merely has these" reading src/ops/list_campaigns.rs:9-13 says the resolution exists to prevent.
