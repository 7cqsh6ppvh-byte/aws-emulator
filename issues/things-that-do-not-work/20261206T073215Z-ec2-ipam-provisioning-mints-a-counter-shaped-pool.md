Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-ipam-trajwire-provision-cidr-mistakes
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-ipam-trajwire-provision-cidr-mistakes ec2-ipam-trajwire-read-side-mistakes ec2-ipam-trajwire-reference-path-regional-child-pool ec2-ipam-trajwire-vpc-from-top-pool-then-child ec2-ipam-trajwire-teardown-order-mistakes
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|ProvisionIpamPoolCidr|2xx->2xx|$.ProvisionIpamPoolCidrResponse.ipamPoolCidr.ipamPoolCidrId
Issue-Key: ec2|DeleteIpam|2xx->4xx|status
Issue-Commit: 8bf7c153ac51c318416926f03e1110d6adb8cdd6

# ec2 IPAM provisioning mints a counter-shaped pool-CIDR id and refuses a valid DeleteIpam

> _Note: this issue was identified against the code base at commit `8bf7c153ac51c318416926f03e1110d6adb8cdd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ProvisionIpamPoolCidr

## Description
Two net-new causes in the EC2 IPAM slice: the identifiers IPAM mints do not have AWS's shape, and an IPAM that has been emptied cannot be deleted.

Cause 1 of 2: ProvisionIpamPoolCidr returns an ipamPoolCidrId that is a zero-padded sequence counter instead of AWS's random hex-suffixed id.
  AWS: Smithy — ProvisionIpamPoolCidr output IpamPoolCidr (xmlName ipamPoolCidr) member IpamPoolCidrId (target IpamPoolCidrId, xmlName ipamPoolCidrId), documented "The IPAM pool CIDR ID."; the model states no pattern, so the id's shape is recorded behavior only: AWS mints `ipam-pool-cidr-` followed by a randomly generated lowercase-hex suffix, and the recorded fixture asserts the id's SHAPE (expected value is '<shaped-not-asserted>') rather than a literal, so a literal id from one run is not the requirement — the generated form is.
  Emulator: serves ipamPoolCidrId = 'ipam-pool-cidr-' + a zero-padded decimal counter (recorded run: 'ipam-pool-cidr-00000000000000089'), which fails the shape assertion. Hypothesis: the id is minted from the same global monotonic counter the other IPAM ids use; the sibling open issue 20261203T235133Z-ec2-getipampoolallocations-mints-ipam-pool-alloc-ids-in.md reports exactly this generator for ipam-pool-alloc ids (zero-padded suffix instead of AWS's hex suffix of the documented length), so the fix is almost certainly shared.
  Why: a client that parses, indexes, or round-trips IPAM pool CIDR ids sees ids that are sequential and predictable across runs; code and tests that validate the `ipam-pool-cidr-<hex>` form reject the emulator's value, and two independently created CIDRs can collide after a state reset because the counter restarts.
  Fix: the id-minting helper backing ProvisionIpamPoolCidr's state insert (the same generator GetIpamPoolAllocations uses) — emit AWS's random lowercase-hex suffix of AWS's length rather than a zero-padded ordinal.
  Traces: ec2-ipam-trajwire-provision-cidr-mistakes#task#7 (representative), plus ec2-ipam-trajwire-provision-cidr-mistakes#task#10, ec2-ipam-trajwire-provision-cidr-mistakes#task#12, ec2-ipam-trajwire-read-side-mistakes#task#9, ec2-ipam-trajwire-reference-path-regional-child-pool#task#7, ec2-ipam-trajwire-vpc-from-top-pool-then-child#task#12.

Cause 2 of 2: DeleteIpam refuses the delete of an IPAM whose dependents have already been torn down.
  AWS: Smithy — DeleteIpam input {IpamId (required), Cascade, DryRun}, output Ipam; no modeled errors (EC2 query carries its codes out of band). AWS deletes an IPAM once its scopes/pools and their provisioned CIDRs are gone and answers HTTP 200 with the deleted Ipam in the body; this is the recorded behavior the fixture's teardown depends on.
  Emulator: answers HTTP 400. The cluster detail reports only `status: expected 200, got 400`, so the refusal's error code and message were not captured; whatever they are, the delete of a legitimately emptied IPAM must not be refused. Hypothesis: the emulator keeps a stale dependency edge (a deprovisioned pool CIDR or a deleted scope that is still counted) and treats the IPAM as still occupied.
  Why: the whole IPAM teardown sequence dead-ends. A client that creates an IPAM, provisions and deprovisions its CIDRs, deletes its pools and scopes, and then deletes the IPAM — the documented order — can never release the resource, so repeated runs accumulate undeletable IPAMs and any cleanup step that checks its own exit status fails.
  Fix: DeleteIpam's handler/state check — recompute the IPAM's remaining dependents from live state (ignoring deprovisioned CIDRs and deleted scopes/pools) before refusing, and honour Cascade.
  Traces: ec2-ipam-trajwire-teardown-order-mistakes#teardown#19.

Neither cluster is carried by an open issue's replay key (both came back with an empty owned_by). Related but distinct open issues: 20261203T235133Z-ec2-getipampoolallocations-mints-ipam-pool-alloc-ids-in.md (ipam-pool-alloc id format), 20261130T131753Z-ec2-ipam-policy-reads-diverge-policy-arns-carry.md and 20261129T110909Z-ec2-a-deleted-ipam-policy-stays-readable-describeipampolicies.md (IPAM policy reads) — none covers the pool-CIDR id or DeleteIpam.

## Evidence
Cause 1 — fixture ec2-ipam-trajwire-provision-cidr-mistakes, step task#7, ProvisionIpamPoolCidr, HTTP 200 both sides:
  $.ProvisionIpamPoolCidrResponse.ipamPoolCidr.ipamPoolCidrId: value_mismatch — expected '<shaped-not-asserted>' (shape assertion on AWS's id form), got 'ipam-pool-cidr-00000000000000089'
  (cluster divergence_key service=ec2|ProvisionIpamPoolCidr|status=200->200; 6 affected steps across 4 fixtures)

Cause 2 — fixture ec2-ipam-trajwire-teardown-order-mistakes, step teardown#19, DeleteIpam:
  status: expected 200, got 400 (no body keys reported by the cluster)
  (cluster divergence_key service=ec2|DeleteIpam|status=200->400|keys=status)

## Steps to Reproduce
1. git clone the repo and boot the emulator from that checkout.
2. Replay the wire corpus simparity-wire-aws-v1.
3. Cause 1: replay fixture ec2-ipam-trajwire-provision-cidr-mistakes step task#7 (ProvisionIpamPoolCidr on a provisioned pool) and inspect ipamPoolCidr.ipamPoolCidrId — it is `ipam-pool-cidr-` plus a zero-padded ordinal, which fails the id shape assertion. The five other steps under Traces reproduce it.
4. Cause 2: replay fixture ec2-ipam-trajwire-teardown-order-mistakes through step teardown#19 (DeleteIpam after the pools/CIDRs/scopes have been removed) and observe HTTP 400 where AWS answers 200 with the deleted Ipam.
