Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: f5a1e3a816278b43aa4a86c65c675adf816a3cd2

# A configuration deployed at an external-source SELECTOR (an SSM parameter label) is pinned by that selector string as its "version", so a poll serves the stale bound bytes and reports "the client already has the latest version" after the label moves

_Filed: 2026-12-06T08:19:57Z_
_Operation: StartConfigurationSession | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f5a1e3a816278b43aa4a86c65c675adf816a3cd2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

For a configuration profile whose bytes live at an EXTERNAL source, `crate::state::source_content` records the deployment's caller-supplied `configuration_version` STRING as the served configuration's identity (`ServedConfiguration::version`). Two decisions in this crate then treat that string as a content identity, on the stated assumption that a version is immutable:

1. `GetLatestConfiguration` DISCARDS the content it just read from the source and re-serves the copy the session is bound to whenever the version strings match (`Some(bound) if bound.version == live.version => Arc::clone(bound)`);
2. the same string decides `already_has_latest`, which blanks the payload and the `VersionLabel`.

That assumption does not hold for the external-source path, because the selector a deployment names at a Systems Manager parameter is "either the version number or the label used to retrieve the parameter value", and a LABEL is movable. Nothing refuses a label-shaped version either: AppConfig's pre-deployment source read (`configuration_sources::source_version_refusal`) checks only S3 locations and returns `None` for a parameter location, so `ConfigurationVersion: "prod"` is recorded as-is.

After the label is moved to a newer parameter version, every poll of the session reads the NEW bytes out of the parameter store (`source_content` -> `parameter_version` -> `record.select(Some("prod"))`), and then throws them away: the first poll of a session minted before the move serves the OLD bytes with HTTP 200 (branch 1), and every poll of a session that had already been served "prod" answers 200 with an empty payload and no version label (branch 2). The changed configuration is never delivered, and no later poll can ever deliver it, because the identity the comparison uses never changes again. This is a 200 computed from a stale cached copy rather than from the state the handler had in hand.

Filed against StartConfigurationSession because the defect is in the state-module helper `crate::state::source_content` (and the `ServedConfiguration::version` it mints), whose first caller is this operation's handler via `crate::state::resolve_deployed_triple` — that call is also where the stale copy that branch 1 re-serves is first bound into the session. The observable refusal/response is produced by `GetLatestConfiguration`, whose (GetLatestConfiguration, wrong-behavior) slot is already held by an unrelated open issue (20261202T200843Z, Corrupted vs Expired on the STEP 4 lookup).

## Evidence

THE RULE THIS CRATE STATES AND RELIES ON — services/service-com-amazonaws-appconfigdata-appconfigdata/src/state.rs:1132-1137 (doc of `source_content`):
```
/// A deployment of a profile whose `LocationUri` is not the hosted store names a version of
/// that SOURCE, so the content served is the content that source holds for that version,
/// described by that source's own media type — and the deployed version stays pinned, since
/// a later write at the source mints a new version and leaves the deployed one where it
/// was.
```
and src/state.rs:1177-1181, where the selector string becomes the configuration's identity:
```
            // Which configuration version this is: the SOURCE version the deployment
            // named, which is what a later deployment naming another version changes —
            // and so what makes "the client already has the latest version" a comparison
            // of two stored values for an external source too.
            version: configuration_version,
```

THE CODE THAT BREAKS IT (same tree, the store the helper above reads) — services/service-com-amazonaws-appconfig-amazonappconfig/src/state/configuration_sources.rs:206-209 and :246:
```
/// The identifier is read exactly as Parameter Store reads "the name or Amazon Resource
/// Name (ARN) of the parameter", through that service's own parse of it, and the version is
/// its own selector — "either the version number or the label used to retrieve the
/// parameter value" — so one spelling cannot resolve two ways between the two services.
```
```
    let Some(version) = record.select(Some(configuration_version)) else {
```
services/service-com-amazonaws-ssm-amazonssm/src/state.rs:1782-1793 (a non-numeric selector is a LABEL):
```
    /// A selector is "either the version number or the label used to retrieve the
    /// parameter value" (`Parameter$Selector`), so an all-digit selector names a
    /// version and anything else names a label.
    pub fn select(&self, selector: Option<&str>) -> Option<&ParameterVersionRecord> {
...
                Err(_) => self
                    .versions
                    .iter()
                    .find(|held| held.labels.contains(selector)),
```
and src/state.rs:1809-1814, which moves a label onto another version:
```
    /// Point `label` at the version `version` numbers, taking it off whatever other
    /// version of this parameter held it.
    ///
    /// That is the whole of the documented label rule: "You can't attach the same label
    /// to different versions of the same parameter ... You can move a label from one
    /// version of a parameter to another" (`LabelParameterVersion`)
```
NOTHING REFUSES A LABEL-SHAPED VERSION AT DEPLOY TIME — services/service-com-amazonaws-appconfig-amazonappconfig/src/state/configuration_sources.rs:343-350:
```
pub fn source_version_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    location_uri: &str,
    configuration_version: &str,
) -> Option<String> {
    let ConfigurationSource::S3Object(object) = source_of(location_uri) else {
        return None;
    };
```

THE TWO DECISIONS THAT GO WRONG — services/service-com-amazonaws-appconfigdata-appconfigdata/src/ops/get_latest_configuration.rs:477-486:
```
                // A configuration VERSION is immutable once written — it is what a deployment
                // names, and no operation rewrites its bytes, its content type or its label —
                // so a live answer naming the version this session is already bound to IS that
                // configuration, and the existing binding is kept rather than a second copy of
                // the same bytes held for every token in the poll chain.
                Ok(live) => Resolution::Live(match &session.bound_configuration {
                    Some(bound) if bound.version == live.version => std::sync::Arc::clone(bound),
                    _ => std::sync::Arc::new(live),
                }),
```
and :519-522:
```
        // STEP 3 — content is returned ONLY when the deployed version differs from
        // the one this session was last served. Both values are read out of state,
        // so "unchanged" is a comparison, never an assumption.
        let already_has_latest = session.last_served_version.as_deref() == Some(&deployed.version);
```
with the blanked answer at :611-621:
```
            configuration: Some(if already_has_latest {
                Vec::new()
            } else {
                deployed.content.clone()
            }),
            content_type: Some(deployed.content_type.clone()),
            version_label: if already_has_latest {
                None
            } else {
                deployed.version_label.clone()
            },
```

TEST COVERAGE — no test in this crate exercises a parameter-backed profile at all: `grep -n "ssm-parameter|label moved|parameter" services/service-com-amazonaws-appconfigdata-appconfigdata/tests` matches only `version_label` header assertions and `configuration_token` prose; the external-source coverage the crate has is S3-based (fixed issue 20261204T225546Z), where the selector is an immutable S3 `VersionId`, so the label case is unexercised and nothing pins the current behaviour.

## Steps to Reproduce

1. Boot the emulator with AppConfigData, the AppConfig control plane, and Systems Manager on one shared engine (as tests/all/configuration_session_poll.rs::Emulator does for AppConfigData + AppConfig).
2. Through Systems Manager: `PutParameter(Name="/fleet/my-config", Type="String", Value="C1")` (version 1), then `LabelParameterVersion(Name="/fleet/my-config", ParameterVersion=1, Labels=["prod"])`.
3. Through AppConfig: create an application and an environment, then `CreateConfigurationProfile(LocationUri="ssm-parameter:///fleet/my-config", Type="AWS.Freeform")`.
4. Through AppConfig: `StartDeployment(ConfigurationVersion="prod", ...)` with a strategy that reaches every target at once, and poll `GetDeployment` until it reports COMPLETE. The deployment records the selector string "prod" as its ConfigurationVersion (configuration_sources.rs:343-350 refuses nothing for a parameter location).
5. `StartConfigurationSession` over the triple -> InitialConfigurationToken T1. The session is bound here to `{content: "C1", version: "prod"}` (src/state.rs:1177-1181, via resolve_deployed_triple -> source_content).
6. Through Systems Manager: `PutParameter(Name="/fleet/my-config", Value="C2", Overwrite=true)` (version 2), then `LabelParameterVersion(Name="/fleet/my-config", ParameterVersion=2, Labels=["prod"])` — the label now points at C2 and the parameter store's `select(Some("prod"))` resolves to version 2 (ssm state.rs:1788-1793).
7. `GetLatestConfiguration(configuration_token=T1)`. Observed: 200 with the body `C1`. The handler read `C2` out of the parameter store, but src/ops/get_latest_configuration.rs:483-484 saw `bound.version == live.version` ("prod" == "prod") and re-served the bound copy instead.
8. Poll again with the rotated successor token. Observed: 200 with an EMPTY payload and no `Version-Label` header, because `already_has_latest` compares "prod" with "prod" (src/ops/get_latest_configuration.rs:522) — so the client is told it already has the latest configuration while the content in force is `C2`. No later poll of this session, and no freshly started session over the same triple, ever delivers `C2`.
9. Expected, per this crate's own rule at src/state.rs:1134-1136 ("the deployed version stays pinned, since a later write at the source mints a new version and leaves the deployed one where it was") and src/ops/get_latest_configuration.rs:519-521 ("content is returned ONLY when the deployed version differs ... 'unchanged' is a comparison, never an assumption"): the content a poll serves is the content the source holds for the deployed selector, and "unchanged" is decided against something that actually distinguishes `C1` from `C2`.
10. Controls that must keep passing: tests/all/configuration_session_poll.rs (hosted versions, where the version number IS immutable, still report content on the first poll, an empty payload on the unchanged second poll, and the new version on the third), and the S3-backed coverage from fixed issue 20261204T225546Z, where the selector is an immutable S3 VersionId.
