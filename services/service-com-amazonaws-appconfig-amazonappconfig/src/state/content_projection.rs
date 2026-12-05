// SPDX-License-Identifier: CC0-1.0

//! What a configuration profile's `Type` makes of a configuration version's stored bytes,
//! and that projection as a value a reader can carry.
//!
//! A profile's `Type` is what its content MEANS, so it is also what the content a consumer
//! receives is computed from — and that is true of the profile, not of the store its bytes
//! happen to live in: a profile on AppConfig's hosted configuration store and one pointing
//! at a Parameter Store parameter or an Amazon S3 object are projected the same way.
//!
//! The bytes of an EXTERNAL source are read with no guard of this service's store held
//! ([`super::configuration_sources::source_configuration`]), so the projection cannot be
//! asked of the profile at the moment the content arrives. [`ContentProjection`] is that
//! projection detached from the profile — read off it while the store is still locked and
//! applied once the source has answered — so a reader of an external source serves the same
//! answer a reader of the hosted store does.

use super::{feature_flags, ConfigurationProfile, FEATURE_FLAGS_PROFILE_TYPE};

/// The projection one configuration profile's `Type` defines over a configuration
/// version's stored bytes, as a value that outlives a borrow of the profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentProjection {
    /// The `Type` of the profile this projection was read off
    /// ([`ConfigurationProfile::profile_type`]), which is the whole of what decides the
    /// projection.
    profile_type: String,
}

impl ContentProjection {
    /// The configuration bytes a consumer of the profile this projection came from is
    /// served for `stored`, the content the configuration version holds in whichever store
    /// it lives in.
    ///
    /// A freeform profile holds the configuration itself, and its bytes are served
    /// unchanged. A feature-flags profile holds an AUTHORING document — flag definitions,
    /// their values and the authoring schema version — and what AppConfig serves from it is
    /// the flag document its feature-flags helper resolves
    /// ([`feature_flags::resolved_feature_flags_document`]), never the authoring bytes. The
    /// projection is recomputed from whatever version is in force, so it follows a later
    /// deployment, and the stored bytes a read of the version reports are untouched.
    pub fn served_content(&self, stored: &[u8]) -> Vec<u8> {
        if self.profile_type != FEATURE_FLAGS_PROFILE_TYPE {
            return stored.to_vec();
        }
        // A stored feature-flag document was accepted by the helper's own schema check at
        // write time, so it resolves; bytes that somehow do not parse as a JSON object are
        // served as they are rather than as an empty document.
        feature_flags::resolved_feature_flags_document(stored).unwrap_or_else(|| stored.to_vec())
    }
}

impl ConfigurationProfile {
    /// This profile's projection as a value of its own, for a reader that has to release
    /// this store's guard before the bytes it will project are in hand — the content of an
    /// external configuration source.
    pub fn content_projection(&self) -> ContentProjection {
        ContentProjection {
            profile_type: self.profile_type.clone(),
        }
    }

    /// The configuration bytes a consumer of this profile is served for `stored`, the
    /// content one of its configuration versions holds
    /// ([`ContentProjection::served_content`]).
    ///
    /// Lives on the profile so every reader of a deployed configuration serves ONE answer:
    /// the AppConfigData data plane's poll and any other consumer of a deployed
    /// configuration cannot disagree about what a profile Type owes.
    pub fn served_content(&self, stored: &[u8]) -> Vec<u8> {
        self.content_projection().served_content(stored)
    }
}
