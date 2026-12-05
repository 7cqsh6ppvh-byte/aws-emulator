Issue-Source: trace-sweep-divergence
Issue-Trace: wafv2-webacl-resource-association-workflow
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wafv2-webacl-resource-association-workflow
Issue-Shape-Id: com.amazonaws.wafv2#AWSWAF_20190729
Issue-Key: wafv2|AssociateWebACL|4xx->4xx|$.Message
Issue-Key: wafv2|AssociateWebACL|4xx->4xx|$.__type
Issue-Commit: 9197098354b5d12264cee56a1b6e943dbb09258f

# wafv2 AssociateWebACL refuses an unresolvable ResourceArn with WAFNonexistentItemException instead of WAFUnavailableEntityException

> _Note: this issue was identified against the code base at commit `9197098354b5d12264cee56a1b6e943dbb09258f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateWebACL

## Description
Cause 1 of 1 (fixture wafv2-webacl-resource-association-workflow, step task#3): AssociateWebACL correctly refuses with HTTP 400, but it picks the wrong error CLASS — and therefore the wrong sentence — when the association's ResourceArn is well formed and names a supported protected-resource kind yet resolves to no resource.

AWS: Smithy (services/service-com-amazonaws-wafv2-awswaf-20190729/smithy-model/com-amazonaws-wafv2-awswaf-20190729.json) — AssociateWebACL takes required WebACLArn and ResourceArn (both target ResourceArn, @length(20..2048), @pattern("\\S")) and models BOTH WAFNonexistentItemException and WAFUnavailableEntityException, each a client error at HTTP 400 carrying a lone Message. The two shapes' own docs separate them: WAFUnavailableEntityException is "WAF couldn’t retrieve a resource that you specified for this operation. If you've just created a resource that you're using in this operation, you might just need to wait a few minutes ... Verify the resource specifications in your request parameters and then retry the operation", while WAFNonexistentItemException is "WAF couldn’t perform the operation because your resource doesn't exist". The recorded response for this step is HTTP 400 with __type `WAFUnavailableEntityException` and Message `AWS WAF couldn’t retrieve the resource that you requested. Retry your request.` — i.e. failing to RETRIEVE the protected resource named by ResourceArn is WAF's unavailable-entity class, not its nonexistent-item class. That whole sentence is fixed text for this error class: `AWS WAF couldn’t retrieve the resource that you requested. Retry your request.`, with the typographic apostrophe in "couldn’t" and the leading `AWS ` service prefix, and nothing interpolated from the request or from state — no resource name, ARN, id, timestamp or request id appears in it. The emulator already carries exactly this string as `UNAVAILABLE_ENTITY_MESSAGE` with a `unavailable_entity_exception()` constructor beside it (services/service-com-amazonaws-wafv2-awswaf-20190729/src/state.rs lines 152-161 and 228-234), so the wording is present and only the branch that selects it is wrong.

Emulator: the same call answers HTTP 400 with __type `WAFNonexistentItemException` and Message `AWS WAF couldn’t perform the operation because your resource doesn’t exist.` The status matches; the error code and the message both diverge. The handler resolves the ResourceArn over the in-process protected-resources hop and maps "the owning service holds nothing for this ARN" straight onto the nonexistent-item class.

Why: the error code is what an SDK turns into the exception TYPE a client catches, and WAF's two classes mean different things to a caller. WAFUnavailableEntityException means "WAF could not retrieve the resource you specified — verify it and retry", which is the documented, propagation-aware answer a client retries briefly after creating a load balancer / stage / API; WAFNonexistentItemException means "it does not exist", which callers treat as terminal and as a signal to fix the ARN. Against the emulator, code written for AWS that catches WAFUnavailableEntityException (or that retries it while a just-created resource propagates) never sees its exception at all and instead sees a terminal nonexistent-item failure, so an association that would have succeeded after a short retry is reported as a permanent bad-ARN error. Any client or test matching WAF's refusal text also fails, since the two sentences share no wording beyond the "AWS WAF couldn’t" prefix.

Fix: the AssociateWebACL handler's resource-resolution error mapping — the branch that fires when `crate::service::protected_resources::retrieved(...)` reports the ResourceArn absent must raise WAFUnavailableEntityException via the existing `crate::state::unavailable_entity_exception()` (and audit that class) instead of `crate::state::nonexistent_item_exception()`. The separate WebACLArn-naming-no-web-ACL branch below it is a different refusal and is not what this step exercises. NOTE for whoever fixes this: the current mapping was installed to satisfy the behavioral check in the now-RESOLVED issue 20261127T105702Z-elbv2-wafv2-associatewebacl-with-a-non-existent-load.md, which asserted the OPPOSITE class for a never-created Application Load Balancer ARN; a resolved issue covers no failure, and this recorded AWS response is the ground truth for the wire corpus. Hypothesis: if the two really do differ, the dimension is the KIND of resource ResourceArn names, so the mapping should key on `crate::state::ProtectedResourceForm` rather than be flipped back wholesale — the replay output does not expose this step's ResourceArn, so re-replay this fixture step together with that behavioral check before settling the branch. The open issue 20261127T144141Z-apigateway-cloudwatch-wafv2-associatewebacl-s-cross-scope-refusal.md covers a different branch of the same handler (the scope-mismatch WAFInvalidParameterException message) and does not cover this one.

Traces: wafv2-webacl-resource-association-workflow#task#3 (the cluster's only member).

## Evidence
Replay cluster divergence_key = `service=wafv2|AssociateWebACL|status=400->400|keys=$.Message,$.__type`, verdict mismatch, affected_count 1 (affected: wafv2-webacl-resource-association-workflow#task#3), owned_by [] and stub_path "" — nothing already filed owns this replay key.

Detail as reported by the replay:
  $.__type: value_mismatch (expected 'WAFUnavailableEntityException', got 'WAFNonexistentItemException')
  $.Message: value_mismatch (expected 'AWS WAF couldn’t retrieve the resource that you requested. Retry your request.', got 'AWS WAF couldn’t perform the operation because your resource doesn’t exist.')

Expected: HTTP 400, __type `WAFUnavailableEntityException`, Message `AWS WAF couldn’t retrieve the resource that you requested. Retry your request.` (entirely fixed text for this error class — no request- or state-derived values, no per-run id, host or timestamp).
Actual:   HTTP 400, __type `WAFNonexistentItemException`, Message `AWS WAF couldn’t perform the operation because your resource doesn’t exist.`
The HTTP status is correct; only the error code and the message diverge.

Smithy evidence (model_path services/service-com-amazonaws-wafv2-awswaf-20190729/smithy-model/com-amazonaws-wafv2-awswaf-20190729.json): AssociateWebACL errors include both WAFNonexistentItemException and WAFUnavailableEntityException (client, httpError 400, httpErrorDefaulted); WAFUnavailableEntityException doc "WAF couldn’t retrieve a resource that you specified for this operation ..." vs WAFNonexistentItemException doc "WAF couldn’t perform the operation because your resource doesn't exist ..."; AssociateWebACLResponse models no members.

Emulator code path (for orientation; the defect is the behavior, not these lines): services/service-com-amazonaws-wafv2-awswaf-20190729/src/ops/associate_web_acl.rs lines 228-254 — the comment there states the choice explicitly ("an ARN whose owner holds nothing names a resource that was never created, which is ... WAFNonexistentItemException ... and not the unavailable-entity class") and returns `crate::state::nonexistent_item_exception()`. The correct constructor and wording already exist at services/service-com-amazonaws-wafv2-awswaf-20190729/src/state.rs lines 152-161 (UNAVAILABLE_ENTITY_MESSAGE) and 228-234 (unavailable_entity_exception).

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Fixture wafv2-webacl-resource-association-workflow, steps task#1..task#2 create the REGIONAL web ACL the workflow uses and pass.
3. Step task#3: POST the wafv2 JSON-RPC target AWSWAF_20190729.AssociateWebACL with that WebACLArn and a well-formed ResourceArn of a supported protected-resource kind that names no existing resource, against the emulator's data endpoint.
4. Inspect the 400 body's __type and Message. Observed: ('WAFNonexistentItemException', 'AWS WAF couldn’t perform the operation because your resource doesn’t exist.'). Expected (recorded from AWS): ('WAFUnavailableEntityException', 'AWS WAF couldn’t retrieve the resource that you requested. Retry your request.').
5. The step's HTTP status (400) already matches, so a status-only comparison passes — the divergence is only visible on the error code and message.
6. Cross-check before settling the fix: the resolved behavioral check elbv2__wafv2.wafv2-associate-web-acl-with-a-never-created-load-balancer-rejected asserts the nonexistent-item class for a never-created ALB ARN, so re-replay both that check and this fixture step after the change.
