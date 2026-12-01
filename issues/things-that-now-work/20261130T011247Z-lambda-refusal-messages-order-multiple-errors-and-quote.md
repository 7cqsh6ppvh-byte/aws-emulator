Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-add-layer-version-permission-action-length-bound
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-add-layer-version-permission-action-length-bound lambda-list-aliases-function-version-length-bounds lambda-delete-function-url-config-qualifier-length-bounds lambda-delete-function-url-config-version-suffix-in-name-refused-alias-suffix-deleted lambda-lls-malformed-layer-name-vs-absent-name capacity-provider-delete-name-grammar-cells lambda-invoke-payload-parsed-as-json-whatever-content-type lambda-create-function-file-system-access-point-arn-grammar
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|AddLayerVersionPermission|4xx->4xx|$.message
Issue-Key: lambda|ListAliases|4xx->4xx|$.message
Issue-Key: lambda|DeleteFunctionUrlConfig|4xx->4xx|$.message
Issue-Key: lambda|GetLayerVersion|4xx->4xx|$.message
Issue-Key: lambda|DeleteCapacityProvider|4xx->4xx|$.message
Issue-Key: lambda|DeleteCapacityProvider|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|Invoke|4xx->4xx|$.message
Issue-Key: lambda|CreateFunction|4xx->4xx|$.message
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda refusal messages order multiple errors and quote patterns unlike AWS (7 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddLayerVersionPermission

## Description
Seven refusals return the right HTTP status and the right error class but a message body that differs from AWS's: the per-member constraint failures are emitted in the wrong relative order, one of them is omitted entirely, two quote a regular expression that is not the one AWS quotes, one reports a different prerequisite than the one AWS checks first, and one reproduces a borrowed Jackson parser sentence with one word changed. In every case the request value echoed in the message is correct; the fixed text around it is not.

Cause 1 of 7: AddLayerVersionPermission -- when 'action' fails both its @pattern and its @length, AWS emits the pattern failure first, then the length failure. AWS: recorded behavior only -- "2 validation errors detected: Value '<action>' at 'action' failed to satisfy constraint: Member must satisfy regular expression pattern: lambda:GetLayerVersion; Value '<action>' at 'action' failed to satisfy constraint: Member must have length less than or equal to 22". The two sentences are fixed text apart from the echoed value and the limit 22. Emulator: emits the length failure first and the pattern failure second. Why: a client that string-matches the first reported constraint (common in SDK integration tests and in CLI error surfacing) sees a length problem where AWS reports a grammar problem. Fix: the multi-error accumulator in AddLayerVersionPermission's input validation -- constraint failures for a single member must be appended pattern-before-length. Traces: lambda-add-layer-version-permission-action-length-bound#task#2.

Cause 2 of 7: ListAliases -- same inverted ordering for 'functionVersion'. AWS: recorded behavior only -- "2 validation errors detected: Value '' at 'functionVersion' failed to satisfy constraint: Member must satisfy regular expression pattern: (\\$LATEST(\\.PUBLISHED)?|[0-9]+); Value '' at 'functionVersion' failed to satisfy constraint: Member must have length greater than or equal to 1". Emulator: length sentence first, pattern sentence second. Why: as cause 1. Fix: ListAliases input validation's multi-error accumulator. Traces: lambda-list-aliases-function-version-length-bounds#task#9.

Cause 3 of 7: DeleteFunctionUrlConfig -- an empty 'qualifier' must produce TWO validation errors, not one. AWS: recorded behavior only -- "2 validation errors detected: Value '' at 'qualifier' failed to satisfy constraint: Member must satisfy regular expression pattern: ((?!^\\d+$)^[0-9a-zA-Z-_]+$); Value '' at 'qualifier' failed to satisfy constraint: Member must have length greater than or equal to 1". Emulator: "1 validation error detected: ...must have length greater than or equal to 1" -- the @pattern check is skipped for the empty string, so both the count prefix and the body are wrong. Why: a client sees one violated constraint where AWS reports two, and never learns the qualifier grammar. Fix: DeleteFunctionUrlConfig's qualifier validation -- the pattern check must run on the empty value too, and its failure must be accumulated before the length failure. Traces: lambda-delete-function-url-config-qualifier-length-bounds#task#7 (cluster also covers lambda-delete-function-url-config-version-suffix-in-name-refused-alias-suffix-deleted#task#7).

Cause 4 of 7: GetLayerVersion -- the layerName @pattern quoted in the refusal is not AWS's. AWS: recorded behavior only -- the quoted pattern is "(arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\\d{1}:\\d{12}:layer:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+". Emulator: quotes a variant with {1,140} repetition bounds spliced into both alternatives and the grouping parentheses moved. Why: the quoted pattern is the only machine-readable statement of the accepted grammar in the refusal; a client that compiles it to pre-validate locally compiles a different language than the service accepts. Fix: the layerName refusal text in the layer-name validator (the pattern string must be the literal AWS quotes, independent of whatever the emulator compiles internally). Traces: lambda-lls-malformed-layer-name-vs-absent-name#task#1, #task#3.

Cause 5 of 7: DeleteCapacityProvider -- a capacityProviderName that fails its grammar gets prose instead of the regex. AWS: recorded behavior only -- "1 validation error detected: Value '<name>' at 'capacityProviderName' failed to satisfy constraint: Member must satisfy regular expression pattern: (arn:aws[a-zA-Z-]*:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\\d{1}:\\d{12}:capacity-provider:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+". Emulator: "...failed to satisfy constraint: Member must satisfy one of the documented name formats (name or capacity provider ARN)" -- a hand-written sentence in place of the pattern. Why: as cause 4, and the error class also diverges (see evidence) so error-code branching is wrong too. Fix: DeleteCapacityProvider's name validator -- emit the pattern-constraint sentence AWS emits. Traces: capacity-provider-delete-name-grammar-cells#task#4.

Cause 6 of 7: Invoke -- the JSON-parse refusal reproduces the underlying parser sentence with one word changed. AWS: recorded behavior only -- "Could not parse request body into json: Could not parse payload into json: Unexpected character ('<' (code 60)): expected a valid value (JSON String, Number, Array, Object or token 'null', 'true' or 'false')\n at [Source: REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` disabled); line: 1, column: 1]". Fixed text throughout; the variable parts are the offending character, its code point, and the line/column. Emulator: "was expecting a valid value" instead of "expected a valid value". Why: a client that matches the refusal text for a malformed-payload case does not match. Fix: the Invoke payload deserializer's parse-error message template. Traces: lambda-invoke-payload-parsed-as-json-whatever-content-type#task#6.

Cause 7 of 7: CreateFunction -- a FileSystemConfig access-point ARN that names no existing access point is refused for the wrong reason. AWS: recorded behavior only -- "Access point <access-point-arn> does not exist." (fixed text; the ARN is taken from the request). AWS resolves the referenced access point before it evaluates whether the function has a VpcConfig. Emulator: "Function must be configured to execute in a VPC to reference access point <arn>. Please update the function configuration to include VPC subnets and security groups." -- it reports the VPC prerequisite first and never discovers the access point is absent. Why: a client gets a diagnosis pointing at the wrong field, so an operator adds VPC config and the call still fails. Fix: the ordering inside CreateFunction's file-system validation -- resolve the access point first, then check the VPC prerequisite. Traces: lambda-create-function-file-system-access-point-arn-grammar#task#3.

## Evidence
All seven clusters are verdict=mismatch; six have expected_status == actual_status == 400 with $.message the only diverging key.

Cause 1 (lambda-add-layer-version-permission-action-length-bound#task#2):
  expected "2 validation errors detected: Value 'lambda:GetLayerVersions' at 'action' failed to satisfy constraint: Member must satisfy regular expression pattern: lambda:GetLayerVersion; Value 'lambda:GetLayerVersions' at 'action' failed to satisfy constraint: Member must have length less than or equal to 22"
  actual   the same two sentences with the length sentence first.

Cause 2 (lambda-list-aliases-function-version-length-bounds#task#9): expected pattern-then-length for 'functionVersion'; actual length-then-pattern.

Cause 3 (lambda-delete-function-url-config-qualifier-length-bounds#task#7):
  expected "2 validation errors detected: Value '' at 'qualifier' failed to satisfy constraint: Member must satisfy regular expression pattern: ((?!^\\d+$)^[0-9a-zA-Z-_]+$); Value '' at 'qualifier' failed to satisfy constraint: Member must have length greater than or equal to 1"
  actual   "1 validation error detected: Value '' at 'qualifier' failed to satisfy constraint: Member must have length greater than or equal to 1"

Cause 4 (lambda-lls-malformed-layer-name-vs-absent-name#task#1), value 'bad layer!':
  expected pattern "...:layer:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+"
  actual   pattern "...:layer:[a-zA-Z0-9-_]{1,140}|[a-zA-Z0-9-_]{1,140})"

Cause 5 (capacity-provider-delete-name-grammar-cells#task#4), value 'arn:aws:lambda:us-west-2:000000000000:function:sim2real-probe-lcpg-83321cab':
  expected "...Member must satisfy regular expression pattern: (arn:aws[a-zA-Z-]*:lambda:...:capacity-provider:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+"
  actual   "...Member must satisfy one of the documented name formats (name or capacity provider ARN)"
  also $headers.x-amzn-errortype: actual 'InvalidParameterValueException' where the fixture's shaped assertion does not accept it.

Cause 6 (lambda-invoke-payload-parsed-as-json-whatever-content-type#task#6):
  expected "...Unexpected character ('<' (code 60)): expected a valid value (JSON String, Number, Array, Object or token 'null', 'true' or 'false')..."
  actual   "...Unexpected character ('<' (code 60)): was expecting a valid value (...)..."

Cause 7 (lambda-create-function-file-system-access-point-arn-grammar#task#3):
  expected "Access point arn:aws:elasticfilesystem:us-west-2:000000000000:access-point/fsap-0123456789abcdef0 does not exist."
  actual   "Function must be configured to execute in a VPC to reference access point arn:aws:elasticfilesystem:...:access-point/fsap-0123456789abcdef0. Please update the function configuration to include VPC subnets and security groups."

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Cause 1: fixture lambda-add-layer-version-permission-action-length-bound, step task#2 -- AddLayerVersionPermission with action='lambda:GetLayerVersions' (23 chars, fails pattern and length).
3. Cause 2: fixture lambda-list-aliases-function-version-length-bounds, step task#9 -- ListAliases with FunctionVersion=''.
4. Cause 3: fixture lambda-delete-function-url-config-qualifier-length-bounds, step task#7 -- DeleteFunctionUrlConfig with Qualifier=''.
5. Cause 4: fixture lambda-lls-malformed-layer-name-vs-absent-name, step task#1 -- GetLayerVersion with LayerName='bad layer!'.
6. Cause 5: fixture capacity-provider-delete-name-grammar-cells, step task#4 -- DeleteCapacityProvider naming a function ARN as the capacity provider name.
7. Cause 6: fixture lambda-invoke-payload-parsed-as-json-whatever-content-type, step task#6 -- Invoke with a body starting '<'.
8. Cause 7: fixture lambda-create-function-file-system-access-point-arn-grammar, step task#3 -- CreateFunction with a FileSystemConfig access-point ARN that does not exist and no VpcConfig.
Compare $.message against the expected text in each.
