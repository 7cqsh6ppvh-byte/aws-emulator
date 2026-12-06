Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: databrew.profile-job-run-past-its-timeout-ends-timeout
Issue-Shape-Id: com.amazonaws.databrew#AWSGlueDataBrew
Issue-Key: databrew.profile-job-run-past-its-timeout-ends-timeout|run#37|AssertionError|message.startswith("The job ") and message.endswith(" wasn't found.") and job in message
Issue-Commit: b2677d012a4deabed94fa0e0d83acce5f11a2875

# databrew: ListJobRuns' not-found refusal words the missing job with the bare kind ("Job <name> wasn't found.") instead of AWS's definite-article sentence ("The job <name> wasn't found.")

> _Note: this issue was identified against the code base at commit `b2677d012a4deabed94fa0e0d83acce5f11a2875`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListJobRuns

## Description
This bundle carries 1 CAUSE, in the databrew emulator, grounded in the failing behavioral check listed under it. The open databrew bundle 20261127T114724Z-databrew-4-net-new-causes-startjobrun-admits-a.md does not cover it (its four causes are the concurrent-run ConflictException, Timeout/TIMEOUT enforcement, the Ruleset scaffold and the SendProjectSessionAction scaffold). The fixed issue 20261127T100937Z-databrew-not-found-and-validation-messages-diverge-from.md reworded the DescribeJobRun/PublishRecipe sites only; the ListJobRuns site is net new and its call is NOT left refused by that fix (the refusal itself is the correct one — only its wording diverges), so this is a new defect, not a reopen.

Cause 1 of 1 — ListJobRuns on a job that does not exist (here, one just deleted) refuses with the right status and error code but the wrong message form: it states the bare capitalised resource kind where DataBrew states the definite article with the kind in lower case.
AWS: Smithy: ListJobRuns GET /jobs/{Name}/jobRuns, Name a required httpLabel (JobName, len 1..240), output JobRuns (required) + NextToken; modeled errors ResourceNotFoundException (HTTP 404) and ValidationException (HTTP 400). The model documents only the error class ("One or more resources can't be found."), so the message is recorded behavior only: the refusal is HTTP 404, code ResourceNotFoundException, and the message is the definite-article sentence whose FIXED text is 'The job ' + " wasn't found." (note the terminating period), with the single VARIABLE part being the job name taken verbatim from the request's Name path label — i.e. "The job <Name> wasn't found.". This is the same form the sibling run lookup DescribeJobRun already serves for a missing job; a name no DataBrew job was ever created under, and a name whose job was deleted, are both refused this way.
Emulator: the refusal is 404 ResourceNotFoundException (correct) but the message is the bare-kind sentence "Job <Name> wasn't found." — a client reading it sees the kind capitalised and no article. The handler builds it with crate::state::not_found_message("Job", &input.name), which resolves the form by RESOURCE KIND alone; "Job" is not in DEFINITE_ARTICLE_NOT_FOUND_KINDS, so it falls to NotFoundForm::KindSentence. The per-SITE override table that already carries ("DescribeJobRun", "Job", ArticleSentence) has no row for ListJobRuns, and ListJobRuns does not go through not_found_message_stated_by at all.
Why: the not-found message is part of the refusal contract a client can act on. Code, tests and operator tooling that match DataBrew's sentence (a log scraper or an error classifier keying on "The job " ... " wasn't found.", or a pair of handlers that must agree between DescribeJobRun and ListJobRuns) mis-handle the emulator's answer: the two run-lookup operations disagree with each other in the emulator where AWS words them identically, so a client cannot normalise a missing-job diagnosis across them.
Fix: ListJobRuns' handler not-found refusal (services/service-com-amazonaws-databrew-awsgluedatabrew/src/ops/list_job_runs.rs) must state the refusal through the per-site wording table in crate::state (src/state.rs) rather than the kind-only default — i.e. the run-lookup sites that address a missing JOB share one form. Whether that is a new SITE_NOT_FOUND_FORMS row for ListJobRuns or making the article form the job kind's own form is a wording-model decision; the requirement is that ListJobRuns answers the definite-article sentence above.
Traces: databrew.profile-job-run-past-its-timeout-ends-timeout.

## Evidence
Replay of behavioral suite simparity-behavioral-aws-v1 against this checkout (emulator up and serving; databrew scored 15/19, 4 failed, of which two are OWNED by 20261127T114724Z-databrew-4-net-new-causes-startjobrun-admits-a.md).

Cause 1:
- [mismatch] databrew.profile-job-run-past-its-timeout-ends-timeout. The check creates a dataset and a profile job, runs it, observes the run reach TIMEOUT, then DeleteJob and calls ListJobRuns(Name=<the deleted job>). It asserts the refusal's code is ResourceNotFoundException (it is) and that the message starts with 'The job ' and ends with " wasn't found." with the job name in between. Harness output:
    AssertionError: ListJobRuns on the deleted job: "Job sim2real-behav-brewto-job-fb620a11f5ee wasn't found.", want the name between 'The job ' and '.'
  The job name in that line is the check's per-run generated name and is NOT part of the requirement — the requirement is the surrounding fixed text 'The job ' / " wasn't found." with the request's Name filled in.
- Source: services/service-com-amazonaws-databrew-awsgluedatabrew/src/ops/list_job_runs.rs lines 165-172 — `if !store.jobs.contains_key(&input.name) { ... message: Some(crate::state::not_found_message("Job", &input.name)) }`.
- Source: services/service-com-amazonaws-databrew-awsgluedatabrew/src/state.rs lines 67-79 (stated_not_found: NotFoundForm::KindSentence renders "{kind} {identifier} wasn't found.", ArticleSentence renders "The {kind lowercased} {identifier} wasn't found."), lines 118-130 (kind_not_found_form, kind-only), lines 145-147 (not_found_message) and lines 161-169 (SITE_NOT_FOUND_FORMS, which carries ("DescribeJobRun", "Job", ArticleSentence) but no ListJobRuns row).
- Corroboration that the sibling site already serves the owed form: DescribeJobRun of a missing job is routed through not_found_message_stated_by and renders ArticleSentence, so the emulator serves two different sentences for the same missing-job condition depending on which run lookup is called.

## Steps to Reproduce
Boot the emulator from this checkout and point an AWS Glue DataBrew client (plus S3 and IAM, for the fixtures) at it.

Cause 1 — ListJobRuns not-found wording:
1. Create an S3 bucket with a CSV object, an IAM role DataBrew can assume for it, and a dataset over that object.
2. CreateProfileJob(Name=<job>, DatasetName=<dataset>, RoleArn=<role>, OutputLocation={Bucket:<bucket>,Key:'profile/'}, LogSubscription='DISABLE', MaxRetries=0, Timeout=1).
3. StartJobRun(Name=<job>) and poll DescribeJobRun until the run is terminal.
4. DeleteJob(Name=<job>).
5. ListJobRuns(Name=<job>).
   Emulator: HTTP 404, code ResourceNotFoundException, message "Job <job> wasn't found."
   AWS: HTTP 404, code ResourceNotFoundException, message "The job <job> wasn't found."
6. For contrast, DescribeJobRun(Name=<job>, RunId=<any>) on the same deleted job: the emulator already answers "The job <job> wasn't found.", so the two lookups disagree.
7. Also check a name that was never created: ListJobRuns(Name=<never-created name>) must answer the same definite-article sentence.

Equivalently: replay behavioral check databrew.profile-job-run-past-its-timeout-ends-timeout.
