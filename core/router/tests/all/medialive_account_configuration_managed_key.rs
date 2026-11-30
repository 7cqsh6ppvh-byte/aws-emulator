// SPDX-License-Identifier: CC0-1.0

//! The key an account's MediaLive features are encrypted WITH, across the two
//! services the answer spans.
//!
//! RULE: a report of an account-level setting names the value the service is
//! RUNNING on, so `AccountConfiguration$KmsKeyId` on a read of the account
//! configuration (GET /prod/accountConfiguration) is the customer-managed key the
//! account configured and, where it configured none, the Amazon Web Services
//! managed key of this service — which is a KMS key, so it is KMS's to name. The
//! write (PUT on the same URI) answers only the parameters it applied, so it
//! reports no member for an account that pinned no key of its own.
//!
//! `KmsKeyId` is "Specifies the KMS key to use for all features that use key
//! encryption. Specify the ARN of a KMS key that you have created. Or leave blank
//! to use the key that MediaLive creates and manages for you"
//! (`smithy_query(query="doc", shape="AccountConfiguration", member="KmsKeyId",
//! model_path="services/service-com-amazonaws-medialive-medialive/smithy-model/com-amazonaws-medialive-medialive.json")`),
//! so leaving the member blank does not turn key encryption off: it hands the
//! account to the key the service manages. KMS publishes such a key through a
//! predefined `aws/<service>` alias that carries no key until a service asks for
//! it, and "Amazon Web Services services use DescribeKey to create Amazon Web
//! Services managed keys from a predefined Amazon Web Services alias with no key
//! ID" (`smithy_query(query="doc", shape="DescribeKeyRequest", member="KeyId",
//! model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`).
//!
//! Only a cross-service suite can pin this: the key, its ARN and whether it is an
//! Amazon Web Services managed key are KMS's, while the account configuration is
//! MediaLive's, so the rule is observable only where both are mounted on one
//! engine. Each crate's own tests reach exactly one of them.
//!
//! The rows vary what the rule generalises over: the REGION the read is signed
//! for (published Regions and one this emulator has never been reached in), the
//! READ COUNT (a report must not become a write), what the account has CONFIGURED
//! (nothing, a customer key, a customer key blanked again, the managed key handed
//! back in), and WHICH SERVICE asked for the managed key first. What is asserted
//! about the key is that KMS itself reports it and that it keeps its invariants —
//! never one particular ARN, which is a value an account and a Region produce
//! rather than fixed text.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The long-term key every emulator publishes, which is what these calls are
/// signed with. The signature itself is never checked: this router runs with
/// request authentication off, as every suite in this crate runs it.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The account segment of every ARN a generated emulator emits
/// (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The URI MediaLive binds the account-configuration pair to: GET reports the
/// configuration and PUT writes it (`smithy_query(query="operation",
/// operation="DescribeAccountConfiguration,UpdateAccountConfiguration")`).
const ACCOUNT_CONFIGURATION: &str = "/prod/accountConfiguration";

/// The alias KMS publishes the Amazon Web Services managed key of MediaLive
/// under: "You can recognize Amazon Web Services aliases because their names have
/// the format `aws/<service-name>`"
/// (`smithy_query(query="doc", shape="ListAliases")` of the key service's model).
const MANAGED_KEY_ALIAS: &str = "alias/aws/medialive";

/// A customer-managed key ARN the member accepts ("the ARN of a KMS key that you
/// have created"), in an account of the caller's own rather than this emulator's,
/// so it can never be confused with the managed key.
const CUSTOMER_KEY: &str =
    "arn:aws:kms:us-west-2:111122223333:key/1234abcd-12ab-34cd-56ef-1234567890ab";

/// The Regions a row reads in: published MediaLive Regions across three
/// geographies, plus a Region LABEL this emulator has never been reached in,
/// since the key belongs to the Region the read was signed for whether or not
/// anything ever happened there.
const REGIONS: [&str; 4] = ["us-west-2", "us-east-1", "eu-central-1", "em-unused-1"];

/// A Region label at the longest a Region may be
/// (`service_common::arn::MAX_REGION_LENGTH`, the bound every model's ARN pattern
/// states for the field: `[a-z0-9-]{1,20}`), and two values past that grammar —
/// one a character longer, one carrying characters the grammar excludes. A value
/// outside the grammar is not a Region any endpoint has, so there is no KMS
/// endpoint to ask and no key to name.
const LONGEST_REGION_LABEL: &str = "em-emulator-region-1";
const REGIONS_THAT_NAME_NO_ENDPOINT: [&str; 2] = ["em-emulator-regions-1", "EM-Unused-1"];

/// The two services this rule spans, over ONE engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_medialive_medialive::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` and
/// `region`.
fn authorization(signing_name: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{region}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One call as it arrives on the wire: which service and Region it is signed
/// for, the path it is addressed to, and the one content type and extra header
/// its protocol needs.
struct Call<'a> {
    signing_name: &'a str,
    region: &'a str,
    path: &'a str,
    content_type: &'a str,
    headers: &'a [(&'a str, &'a str)],
}

/// Dispatch one request as it arrives on the wire and read back its status and
/// JSON body.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    call: &Call<'_>,
    body: Option<Value>,
) -> (u16, Value) {
    let host = format!("{}.{}.amazonaws.com", call.signing_name, call.region);
    let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{}", call.path))
        .header("host", &host)
        .header("content-type", call.content_type)
        .header(
            "authorization",
            authorization(call.signing_name, call.region),
        );
    for (name, value) in call.headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(payload).expect("a well-formed request"))
        .await;
    let status = response.status().as_u16();
    let bytes = response.into_body().to_vec();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One MediaLive account-configuration call on the restJson1 wire.
async fn medialive(
    router: &MultiServiceRouter,
    method: &str,
    region: &str,
    body: Option<Value>,
) -> (u16, Value) {
    dispatch(
        router,
        method,
        &Call {
            signing_name: "medialive",
            region,
            path: ACCOUNT_CONFIGURATION,
            content_type: "application/json",
            headers: &[],
        },
        body,
    )
    .await
}

/// The `accountConfiguration` a `DescribeAccountConfiguration` reports, which
/// must answer 200: the account always has a configuration and the operation
/// models no not-found error.
async fn reported(router: &MultiServiceRouter, case: &str, region: &str) -> Value {
    let (status, body) = medialive(router, "GET", region, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeAccountConfiguration to answer 200, got {status}: {body}"
    );
    body.get("accountConfiguration").cloned().unwrap_or_else(|| {
        panic!("case {case:?}: expected an accountConfiguration member, got {body}")
    })
}

/// The `accountConfiguration` an `UpdateAccountConfiguration` that must succeed
/// reports.
async fn applied(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    body: Value,
) -> Value {
    let (status, response) = medialive(router, "PUT", region, Some(body)).await;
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

/// The `kmsKeyId` a reported configuration names, which a read must always carry
/// where KMS can name the managed key.
fn reported_key(case: &str, configuration: &Value) -> String {
    match configuration.get("kmsKeyId") {
        Some(Value::String(key)) => key.clone(),
        other => panic!("case {case:?}: expected a kmsKeyId string, got {other:?}"),
    }
}

/// Assert `key` is a KMS KEY's own ARN in this emulator's account and in
/// `region`, which is the form `AccountConfiguration$KmsKeyId` documents ("the
/// ARN of a KMS key") rather than an alias.
fn assert_key_arn(case: &str, region: &str, key: &str) {
    let expected_prefix = format!("arn:aws:kms:{region}:{ACCOUNT}:key/");
    let key_id = key.strip_prefix(&expected_prefix).unwrap_or_else(|| {
        panic!("case {case:?}: expected a key ARN starting {expected_prefix:?}, got {key:?}")
    });
    assert!(
        !key_id.is_empty(),
        "case {case:?}: expected a key id after the prefix, got {key:?}"
    );
}

/// What KMS itself says about the key `key_id` names: the `KeyMetadata` of its own
/// `kms:DescribeKey` (awsJson1_1, one POST on `/`), which must answer 200 — the
/// key is a KMS key, so KMS is where it exists or does not.
async fn key_metadata(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    key_id: &str,
) -> Value {
    let (status, body) = dispatch(
        router,
        "POST",
        &Call {
            signing_name: "kms",
            region,
            path: "/",
            content_type: "application/x-amz-json-1.1",
            headers: &[("x-amz-target", "TrentService.DescribeKey")],
        },
        Some(json!({ "KeyId": key_id })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected kms:DescribeKey on {key_id:?} to answer 200, got {status}: {body}"
    );
    body.get("KeyMetadata").cloned().unwrap_or_else(|| {
        panic!("case {case:?}: expected KeyMetadata from kms:DescribeKey, got {body}")
    })
}

/// Rule: a read of an account that configured no key of its own names the key
/// MediaLive uses — the Amazon Web Services managed key — as a KMS key's own ARN,
/// and names the same one however many times it is asked (a report is not a
/// write).
///
/// The rows are [`REGIONS`] crossed with the number of reads.
#[tokio::test]
async fn a_read_of_an_unconfigured_account_names_the_managed_key() {
    for region in REGIONS {
        for reads in [1_usize, 2, 5] {
            let case = format!("{region}, read {reads} times");
            let router = emulator();

            let mut seen = BTreeSet::new();
            for read in 0..reads {
                let configuration = reported(&router, &case, region).await;
                let key = reported_key(&case, &configuration);
                assert_key_arn(&case, region, &key);
                assert!(
                    !key.contains(":alias/"),
                    "case {case:?}: expected read {read} to name a key rather than an alias, \
                     got {key:?}"
                );
                seen.insert(key);
            }
            assert_eq!(
                seen.len(),
                1,
                "case {case:?}: expected every read to name one key, got {seen:?}"
            );
        }
    }
}

/// Rule: the key a read names is a KMS KEY, so KMS holds it: `kms:DescribeKey` on
/// the ARN the read reported answers with that same ARN, as an Amazon Web Services
/// managed key, and the predefined `aws/medialive` alias KMS publishes it under
/// names it too. The identifier comes from the service that owns keys, so a caller
/// handed it resolves it exactly as the read did.
///
/// The rows are [`REGIONS`], each looked up at its own KMS endpoint.
#[tokio::test]
async fn the_key_a_read_names_is_a_key_kms_holds() {
    for region in REGIONS {
        let router = emulator();

        let reported_arn = reported_key(region, &reported(&router, region, region).await);
        assert_key_arn(region, region, &reported_arn);

        let metadata = key_metadata(&router, region, region, &reported_arn).await;
        assert_eq!(
            metadata.get("Arn").and_then(Value::as_str),
            Some(reported_arn.as_str()),
            "case {region:?}: expected kms:DescribeKey to report {reported_arn:?}, got {metadata}"
        );
        assert_eq!(
            metadata.get("KeyManager").and_then(Value::as_str),
            Some("AWS"),
            "case {region:?}: expected an Amazon Web Services managed key, got {metadata}"
        );

        let by_alias = key_metadata(&router, region, region, MANAGED_KEY_ALIAS).await;
        assert_eq!(
            by_alias.get("Arn").and_then(Value::as_str),
            Some(reported_arn.as_str()),
            "case {region:?}: expected {MANAGED_KEY_ALIAS} to name {reported_arn:?}, \
             got {by_alias}"
        );
    }
}

/// Rule: the managed key is KMS's own, so it does not matter who asks for it
/// first — a caller that resolves the predefined alias at KMS itself and then
/// reads the account configuration is told about the SAME key, and so is one that
/// reads the configuration first. There is one managed key per Region, whoever
/// materialised it.
///
/// The rows are the two orders, crossed with [`REGIONS`].
#[tokio::test]
async fn the_managed_key_is_the_same_whoever_asks_first() {
    for region in REGIONS {
        // KMS asked first.
        let router = emulator();
        let case = format!("{region}, kms asked first");
        let by_kms = key_metadata(&router, &case, region, MANAGED_KEY_ALIAS).await;
        let kms_arn = by_kms
            .get("Arn")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected an Arn, got {by_kms}"))
            .to_string();
        let reported_arn = reported_key(&case, &reported(&router, &case, region).await);
        assert_eq!(
            reported_arn, kms_arn,
            "case {case:?}: expected the read to name the key KMS already held, \
             got {reported_arn:?}"
        );

        // The configuration asked first, on a fresh emulator: the key the read
        // named is the one KMS then resolves the alias to.
        let router = emulator();
        let case = format!("{region}, the configuration asked first");
        let reported_arn = reported_key(&case, &reported(&router, &case, region).await);
        let by_kms = key_metadata(&router, &case, region, MANAGED_KEY_ALIAS).await;
        assert_eq!(
            by_kms.get("Arn").and_then(Value::as_str),
            Some(reported_arn.as_str()),
            "case {case:?}: expected KMS to resolve the alias to {reported_arn:?}, got {by_kms}"
        );
    }
}

/// Rule: the key is the REGION's, so two regional endpoints of one account name
/// two different keys, and each keeps naming its own however much traffic the
/// others see.
///
/// The rows are [`REGIONS`], read in order and then read again after the others.
#[tokio::test]
async fn each_region_has_its_own_managed_key() {
    let router = emulator();

    let mut first_pass = Vec::new();
    for region in REGIONS {
        let key = reported_key(region, &reported(&router, region, region).await);
        assert_key_arn(region, region, &key);
        first_pass.push(key);
    }

    let distinct: BTreeSet<&String> = first_pass.iter().collect();
    assert_eq!(
        distinct.len(),
        REGIONS.len(),
        "expected one key per region, got {first_pass:?}"
    );

    for (region, expected) in REGIONS.iter().zip(&first_pass) {
        let case = format!("{region} read again");
        let key = reported_key(&case, &reported(&router, &case, region).await);
        assert_eq!(
            &key, expected,
            "case {case:?}: expected the region to keep naming {expected:?}, got {key:?}"
        );
    }
}

/// Rule: the key is KMS's, so it is named only where there is a KMS endpoint to
/// ask — the Region a request is signed for. A Region label at the longest a
/// Region may be names one, and a value outside that grammar names none, so the
/// read reports no `kmsKeyId` rather than reaching an authority the caller chose
/// or inventing a key.
///
/// The rows are the published bound of the Region grammar and two values past it:
/// one a character longer, one carrying characters the grammar excludes.
#[tokio::test]
async fn a_region_outside_the_region_grammar_names_no_key() {
    let router = emulator();

    let case = format!("{LONGEST_REGION_LABEL} (the longest a Region label may be)");
    let key = reported_key(&case, &reported(&router, &case, LONGEST_REGION_LABEL).await);
    assert_key_arn(&case, LONGEST_REGION_LABEL, &key);

    for region in REGIONS_THAT_NAME_NO_ENDPOINT {
        let configuration = reported(&router, region, region).await;
        assert_eq!(
            configuration,
            json!({}),
            "case {region:?}: expected no kmsKeyId where the Region names no endpoint, \
             got {configuration}"
        );
    }
}

/// Rule: the WRITE answers the parameters it applied, which is not the read's
/// projection: an account that pinned no key of its own is reported by the write
/// as having pinned none, while the read names the key in use.
///
/// The rows are the writes that apply no customer key — one that omits the member,
/// one that omits the whole structure, one with no body at all, and one that
/// blanks the member — crossed with [`REGIONS`].
#[tokio::test]
async fn a_write_that_configures_no_key_reports_no_member() {
    let writes: [(&str, Option<Value>); 4] = [
        (
            "an accountConfiguration without kmsKeyId",
            Some(json!({ "accountConfiguration": {} })),
        ),
        ("an empty object", Some(json!({}))),
        ("no body at all", None),
        (
            "a blank kmsKeyId",
            Some(json!({ "accountConfiguration": { "kmsKeyId": "" } })),
        ),
    ];

    for region in REGIONS {
        for (write_case, body) in &writes {
            let case = format!("{write_case} in {region}");
            let router = emulator();

            let (status, response) = medialive(&router, "PUT", region, body.clone()).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the write to answer 200, got {status}: {response}"
            );
            assert_eq!(
                response["accountConfiguration"],
                json!({}),
                "case {case:?}: expected the write to report no configured key, got {response}"
            );

            // The read that follows names the key the account is using, which is
            // the managed one: the write configured none.
            let key = reported_key(&case, &reported(&router, &case, region).await);
            assert_key_arn(&case, region, &key);
        }
    }
}

/// Rule: a configured customer-managed key is what the account uses, so the read
/// names IT and not the managed key; blanking it hands the account back to the
/// managed key, which the read then names again — the same key it named before
/// anything was configured.
///
/// The rows are [`REGIONS`], so the round trip is asserted in each Region's own
/// configuration rather than in one.
#[tokio::test]
async fn a_configured_key_replaces_the_managed_one_and_blanking_restores_it() {
    for region in REGIONS {
        let router = emulator();

        let before = reported_key(region, &reported(&router, region, region).await);
        assert_key_arn(region, region, &before);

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

        let configured = reported_key(region, &reported(&router, region, region).await);
        assert_eq!(
            configured, CUSTOMER_KEY,
            "case {region:?}: expected the read to name the configured key, got {configured:?}"
        );

        applied(
            &router,
            region,
            region,
            json!({ "accountConfiguration": { "kmsKeyId": "" } }),
        )
        .await;

        let after = reported_key(region, &reported(&router, region, region).await);
        assert_eq!(
            after, before,
            "case {region:?}: expected blanking the key to restore {before:?}, got {after:?}"
        );
    }
}

/// Rule: what a read reports can be fed back into the write unchanged — the
/// managed key is a key ARN of the form the member accepts, so configuring it
/// explicitly is accepted, stored and reported, and KMS still names that same key.
///
/// The rows are [`REGIONS`]: each Region hands back the key it was reported.
#[tokio::test]
async fn the_managed_key_can_be_configured_back() {
    for region in REGIONS {
        let router = emulator();

        let managed = reported_key(region, &reported(&router, region, region).await);

        let echoed = applied(
            &router,
            region,
            region,
            json!({ "accountConfiguration": { "kmsKeyId": managed } }),
        )
        .await;
        assert_eq!(
            echoed,
            json!({ "kmsKeyId": managed }),
            "case {region:?}: expected the write to accept the key it was reported, got {echoed}"
        );

        let described = reported_key(region, &reported(&router, region, region).await);
        assert_eq!(
            described, managed,
            "case {region:?}: expected the read to name {managed:?}, got {described:?}"
        );

        let metadata = key_metadata(&router, region, region, &described).await;
        assert_eq!(
            metadata.get("Arn").and_then(Value::as_str),
            Some(described.as_str()),
            "case {region:?}: expected KMS to still name {described:?}, got {metadata}"
        );
    }
}
