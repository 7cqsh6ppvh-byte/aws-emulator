Issue-Severity: MEDIUM
Issue-Gap-Class: event-propagation
Issue-Commit: c957b3e6dd6b6cfcc6154c2c6151e961165ef0e7

# DeleteOriginEndpoint destroys harvest jobs without settling an export the clock already made due, so the S3 objects are never written

_Filed: 2026-12-01T15:06:06Z_
_Operation: DeleteOriginEndpoint | Class: event-propagation_

> _Note: this issue was identified against the code base at commit `c957b3e6dd6b6cfcc6154c2c6151e961165ef0e7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every other handler in this crate that touches a harvest job calls `crate::state::harvest_export::settle_due_harvests` FIRST, so the export a job owes its S3 destination is carried out at the instant the clock made it due rather than at the moment somebody looked. `DeleteOriginEndpoint` is the one handler that reaches harvest-job records without that call: it removes the endpoint — and with it `OriginEndpoint::harvest_jobs` — unconditionally.

Consequence: a job whose scheduled window has already ended (so its export was already owed before the delete arrived) has its manifests silently dropped instead of written beneath the submission's `DestinationPath`. Whether the destination bucket ends up holding the harvested manifests therefore depends on whether any caller happened to run `GetHarvestJob`, `ListHarvestJobs`, `CancelHarvestJob` or `UpdateOriginEndpoint` before the delete — which is exactly the dependence `settle_due_harvests`' own doc says must not exist. `DeleteChannel` and `DeleteChannelGroup` cannot hit this: both refuse while a child is left, so `DeleteOriginEndpoint` is the only path that destroys harvest jobs.

Note this is not about the delete refusing: it should still answer its modelled 200 and still take the jobs with it. What is missing is the settle pass in front of the removal, with the same `HarvestScope::endpoint(...)` the sibling writer on the same resource already uses.

## Evidence

The crate's own rule for when a due export is carried out — services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state/harvest_export.rs:268-273:
```
/// Materialise every harvest in `scope` the clock has already made due: carry the export
/// out and record the terminal status its outcome decides.
///
/// Called FIRST by every handler that reports or acts on a harvest job's status, a read
/// included. It applies only what was owed at `at` whether or not anybody called, so what a
/// reader sees is decided by the clock and never by the read itself.
```
and harvest_export.rs:6-13: "A harvest job EXPORTS the manifests it names to the caller's bucket. … So a job this service carries out PRODUCES objects: one manifest per harvested name, beneath that path of that bucket, which a client can then read back with `GetObject`."

The sibling WRITER on the very same resource does settle, with the endpoint scope — src/ops/update_origin_endpoint.rs:383-402:
```
        // The status each of this endpoint's harvest jobs HAS at this instant is what the
        // manifest-reference rule below is about, so what the clock already owed them is
        // settled FIRST: the due status change, and the export a job whose window has ended
        // owes its destination. ...
        let now = crate::state::now();
        crate::state::harvest_export::settle_due_harvests(
            &*self.engine,
            ctx,
            crate::state::harvest_export::HarvestScope::endpoint(
                &region,
                &input.channel_group_name,
                &input.channel_name,
                &input.origin_endpoint_name,
            ),
            now,
        )
        .await;
```

The handler that skips it — src/ops/delete_origin_endpoint.rs:170-191 (whole body after the store lookup; no `settle_due_harvests` anywhere in the file):
```
        // `@idempotent`: the operation's promise is that the endpoint is gone when it
        // returns, so an absent endpoint — or an absent parent — is already that state
        // and succeeds without an error.
        //
        // Nothing the endpoint holds can refuse this delete: the model declares no
        // `ConflictException` for it, while `DeleteChannelGroup` and `DeleteChannel` do
        // declare one and answer it while a child of theirs is left
        // (`crate::state::children_attached`). Removing the record is therefore the whole
        // operation, and it takes the endpoint's policy and its harvest jobs with it —
        // both are persisted on the endpoint and reachable only under its path.
        if let Some(channel) = store
            .channel_group_mut(&region, &input.channel_group_name)
            .and_then(|group| group.channels.get_mut(&input.channel_name))
        {
            channel
                .origin_endpoints
                .remove(&input.origin_endpoint_name);
        }
```

The complete caller set of the helper (grep `settle_due_harvests` under src/ops): update_origin_endpoint.rs:391, list_harvest_jobs.rs:211, get_harvest_job.rs:203, cancel_harvest_job.rs:193 — DeleteOriginEndpoint is absent.

No test pins the skipped case. tests/all/delete_origin_endpoint_cascade.rs:124-138 builds its only clock-sensitive row with `window_already_open` → `start = epoch_seconds_from_now(-600.0)` and `harvest_body(start, start + 3600.0, …)`, i.e. a window that is still OPEN (end at now+3000), so the export is never due in that suite; and the suite asserts only the 200 and the 404s afterwards (tests/all/delete_origin_endpoint_cascade.rs:10-26), nothing about the destination bucket. Settling before the removal leaves every one of those assertions unchanged.

## Steps to Reproduce

1. Create an S3 bucket `harvest-dest` in us-east-1 through the emulator's S3 front door.
2. CreateChannelGroup `g`, CreateChannel `c`, CreateOriginEndpoint `e` publishing one HLS manifest named `index`.
3. CreateHarvestJob on `g/c/e` with `HarvestedManifests.HlsManifests=[{ManifestName:"index"}]`, `Destination.S3Destination={BucketName:"harvest-dest", DestinationPath:"out/"}` and `ScheduleConfiguration` whose `StartTime` is now-600 s and `EndTime` is now-300 s — a window that has already closed, so the export is owed as soon as the job leaves QUEUED.
4. Sleep ~7 seconds (two `HARVEST_JOB_TRANSITION_MILLIS` spans, state.rs:1558) WITHOUT calling GetHarvestJob, ListHarvestJobs, CancelHarvestJob or UpdateOriginEndpoint.
5. Call DeleteOriginEndpoint on `g/c/e`. It answers 200.
6. ListObjectsV2 on `harvest-dest`: the bucket is empty — `out/index.m3u8` was never written, and the job record is gone, so nothing records that the export was owed.
7. Repeat steps 1-4, then call GetHarvestJob once before the delete: the job reports COMPLETED and `out/index.m3u8` IS in the bucket. The destination contents therefore depend on whether anybody read the job first, which harvest_export.rs:271-273 states must not be the case.
