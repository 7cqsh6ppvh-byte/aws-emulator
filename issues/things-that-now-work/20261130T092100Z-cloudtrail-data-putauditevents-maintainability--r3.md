Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 7547e90f7316e467eeda9761d4a14b924896fa25

# new_event_id hand-rolls a v4 UUID (sha2 digest + RFC 4122 bit-twiddling + hex grouping) though the `uuid` crate it already uses is in Cargo.lock with the v4 generator's dependencies

_Filed: 2026-11-30T09:21:00Z_
_Operation: PutAuditEvents | Class: maintainability_

> _Note: this issue was identified against the code base at commit `7547e90f7316e467eeda9761d4a14b924896fa25`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::new_event_id` — the only source of `AuditEventResultEntry$eventID`, called by the `PutAuditEvents` handler at src/ops/put_audit_events.rs:856 — builds a version-4 UUID by hand: it seeds a SHA-256 digest from `std::collections::hash_map::RandomState`, the monotonic clock and a process-wide mint counter, copies 16 of the 32 digest bytes, sets the version nibble and variant bits itself (`bytes[6] = (bytes[6] & 0x0f) | 0x40; bytes[8] = (bytes[8] & 0x3f) | 0x80;`), hex-codes them with the `hex` crate and then re-groups the 32 hex characters into 8-4-4-4-12 with a `format!` over five byte-index slices.

The SAME crate already reads that exact canonical rendering through the maintained `uuid` crate, twelve lines earlier: `is_channel_id` (src/state.rs:128-130) parses with `::uuid::Uuid::parse_str` and compares against `parsed.hyphenated().to_string()`. So the crate holds the uuid API for the READ of the canonical form and hand-writes the MINT of it — the two can drift (a change in what `hyphenated()` renders, or a slice index typo in the `format!`, is caught by neither side), and the crate's own stated principle for taking the dependency is that this form should not be hand-written.

`::uuid::Uuid::new_v4().hyphenated().to_string()` produces exactly the lowercase hyphenated v4 form this function documents as its contract, which makes the digest seeding, the nibble/variant arithmetic, the `[0..8]/[8..12]/…` slicing and the crate's whole `hex` dependency (state.rs:224 is its ONLY use anywhere in the crate) go away. `uuid` 1.29.3 is already a member of the workspace `Cargo.lock` WITH the `getrandom`/`rand` dependencies the v4 generator needs, so this is not a new dependency to the lockfile. Every response and every existing test stays unchanged: the tests pin only the modelled spelling and uniqueness.

## Evidence

The hand-rolled span — services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/src/state.rs:198-233:

```
pub fn new_event_id() -> String {
    use sha2::Digest as _;
    use std::hash::BuildHasher as _;

    let entropy = std::collections::hash_map::RandomState::new();
    let minted = EVENT_IDS_MINTED.fetch_add(1, Ordering::Relaxed);
    let mut hasher = sha2::Sha256::new();
    ...
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // Version 4 in the high nibble of octet 6 and variant 0b10 in the two high bits of
    // octet 8: what makes the value a well-formed v4 UUID rather than 16 loose bytes.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    let hex = ::hex::encode(bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32]
    )
}
```

Its own doc states the contract the crate already has an API for — src/state.rs:187-197: "A fresh `AuditEventResultEntry$eventID`: the id CloudTrail assigns to an event it ingested, in the lowercase hyphenated version-4 UUID form the service returns" and "with the version and variant nibbles then set as RFC 4122 section 4.4 specifies. Only those two nibbles and the hyphenation are written here".

The crate ALREADY reads that same form through `uuid` — src/state.rs:128-130:

```
fn is_channel_id(value: &str) -> bool {
    ::uuid::Uuid::parse_str(value).is_ok_and(|parsed| parsed.hyphenated().to_string() == value)
}
```

…whose doc states the principle the mint breaks — src/state.rs:124-127: "Read through the maintained `uuid` crate and compared against its canonical rendering, so only that one spelling passes". The dependency comment repeats it — Cargo.toml:39-41: "# Reads the canonical UUID form a channel id is minted in, so a channel ARN's resource suffix is held to that form rather than to a hand-written grammar" / `uuid = { version = "1" }`.

The replacement crate is already in the lockfile with the v4 generator's dependencies — Cargo.lock:25860-25869:

```
[[package]]
name = "uuid"
version = "1.29.3"
...
dependencies = [
 "getrandom 0.4.3",
 "js-sys",
 "md-5 0.10.6",
 "rand 0.10.4",
```

…and other workspace members already build it with that feature, e.g. services/service-com-amazonaws-cloudtrail-cloudtrail-20131101/Cargo.toml:49 `uuid = { version = "1", features = ["v4"] }`, with `::uuid::Uuid::new_v4().hyphenated().to_string()` used verbatim in sibling services (services/service-com-amazonaws-cloudcontrol-cloudapiservice/src/state.rs:1175).

The `hex` dependency exists only to serve this span — Cargo.toml:27-28: "# Hex-codes those bytes into the eventID's UUID form" / `hex = { workspace = true }`; a grep for `hex::` across the crate returns src/state.rs:224 and nothing else.

The caller — src/ops/put_audit_events.rs:856: `let event_id = crate::state::new_event_id();`

Test coverage that must stay unchanged, and which `Uuid::new_v4().hyphenated().to_string()` satisfies: tests/all/put_audit_events.rs:57-65 `is_modelled_event_id` ("True when `value` has the form the model gives `AuditEventResultEntry$eventID` (`@pattern ^[-_A-Za-z0-9]+$`, `@length 1..128`)"), asserted per event at tests/all/put_audit_events.rs:423-427, uniqueness across every call at tests/all/put_audit_events.rs:428-431 (`all_event_ids.insert(event_id.clone())`), and the round-trip through state at tests/all/put_audit_events.rs:1770 (`reported.latest_success_event_id.as_deref(), Some(event_id.as_str())`). No test asserts the digest, the byte layout or the `hex` coding.

## Steps to Reproduce

1. Open services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/src/state.rs and read `new_event_id` (lines 198-233): a SHA-256 digest is seeded from `RandomState`/clock/counter, 16 bytes are sliced out, the version nibble and variant bits are set by hand, and the hex string is re-grouped into 8-4-4-4-12 with five literal byte-index slices.
2. Scroll up twelve lines to `is_channel_id` (lines 128-130): the same canonical hyphenated UUID form is READ through `::uuid::Uuid::parse_str(...).hyphenated().to_string()`, i.e. the crate already depends on the API that mints it.
3. Confirm the replacement needs no new lockfile entry: `Cargo.lock:25860-25869` holds `uuid 1.29.3` with `getrandom`/`rand`, and sibling crates (e.g. services/service-com-amazonaws-cloudtrail-cloudtrail-20131101/Cargo.toml:49) already build it with `features = ["v4"]`.
4. Confirm the `hex` dependency is used for nothing else: grep for `hex::` in the crate returns only src/state.rs:224.
5. Replace the body of `new_event_id` with `::uuid::Uuid::new_v4().hyphenated().to_string()`, drop `hex` from Cargo.toml, and run the crate's test suite: tests/all/put_audit_events.rs:423-431 (modelled form + uniqueness) and :1770 (round-trip through `channel_ingestion`) still pass, and no response changes.
