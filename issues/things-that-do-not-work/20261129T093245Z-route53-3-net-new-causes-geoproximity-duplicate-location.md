Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: route53.route53-geoproximity-records-at-one-name-sharing-a-region-rejected route53.route53-failover-answer-flips-when-an-inverted-health-check-changes-state route53.route53-dnskey-query-rejected-with-nodata-before-a-key-signing-key-then-answered-with-signed-keys
Issue-Shape-Id: com.amazonaws.route53#AWSDnsV20130401
Issue-Key: route53.route53-geoproximity-records-at-one-name-sharing-a-region-rejected|run#14|AssertionError|assert got == expected, f"refused with {got!r}, expected {expected!r}"
Issue-Key: route53.route53-failover-answer-flips-when-an-inverted-health-check-changes-state|_poll#18|Timeout|time.sleep(interval_s)
Issue-Key: route53.route53-dnskey-query-rejected-with-nodata-before-a-key-signing-key-then-answered-with-signed-keys|_wait_for#11|TimeoutError|raise TimeoutError(f"{what}: the run budget ended first; not graded")
Issue-Commit: 0ead0de7cab5d2fa7e5d9c13b0540f25edebc462

# route53: 3 net-new causes — GeoProximity duplicate-location refusal message is truncated, a failover answer never flips when the PRIMARY's health check Inverted flag changes, and an apex DNSKEY query is never answered authoritatively

> _Note: this issue was identified against the code base at commit `0ead0de7cab5d2fa7e5d9c13b0540f25edebc462`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ChangeResourceRecordSets

## Description
Three distinct net-new root causes in the route53 emulator, all reached through a public hosted zone's control plane and its authoritative DNS wire. Cause 1 is a refusal-message defect in ChangeResourceRecordSets validation; Causes 2 and 3 are in the authoritative answer path. The open issue 20261129T052816Z-route53-authoritative-dns-answer-synthesis-10-causes-failover.md describes ten OTHER answer-synthesis causes (endpoint-health failover, latency, geoproximity, geolocation+ECS, multivalue, CAA, calculated health checks, alias/TTL/wildcard) and does NOT carry the replay keys of the two causes below: Cause 2 is the Inverted-flag transition on a *simple* HTTP health check (UpdateHealthCheck driving a flip in both directions, which that issue never exercises), and Cause 3 is the DNSSEC/DNSKEY answer at the apex, a record type and signing path that issue does not mention at all. 20261127T125033Z-route53-createhostedzone-createhealthcheck-4-creation-time-refusals-are.md covers creation-time refusals of CreateHostedZone/CreateHealthCheck, not the GeoProximity duplicate-location refusal of Cause 1.

Cause 1 of 3: the InvalidChangeBatch refusal for a second GeoProximity record set at the same name/type routing to the same location carries only the first sentence of AWS's message; the two guidance sentences are missing.
AWS: Smithy ResourceRecordSet.GeoProximityLocation (com.amazonaws.route53#GeoProximityLocation — AWSRegion/LocalZoneGroup/Coordinates plus Bias, "Only one of LocalZoneGroup, Coordinates, or Amazon Web ServicesRegion is allowed per request at a time") and ResourceRecordSet.SetIdentifier ("In a group of resource record sets that have the same name and type, the value of SetIdentifier must be unique"); the refusal is modelled as InvalidChangeBatch (com.amazonaws.route53#InvalidChangeBatch, client error, HTTP 400), whose documentation says it "contains a list of messages that might contain one or more error messages. Each error message indicates one error in the change batch." The message AWS returns for this class, as recorded, is a single bracketed element of that list whose FIXED text is: "[RRSet with DNS name <name>, type <type>, SetIdentifier <existing set identifier> cannot be created because a GEO_PROXIMITY RRSet with the same name, type and routing to the same or overlapping coordinates already exists. Make sure that you use each GeoProximity location with distinct coordinates (regardless of the same or different bias) only once. Note that some LocalZoneGroups and Regions have almost the same coordinates and can't be used together in the same rule.]" — the only variable parts are the record name, the record type and the SetIdentifier of the ALREADY-STORED conflicting record set, all taken from the request and the zone's stored record sets. The two sentences after the first ("Make sure that you use each GeoProximity location with distinct coordinates (regardless of the same or different bias) only once." and "Note that some LocalZoneGroups and Regions have almost the same coordinates and can't be used together in the same rule.") are fixed text, not per-run values.
Emulator: the code (InvalidChangeBatch) and the HTTP status are right, but the message stops after the first sentence: "[RRSet with DNS name <name>, type A, SetIdentifier near cannot be created because a GEO_PROXIMITY RRSet with the same name, type and routing to the same or overlapping coordinates already exists.]" — both guidance sentences are absent.
Why: a client or operator that matches or surfaces the refusal text sees a message that differs from AWS's, so message-based assertions, support tooling and log scrapers that key on the full AWS wording fail, and the actionable remediation AWS states (distinct coordinates per location regardless of bias; near-identical Region/LocalZoneGroup coordinates) is lost.
Fix: the GeoProximity duplicate-location validation in the ChangeResourceRecordSets handler of the route53 crate — the InvalidChangeBatch message template for this class must carry AWS's complete three-sentence text, with only name, type and the conflicting SetIdentifier interpolated.
Traces: route53.route53-geoproximity-records-at-one-name-sharing-a-region-rejected

Cause 2 of 3: flipping only a health check's Inverted flag does not change which member of a failover group the name servers answer with — the answer never flips, in either direction.
AWS: Smithy ResourceRecordSet.Failover (ResourceRecordSetFailover) documents the precedence — "When the primary resource record set is healthy, Route 53 responds to DNS queries with the applicable value from the primary resource record set regardless of the health of the secondary" and "When the primary resource record set is unhealthy and the secondary resource record set is healthy, Route 53 responds to DNS queries with the applicable value from the secondary resource record set". ResourceRecordSet.HealthCheckId documents that a record set is returned "only when the status of a health check is healthy". HealthCheckConfig.Inverted inverts the health check's COMPUTED status, which is what the answer selector consumes (no API field exposes it; the per-checker StatusReport keeps the raw observation). So with an endpoint that always fails (a name under the reserved .invalid TLD), Inverted=true makes the PRIMARY healthy and the authoritative reply (RCODE 0, aa=1) carries only the PRIMARY's value; UpdateHealthCheck with Inverted=false makes it unhealthy and the reply carries only the SECONDARY's value; setting Inverted back flips it again. UpdateHealthCheck must also return the new config with Inverted false and a bumped HealthCheckVersion.
Emulator: no transition is ever observed. The check exhausts its budget polling the zone's name server over TCP/53 ("Check timed out after 60.0s") while repeatedly UPSERTing nothing and changing only the Inverted flag, so the served answer at the failover name is not a function of the health check's computed state at all.
Why: a client that builds DNS failover on an inverted health check (the standard way to drive failover from a signal rather than from endpoint reachability) gets an answer that never changes: a broken failover configuration is indistinguishable from a working one, and traffic is never moved off the member the operator has just marked unhealthy, nor moved back.
Fix: health-check state evaluation in the route53 crate must apply HealthCheckConfig.Inverted when computing a check's status and re-compute it when UpdateHealthCheck changes the flag; the authoritative answer-selection path of the DNS listener must filter failover candidates by that computed status with the PRIMARY/SECONDARY precedence above.
Traces: route53.route53-failover-answer-flips-when-an-inverted-health-check-changes-state

Cause 3 of 3: an apex DNSKEY query is never answered authoritatively — neither the NODATA before a key-signing key exists nor the signed key set after signing is enabled.
AWS: DNSKEY is served by the zone's own name servers. Before a zone has a key-signing key, a DNSKEY query at the apex is answered authoritatively and negatively: RCODE 0 with the AA bit set, an EMPTY answer section and the apex SOA in the authority section (RFC 4035 §3.1.1 / RFC 2308 NODATA). After CreateKeySigningKey (Smithy CreateKeySigningKey takes HostedZoneId, KeyManagementServiceArn, Name, Status; GetDnssec reports the key's Flag=257 and SigningAlgorithmType=13) and EnableHostedZoneDNSSEC (GetDnssec Status.ServeSignature reaching SIGNING), the same query is answered RCODE 0 / AA=1 with the KSK (flags 257, protocol 3, algorithm 13, public key equal to the KeySigningKey's PublicKey and key tag equal to its KeyTag) and a ZSK (flags 256), plus RRSIG records over the DNSKEY set whose signer is the apex and whose key tag includes the KSK's — but only when the query sets the DO bit, in which case the reply echoes DO in its OPT record; a query without DO returns the DNSKEY records alone.
Emulator: recorded behavior only — the very first probe never succeeds. Polling the zone's delegated name server over TCP/53 for the apex DNSKEY with DO set never yields a reply with RCODE 0 and the AA bit set, and the check exhausts its wait on "an authoritative answer for the apex" (TimeoutError: an authoritative answer for the apex) before signing is ever enabled. Everything after it — the NODATA-with-SOA shape, the KSK/ZSK key set, the RRSIG coverage and the DO/non-DO difference — is therefore unobservable.
Why: a client that enables DNSSEC on a zone cannot read the zone's key set, so it cannot build the DS record for the parent, cannot validate the chain of trust, and cannot distinguish "this zone has no key-signing key" (NODATA) from "this zone's name server is broken". Resolvers that ask for DNSKEY get no authoritative reply at all, which is a hard failure rather than an unsigned zone.
Fix: the question/type dispatch of the route53 DNS listener must serve DNSKEY from the zone: the NODATA-plus-apex-SOA authoritative negative answer while no key-signing key exists, and once ServeSignature is SIGNING the KSK/ZSK DNSKEY set with RRSIG records over it, gated on the EDNS0 DO bit and echoing DO in the OPT record.
Traces: route53.route53-dnskey-query-rejected-with-nodata-before-a-key-signing-key-then-answered-with-signed-keys

## Evidence
Replay output, verbatim.

Cause 1 — route53.route53-geoproximity-records-at-one-name-sharing-a-region-rejected (mismatch):
  File "check_route53_route53_geoproximity_records_at_one_name_sharing_a_region_rejected.py", line 121, in run
    assert got == expected, f"refused with {got!r}, expected {expected!r}"
  AssertionError: refused with ('InvalidChangeBatch', '[RRSet with DNS name site.<zone>., type A, SetIdentifier near cannot be created because a GEO_PROXIMITY RRSet with the same name, type and routing to the same or overlapping coordinates already exists.]'), expected ('InvalidChangeBatch', "[RRSet with DNS name site.<zone>., type A, SetIdentifier near cannot be created because a GEO_PROXIMITY RRSet with the same name, type and routing to the same or overlapping coordinates already exists. Make sure that you use each GeoProximity location with distinct coordinates (regardless of the same or different bias) only once. Note that some LocalZoneGroups and Regions have almost the same coordinates and can't be used together in the same rule.]")
  Expected: HTTP 400, code InvalidChangeBatch, the full three-sentence bracketed message.
  Actual:   HTTP 400, code InvalidChangeBatch, only the first sentence; the two guidance sentences are missing.
  (The zone name and the SetIdentifier 'near' are request/state values filling the template; the missing sentences are fixed text.)

Cause 2 — route53.route53-failover-answer-flips-when-an-inverted-health-check-changes-state (mismatch):
  Error: Check timed out after 60.0s
  The scenario: CreateHealthCheck(Type=HTTP, FullyQualifiedDomainName=<name>.invalid, Port=80, ResourcePath=/, RequestInterval=10, FailureThreshold=1, Inverted=true); UPSERT a PRIMARY A record carrying that HealthCheckId and a SECONDARY A record at the same name/type; then UpdateHealthCheck(Inverted=false) and back to true, touching NO record set. The check polls the delegated name server over TCP/53 for up to 300 s per phase and never observes the served answer change member, so it exhausts the run budget. Expected: the PRIMARY's value while Inverted=true, only the SECONDARY's value after Inverted=false, the PRIMARY's value again after Inverted=true, every reply RCODE 0 with aa=True.

Cause 3 — route53.route53-dnskey-query-rejected-with-nodata-before-a-key-signing-key-then-answered-with-signed-keys (error):
  File "check_route53_route53_dnskey_query_rejected_with_nodata_before_a_key_signing_key_then_answered_with_signed_keys.py", line 385, in run
    unsigned = _wait_for(
  File "...", line 117, in _wait_for
    raise TimeoutError(f"{what}: the run budget ended first; not graded")
  TimeoutError: an authoritative answer for the apex: the run budget ended first; not graded
  The predicate that never became true is `r["rcode"] == 0 and r["aa"]` for an apex DNSKEY query with the DO bit set, polled for up to 120 s. CreateHostedZone and GetChange->INSYNC both succeeded first, and the query is addressed to DelegationSet.NameServers[0], so the control plane answered and only the DNS reply is missing.

## Steps to Reproduce
Cause 1 (GeoProximity refusal message):
1. CreateHostedZone for a public zone <zone>.
2. ChangeResourceRecordSets CREATE an A record set at site.<zone> with SetIdentifier 'near', TTL 60, one ResourceRecord, GeoProximityLocation={"AWSRegion": "<the caller's region>"}.
3. CREATE a second A record set at the same name with SetIdentifier 'far' and GeoProximityLocation={"AWSRegion": "<another region>"} — both are stored and listed.
4. CREATE a third A record set at the same name with SetIdentifier 'again' and GeoProximityLocation={"AWSRegion": "<the caller's region>", "Bias": 50}.
5. Read Error.Code and Error.Message from the 400: the code is InvalidChangeBatch but the message is truncated after the first sentence.

Cause 2 (failover vs Inverted):
1. CreateHostedZone for a public zone and read DelegationSet.NameServers; resolve one to an address.
2. CreateHealthCheck with Type=HTTP, FullyQualifiedDomainName=<unique>.invalid (unresolvable, so every checker fails it), Port=80, ResourcePath=/, RequestInterval=10, FailureThreshold=1, Inverted=true.
3. ChangeResourceRecordSets UPSERT, at flip.<zone> type A TTL 1: SetIdentifier 'p' Failover=PRIMARY HealthCheckId=<the check> value 203.0.113.60, and SetIdentifier 's' Failover=SECONDARY value 203.0.113.61. Wait for GetChange INSYNC.
4. Query that name for A over TCP/53 at the name server: expect the PRIMARY value, aa=1.
5. UpdateHealthCheck(HealthCheckId=<the check>, HealthCheckVersion=<current>, Inverted=false) and re-query: expect the SECONDARY value. The emulator keeps serving the same answer and never flips.
6. UpdateHealthCheck(Inverted=true) and re-query: expect the PRIMARY value again (reversibility control).

Cause 3 (apex DNSKEY):
1. CreateHostedZone for a public zone; wait for GetChange on the creation ChangeInfo to reach INSYNC; read DelegationSet.NameServers[0].
2. Send an apex DNSKEY query (type 48) with the EDNS0 DO bit set to that name server over TCP/53: expect RCODE 0, AA=1, an EMPTY answer section and the apex SOA in the authority section. The emulator never returns a reply with RCODE 0 and AA set.
3. KMS CreateKey(KeySpec=ECC_NIST_P256, KeyUsage=SIGN_VERIFY) with a Route 53 DNSSEC key policy, then Route 53 CreateKeySigningKey(HostedZoneId, KeyManagementServiceArn, Name, Status=ACTIVE) and wait for GetDnssec to report that key ACTIVE with Flag=257, SigningAlgorithmType=13.
4. EnableHostedZoneDNSSEC and wait for GetDnssec Status.ServeSignature=SIGNING.
5. Re-send the apex DNSKEY query with DO set: expect the KSK (flags 257) and a ZSK (flags 256), RRSIG records over the DNSKEY set signed by the apex with the KSK's key tag, and the OPT record echoing DO; then send it without DO and expect the DNSKEY records alone.
