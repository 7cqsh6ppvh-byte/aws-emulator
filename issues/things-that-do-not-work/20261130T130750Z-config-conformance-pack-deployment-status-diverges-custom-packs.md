Issue-Source: trace-sweep-divergence
Issue-Trace: config-conformance-pack-create-inspect-delete
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: config-conformance-pack-create-inspect-delete config-conformance-pack-multi-pack-filtering
Issue-Shape-Id: com.amazonaws.configservice#StarlingDoveService
Issue-Key: config|DescribeConformancePackStatus|2xx->2xx|$.ConformancePackStatusDetails[*]
Issue-Key: config|DescribeConformancePackStatus|2xx->2xx|$.ConformancePackStatusDetails[*].ConformancePackState
Issue-Key: config|DescribeConformancePackStatus|2xx->2xx|$.ConformancePackStatusDetails[*].LastUpdateCompletedTime
Issue-Key: config|DescribeConformancePackStatus|2xx->2xx|$.ConformancePackStatusDetails[*].StackArn
Issue-Commit: 4a58c7a19e465dad5d79c953c3ebeb84385bfe3b

# config conformance pack deployment status diverges: custom packs fail creation and status details omit completion fields

> _Note: this issue was identified against the code base at commit `4a58c7a19e465dad5d79c953c3ebeb84385bfe3b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeConformancePackStatus

## Description
Three net-new causes in the conformance-pack deployment/status surface of config. They share one fault: the emulator's conformance-pack deployment model is not AWS's — it invents a deployed-rule-name ceiling that makes custom packs fail, and the ConformancePackStatusDetail it serves is incomplete and does not cover every pack that exists.

Cause 1 of 3: DescribeConformancePackStatus omits LastUpdateCompletedTime from a settled pack's status detail (fixture config-conformance-pack-create-inspect-delete, step task#3).
AWS: Smithy ConformancePackStatusDetail declares LastUpdateCompletedTime (target Date, timestamp) as "Last time when conformation pack creation and update was successful", alongside the required ConformancePackName/Id/Arn/ConformancePackState/LastUpdateRequestedTime. The recording for a pack whose workflow has settled carries LastUpdateCompletedTime (shaped, value not asserted) in the status detail.
Emulator: the status detail it returns for the same pack carries ConformancePackName, ConformancePackId, ConformancePackArn, ConformancePackState, ConformancePackStatusReason, LastUpdateRequestedTime and Type, and no LastUpdateCompletedTime at all, so the whole detail object fails to match.
Why: a client that waits on a pack by comparing LastUpdateCompletedTime against LastUpdateRequestedTime (the documented way to tell a finished workflow from a re-requested one) can never observe a completion time, so it either loops forever or treats every pack as mid-workflow.
Fix: the DescribeConformancePackStatus response builder / the conformance-pack state record — the terminal transition must stamp a completion time and the serializer must emit it.

Cause 2 of 3: a custom conformance pack that AWS deploys to CREATE_COMPLETE is driven to CREATE_FAILED by an emulator-authored 64-character cap on the name of a rule the pack deploys (fixture config-conformance-pack-multi-pack-filtering, step task#7).
AWS: ConformancePackState is the modeled enum CREATE_IN_PROGRESS | CREATE_COMPLETE | CREATE_FAILED | UPDATE_* | DELETE_*; Smithy ConfigRuleName is @length(min 1, max 128) with pattern \\S, and the model states no shorter limit for a rule a conformance pack deploys. The recording shows the pack reaching ConformancePackState CREATE_COMPLETE with StackArn populated (an awsconfigconforms-<pack-name>-<pack-id> CloudFormation stack ARN — "Custom conformance packs populate this field") and LastUpdateCompletedTime set.
Emulator: the same pack settles at ConformancePackState CREATE_FAILED with no StackArn and no LastUpdateCompletedTime, and a ConformancePackStatusReason the emulator authors itself: "The conformance pack could not be deployed: the Config rule <rule-name> would be deployed as <rule-name>-<conformance-pack-id>, which is <n> characters long, and a Config rule a conformance pack deploys is named by at most 64." (the 64 limit, that sentence and the whole reason template are the emulator's; the rule name, derived deployed name and length are taken from the request). Because the replay polls ConformancePackState with CREATE_FAILED in fail_on, the wait aborts on the first attempt.
Why: every custom pack whose rule names plus the generated pack-id suffix exceed 64 characters is unusable — the pack never deploys, no rules are created, and nothing downstream (compliance queries, pack deletion flows) can run. The limit is not AWS's, so correct templates are rejected.
Fix: the PutConformancePack handler's deployment/validation step — drop the invented 64-character deployed-rule-name gate, and have the conformance-pack state machine settle a well-formed custom pack at CREATE_COMPLETE with its StackArn and LastUpdateCompletedTime populated.

Cause 3 of 3: DescribeConformancePackStatus returns fewer status details than there are packs (fixture config-conformance-pack-multi-pack-filtering, step task#9).
AWS: DescribeConformancePackStatus returns ConformancePackStatusDetails, a list of up to 25 details, one per pack matching ConformancePackNames/Filters. The recording for the two packs created in this fixture returns two details, one per pack, each CREATE_COMPLETE with StackArn and LastUpdateCompletedTime.
Emulator: the response carries a single-element ConformancePackStatusDetails — the second pack's detail is missing entirely — and the one element it does carry is the CREATE_FAILED/no-StackArn/no-LastUpdateCompletedTime shape of cause 2.
Why: a client enumerating pack status cannot see a pack it just created, so pack inventory and any per-pack wait or compliance sweep silently skips it.
Fix: the DescribeConformancePackStatus handler's pack lookup/filtering (the name- and filter-matching that selects records out of conformance-pack state).

Traces: config-conformance-pack-create-inspect-delete#task#3 (cause 1); config-conformance-pack-multi-pack-filtering#task#7 and #task#8 (cause 2); config-conformance-pack-multi-pack-filtering#task#9 (cause 3).

## Evidence
Cause 1 — fixture config-conformance-pack-create-inspect-delete step task#3, DescribeConformancePackStatus, 200 vs 200: $.ConformancePackStatusDetails[0]: missing. Expected detail includes LastUpdateCompletedTime (shaped-not-asserted); actual detail = {ConformancePackName, ConformancePackId, ConformancePackArn, ConformancePackState: CREATE_FAILED, ConformancePackStatusReason: <emulator-authored 64-char rule-name sentence>, LastUpdateRequestedTime, Type: CUSTOM} with no LastUpdateCompletedTime.

Cause 2 — fixture config-conformance-pack-multi-pack-filtering step task#7 (also task#8), DescribeConformancePackStatus, 200 vs 200:
  $.ConformancePackStatusDetails[0].ConformancePackState: expected 'CREATE_COMPLETE', got 'CREATE_FAILED'
  $.ConformancePackStatusDetails[0].LastUpdateCompletedTime: missing (expected a timestamp, got None)
  $.ConformancePackStatusDetails[0].StackArn: missing (expected 'arn:aws:cloudformation:<region>:<account>:stack/awsconfigconforms-<pack-name>-<pack-id>/<stack-uuid>', got None)
  poll: 'CREATE_FAILED' is in fail_on after 1 attempt
Smithy: ConfigRuleName @length max 128 (pattern \\S); ConformancePackStatusDetail.StackArn documented as populated by custom packs; no modeled 64-character limit anywhere.

Cause 3 — fixture config-conformance-pack-multi-pack-filtering step task#9, DescribeConformancePackStatus, 200 vs 200: $.ConformancePackStatusDetails[0] and $.ConformancePackStatusDetails[1] both reported missing; expected two details (one per created pack, both CREATE_COMPLETE with StackArn + LastUpdateCompletedTime), actual list holds exactly one detail, for the other pack, in the CREATE_FAILED shape above.

## Steps to Reproduce
1. Replay fixture config-conformance-pack-create-inspect-delete against the emulator: PutConformancePack with a custom template, then DescribeConformancePackStatus at step task#3 — the returned status detail has no LastUpdateCompletedTime (cause 1).
2. Replay fixture config-conformance-pack-multi-pack-filtering: create two custom packs whose template deploys a Config rule with a long-but-legal (<=128 char) rule name, then poll DescribeConformancePackStatus at step task#7 — the pack reports CREATE_FAILED with an emulator-authored 64-character rule-name reason instead of CREATE_COMPLETE with StackArn and LastUpdateCompletedTime (cause 2).
3. In the same fixture, call DescribeConformancePackStatus at step task#9 covering both packs — only one status detail comes back (cause 3).
