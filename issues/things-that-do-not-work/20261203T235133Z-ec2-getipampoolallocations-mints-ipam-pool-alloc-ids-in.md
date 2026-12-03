Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-ipam-trajwire-read-side-mistakes
Issue-Step: task#11
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-ipam-trajwire-read-side-mistakes ec2-ipam-trajwire-reference-path-regional-child-pool ec2-ipam-trajwire-teardown-order-mistakes
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|GetIpamPoolAllocations|2xx->2xx|$.GetIpamPoolAllocationsResponse.ipamPoolAllocationSet.item.allocationId
Issue-Key: ec2|GetIpamPoolAllocations|2xx->2xx|$.GetIpamPoolAllocationsResponse.ipamPoolAllocationSet.item.ipamPoolAllocationId
Issue-Commit: 459547414e49ac0fa5a9a9900c9e341fe31d55d5

# EC2 GetIpamPoolAllocations mints ipam-pool-alloc ids in the wrong format: a zero-padded 32-character suffix instead of AWS's 33-character hex suffix

> _Note: this issue was identified against the code base at commit `459547414e49ac0fa5a9a9900c9e341fe31d55d5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetIpamPoolAllocations

## Description
One net-new cluster. GetIpamPoolAllocations answers 200 with the right allocation set, but the allocation identifier it mints does not have AWS's IPAM-pool-allocation id format, and the same wrong value is echoed in both id members of the row.

=== Cause 1 of 1: the minted ipamPoolAllocationId/allocationId suffix is one character short and is a zero-padded counter rather than hex entropy ===
AWS: recorded behavior only — the model (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json, IpamPoolAllocation.IpamPoolAllocationId -> IpamPoolAllocationId, xmlName ipamPoolAllocationId, "The ID of an allocation") constrains neither length nor pattern, so the requirement comes from the recording: AWS returns the prefix 'ipam-pool-alloc-' followed by a 33-character lowercase hex suffix (the recorded response shows ipam-pool-alloc- plus 33 hex characters), and the same value appears in the response's allocationId member. The *value* of the suffix is per-run entropy and is NOT a requirement — only the prefix and the 33-character hex width are.
Emulator: it serves 'ipam-pool-alloc-' followed by a 32-character suffix that is a zero-padded sequence counter (14 leading '0' characters followed by the counter's hex digits), i.e. one character shorter than AWS's id and not drawn from the hex entropy space.
Why: a client that validates or stores IPAM allocation ids against the documented id shape — length-bounded columns, a regex on 'ipam-pool-alloc-[0-9a-f]{33}', or a parser that splits the fixed-width suffix — rejects or truncates every id this emulator mints, so an allocation that GetIpamPoolAllocations reports cannot be round-tripped into ReleaseIpamPoolAllocation by such a client. The zero-padded counter additionally makes ids guessable and collides with the shape of other emulator-minted resource ids.
Fix: the IPAM pool-allocation id minting in the allocation state/id-generation helper used by services/service-com-amazonaws-ec2-amazonec2/src/ops/get_ipam_pool_allocations.rs and the allocate path that creates the record — emit a 33-character hex suffix, not a 32-character zero-padded counter.
Traces: ec2-ipam-trajwire-read-side-mistakes#task#11 (cluster also covers ec2-ipam-trajwire-reference-path-regional-child-pool#task#9, ec2-ipam-trajwire-reference-path-regional-child-pool#task#11 and ec2-ipam-trajwire-teardown-order-mistakes#task#12).

The open stub issue 20261103T071133Z-ec2-getipampoolallocations-stub.md names this operation but describes it as an unimplemented 501 scaffold; the operation now answers 200 and that issue carries no replay key for this step, so it does not cover this divergence.

## Evidence
Cluster verdict: mismatch, service ec2, operation GetIpamPoolAllocations, expected_status 200, actual_status 200, affected_count 4.

  $.GetIpamPoolAllocationsResponse.ipamPoolAllocationSet.item.allocationId: value_mismatch — expected a 'ipam-pool-alloc-' + 33-hex-character id (recorded sample 'ipam-pool-alloc-0770c981837e54e8aa217f8616ff184a5', 33 characters after the prefix), got 'ipam-pool-alloc-00000000000000e8e680b683ce60fab0' (32 characters after the prefix, 14 of them leading zeros)
  $.GetIpamPoolAllocationsResponse.ipamPoolAllocationSet.item.ipamPoolAllocationId: value_mismatch — same expected/actual pair

Fixed text of the requirement: the literal prefix 'ipam-pool-alloc-' and a 33-character lowercase-hex suffix. Variable part: the suffix characters themselves, which are per-run entropy and must not be compared literally against the recording.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the corpus trace set simparity-wire-aws-v1 (replay_wire_corpus); the cluster appears as an ec2 GetIpamPoolAllocations mismatch at 200->200 on ec2-ipam-trajwire-read-side-mistakes#task#11.
2. Create an IPAM, a scope and a pool, provision a CIDR and allocate from it (AllocateIpamPoolCidr), then call GetIpamPoolAllocations for that pool.
3. Inspect ipamPoolAllocationSet[].ipamPoolAllocationId (and the allocationId member serialized alongside it): the suffix after 'ipam-pool-alloc-' is 32 characters long and begins with a run of zeros that increments per allocation, whereas AWS returns a 33-character hex suffix. Match on format/width, not on the recorded suffix value.
