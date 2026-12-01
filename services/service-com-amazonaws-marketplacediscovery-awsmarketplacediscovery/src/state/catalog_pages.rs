// SPDX-License-Identifier: CC0-1.0

//! The documents and images a catalog record publishes BESIDE its logo and its reviews page,
//! and the addresses this emulator serves them at.
//!
//! A catalog record carries several members whose value is an address a client DEREFERENCES
//! rather than text it displays: the documentation and other links of a `Resource`
//! (`Resource$contentType` `LINK`, "[t]he format of the resource content, such as a URL"), the
//! engagement form of a `SellerEngagement` ("The engagement value, such as a URL to the
//! engagement form"), the image or video of a `PromotionalMedia` ("The URL of the image
//! file"), a listing's `integrationGuide`, the document of a `LegalTerm`, and — among a
//! listing's attributes — a case study's resource, a trust center's portal and documents, and
//! the mark of a certification (`smithy_query(query="shape",shape="Resource,SellerEngagement,
//! PromotionalEmbeddedImage,TrustCenterCertificationAttribute")`).
//!
//! AWS serves those pages off the seller's, the marketplace's or a certifying body's own
//! hosts, none of which this emulator owns or is reached on, so the one thing such an address
//! can be here is one THIS PROCESS ANSWERS ON — exactly as a record's logo
//! ([`super::listing_logo`]), the reviews page of a review source
//! ([`super::listing_reviews`]) and the buyer-facing pages of a SaaS fulfillment option
//! ([`super::saas_fulfillment`]) already are. An address published on anything else is one a
//! client can render but never fetch, whether it names a host nobody answers or a host some
//! third party does.
//!
//! So the catalog stores the PATH of each such page ([`catalog_page_path`]) and never an
//! absolute URL: the authority is read off the answering request at the moment of the read
//! ([`super::announced_page_base`]) and stamped on by the projections below
//! ([`announced_resources`] and the rest), and `crate::service` answers a fetch of that path
//! from the catalog record that publishes it ([`catalog_page_route`],
//! [`ComAmazonawsMarketplacediscoveryAwsmarketplacediscoveryState::catalog_page`]). A stored
//! value that is NOT a path — the email address and telephone number of a support resource,
//! the instruction prose of another — is content of the record and is answered exactly as
//! stored.
//!
//! Only a page some record of the catalog PUBLISHES is served
//! ([`ComAmazonawsMarketplacediscoveryAwsmarketplacediscoveryState::published_pages`] is the
//! one place that says which those are), and what is served there is rendered from that
//! record, so no address answers with a document no record of this catalog names.

use super::saas_fulfillment::{escaped, request_target_path};
use super::*;

/// The segment that names this service's catalog-page plane, behind the reserved namespace
/// segment every plane this emulator serves at its own front door is addressed under
/// (`service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE`):
/// `/_aws/marketplace-discovery-catalog-page/{kind}/{pageId}/{authenticator}/{file}`.
///
/// Shared by the path a record stores and by the route that answers there, so the address
/// this service publishes is the address it serves.
pub const CATALOG_PAGE_PLANE_SEGMENT: &str = "marketplace-discovery-catalog-page";

/// The media type a catalog DOCUMENT is served as: a web page, from this emulator's own
/// origin, exactly as the other pages of this service are
/// ([`super::listing_reviews::REVIEWS_PAGE_MEDIA_TYPE`]).
pub const CATALOG_PAGE_MEDIA_TYPE: &str = "text/html; charset=utf-8";

/// The media type a catalog IMAGE is served as, and the format the shared renderer writes
/// (`service_common::record_identicon::IDENTICON_MEDIA_TYPE`), the same one a record's logo
/// is served as ([`super::listing_logo::LOGO_MEDIA_TYPE`]).
pub const CATALOG_PAGE_IMAGE_MEDIA_TYPE: &str =
    ::service_common::record_identicon::IDENTICON_MEDIA_TYPE;

/// The last path segment of a document page: WHICH representation is served there.
const DOCUMENT_FILE_NAME: &str = "document.html";

/// The last path segment of an image page.
const IMAGE_FILE_NAME: &str = "image.png";

/// The namespace the catalog mints its page identifiers in: one fixed identifier of its own,
/// so the id a record's page is issued is the same on every boot.
const CATALOG_PAGE_NAMESPACE: ::uuid::Uuid =
    ::uuid::Uuid::from_u128(0x4c7b_01d9_82ae_4f36_b5d1_9e40_7a62_cf85);

/// Which document or image of a catalog record an address names.
///
/// One value per member a record publishes an address in, so a page's address says what is
/// served there and two kinds of document can never share one address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogPageKind {
    /// The documentation a `Resource` of `resourceType` `MANUFACTURER_INSTRUCTIONS` links.
    Documentation,
    /// A listing's `integrationGuide`.
    IntegrationGuide,
    /// The form a `SellerEngagement` of `engagementType` `REQUEST_FOR_PRIVATE_OFFER` links.
    PrivateOfferRequest,
    /// The form a `SellerEngagement` of `engagementType` `REQUEST_FOR_DEMO` links.
    DemoRequest,
    /// The image of a `PromotionalEmbeddedImage`.
    PromotionalImage,
    /// The page of a `PromotionalEmbeddedVideo`.
    PromotionalVideo,
    /// A still of that video: its `preview` and its `thumbnail`.
    PromotionalVideoStill,
    /// The document a `LegalTerm` of an offer names.
    AgreementDocument,
    /// The account a case study of a listing is read in full at.
    CaseStudy,
    /// The portal a trust center is read at.
    TrustCenter,
    /// One document a trust center publishes.
    TrustCenterDocument,
    /// The mark of a certification a trust center names.
    CertificationMark,
}

impl CatalogPageKind {
    /// Every kind, which is what a request's own segment is read against
    /// ([`Self::of_segment`]).
    const ALL: &'static [Self] = &[
        Self::Documentation,
        Self::IntegrationGuide,
        Self::PrivateOfferRequest,
        Self::DemoRequest,
        Self::PromotionalImage,
        Self::PromotionalVideo,
        Self::PromotionalVideoStill,
        Self::AgreementDocument,
        Self::CaseStudy,
        Self::TrustCenter,
        Self::TrustCenterDocument,
        Self::CertificationMark,
    ];

    /// The path segment that names this kind.
    const fn segment(self) -> &'static str {
        match self {
            Self::Documentation => "documentation",
            Self::IntegrationGuide => "integration-guide",
            Self::PrivateOfferRequest => "private-offer-request",
            Self::DemoRequest => "demo-request",
            Self::PromotionalImage => "promotional-image",
            Self::PromotionalVideo => "promotional-video",
            Self::PromotionalVideoStill => "promotional-video-still",
            Self::AgreementDocument => "agreement-document",
            Self::CaseStudy => "case-study",
            Self::TrustCenter => "trust-center",
            Self::TrustCenterDocument => "trust-center-document",
            Self::CertificationMark => "certification-mark",
        }
    }

    /// The kind a path segment names, and `None` for a segment naming none.
    fn of_segment(segment: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|kind| kind.segment() == segment)
    }

    /// Whether this kind is served as an IMAGE rather than as a document page: the three
    /// members whose value a client renders as a picture.
    pub const fn is_image(self) -> bool {
        matches!(
            self,
            Self::PromotionalImage | Self::PromotionalVideoStill | Self::CertificationMark
        )
    }

    /// The last segment of this kind's address, which is the representation served there.
    const fn file_name(self) -> &'static str {
        match self.is_image() {
            true => IMAGE_FILE_NAME,
            false => DOCUMENT_FILE_NAME,
        }
    }

    /// What a document page of this kind is headed, which is what it is FOR.
    const fn heading(self) -> &'static str {
        match self {
            Self::Documentation => "Product documentation",
            Self::IntegrationGuide => "Integration guide",
            Self::PrivateOfferRequest => "Request a private offer",
            Self::DemoRequest => "Request a demo",
            Self::PromotionalVideo => "Promotional video",
            Self::AgreementDocument => "Agreement document",
            Self::CaseStudy => "Customer case study",
            Self::TrustCenter => "Trust center",
            Self::TrustCenterDocument => "Trust center document",
            // The three image kinds are served as a picture and head no document.
            Self::PromotionalImage | Self::PromotionalVideoStill | Self::CertificationMark => {
                "Catalog media"
            }
        }
    }
}

/// The identifier of the page `kind` of `subject`, minted name-based over the two: opaque,
/// stable across restarts, one id per page, and carrying nothing of the text the record is
/// displayed by.
fn page_id(kind: CatalogPageKind, subject: &str) -> String {
    ::uuid::Uuid::new_v5(
        &CATALOG_PAGE_NAMESPACE,
        format!("{}/{subject}", kind.segment()).as_bytes(),
    )
    .to_string()
}

/// The request path the page `kind` of `subject` is served at, which is what a record STORES
/// for a member that carries such an address.
///
/// The address carries the authenticator this process minted for that page
/// ([`super::media_address`]), because a fetch of it presents no credential of its own: an
/// address assembled from the plane's layout and a record id is one this service never handed
/// out.
#[must_use]
pub fn catalog_page_path(kind: CatalogPageKind, subject: &str) -> String {
    let page_id = page_id(kind, subject);
    format!(
        "/{}/{CATALOG_PAGE_PLANE_SEGMENT}/{}/{page_id}/{}/{}",
        ::service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE,
        kind.segment(),
        super::media_address::authenticator(&page_id),
        kind.file_name()
    )
}

/// Where a client reaches the page a record stores the path `path` for: the address THIS
/// emulator answers requests at (`endpoint_base`) followed by that page's own path.
///
/// A stored value that is not a path at all is content of the record — the email address of a
/// support resource, its telephone number, the instruction prose of another — and is answered
/// exactly as stored.
#[must_use]
pub fn announced_page(path: &str, endpoint_base: &str) -> String {
    match path.starts_with('/') {
        true => format!("{}{path}", endpoint_base.trim_end_matches('/')),
        false => path.to_string(),
    }
}

/// The page a request `uri` addresses, for a path of the form [`catalog_page_path`] mints, and
/// `None` for every other path.
///
/// The inverse of the minting above, read through the shared addressing module, so a URL this
/// service published resolves back to the record behind it. The authenticator the address
/// carries is checked here, before any store is reached, so a path a caller assembled
/// addresses nothing. Nothing below the page's own segment is this route: a page is one
/// document, not a path space.
#[must_use]
pub fn catalog_page_route(uri: &str) -> Option<CatalogPageAddress> {
    use ::service_common::data_plane_addressing::{first_segment, EMULATOR_PATH_NAMESPACE};
    let (namespace, rest) = first_segment(request_target_path(uri))?;
    if namespace != EMULATOR_PATH_NAMESPACE {
        return None;
    }
    let (plane, rest) = first_segment(rest)?;
    if plane != CATALOG_PAGE_PLANE_SEGMENT {
        return None;
    }
    let (segment, rest) = first_segment(rest)?;
    let kind = CatalogPageKind::of_segment(segment)?;
    let (page_id, rest) = first_segment(rest)?;
    let (authenticator, rest) = first_segment(rest)?;
    let (file, below) = first_segment(rest)?;
    if page_id.is_empty() || file != kind.file_name() || below != "/" {
        return None;
    }
    if !super::media_address::authenticates(page_id, authenticator) {
        return None;
    }
    Some(CatalogPageAddress {
        kind,
        path: format!(
            "/{EMULATOR_PATH_NAMESPACE}/{CATALOG_PAGE_PLANE_SEGMENT}/{segment}/{page_id}/\
             {authenticator}/{file}"
        ),
        page_id: page_id.to_string(),
    })
}

/// The page a fetch addresses: which kind it is, the path it names and the id of the page
/// itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPageAddress {
    kind: CatalogPageKind,
    path: String,
    page_id: String,
}

impl CatalogPageAddress {
    /// Which kind of page this address names.
    #[must_use]
    pub const fn kind(&self) -> CatalogPageKind {
        self.kind
    }
}

/// What this emulator answers a fetch of a published catalog page with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServedCatalogPage {
    /// A document page, as HTML.
    Document(String),
    /// An image, as PNG.
    Image(Vec<u8>),
}

/// One page the catalog publishes: the path it is served at, the record that publishes it and
/// what that record labels it.
///
/// Nothing but the stored record decides any of the three, so a fetch of a published address
/// cannot disagree with what the detail reads report about the same record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedPage {
    path: String,
    record_id: String,
    record_name: String,
    label: String,
}

impl PublishedPage {
    /// The page `value` names, for a `value` that is a page PATH of this emulator, and `None`
    /// for a stored value that is content of the record rather than an address.
    #[must_use]
    pub fn of_value(value: &str, record_id: &str, record_name: &str, label: &str) -> Option<Self> {
        value.starts_with('/').then(|| Self {
            path: value.to_string(),
            record_id: record_id.to_string(),
            record_name: record_name.to_string(),
            label: label.to_string(),
        })
    }

    /// The path this page is served at.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// Each member of `resources` as it is ANNOUNCED on `endpoint_base`: a resource whose value is
/// a page of this emulator names the address it is served at, and one whose value is content
/// of the record (an email address, a telephone number, instruction prose) is unchanged.
#[must_use]
pub fn announced_resources(resources: &[Resource], endpoint_base: &str) -> Vec<Resource> {
    resources
        .iter()
        .map(|resource| Resource {
            value: announced_page(&resource.value, endpoint_base),
            ..resource.clone()
        })
        .collect()
}

/// Each engagement as it is ANNOUNCED on `endpoint_base`: the form this emulator serves the
/// engagement at.
#[must_use]
pub fn announced_engagements(
    engagements: &[SellerEngagement],
    endpoint_base: &str,
) -> Vec<SellerEngagement> {
    engagements
        .iter()
        .map(|engagement| SellerEngagement {
            value: announced_page(&engagement.value, endpoint_base),
            ..engagement.clone()
        })
        .collect()
}

/// Each promotional medium as it is ANNOUNCED on `endpoint_base`: the image, the video page
/// and the video's two stills, each at the address this emulator serves it at.
#[must_use]
pub fn announced_promotional_media(
    media: &[PromotionalMedia],
    endpoint_base: &str,
) -> Vec<PromotionalMedia> {
    media
        .iter()
        .map(|medium| match medium {
            PromotionalMedia::embeddedImage(image) => {
                PromotionalMedia::embeddedImage(PromotionalEmbeddedImage {
                    url: announced_page(&image.url, endpoint_base),
                    ..image.clone()
                })
            }
            PromotionalMedia::embeddedVideo(video) => {
                PromotionalMedia::embeddedVideo(PromotionalEmbeddedVideo {
                    url: announced_page(&video.url, endpoint_base),
                    preview: announced_page(&video.preview, endpoint_base),
                    thumbnail: announced_page(&video.thumbnail, endpoint_base),
                    ..video.clone()
                })
            }
        })
        .collect()
}

/// Each offer term as it is ANNOUNCED on `endpoint_base`: the document of a legal term is read
/// at the address this emulator serves it at. Every other term carries no address at all and
/// is unchanged.
#[must_use]
pub fn announced_offer_terms(terms: &[OfferTerm], endpoint_base: &str) -> Vec<OfferTerm> {
    terms
        .iter()
        .map(|term| match term {
            OfferTerm::legalTerm(legal) => OfferTerm::legalTerm(LegalTerm {
                documents: legal
                    .documents
                    .iter()
                    .map(|document| DocumentItem {
                        url: announced_page(&document.url, endpoint_base),
                        ..document.clone()
                    })
                    .collect(),
                ..legal.clone()
            }),
            other => other.clone(),
        })
        .collect()
}

/// Every page one record publishes: the links of its resources, the forms of its seller
/// engagements and its promotional media.
fn record_pages(
    pages: &mut Vec<PublishedPage>,
    record_id: &str,
    record_name: &str,
    resources: &[Resource],
    engagements: &[SellerEngagement],
    media: &[PromotionalMedia],
) {
    for resource in resources {
        let label = resource
            .display_name
            .as_deref()
            .unwrap_or(&resource.resource_type);
        pages.extend(PublishedPage::of_value(
            &resource.value,
            record_id,
            record_name,
            label,
        ));
    }
    for engagement in engagements {
        pages.extend(PublishedPage::of_value(
            &engagement.value,
            record_id,
            record_name,
            &engagement.engagement_type,
        ));
    }
    for medium in media {
        match medium {
            PromotionalMedia::embeddedImage(image) => pages.extend(PublishedPage::of_value(
                &image.url,
                record_id,
                record_name,
                &image.title,
            )),
            PromotionalMedia::embeddedVideo(video) => {
                for value in [&video.url, &video.preview, &video.thumbnail] {
                    pages.extend(PublishedPage::of_value(
                        value,
                        record_id,
                        record_name,
                        &video.title,
                    ));
                }
            }
        }
    }
}

impl ComAmazonawsMarketplacediscoveryAwsmarketplacediscoveryState {
    /// Every page this catalog publishes for a client to fetch: one entry per member of a
    /// stored record that carries a page path, which is the ONE statement of what this plane
    /// serves.
    ///
    /// A READ of the catalog, which nothing mutates after seeding.
    #[must_use]
    pub fn published_pages(&self) -> Vec<PublishedPage> {
        let mut pages: Vec<PublishedPage> = Vec::new();
        for listing in self.listings.values() {
            let name = listing.text.text(DEFAULT_LOCALE).name.clone();
            record_pages(
                &mut pages,
                &listing.listing_id,
                &name,
                &listing.resources,
                &listing.seller_engagements,
                &listing.promotional_media,
            );
            if let Some(guide) = &listing.integration_guide {
                pages.extend(PublishedPage::of_value(
                    guide,
                    &listing.listing_id,
                    &name,
                    "Integration guide",
                ));
            }
            // The attributes of the listing beyond its own record, which are derived from it
            // and publish addresses of their own.
            pages.extend(
                self.listing_attributes(listing, DEFAULT_LOCALE)
                    .published_pages(&listing.listing_id, &name),
            );
        }
        for product in self.products.values() {
            let name = product.text.text(DEFAULT_LOCALE).name.clone();
            record_pages(
                &mut pages,
                &product.product_id,
                &name,
                &product.resources,
                &product.seller_engagements,
                &product.promotional_media,
            );
        }
        for (offer_id, terms) in &self.offer_terms {
            let name = self
                .offers
                .get(offer_id)
                .and_then(|offer| offer.offer_name.clone())
                .unwrap_or_else(|| offer_id.clone());
            for term in terms {
                let OfferTerm::legalTerm(legal) = term else {
                    continue;
                };
                for document in &legal.documents {
                    pages.extend(PublishedPage::of_value(
                        &document.url,
                        offer_id,
                        &name,
                        &document.r#type,
                    ));
                }
            }
        }
        pages
    }

    /// The document or image this emulator serves at `address`, or `None` when no record of
    /// this catalog publishes that page — so only an address this service actually handed out
    /// answers with anything.
    ///
    /// A READ of the catalog: the document restates the stored record and the image is derived
    /// from the page's own id, so fetching a published address changes nothing a later caller
    /// sees.
    #[must_use]
    pub fn catalog_page(&self, address: &CatalogPageAddress) -> Option<ServedCatalogPage> {
        let page = self
            .published_pages()
            .into_iter()
            .find(|page| page.path == address.path)?;
        match address.kind.is_image() {
            // The image every service that publishes a picture of a record it holds no
            // uploaded bytes for serves (`service_common::record_identicon`), derived from the
            // page's own id, exactly as a record's logo is.
            true => ::service_common::record_identicon::identicon_png(&address.page_id)
                .map(ServedCatalogPage::Image),
            false => Some(ServedCatalogPage::Document(catalog_page_document(
                address.kind,
                &page,
            ))),
        }
    }
}

/// The document a fetch of a published page renders: what the page is, the record that
/// publishes it and what that record labels it, as the catalog holds them right now.
///
/// Each value is written through the escaping of the `html-escape` crate, so no stored string
/// can open or close an element of the document it is written into.
fn catalog_page_document(kind: CatalogPageKind, page: &PublishedPage) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>{title}</title>\n</head>\n<body>\n<h1>{heading}</h1>\n<h2>{name}</h2>\n\
         <dl>\n<dt>Catalog record</dt><dd>{record_id}</dd>\n\
         <dt>Document</dt><dd>{label}</dd>\n</dl>\n</body>\n</html>\n",
        title = escaped(&format!("{} — {}", page.record_name, page.label)),
        heading = kind.heading(),
        name = escaped(&page.record_name),
        record_id = escaped(&page.record_id),
        label = escaped(&page.label),
    )
}

/// The page a fetch of an address of this shape that names no published page renders.
#[must_use]
pub fn catalog_page_not_found_page() -> String {
    "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
     <title>AWS Marketplace catalog</title>\n</head>\n<body>\n\
     <h1>No such catalog page</h1>\n</body>\n</html>\n"
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the path a record stores for a published page reads back as the page it names,
    /// and only when it carries the authenticator this process minted for it.
    ///
    /// The rows differ along what the minting generalises over: every kind the plane serves
    /// (document kinds and image kinds alike) and the subjects a record names a page of (a
    /// listing, a product, an indexed medium of one, an offer's term, a seller's portal, a
    /// certification scheme).
    #[test]
    fn a_stored_page_path_reads_back_as_the_page_it_names() {
        let subjects = [
            "l-0001-analytics",
            "p-0001-analytics-core",
            "l-0001-analytics/1",
            "t-0101-legal/StandardEula",
            "sp-acme",
            "ISO_27001",
        ];
        for kind in CatalogPageKind::ALL.iter().copied() {
            for subject in subjects {
                let case = format!("{kind:?} of {subject:?}");
                let path = catalog_page_path(kind, subject);
                let address = catalog_page_route(&path)
                    .unwrap_or_else(|| panic!("case {case}: a minted path must read back"));
                assert_eq!(
                    address.kind, kind,
                    "case {case}: expected the kind the path names, got {:?}",
                    address.kind
                );
                assert_eq!(
                    address.path, path,
                    "case {case}: expected the path itself, got {:?}",
                    address.path
                );
                // The id in the path is the page's own, and the published address is the
                // announced base followed by exactly that path.
                let announced = announced_page(&path, "https://127.0.0.1:9297/");
                assert_eq!(
                    announced,
                    format!("https://127.0.0.1:9297{path}"),
                    "case {case}: expected the path announced on the base, got {announced:?}"
                );
                // Paths a caller assembles out of the plane's layout and a record id, and the
                // same page addressed as the other representation: none of them is a route.
                let forged = [
                    (
                        "another kind's file name",
                        path.replace(kind.file_name(), "index.html"),
                    ),
                    (
                        "a path below the page",
                        format!("{path}/deeper"),
                    ),
                    (
                        "a changed authenticator",
                        path.replacen("/0", "/1", 1),
                    ),
                ];
                for (forgery, uri) in forged {
                    if uri == path {
                        continue;
                    }
                    assert!(
                        catalog_page_route(&uri).is_none(),
                        "case {case} with {forgery}: {uri:?} must address no page"
                    );
                }
            }
        }
    }

    /// RULE: two pages are never one address — a different kind or a different subject is a
    /// different page — which is what makes a fetch of one address serve one record's
    /// document.
    #[test]
    fn every_kind_and_subject_is_its_own_page() {
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        for kind in CatalogPageKind::ALL.iter().copied() {
            for subject in ["l-0001-analytics", "l-0002-firewall", "l-0001-analytics/1"] {
                let case = format!("{kind:?} of {subject:?}");
                let path = catalog_page_path(kind, subject);
                if let Some(held) = seen.insert(path.clone(), case.clone()) {
                    panic!("case {case}: {path:?} is already the page of {held}");
                }
            }
        }
        assert_eq!(
            seen.len(),
            CatalogPageKind::ALL.len() * 3,
            "case every kind and subject: each pairing must mint its own address"
        );
    }
}
