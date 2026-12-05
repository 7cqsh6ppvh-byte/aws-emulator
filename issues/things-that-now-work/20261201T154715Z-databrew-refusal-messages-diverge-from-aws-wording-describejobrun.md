Issue-Source: trace-sweep-divergence
Issue-Trace: databrew-describe-job-run-unknown-run-and-job-not-found
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: databrew-describe-job-run-unknown-run-and-job-not-found databrew-send-project-session-action-input-validation
Issue-Shape-Id: com.amazonaws.databrew#AWSGlueDataBrew
Issue-Key: databrew|DescribeJobRun|4xx->4xx|$.Message
Issue-Key: databrew|SendProjectSessionAction|4xx->4xx|$.message
Issue-Commit: a2f1c572971a90e9e7d01dadb277bacac016a5c2

# databrew refusal messages diverge from AWS wording: DescribeJobRun's 404 drops the runId and the ClientSessionId pattern message echoes a sensitive value

> _Note: this issue was identified against the code base at commit `a2f1c572971a90e9e7d01dadb277bacac016a5c2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeJobRun

## Description
This bundle carries 2 CAUSES, both in the databrew emulator. Each returns the HTTP status and the error shape AWS returns; what diverges is the error MESSAGE text, which is itself a requirement. The previously filed wire issue '20261127T100937Z-databrew-not-found-and-validation-messages-diverge-from.md' is RESOLVED (status fixed) and so covers neither of these: Cause 1 is the same message class still diverging after that fix (the handler now serves a different non-AWS sentence), and Cause 2 was not in it at all. The other open databrew issues are different faults: '20261127T100937Z-databrew-profile-job-reads-listing-and-delete-404.md' is about PROFILE jobs never being stored (it owns the 2xx->404 steps of these same fixtures, not the message wording), and '20261127T114724Z-databrew-4-net-new-causes-startjobrun-admits-a.md' is about StartJobRun concurrency, Timeout enforcement and the Ruleset/SendProjectSessionAction 501 scaffolds — not about the pre-handler validation message Cause 2 is about.

Cause 1 of 2 — DescribeJobRun's ResourceNotFoundException names only the job and loses the runId, instead of DataBrew's (job name, runId) pair sentence.
AWS: Smithy: DescribeJobRun GET /jobs/{Name}/jobRun/{RunId}, with BOTH Name (JobName, length 1..240) and RunId (JobRunId, length 1..255) required httpLabel members; modeled errors ResourceNotFoundException (httpError 404, member Message) and ValidationException (400). Because a run is addressed by the pair, the 404 names both halves. Recorded behavior only: the message's fixed text is 'Job Run with job name: ' + ' and runId: ' + ' was not found.' and its ONLY variable parts are the request's Name and RunId, i.e. 'Job Run with job name: <Name> and runId: <RunId> was not found.' The recording serves that one sentence whether the job itself is absent or only the run id is unknown, so the message never tells the caller which half failed to resolve.
Emulator: answers 404 ResourceNotFoundException (correct status and shape) with $.Message = 'The job <Name> wasn't found.' — the single-resource, definite-article sentence for a job miss, with the runId the request carried dropped entirely. services/service-com-amazonaws-databrew-awsgluedatabrew/src/ops/describe_job_run.rs lines 190-222 deliberately split the refusal in two: the job-missing branch builds crate::state::not_found_message_stated_by(Self::NAME, "Job", &input.name) (lines 197-208, rendered by the per-kind/per-site wording tables at src/state.rs lines 40-119), and only the run-missing branch calls crate::state::job_run_not_found_message(name, run_id). AWS words both with the pair sentence.
Why: a client that surfaces, logs or matches on the ResourceNotFoundException message when polling a job run (a dashboard, a retry predicate, a user-facing error) is shown text AWS never produces, and loses the run id from the message — so an operator cannot tell WHICH run was not found from the error, and message-matching code written against AWS does not fire.
Fix: DescribeJobRun's handler error construction (describe_job_run.rs) — build the one pair message from the request's Name and RunId for BOTH not-found branches instead of routing the job-missing branch through the generic single-resource not-found wording helper in crate::state.
Traces: databrew-describe-job-run-unknown-run-and-job-not-found#task#8.

Cause 2 of 2 — the ClientSessionId @pattern ValidationException message interpolates the rejected value, which AWS omits because the member is @sensitive.
AWS: Smithy: SendProjectSessionAction PUT /projects/{Name}/sendProjectSessionAction; input member ClientSessionId targets ClientSessionId with length 1..255, pattern ^[a-zA-Z0-9][a-zA-Z0-9-]*$ and sensitive: true; modeled errors ValidationException (httpError 400, member `message`), ConflictException (409), ResourceNotFoundException (404). AWS's framework validation sentence normally quotes the rejected value, but for a @sensitive member the value segment is omitted so the secret is not echoed back: the fixed text is '1 validation error detected: Value at ' + QUOTED MEMBER PATH + ' failed to satisfy constraint: Member must satisfy regular expression pattern: ' + the pattern, with the member path taken from the request ('clientSessionId') and the pattern taken from the model (^[a-zA-Z0-9][a-zA-Z0-9-]*$) — there is NO "Value '<x>'" fragment. Recorded 400 response confirms this wording exactly.
Emulator: answers 400 with the right code and the right constraint clause but inserts the value segment: "1 validation error detected: Value '<the rejected ClientSessionId>' at 'clientSessionId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[a-zA-Z0-9][a-zA-Z0-9-]*$". The rejected value is reproduced verbatim from the request (the replayed step rejected a leading-hyphen session id and the emulator printed it), so the message both diverges from AWS's text and echoes a member the model marks sensitive.
Why: two things break. A client matching or asserting on the message sees an extra value fragment AWS never sends. And the sensitivity contract is violated: a client session id is a credential-like opaque token, and it now lands in error payloads, logs and traces that AWS deliberately keeps it out of — code hardened against AWS's redaction suddenly leaks it.
Fix: the service's centralized request-validation layer that renders constraint ValidationException messages before the handler runs (the deserialize -> validate step for the databrew crate) — it must consult the target shape's @sensitive trait and emit the value-less 'Value at '<member>' failed to satisfy constraint: ...' form for sensitive members, while keeping the value-bearing form for non-sensitive ones.
Traces: databrew-send-project-session-action-input-validation#task#9.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, /__admin/health 200; 160 steps, 126 passed, 34 mismatched, 6 divergence clusters — the other 4 clusters are owned by 20261127T100937Z-databrew-profile-job-reads-listing-and-delete-404.md).

Cause 1 — databrew-describe-job-run-unknown-run-and-job-not-found#task#8, DescribeJobRun: status 404 expected AND returned, so only the body diverges. $.Message value_mismatch: expected 'Job Run with job name: <job name> and runId: <run id> was not found.' (the recorded step carried job name sim2real-probe-databrew-pj-c24f25f3 and runId db_9f3e7619482a90abc1f14e66 — those two values are the message's variable parts, filled from the request, and are not themselves the requirement), got "The job <job name> wasn't found." — the runId is absent from the emulator's message. Source: services/service-com-amazonaws-databrew-awsgluedatabrew/src/ops/describe_job_run.rs lines 197-208 (job-missing branch -> not_found_message_stated_by("Job", name)) vs lines 213-221 (run-missing branch -> job_run_not_found_message(name, run_id)); the wording forms it selects between are src/state.rs lines 42-119.

Cause 2 — databrew-send-project-session-action-input-validation#task#9, SendProjectSessionAction: status 400 expected AND returned. $.message value_mismatch: expected "1 validation error detected: Value at 'clientSessionId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[a-zA-Z0-9][a-zA-Z0-9-]*$", got "1 validation error detected: Value '<the rejected session id>' at 'clientSessionId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[a-zA-Z0-9][a-zA-Z0-9-]*$" (the replayed request's value was the leading-hyphen string '-leading-hyphen'; the fixed text is everything except that value and the member path, and the pattern comes from the model). Model evidence: smithy_query reports ClientSessionId with pattern ^[a-zA-Z0-9][a-zA-Z0-9-]*$ and sensitive: true.

## Steps to Reproduce
Boot the emulator from this checkout and point an AWS DataBrew client at it.

Cause 1 — DescribeJobRun not-found wording:
1. Call DescribeJobRun(Name=<any job name>, RunId=<any run id>) for a run that does not exist (either a job name the account holds nothing under, or an existing job with an unminted run id).
2. Emulator: 404 ResourceNotFoundException with Message 'The job <Name> wasn't found.' (job-missing branch). AWS: 404 ResourceNotFoundException with Message 'Job Run with job name: <Name> and runId: <RunId> was not found.' for both branches, always carrying the run id the request asked about.

Cause 2 — sensitive-value echo in the validation message:
3. Call SendProjectSessionAction(Name=<any project name>, ClientSessionId=<a value violating ^[a-zA-Z0-9][a-zA-Z0-9-]*$, e.g. one starting with a hyphen>, RecipeStep=<any valid step>).
4. Emulator: 400 ValidationException whose message contains "Value '<the rejected session id>' at 'clientSessionId' ...". AWS: 400 ValidationException reading "1 validation error detected: Value at 'clientSessionId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[a-zA-Z0-9][a-zA-Z0-9-]*$" — no value fragment, because ClientSessionId is @sensitive.

Equivalently: replay fixtures databrew-describe-job-run-unknown-run-and-job-not-found (step task#8) and databrew-send-project-session-action-input-validation (step task#9).
