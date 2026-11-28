Issue-Source: trace-sweep-divergence
Issue-Trace: list-secret-version-ids-next-token-length-bounds
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: list-secret-version-ids-next-token-length-bounds list-secrets-filter-and-filter-value-count-bounds list-secrets-next-token-length-bounds
Issue-Shape-Id: com.amazonaws.secretsmanager#secretsmanager
Issue-Key: secretsmanager|ListSecretVersionIds|4xx->4xx|$.__type
Issue-Key: secretsmanager|ListSecretVersionIds|4xx->4xx|$.message
Issue-Key: secretsmanager|ListSecrets|4xx->4xx|$.__type
Issue-Related: 20261127T124058Z-secretsmanager-the-schema-validation-message-renderer-drops-the.md
Issue-Commit: 0d81c5239850955747c083e71821fbe804944907

# secretsmanager: schema length and count violations answer operation-semantic errors instead of ValidationException

> _Note: this issue was identified against the code base at commit `0d81c5239850955747c083e71821fbe804944907`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListSecretVersionIds

## Description
2 causes, one shared fault: input members that violate their MODELED @length constraints are refused by an operation-semantic Secrets Manager exception instead of the AWS request-validation framework's ValidationException, so both the error code and the whole message shape differ. The status is 400 in every case; what diverges is the error class and text.

Cause 1 of 2 - ListSecretVersionIds.NextToken past its modeled maximum.
AWS: Smithy (com.amazonaws.secretsmanager) models ListSecretVersionIdsRequest.NextToken -> NextTokenType with @length(min 1, max 4096). A modeled constraint violation is refused by the framework BEFORE the operation runs, as HTTP 400 with error code ValidationException and the message rendered under the lowercase 'message' key: fixed text "<n> validation error detected: Value '<value>' at 'nextToken' failed to satisfy constraint: Member must have length less than or equal to 4096". Fixed parts: the "validation error detected: Value" / "at" / "failed to satisfy constraint: Member must have length less than or equal to 4096" skeleton and the member path 'nextToken'. Variable parts, taken from the request: the error count and the offending token value (rendered truncated with a trailing " ..." when long). The operation does model InvalidNextTokenException, but that is for a structurally-legal token the service can no longer resolve, not for a member that breaks its @length bound.
Emulator: answers 400 with __type 'InvalidNextTokenException' and Message/message "The pagination token is no longer valid." - i.e. it decodes/validates the pagination token first and never applies the member's length constraint.
Why: a client that classifies request-shape errors by code sees a pagination-state error where AWS reports a request-validation error. Pagination code treats InvalidNextTokenException as "restart the scan from page 1" and retries, instead of surfacing a non-retryable client bug; error matchers keyed on ValidationException (SDK retry/classification, Step Functions Catch on 'SecretsManager.ValidationException') never fire, and anything parsing the "at '<member>' failed to satisfy constraint" shape gets nothing to parse.
Fix: the shared request-validation layer for the Secrets Manager list operations (ListSecretVersionIds' input validation) - run the modeled @length check on NextToken and emit the framework ValidationException refusal before the handler's pagination-token decode raises InvalidNextTokenException.
Traces: list-secret-version-ids-next-token-length-bounds#task#6.

Cause 2 of 2 - ListSecrets: a per-filter VALUES count over its bound is reported as the FILTER-LIST count error, with the wrong code.
AWS: Smithy models ListSecretsRequest.Filters -> FiltersListType @length(min 0, max 10) of Filter, and Filter.Values -> FilterValuesStringList @length(min 1, max 10) of FilterValueStringType. These are two distinct bounds: at most 10 filters, and at most 10 values WITHIN one filter. Exceeding the per-filter values bound is a modeled constraint violation, refused as HTTP 400 ValidationException with message (lowercase 'message') fixed text "<n> validation error detected: Value '<values>' at 'filters.<i>.member.values' failed to satisfy constraint: Member must have length less than or equal to 10". Fixed: the skeleton and the member-path template 'filters.<1-based filter index>.member.values'. Variable, from the request: the error count, the 1-based filter index and the rendering of the supplied value list (comma-separated inside brackets, truncated with " ..." when long).
Emulator: answers 400 with __type 'InvalidParameterException' and message "The filter list has too many filters. You can include up to 10 filters." - it attributes the overflow to FiltersListType (the number of filters) when the request carries a legal number of filters each holding too many values, and it uses an operation-semantic code instead of ValidationException. The same divergence cluster's other member, list-secrets-next-token-length-bounds#task#2, is the ListSecrets NextToken-past-4096 case diverging the same way (a service-semantic exception instead of the framework ValidationException), which is why Cause 1's fix must cover ListSecrets as well as ListSecretVersionIds.
Why: the client is told to send fewer filters when the actual fault is too many values in one filter, so the reported member path is wrong and self-correcting clients fix the wrong thing; and as in Cause 1, code branching on ValidationException vs InvalidParameterException takes the wrong path.
Fix: ListSecrets' input validation in the Secrets Manager handler - validate FiltersListType and FilterValuesStringList as separate modeled bounds and route the violation through the framework ValidationException renderer with the 'filters.<i>.member.values' path, instead of raising the filter-count InvalidParameterException.
Traces: list-secrets-filter-and-filter-value-count-bounds#task#5 (cluster also covers list-secrets-next-token-length-bounds#task#2).

Not covered by existing open issues: 20261127T124058Z-secretsmanager-secret-identifier-and-filter-validation-runs-after.md is about identifier/filter validation ordering against resource LOOKUP (ResourceNotFoundException), 20261128T230623Z-secretsmanager-listsecrets-refuses-a-filter-value-outside-the.md is about a filter value's @pattern/character set, and 20261127T124058Z-secretsmanager-the-schema-validation-message-renderer-drops-the.md is about how an already-ValidationException message is rendered. None of them covers NextToken's @length bound or the per-filter values COUNT bound, which here never reach the ValidationException path at all.

## Evidence
Replay of corpus simparity-wire-aws-v1 (score 92.8%, 35 mismatched steps).

Cause 1 - fixture list-secret-version-ids-next-token-length-bounds, step task#6, ListSecretVersionIds, status 400 expected and 400 actual:
  expected $.__type = 'ValidationException'; actual $.__type = 'InvalidNextTokenException'
  expected $.message = "1 validation error detected: Value 'NNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNNN ...' at 'nextToken' failed to satisfy constraint: Member must have length less than or equal to 4096"; actual = 'The pagination token is no longer valid.'
  (the 'N...' run is this run's oversized token filling the template; the path and constraint sentence are fixed)

Cause 2 - fixture list-secrets-filter-and-filter-value-count-bounds, step task#5, ListSecrets, status 400 expected and 400 actual (cluster also contains list-secrets-next-token-length-bounds#task#2):
  expected $.__type = 'ValidationException'; actual $.__type = 'InvalidParameterException'
  expected $.message = "1 validation error detected: Value '[sim2real-probe-secretsmanager-fltcount-<id>, sim2real-probe ...' at 'filters.1.member.values' failed to satisfy constraint: Member must have length less than or equal to 10"; actual = 'The filter list has too many filters. You can include up to 10 filters.'
  (the probe secret names are per-run values; 'filters.1.member.values' and the constraint sentence are fixed)

Model evidence: NextTokenType @length(1,4096); FiltersListType @length(0,10); FilterValuesStringList @length(1,10) with member FilterValueStringType @length(0,512) @pattern "^\\!?[a-zA-Z0-9 :_@\\/\\+\\=\\.\\-\\!]*$".

## Steps to Reproduce
1. Replay fixture list-secret-version-ids-next-token-length-bounds and inspect step task#6: ListSecretVersionIds(SecretId=<existing secret>, NextToken=<string longer than 4096 chars>). The emulator answers InvalidNextTokenException/'The pagination token is no longer valid.'; AWS answers ValidationException with "... at 'nextToken' failed to satisfy constraint: Member must have length less than or equal to 4096".
2. Replay fixture list-secrets-filter-and-filter-value-count-bounds and inspect step task#5: ListSecrets(Filters=[{Key:'name', Values:[<11 values>]}]). The emulator answers InvalidParameterException/'The filter list has too many filters. You can include up to 10 filters.'; AWS answers ValidationException with "... at 'filters.1.member.values' failed to satisfy constraint: Member must have length less than or equal to 10".
3. Also replay list-secrets-next-token-length-bounds step task#2 (same cluster) for the ListSecrets NextToken-over-4096 form.
4. Compare error code (__type), message key casing (lowercase 'message' for the framework refusal) and message text against the recorded responses.
