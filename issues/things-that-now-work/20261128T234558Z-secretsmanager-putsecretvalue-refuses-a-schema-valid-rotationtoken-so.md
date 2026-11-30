Issue-Source: trace-sweep-divergence
Issue-Trace: secretsmanager-put-secret-value-rotation-token-length-bounds
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: secretsmanager-put-secret-value-rotation-token-length-bounds
Issue-Shape-Id: com.amazonaws.secretsmanager#secretsmanager
Issue-Key: secretsmanager|PutSecretValue|2xx->4xx|$.ARN
Issue-Key: secretsmanager|PutSecretValue|2xx->4xx|$.Name
Issue-Key: secretsmanager|PutSecretValue|2xx->4xx|$.VersionId
Issue-Key: secretsmanager|PutSecretValue|2xx->4xx|$.VersionStages
Issue-Key: secretsmanager|PutSecretValue|2xx->4xx|status
Issue-Key: secretsmanager|DescribeSecret|2xx->2xx|$.VersionIdsToStages.12121212-3434-4565-8787-909090909090[*]
Issue-Key: secretsmanager|DescribeSecret|2xx->2xx|$.VersionIdsToStages.f6f6f6f6-0707-4818-9292-a3a3a3a3a3a3
Issue-Commit: 0d81c5239850955747c083e71821fbe804944907

# secretsmanager: PutSecretValue refuses a schema-valid RotationToken, so no new version is minted

> _Note: this issue was identified against the code base at commit `0d81c5239850955747c083e71821fbe804944907`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutSecretValue

## Description
2 causes: a PutSecretValue call carrying a RotationToken inside the member's modeled bounds is refused, and - because the call is refused - the secret's version-stage map never advances. Cause 2 is the state-visible half of the same request-path defect, and both must be confirmed after a fix.

Cause 1 of 2: PutSecretValue rejects a RotationToken that satisfies its modeled constraints.
AWS: Smithy (com.amazonaws.secretsmanager) models PutSecretValueRequest.RotationToken -> RotationTokenType as a @sensitive string with @length(min 36, max 256) and @pattern "^[a-zA-Z0-9\\-]+$". A value inside those bounds is NOT a constraint violation, and none of the operation's modeled client errors (InvalidParameterException, InvalidRequestException, ResourceNotFoundException, LimitExceededException, ResourceExistsException, Decryption/EncryptionFailure) applies to a well-formed token at a length boundary. Recorded behavior only for the acceptance itself: the recorded response for this step is HTTP 200 carrying ARN, Name, a freshly minted VersionId and VersionStages ['AWSCURRENT'] - so AWS accepts the request and mints a new version. The fixture walks the RotationToken length bounds; the out-of-bounds steps around this one replay clean, so only the in-bounds value is refused. Hypothesis: the emulator's RotationToken bound check is exclusive/off-by-one at the boundary (or rejects RotationToken outright on a secret that is not mid-rotation).
Emulator: answers HTTP 400 with no success body at all - ARN, Name, VersionId and VersionStages are all absent.
Why: a caller (notably a rotation function, which is exactly who sends RotationToken) cannot store a new secret value at all. The write is lost, the version it should have created does not exist, and a client that correctly builds a 36-character token sees a hard 400 for a request AWS accepts - an unretryable failure that stalls any rotation or value-update flow built on PutSecretValue(RotationToken=...).
Fix: PutSecretValue's input validation / handler in the Secrets Manager service - accept any RotationToken satisfying RotationTokenType's @length(36,256) and @pattern, restricting refusals to the modeled semantic cases, and let the handler proceed to mint the version.
Traces: secretsmanager-put-secret-value-rotation-token-length-bounds#task#3.

Cause 2 of 2: the secret's VersionIdsToStages never advances, so AWSCURRENT/AWSPREVIOUS are wrong.
AWS: when PutSecretValue stores a new value, the new version becomes AWSCURRENT and the version that previously held AWSCURRENT is moved to AWSPREVIOUS (SecretVersionStagesType; DescribeSecret reports the mapping in VersionIdsToStages). So after the successful put, DescribeSecret must list the NEW version id mapped to ['AWSCURRENT'] and the PRIOR version id mapped to ['AWSPREVIOUS'].
Emulator: DescribeSecret still maps the prior version id to ['AWSCURRENT'] and has no entry for the new version id at all - the stage transition never happens because the put in Cause 1 was refused.
Why: a client reading the secret after the write gets the stale value under AWSCURRENT with no indication the write failed in a recoverable way, and the AWSPREVIOUS rollback slot is never populated, so any rotate-then-verify or roll-back-one-version flow silently operates on the wrong version.
Fix: PutSecretValue's version/stage state transition in the Secrets Manager state store - on a successful put, attach AWSCURRENT to the new version and demote the previous AWSCURRENT version to AWSPREVIOUS. A fixer must re-replay this step, not just the Cause 1 step: unblocking the 400 does not by itself prove the stage demotion is implemented.
Traces: secretsmanager-put-secret-value-rotation-token-length-bounds#task#6.

Version ids, secret names and ARNs in the recording are per-run values and are not requirements; the requirement is the status, the presence of the four output members, and the AWSCURRENT/AWSPREVIOUS stage mapping. Open issue 20261127T124058Z-secretsmanager-semantic-value-validation-is-absent-so-schema.md describes the OPPOSITE failure (schema-legal but semantically invalid rotation tokens/regions/schedules being ACCEPTED) and does not cover a valid token being refused.

## Evidence
Replay of corpus simparity-wire-aws-v1 (score 92.8%, 35 mismatched steps).

Cause 1 - fixture secretsmanager-put-secret-value-rotation-token-length-bounds, step task#3, PutSecretValue:
  status: expected 200, got 400
  $.ARN: missing (expected an 'arn:aws:secretsmanager:<region>:<account>:secret:<name>-<suffix>' value, got None)
  $.Name: missing (expected the probe secret's name, got None)
  $.VersionId: missing (expected a newly minted version id, got None)
  $.VersionStages: missing (expected ['AWSCURRENT'], got None)

Cause 2 - same fixture, step task#6, DescribeSecret, status 200 expected and 200 actual:
  $.VersionIdsToStages.<prior version id>[0]: expected 'AWSPREVIOUS', got 'AWSCURRENT'
  $.VersionIdsToStages.<new version id>: missing (expected ['AWSCURRENT'], got None)

Model evidence: PutSecretValueRequest.RotationToken -> RotationTokenType, @sensitive string, @length(min 36, max 256), @pattern "^[a-zA-Z0-9\\-]+$"; PutSecretValueResponse members ARN, Name, VersionId, VersionStages.

## Steps to Reproduce
1. Replay fixture secretsmanager-put-secret-value-rotation-token-length-bounds.
2. Step task#3 calls PutSecretValue(SecretId=<the probe secret>, SecretString=..., RotationToken=<token at the modeled length bound, matching ^[a-zA-Z0-9\-]+$>). The emulator answers HTTP 400 with no ARN/Name/VersionId/VersionStages; AWS answers HTTP 200 with all four and VersionStages ['AWSCURRENT'].
3. Step task#6 then calls DescribeSecret on the same secret: the emulator's VersionIdsToStages still maps the pre-put version to ['AWSCURRENT'] and contains no entry for a new version; AWS maps the new version to ['AWSCURRENT'] and the pre-put version to ['AWSPREVIOUS'].
4. After a fix, re-replay BOTH task#3 and task#6 - the second step verifies the AWSCURRENT -> AWSPREVIOUS demotion independently of the 400.
