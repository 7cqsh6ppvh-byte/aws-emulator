Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 1c972acc9afe55cfc249fdea009b3fa9822153fe

# accepts_configuration_change's doc claims the state gate covers "every campaign-configuration operation" and names UpdateCampaignName as the sole exception, contradicting the model and the two channel-subtype handlers

_Filed: 2026-12-06T00:50:52Z_
_Operation: UpdateCampaignChannelSubtypeConfig | Class: maintainability_

> _Note: this issue was identified against the code base at commit `1c972acc9afe55cfc249fdea009b3fa9822153fe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CampaignState::accepts_configuration_change` is documented in `src/state.rs` as the ONE place the configuration-change rule lives ("Shared by the configuration operations so two of them cannot disagree about which states are still configurable"), and its doc states which operations that rule covers: `InvalidCampaignStateException` is "exactly the error the model declares for every campaign-configuration operation ... and does NOT declare for `UpdateCampaignName`, the one update that is independent of how the campaign runs".

That enumeration is wrong on both halves, and the crate contains its own counterexample:

1. The model declares NO `InvalidCampaignStateException` for `UpdateCampaignChannelSubtypeConfig` or for `DeleteCampaignChannelSubtypeConfig` either — only `ConflictException` and `ResourceNotFoundException` — so `UpdateCampaignName` is not "the one update" it is not declared for; there are three.
2. Both channel-subtype handlers are campaign-configuration operations by the crate's own words (`UpdateCampaignChannelSubtypeConfig`'s header says "unlike the sibling configuration updates") and both deliberately BYPASS the shared gate — they resolve through `campaign_mut` instead of `configurable_campaign`, each citing the very absence the doc denies. So the gate is not shared by "every campaign-configuration operation".
3. The sibling doc on `configurable_campaign` (the gate's only entry point) enumerates the operations correctly — nine of them, omitting both channel-subtype operations — so the two statements of one rule inside `state.rs` disagree with each other.

The CODE is the authoritative side: `tests/all/campaign_configuration_is_one_rule.rs` states the correct rule in its own words and drives the two channel-subtype operations outside `configuration_operations()` for exactly this reason, so they are pinned as not state-gated. The hazard is concrete and the same one the already-fixed `state.rs` refusal-text doc drift had: a later reader who takes line 1235's "every campaign-configuration operation" at face value would route the two channel-subtype handlers through `configurable_campaign` and make them answer an `InvalidCampaignStateException` their model does not declare. The fix is to make the enumeration say what the model and the handlers do; every response and every existing test stays byte-for-byte unchanged.

## Evidence

Doc side — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:1233-1241 (doc of `accepts_configuration_change`, defined at :1242):
```
    /// its configuration can no longer affect anything; a configuration change is
    /// refused there with `InvalidCampaignStateException`, which is exactly the error
    /// the model declares for every campaign-configuration operation
    /// (`UpdateCampaignFlowAssociation`, `UpdateCampaignSource`, …) and does NOT
    /// declare for `UpdateCampaignName`, the one update that is independent of how
    /// the campaign runs. Every non-terminal state takes the change.
    ///
    /// Shared by the configuration operations so two of them cannot disagree about
    /// which states are still configurable.
```

Model side — `smithy_query(query="digest")` over services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/smithy-model/com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2.json:
```
"UpdateCampaignChannelSubtypeConfig": {... "errors": ["ConflictException", "ResourceNotFoundException"], "http": {"method": "POST", "uri": "/v2/campaigns/{id}/channel-subtype-config"} ...}
"DeleteCampaignChannelSubtypeConfig": {... "errors": ["ConflictException", "ResourceNotFoundException"], "http": {"method": "DELETE", "uri": "/v2/campaigns/{id}/channel-subtype-config"} ...}
```
Neither declares `InvalidCampaignStateException`, so `UpdateCampaignName` is not the only update that does not.

Code side 1 — src/ops/update_campaign_channel_subtype_config.rs:28-31 (the handler's own header, calling itself a configuration update):
```
//! The campaign's lifecycle state is not consulted: unlike the sibling configuration
//! updates (`UpdateCampaignCommunicationTime`, `UpdateCampaignCommunicationLimits`),
//! this operation models no `InvalidCampaignStateException`, so the update turns on the
//! campaign existing in this region and on nothing else.
```
and it therefore resolves outside the shared gate — src/ops/update_campaign_channel_subtype_config.rs:239:
```
        let Some(campaign) = store.campaign_mut(&region, &input.id) else {
```

Code side 2 — src/ops/delete_campaign_channel_subtype_config.rs:235-239 and :223:
```
        // The campaign's lifecycle state is not consulted: unlike the sibling
        // deletions (`DeleteCampaignCommunicationTime`,
        // `DeleteCampaignCommunicationLimits`), this operation models no
        // `InvalidCampaignStateException`, so the deletion turns on the campaign
        // existing in this region and on nothing else.
```
```
        let Some(campaign) = store.campaign_mut(&region, &input.id) else {
```

Contradicting doc in the same file — src/state.rs:3423-3426 (doc of `configurable_campaign`, the gate's only caller of `accepts_configuration_change`), which enumerates nine operations and omits both channel-subtype ones:
```
    /// The one place the configuration-change rule of this service lives, so
    /// `UpdateCampaignSource`, `UpdateCampaignSchedule`,
    /// `UpdateCampaignFlowAssociation`, the communication-limits, communication-time
    /// and entry-limits updates and their deletions cannot disagree about it: the id is
```

Test coverage that pins the CODE side (so the fix must be doc-only) — tests/all/campaign_configuration_is_one_rule.rs:596-599:
```
/// Every operation that writes a campaign's definition or its configuration: the eight
/// the configuration rule above covers, the rename, and the two channel-subtype-config
/// operations, whose model declares no `InvalidCampaignStateException` and which are
/// therefore not in [`configuration_operations`].
```
and the same file's header, tests/all/campaign_configuration_is_one_rule.rs:28-30:
```
//! leaves it exactly as it was. `UpdateCampaignName`, the two channel-subtype-config
//! operations and the two tagging operations are writers of the campaign as well, so
//! they are driven here beside the operations the state rule above covers.
```

## Steps to Reproduce

1. Open services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:1233-1241 and read the claim that `InvalidCampaignStateException` is "exactly the error the model declares for every campaign-configuration operation" and is not declared for "`UpdateCampaignName`, the one update".
2. Run smithy_query(query="operation", operation="UpdateCampaignChannelSubtypeConfig,DeleteCampaignChannelSubtypeConfig") against the crate's smithy-model: each declares only ConflictException, ResourceNotFoundException (plus the service-common errors) — no InvalidCampaignStateException. So the claim's "every" and its "the one update" are both false.
3. Read src/ops/update_campaign_channel_subtype_config.rs:28-31 and src/ops/delete_campaign_channel_subtype_config.rs:235-239: both handlers call themselves siblings of the configuration updates/deletions, both state they model no InvalidCampaignStateException, and both therefore resolve through `store.campaign_mut(..)` (lines 239 and 223) rather than the shared `configurable_campaign` gate.
4. Read src/state.rs:3423-3426 beside src/state.rs:1233-1241: the gate's own doc lists the nine operations that share it and omits both channel-subtype operations, so the two statements of one rule in the same file disagree.
5. Run tests/all/campaign_configuration_is_one_rule.rs: it passes and its own comments (lines 28-30, 596-599) state the rule the way the model and the handlers have it, confirming the state.rs sentence is the drifted copy and that correcting it changes no response and no test.
