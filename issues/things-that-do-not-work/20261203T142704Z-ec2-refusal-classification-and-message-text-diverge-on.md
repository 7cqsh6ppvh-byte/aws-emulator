Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-asgeni-traj-attach-device-index-and-limit
Issue-Step: task#12
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-asgeni-traj-attach-device-index-and-limit ec2-asgeni-traj-attach-placement-ids-and-teardown-order ec2-network-interface-ipv4-prefix-delegation ec2-t12-eni-attach-and-private-ip ec2-tgwc-traj-vpc-attachment-to-absent-tgw
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|AttachNetworkInterface|4xx->4xx|$.Response.Errors.Error.Code
Issue-Key: ec2|AttachNetworkInterface|4xx->4xx|$.Response.Errors.Error.Message
Issue-Key: ec2|CreateNetworkInterface|4xx->4xx|$.Response.Errors.Error.Message
Issue-Key: ec2|CreateNetworkInterface|4xx->4xx|$.Response.Errors.Error.Code
Issue-Key: ec2|DetachNetworkInterface|4xx->4xx|$.Response.Errors.Error.Message
Issue-Key: ec2|CreateTransitGatewayVpcAttachment|4xx->4xx|$.Response.Errors.Error.Code
Issue-Key: ec2|CreateTransitGatewayVpcAttachment|4xx->4xx|$.Response.Errors.Error.Message
Issue-Related: 20261120T081949Z-ec2-refusal-fidelity-malformed-vs-nonexistent-id-classes.md
Issue-Commit: 7c29c764de29df06d2f08f51df1506e6892d6c23

# ec2 refusal classification and message text diverge on ENI and transit-gateway attachment validation

> _Note: this issue was identified against the code base at commit `7c29c764de29df06d2f08f51df1506e6892d6c23`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachNetworkInterface

## Description
Five net-new causes, all ec2, all the same fault shape: the emulator refuses the request with the RIGHT HTTP status (400) but picks the wrong error code and/or writes a message that is not AWS's text for that error class, usually because it evaluates its own check before the one AWS evaluates first. All five clusters report owned_by = [] in the replay, so no open issue carries their replay key. Related open issues that do NOT cover these steps: 20261122T230953Z-ec2-request-validation-and-refusal-paths-diverge-wrong.md and 20261127T205235Z-ec2-refusal-classifications-and-messages-diverge-on-identifier.md.

Cause 1 of 5 — AttachNetworkInterface: device-index conflict is reported as an attachment-limit error (fixture ec2-asgeni-traj-attach-device-index-and-limit, step task#4/task#12 cluster).
AWS: EC2 is an ec2Query service and models no operation errors (Smithy: AttachNetworkInterface input requires NetworkInterfaceId/InstanceId/DeviceIndex, errors: []), so the refusal taxonomy is recorded behavior only. The recording shows HTTP 400 with Response.Errors.Error.Code 'InvalidParameterValue' and Message "Instance '<instanceId>' already has an interface attached at device index '<deviceIndex>'." Fixed text: "Instance '" ... "' already has an interface attached at device index '" ... "'."; the variable parts are the instance id and the device index taken from the request. AWS checks that the requested deviceIndex is free on that instance before it considers the per-instance-type interface quota.
Emulator: HTTP 400 with Code 'AttachmentLimitExceeded' and Message 'Interface count 3 exceeds the limit for t3.nano' — it evaluates its interface-count quota first and never reports the occupied device index.
Why: a client attaching a second ENI at an index that is already in use is told it hit an instance-type limit, so it backs off or scales the instance type instead of picking a free device index; code that matches on InvalidParameterValue vs AttachmentLimitExceeded branches the wrong way.
Fix: the AttachNetworkInterface handler's validation ordering — check device-index occupancy against the instance's existing attachments before the per-instance-type interface quota, and emit InvalidParameterValue with the device-index message.
Traces: ec2-asgeni-traj-attach-device-index-and-limit#task#12 (representative); cluster also covers ec2-asgeni-traj-attach-placement-ids-and-teardown-order#task#10 and #task#11.

Cause 2 of 5 — CreateNetworkInterface: wrong message for an IPv4 prefix outside the subnet CIDR (fixture ec2-network-interface-ipv4-prefix-delegation, step task#6).
AWS: recorded behavior only (ec2Query, no modeled errors). Recording: HTTP 400, Code unchanged/matching, Message "The prefix <prefix> is outside of the subnet's cidrBlock." Fixed text: "The prefix " ... " is outside of the subnet's cidrBlock."; the variable part is the Ipv4Prefixes value from the request.
Emulator: HTTP 400 with Message "Value (<prefix>) for parameter ipv4Prefixes is invalid. Prefix does not fall within the subnet's assignable address range <subnet cidr>" — a generic parameter-value template plus the subnet CIDR, which is not AWS's sentence for this error class.
Why: clients and test suites that assert on the refusal text (or parse it to recover the offending prefix) do not match, and the emulator's wording implies a different rule ("assignable address range") than AWS's (the subnet's cidrBlock).
Fix: the CreateNetworkInterface validation path that range-checks Ipv4Prefixes — emit AWS's prefix-outside-cidrBlock sentence.
Traces: ec2-network-interface-ipv4-prefix-delegation#task#6.

Cause 3 of 5 — CreateNetworkInterface: mutually exclusive IP parameters refused with the wrong code and message (fixture ec2-network-interface-ipv4-prefix-delegation, step task#7).
AWS: Smithy models Ipv4Prefixes, Ipv4PrefixCount, PrivateIpAddresses and SecondaryPrivateIpAddressCount as independent optional members of CreateNetworkInterfaceRequest, so the exclusivity rule is enforced only at runtime; errors: [] (recorded behavior only). Recording: HTTP 400, Code 'InvalidParameterValue', Message 'You can specify one and only one secondaryPrivateIpAddressCount or secondaryPrivateIpAddressCount or ipv4Prefixes or ipv4PrefixCount.' — that whole sentence is AWS's fixed text for this error class (it has no request-derived values, including the duplicated member name AWS actually emits).
Emulator: HTTP 400 with Code 'InvalidParameterCombination' and Message 'You cannot specify ipv4Prefixes or ipv4PrefixCount together with privateIpAddresses or secondaryPrivateIpAddressCount'.
Why: the error code is part of the contract — a client retry/branch keyed on InvalidParameterValue sees an unknown InvalidParameterCombination and surfaces an unhandled failure.
Fix: the CreateNetworkInterface request validator for the IP-specification members — classify as InvalidParameterValue and use AWS's sentence.
Traces: ec2-network-interface-ipv4-prefix-delegation#task#7.

Cause 4 of 5 — DetachNetworkInterface: a malformed attachment id is treated as not-found (fixture ec2-t12-eni-attach-and-private-ip, step task#9).
AWS: Smithy: DetachNetworkInterface.AttachmentId targets NetworkInterfaceAttachmentId and is required; errors: [] so classification is recorded behavior only. Recording: HTTP 400, Code 'InvalidNetworkInterfaceAttachmentId.Malformed', Message 'Invalid id: "<attachmentId>"'. Fixed text: 'Invalid id: "' ... '"'; the variable part is the AttachmentId from the request. Syntax validation of the id precedes any state lookup.
Emulator: HTTP 400 with Code 'InvalidAttachmentID.NotFound' and Message "The interface attachment '<attachmentId>' does not exist." — it skips syntax validation and answers from the lookup miss.
Why: a client cannot distinguish "you sent a bad id" from "the attachment is gone"; retry logic that treats NotFound as a benign already-detached condition silently swallows a malformed-id bug.
Fix: the DetachNetworkInterface handler's input validation — validate the attachment-id form before the state lookup and emit the .Malformed code.
Traces: ec2-t12-eni-attach-and-private-ip#task#9.

Cause 5 of 5 — CreateTransitGatewayVpcAttachment: a missing transit gateway is masked by a subnet-set check (fixture ec2-tgwc-traj-vpc-attachment-to-absent-tgw, step task#9).
AWS: Smithy: CreateTransitGatewayVpcAttachment requires TransitGatewayId, VpcId and SubnetIds; errors: [] (recorded behavior only). Recording: HTTP 400, Code 'InvalidTransitGatewayID.NotFound', Message 'Transit Gateway <transitGatewayId> was deleted or does not exist.' Fixed text: 'Transit Gateway ' ... ' was deleted or does not exist.'; the variable part is the TransitGatewayId from the request. Referenced-resource existence is checked before the subnet set is validated.
Emulator: HTTP 400 with Code 'DuplicateSubnetsInSameZone' and Message 'Duplicate Subnets for same AZ'.
Why: a client pointed at a deleted or wrong transit gateway is told its subnet list is wrong, so it edits SubnetIds forever instead of fixing the TGW id; the NotFound code is also what drives create-if-absent flows.
Fix: the CreateTransitGatewayVpcAttachment handler's validation ordering — resolve the transit gateway (and emit InvalidTransitGatewayID.NotFound) before validating the subnet set.
Traces: ec2-tgwc-traj-vpc-attachment-to-absent-tgw#task#9; cluster also covers ec2-tgwc-traj-vpc-attachment-to-absent-tgw#task#10.

## Evidence
Cause 1 — AttachNetworkInterface, ec2-asgeni-traj-attach-device-index-and-limit#task#12: expected 400 / Code 'InvalidParameterValue' / Message "Instance 'i-0202b1efffe940b0a' already has an interface attached at device index '1'."; actual 400 / Code 'AttachmentLimitExceeded' / Message 'Interface count 3 exceeds the limit for t3.nano'. affected_count 3.
Cause 2 — CreateNetworkInterface, ec2-network-interface-ipv4-prefix-delegation#task#6: expected Message "The prefix 10.99.0.0/28 is outside of the subnet's cidrBlock."; actual "Value (10.99.0.0/28) for parameter ipv4Prefixes is invalid. Prefix does not fall within the subnet's assignable address range 10.232.1.0/24" (status 400 both sides).
Cause 3 — CreateNetworkInterface, ec2-network-interface-ipv4-prefix-delegation#task#7: expected Code 'InvalidParameterValue' / Message 'You can specify one and only one secondaryPrivateIpAddressCount or secondaryPrivateIpAddressCount or ipv4Prefixes or ipv4PrefixCount.'; actual Code 'InvalidParameterCombination' / Message 'You cannot specify ipv4Prefixes or ipv4PrefixCount together with privateIpAddresses or secondaryPrivateIpAddressCount'.
Cause 4 — DetachNetworkInterface, ec2-t12-eni-attach-and-private-ip#task#9: expected Code 'InvalidNetworkInterfaceAttachmentId.Malformed' / Message 'Invalid id: "eni-attach-0123456789abcdef0"'; actual Code 'InvalidAttachmentID.NotFound' / Message "The interface attachment 'eni-attach-0123456789abcdef0' does not exist."
Cause 5 — CreateTransitGatewayVpcAttachment, ec2-tgwc-traj-vpc-attachment-to-absent-tgw#task#9: expected Code 'InvalidTransitGatewayID.NotFound' / Message 'Transit Gateway tgw-0a1b2c3d4e5f60718 was deleted or does not exist.'; actual Code 'DuplicateSubnetsInSameZone' / Message 'Duplicate Subnets for same AZ'. affected_count 2.
All five clusters: verdict mismatch, stub_path empty, owned_by empty, service ec2. Recorded ids/instance types above are one run's values and fill the message templates; they are not part of the requirement.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1 (replay_wire_corpus).
2. Cause 1: fixture ec2-asgeni-traj-attach-device-index-and-limit, step task#12 — AttachNetworkInterface at a device index already occupied on the target instance; compare Response.Errors.Error.Code/Message.
3. Cause 2 and 3: fixture ec2-network-interface-ipv4-prefix-delegation, steps task#6 and task#7 — CreateNetworkInterface with an Ipv4Prefixes value outside the subnet CIDR, then with Ipv4Prefixes/Ipv4PrefixCount combined with privateIpAddresses/secondaryPrivateIpAddressCount.
4. Cause 4: fixture ec2-t12-eni-attach-and-private-ip, step task#9 — DetachNetworkInterface with a syntactically invalid AttachmentId.
5. Cause 5: fixture ec2-tgwc-traj-vpc-attachment-to-absent-tgw, step task#9 — CreateTransitGatewayVpcAttachment naming a transit gateway that does not exist (with a subnet list the emulator also dislikes).
