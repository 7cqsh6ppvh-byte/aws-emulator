Issue-Source: trace-sweep-divergence
Issue-Trace: savingsplans-tagging-error-paths-unknown-resource
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: savingsplans-tagging-error-paths-unknown-resource
Issue-Shape-Id: com.amazonaws.savingsplans#AWSSavingsPlan
Issue-Key: savingsplans|ListTagsForResource|4xx->4xx|$.message
Issue-Key: savingsplans|TagResource|4xx->4xx|$.message
Issue-Key: savingsplans|UntagResource|4xx->4xx|$.message
Issue-Commit: c39564a61300ac32937290e90956d4802b73853f

# savingsplans tagging ValidationException quotes a stale SavingsPlanArn partition group on all three resourceArn operations

> _Note: this issue was identified against the code base at commit `c39564a61300ac32937290e90956d4802b73853f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListTagsForResource

## Description
Wire replay of simparity-wire-aws-v1 (score 74.1%, 7 of 27 steps mismatched, bootstrap_signal not set, emulator serving) reports THREE net-new divergence clusters in the savingsplans crate (services/service-com-amazonaws-savingsplans-awssavingsplan), all in fixture savingsplans-tagging-error-paths-unknown-resource. They share ONE fault: the ValidationException raised for a malformed `resourceArn` quotes (and the boundary validator enforces) a SavingsPlanArn regex whose partition field is the bare literal `aws`, where AWS's current pattern admits a `-`-suffixed partition. The fault is reached once per operation that takes the shape, so it is reported three times and must be fixed in the one shared constraint.

Cause 1 of 3 - ListTagsForResource (fixture savingsplans-tagging-error-paths-unknown-resource, step task#1).
AWS: Smithy com.amazonaws.savingsplans#ListTagsForResource, input ListTagsForResourceRequest.resourceArn -> com.amazonaws.savingsplans#SavingsPlanArn, @required, @pattern; POST /ListTagsForResource; modeled errors ValidationException (httpError 400), ResourceNotFoundException (404), InternalServerException (500). The model's checked-in pattern is `^arn:aws:[a-z]+:([a-z]{2}-[a-z]+-\d{1}|):(\d{12}):savingsplan\/([0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$` - partition is a bare literal `aws`. Recorded behavior shows the live service enforcing and QUOTING a wider partition group, `^arn:aws([-a-z]*)?:[a-z]+:([a-z]{2}-[a-z]+-\d{1}|):(\d{12}):savingsplan\/([0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$`, i.e. `aws` optionally followed by a suffixed partition name (`aws-us-gov`, `aws-cn`, `aws-iso-b`). AWS refuses a malformed resourceArn with HTTP 400, error code `ValidationException`, and the standard boundary sentence `1 validation error detected: Value '<resourceArn as sent>' at 'originalRequest.resourceArn' failed to satisfy constraint: Member must satisfy regular expression pattern: <the SavingsPlanArn pattern>`. In that message the FIXED text is `1 validation error detected: Value '`, `' at 'originalRequest.resourceArn' failed to satisfy constraint: Member must satisfy regular expression pattern: ` and the quoted pattern itself (a property of the shape, not of the request); the only VARIABLE part is the rejected value, echoed verbatim from the request's resourceArn. The recording's `not-an-arn` is a request value filling that template, not part of the requirement.
Emulator: HTTP 400 and code `ValidationException` agree, but the quoted pattern's partition group is rendered `^arn:aws:[a-z]+:` instead of `^arn:aws([-a-z]*)?:[a-z]+:`; everything else in the message matches byte-for-byte.
Why: a client that parses or surfaces the quoted constraint is handed a regex that is not the service's and is strictly NARROWER, so it concludes a legitimate GovCloud/China-partition Savings Plan ARN is malformed. Because the same regex is what the validator ENFORCES, a caller in a non-default partition cannot read tags on any plan at all: the call is refused 400 at the boundary where AWS admits it and proceeds to the resource lookup (ResourceNotFoundException / `Resource with resourceArn: <arn> doesn't exist`). Status and code are correct, so nothing distinguishes this from a genuinely malformed ARN.
Fix: the shared SavingsPlanArn pattern constraint used for this service's request validation and rendered into the validator's pattern message - the `SavingsPlanArn` @pattern in this crate's Smithy model and the crate's shared ARN partition check - must carry AWS's partition group `aws([-a-z]*)?` so the enforced set and the quoted text move together. Belongs in the service's boundary validation / shared ARN parsing, not in the individual handler.
Traces: savingsplans-tagging-error-paths-unknown-resource#task#1.

Cause 2 of 3 - TagResource (fixture savingsplans-tagging-error-paths-unknown-resource, step task#3).
AWS: Smithy com.amazonaws.savingsplans#TagResource, input TagResourceRequest.resourceArn -> SavingsPlanArn @required @pattern, tags -> TagMap @required; POST /TagResource; modeled errors ValidationException (400), ResourceNotFoundException (404), ServiceQuotaExceededException (402), InternalServerException (500). Same 400 / `ValidationException` / same boundary sentence and same quoted pattern as Cause 1, with the wider `aws([-a-z]*)?` partition group.
Emulator: same status and code, same message except the quoted pattern begins `^arn:aws:[a-z]+:`.
Why: a non-default-partition caller cannot tag any plan - the write is refused at the boundary - and a client reading the quoted constraint to repair its input is given a narrower rule than the service's.
Fix: same shared constraint as Cause 1; TagResource must inherit the corrected pattern rather than carry its own copy.
Traces: savingsplans-tagging-error-paths-unknown-resource#task#3.

Cause 3 of 3 - UntagResource (fixture savingsplans-tagging-error-paths-unknown-resource, step task#5).
AWS: Smithy com.amazonaws.savingsplans#UntagResource, input UntagResourceRequest.resourceArn -> SavingsPlanArn @required @pattern, tagKeys -> TagKeyList @required; POST /UntagResource; modeled errors ValidationException (400), ResourceNotFoundException (404), InternalServerException (500). Same 400 / `ValidationException` / same boundary sentence quoting the wider partition group.
Emulator: same status and code, same message except the quoted pattern begins `^arn:aws:[a-z]+:`.
Why: a non-default-partition caller cannot remove tags from any plan, and the quoted constraint misdescribes the accepted ARN set.
Fix: same shared constraint as Cause 1.
Traces: savingsplans-tagging-error-paths-unknown-resource#task#5.

Relation to open issues: 20261128T154048Z-savingsplans-resourcearn-pattern-validation-quotes-a-stale-savingsplanarn.md describes the same stale partition group but was filed from the BEHAVIORAL corpus (Issue-Corpus: simparity-behavioral-aws-v1, Issue-Trace-Ids: savingsplans.tag-resource-malformed-arn-rejected) and carries no wire replay key; the replay reports these three clusters as owned by nothing, so this issue exists to bind the wire fixture steps that must be re-replayed. 20261122T071534Z-savingsplans-listtagsforresource-drops-the-reserved-aws-prefixed-tag.md concerns reserved `aws:`-prefixed TAG KEYS, and 20261122T152448Z-savingsplans-rate-card-and-plan-projection-serve-rows.md concerns Describe* body content; neither touches the resourceArn pattern constraint. Fixing the shared constraint should close all three causes here together.

## Evidence
Replay summary (simparity-wire-aws-v1): emulator_up true, bootstrap_signal false, steps_total 27, steps_passed 20, steps_mismatched 7, steps_errored 0, steps_blocked 0, score_pct 74.1, divergence_count 6. The three clusters below carry stub_path "" and owned_by [] - neither already filed nor owned.

Cluster 1 - service savingsplans, operation ListTagsForResource, verdict mismatch, fixture savingsplans-tagging-error-paths-unknown-resource, step task#1, expected_status 400, actual_status 400, affected_count 1.
detail: $.message: value_mismatch
  expected "1 validation error detected: Value 'not-an-arn' at 'originalRequest.resourceArn' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:aws([-a-z]*)?:[a-z]+:([a-z]{2}-[a-z]+-\\d{1}|):(\\d{12}):savingsplan\\/([0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$"
  got      "1 validation error detected: Value 'not-an-arn' at 'originalRequest.resourceArn' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:aws:[a-z]+:([a-z]{2}-[a-z]+-\\d{1}|):(\\d{12}):savingsplan\\/([0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$"

Cluster 2 - operation TagResource, fixture savingsplans-tagging-error-paths-unknown-resource, step task#3, expected_status 400, actual_status 400: identical $.message value_mismatch (same expected vs got text).

Cluster 3 - operation UntagResource, fixture savingsplans-tagging-error-paths-unknown-resource, step task#5, expected_status 400, actual_status 400: identical $.message value_mismatch (same expected vs got text).

Isolated diff, all three: expected `arn:aws([-a-z]*)?:` vs actual `arn:aws:`. Matching byte-for-byte on both sides: the `1 validation error detected:` prefix, the echoed value, the `originalRequest.resourceArn` path, the `Member must satisfy regular expression pattern:` clause, the region alternative `([a-z]{2}-[a-z]+-\\d{1}|)`, the 12-digit account group and the UUIDv1-5 resource group. No request ids, hosts, ports, timestamps or generated ids appear on either side.

Fixed vs variable in the required message: FIXED = the sentence scaffolding plus the quoted pattern (a property of the SavingsPlanArn shape). VARIABLE = only the rejected value, echoed from the request's resourceArn.

Model evidence (smithy_query, services/service-com-amazonaws-savingsplans-awssavingsplan/smithy-model/com-amazonaws-savingsplans-awssavingsplan.json):
  SavingsPlanArn = {"type":"string","pattern":"^arn:aws:[a-z]+:([a-z]{2}-[a-z]+-\\d{1}|):(\\d{12}):savingsplan\\/([0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$"}
  ListTagsForResourceRequest.resourceArn / TagResourceRequest.resourceArn / UntagResourceRequest.resourceArn all target SavingsPlanArn with required=true and that same pattern.
So the emulator faithfully echoes a STALE checked-in pattern while the recording shows the live service enforcing and quoting the wider partition group. Bootstrap gate: savingsplans is bootstrapped (service-com-amazonaws-savingsplans-awssavingsplan; only elbproxy is pending) and 20 steps passed, so this is a fidelity finding, not a bootstrap gap.

## Steps to Reproduce
1. Clone the repo, let the harness build and boot the emulator from that checkout, then replay simparity-wire-aws-v1. The summary must show emulator_up true and bootstrap_signal false (savingsplans is serving; 20 of 27 steps pass).
2. Replay fixture savingsplans-tagging-error-paths-unknown-resource step task#1: savingsplans ListTagsForResource with resourceArn="not-an-arn". Expect HTTP 400 / ValidationException with message `1 validation error detected: Value 'not-an-arn' at 'originalRequest.resourceArn' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:aws([-a-z]*)?:[a-z]+:([a-z]{2}-[a-z]+-\\d{1}|):(\\d{12}):savingsplan\\/([0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$`. The emulator returns the same status and code but quotes `^arn:aws:[a-z]+:...`.
3. Replay step task#3 (TagResource with the same malformed resourceArn and a tags map) and step task#5 (UntagResource with the same malformed resourceArn and a tagKeys list). Both diverge identically on $.message.
4. Confirm the enforcement half of the fault: call each of the three operations with a resourceArn in a suffixed partition, e.g. `arn:aws-us-gov:savingsplans::<account-id>:savingsplan/<uuid>`. AWS's pattern admits it, so it must get past boundary validation and be refused at lookup with ResourceNotFoundException and the message `Resource with resourceArn: <arn> doesn't exist`; the emulator refuses it at the boundary with 400 ValidationException instead.
5. After the fix, re-replay savingsplans-tagging-error-paths-unknown-resource#task#1, #task#3 and #task#5 - all three must pass, with the message quoting AWS's partition group - and re-replay the rest of the fixture so the already-passing steps (well-formed-but-missing ARN refused ResourceNotFoundException with its exact message) do not regress.
