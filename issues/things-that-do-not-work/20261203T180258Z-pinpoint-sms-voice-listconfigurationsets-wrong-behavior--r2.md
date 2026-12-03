Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3ad5b3e3ddc85bff53615146429421ff593973ab

# Configuration sets are stored region-agnostically, so ListConfigurationSets reports sets of every region and a cross-region create is a 409

_Filed: 2026-12-03T18:02:58Z_
_Operation: ListConfigurationSets | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3ad5b3e3ddc85bff53615146429421ff593973ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model states twice that this listing is scoped to the region the call was made in, and the handler's own sibling states the same scope for the uniqueness rule it enforces. The crate's store has no region component at all: `configuration_sets` is one `BTreeMap<String, ConfigurationSet>` keyed by the bare name, `ConfigurationSet` carries no region field, and `ListConfigurationSets::handle` discards the request context (`let _ = ctx;`) that carries the SigV4 credential scope, filtering the keys only by the resume cursor.

Two observable consequences of the one root cause (the state module's key space):

1. A set created by a request signed for `us-east-1` is reported by `ListConfigurationSets` signed for `eu-west-1`, although the operation doc says the listing is of the sets "in the current region".
2. `CreateConfigurationSet` refuses a second create of the same name with `AlreadyExistsException` (409) even when the two creates are signed for different regions — the opposite of the rule its own comment states ("unique within an account and region"), which is the stated justification for answering 409 there. The same global keying also lets `DeleteConfigurationSet` / `GetConfigurationSetEventDestinations` / `UpdateConfigurationSetEventDestination` reach, mutate and delete a set created under a different region's credential scope.

No comment, constant or test in the crate justifies a region-agnostic store: the only two places the word "region" appears in the crate's own prose (the create handler's comment and the lifecycle suite's RULE) both assert the per-region scope, and the lifecycle suite drives a single region (`https://sms-voice.us-east-1.amazonaws.com`, credential scope `.../us-east-1/sms-voice/...`), so nothing pins the cross-region behaviour the code actually has.

## Evidence

Smithy (model text stating the behaviour):
- `smithy_query(query="doc",shape="ListConfigurationSets")` -> "List all of the configuration sets associated with your Amazon Pinpoint account in the current region."
- `smithy_query(query="doc",shape="ListConfigurationSetsResponse",member="ConfigurationSets")` -> "An object that contains a list of configuration sets for your account in the current region."

Handler/state doing the opposite:
- services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/state.rs:40-46 — "/// Configuration sets keyed by `ConfigurationSetName`." ... `pub configuration_sets: BTreeMap<String, ConfigurationSet>,` (no region in the key), and state.rs:84-95 `pub struct ConfigurationSet { pub name: String, pub created_at: SystemTime, pub event_destinations: BTreeMap<String, EventDestinationRecord> }` — no region member.
- services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops/list_configuration_sets.rs:175 — `let _ = ctx;` (the request parts, which carry the SigV4 credential scope, are discarded) and lines 258-262 — `let mut remaining = store.configuration_sets.keys().filter(|name| resume_after.as_deref().is_none_or(|after| name.as_str() > after));` — the resume cursor is the only filter applied to the keys.

Repo's own contradicting statement (kind B):
- services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops/create_configuration_set.rs:194-203 — "// A configuration set name is unique within an account and region, so a second\n// create of the same name is a conflict, not an idempotent no-op." immediately above `if store.configuration_sets.contains_key(&name) { return Err(...AlreadyExistsException...) }`, which keys on the name alone, so the conflict is raised across regions too.
- services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/tests/all/configuration_set_lifecycle.rs:232 — "/// RULE: a configuration set name is unique per account and region, so creating one" — while the suite's only request builder signs every call for one region (configuration_set_lifecycle.rs:77-82: `.uri(format!("https://sms-voice.us-east-1.amazonaws.com{path}"))` and `Credential=AKIDEXAMPLE/20260101/us-east-1/sms-voice/aws4_request`), so no test covers a second region.

## Steps to Reproduce

1. Mount `EmulatedService` on the router over one `engine::InMemoryEngine` and grant the account the legacy-surface entitlement the way the suites do (`engine.state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>().lock().legacy_surface_entitled = true;`).
2. POST /v1/sms-voice/configuration-sets with {"ConfigurationSetName":"demo-set"} signed for us-east-1 (credential scope `.../us-east-1/sms-voice/aws4_request`) -> 200.
3. GET /v1/sms-voice/configuration-sets signed for eu-west-1 -> observe `ConfigurationSets` containing "demo-set"; the operation doc says the listing is of the sets "in the current region".
4. POST /v1/sms-voice/configuration-sets with {"ConfigurationSetName":"demo-set"} signed for eu-west-1 -> observe 409 AlreadyExistsException, although create_configuration_set.rs:194 states the name is "unique within an account and region".
5. DELETE /v1/sms-voice/configuration-sets/demo-set signed for eu-west-1 -> 200, and the set created under us-east-1 is gone from the us-east-1 listing.
