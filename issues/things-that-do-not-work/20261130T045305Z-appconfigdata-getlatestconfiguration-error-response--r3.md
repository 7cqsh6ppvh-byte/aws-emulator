Issue-Severity: HIGH
Issue-Gap-Class: error-response
Issue-Commit: c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6

# A poll re-resolves a session identifier LIVE once the record its name was bound to is deleted, so a new record claiming the freed name silently takes the session over instead of the poll being refused ResourceNotFoundException

_Filed: 2026-11-30T04:53:05Z_
_Operation: GetLatestConfiguration | Class: error-response_

> _Note: this issue was identified against the code base at commit `c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A session's identifiers are "the ID or the name" of their level, and this crate's whole reason for keeping `NameBindings` is that a POLL must answer from the binding the session's own mint recorded rather than from whatever the control plane says carries the name now. `resolve_identifier` honours the binding only `if holds_id(bound)` — i.e. only while the record the name was bound to still EXISTS — and otherwise falls through to a live resolution by name (`by_name(identifier)`).

So when the bound record is DELETED and another record carries the same name, a poll of an ALREADY-ACTIVE session silently re-points to the claimant: the application name resolves to the new application id, and because the environment/configuration-profile bindings are scoped by the OLD application id they are not bound under the new scope either, so those two names are resolved live inside the claimant as well. `served_configuration` then reads the claimant's in-force deployment, and the poll path discards what it learned (`let (resolved, _learned) = …`), so every later poll repeats the live resolution.

Two wrong answers follow, neither of which is the one this crate owes:
* the triple RESOLVES, so the resolution is `Resolution::Live`, `restore_chain` CLEARS the withdrawal the deletion owed, and the poll answers 200 forever — instead of being served from the carried binding and then, one `WITHDRAWAL_SPAN` later, refused the modelled `ResourceNotFoundException` (404) naming the level that is gone, which is what the same deletion answers when nobody re-claims the name;
* WHAT the 200 carries is the claimant's configuration, not the session's: if the claimant's in-force version string differs from the session's `last_served_version` the poll serves the other record's bytes, content type and version label; if it matches (hosted version numbers start at 1 per profile, so a freshly re-created profile's first version is "1" just like the original's) `already_has_latest` is true and the poll answers an empty payload, telling the client "nothing changed" about a configuration that no longer exists.

The crate states the opposite rule in three places (quoted below) and its own `NameBindings` doc explicitly promises the binding keeps answering "even after another record takes the freed name" — a promise `resolve_identifier` keeps only while the bound record still exists. The crate's suite exercises the reclaim only for a name freed by a RENAME, where the original record is still held and `holds_id(bound)` is therefore true, so the deletion variant is untested.

## Evidence

THE CODE — the fall-through, services/service-com-amazonaws-appconfigdata-appconfigdata/src/state.rs:1240-1248:
```
    if holds_id(identifier) {
        return Some(identifier.to_string());
    }
    if let Some(bound) = bindings.bound_id(level, scope, identifier) {
        if holds_id(bound) {
            return Some(bound.to_string());
        }
    }
    let id = by_name(identifier)?;
```
reached by the POLL through src/state.rs:941-950, which also throws the live resolution away:
```
    let (resolved, _learned) = match resolve_in(
        &store,
        bindings,
        application_identifier,
        environment_identifier,
        configuration_profile_identifier,
    ) {
```

REPO SIDE 1 (kind B) — the rule the poll is documented to follow, src/state.rs:916-920 (`served_configuration`):
```
/// Reporting-only: the environment is brought up to whatever state the CLOCK already
/// owes it on a COPY, so a poll never writes to the control plane. The session's
/// identifiers are resolved through `bindings` exactly as the session's own mint
/// resolved them ([`resolve_deployed_triple`]), and a poll binds no name of its own: the
/// names it resolves were bound when the session was started.
```
(after the bound record is deleted, the name the poll resolves is NOT the one bound when the session was started — it is the claimant's).

REPO SIDE 2 (kind B) — the handler's own statement of the same rule, src/ops/get_latest_configuration.rs:421-424:
```
        // A name is resolved through the bindings the session's own mint recorded, not
        // against whatever the control plane says carries that name now, so renaming a
        // record does not redirect or break a session already polling it. The poll binds
        // nothing itself: a read must not change what a later caller sees.
```

REPO SIDE 3 (kind B) — the store's own promise, src/state.rs:288-295:
```
/// Which id each NAME this data plane has seen resolves to.
///
/// A session identifier is "the ID or the name" of its level. An id is immutable, so it
/// needs no binding; a name is not, so the first resolution of one is recorded here and
/// every later resolution of that name answers from the record it was bound to — even
/// after the control plane renames that record, and even after another record takes the
/// freed name, which therefore keeps answering for the record that held it rather than
/// for the one that holds it now.
```
directly contradicted by src/state.rs:1225-1230, the doc of the helper that resolves it:
```
/// 2. the binding this service already recorded for the name, for as long as the record
///    it was bound to is still there — so a control-plane rename neither breaks the name
///    nor hands it to whatever record claims it next;
/// 3. the control plane's current records, by name — the first resolution of a name, and
///    the only one that LEARNS a binding (which is also how a binding whose record is
///    gone gives way to the record that holds the name now).
```

REPO SIDE 4 (kind B) — the answer the deletion is documented to produce, which the live fall-through bypasses, src/ops/get_latest_configuration.rs:9-21:
```
//! session is re-authorised — resolving the triple is what STARTING a session does — so a
//! triple that store no longer resolves (a level of the hierarchy that has been deleted,
//! or a profile with nothing in force in that environment) does not refuse the poll that
//! follows the edit … That first withdrawn poll is what makes
//! the refusal due, one [`crate::state::WITHDRAWAL_SPAN`] later … and from then on the poll is
//! refused with the modelled
//! `ResourceNotFoundException` for the resource that is gone
```
and the clearing of that deadline on the live branch, src/ops/get_latest_configuration.rs:537-541:
```
            next_session.withdrawal_due_at = match resolution {
                Resolution::Live(_) => {
                    state.restore_chain(&session.chain);
                    None
                }
```

TEST COVERAGE — the deletion answer this bypasses IS pinned, for a name nobody re-claims: tests/all/deletion_does_not_break_a_bound_session.rs:200-207 (environment deleted after a poll):
```
        withdrawn: Withdrawn {
            resource_type: "Environment",
            referenced_by: Some("EnvironmentIdentifier"),
        },
```
and the reclaim suite only frees a name by RENAMING the holder, so the bound record still exists and `holds_id(bound)` is true — tests/all/name_bindings_survive_renames.rs:280-283:
```
        // A NEW record claims the freed name and deploys a configuration of its own. The
        // freed name still answers for the record that held it — never for the claimant,
        // which is reachable by its own id and names only.
        let claimant = reclaim(&emulator, &original, level).await;
```
with its stated rule at :9-10 ("neither breaks the freed name (it keeps serving the record that held it, for a new session and for one already polling) nor hands it to the record that claims it next"). No test deletes the bound record and then lets another record take its name, so the divergence is untested.

## Steps to Reproduce

1. Boot the emulator with AppConfigData and the AppConfig control plane on one shared engine (as tests/all/configuration_session_poll.rs::Emulator does).
2. Through AppConfig: CreateApplication Name="MyApp" (id A1), CreateEnvironment Name="Prod", CreateConfigurationProfile Name="MyProfile" (hosted), CreateHostedConfigurationVersion with content X, and StartDeployment with an instant strategy until GetDeployment reports COMPLETE.
3. Call StartConfigurationSession {ApplicationIdentifier:"MyApp", EnvironmentIdentifier:"Prod", ConfigurationProfileIdentifier:"MyProfile"} -> T1; call GetLatestConfiguration(T1) -> 200 with content X and successor T2. The session is now bound to A1 and the name "MyApp" is bound to A1.
4. Through AppConfig: delete that application (DeleteHostedConfigurationVersion/DeleteConfigurationProfile/DeleteEnvironment/DeleteApplication for A1), then CreateApplication Name="MyApp" again (new id A2) with an environment "Prod", a hosted profile "MyProfile", a hosted configuration version with DIFFERENT content Y, and deploy it until GetDeployment reports COMPLETE.
5. Wait longer than crate::state::WITHDRAWAL_SPAN (3s) and call GetLatestConfiguration(T2).
6. Observed: 200. resolve_identifier finds "MyApp" is not an id, finds the binding -> A1, finds A1 no longer held, and resolves "MyApp" live to A2; "Prod" and "MyProfile" are then resolved live inside A2 (their bindings are scoped to A1). The resolution is Live, so restore_chain clears the withdrawal the deletion owed and the poll serves A2's configuration — content Y when A2's version string differs from the session's last_served_version, or an EMPTY payload with no Version-Label when both are "1" (a re-created profile's first hosted version), i.e. 'nothing changed'.
7. Expected, per src/ops/get_latest_configuration.rs:9-21 and the rule tests/all/deletion_does_not_break_a_bound_session.rs pins: the first poll after the deletion is served from the carried binding, and from WITHDRAWAL_SPAN later every poll of the chain is refused 404 ResourceNotFoundException with ResourceType "Application" and ReferencedBy {"ApplicationIdentifier":"MyApp"} — exactly the answer the same deletion produces when no new record claims the freed name.
8. Control: repeat steps 1-5 but RENAME A1 to "Old" instead of deleting it before creating the claimant. The poll then keeps serving A1's configuration (tests/all/name_bindings_survive_renames.rs), so whether an active session is taken over by a stranger depends only on whether the holder was renamed or deleted.
