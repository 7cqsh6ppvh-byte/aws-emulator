Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 63c00c40f55f6f1d4bfb6f6acf3c90373f49be47

# Restating the same configuration value re-stamps lastModifiedTime, against the crate's own "a write of the value already held leaves the stamp" rule

_Filed: 2026-12-05T21:12:10Z_
_Operation: UpdateCampaignFlowAssociation | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `63c00c40f55f6f1d4bfb6f6acf3c90373f49be47`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`StoredCampaign::last_modified_time` has exactly one writer (`mark_modified`), and the crate states one rule for when it moves: a call that changes nothing a reader projects leaves it where it was. Two of the record's writers implement that rule — `set_tags` returns before stamping when the map is the one already held, and `rename_campaign` returns before stamping when the name is the one already carried — and every removal path (`clear_entry_limits`, `clear_channel_subtype_config`, `clear_communication_time_window`, `clear_communication_limits`) stamps only when something was actually removed.

The seven configuration SETTERS on the same record break that rule: `set_connect_campaign_flow_arn`, `set_source`, `set_schedule`, `set_entry_limits_config`, `set_communication_time_config`, `set_channel_subtype_config` and `set_communication_limits_override` assign the member and call `mark_modified(now)` unconditionally, with no comparison against the value the record already holds. So replaying the identical `UpdateCampaignFlowAssociation` (or the identical source / schedule / entry-limits / communication-time / communication-limits / channel-subtype-config update) leaves the campaign byte-for-byte as it was but moves `Campaign$lastModifiedTime` and `CampaignSummary$lastModifiedTime` forward — two successive `DescribeCampaign` calls around a replay return different documents, and a client that polls `lastModifiedTime` to detect a change to the campaign is told the campaign changed when nothing did.

That is the opposite of what `set_tags`' own doc asserts about its siblings ("the way every other writer of this record treats a write of the value already held"), and of what the `UpdateCampaignFlowAssociation` handler says it is doing ("Writing the same ARN again is the same write, which is what makes the operation idempotent, as the model declares"): the write is the same, but its observable effect is not. The gap is one fix on the record's setters; it is reported against `UpdateCampaignFlowAssociation` because that handler is the one whose own comment states the rule it breaks.

## Evidence

Side 1 — the rule, stated and implemented. services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:1534-1551:

```
    /// Replace this campaign's tag map with `tags`, stamping the record when that
    /// leaves a map differing from the one it found.
...
    /// modification to the campaign and moves the stamp — and writing the map the
    /// campaign already holds changes nothing a reader sees, so it leaves the stamp
    /// exactly as it was, the way every other writer of this record treats a write of
    /// the value already held.
    pub fn set_tags(&mut self, tags: BTreeMap<String, String>, now: SystemTime) {
        if self.tags == tags {
            return;
        }
        self.tags = tags;
        self.mark_modified(now);
```

The same rule on the rename — src/state.rs:3340-3354:

```
    /// Renaming a campaign to the name it already carries is accepted and changes
    /// nothing — the campaign is not in conflict with itself — which is what makes
    /// the rename idempotent.
...
        if stored.name == name {
            return Ok(());
        }
```

and on a removal — src/state.rs:1765-1774:

```
    /// Remove this campaign's entry-limits config, so no reader projects one.
    ///
    /// A campaign that held none is left exactly as it was — nothing at all is written,
    /// the stamp included — which is what makes the removal idempotent, as the model
    /// declares.
    pub fn clear_entry_limits(&mut self, now: SystemTime) {
        if self.entry_limits_config.take().is_some() {
            self.mark_modified(now);
        }
    }
```

Side 2 — "every other writer of this record" does the opposite. src/state.rs:1758-1763:

```
    /// Associate this campaign with the Connect campaign flow `arn` names, replacing
    /// whatever flow it was associated with.
    pub fn set_connect_campaign_flow_arn(&mut self, arn: String, now: SystemTime) {
        self.connect_campaign_flow_arn = Some(arn);
        self.mark_modified(now);
    }
```

and its six siblings in the same `impl StoredCampaign`, each stamping unconditionally: src/state.rs:1700-1703 (`set_channel_subtype_config`), 1712-1719 (`set_communication_limits_override`), 1726-1733 (`set_communication_time_config`), 1736-1739 (`set_entry_limits_config`), 1743-1746 (`set_schedule`), 1753-1756 (`set_source`) — e.g.

```
    pub fn set_entry_limits_config(&mut self, config: EntryLimitsConfig, now: SystemTime) {
        self.entry_limits_config = Some(config);
        self.mark_modified(now);
    }
```

The handler comment the code under it breaks — src/ops/update_campaign_flow_association.rs:238-241:

```
        // The whole of the operation's effect: the campaign is now associated with
        // the flow the request named. Writing the same ARN again is the same write,
        // which is what makes the operation idempotent, as the model declares.
        campaign.set_connect_campaign_flow_arn(input.connect_campaign_flow_arn, now);
```

The stamp is projected beside the configuration out of that one record, so the move is observable — src/state.rs:1922-1923 (`to_campaign`) and 1940 (`to_summary`):

```
            last_modified_time: self.last_modified_time_for_response(),
```

Test coverage: the "writes nothing leaves the stamp" rule is pinned, and its row set covers exactly the two writers that implement it plus the removals — tests/all/campaign_configuration_is_one_rule.rs:826-836 and the "quiet" table at 934-941:

```
/// A call that changes no part of the campaign a reader projects leaves its
/// `lastModifiedTime` exactly where it was.
///
/// The rows span what the rule generalises over: a refused configuration change, a
/// removal with nothing left to remove, a rename onto the name the campaign already
/// carries, the reads and the lifecycle moves ...
```

```
        (
            "a rename onto the name it already carries",
            "POST",
            format!("/v2/campaigns/{id}/name"),
            json!({"name": name}),
            200,
        ),
```

No row restates a configuration value, and the companion suite
`every_writer_of_a_campaign_moves_its_last_modified_stamp` sends a DIFFERENT body per attempt (`&(writer.body)(attempt)`, tests/all/campaign_configuration_is_one_rule.rs:784-791), so nothing pins the current behaviour of a replayed identical update.

## Steps to Reproduce

1. Onboard a Connect instance (`PUT /v2/connect-instance/{id}/onboarding` with `{"encryptionConfig": {"enabled": false}}`) and wait out ONBOARDING_JOB_DURATION.
2. `PUT /v2/campaigns` with that connectInstanceId, a name and a single-channel channelSubtypeConfig; note the returned `id`.
3. `POST /v2/campaigns/{id}/flow` with `{"connectCampaignFlowArn": "<a valid flow ARN>"}` — HTTP 200.
4. `GET /v2/campaigns/{id}` and record `campaign.lastModifiedTime` (T0).
5. Wait ~10 ms (the store keeps a date-time to the millisecond), then replay the IDENTICAL `POST /v2/campaigns/{id}/flow` with the same ARN — HTTP 200.
6. `GET /v2/campaigns/{id}` again: `campaign.connectCampaignFlowArn` is unchanged and nothing else about the campaign differs, but `campaign.lastModifiedTime` is now later than T0 (`ListCampaigns`' summary agrees).
7. Contrast, on the same campaign: `POST /v2/campaigns/{id}/name` with the name it already carries, a second `DELETE /v2/campaigns/{id}/entry-limits` after the first removed the config, and `POST /v2/tags/{arn}` with the tag map it already holds — all answer 200 and all leave lastModifiedTime where it was, which is the rule src/state.rs:1534-1551 states for "every other writer of this record".
8. Repeat step 5 for `/source`, `/schedule`, `/entry-limits`, `/communication-time`, `/communication-limits` and `/channel-subtype-config` with the value the campaign already holds: each moves the stamp the same way.
