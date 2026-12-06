Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 4668adf8afa3ba606740d9e216bd31dbb6c68e5a

# The tag-bounds refusal is picked by walking an unordered HashMap, so identical requests can earn different refusal messages

_Filed: 2026-12-03T01:25:19Z_
_Operation: TagResource | Class: error-response_

> _Note: this issue was identified against the code base at commit `4668adf8afa3ba606740d9e216bd31dbb6c68e5a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::tag_bounds_rejection_counted` — the one place this crate judges the per-entry tag bounds, reached from `TagResource` (twice) and from all four tag-on-create paths — walks the caller's tag map with `for (key, value) in tags`, where `tags` is a `std::collections::HashMap`, and returns the FIRST entry that breaks a bound. The refusal it builds embeds that entry's own character count (`one in the request carries {characters}` / `one in the request carries {}`), so WHICH clause is reported and WHICH number it states are decided by the map's iteration order.

A `std::collections::HashMap` is seeded per map with `RandomState`, so that order is arbitrary and differs between maps and between processes. A request carrying two violations of different clauses — an over-long key and an over-long value — is therefore answered with the key clause on one call and the value clause on another, and a request carrying two over-long keys of different lengths states a different character count each time, for byte-identical input.

This is the hazard the crate states twice as a rule it refuses to fall into. The sibling tag refusal's own doc says a tag map has no ordering a message may pick a representative key from, and the ETag helper says a `HashMap` iterates in an arbitrary order so hashing it directly would make the result depend on the iteration rather than on the tags; the other refusal walkers in the crate (multiview sources, manifest-name collision) go out of their way to state that their refusal is a function of the REQUEST and not of an iteration order. The bounds themselves, the sentences and the single-violation behaviour are not in question here — only which of several violating entries the message is built from. (Distinct from the already-fixed `TagResource` error-response issue, which was about judging the tag rules before the resource lookup rather than after.)

## Evidence

The rule the crate states for the sibling tag refusal — services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state.rs:582-584:
  "It states the RULE and names no key from the request: the refusal is about the
   namespace, not about which key happened to land in it, and a tag map carries no
   ordering a message could pick a representative key from."

The same hazard, stated again — src/state.rs:2976-2978 (`tag_fingerprint`):
  "A `HashMap` iterates in an arbitrary order, so hashing it directly would make the
   ETag depend on the iteration rather than on the tags."

And the rule the crate's other refusal walkers keep — src/state.rs:3590-3591 (`multiview_source_violation`): "The sources are walked in the order the request listed them, so the refusal is a function of the request and not of the store's iteration"; src/state.rs:3793-3796 (`manifest_name_collision`): "The set is walked in [`ManifestFamily::ALL`] order, so the refusal is a function of the request and not of which family the service happens to read first."

The code that breaks it — src/state.rs:525-551:
  `fn tag_bounds_rejection_counted(member_path: &str, tags: &HashMap<String, String>, ...)`
  `    for (key, value) in tags {`
  `        if let Some(rejection) = over_long_tag_key_rejection(member_path, key) {`
  `            return Some(rejection);`
  `        }`
  `        if value.chars().count() > MAX_TAG_VALUE_CHARS {`
  `            return refuse(format!("A tag value carries at most {MAX_TAG_VALUE_CHARS} characters; one in the request carries {}", value.chars().count()));`
and the per-key clause it delegates to — src/state.rs:508-519:
  `"A tag key carries at most {MAX_TAG_KEY_CHARS} characters; one in the request carries {characters}"`
The map type is std's — src/state.rs:40: `use std::collections::{BTreeMap, BTreeSet, HashMap};`

Callers of the two readings: src/ops/tag_resource.rs:216 (`submitted_tag_bounds_rejection`) and src/ops/tag_resource.rs:236 (`tag_bounds_rejection` on the merged map); src/ops/create_channel_group.rs:225; src/ops/create_channel.rs:386; src/ops/create_origin_endpoint.rs:387; src/ops/create_harvest_job.rs:286.

Test coverage: every existing case sends exactly ONE violating tag, so none pins which entry is chosen — tests/all/tag_key_character_bound.rs:107-119 (one over-long key per row) with tests/all/tag_key_character_bound.rs:180-184 asserting that "the refusal must state what the request sent ({characters} characters)", tests/all/tagging_arn_refusal_parity.rs:285 and tests/all/request_refusal_precedence.rs:155 (one over-long key each).

## Steps to Reproduce

1. Create a channel group so there is a taggable resource, and note its ARN.
2. POST /tags/{ResourceArn} (TagResource) with a tag map carrying TWO violations of different clauses: one tag whose KEY is 129 characters (bound 128) and another tag whose VALUE is 257 characters (bound 256).
3. Observe the 400 ValidationException message: it is either "A tag key carries at most 128 characters; one in the request carries 129" or "A tag value carries at most 256 characters; one in the request carries 257", depending on which entry the HashMap happened to yield first.
4. Repeat the identical request in a fresh emulator process (std HashMap seeds its RandomState per map, so the order changes) and observe the other clause being reported for the same input.
5. Repeat with two over-long KEYS of different lengths (129 and 200 characters): the trailing count the message states varies for byte-identical input.
6. The same happens on CreateChannelGroup / CreateChannel / CreateOriginEndpoint / CreateHarvestJob, which judge their tag-on-create map through the same helper.
