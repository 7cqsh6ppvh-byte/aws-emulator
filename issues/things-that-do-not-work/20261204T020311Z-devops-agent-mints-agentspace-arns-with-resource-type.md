Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: devops-agent.new-agent-space-seeds-weekly-oncall-goal-that-update-goal-can-disable
Issue-Shape-Id: com.amazonaws.devopsagent#DevOpsAgent
Issue-Key: devops-agent.new-agent-space-seeds-weekly-oncall-goal-that-update-goal-can-disable|run#13|AssertionError|assert goal["agentSpaceArn"] == space_arn, "seeded goal names a different agent space ARN"
Issue-Commit: a3dd2cd035eea3ff080740d77d303889a253a62c

# devops-agent mints AgentSpace ARNs with resource type `agent-space/` instead of AWS's `agentspace/`

> _Note: this issue was identified against the code base at commit `a3dd2cd035eea3ff080740d77d303889a253a62c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListGoals

## Description
One net-new root cause.

Cause 1 of 1: every AgentSpace ARN this service reports names the resource type `agent-space/<agentSpaceId>`, but AWS's AI DevOps (aidevops) AgentSpace ARN uses the resource type `agentspace/<agentSpaceId>` (no hyphen). Failing check id: devops-agent.new-agent-space-seeds-weekly-oncall-goal-that-update-goal-can-disable.

AWS: recorded behavior only — the Smithy model types `Goal$agentSpaceArn` as a plain `String` (`smithy_query(query="shape", shape="Goal")`: member `agentSpaceArn`, target `String`, required, doc "The unique identifier for the agent space containing this goal"), so it states no ARN template. The recording asserts the ARN of an agent space is, as a template, `arn:aws:aidevops:<region>:<account-id>:agentspace/<agentSpaceId>` — fixed text `arn:aws:aidevops:`, `:`-separated, with the literal resource type `agentspace/`; the variable parts are the region the request was signed for, the caller's account id, and the `agentSpaceId` the create returned. The partition (`aws`), the service namespace (`aidevops`, which this emulator already takes from the model's `aws.api#service` trait) and the `agentspace` resource type are the fixed parts; region, account and id are not.

Emulator: the ARN is minted with the resource type `agent-space/`, i.e. `arn:aws:aidevops:<region>:<account-id>:agent-space/<agentSpaceId>`. ListGoals therefore answers a seeded goal whose `agentSpaceArn` differs from the agent space's real ARN only in that segment, and the replay fails on `assert goal["agentSpaceArn"] == space_arn` with `AssertionError: seeded goal names a different agent space ARN`. Everything else the check asserted up to that point held (exactly one seeded goal, `goalId` shaped `goal-<uuid>`, `goalType` ONCALL_REPORT, `status` ACTIVE), so the divergence is isolated to the ARN's resource-type segment.

Why: a client that takes `agentSpaceArn` off a goal (or any other response carrying an agent-space ARN) and uses it where AWS expects an agent-space ARN — TagResource/UntagResource/ListTagsForResource by `resourceArn`, an IAM resource element, a CloudFormation `Ref`/`Fn::GetAtt`, a cross-service reference — is handed an ARN whose resource type no real or emulated AWS consumer recognises. Conversely a client that builds the ARN itself from region/account/id, as AWS documents it, cannot match or address the resource the emulator reports, so ARN round-trips (report an ARN, then pass it back in) silently refer to nothing.

Fix: the ARN minting helper this service funnels every agent-space ARN through — `agent_space_arn` in the devops-agent state module — must emit the `agentspace/` resource type; every handler that reports or parses an agent-space ARN (ListGoals, the goal/space `to_api` renderers, and the tag operations that resolve `resourceArn`) must agree on that one spelling so a reported ARN is accepted back as input.

Traces: devops-agent.new-agent-space-seeds-weekly-oncall-goal-that-update-goal-can-disable (assertion at the seeded goal's `agentSpaceArn`). Code citations: services/service-com-amazonaws-devopsagent-devopsagent/src/state.rs lines 568-577 (`agent_space_arn`, the `agent-space/` literal at line 576) and services/service-com-amazonaws-devopsagent-devopsagent/src/ops/list_goals.rs line 196 (where ListGoals calls it). Related but distinct, and already filed: 20261129T194057Z-devops-agent-tagresource-stub.md (TagResource is an unimplemented stub), whose check builds the same `agentspace/` ARN and will meet this same cause once the stub is implemented.

## Evidence
Check devops-agent.new-agent-space-seeds-weekly-oncall-goal-that-update-goal-can-disable, verdict mismatch:

  File "check_devops_agent_new_agent_space_seeds_weekly_oncall_goal_that_update_goal_can_disable.py", line 87, in run
    assert goal["agentSpaceArn"] == space_arn, "seeded goal names a different agent space ARN"
  AssertionError: seeded goal names a different agent space ARN

Expected (AWS, as a template): ListGoals reports the seeded goal with
  agentSpaceArn = arn:aws:aidevops:<region>:<account-id>:agentspace/<agentSpaceId>
where <region> is the region the request was signed for, <account-id> the caller's account, and <agentSpaceId> the id CreateAgentSpace returned.

Actual (emulator): the same ARN with the resource type segment spelled `agent-space/`:
  arn:aws:aidevops:<region>:<account-id>:agent-space/<agentSpaceId>

Source of the actual value — services/service-com-amazonaws-devopsagent-devopsagent/src/state.rs:576
  format!("arn:{ARN_PARTITION}:{ARN_NAMESPACE}:{region}:{account_id}:agent-space/{agent_space_id}")
with ARN_PARTITION = "aws" and ARN_NAMESPACE = "aidevops" (state.rs:332, 581). ListGoals obtains the value from this helper at ops/list_goals.rs:196 and renders it onto every goal via `goal.to_api(&agent_space_arn)` (ops/list_goals.rs:233).

HTTP status and error code are unchanged (200, no error): the divergence is in the response body's ARN representation only.

## Steps to Reproduce
1. Boot the emulator and point a botocore client for `devops-agent` at it.
2. CreateAgentSpace(name="sim2real-goal-space-<unique>", tags={"sim2real": "seeded-goal"}) and keep `agentSpace.agentSpaceId`.
3. Poll ListGoals(agentSpaceId=<that id>) until it lists the seeded goal (a new agent space is seeded with one ACTIVE ONCALL_REPORT goal).
4. Compare the goal's `agentSpaceArn` with the agent space's ARN built as AWS documents it: arn:aws:aidevops:<region>:<account>:agentspace/<agentSpaceId>.
5. Observe the emulator's value uses the resource type `agent-space/` rather than `agentspace/`, so the comparison fails. Re-replay check devops-agent.new-agent-space-seeds-weekly-oncall-goal-that-update-goal-can-disable to confirm a fix.
