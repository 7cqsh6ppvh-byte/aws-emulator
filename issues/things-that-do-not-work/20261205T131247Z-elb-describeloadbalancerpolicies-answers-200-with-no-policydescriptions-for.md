Issue-Source: trace-sweep-divergence
Issue-Trace: elb-catalog-describe-load-balancer-policies
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elb-catalog-describe-load-balancer-policies
Issue-Shape-Id: com.amazonaws.elasticloadbalancing#ElasticLoadBalancing_v7
Issue-Key: elb|DescribeLoadBalancerPolicies|2xx->2xx|$.DescribeLoadBalancerPoliciesResponse.DescribeLoadBalancerPoliciesResult.PolicyDescriptions.member[*]
Issue-Commit: 4d97da6ee8f91223680f966b51ec923ea0fdfc83

# elb: DescribeLoadBalancerPolicies answers 200 with no PolicyDescriptions for the sample-policy catalog

> _Note: this issue was identified against the code base at commit `4d97da6ee8f91223680f966b51ec923ea0fdfc83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeLoadBalancerPolicies

## Description
Cause 1 of 1: a DescribeLoadBalancerPolicies request that names no load balancer (the sample-policy catalog read) comes back HTTP 200 with a PolicyDescriptions list that carries no members at all, instead of one PolicyDescription per predefined sample policy.

AWS: Smithy model com.amazonaws.elasticloadbalancing#DescribeLoadBalancerPolicies — input DescribeLoadBalancerPoliciesInput{LoadBalancerName: AccessPointName, PolicyNames: PolicyNames}, output DescribeLoadBalancerPoliciesOutput{PolicyDescriptions: PolicyDescriptions}, errors AccessPointNotFoundException (awsQueryError LoadBalancerNotFound, HTTP 400) and PolicyNotFoundException (awsQueryError PolicyNotFound, HTTP 400). Its documentation states the rule exactly: "If you don't specify a load balancer name, the action returns descriptions of the specified sample policies, or descriptions of all sample policies. The names of the sample policies have the ELBSample- prefix." So a request with no LoadBalancerName and no PolicyNames is a success (200) whose body describes EVERY sample policy the service predefines, each of the SSLNegotiationPolicyType and each carrying the WHOLE attribute set of that policy type — the protocol attributes, the Server-Defined-Cipher-Order attribute and one attribute per published cipher suite — valued "true" or "false" per that sample's configuration. The recorded response for this step is such a 200 and carries eleven PolicyDescriptions entries under the awsQuery list wrapper DescribeLoadBalancerPoliciesResponse/DescribeLoadBalancerPoliciesResult/PolicyDescriptions/member; the first of them is the current configuration (Protocol-TLSv1/TLSv1.1/TLSv1.2 and Server-Defined-Cipher-Order "true", Protocol-SSLv3 and the DHE/CAMELLIA/RC4/3DES suites "false", the ECDHE and AES suites "true"). The attribute NAMES, their published order, the policy type name and the ELBSample- names are the fixed part of the requirement; which samples exist and which suites each enables is what the published predefined-SSL-policy table states, not a value of this one recording.

Emulator: the step is answered 200 — so the request is routed, accepted and serialized as a success — but every expected member is absent: the replay reports $.DescribeLoadBalancerPoliciesResponse.DescribeLoadBalancerPoliciesResult.PolicyDescriptions.member[0] through member[10] all "missing", i.e. the served body exposes no PolicyDescriptions member at any index. The catalog answer is therefore an empty success, not a described policy set.

Hypothesis: the handler's no-LoadBalancerName branch does hold a catalog (services/service-com-amazonaws-elasticloadbalancing-elasticloadbalancing-v7/src/state/sample_policies.rs declares SAMPLE_POLICIES with eleven ELBSample- entries, and ops/describe_load_balancer_policies.rs maps them through describe_sample), so the loss is either that this request does not reach that branch at run time (it is answered from a load-balancer policy set that is empty instead) or that the PolicyDescriptions list is emitted without the awsQuery `member` wrapper the recorded response uses, leaving every member path unpopulated. Either way the served body carries no described sample policy.

Why: a client that enumerates the predefined SSL negotiation policies — to pick a security policy name before CreateLoadBalancerPolicy/SetLoadBalancerPoliciesOfListener, or to render the available policies in a console/IaC provider — sees zero policies and cannot distinguish "no such configuration exists" from "this call did not describe anything". Because the call succeeds, the client has no error to retry or report: it proceeds with an empty choice set, and any code that selects a policy by name from the catalog (or asserts the attribute set of SSLNegotiationPolicyType) fails downstream rather than here.

Fix: the DescribeLoadBalancerPolicies handler and its response serialization for this service — the no-LoadBalancerName (sample-policy) answer path and the awsQuery list serialization of PolicyDescriptions/member — so that a request naming no load balancer describes the predefined ELBSample- policies (all of them when PolicyNames is empty, the named subset otherwise, PolicyNotFound for a name outside the catalog) and each description carries the full attribute set of SSLNegotiationPolicyType.

Traces: fixture elb-catalog-describe-load-balancer-policies, step task#1 (expected 200 / actual 200, body members 0..10 missing). Component files: services/service-com-amazonaws-elasticloadbalancing-elasticloadbalancing-v7/src/ops/describe_load_balancer_policies.rs lines 168-197 (sample branch) and src/state/sample_policies.rs lines 243-343 (the catalog).

## Evidence
Replay cluster divergence_key service=elb|DescribeLoadBalancerPolicies|status=200->200, verdict mismatch, affected_count 1 (elb-catalog-describe-load-balancer-policies#task#1).

Expected (recorded AWS response): HTTP 200, DescribeLoadBalancerPoliciesResponse.DescribeLoadBalancerPoliciesResult.PolicyDescriptions.member[0..10] — eleven PolicyDescription entries of PolicyTypeName SSLNegotiationPolicyType with ELBSample- names, each with a full PolicyAttributeDescriptions set; member[0] for example carries {Protocol-TLSv1: true, Protocol-SSLv3: false, Protocol-TLSv1.1: true, Protocol-TLSv1.2: true, Server-Defined-Cipher-Order: true, ECDHE-ECDSA-AES128-GCM-SHA256: true, ECDHE-RSA-AES128-GCM-SHA256: true, ..., DHE-RSA-AES128-SHA: false, ...}.

Actual (emulator): HTTP 200 with no PolicyDescriptions member present — the replay reports all eleven expected paths ($...PolicyDescriptions.member[0] .. member[10]) as "missing". No error code and no error message are involved: the status matches and only the body diverges.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture elb-catalog-describe-load-balancer-policies, step task#1.
2. Equivalently, send the Classic ELB (awsQuery) request Action=DescribeLoadBalancerPolicies&Version=2012-06-01 with NO LoadBalancerName and NO PolicyNames entries, signed for any region.
3. Observe HTTP 200 whose DescribeLoadBalancerPoliciesResult/PolicyDescriptions contains no member elements.
4. AWS answers 200 with one PolicyDescriptions member per predefined ELBSample- sample policy (eleven in the recording), each of PolicyTypeName SSLNegotiationPolicyType and each carrying the policy type's whole attribute set (protocol attributes, Server-Defined-Cipher-Order, one per published cipher suite) valued true/false per that sample's configuration.
