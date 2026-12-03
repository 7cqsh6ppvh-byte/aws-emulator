Issue-Source: trace-sweep-divergence
Issue-Trace: connecthealth-patient-insights-runtime-refuses-deleted-domain
Issue-Step: task#9
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: connecthealth-patient-insights-runtime-refuses-deleted-domain
Issue-Shape-Id: com.amazonaws.connecthealth#ConnectHealth
Issue-Key: connecthealth|StartPatientInsightsJob|4xx->4xx|$.Message
Issue-Commit: 32a30a0a3f063386e39b1f85734dbe6f48234104

# connecthealth StartPatientInsightsJob refuses an unresolvable domain with the grammar sentence instead of the account-scoped one

> _Note: this issue was identified against the code base at commit `32a30a0a3f063386e39b1f85734dbe6f48234104`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartPatientInsightsJob

## Description
One cause, in the domain-resolution step the patient-insights RUNTIME write path uses (operations bound to endpoint hostPrefix 'runtime.'). The emulator collapses two distinct refusal classes onto a single sentence on StartPatientInsightsJob: the DomainId grammar failure and the domain that is well-formed but not resolvable for the calling account (never allocated, or already deleted).

Cause 1 of 1: StartPatientInsightsJob called with a syntactically VALID domainId that the account cannot resolve (here, a domain whose DeleteDomain has completed) is refused 403 with $.Message = 'Domain is not valid.' instead of AWS's account-scoped sentence 'Domain cannot be found for this account.'

AWS: Smithy (services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json) models StartPatientInsightsJob as POST /domain/{domainId}/patient-insights-job, http code 200, endpoint hostPrefix 'runtime.'; input domainId -> DomainId @required @httpLabel @length(min 20, max 25) @pattern ^(hai-|dom-)[a-z0-9]+$, plus required patientContext, insightsContext, encounterContext, userContext, inputDataConfig, outputDataConfig and an @idempotencyToken clientToken; modelled errors AccessDeniedException (client, httpError 401), ConflictException (client, 409), InternalServerException (server, 500, retryable), ResourceNotFoundException (client, 404), ThrottlingException (429, throttling), ValidationException (client, 400). The model words no refusal text, so the wording is recorded behavior only. Recorded behavior for this class: HTTP 403 with body member $.Message holding the sentence 'Domain cannot be found for this account.' That ENTIRE sentence is FIXED text — nothing is interpolated into it: no domain id, no job id, no account id, no member path — because the runtime path answers an account-scoped authorization refusal rather than an existence answer, and deliberately does not name the domain. The distinct sentence 'Domain is not valid.' is the recorded refusal for a DIFFERENT class on this same path — a domainId that fails the DomainId length/pattern grammar — and the two sentences are not interchangeable.

Emulator: for a well-formed but unresolvable (deleted) domainId the emulator answers the correct status (403, matching the recording) but serves $.Message = 'Domain is not valid.', the grammar-failure sentence, on StartPatientInsightsJob.

Why: the error message is a requirement. A client (or an operator reading logs) that distinguishes 'the domain id you sent is malformed — fix the request' from 'this domain is not, or is no longer, yours — re-provision or check credentials' matches on AWS's sentence. Against the emulator a perfectly well-formed identifier gets the malformed-input diagnosis, the account-scoped sentence is never produced at all, and because one sentence covers both classes no client can tell a request bug from a provisioning/authorization condition — so retry and remediation logic branches the wrong way.

Fix: the shared runtime-endpoint domain-resolution step in front of the patient-insights handlers of the connecthealth service crate, on the StartPatientInsightsJob path — a domainId that satisfies the DomainId @length(20,25)/@pattern ^(hai-|dom-)[a-z0-9]+$ constraints but does not resolve for the caller (never allocated, or deleted) must be refused with the fixed message 'Domain cannot be found for this account.' with nothing interpolated, while 'Domain is not valid.' stays reserved for the DomainId grammar failure. The control-plane GetDomain/DeleteDomain surface keeps its own separate not-found wording.

Related open issue that does NOT carry this wire replay key, so this cluster is net-new: 20261203T020745Z-connecthealth-patient-insights-runtime-refuses-an-unresolvable-domainid.md is bound to the GetPatientInsightsJob cluster (Issue-Key connecthealth|GetPatientInsightsJob|4xx->4xx|$.Message, Issue-Step task#5) and only mentions StartPatientInsightsJob as a post-fix control; the replay reports this StartPatientInsightsJob cluster as unowned (owned_by: [], stub_path: ''). Also related but not bound to this step: 20261202T113909Z-connecthealth-the-deleted-domain-refusal-on-the-patient.md (behavioral corpus) and 20261127T230030Z-connecthealth-a-deleted-domain-s-patient-insights-calls.md (error-code part of the deleted-domain path).

Traces: connecthealth-patient-insights-runtime-refuses-deleted-domain#task#9 (representative, affected_count 1).

## Evidence
Wire corpus simparity-wire-aws-v1 replayed against the emulator built from this checkout: emulator_up=true ('/__admin/health answered 200 and the :35501 data listener accepts'), bootstrap_signal=false, 13 fixtures replayed, 117 steps total, 102 passed, 15 mismatched, 0 errored, 0 blocked, score 87.2%, 9 divergence clusters. connecthealth is bootstrapped (get_bootstrap_status reports service-com-amazonaws-connecthealth-connecthealth; the pending set is empty). Eight of the nine clusters are reported owned by open issues and skipped; this is the only unowned cluster.

Divergence cluster, divergence_key service=connecthealth|StartPatientInsightsJob|status=403->403|keys=$.Message, affected_count 1:
  fixture connecthealth-patient-insights-runtime-refuses-deleted-domain step task#9

  expected: HTTP 403, $.Message = 'Domain cannot be found for this account.'
  actual:   HTTP 403, $.Message = 'Domain is not valid.'
  detail:   $.Message: value_mismatch (expected 'Domain cannot be found for this account.', got 'Domain is not valid.')

The HTTP status matches (403 expected, 403 served); the sole divergence is the message text. Message anatomy: the expected sentence 'Domain cannot be found for this account.' is entirely FIXED text with NO variable part — no domain id, job id, account id or member path is interpolated — so it must be reproduced verbatim. The sentence the emulator serves, 'Domain is not valid.', is likewise fixed text but belongs to the DomainId grammar-failure class and must keep being served only for that class.

Model citations used (services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json): StartPatientInsightsJob POST /domain/{domainId}/patient-insights-job, http code 200, endpoint hostPrefix 'runtime.'; domainId -> DomainId @required @httpLabel @length(20,25) @pattern ^(hai-|dom-)[a-z0-9]+$; required patientContext/insightsContext/encounterContext/userContext/inputDataConfig/outputDataConfig; clientToken @idempotencyToken; output jobArn (JobArn @length(20,200), pattern ^arn:aws[-a-z]*:health-agent:...), jobId (JobId @length(1,36)), creationTime (date-time); errors AccessDeniedException 401 / ConflictException 409 / InternalServerException 500 retryable / ResourceNotFoundException 404 / ThrottlingException 429 throttling / ValidationException 400.

## Steps to Reproduce
Boot the emulator from this checkout and re-replay the wire corpus simparity-wire-aws-v1, or exercise the connecthealth runtime endpoint by hand:

1. Replay fixture connecthealth-patient-insights-runtime-refuses-deleted-domain and watch step task#9: CreateDomain, start and poll a patient-insights job, DeleteDomain, then call StartPatientInsightsJob on the runtime host prefix naming the now-deleted domainId (which still satisfies DomainId @length(20,25) and ^(hai-|dom-)[a-z0-9]+$) with all required context/data-config members populated.
   Expect: HTTP 403 with $.Message exactly 'Domain cannot be found for this account.' (the whole sentence is fixed; nothing interpolated).
   Observe: HTTP 403 with $.Message 'Domain is not valid.'
2. Equivalent case without a delete: StartPatientInsightsJob with a well-formed domainId that was never allocated to the account must take the same 403 and the same fixed sentence.
3. Control that must keep passing after the fix: StartPatientInsightsJob with a domainId that is correctly sized but FAILS the ^(hai-|dom-)[a-z0-9]+$ grammar must still be refused with the distinct sentence 'Domain is not valid.' Do not fix step 1 by widening the account-scoped sentence over the grammar-failure class.
4. Control: the control-plane GetDomain/DeleteDomain not-found wording is separate and must not be changed by this fix.
