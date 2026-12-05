Issue-Source: trace-sweep-divergence
Issue-Trace: list-secret-version-ids-next-token-length-bounds
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: list-secret-version-ids-next-token-length-bounds list-secrets-next-token-length-bounds
Issue-Shape-Id: com.amazonaws.secretsmanager#secretsmanager
Issue-Key: secretsmanager|ListSecretVersionIds|4xx->4xx|$.__type
Issue-Key: secretsmanager|ListSecretVersionIds|4xx->4xx|$.message
Issue-Key: secretsmanager|ListSecrets|4xx->4xx|$.__type
Issue-Key: secretsmanager|ListSecrets|4xx->4xx|$.message
Issue-Commit: af3a4190a3b1fd0b0d866c2e50652c03c9be329f

# secretsmanager: NextToken @length bounds are not validated, so out-of-bounds pagination tokens answer InvalidNextTokenException instead of ValidationException

> _Note: this issue was identified against the code base at commit `af3a4190a3b1fd0b0d866c2e50652c03c9be329f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListSecretVersionIds

## Description
2 net-new causes, one shared fault: the Secrets Manager paginated list operations do not enforce the modeled @length constraint on their NextToken input member. The emulator hands any supplied token straight to its pagination-token decoder, so a token that AWS rejects at the input-validation layer (before any token is decoded) instead comes back as a token-decoding failure, with the wrong error code and the wrong message.

Cause 1 of 2: ListSecretVersionIds with a NextToken longer than the modeled maximum.
  AWS:      Smithy (services/service-com-amazonaws-secretsmanager-secretsmanager): ListSecretVersionIds.NextToken targets NextTokenType with @length {min: 1, max: 4096}. A request whose nextToken exceeds 4096 characters fails constraint validation before the token is interpreted, so AWS answers HTTP 400 with __type 'ValidationException' and the standard constraint-violation message. The message's fixed text is the AWS validation-error template -- "<N> validation error detected: Value '<value>' at '<memberName>' failed to satisfy constraint: Member must have length less than or equal to <max>" -- and its variable parts are taken from the request and the model: the error count (1 here), the rejected nextToken value as submitted (AWS elides a long value with a trailing ' ...'), the wire member name 'nextToken', and the modeled maximum 4096. InvalidNextTokenException IS modeled on this operation, but it is the answer for a syntactically acceptable token that is stale/undecodable, not for one that violates the member's length bound.
  Emulator: answers HTTP 400 (status matches) but with __type 'InvalidNextTokenException' and message 'The pagination token is no longer valid.' -- it skipped length validation entirely and reported the decode failure instead.
  Why:      a client that distinguishes a malformed/oversized request parameter from an expired page cursor gets the wrong signal. ValidationException is a non-retryable caller bug, whereas InvalidNextTokenException tells a paginator its cursor went stale, so SDK pagination helpers and retry/restart logic will restart the listing from the first page rather than surfacing the bad input, and the message names no member or limit, so nothing identifies which parameter was wrong.
  Fix:      ListSecretVersionIds input validation -- enforce the NextTokenType @length bounds on the NextToken member, and emit the ValidationException constraint template, before the handler's pagination-token decode runs.
  Traces:   list-secret-version-ids-next-token-length-bounds#task#6 (cluster also covers task#7).

Cause 2 of 2: ListSecrets with an empty NextToken, below the modeled minimum.
  AWS:      Smithy: ListSecrets.NextToken targets NextTokenType with @length {min: 1, max: 4096}. An empty-string nextToken violates the minimum, so AWS answers HTTP 400 with __type 'ValidationException' and the same validation template in its 'greater than or equal to' form -- fixed text "<N> validation error detected: Value '<value>' at '<memberName>' failed to satisfy constraint: Member must have length greater than or equal to <min>", with the submitted value (the empty string here), the wire member name 'nextToken', and the modeled minimum 1 as its variable parts.
  Emulator: answers HTTP 400 with __type 'InvalidNextTokenException' and message 'The pagination token is no longer valid.'
  Why:      same mis-signalling as cause 1, and worse on this path: an empty token is a common artifact of a caller threading an uninitialised or blank cursor value, and the emulator reports it as an expired cursor, so the caller loops re-listing from page one instead of being told its nextToken is empty.
  Fix:      ListSecrets input validation -- same placement as cause 1; the shared NextTokenType bound suggests one constraint-validation step reused by both operations' handlers rather than two independent checks.
  Traces:   list-secrets-next-token-length-bounds#task#1 (cluster also covers task#2).

No open issue covers this: the existing secretsmanager issues concern rotation, CloudFormation resource handling, RDS-managed secrets and a Region opt-in refusal on ListSecrets, none of them NextToken constraint validation.

## Evidence
Cause 1 -- fixture list-secret-version-ids-next-token-length-bounds, step task#6 (ListSecretVersionIds, over-long nextToken):
  expected: HTTP 400, $.__type = 'ValidationException', $.message = "1 validation error detected: Value 'NNNN...' at 'nextToken' failed to satisfy constraint: Member must have length less than or equal to 4096"
  actual:   HTTP 400, $.__type = 'InvalidNextTokenException', $.message = 'The pagination token is no longer valid.'
  Message anatomy: fixed text = '1 validation error detected: Value ' / " at 'nextToken' failed to satisfy constraint: Member must have length less than or equal to 4096"; variable = the submitted nextToken value (elided with ' ...'). The repeated-character value in the recording is just filler to exceed the bound and is not part of the requirement.
  Also affected in this cluster: list-secret-version-ids-next-token-length-bounds#task#7.

Cause 2 -- fixture list-secrets-next-token-length-bounds, step task#1 (ListSecrets, empty nextToken):
  expected: HTTP 400, $.__type = 'ValidationException', $.message = "1 validation error detected: Value '' at 'nextToken' failed to satisfy constraint: Member must have length greater than or equal to 1"
  actual:   HTTP 400, $.__type = 'InvalidNextTokenException', $.message = 'The pagination token is no longer valid.'
  Message anatomy: fixed text = '1 validation error detected: Value ' / " at 'nextToken' failed to satisfy constraint: Member must have length greater than or equal to 1"; variable = the submitted (empty) nextToken value.
  Also affected in this cluster: list-secrets-next-token-length-bounds#task#2.

Model evidence (smithy_query, services/service-com-amazonaws-secretsmanager-secretsmanager/smithy-model/com-amazonaws-secretsmanager-secretsmanager.json):
  ListSecrets.NextToken -> NextTokenType, length {min: 1, max: 4096}
  ListSecretVersionIds.NextToken -> NextTokenType, length {min: 1, max: 4096}
  Both operations model InvalidNextTokenException (400) and InvalidParameterException (400); the constraint-violation answer AWS actually returns here is ValidationException.

In both clusters the HTTP status already matches (400); only the error code and message diverge.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Cause 1: call secretsmanager ListSecretVersionIds against an existing secret with NextToken set to a string longer than 4096 characters (fixture list-secret-version-ids-next-token-length-bounds, step task#6). Observe HTTP 400 with __type 'InvalidNextTokenException' and message 'The pagination token is no longer valid.'; AWS answers __type 'ValidationException' with "1 validation error detected: Value '<submitted value, elided> ...' at 'nextToken' failed to satisfy constraint: Member must have length less than or equal to 4096".
3. Cause 2: call secretsmanager ListSecrets with NextToken set to the empty string (fixture list-secrets-next-token-length-bounds, step task#1). Observe the same InvalidNextTokenException body; AWS answers __type 'ValidationException' with "1 validation error detected: Value '' at 'nextToken' failed to satisfy constraint: Member must have length greater than or equal to 1".
4. Re-replay fixtures list-secret-version-ids-next-token-length-bounds (task#6, task#7) and list-secrets-next-token-length-bounds (task#1, task#2) to confirm both causes are closed.
