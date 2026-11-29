Issue-Source: trace-sweep-divergence
Issue-Trace: customer-profiles-get-stream-for-segments-not-found-without-an-associated-stream
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: customer-profiles-get-stream-for-segments-not-found-without-an-associated-stream customer-profiles-stop-upload-job-refuses-a-job-that-was-never-started customer-profiles-stop-upload-job-unknown-job
Issue-Shape-Id: com.amazonaws.customerprofiles#CustomerProfiles_20200815
Issue-Key: customer-profiles|GetStreamForSegments|4xx->4xx|$.Message
Issue-Key: customer-profiles|StopUploadJob|4xx->4xx|$.Message
Issue-Commit: 7e1fe40398b551e143940f3bb8e46c9205199f35

# customer-profiles refusal messages diverge from AWS wording on GetStreamForSegments and StopUploadJob

> _Note: this issue was identified against the code base at commit `7e1fe40398b551e143940f3bb8e46c9205199f35`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StopUploadJob

## Description
Three distinct refusal-path defects in the customer-profiles emulator. In every one the HTTP status and the exception class are correct, but the exception MESSAGE is worded by the emulator instead of by AWS, so the only thing a client can key on to distinguish the refusal is wrong. THIS ISSUE HAS 3 CAUSES; all three must be fixed before it is closed.

Cause 1 of 3: GetStreamForSegments words its unknown-domain message differently from AWS.
AWS: Smithy GetStreamForSegments -> http {method: GET, uri: /domains/{DomainName}/segment-streams, code: 200}; input DomainName is an @httpLabel, @required `name` (@length min 1 max 64, @pattern ^[a-zA-Z0-9_-]+$); modeled errors include ResourceNotFoundException (client, httpError 404, member Message). Recorded behavior for a DomainName that names no domain: status 404 with Message 'Domain with name <DomainName> could not be found'. Fixed text: 'Domain with name ' ... ' could not be found'; the single variable part is the DomainName taken verbatim from the request URI label (the probe domain name in the recording is only one such value).
Emulator: status 404 and ResourceNotFoundException (both correct) but Message 'Domain <DomainName> is not found' - different fixed text on both sides of the interpolated name.
Why: a client or test that branches on AWS's not-found wording to tell 'no such domain' apart from 'domain exists but has no associated stream' does not recognise the refusal; the status code is identical, so the divergence only surfaces as a wrong-message failure deep in client code or as a failing exact-match assertion.
Fix: GetStreamForSegments' handler / its ResourceNotFoundException construction - emit AWS's fixed wording around the request's DomainName.
Traces: customer-profiles-get-stream-for-segments-not-found-without-an-associated-stream#task#4.

Cause 2 of 3: StopUploadJob's wrong-state refusal is emulator-worded instead of AWS-worded.
AWS: Smithy StopUploadJob -> http {method: PUT, uri: /domains/{DomainName}/upload-jobs/{JobId}/stop, code: 200}; modeled errors include BadRequestException (client, httpError 400, member Message). Recorded behavior for a job that is not running: status 400 with Message 'Job is not in progress and cannot be stopped'. That message is entirely FIXED text - it interpolates nothing from the request or from state, in particular neither the JobId nor the job's current status value.
Emulator: status 400 and BadRequestException (correct) but Message 'Job status is not in IN_PROGRESS status and cannot be stopped' - its own wording, built around the UploadJobStatus enum literal rather than AWS's text.
Why: clients that distinguish 'wrong state' from 'not found' by message text mis-classify the refusal, and operators reading logs see a message AWS never produces. A message naming the enum literal also implies the emulator reports the observed status, which AWS does not do here.
Fix: StopUploadJob's state-transition validation / error construction - emit AWS's fixed BadRequestException text with no interpolation.
Traces: customer-profiles-stop-upload-job-refuses-a-job-that-was-never-started#task#3, customer-profiles-stop-upload-job-unknown-job#task#4.

Cause 3 of 3: StopUploadJob's unknown-job message is emulator-worded and leaks the domain name.
AWS: Smithy StopUploadJob -> input DomainName and JobId are both @httpLabel @required; modeled errors include ResourceNotFoundException (client, httpError 404, member Message). Recorded behavior for a JobId that names no upload job: status 404 with Message 'Upload Job with Id <JobId> not found'. Fixed text: 'Upload Job with Id ' ... ' not found'; the single variable part is the JobId taken verbatim from the request URI label. The DomainName is NOT part of the message.
Emulator: status 404 and ResourceNotFoundException (correct) but Message 'The upload job <JobId> does not exist in domain <DomainName>' - entirely different fixed text, and it additionally interpolates the request's DomainName, which AWS's message does not contain.
Why: exact-match assertions on AWS's not-found text fail, and message-matching client logic that separates a missing job from a missing domain mis-routes, because the emulator's text mentions the domain in the job-not-found case.
Fix: StopUploadJob's job lookup / ResourceNotFoundException construction - emit AWS's fixed wording interpolating only the JobId.
Traces: customer-profiles-stop-upload-job-refuses-a-job-that-was-never-started#task#5, customer-profiles-stop-upload-job-refuses-a-job-that-was-never-started#task#6, customer-profiles-stop-upload-job-unknown-job#task#3.

No open issue covers any of these three. The related open issue 'customer-profiles error responses diverge from AWS: wrong exception messages and a whole-request 404 instead of per-item batch failure' (20261127T100509Z-customer-profiles-error-responses-diverge-from-aws-wrong.md) carries the same FAMILY of defect but on BatchPutProfileObject / DeleteProfileObject / ListProfileObjects / PutProfileObject only, and does not touch GetStreamForSegments or StopUploadJob. 'customer-profiles read responses serialize timestamps with sub-second precision and omit a recorded Stats member' owns the GetDomain / GetUploadJob timestamp divergences in the same fixtures and is unrelated to these message texts.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up; /__admin/health answered 200 and the data listener accepts). 219 steps, 189 passed, 29 mismatched.

Cause 1 - GetStreamForSegments, fixture customer-profiles-get-stream-for-segments-not-found-without-an-associated-stream step task#4: verdict mismatch, status 404 expected and 404 actual; $.Message value_mismatch - expected 'Domain with name sim2real-probe-cp-nodom-9b52efd6 could not be found', got 'Domain sim2real-probe-cp-nodom-9b52efd6 is not found'. (sim2real-probe-cp-nodom-9b52efd6 is that run's requested DomainName, not a requirement; the fixed text around it is.)

Cause 2 - StopUploadJob, fixture customer-profiles-stop-upload-job-refuses-a-job-that-was-never-started step task#3 (cluster also covers customer-profiles-stop-upload-job-unknown-job#task#4): verdict mismatch, status 400 both sides; $.Message value_mismatch - expected 'Job is not in progress and cannot be stopped', got 'Job status is not in IN_PROGRESS status and cannot be stopped'. Whole message is fixed text on both sides.

Cause 3 - StopUploadJob, fixture customer-profiles-stop-upload-job-refuses-a-job-that-was-never-started step task#5 (cluster also covers the same fixture's task#6 and customer-profiles-stop-upload-job-unknown-job#task#3): verdict mismatch, status 404 both sides; $.Message value_mismatch - expected 'Upload Job with Id sim2real-probe-nojob-538ece61 not found', got 'The upload job sim2real-probe-nojob-538ece61 does not exist in domain sim2real-probe-cp-stop-49ca54ad'. sim2real-probe-nojob-538ece61 is the requested JobId and sim2real-probe-cp-stop-49ca54ad the requested DomainName for that run; the requirement is that only the JobId appears, inside AWS's fixed text.

Model evidence: smithy_query query=operation operation=GetStreamForSegments,StopUploadJob,GetUploadJob on services/service-com-amazonaws-customerprofiles-customerprofiles-20200815/smithy-model/com-amazonaws-customerprofiles-customerprofiles-20200815.json - confirms the HTTP bindings above and that both operations model ResourceNotFoundException (404) and BadRequestException (400) with a Message member.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1).
3. Cause 1: replay fixture customer-profiles-get-stream-for-segments-not-found-without-an-associated-stream, step task#4 - GET /domains/{DomainName}/segment-streams for a DomainName that no CreateDomain call created. Expect 404 ResourceNotFoundException with Message 'Domain with name <DomainName> could not be found'; the emulator answers 'Domain <DomainName> is not found'.
4. Cause 2: replay fixture customer-profiles-stop-upload-job-refuses-a-job-that-was-never-started, step task#3 - PUT /domains/{DomainName}/upload-jobs/{JobId}/stop for an upload job that exists but was never started (status not IN_PROGRESS). Expect 400 BadRequestException with Message exactly 'Job is not in progress and cannot be stopped'.
5. Cause 3: replay fixture customer-profiles-stop-upload-job-refuses-a-job-that-was-never-started, step task#5 - PUT /domains/{DomainName}/upload-jobs/{JobId}/stop for a JobId that names no upload job in the domain. Expect 404 ResourceNotFoundException with Message 'Upload Job with Id <JobId> not found', with no mention of the domain.
6. Re-replay all of customer-profiles-get-stream-for-segments-not-found-without-an-associated-stream#task#4, customer-profiles-stop-upload-job-refuses-a-job-that-was-never-started#task#3, #task#5 and #task#6, and customer-profiles-stop-upload-job-unknown-job#task#3 and #task#4; all three causes must pass before closing.
