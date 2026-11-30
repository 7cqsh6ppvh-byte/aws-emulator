// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-appconfigcloudextension-appconfig service.
//!
//! AWS Cloud Extensions serves AppConfig's two reads out of the Extension's own LOCAL
//! CACHE — "The Extension keeps the cache current by polling AWS AppConfig in the
//! background, so repeated calls don't call AWS AppConfig" (`GetConfiguration`) — so
//! what this service owns is that cache:
//! [`ComAmazonawsAppconfigcloudextensionAppconfigState::cache`], one
//! [`CachedConfiguration`] per [`CacheKey`], the (application, environment,
//! configuration profile) triple every operation of this service is addressed by.
//!
//! Neither operation writes: both are `@readonly`, and what fills the cache is the
//! Extension's background poll of AppConfig rather than any request a client makes. The
//! poll has no operation of its own in this service's model, so the cache is written
//! through this state API ([`ComAmazonawsAppconfigcloudextensionAppconfigState::put_configuration`])
//! and read by both handlers through
//! [`ComAmazonawsAppconfigcloudextensionAppconfigState::configuration`].
//!
//! ONE stored profile answers both reads. A feature flag profile stores its flags
//! ([`CachedProfile::FeatureFlags`]), and the document `GetConfiguration` serves is
//! RENDERED from them — "For a feature flag profile, the flags rendered as JSON without
//! request context" — by the same evaluation `GetFlag` answers one flag with
//! ([`CachedFlag::resolve`]). So the two reads cannot disagree about a flag, and
//! `revision` cannot disagree with the content it describes: it is derived from the
//! served bytes on every read ([`CachedConfiguration::revision`]).

/// The cached configuration a read serves, and the revision and document derived from it.
pub mod cache;
/// A cached feature flag, its variant rules, and what they resolve to for a request context.
pub mod flags;

pub use cache::{CachedConfiguration, CachedProfile, JSON_CONTENT_TYPE};
pub use flags::{CachedFlag, CachedVariant, ResolvedFlag, VariantRule, MAX_RULE_DEPTH};

use std::collections::HashMap;

/// Per-service state for com-amazonaws-appconfigcloudextension-appconfig. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsAppconfigcloudextensionAppconfigState {
    /// The Extension's local cache: the configuration it currently holds for each
    /// (application, environment, configuration profile) triple.
    cache: HashMap<CacheKey, CachedConfiguration>,
}

/// What a cache entry is keyed by: the three identifiers every operation of this service
/// takes, as the request supplies them.
///
/// AppConfig identifiers are "the name or ID" of their level, and the Extension is
/// configured with the ones it polls, so a cache entry is keyed by exactly the triple a
/// read names rather than by a resolution of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CacheKey {
    /// The AWS AppConfig application the configuration belongs to.
    pub application: String,
    /// The AWS AppConfig environment the configuration is deployed to.
    pub environment: String,
    /// The AWS AppConfig configuration profile the configuration is of.
    pub configuration: String,
}

impl CacheKey {
    /// The key of the triple `application` / `environment` / `configuration`.
    pub fn new(
        application: impl Into<String>,
        environment: impl Into<String>,
        configuration: impl Into<String>,
    ) -> Self {
        Self {
            application: application.into(),
            environment: environment.into(),
            configuration: configuration.into(),
        }
    }
}

impl ComAmazonawsAppconfigcloudextensionAppconfigState {
    /// Put `configuration` into the cache under `key`, replacing whatever the Extension
    /// held for that triple, and hand back the entry it replaced.
    ///
    /// This is what the Extension's background poll of AWS AppConfig does: it is the
    /// only way the cache changes, because both modelled operations are reads. A
    /// re-poll that found different content therefore changes what `GetConfiguration`
    /// serves AND the `revision` derived from it, with nothing to keep in step by hand.
    pub fn put_configuration(
        &mut self,
        key: CacheKey,
        configuration: CachedConfiguration,
    ) -> Option<CachedConfiguration> {
        self.cache.insert(key, configuration)
    }

    /// The configuration the Extension currently holds for `key`, or `None` when it
    /// holds none — which is what both reads refuse a request for.
    pub fn configuration(&self, key: &CacheKey) -> Option<&CachedConfiguration> {
        self.cache.get(key)
    }

    /// Every triple the cache currently holds a configuration for.
    ///
    /// The cache is a map, so the order is not meaningful; callers that need one sort.
    pub fn cached_triples(&self) -> impl Iterator<Item = &CacheKey> {
        self.cache.keys()
    }
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsAppconfigcloudextensionAppconfigState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsAppconfigcloudextensionAppconfigState>)
}
