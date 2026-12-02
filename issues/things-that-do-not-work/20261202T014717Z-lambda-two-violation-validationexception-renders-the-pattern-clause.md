Issue-Source: trace-sweep-divergence
Issue-Trace: invoke-durable-execution-name-empty-rejected
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: invoke-durable-execution-name-empty-rejected lambda-create-function-log-group-length-bounds lambda-lower-length-and-range-bounds-rejected
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|Invoke|4xx->4xx|$.message
Issue-Key: lambda|CreateFunction|4xx->4xx|$.message
Issue-Key: lambda|AddPermission|4xx->4xx|$.message
Issue-Key: lambda|GetLayerVersionByArn|4xx->4xx|$.message
Issue-Commit: 4c903ad3fa033b67bc1c5b90ff95873d44a6929e

# lambda: two-violation ValidationException renders the pattern clause ahead of the length clause (4 wire causes)

> _Note: this issue was identified against the code base at commit `4c903ad3fa033b67bc1c5b90ff95873d44a6929e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
4 causes in the lambda service, all of them the same defect reached through four different operations and four different request members; all four must be closed. In each one an empty string is sent for a member that carries BOTH an @length(min 1) bound and an @pattern, so AWS reports two violations for the one member — and the emulator reports the two clauses in the opposite order.

NOTE ON RELATED WORK: the open behavioral issue 20261201T231516Z-lambda-2-causes-a-two-violation-validationexception-lists.md describes the same clause-ordering fault in the shared validator, but it is grounded only in behavioral check ids (AddPermission.SourceAccount, DeleteResourcePolicy.RevisionId, PutResourcePolicy.Policy) and carries NO wire replay key, so none of the four wire steps below is exercised by it. They are filed here so a fixer re-replays them.

Cause 1 of 4: Invoke, member 'durableExecutionName' (fixture invoke-durable-execution-name-empty-rejected, step task#1).
  AWS:      An empty durableExecutionName is refused HTTP 400 ValidationException whose message lists the LENGTH violation first and the PATTERN violation second, joined by "; ". Template: "<n> validation errors detected: Value '<rejected value>' at '<memberName>' failed to satisfy constraint: Member must have length greater than or equal to <min>; Value '<rejected value>' at '<memberName>' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>". Fixed text: "validation errors detected: ", "Value '", "' at '", "' failed to satisfy constraint: Member must have length greater than or equal to ", "Member must satisfy regular expression pattern: ". Variable parts taken from the request and the model: the rejected value, the lowerCamel member name, the bound, the pattern. Smithy: com.amazonaws.lambda#DurableExecutionName @length(min 1, max 64) @pattern ^[a-zA-Z0-9-_]+$.
  Emulator: status 400 and the ValidationException identity are right, and both clauses and the count "2 validation errors detected" are right, but the pattern clause is emitted first and the length clause second.
  Why:      The refusal message is part of the contract. A client, SDK test or operator comparing the refusal text to AWS's sees a different message for the same input, and any consumer that reads the clauses positionally reads the wrong violation first.
  Fix:      The lambda service's shared request-validation message builder — the order in which it accumulates one member's constraint violations before rendering the "N validation errors detected" sentence: length before pattern.
  Traces:   invoke-durable-execution-name-empty-rejected#task#1.

Cause 2 of 4: CreateFunction, member 'loggingConfig.logGroup' (fixture lambda-create-function-log-group-length-bounds, step task#3).
  AWS:      An empty LoggingConfig.LogGroup is refused HTTP 400 ValidationException with the same two-clause template, length clause first, nested member path rendered as 'loggingConfig.logGroup'. Smithy: com.amazonaws.lambda#LogGroup @length(min 1, max 512) @pattern ^[\.\-_/#A-Za-z0-9]+$.
  Emulator: same inversion — pattern clause before length clause; status, code, count and clause wording otherwise correct.
  Why:      As Cause 1; additionally shows the inversion is not specific to top-level members but applies to nested structure paths too.
  Fix:      Same shared validation message builder in the lambda service.
  Traces:   lambda-create-function-log-group-length-bounds#task#3.

Cause 3 of 4: AddPermission, member 'statementId' (fixture lambda-lower-length-and-range-bounds-rejected, step task#1).
  AWS:      An empty StatementId is refused HTTP 400 ValidationException with the length clause first and the pattern clause second. Smithy: com.amazonaws.lambda#StatementId @length(min 1, max 100) @pattern ^([a-zA-Z0-9-_]+)$ — note AWS renders the pattern WITHOUT the anchors, as "([a-zA-Z0-9-_]+)".
  Emulator: pattern clause first, length clause second.
  Fix:      Same shared validation message builder in the lambda service.
  Why:      As Cause 1.
  Traces:   lambda-lower-length-and-range-bounds-rejected#task#1.

Cause 4 of 4: GetLayerVersionByArn, member 'arn' (fixture lambda-lower-length-and-range-bounds-rejected, step task#3).
  AWS:      An empty Arn query parameter is refused HTTP 400 ValidationException with the length clause first and the layer-version-ARN pattern clause second. Smithy: com.amazonaws.lambda#LayerVersionArn @length(min 1, max 2048) @pattern ((arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]+:[0-9]+)|(arn:[a-zA-Z0-9-]+:lambda:::awslayer:[a-zA-Z0-9-_]+)) (anchors stripped in the rendered message).
  Emulator: pattern clause first, length clause second.
  Why:      As Cause 1; this one also shows the inversion reaches members bound to the HTTP query string, not just JSON body members.
  Fix:      Same shared validation message builder in the lambda service.
  Traces:   lambda-lower-length-and-range-bounds-rejected#task#3.

The requirement in every cause is the ORDER and the WORDING of the clauses, not the particular values: the rejected value, the member name, the bound and the pattern are template slots filled from the request and the model.

## Evidence
Cause 1 — Invoke, durableExecutionName='' (fixture invoke-durable-execution-name-empty-rejected, step task#1), both sides HTTP 400:
  expected $.message: "2 validation errors detected: Value '' at 'durableExecutionName' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'durableExecutionName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+"
  actual   $.message: "2 validation errors detected: Value '' at 'durableExecutionName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9-_]+; Value '' at 'durableExecutionName' failed to satisfy constraint: Member must have length greater than or equal to 1"

Cause 2 — CreateFunction, LoggingConfig.LogGroup='' (fixture lambda-create-function-log-group-length-bounds, step task#3), both sides HTTP 400:
  expected $.message: "2 validation errors detected: Value '' at 'loggingConfig.logGroup' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'loggingConfig.logGroup' failed to satisfy constraint: Member must satisfy regular expression pattern: [\.\-_/#A-Za-z0-9]+"
  actual   $.message: the same two clauses with the pattern clause first and the length clause second.

Cause 3 — AddPermission, StatementId='' (fixture lambda-lower-length-and-range-bounds-rejected, step task#1), both sides HTTP 400:
  expected $.message: "2 validation errors detected: Value '' at 'statementId' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'statementId' failed to satisfy constraint: Member must satisfy regular expression pattern: ([a-zA-Z0-9-_]+)"
  actual   $.message: the pattern clause "([a-zA-Z0-9-_]+)" first, the length clause second.

Cause 4 — GetLayerVersionByArn, Arn='' (fixture lambda-lower-length-and-range-bounds-rejected, step task#3), both sides HTTP 400:
  expected $.message: "2 validation errors detected: Value '' at 'arn' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'arn' failed to satisfy constraint: Member must satisfy regular expression pattern: ((arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]+:[0-9]+)|(arn:[a-zA-Z0-9-]+:lambda:::awslayer:[a-zA-Z0-9-_]+))"
  actual   $.message: the layer-ARN pattern clause first, the length clause second.

In all four the HTTP status (400), the error code (ValidationException) and the violation count are correct; only the clause order diverges. The empty-string values above are the request inputs filling the template.

## Steps to Reproduce
1. Replay fixture invoke-durable-execution-name-empty-rejected and inspect step task#1: Invoke with an empty durableExecutionName and read $.message of the 400 response — the pattern clause precedes the length clause.
2. Replay fixture lambda-create-function-log-group-length-bounds, step task#3: CreateFunction with LoggingConfig.LogGroup='' and read $.message.
3. Replay fixture lambda-lower-length-and-range-bounds-rejected, step task#1: AddPermission with StatementId='' and read $.message.
4. Replay fixture lambda-lower-length-and-range-bounds-rejected, step task#3: GetLayerVersionByArn with Arn='' and read $.message.
5. In each case compare the order of the two "failed to satisfy constraint" clauses against AWS: the length clause must come first, the pattern clause second.
6. Re-replay all four fixture#step bindings (issue_trace/issue_step plus trace_ids) to confirm the fix.
