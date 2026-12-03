Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 7e57c11cd8405eacedf0348332f27ac62f1ac7dd

# The per-call export cap aborts the settle walk, so jobs past the ninth due export keep a status the clock already moved on from

_Filed: 2026-12-03T09:10:54Z_
_Operation: ListHarvestJobs | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `7e57c11cd8405eacedf0348332f27ac62f1ac7dd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListHarvestJobs` settles what the clock owed every harvest job of the addressed channel group before it reads and filters them, through the shared `state::harvest_export::settle_due_harvests` -> `take_due_harvests` walk. That walk does two different things per job: it materialises the job's due `QUEUED` -> `IN_PROGRESS` transition (a pure in-memory write, `job.materialise_due_transitions(at)`), and it collects the EXPORT a job whose window has ended owes its S3 destination.

Only the second is meant to be bounded. `MAX_HARVESTS_PER_CALL` exists to bound "the most harvests ONE call carries out", and the loop implements it with `return due;` — which abandons the whole remaining walk, so every job that sorts after the ninth export-due job never has `materialise_due_transitions` called on it at all. Those jobs keep reporting the status they were last written with even though their scheduled window began long ago.

Two observable consequences, both in exactly the area the handler's own documentation promises:

1. `ListHarvestJobs` reports such a job as `QUEUED` while a `GetHarvestJob` on the same job (scope = one job, so the cap can never be reached) reports `IN_PROGRESS` and a later `ModifiedAt`/`ETag`. Two reads of one unchanged job disagree, which is the opposite of "what a reader sees is decided by the clock and never by the read itself".
2. The `Status` filter is applied to stale statuses: a request with `Status=IN_PROGRESS` omits a job that is in fact `IN_PROGRESS`, and a request with `Status=QUEUED` returns it.

The cap's own justification ("The rest keep the instant they were owed at and are taken by the next call") is about the EXPORTS being deferred and later carried out — it says nothing about deferring the status materialisation, and a deferred status materialisation is not recovered for the reader that is being answered right now. The fix is to keep materialising the due transition for every job in scope and to bound only how many exports one call collects.

Reachable with ten jobs in one channel group: nine whose window has already closed (so all nine are `IN_PROGRESS` with their export due) and one later-sorting job whose window has just begun.

## Evidence

What the handler promises — services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/ops/list_harvest_jobs.rs:7-9:
  "//! jobs in that status. Like `GetHarvestJob` it first settles what the clock already owed
   //! each job of the group — its due status change and the export a job whose window has
   //! ended owes its destination — so a status filter is applied to the statuses the jobs HAVE."

and the same promise restated at the call site — src/ops/list_harvest_jobs.rs:206-210:
  "// The status a job HAS at this instant is what the filter is applied to, so what
   // the clock already owed every job of this group is settled first: the due status
   // change, and the export a job whose window has ended owes its destination."
followed by src/ops/list_harvest_jobs.rs:211-220 (`settle_due_harvests` with `HarvestScope::group(...)`) and the filter it feeds — src/ops/list_harvest_jobs.rs:281-286:
  "            .filter(|job| {
                input
                    .status
                    .as_deref()
                    .is_none_or(|wanted| job.status == wanted)
            })"

The shared rule the walk is supposed to keep — src/state/harvest_export.rs:285-287:
  "/// Called FIRST by every handler that reports or acts on a harvest job's status, a read
   /// included. It applies only what was owed at `at` whether or not anybody called, so what a
   /// reader sees is decided by the clock and never by the read itself."
and src/state.rs:1679-1685 on `materialise_due_transitions`:
  "/// Materialise the status change the CLOCK already owed this job by `at`.
   /// Called by the reporting operations as well as the mutating ones, because this
   /// transition was due at the same instant whether or not anybody read the job."

The code that breaks it — src/state/harvest_export.rs:217-237:
  "                for job in jobs {
                    job.materialise_due_transitions(at);
                    let Some(due_at) = job.export_due_at(at) else {
                        continue;
                    };
                    if due.len() >= MAX_HARVESTS_PER_CALL {
                        return due;
                    }
                    due.push(DueHarvest { ... });
                }"
The `return due` leaves the enclosing `for channel`/`for endpoint`/`for job` loops entirely, so no later job is passed to `materialise_due_transitions`.

The cap whose justification covers only the exports — src/state/harvest_export.rs:59-61:
  "/// The most harvests ONE call carries out, which is what bounds the work a single request
   /// pays for. The rest keep the instant they were owed at and are taken by the next call.
   const MAX_HARVESTS_PER_CALL: usize = 8;"

The transition the skipped jobs are owed — src/state.rs:1694-1700:
  "    pub fn materialise_due_transitions(&mut self, at: ::aws_smithy_types::DateTime) {
        let in_progress_at = self.in_progress_at;
        if self.status == HARVEST_JOB_QUEUED && at.as_secs_f64() >= in_progress_at.as_secs_f64() {
            self.status = HARVEST_JOB_IN_PROGRESS.to_string();
            self.commit(in_progress_at);
        }
    }"

Test coverage: nothing pins the cap's effect on the status walk — `MAX_HARVESTS_PER_CALL` and `take_due_harvests` appear nowhere outside src/state/harvest_export.rs (lines 61, 87, 187, 222, 301), and the harvest suites exercise far fewer than nine concurrently-due jobs (tests/all/harvest_export.rs, tests/all/harvest_job_scheduled_window.rs, tests/all/harvest_job_modification_instant.rs).

## Steps to Reproduce

1. Create a channel group, a CMAF/HLS channel in it, and an origin endpoint publishing one HLS manifest named `index`, plus an S3 bucket in the same Region for the harvest destination.
2. CreateHarvestJob nine times, named `a01` … `a09`, each with `ScheduleConfiguration` = {StartTime: now, EndTime: now + 1s} harvesting the `index` manifest.
3. CreateHarvestJob once more, named `z01` (so it sorts last within the endpoint's job map), with `ScheduleConfiguration` = {StartTime: now + 10s, EndTime: now + 20s}.
4. Wait ~12 seconds, so `a01` … `a09` have all passed into IN_PROGRESS and each owes its export, and `z01`'s window has begun (its IN_PROGRESS transition is due).
5. Call ListHarvestJobs for the channel group with no filters. `take_due_harvests` collects eight due exports from `a01` … `a08`, hits `due.len() >= MAX_HARVESTS_PER_CALL` on `a09` and returns — so `z01` is never passed to `materialise_due_transitions`.
6. Observe `z01` in the response with Status `QUEUED`.
7. Call GetHarvestJob for `z01` (scope = one job, cap unreachable) and observe Status `IN_PROGRESS` with a later ModifiedAt and a different ETag — two reads of the same unchanged job disagree.
8. Call ListHarvestJobs with `Status=IN_PROGRESS` and observe `z01` missing from the page, then with `Status=QUEUED` and observe it present.
