Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2.create-rule-condition-value-exceeds-length-limit-rejected elbv2.target-group-attribute-legality-by-protocol-rejected elbv2.modify-ip-pools-updates-lb-attributes elbv2.deploy-elbv2-2-rule-priority-collision-update-rejected
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elbv2.create-rule-condition-value-exceeds-length-limit-rejected|run#17|AssertionError|assert message == expected, f"MSG={message!r}"
Issue-Key: elbv2.target-group-attribute-legality-by-protocol-rejected|_reject_tg_attrs#39|AssertionError|assert message == message_is, (
Issue-Key: elastic-load-balancing-v2|ModifyIpPools|ValidationError
Issue-Key: elbv2.deploy-elbv2-2-rule-priority-collision-update-rejected|_poll_stable#42|Timeout|time.sleep(interval_s)
Issue-Commit: c2a60fd87bb87043874ef5a6d9d298a695072a53

# elbv2: 4 net-new causes — three refusal messages are reworded (CreateRule condition length, ModifyTargetGroupAttributes stickiness.type, ModifyIpPools unprovisioned IPAM pool) and the rule-priority-collision deploy scenario reaches no verdict

> _Note: this issue was identified against the code base at commit `c2a60fd87bb87043874ef5a6d9d298a695072a53`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRule, ModifyTargetGroupAttributes, ModifyIpPools, UpdateStack

## Description
Four independent root causes in the ELBv2 emulator. Three are refusal MESSAGES that differ from AWS's wording for the same error class (the code and status are already right); the fourth is a deploy scenario that never reaches a verdict. They are unrelated to the open message issues 20261127T105702Z-elbv2-9-net-new-causes-not-found-refusals.md and the three not-found-message issues of 20261127T091242Z-*, which all concern *NotFound refusals that interpolate requested identifiers — none of them carries these four replay keys.

Cause 1 of 4: CreateRule's over-length condition-value refusal is reworded.
AWS: a rule condition value longer than the documented 128-character maximum for the field is refused with HTTP 400 ValidationError and the message 'Condition value for '<field>' cannot contain more than 128 characters' — fixed text as quoted, with the condition's Field (here 'path-pattern') as the only variable part, and the limit being the field's documented maximum. No rule is created. Smithy: CreateRule input Conditions targets RuleConditionList; the per-value length rule is not modelled (ValidationError is the service-common refusal), so this is the recorded behaviour of the refusal for an oversized condition value.
Emulator: the refusal is ValidationError (correct) with the message "A 'Values' value can only have '128' characters" — generic text that names neither the condition field nor the rule being broken.
Why: a client (or an operator reading a CloudFormation failure reason, which relays this text verbatim) cannot tell which condition of a multi-condition rule was rejected, and any client matching AWS's message text to classify the failure does not match.
Fix: the CreateRule handler's condition validation in the ELBv2 service (the message template for an over-length condition value).
Traces: elbv2.create-rule-condition-value-exceeds-length-limit-rejected.

Cause 2 of 4: ModifyTargetGroupAttributes' unknown-enum-value refusal for stickiness.type is reworded.
AWS: setting target-group attribute stickiness.type to a value outside the allowed set is refused with HTTP 400 ValidationError and the message "'Stickiness type' must be one of [app_cookie, lb_cookie, source_ip]" — fixed text as quoted, with the allowed-value list as AWS states it; the rejected value is NOT echoed and nothing in the batch is applied. Smithy: ModifyTargetGroupAttributes takes TargetGroupAttributes (free-form Key/Value) and models InvalidConfigurationRequestException/TargetGroupNotFoundException only, so the value-level refusal is the service-common ValidationError and its text is recorded behaviour. In the same check every other attribute refusal (protocol legality, mutual exclusions, ranges, unknown keys) matched, so only this message diverges.
Emulator: ValidationError with "The value of 'stickiness.type' must be 'lb_cookie' or 'app_cookie' or 'source_ip' or 'source_ip_dest_ip' or 'source_ip_dest_ip_proto', but was '<supplied value>'" — a different sentence shape, a different (longer) allowed-value list, and it echoes the supplied value.
Why: a client that keys on AWS's message text to surface 'which values are allowed' gets a different allowed set than AWS reports for this attribute, and message-equality assertions in deployment tooling fail.
Fix: the ModifyTargetGroupAttributes handler's attribute-value validation in the ELBv2 service (the stickiness.type enum refusal message).
Traces: elbv2.target-group-attribute-legality-by-protocol-rejected.

Cause 3 of 4: ModifyIpPools refuses a fresh public-scope IPAM pool with the wrong reason.
AWS: ModifyIpPools with Ipv4IpamPoolId naming a freshly created, unprovisioned public-scope IPAM pool is refused with HTTP 400 ValidationError and the message "IPAM pool must have locale set to 'None'." — fixed text, no variable part; the pool is not attached (ipv4.ipam.ipv4pool.id stays unset on DescribeLoadBalancerAttributes). Smithy: ModifyIpPools models only LoadBalancerNotFoundException, so the pool-eligibility refusal is the service-common ValidationError and its text is recorded behaviour.
Emulator: ValidationError with 'The IPAM pool <pool-id> does not have a provisioned CIDR' — a different refusal reason (and one that interpolates the pool id, which AWS's message for this case does not).
Why: the message tells the client to go provision a CIDR when AWS's actual precondition is the pool's locale, so a client following the emulator's guidance still cannot attach the pool; message-matching clients also fail to classify the refusal.
Fix: the ModifyIpPools handler's IPAM-pool eligibility check in the ELBv2 service (which precondition is evaluated first and the message it emits).
Traces: elbv2.modify-ip-pools-updates-lb-attributes.

Cause 4 of 4: the rule-priority-collision update scenario reaches no verdict at all. AWS: the scenario deploys a stack that owns its VPC, subnets, IGW, security group and an internet-facing ALB with a listener rule, serves the rule's fixed response at the ALB, then updates the stack so a second rule collides on the same Priority and the update is refused; on real AWS each phase settles within its own budget (the check allows 900 s per stack operation and 420 s for data-plane convergence).
Emulator: the check is killed at the replay cap with 'Check timed out after 60.0s' — no stack phase or served response is reached inside it, so none of the rule-priority-collision behaviour is exercised or graded.
Why: the whole priority-collision-on-update behaviour is unverifiable against this emulator; a client deploying this shape sees the scenario never converge.
Fix: whatever keeps this deploy shape from settling — the CloudFormation stack create/update path for the ELBv2 listener+rule resources and the ALB data plane that must serve the rule's fixed response. Related open issue 20261111T095650Z-cloudformation-elbv2-2-net-new-causes-the-listenerrule.md concerns the CFN failure REASON of a priority collision (service cloudformation__elbv2) and does not carry this check's replay key.
Traces: elbv2.deploy-elbv2-2-rule-priority-collision-update-rejected.

## Evidence
Cause 1: AssertionError: MSG="A 'Values' value can only have '128' characters" — the check asserted the message equals "Condition value for 'path-pattern' cannot contain more than 128 characters" after CreateRule(Conditions=[{Field: 'path-pattern', Values: ['/' + 'a'*200]}]) was correctly refused with code ValidationError.
Cause 2: AssertionError: an unknown stickiness.type value: expected the refusal to explain itself with "'Stickiness type' must be one of [app_cookie, lb_cookie, source_ip]", got "The value of 'stickiness.type' must be 'lb_cookie' or 'app_cookie' or 'source_ip' or 'source_ip_dest_ip' or 'source_ip_dest_ip_proto', but was 'sim2real-not-a-stickiness-type'" (code ValidationError on both sides).
Cause 3: AssertionError: expected the account's own deterministic refusal message, got: 'The IPAM pool ipam-pool-00000000000000109 does not have a provisioned CIDR' (expected "IPAM pool must have locale set to 'None'."; code ValidationError on both sides; the id shown is this run's value, not part of the requirement).
Cause 4: Error: Check timed out after 60.0s (no phase of the stack create / HTTP convergence / colliding update completed).

## Steps to Reproduce
Cause 1: create an internal ALB in two subnets, create an HTTP:80 listener with a fixed-response default action, then CreateRule(ListenerArn=..., Priority=1, Conditions=[{Field:'path-pattern', Values:['/'+'a'*200]}], Actions=[fixed-response]) and read Error.Code/Error.Message.
Cause 2: CreateTargetGroup(Protocol=HTTP, TargetType=ip, VpcId=...), then ModifyTargetGroupAttributes(Attributes=[{Key:'stickiness.type', Value:'not-a-stickiness-type'}]) and read Error.Message.
Cause 3: create an internet-facing ALB across two AZs, create a public-scope IPAM pool with no provisioned CIDR, then ModifyIpPools(LoadBalancerArn=..., IpamPools={Ipv4IpamPoolId:<pool>}) and read Error.Message; then DescribeLoadBalancerAttributes to confirm ipv4.ipam.ipv4pool.id is unset.
Cause 4: CreateStack with VPC+IGW+2 subnets+SG+internet-facing ALB+listener+one rule at a priority, wait for the stack and for the ALB to serve the rule's fixed response, then UpdateStack adding a second rule at the same Priority and expect the update to be refused.

## Resolution

Causes 1, 2 and 3 are fixed, and the replay reports each of their keys `fixed`:

* **Cause 1** — the over-length condition-value refusal is worded around the condition's own
  `RuleCondition$Field` and the maximum that field publishes
  (`Condition value for '<field>' cannot contain more than <max> characters`), for every field and
  every spelling that carries a matched value, and for the HTTP header NAME with its own smaller
  maximum — which already used that sentence, so the two readings are now one
  (`state/condition_regex.rs`). Pinned by
  `tests/all/condition_value_length_refusal_names_its_field.rs` over a table of the documented
  fields, each at its maximum and one past it, through `CreateRule` and through the `ModifyRule`
  that replaces a rule's conditions.
* **Cause 2** — a target group attribute value outside the set it admits is refused in the sentence
  Elastic Load Balancing words for THAT attribute: the attribute named in prose with its values in
  brackets, echoing no value, for the sticky-session kind and the routing algorithm (recorded for
  both); every other attribute, a boolean among them, keeps the sentence the attribute domains
  share (`state/attribute_catalogs.rs`, read by `AttributeDomain::check`). Pinned by
  `tests/all/target_group_attribute_enum_refusal_wording.rs`.
* **Cause 3** — the IPAM pool a write names is judged on its LOCALE before its ranges: a pool EC2
  reports bound to no Region allocates in no Region in particular, so a load balancer of one Region
  draws no address from it, and the refusal states that precondition in this service's own words
  (`state/network.rs`, `state.rs`). Both writes that take a pool (`ModifyIpPools` and
  `CreateLoadBalancer`) make the one reading, pinned by
  `core/router/tests/all/elbv2_ip_pool_resolution.rs` over a pool nothing created, a pool bound to
  no Region, a pool of this Region with nothing provisioned to it, and that pool once a range is
  provisioned.

**Cause 4 is NOT closed**, and nothing here re-words it. The emulator SERVES every value that check
grades — `core/router/tests/all/elbv2_stack_rule_priority_move_is_served_as_settled.rs` deploys the
same estate on the started binary and drives the colliding move, the rollback and the corrective
move, and it settles and serves in about 8 s, well inside the 60 s cap — so there is no refusal and
no missing transition to fix in this service. What the check cannot get past is the address the
control plane publishes for the load balancer: the one blocker anything observed points at is cause
1 of the open CRITICAL issue `20261206T204249Z-elbv2-3-net-new-causes-createloadbalancer-publishes-dnsname.md`,
which carries this same check under the key
`elbv2.deploy-elbv2-2-rule-priority-collision-update-rejected|_http_get#19|PublishedUrlRejected`
(46 checks in all) and owns the `DNSName` publishing this one depends on. This report is filed here
because the three message causes above are fixed and pinned; the fourth is carried by that issue.

