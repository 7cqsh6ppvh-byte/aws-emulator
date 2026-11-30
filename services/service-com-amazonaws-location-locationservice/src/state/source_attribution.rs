// SPDX-License-Identifier: CC0-1.0

//! The attribution a map's data source is served under: the legal credit line a
//! client rendering that provider's tiles has to display.
//!
//! A style descriptor carries it per source (`sources.<source>.attribution`),
//! which is where a renderer reads the text it draws over the map, so the string
//! is the PROVIDER's own full attribution rather than a short label of this
//! service's: it credits the provider with an anchor to the page that provider
//! publishes its data attributions on, and then names the data providers that
//! contribute to the basemap.
//!
//! Catalog data keyed by the provider a map resource stored, for the same reason
//! the published layer catalog beside it is ([`super::published_styles`]): the
//! attribution belongs to the provider's published basemap, so two maps of one
//! provider are served one credit line and a read of either answers it again
//! unchanged.
//!
//! The Esri credit is recorded behaviour of `GetMapStyleDescriptor`, verbatim.
//! The others are written in that same published form — an anchor to the
//! provider's own attributions or service-terms page, labelled with the provider
//! name this API spells it by, then the contributing data providers, ending with
//! the OpenStreetMap credit for a basemap built on OpenStreetMap data.

use super::{PROVIDER_ESRI, PROVIDER_GRAB, PROVIDER_HERE};

/// What a data source is credited with: the provider's name as this API spells
/// it, the page it publishes its data attributions on, and the data providers
/// that contribute to its basemap.
#[derive(Debug, Clone, Copy)]
struct ProviderCredit {
    /// The page the anchor in the attribution leads to.
    attributions_page: &'static str,
    /// The further data providers the basemap credits, in the order the
    /// attribution names them.
    contributors: &'static [&'static str],
}

/// The inline style the anchor in an attribution carries.
///
/// Recorded behaviour of `GetMapStyleDescriptor`: the anchor in a recorded
/// descriptor's attribution is styled this way, so a client that renders the
/// string as markup draws the link the way this plane publishes it.
const ATTRIBUTION_LINK_STYLE: &str = "color:#0073bb;";

/// The credit of each data source the style catalog publishes, keyed by the
/// provider name a map resource stores — which is also the name the anchor is
/// labelled with, as the recorded Esri credit labels its own.
///
/// The Esri entry is recorded: its page and its list of contributing providers
/// are the ones a recorded style descriptor names, in that order.
const PROVIDER_CREDITS: [(&str, ProviderCredit); 4] = [
    (
        PROVIDER_ESRI,
        ProviderCredit {
            attributions_page: "https://www.esri.com/en-us/legal/terms/data-attributions",
            contributors: &["TomTom", "Garmin", "FAO", "NOAA", "USGS", "\u{a9} OpenStreetMap"],
        },
    ),
    (
        PROVIDER_HERE,
        ProviderCredit {
            attributions_page: "https://legal.here.com/en/terms/serviceterms/us",
            contributors: &[],
        },
    ),
    (
        PROVIDER_GRAB,
        ProviderCredit {
            attributions_page: "https://www.grab.com/sg/terms-policies/",
            contributors: &["\u{a9} OpenStreetMap"],
        },
    ),
    (
        super::PROVIDER_OPEN_DATA,
        ProviderCredit {
            attributions_page: "https://www.openstreetmap.org/copyright",
            contributors: &["Daylight Map Distribution", "\u{a9} OpenStreetMap"],
        },
    ),
];

/// The full attribution of a map whose tiles are sourced from `data_source`: the
/// anchor to that provider's attributions page, then the data providers its
/// basemap credits.
///
/// `data_source` is the provider stored on the map resource when it was created
/// (one of the names [`super::MAP_STYLES`] carries); a value from outside that
/// catalog cannot reach here through a map resource, and is credited to the open
/// data the Open Data basemaps are built from rather than failing a read.
pub fn provider_attribution(data_source: &str) -> String {
    let (name, credit) = PROVIDER_CREDITS
        .iter()
        .find(|(provider, _)| *provider == data_source)
        .copied()
        .unwrap_or(open_data_credit());
    let mut line = format!(
        "<a style='{ATTRIBUTION_LINK_STYLE}' href='{}'>{name}</a>",
        credit.attributions_page
    );
    for contributor in credit.contributors {
        line.push_str(", ");
        line.push_str(contributor);
    }
    line
}

/// The credit a provider the catalog does not carry falls back to: the open data
/// every provider-independent basemap of this plane is built from.
fn open_data_credit() -> (&'static str, ProviderCredit) {
    PROVIDER_CREDITS[PROVIDER_CREDITS.len() - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every provider the style catalog publishes is credited with a full
    /// attribution rather than a bare label: an anchor a client can parse for
    /// the provider's own attributions page, styled the way this plane
    /// publishes it, labelled with the provider the map reports.
    #[test]
    fn every_provider_is_credited_with_an_anchored_attribution() {
        for provider in [
            PROVIDER_ESRI,
            PROVIDER_HERE,
            PROVIDER_GRAB,
            super::super::PROVIDER_OPEN_DATA,
        ] {
            let attribution = provider_attribution(provider);
            assert!(
                attribution.contains("href='https://"),
                "provider {provider:?}: the attribution anchors the provider's own page, got \
                 {attribution:?}"
            );
            assert!(
                attribution.contains(ATTRIBUTION_LINK_STYLE),
                "provider {provider:?}: the anchor carries the published link style, got \
                 {attribution:?}"
            );
            assert!(
                attribution.contains(&format!(">{provider}</a>")),
                "provider {provider:?}: the anchor is labelled with the provider, got \
                 {attribution:?}"
            );
        }
        // A provider name no map resource can carry still answers a credit
        // rather than an empty string.
        assert!(
            provider_attribution("A provider outside the catalog")
                .contains("href='https://"),
            "a provider outside the catalog is credited to the open data this plane falls back to"
        );
    }
}
