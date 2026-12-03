Issue-Source: trace-sweep-divergence
Issue-Trace: connecthealth-patient-insights-job-read-rejects-malformed-identifiers
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: connecthealth-patient-insights-job-read-rejects-malformed-identifiers connecthealth-patient-insights-runtime-refuses-deleted-domain
Issue-Shape-Id: com.amazonaws.connecthealth#ConnectHealth
Issue-Key: connecthealth|GetPatientInsightsJob|4xx->4xx|$.Message
Issue-Commit: d657e50138b52ef6ce938c94a2ad760333d649a7

# connecthealth patient-insights runtime refuses an unresolvable domainId with the grammar-failure sentence 'Domain is not valid.' instead of 'Domain cannot be found for this account.'

> _Note: this issue was identified against the code base at commit `d657e50138b52ef6ce938c94a2ad760333d649a7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPatientInsightsJob

## Description
One root cause, in the domain-resolution step shared by the patient-insights runtime handlers (the operations bound to endpoint hostPrefix 'runtime.'). The emulator collapses two distinct refusal classes onto one sentence: the DomainId grammar failure and the domain that is well-formed but not resolvable for the calling account (never allocated, or already deleted).

Cause 1 of 1: GetPatientInsightsJob called with a syntactically VALID domainId that the account cannot resolve is refused 403 with the message 'Domain is not valid.' instead of AWS's account-scoped sentence 'Domain cannot be found for this account.'

AWS: Smithy (services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json) models GetPatientInsightsJob as GET /domain/{domainId}/patient-insights-job/{jobId}, http code 200, @readonly, endpoint hostPrefix 'runtime.'; input domainId -> DomainId @required @httpLabel @length(min 20, max 25) @pattern ^(hai-|dom-)[a-z0-9]+$ and jobId -> JobId @required @httpLabel @length(1,36); modelled errors AccessDeniedException (errorKind client, httpError 401), InternalServerException (server, 500, retryable), ResourceNotFoundException (client, 404), ThrottlingException (429, throttling), ValidationException (client, 400). The model does not word any refusal, so the wording is recorded behavior only. Recorded behavior for this class: HTTP 403 with the body member $.Message holding the sentence 'Domain cannot be found for this account.' The ENTIRE sentence is FIXED text — nothing is interpolated into it: no domain id, no job id, no account id, no member path. AWS deliberately neither confirms nor names the domain on the runtime path, because the refusal is account-scoped authorization rather than an existence answer. The distinct sentence 'Domain is not valid.' is the recorded refusal for a DIFFERENT class on this same path — a domainId that fails the DomainId grammar above — and the two sentences are not interchangeable.

Emulator: for a well-formed, unresolvable domainId the emulator answers the right status (403, matching the recording) but serves $.Message = 'Domain is not valid.' — the grammar-failure sentence — on GetPatientInsightsJob. The same wrong sentence is served on the same operation for a domain whose DeleteDomain has completed (the second member of this divergence cluster, fixture connecthealth-patient-insights-runtime-refuses-deleted-domain step task#8), which is why this is one resolution-step defect rather than two handler defects.

Why: the error message is a requirement. A client (or an operator reading logs) that distinguishes 'the domain id you sent is malformed — fix the request' from 'this domain is not, or is no longer, yours — re-provision or check credentials' matches on AWS's sentence; against the emulator it gets the malformed-input diagnosis for an identifier that is perfectly well formed, and never matches the account-scoped sentence at all. Because the emulator uses one sentence for both classes, no client can tell them apart.

Fix: the shared runtime-endpoint domain-resolution step in front of the patient-insights handlers of the connecthealth service crate (GetPatientInsightsJob, and StartPatientInsightsJob which goes through the same step) — a domainId that satisfies the DomainId length/pattern constraints but does not resolve for the caller (never allocated, or deleted) must be refused with the fixed message 'Domain cannot be found for this account.' with nothing interpolated, while 'Domain is not valid.' stays reserved for the DomainId grammar failure. The control-plane GetDomain/DeleteDomain surface keeps its own separate not-found wording.

Related open issues that do NOT carry this wire replay key (so this divergence is net-new): 20261202T113909Z-connecthealth-the-deleted-domain-refusal-on-the-patient.md records the same sentence from the BEHAVIORAL corpus (check connecthealth.patient-insights-job-unreachable-after-domain-deleted) and 20261127T230030Z-connecthealth-a-deleted-domain-s-patient-insights-calls.md describes the error-code part of the deleted-domain path; neither is bound to these fixture steps, and the wire corpus reports this cluster as unowned.

Traces: connecthealth-patient-insights-job-read-rejects-malformed-identifiers#task#5 (representative) and connecthealth-patient-insights-runtime-refuses-deleted-domain#task#8.

## Evidence
Wire corpus simparity-wire-aws-v1 replayed against the emulator built from this checkout: emulator_up=true, bootstrap_signal=false, 13 fixtures replayed, 117 steps, 101 passed, 16 mismatched, 0 errored, 0 blocked, score 86.3%, 10 divergence clusters. connecthealth is bootstrapped (get_bootstrap_status reports service-com-amazonaws-connecthealth-connecthealth; the pending set is empty). Nine of the ten clusters are reported owned by open issues and skipped; this is the only unowned cluster (owned_by: [], stub_path: '').

Divergence cluster (divergence_key service=connecthealth|GetPatientInsightsJob|status=403->403|keys=$.Message), affected_count 2:
  fixture connecthealth-patient-insights-job-read-rejects-malformed-identifiers step task#5
  fixture connecthealth-patient-insights-runtime-refuses-deleted-domain step task#8

  expected: HTTP 403, $.Message = 'Domain cannot be found for this account.'
  actual:   HTTP 403, $.Message = 'Domain is not valid.'

The HTTP status matches (403 expected, 403 served); the sole divergence is the message text. Message anatomy: the expected sentence 'Domain cannot be found for this account.' is entirely fixed text with no variable part — no domain id, job id, account id or member path is interpolated — so it must be reproduced verbatim. The sentence the emulator serves, 'Domain is not valid.', is likewise fixed text, but it belongs to the DomainId grammar-failure class and must keep being served only for that class.

Model citations used (services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json): GetPatientInsightsJob GET /domain/{domainId}/patient-insights-job/{jobId}, code 200, @readonly, hostPrefix 'runtime.'; domainId -> DomainId @required @httpLabel @length(20,25) @pattern ^(hai-|dom-)[a-z0-9]+$; jobId -> JobId @required @httpLabel @length(1,36); errors AccessDeniedException 401 / InternalServerException 500 retryable / ResourceNotFoundException 404 / ThrottlingException 429 / ValidationException 400.

## Steps to Reproduce
Boot the emulator from this checkout and re-replay the wire corpus simparity-wire-aws-v1, or by hand against the connecthealth endpoint:

1. Replay fixture connecthealth-patient-insights-job-read-rejects-malformed-identifiers and watch step task#5: GetPatientInsightsJob on the runtime host prefix with a domainId that satisfies DomainId (@length 20-25, ^(hai-|dom-)[a-z0-9]+$) but was never allocated to the account, and any jobId within @length(1,36).
   Expect: HTTP 403 with $.Message exactly 'Domain cannot be found for this account.' (whole sentence fixed, nothing interpolated).
   Observe: HTTP 403 with $.Message 'Domain is not valid.'
2. Replay fixture connecthealth-patient-insights-runtime-refuses-deleted-domain and watch step task#8: CreateDomain, start and poll a patient-insights job, DeleteDomain, then GetPatientInsightsJob naming the deleted domainId and that jobId.
   Expect: the identical 403 and the identical fixed message 'Domain cannot be found for this account.'
   Observe: $.Message 'Domain is not valid.'
3. Control that must keep passing after the fix: GetPatientInsightsJob with a domainId that is correctly sized but FAILS the ^(hai-|dom-)[a-z0-9]+$ grammar must still be refused with the distinct sentence 'Domain is not valid.' Do not fix steps 1-2 by widening the account-scoped sentence over the grammar-failure class.
4. Control: StartPatientInsightsJob on the same deleted/unresolvable domain goes through the same resolution step and must take the same account-scoped sentence; verify it explicitly after the fix.
