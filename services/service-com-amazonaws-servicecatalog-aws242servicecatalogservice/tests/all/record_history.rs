// SPDX-License-Identifier: CC0-1.0

//! `ListRecordHistory` over the wire, driven as awsJson1_1 requests through the same
//! `MultiServiceRouter` the production emulator mounts.
//!
//! The rule under test: `ListRecordHistory` REPORTS the stored records of the request
//! operations this account performed — "lists the specified requests or all performed
//! requests" — in reverse chronological order, scoped to the resource the `SearchFilter`
//! names, and paged by `PageSize`/`PageToken`; every reported `RecordDetail` is the one
//! the record's own reader reports, and a record stays in the history once the
//! provisioned product it is about has stopped existing.
//!
//! The rows differ along what the rule generalises over: which request operation minted
//! the record (a provisioning and a termination), which product and provisioned product
//! it is about, which `SearchFilter` key scopes the history and whether its value names a
//! stored resource, the page size the request asks for, and the access level it asks
//! under. Every assertion is about STORED state: each listed record is checked against
//! what the request operation that minted it answered with, or against what
//! `DescribeRecord` — another reader of the same state — reports for it.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_portfolio, create_product_with_info, create_template_bucket,
    emulator_with_template_services, error_code, first_provisioning_artifact_id, message, s3,
    seed_launch_path, stage_template, staged_template_url,
};

/// The `ProductType` of a CloudFormation-backed product, the only kind whose launch
/// stands a stack up (`smithy_query query="shape" shape="ProductType"`).
const CFN_PRODUCT: &str = "CLOUD_FORMATION_TEMPLATE";

/// `RecordStatus`'s terminal value for a request operation that completed
/// (`smithy_query query="shape" shape="RecordStatus"`: CREATED, IN_PROGRESS,
/// IN_PROGRESS_IN_ERROR, SUCCEEDED, FAILED).
const SUCCEEDED: &str = "SUCCEEDED";

/// The `RecordType` of the record `ProvisionProduct` mints
/// (`smithy_query query="doc" shape="RecordDetail" member="RecordType"`: PROVISION_PRODUCT,
/// UPDATE_PROVISIONED_PRODUCT, TERMINATE_PROVISIONED_PRODUCT).
const PROVISION_PRODUCT: &str = "PROVISION_PRODUCT";

/// The `RecordType` of the record `TerminateProvisionedProduct` mints; see
/// [`PROVISION_PRODUCT`] for the three values the member documents.
const TERMINATE_PROVISIONED_PRODUCT: &str = "TERMINATE_PROVISIONED_PRODUCT";

/// The `SearchFilter` key that scopes the history to one product:
/// "`product` - Filter results based on the specified product identifier"
/// (`smithy_query query="doc" shape="ListRecordHistorySearchFilter" member="Key"`).
const FILTER_BY_PRODUCT: &str = "product";

/// The other key that member documents: "`provisionedproduct` - Filter results based on
/// the provisioned product identifier".
const FILTER_BY_PROVISIONED_PRODUCT: &str = "provisionedproduct";

/// The only `AccessLevelFilter$Value` the model supports: "The user to which the access
/// level applies. The only supported value is `self`."
const ACCESS_LEVEL_SELF: &str = "self";

/// How long a poll keeps looking for a condition the emulator's clock owes before it
/// gives up. Far longer than any span this emulator settles on, so a loaded or slow host
/// cannot fail a case a fast one passes: every loop below waits for the CONDITION, never
/// for a fixed time.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What one launch left behind: the product it was launched from, the provisioned product
/// it minted and the record of the request that minted it.
struct Launched {
    product_id: String,
    provisioned_product_id: String,
    provisioned_product_name: String,
    record_id: String,
}

/// A template standing one bucket up — the smallest template whose launch really
/// provisions something.
fn template_for(bucket: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "A staged product template",
        "Resources": {
            "Data": {"Type": "AWS::S3::Bucket", "Properties": {"BucketName": bucket}}
        },
        "Outputs": {"BucketName": {"Value": bucket}}
    })
    .to_string()
}

/// Stage a template, create the product and the portfolio that gives it a launch path,
/// and provision it under `name` — the whole administrator-then-end-user path a launch
/// takes, driven through this crate's shared harness.
async fn launch(router: &MultiServiceRouter, name: &str) -> Launched {
    let key = format!("{name}.template.json");
    stage_template(router, &key, &template_for(name)).await;
    let portfolio = create_portfolio(router, &format!("{name}-portfolio"), "acme", &[], name).await;
    let product = create_product_with_info(
        router,
        name,
        CFN_PRODUCT,
        &json!({"LoadTemplateFromURL": staged_template_url(&key)}),
        name,
    )
    .await;
    let version = first_provisioning_artifact_id(router, &product).await;
    seed_launch_path(router, &product, &portfolio).await;

    let (status, provisioned) = call(
        router,
        "ProvisionProduct",
        &json!({
            "ProductId": product,
            "ProvisioningArtifactId": version,
            "ProvisionedProductName": name,
            "ProvisionToken": format!("{name}-provision"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected the launch to be accepted, got {status} with {provisioned}"
    );
    let detail = &provisioned["RecordDetail"];
    Launched {
        product_id: product,
        provisioned_product_id: detail["ProvisionedProductId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {name:?}: no ProvisionedProductId in {provisioned}"))
            .to_string(),
        provisioned_product_name: name.to_string(),
        record_id: detail["RecordId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {name:?}: no RecordId in {provisioned}"))
            .to_string(),
    }
}

/// List the history under `request`, asserting only that the read is SERVED, and answer
/// the whole body.
async fn history(router: &MultiServiceRouter, case: &str, request: &Value) -> Value {
    let (status, listed) = call(router, "ListRecordHistory", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the history to be listed, got {status} with {listed}"
    );
    listed
}

/// The `RecordId`s of a listed `RecordDetails`, in the order reported.
fn listed_ids(case: &str, listed: &Value) -> Vec<String> {
    listed["RecordDetails"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a RecordDetails list, got {listed}"))
        .iter()
        .map(|detail| {
            detail["RecordId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a record has no RecordId: {detail}"))
                .to_string()
        })
        .collect()
}

/// Look at `record_id` until `DescribeRecord` reports it in the terminal status of an
/// operation that completed, or the deadline passes.
async fn record_succeeds(router: &MultiServiceRouter, case: &str, record_id: &str) {
    let started = std::time::Instant::now();
    loop {
        let (status, described) = call(router, "DescribeRecord", &json!({"Id": record_id})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected record {record_id} to be described, got {status} with \
             {described}"
        );
        if described["RecordDetail"]["Status"].as_str() == Some(SUCCEEDED) {
            return;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected record {record_id} to reach {SUCCEEDED}, last reported \
             {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `RecordDetail` `DescribeRecord` reports for `record_id`.
async fn described_detail(router: &MultiServiceRouter, case: &str, record_id: &str) -> Value {
    let (status, described) = call(router, "DescribeRecord", &json!({"Id": record_id})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected record {record_id} to be described, got {status} with {described}"
    );
    described["RecordDetail"].clone()
}

/// Look at the provisioned product `name` until reading it is REFUSED, or the deadline
/// passes — the termination the clock owes having fallen due.
async fn stops_existing(router: &MultiServiceRouter, case: &str, name: &str) {
    let started = std::time::Instant::now();
    loop {
        let (status, body) =
            call(router, "DescribeProvisionedProduct", &json!({"Name": name})).await;
        if status != 200 {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ResourceNotFoundException"),
                "case {case:?}: a provisioned product that stopped existing is the modelled \
                 not-found, got {status} with {body}"
            );
            return;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected provisioned product {name} to stop existing, last reported \
             {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Walk the whole history a page at a time under `page_size`, and answer every
/// `RecordId` reported, in order.
async fn walk_pages(router: &MultiServiceRouter, case: &str, page_size: u32) -> Vec<String> {
    let mut ids = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({"PageSize": page_size});
        if let Some(token) = &token {
            request["PageToken"] = json!(token);
        }
        let listed = history(router, case, &request).await;
        let page = listed_ids(case, &listed);
        assert!(
            page.len() <= page_size as usize,
            "case {case:?}: expected at most {page_size} records on a page, got {listed}"
        );
        ids.extend(page.clone());
        match listed["NextPageToken"].as_str() {
            Some(next) => {
                assert!(
                    !page.is_empty(),
                    "case {case:?}: expected a further page to follow a non-empty one, got \
                     {listed}"
                );
                token = Some(next.to_string());
            }
            None => return ids,
        }
        assert!(
            ids.len() <= 100,
            "case {case:?}: the paged walk did not terminate, collected {ids:?}"
        );
    }
}

/// Every record the request operations of this account minted is listed, newest first,
/// scoped by the filter the request carries and paged by the size it asks for.
#[tokio::test]
async fn the_history_lists_every_record_newest_first_scoped_and_paged() {
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;

    // An account that has performed no request operation has an empty history, and no
    // further page of it.
    let case = "no request operation performed";
    let listed = history(&router, case, &json!({})).await;
    assert_eq!(
        (
            listed_ids(case, &listed),
            listed["NextPageToken"].is_null()
        ),
        (Vec::<String>::new(), true),
        "case {case:?}: expected an empty history with no further page, got {listed}"
    );

    // Two launches of two different products, started one after the other, and then a
    // termination of the second — three records about two provisioned products, minted in
    // a known order.
    let alpha = launch(&router, "history-alpha").await;
    let beta = launch(&router, "history-beta").await;
    record_succeeds(&router, "the alpha launch", &alpha.record_id).await;
    record_succeeds(&router, "the beta launch", &beta.record_id).await;

    let (status, body) = call(
        &router,
        "TerminateProvisionedProduct",
        &json!({
            "ProvisionedProductId": beta.provisioned_product_id,
            "TerminateToken": "history-beta-terminate",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the termination to be served, got {status} with {body}"
    );
    let termination_record_id = body["RecordDetail"]["RecordId"]
        .as_str()
        .unwrap_or_else(|| panic!("no RecordId in {body}"))
        .to_string();
    record_succeeds(&router, "the beta termination", &termination_record_id).await;
    // The termination the clock owes has fallen due, so beta's provisioned product has
    // stopped existing while its two records have not.
    stops_existing(&router, "beta", &beta.provisioned_product_name).await;

    // "The records, in reverse chronological order": the termination was requested last,
    // and alpha was launched before beta.
    let newest_first = vec![
        termination_record_id.clone(),
        beta.record_id.clone(),
        alpha.record_id.clone(),
    ];
    let case = "the whole history";
    let whole = history(&router, case, &json!({})).await;
    assert_eq!(
        listed_ids(case, &whole),
        newest_first,
        "case {case:?}: expected the records newest first, got {whole}"
    );
    assert!(
        whole["NextPageToken"].is_null(),
        "case {case:?}: expected no further page of a whole history, got {whole}"
    );

    // Every listed record is the record its OWN reader reports: same state, two readers.
    for record_id in &newest_first {
        let case = format!("record {record_id} in the history");
        let listed_detail = whole["RecordDetails"]
            .as_array()
            .expect("a RecordDetails list")
            .iter()
            .find(|detail| detail["RecordId"].as_str() == Some(record_id.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: {record_id} is not in {whole}"))
            .clone();
        assert_eq!(
            listed_detail,
            described_detail(&router, &case, record_id).await,
            "case {case:?}: expected the history to report what DescribeRecord does, got \
             {listed_detail}"
        );
    }

    // The record types are the request operations that minted them, so the history covers
    // both the provisionings and the termination — including the records of a provisioned
    // product that no longer exists.
    let types: Vec<(String, String)> = whole["RecordDetails"]
        .as_array()
        .expect("a RecordDetails list")
        .iter()
        .map(|detail| {
            (
                detail["RecordId"].as_str().unwrap_or_default().to_string(),
                detail["RecordType"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        types,
        vec![
            (
                termination_record_id.clone(),
                TERMINATE_PROVISIONED_PRODUCT.to_string()
            ),
            (beta.record_id.clone(), PROVISION_PRODUCT.to_string()),
            (alpha.record_id.clone(), PROVISION_PRODUCT.to_string()),
        ],
        "expected each record to report the request operation that minted it, got {whole}"
    );
    // The launch really provisioned something, so these are the records of request
    // operations rather than a report of them: alpha's bucket exists and beta's, whose
    // termination has settled, does not.
    let (status, held) = s3(
        &router,
        "HEAD",
        &format!("/{}", alpha.provisioned_product_name),
        b"",
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the alpha launch's bucket to exist, got {status} with {held}"
    );
    let (status, held) = s3(
        &router,
        "HEAD",
        &format!("/{}", beta.provisioned_product_name),
        b"",
    )
    .await;
    assert_ne!(
        status, 200,
        "expected the terminated launch's bucket to be gone, got {status} with {held}"
    );

    // The search filter SCOPES the history. The rows differ along which key scopes it,
    // which resource the value names, how many records that resource has, and whether the
    // filter names a value at all.
    let scoped: [(&str, Value, Vec<String>); 7] = [
        (
            "the product alpha was launched from",
            json!({"Key": FILTER_BY_PRODUCT, "Value": alpha.product_id}),
            vec![alpha.record_id.clone()],
        ),
        (
            "the product beta was launched from",
            json!({"Key": FILTER_BY_PRODUCT, "Value": beta.product_id}),
            vec![termination_record_id.clone(), beta.record_id.clone()],
        ),
        (
            "alpha's provisioned product",
            json!({
                "Key": FILTER_BY_PROVISIONED_PRODUCT,
                "Value": alpha.provisioned_product_id,
            }),
            vec![alpha.record_id.clone()],
        ),
        (
            "beta's provisioned product, which no longer exists",
            json!({
                "Key": FILTER_BY_PROVISIONED_PRODUCT,
                "Value": beta.provisioned_product_id,
            }),
            vec![termination_record_id.clone(), beta.record_id.clone()],
        ),
        (
            "a product nothing was launched from",
            json!({"Key": FILTER_BY_PRODUCT, "Value": "prod-nothinghereatall"}),
            Vec::new(),
        ),
        (
            "a provisioned product id no record is about",
            json!({"Key": FILTER_BY_PROVISIONED_PRODUCT, "Value": alpha.product_id}),
            Vec::new(),
        ),
        (
            "a key naming no value to scope to",
            json!({"Key": FILTER_BY_PRODUCT}),
            newest_first.clone(),
        ),
    ];
    for (case, filter, expected) in scoped {
        let listed = history(&router, case, &json!({"SearchFilter": filter})).await;
        assert_eq!(
            listed_ids(case, &listed),
            expected,
            "case {case:?}: expected the scoped history {expected:?}, got {listed}"
        );
    }

    // The history is PAGED: a walk under any page size reports the same records in the
    // same order as one unpaged read, and the last page of a walk hands back no token.
    // The rows differ along how many records one page holds: fewer than the history, the
    // whole history, more than it, and the model's largest page (`PageSize` is modelled
    // `0..20`).
    for page_size in [1u32, 2, 3, 4, 20] {
        let case = format!("a walk in pages of {page_size}");
        assert_eq!(
            walk_pages(&router, &case, page_size).await,
            newest_first,
            "case {case:?}: expected the paged walk to report the whole history in order"
        );
    }
    // A page size of 0 "asks for no caller-imposed bound": the whole history, as the
    // request that names no page size at all gets.
    let case = "a page size of zero";
    let listed = history(&router, case, &json!({"PageSize": 0})).await;
    assert_eq!(
        listed_ids(case, &listed),
        newest_first,
        "case {case:?}: expected the whole history, got {listed}"
    );

    // Every access level selects this account's set, whichever of the three levels the
    // request asks under (`smithy_query query="shape" shape="AccessLevelFilterKey"`:
    // Account, Role, User).
    for key in ["Account", "Role", "User"] {
        let case = format!("the {key} access level");
        let listed = history(
            &router,
            &case,
            &json!({"AccessLevelFilter": {"Key": key, "Value": ACCESS_LEVEL_SELF}}),
        )
        .await;
        assert_eq!(
            listed_ids(&case, &listed),
            newest_first,
            "case {case:?}: expected this account's whole history, got {listed}"
        );
    }

    // A read changes nothing a later caller sees: the same request answers the same thing
    // twice over.
    let case = "the whole history, read again";
    let again = history(&router, case, &json!({})).await;
    assert_eq!(
        again, whole,
        "case {case:?}: expected a second read to report the same history, got {again} against \
         {whole}"
    );
}

/// A request that scopes or pages the history by something this service does not serve is
/// refused as the parameter error the operation models, over every FORM such a parameter
/// can take.
#[tokio::test]
async fn a_history_request_this_service_cannot_serve_is_refused() {
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;
    let launched = launch(&router, "history-refusals").await;

    // The rows differ along WHICH parameter cannot be served: a search filter key the
    // model does not document (a misspelling, the shape of another API's key, and the
    // documented key in the wrong case), an access level value the model does not support,
    // and a page token this service did not mint (not hex, hex of something that is no
    // cursor of ours, and a hex cursor that is no position).
    let keys = format!("{FILTER_BY_PRODUCT}, {FILTER_BY_PROVISIONED_PRODUCT}");
    let refusals: [(Value, String); 8] = [
        (
            json!({"SearchFilter": {"Key": "productid", "Value": launched.product_id}}),
            format!("Invalid SearchFilter key productid: the valid values are {keys}."),
        ),
        (
            json!({"SearchFilter": {"Key": "provisioned_product", "Value": "x"}}),
            format!("Invalid SearchFilter key provisioned_product: the valid values are {keys}."),
        ),
        (
            json!({"SearchFilter": {"Key": "Product", "Value": launched.product_id}}),
            format!("Invalid SearchFilter key Product: the valid values are {keys}."),
        ),
        (
            json!({"AccessLevelFilter": {"Key": "User", "Value": "someone-else"}}),
            format!(
                "Invalid AccessLevelFilter value someone-else: the only supported value is \
                 {ACCESS_LEVEL_SELF}."
            ),
        ),
        (
            json!({"PageToken": "not-a-page-token"}),
            "PageToken is not a valid page token.".to_string(),
        ),
        (
            json!({"PageToken": "7a"}),
            "PageToken is not a valid page token.".to_string(),
        ),
        (
            // Hex of the record's own id, which is a cursor of this service's shape but
            // no position in a history.
            json!({"PageToken": hex_of(&launched.record_id)}),
            "PageToken is not a valid page token.".to_string(),
        ),
        (
            // Hex of a negative number: well-formed hex, no position.
            json!({"PageToken": hex_of("-1")}),
            "PageToken is not a valid page token.".to_string(),
        ),
    ];
    for (request, expected) in refusals {
        let case = request.to_string();
        let (status, refused) = call(&router, "ListRecordHistory", &request).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "InvalidParametersException"),
            "case {case:?}: expected the modelled parameter error, got {status} with {refused}"
        );
        assert_eq!(
            message(&refused),
            expected,
            "case {case:?}: unexpected refusal sentence, got {refused}"
        );
    }

    // The history itself is served, so the refusals above are about the parameters rather
    // than about the read.
    let case = "the launch's own record";
    let listed = history(&router, case, &json!({})).await;
    assert_eq!(
        listed_ids(case, &listed),
        vec![launched.record_id.clone()],
        "case {case:?}: expected the record the launch minted, got {listed}"
    );
}

/// One string as the hex a page token of this service is encoded in — what a client that
/// read a token and made up another of the same shape would send.
fn hex_of(value: &str) -> String {
    value.bytes().map(|byte| format!("{byte:02x}")).collect()
}
