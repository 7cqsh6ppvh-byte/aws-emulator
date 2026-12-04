Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.get-origin-access-control-config-nonexistent-rejected
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.get-origin-access-control-config-nonexistent-rejected|run#9|AssertionError|assert message == "The specified origin access control does not exist.", (
Issue-Commit: ecea302e2dcb4f8c967a4c8a92679b83c292ff50

# cloudfront REOPENS: GetOriginAccessControlConfig still words a well-formed absent OAC id as 'Id format is invalid'

> _Note: this issue was identified against the code base at commit `ecea302e2dcb4f8c967a4c8a92679b83c292ff50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetOriginAccessControlConfig

## Description
REOPENS 20261127T142511Z-cloudfront-reopens-getoriginaccesscontrolconfig-still-words-a-well-formed.md: its fix left the call refused. The same route is also claimed fixed by 20261118T131652Z-cloudfront-getoriginaccesscontrolconfig-reports-a-well-formed-absent-id.md (the fixed issue that carries THIS check's replay key, cloudfront.get-origin-access-control-config-nonexistent-rejected) and as Cause 2 of the fixed 20261121T003208Z-cloudfront-2-net-new-causes-an-associated-cloudfront.md. The refusal is still produced, with the malformed-identifier sentence, so this is a regression of those fixes and not a new defect.

ONE cause (1 of 1): GetOriginAccessControlConfig reports a well-formed origin-access-control id that names no origin access control as a MALFORMED identifier instead of as an absent resource.

AWS:      HTTP 404, Error.Code 'NoSuchOriginAccessControl', Error.Message 'The specified origin access control does not exist.' Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json): GetOriginAccessControlConfig is GET /2020-05-31/origin-access-control/{Id}/config, success code 200; input Id targets a plain string with @required @httpLabel and NO @pattern and NO @length; the only modeled errors are AccessDenied (httpError 403) and NoSuchOriginAccessControl (httpError 404). Because the model places no form constraint on Id and models no malformed-identifier error on this route, there is no modeled basis for a pre-lookup form refusal here: the id is carried through to the state lookup and the resource is reported absent. The not-found sentence is wholly FIXED text for this error class — no id, name, value, limit or member name from the request or from emulator state is interpolated into it — so reproducing it verbatim is the whole requirement (wording per recorded behavior; the model supplies the error shape, not the prose).
Emulator: answers the same 404 and the same Error.Code 'NoSuchOriginAccessControl' (the check's code assertion passed) but with Error.Message 'Id format is invalid' — the fixed text of a malformed-argument class AWS does not select on this route, emitted by an id-form predicate that runs ahead of the state lookup. Only Error.Message diverges.
Why:      the two sentences drive opposite client behavior. 'Id format is invalid' tells a caller its own id handling is broken and the request can never succeed as written; 'The specified origin access control does not exist.' tells it the OAC is gone and the correct response is to create or re-resolve it. Create-if-absent provisioning therefore skips a create it should perform (or loops), idempotent teardown that swallows not-found BY MESSAGE re-raises on an already-deleted OAC, and tests that branch on the wording take the wrong branch. Because the emulator's form predicate is narrower than AWS's (which has none per the model), ids AWS would resolve may never be looked up against state at all.
Fix:      GetOriginAccessControlConfig's request validation/handler in the cloudfront origin-access-control component (GET /2020-05-31/origin-access-control/{Id}/config) — drop the pre-lookup malformed-id refusal for a form the model does not constrain, and emit NoSuchOriginAccessControl 404 with its fixed not-found sentence whenever the id names no origin access control. Note that the sibling routes named in the open issue 20261203T052744Z-cloudfront-originaccesscontrol-and-fle-profile-config-reads-word-a.md are pinned the OTHER way (GetOriginAccessControl and GetFieldLevelEncryptionProfileConfig must answer the form refusal), so this must be fixed as a per-route decision and not by swapping one shared predicate wholesale.
Traces:   cloudfront.get-origin-access-control-config-nonexistent-rejected (behavioral suite, service heading '### cloudfront').

The specific id the check sends is a per-run value and is not a requirement; the requirements are the 404 status, the NoSuchOriginAccessControl code and the fixed sentence.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 670/709 passed (94.5%), 36 mismatched, 3 errored, 0 skipped, bootstrap_signal false; service heading '### cloudfront' (453/471, 96%). This check is reported with no 'ALREADY FILED' marker and no 'OWNED by' owner.

Check cloudfront.get-origin-access-control-config-nonexistent-rejected, verdict mismatch:
  File "check_cloudfront_get_origin_access_control_config_nonexistent_rejected.py", line 36, in run
    assert message == "The specified origin access control does not exist.", (
  AssertionError: expected AWS's exact not-found message, got 'Id format is invalid'

The check first creates a real OAC (OriginAccessControlConfig {Name: <unique>, Description: <any>, SigningProtocol 'sigv4', SigningBehavior 'always', OriginAccessControlOriginType 's3'}) and registers cleanup, then calls get_origin_access_control_config(Id=<well-formed token never created>). The preceding assertion `code == 'NoSuchOriginAccessControl'` PASSED, so the HTTP status class and the error code already agree with AWS; ONLY Error.Message diverges:
  expected: 'The specified origin access control does not exist.'
  actual:   'Id format is invalid'
The positive-control half of the same check (reading the real OAC's config back and comparing Name, SigningProtocol 'sigv4' and OriginAccessControlOriginType 's3') is asserted after the negative assertion and was never reached in this run.

Message anatomy: both sentences are fixed text in full for their error class — nothing is templated from the request or from emulator state — so the expected sentence is reproducible verbatim and no recorded id is part of the requirement.

Model evidence (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json), via smithy_query(query='operation', operation='GetOriginAccessControlConfig'):
  GetOriginAccessControlConfig — GET /2020-05-31/origin-access-control/{Id}/config, code 200; input {Id: string @required @httpLabel, no @pattern, no @length}; output {OriginAccessControlConfig @httpPayload, ETag @httpHeader}; errors AccessDenied(403), NoSuchOriginAccessControl(404). No malformed-identifier error and no form constraint are modeled on this route.

## Steps to Reproduce
1. Clone the repo, boot the emulator built from that checkout, and point a cloudfront client at it.
2. Positive control: CreateOriginAccessControl with OriginAccessControlConfig {Name: <unique>, Description: <any>, SigningProtocol 'sigv4', SigningBehavior 'always', OriginAccessControlOriginType 's3'}; GetOriginAccessControlConfig on the returned Id must answer 200 and echo Name/SigningProtocol/OriginAccessControlOriginType.
3. Call GetOriginAccessControlConfig with an Id that is well formed but names no origin access control (any token never created).
4. Observe HTTP 404, Error.Code 'NoSuchOriginAccessControl', Error.Message 'Id format is invalid'. Expected HTTP 404, Error.Code 'NoSuchOriginAccessControl', Error.Message 'The specified origin access control does not exist.' Compare ONLY Error.Message — status and code already match.
5. Guard against swapping the shared predicate: GetOriginAccessControl (GET /2020-05-31/origin-access-control/{Id}) and GetFieldLevelEncryptionProfileConfig must keep the behavior pinned by open issue 20261203T052744Z-cloudfront-originaccesscontrol-and-fle-profile-config-reads-word-a.md.
6. Confirm the modeled contract with smithy_query(query='operation', operation='GetOriginAccessControlConfig', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json').
7. Re-replay cloudfront.get-origin-access-control-config-nonexistent-rejected to confirm the fix.
