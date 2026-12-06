Issue-Source: trace-sweep-divergence
Issue-Trace: databrew-job-run-and-session-name-bounds
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: databrew-job-run-and-session-name-bounds
Issue-Shape-Id: com.amazonaws.databrew#AWSGlueDataBrew
Issue-Key: databrew|StopJobRun|4xx->4xx|$.Message
Issue-Commit: 9dcf28a3c9799aa89c3494ac5c722b84319046c8

# databrew: StopJobRun's missing-job refusal words the job with the bare capitalised kind and a terminating period instead of DataBrew's definite-article predicate

> _Note: this issue was identified against the code base at commit `9dcf28a3c9799aa89c3494ac5c722b84319046c8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StopJobRun

## Description
This bundle carries 1 CAUSE, in the databrew emulator, grounded in the wire divergence listed under it.

Related open issues do NOT cover it: 20261206T123943Z-databrew-listjobruns-not-found-refusal-words-the-missing.md is about the ListJobRuns site (behavioral corpus) and 20261127T114724Z-databrew-4-net-new-causes-startjobrun-admits-a.md carries the concurrent-run ConflictException, Timeout/TIMEOUT enforcement, the Ruleset scaffold and the SendProjectSessionAction scaffold. The StopJobRun refusal site is net new, and the replay reports it unowned (owned_by empty, stub_path empty), so it is a distinct defect and not a reopen.

Cause 1 of 1: StopJobRun addressed at a job that does not exist refuses with the right status and error code but the wrong message FORM.
AWS: Smithy (services/service-com-amazonaws-databrew-awsgluedatabrew/smithy-model/com-amazonaws-databrew-awsgluedatabrew.json): StopJobRun POST /jobs/{Name}/jobRun/{RunId}/stopJobRun, Name (JobName, @length 1..240) and RunId (JobRunId, @length 1..255) both required httpLabels; output RunId required; modeled errors ResourceNotFoundException (HTTP 404) and ValidationException (HTTP 400). The model documents only the error CLASS ("One or more resources can't be found."), so the message text is recorded behavior only. The recording shows the refusal as HTTP 404, code ResourceNotFoundException, with the message in DataBrew's definite-article form whose FIXED text is "The job " + " wasn't found" — the kind spelled in LOWER case behind the definite article, and NO terminating period. Its single VARIABLE part is the identifier the request looked the job up by, taken from the Name path label; the recorded value of that identifier (a long jr_-prefixed probe string) is one run's input and is NOT part of the requirement. Hypothesis: this is the same site-specific wording DataBrew already uses at the other run site (the emulator's own SITE_NOT_FOUND_FORMS records DescribeJobRun/Job as the article sentence, and PublishRecipe/Recipe and StartProjectSession/Project as period-less predicates), i.e. the run-addressing sites word a missing JOB with the article while the plain job lookups use the bare kind — but only the recorded response is authoritative for StopJobRun.
Emulator: the refusal is HTTP 404 with code ResourceNotFoundException (both correct) but the message is the bare-kind sentence "Job <Name> wasn't found." — capitalised kind, no definite article, and an extra terminating period. The handler (src/ops/stop_job_run.rs lines 157-168) already routes through crate::state::not_found_message_stated_by(Self::NAME, "Job", &input.name), but SITE_NOT_FOUND_FORMS (src/state.rs lines 161-169) holds no (StopJobRun, Job) row, so the lookup falls back to kind_not_found_form("Job"); "Job" is in neither SHORT_FORM_RESOURCE_KINDS nor DEFINITE_ARTICLE_NOT_FOUND_KINDS, so the form resolves to NotFoundForm::KindSentence, which stated_not_found renders as "{kind} {identifier} wasn't found.".
Why: the not-found message is part of the refusal contract a client can act on. A client, test or operator tool that matches DataBrew's sentence (an error classifier or log scraper keying on "The job " ... " wasn't found", or code that must treat the two run-addressing operations alike) mis-handles the emulator's answer. Worse, inside the emulator StopJobRun and DescribeJobRun now disagree with each other about the SAME missing-job condition, so a client cannot normalise a missing-job diagnosis across the run operations.
Fix: StopJobRun's job-miss refusal must be worded by its SITE rather than by the kind-only default — add the StopJobRun row to the per-site wording table in crate::state (services/service-com-amazonaws-databrew-awsgluedatabrew/src/state.rs, SITE_NOT_FOUND_FORMS) with the period-less definite-article form, so the handler's existing not_found_message_stated_by call renders "The job <Name> wasn't found". The run-id half of the lookup (job_run_not_found_message, for a run of an EXISTING job) is not in question and must not change.
Traces: databrew-job-run-and-session-name-bounds#task#4.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against this checkout (emulator up: /__admin/health 200 and the data listener accepts; 12 fixtures replayed, 160 steps, 137 passed, score 85.6%; 1 unowned divergence cluster, the one below).

Cause 1:
- [mismatch] fixture databrew-job-run-and-session-name-bounds, step task#4, service databrew, operation StopJobRun. Expected status 404, actual status 404 — the body's $.Message diverges:
    expected: "The job jr_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef wasn't found"
    actual:   "Job sim2real-probe-databrew-nojob-07787827 wasn't found."
  divergence_key: service=databrew|StopJobRun|status=404->404|keys=$.Message
  The identifier in each line is the value that run addressed the job by (the recorded probe id vs the replay's generated nonexistent job name) and is NOT part of the requirement. What diverges is the FIXED text around it: AWS states "The job " ... " wasn't found" (lower-case kind behind the definite article, no terminating period); the emulator states "Job " ... " wasn't found." (capitalised bare kind, terminating period).
- Source: services/service-com-amazonaws-databrew-awsgluedatabrew/src/ops/stop_job_run.rs lines 157-168 — the job-existence check returning ResourceNotFoundException with crate::state::not_found_message_stated_by(Self::NAME, "Job", &input.name).
- Source: services/service-com-amazonaws-databrew-awsgluedatabrew/src/state.rs lines 67-79 (stated_not_found: KindSentence renders "{kind} {identifier} wasn't found.", ArticlePredicate renders "The {kind lowercased} {identifier} wasn't found"), lines 110-130 (kind_not_found_form is kind-only; "Job" falls to KindSentence) and lines 161-169 (SITE_NOT_FOUND_FORMS carries PublishRecipe/Recipe, DescribeJobRun/Job and StartProjectSession/Project, but no StopJobRun row).
- Corroboration: DescribeJobRun of a missing job already renders the definite-article form through the same helper, so the emulator serves two different sentences for one missing-job condition depending on which run operation is called.

## Steps to Reproduce
Boot the emulator from this checkout and point an AWS Glue DataBrew client at it.

Cause 1 — StopJobRun missing-job wording:
1. Pick a job name that no DataBrew job exists under (do not create it).
2. Call StopJobRun(Name=<that name>, RunId=<any run id, e.g. jr_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef>).
   Emulator: HTTP 404, code ResourceNotFoundException, message "Job <that name> wasn't found."
   AWS: HTTP 404, code ResourceNotFoundException, message "The job <that name> wasn't found" (no terminating period).
3. For contrast, DescribeJobRun(Name=<that name>, RunId=<any>) on the same missing job: the emulator already answers with the definite-article form, so the two run operations disagree.
4. Also confirm the unchanged neighbour: with a job that DOES exist, StopJobRun(Name=<existing job>, RunId=<unknown run id>) must still answer "Job Run with job name: <job> and runId: <run id> was not found."

Equivalently: replay wire fixture databrew-job-run-and-session-name-bounds, step task#4.
