Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.data-plane-parameter-refusals-name-the-rejected-value neptunedata.job-and-query-list-requests-with-bad-ids-or-flags-rejected
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata|ListLoaderJobs|InvalidParameterException
Issue-Key: neptunedata.job-and-query-list-requests-with-bad-ids-or-flags-rejected|run#12|AssertionError|assert got == want, f"CancelLoaderJob on a non-UUID id: expected {want!r}, got {got!r}"
Issue-Commit: 973925b793e140d687eb47771c58d3b162cfb59d

# neptunedata loader-job API: ListLoaderJobs refuses a legal limit, and loadId format is never validated before the lookup (2 root causes)

> _Note: this issue was identified against the code base at commit `973925b793e140d687eb47771c58d3b162cfb59d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListLoaderJobs

## Description
Two distinct defects in the Neptune bulk-loader data-plane operations. Both were reached on a cluster endpoint the emulator does serve (the surrounding list reads in the same checks succeeded), so neither is a bootstrap gap.

Cause 1 of 2 — ListLoaderJobs refuses limit=101 instead of answering the list.
AWS: Smithy: ListLoaderJobs.limit targets PositiveInteger with @range {min:1,max:100} and is bound as httpQuery "limit"; the modelled range is a client-side constraint and the recorded cluster endpoint does NOT enforce it server-side. Recorded behavior only: GET /loader?limit=101 against a cluster that has run no loads answers HTTP 200 with status "200 OK" and payload.loadIds == [] — the same answer limit=100 gets. No error is returned for a limit one above the published maximum.
Emulator: the request is refused with HTTP 400 InvalidParameterException and the message "Supplied limit <limit> is invalid. limit must be an integer not less than 1 and not more than <max>" (fixed text "Supplied limit", " is invalid. limit must be an integer not less than ", " and not more than "; variable parts are the limit from the request and the engine's min/max bounds). The handler enforces LOADER_JOB_LIST_MIN_LIMIT..=LOADER_JOB_LIST_MAX_LIMIT itself before reading the registry.
Why: a client that passes a limit above the published maximum (or any tooling that computes a page size) gets a hard 400 from the emulator where AWS serves the page, so a code path that works against AWS fails only here — and the whole remainder of that check (loader-id validation, Gremlin profile serializer, ML endpoint maxItems/role-ARN refusals) is never exercised.
Fix: the ListLoaderJobs handler's limit pre-check — it should not turn the modelled @range into a server-side refusal; clamp/serve as the recording does.
Traces: neptunedata.data-plane-parameter-refusals-name-the-rejected-value.

Cause 2 of 2 — a malformed loadId is reported as a missing load instead of an invalid value.
AWS: Smithy: CancelLoaderJob (DELETE /loader/{loadId}) and GetLoaderJobStatus (GET /loader/{loadId}) take loadId as a required @httpLabel String and model InvalidParameterException (HTTP 400). Recorded behavior only: AWS validates the id's FORMAT before any lookup. A loadId that is not a UUID is refused 400 InvalidParameterException with "Invalid loadId. Supplied loadId: <loadId>" (fixed text "Invalid loadId. Supplied loadId: ", followed by the loadId copied from the request URI). A well-formed UUID the cluster never issued passes that format check and is refused 400 InvalidParameterException with "The load with id = <loadId> does not exist or not active" (fixed text "The load with id = " and " does not exist or not active"). The two messages are selected by the SHAPE of the id, not by whether a job exists.
Emulator: there is no format check at all. CancelLoaderJob answers the lookup message for a non-UUID id — observed 400 InvalidParameterException "The load with id = <loadId> does not exist or not active" where AWS answers "Invalid loadId. Supplied loadId: <loadId>". GetLoaderJobStatus has the mirror-image defect: it reports the format message (crate::state::invalid_load_id) whenever the registry has no such job, so a well-formed-but-unknown UUID gets the "Invalid loadId" wording instead of the "does not exist or not active" wording. In both operations the message is chosen by registry membership rather than by the id's syntax.
Why: callers and operators distinguish "you sent a bad id" from "that load is gone/finished" by exactly these two messages (the loader API documents them as separate conditions); a client retrying or surfacing the wrong one mis-diagnoses a typo as a vanished job and a vanished job as a malformed request.
Fix: loadId validation shared by the CancelLoaderJob and GetLoaderJobStatus handlers (services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/cancel_loader_job.rs around the cancel_loader_job call, and .../src/ops/get_loader_job_status.rs around the loader_jobs.get miss) — run a UUID format check first and emit the invalid-loadId message there, keeping the inactive-load message for the lookup miss only.
Traces: neptunedata.job-and-query-list-requests-with-bad-ids-or-flags-rejected (CancelLoaderJob assertion), neptunedata.data-plane-parameter-refusals-name-the-rejected-value (asserts the same pair for GetLoaderJobStatus).

## Evidence
Cause 1 — check neptunedata.data-plane-parameter-refusals-name-the-rejected-value:
  expected: ListLoaderJobs(limit=100) and ListLoaderJobs(limit=101) both answer (status "200 OK", payload.loadIds [])
  actual:   botocore.errorfactory.InvalidParameterException: An error occurred (InvalidParameterException) when calling the ListLoaderJobs operation: Supplied limit 101 is invalid. limit must be an integer not less than 1 and not more than 100
  source:   services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/list_loader_jobs.rs lines ~199-212 (range pre-check returning InvalidParameterException)

Cause 2 — check neptunedata.job-and-query-list-requests-with-bad-ids-or-flags-rejected:
  AssertionError: CancelLoaderJob on a non-UUID id: expected (400, 'InvalidParameterException', 'Invalid loadId. Supplied loadId: load-cda43c9935bd'), got (400, 'InvalidParameterException', 'The load with id = load-cda43c9935bd does not exist or not active')
  (the id 'load-cda43c9935bd' is a per-run value; the requirement is the fixed wording plus the id taken from the request)
  source:   .../src/ops/cancel_loader_job.rs lines 180-187 (inactive_load_id for every miss, no format check); .../src/ops/get_loader_job_status.rs lines 211-218 (invalid_load_id for every registry miss)

## Steps to Reproduce
1. Stand up a Neptune cluster and point a botocore "neptunedata" client at its endpoint (retries disabled).
2. Cause 1: call list_loader_jobs(limit=100) — succeeds — then list_loader_jobs(limit=101). AWS answers status "200 OK" with payload.loadIds == []; the emulator raises 400 InvalidParameterException "Supplied limit 101 is invalid. ...".
3. Cause 2: call cancel_loader_job(loadId="load-<12 hex chars>") (not a UUID). AWS: 400 InvalidParameterException "Invalid loadId. Supplied loadId: load-<...>"; emulator: 400 InvalidParameterException "The load with id = load-<...> does not exist or not active".
4. Then call cancel_loader_job(loadId=str(uuid4())) — a well-formed id no load carries: both should answer "The load with id = <uuid> does not exist or not active".
5. Mirror image: call get_loader_job_status(loadId=str(uuid4())) — AWS answers the "does not exist or not active" message, the emulator answers the "Invalid loadId" message.
