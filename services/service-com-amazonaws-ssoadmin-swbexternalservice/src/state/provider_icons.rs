// SPDX-License-Identifier: CC0-1.0

//! The portal ICON of an application-provider catalog entry: the published address a client
//! fetches it from.
//!
//! `DisplayData$IconUrl` is "a URL that points to an icon that represents the application
//! provider" — not a label, but an absolute address the client that read the entry fetches
//! NEXT, to render the provider's portal tile. IAM Identity Center publishes every catalog
//! provider's icon as a STATIC ASSET of its own asset host, under the asset id the catalog
//! entry carries: so that address is the entry's PUBLISHED DATA, and a read reports it
//! ([`provider_icon_url`]) exactly as the service reports it, rather than an address derived
//! from the listener a request happened to arrive on.
//!
//! What this emulator does with it is nothing: it opens no connection to the asset host, it
//! holds no artwork for an AWS-published catalog entry, and it serves no asset route of its
//! own (`crate::service::provider_icon`). The reported value carries no host-derived and no
//! caller-derived text either — the host and the file name are fixed, and the asset id comes
//! from the catalog entry — so the only thing a reported icon address can lead a client to is
//! the published icon of the provider it read.

/// The static asset host IAM Identity Center publishes every catalog provider's portal icon
/// from.
///
/// SOURCE: recorded behavior — the model constrains `DisplayData$IconUrl` only to
/// `^(http|https)://.*$` (`smithy_query(query="shape",shape="IconUrl")`), and the recorded
/// catalog reports every entry's icon on this host.
pub const PROVIDER_ICON_ASSET_HOST: &str = "static.global.sso.amazonaws.com";

/// The first path segment of a published icon address: this prefix followed by the catalog
/// entry's own asset id ([`crate::state::BuiltInApplicationProvider::icon_asset_id`]), which
/// is the only part of the address that differs between two entries.
const PROVIDER_ICON_ASSET_PREFIX: &str = "app-";

/// Everything after the asset segment of a published icon address. The asset host serves one
/// icon per asset, so the icon is the default image OF that asset rather than a file named
/// per provider.
const PROVIDER_ICON_FILE_PATH: &str = "icons/default.png";

/// The path the icon of the asset `asset_id` is published on.
pub fn provider_icon_path(asset_id: &str) -> String {
    format!("/{PROVIDER_ICON_ASSET_PREFIX}{asset_id}/{PROVIDER_ICON_FILE_PATH}")
}

/// `DisplayData$IconUrl` for the catalog entry whose icon asset id is `asset_id`:
/// [`provider_icon_path`] on the published asset host.
///
/// The host and the `icons/default.png` suffix are fixed; the asset id is the entry's own
/// published data, so two entries differ in that segment alone.
pub fn provider_icon_url(asset_id: &str) -> String {
    format!(
        "https://{PROVIDER_ICON_ASSET_HOST}{}",
        provider_icon_path(asset_id)
    )
}

/// The asset id the icon of the catalog entry `provider_id` is published under, for an entry
/// whose published asset id the catalog does not record
/// ([`crate::state::BuiltInApplicationProvider::icon_asset_id`]).
///
/// Derived from the entry's own id through this workspace's one stable mixing
/// (`service_common::stable_hex_id`), which renders 16 hexadecimal digits — the width the
/// published asset ids are written in — so the address of an entry is the same on every read
/// and in every build, and no two entries are published under one asset.
pub fn provider_icon_asset_id(provider_id: &str) -> String {
    ::service_common::stable_hex_id(&[provider_id])
}

#[cfg(test)]
mod tests {
    use super::super::BUILT_IN_APPLICATION_PROVIDERS;
    use super::*;

    #[test]
    fn a_published_icon_address_is_the_asset_host_and_the_entrys_own_asset_id() {
        // The rows span what the addressing generalises over: an asset id the recorded
        // catalog carries, and ids derived from both id forms an entry can have.
        let cases: [&str; 4] = [
            "d77638588eff9057",
            &provider_icon_asset_id("glue"),
            &provider_icon_asset_id("catalog/DuoNetworkGateway"),
            &provider_icon_asset_id("custom"),
        ];
        for asset_id in cases {
            let url = provider_icon_url(asset_id);
            assert_eq!(
                url,
                format!("https://{PROVIDER_ICON_ASSET_HOST}/app-{asset_id}/icons/default.png"),
                "case {asset_id:?}: expected the published asset address, got {url:?}"
            );
            assert_eq!(
                provider_icon_path(asset_id),
                format!("/app-{asset_id}/icons/default.png"),
                "case {asset_id:?}: expected the published asset path"
            );
            assert!(
                (1..=768).contains(&url.chars().count()),
                "case {asset_id:?}: an IconUrl is 1..768 characters, got {url:?}"
            );
        }
    }

    #[test]
    fn a_derived_asset_id_is_sixteen_hexadecimal_digits_and_its_entrys_own() {
        // Every entry of the catalog, so the width and the per-entry uniqueness of a derived
        // asset id hold over the whole published set rather than over one row of it.
        let mut asset_ids: Vec<String> = Vec::new();
        for provider in BUILT_IN_APPLICATION_PROVIDERS {
            let case = provider.id;
            let asset_id = provider.icon_asset_id();
            assert_eq!(
                asset_id.len(),
                16,
                "case {case:?}: an asset id is written in 16 digits, got {asset_id:?}"
            );
            assert!(
                asset_id
                    .chars()
                    .all(|digit| digit.is_ascii_hexdigit() && !digit.is_ascii_uppercase()),
                "case {case:?}: an asset id is lowercase hexadecimal, got {asset_id:?}"
            );
            assert_eq!(
                asset_id,
                provider.icon_asset_id(),
                "case {case:?}: an entry's asset id is the same on every read"
            );
            assert!(
                !asset_ids.contains(&asset_id),
                "case {case:?}: every entry is published under an asset of its own, got \
                 {asset_id:?} twice"
            );
            asset_ids.push(asset_id);
        }
        assert!(
            asset_ids.len() > 1,
            "the catalog must hold more than one entry for the per-entry rule to be \
             observable, got {}",
            asset_ids.len()
        );
    }
}
