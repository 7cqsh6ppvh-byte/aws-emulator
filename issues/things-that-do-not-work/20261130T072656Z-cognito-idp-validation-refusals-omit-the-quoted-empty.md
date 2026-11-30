Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-create-user-pool-schema-name-length
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-create-user-pool-schema-name-length cognito-idp-create-user-pool-verification-email-subject-length cognito-idp-delete-group-name-length-bounds cognito-idp-describe-user-import-job-id-length-bounds cognito-idp-list-devices-pagination-token-min-length cognito-idp-list-devices-pagination-token-whitespace-refused cognito-idp-resource-server-scope-description-minimum-length cognito-idp-update-pool-name-length-bounds cognito-idp-verify-user-attribute-code-length-bounds list-user-import-jobs-pagination-token-length update-resource-server-scope-description-length cognito-idp-add-client-secret-client-id-minimum-length
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|CreateUserPool|4xx->4xx|$.message
Issue-Key: cognito-idp|DeleteGroup|4xx->4xx|$.message
Issue-Key: cognito-idp|DescribeUserImportJob|4xx->4xx|$.message
Issue-Key: cognito-idp|ListDevices|4xx->4xx|$.message
Issue-Key: cognito-idp|CreateResourceServer|4xx->4xx|$.message
Issue-Key: cognito-idp|UpdateUserPool|4xx->4xx|$.message
Issue-Key: cognito-idp|VerifyUserAttribute|4xx->4xx|$.message
Issue-Key: cognito-idp|ListUserImportJobs|4xx->4xx|$.message
Issue-Key: cognito-idp|UpdateResourceServer|4xx->4xx|$.message
Issue-Key: cognito-idp|AddUserPoolClientSecret|4xx->4xx|$.message
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp validation refusals omit the quoted empty-string value from the member clause

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserPool

## Description
This bundle carries 10 CAUSES. All ten share one root cause in the cognito-idp ValidationException message formatter, but each is a distinct operation/member and each must be closed.

SHARED RULE. AWS renders every constraint failure as the fixed template:
  "<N> validation error(s) detected: Value '<value>' at '<memberPath>' failed to satisfy constraint: <constraint sentence>"
joined by "; " when N>1, with __type InvalidParameterException and HTTP 400. Fixed text: "N validation error detected: " / "N validation errors detected: ", "Value ", " at '", "' failed to satisfy constraint: ", "Member must have length greater than or equal to ", "Member must have length less than or equal to ", "Member must satisfy regular expression pattern: ". Variable parts, taken from the request and the model: the quoted value, the member path, the numeric bound, the pattern source. AWS quotes the value even when the value is the EMPTY STRING, emitting the two-apostrophe form "Value '' at '<memberPath>'".

EMULATOR (all ten causes). When the offending value is the empty string the formatter drops the value token entirely and emits "Value at '<memberPath>' failed to satisfy constraint: ...". Status 400, __type and the constraint sentences are correct; only the "''" is missing. The non-empty case renders correctly (see cognito-idp-attribute-verification-name-grammar, where both sides quote the value), which localises the defect to the empty-string branch of the value renderer.

WHY. A client that parses or asserts on the AWS message - SDK retry/classification helpers, test suites and support tooling that regex the "Value '<v>' at '<path>'" shape - cannot tell an empty-string rejection from a rejection whose value was withheld, and anything matching AWS's template fails to match at all.

FIX. The shared ValidationException message formatter used by the cognito-idp request-validation layer: render the quoted value unconditionally, including the empty string, instead of suppressing the token when the value is empty.

Cause 1 of 10: CreateUserPool, schema[0].Name = "".
AWS: Smithy: CreateUserPool.Schema -> SchemaAttributeType.Name -> CustomAttributeNameType @length min 1 max 20, @pattern ^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$; error InvalidParameterException (HTTP 400). Message: "2 validation errors detected: Value '' at 'schema.1.member.name' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'schema.1.member.name' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+".
Emulator: identical except both clauses read "Value at 'schema.1.member.name'".
Traces: cognito-idp-create-user-pool-schema-name-length#task#4 (also cognito-idp-create-user-pool-verification-email-subject-length#task#2).

Cause 2 of 10: DeleteGroup, groupName = "".
AWS: Smithy: DeleteGroup.GroupName -> GroupNameType @length min 1 max 128, @pattern ^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$. Message: "2 validation errors detected: Value '' at 'groupName' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'groupName' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+".
Emulator: "Value at 'groupName' ..." in both clauses.
Traces: cognito-idp-delete-group-name-length-bounds#task#4.

Cause 3 of 10: DescribeUserImportJob, jobId = "".
AWS: Smithy: UserImportJobIdType @length min 1 max 55, @pattern ^import-[0-9a-zA-Z-]+$. Message: "2 validation errors detected: Value '' at 'jobId' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'jobId' failed to satisfy constraint: Member must satisfy regular expression pattern: import-[0-9a-zA-Z-]+".
Emulator: "Value at 'jobId' ...".
Traces: cognito-idp-describe-user-import-job-id-length-bounds#task#4.

Cause 4 of 10: ListDevices, paginationToken = "".
AWS: Smithy: SearchPaginationTokenType @length min 1, @pattern ^[\S]+$. Message: "2 validation errors detected: Value '' at 'paginationToken' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'paginationToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [\S]+".
Emulator: "Value at 'paginationToken' ...".
Traces: cognito-idp-list-devices-pagination-token-min-length#task#7 (also #task#8 and cognito-idp-list-devices-pagination-token-whitespace-refused#task#7).

Cause 5 of 10: CreateResourceServer, scopes[0].ScopeDescription = "".
AWS: Smithy: ResourceServerScopeType.ScopeDescription @length min 1 max 256. Message: "1 validation error detected: Value '' at 'scopes.1.member.scopeDescription' failed to satisfy constraint: Member must have length greater than or equal to 1".
Emulator: "Value at 'scopes.1.member.scopeDescription' ...".
Traces: cognito-idp-resource-server-scope-description-minimum-length#task#2.

Cause 6 of 10: UpdateUserPool, poolName = "".
AWS: Smithy: UserPoolNameType @length min 1 max 128, @pattern ^[\w\s+=,.@-]+$. Message: "2 validation errors detected: Value '' at 'poolName' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'poolName' failed to satisfy constraint: Member must satisfy regular expression pattern: [\w\s+=,.@-]+".
Emulator: "Value at 'poolName' ...".
Traces: cognito-idp-update-pool-name-length-bounds#task#3.

Cause 7 of 10: VerifyUserAttribute, code = "".
AWS: Smithy: ConfirmationCodeType @length min 1 max 2048, @pattern ^[\S]+$. Message: "2 validation errors detected: Value '' at 'code' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'code' failed to satisfy constraint: Member must satisfy regular expression pattern: [\S]+".
Emulator: "Value at 'code' ...".
Traces: cognito-idp-verify-user-attribute-code-length-bounds#task#8.

Cause 8 of 10: ListUserImportJobs, paginationToken = "".
AWS: Smithy: PaginationKeyType @length min 1, @pattern ^[\S]+$. Message: "2 validation errors detected: Value '' at 'paginationToken' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'paginationToken' failed to satisfy constraint: Member must satisfy regular expression pattern: [\S]+".
Emulator: "Value at 'paginationToken' ...".
Traces: list-user-import-jobs-pagination-token-length#task#9.

Cause 9 of 10: UpdateResourceServer, scopes[0].ScopeDescription = "".
AWS: as Cause 5. Message: "1 validation error detected: Value '' at 'scopes.1.member.scopeDescription' failed to satisfy constraint: Member must have length greater than or equal to 1".
Emulator: "Value at 'scopes.1.member.scopeDescription' ...".
Traces: update-resource-server-scope-description-length#task#6.

Cause 10 of 10: AddUserPoolClientSecret, clientId = "".
AWS: Smithy: ClientIdType @length min 1 max 128, @pattern ^[\w+]+$. Message: "2 validation errors detected: Value '' at 'clientId' failed to satisfy constraint: Member must satisfy regular expression pattern: [\w+]+; Value '' at 'clientId' failed to satisfy constraint: Member must have length greater than or equal to 1". Note AWS also emits the pattern clause BEFORE the length clause for this member, where the emulator emits length first; the clause ORDER is a second, smaller divergence on this cause (Hypothesis: AWS evaluates @pattern before @length on ClientIdType, since the same two clauses appear length-first on AdminInitiateAuth.clientId).
Emulator: "2 validation errors detected: Value at 'clientId' failed to satisfy constraint: Member must have length greater than or equal to 1; Value at 'clientId' failed to satisfy constraint: Member must satisfy regular expression pattern: [\w+]+".
Traces: cognito-idp-add-client-secret-client-id-minimum-length#task#3.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. Every cause is a $.message value_mismatch at the recorded HTTP 400 with the correct __type; only the quoted value token differs.

Representative (CreateUserPool, cognito-idp-create-user-pool-schema-name-length#task#4):
  expected "2 validation errors detected: Value '' at 'schema.1.member.name' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'schema.1.member.name' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+"
  actual   "2 validation errors detected: Value at 'schema.1.member.name' failed to satisfy constraint: Member must have length greater than or equal to 1; Value at 'schema.1.member.name' failed to satisfy constraint: Member must satisfy regular expression pattern: [\p{L}\p{M}\p{S}\p{N}\p{P}]+"

The other nine causes show the identical expected-vs-actual delta on groupName, jobId, paginationToken (ListDevices), scopes.1.member.scopeDescription (CreateResourceServer), poolName, code, paginationToken (ListUserImportJobs), scopes.1.member.scopeDescription (UpdateResourceServer) and clientId. Counter-example proving the non-empty branch is correct: cognito-idp-attribute-verification-name-grammar#task#6, where both sides render "Value 'email\x0b' at 'attributeName'".

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay fixture cognito-idp-create-user-pool-schema-name-length, step task#4: CreateUserPool with Schema[0].Name = "".
3. Observe HTTP 400 / InvalidParameterException whose $.message reads "Value at 'schema.1.member.name' ..." instead of AWS's "Value '' at 'schema.1.member.name' ...".
4. Repeat for each cause's fixture/step listed in trace_ids: send the named operation with the named member set to the empty string and diff $.message against the expected text above.
