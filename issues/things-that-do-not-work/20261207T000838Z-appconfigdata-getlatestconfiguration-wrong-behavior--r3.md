Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 9ba6777f67b0f7fb3218b4d659fdb04e24f2019e

# A poll discards the live configuration it just read whenever the version STRING is unchanged, so an S3-backed profile deployed at the `null` version never delivers an overwrite to an existing session

_Filed: 2026-12-07T00:08:38Z_
_Operation: GetLatestConfiguration | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `9ba6777f67b0f7fb3218b4d659fdb04e24f2019e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

GetLatestConfiguration re-reads the configuration in force on every poll, then throws that fresh read away and re-serves the copy the session is already bound to whenever the two carry the same `version` string, and in the same breath reports "the client already has the latest version" (empty payload, no `Version-Label`) on the same string comparison.

Both decisions rest on one premise the handler states as a fact: that a `version` identifies CONTENT because "a version is immutable once written — neither AppConfig nor the source a profile points at rewrites one version's bytes". For a configuration profile whose `LocationUri` is `s3://<bucket>/<key>`, the version this crate stores is the S3 `VersionId` the deployment named. An object written into a bucket that is NOT versioning-enabled is stored with no id and is addressed as `null`, and a later write to that key REPLACES that version in place — the bytes behind the id `null` change while the id does not. Such a deployment is accepted: AppConfig's own pre-deployment gate only asks whether `object_version(key, "null")` resolves, which it does.

Consequence, for input the model allows (a poll token naming such a session): after the object is overwritten, every poll of the existing chain (a) resolves the live configuration, reads the NEW bytes, and then serves `Arc::clone(bound)` — the OLD bytes — and (b) computes `already_has_latest == true`, so the response carries an empty `Configuration` and no `VersionLabel`. The session is told forever that it already has the latest version while the configuration behind it has changed, and the bytes the handler actually read are dropped on the floor.

The crate contradicts itself here: StartConfigurationSession's own binding path (`resolve_deployed_triple`) reads the source content fresh and binds it, and a session's first poll always returns content (`last_served_version` is `None` before the first poll), so a session STARTED after the overwrite is served the NEW bytes at the very instant an older session is told "no change". Two readers of one configuration disagree about what is in force.

## Evidence

THE DISCARD AND ITS PREMISE — services/service-com-amazonaws-appconfigdata-appconfigdata/src/ops/get_latest_configuration.rs:479-492:
```
                // A configuration is identified by the VERSION it is, and a version is
                // immutable once written — neither AppConfig nor the source a profile points
                // at rewrites one version's bytes, its content type or its label — so a live
                // answer naming the version this session is already bound to IS that
                // configuration, and the existing binding is kept rather than a second copy of
                // the same bytes held for every token in the poll chain.
                Ok(live) => Resolution::Live(match &session.bound_configuration {
                    Some(bound) if bound.version == live.version => std::sync::Arc::clone(bound),
                    _ => std::sync::Arc::new(live),
                }),
```
and the "no change" verdict built from the same string, get_latest_configuration.rs:531:
```
        let already_has_latest = session.last_served_version.as_deref() == Some(&deployed.version);
```
with the empty answer it produces, get_latest_configuration.rs:625-635:
```
            configuration: Some(if already_has_latest {
                Vec::new()
            } else {
                deployed.content.clone()
            }),
...
            version_label: if already_has_latest { None } else { deployed.version_label.clone() },
```
THE SAME PREMISE ASSERTED IN THIS CRATE'S STATE MODULE — src/state.rs:920-928 (`ServedConfiguration::version`):
```
    /// Which configuration version this is, as [`Session::last_served_version`]
    /// records it: ... Either is immutable once written, so the
    /// value changes exactly when the content served changes — which is what makes "the
    /// client already has the latest version" a comparison of two stored values
```
WHAT THE VERSION IS FOR AN S3-BACKED PROFILE — services/service-com-amazonaws-appconfig-amazonappconfig/src/state/configuration_sources.rs:343-346:
```
        // WHICH version of the object answered: an S3 `VersionId` names one stored version
        // of a key for as long as that version is held, so the selector a deployment of an
        // object names IS that version's own identity.
        version: configuration_version.to_string(),
```
THE VERSION WHOSE BYTES ARE REWRITTEN IN PLACE — services/service-com-amazonaws-s3-amazons3/src/state/bucket.rs:2692-2700:
```
    /// What is left is the `null` version of a bucket that is not versioning-enabled:
    /// "Suspended … All objects added to the bucket receive the version ID null", so a
    /// write replaces it and a delete removes it, in place.
    pub(super) fn keeps_superseded(&self, key: &str) -> bool {
        self.versioning_enabled()
            || self.current_version(key).is_some_and(|held| held.version_id().is_some())
    }
```
and the write that performs the in-place replacement, bucket.rs:2623-2631:
```
        // The write adds an entry unless it replaces the key's current version in place,
        // which it does only when that version is not retained and there is one.
        let adds_version = retaining || self.current_version(key).is_none();
        let chain = self.versions.entry(key.to_string()).or_default();
        if adds_version {
            chain.insert(0, StoredVersion::Object(Box::new(object)));
        } else {
            chain[0] = StoredVersion::Object(Box::new(object));
        }
```
with no id minted for such a bucket (services/service-com-amazonaws-s3-amazons3/src/state/store.rs:1011-1013: `None => versioned.then(|| {`) and `null` naming exactly that version (services/service-com-amazonaws-s3-amazons3/src/state.rs:4704-4710:
```
    pub fn named_by(&self, version_id: &str) -> bool {
        match self.version_id() {
            Some(id) => id == version_id,
            None => version_id == NULL_VERSION_ID,
        }
    }
```
).
THE DEPLOYMENT IS ACCEPTED AT THAT VERSION — services/service-com-amazonaws-appconfig-amazonappconfig/src/state/configuration_sources.rs:388-396:
```
    // The existence of the version, and nothing else: the gate reads no bytes, so the
    // configuration is not copied out of the object store to decide a refusal.
    ...
    bucket.object_version(&object.key, configuration_version).is_none().then(s3_metadata_read_forbidden)
```
THE SIBLING PATH IN THIS CRATE THAT DISAGREES — src/state.rs:1059-1069 (`resolve_deployed_triple`, what a session MINT binds) reads the source content fresh:
```
    let configuration = pending
        .and_then(|pending| {
            source_content(engine, region, configuration_profile_identifier, pending).ok()
        })
        .map(Arc::new);
```
and src/state.rs:175-177 makes that session's first poll return content:
```
    /// [`ServedConfiguration::version`] names it; `None` before its first poll, so the
    /// first poll always returns content.
```
TEST COVERAGE — none: no test in services/service-com-amazonaws-appconfigdata-appconfigdata/tests covers an S3-backed configuration profile at all (a grep of that tree for `s3` matches only IAM policy strings and ARN-form identifier rows, e.g. tests/all/identifier_form_refusals.rs:396 `const AN_ARN: &str = "arn:aws:s3:::my-configuration-bucket";`), so the branch at get_latest_configuration.rs:489-491 that discards the live read is unexercised for a mutable source version.

## Steps to Reproduce

1. Boot the emulator with AppConfigData, the AppConfig control plane and S3 on one shared engine (as tests/all/configuration_session_poll.rs::Emulator does for the first two).
2. S3: CreateBucket `my-config`, and do NOT call PutBucketVersioning, so the bucket is not versioning-enabled. PutObject key `config.json` with body `{"feature":"on"}` — the version is stored with no id and is addressed as `null` (services/service-com-amazonaws-s3-amazons3/src/state/store.rs:1011-1013).
3. AppConfig: CreateApplication, CreateEnvironment, CreateConfigurationProfile with `LocationUri = s3://my-config/config.json`, a deployment strategy that reaches every target at once, then StartDeployment with `ConfigurationVersion = "null"` and wait for GetDeployment to report COMPLETE (the gate at configuration_sources.rs:388-396 accepts `null`).
4. AppConfigData: StartConfigurationSession over that triple, then GetLatestConfiguration with the InitialConfigurationToken. Observed and expected: 200 with `{"feature":"on"}` and a NextPollConfigurationToken T2.
5. S3: PutObject the SAME key `config.json` with body `{"feature":"off"}`. The `null` version's bytes are replaced in place (bucket.rs:2623-2631), its id stays `null`.
6. AppConfigData: GetLatestConfiguration with T2. Observed: 200 with an EMPTY Configuration payload and no Version-Label — the handler read `{"feature":"off"}` out of S3 and then served `Arc::clone(bound)` because `bound.version == live.version == "null"` (get_latest_configuration.rs:489-491), and reported `already_has_latest` (get_latest_configuration.rs:531). Repeat any number of times: the chain is never told the configuration changed.
7. AppConfigData: StartConfigurationSession over the same triple again and poll the new InitialConfigurationToken. Observed: 200 with `{"feature":"off"}` — so at one instant a new session is served the new bytes while the existing session is told it already has the latest, which is the crate's own binding path (state.rs:1059-1069) disagreeing with its poll path.
8. Control that must keep passing: the hosted-profile suites (tests/all/configuration_session_poll.rs, tests/all/next_poll_token_poll_rate.rs, tests/all/feature_flag_resolution.rs), where a hosted version number genuinely changes with the content.
