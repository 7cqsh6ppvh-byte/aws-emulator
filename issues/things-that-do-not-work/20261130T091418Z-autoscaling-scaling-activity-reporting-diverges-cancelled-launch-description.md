Issue-Source: trace-sweep-divergence
Issue-Trace: asglf-disabled-kms-key-launch-cancelled
Issue-Step: task#15
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: asglf-disabled-kms-key-launch-cancelled autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals autoscaling-asgdx-traj-standby-park-and-return
Issue-Shape-Id: com.amazonaws.autoscaling#AutoScaling_2011_01_01
Issue-Key: autoscaling|DescribeScalingActivities|2xx->2xx|$.DescribeScalingActivitiesResponse.DescribeScalingActivitiesResult.Activities.member.Description
Issue-Key: autoscaling|TerminateInstanceInAutoScalingGroup|2xx->2xx|$.TerminateInstanceInAutoScalingGroupResponse.TerminateInstanceInAutoScalingGroupResult.Activity.Details
Issue-Key: autoscaling|DescribeScalingActivities|2xx->2xx|$.DescribeScalingActivitiesResponse.DescribeScalingActivitiesResult.NextToken
Issue-Commit: da75594961fe0d07e558f272ab96f100e70a5cf7

# autoscaling scaling-activity reporting diverges: cancelled-launch description, stray pagination token, extra Details key (3 causes)

> _Note: this issue was identified against the code base at commit `da75594961fe0d07e558f272ab96f100e70a5cf7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeScalingActivities

## Description
3 net-new causes on autoscaling, found by replaying the simparity-wire-aws-v1 wire corpus against the emulator built from this checkout. All three clusters are reported with stub_path empty and owned_by empty, so no filed issue carries their replay keys. All three sit on the same surface: the Activity records the emulator mints and the ActivitiesType envelope it serializes them into. A fixer must close ALL THREE causes below before submitting.

=== Cause 1 of 3: a launch cancelled by a disabled EBS KMS key is recorded as an ordinary successful launch of a concrete instance (DescribeScalingActivities, fixture asglf-disabled-kms-key-launch-cancelled step task#15) ===

AWS: Smithy: DescribeScalingActivities output ActivitiesType.Activities (@required list of Activity); Activity.Description is XmlString, documented 'A friendly, more verbose description of the activity', and the record also carries StatusCode (ScalingActivityStatusCode enum, @required) and StatusMessage ('A friendly, more verbose description of the activity status'). The model does not fix the Description wording, so the wording requirement here is recorded behavior only: for a group whose instance launch is cancelled because the EBS volume's KMS key is disabled, the recorded Description for the resulting activity is NOT the plain launch line for a live instance. The same fixture's DescribeInstances step records that no usable instance came of the attempt: the instance's state reason is the fixed code 'Client.InternalError'. The requirement is that the activity narrative for a launch that was cancelled reflects the cancellation -- its fixed text is the launch-attempt phrase plus the status-reason clause naming why the launch could not complete, and its variable parts (the key id / instance id / resource names) come from the request and the group's state -- and that StatusCode/StatusMessage classify it as a non-successful activity rather than a completed one.

Emulator: HTTP 200 (status itself agrees) with $.DescribeScalingActivitiesResponse.DescribeScalingActivitiesResult.Activities.member.Description = 'Launching a new EC2 instance: i-0150c820b6b191500' -- the unqualified description of a launch that completed, naming an instance id as though one had been successfully brought up. The recorded value for that path is shape-asserted only ('<shaped-not-asserted>'), and the emulator's value diverges from it; the literal instance id in the emulator's string is a per-run value and is not itself the defect.

Hypothesis: the launch path appends its activity record before (or without) consulting the KMS-key precondition, so the cancellation never rewrites the activity's Description/StatusCode/StatusMessage, and the group's history shows a launch that never happened.

Why: a client that reads scaling activities to find out why its group has no healthy capacity -- a deployment gate, an operator runbook, or any poll that waits for a Failed/Cancelled activity before declaring the group unhealthy -- is told the launch succeeded and is given an instance id to chase. It will wait for an instance that does not exist, and the genuine cause (a disabled KMS key) never appears anywhere in the activity history.

Fix: the autoscaling launch path's activity state -- the component that records the scaling activity for an instance launch must settle its Description, StatusCode and StatusMessage from the launch's actual outcome, including a launch refused/cancelled by EC2, instead of writing the success narrative at request time.

Traces: asglf-disabled-kms-key-launch-cancelled#task#15.

=== Cause 2 of 3: TerminateInstanceInAutoScalingGroup's Activity.Details carries an extra 'Availability Zone ID' key the recorded terminate activity does not have (fixture autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals step task#18) ===

AWS: Smithy: TerminateInstanceInAutoScalingGroup output ActivityType.Activity (shape Activity); Activity.Details is XmlString, documented only as 'The details about the activity', so its key set is recorded behavior only. The recording shows the terminate activity returned synchronously by TerminateInstanceInAutoScalingGroup carrying Details as a JSON object with exactly TWO fixed keys -- 'Subnet ID' and 'Availability Zone' -- whose values are the terminating instance's placement, taken from state. The fixed part of the requirement is the key set and the ordering of that object; the subnet id and AZ name in it are values from state, not literals.

Emulator: HTTP 200 with $.TerminateInstanceInAutoScalingGroupResponse.TerminateInstanceInAutoScalingGroupResult.Activity.Details = '{"Availability Zone ID":"usw2-az2","Subnet ID":"subnet-000000000000000e8","Availability Zone":"us-west-2a"}' where the recording has '{"Subnet ID":"<subnet-id>","Availability Zone":"<az-name>"}'. The emulator prepends a third key, 'Availability Zone ID', that this response shape does not carry. (The account-scoped AZ-id VALUE is explicitly not claimed as a requirement here -- what diverges is that the key is present at all on this operation's activity.)

Hypothesis: one shared Details builder is used for every activity kind, and it always emits the AZ-id key; the DescribeScalingActivities activity records in this same corpus do carry 'Availability Zone ID', so the terminate response is picking up a field that belongs to a different activity projection.

Why: Details is an opaque JSON string that clients parse, and a client that compares it against the documented/recorded key set -- a test asserting the terminate activity's placement detail, or any consumer that round-trips the object and re-serializes it -- sees a field AWS never sent, so equality checks and golden-file comparisons on the terminate response fail against the emulator while they pass against AWS.

Fix: the TerminateInstanceInAutoScalingGroup response serializer / its Activity.Details projection, which must emit only the keys this operation's activity carries rather than the superset shared with the DescribeScalingActivities projection.

Traces: autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals#task#18.

=== Cause 3 of 3: DescribeScalingActivities returns a non-null NextToken on a complete, unpaginated page (fixture autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals step task#19; same cluster also hit by autoscaling-asgdx-traj-standby-park-and-return#task#16) ===

AWS: Smithy: DescribeScalingActivities is @paginated (inputToken NextToken, outputToken NextToken, items Activities, pageSize MaxRecords), and ActivitiesType.NextToken is documented 'A string that indicates that the response contains more items than can be returned in a single response. To receive additional items, specify this string for the NextToken value when requesting the next set of items. This value is null when there are no more items to return.' So a response that already carries every remaining activity MUST omit NextToken; when a token IS returned it is an opaque continuation token derived from the server's cursor, never a sequence counter.

Emulator: HTTP 200 with $.DescribeScalingActivitiesResponse.DescribeScalingActivitiesResult.NextToken = 'next-1' on a page that is complete -- the recorded response does not carry a usable continuation at that path. The token's literal spelling is not the requirement; what diverges is that a terminal page advertises more items, and that the value is a human-readable counter rather than an opaque cursor.

Why: every paginating client -- the AWS SDK paginators and the CLI's own `--no-paginate`-less default among them -- loops while NextToken is non-null. Against this emulator that loop never terminates, or re-reads the same page forever and double-counts every activity, because the token is always handed back. A client that simply checks 'is there more?' before declaring the activity history fully read concludes it never is.

Fix: the DescribeScalingActivities handler's pagination logic (and the ActivitiesType serializer that emits the field) -- NextToken must be produced only when activities remain beyond the returned page, and must be a cursor the handler can resolve back into a position, not a per-call counter.

Traces: autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals#task#19, autoscaling-asgdx-traj-standby-park-and-return#task#16.

=== Related but NOT covering these causes ===
Open issue 20261126T042512Z-autoscaling-describescalingactivities-returns-a-single-unindexable-activities-member.md covers the Activities list being truncated to one unindexable member for a scale-to-zero group (a membership/shape defect); it says nothing about the cancelled-launch narrative, the terminate response's Details key set, or NextToken, and the replay does not list it as owning any of the three clusters here. Open issue 20261125T215426Z-application-autoscaling-cloudwatch-ec2-e-...-the-first.md is about application-autoscaling's activity list, a different service. A resolved issue would not cover these in any case.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (/__admin/health answered 200 and the data listener accepts), bootstrap_signal false, 97 fixtures replayed, 1162 steps, 1133 passed, 29 mismatched, 0 errored, 0 blocked, score 97.5%, 17 divergence clusters. The three clusters below are the only ones with BOTH stub_path empty and owned_by empty; the other 14 are reported as owned by already-filed issues.

Cause 1 — asglf-disabled-kms-key-launch-cancelled#task#15, DescribeScalingActivities, expected status 200, actual status 200.
  divergence_key: service=autoscaling|DescribeScalingActivities|status=200->200|keys=$.DescribeScalingActivitiesResponse.DescribeScalingActivitiesResult.Activities.member.Description
  Diverging path $...Activities.member.Description: value_mismatch — expected '<shaped-not-asserted>' (the recording's literal is withheld, shape asserted), actual 'Launching a new EC2 instance: i-0150c820b6b191500'.
  Corroboration from the SAME fixture (filed elsewhere, cluster index 3, owned): DescribeInstances at task#17 expects the instance's reason 'Client.InternalError' and gets '' — i.e. the recording's launch never produced a serviceable instance, while the emulator's activity says a launch completed. affected_count 1.

Cause 2 — autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals#task#18, TerminateInstanceInAutoScalingGroup, expected status 200, actual status 200.
  divergence_key: service=autoscaling|TerminateInstanceInAutoScalingGroup|status=200->200|keys=$.TerminateInstanceInAutoScalingGroupResponse.TerminateInstanceInAutoScalingGroupResult.Activity.Details
  Expected (recorded): {"Subnet ID":"subnet-000000000000000e8","Availability Zone":"us-west-2a"}
  Actual:              {"Availability Zone ID":"usw2-az2","Subnet ID":"subnet-000000000000000e8","Availability Zone":"us-west-2a"}
  The extra leading key 'Availability Zone ID' is the divergence; the subnet id and AZ name are state values and the AZ-id value is account-scoped and not claimed. affected_count 1.

Cause 3 — autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals#task#19, DescribeScalingActivities, expected status 200, actual status 200.
  divergence_key: service=autoscaling|DescribeScalingActivities|status=200->200|keys=$.DescribeScalingActivitiesResponse.DescribeScalingActivitiesResult.NextToken
  Diverging path $...DescribeScalingActivitiesResult.NextToken: value_mismatch — expected '<shaped-not-asserted>' (no usable continuation recorded for this terminal page), actual 'next-1'. affected_count 2; the cluster's other member is autoscaling-asgdx-traj-standby-park-and-return#task#16, the same counter token on another complete page.

Model evidence cited above comes from services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/smithy-model/com-amazonaws-autoscaling-autoscaling-2011-01-01.json (DescribeScalingActivities @paginated + ActivitiesType.NextToken doc; Activity.Description/StatusCode/StatusMessage/Details; TerminateInstanceInAutoScalingGroup output ActivityType).

## Steps to Reproduce
Cause 1 (asglf-disabled-kms-key-launch-cancelled#task#15):
1. Create a customer-managed KMS key and DISABLE it; create a launch template whose EBS block device encrypts with that key.
2. CreateAutoScalingGroup on that launch template in one subnet with desired capacity 1, so Auto Scaling attempts a launch.
3. Let the launch attempt settle, then call DescribeScalingActivities for the group (replay step task#15).
4. Observe Activities.member.Description = 'Launching a new EC2 instance: <instance-id>' — the success narrative for a live instance — instead of the cancelled-launch narrative with its status-reason clause; the same fixture's DescribeInstances step (task#17) shows the recording's instance carrying state reason 'Client.InternalError', so no instance was actually serviceable.

Cause 2 (autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals#task#18):
1. Create a launch template and an ASG with one in-service instance in a single subnet.
2. Call TerminateInstanceInAutoScalingGroup for that instance with ShouldDecrementDesiredCapacity true (replay step task#18).
3. Read TerminateInstanceInAutoScalingGroupResult.Activity.Details and parse the JSON: it has three keys ('Availability Zone ID', 'Subnet ID', 'Availability Zone') where AWS's terminate activity carries only 'Subnet ID' and 'Availability Zone'.

Cause 3 (autoscaling-asgdx-traj-remove-instance-min-size-and-in-use-refusals#task#19, also autoscaling-asgdx-traj-standby-park-and-return#task#16):
1. Drive a group through a few activities (a launch plus a termination or a standby park/return) so it has a short activity history.
2. Call DescribeScalingActivities for the group with no NextToken and no MaxRecords, so the whole history fits in one page (replay step task#19).
3. Observe DescribeScalingActivitiesResult.NextToken = 'next-1' on that complete page; AWS omits NextToken when no more items remain. Feed the token back as the NextToken input and the paginator never reaches a terminal page — an SDK paginator or `aws autoscaling describe-scaling-activities` loops instead of finishing.
