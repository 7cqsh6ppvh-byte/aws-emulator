Issue-Source: trace-sweep-divergence
Issue-Trace: cloudtrail-lookup-events-and-public-keys
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudtrail-lookup-events-and-public-keys
Issue-Shape-Id: com.amazonaws.cloudtrail#CloudTrail_20131101
Issue-Key: cloudtrail|ListPublicKeys|2xx->2xx|$.PublicKeyList[*]
Issue-Commit: 134ca497de578e99aec6a642fd7a28e0ec4b18e3

# CloudTrail ListPublicKeys reports one grid-tiled signing key per 30-day period, so a window answers a single key instead of every overlapping-validity key

> _Note: this issue was identified against the code base at commit `134ca497de578e99aec6a642fd7a28e0ec4b18e3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListPublicKeys

## Description
One cause.

Cause 1 of 1: ListPublicKeys returns exactly one key for a window that AWS answers with several concurrently-valid keys, because the emulator synthesises a single tiled key schedule instead of a set of keys with independent, overlapping validity ranges.

AWS: Smithy ListPublicKeys (cloudtrail 2013-11-01, output ListPublicKeysResponse.PublicKeyList: list of PublicKey{Value: blob ByteBuffer, ValidityStartTime: timestamp Date, ValidityEndTime: timestamp Date, Fingerprint: string}) is documented as "Returns all public keys whose private keys were used to sign the digest files within the specified time range", and the output member is documented "Contains an array of PublicKey objects. The returned public keys may have validity time ranges that overlap." The model therefore states explicitly that more than one key can be valid over the same instants, and that a request selects EVERY key whose validity range overlaps the requested [StartTime, EndTime]. The recorded response for this step (HTTP 200) carries four PublicKey entries, PublicKeyList[0..3]; their ValidityStartTime/ValidityEndTime pairs are each a ~30-day span but they begin at arbitrary instants and overlap one another (two of the recorded keys share nearly the same 30-day range, differing by one second, while a third one's range starts ~20 days earlier) — i.e. AWS's rotation instants are not aligned to any fixed grid and several keys are valid at once. Per-key Value and Fingerprint are real account/Region key material and are NOT the requirement here; the cardinality of PublicKeyList and the structure of the validity ranges are.

Emulator: for the same request the emulator answers HTTP 200 with a PublicKeyList of exactly ONE entry, so PublicKeyList[1], PublicKeyList[2] and PublicKeyList[3] are absent from the response, and the single entry it does return carries a grid-aligned validity range (start at 00:00:00 of a 30-day tile, end at 23:59:59 of that tile's last second) rather than a rotation instant. The handler derives the whole answer from a fixed tiling: a 30-day KEY_VALIDITY_SPAN anchored at a constant KEY_SCHEDULE_START (the API-version date 2013-11-01), period_of() mapping each bound of the window onto that grid, and keys_in_window() emitting one key per tile from period_of(StartTime) to period_of(EndTime). Because the tiles partition time with no overlap and exactly one key is deemed current at any instant, a window shorter than the tile span can only ever yield one key, and two keys whose validity ranges overlap are unrepresentable — the opposite of the behavior the output member documents.

Why: ListPublicKeys exists so a client validating CloudTrail digest files can find the public key matching the fingerprint recorded in a digest. A validator reads a digest's signing-key fingerprint, calls ListPublicKeys over the digest's time range, and walks the returned list for that fingerprint. Against the emulator it receives a single candidate key for any window inside one 30-day tile, so a digest signed by any of the other keys valid in that period has no matching candidate and validation fails with "public key not found" even though the window is correct; a client that enumerates keys per rotation period also sees a key count and rotation boundaries that are an artifact of the emulator's grid (midnight-aligned, exactly one per 30 days) rather than of the schedule it is supposed to report.

Fix: the ListPublicKeys handler's key-schedule derivation — the window-to-key selection must return every key whose validity range overlaps the requested window, drawn from a schedule that admits several keys valid over the same instants and whose validity bounds are per-key rotation instants rather than offsets of one fixed 30-day grid anchored at the API-version date. Serialization of PublicKey itself is fine (the one key returned is well-formed); the defect is in how many keys the handler derives and from what schedule.

## Evidence
Fixture cloudtrail-lookup-events-and-public-keys, step task#2, operation ListPublicKeys, verdict mismatch. Expected status 200, actual status 200 — the divergence is wholly in the body.

Expected (recorded AWS response): PublicKeyList with 4 entries, each a PublicKey{Fingerprint, ValidityStartTime, ValidityEndTime, Value}; the validity ranges are ~30-day spans starting at arbitrary instants and overlapping each other (two entries' ranges differ by a single second; another begins ~20 days earlier).

Actual (emulator): PublicKeyList with 1 entry. Replay reports:
  $.PublicKeyList[0]: differing key (emulator's ValidityStartTime/ValidityEndTime are a 30-day grid tile aligned to 00:00:00 / 23:59:59, and its Value/Fingerprint are derived rather than real key material)
  $.PublicKeyList[1]: missing (got None)
  $.PublicKeyList[2]: missing (got None)
  $.PublicKeyList[3]: missing (got None)
Divergence key: service=cloudtrail|ListPublicKeys|status=200->200|keys=$.PublicKeyList[0],$.PublicKeyList[1],$.PublicKeyList[2],$.PublicKeyList[3]

Model evidence: Smithy ListPublicKeys doc — "Returns all public keys whose private keys were used to sign the digest files within the specified time range"; ListPublicKeysResponse.PublicKeyList doc — "Contains an array of PublicKey objects. The returned public keys may have validity time ranges that overlap." Errors modelled: InvalidTimeRangeException / InvalidTokenException / OperationNotPermittedException / UnsupportedOperationException (all HTTP 400) — none is raised here and none should be; the call legitimately succeeds with 200.

Emulator evidence: services/service-com-amazonaws-cloudtrail-cloudtrail-20131101/src/ops/list_public_keys.rs — keys_in_window() (one key per tile, first=period_of(from), last=period_of(to)), period_of(), KEY_SCHEDULE_START_MILLIS, KEY_VALIDITY_SPAN_MILLIS (30 days), validity_start_millis()/validity_end_millis() (tiles that abut rather than overlap), key_of()/modulus_of() (key bytes derived from region+period).

Note: the recorded Value/Fingerprint bytes and the exact rotation timestamps of one recording are account/Region/run-specific and are not themselves the requirement; the requirement this diverges on is that a window returns every overlapping-validity key (4 here, 1 served) and that validity ranges may overlap.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture cloudtrail-lookup-events-and-public-keys.
2. At step task#2 the fixture issues CloudTrail ListPublicKeys with a StartTime/EndTime window (a window shorter than 30 days, falling inside a single tile of the emulator's schedule).
3. Observe the response: HTTP 200 with PublicKeyList containing exactly one PublicKey whose ValidityStartTime/ValidityEndTime are a midnight-aligned 30-day span.
4. Compare with the recorded AWS response for the same step: HTTP 200 with four PublicKey entries whose validity ranges overlap one another and start at non-grid-aligned instants.
5. Equivalently, call ListPublicKeys twice with windows that differ only within one 30-day tile: the emulator returns the same single key for both, and never returns two keys whose validity ranges overlap, which the output member documents as possible.
