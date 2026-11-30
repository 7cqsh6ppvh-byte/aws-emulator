Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: secretsmanager.list-secrets-invalid-filter-key-value-and-page-size-rejected
Issue-Shape-Id: com.amazonaws.secretsmanager#secretsmanager
Issue-Key: secretsmanager.list-secrets-invalid-filter-key-value-and-page-size-rejected|run#12|AssertionError|assert code == "ValidationException", f"a '*' in a filter value must be refused, got {code!r}"
Issue-Commit: 3e834a6050126412197530155145f72631600c57

# secretsmanager: ListSecrets refuses a filter value outside the allowed character set with InvalidParameterException instead of a ValidationException input-constraint refusal

> _Note: this issue was identified against the code base at commit `3e834a6050126412197530155145f72631600c57`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListSecrets

## Description
Cause 1 of 1: ListSecrets rejects a Filters[].Values member that violates the modeled string constraint with the wrong error code (and therefore the wrong error class and message shape), while the sibling validation of Filters[].Key is already correct.

AWS: Smithy (com.amazonaws.secretsmanager) models ListSecretsRequest.Filters -> FiltersListType -> Filter.Values -> FilterValuesStringList whose member FilterValueStringType carries @length(min 0, max 512) and @pattern "^\\!?[a-zA-Z0-9 :_@\\/\\+\\=\\.\\-\\!]*$"; '*' is not in that set. Constraint violations on modeled input members are refused by the AWS framework before the operation runs, as HTTP 400 with error code ValidationException and the standard framework message: the fixed text "<n> validation error detected: Value '<value>' at '<member path>' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 512, Member must have length greater than or equal to 0, Member must satisfy regular expression pattern: ^\\!?[a-zA-Z0-9 :_@\\/\\+\\=\\.\\-\\!]*$]", with the variable parts taken from the request — the offending value rendered as the list it was sent in (e.g. '[<the supplied filter value>]') and the member path 'filters.<1-based filter index>.member.values'. The constraint set quoted inside the brackets is the member's modeled length and pattern, not a per-run value. The emulator already produces exactly this class of refusal for an unknown filter Key (ValidationException, "... at 'filters.1.member.key' failed to satisfy constraint: Member must satisfy enum value set: [...]"), so only the Values member is inconsistent. ListSecrets does model InvalidParameterException, but that is for parameter semantics the operation itself rejects, not for a modeled @pattern/@length violation.
Emulator: the same call is refused with error code 'InvalidParameterException' instead of 'ValidationException' (check asserts the code and fails: "a '*' in a filter value must be refused, got 'InvalidParameterException'"). Because the code differs, the framework-style validation message above is not produced either.
Why: a client that classifies input-shape violations by error code sees a service-semantic InvalidParameterException where AWS reports a request-validation ValidationException, so retry/backoff and error-mapping branches keyed on ValidationException never fire, and SDK/error-matching code (for example Step Functions Catch on 'SecretsManager.ValidationException', or client-side input-validation tests) takes the wrong branch. Messages parsed for the 'at <member path> failed to satisfy constraint' shape also break.
Fix: the ListSecrets input validation layer in the Secrets Manager handler (the place that already emits the ValidationException enum-set refusal for Filters[].Key) — route Filters[].Values @length/@pattern violations through the same framework validation refusal, with the member path 'filters.<i>.member.values' and the bracketed length+pattern constraint list, rather than raising InvalidParameterException.
Traces: secretsmanager.list-secrets-invalid-filter-key-value-and-page-size-rejected (the check asserts the unknown-key refusal first, which passes, then fails on the filter-value refusal; its later assertions on MaxResults=101 and an unknown SortBy were never reached and are unverified).

## Evidence
Check secretsmanager.list-secrets-invalid-filter-key-value-and-page-size-rejected, after ListSecrets(Filters=[{Key: 'name', Values: ['<secret-name>*']}]):
Expected (AWS): ClientError Error.Code == 'ValidationException' with Error.Message == "1 validation error detected: Value '[<secret-name>*]' at 'filters.1.member.values' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 512, Member must have length greater than or equal to 0, Member must satisfy regular expression pattern: ^\\!?[a-zA-Z0-9 :_@\\/\\+\\=\\.\\-\\!]*$]" (the secret name is this run's value filling the template; the path and bracketed constraint list are fixed).
Actual (emulator): ClientError Error.Code == 'InvalidParameterException'.
AssertionError: a '*' in a filter value must be refused, got 'InvalidParameterException'
Control in the same check: the immediately preceding ListSecrets(Filters=[{Key: 'secret-name', ...}]) is refused correctly with ValidationException and the exact enum-set message, so the divergence is specific to the Values member constraint.

## Steps to Reproduce
1. CreateSecret(Name=<unique name>, SecretString=...).
2. Call ListSecrets(Filters=[{"Key": "name", "Values": ["<unique name>*"]}]) — the '*' is outside FilterValueStringType's @pattern; botocore does not validate it client-side.
3. Observe the refusal: the emulator answers error code InvalidParameterException; AWS answers HTTP 400 ValidationException with the "1 validation error detected: ... at 'filters.1.member.values' failed to satisfy constraint: ..." message.
4. Or replay check secretsmanager.list-secrets-invalid-filter-key-value-and-page-size-rejected.
