Issue-Source: trace-sweep-divergence
Issue-Trace: medialive-catalog-list-cloud-watch-alarm-template-groups
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: medialive-catalog-list-cloud-watch-alarm-template-groups medialive-catalog-list-cloud-watch-alarm-templates
Issue-Shape-Id: com.amazonaws.medialive#MediaLive
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-1160891"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-1484347"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-2520023"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-2587288"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-3414886"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-3840949"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-3840949"].templateCount
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-4237617"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-4237617"].templateCount
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-4336130"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-4336130"].templateCount
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-5128237"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-5128237"].templateCount
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-5775786"].createdAt
Issue-Key: medialive|ListCloudWatchAlarmTemplateGroups|2xx->2xx|$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-5775786"].templateCount
Issue-Key: medialive|ListCloudWatchAlarmTemplates|2xx->2xx|$.cloudWatchAlarmTemplates[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template:aws-2000030"]
Issue-Key: medialive|ListCloudWatchAlarmTemplates|2xx->2xx|$.cloudWatchAlarmTemplates[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template:aws-2000031"]
Issue-Key: medialive|ListCloudWatchAlarmTemplates|2xx->2xx|$.cloudWatchAlarmTemplates[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template:aws-2000032"]
Issue-Key: medialive|ListCloudWatchAlarmTemplates|2xx->2xx|$.cloudWatchAlarmTemplates[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template:aws-2000033"]
Issue-Key: medialive|ListCloudWatchAlarmTemplates|2xx->2xx|$.cloudWatchAlarmTemplates[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template:aws-2000034"]
Issue-Key: medialive|ListCloudWatchAlarmTemplates|2xx->2xx|$.cloudWatchAlarmTemplates[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template:aws-2000035"]
Issue-Key: medialive|ListCloudWatchAlarmTemplates|2xx->2xx|$.cloudWatchAlarmTemplates[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template:aws-2000036"]
Issue-Key: medialive|ListCloudWatchAlarmTemplates|2xx->2xx|$.cloudWatchAlarmTemplates[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template:aws-2000037"]
Issue-Related: 20261127T163958Z-medialive-aws-managed-alarm-template-and-offering-catalogs-are.md
Issue-Commit: ac8b4d67d5aa849ef8c281996b8f7d154b97a4dc

# medialive CloudWatch alarm-template group catalog: constant createdAt and undercounted templateCount, and a synthetic template set

> _Note: this issue was identified against the code base at commit `ac8b4d67d5aa849ef8c281996b8f7d154b97a4dc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListCloudWatchAlarmTemplateGroups

## Description
The AWS-managed CloudWatch alarm-template catalog the emulator seeds is generated rather than reproduced: group metadata is a constant, group template counts are smaller than the catalog AWS serves, and the templates themselves are synthetic placeholders instead of the AWS-provided templates. The open issue 20261127T163958Z-medialive-aws-managed-alarm-template-and-offering-catalogs-are describes the offering catalog and the template list, but the replay reports both causes below as unowned (no open issue carries their replay key), so they are filed here; close them together with that issue if one change covers both. 2 causes.

Cause 1 of 2: ListCloudWatchAlarmTemplateGroups reports a constant `createdAt` and a `templateCount` below the group's real template count.
AWS: Smithy: CloudWatchAlarmTemplateGroupSummary.CreatedAt (jsonName `createdAt`, target `__timestampIso8601`, @timestampFormat date-time, required) and CloudWatchAlarmTemplateGroupSummary.TemplateCount (jsonName `templateCount`, `__integer`, required, doc "The number of templates in a group"); Id is documented "AWS provided template groups have ids that start with `aws-`". The AWS-provided groups therefore each carry their own creation instant (the instant AWS published that group, distinct per group) and a `templateCount` equal to the number of templates the group actually contains. Status 200.
Emulator: answers 200 but stamps every AWS-provided group with the same placeholder instant `2024-01-01T00:00:00Z`, and reports fewer templates than the group holds. Replay: `createdAt: value_mismatch (expected '2024-04-09T16:15:25.342Z', got '2024-01-01T00:00:00Z')` on each of the AWS-provided groups, and `templateCount: value_mismatch (expected 5, got 4)`, `(expected 8, got 2)`, `(expected 5, got 3)`, `(expected 6, got 2)`, `(expected 11, got 5)` on groups AWS-MediaTailorAdInsertionWorkflows, AWS-MediaLiveMultiplexWorkflows, AWS-MediaConnectArqProtocolWorkflows, AWS-MediaConnectInputFailoverWorkflows and AWS-MediaLiveToMediaPackageWorkflows. The recorded per-group timestamps are catalog data, not per-run values: they are fixed properties of the AWS-published groups, identical on every call.
Why: a client that sorts or filters the catalog by `createdAt` sees one indistinguishable bucket, and one that uses `templateCount` to size or page a follow-up ListCloudWatchAlarmTemplates (or to assert it read every template in a group) under-reads the group and silently skips templates.
Fix: the AWS-managed alarm-template catalog seed and the group summary projection in this service's state (the seeded group records and `alarm_template_group_output`) — each AWS-provided group needs its own published `createdAt`, and `templateCount` must be computed from the templates the group actually holds rather than from a short generated set.
Traces: medialive-catalog-list-cloud-watch-alarm-template-groups#task#1.

Cause 2 of 2: ListCloudWatchAlarmTemplates serves generated templates instead of the AWS-provided ones.
AWS: Smithy: ListCloudWatchAlarmTemplates output `CloudWatchAlarmTemplates` (list of CloudWatchAlarmTemplateSummary, required members arn/createdAt/id/name/groupId/targetResourceType/comparisonOperator/evaluationPeriods/metricName/period/statistic/treatMissingData/threshold); ids of AWS-provided resources start with `aws-`. Recorded catalog data: the response lists the AWS-published templates — e.g. the template with arn `arn:aws:medialive:<region>::cloudwatch-alarm-template:aws-0253256`, name `AWS-ChannelInputErrorSecondsHigh-MediaLiveUdpAndRtmpWorkflows`, groupId `aws-1484347`, targetResourceType MEDIALIVE_CHANNEL, metricName ChannelInputErrorSeconds, comparisonOperator GreaterThanThreshold, period 60, statistic Maximum, treatMissingData missing, threshold 0, datapointsToAlarm 1, evaluationPeriods 1, its published createdAt and its documented description — each with its own id, group, metric and thresholds. Status 200.
Emulator: answers 200 with none of those templates present (`$.cloudWatchAlarmTemplates[arn="...aws-0253256"]: missing (expected {...}, got None)` for every AWS-published id) and instead returns a block of sequentially generated placeholders `aws-2000001` … `aws-2000037`.
Why: the AWS alarm templates are the whole point of the catalog — a client that looks up a template by its documented id or name to create an alarm-template group from it, or that asserts a known metric/threshold, finds nothing and cannot proceed, while the ids it does receive do not exist in AWS.
Fix: the AWS-managed alarm-template catalog seed and `alarm_template_output` in this service's state must reproduce the AWS-published template set (ids, names, groupIds, metrics, thresholds, descriptions, createdAt) rather than minting sequential placeholders.
Traces: medialive-catalog-list-cloud-watch-alarm-templates#task#1.

## Evidence
Replay of trace set simparity-wire-aws-v1 (28 fixtures, 174 steps, 142 passed, 31 mismatched, score 81.6%).

Cause 1 — ListCloudWatchAlarmTemplateGroups, fixture medialive-catalog-list-cloud-watch-alarm-template-groups step task#1: expected status 200, actual 200. Body diff (excerpt): `$.cloudWatchAlarmTemplateGroups[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template-group:aws-1160891"].createdAt: value_mismatch (expected '2024-04-09T16:15:25.342Z', got '2024-01-01T00:00:00Z')`; same constant `2024-01-01T00:00:00Z` for aws-1484347, aws-2520023, aws-2587288, aws-3414886, aws-3840949, aws-4237617, aws-4336130, aws-5128237, aws-5775786; plus `templateCount: value_mismatch (expected 5, got 4)` (aws-3840949), `(expected 8, got 2)` (aws-4237617), `(expected 5, got 3)` (aws-4336130). Divergence key `service=medialive|ListCloudWatchAlarmTemplateGroups|status=200->200|keys=...createdAt,...templateCount`. The same undercount shows by name in the group-lifecycle fixture: AWS-MediaTailorAdInsertionWorkflows 5->4, AWS-MediaLiveMultiplexWorkflows 8->2, AWS-MediaConnectArqProtocolWorkflows 5->3, AWS-MediaConnectInputFailoverWorkflows 6->2, AWS-MediaLiveToMediaPackageWorkflows 11->5.

Cause 2 — ListCloudWatchAlarmTemplates, fixture medialive-catalog-list-cloud-watch-alarm-templates step task#1: expected 200, actual 200; every AWS-published template is absent, e.g. `$.cloudWatchAlarmTemplates[arn="arn:aws:medialive:us-west-2::cloudwatch-alarm-template:aws-0253256"]: missing (expected {'id': 'aws-0253256', 'groupId': 'aws-1484347', 'name': 'AWS-ChannelInputErrorSecondsHigh-MediaLiveUdpAndRtmpWorkflows', 'targetResourceType': 'MEDIALIVE_CHANNEL', 'comparisonOperator': 'GreaterThanThreshold', 'evaluationPeriods': 1, 'metricName': 'ChannelInputErrorSeconds', 'period': 60, 'statistic': 'Maximum', 'treatMissingData': 'missing', 'threshold': 0, 'datapointsToAlarm': 1, ...}, got None)` and the same for aws-0563153, aws-0799931, aws-0977191, aws-1006000, aws-1122228, aws-1407899, aws-1498844, aws-1535630, aws-1914959, aws-2065749 … aws-9936566; the response instead contains generated ids aws-2000001 … aws-2000037. Divergence key `service=medialive|ListCloudWatchAlarmTemplates|status=200->200|keys=$.cloudWatchAlarmTemplates[...]`.

Both clusters were reported with an empty `owned_by`, i.e. no open issue carries their replay key.

## Steps to Reproduce
1. GET the ListCloudWatchAlarmTemplateGroups endpoint (`/prod/cloudwatch-alarm-template-groups`) with no filter -> 200. Every group whose id starts with `aws-` reports `createdAt` = `2024-01-01T00:00:00Z`; AWS reports a distinct published instant per group. Compare `templateCount` for AWS-MediaLiveToMediaPackageWorkflows: 5 here, 11 in the recording.
2. GET the ListCloudWatchAlarmTemplates endpoint (`/prod/cloudwatch-alarm-templates`) with no filter -> 200. No template with an AWS-published id (e.g. `aws-0253256`, name AWS-ChannelInputErrorSecondsHigh-MediaLiveUdpAndRtmpWorkflows) is present; the list contains generated ids `aws-2000001`+ instead.
3. Cross-check: for any AWS-provided group, the number of templates returned for its `groupId` is smaller than the `templateCount` that group advertises.
Or replay fixtures medialive-catalog-list-cloud-watch-alarm-template-groups and medialive-catalog-list-cloud-watch-alarm-templates from simparity-wire-aws-v1.

## Resolution

Cause 1 is fixed in substance: the seeded catalog now carries a publication instant PER published group (so `createdAt`/`modifiedAt` are no longer one shared placeholder, and a client can order or filter the catalog by them), reported to the sub-second precision `date-time` carries, and each published group holds as many templates as the catalog publishes in it, so `templateCount` — derived from the templates that exist — reports the catalog's count. The replay key for the one group whose published instant the recording discloses (`aws-1160891`) and the five `templateCount` keys pass.

Still failing, and NOT fixable from the evidence available here:

* The `createdAt` values of the nine published groups the recording does not disclose. They are catalog data no rule produces, and they are distinct per group (verified: giving all ten groups the one disclosed instant left those nine keys failing), so only the recording itself could supply them.
* Cause 2, the AWS-published template SET (its ids, and which published template each id names). The recording discloses the id of two published templates and no pairing for the rest. That cluster's replay key is carried by the open issue `20261201T224821Z-medialive-aws-managed-catalog-reads-serve-generated-placeholder.md`, which owns the template-catalog half of this fault; the eight keys above that name the emulator's own template ids (`aws-2000030` … `aws-2000037`) belong to it too.

