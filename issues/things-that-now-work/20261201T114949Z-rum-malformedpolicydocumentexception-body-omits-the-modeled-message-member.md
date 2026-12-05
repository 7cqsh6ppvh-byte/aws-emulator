Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rum.resource-policy-malformed-document-rejected rum.put-resource-policy-malformed-document-rejected
Issue-Shape-Id: com.amazonaws.rum#RUM
Issue-Key: rum.resource-policy-malformed-document-rejected|run#9|AssertionError|assert err.get("Message") is None, f"expected a null message, got {err.get('Message')!r}"
Issue-Key: rum.put-resource-policy-malformed-document-rejected|run#8|AssertionError|assert message is None, message
Issue-Commit: b4efe55758ea6b97b5fdc7cc66b7a9ea84333fe3

# RUM MalformedPolicyDocumentException body omits the modeled `message` member instead of sending it as an explicit JSON null

> _Note: this issue was identified against the code base at commit `b4efe55758ea6b97b5fdc7cc66b7a9ea84333fe3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutResourcePolicy

## Description
Cause 1 of 1: the 400 MalformedPolicyDocumentException PutResourcePolicy answers for a syntactically invalid PolicyDocument is serialized with NO `message` member in its JSON body, where RUM answers that error class with the member PRESENT and set to JSON null. The HTTP status (400) and the error code (MalformedPolicyDocumentException) are already correct; only the body's shape diverges, and that difference is visible to every botocore caller.

AWS: Smithy (services/service-com-amazonaws-rum-rum/smithy-model/com-amazonaws-rum-rum.json) models PutResourcePolicy with error MalformedPolicyDocumentException (errorKind client, httpError 400), whose only member is `message` (target String, **required**), documented "The policy document that you specified is not formatted correctly." Recorded behavior for the message itself: RUM reports this class with no message TEXT, sending the member as an explicit null — body `{"message": null}`, i.e. the key is present and its value is JSON null. That representation is a requirement, not a per-run value: there is no request- or state-derived variable part in it at all. Restjson error parsing distinguishes the two spellings — a `message` key whose value is null yields a botocore `Error.Message` of None, while an ABSENT key yields the empty string '' — so "member present, value null" and "member omitted" are two different wire answers. The companion refusal in the same traces is correct and shows the contrast: GetResourcePolicy on an app monitor with no policy answers 404 PolicyNotFoundException with the fixed text `Resource policy does not exist` (wholly fixed, no request values), and both checks pass that assertion.

Emulator: the refusal path builds the exception with no message at all, so the serialized 400 body carries no `message` key, and botocore surfaces `Error.Message` as `''`. Both failing checks reach the refusal, see the right code, and then diverge on exactly this: `rum.resource-policy-malformed-document-rejected` fails with `AssertionError: expected a null message, got ''`, and `rum.put-resource-policy-malformed-document-rejected` fails its `assert message is None, message` on the same empty string. The positive controls around the refusal (a well-formed policy stored, read back and matching revision ids) are not implicated.

Why: a client that branches on the refusal's message cannot tell this emulator's answer from AWS's. Against AWS the message is None (null present); here it is '' (key missing). SDK and tooling code that tests `if err.response['Error']['Message'] is None` to recognize the message-less RUM policy refusals takes the wrong branch, and any assertion or log line that distinguishes "the service sent null" from "the service sent nothing" reports the wrong thing. It also makes the emulator's body non-conformant with the model, which declares `message` required.

Fix: the MalformedPolicyDocumentException construction/serialization for this error class — the error builder shared by the handler and the operation's error serializer must emit the modeled `message` member with an explicit null value rather than dropping it from the body. The PutResourcePolicy handler's malformed-document branch and the grammar check that decides it are otherwise correct and should keep reporting the class alone (no diagnostic text).

Traces: services/service-com-amazonaws-rum-rum/src/ops/put_resource_policy.rs lines 232-243 (the malformed-document refusal branch) and services/service-com-amazonaws-rum-rum/src/state.rs lines 3537-3546 (`malformed_policy_document()` returning `MalformedPolicyDocumentException {}`, with no message member). Failing checks: rum.resource-policy-malformed-document-rejected, rum.put-resource-policy-malformed-document-rejected. Not covered by the open rum issues 20261127T153835Z-rum-putrumevents-refusals-diverge-a-pattern-breaking-id.md (PutRumEvents refusals) or 20261130T121642Z-rum-getappmonitor-s-vended-cwloggroup-still-fails-the-corpus.md (GetAppMonitor CwLogGroup).

## Evidence
Expected (AWS): PutResourcePolicy with a syntactically invalid PolicyDocument -> HTTP 400, code MalformedPolicyDocumentException, body `{"message": null}` (member PRESENT, value JSON null) -> botocore `err.response['Error']['Message'] is None`.
Actual (emulator): HTTP 400, code MalformedPolicyDocumentException (both correct), body with NO `message` member -> botocore `err.response['Error']['Message'] == ''`.

Check rum.resource-policy-malformed-document-rejected:
  check_rum_resource_policy_malformed_document_rejected.py, line 35, in run
  assert err.get("Message") is None, f"expected a null message, got {err.get('Message')!r}"
  AssertionError: expected a null message, got ''

Check rum.put-resource-policy-malformed-document-rejected:
  check_rum_put_resource_policy_malformed_document_rejected.py, line 32, in run
  assert message is None, message   # message was '' (empty), not None
  (the preceding assertion, code == "MalformedPolicyDocumentException", passed)

Message parts: there are no variable parts — this error class carries no text; the requirement is the explicit null-valued `message` member. The neighbouring PolicyNotFoundException message `Resource policy does not exist` is wholly fixed text and is answered correctly.

Model: MalformedPolicyDocumentException { message: String (required) }, httpError 400, bound to PutResourcePolicy.

## Steps to Reproduce
1. CreateAppMonitor(Name=<unique>, Domain="localhost").
2. PutResourcePolicy(Name=<that name>, PolicyDocument='{"Version": "2012-10-17", "Statement": [ this is not valid json') — any syntactically invalid JSON document (a trailing comma inside the Statement list reproduces it too).
3. Observe the refusal: status 400 and code MalformedPolicyDocumentException are right, but the JSON body contains no `message` member, so botocore reports Error.Message as '' instead of None.
4. Re-replay checks rum.resource-policy-malformed-document-rejected and rum.put-resource-policy-malformed-document-rejected to confirm a fix; both then continue past the message assertion through GetResourcePolicy -> PolicyNotFoundException('Resource policy does not exist') and the valid-policy positive control.
