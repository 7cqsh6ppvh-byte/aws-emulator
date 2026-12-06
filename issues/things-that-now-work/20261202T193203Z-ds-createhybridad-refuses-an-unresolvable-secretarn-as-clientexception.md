Issue-Source: trace-sweep-divergence
Issue-Trace: ds-hybrid-ad-error-paths
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ds-hybrid-ad-error-paths
Issue-Shape-Id: com.amazonaws.directoryservice#DirectoryService_20150416
Issue-Key: ds|CreateHybridAD|4xx->4xx|$.Message
Issue-Key: ds|CreateHybridAD|4xx->4xx|$.__type
Issue-Commit: ca56c14300ba61f3326d62e26a46cfd43dcc8e27

# ds CreateHybridAD refuses an unresolvable SecretArn as ClientException "Invalid secret ARN." instead of InvalidParameterException "Invalid Secret ARN(s): <arn>."

> _Note: this issue was identified against the code base at commit `ca56c14300ba61f3326d62e26a46cfd43dcc8e27`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateHybridAD

## Description
CreateHybridAD's refusal of a SecretArn whose secret cannot authorise the create is served under the wrong modeled error shape AND with emulator-authored fixed text that drops the offending ARN.

Cause 1 of 1: the secret-refusal path answers the wrong error type and the wrong message (fixture ds-hybrid-ad-error-paths, step task#1).

AWS: Smithy (services/service-com-amazonaws-directoryservice-directoryservice-20150416): CreateHybridAD binds errors ClientException, EntityDoesNotExistException, InvalidParameterException, ADAssessmentLimitExceededException, DirectoryLimitExceededException, UnsupportedOperationException, ServiceException, all httpError 400 except ServiceException (500). CreateHybridADRequest$SecretArn is @required with pattern ^arn:aws:secretsmanager:[a-z0-9-]+:\d{12}:secret:[a-zA-Z0-9/_+=.@-]+-[a-zA-Z0-9]{6}$ and is documented as "The secret must contain key-value pairs with keys matching customerAdAdminDomainUsername and customerAdAdminDomainPassword." InvalidParameterException is documented "One or more parameters are not valid." The recorded response for a pattern-conforming SecretArn that the service cannot use is HTTP 400 with $.__type = "InvalidParameterException" and $.Message = "Invalid Secret ARN(s): <the SecretArn the request sent>. : RequestId: <request id>". Fixed text of that message: the literal prefix "Invalid Secret ARN(s): ", the terminating ".", and the directory-service envelope suffix " : RequestId: ". Variable parts: the ARN, taken verbatim from the request's SecretArn member (plural-tolerant form, so a multi-ARN cause lists them), and the per-run RequestId, which is not itself a requirement. So the requirement is: this refusal class is InvalidParameterException, and its message names the rejected ARN(s) after that fixed prefix.

Emulator: answers HTTP 400 (status is correct) but with $.__type = "ClientException" and $.Message = "Invalid secret ARN. : RequestId: <id>" — a different modeled error shape, different fixed text ("Invalid secret ARN." vs "Invalid Secret ARN(s): "), and no ARN interpolated at all, so the message carries none of the request-derived variable part AWS echoes.

Why: a client gets the wrong typed exception. An SDK consumer that catches InvalidParameterException (the shape AWS throws here, meaning "one or more parameters are not valid", which a caller handles by re-reading or re-supplying SecretArn) does not catch ClientException, so the handler for a bad secret reference never runs and the error escapes as a generic client fault. Operators and tooling also lose the identification of WHICH ARN was refused, which AWS's message supplies, so a request carrying several or a templated ARN cannot be diagnosed from the response.

Fix: the secret-resolution refusal in the CreateHybridAD handler's validation/error mapping — the shape it raises must be InvalidParameterException for an unresolvable/unusable SecretArn, and the message must be built from the fixed "Invalid Secret ARN(s): " prefix plus the ARN(s) read off the request rather than a constant sentence. It lives in the directoryservice crate's hybrid-AD state module that owns the SECRET_UNUSABLE constant (services/service-com-amazonaws-directoryservice-directoryservice-20150416/src/state/hybrid_ad.rs) and in the handler that converts its defect into the wire error.

Related open issue, which this does NOT duplicate and which does not carry this replay key: "directory-service CreateHybridAD refuses an unusable credentials secret in the emulator's own sentence, not in the one AWS words that ClientException with" (20261128T090000Z-directory-service-createhybridad-secret-refusal-sentence-is-emulator-authored.md). That report is behavioral, asserts the refusal CLASS ClientException is correct and asks only for a new sentence; this wire recording shows the class itself is wrong for the unresolvable-ARN cause and supplies the exact AWS text, so fixing one without the other leaves the wire step diverging.

Traces: ds-hybrid-ad-error-paths#task#1 (expected __type InvalidParameterException, got ClientException; expected Message prefix "Invalid Secret ARN(s): <arn>.", got "Invalid secret ARN.").

## Evidence
Fixture ds-hybrid-ad-error-paths, step task#1, operation CreateHybridAD, verdict mismatch, expected_status 400 / actual_status 400.

Expected (recorded AWS response body):
  $.__type  = "InvalidParameterException"
  $.Message = "Invalid Secret ARN(s): arn:aws:secretsmanager:us-west-2:000000000000:secret:sim2real-probe-ds-hybrid-a1b2c3. : RequestId: <per-run request id>"

Actual (emulator response body):
  $.__type  = "ClientException"
  $.Message = "Invalid secret ARN. : RequestId: <per-run request id>"

The RequestId values differ in every run and are NOT part of the finding. The divergence is the error shape name ($.__type) and the message's fixed text plus its missing request-derived ARN. Replay reported divergence_key service=ds|CreateHybridAD|status=400->400|keys=$.Message,$.__type with affected_count 1.

## Steps to Reproduce
1. Boot the emulator from this checkout (health on /__admin/health, data listener up).
2. Call ds:CreateHybridAD with a SecretArn that conforms to the modeled pattern ^arn:aws:secretsmanager:[a-z0-9-]+:\d{12}:secret:[a-zA-Z0-9/_+=.@-]+-[a-zA-Z0-9]{6}$ but names a secret the service cannot use to authorise the create, together with any pattern-conforming AssessmentId (^da-[0-9a-f]{18}$).
3. Observe HTTP 400 with __type "ClientException" and Message "Invalid secret ARN. : RequestId: ..." instead of __type "InvalidParameterException" and Message "Invalid Secret ARN(s): <the SecretArn sent>. : RequestId: ...".
4. Equivalently: replay fixture ds-hybrid-ad-error-paths and inspect step task#1.
