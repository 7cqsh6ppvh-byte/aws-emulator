Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 4f00f7a8b53bea0e136c169785b5ff247fd2e643

# A public HCX VLAN block out of the VPC's PRIMARY CIDR is accepted, although InitialVlans$hcx requires it be a secondary CIDR block

_Filed: 2026-11-30T18:20:43Z_
_Operation: CreateEnvironment | Class: validation_

> _Note: this issue was identified against the code base at commit `4f00f7a8b53bea0e136c169785b5ff247fd2e643`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`InitialVlans$hcx` states a three-bullet list of requirements a *public* HCX VLAN subnet must meet. `CreateEnvironment` enforces the first bullet's netmask rule (`PUBLIC_VLAN_PREFIX_LEN`) and the sibling `hcxNetworkAclId` rule, but silently accepts a public HCX VLAN whose CIDR block lies inside the VPC's PRIMARY CIDR block — which the second bullet forbids: the block "must be added to the VPC as a secondary CIDR block".

The handler's own module doc dismisses that bullet on a premise its own code contradicts. create_environment.rs:40-44 claims the remaining bullets "name no member of this request, so this operation has nothing to decide them from and refuses nothing for them". But this requirement names exactly two members the request carries, `vpcId` and `initialVlans.hcx.cidr`, and the handler ALREADY decides that very block's VPC membership from those two members: `vlan_placement_failures` resolves the VPC in the account's own EC2 store and tests every planned VLAN block against `vpc_ipv4_blocks(vpc)`, a helper that reads the VPC's primary block (`vpc.cidr_block`) and its association set (`cidr_block_association_set`) — i.e. it already has both halves of the primary/secondary distinction in hand and then merges them into one list, discarding exactly the distinction this bullet turns on.

The EC2 store the helper reads keeps that distinction: `insert_vpc` stores the primary block in `vpc.cidr_block` and seeds `cidr_block_association_set` with it, so a *secondary* block is an association whose `cidr_block` differs from `vpc.cidr_block` — which is how the EVS test suite itself registers one.

So a request that asks for a public HCX VLAN carved out of the VPC's primary range is answered HTTP 200 and the VLAN subnet is provisioned, where the documented requirement is unmet. The other two bullets of that same list (allocation from the public IPAM pool, two Elastic IP addresses from that pool) really do name no member of the request and are not at issue here.

## Evidence

Smithy (`smithy_query(query="doc", shape="InitialVlans", member="hcx")`):
  "If you plan to use a public HCX VLAN subnet, the following requirements must be met: Must have a /28 netmask and be allocated from the IPAM public pool. … **The HCX public VLAN CIDR block must be added to the VPC as a secondary CIDR block.** … Must have at least two Elastic IP addresses to be allocated from the public IPAM pool for HCX components."

The handler's premise — services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/ops/create_environment.rs:40-44:
  "//!    The other requirements
   //!    of that same list (the block allocated from the account's public IPAM pool, added
   //!    to the VPC as a secondary CIDR block, and two Elastic IP addresses allocated from
   //!    that pool) name no member of this request, so this operation has nothing to
   //!    decide them from and refuses nothing for them."

The crate's own code contradicting that premise — services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/state/ec2_resources.rs:1231-1244:
  "/// The IPv4 CIDR blocks associated with one VPC: its primary block and every block a
   /// later association added …
   fn vpc_ipv4_blocks(vpc: &ec2_types::Vpc) -> Vec<String> {
       let mut blocks: Vec<String> = vpc.cidr_block.clone().into_iter().collect();
       for association in vpc.cidr_block_association_set.iter().flatten() { … }"
and ec2_resources.rs:1274-1284, which is where the HCX block is judged from `vpcId` + its own CIDR:
  "let vpc_blocks = vpc_ipv4_blocks(vpc);
   …
       if !vpc_blocks
           .iter()
           .any(|block| ec2::ipv4_cidr_block_contains(block, &canonical))"

The distinction is available in the EC2 store this helper reads — services/service-com-amazonaws-ec2-amazonec2/src/state/vpcs_and_security_groups.rs:320-329:
  "// \"Information about the IPv4 CIDR blocks associated with the VPC\" (`Vpc`):
   // the primary block is one of them, so it appears in both members.
   cidr_block_association_set: Some(vec![VpcCidrBlockAssociation { … cidr_block: Some(cidr_block.to_string()) … }]),"
and the EVS suite's own reading of it — tests/all/create_environment_network_membership.rs:48-50:
  "/// `secondary_cidrs` are blocks ASSOCIATED with the VPC after creation, which are part of
   /// the address space a subnet of it may come out of"

The partial enforcement of the same bullet list — create_environment.rs:1148-1151:
  "/// The one prefix length a VLAN subnet Amazon EVS provisions PUBLIC may carry: \"If you
   /// plan to use a public HCX VLAN subnet, the following requirements must be met: Must
   /// have a /28 netmask\" (`InitialVlans$hcx` doc).
   const PUBLIC_VLAN_PREFIX_LEN: u8 = 28;"

Test coverage proving the gap is live: tests/all/public_vlan_netmask.rs:46-50 puts the public HCX block in the test VPC's PRIMARY range —
  "/// The first address of the block every row gives the HCX VLAN: its own `/24` of the
   /// test VPC's `10.0.0.0/16` …
   const HCX_BLOCK_BASE: &str = \"10.0.14.0\";"
and its `public: true, prefix_len: 28` rows are asserted ACCEPTED (the suite's stated subject is "the netmask a VLAN subnet Amazon EVS provisions PUBLIC has to carry" — public_vlan_netmask.rs:3-13 — so it pins the netmask rule only and states no reason for admitting a primary-block public HCX VLAN). tests/all/create_environment_network_membership.rs:256-258 is the only row that associates a secondary block, and it does so for the non-public case.

## Steps to Reproduce

1. Write a VPC into the account's EC2 store with primary CIDR 10.0.0.0/16 and NO secondary CIDR association (as tests/all/create_environment_network_membership.rs `register_vpc(engine, "10.0.0.0/16", &[])` does), plus a service access subnet of that VPC and a network ACL of it.
2. POST / with X-Amz-Target: AmazonElasticVMwareService.CreateEnvironment, naming that vpcId and serviceAccessSubnetId, vcfVersion VCF-5.2.2, termsAccepted true, and initialVlans whose `isHcxPublic` is true, `hcxNetworkAclId` is the registered ACL, and `hcx.cidr` is 10.0.14.0/28 — a /28 carved out of the VPC's PRIMARY block and overlapping nothing.
3. Observe HTTP 200: the environment is created and ListEnvironmentVlans reports the `hcx` VLAN with `isPublic: true` and `cidr: 10.0.14.0/28`, provisioned out of the primary CIDR.
4. Expected per `InitialVlans$hcx` ("The HCX public VLAN CIDR block must be added to the VPC as a secondary CIDR block"): the request is refused with the operation's aggregated ValidationException, with a `fieldList` entry naming `initialVlans.hcx`, and nothing is created — exactly as the sibling /28 and `hcxNetworkAclId` refusals of the same bullet list behave.
5. Contrast: associate 10.0.14.0/24 with the VPC as a secondary CIDR block first (as `register_vpc(..., &["10.7.0.0/16"])` does) and the same request must be accepted.
