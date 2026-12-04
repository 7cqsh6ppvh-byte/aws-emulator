Issue-Source: trace-sweep-divergence
Issue-Trace: elb-catalog-describe-load-balancer-policies
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elb-catalog-describe-load-balancer-policies
Issue-Shape-Id: com.amazonaws.elasticloadbalancing#ElasticLoadBalancing_v7
Issue-Key: elb|DescribeLoadBalancerPolicies|2xx->2xx|$.DescribeLoadBalancerPoliciesResponse.DescribeLoadBalancerPoliciesResult.PolicyDescriptions.member[*]
Issue-Commit: ffea05324d959c36bd115901fbfa7e8ac541a010

# DescribeLoadBalancerPolicies returns none of the predefined sample policy descriptions

> _Note: this issue was identified against the code base at commit `ffea05324d959c36bd115901fbfa7e8ac541a010`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeLoadBalancerPolicies

## Description
Cause 1 of 1: a DescribeLoadBalancerPolicies request that names no load balancer answers HTTP 200 with an EMPTY PolicyDescriptions list instead of the service's predefined sample-policy catalog.

AWS: Smithy (services/service-com-amazonaws-elasticloadbalancing-elasticloadbalancing-v7/smithy-model/com-amazonaws-elasticloadbalancing-elasticloadbalancing-v7.json), operation DescribeLoadBalancerPolicies -> input DescribeLoadBalancerPoliciesInput{LoadBalancerName: AccessPointName, PolicyNames: PolicyNames}, output DescribeLoadBalancerPoliciesOutput{PolicyDescriptions: list of PolicyDescription{PolicyName, PolicyTypeName, PolicyAttributeDescriptions}}, errors AccessPointNotFoundException (awsQueryError LoadBalancerNotFound, 400) and PolicyNotFoundException (awsQueryError PolicyNotFound, 400). The operation's own documentation states the rule: "If you don't specify a load balancer name, the action returns descriptions of the specified sample policies, or descriptions of all sample policies. The names of the sample policies have the ELBSample- prefix." So a request with no LoadBalancerName and no PolicyNames must describe EVERY sample policy the service predefines: for each one a PolicyDescription whose PolicyName carries the ELBSample- prefix, whose PolicyTypeName is SSLNegotiationPolicyType, and whose PolicyAttributeDescriptions carry the WHOLE attribute set of that policy type -- one entry per SSL/TLS protocol attribute, the Server-Defined-Cipher-Order attribute, and one entry per published cipher suite -- each with AttributeValue "true" or "false" according to whether that sample's configuration enables it. The recorded response is a 200 carrying that catalog: 11 PolicyDescriptions members, the first of them the current SSL negotiation configuration (Protocol-TLSv1 true, Protocol-SSLv3 false, Protocol-TLSv1.1 true, Protocol-TLSv1.2 true, Server-Defined-Cipher-Order true, the ECDHE/AES suites true, DHE-RSA-AES128-SHA / DHE-DSS-AES128-SHA / CAMELLIA128-SHA false, ...). The number of samples, their names and their per-attribute values are AWS's published catalog, not values of one run.

Emulator: the replayed step answers HTTP 200 (status matches) but the response document contains NONE of the descriptions. Every one of the 11 members AWS returns is reported missing by the replay at $.DescribeLoadBalancerPoliciesResponse.DescribeLoadBalancerPoliciesResult.PolicyDescriptions.member[0] through member[10] -- i.e. the whole PolicyDescriptions member list the response should carry is absent, so the operation reports an empty predefined-policy catalog. Hypothesis: either the no-LoadBalancerName branch of the handler is not the branch actually taken for this request (so an empty policy_descriptions list is serialized), or the awsQuery response serializer emits the PolicyDescriptions list without its `member` wrapping so the entries land outside the modelled path; the catalog data itself is present in the checkout and matches the recording attribute-for-attribute, so the defect is in how (or whether) it is reached and serialized, not in its contents.

Why: a client that enumerates the predefined SSL security policies -- the normal way to discover which negotiation configuration to attach to an HTTPS listener with SetLoadBalancerPoliciesOfListener, and what the console and the CLI's `aws elb describe-load-balancer-policies` with no --load-balancer-name do -- sees an account with no sample policies at all. Nothing errors, so the client cannot tell the catalog is missing from the catalog being genuinely empty: it silently has no policy name to attach and no attribute set to compare a custom SSLNegotiationPolicyType against.

Fix: the DescribeLoadBalancerPolicies handler and its response serialization for the no-LoadBalancerName (sample-catalog) path -- the operation's own handler and the awsQuery serializer for the PolicyDescriptions output member. The predefined catalog it must project is already modelled in this service's state module; the handler must return every entry of it (filtered by PolicyNames when the request names any) and the serializer must emit each entry as a PolicyDescriptions `member` element.

Traces: elb-catalog-describe-load-balancer-policies#task#1 (verdict mismatch, expected 200 / actual 200, 11 missing PolicyDescriptions members).

## Evidence
Fixture elb-catalog-describe-load-balancer-policies, step task#1, service elb, operation DescribeLoadBalancerPolicies, verdict mismatch, expected_status 200, actual_status 200.

Expected (recorded AWS response): $.DescribeLoadBalancerPoliciesResponse.DescribeLoadBalancerPoliciesResult.PolicyDescriptions.member[0..10] -- 11 PolicyDescription entries, each with PolicyName (ELBSample- prefix), PolicyTypeName SSLNegotiationPolicyType and a full PolicyAttributeDescriptions set. member[0]'s recorded attribute list, in order: Protocol-TLSv1=true, Protocol-SSLv3=false, Protocol-TLSv1.1=true, Protocol-TLSv1.2=true, Server-Defined-Cipher-Order=true, ECDHE-ECDSA-AES128-GCM-SHA256=true, ECDHE-RSA-AES128-GCM-SHA256=true, ECDHE-ECDSA-AES128-SHA256=true, ECDHE-RSA-AES128-SHA256=true, ECDHE-ECDSA-AES128-SHA=true, ECDHE-RSA-AES128-SHA=true, DHE-RSA-AES128-SHA=false, ECDHE-ECDSA-AES256-GCM-SHA384=true, ECDHE-RSA-AES256-GCM-SHA384=true, ECDHE-ECDSA-AES256-SHA384=true, ECDHE-RSA-AES256-SHA384=true, ECDHE-RSA-AES256-SHA=true, ECDHE-ECDSA-AES256-SHA=true, AES128-GCM-SHA256=true, AES128-SHA256=true, AES128-SHA=true, AES256-GCM-SHA384=true, AES256-SHA256=true, AES256-SHA=true, DHE-DSS-AES128-SHA=false, CAMELLIA128-SHA=false, ...

Actual (emulator): 200, and the replay reports every one of member[0] .. member[10] as 'missing' -- the response carries no PolicyDescriptions entry at all. Replay divergence key: service=elb|DescribeLoadBalancerPolicies|status=200->200|keys=$...PolicyDescriptions.member[0] .. member[10]. No stub_path (the operation is implemented: services/service-com-amazonaws-elasticloadbalancing-elasticloadbalancing-v7/src/ops/describe_load_balancer_policies.rs) and no owned_by, so no filed issue covers it.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Fixture elb-catalog-describe-load-balancer-policies, step task#1: POST an awsQuery DescribeLoadBalancerPolicies to the elb endpoint with NO LoadBalancerName and NO PolicyNames (equivalently `aws elb describe-load-balancer-policies`).
3. Observe HTTP 200 whose DescribeLoadBalancerPoliciesResult carries no PolicyDescriptions member, where AWS returns the 11 ELBSample- SSLNegotiationPolicyType descriptions with their full attribute sets.
4. Compare each $.DescribeLoadBalancerPoliciesResponse.DescribeLoadBalancerPoliciesResult.PolicyDescriptions.member[i] (i=0..10) against the recorded response.
