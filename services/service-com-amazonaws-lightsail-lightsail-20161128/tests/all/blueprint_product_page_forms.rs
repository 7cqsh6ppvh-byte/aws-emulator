// SPDX-License-Identifier: CC0-1.0

//! `GetBlueprints` — WHICH published form the AWS page of an image takes, and what
//! that form lets its licence link be.
//!
//! Every case drives the service through the front door a client uses: `POST /`
//! with `X-Amz-Target: Lightsail_20161128.GetBlueprints` and an `awsJson1_1` body,
//! dispatched by the multi-service router.
//!
//! The rule under test: `productUrl` is the AWS page published for THAT image, in
//! whichever form AWS serves it — the image's own Marketplace listing, at the
//! `prodview-<id>` product view or at the `<product-code>` an older listing is
//! published under, or a page of the AWS product site for an image offered without
//! a listing of its own — and `licenseUrl` is the agreement published for THAT
//! image: that same listing, whole or at its usage section, or the image's own
//! agreement document on AWS's licence host. So a page is never a page shaped like
//! a listing id to fill the column — an image whose published page this catalog
//! does not hold reports none — and where the page is NOT a listing the licence
//! link is a document of its own or the optional member is absent, never a usage
//! section of a page that has none.
//!
//! The cases are a table spanning the page forms the catalog publishes, each row an
//! image a recorded answer names the page of, backed by invariants asserted over
//! whatever the catalog holds — which is what catches a row no table here writes
//! out.
//!
//! The harness, the paged catalog walk and the member readers are the sibling suite
//! `published_catalog_text_and_links.rs`'s, reused rather than copied.

use std::collections::BTreeSet;

use crate::instance_lifecycle::Emulator;
use crate::published_catalog_text_and_links::{blueprint_catalog, image_of, text};

/// The AWS site every published page is served from. Written out here rather than
/// read off the crate, so this suite pins the host.
const AWS_PRODUCT_PAGE_PREFIX: &str = "https://aws.amazon.com/";

/// The path under [`AWS_PRODUCT_PAGE_PREFIX`] an image offered through an AWS
/// Marketplace listing is published at — the listing is then named by a
/// `prodview-<id>` product view or by the product code of an older listing.
const MARKETPLACE_LISTING_PATH: &str = "marketplace/pp/";

/// The product-view prefix a Marketplace listing id carries where AWS publishes
/// the listing at a product view.
const MARKETPLACE_PRODUCT_VIEW: &str = "prodview-";

/// Where an agreement document of its own is served: the AWS licence host, at
/// `<host>/eula/product/<product>/<agreement>.txt`.
const LICENSE_AGREEMENT_PREFIX: &str = "https://d7umqicpi7263.cloudfront.net/eula/product/";

/// The section of a Marketplace listing that carries an image's usage terms.
const LISTING_USAGE_TERMS_FRAGMENT: &str = "#pdp-usage";

/// Which form the AWS page published for an image takes.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
enum PageForm {
    /// The image's own Marketplace listing, at a `prodview-<id>` product view.
    ListingProductView,
    /// The image's own Marketplace listing, at the product code an older listing
    /// is published under.
    ListingProductCode,
    /// A page of the AWS product site, for an image offered without a Marketplace
    /// listing of its own.
    AwsProductSite,
}

/// Which form the agreement published for an image takes.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum LicenceForm {
    /// The image's own agreement document on the licence host.
    Document,
    /// The usage terms on the image's own listing.
    ListingUsageTerms,
    /// The image's own listing page itself.
    Listing,
    /// None this catalog can name, so the optional member is absent.
    None,
}

/// One published image, the exact page published for it, and the two forms that
/// page and its licence link take.
///
/// SOURCE: the `productUrl` and `licenseUrl` values a recorded `GetBlueprints`
/// answer reports for these rows. The rows span the page forms — two listings at a
/// product view, two at a product code, two pages of the AWS product site — and,
/// across them, every licence form the catalog publishes, so neither form is read
/// off the other.
struct Row {
    blueprint_id: &'static str,
    page: &'static str,
    page_form: PageForm,
    licence_form: LicenceForm,
}

const ROWS: &[Row] = &[
    Row {
        blueprint_id: "windows_server_2025",
        page: "https://aws.amazon.com/marketplace/pp/prodview-g76csvka4r3by",
        page_form: PageForm::ListingProductView,
        licence_form: LicenceForm::Document,
    },
    // An older listing, published at its Marketplace product code rather than at a
    // product view.
    Row {
        blueprint_id: "windows_server_2019",
        page: "https://aws.amazon.com/marketplace/pp/B07QZ4XZ8F",
        page_form: PageForm::ListingProductCode,
        licence_form: LicenceForm::Document,
    },
    Row {
        blueprint_id: "almalinux_9",
        page: "https://aws.amazon.com/marketplace/pp/B01N4R3GJI",
        page_form: PageForm::ListingProductCode,
        licence_form: LicenceForm::Listing,
    },
    Row {
        blueprint_id: "ubuntu_22_04",
        page: "https://aws.amazon.com/marketplace/pp/prodview-goqtn6wuqa2sc",
        page_form: PageForm::ListingProductView,
        licence_form: LicenceForm::Listing,
    },
    Row {
        blueprint_id: "debian_11",
        page: "https://aws.amazon.com/marketplace/pp/prodview-sxzreyutwngxy",
        page_form: PageForm::ListingProductView,
        licence_form: LicenceForm::ListingUsageTerms,
    },
    Row {
        blueprint_id: "centos_stream_9",
        page: "https://aws.amazon.com/marketplace/pp/prodview-ykmb6re2rcouy",
        page_form: PageForm::ListingProductView,
        licence_form: LicenceForm::ListingUsageTerms,
    },
    Row {
        blueprint_id: "freebsd_14",
        page: "https://aws.amazon.com/marketplace/pp/prodview-k66o7o642dfve",
        page_form: PageForm::ListingProductView,
        licence_form: LicenceForm::ListingUsageTerms,
    },
    // A page of the AWS product site: AWS keeps its own page for the current
    // Amazon Linux release, and publishes this image's agreement as a document.
    Row {
        blueprint_id: "amazon_linux_2023",
        page: "https://aws.amazon.com/linux/amazon-linux-2023",
        page_form: PageForm::AwsProductSite,
        licence_form: LicenceForm::Document,
    },
    // Another page of the AWS product site. The recorded answer reports an
    // agreement document for this image but names no document, so the member is
    // absent rather than a usage section of a page that is not a listing.
    Row {
        blueprint_id: "opensuse_15",
        page: "https://aws.amazon.com/lightsail/features/#topic-0",
        page_form: PageForm::AwsProductSite,
        licence_form: LicenceForm::None,
    },
];

/// The form `page` takes, or `None` where it is not a page of the AWS site at all.
fn page_form(page: &str) -> Option<PageForm> {
    let path = page.strip_prefix(AWS_PRODUCT_PAGE_PREFIX)?;
    if path.is_empty() {
        return None;
    }
    match path.strip_prefix(MARKETPLACE_LISTING_PATH) {
        Some(listing) if listing.starts_with(MARKETPLACE_PRODUCT_VIEW) => {
            (listing.len() > MARKETPLACE_PRODUCT_VIEW.len()).then_some(PageForm::ListingProductView)
        }
        Some(listing) => (!listing.is_empty()).then_some(PageForm::ListingProductCode),
        None => Some(PageForm::AwsProductSite),
    }
}

/// Whether `agreement` is a `<product>/<agreement>.txt` document path.
fn is_document_path(agreement: &str) -> bool {
    let parts: Vec<&str> = agreement.split('/').collect();
    parts.len() == 2
        && !parts[0].is_empty()
        && parts[1].ends_with(".txt")
        && parts[1].len() > ".txt".len()
}

/// The licence form the entry reports against its own `page`, or `None` where the
/// value is no published form of that image's agreement.
fn licence_form(license_url: Option<&str>, page: &str) -> Option<LicenceForm> {
    let Some(license_url) = license_url else {
        return Some(LicenceForm::None);
    };
    if let Some(path) = license_url.strip_prefix(LICENSE_AGREEMENT_PREFIX) {
        return is_document_path(path).then_some(LicenceForm::Document);
    }
    if license_url == page {
        return Some(LicenceForm::Listing);
    }
    license_url
        .strip_suffix(LISTING_USAGE_TERMS_FRAGMENT)
        .filter(|listing| *listing == page)
        .map(|_| LicenceForm::ListingUsageTerms)
}

/// RULE: the page an image reports is the one published for THAT image, in the form
/// AWS serves it, and its licence link is the agreement published for that image in
/// the form AWS serves THAT — the two forms are per image, neither read off the
/// other.
#[tokio::test]
async fn the_page_and_licence_forms_an_image_reports_are_the_ones_published_for_it() {
    let emulator = Emulator::new();
    let catalog = blueprint_catalog(&emulator).await;

    for row in ROWS {
        let case = row.blueprint_id;
        let reported = image_of(&catalog, case);

        let product_url = text(&reported, "productUrl");
        assert_eq!(
            product_url, row.page,
            "case {case}: expected the AWS page published for THIS image, {:?}, got {reported:?}",
            row.page
        );
        assert_eq!(
            page_form(&product_url),
            Some(row.page_form),
            "case {case}: expected the published page form {:?}, got {product_url:?}",
            row.page_form
        );

        let license_url = reported["licenseUrl"].as_str();
        assert_eq!(
            licence_form(license_url, &product_url),
            Some(row.licence_form),
            "case {case}: expected the agreement published for THIS image as {:?}, got \
             {license_url:?} against the page {product_url:?}",
            row.licence_form
        );
    }
}

/// RULE, over whatever the catalog holds: every reported page is a page of the AWS
/// site in one of the published forms and is the row's OWN, and every licence link
/// a row reports is that row's own page (whole or at its usage section) or an
/// agreement document — with no link derived from a page that is not a listing.
#[tokio::test]
async fn no_published_image_reports_a_page_or_licence_form_that_is_not_its_own() {
    let emulator = Emulator::new();
    let catalog = blueprint_catalog(&emulator).await;
    assert!(
        catalog.len() > 20,
        "case the whole catalog: expected the published images, got {} rows",
        catalog.len()
    );

    let mut pages: BTreeSet<String> = BTreeSet::new();
    let mut forms: BTreeSet<PageForm> = BTreeSet::new();

    for blueprint in &catalog {
        let case = text(blueprint, "blueprintId");
        // An image whose published page this catalog does not hold reports no page, and then no
        // licence read off one either: an absent optional member says nothing, where a page
        // shaped like a listing id would name another product.
        let Some(product_url) = blueprint["productUrl"].as_str().map(str::to_string) else {
            assert!(
                blueprint["licenseUrl"].is_null(),
                "case {case}: with no page of its own there is no listing to carry this image's \
                 terms, so no licenseUrl either, got {blueprint:?}"
            );
            continue;
        };
        let form = page_form(&product_url).unwrap_or_else(|| {
            panic!(
                "case {case}: expected the AWS page published for this image, in one of the \
                 published forms, got {product_url:?}"
            )
        });
        forms.insert(form);
        assert!(
            pages.insert(product_url.clone()),
            "case {case}: a page is the image's own, so no two images report one, got \
             {product_url:?}"
        );

        let license_url = blueprint["licenseUrl"].as_str();
        let licence = licence_form(license_url, &product_url).unwrap_or_else(|| {
            panic!(
                "case {case}: expected either this image's own page {product_url:?}, whole or at \
                 its usage section, or an agreement document under \
                 {LICENSE_AGREEMENT_PREFIX}…, got {license_url:?}"
            )
        });
        // A page that is not a listing has no usage section and is not a listing
        // page, so neither listing form can carry this image's terms.
        if form == PageForm::AwsProductSite {
            assert!(
                matches!(licence, LicenceForm::Document | LicenceForm::None),
                "case {case}: the page {product_url:?} is not a Marketplace listing, so its \
                 licence link cannot be read off it, got {licence:?} from {license_url:?}"
            );
        }
    }

    // Every page form the catalog publishes is reported, so none is a form the
    // catalog never serves — which a column filled with one shape of id could not
    // show.
    assert_eq!(
        forms.len(),
        3,
        "case the whole catalog: expected every published page form to be reported, got {forms:?}"
    );
}
