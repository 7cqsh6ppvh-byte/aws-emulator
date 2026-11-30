// SPDX-License-Identifier: CC0-1.0

//! An Amazon EC2 instance is PRICED through the AWS Price List API's on-demand lookup.
//!
//! RULE: the Price List API publishes one on-demand `AmazonEC2` product per instance type,
//! operating system, Region, tenancy, pre-installed software, capacity status and license
//! model, so the `TERM_MATCH` filter set that pins one published value of each selects
//! exactly ONE SKU, and that SKU's offer document carries its hourly on-demand rate and the
//! billing `operation` the hour is charged under. Every value of that filter set is read off
//! what Amazon EC2 itself reports for the instance, so the instance report has to carry
//! those facts: `Instance$Platform` is the lower-case word `windows` for a Windows instance
//! and absent otherwise ("this value is `windows` for Windows instances; otherwise, it is
//! empty"), the documented `platform` filter selects on exactly that value while an
//! undocumented filter name is refused, and a report answers only the instances of the
//! Region it was asked in.
//!
//! This suite lives beside the router because the rule spans two services: every instance
//! below is launched by Amazon EC2's own `RunInstances` on the SAME engine that serves the
//! Price List API, so each lookup is built from values EC2 reported rather than from values
//! written here, and the SKU each one selects is the catalogue's own.
//!
//! The rows differ along what the rule generalises over: the instance type (a burstable
//! current-generation one, a general purpose one, an Arm one that is priced under one
//! operating system only, a compute optimized one and a previous-generation one), the
//! operating system (a Windows AMI and a `Linux/UNIX` one, both taken from what
//! `DescribeImages` publishes rather than written down), the Region (three, one of which
//! prices the whole fleet), the tenancy of the hardware (shared and dedicated) and the
//! attribute the lookup names the Region by (`regionCode` and the `location` display name).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The service code whose products every lookup below runs over.
const SERVICE_CODE: &str = "AmazonEC2";

/// The Region every Price List call is signed for.
///
/// The Price List API is reached through one endpoint and the Region a product is priced for
/// is an ATTRIBUTE of the product (`location` / `regionCode`), not the Region the client
/// signed for — so every lookup below is signed for the same Region whatever Region its
/// instance runs in.
const PRICING_REGION: &str = "us-east-1";

/// The value `Instance$Platform` publishes for a Windows instance: "this value is `windows`
/// for Windows instances; otherwise, it is empty".
const INSTANCE_PLATFORM_WINDOWS: &str = "windows";

/// The `Instance$PlatformDetails` of an instance launched from a Windows AMI — "the platform
/// details associated with the billing code of the AMI".
const PLATFORM_DETAILS_WINDOWS: &str = "Windows";

/// The `Instance$PlatformDetails` of an instance launched from an AMI billed as plain Linux.
const PLATFORM_DETAILS_LINUX: &str = "Linux/UNIX";

/// The `capacitystatus` of the hour a RUNNING instance uses, as
/// `GetAttributeValues(ServiceCode='AmazonEC2', AttributeName='capacitystatus')` publishes
/// it — the other published statuses price a reservation's held or allocated hour.
const CAPACITY_STATUS_USED: &str = "Used";

/// The `preInstalledSw` of an instance carrying no pre-installed software, as
/// `GetAttributeValues(AmazonEC2, preInstalledSw)` publishes it.
const PRE_INSTALLED_SW_NONE: &str = "NA";

/// The `licenseModel` of an instance that brings no license of its own, as
/// `GetAttributeValues(AmazonEC2, licenseModel)` publishes it.
const NO_LICENSE_REQUIRED: &str = "No License required";

/// The unit an instance hour is priced per.
const HOURLY_UNIT: &str = "Hrs";

/// The term type the on-demand prices of an offer document live under.
const ON_DEMAND: &str = "OnDemand";

/// The Price List `operatingSystem` that prices an hour of the platform an instance reports.
///
/// Left: the `Instance$PlatformDetails` an instance reports. Right: the values
/// `GetAttributeValues(AmazonEC2, operatingSystem)` publishes, which
/// [`the_lookups_fixed_dimensions_are_values_the_service_publishes`] asserts these are among.
const PRICED_OPERATING_SYSTEM: &[(&str, &str)] = &[
    (PLATFORM_DETAILS_LINUX, "Linux"),
    (PLATFORM_DETAILS_WINDOWS, "Windows"),
];

/// The Price List `tenancy` that prices an hour of the hardware an instance reports.
///
/// Left: the `Placement$Tenancy` an instance reports ("default | dedicated | host"). Right:
/// the values `GetAttributeValues(AmazonEC2, tenancy)` publishes. `host` is left out on
/// purpose: an instance on a Dedicated Host is billed through the HOST's own product rather
/// than through a per-instance hour.
const PRICED_TENANCY: &[(&str, &str)] = &[("default", "Shared"), ("dedicated", "Dedicated")];

/// One row of the table: where the instance runs, what it runs and on what hardware.
struct Row {
    case: &'static str,
    region: &'static str,
    /// Whether the launch names the Region's Windows AMI rather than its `Linux/UNIX` one.
    windows: bool,
    instance_type: &'static str,
    /// The architecture of that instance type, which an AMI it is launched from has to match.
    architecture: &'static str,
    /// The `Placement$Tenancy` the launch asks for.
    tenancy: &'static str,
}

/// The instances this suite launches.
const ROWS: &[Row] = &[
    Row {
        case: "a shared-tenancy Linux instance of a burstable type",
        region: "us-west-2",
        windows: false,
        instance_type: "t3.nano",
        architecture: ARCHITECTURE_X86_64,
        tenancy: "default",
    },
    Row {
        case: "a Windows instance of that same type and Region",
        region: "us-west-2",
        windows: true,
        instance_type: "t3.nano",
        architecture: ARCHITECTURE_X86_64,
        tenancy: "default",
    },
    Row {
        case: "a Linux instance on dedicated hardware",
        region: "us-west-2",
        windows: false,
        instance_type: "m5.large",
        architecture: ARCHITECTURE_X86_64,
        tenancy: "dedicated",
    },
    Row {
        case: "a Linux instance of an Arm instance type",
        region: "us-east-1",
        windows: false,
        instance_type: "m6g.large",
        architecture: ARCHITECTURE_ARM64,
        tenancy: "default",
    },
    Row {
        case: "a Windows instance in the Region that prices the whole fleet",
        region: "us-east-1",
        windows: true,
        instance_type: "c5.xlarge",
        architecture: ARCHITECTURE_X86_64,
        tenancy: "default",
    },
    Row {
        case: "a Linux instance of a previous-generation type in a third Region",
        region: "eu-west-1",
        windows: false,
        instance_type: "t2.micro",
        architecture: ARCHITECTURE_X86_64,
        tenancy: "default",
    },
    Row {
        case: "a Windows instance in that third Region",
        region: "eu-west-1",
        windows: true,
        instance_type: "m5.large",
        architecture: ARCHITECTURE_X86_64,
        tenancy: "default",
    },
];

/// One of the two architectures the rows launch on, which an AMI and an instance type have to
/// agree on — as the `architecture` filter of `DescribeImages` spells it.
const ARCHITECTURE_X86_64: &str = "x86_64";

/// See [`ARCHITECTURE_X86_64`].
const ARCHITECTURE_ARM64: &str = "arm64";

/// What an AMI a row launches from has to be: the Region it is published in, whether it is a
/// Windows one, and the architecture it runs.
type ImageKey = (&'static str, bool, &'static str);

/// One emulator carrying Amazon EC2 and the AWS Price List API over ONE shared engine, as
/// the production router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These calls exercise the services, not SigV4: each carries a credential scope so the
    // router can name the service and the Region, but no real signature.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_pricing_awspricelistservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` and `region`,
/// which is what routes the request and which Region it is answered for.
fn authorization(signing_name: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One form field.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// POST one ec2Query action signed for `region`, answering its status and XML body.
async fn ec2(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One ec2Query action that must be served, as its body.
async fn ec2_ok(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = ec2(router, region, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action} in {region}, got {status} with {body}"
    );
    body
}

/// POST one Price List operation, answering its status and parsed body.
async fn pricing(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("api.pricing.{PRICING_REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSPriceListService.{operation}"))
        .header("authorization", authorization("pricing", PRICING_REGION))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One Price List operation that must be served, as its parsed body.
async fn pricing_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = pricing(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with {parsed}"
    );
    parsed
}

/// A `TERM_MATCH` filter per `(field, value)` pair: the comparison `FilterType` documents for
/// an exact value.
fn term_matches(pairs: &[(&str, String)]) -> Value {
    Value::Array(
        pairs
            .iter()
            .map(|(field, value)| json!({ "Type": "TERM_MATCH", "Field": field, "Value": value }))
            .collect(),
    )
}

/// The filter set that identifies ONE on-demand compute SKU: one published value of every
/// attribute that distinguishes such a product.
fn on_demand_filters(
    instance_type: &str,
    operating_system: &str,
    region_field: &str,
    region_value: &str,
    tenancy: &str,
) -> Value {
    term_matches(&[
        ("instanceType", instance_type.to_string()),
        ("operatingSystem", operating_system.to_string()),
        (region_field, region_value.to_string()),
        ("tenancy", tenancy.to_string()),
        ("preInstalledSw", PRE_INSTALLED_SW_NONE.to_string()),
        ("capacitystatus", CAPACITY_STATUS_USED.to_string()),
        ("licenseModel", NO_LICENSE_REQUIRED.to_string()),
    ])
}

/// The offer documents a `GetProducts` response carries: each `PriceList` element is a JSON
/// document carried as a string.
fn offer_documents(response: &Value) -> Vec<Value> {
    response
        .get("PriceList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item.as_str())
        .filter_map(|text| serde_json::from_str(text).ok())
        .collect()
}

/// One offer document's SKU.
fn sku_of(document: &Value) -> String {
    document
        .pointer("/product/sku")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One product attribute of an offer document.
fn attribute_of(document: &Value, name: &str) -> String {
    document
        .pointer(&format!("/product/attributes/{name}"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The ONE product `filters` selects, which is what a price lookup is: a filter set that
/// matched anything else identifies no single price.
async fn one_product(router: &MultiServiceRouter, case: &str, filters: &Value) -> Value {
    let response = pricing_ok(
        router,
        case,
        "GetProducts",
        &json!({ "ServiceCode": SERVICE_CODE, "Filters": filters }),
    )
    .await;
    let documents = offer_documents(&response);
    let skus: Vec<String> = documents.iter().map(sku_of).collect();
    assert_eq!(
        documents.len(),
        1,
        "case {case:?}: the filter set {filters} must match exactly one SKU, got {} ({skus:?})",
        documents.len()
    );
    documents.into_iter().next().expect("exactly one document")
}

/// The hourly on-demand rate one offer document states, in USD.
///
/// An instance hour is priced by one on-demand term with one price dimension, so a document
/// that states more than one of either does not state "the" hourly rate at all.
fn hourly_on_demand_rate(case: &str, document: &Value) -> f64 {
    let terms = document
        .pointer(&format!("/terms/{ON_DEMAND}"))
        .and_then(Value::as_object)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected {ON_DEMAND} terms, got {document}");
        });
    assert_eq!(
        terms.len(),
        1,
        "case {case:?}: expected one on-demand term, got {} in {document}",
        terms.len()
    );
    let term = terms.values().next().expect("exactly one term");
    let dimensions = term
        .get("priceDimensions")
        .and_then(Value::as_object)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected price dimensions, got {term}");
        });
    assert_eq!(
        dimensions.len(),
        1,
        "case {case:?}: expected one price dimension, got {} in {term}",
        dimensions.len()
    );
    let dimension = dimensions.values().next().expect("exactly one dimension");
    assert_eq!(
        dimension.get("unit").and_then(Value::as_str),
        Some(HOURLY_UNIT),
        "case {case:?}: an instance hour must be priced per {HOURLY_UNIT}, got {dimension}"
    );
    let stated = dimension
        .pointer("/pricePerUnit/USD")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a USD rate, got {dimension}");
        });
    let rate: f64 = stated.parse().unwrap_or_else(|_| {
        panic!("case {case:?}: expected a numeric rate, got {stated:?}");
    });
    assert!(
        rate > 0.0,
        "case {case:?}: expected a positive hourly rate, got {stated:?}"
    );
    rate
}

/// Every value the Price List API publishes for one attribute of [`SERVICE_CODE`], paged to
/// the end.
async fn published_attribute_values(router: &MultiServiceRouter, attribute: &str) -> Vec<String> {
    let mut body = json!({
        "ServiceCode": SERVICE_CODE,
        "AttributeName": attribute,
        "MaxResults": 100,
    });
    let mut collected: Vec<String> = Vec::new();
    let mut pages = 0usize;
    loop {
        let page = pricing_ok(router, attribute, "GetAttributeValues", &body).await;
        collected.extend(
            page.get("AttributeValues")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|entry| entry.get("Value").and_then(Value::as_str))
                .map(str::to_string),
        );
        pages += 1;
        let Some(token) = page.get("NextToken").and_then(Value::as_str) else {
            break;
        };
        body["NextToken"] = Value::from(token);
        assert!(
            pages < 200,
            "case {attribute:?}: paging must terminate, still holding a token after {pages} \
             pages"
        );
    }
    collected
}

/// The AMI of `region` a row launches from, taken from what that Region's own
/// `DescribeImages` publishes rather than written down.
///
/// A Windows AMI is selected server-side through the operation's documented `platform`
/// filter; a Linux one is the first published image of the asked-for architecture whose own
/// `platformDetails` report names [`PLATFORM_DETAILS_LINUX`] — read one image at a time, so
/// each member belongs to the image it was read from.
async fn published_image(
    router: &MultiServiceRouter,
    region: &str,
    windows: bool,
    architecture: &str,
) -> String {
    let mut params = vec![
        p("Filter.1.Name", "architecture"),
        p("Filter.1.Value.1", architecture),
    ];
    if windows {
        params.push(p("Filter.2.Name", "platform"));
        params.push(p("Filter.2.Value.1", INSTANCE_PLATFORM_WINDOWS));
    }
    let case = format!("the {region} catalogue");
    let published = ec2_ok(router, &case, region, "DescribeImages", &params).await;
    for image_id in elements(&published, "imageId") {
        if windows {
            return image_id;
        }
        let described = ec2_ok(
            router,
            &case,
            region,
            "DescribeImages",
            &[p("ImageId.1", &image_id)],
        )
        .await;
        if opt_element(&described, "platformDetails").as_deref() == Some(PLATFORM_DETAILS_LINUX)
            && opt_element(&described, "platform").is_none()
        {
            return image_id;
        }
    }
    let wanted = if windows {
        PLATFORM_DETAILS_WINDOWS
    } else {
        PLATFORM_DETAILS_LINUX
    };
    panic!(
        "case {case:?}: the catalogue must publish an {architecture} AMI billed as \
         {wanted:?}, got {published}"
    )
}

/// The AMI every row launches from, discovered once per `(Region, platform, architecture)`.
async fn published_images(router: &MultiServiceRouter) -> BTreeMap<ImageKey, String> {
    let mut images: BTreeMap<ImageKey, String> = BTreeMap::new();
    for row in ROWS {
        let key = (row.region, row.windows, row.architecture);
        if let Entry::Vacant(entry) = images.entry(key) {
            let image_id = published_image(router, row.region, row.windows, row.architecture).await;
            entry.insert(image_id);
        }
    }
    images
}

/// Launch one row's instance and answer the id Amazon EC2 minted for it.
async fn launch(
    router: &MultiServiceRouter,
    row: &Row,
    images: &BTreeMap<ImageKey, String>,
) -> String {
    let image_id = &images[&(row.region, row.windows, row.architecture)];
    let body = ec2_ok(
        router,
        row.case,
        row.region,
        "RunInstances",
        &[
            p("ImageId", image_id),
            p("InstanceType", row.instance_type),
            p("Placement.Tenancy", row.tenancy),
            p("MinCount", "1"),
            p("MaxCount", "1"),
        ],
    )
    .await;
    element(&body, "instanceId")
}

/// What Amazon EC2 reports about ONE instance, read out of a `DescribeInstances` that named
/// exactly that instance so every member belongs to it.
#[derive(Debug)]
struct Reported {
    instance_type: String,
    /// `Instance$Platform` — absent for an instance that is not a Windows one.
    platform: Option<String>,
    platform_details: String,
    usage_operation: String,
    /// The `Placement$Tenancy` of the hardware the instance runs on.
    tenancy: String,
}

async fn reported(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    instance_id: &str,
) -> Reported {
    let body = ec2_ok(
        router,
        case,
        region,
        "DescribeInstances",
        &[p("InstanceId.1", instance_id)],
    )
    .await;
    Reported {
        instance_type: element(&body, "instanceType"),
        platform: opt_element(&body, "platform"),
        platform_details: element(&body, "platformDetails"),
        usage_operation: element(&body, "usageOperation"),
        tenancy: element(&body, "tenancy"),
    }
}

/// The instance ids a `DescribeInstances` signed for `region` reports for `params`, sorted.
async fn swept(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    params: &[(String, String)],
) -> Vec<String> {
    let body = ec2_ok(router, case, region, "DescribeInstances", params).await;
    let mut ids = elements(&body, "instanceId");
    ids.sort();
    ids.dedup();
    ids
}

/// The right-hand value of a mapping table, or a panic naming the value it holds no row for.
fn mapped(case: &str, table: &[(&str, &str)], reported: &str) -> String {
    table
        .iter()
        .find(|(from, _)| *from == reported)
        .map(|(_, to)| (*to).to_string())
        .unwrap_or_else(|| {
            panic!("case {case:?}: no priced dimension is recorded for {reported:?}")
        })
}

/// The values this suite writes into its lookups are values the service itself publishes for
/// the attribute they pin — so the lookups are built from the published catalogue rather than
/// from one recorded request.
#[tokio::test]
async fn the_lookups_fixed_dimensions_are_values_the_service_publishes() {
    let router = emulator();
    // (the attribute, the values this suite writes for it)
    let rows: [(&str, &[&str]); 5] = [
        ("capacitystatus", &[CAPACITY_STATUS_USED]),
        ("preInstalledSw", &[PRE_INSTALLED_SW_NONE]),
        ("licenseModel", &[NO_LICENSE_REQUIRED]),
        ("tenancy", &["Shared", "Dedicated"]),
        ("operatingSystem", &["Linux", "Windows"]),
    ];
    for (attribute, written) in rows {
        let published = published_attribute_values(&router, attribute).await;
        for value in written {
            assert!(
                published.iter().any(|entry| entry == value),
                "case {attribute:?}: {value:?} must be one of the published values, got \
                 {published:?}"
            );
        }
    }
}

/// The lookup an instance's own report identifies selects exactly one SKU, in every Region,
/// under either attribute that names the Region, and that SKU prices the hour the instance
/// is billed for.
#[tokio::test]
async fn an_instance_is_priced_by_the_on_demand_lookup_its_report_identifies() {
    let router = emulator();
    let images = published_images(&router).await;

    // Launch every row's instance, keeping the id EC2 minted for it.
    let mut launched: Vec<String> = Vec::new();
    for row in ROWS {
        launched.push(launch(&router, row, &images).await);
    }

    // Each row's price, derived from what EC2 reports about its instance.
    let mut priced: Vec<(String, String, f64)> = Vec::new();
    for (row, instance_id) in ROWS.iter().zip(&launched) {
        let case = row.case;
        let report = reported(&router, case, row.region, instance_id).await;

        // The platform word, which is also the value the lookup's operating system is read
        // through: the lower-case literal for a Windows instance, nothing for any other.
        let expected_platform = if row.windows {
            Some(INSTANCE_PLATFORM_WINDOWS)
        } else {
            None
        };
        assert_eq!(
            report.platform.as_deref(),
            expected_platform,
            "case {case:?}: expected the platform {expected_platform:?}, got {report:?}"
        );
        let expected_details = if row.windows {
            PLATFORM_DETAILS_WINDOWS
        } else {
            PLATFORM_DETAILS_LINUX
        };
        assert_eq!(
            report.platform_details, expected_details,
            "case {case:?}: expected the platform details {expected_details:?}, got {report:?}"
        );
        assert_eq!(
            report.instance_type, row.instance_type,
            "case {case:?}: expected the launched instance type, got {report:?}"
        );
        assert_eq!(
            report.tenancy, row.tenancy,
            "case {case:?}: expected the launched tenancy, got {report:?}"
        );

        let operating_system = mapped(case, PRICED_OPERATING_SYSTEM, &report.platform_details);
        let tenancy = mapped(case, PRICED_TENANCY, &report.tenancy);

        // The lookup naming the Region by its code, and the same lookup naming it by the
        // display name the matched product itself publishes: both identify the one SKU.
        let by_code = on_demand_filters(
            &report.instance_type,
            &operating_system,
            "regionCode",
            row.region,
            &tenancy,
        );
        let product = one_product(&router, case, &by_code).await;
        let sku = sku_of(&product);
        let location = attribute_of(&product, "location");
        assert!(
            !location.is_empty(),
            "case {case:?}: the matched product must publish a location, got {product}"
        );
        let by_location = on_demand_filters(
            &report.instance_type,
            &operating_system,
            "location",
            &location,
            &tenancy,
        );
        let same = one_product(&router, case, &by_location).await;
        assert_eq!(
            sku_of(&same),
            sku,
            "case {case:?}: the lookup naming {location:?} must select the SKU the \
             {:?} lookup did, got {same}",
            row.region
        );

        // The SKU prices THIS instance's hour: every dimension the lookup pinned is the
        // product's own, it is the Region the instance runs in, and the billing operation it
        // is charged under is the one the instance reports.
        for (attribute, expected) in [
            ("instanceType", report.instance_type.clone()),
            ("operatingSystem", operating_system.clone()),
            ("tenancy", tenancy.clone()),
            ("capacitystatus", CAPACITY_STATUS_USED.to_string()),
            ("preInstalledSw", PRE_INSTALLED_SW_NONE.to_string()),
            ("licenseModel", NO_LICENSE_REQUIRED.to_string()),
            ("regionCode", row.region.to_string()),
            ("operation", report.usage_operation.clone()),
        ] {
            assert_eq!(
                attribute_of(&product, attribute),
                expected,
                "case {case:?}: expected {attribute} {expected:?}, got {product}"
            );
        }
        let rate = hourly_on_demand_rate(case, &product);
        priced.push((sku, report.usage_operation, rate));
    }

    // The operating system PARTITIONS the price: the first two rows are the same instance
    // type in the same Region, and the hour of each is a product of its own, billed under its
    // own operation code.
    let (linux_sku, linux_operation, _) = &priced[0];
    let (windows_sku, windows_operation, _) = &priced[1];
    assert_ne!(
        linux_sku, windows_sku,
        "the Linux and Windows hours of one instance type in one Region must be different \
         SKUs, both answered {linux_sku:?}"
    );
    assert_ne!(
        linux_operation, windows_operation,
        "the Linux and Windows hours must be billed under different operations, both \
         answered {linux_operation:?}"
    );

    // Every row's SKU is distinct: each lookup identified its own product rather than all of
    // them landing on one.
    let distinct: BTreeSet<&String> = priced.iter().map(|(sku, _, _)| sku).collect();
    assert_eq!(
        distinct.len(),
        priced.len(),
        "each row must be priced by its own SKU, got {:?}",
        priced.iter().map(|(sku, _, _)| sku).collect::<Vec<_>>()
    );
}

/// A Region's instance sweep reports its own instances only, and the documented `platform`
/// filter partitions the Windows ones from the rest — while a name the operation does not
/// document is refused rather than ignored.
#[tokio::test]
async fn a_regions_sweep_is_its_own_and_the_platform_filter_partitions_it() {
    let router = emulator();
    let images = published_images(&router).await;

    // The ids launched in each Region, and of those the ones running Windows.
    let mut by_region: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut windows_by_region: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for row in ROWS {
        let instance_id = launch(&router, row, &images).await;
        by_region
            .entry(row.region)
            .or_default()
            .push(instance_id.clone());
        if row.windows {
            windows_by_region
                .entry(row.region)
                .or_default()
                .push(instance_id);
        }
    }

    for (region, ids) in &by_region {
        let mut expected = ids.clone();
        expected.sort();
        let case = format!("the {region} sweep");
        let found = swept(&router, &case, region, &[]).await;
        assert_eq!(
            found, expected,
            "case {case:?}: expected only the instances launched in {region}, got {found:?}"
        );

        let mut expected_windows = windows_by_region.get(region).cloned().unwrap_or_default();
        expected_windows.sort();
        let case = format!("the {region} platform filter");
        let found = swept(
            &router,
            &case,
            region,
            &[
                p("Filter.1.Name", "platform"),
                p("Filter.1.Value.1", INSTANCE_PLATFORM_WINDOWS),
            ],
        )
        .await;
        assert_eq!(
            found, expected_windows,
            "case {case:?}: expected only the Windows instances of {region}, got {found:?}"
        );

        // A filter value no instance's platform carries selects none of them, which is a
        // served answer rather than a refusal.
        let case = format!("the {region} sweep for a platform nothing runs");
        let found = swept(
            &router,
            &case,
            region,
            &[
                p("Filter.1.Name", "platform"),
                p("Filter.1.Value.1", "linux"),
            ],
        )
        .await;
        assert!(
            found.is_empty(),
            "case {case:?}: expected no instance, got {found:?}"
        );
    }

    // A name the operation does not document is refused with EC2's own sentence for it, the
    // name taken from the request — so a caller that misspells the supported one is told so
    // rather than answered a wider set.
    for name in ["platfrom", "platform-word"] {
        let case = format!("the undocumented filter {name:?}");
        let (status, body) = ec2(
            &router,
            "us-west-2",
            "DescribeInstances",
            &[p("Filter.1.Name", name), p("Filter.1.Value.1", "windows")],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        assert_eq!(
            elements(&body, "Code").first().map(String::as_str),
            Some("InvalidParameterValue"),
            "case {case:?}: expected InvalidParameterValue, got {body}"
        );
        // Read through the decoding reader: the sentence quotes the name, and an XML text
        // node carries that quote escaped.
        assert_eq!(
            elements(&body, "Message").first().map(String::as_str),
            Some(format!("The filter '{name}' is invalid").as_str()),
            "case {case:?}: expected EC2's unknown-filter sentence, got {body}"
        );
    }
}
