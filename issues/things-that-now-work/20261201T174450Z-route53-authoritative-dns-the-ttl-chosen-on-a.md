Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: route53.route53-record-ttl-chosen-is-served-by-the-name-server-and-alias-answers-carry-the-targets
Issue-Shape-Id: com.amazonaws.route53#AWSDnsV20130401
Issue-Key: route53.route53-record-ttl-chosen-is-served-by-the-name-server-and-alias-answers-carry-the-targets|_ask#10|Timeout|return _parse_reply(reply, qid)
Issue-Commit: 21878ac8963129bd383fa6d9fcaa6e9ae73044bc

# route53 authoritative DNS: the TTL chosen on a record set is never served, and an alias to a sibling record set in the same zone is never answered with the target's address records

> _Note: this issue was identified against the code base at commit `21878ac8963129bd383fa6d9fcaa6e9ae73044bc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ChangeResourceRecordSets

## Description
This is the authoritative-answer path of the route53 DNS listener. One root cause, grounded in one failing behavioral check. NOTE: open issue 20261129T052816Z-route53-authoritative-dns-answer-synthesis-10-causes-failover.md describes the same area (its Cause 9), but the replay report did NOT mark this check as owned by it, so it is filed here to keep the failing check attached to a live work item; a fixer closing that issue's Cause 9 should re-replay this check too.

Cause 1 of 1: a non-alias A record set is not served with its configured TTL, and an alias A record set whose AliasTarget points at another record set in the SAME hosted zone is not answered with that target's address records and TTL.
AWS: Smithy route53 ResourceRecordSet.TTL — "The resource record cache time to live (TTL), in seconds" — is the TTL the zone's name servers put on the answer for a non-alias record set, and for an alias record set the model states "If you're creating or updating an alias resource record set, omit TTL. Amazon Route 53 uses the value of TTL for the alias target." So a query over TCP/53 to a name server from the zone's DelegationSet.NameServers for a name holding an A record set with TTL = T is answered authoritatively (RCODE 0, AA set) with the stored A value(s) at the queried name and TTL exactly T — and because the answer is authoritative rather than cached, T does not count down between repeated queries. A query for the ALIAS name is answered with the TARGET's A record(s) published under the ALIASED name, carrying the target's TTL, and never with a CNAME. Rewriting TTL via an UPSERT change batch (observed INSYNC through GetChange) changes what is served, and the alias answer follows its target's new TTL.
Emulator: the scenario never converges — the check exhausts its 60 s budget polling the zone's own name server, so the emulator never serves an answer that carries the configured TTL together with the alias target's records. Hypothesis: the answer serializer substitutes its own TTL instead of the record set's stored value, and the alias path does not expand an in-zone AliasTarget into the target's address records at all.
Why: resolvers cache the name for the wrong interval (a client that sets a short TTL for failover sees stale answers, and one that sets a long TTL gets needless re-queries), and every alias-fronted name resolves to nothing — alias records are the normal way to front an endpoint at a zone apex, so those hostnames are unreachable through DNS even though the control plane reports the record set created and the change INSYNC.
Fix: the route53 DNS listener's answer serialization must emit the record set's stored TTL on each answer RR, and its lookup/answer-selection path must resolve an AliasTarget (including a target that is another record set in the same zone, identified by AliasTarget.HostedZoneId + DNSName) into the target's A/AAAA records published under the aliased name with the target's TTL.
Traces: route53.route53-record-ttl-chosen-is-served-by-the-name-server-and-alias-answers-carry-the-targets

## Evidence
Replay output, verbatim:

### route53
[mismatch] route53.route53-record-ttl-chosen-is-served-by-the-name-server-and-alias-answers-carry-the-targets
  Error: Check timed out after 60.0s

The check's control-plane calls succeed (CreateHostedZone, then a ChangeResourceRecordSets batch creating plain.<zone> A with a chosen TTL, target.<zone> A with its own TTL, and alias.<zone> A with AliasTarget{HostedZoneId=<this zone>, DNSName=target.<zone>, EvaluateTargetHealth=false}, each change polled to INSYNC). It then polls the first host of DelegationSet.NameServers over TCP/53 and never observes:
  - an A answer for plain.<zone> with RCODE 0, AA set, the stored address and TTL equal to the TTL written on the record set (asserted twice, since an authoritative TTL does not count down);
  - an A answer for alias.<zone> consisting of exactly one A record (no CNAME) carrying target.<zone>'s address and target's TTL;
  - after an UPSERT rewriting both TTLs, the new TTL on plain.<zone> and the alias answer following the target's new TTL.

Expected per AWS: RCODE 0, AA=1, answer RRs named as queried, TTL exactly the value stored on the record set, and the alias name answered with the target's address RRs. Actual: the required answer is never served within the check budget. The specific TTL numbers and addresses in the check are fixture values filling the template; the requirement is "the TTL served equals the TTL stored" and "the alias answer equals the target's address records".

## Steps to Reproduce
1. CreateHostedZone for a public zone; read HostedZone.Id and DelegationSet.NameServers[0].
2. ChangeResourceRecordSets on that zone with three CREATE changes: A record set plain.<zone> with an explicit TTL T1 and one address; A record set target.<zone> with an explicit TTL T2 and one address; A record set alias.<zone> with no TTL and AliasTarget{HostedZoneId=<bare zone id>, DNSName=target.<zone>, EvaluateTargetHealth=false}. Poll GetChange until INSYNC.
3. Send a DNS query (RD off) for plain.<zone> type A over TCP/53 to DelegationSet.NameServers[0]. Expect RCODE 0, AA=1, one A RR named plain.<zone> with the stored address and TTL exactly T1; repeat the query and expect the same TTL T1 (no count-down).
4. Query target.<zone> type A: expect TTL exactly T2.
5. Query alias.<zone> type A: expect exactly one A RR (no CNAME) named alias.<zone> carrying target's address and TTL T2.
6. UPSERT plain.<zone> with a new TTL T1' and target.<zone> with a new TTL T2'; after INSYNC, re-query: plain.<zone> must be served with T1' and alias.<zone> must be served with T2'.
Observed: none of these answers is ever served — the check exhausts its 60 s budget polling the name server.
