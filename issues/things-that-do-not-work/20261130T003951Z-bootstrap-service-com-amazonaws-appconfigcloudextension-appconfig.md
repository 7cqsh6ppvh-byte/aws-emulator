Issue-Severity: CRITICAL
Issue-Gap-Class: missing
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# Bootstrap the AppConfigCloudExtension (AppConfig) emulator

_Filed: 2026-11-30T00:39:51Z_
_Operation: service-com-amazonaws-appconfigcloudextension-appconfig | Class: missing_

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate is a fresh scaffold: both of this service's operations answer HTTP 501 and `src/state.rs` holds no state at all (`// TODO: add service-specific state fields`). This service is a pure read/data-plane surface — it has only two operations, both `@readonly`, and no create/update API — so the bootstrap slice is: a real configuration cache in state, seeded through the state API, served by both reads.

Happy path to implement, in order:

1. **Seed the Extension cache** (no AWS operation; this is the state-side entry point the tests use). Insert one or more cached configuration profiles into `ComAmazonawsAppconfigcloudextensionAppconfigState` through `crate::state::service_state(&*self.engine)` / the public state struct, keyed by `(application, environment, configuration)`. Without this there is nothing for the two reads to compute from, and a hardcoded body would be a hollow 200.
2. **GetConfiguration** — input `application` (1..64, required), `environment` (1..64, required), `configuration` (1..128, required). Output must be read from the cache entry: `content` (blob, required), `contentType` (string, required, e.g. `application/json`), `revision` (string, required) and `versionLabel` (string, present ONLY when the seeded version carries a label). Model: "A value that changes whenever the served content changes" — so `revision` must be stored per cache entry and must change when the seeded content changes, never be a constant or a random value per call. Repeated calls with unchanged state must return the SAME `revision` and the SAME `content` bytes.
3. **GetConfiguration for an unknown (application, environment, configuration) triple** — must not 501 and must not invent content. Answer the modeled `ValidationException` (400) or `AccessDeniedException` (403) deliberately; the point is that a miss is distinguishable from a hit.
4. **GetFlag** — input `application`, `environment`, `configuration`, `flag` (required, pattern `^[a-z][a-zA-Z\d_-]{0,63}$`) and optional `context` (map<string,string>, max 100 entries). Output computed from the SAME cached feature-flag profile that `GetConfiguration` serves: `enabled` (boolean, required), `variant` (string) and `attributes` (map<string, FlagAttributeValue> — a union of `string` | `number` | `boolean` | `stringList` | `numberList`, exactly one member set). Model: "For a profile with variants, the flag's rules are evaluated locally against the request context" and `context` is "The request context that the flag's variant rules are evaluated against" — so the seeded variant rules must actually be evaluated: two calls for the same flag with DIFFERENT `context` must be able to return different `variant`/`enabled`/`attributes`, and `context` must not be ignored.
5. **Consistency between the two reads** — the model says `GetConfiguration.content` is, "For a feature flag profile, the flags rendered as JSON without request context". The JSON blob returned by `GetConfiguration` and the per-flag answer returned by `GetFlag` must be derived from one stored profile, not from two independent literals, so they cannot disagree about a flag's default `enabled`/`attributes`.
6. **GetFlag for a flag key absent from the cached profile** — a deliberate modeled error, not a fabricated `enabled: false`.

Every response field above must be computed from the persisted cache entry. Hardcoded blobs, echoed inputs, constant `revision` strings, and `enabled: true` regardless of state are failures of this issue, not implementations of it.

## State Model

```
ComAmazonawsAppconfigcloudextensionAppconfigState {
    // the Extension's local cache, keyed by the three identifiers every op takes
    cache: HashMap<CacheKey, CachedConfiguration>,
}

CacheKey { application: String, environment: String, configuration: String }

CachedConfiguration {
    content: Vec<u8>,          // raw deployed bytes -> GetConfiguration.content
    content_type: String,      // -> GetConfiguration.contentType
    revision: String,          // -> GetConfiguration.revision; recomputed/bumped when content is reseeded
    version_label: Option<String>, // -> GetConfiguration.versionLabel, omitted when None
    flags: HashMap<String, CachedFlag>, // populated for feature-flag profiles
}

CachedFlag {
    key: String,                       // matches FlagKey pattern ^[a-z][a-zA-Z\d_-]{0,63}$
    enabled: bool,                     // default answer, no context
    attributes: HashMap<String, FlagAttributeValue>, // union: string|number|boolean|stringList|numberList
    variants: Vec<CachedVariant>,      // evaluated in order against GetFlag.context
}

CachedVariant {
    name: String,                      // -> GetFlag.variant
    rule: VariantRule,                 // matched against the context map
    enabled: bool,
    attributes: HashMap<String, FlagAttributeValue>,
}
```

Both handlers take the state lock, look up `CacheKey` from the input, and build their output from `CachedConfiguration` / `CachedFlag`. Neither writes: both are `@readonly`, so after any number of `GetConfiguration`/`GetFlag` calls the cache must be byte-for-byte unchanged.

## Evidence

All handlers are scaffolds and no state exists:

- `services/service-com-amazonaws-appconfigcloudextension-appconfig/src/ops/get_configuration.rs:4` — `//! SCAFFOLDED, NOT IMPLEMENTED: this operation answers HTTP 501 `NotImplemented` and`
- `services/service-com-amazonaws-appconfigcloudextension-appconfig/src/ops/get_configuration.rs:159` — `Err(crate::scaffolded::Scaffolded::not_implemented("GetConfiguration"))`
- `services/service-com-amazonaws-appconfigcloudextension-appconfig/src/ops/get_flag.rs` — same scaffold marker and 501 return (the only other op file besides `mod.rs`)
- `services/service-com-amazonaws-appconfigcloudextension-appconfig/src/state.rs:7-9` — `pub struct ComAmazonawsAppconfigcloudextensionAppconfigState {` / `    // TODO: add service-specific state fields` / `}`

Contract, from `OPERATIONS.md`:

- `OPERATIONS.md:3` — "2 operations from `smithy-model/com-amazonaws-appconfigcloudextension-appconfig.json`."
- `OPERATIONS.md:10-11` — "**Protocol:** `awsJson1_1`" / "**Request routing:** `POST /` with header `X-Amz-Target: AppConfig.<OperationName>`"
- `OPERATIONS.md:28-30` — "## GetConfiguration — **Traits:** @readonly — **Input:** `application` (string, len 1..64, required), `environment` (string, len 1..64, required), `configuration` (string, len 1..128, required) — **Output:** `content` (blob, required), `contentType` (string, required), `revision` (string, required), `versionLabel` (string)"
- `OPERATIONS.md:33-37` — "## GetFlag — **Traits:** @readonly — **Input:** ... `flag` (string, len 1..64, pattern ^[a-z][a-zA-Z\d_-]{0,63}$, required), `context` (map<string,string>, len ..100) — **Output:** `enabled` (boolean, required), `variant` (string), `attributes` (map<string,FlagAttributeValue>)"

Model documentation (smithy_query):

- GetConfiguration: "Returns the latest deployed configuration for an application, environment, and configuration profile, served from the Extension's local cache."
- GetConfiguration output `revision`: "A value that changes whenever the served content changes. Compare it with an earlier value to detect a change."
- GetConfiguration output `content`: "The deployed configuration's content. For a feature flag profile, the flags rendered as JSON without request context."
- GetFlag: "Returns one flag of a feature flag configuration profile from the Extension's local cache. For a profile with variants, the flag's rules are evaluated locally against the request context."
- GetFlagRequest member `context`: "The request context that the flag's variant rules are evaluated against."
- `FlagAttributeValue` (union): "A flag attribute value. Exactly one member is set, according to the attribute's type." with members `string`, `number`, `boolean`, `stringList`, `numberList`.
- Both operations declare the modeled errors `ValidationException` (400), `AccessDeniedException` (403), `ThrottlingException` (429), `InternalServerException` (500), `BadGatewayException` (502), `ServiceUnavailableException` (503) — so a cache miss has a modeled answer and need not be a 501.

## Steps to Reproduce

1. Seed the Extension cache through the state API: one entry for application `my-app`, environment `prod`, configuration `my-flags` with `contentType = application/json`, a JSON feature-flag body, `versionLabel = v1`, and a flag `enable_checkout` whose default is `enabled: false` plus a variant selected when context `tier = beta` yields `enabled: true, variant = beta, attributes = {discount: number(10)}`.
2. POST / with `X-Amz-Target: AppConfig.GetConfiguration` and body `{"application":"my-app","environment":"prod","configuration":"my-flags"}`. Expect 200 with `content` equal to the seeded bytes, `contentType` `application/json`, a non-empty `revision`, and `versionLabel` `v1`.
3. Repeat the same GetConfiguration call. Expect the IDENTICAL `content` and `revision` (no per-call randomness).
4. Reseed the same cache key with different content, then GetConfiguration again. Expect changed `content` AND a changed `revision`.
5. POST / with `X-Amz-Target: AppConfig.GetFlag` and body `{"application":"my-app","environment":"prod","configuration":"my-flags","flag":"enable_checkout"}`. Expect 200 with `enabled: false` (the seeded default) and no `variant`.
6. POST the same GetFlag with `"context":{"tier":"beta"}`. Expect 200 with `enabled: true`, `variant` `beta`, and `attributes` `{"discount":{"number":10}}` — proving `context` is evaluated, not ignored.
7. Assert the flag answer agrees with the JSON blob GetConfiguration returned for the same profile (same default `enabled`/attributes), proving both reads derive from one stored profile.
8. GetConfiguration and GetFlag for an unseeded triple (`application=nope`): expect a modeled 4xx error, not 501 and not fabricated content.
9. GetFlag for `flag=missing_flag` on the seeded profile: expect a modeled 4xx error, not `enabled: false` invented out of nothing.
10. Re-run every read in this script a second time and assert the cache is unchanged (both operations are `@readonly`).
