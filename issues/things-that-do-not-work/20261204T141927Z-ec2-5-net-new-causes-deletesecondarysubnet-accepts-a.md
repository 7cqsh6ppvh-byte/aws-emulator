Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.op-contract-delete-secondary-subnet ec2.op-contract-create-secondary-subnet ec2.traffic-mirror-filter-rule-number-out-of-range-rejected ec2.describe-fpga-image-attribute-reflects-load-permissions ec2.op-contract-describeFpgaImages ec2.placement-spread-group-rejects-more-instances-than-one-zone-can-place
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.op-contract-delete-secondary-subnet|_client_error#22|AssertionError|raise AssertionError(f"expected a ClientError, call succeeded with {result!r}")
Issue-Key: ec2.op-contract-create-secondary-subnet|run#20|AssertionError|assert message == (
Issue-Key: ec2.traffic-mirror-filter-rule-number-out-of-range-rejected|run#9|AssertionError|assert message == "RuleNumber is outside the allowed range of 1-32766", message
Issue-Key: ec2.describe-fpga-image-attribute-reflects-load-permissions|run#5|AssertionError|assert catalog, "expected DescribeFpgaImages to list at least one Amazon/Marketplace AFI"
Issue-Key: ec2.op-contract-describeFpgaImages|run#10|AssertionError|raise AssertionError("no public FPGA image (AFI) available in this account/region")
Issue-Key: ec2.placement-spread-group-rejects-more-instances-than-one-zone-can-place|run#34|AssertionError|assert facts.get("id") == control_id, (
Issue-Commit: 68354a84578f139fb0000db85be535d8e353e263

# EC2: 5 net-new causes — DeleteSecondarySubnet accepts a second delete, two refusal messages diverge, owner-scoped DescribeFpgaImages serves no public AFI, and in-guest IMDS reports an empty instance-id

> _Note: this issue was identified against the code base at commit `68354a84578f139fb0000db85be535d8e353e263`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteSecondarySubnet

## Description
Five net-new root causes in the EC2 emulator, found by the behavioral suite and not covered by any open issue the replay report attributes (none of the six checks below is marked ALREADY FILED or OWNED). A fixer must close all five before submitting.

=== Cause 1 of 5: DeleteSecondarySubnet on an already-deleted secondary subnet answers 200 instead of refusing it ===
AWS: recorded behavior only — the Smithy model (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json) declares DeleteSecondarySubnet with a required SecondarySubnetId and a SecondarySubnet output, and models no errors (EC2 is ec2Query, so refusals are not in the model). The recorded behavior is that the subnet record persists in State 'delete-complete' rather than being purged, and a SECOND DeleteSecondarySubnet on that id is refused — error code 'InvalidState', message "The secondary subnet '<SecondarySubnetId>' is not in a modifiable state." (the quoted sentence is fixed text; the only variable part is the SecondarySubnetId taken from the request). It is a refusal, not a NotFound.
Emulator: the second DeleteSecondarySubnet succeeds with HTTP 200 and a full body — SecondarySubnet{State: 'delete-complete', Ipv4CidrBlockAssociations[0].State: 'disassociated', ...} plus a ClientToken — so a dead resource stays mutable forever.
Why: a client that uses a mutation on a deleted id as the proof that the resource is gone (idempotent teardown, reconciliation loops, CloudFormation-style delete retries) reads success and concludes the subnet is still a live, modifiable resource; nothing ever surfaces 'InvalidState', so error-handling branches for a terminal resource are dead code against the emulator.
Fix: the state guard in the DeleteSecondarySubnet handler — services/service-com-amazonaws-ec2-amazonec2/src/ops/delete_secondary_subnet.rs — must reject a subnet already in a terminal delete state with the InvalidState refusal instead of re-serving the record.
Traces: ec2.op-contract-delete-secondary-subnet.

=== Cause 2 of 5: CreateSecondarySubnet's out-of-range-CIDR refusal carries the wrong message text ===
AWS: recorded behavior only — CreateSecondarySubnet (model: required SecondaryNetworkId, Ipv4CidrBlock, AvailabilityZone/AvailabilityZoneId) refuses a CIDR that is not inside the parent secondary network's range with code 'InvalidSecondarySubnet.Range' and message "The CIDR block '<Ipv4CidrBlock>' is not contained within an IPv4 CIDR block in the specified secondary network." — fixed text, with the requested Ipv4CidrBlock as the only variable part.
Emulator: the code is right ('InvalidSecondarySubnet.Range') but the message is re-worded: "The CIDR block '<Ipv4CidrBlock>' is invalid. Secondary subnet CIDR blocks must be within the CIDR block of the secondary network." (observed with the requested CIDR filled in).
Why: the message is part of the refusal contract; callers that log, match on or surface AWS's wording (and tests/docs that quote it) see text AWS never emits, and the two sentences state a different rule ('invalid' vs 'not contained within an IPv4 CIDR block of the network').
Fix: the refusal message built by the CIDR-containment validation in services/service-com-amazonaws-ec2-amazonec2/src/ops/create_secondary_subnet.rs.
Traces: ec2.op-contract-create-secondary-subnet.

=== Cause 3 of 5: CreateTrafficMirrorFilterRule's RuleNumber range refusal carries the wrong message text ===
AWS: recorded behavior only — the model declares CreateTrafficMirrorFilterRule.RuleNumber as a required integer with no range trait, and the documented valid range is 1-32766. A RuleNumber of 0 is refused with code 'InvalidParameterValue' and the message "RuleNumber is outside the allowed range of 1-32766" — the whole message is fixed text (it interpolates no request value).
Emulator: the code is right ('InvalidParameterValue') but the message is "Value (0) for parameter ruleNumber is invalid. Rulenumber must be in range 1..32766" — a different template, in the generic parameter-echo form, with its own spelling ('Rulenumber') and range notation.
Why: same as cause 2 — a client matching or displaying AWS's wording for this refusal never sees it, and the emulator's generic form hides which field AWS actually names.
Fix: the RuleNumber validation message in services/service-com-amazonaws-ec2-amazonec2/src/ops/create_traffic_mirror_filter_rule.rs.
Traces: ec2.traffic-mirror-filter-rule-number-out-of-range-rejected.

=== Cause 4 of 5: owner-scoped DescribeFpgaImages serves no Amazon/Marketplace AFI, and nothing marked Public ===
AWS: the model declares DescribeFpgaImages.Owners (OwnerStringList) and an FpgaImages (fpgaImageSet) output whose items carry Public. Recorded behavior: the account owns no AFI (Owners=["self"] is empty) while the Amazon/Marketplace catalog is NON-empty, and its items are flagged Public=true, so an AFI id can be taken from that catalog and used in a specific-resource FpgaImageIds lookup.
Emulator: DescribeFpgaImages(Owners=["amazon"]) and DescribeFpgaImages(Owners=["aws-marketplace"]) each answer 200 with an EMPTY FpgaImages list, and DescribeFpgaImages(Owners=["amazon","aws-marketplace"]) yields no item with Public set — so the owner-scoped read of the AFI catalog serves nothing usable while Owners=["self"] correctly serves nothing.
Why: any client that enumerates the public AFI catalog (to pick a source image to copy, inspect load permissions, or validate an F1 workflow) gets an empty set and concludes the region has no FPGA images at all; every downstream AFI id lookup is unreachable.
Fix: the owner/Public projection and the seed catalog behind services/service-com-amazonaws-ec2-amazonec2/src/ops/describe_fpga_images.rs — the Owners filter must match amazon/aws-marketplace-owned rows and those rows must carry Public.
Note: the open issue 20261120T081949Z-ec2-instance-type-and-fpga-image-catalog-reads.md records that the AFI rows the emulator does serve are emulator-authored rather than AWS's; it does not carry these two behavioral checks, and the divergence here is that the owner-scoped read returns nothing at all.
Traces: ec2.describe-fpga-image-attribute-reflects-load-permissions (Amazon+Marketplace catalog empty), ec2.op-contract-describeFpgaImages (no candidate with Public).

=== Cause 5 of 5: a running guest's IMDS identity read comes back with an empty instance-id ===
AWS: recorded behavior only — a launched instance's IMDS serves /latest/meta-data/instance-id as that instance's own id (and the placement facts beside it), so a command run in the guest reports the same instance id the control plane returned from RunInstances.
Emulator: the guest answered the read and emitted exactly one well-formed record, but its instance-id field is the empty string '' — the check fails with "the guest that answered for <instance-id> reports instance-id ''; the reading would be about a different machine". The control-plane half of the same check passed (the spread-placement-group over-ceiling launch was refused correctly), so this is specifically the in-guest identity read.
Why: a guest cannot identify itself; every in-guest flow that keys on its own instance id (registering with a service, tagging itself, correlating logs/metrics, or any placement/zone self-check read from IMDS) operates with an empty identity.
Fix: the IMDS metadata the data plane serves to a launched guest (instance identity and placement facts), not the placement validation — the placement refusal in this check is already correct.
Note: the open issue 20261129T203045Z-ec2-imds-does-not-serve-latest-meta-data.md is in the same area but does not carry this check.
Traces: ec2.placement-spread-group-rejects-more-instances-than-one-zone-can-place.

## Evidence
All six checks are listed under '### ec2' in the behavioral replay report; none is marked ALREADY FILED or OWNED.

Cause 1 — ec2.op-contract-delete-secondary-subnet [mismatch]: expected a ClientError (code 'InvalidState', message "The secondary subnet '<id>' is not in a modifiable state.") on the second DeleteSecondarySubnet; got HTTP 200 with {'SecondarySubnet': {'SecondarySubnetId': <id>, 'State': 'delete-complete', 'Ipv4CidrBlockAssociations': [{'State': 'disassociated', ...}], ...}, 'ClientToken': ...} (ids/tokens/timestamps in the recording are per-run values, not part of the requirement).

Cause 2 — ec2.op-contract-create-secondary-subnet [mismatch]: code matched 'InvalidSecondarySubnet.Range'; message expected "The CIDR block '<cidr>' is not contained within an IPv4 CIDR block in the specified secondary network.", got "The CIDR block '<cidr>' is invalid. Secondary subnet CIDR blocks must be within the CIDR block of the secondary network."

Cause 3 — ec2.traffic-mirror-filter-rule-number-out-of-range-rejected [mismatch]: CreateTrafficMirrorFilterRule(RuleNumber=0) — code matched 'InvalidParameterValue'; message expected "RuleNumber is outside the allowed range of 1-32766", got "Value (0) for parameter ruleNumber is invalid. Rulenumber must be in range 1..32766".

Cause 4 — ec2.describe-fpga-image-attribute-reflects-load-permissions [mismatch]: AssertionError "expected DescribeFpgaImages to list at least one Amazon/Marketplace AFI" after Owners=["amazon"] + Owners=["aws-marketplace"] both returned empty lists (Owners=["self"] correctly returned []). ec2.op-contract-describeFpgaImages [mismatch]: AssertionError "no public FPGA image (AFI) available in this account/region" — Owners=["amazon","aws-marketplace"] produced no item with Public truthy.

Cause 5 — ec2.placement-spread-group-rejects-more-instances-than-one-zone-can-place [mismatch]: AssertionError "the guest that answered for <instance-id> reports instance-id ''; the reading would be about a different machine" — one IMDS record was returned by the guest, with an empty id field.

## Steps to Reproduce
Cause 1: CreateSecondaryNetwork(Ipv4CidrBlock=10.96.0.0/16, NetworkType=rdma) -> CreateSecondarySubnet in it -> wait for State 'create-complete' -> DeleteSecondarySubnet and wait for State 'delete-complete' -> call DeleteSecondarySubnet again on the same SecondarySubnetId: expect code 'InvalidState' with "The secondary subnet '<id>' is not in a modifiable state."; the emulator answers 200 with the subnet record.
Cause 2: with a secondary network on 100.65.0.0/24, call CreateSecondarySubnet(SecondaryNetworkId=<id>, Ipv4CidrBlock=10.0.0.0/28, AvailabilityZone=<az>) and compare the refusal message against AWS's.
Cause 3: CreateTrafficMirrorFilter, then CreateTrafficMirrorFilterRule(TrafficMirrorFilterId=<id>, RuleNumber=0, TrafficDirection=ingress, RuleAction=accept, DestinationCidrBlock=10.0.0.0/24, SourceCidrBlock=10.0.1.0/24) and compare the message.
Cause 4: DescribeFpgaImages(Owners=["amazon"]), DescribeFpgaImages(Owners=["aws-marketplace"]) and DescribeFpgaImages(Owners=["amazon","aws-marketplace"]): each returns an empty FpgaImages list / no item with Public=true, where AWS serves a non-empty public catalog whose ids resolve through FpgaImageIds.
Cause 5: launch an instance, wait for 'running', then read /latest/meta-data/instance-id (and placement/availability-zone, placement/group-name) from IMDS inside the guest: the instance-id comes back empty instead of the launched instance's id.
