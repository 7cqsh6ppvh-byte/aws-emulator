Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: acm__route53.acm-caa-records-authorizing-the-amazon-ca-domains-are-answered-for-the-certificate-domain
Issue-Key: acm__route53.acm-caa-records-authorizing-the-amazon-ca-domains-are-answered-for-the-certificate-domain|_poll#11|Timeout|value = read()
Issue-Commit: 9fba1bedce7529594295df90c82bc2934b843171

# acm__route53: the CAA records that authorize the Amazon CA for an ACM certificate's domain are never answered for that domain

> _Note: this issue was identified against the code base at commit `9fba1bedce7529594295df90c82bc2934b843171`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ChangeResourceRecordSets

## Description
Cause 1 of 1: CAA record sets published in a hosted zone for an ACM certificate's domain are never served, so the CAA authorization a CA reads before issuing cannot be observed.
AWS: CAA is a modelled Route 53 record type — Smithy RRType enum values are SOA, A, TXT, NS, CNAME, MX, NAPTR, PTR, SRV, SPF, AAAA, CAA, DS, TLSA, SSHFP, SVCB, HTTPS, and ResourceRecordSet.Type lists CAA among the valid values for basic record sets. A CAA query to any name server in the zone's DelegationSet.NameServers for a name that holds a CAA set is answered authoritatively (RCODE 0, AA set) with every CAA value as written, including the amazon.com / amazontrust.com / awstrust.com / amazonaws.com issuer tags that authorize the Amazon CA for the certificate's domain; a name in the zone with no CAA set is answered NODATA (RCODE 0, AA set, empty answer, apex SOA in the authority section).
Emulator: recorded behavior only — the check exhausts its 60 s budget without the CAA set for the certificate domain ever being answered. In the route53-only equivalent of this scenario, replayed in the same run, the emulator answers a CAA query with {'rcode': 4, 'aa': False, 'answer': [], 'authority': []} — RCODE 4 (NOTIMP), authoritative-answer bit clear, no SOA — so the DNS listener does not dispatch the CAA question type at all. Hypothesis: the same missing type dispatch starves this check's poll.
Why: a client that pins certificate issuance with CAA records cannot verify that its zone authorizes the Amazon CA; a NOTIMP (or absent) reply is a server-capability error, so a CA or resolver treats the zone as broken instead of reading the published policy, and the ACM-issuance-with-CAA workflow cannot be exercised.
Fix: the question/type dispatch in the route53 authoritative DNS listener must serve CAA from the zone's record sets, including the NODATA-plus-apex-SOA negative answer for a name that holds no CAA set. Already-open 20261127T110935Z-acm-route53-the-published-delegation-set-resolves-nowhere.md describes the EARLIER state in which no query reached a responder at all and does not cover an unanswered/NOTIMP CAA question; the route53-only CAA cause filed in this sweep is the same defect reached through a route53-only check.
Traces: acm__route53.acm-caa-records-authorizing-the-amazon-ca-domains-are-answered-for-the-certificate-domain

## Evidence
Replay output, verbatim:
  #### [mismatch] acm__route53.acm-caa-records-authorizing-the-amazon-ca-domains-are-answered-for-the-certificate-domain
  Error: Check timed out after 60.0s

Corroborating reply from the route53-only CAA check replayed in the same run (route53.route53-caa-query-for-a-name-without-a-caa-record-rejected-with-nodata-beside-a-served-caa-set):
  AssertionError: gave up waiting for issuer.<zone>. to be served as CAA; last seen {'rcode': 4, 'aa': False, 'answer': [], 'authority': []}

Expected (AWS): RCODE 0 with AA set and the zone's CAA values in the answer section for a name that holds a CAA set; RCODE 0 with AA set, an empty answer and the apex SOA in the authority section for a name in the zone that holds none.
Actual (emulator): RCODE 4 (NOTIMP) with AA clear and no SOA, and in this check no answer at all within the poll window.

## Steps to Reproduce
1. Create a public hosted zone and read DelegationSet.NameServers.
2. RequestCertificate from ACM for a domain inside that zone with DNS validation.
3. ChangeResourceRecordSets UPSERT a CAA record set at the certificate domain carrying the Amazon CA issue/issuewild values; wait for INSYNC.
4. Send a DNS query over TCP/53 to one of the zone's delegated name servers for that name, type CAA.
5. The query is answered RCODE 4 (NOTIMP) with the AA bit clear instead of the authoritative CAA answer, so the scenario never converges.
