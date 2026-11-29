Issue-Source: trace-sweep-divergence
Issue-Trace: connectcampaigns-onboarding-request-validation
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: connectcampaigns-onboarding-request-validation
Issue-Shape-Id: com.amazonaws.connectcampaigns#AmazonConnectCampaignService
Issue-Key: connect-campaigns|StartInstanceOnboardingJob|4xx->4xx|$.message
Issue-Key: connect-campaigns|StartInstanceOnboardingJob|4xx->4xx|$headers.x-amzn-errortype
Issue-Related: 20261127T140203Z-connect-campaigns-connectcampaigns-startinstanceonboardingjob-input-refusals-diverge-unmodeled-instance-id.md
Issue-Commit: 51fa3f9efdc1d81bb98a258d424935cd8593612a

# ConnectCampaigns StartInstanceOnboardingJob connectInstanceId refusals carry emulator-authored text and the wrong error class

> _Note: this issue was identified against the code base at commit `51fa3f9efdc1d81bb98a258d424935cd8593612a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartInstanceOnboardingJob

## Description
TWO causes on the ConnectCampaigns v1 service (Smithy: services/service-com-amazonaws-connectcampaigns-amazonconnectcampaignservice/smithy-model/com-amazonaws-connectcampaigns-amazonconnectcampaignservice.json - AmazonConnectCampaignService, restJson1, sigv4Name 'connect-campaigns'). Both are about how StartInstanceOnboardingJob refuses a connectInstanceId it cannot accept, and they share one fault: the emulator decides the refusal from the Smithy traits it happens to hold locally - which error class to raise, and what text to render into the message - instead of reproducing the refusal the service produces for that input class. BOTH must be closed before this issue is resolved.

Cause 1 of 2: the pattern-constraint validation message renders the model's regex literal instead of the pattern text the service publishes.
AWS: StartInstanceOnboardingJob is PUT /connect-instance/{connectInstanceId}/onboarding; connectInstanceId is @required @httpLabel targeting InstanceId with @length 0..256 and @pattern ^[a-zA-Z0-9_\-.]*$, and the operation models ValidationException (400) (Smithy: StartInstanceOnboardingJob input + InstanceId + ValidationException). The model does not state the message text, so the wording is recorded behavior only: the recording shows HTTP 400 with $.message = "1 validation error detected: Value at 'connectInstanceId' failed to satisfy constraint: Member must satisfy regular expression pattern: [-_.a-zA-Z0-9]+". The fixed text of that class is "1 validation error detected: Value at '" + <member name> + "' failed to satisfy constraint: Member must satisfy regular expression pattern: " + <the pattern as the service publishes it for that member>; the variable parts are the member name taken from the request (here connectInstanceId) and that member's published pattern. The published form is unanchored and written character-class-first with a '+' quantifier ([-_.a-zA-Z0-9]+), which is NOT a textual rendering of the Smithy @pattern literal.
Emulator: answers the right status (400) and the right error class, but renders the message's pattern part by printing the Smithy @pattern trait with its anchors stripped, so $.message reads "1 validation error detected: Value at 'connectInstanceId' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_\\-.]*" - a different pattern string (different character order, an escaped hyphen inside the class, and '*' where the service says '+').
Why: for an error class the status, the error code and the message are the contract. A client that surfaces, logs or asserts on the refusal reason gets a pattern string no AWS deployment emits; worse, the emulator's '*' advertises that the empty string is acceptable where the service's '+' says it is not, so callers (and generated input-validation / retry-with-fixed-input logic that echoes the server's pattern) learn the wrong rule for this member.
Fix: the constraint-validation message layer that connect-campaigns' request validation uses for StartInstanceOnboardingJob - the pattern-failure message must carry the member's published pattern text for this service rather than a print of the modeled @pattern literal.
Traces: connectcampaigns-onboarding-request-validation#task#4.

Cause 2 of 2: a connectInstanceId longer than 36 codepoints is answered as a missing instance (404) instead of a bad request (400).
AWS: same operation and same member; the operation models both ValidationException (400) and ResourceNotFoundException (404) (Smithy: StartInstanceOnboardingJob errors). The 36-codepoint ceiling is NOT in the model (the modeled @length is 0..256), so for it this is recorded behavior only: the recording shows the service refusing an over-long id with HTTP 400 and $.message = 'Invalid parameter.DataValidationException:ql.itemdb.schema.DataValidationException: attribute INSTANCE_ID: length (codepoints) out of range: does not conform to 0..36' - the persistence layer rejects the attribute on length BEFORE any instance lookup, so an over-long id is a request fault and never an absent resource. In that message everything except the attribute name (INSTANCE_ID) and its permitted range (0..36) is fixed text; nothing from the request and nothing from state is interpolated, and in particular the submitted id is NOT echoed. The recorded error-type header is asserted by shape, not literally.
Emulator: the id clears the modeled 0..256 check, so the handler goes straight to the Connect instance registry, finds no instance, and answers HTTP 404 with x-amzn-errortype 'ResourceNotFoundException' and $.message = 'ConnectInstanceId not found <the submitted oversized id>.' - wrong status, wrong error code, wrong message, and it echoes the oversized id back.
Why: a client cannot tell a malformed request from a nonexistent instance. 400 is a non-retryable fix-the-input signal; 404 ResourceNotFoundException makes SDK/CLI error handling and provisioning recovery paths conclude the instance is absent and go create or look for one, when the request can never be accepted as sent.
Fix: the StartInstanceOnboardingJob handler's validation path for connect-campaigns - the instance-id check must enforce the service's effective attribute limit and raise the modeled ValidationException with the service's data-validation wording BEFORE the registry existence lookup runs.
Traces: connectcampaigns-onboarding-request-validation#task#2.

Coverage: neither cluster was marked covered by the replay (both carry empty stub_path and empty owned_by). Cause 1 appears in no filed issue. Cause 2 is described by the open issue 20261127T140203Z-connect-campaigns-connectcampaigns-startinstanceonboardingjob-input-refusals-diverge-unmodeled-instance-id.md, which names the same fixture and step as its own representative but which the replay does NOT report as owning this cluster, and the step still diverges in the current checkout; it is re-asserted here so it is not lost, and closing it there closes it here. The open issue 20261127T095710Z-...-validation-refusal-diverges-in-message-text.md is on the same operation but is keyed to fixture start-instance-onboarding-job-validation steps task#3/task#5 (the missing-KeyArn wording and the error-type header) and carries neither of these replay keys. The open issue 20261124T184219Z-connect-campaigns-connectcampaigns-v1-error-text-and-batch-failure-reasons.md is the same family of fault but is keyed to DeleteConnectInstanceConfig / GetCampaignStateBatch.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, bootstrap_signal=false, 6 fixtures, 28 steps, 25 passed, 3 mismatched, score 89.3%). Both clusters below: stub_path empty, owned_by empty, affected_count 1.

Cause 1 - divergence_key service=connect-campaigns|StartInstanceOnboardingJob|status=400->400|keys=$.message; fixture connectcampaigns-onboarding-request-validation, step task#4:
  $.message: value_mismatch (expected "1 validation error detected: Value at 'connectInstanceId' failed to satisfy constraint: Member must satisfy regular expression pattern: [-_.a-zA-Z0-9]+", got "1 validation error detected: Value at 'connectInstanceId' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_\\-.]*")
Expected (recorded AWS): HTTP 400, message = "1 validation error detected: Value at '<member>' failed to satisfy constraint: Member must satisfy regular expression pattern: <published pattern>"; fixed text is everything but the member name and the published pattern, and the published pattern for connectInstanceId is [-_.a-zA-Z0-9]+ (unanchored, '+').
Actual (emulator): HTTP 400 with the same sentence but the modeled @pattern literal, anchors stripped, in the pattern slot: [a-zA-Z0-9_\\-.]* ('*', escaped hyphen, different class order).
Model evidence: InstanceId @pattern ^[a-zA-Z0-9_\\-.]*$, @length 0..256; ValidationException httpError 400.

Cause 2 - divergence_key service=connect-campaigns|StartInstanceOnboardingJob|status=400->404|keys=$.message,$headers.x-amzn-errortype,status; fixture connectcampaigns-onboarding-request-validation, step task#2:
  status: expected 400, got 404
  $.message: value_mismatch (expected 'Invalid parameter.DataValidationException:ql.itemdb.schema.DataValidationException: attribute INSTANCE_ID: length (codepoints) out of range: does not conform to 0..36', got 'ConnectInstanceId not found <the submitted oversized id>.')
  $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'ResourceNotFoundException')
Expected (recorded AWS): HTTP 400 data-validation refusal naming the attribute (INSTANCE_ID) and its range (0..36), with no request value echoed.
Actual (emulator): HTTP 404 ResourceNotFoundException whose message is built from the submitted id.
Model evidence: connectInstanceId -> InstanceId @length 0..256 (so a ~250-character id clears the modeled check); ValidationException httpError 400, ResourceNotFoundException httpError 404.
Source: services/service-com-amazonaws-connectcampaigns-amazonconnectcampaignservice/src/ops/start_instance_onboarding_job.rs - the only pre-lookup check is check_encryption_config (lines 150-163); the id then goes straight to crate::state::connect_instance_refusal and the NoSuchInstance arm (lines 241-254) builds the 404 from crate::state::connect_instance_not_found_message with x_amz_error_type: None.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout.
2. Replay the wire corpus for trace set simparity-wire-aws-v1.
3. Cause 1: replay fixture connectcampaigns-onboarding-request-validation step task#4 - PUT /connect-instance/<an id containing a character outside the permitted class>/onboarding (StartInstanceOnboardingJob) with a valid encryptionConfig. The reply is 400 ValidationException, but $.message quotes the pattern as [a-zA-Z0-9_\\-.]* instead of the service's [-_.a-zA-Z0-9]+.
4. Cause 2: replay fixture connectcampaigns-onboarding-request-validation step task#2 - the same operation with a connectInstanceId longer than 36 codepoints but within 256. The emulator answers HTTP 404 ResourceNotFoundException ('ConnectInstanceId not found <id>.'); AWS answers HTTP 400 with the INSTANCE_ID attribute-length data-validation message and does not echo the id.
5. After the fix, both steps must replay with no status, no $.message and no $headers.x-amzn-errortype divergence for StartInstanceOnboardingJob.
