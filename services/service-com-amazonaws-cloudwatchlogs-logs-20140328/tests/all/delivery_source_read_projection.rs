// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the members a delivery SOURCE reports: the configuration map every
//! source carries, and the status a read of one answers.
//!
//! The rules under test:
//!
//! * `DeliverySource$deliverySourceConfiguration` is "the map of key-value pairs that configure
//!   the delivery source", and the modelled map carries no minimum length — so the empty map is a
//!   value of it, and a source configured with nothing reports `{}` rather than no member at all.
//!   A client that reads the map unconditionally finds an object for every source. `tags` is the
//!   other way round (`Tags` is `@length(min: 1)`, so a tag set of none is not a value the member
//!   can carry) and a source holding no tags reports no member.
//! * `DeliverySource$status` is "the status of the delivery source. A delivery source can have
//!   the status `ACTIVE` or `INACTIVE`" — the health the service decides for a stored source,
//!   which is what a client polls a source's readiness through. A READ of a source answers it
//!   (`GetDeliverySource`, `DescribeDeliverySources`), while the put reports the record it just
//!   wrote; a source this account holds is ACTIVE, and `statusReason` — whose one modelled value
//!   says the resource behind the source has been deleted — is reported for none of them.
//! * Reporting a source is a READ: it reports the same record however often it is asked, and
//!   whichever reader asks.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a member a
//! handler does not actually project from the store cannot pass.
//!
//! The table spans what the rules generalise over rather than one request: sending resources of
//! six services (regional, global and account-less ARNs, and a wildcard one), log types each of
//! those services sends, sources with and without a tag set, and two Regions — each read back
//! through the single-source read and through the enumeration.

use serde_json::{json, Value};

use crate::harness::{Logs, DELIVERY_SOURCE_READ_STATUS, REGION};

/// The operations under test.
const PUT: &str = "PutDeliverySource";
const GET: &str = "GetDeliverySource";
const DESCRIBE: &str = "DescribeDeliverySources";

/// The members a source's projection is asserted on.
const CONFIGURATION: &str = "deliverySourceConfiguration";
const STATUS: &str = "status";
const STATUS_REASON: &str = "statusReason";

/// One delivery source to create: a sending resource, a log type its own service sends, and the
/// tags the put assigns.
///
/// Each ARN is of the form its own service documents, and each log type is one that service sends
/// (`smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`).
#[derive(Debug)]
struct Case {
    label: &'static str,
    /// The Region the put is made in — a delivery source is a regional resource, so it is read
    /// back through the same endpoint.
    region: &'static str,
    name: &'static str,
    resource_arn: String,
    log_type: &'static str,
    tags: &'static [(&'static str, &'static str)],
}

/// Six sources of six services, with and without tags, across two Regions.
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "an account-less bucket ARN, no tags",
            region: REGION,
            name: "s3-access-logs",
            resource_arn: "arn:aws:s3:::vended-logs-source".to_string(),
            log_type: "S3_SERVER_ACCESS_LOGS",
            tags: &[],
        },
        Case {
            label: "a regional organization ARN, one tag",
            region: REGION,
            name: "workmail-access-control",
            resource_arn: format!(
                "arn:aws:workmail:{REGION}:123456789012:organization/m-1234EXAMPLEabcd1234abcd12"
            ),
            log_type: "ACCESS_CONTROL_LOGS",
            tags: &[("team", "platform")],
        },
        Case {
            label: "a regional load balancer ARN, several tags",
            region: REGION,
            name: "alb-access-logs",
            resource_arn: format!(
                "arn:aws:elasticloadbalancing:{REGION}:123456789012:loadbalancer/app/vended/50dc"
            ),
            log_type: "ALB_ACCESS_LOGS",
            tags: &[("env", "prod"), ("owner", "obs")],
        },
        Case {
            label: "a wildcard log-group ARN, no tags",
            region: REGION,
            name: "insights-query-logs",
            resource_arn: format!("arn:aws:logs:{REGION}:123456789012:log-group:*"),
            log_type: "INSIGHTS_QUERY_LOGS",
            tags: &[],
        },
        Case {
            label: "a regional agent runtime ARN in another Region",
            region: "us-west-2",
            name: "agentcore-application-logs",
            resource_arn: "arn:aws:bedrock-agentcore:us-west-2:123456789012:runtime/abcd1234"
                .to_string(),
            log_type: "APPLICATION_LOGS",
            tags: &[],
        },
        // A resource of a GLOBAL service, which is reached only through its partition's global
        // endpoint Region — so this row is put there.
        Case {
            label: "a global distribution ARN, one tag",
            region: "us-east-1",
            name: "cloudfront-access-logs",
            resource_arn: "arn:aws:cloudfront::123456789012:distribution/E1EXAMPLE1EXAMPLE"
                .to_string(),
            log_type: "ACCESS_LOGS",
            tags: &[("team", "edge")],
        },
    ]
}

impl Case {
    /// The body this case puts: no `deliverySourceConfiguration` at all, which is what makes the
    /// reported map the EMPTY one rather than anything echoed back.
    fn body(&self) -> Value {
        let mut body = json!({
            "name": self.name,
            "resourceArn": self.resource_arn,
            "logType": self.log_type,
        });
        if !self.tags.is_empty() {
            body["tags"] = Value::Object(
                self.tags
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), json!(value)))
                    .collect(),
            );
        }
        body
    }
}

/// The `deliverySource` a response carries.
fn reported(case: &str, operation: &str, answer: &Value) -> Value {
    answer
        .get("deliverySource")
        .filter(|source| !source.is_null())
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case}: {operation} must carry a deliverySource, got {answer}")
        })
}

/// The source `region`'s enumeration reports under `name`, out of a page holding every source it
/// holds.
async fn described(logs: &Logs, case: &str, region: &str, name: &str) -> Value {
    let page = logs
        .ok_in_region(region, DESCRIBE, &json!({"limit": 50}))
        .await;
    let sources = page
        .get("deliverySources")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: {DESCRIBE} must carry deliverySources, got {page}"))
        .clone();
    sources
        .into_iter()
        .find(|source| source.get("name").and_then(Value::as_str) == Some(name))
        .unwrap_or_else(|| panic!("case {case}: {DESCRIBE} in {region} must report {name}, got {page}"))
}

/// Every source reports its configuration map — empty where the put configured nothing — the put
/// reports the record it stored, and both readers answer that record plus the status the service
/// decides for it.
#[tokio::test]
async fn a_source_reports_an_empty_configuration_map_and_a_read_reports_its_status() {
    let logs = Logs::new();

    for case in cases() {
        let label = case.label;
        let body = case.body();
        let put_reported = reported(
            label,
            PUT,
            &logs.ok_in_region(case.region, PUT, &body).await,
        );

        // The write's own answer: the map is there and empty, and the status is not the write's
        // to state.
        assert_eq!(
            put_reported.get(CONFIGURATION),
            Some(&json!({})),
            "case {label:?}: a source configured with nothing reports the empty map, got \
             {put_reported}"
        );
        assert_eq!(
            put_reported.get(STATUS),
            None,
            "case {label:?}: {PUT} reports the record it stored, got {put_reported}"
        );

        // The read: that same record, plus the status of a source this account holds.
        let expected_read = crate::harness::delivery_source_as_read(&put_reported);
        let read = reported(
            label,
            GET,
            &logs
                .ok_in_region(case.region, GET, &json!({"name": case.name}))
                .await,
        );
        assert_eq!(
            read, expected_read,
            "case {label:?}: expected the read to report {expected_read}, got {read}"
        );
        assert_eq!(
            read.get(STATUS).and_then(Value::as_str),
            Some(DELIVERY_SOURCE_READ_STATUS),
            "case {label:?}: a source this account holds is read as \
             {DELIVERY_SOURCE_READ_STATUS}, got {read}"
        );
        assert_eq!(
            read.get(CONFIGURATION),
            Some(&json!({})),
            "case {label:?}: the read reports the configuration map too, got {read}"
        );
        assert_eq!(
            read.get(STATUS_REASON),
            None,
            "case {label:?}: a healthy source reports no status reason, got {read}"
        );

        // The tag set is the other way round: a modelled map that cannot be empty is reported
        // only where the source carries one.
        assert_eq!(
            read.get("tags").is_some(),
            !case.tags.is_empty(),
            "case {label:?}: tags are reported exactly for a source that carries some, got {read}"
        );

        // The enumeration reports the same record as the single-source read, and reading twice
        // reports what the first read reported: a read of a source changes nothing.
        let listed = described(&logs, label, case.region, case.name).await;
        assert_eq!(
            listed, expected_read,
            "case {label:?}: {DESCRIBE} must report what {GET} reports, got {listed}"
        );
        let again = reported(
            label,
            GET,
            &logs
                .ok_in_region(case.region, GET, &json!({"name": case.name}))
                .await,
        );
        assert_eq!(
            again, read,
            "case {label:?}: a second read must report the same record, got {again} then {read}"
        );
    }
}
