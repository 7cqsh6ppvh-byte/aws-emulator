Issue-Source: trace-sweep-divergence
Issue-Trace: lexv2-start-import-refusals
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lexv2-start-import-refusals
Issue-Shape-Id: com.amazonaws.lexmodelsv2#LexModelBuildingServiceV2
Issue-Key: lexv2-models|DescribeImport|4xx->4xx|$.message
Issue-Commit: b0acd57d34810dd087220e12a4b081fbb2b3cc4c

# lexv2-models DescribeImport refuses an unknown importId with the generic resource-not-found sentence instead of the import-specific message

> _Note: this issue was identified against the code base at commit `b0acd57d34810dd087220e12a4b081fbb2b3cc4c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeImport

## Description
Cause 1 of 1: DescribeImport for an importId the service holds no import job under is refused with the correct status (404) and the correct error code (ResourceNotFoundException), but the body's `message` carries this service's generic absent-resource sentence rather than the sentence AWS states for an import that cannot be found.

AWS: Smithy lexv2-models DescribeImport (GET /imports/{importId}, success 200) models `ResourceNotFoundException` with httpError 404, documented "You asked to describe a resource that doesn't exist. Check the resource that you are requesting and try again." The input member `importId` is an @httpLabel of target `Id` with @length min 10 max 10 and @pattern ^[0-9a-zA-Z]+$, so a well-formed but unknown id reaches the lookup rather than being rejected by validation. For a DescribeImport whose importId names no import job, the recorded response is HTTP 404, error code `ResourceNotFoundException`, with body message `Unable to describe the specified Resource because it couldn't be found` (recorded behavior only — the model documents the error class but does not state this message). That sentence is entirely FIXED text: every word of it is constant, including the capitalised `Resource`, and NO part of it is taken from the request or from state — in particular the message does not interpolate the importId, so there is no variable part to fill. It is the import/describe-specific wording, distinct from the sentence this service uses for its bot-scoped resources.
Emulator: the refusal is answered with HTTP 404 and ResourceNotFoundException as modeled, but the message is `Failed to retrieve resource since it does not exist` — the crate's single shared constant `crate::state::RESOURCE_NOT_FOUND_MESSAGE`, which the handler applies on the assumption that one sentence covers a read of any resource this service does not hold, whatever the resource and whatever identified it. That assumption is wrong for DescribeImport: the import resource has its own wording, so the status and code match while the message does not.
Why: a client that branches on the refusal's text takes the wrong branch. Error-message assertions in SDK integration tests, log scrapers and retry/alerting rules keyed on the import-not-found sentence never match, so an absent import job is reported to the operator as an unclassified failure rather than "this import does not exist"; and because the status and code ARE right, the mismatch is invisible to any check that only inspects those, so it surfaces as a text diff far from the call.
Fix: the DescribeImport handler's not-found arm — it must emit the import-specific fixed sentence instead of reaching for the crate-wide generic constant. The surrounding logic (settled-status read, retention drop, 404 + ResourceNotFoundException classification) is already correct and must not change; only the message the not-found arm constructs is wrong. The shared constant must stay as it is, since the bot-scoped reads that use it are correct — so the import message belongs as its own value rather than as a change to that constant.
Traces: lexv2-start-import-refusals#task#4 (DescribeImport on an importId no StartImport created). Handler: services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/src/ops/describe_import.rs:179-188 (the `settled_import` miss arm); the constant it wrongly reuses is `RESOURCE_NOT_FOUND_MESSAGE` in that crate's src/state.rs.

Related open issues, neither of which owns this step: "lexv2-models DescribeSlot/DescribeSlotType/DescribeIntent still serve a deleted resource with HTTP 200" (20261127T130356Z-lexv2-models-describeslot-describeslottype-describeintent-still-serve-a.md) concerns bot-scoped reads answering 200 instead of 404 and asserts the generic sentence as CORRECT for those resources; "lexv2-models restJson1 responses announce Content-Type application/x-amz-json-1.1 instead of application/json" (20261127T130356Z-lexv2-models-restjson1-responses-announce-content-type-application.md) covers only the response content-type header. Neither carries this fixture step's replay key, and neither touches DescribeImport's message.

## Evidence
lexv2-start-import-refusals#task#4, DescribeImport — verdict mismatch, expected status 404, actual status 404:
  $.message: value_mismatch (expected "Unable to describe the specified Resource because it couldn't be found", got 'Failed to retrieve resource since it does not exist')

Expected: HTTP 404, error code ResourceNotFoundException, body message exactly `Unable to describe the specified Resource because it couldn't be found` — fixed text in full, with no request-derived or state-derived substitution (the importId does not appear in it).
Actual: HTTP 404, error code ResourceNotFoundException, body message `Failed to retrieve resource since it does not exist`.

Status and error code agree; the divergence is confined to the message text. Supporting code read: src/ops/describe_import.rs:179-188 returns ResourceNotFoundException with `crate::state::RESOURCE_NOT_FOUND_MESSAGE`, commented as "the sentence this service states for a read of a resource it does not hold, whatever the resource and whatever identified it" — that generalisation is the defect. Model check: smithy_query(operation="DescribeImport") confirms ResourceNotFoundException httpError 404 and importId @length 10..10 / @pattern ^[0-9a-zA-Z]+$, so a 10-character alphanumeric unknown id reaches the lookup rather than failing validation.

## Steps to Reproduce
1. Boot the emulator and address the lexv2-models endpoint.
2. Call DescribeImport (GET /imports/{importId}) with a well-formed importId that no StartImport ever created — exactly 10 characters matching ^[0-9a-zA-Z]+$ — so input validation passes and the store lookup misses.
3. Observe HTTP 404 with x-amzn-errortype naming ResourceNotFoundException (both correct) but body `message` = 'Failed to retrieve resource since it does not exist'.
4. AWS answers the same 404/ResourceNotFoundException with body `message` = "Unable to describe the specified Resource because it couldn't be found".
5. Replay fixture lexv2-start-import-refusals, step task#4 to confirm.
