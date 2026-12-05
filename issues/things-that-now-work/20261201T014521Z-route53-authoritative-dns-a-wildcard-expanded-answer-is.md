Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: route53.route53-wildcard-expansion-rejected-for-other-types-and-the-apex
Issue-Shape-Id: com.amazonaws.route53#AWSDnsV20130401
Issue-Key: route53.route53-wildcard-expansion-rejected-for-other-types-and-the-apex|run#7|AssertionError|assert ttls == {_WILD_TTL}, f"wildcard answer TTLs for {asked} were {ttls!r}, expected {_WILD_TTL}"
Issue-Commit: 420350f825c98dc2b3ede9e89f2eda74a3dff373

# route53 authoritative DNS: a wildcard-expanded answer is served with a hard-coded TTL of 60 instead of the wildcard record set's own TTL

> _Note: this issue was identified against the code base at commit `420350f825c98dc2b3ede9e89f2eda74a3dff373`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ChangeResourceRecordSets

## Description
Cause 1 of 1: when the zone's name server expands a leftmost-label wildcard record set for a name no record set names, the A records it returns carry a TTL that is not the wildcard record set's stored TTL — a fixed 60 is served instead.

This is a NET-NEW cause, not a re-file. The open issue 20261129T052816Z-route53-authoritative-dns-answer-synthesis-10-causes-failover.md lists this check under its Cause 10 ("wildcard expansion is not implemented in the authoritative answer path") and its Cause 9 ("the chosen TTL is not served on the answer"), but both were recorded as the check exhausting its budget without the wildcard-covered query ever being answered, and that issue carries this check's replay key only in its old form (`_poll#7|Timeout|last = probe()`). The wire now DOES expand the wildcard: the reply is authoritative (aa=1), the owner name is the queried name, and the rdata is the wildcard's values — only the TTL diverges, on a new assertion (`run#356|AssertionError`). The replay suite accordingly reports this check as unowned.

AWS: Smithy com.amazonaws.route53#ResourceRecordSet$TTL — "The resource record cache time to live (TTL), in seconds." The TTL a client sets on a record set is the TTL Route 53's name servers put on every answer synthesized from that record set, including an answer produced by leftmost-label wildcard expansion (ResourceRecordSet$Name documents `*.example.com` replacing an entire leftmost label). AWS does not substitute a TTL of its own for a non-alias record set; the 60-second figure in the TTL documentation is a RECOMMENDATION for health-check-associated and ELB-alias-sibling record sets, never a value the server imposes. So an A query for a covered name must come back RCODE 0, aa=1, one answer per wildcard value, owner = the queried name, TTL = the wildcard record set's TTL as written.

Emulator: every A record in the wildcard-expanded answer is served with TTL 60, whatever TTL the wildcard record set was created with. With `*.<zone>` created at TTL 300, a query for `nx-<rand>.<zone>` is answered with the right two values under the right owner name, but the TTL set observed is {60}, not {300}. The same 60 is served for a multi-label covered name (`deeper.fixed.<zone>`). The fixed text here is the record set's TTL being replaced by a constant; 300 and 60 are this run's values — the requirement is "the TTL stored on the matched record set", for any TTL a client sets.

Why: a resolver caches the wildcard-covered name for the wrong interval. A client that sets a long TTL on a catch-all/per-tenant wildcard gets its entire wildcard namespace re-queried every 60 s (the emulator's answer expires 5x too early at TTL 300, and far worse at the TTL maximum), so cache-hit and query-volume behavior cannot be reproduced; conversely a client that deliberately sets a SHORT TTL (<60) to make a change propagate fast is served a LONGER one, and its change appears to take effect late. TTL is part of the record set's contract, so the answer is wrong even though the rdata is right.

Fix: the wildcard-expansion branch of the authoritative answer path in the route53 DNS listener — when an exact name match is absent and a leftmost-label wildcard record set is matched, the answer serializer must copy the TTL from the MATCHED record set onto every RR it emits (and rewrite only the owner name to the queried name), rather than falling back to a default/constant TTL. The same stored-TTL propagation applies to the multi-label covered-name case.

Traces: route53.route53-wildcard-expansion-rejected-for-other-types-and-the-apex

## Evidence
Replay output, verbatim:

[mismatch] route53.route53-wildcard-expansion-rejected-for-other-types-and-the-apex
  File "check_route53_route53_wildcard_expansion_rejected_for_other_types_and_the_apex.py", line 356, in run
    assert ttls == {_WILD_TTL}, f"wildcard answer TTLs for {asked} were {ttls!r}, expected {_WILD_TTL}"
  AssertionError: wildcard answer TTLs for nx-a10f523c.sim2real-r53dns6d649ca90d3d.example.test. were {60}, expected 300

Check setup (from the replayed check): `_WILD_TTL = 300`; the zone is created, then ChangeResourceRecordSets CREATEs `*.<zone>` as an A record set with TTL 300 and values ['192.0.2.10', '192.0.2.11'], plus `fixed.<zone>` A TTL 300 -> '192.0.2.20'. The covered name queried is `nx-<8 hex>.<zone>`.

Assertions that PASSED before the TTL one, i.e. what the emulator got right:
  - reply['aa'] is true (authoritative answer bit set, RCODE 0)
  - the answer's owner names are exactly the QUERIED name, not `*.<zone>`
  - the rdata is the wildcard's values (the answer predicate `_is_answer(_FIRST, asked)` was satisfied)

So the only divergence is the TTL field: expected the matched record set's TTL (300 in this run), served the constant 60. Hostnames, the random `nx-` label and the zone name are per-run values; the requirement is that the served TTL equal whatever TTL the wildcard record set carries.

## Steps to Reproduce
1. CreateHostedZone for a public zone; read DelegationSet.NameServers and resolve one to an address.
2. ChangeResourceRecordSets on that zone with two CREATEs:
   - ResourceRecordSet { Name: '*.<zone>', Type: 'A', TTL: 300, ResourceRecords: [{Value:'192.0.2.10'},{Value:'192.0.2.11'}] }
   - ResourceRecordSet { Name: 'fixed.<zone>', Type: 'A', TTL: 300, ResourceRecords: [{Value:'192.0.2.20'}] }
3. Send a DNS A query over TCP/53 to the zone's name server for a name no record set names, e.g. `nx-<random>.<zone>`.
4. Observe the reply: RCODE 0, aa=1, owner name = the queried name, rdata = 192.0.2.10/192.0.2.11 (all correct), but the TTL on each answer RR is 60 instead of 300.
5. Repeat with a multi-label covered name (`deeper.fixed.<zone>`) and with a different wildcard TTL (e.g. 30 and 86400): the served TTL stays 60 in every case, confirming the value is a constant rather than the matched record set's TTL.
