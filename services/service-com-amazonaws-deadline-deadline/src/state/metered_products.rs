// SPDX-License-Identifier: CC0-1.0

//! The catalog of metered products this service offers for usage-based licensing.
//!
//! A metered product is a third-party application whose licences a license endpoint of this
//! service serves and meters. WHICH products can be metered is the service's own published
//! catalog — identical for every caller and unchanged by any call — so it lives here as a
//! constant rather than in the per-engine store, the way another service's published
//! version or bundle catalog does. A license endpoint's OWN metered products are a subset
//! of this catalog, each named by the `productId` of one of its rows.
//!
//! One catalog, two readers: a PUBLISHING reader ([`available_metered_product_ids`], what
//! the listing pages) serves the rows as published, and a QUESTION-ANSWERING reader
//! ([`available_metered_product`]) answers whether a product id names a row at all.

/// One product this service offers for metering, as the model's `MeteredProductSummary`
/// reports it.
///
/// The four members are exactly the ones that shape declares
/// (`smithy_query(query="shape", shape="MeteredProductSummary")`): the product id, the
/// family the product belongs to, its vendor, and the port its licences are served on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvailableMeteredProduct {
    /// The product id, as `MeteredProductId` spells one: `<family>-<release>`, the pattern
    /// `^[0-9a-z]{1,32}-[.0-9a-z]{1,32}$` — whose second segment admits dots because it is
    /// the product's release.
    pub product_id: &'static str,
    /// The family the product belongs to: the application, without the release, so every
    /// release of one application shares it.
    pub family: &'static str,
    /// The vendor that publishes the product.
    pub vendor: &'static str,
    /// The port the product's licences are served on: the port the application's own
    /// licence client dials, which is the vendor's published licence-server port for it.
    /// Inside the modelled `PortNumber` range (1024..65535).
    pub port: i32,
}

impl AvailableMeteredProduct {
    /// This row as the summary a response carries.
    ///
    /// The ONE place a catalog row becomes a `MeteredProductSummary`, so every operation
    /// that reports a metered product reports the same four values for it.
    pub fn summary(&self) -> crate::ops::types::MeteredProductSummary {
        crate::ops::types::MeteredProductSummary {
            product_id: self.product_id.to_string(),
            family: self.family.to_string(),
            vendor: self.vendor.to_string(),
            port: self.port,
        }
    }
}

/// Every product this service offers for metering, in the order it publishes them:
/// by family, and within a family by release.
///
/// Source: the AWS Deadline Cloud User Guide's usage-based licensing pages, which list the
/// applications Deadline Cloud meters licences for and the vendor that publishes each one,
/// together with the licence-server port each application's licence client dials (the
/// vendor's own published port: the Autodesk network licence manager's `adskflex` port for
/// Maya and 3ds Max, Arnold's own licence server, SideFX's `sesinetd`, the ISV port of the
/// Foundry licence server, Maxon's, and the Chaos licence server). The row's shape is the
/// model's
/// (`smithy_query(query="shape", shape="MeteredProductSummary")`): `productId` names a
/// release of an application, so a family appears once per release it is offered for.
///
/// Nothing outside that catalog belongs here: a product id the service does not publish
/// names no application whose licences it could meter, so a request naming one is
/// unsupported rather than merely unknown to this table. Nothing is missing from it
/// either — a row dropped here is a product a client cannot discover, and these rows are
/// what `ListAvailableMeteredProducts` pages.
pub const AVAILABLE_METERED_PRODUCTS: &[AvailableMeteredProduct] = &[
    AvailableMeteredProduct { product_id: "3dsmax-2024", family: "3dsmax", vendor: "autodesk", port: 2702 },
    AvailableMeteredProduct { product_id: "3dsmax-2025", family: "3dsmax", vendor: "autodesk", port: 2702 },
    AvailableMeteredProduct { product_id: "arnold-7", family: "arnold", vendor: "autodesk", port: 5056 },
    AvailableMeteredProduct { product_id: "cinema4d-2024", family: "cinema4d", vendor: "maxon", port: 5057 },
    AvailableMeteredProduct { product_id: "cinema4d-2025", family: "cinema4d", vendor: "maxon", port: 5057 },
    AvailableMeteredProduct { product_id: "houdini-19.5", family: "houdini", vendor: "sidefx", port: 1715 },
    AvailableMeteredProduct { product_id: "houdini-20", family: "houdini", vendor: "sidefx", port: 1715 },
    AvailableMeteredProduct { product_id: "katana-7", family: "katana", vendor: "foundry", port: 6101 },
    AvailableMeteredProduct { product_id: "maya-2024", family: "maya", vendor: "autodesk", port: 2702 },
    AvailableMeteredProduct { product_id: "maya-2025", family: "maya", vendor: "autodesk", port: 2702 },
    AvailableMeteredProduct { product_id: "nuke-15", family: "nuke", vendor: "foundry", port: 6101 },
    AvailableMeteredProduct { product_id: "nuke-16", family: "nuke", vendor: "foundry", port: 6101 },
    AvailableMeteredProduct { product_id: "redshift-3.5", family: "redshift", vendor: "maxon", port: 5054 },
    AvailableMeteredProduct { product_id: "vray-6", family: "vray", vendor: "chaos", port: 30304 },
];

/// The product ids of [`AVAILABLE_METERED_PRODUCTS`], in published order.
///
/// The key sequence the listing pages over ([`super::page_keys`]): one page's token names
/// the row the next page starts at, so the order has to be the same on every call, which
/// the published order is.
pub fn available_metered_product_ids() -> Vec<String> {
    AVAILABLE_METERED_PRODUCTS
        .iter()
        .map(|product| product.product_id.to_string())
        .collect()
}

/// The catalog row `product_id` names, or `None` when the catalog publishes no such row.
///
/// The one question the catalog answers about a product id: a license endpoint can meter
/// exactly the products published here, so this is what tells an id that names a product
/// from an id that names none.
pub fn available_metered_product(product_id: &str) -> Option<&'static AvailableMeteredProduct> {
    AVAILABLE_METERED_PRODUCTS
        .iter()
        .find(|product| product.product_id == product_id)
}
