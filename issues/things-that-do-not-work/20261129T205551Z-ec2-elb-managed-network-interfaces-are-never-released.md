Issue-Source: trace-sweep-divergence
Issue-Trace: elbv2-create-load-balancer-tag-limit
Issue-Step: teardown#111
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elbv2-create-load-balancer-tag-limit elbv2-nlb-subnet-mapping-private-ip-outside-subnet-cidr
Issue-Shape-Id: com.amazonaws.elasticloadbalancingv2#ElasticLoadBalancing_v10
Issue-Key: ec2|DescribeNetworkInterfaces|2xx->2xx|$
Issue-Related: 20261103T123451Z-ec2-reads-resolve-resources-outside-the-request-s.md
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# ec2: ELB-managed network interfaces are never released after the load balancer is deleted

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeNetworkInterfaces

## Description
One cause. Count: 1 cause.

Cause 1 of 1: the requester-managed ENIs an ELBv2 load balancer places in its subnets are never detached or deleted, so DescribeNetworkInterfaces keeps reporting them forever.
AWS: an elastic network interface created on a load balancer's behalf (requesterId 'amazon-elb', requesterManaged 'true', interfaceType 'load_balancer', description 'ELB app/<lb-name>/<lb-id>') is released by the service after the load balancer is deleted. A client polling DescribeNetworkInterfaces filtered on that load balancer's interfaces therefore converges on an empty networkInterfaceSet within the poll window, which is what lets the subnets and VPC be deleted next. Recorded behavior only: the EC2 Smithy model states nothing about ELB-managed ENI lifecycle; the recording shows the filtered DescribeNetworkInterfaces returning no items once the load balancer is gone.
Emulator: the same poll never converges - DescribeNetworkInterfaces keeps returning the load_balancer interfaces with status 'in-use' (two of them, one per AZ, in the recording), and the replay's poll is capped at 180s with the set still non-empty.
Why: a client that waits for its load balancer's ENIs to be released before deleting the subnets or the VPC waits forever, then its dependent deletes fail on a dependency violation; every run leaks ENIs, addresses and the subnets they pin. The emulator reports resources as attached and in use after the only thing that could be using them has been deleted.
Fix: the load balancer deletion path must release the ENIs it created, i.e. the ENI records in the emulator's EC2 network-interface state keyed to the deleted load balancer (DeleteLoadBalancer side effects / EC2 network-interface state), so DescribeNetworkInterfaces stops returning them.
Traces: elbv2-create-load-balancer-tag-limit#teardown#111, elbv2-nlb-subnet-mapping-private-ip-outside-subnet-cidr#teardown#111.

Note: the subsequent DeleteSubnet/DeleteVpc 400s in these same teardowns are already owned by the open issue 20261103T123451Z-ec2-refuses-valid-requests-with-400-or-501.md and are not re-filed here.

## Evidence
elbv2-create-load-balancer-tag-limit#teardown#111, ec2 DescribeNetworkInterfaces: poll capped at 180s - expected the filtered networkInterfaceSet to become empty (None), actual it still returns the ELB interfaces, e.g. {'networkInterfaceId': 'eni-…0ff', 'description': 'ELB app/<lb-name>/<lb-id>', 'interfaceType': 'load_balancer', 'requesterId': 'amazon-elb', 'requesterManaged': 'true', 'status': 'in-use', 'subnetId': 'subnet-…0e8'} plus the second-AZ interface. Status 200 both sides; the divergence is the content that never drains. 2 steps in cluster (also elbv2-nlb-subnet-mapping-private-ip-outside-subnet-cidr#teardown#111).

## Steps to Reproduce
1. Boot the emulator and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay elbv2-create-load-balancer-tag-limit (or elbv2-nlb-subnet-mapping-private-ip-outside-subnet-cidr) through teardown: create a VPC, subnets and an application load balancer, then delete the load balancer.
3. Poll ec2 DescribeNetworkInterfaces for the interfaces whose description names that load balancer (teardown#111) - on AWS the set drains and the poll ends; on the emulator it still lists the load_balancer interfaces as in-use when the 180s cap is hit.
