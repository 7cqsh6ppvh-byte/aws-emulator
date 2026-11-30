Issue-Severity: CRITICAL
Issue-Gap-Class: missing
Issue-Commit: 211173ea9fbc73d281473be93f15705861c1c902

# Bootstrap the service-com-amazonaws-cloudextensions-controlplane emulator

_Filed: 2026-11-30T07:15:35Z_
_Operation: service-com-amazonaws-cloudextensions-controlplane | Class: missing_

> _Note: this issue was identified against the code base at commit `211173ea9fbc73d281473be93f15705861c1c902`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every one of the 16 operations in this crate is an untouched scaffold that answers HTTP 501 `NotImplemented` and holds no state, so no client workflow works at all. Implement a FIRST stateful slice covering the core profile/profile-entry lifecycle (restJson1 wire protocol, sigv4 name `cloudextensions`).

Happy path to implement, in order (fields from OPERATIONS.md):

1. **ListExtensions** — `GET /extensions`. Input `maxResults` (1..100), `nextToken`. Output `items: list<ExtensionSummary>` (required) + `nextToken`. The extension catalog is read-only service data: seed a small catalog at state init (e.g. `aws:secretsmanager` with `displayName`, `arn`, `version`, `releasedAt`) and page over it from that seeded state — do not return a hardcoded body independent of the store, and honour `maxResults`/`nextToken`.
2. **CreateProfile** — `POST /profiles -> 201`. Input `name` (required, `^[a-z][a-z0-9]+([_-][a-z0-9]+)*$`), `description`, `extensionDefaults` (ExtensionDefaults{executionRole, interfaceDefaults}), `tags`, `clientToken` (@idempotencyToken). Must mint and PERSIST a profile: generate `id` matching `^[a-z0-9]{10,63}$`, build `arn` matching `^arn:[a-z0-9-]+:cloudextensions:[a-z0-9-]*:([0-9]{0,12}|aws):[a-z]+/[a-zA-Z0-9/_:-]+$`, set `createdAt`/`updatedAt` (equal on create, per ProfileSummary.updatedAt doc: "Equal to createdAt until the first update."), `entryCount` = 0. A second CreateProfile with the same `name` must return ConflictException (409).
3. **CreateProfileEntry** — `POST /profiles/{profileIdentifier}/entries -> 201`. Input `extensionIdentifier` (required), optional `name`, `description`, `interfaces`, `executionRole`, `versionPolicy`, `settings` (document), `approve`, `tags`. Resolve `profileIdentifier` by id OR name (the label pattern allows both). Unknown profile or unknown extension -> ResourceNotFoundException (404). Store the entry under the profile and compute the output from stored state: `id`, `arn`, `profileId`, `profileName` from the owning profile, `extensionId`/`extensionDisplayName` from the seeded catalog entry, `latestVersion` from the catalog, `resolvedVersion` from `versionPolicy`/latest, `name` defaulted from the extension id's name part (ProfileEntrySummary.name: "Defaults to the name in the extension's id."), `inherited` from the profile's `extensionDefaults`, `effectiveSettings` from the submitted `settings` merged over the inherited defaults, `createdAt`==`updatedAt`. Must increment the owning profile's `entryCount`.
4. **GetProfileEntry** — `GET /profiles/{profileIdentifier}/entries/{identifier}`. Must return byte-for-byte the same stored entry CreateProfileEntry produced (same `id`, `arn`, `profileId`, `extensionId`, `effectiveSettings`, timestamps); unknown profile or entry -> ResourceNotFoundException (404).
5. **GetProfile** / **ListProfiles** — `GET /profiles/{identifier}` and `GET /profiles`. GetProfile returns the persisted profile with `entryCount` reflecting the entries actually stored (1 after step 3). ListProfiles returns `items: list<ProfileSummary>` from the store, honouring the optional `name` filter and `maxResults`/`nextToken`.
6. **DeleteProfileEntry** then **DeleteProfile** — `DELETE .../entries/{identifier} -> 204` and `DELETE /profiles/{identifier} -> 204`. Deleting the entry must decrement `entryCount`; deleting the profile must remove it so a subsequent GetProfile returns ResourceNotFoundException (404). Both are @idempotent.

No canned, echoed or zeroed responses: each of these handlers must read and write the shared store reached via `crate::state::service_state(&*self.engine)` (see README.md "State"), and every id/arn/timestamp it returns must come from the stored record, not be re-minted per call. Operations outside this slice (GetExtension, ListExtensionVersions, UpdateProfile, UpdateProfileEntry, ListProfileEntries, TagResource/UntagResource/ListTagsForResource) may stay 501 and will be filed as individual gap issues.

## State Model

In `src/state.rs`, on `ComAmazonawsCloudextensionsControlplaneState`:

- `extensions: BTreeMap<String /*extensionId, e.g. "aws:secretsmanager"*/, Extension>` — seeded, read-only catalog.
  - `Extension { id: String, display_name: String, arn: String, versions: Vec<ExtensionVersion> }`
  - `ExtensionVersion { version: String /*semver*/, overview: Option<String>, documentation_link: Option<String>, release_notes: Option<String>, released_at: DateTime, configuration: Option<ExtensionConfiguration> }` (latest = max semver).
- `profiles: BTreeMap<String /*profile id*/, Profile>` plus `profile_names: BTreeMap<String /*name*/, String /*id*/>` for name-based lookup and the CreateProfile name conflict.
  - `Profile { id: String, name: String, arn: String, description: Option<String>, extension_defaults: Option<ExtensionDefaults>, tags: BTreeMap<String,String>, created_at: DateTime, updated_at: DateTime, entries: BTreeMap<String /*entry id*/, ProfileEntry>, entry_names: BTreeMap<String /*entry name*/, String /*entry id*/>, client_tokens: BTreeMap<String /*clientToken*/, String /*created id*/> }`
  - `entry_count` is DERIVED from `entries.len()` — never stored twice.
- `ProfileEntry { id: String, name: String, arn: String, profile_id: String, extension_id: String, version_policy: Option<VersionPolicy>, settings: Option<Document>, interfaces: BTreeMap<String, InterfaceOptions>, execution_role: Option<String>, approved_capabilities: BTreeMap<String, CapabilityDefinition>, description: Option<String>, tags: BTreeMap<String,String>, created_at: DateTime, updated_at: DateTime }`
  - `extension_display_name`, `latest_version`, `resolved_version`, `inherited` and `effective_settings` are computed at read time from `extensions` + the owning `Profile.extension_defaults`, so they cannot drift from the catalog.
- `tags` live on the owning `Profile`/`ProfileEntry` record keyed by its ARN, so the later TagResource slice resolves an ARN to the same record.

Done = an integration test that runs steps 1-6 end-to-end and asserts response bodies (not just 2xx): the created profile's `id`/`arn` reappear from GetProfile, `entryCount` goes 0 -> 1 -> 0, GetProfileEntry echoes the stored entry including `extensionDisplayName` from the catalog, and GetProfile after DeleteProfile is a 404 ResourceNotFoundException.

## Evidence

All 16 handlers are unmodified scaffolds — `grep -rn '^//! SCAFFOLDED, NOT IMPLEMENTED:' services/service-com-amazonaws-cloudextensions-controlplane/src/ops/` matches every file, e.g. services/service-com-amazonaws-cloudextensions-controlplane/src/ops/create_profile.rs:4: "//! SCAFFOLDED, NOT IMPLEMENTED: this operation answers HTTP 501 `NotImplemented` and" (same at get_profile.rs:4, create_profile_entry.rs:4, get_profile_entry.rs:4, list_profiles.rs:4, list_extensions.rs:4, delete_profile.rs:4, delete_profile_entry.rs:4).

README.md:38-42: "Every generated stub starts out **scaffolded, not implemented**: it is fully typed and registered, and it answers **HTTP 501 `NotImplemented`** until you write it."

Contract for the slice, from OPERATIONS.md:
- OPERATIONS.md:75-78 (CreateProfile): "**Route:** `POST /profiles -> 201`" / "**Output:** `id` (string, pattern ^[a-z0-9]{10,63}$, required), `name` ..., `arn` ..., `entryCount` (integer, required), `createdAt` (timestamp, required), `updatedAt` (timestamp, required)" / "**Errors:** `ConflictException (HTTP 409)` ...".
- OPERATIONS.md:114-117 (CreateProfileEntry): "**Route:** `POST /profiles/{profileIdentifier}/entries -> 201`" with required `extensionIdentifier` and outputs "`profileId` ... required), `profileName` ... required), `extensionId` ... required), `extensionDisplayName` ... required), `resolvedVersion`, `latestVersion`, `effectiveSettings` (document), `inherited` (ExtensionDefaults)"; errors include `ResourceNotFoundException (HTTP 404)`.
- OPERATIONS.md:121-125 (GetProfileEntry): "**Route:** `GET /profiles/{profileIdentifier}/entries/{identifier}`", @readonly, same output shape — so it must read back what Create stored.
- OPERATIONS.md:98-102 (DeleteProfile): "**Route:** `DELETE /profiles/{identifier} -> 204`", @idempotent, errors `ResourceNotFoundException (HTTP 404)`.
- OPERATIONS.md:59-63 (ListExtensions): "@paginated(inputToken=nextToken, outputToken=nextToken, items=items)", `maxResults` (integer, range 1..100).

Smithy docs grounding the derived fields (smithy_query shape ProfileSummary / ProfileEntrySummary): ProfileSummary.entryCount doc "The number of entries in this profile."; ProfileSummary.updatedAt doc "When the profile was last updated. Equal to createdAt until the first update."; ProfileEntrySummary.name doc "The name of the profile entry, unique within the profile. Defaults to the name in the extension's id."; ProfileEntrySummary.latestVersion doc "The extension's latest released version, whether or not the entry's version policy selects it."

No test exercises any of this today: tests/all/ contains only `state_roundtrip.rs`, "compiled example of the state API" (README.md:20-22).

## Steps to Reproduce

1. Start the emulator and point an AWS SDK/CLI client for `cloudextensions` at it.
2. `GET /extensions` (ListExtensions) — expect 200 with a non-empty `items` list from the seeded catalog; currently 501 NotImplemented.
3. `POST /profiles` with `{"name":"demo-profile","description":"bootstrap demo","extensionDefaults":{"executionRole":"arn:aws:iam::123456789012:role/ext"}}` — expect 201 with `id` matching ^[a-z0-9]{10,63}$, an `arn`, `entryCount`:0 and `createdAt`==`updatedAt`.
4. `POST /profiles/demo-profile/entries` with `{"extensionIdentifier":"aws:secretsmanager","settings":{"k":"v"}}` — expect 201 with `profileName`:"demo-profile", `extensionDisplayName` from the catalog, `latestVersion` set, and `effectiveSettings` containing the submitted settings.
5. `GET /profiles/demo-profile/entries/{id}` — expect 200 returning the identical stored entry (same id/arn/createdAt).
6. `GET /profiles/demo-profile` — expect `entryCount`:1 and the same id/arn as step 3; `GET /profiles` must list the profile.
7. `POST /profiles` again with `{"name":"demo-profile"}` — expect 409 ConflictException.
8. `DELETE /profiles/demo-profile/entries/{id}` — expect 204, then `GET /profiles/demo-profile` must report `entryCount`:0.
9. `DELETE /profiles/demo-profile` — expect 204, then `GET /profiles/demo-profile` must return 404 ResourceNotFoundException and `GET /profiles` must no longer list it.
