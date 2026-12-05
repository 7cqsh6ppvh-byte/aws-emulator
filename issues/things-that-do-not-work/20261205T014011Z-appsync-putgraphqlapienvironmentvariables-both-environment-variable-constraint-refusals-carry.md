Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync.environment-variable-key-with-leading-digit-rejected appsync.environment-variable-value-over-512-chars-rejected
Issue-Shape-Id: com.amazonaws.appsync#AWSDeepdishControlPlaneService
Issue-Key: appsync.environment-variable-key-with-leading-digit-rejected|run#21|AssertionError|assert got == expected, f"a key beginning with a digit gave {got!r}, expected {expected!r}"
Issue-Key: appsync.environment-variable-value-over-512-chars-rejected|run#18|AssertionError|assert got == (
Issue-Commit: d0dff04b7791c67f6cc5f830ec3f8e01ed697a51

# appsync PutGraphqlApiEnvironmentVariables: both environment-variable constraint refusals carry hand-written prose instead of AWS's "N validation error detected" message (2 causes)

> _Note: this issue was identified against the code base at commit `d0dff04b7791c67f6cc5f830ec3f8e01ed697a51`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutGraphqlApiEnvironmentVariables

## Description
PutGraphqlApiEnvironmentVariables refuses out-of-range environment variables with the right HTTP status and the right error code (BadRequestException), but with a message the emulator invents rather than the constraint-violation message AWS's framework emits for the modeled map. Both causes below are the same operation but two different rendering paths (map KEY constraints vs map VALUE constraints), each with its own fixed text, so each must be fixed on its own. The open issue issues/things-that-do-not-work/20261127T155934Z-appsync-control-plane-request-validation-10-net-new.md carries other environment-variable checks (put-environment-variables-hyphenated-key-rejected, put-environment-variables-key-length-bounds-rejected) and issues/things-that-do-not-work/20261029T174359Z-appsync-control-plane-error-semantics-not-found-bad.md carries put-environment-variables-invalid-key-rejected; neither carries the two checks below, so neither covers them.

Cause 1 of 2: a key that violates the modeled key constraints is refused with prose instead of the map-key constraint message.
AWS: Smithy (services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice/smithy-model/com-amazonaws-appsync-awsdeepdishcontrolplaneservice.json) models PutGraphqlApiEnvironmentVariables.environmentVariables as EnvironmentVariableMap, @length min 0 max 50, key EnvironmentVariableKey @length min 2 max 64 @pattern ^[A-Za-z]+\w*$, value EnvironmentVariableValue @length min 0 max 512; the operation declares BadRequestException. A key beginning with a digit violates the key pattern, and AWS answers HTTP 400 / BadRequestException with its standard constraint-violation message. Its fixed text is: "1 validation error detected: Value '" + the rendered WHOLE map + "' at 'environmentVariables' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 64, Member must have length greater than or equal to 2, Member must satisfy regular expression pattern: ^[A-Za-z]+\\w*$]". The variable part is only the echoed map, rendered as Java-map text {K1=V1, K2=V2, ...} from the request's own entries (the recorded run's '{GREETING_TEXT=hello from the api, Tier2=standard, 9LIVES=nine}' is one filling of that template, not part of it); the leading count is the number of validation errors detected, and the three bracketed clauses are the key shape's modeled constraints verbatim, in that order. Note the message does NOT name the offending key or the member path — it names the member 'environmentVariables' and echoes the whole map.
Emulator: answers BadRequestException with its own prose: "Invalid environment variable key 9LIVES: a key must be between 2 and 64 characters long, must begin with a letter, and can only contain letters, numbers, and the underscore character (_)." — none of AWS's fixed text, and it names the single offending key instead of echoing the map.
Why: callers and SDK/CLI users that parse or assert on the framework's constraint message (and tooling that extracts the member path 'environmentVariables' and the constraint list from it) see nothing it recognises; a message naming one key also hides that the same call may violate several constraints, which AWS reports with the "N validation error detected" count.
Fix: the PutGraphqlApiEnvironmentVariables input-validation/error-rendering component for appsync — the map-key constraint path must emit the modeled constraint-violation message (count + echoed map + member 'environmentVariables' + "Map keys must satisfy constraint: [...]" listing the key shape's length and pattern constraints) rather than a hand-written sentence.
Traces: appsync.environment-variable-key-with-leading-digit-rejected.

Cause 2 of 2: a value longer than 512 characters is refused with the wrong member path and only one of the two value constraints.
AWS: same model slice — the map VALUE is EnvironmentVariableValue @length min 0 max 512. A 513-character value is refused HTTP 400 / BadRequestException with fixed text "1 validation error detected: Value '" + the rendered WHOLE map + "' at 'environmentVariables' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 512, Member must have length greater than or equal to 0]". Variable part: only the echoed map ({WIDE_VALUE=<the oversized value as sent>} when one key is sent). Fixed and required: the member path is the map member 'environmentVariables' (NOT a per-entry path), the clause is "Map value must satisfy constraint", and BOTH modeled bounds are listed, max first then min.
Emulator: answers BadRequestException with "1 validation error detected: Value '<the 513-char value>' at 'environmentVariables.WIDE_VALUE' failed to satisfy constraint: Member must have length less than or equal to 512" — it echoes the bare value instead of the map, points at a per-entry path 'environmentVariables.<key>' that AWS never emits, drops the "Map value must satisfy constraint: [...]" wrapper, and lists only the max bound.
Why: a client matching AWS's wording (or keying off the member path reported for a map violation) does not match; the path 'environmentVariables.WIDE_VALUE' also leaks the key into a field AWS keeps constant, so error-routing by member path mis-buckets every oversized value under a different path.
Fix: the same appsync PutGraphqlApiEnvironmentVariables validation/error-rendering component — the map-value constraint path must render the map member path, the "Map value must satisfy constraint" wrapper and the full bound list.
Traces: appsync.environment-variable-value-over-512-chars-rejected.

## Evidence
Failing checks (verdict: mismatch, both): appsync.environment-variable-key-with-leading-digit-rejected, appsync.environment-variable-value-over-512-chars-rejected.

Cause 1 — appsync.environment-variable-key-with-leading-digit-rejected, assertion at check line 137:
  assert got == expected, f"a key beginning with a digit gave {got!r}, expected {expected!r}"
  ACTUAL (emulator): ('BadRequestException', 'Invalid environment variable key 9LIVES: a key must be between 2 and 64 characters long, must begin with a letter, and can only contain letters, numbers, and the underscore character (_).')
  EXPECTED (AWS): ('BadRequestException', "1 validation error detected: Value '{GREETING_TEXT=hello from the api, Tier2=standard, 9LIVES=nine}' at 'environmentVariables' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 64, Member must have length greater than or equal to 2, Member must satisfy regular expression pattern: ^[A-Za-z]+\\w*$]")
  The error CODE matches; only the message diverges. Fixed text = everything outside the quoted map echo; variable = the map echo, built from the request's entries.

Cause 2 — appsync.environment-variable-value-over-512-chars-rejected, assertion at check line 140 (check source, lines 3862-3867 of the suite report):
  assert got == (
      "BadRequestException",
      f"1 validation error detected: Value '{{WIDE_VALUE={too_wide}}}' at 'environmentVariables'"
      " failed to satisfy constraint: Map value must satisfy constraint: [Member must have"
      " length less than or equal to 512, Member must have length greater than or equal to 0]",
  ), f"a 513-char value drew {got!r}"
  ACTUAL (emulator): ('BadRequestException', "1 validation error detected: Value '<513 chars>' at 'environmentVariables.WIDE_VALUE' failed to satisfy constraint: Member must have length less than or equal to 512")
  Divergences: value echoed bare instead of as the map {WIDE_VALUE=...}; member path 'environmentVariables.WIDE_VALUE' instead of 'environmentVariables'; missing "Map value must satisfy constraint: [...]" wrapper; missing "Member must have length greater than or equal to 0".

Model evidence: smithy_query(query="shape", shape="EnvironmentVariableMap,EnvironmentVariableKey,EnvironmentVariableValue", model_path="services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice/smithy-model/com-amazonaws-appsync-awsdeepdishcontrolplaneservice.json") returns EnvironmentVariableMap length {min 0, max 50}, key length {2,64} pattern ^[A-Za-z]+\w*$, value length {0,512} — exactly the bounds and pattern AWS lists in the two messages.

Both checks also verify that the refusal stores nothing (the previously stored 512-char and empty values keep being served to a resolver through ctx.env); those legs were not reached because the message assertion fired first.

## Steps to Reproduce
Cause 1 (key pattern):
1. CreateGraphqlApi (authenticationType=API_KEY or AWS_IAM) and note apiId.
2. Call PutGraphqlApiEnvironmentVariables with environmentVariables = {"GREETING_TEXT": "hello from the api", "Tier2": "standard", "9LIVES": "nine"} — the third key violates EnvironmentVariableKey's @pattern ^[A-Za-z]+\w*$.
   EXPECTED: HTTP 400, code BadRequestException, message "1 validation error detected: Value '{GREETING_TEXT=hello from the api, Tier2=standard, 9LIVES=nine}' at 'environmentVariables' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 64, Member must have length greater than or equal to 2, Member must satisfy regular expression pattern: ^[A-Za-z]+\\w*$]" (the quoted map is the only variable part).
   ACTUAL: BadRequestException with "Invalid environment variable key 9LIVES: a key must be between 2 and 64 characters long, ...".
3. GetGraphqlApiEnvironmentVariables must still show the previously stored map unchanged.

Cause 2 (value length):
1. CreateGraphqlApi with authenticationType=AWS_IAM; StartSchemaCreation with "type Query { reveal: String }\nschema { query: Query }" and poll GetSchemaCreationStatus to SUCCESS/ACTIVE.
2. PutGraphqlApiEnvironmentVariables with {"WIDE_VALUE": <exactly 512 chars>, "BLANK_VALUE": ""} — accepted and echoed.
3. PutGraphqlApiEnvironmentVariables with a SINGLE entry {"WIDE_VALUE": <exactly 513 chars>}.
   EXPECTED: HTTP 400, BadRequestException, message "1 validation error detected: Value '{WIDE_VALUE=<the 513-char value>}' at 'environmentVariables' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 512, Member must have length greater than or equal to 0]".
   ACTUAL: message "1 validation error detected: Value '<the 513-char value>' at 'environmentVariables.WIDE_VALUE' failed to satisfy constraint: Member must have length less than or equal to 512".
4. GetGraphqlApiEnvironmentVariables must still return the 512-char and empty values, and a resolver reading ctx.env must still serve them.
