Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: connecthealth.start-patient-insights-job-nonexistent-domain-not-found
Issue-Shape-Id: com.amazonaws.connecthealth#ConnectHealth
Issue-Key: connecthealth|StartPatientInsightsJob|AccessDeniedException
Issue-Commit: 891c06f4d103326a0d3c791c99fa17fe10fd1eda

# connecthealth StartPatientInsightsJob: a never-allocated domainId is refused with the account-scoped sentence 'Domain cannot be found for this account.' instead of AWS's 'Domain is not valid.'

> _Note: this issue was identified against the code base at commit `891c06f4d103326a0d3c791c99fa17fe10fd1eda`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartPatientInsightsJob

## Description
One net-new root cause in the connecthealth patient-insights runtime write path.

Cause 1 of 1: StartPatientInsightsJob called with a syntactically valid domainId that was NEVER allocated to the calling account is refused with the correct error class (AccessDeniedException) but with the wrong message sentence.

AWS: Smithy (services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json) models StartPatientInsightsJob as POST /domain/{domainId}/patient-insights-job, success code 200, endpoint hostPrefix 'runtime.'; input domainId -> DomainId @required @httpLabel @length(min 20, max 25) @pattern ^(hai-|dom-)[a-z0-9]+$, with required patientContext/insightsContext/encounterContext/userContext/inputDataConfig/outputDataConfig and an @idempotencyToken clientToken; modelled errors AccessDeniedException (client, httpError 401), ConflictException (409), InternalServerException (500, retryable), ResourceNotFoundException (404), ThrottlingException (429, throttling), ValidationException (400). The model words no refusal text, so the wording is recorded behavior only. Recorded behavior for the NEVER-ALLOCATED domain class on this runtime path: error code AccessDeniedException with Error.Message exactly 'Domain is not valid.' The ENTIRE sentence is FIXED text: nothing is interpolated into it - no domainId, no account id, no member path - because the front door authorizes the resource ARN before confirming or denying the resource's existence (the anti-enumeration pattern IAM resource-ARN authorization uses), which is also why it must not echo the requested domainId.

Emulator: for a well-formed, never-created domainId ('dom-' + 20 digits, matching DomainId's length and pattern) the emulator serves the right error code (AccessDeniedException - that assertion passes) but Error.Message = 'Domain cannot be found for this account.' The check fails with: AssertionError: expected message 'Domain is not valid.', got 'Domain cannot be found for this account.'

Why: the error message is a requirement. 'Domain is not valid.' and 'Domain cannot be found for this account.' are two distinct recorded sentences on this surface, and the emulator now serves the second one where AWS serves the first. A client (or operator log matcher) that branches on AWS's wording to separate 'this domain id is not a valid/authorized domain for you' from the account-scoped not-found diagnosis takes the wrong branch, and no caller written against AWS text can match the emulator at all for this class. This also regresses a contract a previously fixed issue established: 20261029T183834Z-connecthealth-startpatientinsightsjob-answers-a-nonexistent-domain-404-resourcenotfoundexception.md Cause 1 specified exactly 'Domain is not valid.' (fixed text, no variable part) for this check; the error code half of that fix survives, the message half does not. The likely source of the regression is the broadening done for the DELETED-domain clusters (open issues 20261203T092824Z-connecthealth-startpatientinsightsjob-refuses-an-unresolvable-domain-with-the.md, 20261203T020745Z-connecthealth-patient-insights-runtime-refuses-an-unresolvable-domainid.md and 20261202T113909Z-connecthealth-the-deleted-domain-refusal-on-the-patient.md), none of which carries this behavioral check's replay key: the account-scoped sentence appears to have been applied to every unresolvable domainId rather than only to the class those recordings cover. The classes must be kept apart - a never-allocated domainId takes 'Domain is not valid.'

Fix: StartPatientInsightsJob's domainId resolution/authorization step in the connecthealth service crate (the shared runtime-endpoint domain-resolution step in front of the patient-insights handlers). A domainId that satisfies DomainId @length(20,25)/@pattern ^(hai-|dom-)[a-z0-9]+$ but was never allocated to the caller must be refused AccessDeniedException with the fixed message 'Domain is not valid.', with nothing interpolated. Do not do this by widening that sentence back over the deleted-domain class the open issues above describe: the fix has to discriminate the two unresolvable classes rather than collapse them in the other direction.

Traces: connecthealth.start-patient-insights-job-nonexistent-domain-not-found (the check's positive control - a real domain created in the same run, with an ACTIVE HealthLake datastore and a seeded FHIR Patient - accepted the identical job body and returned a jobId, so the request itself is valid and only the refusal wording diverges).

## Evidence
Suite: simparity-behavioral-aws-v1 replayed against the emulator built from this checkout. Total 26/35 passed (74.3%); mismatched 3, errored 6, skipped 0, unloadable 0, bootstrap_signal false. Per service: connecthealth 26/33 (79%), 7 failed; cloudformation__connecthealth 0/2 (0%), 2 failed. Six of the nine failing checks are marked OWNED by open issues and were skipped; this is the only unowned failure.

Failing check (verdict: mismatch) connecthealth.start-patient-insights-job-nonexistent-domain-not-found:

  Request: StartPatientInsightsJob(domainId='dom-' + '3'*20  # 24 chars, satisfies DomainId @length(20,25) and ^(hai-|dom-)[a-z0-9]+$, never created), clientToken=<unique>, patientContext={patientId, dateOfBirth, pronouns}, insightsContext={insightsType: PRE_VISIT}, encounterContext={encounterReason}, userContext={role, userId, specialty}, inputDataConfig={fhirServer.fhirEndpoint: <ACTIVE HealthLake datastore endpoint>, s3Sources:[{uri: s3://<bucket>/input.json}]}, outputDataConfig={s3OutputPath: s3://<bucket>/output/}.

  Expected: Error.Code AccessDeniedException (httpError 401 per the model) and Error.Message exactly 'Domain is not valid.'
  Actual:   Error.Code AccessDeniedException (matches) and Error.Message 'Domain cannot be found for this account.'

  Assertion from the check:
    assert msg == "Domain is not valid.", f"expected message 'Domain is not valid.', got {msg!r}"
    AssertionError: expected message 'Domain is not valid.', got 'Domain cannot be found for this account.'

Message anatomy: the expected sentence 'Domain is not valid.' is entirely FIXED text with NO variable part - no domainId, job id, account id or member path is interpolated - so it must be reproduced verbatim. The sentence the emulator serves, 'Domain cannot be found for this account.', is likewise fixed text but is the recorded wording for the account-scoped unresolvable class covered by the open deleted-domain issues, and the two are not interchangeable.

The check's earlier steps all passed in this run (S3 bucket + input object, HealthLake CreateFhirDatastore to ACTIVE, FHIR PUT/GET of the Patient, CreateDomain, and the positive-control StartPatientInsightsJob that returned a jobId), so the only divergence in the check is the refusal message.

Model citations used (services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json): StartPatientInsightsJob POST /domain/{domainId}/patient-insights-job, http code 200, endpoint hostPrefix 'runtime.'; domainId -> DomainId @required @httpLabel @length(20,25) @pattern ^(hai-|dom-)[a-z0-9]+$; clientToken @idempotencyToken; output jobArn (@length 20-200, ^arn:aws[-a-z]*:health-agent:...), jobId (@length 1-36), creationTime (date-time); errors AccessDeniedException 401 / ConflictException 409 / InternalServerException 500 retryable / ResourceNotFoundException 404 / ThrottlingException 429 throttling / ValidationException 400.

Bootstrap gate: connecthealth is bootstrapped (get_bootstrap_status reports service-com-amazonaws-connecthealth-connecthealth; the pending set is empty), so this is a fidelity finding and is filed.

## Steps to Reproduce
Boot the emulator from this checkout and re-replay connecthealth.start-patient-insights-job-nonexistent-domain-not-found, or exercise it by hand against the connecthealth runtime endpoint:

1. Create an S3 bucket and put an input object at key input.json.
2. healthlake CreateFhirDatastore(DatastoreTypeVersion='R4'), wait for DatastoreStatus ACTIVE, read DatastoreEndpoint, then SigV4-PUT a Patient resource at <endpoint>/Patient/sim2real-patient-1 and confirm GET <endpoint>/Patient/sim2real-patient-1 returns 200.
3. connecthealth CreateDomain(name=<unique>) -> domainId.
4. Positive control that must keep passing: StartPatientInsightsJob(domainId=<the real domainId>, clientToken=<unique>, patientContext/insightsContext/encounterContext/userContext populated, inputDataConfig.fhirServer.fhirEndpoint=<endpoint>, inputDataConfig.s3Sources=[s3://<bucket>/input.json], outputDataConfig.s3OutputPath=s3://<bucket>/output/) -> a jobId.
5. Repeat the same call with domainId='dom-' + '3'*20 (well-formed, never created).
   Expect: a refusal with Error.Code AccessDeniedException and Error.Message exactly 'Domain is not valid.' (whole sentence fixed, nothing interpolated, and in particular no echo of the requested domainId).
   Observe: Error.Code AccessDeniedException with Error.Message 'Domain cannot be found for this account.'
6. Control that must also hold after the fix: the job created in step 4 stays readable - GetPatientInsightsJob(domainId=<real domainId>, jobId=<jobId from step 4>) returns that jobId, unaffected by the failed attempt.
7. Control the fix must not break (the opposite direction, owned by open issues 20261203T092824Z and 20261203T020745Z): a domainId that is well-formed but refers to a domain whose DeleteDomain has completed keeps the account-scoped sentence 'Domain cannot be found for this account.' on this path. Discriminate the never-allocated class from the deleted class instead of collapsing them onto one sentence in either direction.
8. Control: a domainId that FAILS the DomainId grammar keeps its own grammar-failure refusal, and the control-plane GetDomain/DeleteDomain not-found wording is separate and must not change.
