Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-guardrail-tag-quota-boundary-and-retag
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-guardrail-tag-quota-boundary-and-retag
Issue-Shape-Id: com.amazonaws.bedrock#AmazonBedrockControlPlaneService
Issue-Key: bedrock|TagResource|4xx->4xx|$.message
Issue-Commit: 4c915e7c98483b03b4f6c3ff0e014374c858ae6d

# bedrock TagResource tag-quota refusal message is emulator-authored

> _Note: this issue was identified against the code base at commit `4c915e7c98483b03b4f6c3ff0e014374c858ae6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
Cause 1 of 1: the bedrock control plane's TagResource tag-quota refusal carries an emulator-authored sentence instead of the AWS TooManyTagsException message.

AWS: TagResource models TooManyTagsException (errorKind client, httpError 400) — Smithy: bedrock#TagResource errors include TooManyTagsException @httpError 400; TagResourceRequest.tags -> TagList (@length min 0 max 200); TooManyTagsException documented as "The request contains more tags than can be associated with a resource (50 tags per resource). The maximum number of tags includes both existing tags and those included in your current request." When a tag request would push a resource's combined (existing + requested) user-tag set past the per-resource quota, AWS answers HTTP 400 with x-amzn-errortype TooManyTagsException and the message "The resultant tag set must not have more than 50 user tags." — recorded behavior for the message text, which the model does not pin. Fixed text of that message: "The resultant tag set must not have more than" ... "user tags."; its only variable part is the per-resource user-tag quota (50 per the modeled documentation). No value from the request or from emulator state appears in it.

Emulator: the same request is refused with the correct status 400 and errortype, but the message body is "You can assign a maximum of 50 tags to a resource" — a sentence AWS never emits for this error class. Replay reports $.message value_mismatch (expected 'The resultant tag set must not have more than 50 user tags.', got 'You can assign a maximum of 50 tags to a resource').

Why: a client that distinguishes a resultant-tag-set overflow from other tagging failures by the message it is handed — error-mapping layers, retry/limit heuristics, assertions in SDK integration tests and user-facing surfacing of the AWS sentence — sees text that matches nothing AWS produces, so the refusal is reported with wording the caller cannot correlate with AWS's documented tag-quota behavior.

Fix: the bedrock control plane TagResource handler's tag-quota validation, where the TooManyTagsException is constructed — the message template belongs there, with the quota substituted into AWS's fixed sentence rather than an emulator-authored one. Other bedrock message divergences in this corpus are owned by the open issues 20261127T202739Z-bedrock-control-plane-refusal-messages-are-emulator-authored.md and 20261127T202739Z-bedrock-job-and-policy-identifier-refusals-answer-404.md; neither covers TagResource, and the catalog issue 20261126T224235Z-bedrock-foundation-model-and-inference-profile-catalogs-diverge.md covers only the two list catalogs.

Traces: bedrock-guardrail-tag-quota-boundary-and-retag#task#4 (TagResource, expected 400 / actual 400, message only).

## Evidence
Fixture bedrock-guardrail-tag-quota-boundary-and-retag, step task#4, operation TagResource (service bedrock).
Expected (recorded AWS): HTTP 400, x-amzn-errortype TooManyTagsException, body $.message = 'The resultant tag set must not have more than 50 user tags.'
Actual (emulator): HTTP 400, body $.message = 'You can assign a maximum of 50 tags to a resource'
Replay detail: "$.message: value_mismatch (expected 'The resultant tag set must not have more than 50 user tags.', got 'You can assign a maximum of 50 tags to a resource')". Status and error code agree; only the message text diverges.
Smithy model consulted: services/service-com-amazonaws-bedrock-amazonbedrockcontrolplaneservice — TagResource errors {AccessDeniedException 403, InternalServerException 500, ResourceNotFoundException 404, ThrottlingException 429, TooManyTagsException 400, ValidationException 400}; TooManyTagsException doc states the 50-tags-per-resource quota counts existing plus requested tags.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Replay fixture bedrock-guardrail-tag-quota-boundary-and-retag up to step task#4: tag a bedrock guardrail so that the combined existing + requested user-tag set exceeds the 50-tag-per-resource quota (the fixture tags up to the boundary, then re-tags past it).
3. Observe the 400 response body: the emulator returns $.message 'You can assign a maximum of 50 tags to a resource' where AWS returns 'The resultant tag set must not have more than 50 user tags.'
