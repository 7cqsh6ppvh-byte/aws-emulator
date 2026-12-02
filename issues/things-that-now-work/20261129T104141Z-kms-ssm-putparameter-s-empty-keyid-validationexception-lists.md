Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kms__ssm.put-parameter-key-id-outside-one-to-256-chars-rejected
Issue-Key: kms__ssm.put-parameter-key-id-outside-one-to-256-chars-rejected|run#24|AssertionError|assert blank == (
Issue-Commit: 4af6fe348796155ab3d15351b3986489ccde628e

# kms__ssm: PutParameter's empty-KeyId ValidationException lists the two constraint violations in the wrong order and renders the @pattern without its ^...$ anchors

> _Note: this issue was identified against the code base at commit `4af6fe348796155ab3d15351b3986489ccde628e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutParameter

## Description
One net-new root cause, grounded in one failing behavioral check. The open issue 20261127T103003Z-kms-ssm-6-causes-securestring-reads-follow-a.md carries this same check id for a DIFFERENT assertion in it (its Cause 5, the 257-character KeyId whose value was elided from the message, replay key `...|run#22|AssertionError|assert over == (`). That assertion now passes; the check advances to the next one (`run#88`, `assert blank == (`) and fails there, so this is a separate cause and not covered by that issue.

Cause 1 of 1: the ValidationException raised for an EMPTY KeyId on PutParameter enumerates the two constraint violations in the wrong order and spells the pattern constraint without the regex anchors that are part of the modeled pattern.
  AWS: Smithy: PutParameter.KeyId targets com.amazonaws.ssm#ParameterKeyId with @length min 1 max 256 and @pattern "^([a-zA-Z0-9:/_-]+)$". A KeyId that violates both constraints at once (the empty string) is refused 400 ValidationException whose message is the fixed text "<N> validation errors detected: " followed by one clause per violation joined with "; ", each clause being "Value '<the offending value>' at '<member name>' failed to satisfy constraint: <constraint text>". For this member AWS emits the PATTERN clause first and the MINIMUM-LENGTH clause second, and the pattern clause quotes the modeled pattern verbatim, anchors included: "Member must satisfy regular expression pattern: ^([a-zA-Z0-9:/_-]+)$" then "Member must have length greater than or equal to 1". Fixed text in that message: "validation errors detected:", "at", "failed to satisfy constraint:", "Member must satisfy regular expression pattern:", "Member must have length greater than or equal to 1". Variable parts taken from the request and the model: the violation count, the offending value (here the empty string), the member name (keyId), and the pattern/limit from the model.
  Emulator: it answers ValidationException with the two clauses in the opposite order and with the anchors stripped from the pattern — "2 validation errors detected: Value '' at 'keyId' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'keyId' failed to satisfy constraint: Member must satisfy regular expression pattern: ([a-zA-Z0-9:/_-]+)". The status and error code are right; only the message body diverges.
  Why: the error message is a requirement. A client or operator that matches, logs or presents the refusal (and any tooling that reconstructs the violated constraint from the message, e.g. to re-validate input against the quoted regex) receives text AWS never sends: the quoted regex is unanchored, so it matches substrings AWS's anchored pattern rejects, and violation ordering that callers key off differs.
  Fix: the shared constraint-validation message formatter that the ssm handlers use for PutParameter input validation — emit one clause per violation in AWS's order (pattern before minimum length for this member) and render the @pattern trait's value verbatim, including the leading ^ and trailing $.
  Traces: kms__ssm.put-parameter-key-id-outside-one-to-256-chars-rejected (the check's earlier assertions — the 256-character alias write, its decryption, its describe_parameters metadata, and the 257-character over-length refusal — all pass; it fails on the empty-KeyId message).

## Evidence
Check kms__ssm.put-parameter-key-id-outside-one-to-256-chars-rejected, assertion at check line 88 (`assert blank == (`):

AssertionError: an empty KeyId answered ('ValidationException', "2 validation errors detected: Value '' at 'keyId' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'keyId' failed to satisfy constraint: Member must satisfy regular expression pattern: ([a-zA-Z0-9:/_-]+)")

Expected (AWS):
('ValidationException', "2 validation errors detected: Value '' at 'keyId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^([a-zA-Z0-9:/_-]+)$; Value '' at 'keyId' failed to satisfy constraint: Member must have length greater than or equal to 1")

Two differences, both in the message only (status 400 and code ValidationException match):
1. Clause order — AWS puts the @pattern violation first and the @length(min=1) violation second; the emulator reverses them.
2. Pattern text — AWS quotes the modeled pattern verbatim as ^([a-zA-Z0-9:/_-]+)$; the emulator drops the ^ and $ anchors.

Model citation: smithy_query shape ParameterKeyId -> {"type": "string", "length": {"min": 1, "max": 256}, "pattern": "^([a-zA-Z0-9:/_-]+)$"}.

## Steps to Reproduce
1. kms.create_key(...) and kms.create_alias(AliasName='alias/<name>', TargetKeyId=<key id>) so a valid SecureString key exists.
2. Build an ssm client with botocore Config(parameter_validation=False) so the empty KeyId reaches the wire instead of being refused client-side.
3. Call ssm.put_parameter(Name='/<unique>/empty', Value='cipher-me', Type='SecureString', KeyId='').
4. Expect ValidationException with message "2 validation errors detected: Value '' at 'keyId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^([a-zA-Z0-9:/_-]+)$; Value '' at 'keyId' failed to satisfy constraint: Member must have length greater than or equal to 1".
5. Observe the clauses in the reverse order and the pattern rendered as ([a-zA-Z0-9:/_-]+) with no anchors.
6. ssm.get_parameters(Names=[<kept>, <too_long>, <empty>]) still reports only the kept parameter as resolvable, so no parameter is written by the refusal — only the message diverges.
