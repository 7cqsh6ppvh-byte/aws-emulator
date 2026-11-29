Issue-Source: trace-sweep-divergence
Issue-Trace: elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions
Issue-Step: teardown#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions elasticloadbalancing-create-listener-rejects-protocol-on-gateway-load-balancer elbv2-forward-action-weight-boundary elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected elbv2-target-group-stickiness-duration-required elbv2-alb5xx-traj-target-group-discovery-by-load-balancer
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: elasticloadbalancing|DeleteTargetGroup|2xx->4xx|status
Issue-Key: elasticloadbalancing|CreateListener|2xx->4xx|$.CreateListenerResponse
Issue-Key: elasticloadbalancing|CreateListener|2xx->4xx|status
Issue-Key: elasticloadbalancing|DescribeListeners|2xx->2xx|$.DescribeListenersResponse.DescribeListenersResult.Listeners.member.ListenerArn
Issue-Key: elasticloadbalancing|CreateLoadBalancer|4xx->4xx|$.ErrorResponse.Error.Code
Issue-Key: elasticloadbalancing|CreateLoadBalancer|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: elasticloadbalancing|DescribeLoadBalancers|2xx->2xx|$.DescribeLoadBalancersResponse.DescribeLoadBalancersResult.LoadBalancers.member.DNSName
Issue-Key: elasticloadbalancing|CreateLoadBalancer|2xx->2xx|$.CreateLoadBalancerResponse.CreateLoadBalancerResult.LoadBalancers.member.DNSName
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# elasticloadbalancing: ELBv2 refuses valid requests, misidentifies one error and reports an unusable DNSName

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteTargetGroup

## Description
Five net-new causes on the elasticloadbalancing (ELBv2) surface in which the emulator's answer to a request AWS accepts is wrong: two valid requests are refused with 400, one refusal that AWS does make carries the wrong error identity, and the load balancer's DNSName is served in two forms, neither of them usable. Count: 5 causes, all must be closed.

Cause 1 of 5: DeleteTargetGroup refuses a target group that is no longer referenced.
AWS: DeleteTargetGroup on a target group whose listeners and rules have already been deleted succeeds with HTTP 200 and an empty DeleteTargetGroupResult. Smithy: DeleteTargetGroup models exactly one error, ResourceInUseException (awsQueryError code ResourceInUse, httpError 400), which applies only while a listener or rule still forwards to the group.
Emulator: answers HTTP 400 for the same request at teardown, after the listeners have been deleted, so the target group can never be removed.
Why: teardown and reconciliation loops cannot delete target groups; every run leaks them, and a client retrying on 400 spins. The in-use test is evidently not re-evaluated after the referencing listeners go away (Hypothesis: the reference count or in-use flag is not cleared on listener deletion).
Fix: DeleteTargetGroup's in-use check in its handler, and the state that tracks listener/rule references to a target group.
Traces: elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions#teardown#7 (also elasticloadbalancing-create-listener-rejects-protocol-on-gateway-load-balancer#teardown#8, elbv2-forward-action-weight-boundary#teardown#12, elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected#teardown#12, elbv2-target-group-stickiness-duration-required#teardown#12).

Cause 2 of 5: CreateListener on a gateway load balancer refuses the valid form of the request.
AWS: a listener on a Gateway Load Balancer takes no Protocol and no Port; that request succeeds with HTTP 200 and a CreateListenerResponse whose Listeners member carries the LoadBalancerArn, the new ListenerArn and the forward DefaultActions, with no Protocol/Port members. Smithy: CreateListener input has Protocol and Port both optional (only LoadBalancerArn and DefaultActions are @required), so omitting them is legal.
Emulator: answers HTTP 400 and no CreateListenerResponse at all.
Why: Gateway Load Balancer listeners cannot be created against the emulator, so any client or template that provisions a GWLB fails at a step AWS completes.
Fix: CreateListener's protocol/port handling for the 'gateway' load balancer type in its validation path.
Traces: elasticloadbalancing-create-listener-rejects-protocol-on-gateway-load-balancer#task#5.

Cause 3 of 5: the gateway listener read-back returns a listener other than the one the call created.
AWS: DescribeListeners for the gateway load balancer returns the listener created in the preceding step, so its ListenerArn equals the ARN that call returned (the fixture captures it as {{listener_arn}}).
Emulator: returns a listener whose ListenerArn is unrelated to the create call's result - the create was refused (Cause 2), yet a listener is present under a different ARN.
Why: a client that creates a listener and then reads it back cannot correlate the two; the ARN it holds names nothing and the ARN it reads was never returned to it.
Fix: same component as Cause 2 - CreateListener for gateway load balancers and the listener state it writes; DescribeListeners must return exactly the listeners created.
Traces: elasticloadbalancing-create-listener-rejects-protocol-on-gateway-load-balancer#task#6.

Cause 4 of 5: CreateLoadBalancer rejects a scheme on a gateway load balancer with the wrong error code and message.
AWS: creating a type 'gateway' load balancer with a Scheme is refused with HTTP 400, Error.Type 'Sender', Error.Code 'ValidationError' and the fixed message 'Scheme is not supported for Gateway Load Balancers.' (no variable parts - note the trailing period). Smithy: CreateLoadBalancer models both ValidationError-style generic refusals and InvalidConfigurationRequestException (code InvalidConfigurationRequest) / InvalidSchemeException (code InvalidScheme); the recording shows AWS uses ValidationError with the above text for this case.
Emulator: refuses with the right status but Error.Code 'InvalidConfigurationRequest' and the message "You cannot specify a scheme with a load balancer of type 'gateway'".
Why: clients and SDKs branch on the error code, so a caller catching ValidationError does not catch this, and a caller matching the documented message string never matches.
Fix: the error selection in CreateLoadBalancer's validation for the gateway/scheme rule.
Traces: elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected#task#3.

Cause 5 of 5: LoadBalancer.DNSName is served in two mutually inconsistent, unusable forms.
AWS: Smithy documents LoadBalancer.DNSName as 'The public DNS name of the load balancer' - a resolvable host name with no port, and an emulator must publish a name it actually answers on. CreateLoadBalancer and DescribeLoadBalancers must report the same DNSName for the same load balancer.
Emulator: DescribeLoadBalancers returns an address with a port rather than a DNS name (recording: an IP:port literal), which is not the modeled shape; CreateLoadBalancer instead returns an elb.<region>.amazonaws.com host name that the emulator does not own and cannot serve (the replay flags it host_not_own). Either way the value cannot be used, and the two operations disagree for the same resource.
Why: a client that sends traffic to DNSName either fails to resolve it (the amazonaws.com name) or cannot parse/use it as a host name (the IP:port form); code that compares the DNSName from create with the one from describe sees a mismatch.
Fix: the LoadBalancer serializer/DNSName derivation shared by CreateLoadBalancer and DescribeLoadBalancers - one host name the emulator is reachable on, port-free, identical in both operations.
Traces: elbv2-alb5xx-traj-target-group-discovery-by-load-balancer#task#9 (DescribeLoadBalancers), elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected#task#2 (CreateLoadBalancer).

Note: the open issue 20261023T060746Z-elasticloadbalancing-elbv2-trust-store-revocation-ca-bundle-target.md covers trust-store/CA-bundle/target-health actions answering 400 InvalidAction and covers none of the causes above.

## Evidence
Cause 1 - elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions#teardown#7, DeleteTargetGroup: expected status 200, actual 400 (5 steps in cluster).
Cause 2 - elasticloadbalancing-create-listener-rejects-protocol-on-gateway-load-balancer#task#5, CreateListener: expected status 200 with $.CreateListenerResponse.CreateListenerResult.Listeners.member carrying LoadBalancerArn, ListenerArn and a forward DefaultActions; actual status 400 and $.CreateListenerResponse missing (None).
Cause 3 - same fixture task#6, DescribeListeners: Listeners.member.ListenerArn expected the ARN captured from the create ({{listener_arn}}), actual an unrelated listener ARN (…/gwy/…/a4d5676c818fcb11).
Cause 4 - elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected#task#3, CreateLoadBalancer: Error.Code expected 'ValidationError', got 'InvalidConfigurationRequest'; Error.Message expected 'Scheme is not supported for Gateway Load Balancers.', got "You cannot specify a scheme with a load balancer of type 'gateway'".
Cause 5 - elbv2-alb5xx-traj-target-group-discovery-by-load-balancer#task#9, DescribeLoadBalancers: LoadBalancers.member.DNSName expected a shaped DNS name, got an IP:port literal ('127.0.0.1:45773'); elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected#task#2, CreateLoadBalancer: DNSName flagged host_not_own - got 'sim2real-probe-elbv2-lb-c0a2088d-69f15e7e02d8923f.elb.us-west-2.amazonaws.com', an address the emulator does not serve.

## Steps to Reproduce
1. Boot the emulator and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay elasticloadbalancing-create-listener-default-actions-rejects-two-routing-actions through teardown - delete the listeners, then DeleteTargetGroup on the now-unreferenced target group (teardown#7).
3. Causes 2-3: replay elasticloadbalancing-create-listener-rejects-protocol-on-gateway-load-balancer - CreateListener on a type 'gateway' load balancer with no Protocol and no Port (task#5), then DescribeListeners for that load balancer (task#6).
4. Cause 4: replay elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected - CreateLoadBalancer with Type=gateway and a Scheme (task#3).
5. Cause 5: replay elbv2-alb5xx-traj-target-group-discovery-by-load-balancer#task#9 (DescribeLoadBalancers) and elbv2-gateway-load-balancer-scheme-and-listener-protocol-rejected#task#2 (CreateLoadBalancer) and compare the DNSName values.
