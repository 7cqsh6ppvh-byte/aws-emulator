// SPDX-License-Identifier: CC0-1.0

//! The metadata Service Catalog itself puts on the record of a provisioning, read back over
//! the wire through the same `MultiServiceRouter` the production emulator mounts.
//!
//! Two rules under test, both about what a record reports BESIDE what the caller asked for,
//! driven over ONE set of launches so each row is a case of both:
//!
//! * `RecordTags` — the record of a request that PROVISIONS a product reports the five
//!   service-managed `aws:servicecatalog:*` tags recording the graph that provisioning went
//!   through (the product, the principal that asked for it, the product version, the
//!   portfolio whose launch path granted it and the provisioned product it minted), in that
//!   order and ahead of the caller's own `Tags`, from the instant the provisioning has been
//!   performed — the answer to the request that STARTS it, where nothing is provisioned yet,
//!   reports the caller's tags alone.
//! * `RecordOutputs` — a CloudFormation-backed launch reports the stack it stood up FIRST,
//!   under `CloudformationStackARN` and described by Service Catalog's own fixed sentence,
//!   ahead of the outputs the product's own template declares.
//!
//! Every expected value is read back from the API that OWNS it rather than spelled here: the
//! portfolio's ARN from `DescribePortfolio`, the product's from `DescribeProductAsAdmin`, the
//! version from `ListProvisioningArtifacts`, the provisioned product's ARN from
//! `DescribeProvisionedProduct` and the principal from the identity the harness's credential
//! speaks for. So an assertion can only pass if the tag names the very resource the catalogue
//! reports.
//!
//! The rows differ along what the rules generalise over: how many tags the request carries,
//! whether the caller tags one of the service's own keys, how many outputs the template
//! declares (none, one, several) and whether the product type launches a stack at all.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_portfolio, create_product_of_type, create_product_with_info,
    create_template_bucket, emulator_with_template_services, first_provisioning_artifact_id,
    harness_principal_arn, seed_launch_path, stage_template, staged_template_url, tag_list,
    ACCOUNT_ID,
};

/// The `ProductType` of a CloudFormation-backed product, the only kind whose launch stands a
/// stack up (`smithy_query query="shape" shape="ProductType"`).
const CFN_PRODUCT: &str = "CLOUD_FORMATION_TEMPLATE";

/// A `ProductType` that stands no stack up, so a launch of it produces no outputs at all
/// while still going through a launch graph.
const EXTERNAL_PRODUCT: &str = "EXTERNAL";

/// The five tags Service Catalog records a provisioning's launch graph with, in the order it
/// reports them as `RecordTags`. Stated once here and asserted against the resource the
/// catalogue itself reports for each one.
const TAG_KEYS: [&str; 5] = [
    "aws:servicecatalog:productArn",
    "aws:servicecatalog:provisioningPrincipalArn",
    "aws:servicecatalog:provisioningArtifactIdentifier",
    "aws:servicecatalog:portfolioArn",
    "aws:servicecatalog:provisionedProductArn",
];

/// The prefix of every key the five service-managed tags use, which is what tells a caller's
/// own tag from the service's own record of what it provisioned.
const SERVICE_TAG_PREFIX: &str = "aws:servicecatalog:";

/// The `OutputKey` the stack a CloudFormation-backed launch stood up is reported under.
const STACK_ARN_OUTPUT: &str = "CloudformationStackARN";

/// The `Description` that stack entry carries: Service Catalog's own fixed text, the same
/// sentence for every launch, rather than anything a template declares.
const STACK_ARN_OUTPUT_DESCRIPTION: &str = "The ARN of the launched Cloudformation Stack";

/// `RecordStatus`'s terminal value for a request operation that completed
/// (`smithy_query query="shape" shape="RecordStatus"`).
const SUCCEEDED: &str = "SUCCEEDED";

/// How long a poll keeps looking for a condition the emulator's clock owes before it gives
/// up. Far longer than any span this emulator settles on, so a loaded or slow host cannot
/// fail a case a fast one passes: the loop waits for the CONDITION, never for a fixed time.
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How long a poll waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One row of the table: the product a launch is made from, the tags the request carries and
/// the outputs that product's template declares.
struct Row {
    case: &'static str,
    /// The provisioned product's name, and the stem of every resource the row seeds.
    name: &'static str,
    product_type: &'static str,
    /// The `Tags` the provisioning request carries.
    tags: &'static [(&'static str, &'static str)],
    /// The template's `Outputs` declarations: key, value and description. Empty for a
    /// template declaring none — and for a product type whose launch stands no stack up.
    declared: &'static [(&'static str, &'static str, Option<&'static str>)],
}

/// What one row's seeding and launch left behind, with the values every assertion about it
/// is made against — each read back from the API that owns it.
struct Launched {
    record_id: String,
    provisioned_product_id: String,
    /// The five service-managed tags this launch must report, in the order they are
    /// reported: product ARN, principal ARN, version, portfolio ARN, provisioned product ARN.
    expected_service_tags: Vec<(String, String)>,
    /// The `RecordTags` the provisioning request ITSELF answered with, which carries only
    /// the caller's own tags: nothing has been provisioned when the request is accepted.
    accepted_tags: Vec<(String, String)>,
}

/// A template standing one bucket up and declaring `declared` as its `Outputs` — the shape
/// of every template this suite stages, so the rows differ only in what they declare.
fn template_for(bucket: &str, declared: &[(&str, &str, Option<&str>)]) -> String {
    let mut document = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "A staged product template",
        "Resources": {
            "Data": {"Type": "AWS::S3::Bucket", "Properties": {"BucketName": bucket}}
        }
    });
    if !declared.is_empty() {
        let mut outputs = Map::new();
        for (key, value, description) in declared {
            let mut entry = json!({"Value": value});
            if let Some(description) = description {
                entry["Description"] = json!(description);
            }
            outputs.insert((*key).to_string(), entry);
        }
        document["Outputs"] = Value::Object(outputs);
    }
    document.to_string()
}

/// The `Key`/`Value` pairs of a reported tag list, in the order reported.
fn tag_pairs(case: &str, tags: &Value) -> Vec<(String, String)> {
    tags.as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a tag list, got {tags}"))
        .iter()
        .map(|tag| {
            let key = tag["Key"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a tag has no Key: {tag}"));
            let value = tag["Value"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: tag {key} has no Value: {tag}"));
            (key.to_string(), value.to_string())
        })
        .collect()
}

/// Seed one row's portfolio, product and launch path, provision it, and answer what the
/// launch left behind.
///
/// Asserts only what the request is ACCEPTED as; the launch is settled by the clock, so the
/// caller polls for it afterwards.
async fn launch(router: &MultiServiceRouter, row: &Row) -> Launched {
    let portfolio_id =
        create_portfolio(router, &format!("{}-portfolio", row.name), "acme", &[], row.name).await;
    let product_id = if row.product_type == CFN_PRODUCT {
        let key = format!("{}.template.json", row.name);
        stage_template(router, &key, &template_for(row.name, row.declared)).await;
        create_product_with_info(
            router,
            row.name,
            row.product_type,
            &json!({"LoadTemplateFromURL": staged_template_url(&key)}),
            row.name,
        )
        .await
    } else {
        create_product_of_type(router, row.name, row.product_type, row.name).await
    };
    let version = first_provisioning_artifact_id(router, &product_id).await;
    let path_id = seed_launch_path(router, &product_id, &portfolio_id).await;

    // The ARNs the catalogue itself reports for the two resources of the launch path.
    let (status, portfolio) = call(router, "DescribePortfolio", &json!({"Id": portfolio_id})).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the portfolio to be described, got {status} with {portfolio}",
        row.case
    );
    let portfolio_arn = portfolio["PortfolioDetail"]["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no portfolio ARN in {portfolio}", row.case))
        .to_string();
    let (status, product) = call(router, "DescribeProductAsAdmin", &json!({"Id": product_id})).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the product to be described, got {status} with {product}",
        row.case
    );
    let product_arn = product["ProductViewDetail"]["ProductARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no ProductARN in {product}", row.case))
        .to_string();

    let mut request = json!({
        "ProductId": product_id,
        "ProvisioningArtifactId": version,
        "PathId": path_id,
        "ProvisionedProductName": row.name,
        "ProvisionToken": format!("{}-provision", row.name),
    });
    if !row.tags.is_empty() {
        request["Tags"] = tag_list(row.tags);
    }
    let (status, provisioned) = call(router, "ProvisionProduct", &request).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the launch to be accepted, got {status} with {provisioned}",
        row.case
    );
    let detail = &provisioned["RecordDetail"];
    let record_id = detail["RecordId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no RecordId in {provisioned}", row.case))
        .to_string();
    let provisioned_product_id = detail["ProvisionedProductId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no ProvisionedProductId in {provisioned}", row.case))
        .to_string();

    let (status, described) = call(
        router,
        "DescribeProvisionedProduct",
        &json!({"Id": provisioned_product_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the provisioned product to be described, got {status} with \
         {described}",
        row.case
    );
    let provisioned_product_arn = described["ProvisionedProductDetail"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no Arn in {described}", row.case))
        .to_string();

    let expected_service_tags: Vec<(String, String)> = TAG_KEYS
        .iter()
        .zip([
            product_arn,
            harness_principal_arn(),
            version,
            portfolio_arn,
            provisioned_product_arn,
        ])
        .map(|(key, value)| ((*key).to_string(), value))
        .collect();

    Launched {
        record_id,
        provisioned_product_id,
        expected_service_tags,
        accepted_tags: tag_pairs(row.case, &detail["RecordTags"]),
    }
}

/// Look at `record_id` until the record it names reports `SUCCEEDED`, or the deadline passes,
/// and answer the body reported then.
async fn record_succeeds(router: &MultiServiceRouter, case: &str, record_id: &str) -> Value {
    let started = std::time::Instant::now();
    loop {
        let (status, described) = call(router, "DescribeRecord", &json!({"Id": record_id})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected record {record_id} to be described, got {status} with \
             {described}"
        );
        if described["RecordDetail"]["Status"].as_str() == Some(SUCCEEDED) {
            return described;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected record {record_id} to reach {SUCCEEDED}, last reported \
             {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The record of a provisioning reports what Service Catalog itself put on it: the five
/// service-managed tags recording the launch graph, in AWS's order and ahead of the caller's
/// own tags once that provisioning has been performed (the answer to the request that starts
/// it carrying the caller's tags alone), and as its first output the stack the launch stood
/// up, described by AWS's fixed sentence, ahead of the template's own outputs.
///
/// One router and one set of launches for both rules, so the rows below are the whole class
/// each rule is asserted over.
#[tokio::test]
async fn a_settled_provisioning_record_reports_the_launch_graph_and_the_launched_stack() {
    let router = emulator_with_template_services();
    create_template_bucket(&router).await;

    // Rows differ along what the rules generalise over: how many tags the request carries,
    // whether the caller tags one of the service's own keys, how many outputs the template
    // declares (one, none, several), whether a declaration carries a description of its own,
    // and whether the product type stands a stack up at all.
    let rows = [
        Row {
            case: "no caller tags, one declared output carrying a description",
            name: "record-tags-untagged",
            product_type: CFN_PRODUCT,
            tags: &[],
            declared: &[("Env", "prod", Some("The Env parameter the launch passed"))],
        },
        Row {
            case: "several caller tags, no declared output",
            name: "record-tags-tagged",
            product_type: CFN_PRODUCT,
            tags: &[("owner", "platform"), ("env", "prod")],
            declared: &[],
        },
        Row {
            case: "a caller tag on a service-owned key, several declared outputs",
            name: "record-tags-shadowed",
            product_type: CFN_PRODUCT,
            tags: &[
                ("aws:servicecatalog:productArn", "something the caller wrote"),
                ("team", "ops"),
            ],
            declared: &[
                ("Alpha", "first", Some("the first declared output")),
                ("Beta", "second", None),
                ("Gamma", "third", Some("the third declared output")),
            ],
        },
        Row {
            case: "a product type that stands no stack up",
            name: "record-tags-external",
            product_type: EXTERNAL_PRODUCT,
            tags: &[("tier", "gold")],
            declared: &[],
        },
    ];

    // Every row is launched first, so the span each launch's settling is owed over is the
    // same span for all of them, and then each record is polled.
    let mut launched = Vec::new();
    for row in &rows {
        launched.push(launch(&router, row).await);
    }

    for (row, launched) in rows.iter().zip(&launched) {
        let case = row.case;
        // What the request itself tagged, in key order: every tag it carried is what the
        // accepted record reports, nothing having been provisioned yet.
        let accepted: Vec<(String, String)> = row
            .tags
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect::<BTreeMap<String, String>>()
            .into_iter()
            .collect();
        // Once the provisioning is performed, the caller's own tags are what FOLLOWS the
        // service's five — and a caller key that IS one of the five does not shadow the
        // service's value and is not reported a second time.
        let caller_tags: BTreeMap<String, String> = row
            .tags
            .iter()
            .filter(|(key, _)| !key.starts_with(SERVICE_TAG_PREFIX))
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        let expected: Vec<(String, String)> = launched
            .expected_service_tags
            .iter()
            .cloned()
            .chain(caller_tags)
            .collect();

        // Nothing is provisioned when the request is accepted, so the record it answers
        // with carries the caller's own tags and nothing of the service's.
        assert_eq!(
            launched.accepted_tags, accepted,
            "case {case:?}: expected the accepted record to carry {accepted:?}, got {:?}",
            launched.accepted_tags
        );

        let described = record_succeeds(&router, case, &launched.record_id).await;
        let reported = tag_pairs(case, &described["RecordDetail"]["RecordTags"]);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected RecordTags {expected:?}, got {reported:?} in {described}"
        );
        // A read changes nothing a later caller sees.
        let again = record_succeeds(&router, case, &launched.record_id).await;
        assert_eq!(
            tag_pairs(case, &again["RecordDetail"]["RecordTags"]),
            reported,
            "case {case:?}: expected a second read to report the same tags, got {again}"
        );

        // The same settled record's OUTPUTS: what the launch produced.
        let outputs = described["RecordOutputs"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no RecordOutputs list in {described}"))
            .clone();

        if row.product_type != CFN_PRODUCT {
            assert!(
                outputs.is_empty(),
                "case {case:?}: expected a launch that stands no stack up to report no \
                 outputs, got {described}"
            );
            continue;
        }

        // The stack the launch stood up comes FIRST, with the service's own description.
        let first = outputs.first().unwrap_or_else(|| {
            panic!("case {case:?}: expected at least the stack, got {described}")
        });
        assert_eq!(
            (first["OutputKey"].as_str(), first["Description"].as_str()),
            (Some(STACK_ARN_OUTPUT), Some(STACK_ARN_OUTPUT_DESCRIPTION)),
            "case {case:?}: expected the launched stack as the first output, got {described}"
        );
        // Its value is the stack CloudFormation addresses for THIS launch: AWS names the
        // stack of a provisioned product `SC-<account id>-<provisioned product id>`, and a
        // stack's id is its ARN.
        let stack_arn = first["OutputValue"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the stack output has no value: {described}"));
        let addressed = format!(":stack/SC-{ACCOUNT_ID}-{}/", launched.provisioned_product_id);
        assert!(
            stack_arn.contains(":cloudformation:") && stack_arn.contains(&addressed),
            "case {case:?}: expected the ARN of this launch's stack ({addressed}), got \
             {stack_arn:?}"
        );

        // The template's own outputs follow, each key, value and description the one the
        // template declared — the stack entry is reported BESIDE them, not instead of one.
        let declared: BTreeMap<String, (String, Option<String>)> = row
            .declared
            .iter()
            .map(|(key, value, description)| {
                (
                    (*key).to_string(),
                    ((*value).to_string(), description.map(str::to_string)),
                )
            })
            .collect();
        let reported_outputs: BTreeMap<String, (String, Option<String>)> = outputs
            .iter()
            .skip(1)
            .map(|output| {
                let key = output["OutputKey"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: an output has no key: {output}"))
                    .to_string();
                let value = output["OutputValue"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: output {key} has no value: {output}"))
                    .to_string();
                (
                    key,
                    (value, output["Description"].as_str().map(str::to_string)),
                )
            })
            .collect();
        assert_eq!(
            reported_outputs, declared,
            "case {case:?}: expected the template's own outputs {declared:?} after the stack, \
             got {reported_outputs:?} in {described}"
        );

        // Paging walks the list in that order, so the first page of one is the stack: a
        // client that reads the first output reads the launched stack however it pages.
        let (status, page) = call(
            &router,
            "DescribeRecord",
            &json!({"Id": launched.record_id, "PageSize": 1}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected a page of one output, got {status} with {page}"
        );
        assert_eq!(
            page["RecordOutputs"]
                .as_array()
                .and_then(|outputs| outputs.first())
                .map(|output| output["OutputKey"].clone()),
            Some(json!(STACK_ARN_OUTPUT)),
            "case {case:?}: expected the first page to report the launched stack, got {page}"
        );
        assert_eq!(
            page["NextPageToken"].as_str().is_some(),
            outputs.len() > 1,
            "case {case:?}: a next page is reported exactly while outputs are left, got {page}"
        );
    }
}
