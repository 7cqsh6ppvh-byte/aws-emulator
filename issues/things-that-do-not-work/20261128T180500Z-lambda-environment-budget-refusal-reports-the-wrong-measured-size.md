Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.env-var-size-and-reserved-key-rejected
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.env-var-size-and-reserved-key-rejected|run#13|AssertionError|assert big_msg == (
Issue-Commit: 76f746b5965121353b22ae227b995a601e952faf

# lambda: the 4 KB environment refusal reports a measured size on the wrong counting convention

> _Filed out of `20261107T135301Z-lambda-9-net-new-root-causes-in-durable.md` (cause 7 of 9).
> The defect that bundle reports — the refusal quoting the whole serialized variable map
> instead of a size — is fixed; what remains is WHICH number the size is. The key above is
> that bundle's._

## Operation
CreateFunction

## Description
AWS: `CreateFunction` and `UpdateFunctionConfiguration` refuse an oversized `Environment`
`InvalidParameterValueException` (400) with 'Lambda was unable to configure your environment
variables because the environment variables you have provided exceeded the 4KB limit. String
measured: <measured size>' — fixed text whose one variable part is the size taken from the
request.

Emulator: the sentence is right and the number is derived from the request, but the counting
convention is not AWS's. Two were tried against the recorded set, which carries two variables:
the byte length of the variables serialized as one JSON object (5041) and the bytes of every
name and every value summed, which is what the published quota measures "in aggregate" (5028,
what the emulator answers today —
`crate::state::measured_environment_bytes` in
`services/service-com-amazonaws-lambda-awsgirapiservice/src/state.rs`). Neither is the recorded
number, and the recording's own value must not be copied into the code: it is one request's
measurement, not the rule.

Candidates not yet tried, all consistent with the two numbers above for a two-variable set: the
`NAME=VALUE` environment-block form (one `=` per variable, 5030, or with a separator between
them, 5032); a rendering with a space after each separator (5044); and the Java map rendering
`{NAME=VALUE, NAME=VALUE}` (5034).

Why: a client that reads the measured size out of the refusal to report how far over the limit
it is reads a number that disagrees with AWS's by a handful of bytes.

Fix: `crate::state::measured_environment_bytes` — the ONE measure both the budget check and
the refusal use. Whichever convention lands, the quota must keep being measured on the same
quantity the refusal reports, and the boundary rows in
`tests/all/control_plane_request_rules.rs` and
`tests/all/aws_refusal_wording_and_region_isolation.rs` are built from that measure.

## Evidence
'the 4 KB budget rejection message: ... String measured: 5028'.

## Steps to Reproduce
1. `CreateFunction` with an `Environment` of two variables measuring past 4 KB.
2. Compare the number in the refusal against the recorded one.
