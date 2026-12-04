Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-tag-resource-resource-length-bound
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-tag-resource-resource-length-bound
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|TagResource|4xx->4xx|$.message
Issue-Commit: 35b9cbd20f1cbd320a2b05f6a6ee0b971fed9261

# lambda TagResource: ValidationException message for a resource label at the length maximum diverges from AWS

> _Note: this issue was identified against the code base at commit `35b9cbd20f1cbd320a2b05f6a6ee0b971fed9261`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
Cause 1 of 1: TagResource's refusal message for a `Resource` path label that sits at the modelled length maximum but does not match the taggable-ARN pattern is not the message AWS serves.

AWS: Smithy (services/service-com-amazonaws-lambda-awsgirapiservice) models TagResource.Resource -> TaggableResource as @required @httpLabel with @length {min: 1, max: 10000} and @pattern "^arn:(aws[a-zA-Z-]*):lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\\d{1}:\\d{12}:(function:[a-zA-Z0-9-_]+(:(\\$LATEST|[a-zA-Z0-9-_]+))?|code-signing-config:csc-[a-z0-9]{17}|event-source-mapping:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}|(capacity-provider|network-connector):[a-zA-Z0-9-_]{1,64})$"; TagResource's modelled errors are InvalidParameterValueException (400), ResourceConflictException (409), ResourceNotFoundException (404), TooManyRequestsException (429), ServiceException (500). A value that is INSIDE the length bound but outside the pattern therefore violates exactly one constraint, and the recording shows AWS answering HTTP 400 with the single-violation ValidationException template:
  "1 validation error detected: Value '<resource>' at 'resource' failed to satisfy constraint: Member must satisfy regular expression pattern: <the pattern above>"
Fixed text of that message: "<n> validation error(s) detected: Value '", "' at '", "' failed to satisfy constraint: Member must satisfy regular expression pattern: ". Variable parts taken from the request and the model: the echoed value (<resource>, the request's path label), the member path ("resource"), the violation count (1, because only the pattern clause applies when the value is within @length), and the pattern literal. Nothing in this message is per-run: no request id, clock time or generated id participates, so the whole string is a requirement.

Emulator: answers the same HTTP 400 but serves a DIFFERENT $.message body for the same request. The replay reports the cluster as service=lambda|TagResource|status=400->400|keys=$.message, i.e. the status matches and only the message text diverges; the cluster's `detail` record is clipped by the reporter immediately after the echoed value (the value is a ~10k-character run), so the emulator's exact wording is not reproduced in the replay record and must be read off a re-replay of the two steps named under Traces. What the replay does establish deterministically is that the emulator does not emit AWS's single-violation pattern sentence for this input.

Why: a client that parses or asserts on Lambda's ValidationException text (the SDK/CLI surface it verbatim, and test suites and policy tooling key on the violation count and the "Member must satisfy regular expression pattern:" clause) sees a different refusal than AWS for a tagging call with a malformed resource ARN. Callers that count the reported violations, or that read back the offending member path, draw the wrong conclusion about which constraint failed, so the error is not actionable the way the real service's is.

Fix: TagResource's input validation / the shared constraint-reporting helper for the `Resource` httpLabel in the lambda service crate — the component that builds the "N validation error(s) detected: ..." sentence must apply the modelled @length and @pattern clauses for TaggableResource exactly (a value within 1..10000 that fails only the pattern yields exactly one clause, the pattern clause, with the model's pattern literal), and the serializer must emit it as the 400 body's `message`.

Related but NOT owning this cluster: the replay marks this cluster `owned_by: []`. The open issues 20261202T014717Z-lambda-two-violation-validationexception-renders-the-pattern-clause.md, 20261201T231516Z-lambda-2-causes-a-two-violation-validationexception-lists.md and 20261203T223416Z-lambda-refusal-messages-diverge-from-aws-per-member.md cover clause ORDER inside two-violation messages on other members/operations; neither carries TagResource's `resource` label or this fixture's replay key, so neither closes this divergence.

Traces: lambda-tag-resource-resource-length-bound#task#1 and lambda-tag-resource-resource-length-bound#task#2 (one cluster, 2 affected steps).

## Evidence
Replay cluster (trace set simparity-wire-aws-v1, divergence index 46):
  service: lambda
  operation: TagResource
  verdict: mismatch
  divergence_key: service=lambda|TagResource|status=400->400|keys=$.message
  expected_status: 400, actual_status: 400
  fixture_id: lambda-tag-resource-resource-length-bound
  step_key: task#1
  affected (2): lambda-tag-resource-resource-length-bound#task#1, lambda-tag-resource-resource-length-bound#task#2
  owned_by: [] (net-new), stub_path: ""
  detail: "$.message: value_mismatch (expected \"1 validation error detected: Value 'xxxx…(the ~10k-character resource label)…\" ...)" — the reporter clips the record after the echoed value, so the emulator's actual message text is not carried in the replay record; the diverging key is $.message and the status agrees (400 -> 400).

Expected (AWS, from the recording + the Smithy model): HTTP 400, body message =
  1 validation error detected: Value '<resource>' at 'resource' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:(aws[a-zA-Z-]*):lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:(function:[a-zA-Z0-9-_]+(:(\$LATEST|[a-zA-Z0-9-_]+))?|code-signing-config:csc-[a-z0-9]{17}|event-source-mapping:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}|(capacity-provider|network-connector):[a-zA-Z0-9-_]{1,64})$
  — exactly ONE clause, because the probed value is inside @length {min:1,max:10000} and only @pattern fails.

Actual (emulator): HTTP 400 with a body whose `message` is not that string.

Smithy citations: TagResource.Resource @required @httpLabel, target TaggableResource, @length min 1 max 10000, @pattern as above; http binding POST /2017-03-31/tags/{Resource} (success 204); modelled errors InvalidParameterValueException/ResourceConflictException/ResourceNotFoundException/TooManyRequestsException/ServiceException.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from it.
2. Replay the wire corpus (replay_wire_corpus) and look at the cluster keyed service=lambda|TagResource|status=400->400|keys=$.message.
3. Specifically re-replay fixture lambda-tag-resource-resource-length-bound, steps task#1 and task#2: each issues POST /2017-03-31/tags/{Resource} where {Resource} is a resource label at the modelled length maximum (10000 characters) that is not a Lambda taggable ARN, with a non-empty Tags map.
4. Compare the 400 response body's `message` against AWS's recorded single-violation text: "1 validation error detected: Value '<resource>' at 'resource' failed to satisfy constraint: Member must satisfy regular expression pattern: <TaggableResource pattern>". The emulator serves a different string; the status (400) and the HTTP shape match.
