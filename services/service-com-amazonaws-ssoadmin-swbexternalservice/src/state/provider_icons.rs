// SPDX-License-Identifier: CC0-1.0

//! The portal ICON of an application-provider catalog entry: the published address a client
//! fetches it from.
//!
//! `DisplayData$IconUrl` is "a URL that points to an icon that represents the application
//! provider" — not a label, but an absolute address the client that read the entry fetches
//! NEXT, to render the provider's portal tile. IAM Identity Center publishes a catalog
//! provider's icon as a STATIC ASSET of its own asset host, under the asset id the catalog
//! entry carries: so that address is the entry's PUBLISHED DATA, and a read reports it
//! ([`provider_icon_url`]) exactly as the service reports it, rather than an address derived
//! from the entry or from the listener a request happened to arrive on. An entry whose asset
//! id the catalog does not record is reported with no address at all — the member is
//! optional, and its presence says the provider publishes an icon.
//!
//! What this emulator does with it is nothing: it opens no connection to the asset host, it
//! holds no artwork for an AWS-published catalog entry, and it serves no asset route of its
//! own (`crate::service::provider_icon`). The reported value carries no host-derived and no
//! caller-derived text either — the host and the file name are fixed, and the asset id comes
//! from the catalog entry — so the only thing a reported icon address can lead a client to is
//! the published icon of the provider it read.

/// The static asset host IAM Identity Center publishes a catalog provider's portal icon
/// from.
///
/// SOURCE: recorded behavior — the model constrains `DisplayData$IconUrl` only to
/// `^(http|https)://.*$` (`smithy_query(query="shape",shape="IconUrl")`), and the recorded
/// catalog reports the icon of every entry it publishes one for on this host.
pub const PROVIDER_ICON_ASSET_HOST: &str = "static.global.sso.amazonaws.com";

/// The first path segment of a published icon address: this prefix followed by the catalog
/// entry's own asset id
/// ([`crate::state::BuiltInApplicationProvider::published_icon_asset_id`]), which is the only
/// part of the address that differs between two entries.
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

#[cfg(test)]
mod tests {
    use super::super::BUILT_IN_APPLICATION_PROVIDERS;
    use super::*;

    #[test]
    fn a_published_icon_address_is_the_asset_host_and_the_entrys_own_asset_id() {
        // The rows are every asset id the catalog records, so they span both id forms an
        // entry can have (`catalog/<Name>` and a service slug).
        let cases: Vec<&'static str> = BUILT_IN_APPLICATION_PROVIDERS
            .iter()
            .filter_map(|provider| provider.published_icon_asset_id)
            .collect();
        assert!(
            cases.len() > 1,
            "the catalog must record more than one published asset id for this rule to be \
             observable, got {}",
            cases.len()
        );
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
    fn an_entry_reports_an_icon_address_exactly_when_the_catalog_records_its_asset_id() {
        // Every entry of the catalog, so the rule holds over the whole published set rather
        // than over one row of it.
        let mut recorded = 0usize;
        let mut unrecorded = 0usize;
        let mut addresses: Vec<String> = Vec::new();
        for provider in BUILT_IN_APPLICATION_PROVIDERS {
            let case = provider.id;
            match provider.published_icon_asset_id {
                Some(asset_id) => {
                    recorded += 1;
                    let address = provider.icon_url();
                    assert_eq!(
                        address.as_deref(),
                        Some(provider_icon_url(asset_id).as_str()),
                        "case {case:?}: expected the recorded asset {asset_id:?} reported as \
                         its published address, got {address:?}"
                    );
                    assert_eq!(
                        address,
                        provider.icon_url(),
                        "case {case:?}: an entry's address is the same on every read"
                    );
                    let address = address.expect("the record carries an asset id");
                    assert!(
                        !addresses.contains(&address),
                        "case {case:?}: every entry is published under an asset of its own, \
                         got {address:?} twice"
                    );
                    addresses.push(address);
                }
                None => {
                    unrecorded += 1;
                    assert_eq!(
                        provider.icon_url(),
                        None,
                        "case {case:?}: an entry whose asset id the catalog does not record \
                         reports no address at all"
                    );
                }
            }
        }
        for (case, covered) in [("recorded", recorded), ("unrecorded", unrecorded)] {
            assert!(
                covered > 0,
                "case {case:?}: the catalog must hold at least one such entry for the rule \
                 to be observable, got {covered}"
            );
        }
    }
}
