Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 38edd4e365188c5b39c7e4d72b688aa7ec95dc33

# A tag write changes the campaign DescribeCampaign projects but leaves lastModifiedTime behind, which the model defines as the most recent modification to the campaign

_Filed: 2026-11-30T17:20:31Z_
_Operation: TagResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `38edd4e365188c5b39c7e4d72b688aa7ec95dc33`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`Campaign$lastModifiedTime` is documented by the model as "The timestamp of the most recent modification to the campaign or its configuration" — two things, the campaign AND its configuration. The crate narrows that to the campaign's DEFINITION and CONFIGURATION alone and deliberately excludes the tag map, so `TagResource` and `UntagResource` change the campaign record and never move the stamp.

`TagResource` assigns the merged map straight onto the stored record (`campaign.tags = merged`, src/ops/tag_resource.rs:230) and `UntagResource` removes keys from it (src/ops/untag_resource.rs:216-218); neither calls `StoredCampaign::mark_modified`, the crate's single writer of the stamp, whose own doc states the exclusion as a rule: "The campaign's lifecycle state, its tag map and its outbound-request buffers are neither its definition nor its configuration ... so none of their writers comes through here" (src/state.rs:1439-1443).

The exclusion does not hold for tags the way it holds for the other two items that doc lists. The lifecycle state and the outbound-request buffers are projected by NO member of `Campaign` or `CampaignSummary`, so excluding them leaves nothing a reader sees unexplained. `tags` IS a member of the `Campaign` shape, and `to_campaign` projects the tag map and the stamp side by side out of the same record (src/state.rs:1818-1819) — the TagResource handler's own doc says so: "The tags land in the campaign record `ListTagsForResource` / `DescribeCampaign` read back" (src/ops/tag_resource.rs:16-17). So after a successful `TagResource`, `DescribeCampaign` returns a campaign whose `tags` member has demonstrably changed while its `lastModifiedTime` still names an earlier instant — the model's "most recent modification to the campaign" is not the instant reported, and a client that polls `lastModifiedTime` to detect a change to the campaign misses every tag write.

The same gap applies to `UntagResource`, which removes keys from the projected map through the same record and the same missing stamp; both are the one fix.

## Evidence

The model text that itself states what the member carries — `smithy_query(query="doc", shape="Campaign", member="lastModifiedTime")`:

```
"The timestamp of the most recent modification to the campaign or its configuration. Null for campaigns created before this field was introduced."
```

The handler that modifies the campaign without the stamp — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/ops/tag_resource.rs:219-230:

```
        let mut merged = campaign.tags.clone();
        for (key, value) in &input.tags {
            merged.insert(key.clone(), value.clone());
        }
        if let Some(message) = crate::state::tag_count_violation("tags", merged.len()) {
            ...
        }
        campaign.tags = merged;
```

and its sibling — src/ops/untag_resource.rs:213-218:

```
        // Removal is by key: a key the campaign holds goes whatever value it carried, a
        // key it does not hold leaves the map as it was — the operation is idempotent —
        // and a key the request does not name is left alone.
        for key in &input.tag_keys {
            campaign.tags.remove(key);
        }
```

The crate's narrowing of the model's sentence, stated as the rule the two handlers follow — src/state.rs:1433-1446:

```
    /// The ONE writer of [`Self::last_modified_time`], so every operation that changes
    /// what a reader projects stamps the record the same way and no two of them can
    /// disagree about when it was last modified.
...
    /// The campaign's lifecycle state, its tag map and its outbound-request buffers are
    /// neither its definition nor its configuration — the state is what
    /// `GetCampaignState` reports and the tags are written by the tagging operations, and the buffers hold submitted work — so none of their
    /// writers comes through here.
    pub fn mark_modified(&mut self, now: SystemTime) {
        self.last_modified_time = now;
    }
```

That rule contradicts itself for tags, because the tag map IS part of "what a reader projects" — src/state.rs:1818-1819, both members built from the one record:

```
            last_modified_time: self.last_modified_time_for_response(),
            tags: self.tags_for_response(),
```

and the handler's own doc confirms the projection — src/ops/tag_resource.rs:16-17:

```
//! The tags land in the campaign record `ListTagsForResource` / `DescribeCampaign`
//! read back, so there is one tag map per resource.
```

Test coverage: the behaviour is pinned, with the narrowed reason as its stated justification — tests/all/campaign_configuration_is_one_rule.rs:825-832:

```
/// A call that writes nothing about the campaign's definition or configuration leaves
/// its `lastModifiedTime` exactly where it was.
///
/// The rows span what the rule generalises over: a refused configuration change, a
/// removal with nothing left to remove, a rename onto the name the campaign already
/// carries, the reads, the lifecycle moves and the tag writes — the last three being
/// calls that write the campaign's STATE or its TAGS, which are neither its definition
/// nor its configuration.
```

with the `TagResource` and `UntagResource` rows asserted among the "quiet" calls at tests/all/campaign_configuration_is_one_rule.rs:981-994. The model sentence quoted above contradicts that reason: it names "the campaign" beside "its configuration", and the tag map is a member of the `Campaign` shape, where the lifecycle state and the buffers (the other two items the reason groups tags with) are projected by no member at all.

## Steps to Reproduce

1. Onboard a Connect instance (`PUT /v2/connect-instance/{id}/onboarding` with `{"encryptionConfig": {"enabled": false}}`) and wait out `ONBOARDING_JOB_DURATION`.
2. `PUT /v2/campaigns` with that `connectInstanceId`, a `name` and a single-channel `channelSubtypeConfig`; note the returned `id` and `arn`.
3. `GET /v2/campaigns/{id}` and record `campaign.lastModifiedTime` (call it T0) and `campaign.tags`.
4. `POST /v2/tags/{arn}` with `{"tags": {"owner": "stamp"}}` — HTTP 200.
5. `GET /v2/campaigns/{id}` again: `campaign.tags` now carries `owner=stamp`, so the campaign a reader projects has changed, but `campaign.lastModifiedTime` is still T0 — not "the timestamp of the most recent modification to the campaign".
6. `DELETE /v2/tags/{arn}?tagKeys=owner` — HTTP 200; `GET /v2/campaigns/{id}` shows the tag gone and `lastModifiedTime` still T0.
7. Contrast with any definition/configuration writer (e.g. `POST /v2/campaigns/{id}/name` with a new name): `lastModifiedTime` moves past T0, showing the stamp exists and is simply not written by the two operations that also change what `DescribeCampaign` projects.
