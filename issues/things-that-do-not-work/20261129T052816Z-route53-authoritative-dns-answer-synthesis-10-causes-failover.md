Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: route53.route53-failover-query-is-answered-with-the-secondary-while-the-primarys-health-check-is-unhealthy route53.route53-latency-routing-selects-the-sibling-for-the-queriers-region route53.route53-geoproximity-records-answer-with-the-region-nearest-the-querier route53.route53-geolocation-by-edns-client-subnet-unmatched-without-default-rejected-with-nodata route53.route53-multivalue-answer-returns-a-rotating-subset-of-the-healthy-records route53.route53-caa-query-for-a-name-without-a-caa-record-rejected-with-nodata-beside-a-served-caa-set route53.calculated-health-check-threshold-decides-the-failover-answer route53.route53-alias-evaluate-target-health-withholds-the-alias-answer route53.route53-record-ttl-chosen-is-served-by-the-name-server-and-alias-answers-carry-the-targets route53.route53-wildcard-expansion-rejected-for-other-types-and-the-apex
Issue-Shape-Id: com.amazonaws.route53#AWSDnsV20130401
Issue-Key: route53.route53-failover-query-is-answered-with-the-secondary-while-the-primarys-health-check-is-unhealthy|_until#14|AssertionError|raise AssertionError(f"gave up waiting for {what}; last seen {seen!r}")
Issue-Key: route53.route53-latency-routing-selects-the-sibling-for-the-queriers-region|run#15|AssertionError|assert set(served) == {_NEAR_IP}, (
Issue-Key: route53.route53-geoproximity-records-answer-with-the-region-nearest-the-querier|run#24|AssertionError|assert first["addresses"] == [_NEAR_IP], (
Issue-Key: route53.route53-geolocation-by-edns-client-subnet-unmatched-without-default-rejected-with-nodata|ask_until#15|AssertionError|raise AssertionError(f"{what} not observed in 20 queries; last reply {reply!r}")
Issue-Key: route53.route53-multivalue-answer-returns-a-rotating-subset-of-the-healthy-records|run#17|AssertionError|assert len(union) > max(sizes), (
Issue-Key: route53.route53-caa-query-for-a-name-without-a-caa-record-rejected-with-nodata-beside-a-served-caa-set|_until#11|AssertionError|raise AssertionError(f"gave up waiting for {what}; last seen {seen!r}")
Issue-Key: route53.calculated-health-check-threshold-decides-the-failover-answer|_poll#23|Timeout|time.sleep(interval_s)
Issue-Key: route53.route53-alias-evaluate-target-health-withholds-the-alias-answer|_poll#17|Timeout|time.sleep(interval_s)
Issue-Key: route53.route53-record-ttl-chosen-is-served-by-the-name-server-and-alias-answers-carry-the-targets|_poll#10|Timeout|last = probe()
Issue-Key: route53.route53-wildcard-expansion-rejected-for-other-types-and-the-apex|_poll#7|Timeout|last = probe()
Issue-Commit: 9fba1bedce7529594295df90c82bc2934b843171

# route53 authoritative DNS answer synthesis: 10 causes — failover/health-check state, latency, geoproximity, geolocation+ECS and multivalue routing are all ignored, CAA is answered NOTIMP, and alias/TTL/wildcard answers never converge

> _Note: this issue was identified against the code base at commit `9fba1bedce7529594295df90c82bc2934b843171`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ChangeResourceRecordSets

## Description
The emulator's authoritative DNS wire now answers (it returns aa=1 replies for simple A records), but the answer it synthesizes ignores every routing policy and several record types. Ten distinct causes, all in the zone's authoritative answer path. Related open issues 20261118T090000Z-route53-the-authoritative-dns-plane-is-unreachable-no-dns-wire-is-served.md, 20261122T001500Z-route53-a-hosted-zone-s-delegated-nameservers-resolve-nowhere.md and 20261127T125033Z-route53-14-more-dns-data-plane-checks-fail.md describe the EARLIER failure (the delegation-set hosts resolved nowhere); they do NOT cover these, because the wire is now reachable and it is the content of the answers that diverges, and none of them carries these replay signatures.

Cause 1 of 10: a failover group is answered with the PRIMARY while the PRIMARY's health check is unhealthy.
AWS: Smithy ResourceRecordSet.Failover (ResourceRecordSetFailover) documents: "When the primary resource record set is unhealthy and the secondary resource record set is healthy, Route 53 responds to DNS queries with the applicable value from the secondary resource record set." The reply is authoritative (aa=1, RCODE 0) and carries only the SECONDARY's value.
Emulator: the name server keeps answering the PRIMARY's address for the whole poll window — rcode 0, aa True, one A record at the queried name with the primary's value and the configured TTL — so HealthCheckId state is never consulted when an answer is selected.
Why: a client that provisions DNS failover and then resolves the name is routed to the endpoint it has just declared unhealthy; the entire failover feature is unobservable and a broken failover configuration is indistinguishable from a correct one.
Fix: the authoritative answer-selection path of the route53 DNS listener — the record-set selector must filter candidates by the health status of the HealthCheckId each record carries, and apply the PRIMARY/SECONDARY precedence rules.
Traces: route53.route53-failover-query-is-answered-with-the-secondary-while-the-primarys-health-check-is-unhealthy

Cause 2 of 10: latency-based routing (ResourceRecordSet.Region) is ignored — every query is answered with the same sibling.
AWS: Smithy ResourceRecordSet.Region: "When Amazon Route 53 receives a DNS query for a domain name and type for which you have created latency resource record sets, Route 53 selects the latency resource record set that has the lowest latency between the end user and the associated Amazon EC2 Region. Route 53 then returns the value that is associated with the selected resource record set." A querier inside a Region for which a latency sibling exists is answered with that sibling's value, on every query.
Emulator: all 20 queries sent from inside the Region that owns one sibling were answered with the OTHER sibling's address — a single fixed value, so Region is never compared against the querier's location.
Why: latency routing silently collapses to "always one arbitrary sibling", so a client cannot verify regional steering and may be sent cross-region for every request.
Fix: the answer-selection path must treat Region-bearing siblings as a latency group and pick by the querier's Region rather than returning the first stored sibling.
Traces: route53.route53-latency-routing-selects-the-sibling-for-the-queriers-region

Cause 3 of 10: geoproximity routing (ResourceRecordSet.GeoProximityLocation) is ignored.
AWS: Smithy ResourceRecordSet.GeoProximityLocation — "a complex type that lets you control how Route 53 responds to DNS queries based on the geographic origin of the query": a querier located in the Region named by one sibling's AWSRegion (with bias applied) is answered with ONLY that sibling's value.
Emulator: the query was answered with the far sibling's address instead of the sibling whose AWSRegion is the querier's Region, so GeoProximityLocation is stored but never evaluated.
Why: a client relying on proximity steering receives the geographically wrong endpoint, and bias changes have no observable effect.
Fix: the answer-selection path must evaluate GeoProximityLocation (AWSRegion/Coordinates/LocalZoneGroup plus Bias) against the querier's location.
Traces: route53.route53-geoproximity-records-answer-with-the-region-nearest-the-querier

Cause 4 of 10: geolocation routing is not resolved from the EDNS Client Subnet option.
AWS: Smithy ResourceRecordSet.GeoLocation — Route 53 "lets you control how Amazon Route 53 responds to DNS queries based on the geographic origin of the query", priority going to the smallest matching geographic region; Route 53 resolves the origin from the EDNS0 Client Subnet option when the query carries one. A query carrying a client subnet inside a country that has its own geolocation sibling is answered with that sibling's value; when no sibling matches and there is no CountryCode='*' default, the reply is NODATA (RCODE 0, aa=1, empty answer, zone SOA in the authority section).
Emulator: every query, whatever client subnet it carried, was answered with the same single A record (rcode 0, aa True, one answer, empty authority) — the country-specific sibling was never returned in 20 queries, and the unmatched subnet was not answered with NODATA either.
Why: geolocation routing and its negative answer are both wrong: a client is served another country's endpoint, and an unmatched querier that AWS answers with NODATA instead gets a positive answer it must not receive.
Fix: the DNS request path must parse the EDNS0 Client Subnet option and feed it to the geolocation selector in the answer-selection path, including the no-match/no-default NODATA outcome.
Traces: route53.route53-geolocation-by-edns-client-subnet-unmatched-without-default-rejected-with-nodata

Cause 5 of 10: MultiValueAnswer records are answered with one FIXED set of eight, never a rotated subset.
AWS: Smithy ResourceRecordSet.MultiValueAnswer: "Route 53 responds to DNS queries with up to eight healthy records" and "If you have more than eight healthy records, Route 53 responds to different DNS resolvers with different combinations of healthy records." With more than eight healthy multivalue records at one name, the union of the values observed across repeated queries therefore exceeds eight — the subset varies per query.
Emulator: with ten healthy multivalue A records at one name, all 20 queries returned answer sizes of 8 and the union of observed values was exactly the same eight addresses (the first eight in storage); the remaining records are never served.
Why: a client that spreads load over more than eight multivalue records has part of its fleet permanently unreachable through DNS, and the randomized-distribution behaviour it depends on does not exist.
Fix: the answer-selection path must select the up-to-eight healthy multivalue records per query rather than truncating a stable ordering.
Traces: route53.route53-multivalue-answer-returns-a-rotating-subset-of-the-healthy-records

Cause 6 of 10: a CAA query is answered with RCODE 4 (NOTIMP) instead of an authoritative CAA answer or NODATA.
AWS: CAA is a modelled record type — Smithy RRType enum values include CAA, and ResourceRecordSet.Type lists CAA among the valid values for basic, weighted/latency/geolocation/failover and multivalue record sets. A query to the zone's name servers for a name that holds a CAA set is answered authoritatively (RCODE 0, aa=1) with every CAA value as written; a name in the zone with no CAA set is answered NODATA (RCODE 0, aa=1, empty answer, apex SOA in authority). AWS never answers NOTIMP for a modelled type.
Emulator: the reply to a CAA query is {'rcode': 4, 'aa': False, 'answer': [], 'authority': []} — RCODE 4 NOTIMP, authoritative-answer bit clear, no SOA — for the whole poll window, both for the name that holds a CAA set and for the name that does not.
Why: a CA or any client doing CAA pinning cannot read the authorization records the zone holds; a NOTIMP reply is a server-capability error, so a resolver treats the zone as broken rather than reading the published policy.
Fix: the DNS listener's question/type dispatch must serve CAA (and the other modelled RRTypes) from the zone's record sets, with the NODATA-plus-SOA negative answer for a name that holds no CAA set.
Traces: route53.route53-caa-query-for-a-name-without-a-caa-record-rejected-with-nodata-beside-a-served-caa-set

Cause 7 of 10: a CALCULATED health check's threshold never decides the failover answer — the scenario never converges.
AWS: Smithy ResourceRecordSet.HealthCheckId documents that Route 53 determines whether a record set is healthy "By aggregating the status of a specified group of health checks (calculated health checks)", and ResourceRecordSet.Failover gives the PRIMARY/SECONDARY precedence that follows from it. Flipping enough children of a CALCULATED check across its HealthThreshold must flip which member of the failover group the name servers answer with.
Emulator: recorded behavior only — the check exhausted its 60 s budget without ever observing the answer flip, i.e. the aggregated CALCULATED health status is never reflected in the authoritative answer. Hypothesis: the same selector gap as Cause 1, with the child-aggregation step additionally absent.
Why: a client using a calculated health check to gate failover gets an answer that never changes, so a quorum-based failover design cannot be exercised at all.
Fix: health-check evaluation in the route53 crate must compute a CALCULATED check's status from its ChildHealthChecks against HealthThreshold, and the answer-selection path must consume it.
Traces: route53.calculated-health-check-threshold-decides-the-failover-answer

Cause 8 of 10: an alias record with EvaluateTargetHealth=true does not withhold the alias answer when its target is unhealthy.
AWS: AliasTarget.EvaluateTargetHealth makes Route 53 take the health of the alias target into account; when the target is unhealthy the alias record is not returned and the name falls back (or is answered with the healthy sibling), rather than being answered with the unhealthy target's addresses.
Emulator: recorded behavior only — the check exhausted its 60 s budget without ever observing the alias answer being withheld, so EvaluateTargetHealth is stored but not evaluated when an answer is synthesized.
Why: a client that builds an alias-based failover on EvaluateTargetHealth is routed to a dead target indefinitely.
Fix: the answer-selection path must resolve alias targets, consult target health when EvaluateTargetHealth is true, and omit the alias record when the target is unhealthy.
Traces: route53.route53-alias-evaluate-target-health-withholds-the-alias-answer

Cause 9 of 10: the chosen TTL is not served on the answer and alias answers do not carry the target's records.
AWS: ResourceRecordSet.TTL is "the resource record cache time to live (TTL), in seconds" and is the TTL the name servers put on the answer; for an alias record, "Amazon Route 53 uses the value of TTL for the alias target" and the answer carries the target's own A/AAAA records under the aliased name (never a CNAME).
Emulator: recorded behavior only — the check exhausted its 60 s budget without ever observing an answer that carried the configured TTL together with the alias target's records.
Why: resolvers cache for the wrong interval and alias names resolve to nothing, so every alias-fronted endpoint is unreachable through DNS and TTL-sensitive clients misbehave.
Fix: the answer serializer must emit the record set's stored TTL, and the alias path must expand an alias target into the target's address records under the aliased name.
Traces: route53.route53-record-ttl-chosen-is-served-by-the-name-server-and-alias-answers-carry-the-targets

Cause 10 of 10: wildcard expansion is not implemented in the authoritative answer path.
AWS: ResourceRecordSet.Name documents the leftmost-label wildcard (`*.example.com`): the * must replace the entire label, it cannot be a middle label, and it cannot be used for NS. A query for a name covered by the wildcard is answered from the wildcard record for the matching type; types with no wildcard record, and the zone apex itself, are NOT expanded (NODATA/NXDOMAIN as appropriate).
Emulator: recorded behavior only — the check exhausted its 60 s budget without ever observing a wildcard-covered query answered, so neither the expansion nor the cases AWS refuses to expand can be observed. The same gap is already filed for the control-plane synthesis path as 20261127T125033Z-route53-testdnsanswer-3-answer-synthesis-causes-no-wildcard.md (TestDNSAnswer); this cause is the DNS wire.
Why: every zone that relies on a wildcard record (catch-all subdomains, per-tenant hostnames) resolves nothing, and a client cannot tell which types AWS would decline to expand.
Fix: the authoritative lookup in the DNS listener must fall back to the leftmost-label wildcard record set when an exact name match is absent, with the NS/apex/other-type exclusions.
Traces: route53.route53-wildcard-expansion-rejected-for-other-types-and-the-apex

## Evidence
Replay output, verbatim:

Cause 1 — route53.route53-failover-query-is-answered-with-the-secondary-while-the-primarys-health-check-is-unhealthy:
  AssertionError: gave up waiting for down.<zone>. to be answered with its secondary record; last seen {'rcode': 0, 'aa': True, 'answer': [{'name': 'down.<zone>.', 'type': 1, 'ttl': 30, 'value': '<primary address>'}], 'authority': []}
  (the primary's own value, with the primary's health check unhealthy)

Cause 2 — route53.route53-latency-routing-selects-the-sibling-for-the-queriers-region:
  AssertionError: every one of 20 queries sent from inside <region> must be answered with the <region> sibling <near address>; the distribution observed was {'<far address>': 20}

Cause 3 — route53.route53-geoproximity-records-answer-with-the-region-nearest-the-querier:
  AssertionError: plain.<zone>. was answered with ['<far address>'], expected only the record of '<querier region>' ('<near address>') for a querier in that Region

Cause 4 — route53.route53-geolocation-by-edns-client-subnet-unmatched-without-default-rejected-with-nodata:
  AssertionError: the NL record for client subnet 193.0.0.0/24 not observed in 20 queries; last reply {'id': 20, 'rcode': 0, 'aa': True, 'answer': [{'name': 'edge.<zone>.', 'type': 1, 'class': 1, 'ttl': 60, 'rdata': b'\xc0\x00\x02+'}], 'authority': [], 'additional': []}
  (one fixed A record regardless of the client subnet; no NODATA for the unmatched subnet)

Cause 5 — route53.route53-multivalue-answer-returns-a-rotating-subset-of-the-healthy-records (ten healthy multivalue A records configured):
  AssertionError: across 20 queries the observed value set must exceed any single response, otherwise the eight are FIXED rather than rotated: observed ['203.0.113.100'..'203.0.113.107'] with answer sizes [8, 8, 8, ... 8] (20 queries)
  — the union is exactly the first eight of the ten configured values.

Cause 6 — route53.route53-caa-query-for-a-name-without-a-caa-record-rejected-with-nodata-beside-a-served-caa-set:
  AssertionError: gave up waiting for issuer.<zone>. to be served as CAA; last seen {'rcode': 4, 'aa': False, 'answer': [], 'authority': []}
  — RCODE 4 (NOTIMP), AA clear, no SOA. AWS: RCODE 0 with the CAA values, or RCODE 0 + apex SOA for NODATA.

Causes 7-10 — the scenario never converges inside the check's budget; the emulator never served the required answer:
  route53.calculated-health-check-threshold-decides-the-failover-answer: Check timed out after 60.0s
  route53.route53-alias-evaluate-target-health-withholds-the-alias-answer: Check timed out after 60.0s
  route53.route53-record-ttl-chosen-is-served-by-the-name-server-and-alias-answers-carry-the-targets: Check timed out after 60.0s
  route53.route53-wildcard-expansion-rejected-for-other-types-and-the-apex: Check timed out after 60.0s

In every one of the ten the control-plane calls succeed (zones, record sets, health checks and traffic policies are created and listed) and the DNS wire is reachable, so only the answer the name server synthesizes diverges.

## Steps to Reproduce
1. CreateHostedZone for a public zone and read DelegationSet.NameServers; resolve one to an address (the wire now answers).
2. Cause 1/7: CreateHealthCheck (and a CALCULATED check over children for cause 7), then ChangeResourceRecordSets UPSERT a PRIMARY A record carrying HealthCheckId and a SECONDARY A record at the same name/type. Drive the primary's check unhealthy, then query the name server for that name over TCP/53 — the emulator keeps answering the PRIMARY's value.
3. Cause 2: UPSERT two A siblings at one name differing only in Region (one of them the querier's Region) with distinct SetIdentifiers; send 20 queries from inside that Region — all are answered with the other sibling.
4. Cause 3: UPSERT two A siblings at one name with GeoProximityLocation.AWSRegion set to the near and far Regions; query from the near Region — the far sibling is returned.
5. Cause 4: UPSERT geolocation siblings for specific CountryCodes with NO CountryCode='*' default; send queries carrying an EDNS0 Client Subnet inside a country that has a sibling, and one that has none — the same single record is returned for both instead of the country's record and NODATA.
6. Cause 5: UPSERT ten A record sets at one name with MultiValueAnswer=true and distinct SetIdentifiers; send 20 queries — every reply carries the same eight values.
7. Cause 6: UPSERT a CAA record set at one name; query that name, and a sibling name with no CAA set, for type CAA — both come back RCODE 4 (NOTIMP) with AA clear.
8. Cause 8: UPSERT an alias A record with AliasTarget.EvaluateTargetHealth=true, drive the target unhealthy and query the aliased name — the alias answer is not withheld.
9. Cause 9: UPSERT a non-alias A record with an explicit TTL and an alias A record; query both — the configured TTL is not served and the alias answer does not carry the target's records.
10. Cause 10: UPSERT a `*.<zone>` A record set; query a covered name for A, a covered name for another type, and the apex — the wildcard is never expanded.
