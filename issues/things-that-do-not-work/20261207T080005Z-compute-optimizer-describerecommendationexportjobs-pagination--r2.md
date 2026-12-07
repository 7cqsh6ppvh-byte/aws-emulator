Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 730b0d427bbdc1caa49766cb8c733974714c09bf

# DescribeRecommendationExportJobs resumes a clock-dependent, JobStatus-filtered walk by positional offset

_Filed: 2026-12-07T08:00:05Z_
_Operation: DescribeRecommendationExportJobs | Class: pagination_

> _Note: this issue was identified against the code base at commit `730b0d427bbdc1caa49766cb8c733974714c09bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DescribeRecommendationExportJobs` selects its jobs with `export_job_matches_filters(job, &filters, now)` — a `JobStatus` filter therefore selects on a status the crate DERIVES from the clock, not on anything stored — and then pages that selection with `crate::state::offset_page`, i.e. the `nextToken` names a POSITION in the selected sequence.

Because a job's status moves `Queued` -> `InProgress` -> `Complete` on its own (one `EXPORT_JOB_STEP` per step), the membership of a `JobStatus`-filtered selection changes between two pages of one walk even though nothing was created or deleted. A walk filtered on `JobStatus=InProgress` therefore has jobs LEAVE the front of the selection while others join the end, so the stored offset names a different job on the second page: jobs the walk never reported are skipped, and jobs it already reported can be reported again. (For a filter whose selection shrinks instead, e.g. `JobStatus=Queued`, the offset becomes unreachable and the caller's own valid token is refused with `InvalidParameterValueException`.)

Every sibling reader of this crate whose selection is re-derived per call pages by the BOUNDARY resource rather than by offset, and `GetRDSDatabaseRecommendations` states the reason for that choice in so many words. This reader skips that rule even though its own selection is re-derived from the clock on every call.

No existing test pins the current behaviour: `tests/all/recommendation_export_jobs.rs::paging_walks_the_stored_jobs_exactly_once` walks an UNFILTERED sequence of three jobs that have all already reached `Complete` (it calls `wait_for_completion().await` after each create), so no test pages a selection while a job's derived status is still moving.

## Evidence

The selection is re-derived from the clock on every call, then paged by offset —
`services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/describe_recommendation_export_jobs.rs:303-312`:
```
        let selected: Vec<RecommendationExportJob> = reportable
            .into_iter()
            .filter(|job| {
                selected_jobs
                    .as_ref()
                    .is_none_or(|selected| selected.contains(&job.job_id))
            })
            .filter(|job| crate::state::export_job_matches_filters(job, &filters, now))
            .map(|job| job.to_wire(now))
            .collect();
```
`services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/describe_recommendation_export_jobs.rs:321-322`:
```
        let Some((page, next_token)) =
            crate::state::offset_page(selected, offset, page_size, selection_fingerprint)
```

The status the filter selects on is NOT stored — it is owed by the clock —
`services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/state.rs:3679-3682`:
```
/// Its STATUS is not stored: it is derived from the creation instant
/// ([`Self::status_at`]), because the lifecycle is owed by the clock rather than by any
/// call. So a reader reports the status the clock has made due without writing to the
/// store, and two readers of one job can never disagree about where it has got to.
```
`services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/state.rs:3655-3663`:
```
/// How long each step of an export job's lifecycle takes: a created job stays `Queued` for
/// this long, then runs `InProgress` for this long, then is `Complete`.
...
pub const EXPORT_JOB_STEP: Duration = Duration::from_millis(250);
```

The sibling rule this reader skips —
`services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_rds_database_recommendations.rs:313-321`:
```
        // WHERE a resumed walk starts: the DATABASE the token names, not a position in the
        // sequence. The selection below is re-derived from the account's live Amazon RDS
        // inventory on every call, so the positions of its members shift whenever that
        // inventory changes between two pages of one walk — and a position would then name a
        // different database, skipping one the walk never reported or reporting one twice.
        // Naming the boundary resource itself is what makes a page of this walk resume at
        // exactly the database it stopped before, which is how this service's other readers
        // over a live inventory — EC2 instances, EBS volumes, Lambda function versions, Amazon
        // ECS services — resume theirs ([`crate::state::decode_resource_page_token`]).
```

Test coverage: `services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/tests/all/recommendation_export_jobs.rs:612-621` pages only an unfiltered, fully-settled set:
```
async fn paging_walks_the_stored_jobs_exactly_once() {
    let router = enrolled_emulator().await;
    let mut created: Vec<String> = Vec::new();
    for index in 0..3 {
        created.push(export_job_id(&router, &format!("job {index}")).await);
        // Only one job may be in progress at a time, so each export waits for the previous
        // job to finish.
        wait_for_completion().await;
    }
```

## Steps to Reproduce

1. Opt the account in with `UpdateEnrollmentStatus {"status":"Active"}` and wait for the analysis to become due.
2. Create more export jobs than one page carries (`DEFAULT_PAGE_SIZE` = 100) across the nine `Export*Recommendations` surfaces, so that at any instant a large set of them is still inside its `EXPORT_JOB_STEP` lifecycle window.
3. Call `DescribeRecommendationExportJobs {"maxResults": 100, "filters": [{"name": "JobStatus", "values": ["InProgress"]}]}` and keep the returned `nextToken`.
4. Call `DescribeRecommendationExportJobs {"maxResults": 100, "filters": [{"name": "JobStatus", "values": ["InProgress"]}], "nextToken": "<token>"}` after at least one `EXPORT_JOB_STEP` (250 ms) has elapsed.
5. Observe that the union of the two pages is not the set of in-progress jobs walked once: jobs that left the front of the selection shift the stored offset, so jobs are skipped (or, with a shrinking filter such as `JobStatus=Queued`, the service's own token is refused with `InvalidParameterValueException`).
