Issue-Source: trace-sweep-divergence
Issue-Trace: appflow-connector-profile-error-paths
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: appflow-connector-profile-error-paths
Issue-Shape-Id: com.amazonaws.appflow#SandstoneConfigurationServiceLambda
Issue-Key: appflow|UpdateConnectorProfile|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: appflow|UpdateConnectorProfile|4xx->4xx|status
Issue-Related: 20261126T055149Z-appflow-connector-profile-not-found-message-text-wrong.md
Issue-Commit: 8c4eba29d5a2f5e82665c64c58f6da4f18481236

# AppFlow UpdateConnectorProfile validates instanceUrl before the profile lookup, returning 400 ValidationException instead of 404

> _Note: this issue was identified against the code base at commit `8c4eba29d5a2f5e82665c64c58f6da4f18481236`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateConnectorProfile

## Description
UpdateConnectorProfile on a connector profile that does not exist no longer reaches its not-found branch at all: the emulator rejects the request first with a fabricated instanceUrl validation error, so the operation answers with the wrong HTTP status AND the wrong modeled error shape. 1 cause.

Cause 1 of 1: a connector-profile update naming an absent profile is answered 400 ValidationException ("invalid character for instanceUrl") instead of 404 ResourceNotFoundException.
AWS: Smithy: UpdateConnectorProfile (POST /update-connector-profile) takes connectorProfileName (@required, @length 0..256, @pattern ^[\w/!@#+=.-]+$), connectionMode (@required, enum) and connectorProfileConfig (@required); its modeled errors are ConflictException(409), ConnectorAuthenticationException(401), InternalServerException(500), ResourceNotFoundException(404) and ValidationException(400). The connector-specific property the emulator complains about is ServiceNowConnectorProfileProperties.instanceUrl -> com.amazonaws.appflow#InstanceUrl, a string with @length 0..256 and @pattern ^\S+$: any non-empty value containing no whitespace is a MODEL-VALID instanceUrl, so an "https://<host>" URL is accepted by the model and cannot be the basis of a ValidationException. With input that satisfies the model, AWS resolves the named profile and, when it does not exist, answers 404 with x-amzn-errortype ResourceNotFoundException (doc: "The resource specified in the request (such as the source or destination connector profile) is not found."). Recorded behavior only for the wording: the message is the entirely FIXED sentence "The desired resource does not exist." — it interpolates nothing from the request, so it has no variable parts (no profile name, no URL). Additionally, ValidationException.message is modeled @pattern ^[\s\w/!@#+=.-]*$, which admits neither ':' nor the URL the emulator echoes, so the emulator's own error body is not even a legal ValidationException payload.
Emulator: answers HTTP 400 with header x-amzn-errortype: ValidationException and $.message "Invalid inputs: <instanceUrl> has an invalid character for instanceUrl" (in the recording <instanceUrl> is the probe's per-run https URL — a value from the request, not part of any template). The fixed part of that emulator text, "Invalid inputs: " ... " has an invalid character for instanceUrl", corresponds to no AWS error for this input; the expected fixed text for this input class is "The desired resource does not exist." with status 404 and errortype ResourceNotFoundException.
Why: a client updating a profile that was deleted (or never created) gets a 400 client-input error instead of 404 not-found. SDK error handling branches on the error shape: ResourceNotFoundException handlers (create-if-absent flows, idempotent reconciliation loops, retry/cleanup logic) never fire, while ValidationException handlers conclude the caller's connectorProfileConfig is malformed and abort or "fix" a perfectly valid instanceUrl. Any ordinary https instanceUrl is rejected, so the validation defect also blocks legitimate updates of profiles that DO exist, not only the not-found path.
Fix: the appflow UpdateConnectorProfile handler's input validation for connector-profile properties — the instanceUrl check must accept every value matching the modeled @pattern ^\S+$ / @length 0..256 instead of rejecting URL characters, and profile resolution must run so the lookup-miss branch can emit the modeled 404 ResourceNotFoundException with AWS's fixed generic sentence.
Traces: appflow-connector-profile-error-paths#task#3.

Related but NOT covering this: open issue "AppFlow connector-profile not-found message text wrong on Delete and Update" (20261126T055149Z) describes this same step as answering 404 with the wrong MESSAGE; the emulator now diverges earlier and differently (400 ValidationException, never reaching the not-found branch), and that issue does not carry this replay key. Open issue "AppFlow error message text diverges from AWS wording" (20261029T192701Z) covers CreateConnectorProfile pattern-anchor rendering and DescribeFlow not-found text, not this status/error-shape divergence.

## Evidence
Fixture appflow-connector-profile-error-paths, step task#3, operation UpdateConnectorProfile.
- status: expected 404, got 400.
- $headers.x-amzn-errortype: value_mismatch — expected "ResourceNotFoundException", got "ValidationException".
- $.message: value_mismatch — expected "The desired resource does not exist." (wholly fixed text), got "Invalid inputs: https://sim2real-probe-instance.invalid has an invalid character for instanceUrl" (fixed text "Invalid inputs: " + " has an invalid character for instanceUrl" wrapped around the instanceUrl taken from the request; the host itself is a per-run probe value).
Divergence key: service=appflow|UpdateConnectorProfile|status=404->400|keys=$.message,$headers.x-amzn-errortype,status.
Model basis: com.amazonaws.appflow#InstanceUrl @length 0..256 @pattern ^\S+$ (the sent URL matches, so it is valid input); UpdateConnectorProfile models ResourceNotFoundException @httpError 404; ValidationException @httpError 400 with message @pattern ^[\s\w/!@#+=.-]*$ (excludes ':', so the emitted message is itself off-model).

## Steps to Reproduce
1. git_clone, then replay_wire_corpus against the booted emulator.
2. POST /update-connector-profile with a connectorProfileName that does not exist in the account, a valid connectionMode, and a connectorProfileConfig whose connectorProfileProperties.serviceNow.instanceUrl is an ordinary whitespace-free https URL (matching the modeled @pattern ^\S+$).
3. Observe HTTP 400 with x-amzn-errortype: ValidationException and message "Invalid inputs: <url> has an invalid character for instanceUrl".
4. Expected: HTTP 404 with x-amzn-errortype: ResourceNotFoundException and message "The desired resource does not exist.".
Fixture appflow-connector-profile-error-paths, step task#3.
