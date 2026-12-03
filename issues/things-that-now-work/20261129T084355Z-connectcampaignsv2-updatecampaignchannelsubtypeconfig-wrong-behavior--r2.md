Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 51fa3f9efdc1d81bb98a258d424935cd8593612a

# UpdateCampaignChannelSubtypeConfig leaves a campaign configured for no channel at all, the exact record state the sibling removal refuses to create

_Filed: 2026-11-29T08:43:55Z_
_Operation: UpdateCampaignChannelSubtypeConfig | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `51fa3f9efdc1d81bb98a258d424935cd8593612a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states ONE invariant about a campaign's channel-subtype config, in three places, and gives the DeleteCampaignChannelSubtypeConfig refusal its whole reason: "A campaign always keeps at least ONE configured channel subtype, so a removal that would leave it configured for no channel at all is refused ... the record cannot come to hold the empty channel-subtype config that would leave every later read of it describing a campaign that can reach nobody" (src/state.rs:1686-1691; repeated at src/state.rs:2100-2104 and src/state.rs:2734-2737). `clear_channel_subtype_config` enforces it by returning `Err(LastChannelSubtype)` before anything is taken out (src/state.rs:1702-1703), and the handler answers HTTP 400 `ValidationException` with the fixed `LAST_CHANNEL_SUBTYPE_MESSAGE` (src/ops/delete_campaign_channel_subtype_config.rs:245-258).

The OTHER writer of the same member does not apply that check. `UpdateCampaignChannelSubtypeConfig` replaces the whole config with whatever the request carried (src/ops/update_campaign_channel_subtype_config.rs:234-237), and because every member of `ChannelSubtypeConfig` is optional a body of `{"channelSubtypeConfig": {}}` is accepted with 200: `set_channel_subtype_config` normalises it to no member at all (src/state.rs:1596-1598), so the campaign ends up configured for NO channel — precisely the state the removal path refuses to produce, reached in one call instead of being refused. `StoredCampaign::channel_subtypes` then reports `[]` (src/state.rs:1567-1570), so the campaign "can reach nobody": every element of a later `PutOutboundRequestBatch` is failed with `InvalidInput` because no channel matches the campaign's configured set (src/ops/put_outbound_request_batch.rs:289-296).

The two sides are also documented contradictorily, so the crate cannot be read as deciding this deliberately. `set_channel_subtype_config`'s own doc justifies accepting the empty config by claiming it is "the same representation [`Self::clear_channel_subtype_config`] leaves behind when the last block goes, so neither writer of the member can leave a state the other never would" (src/state.rs:1591-1595) — but `clear_channel_subtype_config` never leaves that representation when the last block goes (it refuses), and its own collapse branch is documented as existing "rather than ever being reached" (src/state.rs:1717-1722). The test suite carries the same contradiction: its module doc claims the no-member record is written by "`CreateCampaign`, the member's own update, or the deletion that takes the last block out" (tests/all/campaign_config_configuring_nothing.rs:8-11), while a case doc in the same file states "a campaign always keeps at least one channel subtype, so the removal of the LAST block is refused rather than emptying the config" (tests/all/campaign_config_configuring_nothing.rs:421-424). So the claim the update's acceptance rests on is false, and the two writers of one member do disagree about whether a campaign may come to hold no channel subtype.

## Evidence

The invariant and the refusal that enforces it — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:1686-1691:

```
    /// A campaign always keeps at least ONE configured channel subtype, so a removal
    /// that would leave it configured for no channel at all is refused
    /// ([`Err`]) and NOTHING is written: the record cannot come to hold the empty
    /// channel-subtype config that would leave every later read of it describing a
    /// campaign that can reach nobody. The emptiness test is the one every writer of the
    /// member decides by ([`OptionalMembersOnly`]).
```

enforced at src/state.rs:1700-1704:

```
        // Judged BEFORE anything is taken out, so a refusal leaves the config exactly
        // as it was: the campaign keeps this block when it is the only one it holds.
        if self.channel_subtypes() == [channel_subtype] {
            return Err(LastChannelSubtype);
        }
```

and restated as the refusal's whole reason at src/state.rs:2100-2104 / src/state.rs:2734-2737 (`LastChannelSubtype`: "the block named is the only one the campaign holds, and a campaign always keeps at least one configured channel subtype").

The other writer skips it — src/ops/update_campaign_channel_subtype_config.rs:230-237:

```
        // config. Every member of the config is
        // optional, so the request can carry one configuring no channel at all; the
        // record's one representation of that belongs to the store, which is why the
        // write goes through it rather than assigning the member here.
        campaign.set_channel_subtype_config(
            input.channel_subtype_config,
            ::std::time::SystemTime::now(),
        );
```

and src/state.rs:1591-1598, whose justification names a behaviour `clear_channel_subtype_config` does not have:

```
    /// config holding no channel block at all configures no channel, which the record
    /// carries as no `channelSubtypeConfig` rather than as an empty one — the same
    /// representation [`Self::clear_channel_subtype_config`] leaves behind when the last
    /// block goes, so neither writer of the member can leave a state the other never
    /// would.
    pub fn set_channel_subtype_config(&mut self, config: ChannelSubtypeConfig, now: SystemTime) {
        self.channel_subtype_config = configured(config);
```

The branch that claim refers to is documented as unreachable — src/state.rs:1717-1722:

```
        // The guard above leaves a removal with a channel still configured, so this
        // keeps the one representation of "configured for no channel" the writers of
        // the member share rather than ever being reached.
        if config.holds_no_member() {
            self.channel_subtype_config = None;
        }
```

The consequence for the emptied campaign — src/ops/put_outbound_request_batch.rs:289-296:

```
            if !configured.iter().any(|subtype| subtype == channel_subtype) {
                failed_requests.push(FailedRequest {
                    client_token: Some(request.client_token.clone()),
                    id: None,
                    failure_code: Some("InvalidInput".to_string()),
                });
                continue;
            }
```

Test coverage, both sides and the contradiction between them. The deletion side pins the refusal — tests/all/campaign_channel_subtype_config_deletion.rs:14 ("a campaign always keeps at least ONE configured channel subtype, so a removal ...") with the fixed text asserted at tests/all/campaign_channel_subtype_config_deletion.rs:238-251. The update side asserts 200 for the empty config and no member on the record — tests/all/campaign_config_configuring_nothing.rs:273-278 (the row `("a channel subtype config configuring no channel", channel_subtype_member(...), subtype_config(&[]))`) driven through `update_member(...)` at tests/all/campaign_config_configuring_nothing.rs:351, under a module doc that states the now-false claim at tests/all/campaign_config_configuring_nothing.rs:8-11:

```
//! request can carry a config holding no member at all. The rule under test: such a
//! config configures nothing, so the record carries NO member rather than an empty
//! structure — whichever call wrote it (`CreateCampaign`, the member's own update, or the
//! deletion that takes the last block out), which is what makes
```

while the same file at tests/all/campaign_config_configuring_nothing.rs:421-424 states the opposite about that third writer:

```
//! channel configured: a campaign always keeps at least one channel subtype, so the
//! removal of the LAST block is refused rather than emptying the config (which
//! `campaign_channel_subtype_config_deletion` owns), while an override emptied of its
//! last member is the rule above.
```

## Steps to Reproduce

1. Onboard a Connect instance (`PUT /v2/connect-instance/{id}/onboarding` with `{"encryptionConfig": {"enabled": false}}`) and wait out `ONBOARDING_JOB_DURATION`.
2. `PUT /v2/campaigns` with `connectInstanceId` and a `channelSubtypeConfig` carrying a single `telephony` block (outboundMode `agentless`, `defaultOutboundConfig.connectContactFlowId`); note the campaign id.
3. `DELETE /v2/campaigns/{id}/channel-subtype-config?channelSubtype=TELEPHONY`: HTTP 400 `ValidationException`, message "At least one channel subtype needs to be configured.", and `GET /v2/campaigns/{id}` still shows the telephony block — the invariant of src/state.rs:1686-1691 holding.
4. Now reach the same end state through the sibling writer: `POST /v2/campaigns/{id}/channel-subtype-config` with body `{"channelSubtypeConfig": {}}` — HTTP 200.
5. `GET /v2/campaigns/{id}`: the `channelSubtypeConfig` member is gone, and `POST /v2/campaigns-summary` reports `channelSubtypes: []` for the campaign — it is configured for no channel at all, the state step 3 was refused for.
6. `POST /v2/campaigns/{id}/start`, then `PUT /v2/campaigns/{id}/outbound-requests` with one telephony request: every element comes back in `failedRequests` with `failureCode` `InvalidInput`, so the campaign "can reach nobody" (src/ops/put_outbound_request_batch.rs:289-296) — exactly what the removal's refusal exists to prevent.
