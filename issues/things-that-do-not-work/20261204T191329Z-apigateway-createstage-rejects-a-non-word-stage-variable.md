Issue-Source: trace-sweep-divergence
Issue-Trace: apigateway-stage-variable-name-value-and-length-constraints
Issue-Step: task#9
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigateway-stage-variable-name-value-and-length-constraints
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|CreateStage|4xx->4xx|$.message
Issue-Commit: 21e63f0547d70b71830e904f5ec16aeeb68001ec

# apigateway CreateStage rejects a non-word stage variable name with the emulator's combined name-and-value sentence instead of AWS's "Invalid stage variable name" text

> _Note: this issue was identified against the code base at commit `21e63f0547d70b71830e904f5ec16aeeb68001ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStage

## Description
ONE net-new cause on the apigateway (REST, BackplaneControlService) wire surface: CreateStage refuses a stage-variable KEY containing a non-word character with the right HTTP status and error class, but renders a refusal MESSAGE in the emulator's own vocabulary instead of AWS's. An error message is a requirement, so this is a divergence even though the status matches.

Cause 1 of 1: CreateStage's BadRequestException for an illegal stage variable NAME uses a combined name-and-value sentence instead of AWS's name-specific sentence (fixture apigateway-stage-variable-name-value-and-length-constraints, step task#9).

AWS: Smithy apigateway CreateStage — POST /restapis/{restApiId}/stages, success code 201; input member `variables` targets MapOfStringToString (the model declares NO @pattern/@length on the map's key or value, so the charset rule is not modelled); modelled errors BadRequestException 400, ConflictException 409, NotFoundException 404, LimitExceededException 429, TooManyRequestsException 429, UnauthorizedException 401. Recorded behavior (plus AWS's documented rule that a stage variable name may contain only alphanumeric characters and underscores): a `variables` entry whose KEY contains any character outside [A-Za-z0-9_] is refused 400 BadRequestException whose message is name-specific. The message template is: the fixed text `Invalid stage variable name: `, then the offending key taken VERBATIM from the request's `variables` map, then the fixed text `.  Please use names with only word characters.` — note AWS's two spaces between the period and `Please`. The only variable part is the offending key; nothing about the variable's VALUE appears in this message, and no value-charset regex is quoted. (In the recording the key happens to be `bad-name`, which fills the template — the literal `bad-name` is not part of the requirement.)

Emulator: same 400 and same error class, but the message is the emulator's own single combined sentence covering both rules at once: `Variable names can have alphanumeric and underscore characters, and the values must match [A-Za-z0-9-._~:/?#&=,]+`. It does not name the offending key at all, it does not use AWS's fixed wording, and it leaks the emulator's internal value-charset regex onto a refusal that AWS raises purely about the name. The emulator appears to emit one shared message for the name rule and the value rule rather than selecting the rule that actually failed.

Why: a client relying on AWS's behavior cannot tell WHICH variable it got wrong. AWS names the offending key in the message, so a deploy tool or CI job that writes several stage variables can point the operator at the bad one and SDK/CLI golden-output tests match on `Invalid stage variable name: <name>`; against the emulator the key is absent and the string is unrecognised, so such a test fails and the operator is handed a regex describing the VALUE rule for a NAME violation — the wrong diagnosis. Tooling that distinguishes the name violation from the value violation by message (they are distinct refusals in AWS) cannot distinguish them here, because both arrive as the same sentence.

Fix: the CreateStage handler's stage-variable validation — split the single combined `variables` refusal into the two refusals AWS raises and emit AWS's name-specific BadRequestException text, interpolating the offending key from the request, rather than one shared sentence that quotes the value-charset regex.

Traces: apigateway-stage-variable-name-value-and-length-constraints#task#9 (CreateStage, 400 vs 400, key $.message).

Related but NOT covering: open issue 20261130T050522Z-apigateway-400-validation-refusal-messages-diverge-from-aws.md bundles eight other apigateway 400 message-text divergences (enum value-set ordering, pattern anchors, the UpdateRestApi patch validator) and its own prose states that the CreateStage stage-variable-name cluster is owned ELSEWHERE; it does not carry this cluster's replay key. Issue 20261128T021230Z-apigateway-badrequestexception-messages-diverge-from-aws-wording-on.md, which previously owned this message, is RESOLVED (status fixed), so it does not cover this failure — the replay reports this cluster with stub_path "" and owned_by [], i.e. unowned, which makes it a regression of that earlier fix. The over-length-key sibling in the same fixture (task#13) is a DIFFERENT cause and is owned by 20261130T050522Z-apigateway-accepts-control-plane-requests-aws-refuses-so.md; it is not re-filed here.

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true (/__admin/health answered 200 and the :40261 data listener accepts), 238 fixtures replayed, 2301 steps (2244 passed, 57 mismatched, 0 errored, 0 blocked), score_pct 97.5, 41 divergence clusters, bootstrap_signal false. This cluster carries stub_path "" and owned_by [] — nothing already filed covers it.

Cause 1 — fixture apigateway-stage-variable-name-value-and-length-constraints, step task#9, service apigateway, operation CreateStage, verdict mismatch, affected_count 1, divergence_key service=apigateway|CreateStage|status=400->400|keys=$.message. expected_status 400, actual_status 400 — the status and the error class (BadRequestException) AGREE; only $.message diverges.

  Expected $.message: "Invalid stage variable name: bad-name.  Please use names with only word characters."
  Actual   $.message: "Variable names can have alphanumeric and underscore characters, and the values must match [A-Za-z0-9-._~:/?#&=,]+"

Message anatomy of the expected text:
  - fixed: "Invalid stage variable name: "
  - variable: the offending stage-variable KEY, copied from the request's `variables` map (in this recording `bad-name`)
  - fixed: ".  Please use names with only word characters." (two spaces after the period, terminating period included)
Nothing in the expected message is a per-run value: there is no request id, timestamp, generated id, host or port in it, and the one interpolated token is an input the caller supplied, so both sides see it.

Message anatomy of the actual text: entirely fixed emulator prose, with no interpolation at all — the offending key never appears, and the quoted charset `[A-Za-z0-9-._~:/?#&=,]+` is the stage-variable VALUE rule, not the NAME rule that failed.

Smithy (services/service-com-amazonaws-apigateway-backplanecontrolservice/smithy-model/com-amazonaws-apigateway-backplanecontrolservice.json), CreateStage: http POST /restapis/{restApiId}/stages code 201; input_shape CreateStageRequest with restApiId (String, @httpLabel, required), stageName (String, required), deploymentId (String, required), variables -> MapOfStringToString; output_shape Stage; errors BadRequestException(400), ConflictException(409), LimitExceededException(429), NotFoundException(404), TooManyRequestsException(429), UnauthorizedException(401). MapOfStringToString carries no key/value pattern or length constraint, so the charset rule is recorded behavior (plus AWS documentation), not a modelled constraint — which is why the refusal text itself is the only contract a client can observe.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(). Locate the cluster with divergence_key service=apigateway|CreateStage|status=400->400|keys=$.message — fixture apigateway-stage-variable-name-value-and-length-constraints, step task#9, owned_by [], stub_path "".
2. By hand against the emulator's apigateway endpoint: create a REST API and a deployment, then POST /restapis/{restApiId}/stages with a body whose `variables` map has a key containing a non-word character, e.g. {"stageName":"s1","deploymentId":"<deploymentId>","variables":{"bad-name":"ok"}}.
3. Observe HTTP 400 BadRequestException on both AWS and the emulator, then compare $.message. Expected: "Invalid stage variable name: bad-name.  Please use names with only word characters." — the offending key interpolated, two spaces after the period. Actual: "Variable names can have alphanumeric and underscore characters, and the values must match [A-Za-z0-9-._~:/?#&=,]+" — no key named, value-charset regex quoted.
4. Confirm the message is key-specific, not fixed: repeat with a different illegal key (e.g. {"a.b":"ok"}). AWS's message must name that key; the emulator returns the identical sentence either way.
5. Confirm the name rule and the value rule are distinct refusals: POST a stage whose variable NAME is legal but whose VALUE contains a character outside [A-Za-z0-9-._~:/?#&=,] and check that the emulator emits the same combined sentence for both failures, where AWS words the name violation as in step 3.
6. Re-replay fixture apigateway-stage-variable-name-value-and-length-constraints and confirm step task#9 passes; steps task#11-task#14 of the same fixture belong to other, already-owned causes and may still diverge.
