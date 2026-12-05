Issue-Source: trace-sweep-divergence
Issue-Trace: elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions elasticloadbalancing-create-listener-rejects-protocol-on-gateway-load-balancer elasticloadbalancing-create-listener-rejects-unsupported-fixed-response-content-type elbv2-forward-action-weight-boundary elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected elbv2-target-group-stickiness-duration-required elasticloadbalancing-describe-listeners-requires-load-balancer-or-listener-arns elbv2-create-rule-condition-value-format-validation
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elasticloadbalancing|CreateListener|4xx->2xx|$.ErrorResponse
Issue-Key: elasticloadbalancing|CreateListener|4xx->2xx|status
Issue-Key: elasticloadbalancing|DescribeListeners|2xx->2xx|$.DescribeListenersResponse.DescribeListenersResult.Listeners.member
Issue-Key: elasticloadbalancing|DescribeListeners|2xx->2xx|$.DescribeListenersResponse.DescribeListenersResult.Listeners
Issue-Key: elasticloadbalancing|DescribeListeners|4xx->2xx|$.ErrorResponse
Issue-Key: elasticloadbalancing|DescribeListeners|4xx->2xx|status
Issue-Key: elasticloadbalancing|CreateRule|4xx->2xx|$.ErrorResponse
Issue-Key: elasticloadbalancing|CreateRule|4xx->2xx|status
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# elasticloadbalancing: ELBv2 listener and rule requests bypass validation and are accepted with 200

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateListener

## Description
Five net-new causes, all on the elasticloadbalancing (ELBv2) listener/rule surface: requests AWS refuses with a modeled 400 are accepted with 200, the resulting objects are then persisted and leak into Describe* output, and one Describe* operation accepts an input combination AWS refuses outright. Count: 5 causes, all must be closed.

Cause 1 of 5: CreateListener accepts DefaultActions that AWS rejects (two routing actions, a Protocol on a gateway load balancer, an unsupported fixed-response content type).
AWS: CreateListener validates the DefaultActions list before creating anything and refuses an invalid combination with HTTP 400 and an ErrorResponse whose Error.Type is 'Sender'. For two routing action types in one DefaultActions list the code is 'InvalidLoadBalancerAction' and the message is "Action types '<sorted, comma-joined action types from the request>' cannot be specified together" - fixed text "Action types '" ... "' cannot be specified together", the action-type list taken from the request (the recording shows 'fixed-response,forward'). Smithy: CreateListener models InvalidLoadBalancerActionException (awsQueryError code InvalidLoadBalancerAction, httpError 400), InvalidConfigurationRequestException (InvalidConfigurationRequest, 400) and UnsupportedProtocolException (UnsupportedProtocol, 400) exactly for these rejections.
Emulator: answers HTTP 200 with a CreateListenerResponse and no ErrorResponse element at all.
Why: a client that relies on AWS refusing an impossible listener configuration gets a success, so it believes a listener it can never have in AWS exists; error-handling paths for InvalidLoadBalancerAction/UnsupportedProtocol are never exercised and the invalid config is silently carried forward.
Fix: CreateListener's request validation, ahead of listener creation in its handler.
Traces: elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions#task#4 (cluster representative; also covers elasticloadbalancing-create-listener-rejects-protocol-on-gateway-load-balancer#task#4, elasticloadbalancing-create-listener-rejects-unsupported-fixed-response-content-type#task#2, elbv2-forward-action-weight-boundary#task#4, elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected#task#5, elbv2-target-group-stickiness-duration-required#task#4).

Cause 2 of 5: listeners created by those invalid CreateListener calls are persisted and returned by DescribeListeners.
AWS: because the invalid CreateListener call fails, the load balancer still has only the listeners that were created by valid calls, so DescribeListeners returns exactly that set. Smithy: DescribeListeners output Listeners (list of Listener); recorded behavior shows the single valid listener on port 80.
Emulator: DescribeListeners returns the valid listener plus the extra listener(s) the refused request should never have produced (recording shows an additional listener on port 81 with its own ListenerArn).
Why: a client enumerating listeners sees configuration AWS would not have, so idempotency checks, drift detection and 'delete every listener' teardown loops operate on objects that do not exist in AWS.
Fix: the listener state write must be gated on validation succeeding (CreateListener handler/state).
Traces: elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions#task#5 (also elbv2-forward-action-weight-boundary#task#5, elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected#task#6, elbv2-target-group-stickiness-duration-required#task#5).

Cause 3 of 5: an unsupported FixedResponseConfig.ContentType is stored and echoed instead of rejected.
AWS: only the text content types are valid for a fixed-response action, so CreateListener with an image content type fails and the load balancer ends up with no listeners: DescribeListeners returns an empty Listeners element. Smithy: CreateListener models InvalidLoadBalancerActionException for an invalid action configuration; the valid ContentType values are documented prose on FixedResponseActionConfig.ContentType (recorded behavior confirms rejection).
Emulator: DescribeListeners returns a listener whose DefaultActions member carries FixedResponseConfig with the rejected ContentType ('image/png' in the recording) verbatim.
Why: a client reading the listener back believes an unsupported fixed-response content type is configured and serving.
Fix: CreateListener validation of the fixed-response action config, plus the gating in Cause 2.
Traces: elasticloadbalancing-create-listener-rejects-unsupported-fixed-response-content-type#task#3.

Cause 4 of 5: DescribeListeners with neither LoadBalancerArn nor ListenerArns returns 200 instead of refusing.
AWS: DescribeListeners requires one of the two selectors and refuses a call that supplies neither with HTTP 400, Error.Type 'Sender', Error.Code 'ValidationError' and the fixed message 'You must specify either listener ARNs or a load balancer ARN' (no variable parts). Smithy: DescribeListeners input has LoadBalancerArn and ListenerArns both optional, so the either/or rule is enforced at runtime, not by the model; recorded behavior only for the exact wording.
Emulator: answers HTTP 200 with no ErrorResponse (it apparently lists across everything).
Why: a caller with an unset ARN variable silently gets a listing of unrelated listeners instead of an error, so a configuration bug reads as success and may drive action on another load balancer's listeners.
Fix: DescribeListeners input validation in its handler.
Traces: elasticloadbalancing-describe-listeners-requires-load-balancer-or-listener-arns#task#1.

Cause 5 of 5: CreateRule accepts condition values AWS rejects for invalid characters/format.
AWS: CreateRule validates every RuleCondition's value against the allowed character set for that condition field and refuses an invalid one with HTTP 400, Error.Type 'Sender', Error.Code 'ValidationError' and the message "Condition value '<value from the request>' contains a character that is not valid" - fixed text "Condition value '" ... "' contains a character that is not valid", the value copied from the request (the recording shows 'localhost'). Smithy: CreateRule models Conditions as @required RuleConditionList and no condition-value error of its own, so the generic ValidationError is used (recorded behavior for the wording).
Emulator: answers HTTP 200 with no ErrorResponse for every rejected condition value in the fixture (5 distinct condition shapes).
Why: a client building routing rules from user input gets no feedback that a value is malformed, so rules that cannot exist in AWS are reported as created and routing silently differs.
Fix: CreateRule condition validation in its handler.
Traces: elbv2-create-rule-condition-value-format-validation#task#10 (also #task#13, #task#14, #task#17, #task#18).

Note: the open issue 20261023T060746Z-elasticloadbalancing-elbv2-trust-store-revocation-ca-bundle-target.md covers trust-store/CA-bundle actions answering 400 InvalidAction and does not cover any cause above.

## Evidence
Cause 1 - elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions#task#4, CreateListener: expected status 400 with $.ErrorResponse = {'Error': {'Type': 'Sender', 'Code': 'InvalidLoadBalancerAction', 'Message': "Action types 'fixed-response,forward' cannot be specified together"}, 'RequestId': <shaped>}; actual status 200 and $.ErrorResponse missing (None). 6 steps in cluster.
Cause 2 - #task#5, DescribeListeners: expected Listeners.member to be the single port-80 forward listener; actual a list of two listeners (port 80 and port 81). 4 steps in cluster.
Cause 3 - elasticloadbalancing-create-listener-rejects-unsupported-fixed-response-content-type#task#3, DescribeListeners: expected $.DescribeListenersResponse.DescribeListenersResult.Listeners = '' (empty); actual a member with DefaultActions.member.FixedResponseConfig = {'MessageBody': 'x', 'StatusCode': '200', 'ContentType': 'image/png'}.
Cause 4 - elasticloadbalancing-describe-listeners-requires-load-balancer-or-listener-arns#task#1, DescribeListeners: expected status 400 with Error.Code 'ValidationError', Error.Message 'You must specify either listener ARNs or a load balancer ARN'; actual status 200, $.ErrorResponse missing.
Cause 5 - elbv2-create-rule-condition-value-format-validation#task#10, CreateRule: expected status 400 with Error.Code 'ValidationError', Error.Message "Condition value 'localhost' contains a character that is not valid"; actual status 200, $.ErrorResponse missing. 5 steps in cluster.

## Steps to Reproduce
1. Boot the emulator and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1/2: replay elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions - CreateListener with DefaultActions containing both a fixed-response and a forward action (task#4), then DescribeListeners for the load balancer (task#5).
3. Cause 3: replay elasticloadbalancing-create-listener-rejects-unsupported-fixed-response-content-type - CreateListener with FixedResponseConfig.ContentType 'image/png' (task#2), then DescribeListeners (task#3).
4. Cause 4: replay elasticloadbalancing-describe-listeners-requires-load-balancer-or-listener-arns - DescribeListeners with neither LoadBalancerArn nor ListenerArns (task#1).
5. Cause 5: replay elbv2-create-rule-condition-value-format-validation - CreateRule with a host-header condition value containing an invalid character (task#10, and #13/#14/#17/#18).
