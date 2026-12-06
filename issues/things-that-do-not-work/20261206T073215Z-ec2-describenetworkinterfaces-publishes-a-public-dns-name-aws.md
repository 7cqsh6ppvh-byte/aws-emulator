Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-sshp-traj-eip-association-needs-an-attached-igw
Issue-Step: task#9
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-sshp-traj-eip-association-needs-an-attached-igw
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|DescribeNetworkInterfaces|2xx->2xx|$.DescribeNetworkInterfacesResponse.networkInterfaceSet.item.association.publicDnsName
Issue-Key: ec2|DescribeNetworkInterfaces|2xx->2xx|$.DescribeNetworkInterfacesResponse.networkInterfaceSet.item.privateIpAddressesSet.item.association.publicDnsName
Issue-Commit: 8bf7c153ac51c318416926f03e1110d6adb8cdd6

# ec2 DescribeNetworkInterfaces publishes a public DNS name AWS leaves empty and drops the per-address association name

> _Note: this issue was identified against the code base at commit `8bf7c153ac51c318416926f03e1110d6adb8cdd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeNetworkInterfaces

## Description
Cause 1 of 1: after an Elastic IP is associated with an ENI, DescribeNetworkInterfaces fills the association's publicDnsName with an emulator-local hostname where AWS returns an empty value, and omits the member entirely from the per-private-address association.
  AWS: Smithy — NetworkInterfaceAssociation.PublicDnsName (target String, xmlName publicDnsName, ec2QueryName PublicDnsName), documented "The public DNS name." The model states no constraint on when it is populated, so the behavior is recorded behavior only: for the recorded EIP-on-ENI association AWS serves publicDnsName as an EMPTY value, both on $.networkInterfaceSet.item.association and on each $.networkInterfaceSet.item.privateIpAddressesSet.item.association — i.e. the element is present and empty, not absent and not a synthesized name. (The value AWS would ever put here is a per-run, account-and-region-specific hostname; the requirement asserted by the recording is emptiness and the member's presence, not any particular name.)
  Emulator: serves a synthesized name on the interface-level association ('ec2-3-0-0-2.us-west-2.compute.localhost' in the recorded run — the EIP rewritten into an `ec2-<dashed-ip>.<region>.compute.` label under the emulator's own `localhost` domain) and omits association.publicDnsName altogether from privateIpAddressesSet.item, where AWS emits it as empty.
  Why: two different wrong answers for one field. A client that treats a non-empty association.publicDnsName as "this interface has a resolvable public hostname" gets a name that resolves nowhere outside the emulator and will try to connect to it; a client that reads the same field off privateIpAddressesSet finds it missing and cannot distinguish "no public DNS" from "field not returned", so per-address association parsing diverges from the interface-level one on the very same response.
  Fix: the DescribeNetworkInterfaces serializer/view that projects an ENI's association (both the interface-level association and the one nested under each privateIpAddressesSet item) — emit publicDnsName as an empty element on both, and stop deriving a hostname from the associated address.
  Traces: ec2-sshp-traj-eip-association-needs-an-attached-igw#task#9, ec2-sshp-traj-eip-association-needs-an-attached-igw#task#11.

This cluster came back with an empty owned_by, so no open issue carries its replay key. Open issues about emulator-local addressing (20261203T013225Z-ec2-2-net-new-causes-the-ipam-resource.md and 20261129T073638Z-ec2-3-net-new-causes-modifyvpntunneloptions-dpd-refusal.md, both on a launched instance's announced address) concern instance addressing, not the ENI association's publicDnsName, and neither mentions the omitted per-address member.

## Evidence
Fixture ec2-sshp-traj-eip-association-needs-an-attached-igw, step task#9, DescribeNetworkInterfaces, HTTP 200 both sides:
  $.DescribeNetworkInterfacesResponse.networkInterfaceSet.item.association.publicDnsName: value_mismatch — expected '' (empty), got 'ec2-3-0-0-2.us-west-2.compute.localhost'
  $.DescribeNetworkInterfacesResponse.networkInterfaceSet.item.privateIpAddressesSet.item.association.publicDnsName: missing — expected '' (empty), got None
  (cluster divergence_key service=ec2|DescribeNetworkInterfaces|status=200->200; also affects step task#11 of the same fixture)

## Steps to Reproduce
1. git clone the repo and boot the emulator from that checkout.
2. Replay the wire corpus simparity-wire-aws-v1.
3. Replay fixture ec2-sshp-traj-eip-association-needs-an-attached-igw to step task#9: create a VPC/subnet with an attached internet gateway, create an ENI, allocate an EIP and AssociateAddress it to the ENI, then call DescribeNetworkInterfaces.
4. Inspect the response: networkInterfaceSet.item.association.publicDnsName carries a synthesized `ec2-<ip>.<region>.compute.localhost` name instead of being empty, and privateIpAddressesSet.item.association has no publicDnsName member at all. Step task#11 repeats it.
