Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.put-compliance-items-refuses-oversized-and-over-count-writes
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.put-compliance-items-refuses-oversized-and-over-count-writes|run#16|AssertionError|assert over == (
Issue-Commit: 66d39639d7db854bfe1fb38390a03b0227577c75

# ssm: PutComplianceItems item-count ValidationException message omits the echoed `Value '[...]'` of the refused Items member

> _Note: this issue was identified against the code base at commit `66d39639d7db854bfe1fb38390a03b0227577c75`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutComplianceItems

## Description
Cause 1 of 1: The ValidationException the emulator raises when SSM PutComplianceItems is called with more than 10,000 Items is missing the echoed offending-value segment that AWS's constraint-violation message always carries, so the message text diverges from AWS's for this error class.

AWS: Smithy (services/service-com-amazonaws-ssm-amazonssm): PutComplianceItems.Items -> ComplianceItemEntryList, required, @length min 0 max 10000. A request over that bound is refused by the AWS front-end constraint validator with HTTP 400, error code `ValidationException`, and the standard constraint message, whose template is:
  `<N> validation error detected: Value '[<the rejected member value, serialized>]' at '<memberName>' failed to satisfy constraint: Member must have length less than or equal to <max>`
For this operation and member that is `1 validation error detected: Value '[...]' at 'items' failed to satisfy constraint: Member must have length less than or equal to 10000`. Fixed text: `1 validation error detected: Value '`, `' at 'items' failed to satisfy constraint: Member must have length less than or equal to 10000`. Variable parts: the count of violations, the serialized rejected value echoed between `'[` and `]'` (taken verbatim from the request's Items list), the lowerCamel member path (`items`) and the modeled limit (`10000`). The check grades exactly those two halves and deliberately does not grade the echoed body, so no single recording's item values are part of the requirement.

Emulator: returns code `ValidationException` (correct) but the message is `1 validation error detected: Value at 'items' failed to satisfy constraint: Member must have length less than or equal to 10000` — the `Value '[<rejected value>]'` echo is collapsed to a bare `Value`, so the head of the message is `1 validation error detected: Value at ` where AWS emits `1 validation error detected: Value '[`. The limit, the member path and the constraint tail are right; only the echoed value segment is absent. The sibling refusals in the same scenario are fine: the ~1 MB titled write is correctly refused with `ItemSizeLimitExceededException` / `Compliance item can have up to 800 KB in total.`, and the refused writes correctly leave the previously stored 100-item Patch summary untouched.

Why: clients and tooling that parse AWS constraint-violation messages (the AWS CLI/SDK error renderers, and user code that extracts the offending value or splits on the `Value '...' at '<member>'` prefix to report which input was rejected) get a message that does not match AWS's template. Anything keyed on the `Value '[` prefix fails to find the rejected input, and log/assertion comparisons against real AWS output diverge even though the status and code agree.

Fix: the input-validation/message-formatting layer that renders modeled `@length` violations into the ValidationException message for PutComplianceItems (the shared constraint-violation formatter used by the SSM PutComplianceItems handler's validation step) must serialize and embed the rejected member value as `Value '<value>'` before the ` at '<member>' failed to satisfy constraint: ...` tail, instead of emitting `Value` with no value.

Traces: ssm.put-compliance-items-refuses-oversized-and-over-count-writes.

## Evidence
Failing check: ssm.put-compliance-items-refuses-oversized-and-over-count-writes [mismatch].

Request: PutComplianceItems(ResourceId=<managed instance id>, ResourceType='ManagedInstance', ComplianceType='Patch', ExecutionSummary={ExecutionTime: now}, Items=[10001 entries of {Severity:'LOW', Status:'NON_COMPLIANT'}]).

Expected (AWS): HTTP 400, Error.Code = 'ValidationException', Error.Message matching
  head: "1 validation error detected: Value '["
  tail: "at 'items' failed to satisfy constraint: Member must have length less than or equal to 10000"
(the serialized rejected Items value sits between head and tail).

Actual (emulator): Error.Code = 'ValidationException', Error.Message = "1 validation error detected: Value at 'items' failed to satisfy constraint: Member must have length less than or equal to 10000" — the head is "1 validation error detected: Value at " and the `'[<rejected value>]'` echo is missing.

Harness assertion:
  AssertionError: a 10001-item write was refused with 'ValidationException', message ending "1 validation error detected: Value at 'items' failed to satisfy constraint: Member must have length less than or equal to 10000"

Passing neighbours in the same check (so this is the only divergence): the oversized (~1 MB of 500-char Titles) write is refused with ItemSizeLimitExceededException / "Compliance item can have up to 800 KB in total.", and the stored 100-item COMPLIANT summary still reads (compliant, non-compliant) = (100, 0) after both refusals.

## Steps to Reproduce
1. Launch an SSM-managed instance (instance profile with AmazonSSMManagedInstanceCore) and wait for DescribeInstanceInformation to report PingStatus=Online.
2. PutComplianceItems with ResourceType='ManagedInstance', ComplianceType='Patch', a valid ExecutionSummary, and 100 items {Severity:'LOW', Status:'COMPLIANT', Title:'x'*500}; confirm the Patch resource-compliance summary reads (100 compliant, 0 non-compliant).
3. Call PutComplianceItems again on the same resource with 10001 items of {Severity:'LOW', Status:'NON_COMPLIANT'} (no Title).
4. Read Error.Code and Error.Message from the refusal. Code is ValidationException as expected; the message begins "1 validation error detected: Value at 'items' ..." instead of AWS's "1 validation error detected: Value '[<rejected items>]' at 'items' ...".
