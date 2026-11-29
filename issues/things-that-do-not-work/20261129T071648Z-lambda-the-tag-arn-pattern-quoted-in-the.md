Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-microvms-tag-error-paths
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-microvms-tag-error-paths
Issue-Shape-Id: com.amazonaws.lambdamicrovms#LambdaMicrovms
Issue-Key: lambda|TagResource|4xx->4xx|$.message
Issue-Key: lambda|ListTags|4xx->4xx|$.message
Issue-Key: lambda|UntagResource|4xx->4xx|$.message
Issue-Commit: 155a8c4889ccb8ac7bb2e1a4f043c60853908607

# lambda: the tag-ARN pattern quoted in the TaggableResource validation refusal omits AWS's layer alternative

> _Note: this issue was identified against the code base at commit `155a8c4889ccb8ac7bb2e1a4f043c60853908607`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
Three net-new causes, one per tagging operation, all of the same shape: when the `Resource` path label does not match the taggable-ARN pattern, the emulator answers the right status (400) and the right error class but quotes a regular expression that is NOT the one AWS quotes — AWS's pattern carries a `layer:([a-zA-Z0-9-_]+)` alternative that the emulator's does not. Because the quoted pattern is the only place a client learns which ARNs the operation accepts, and because the same pattern presumably gates acceptance, the emulator both misreports the rule and (Hypothesis) refuses layer ARNs that AWS accepts for tagging.

Shared root cause: the taggable-resource ARN pattern used by the lambda tagging operations is the one spelled out in the checked-in Smithy model, which is stale relative to the service. Smithy: TagResource/ListTags/UntagResource input member `Resource` targets `TaggableResource`, @httpLabel, required, @length 1..10000, @pattern `^arn:(aws[a-zA-Z-]*):lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:(function:[a-zA-Z0-9-_]+(:(\$LATEST|[a-zA-Z0-9-_]+))?|code-signing-config:csc-[a-z0-9]{17}|event-source-mapping:[0-9a-fA-F]{8}-...|(capacity-provider|network-connector):[a-zA-Z0-9-_]{1,64})$` — i.e. the on-disk model itself lacks the `layer:` alternative, while the recorded AWS response for all three operations contains it. The recording is the wire authority here, so the fix must not simply re-read the stale model pattern.

Message anatomy (same for all three causes): AWS answers HTTP 400 with the message `1 validation error detected: Value '<resource>' at 'resource' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>`. Fixed text: `1 validation error detected: Value '`, `' at 'resource' failed to satisfy constraint: Member must satisfy regular expression pattern: `. Variable from the request: `<resource>` (the offending ARN string as sent — in the fixture `totally-not-an-arn`, which is only this run's value and not part of the template). Service-fixed, NOT per-request: `<pattern>`, which must be AWS's taggable-resource pattern verbatim, including the `layer:([a-zA-Z0-9-_]+)|` alternative between the `function:` and `code-signing-config:` alternatives.

Cause 1 of 3: TagResource (POST /2017-03-31/tags/{Resource}).
AWS: 400, message as above, with the pattern alternation `...:(function:[a-zA-Z0-9-_]+(:(\$LATEST|[a-zA-Z0-9-_]+))?|layer:([a-zA-Z0-9-_]+)|code-signing-config:csc-[a-z0-9]{17}|event-source-mapping:...|(capacity-provider|network-connector):[a-zA-Z0-9-_]{1,64})`.
Emulator: 400 with the identical sentence but the pattern printed WITHOUT `layer:([a-zA-Z0-9-_]+)|` — `function:` is followed directly by `code-signing-config:`.
Why: a client that reads the pattern out of the refusal (or pins the refusal message in a test) is told layer ARNs are not taggable; a client tagging a layer ARN is refused where AWS succeeds.
Fix: the taggable-ARN pattern constant used by the TagResource handler's input validation for the lambda service (the Resource/TaggableResource validator), not the model file.
Traces: lambda-microvms-tag-error-paths#task#1.

Cause 2 of 3: ListTags (GET /2017-03-31/tags/{Resource}).
AWS: same 400 refusal and the same pattern text, including the `layer:` alternative.
Emulator: same truncated pattern as Cause 1.
Why: a read of a layer's tags is refused as malformed instead of being served, and the refusal text misstates the accepted ARN forms.
Fix: the same validator as reached from the ListTags handler.
Traces: lambda-microvms-tag-error-paths#task#2.

Cause 3 of 3: UntagResource (DELETE /2017-03-31/tags/{Resource}?tagKeys=...).
AWS: same 400 refusal and the same pattern text, including the `layer:` alternative.
Emulator: same truncated pattern as Cause 1.
Why: tag removal on a layer ARN cannot be expressed, and the refusal text misstates the accepted ARN forms.
Fix: the same validator as reached from the UntagResource handler.
Traces: lambda-microvms-tag-error-paths#task#3.

An open issue, 20261128T011751Z-lambda-10-net-new-causes-in-the-control.md, describes the same family (its Cause 2: 'the regular-expression text quoted in a pattern ValidationException is not AWS's pattern') for DeleteLayerVersion, DeleteResourcePolicy and CreateFunctionUrlConfig. It says nothing about TaggableResource and carries none of the replay keys above, so these three causes are filed here.

## Evidence
Replay of fixture `lambda-microvms-tag-error-paths` against the emulator, 3 mismatch clusters (status matched 400->400; the only diverging key is `$.message`).

Cause 1 — step task#1, TagResource:
expected `1 validation error detected: Value 'totally-not-an-arn' at 'resource' failed to satisfy constraint: Member must satisfy regular expression pattern: arn:(aws[a-zA-Z-]*):lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:(function:[a-zA-Z0-9-_]+(:(\$LATEST|[a-zA-Z0-9-_]+))?|layer:([a-zA-Z0-9-_]+)|code-signing-config:csc-[a-z0-9]{17}|event-source-mapping:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}|(capacity-provider|network-connector):[a-zA-Z0-9-_]{1,64})`
got the same sentence with `|layer:([a-zA-Z0-9-_]+)` absent: `...(function:[a-zA-Z0-9-_]+(:(\$LATEST|[a-zA-Z0-9-_]+))?|code-signing-config:csc-[a-z0-9]{17}|...)`.

Cause 2 — step task#2, ListTags: byte-identical expected/actual pair to Cause 1 (same missing alternative).
Cause 3 — step task#3, UntagResource: byte-identical expected/actual pair to Cause 1 (same missing alternative).

The only difference in each pair is the missing `layer:([a-zA-Z0-9-_]+)|` alternative; the fixed sentence text, the quoted request value and the HTTP status all match. On-disk model cross-check (smithy_query, services/service-com-amazonaws-lambda-awsgirapiservice): TaggableResource's @pattern also lacks the `layer:` alternative, which is where the emulator's string comes from.

## Steps to Reproduce
1. Boot the emulator and replay fixture `lambda-microvms-tag-error-paths` (steps task#1, task#2, task#3).
2. Or by hand, against the lambda endpoint:
   - `POST /2017-03-31/tags/totally-not-an-arn` with a Tags body (TagResource)
   - `GET  /2017-03-31/tags/totally-not-an-arn` (ListTags)
   - `DELETE /2017-03-31/tags/totally-not-an-arn?tagKeys=k` (UntagResource)
   Each answers 400; compare the `message` field's quoted regular expression with AWS's — the emulator's omits the `layer:([a-zA-Z0-9-_]+)|` alternative.
3. Confirming the fix: tag/list/untag with a well-formed layer ARN such as `arn:aws:lambda:us-west-2:000000000000:layer:my-layer` must not be refused as a pattern violation, and the refusal message for a malformed ARN must quote the pattern including the layer alternative.
