// SPDX-License-Identifier: CC0-1.0

//! One entry of the Extension's local cache: the configuration it holds for a triple,
//! the content both reads are computed from, and the revision derived from that content.

use std::collections::{BTreeMap, HashMap};

use sha2::{Digest, Sha256};

use super::flags::{CachedFlag, ResolvedFlag};

/// The media type a rendered feature flag document is served with: it IS a JSON
/// document, so a feature flag profile's `contentType` is not a free choice.
pub const JSON_CONTENT_TYPE: &str = "application/json";

/// The configuration the Extension currently holds for one triple.
#[derive(Debug, Clone)]
pub struct CachedConfiguration {
    /// The media type the deployed configuration declares, reported as `contentType`.
    content_type: String,
    /// The label of the deployed configuration version, when it carries one; reported
    /// as `versionLabel`, which is "present only when the version has a label".
    version_label: Option<String>,
    /// What this profile holds, which is what the served content is made of.
    profile: CachedProfile,
}

/// What a cached configuration profile holds.
///
/// A freeform profile's configuration IS its bytes; a feature flag profile's is its
/// flags, and the bytes a consumer receives are those flags rendered — "For a feature
/// flag profile, the flags rendered as JSON without request context". Keeping the flags
/// rather than a second copy of the document is what makes `GetConfiguration` and
/// `GetFlag` two views of ONE stored profile.
#[derive(Debug, Clone)]
pub enum CachedProfile {
    /// The deployed bytes, served unchanged.
    Freeform(Vec<u8>),
    /// The profile's flags, by flag key. Sorted, so the rendered document's key order
    /// is the flag keys' own and not an insertion order.
    FeatureFlags(BTreeMap<String, CachedFlag>),
}

impl CachedConfiguration {
    /// A freeform configuration: `content` served unchanged as `content_type`.
    pub fn freeform(content_type: impl Into<String>, content: impl Into<Vec<u8>>) -> Self {
        Self {
            content_type: content_type.into(),
            version_label: None,
            profile: CachedProfile::Freeform(content.into()),
        }
    }

    /// A feature flag configuration holding `flags`, served as a JSON document
    /// ([`JSON_CONTENT_TYPE`]).
    ///
    /// Two flags with one key are one flag: the document is keyed by flag key, so the
    /// last of them is what the profile configures for that key.
    pub fn feature_flags(flags: impl IntoIterator<Item = CachedFlag>) -> Self {
        Self {
            content_type: JSON_CONTENT_TYPE.to_string(),
            version_label: None,
            profile: CachedProfile::FeatureFlags(
                flags
                    .into_iter()
                    .map(|flag| (flag.key().to_string(), flag))
                    .collect(),
            ),
        }
    }

    /// Label the deployed version this configuration came from.
    #[must_use]
    pub fn with_version_label(mut self, version_label: impl Into<String>) -> Self {
        self.version_label = Some(version_label.into());
        self
    }

    /// The media type the configuration declares, reported as `contentType`.
    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    /// The version's label, reported as `versionLabel` when it has one.
    pub fn version_label(&self) -> Option<&str> {
        self.version_label.as_deref()
    }

    /// What this profile holds.
    pub fn profile(&self) -> &CachedProfile {
        &self.profile
    }

    /// The content a read serves: a freeform profile's bytes unchanged, and a feature
    /// flag profile's flags rendered as JSON with NO request context — every flag
    /// resolved exactly as `GetFlag` resolves it for a request that sent no context
    /// ([`CachedFlag::resolve`]), so the document and the per-flag answer cannot
    /// disagree.
    ///
    /// Derived on every read rather than stored beside the flags, so the bytes served
    /// always follow the flags the Extension currently holds.
    pub fn content(&self) -> Vec<u8> {
        match &self.profile {
            CachedProfile::Freeform(bytes) => bytes.clone(),
            CachedProfile::FeatureFlags(flags) => {
                let no_context = HashMap::new();
                let document: serde_json::Map<String, serde_json::Value> = flags
                    .iter()
                    .map(|(key, flag)| (key.clone(), flag.resolve(&no_context).document_entry()))
                    .collect();
                // `Value`'s own rendering, which is infallible: a document built from
                // flag keys and attribute values has no key that is not a string and no
                // value that cannot be written, so there is no failure to report here.
                serde_json::Value::Object(document).to_string().into_bytes()
            }
        }
    }

    /// The revision of the content this entry serves: "A value that changes whenever
    /// the served content changes. Compare it with an earlier value to detect a
    /// change."
    ///
    /// It is therefore a function OF that content — the SHA-256 digest of the bytes
    /// [`CachedConfiguration::content`] serves, hex-encoded — and not a counter or a
    /// per-call value: repeated reads of an unchanged entry report the same revision,
    /// and an entry re-polled with different content reports a different one without
    /// anything having to be kept in step by hand.
    ///
    /// A caller that already has the served bytes passes them to
    /// [`CachedConfiguration::revision_of`] rather than rendering them twice.
    pub fn revision(&self) -> String {
        Self::revision_of(&self.content())
    }

    /// The revision of `content`; see [`CachedConfiguration::revision`].
    pub fn revision_of(content: &[u8]) -> String {
        hex::encode(Sha256::digest(content))
    }

    /// The flag `key` of this profile, or `None` when the profile configures no such
    /// flag — which a freeform profile never does, since it configures no flags at all.
    pub fn flag(&self, key: &str) -> Option<&CachedFlag> {
        match &self.profile {
            CachedProfile::Freeform(_) => None,
            CachedProfile::FeatureFlags(flags) => flags.get(key),
        }
    }

    /// What the flag `key` answers for `context`, or `None` when the profile configures
    /// no such flag.
    pub fn resolved_flag(
        &self,
        key: &str,
        context: &HashMap<String, String>,
    ) -> Option<ResolvedFlag> {
        self.flag(key).map(|flag| flag.resolve(context))
    }

    /// Every flag key this profile configures, in key order; empty for a freeform
    /// profile.
    pub fn flag_keys(&self) -> Vec<&str> {
        match &self.profile {
            CachedProfile::Freeform(_) => Vec::new(),
            CachedProfile::FeatureFlags(flags) => flags.keys().map(String::as_str).collect(),
        }
    }
}
