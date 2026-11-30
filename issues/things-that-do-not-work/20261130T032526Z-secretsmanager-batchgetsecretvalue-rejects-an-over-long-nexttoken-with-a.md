Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: secretsmanager.batch-get-secret-value-next-token-past-4096-characters-rejected-as-invalid-token
Issue-Shape-Id: com.amazonaws.secretsmanager#secretsmanager
Issue-Key: secretsmanager.batch-get-secret-value-next-token-past-4096-characters-rejected-as-invalid-token|run#8|AssertionError|assert got == _STALE, f"a {length}-character NextToken gave {got!r}, expected {_STALE!r}"
Issue-Commit: 0b9ea863a755b550ac361f4900d1232a5f954899

# BatchGetSecretValue rejects an over-long NextToken with a ValidationException length error instead of InvalidNextTokenException

> _Note: this issue was identified against the code base at commit `0b9ea863a755b550ac361f4900d1232a5f954899`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetSecretValue

## Description
One net-new root cause.

Cause 1 of 1: a NextToken longer than the modeled 4096-character maximum is refused by the emulator's generic request-constraint validation, so it never reaches the operation's token-decoding path and is reported as a modeled-constraint ValidationException rather than as an invalid pagination token. Failing check: secretsmanager.batch-get-secret-value-next-token-past-4096-characters-rejected-as-invalid-token

AWS:      Smithy: BatchGetSecretValue.NextToken targets NextTokenType with @length min 1, max 4096; the operation models InvalidNextTokenException (client, HTTP 400, documented "The NextToken value is invalid."). ValidationException is NOT in BatchGetSecretValue's modeled error set. Recorded behavior: Secrets Manager does not enforce the NextToken length bound as a request-validation failure — a fabricated opaque token is simply one it cannot resume from, so BOTH a 4096-character and a 4097-character fabricated token are answered with HTTP 400, error code InvalidNextTokenException and message "The pagination token is no longer valid." (that message is entirely fixed text — it has no variable parts taken from the request or from state). Pagination tokens are opaque to the client, so their length is not a client contract and over-length is just another unresumable token. After either refusal the same filtered read still serves the secret unchanged.

Emulator: the 4096-character token is answered correctly (InvalidNextTokenException / "The pagination token is no longer valid."), but the 4097-character token is refused by the centralized constraint-validation stage with error code "ValidationException" and message "1 validation error detected: Value 'QQQQ…' at 'nextToken' failed to satisfy constraint: Member must have length less than or equal to 4096" — a code the operation does not model, a lowercase-camel member path ('nextToken') that is not the wire name of this JSON 1.1 member (NextToken), and a message whose fixed text and shape belong to a different error class. The handler's own token logic (services/service-com-amazonaws-secretsmanager-secretsmanager/src/ops/batch_get_secret_value.rs) already raises the correct InvalidNextTokenException with crate::state::INVALID_NEXT_TOKEN_MESSAGE, but validation short-circuits before handle runs.

Why:     a client paginating BatchGetSecretValue catches InvalidNextTokenException to recover from a stale or corrupted cursor (restart the scan from the beginning). Against the emulator a cursor that happens to exceed 4096 characters surfaces as an unmodeled ValidationException, which no generated SDK error union for this operation carries, so the recovery branch is skipped and the error escapes as a generic/unknown ClientError — the paginator aborts instead of restarting. Error-code-driven retry and classification logic therefore behaves differently against the emulator than against AWS for the same input.

Fix:      the request-validation stage for BatchGetSecretValueRequest.NextToken: the @length bound on this pagination-token member must not be enforced as a pre-handler constraint failure for this operation; the length check should be dropped (or deferred) so any unrecognized token value, of any length, reaches the handler's token-decoding path and is classified by it as InvalidNextTokenException with the pagination-token message. Apply the same treatment to the other NextTokenType-bearing paginated reads in this service so an over-long token is consistently an invalid token rather than a constraint violation.

Traces:   secretsmanager.batch-get-secret-value-next-token-past-4096-characters-rejected-as-invalid-token (the check creates a secret, confirms the name-filtered batch read serves it, then asserts both a 4096- and a 4097-character fabricated NextToken give (InvalidNextTokenException, "The pagination token is no longer valid."); it fails on the 4097-character case).

## Evidence
Expected (AWS, recorded): for NextToken="Q"*4097 on BatchGetSecretValue with Filters=[{Key:name,Values:[<secret name>]}] -> HTTP 400, Error.Code = "InvalidNextTokenException", Error.Message = "The pagination token is no longer valid." (message is fixed text, no request- or state-derived parts). The subsequent unfiltered-token read still returns the same single SecretValues entry.

Actual (emulator): HTTP 400, Error.Code = "ValidationException", Error.Message = "1 validation error detected: Value 'QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ ...' at 'nextToken' failed to satisfy constraint: Member must have length less than or equal to 4096". Here the only request-derived part is the echoed token value and the member path; the rest is the generic constraint-validation template, and "ValidationException" is not a modeled error of BatchGetSecretValue.

Assertion from the replay: AssertionError: a 4097-character NextToken gave ('ValidationException', "1 validation error detected: Value 'QQQ… ' at 'nextToken' failed to satisfy constraint: Member must have length less than or equal to 4096"), expected ('InvalidNextTokenException', 'The pagination token is no longer valid.')

The 4096-character case passes, which shows the handler path produces the correct code and message; only the over-length case is intercepted by validation.

## Steps to Reproduce
1. secretsmanager:CreateSecret with a fresh unique Name and SecretString="batch payload".
2. Poll secretsmanager:BatchGetSecretValue with Filters=[{"Key":"name","Values":[<that name>]}] until SecretValues contains the new secret.
3. Call BatchGetSecretValue with the same Filters and NextToken = "Q" * 4096 -> observe InvalidNextTokenException / "The pagination token is no longer valid." (correct today).
4. Call BatchGetSecretValue with the same Filters and NextToken = "Q" * 4097 -> emulator returns ValidationException with the "...failed to satisfy constraint: Member must have length less than or equal to 4096" message; AWS returns InvalidNextTokenException / "The pagination token is no longer valid.".
5. Call BatchGetSecretValue with the Filters alone and confirm the secret is still served unchanged after both refusals.
