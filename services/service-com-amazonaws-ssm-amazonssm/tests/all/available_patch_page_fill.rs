// SPDX-License-Identifier: CC0-1.0

//! Every published product's patch catalogue FILLS a page of the read of it.
//!
//! RULE: `DescribeAvailablePatches` is paginated with a `MaxResults` of "the maximum number
//! of patches to return (per page)", range 1..100
//! (`smithy_query(query="operation", operation="DescribeAvailablePatches")`), and a vendor
//! publishes many patches for one product in each of its releases — an update of every kind
//! it publishes, one per package where it publishes packages — so a product's own catalogue
//! is longer than one page: a read of it at the largest page size is served a FULL page and a
//! token to resume at, rather than a dozen entries and no token.
//!
//! The rows span what the rule generalises over: which supported operating system publishes
//! the product ("currently, `DescribeAvailablePatches` supports only the Amazon Linux 1,
//! Amazon Linux 2, and Windows Server operating systems"), which patch set the product
//! belongs to (an operating system's own and a vendor application's), and the page size the
//! read asks for — and the walk over EVERY product the service publishes for those operating
//! systems, so no published product is left reporting less than a page.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — so what a read reports is what the wire reports.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::available_patches::{member, published_values, request};
use crate::parameter_store::{call, router};

/// The operation under test.
const OPERATION: &str = "DescribeAvailablePatches";

/// The published ceiling of this read's `MaxResults`, which is the page a client asking for
/// as much as it may is served (the same `operation` query: range 1..100).
const MAX_RESULTS_MAX: i64 = 100;

/// The operating systems whose patches this read reports ("currently,
/// `DescribeAvailablePatches` supports only the Amazon Linux 1, Amazon Linux 2, and Windows
/// Server operating systems"), as the modelled `OperatingSystem` values they are.
const SUPPORTED: &[&str] = &["AMAZON_LINUX", "AMAZON_LINUX_2", "WINDOWS"];

/// One page of the read: the patches it reports and the token it hands back.
async fn page(
    router: &MultiServiceRouter,
    case: &str,
    body: &Value,
) -> (Vec<Value>, Option<String>) {
    let (status, response) = call(router, OPERATION, body).await;
    assert_eq!(
        status, 200,
        "case {case}: {OPERATION} must succeed, got {status} {response}"
    );
    let patches = response["Patches"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case}: the read reports a Patches list, got {response}"));
    (
        patches,
        response["NextToken"].as_str().map(str::to_string),
    )
}

/// A read filtered to `product` at `max_results`.
fn product_request(product: &str, max_results: i64) -> Value {
    let mut body = request(&[("PRODUCT", &[product])]);
    body["MaxResults"] = json!(max_results);
    body
}

/// A named product of each supported operating system and patch set reports a FULL page at
/// the largest page size, with a token to resume at, and every patch on that page applies to
/// the product that was searched for.
///
/// The rows are products the patch docs themselves name (`Patch$Product`: "For example,
/// `WindowsServer2016` or `AmazonLinux2018.03`";
/// `DescribeAvailablePatchesRequest$Filters`: `PRODUCT` sample values `WindowsServer2012 |
/// Office 2010 | MicrosoftDefenderAntivirus`), among them products no recorded read named.
#[tokio::test]
async fn a_named_products_catalogue_fills_the_largest_page() {
    let router = router();
    let rows = [
        ("a Windows Server release", "WindowsServer2019"),
        ("another Windows Server release", "WindowsServer2012"),
        ("a Windows client release", "Windows11"),
        ("a vendor application", "Office 2010"),
        ("the vendor's anti-malware product", "MicrosoftDefenderAntivirus"),
        ("an Amazon Linux 1 release", "AmazonLinux2018.03"),
        ("an Amazon Linux 2 release", "AmazonLinux2"),
    ];

    for (case, product) in rows {
        let (patches, token) = page(&router, case, &product_request(product, MAX_RESULTS_MAX)).await;
        assert_eq!(
            i64::try_from(patches.len()).expect("a page length fits an i64"),
            MAX_RESULTS_MAX,
            "case {case}: a MaxResults of {MAX_RESULTS_MAX} returns a full page for {product}, \
             got {} patches",
            patches.len()
        );
        assert!(
            token.is_some(),
            "case {case}: a full page hands back a token to resume at, got none for {product}"
        );
        for patch in &patches {
            assert_eq!(
                member(patch, "Product"),
                Some(product),
                "case {case}: every patch of the page applies to {product}, got {patch}"
            );
        }

        // The page the client asked for is the page it gets, at every size it may ask for:
        // the published floor, a size inside the range and the ceiling.
        for size in [1, 37, MAX_RESULTS_MAX] {
            let case = format!("{case} at MaxResults={size}");
            let (sized, token) = page(&router, &case, &product_request(product, size)).await;
            assert_eq!(
                i64::try_from(sized.len()).expect("a page length fits an i64"),
                size,
                "case {case}: the page is as long as the read asked for, got {} patches",
                sized.len()
            );
            assert!(
                token.is_some(),
                "case {case}: the catalogue is longer than this page, so a token follows it"
            );
            assert_eq!(
                sized.as_slice(),
                &patches[..usize::try_from(size).expect("a page size fits a usize")],
                "case {case}: a smaller page is the start of the larger one"
            );
        }
    }
}

/// EVERY product the supported operating systems publish fills that page — walked over the
/// published product lists rather than a table of named rows, so no published product reports
/// less than a page of patches.
#[tokio::test]
async fn no_published_product_reports_less_than_a_page() {
    let router = router();

    for operating_system in SUPPORTED {
        // The patch sets a product may belong to: an operating system's own and, for the one
        // whose vendor publishes applications, the application set. The products are read
        // from the service's own property catalogue rather than hard-coded here.
        let mut products = published_values(&router, operating_system, "PRODUCT", None).await;
        if *operating_system == "WINDOWS" {
            products.extend(
                published_values(&router, operating_system, "PRODUCT", Some("APPLICATION")).await,
            );
        }
        assert!(
            !products.is_empty(),
            "case {operating_system}: the service publishes products for it, got none"
        );
        for product in products {
            let case = format!("{operating_system} {product}");
            let (patches, token) =
                page(&router, &case, &product_request(&product, MAX_RESULTS_MAX)).await;
            assert_eq!(
                i64::try_from(patches.len()).expect("a page length fits an i64"),
                MAX_RESULTS_MAX,
                "case {case}: the published product fills the largest page, got {} patches",
                patches.len()
            );
            assert!(
                token.is_some(),
                "case {case}: a full page hands back a token to resume at, got none"
            );
        }
    }
}

/// A read naming NO product reports the Windows catalogue, which fills the page too — and
/// resuming at the token it handed back continues where that page stopped.
#[tokio::test]
async fn the_catalogue_a_read_naming_no_product_reports_pages_on() {
    let router = router();
    let mut body = request(&[]);
    body["MaxResults"] = json!(MAX_RESULTS_MAX);

    let (first, token) = page(&router, "the first page", &body).await;
    assert_eq!(
        i64::try_from(first.len()).expect("a page length fits an i64"),
        MAX_RESULTS_MAX,
        "case the first page: it is full, got {} patches",
        first.len()
    );
    let token = token.unwrap_or_else(|| panic!("case the first page: it hands back a token"));

    let mut resumed = body.clone();
    resumed["NextToken"] = json!(token);
    let (second, _) = page(&router, "the resumed page", &resumed).await;
    assert_eq!(
        i64::try_from(second.len()).expect("a page length fits an i64"),
        MAX_RESULTS_MAX,
        "case the resumed page: it is full as well, got {} patches",
        second.len()
    );
    assert!(
        second.iter().all(|patch| !first.contains(patch)),
        "case the resumed page: it reports the patches the first page stopped before"
    );
}
