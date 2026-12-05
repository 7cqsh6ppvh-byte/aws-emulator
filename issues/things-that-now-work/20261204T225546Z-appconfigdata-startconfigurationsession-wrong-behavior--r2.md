Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: ba1179f0637580983dfe5f5851583f90de4588f4

# A configuration profile whose bytes live at an EXTERNAL source is bound and served without the profile's own `served_content` projection, so a feature-flags profile serves its raw authoring document

_Filed: 2026-12-04T22:55:46Z_
_Operation: StartConfigurationSession | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `ba1179f0637580983dfe5f5851583f90de4588f4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The appconfigdata data plane states, in three places of its own, that the bytes a consumer receives are not the stored bytes but what the configuration profile's `Type` makes of them (`ConfigurationProfile::served_content`): a freeform profile's bytes unchanged, a feature-flags profile's RESOLVED flag document rather than the authoring document.

`crate::state::served_in` implements that rule on ONE of its two branches. For a profile whose `LocationUri` is AppConfig's hosted store it builds the `ServedConfiguration` through `profile.served_content(&version.content)`. For a profile whose `LocationUri` points at any other store (`ssm-parameter://…`, `s3://…`) it hands back `PendingConfiguration::Source { location_uri, configuration_version }` carrying only the LOCATION — although `profile` is in scope on that very line — and `source_content` then builds the `ServedConfiguration` straight out of the source's bytes. `source_content` is not even given the profile: its only profile parameter is `configuration_profile_identifier: &str`, used to word a refusal message, so the projection the rule demands is structurally unreachable on that path.

Consequence, on input the control plane accepts: a configuration profile created with `Type = AWS.AppConfig.FeatureFlags` and an external `LocationUri` (nothing in `CreateConfigurationProfile` refuses that combination — the only cross-field rule it applies to `LocationUri` is the retrieval-role requirement) has its session bound by `StartConfigurationSession` to, and every `GetLatestConfiguration` poll served, the RAW authoring document — the `flags`/`values`/`version` envelope and the helper's `_createdAt`/`_updatedAt` bookkeeping — instead of the flag document a consumer of that profile is owed. The same profile backed by the hosted store serves the resolved document, so what a client receives depends on which STORE the bytes sit in rather than on the profile's `Type`, which is exactly what the rule says decides it.

StartConfigurationSession is named because its handler is the first that reaches this helper: `resolve_deployed_triple` -> `served_in` -> `source_content` produces the value it PERSISTS as `Session::bound_configuration`, so the wrong bytes are written into this service's own store at session mint and then handed to every token of the poll chain.

No comment, test or doc in the crate justifies the divergence; the Source branch simply never asks the profile.

## Evidence

THE RULE, stated in this crate — services/service-com-amazonaws-appconfigdata-appconfigdata/src/state.rs:831-837 (the field every served poll answers from):
```
pub struct ServedConfiguration {
    /// The configuration content a consumer of this profile receives for the in-force
    /// version, which is what the profile's `Type` makes of the stored bytes
    /// (`ConfigurationProfile::served_content`): a freeform profile's bytes unchanged, and
    /// for a feature-flags profile the resolved flag document rather than the authoring
    /// document the hosted version stores.
    pub content: Vec<u8>,
```

and again on the function the poll calls — src/state.rs:1004-1008:
```
/// What that version's stored bytes MEAN is the configuration profile's `Type`, so the
/// content handed back is the profile's own
/// `ConfigurationProfile::served_content` of them rather than the stored bytes: a
/// feature-flags profile stores an authoring document and serves the flag document
/// resolved from it.
```

and again in this crate's own test module — tests/all/feature_flag_resolution.rs:5-9:
```
//! The rule under test, which is about the profile's `Type` and not about any one
//! document: the bytes a configuration version stores are the AUTHORING document, and
//! what the data plane serves is what that profile Type makes of them. A freeform
//! profile's content is the configuration itself, so its bytes are served unchanged; a
//! feature-flags profile's content is a flag-authoring document, and what is served is
//! the flag document resolved from it
```

THE BRANCH THAT APPLIES IT — src/state.rs:1214-1221:
```
    Some(Ok(PendingConfiguration::Hosted(ServedConfiguration {
        // What the profile's `Type` makes of the stored bytes: the control plane owns that
        // rule, so the data plane asks the profile rather than deciding here.
        content: profile.served_content(&version.content),
```

THE SIBLING BRANCH THAT SKIPS IT, same function, with `profile` in scope (bound at src/state.rs:1172) — src/state.rs:1197-1204:
```
    if !matches!(
        configuration_sources::source_of(&profile.location_uri),
        configuration_sources::ConfigurationSource::Hosted
    ) {
        return Some(Ok(PendingConfiguration::Source {
            location_uri: profile.location_uri.clone(),
            configuration_version: deployment.configuration_version.clone(),
        }));
    }
```
and the construction it leads to — src/state.rs:1107-1112 and :1126-1139 (the helper is handed the profile's IDENTIFIER only, never the profile, so `served_content` cannot be asked):
```
fn source_content<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    configuration_profile_identifier: &str,
    pending: PendingConfiguration,
) -> Result<ServedConfiguration, UnresolvedResource> {
...
        Ok(source) => Ok(ServedConfiguration {
            content: source.content,
            content_type: source.content_type,
```

BOTH CALLERS OF THE SKIPPING PATH — src/state.rs:973-983 (StartConfigurationSession's mint, whose result is persisted as `Session::bound_configuration`) and src/state.rs:1068-1073 (the poll):
```
    let configuration = pending
        .and_then(|pending| {
            source_content(engine, region, configuration_profile_identifier, pending).ok()
        })
        .map(Arc::new);
```

CORROBORATION from the control plane that owns the projection (cited as context only) — services/service-com-amazonaws-appconfig-amazonappconfig/src/state.rs:2216-2219:
```
    /// Lives on the profile so every reader of a deployed configuration serves ONE answer:
    /// the AppConfigData data plane's poll and any other consumer of a deployed
    /// configuration cannot disagree about what a profile Type owes.
    pub fn served_content(&self, stored: &[u8]) -> Vec<u8> {
```
and the only cross-field rule `CreateConfigurationProfile` applies to `LocationUri`, which lets a feature-flags profile point at an external source — services/service-com-amazonaws-appconfig-amazonappconfig/src/ops/create_configuration_profile.rs:292-294:
```
        if crate::state::location_uri_requires_retrieval_role(&input.location_uri)
            && input.retrieval_role_arn.is_none()
```

TEST COVERAGE: the projection is pinned for HOSTED profiles only. tests/all/feature_flag_resolution.rs writes every case through `CreateHostedConfigurationVersion` (tests/all/feature_flag_resolution.rs:145-159), and no test in the suite creates a profile at an external source at all (`rg 'ssm-parameter|s3://|secretsmanager' tests/` -> no matches), so the Source branch's content is unexercised.

## Steps to Reproduce

1. Boot the emulator with AppConfigData, the AppConfig control plane and Systems Manager on one shared engine (as tests/all/configuration_session_poll.rs::Emulator does for the first two).
2. Through SSM: PutParameter Name="flags", Type="String", Value = a flag AUTHORING document, e.g. {"version":"1","flags":{"alpha":{"name":"alpha"}},"values":{"alpha":{"enabled":true}}} -> parameter version 1.
3. Through AppConfig: CreateApplication, CreateEnvironment, then CreateConfigurationProfile with Type="AWS.AppConfig.FeatureFlags", LocationUri="ssm-parameter://flags" and a RetrievalRoleArn (required for a non-hosted location, create_configuration_profile.rs:292).
4. StartDeployment for that triple with ConfigurationVersion="1" and a strategy that completes, then GetDeployment until State == COMPLETE.
5. StartConfigurationSession over the triple -> InitialConfigurationToken T. (The session is bound here: resolve_deployed_triple -> served_in -> source_content, src/state.rs:960-983.)
6. GetLatestConfiguration(ConfigurationToken=T).
7. Observed: the payload is the raw authoring document — {"version":"1","flags":{...},"values":{"alpha":{"enabled":true}}} — because src/state.rs:1126-1128 copies `source.content` through unchanged.
8. Expected, per src/state.rs:831-837, src/state.rs:1004-1008 and tests/all/feature_flag_resolution.rs:5-9: the resolved flag document {"alpha":{"enabled":true}}, exactly as the hosted branch serves it via `profile.served_content` at src/state.rs:1217 — the projection is decided by the profile's Type, not by which store its bytes live in.
9. Control that must keep passing: a FREEFORM profile at the same external source serves its bytes unchanged (served_content is the identity for a non-feature-flags profile, appconfig state.rs:2220-2222), and every hosted case in tests/all/feature_flag_resolution.rs keeps its current answer.
