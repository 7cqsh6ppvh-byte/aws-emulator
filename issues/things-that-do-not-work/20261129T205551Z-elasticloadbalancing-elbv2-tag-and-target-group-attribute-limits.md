Issue-Source: trace-sweep-divergence
Issue-Trace: elasticloadbalancing-add-tags-rejects-reserved-aws-prefix
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticloadbalancing-add-tags-rejects-reserved-aws-prefix elbv2-create-load-balancer-tag-limit elbv2-nlb-subnet-mapping-private-ip-outside-subnet-cidr elbv2-anomaly-mitigation-requires-weighted-random-algorithm
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elasticloadbalancing|AddTags|4xx->2xx|$.ErrorResponse
Issue-Key: elasticloadbalancing|AddTags|4xx->2xx|status
Issue-Key: elasticloadbalancing|DescribeTags|2xx->2xx|$.DescribeTagsResponse.DescribeTagsResult.TagDescriptions.member.Tags.member
Issue-Key: elasticloadbalancing|CreateLoadBalancer|4xx->2xx|$.ErrorResponse
Issue-Key: elasticloadbalancing|CreateLoadBalancer|4xx->2xx|status
Issue-Key: elasticloadbalancing|DescribeLoadBalancers|4xx->2xx|$.ErrorResponse
Issue-Key: elasticloadbalancing|DescribeLoadBalancers|4xx->2xx|status
Issue-Key: elasticloadbalancing|ModifyTargetGroupAttributes|4xx->2xx|$.ErrorResponse
Issue-Key: elasticloadbalancing|ModifyTargetGroupAttributes|4xx->2xx|status
Issue-Key: elasticloadbalancing|DescribeTargetGroupAttributes|2xx->2xx|$.DescribeTargetGroupAttributesResponse.DescribeTargetGroupAttributesResult.Attributes.member[Key="load_balancing.algorithm.anomaly_mitigation"].Value
Issue-Key: elasticloadbalancing|DescribeTargetGroupAttributes|2xx->2xx|$.DescribeTargetGroupAttributesResponse.DescribeTargetGroupAttributesResult.Attributes.member[Key="load_balancing.algorithm.type"].Value
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# elasticloadbalancing: ELBv2 tag and target group attribute limits unvalidated, rejected values persisted

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddTags

## Description
Six net-new causes on the elasticloadbalancing (ELBv2) tagging and target-group-attribute surface. The emulator does not enforce the reserved tag prefix, the per-resource tag limit, or the attribute combination rules, and in every case it then commits the value it should have refused, so the following read-back diverges too. Count: 6 causes, all must be closed.

Cause 1 of 6: AddTags accepts a tag key in the reserved 'aws:' namespace.
AWS: tag keys beginning with 'aws:' are reserved for AWS, so AddTags refuses the whole call with HTTP 400, Error.Type 'Sender', Error.Code 'ValidationError' and the message "Tag key '<key from the request>' cannot start with 'aws:'" - fixed text "Tag key '" ... "' cannot start with 'aws:'", the key copied verbatim from the request (the recording shows 'aws:owner'). Smithy: AddTags input Tags is @required with @length min 1 and models DuplicateTagKeysException/TooManyTagsException but no reserved-prefix error, so the generic ValidationError carries it (recorded behavior for the wording).
Emulator: answers HTTP 200 with no ErrorResponse.
Why: a client that expects AWS to protect the reserved namespace gets a success, so the reserved key enters its tag inventory and later AWS calls that re-apply the same tag set fail where the emulator said they would not.
Fix: AddTags request validation in its handler, before the tag write.
Traces: elasticloadbalancing-add-tags-rejects-reserved-aws-prefix#task#4.

Cause 2 of 6: the reserved tag is committed to the resource.
AWS: since AddTags failed atomically, DescribeTags returns only the tags from the successful calls - in the recording a single Tags member {Key: 'owner', Value: 'sim2real'}.
Emulator: DescribeTags returns two members, the reserved 'aws:owner' tag plus the legitimate 'owner' tag.
Why: tag-driven cost allocation, policy and teardown logic reads a tag AWS would never have stored; an AddTags that must be all-or-nothing is applied partially.
Fix: make the AddTags state write conditional on validation (its handler/state), so no tag is committed when any tag in the call is invalid.
Traces: elasticloadbalancing-add-tags-rejects-reserved-aws-prefix#task#5.

Cause 3 of 6: CreateLoadBalancer accepts more tags than the per-resource limit.
AWS: when the Tags list exceeds the ELBv2 per-resource tag limit, CreateLoadBalancer creates nothing and answers HTTP 400, Error.Type 'Sender', Error.Code 'TooManyTags' with the fixed message 'The specified resource contains too many tags' (no variable parts). Smithy: CreateLoadBalancer models TooManyTagsException (awsQueryError code TooManyTags, httpError 400) and Tags as a TagList with @length min 1.
Emulator: answers HTTP 200 with no ErrorResponse and creates the load balancer.
Why: a client that batches tags gets a load balancer the real service refuses to create, so the limit is first discovered in production; quota/limit handling paths are never exercised.
Fix: CreateLoadBalancer tag-count validation in its handler, before the load balancer is created.
Traces: elbv2-create-load-balancer-tag-limit#task#2 (also elbv2-nlb-subnet-mapping-private-ip-outside-subnet-cidr#task#2, where the same handler accepts an invalid SubnetMapping private IP).

Cause 4 of 6: a load balancer the create call should have refused is then reported as existing by DescribeLoadBalancers.
AWS: because the create failed, DescribeLoadBalancers with Names naming that load balancer answers HTTP 400, Error.Type 'Sender', Error.Code 'LoadBalancerNotFound' and the message "Load balancers '[<names from the request>]' not found" - fixed text "Load balancers '[" ... "]' not found", the name list taken from the request. Smithy: DescribeLoadBalancers models exactly one error, LoadBalancerNotFoundException (awsQueryError code LoadBalancerNotFound, httpError 400).
Emulator: answers HTTP 200 with no ErrorResponse, describing the load balancer it should not have created. Note the lookup-miss path is independently wrong: a Names lookup that matches nothing must be a 400 LoadBalancerNotFound, never a 200 with an empty LoadBalancers list.
Why: a client using DescribeLoadBalancers(Names=...) as an existence probe can never observe absence, so create-if-missing and wait-for-deletion loops either skip creation or spin forever.
Fix: DescribeLoadBalancers name resolution in its handler (raise LoadBalancerNotFound when a requested name resolves to nothing), plus the create gating in Cause 3.
Traces: elbv2-create-load-balancer-tag-limit#task#3 (also elbv2-nlb-subnet-mapping-private-ip-outside-subnet-cidr#task#3).

Cause 5 of 6: ModifyTargetGroupAttributes accepts anomaly mitigation together with an incompatible load balancing algorithm.
AWS: anomaly mitigation is only valid with the weighted random algorithm, so a call enabling 'load_balancing.algorithm.anomaly_mitigation' = on while 'load_balancing.algorithm.type' = least_outstanding_requests is refused with HTTP 400, Error.Type 'Sender', Error.Code 'InvalidConfigurationRequest' and the fixed message 'You cannot enable both anomaly mitigation and least outstanding requests algorithm on a target group' (no variable parts). Smithy: ModifyTargetGroupAttributes models InvalidConfigurationRequestException (awsQueryError code InvalidConfigurationRequest, httpError 400) and Attributes as @required.
Emulator: answers HTTP 200 with no ErrorResponse.
Why: a client gets a success for a combination the real service forbids, so its target group config is unreproducible on AWS and the InvalidConfigurationRequest path is untested.
Fix: ModifyTargetGroupAttributes cross-attribute validation in its handler.
Traces: elbv2-anomaly-mitigation-requires-weighted-random-algorithm#task#3.

Cause 6 of 6: the refused attribute values are committed to the target group.
AWS: because the modify failed atomically, DescribeTargetGroupAttributes still reports the prior values - 'load_balancing.algorithm.type' = round_robin and 'load_balancing.algorithm.anomaly_mitigation' = off in the recording.
Emulator: reports 'load_balancing.algorithm.type' = least_outstanding_requests and 'load_balancing.algorithm.anomaly_mitigation' = on.
Why: the client's read-back confirms a configuration AWS rejected, so drift detection and rollback see the wrong state.
Fix: make the attribute write conditional on validation succeeding (ModifyTargetGroupAttributes handler/state).
Traces: elbv2-anomaly-mitigation-requires-weighted-random-algorithm#task#4.

## Evidence
Cause 1 - elasticloadbalancing-add-tags-rejects-reserved-aws-prefix#task#4, AddTags: expected status 400 with $.ErrorResponse = {'Error': {'Type': 'Sender', 'Code': 'ValidationError', 'Message': "Tag key 'aws:owner' cannot start with 'aws:'"}}; actual status 200, $.ErrorResponse missing.
Cause 2 - same fixture task#5, DescribeTags: expected Tags.member = {'Key': 'owner', 'Value': 'sim2real'}; actual [{'Key': 'aws:owner', 'Value': 'me'}, {'Key': 'owner', 'Value': 'sim2real'}].
Cause 3 - elbv2-create-load-balancer-tag-limit#task#2, CreateLoadBalancer: expected status 400 with Error.Code 'TooManyTags', Error.Message 'The specified resource contains too many tags'; actual status 200, $.ErrorResponse missing (2 steps in cluster).
Cause 4 - elbv2-create-load-balancer-tag-limit#task#3, DescribeLoadBalancers: expected status 400 with Error.Code 'LoadBalancerNotFound', Error.Message "Load balancers '[sim2real-probe-elbv2-l2-7e6dfaa4]' not found"; actual status 200, $.ErrorResponse missing (2 steps in cluster).
Cause 5 - elbv2-anomaly-mitigation-requires-weighted-random-algorithm#task#3, ModifyTargetGroupAttributes: expected status 400 with Error.Code 'InvalidConfigurationRequest', Error.Message 'You cannot enable both anomaly mitigation and least outstanding requests algorithm on a target group'; actual status 200, $.ErrorResponse missing.
Cause 6 - same fixture task#4, DescribeTargetGroupAttributes: Attributes.member[Key="load_balancing.algorithm.type"].Value expected 'round_robin', got 'least_outstanding_requests'; Attributes.member[Key="load_balancing.algorithm.anomaly_mitigation"].Value expected 'off', got 'on'.

## Steps to Reproduce
1. Boot the emulator and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Causes 1-2: replay elasticloadbalancing-add-tags-rejects-reserved-aws-prefix - AddTags with Tag key 'aws:owner' on a load balancer (task#4), then DescribeTags for it (task#5).
3. Causes 3-4: replay elbv2-create-load-balancer-tag-limit - CreateLoadBalancer with a Tags list over the ELBv2 tag limit (task#2), then DescribeLoadBalancers with Names naming that load balancer (task#3).
4. Causes 5-6: replay elbv2-anomaly-mitigation-requires-weighted-random-algorithm - ModifyTargetGroupAttributes setting load_balancing.algorithm.anomaly_mitigation=on with load_balancing.algorithm.type=least_outstanding_requests (task#3), then DescribeTargetGroupAttributes (task#4).
