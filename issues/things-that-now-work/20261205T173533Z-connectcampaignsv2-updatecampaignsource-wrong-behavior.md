Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 431d72cc0e8911bf313ed107390b1b61b6b93bb6

# The crate states two different sets of "terminal" campaign states, and the shared configuration gate follows the smaller one

_Filed: 2026-12-05T17:35:33Z_
_Operation: UpdateCampaignSource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `431d72cc0e8911bf313ed107390b1b61b6b93bb6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The campaign-configuration gate every one of the nine configuration operations refuses through (`crate::state::CampaignState::accepts_configuration_change`, reached via `ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State::configurable_campaign`) is defined as refusing a campaign that "will never run again". The crate classifies `Stopped` BOTH ways and the two classifications cannot both be right:

* The lifecycle rule and its suites state that `Stopped` IS terminal and that stopping "ends the campaign's run for good" — and `CampaignState::after` indeed moves nothing out of `Stopped`, exactly as it moves nothing out of `Completed` or `Failed`.
* The configuration gate's own doc, five lines below `after` in the same `impl CampaignState`, states that "`Completed` and `Failed` are the terminal states — [`Self::after`] moves nothing out of either", and its code excludes only those two. One of the two suites that is meant to be this crate's single statement of a rule (`campaign_configuration_is_one_rule.rs`) then lists `Stopped` among the "non-terminal" values, while the other (`campaign_lifecycle_is_one_rule.rs`) lists it among the terminal ones.

So a campaign whose run the crate itself says is over for good still takes a change of source, schedule, flow association, entry limits, communication limits and communication time (and the matching deletions), on the stated ground that its configuration can still affect something — which the lifecycle rule denies. The claim "[`Self::after`] moves nothing out of either" is also factually wrong about the code it cites as its justification: `after` moves nothing out of `Stopped` either, so "moves nothing out of" does not single out `Completed` and `Failed`.

This is reported as the contradiction it is rather than as a prescription: either the gate's set is wrong (and `Stopped` belongs in it, with the sibling suites' reasons corrected), or the lifecycle rule's and `after`'s statements that `Stopped` is terminal are wrong. As it stands a maintainer extending the gate has two incompatible definitions of "terminal" to read, both pinned by tests.

## Evidence

Side 1 — `Stopped` is terminal, and `after` moves nothing out of it:

services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:1210-1212 (doc of `CampaignState::after`):
    "/// `Initialized`. Nothing moves out of a TERMINAL state, and `Stopped` is one of
     /// them: stopping ends the campaign's run for good, so it is not startable again,
     /// as `Completed` and `Failed` are not."

state.rs:1218-1226 (`after` itself — `Stopped` appears on no left-hand side, so nothing moves out of it):
    "    pub fn after(self, action: CampaignAction) -> Option<Self> {
             match (self, action) {
                 (Self::Initialized | Self::Paused, CampaignAction::Start) => Some(Self::Running),
                 (Self::Running, CampaignAction::Pause) => Some(Self::Paused),
                 (Self::Paused, CampaignAction::Resume) => Some(Self::Running),
                 (Self::Running | Self::Paused, CampaignAction::Stop) => Some(Self::Stopped),
                 _ => None,
             }"

tests/all/campaign_lifecycle.rs:161-163:
    "        // `Stopped` is terminal: stopping ends the run for good, so the campaign is
             // not startable again.
             (CampaignState::Stopped, CampaignAction::Start, None),"

tests/all/campaign_lifecycle_is_one_rule.rs:112-114:
    "/// action is a no-op, and nothing moves out of a terminal state — `Stopped` among
     /// them, since stopping ends the run for good."

Side 2 — `Stopped` is NOT terminal, so it keeps taking configuration changes:

state.rs:1231-1238 (doc of `accepts_configuration_change`):
    "/// `Completed` and `Failed` are the terminal states — [`Self::after`] moves
     /// nothing out of either — so a campaign in one of them will never run again and
     /// its configuration can no longer affect anything; a configuration change is
     /// refused there with `InvalidCampaignStateException`"

state.rs:1242-1244:
    "    pub fn accepts_configuration_change(self) -> bool {
             !matches!(self, Self::Completed | Self::Failed)
         }"

tests/all/campaign_configuration_is_one_rule.rs:232-234 and 251-255:
    "/// Every non-terminal value of the model's `CampaignState` catalog the API can reach:
     /// `Initialized` before any action, and the three a lifecycle call writes."
    "    Configurable {
             state: \"Stopped\",
             window: None,
             setup: &[\"start\", \"stop\"],
         },"

tests/all/campaign_source_update.rs:387-388 and 403 (the per-operation pin of the same classification):
    "/// Which lifecycle states take a change of source: every non-terminal one, and
     /// neither terminal one."
    "        (CampaignState::Stopped, true),"

The gate is consumed by the nine configuration handlers, e.g. src/ops/update_campaign_source.rs:229-265 (`store.configurable_campaign(..)` -> `InvalidCampaignStateException` only on `ConfigurationRejected::NotConfigurable`).

Test coverage of the two sides: tests/all/campaign_lifecycle.rs, tests/all/campaign_lifecycle_is_one_rule.rs (Stopped terminal) vs tests/all/campaign_configuration_is_one_rule.rs, tests/all/campaign_source_update.rs, campaign_schedule_update.rs:439, campaign_flow_association.rs:487, campaign_entry_limits.rs:624, campaign_entry_limits_deletion.rs:380, campaign_communication_limits.rs:580, campaign_communication_limits_deletion.rs:521, campaign_communication_time_update.rs:568, campaign_communication_time_deletion.rs:445 (each asserting `(CampaignState::Stopped, true)`).

## Steps to Reproduce

1. Read `src/state.rs:1201-1226`: `CampaignState::after`'s doc says "Nothing moves out of a TERMINAL state, and `Stopped` is one of them", and its match arms move nothing out of `Stopped`.
2. Read `src/state.rs:1228-1244`, the next item in the same `impl`: its doc says "`Completed` and `Failed` are the terminal states — [`Self::after`] moves nothing out of either", and the code returns `!matches!(self, Self::Completed | Self::Failed)`.
3. Observe the contradiction: by the definition the second doc uses ("`after` moves nothing out of"), `Stopped` is terminal too, so the set the code uses is not the set its own justification names.
4. Read `tests/all/campaign_lifecycle_is_one_rule.rs:112-114` ("nothing moves out of a terminal state — `Stopped` among them") beside `tests/all/campaign_configuration_is_one_rule.rs:232-255` ("Every non-terminal value ... `Initialized` before any action, and the three a lifecycle call writes", with `state: "Stopped"` in that list): the two "is one rule" suites of the same crate classify `Stopped` oppositely.
5. Over the wire: CreateCampaign, StartCampaign, StopCampaign (campaign now `Stopped`), then POST /v2/campaigns/{id}/source — accepted (200) and the new source is stored, even though the crate states this campaign's run has ended for good and the gate exists to refuse exactly that.
