// SPDX-License-Identifier: CC0-1.0

//! Where the key an unconfigured account's MediaLive features are encrypted with
//! comes FROM, over the restJson1 wire (GET and PUT /prod/accountConfiguration).
//!
//! The rule under test, in one sentence: the Amazon Web Services managed key an
//! account that configured no key of its own is left using is a KMS key, so it is
//! KMS's to name — this service asks KMS for it and invents nothing, which means
//! an emulator with no KMS to ask reports no `kmsKeyId` at all rather than an
//! identifier of this service's own making.
//!
//! `KmsKeyId` is "Specifies the KMS key to use for all features that use key
//! encryption. Specify the ARN of a KMS key that you have created. Or leave blank
//! to use the key that MediaLive creates and manages for you"
//! (`smithy_query(query="doc", shape="AccountConfiguration",
//! member="KmsKeyId")`), and `DescribeAccountConfiguration` (GET) and
//! `UpdateAccountConfiguration` (PUT) share that one structure
//! (`smithy_query(query="operation",
//! operation="DescribeAccountConfiguration,UpdateAccountConfiguration")`). The
//! CONFIGURED half of that — a stored key reported byte for byte, a blank value
//! clearing it — is `crate::account_configuration`'s and
//! `crate::account_configuration_key_fidelity`'s subject. What the account is left
//! USING once it has configured nothing is asserted against a mounted KMS in
//! `core/router/tests/all/medialive_account_configuration_managed_key.rs`, since
//! only KMS can say which key that is; THIS suite mounts MediaLive alone and
//! pins the other side of the same rule: with nothing to ask, nothing is named.
//!
//! The rows span the class the rule generalises over: the REGION the read is
//! signed for (published Regions and one this emulator has never been reached
//! in), the READ COUNT, and what the account has configured (nothing, a customer
//! key, a customer key blanked again).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call_in_region, medialive, ACCOUNT, DEFAULT_REGION};

/// The URI the pair is bound to: GET reports the configuration and PUT writes it.
const ACCOUNT_CONFIGURATION: &str = "/prod/accountConfiguration";

/// A customer-managed key ARN the member accepts ("the ARN of a KMS key that you
/// have created"), in an account of the caller's own.
const CUSTOMER_KEY: &str =
    "arn:aws:kms:us-west-2:111122223333:key/1234abcd-12ab-34cd-56ef-1234567890ab";

/// The Regions a row reads in: published MediaLive Regions across three
/// geographies, plus one this emulator has never been reached in.
const REGIONS: [&str; 4] = [
    DEFAULT_REGION,
    "us-east-1",
    "eu-central-1",
    "emulator-region-never-touched",
];

/// One `DescribeAccountConfiguration`, signed for `region`, answering the
/// `accountConfiguration` it reported — which must be a 200, the account always
/// having a configuration and the operation modelling no not-found error.
async fn reported(router: &MultiServiceRouter, case: &str, region: &str) -> Value {
    let (status, body) = call_in_region(router, region, "GET", ACCOUNT_CONFIGURATION, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeAccountConfiguration to answer 200, got {status}: {body}"
    );
    body.get("accountConfiguration").cloned().unwrap_or_else(|| {
        panic!("case {case:?}: expected an accountConfiguration member, got {body}")
    })
}

/// One `UpdateAccountConfiguration` that must succeed, signed for `region`.
async fn applied(router: &MultiServiceRouter, case: &str, region: &str, body: Value) -> Value {
    let (status, response) =
        call_in_region(router, region, "PUT", ACCOUNT_CONFIGURATION, Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected UpdateAccountConfiguration to answer 200, got {status}: {response}"
    );
    response
        .get("accountConfiguration")
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected an accountConfiguration member, got {response}")
        })
}

/// Assert `configuration` names no key at all, and in particular none of the
/// shapes a service could invent for one: no `alias/aws/...` managed-key alias,
/// and no ARN carrying this emulator's own account id.
fn assert_names_no_key(case: &str, read: usize, configuration: &Value) {
    assert_eq!(
        configuration,
        &json!({}),
        "case {case:?}: expected read {read} to report an empty configuration, \
         got {configuration}"
    );
    let rendered = configuration.to_string();
    assert!(
        !rendered.contains("alias/aws/") && !rendered.contains(ACCOUNT),
        "case {case:?}: expected read {read} to name no key of the service's own, got {rendered}"
    );
}

/// Rule: the managed key is KMS's, so with no KMS mounted to ask there is no key
/// to name and this service names none — it does not fall back to a key, an alias
/// or an ARN of its own making, however many times it is asked.
///
/// The rows are [`REGIONS`] crossed with the number of reads.
#[tokio::test]
async fn an_unconfigured_account_names_no_key_this_service_invented() {
    for region in REGIONS {
        for reads in [1_usize, 2, 5] {
            let case = format!("{region}, read {reads} times");
            let router = medialive();

            for read in 0..reads {
                let configuration = reported(&router, &case, region).await;
                assert_names_no_key(&case, read, &configuration);
            }
        }
    }
}

/// Rule: a key the ACCOUNT configured is the account's own string and is reported
/// whether or not KMS is there to ask about anything; blanking it leaves the
/// account with no key this service can name, since the key it is then using is
/// KMS's.
///
/// The rows are [`REGIONS`], so the round trip is asserted in each Region's own
/// configuration rather than in one.
#[tokio::test]
async fn a_configured_key_is_reported_and_blanking_it_leaves_none_to_name() {
    for region in REGIONS {
        let router = medialive();

        let echoed = applied(
            &router,
            region,
            region,
            json!({ "accountConfiguration": { "kmsKeyId": CUSTOMER_KEY } }),
        )
        .await;
        assert_eq!(
            echoed,
            json!({ "kmsKeyId": CUSTOMER_KEY }),
            "case {region:?}: expected the write to report the key it stored, got {echoed}"
        );

        let configured = reported(&router, region, region).await;
        assert_eq!(
            configured,
            json!({ "kmsKeyId": CUSTOMER_KEY }),
            "case {region:?}: expected the read to name the configured key, got {configured}"
        );

        applied(
            &router,
            region,
            region,
            json!({ "accountConfiguration": { "kmsKeyId": "" } }),
        )
        .await;

        let cleared = reported(&router, region, region).await;
        assert_names_no_key(region, 0, &cleared);
    }
}
