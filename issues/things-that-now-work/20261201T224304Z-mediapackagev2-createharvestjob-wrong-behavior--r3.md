Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: dfe2799219760ac7d69462eb7084d078323624a8

# CreateHarvestJob's idempotent replay reports a harvest job's Status and ETag without settling the transition the clock already made due

_Filed: 2026-12-01T22:43:04Z_
_Operation: CreateHarvestJob | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `dfe2799219760ac7d69462eb7084d078323624a8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every other handler of this crate that reports or acts on a harvest job calls `crate::state::harvest_export::settle_due_harvests` FIRST, so what a caller reads is decided by the clock rather than by which call happened to arrive. `CreateHarvestJob` does not call it anywhere (no occurrence of `settle` in the file), yet its `TokenMatch::Replay` arm answers a full harvest-job projection built from the stored record — including the required `Status` member, `ModifiedAt` and `ETag`.

So an SDK retry of a create under the same `ClientToken`, arriving after the job's scheduled window has begun (or ended), replays `QUEUED` and the create-time entity tag, while `GetHarvestJob`/`ListHarvestJobs` on the very same job settle first and report `IN_PROGRESS`/`COMPLETED` with a different, committed ETag. Two reads of one record disagree, and the disagreement is caused by WHICH operation looked — exactly what the settle helper's own doc says must not happen.

The concrete damage is the entity tag: the ETag the replay hands back is one the clock has already invalidated. A caller that takes it straight from the replay and presents it in `x-amzn-update-if-match` on `CancelHarvestJob` is answered 409 `ConflictException`/`CONFLICTING_OPERATION`, because that handler settles the due transition (which commits a new version and re-derives the tag) before comparing the presented tag — although the caller did nothing between the two calls. Had it called `GetHarvestJob` instead of retrying the create, it would hold the current tag and the cancel would succeed.

The handler's own comment admits the gap while justifying it with a reason that contradicts itself: it says due transitions are "materialised by the operations that report it" — and this operation IS reporting the job's status.

## Evidence

The rule, stated by the shared helper's own doc — services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state/harvest_export.rs:271-273: "/// Called FIRST by every handler that reports or acts on a harvest job's status, a read\n/// included. It applies only what was owed at `at` whether or not anybody called, so what a\n/// reader sees is decided by the clock and never by the read itself."

The four handlers that honour it: src/ops/get_harvest_job.rs:203-215 (`crate::state::harvest_export::settle_due_harvests(... HarvestScope::job(...), crate::state::now()).await;`), src/ops/list_harvest_jobs.rs:211-220, src/ops/cancel_harvest_job.rs:193-205, src/ops/update_origin_endpoint.rs:391-402.

The handler that does not — src/ops/create_harvest_job.rs:439-442 (comment) and 443-460 (the replay): "// The replay answers from\n// the stored record, so it reports exactly what the first attempt stored; it\n// advances no clock of its own (a job's due transitions are materialised by the\n// operations that report it)." … "crate::state::TokenMatch::Replay(name) => { let Some(job) = channel.harvest_job(&name) else { … }; return Ok(job_output(job)); }". `grep -n 'settle' src/ops/create_harvest_job.rs` matches nothing.

What the replay reports from that unsettled record — src/ops/create_harvest_job.rs:589-591: "status: job.status.clone()," … "e_tag: Some(job.etag.clone()),".

The transition the clock owes, which only a settle materialises — src/state.rs:1694-1699: "pub fn materialise_due_transitions(&mut self, at: ::aws_smithy_types::DateTime) { … if self.status == HARVEST_JOB_QUEUED && at.as_secs_f64() >= in_progress_at.as_secs_f64() { self.status = HARVEST_JOB_IN_PROGRESS.to_string(); self.commit(in_progress_at); } }" — and `commit` re-derives the tag (src/state.rs:1627-1631).

Why the stale tag is a refusal — src/ops/cancel_harvest_job.rs:237-241: "if let Some(conflict) = crate::state::stale_entity_tag_rejection(input.e_tag.as_deref(), &job.etag) { return Err(CancelHarvestJobErrorModeled::ConflictException(conflict).into()); }", judged after the settle at lines 193-205.

Test coverage: tests/all/harvest_job_idempotency.rs:265-267 deliberately EXCLUDES `Status`, `ModifiedAt` and `ETag` from the replay-vs-read comparison ("a harvest job's status is the CLOCK's to move, so a read may legitimately report a later one") and lines 294-296 compare only `HarvestJobName`/`Arn`/`CreatedAt` on a third attempt "because the list above advanced the clock this job's status follows" — so no test asserts that the replay reports the current status, and none would break if the replay settled first.

## Steps to Reproduce

1. Read services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state/harvest_export.rs:271-273 — settle_due_harvests must be called first by every handler that reports a harvest job's status, a read included.
2. Read src/ops/create_harvest_job.rs: the handler never calls settle_due_harvests, yet its replay arm (443-460) answers `job_output(job)`, which reports `status` and `e_tag` straight off the stored record (589-591).
3. CreateChannelGroup g, CreateChannel g/c, CreateOriginEndpoint g/c/e with one HLS manifest, then CreateHarvestJob against g/c/e with `x-amzn-client-token: t` and a ScheduleConfiguration whose StartTime is now — the response reports Status QUEUED and ETag E1.
4. Wait past the queued span (the job's in_progress_at), then repeat the identical CreateHarvestJob with the same token `t`: the replay still answers Status QUEUED and ETag E1.
5. Call CancelHarvestJob on the same job with `x-amzn-update-if-match: E1` (the tag just received): it is refused 409 ConflictException / CONFLICTING_OPERATION, because that handler settles the due transition first and the stored tag is now E2.
6. Repeat step 4 as GetHarvestJob instead of a create retry: it reports Status IN_PROGRESS and ETag E2, and CancelHarvestJob with E2 succeeds — so the two readers of one record disagree, decided by which operation looked.
