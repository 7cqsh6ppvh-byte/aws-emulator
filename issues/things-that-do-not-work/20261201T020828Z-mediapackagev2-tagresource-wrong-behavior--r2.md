Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 928c908147818a329e7aa23591c4ad1b58902e70

# Tagging a harvest job stamps ModifiedAt with `now`, which a later clock-due transition then rewinds to an earlier instant

_Filed: 2026-12-01T02:08:28Z_
_Operation: TagResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `928c908147818a329e7aa23591c4ad1b58902e70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A harvest job is a taggable resource (`TagTarget`/`TaggedResource::HarvestJob`), and `TagResource`/`UntagResource` commit the tag write with the instant the request arrived. The clock-due `QUEUED -> IN_PROGRESS` transition, by contrast, commits with the instant the transition FELL DUE — `in_progress_at`, which for a job whose scheduled window has already begun is `created_at + 3s`. `HarvestJobRecord::commit` assigns `self.modified_at = at` unconditionally, with no ordering against the stamp already stored, so the two writers can run in an order that moves `ModifiedAt` BACKWARDS.

Concretely: create a harvest job at t0 (ModifiedAt = t0, version 1); call `TagResource` on the job's ARN at t0+10s with no intervening `GetHarvestJob`/`ListHarvestJobs` (ModifiedAt = t0+10s, version 2); then call `GetHarvestJob`. `GetHarvestJob` settles the clock first, `materialise_due_transitions` sees the job still `QUEUED` and commits with `in_progress_at` = t0+3s — so the read reports ModifiedAt = t0+3s, EARLIER than the tag write that is already in the record, while the version counter has gone on to 3. The record of when the job was actually last modified (the tag write) is lost, and a client that compares `ModifiedAt` across two reads sees the resource's modification instant travel back in time.

The same backward stamp is reachable through `record_harvest_outcome`, which also commits with a past instant (`due_at`). The defect is the missing monotonicity on `commit`'s stamp, not the choice to stamp the due instant: a job whose stored `ModifiedAt` is already later than the instant falling due should keep the later stamp.

## Evidence

The unconditional assignment — services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state.rs:1626-1631:
```
    /// Commit a change. See [`ChannelGroup::commit`].
    pub fn commit(&mut self, at: ::aws_smithy_types::DateTime) {
        self.version = self.version.saturating_add(1);
        self.modified_at = at;
        self.recompute_etag();
    }
```

The clock-due writer stamps a PAST instant — src/state.rs:1694-1700:
```
    pub fn materialise_due_transitions(&mut self, at: ::aws_smithy_types::DateTime) {
        let in_progress_at = self.in_progress_at;
        if self.status == HARVEST_JOB_QUEUED && at.as_secs_f64() >= in_progress_at.as_secs_f64() {
            self.status = HARVEST_JOB_IN_PROGRESS.to_string();
            self.commit(in_progress_at);
        }
    }
```
and that instant is only `created_at + 3s` for a window that has begun — src/state.rs:1558 `const HARVEST_JOB_TRANSITION_MILLIS: i64 = 3_000;` with src/state.rs:1712-1717 `harvest_job_in_progress_at(created_at, start_time) = later_instant(after_harvest_job_span(created_at), start_time)`.

The tag writer stamps `now` into the SAME field — src/ops/tag_resource.rs:221 `let at = crate::state::now();` and src/ops/tag_resource.rs:240 `let tagged = store.with_tags_mut(&region, &target, at, |tags| {`, reaching src/state.rs:842-859:
```
            TaggedResource::HarvestJob {
                channel,
                endpoint,
                job,
                ..
            } => {
                ...
                let before = job.configuration_fingerprint();
                mutate(&mut job.tags);
                job.commit_if_changed(&before, at);
                true
            }
```
and the tags ARE part of the fingerprint, so the tag write really does commit: src/state.rs:1099-1105 scrubs only `version`, `etag` and `modified_at` before `scrubbed_fingerprint(&own, &tags)`.

The contract the crate states for a commit — src/state.rs:1003-1004: "Commit a change: bump the version, stamp `at` on `ModifiedAt`, re-derive the tag." Nothing in the crate makes that stamp monotonic, and `HarvestJob$ModifiedAt` is modelled as "The date and time when the harvest job was last modified." (smithy_query shape=HarvestJob).

Neither `TagResource` nor `UntagResource` calls `crate::state::harvest_export::settle_due_harvests` (grep: only update_origin_endpoint.rs:391, get_harvest_job.rs:203, cancel_harvest_job.rs:193, list_harvest_jobs.rs:211 do), which is what lets the tag write land ahead of a transition the clock had already made due.

Test coverage: tests/all/harvest_job_tagging.rs and tests/all/harvest_job_modification_instant.rs exercise harvest-job tagging and the modification instant, but no row tags a job after `in_progress_at` has passed and then re-reads `ModifiedAt`.

## Steps to Reproduce

1. Create a channel group, channel and origin endpoint, then CreateHarvestJob with ScheduleConfiguration.StartTime already in the past (so in_progress_at = created_at + 3s per src/state.rs:1558,1712).
2. Note the ModifiedAt the create reported.
3. Wait more than 3 seconds. Do NOT call GetHarvestJob or ListHarvestJobs yet (those would settle the transition).
4. Call TagResource on the harvest job's ARN with a new tag. The job's stored ModifiedAt is now the tag instant and its version is 2 (src/ops/tag_resource.rs:221,240 -> src/state.rs:856-858).
5. Call GetHarvestJob. It first runs settle_due_harvests, whose materialise_due_transitions commits with in_progress_at (src/state.rs:1698).
6. Observe the reported ModifiedAt is created_at+3s — EARLIER than the tag write performed in step 4 — while the ETag has rotated again.
