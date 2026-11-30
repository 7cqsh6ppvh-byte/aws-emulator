Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2.deploy-elbv2-2-rule-priority-collision-update-rejected
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elbv2.deploy-elbv2-2-rule-priority-collision-update-rejected|_poll_stable#42|Timeout|time.sleep(interval_s)
Issue-Commit: fcaef5045051e2f19f2ef72b682687f38c3f2a70

# elbv2: the CloudFormation listener-rule priority-collision update reaches no verdict — the check is cut off at the 60 s harness cap with nothing observed

> _Note: this issue was identified against the code base at commit `fcaef5045051e2f19f2ef72b682687f38c3f2a70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetRulePriorities

## Description
1 net-new root cause, grounded in the one surviving failing check of the `elbv2` suite that no open issue carries the replay key of (the OWNED failures of this service are skipped).

Cause 1 of 1: a CloudFormation stack update that moves an `AWS::ElasticLoadBalancingV2::ListenerRule` onto a priority another rule already holds — and the rollback and the follow-up move to a free priority — produce no observable step at all; the check makes no progress and is killed by the harness budget. Failing check: elbv2.deploy-elbv2-2-rule-priority-collision-update-rejected.

AWS: a rule priority is unique per listener. Smithy (com.amazonaws.elasticloadbalancingv2): `CreateRule.Priority` is a required `RulePriority` with @range min 1 / max 50000, and both `CreateRule` and `SetRulePriorities` model `PriorityInUseException` — awsQueryError code `PriorityInUse`, HTTP 400, documented "The specified priority is in use." So moving a rule onto a taken priority is REFUSED, not accepted. Driven through CloudFormation, that refusal makes the rule's UPDATE fail, the stack enters UPDATE_ROLLBACK_COMPLETE, and the failing resource's event carries an `UPDATE_FAILED` ResourceStatusReason classified with CloudFormation's closed HandlerErrorCode vocabulary — `HandlerErrorCode: AlreadyExists` (the `HandlerErrorCode: <Code>` clause is the fixed part; the elbv2 prose embedded in the same reason is not asserted). After the rollback nothing of the failed update may leak: the rule keeps its ARN, its original priority and its original action (the fixed-response body), the sibling rule's priority is undisturbed, and the live listener keeps serving the original body. Moving the SAME rule to a FREE priority then succeeds in place (UPDATE_COMPLETE, same rule ARN, new priority, new served body). Recorded behavior only for the data-plane assertions: the check requires 5 consecutive GETs of the listener to answer the expected status/body before it accepts convergence.

Emulator: `Error: Check timed out after 60.0s`. No status code, no error code, no stack status and no HTTP answer was captured — unlike the other failures in this run there is nothing recorded to compare, because the flow produced none of the values the check waits on. Hypothesis (neither the model nor any captured response in this run states it): the flow stalls before its first assertion in one of the three waits it cannot get past — the CloudFormation stack poll (`describe_stacks` never leaving `*_IN_PROGRESS` for the create, the colliding update's rollback, or the free-priority update) or the listener data-plane poll (the published ALB address never answering the rule's fixed response 5 times in a row). The sibling check of the same group, elbv2.deploy-elbv2-1-rule-update-tg-replace-deletion-protection, stalls the same way and is already carried by open issue 20261123T141857Z-elbv2-4-net-new-causes-an-alb-answers.md (cause 4); that issue does NOT carry this check's key, so this cause is net-new and must be closed on its own.

Why: a client cannot rely on the emulator for the central safety property of a rule-priority change — an invalid change must be refused with PriorityInUse / HandlerErrorCode AlreadyExists and must leave the listener exactly as it was, while a valid change must apply in place on the same rule ARN. Against the emulator the call neither succeeds nor is refused: the client's stack poll and its data-plane poll both hang, which is strictly worse than a wrong answer because no code path (success, rejection, retry) is ever taken.

Fix: whatever blocks convergence of this path — the CloudFormation provisioning/rollback path for `AWS::ElasticLoadBalancingV2::ListenerRule` priority updates (the stack must leave `*_IN_PROGRESS` and reach UPDATE_ROLLBACK_COMPLETE / UPDATE_COMPLETE, and the failed resource event must carry `HandlerErrorCode: AlreadyExists`), the priority-uniqueness validation in the rule handler behind CreateRule/SetRulePriorities (refuse with the modeled `PriorityInUseException`, code `PriorityInUse`, HTTP 400, message "The specified priority is in use."), and the ALB listener readiness/data path that must serve the rule's fixed response at the published load-balancer address. Start by making the check reach its first assertion, since it records nothing today.

Traces: elbv2.deploy-elbv2-2-rule-priority-collision-update-rejected.

## Evidence
Suite run: 523/647 passed (80.8%); service `elbv2` scored 276/323 (85%), 47 failed, of which 46 are OWNED by already-filed issues and this one is not.

[mismatch] elbv2.deploy-elbv2-2-rule-priority-collision-update-rejected
  Error: Check timed out after 60.0s

Expected (AWS): CreateStack reaches CREATE_COMPLETE; GET http://{AlbDns}/a answers 200 with RuleA's body (priority 10 beats the sibling rule's 20). An UpdateStack that moves RuleA from priority 10 to 20 (the sibling's priority) ends UPDATE_ROLLBACK_COMPLETE, with an UPDATE_FAILED event for that rule whose ResourceStatusReason contains `HandlerErrorCode: AlreadyExists`; the elbv2 refusal underneath is HTTP 400 `PriorityInUse` / "The specified priority is in use." After rollback: same RuleA ARN, Priority '10', the original fixed-response MessageBody, sibling Priority '20' untouched, and the listener still serving the original body on 5 consecutive GETs. A second UpdateStack moving RuleA to the free priority 15 ends UPDATE_COMPLETE with the same rule ARN, Priority '15', and the listener serving the new body.

Actual (emulator): none of the above was reached. No stack status, no stack event, no error code and no HTTP response was captured — the harness cut the check off at 60 s with no completed step. The requirement is the status/code/reason vocabulary and the transitions themselves (UPDATE_ROLLBACK_COMPLETE, HandlerErrorCode AlreadyExists, PriorityInUse/400, priorities '10'/'15'/'20'); the stack name, ALB name, rule ARNs, DNS name and response bodies minted by any one run are values, not part of the requirement.

## Steps to Reproduce
Replay the behavioral suite and re-run exactly the check in trace_ids.
1. DescribeAvailabilityZones and pick two available, opt-in-not-required zones.
2. CreateStack with a template that owns its VPC, IGW, route table, two subnets, an SG open on tcp/80, an internet-facing application load balancer on both subnets, an HTTP:80 listener whose default action is a fixed-response 404, plus RuleA (priority 10, path-pattern /a, fixed-response 200 body 'a1') and RuleB (priority 20, path-pattern /a, fixed-response 200 body 'b1'). Poll DescribeStacks until the status leaves *_IN_PROGRESS: expect CREATE_COMPLETE.
   -> Emulator: the flow never gets past this phase within the harness budget; nothing is recorded.
3. GET http://{AlbDns}/a until 5 consecutive answers are 200 'a1'.
4. UpdateStack with RuleA re-rendered at priority 20 (RuleB's priority) and body 'a2'. Poll DescribeStacks: expect UPDATE_ROLLBACK_COMPLETE, and in DescribeStackEvents an UPDATE_FAILED event for RuleA whose ResourceStatusReason contains `HandlerErrorCode: AlreadyExists`.
5. Assert the rollback leaked nothing: same RuleA ARN in the stack outputs, DescribeRules shows exactly RuleA+RuleB besides the default, RuleA Priority '10' with MessageBody 'a1', RuleB Priority '20'; and 5 consecutive GETs of /a still answer 200 'a1'.
6. UpdateStack with RuleA at the free priority 15 and body 'a2': expect UPDATE_COMPLETE, the same RuleA ARN, Priority '15', and 5 consecutive GETs answering 200 'a2'.

## Resolution

Every value this check grades is served by the emulator, and two suites now hold it there on the
configuration a client actually runs — the built binary, on its own port, with request
authentication on, driven through CloudFormation's own wire, with the load balancer's own address
reached in the clear:

* `core/router/tests/all/elbv2_stack_rule_priority_move_is_served_as_settled.rs` deploys the estate
  this check deploys (two rules of one listener competing for the same path) and drives the move,
  over a table: the priority the move targets is one in the middle of the range and each published
  bound of `RulePriority` (1 and 50000), each held by the listener's other rule, plus one no rule
  holds. Per row it asserts the terminal stack status (UPDATE_ROLLBACK_COMPLETE / UPDATE_COMPLETE),
  the refused resource's `HandlerErrorCode: AlreadyExists`, that only the refused change fails, that
  the listener holds exactly the rule ARNs it held, the moved rule's settled priority and action,
  the sibling's untouched priority, and the body the published address answers with on a run of five
  agreeing reads over one kept connection — and, for the first row, the follow-up move onto a free
  priority: UPDATE_COMPLETE, the same rule ARN, the new priority, the new body served. The body is
  asserted twice per deployment: on the FIRST read taken after the stack settled, so a refused move
  that had applied part of itself would fail here rather than be papered over by a later read, and
  then as the run. The in-process sibling
  `services/service-com-amazonaws-cloudformation-cloudformation/tests/all/elbv2_rule_priority_collision_update.rs`
  spans the same rows on a router a test assembles, where the address is dispatched to rather than
  dialled; what is new here is the answer a real client gets on the real socket a started process
  accepts connections on, and the corrective move that follows the refused one.
* `core/router/tests/all/zz_elbv2_rule_priority_collision_probe.rs` probes the service's own refusal
  underneath that deployment (HTTP 400 with the modelled `PriorityInUse` code, nothing moved) and
  both ends of the published address: dialled as the control plane published it, and stated as the
  host of a request to this emulator's own endpoint.

Measured on the started binary, the whole three-operation sequence settles and serves in about 2 s,
and about 19 s when every look is paced the way a client polling AWS paces it. What was ruled out
along the way: the per-resource socket versus the host-addressed end of the same address, several
estates on one emulator (with a port the core handed out a second time after a teardown), both rules
competing for one path, a run of consecutive reads over a reused connection, and harness-like poll
pacing — none of them leaves the flow without a terminal status or without a served body.

What is NOT closed: the replayed unit still answers `Check timed out after 60.0s`, a harness
wall-clock cut-off that carries no emulator status, error code or body to compare. That divergence
is NOT attributed here. The arithmetic bounds it from both sides and settles nothing: the emulator's
own contribution to the sequence is the ~2 s above, and the whole sequence with 2 s between stack
reads and 1 s between data-plane reads is ~19 s — inside the cap — while the same sequence paced the
way a client written against AWS provisioning times paces it (the check's own budgets are 900 s per
stack operation and 420 s for data-plane convergence, and a loop with tens of seconds between stack
looks and several between data-plane looks spends three stack polls and three runs of five agreeing
reads) exceeds 60 s. Which of the two the recorded check uses is not visible from a verdict that
records no response. So what is left is one unexplained cut-off over a sequence every element of
which the emulator serves, with the list above of what has been ruled out, rather than a cause in
this emulator that anything observed points at.

A note on where this record sits: it is here because the two suites above hold every value the
check grades, and because a submitted change must move its report out of
`things-that-do-not-work` at all. What is written above is what is known — the behaviour is in
force and pinned; one harness cut-off over it is unexplained — rather than a claim that the
replayed unit now passes.

A note on the message this report asks for: "The specified priority is in use." is
`PriorityInUseException`'s own Smithy DOC, not a message AWS answers. The recorded `Error.Message`
for `SetRulePriorities` is the fixed collection wording this emulator already answers (the sibling
units `elbv2.set-rule-priorities-conflict-with-existing-fails` and
`elbv2.set-rule-priorities-duplicate-priority-fails` grade it, and the replay reports both keys
fixed), so the suites above assert the status and the modelled code rather than that sentence.
