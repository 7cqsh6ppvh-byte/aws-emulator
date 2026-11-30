// SPDX-License-Identifier: CC0-1.0

//! The subnets a create's `VpcOptions` name are resolved against the service that OWNS
//! subnets, with Amazon EC2 mounted beside this service on one engine — the shape
//! `core/router/src/lib.rs` mounts them in.
//!
//! The RULE asserted below, for every operation of this service that takes a VPC
//! configuration (`CreatePipelineEndpoint$VpcOptions`, whose subnets are "where the pipeline
//! endpoint network interfaces are created", and `CreatePipeline$VpcOptions`): every subnet
//! identifier the request names has to be one the ACCOUNT has, in the Region the request was
//! signed for, as EC2 reports it at the time of the call. An identifier EC2 reports no subnet
//! for is INVALID INPUT — the call is refused 400 `ValidationException` whose message is the
//! fixed text `Unable to describe subnets provided: ` followed by the identifiers that
//! resolved to nothing, taken from the request — and it is refused BEFORE the pipeline the
//! request names is looked up, so it never reads as a missing resource. A 404
//! `ResourceNotFoundException` stays reserved for an ARN that genuinely names no pipeline,
//! and a create whose subnets all resolve is stored and reports them back.
//!
//! Every subnet id a row names was MINTED by EC2 itself, through `ec2:CreateVpc` /
//! `ec2:CreateSubnet` driven over the in-process callback this service's own resolution
//! reaches EC2 through, or read back from the account's default network — so nothing here
//! passes off an id of its own as one the account holds.
//!
//! The rows differ along what the rule generalises over: how many subnets a request carries,
//! whether a named subnet was never created, was created by a client, was created and deleted
//! again or belongs to the account's default network, where in the list an unusable identifier
//! sits, how many of them are unusable, which of the two published id lengths each one takes,
//! whether one subnet is named more than once, and which operation carried the configuration.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// A Region that is NOT the emulator default, so nothing here passes because it was pinned to
/// the default one. It is also the Region the EC2 client asks in.
const REGION: &str = "eu-west-2";

/// The canonical emulator account id every ARN carries.
const ACCOUNT: &str = "000000000000";

/// A form-valid subnet id no account ever minted, of the LONGEST published form: `SubnetId` is
/// `@length(15, 24)` with pattern `^subnet-\w{8}(\w{9})?$` (smithy_query: shape SubnetId), so
/// `subnet-` plus 17 characters sits on the upper bound.
const UNKNOWN_LONG_SUBNET: &str = "subnet-0000000000bad0bad";

/// A form-valid subnet id no account ever minted, of the SHORTEST published form: `subnet-`
/// plus 8 characters, the shape's lower `@length` bound.
const UNKNOWN_SHORT_SUBNET: &str = "subnet-0bad0bad";

/// A security group id of a form `SecurityGroupId` accepts (`@length(11, 20)`, pattern
/// `^sg-\w{8}(\w{9})?$`), so a row is judged for its subnets alone.
const GROUP: &str = "sg-0a1b2c3d";

/// The fixed text of the refusal: what the service states when it could not describe the
/// subnets a request named.
const UNDESCRIBABLE: &str = "Unable to describe subnets provided: ";

/// What one call answered: the HTTP status, the modelled error code (empty on success) and the
/// parsed body.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_type: String,
    body: Value,
}

impl Answer {
    /// The `message` member of a refusal, under either casing a protocol may render it with.
    fn message(&self) -> String {
        for key in ["message", "Message"] {
            if let Some(text) = self.body.get(key).and_then(Value::as_str) {
                return text.to_string();
            }
        }
        panic!("expected an error message in {:?}", self.body)
    }
}

/// This service and the Amazon EC2 service that owns subnets, on ONE engine, plus an EC2
/// client over the router's own in-process callback: the very seam the resolution under test
/// reaches EC2 through.
struct Emulator {
    router: MultiServiceRouter,
    ec2: ::aws_sdk_ec2::Client,
}

/// An EC2 client for [`REGION`] over `callback`, the in-process seam this emulator routes on:
/// no socket is opened and the endpoint URL is only the address that transport routes by.
fn ec2_client(callback: &EmbeddedEmulator) -> ::aws_sdk_ec2::Client {
    let config = ::aws_sdk_ec2::Config::builder()
        .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
        .region(::aws_sdk_ec2::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://ec2.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_ec2::Client::from_conf(config)
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's own concern and is exercised elsewhere; the
    // requests still carry the SigV4 credential scope, which is what names the Region.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_osis_amazonopensearchingestionservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    let callback = EmbeddedEmulator::from_router(router.clone());
    Emulator {
        ec2: ec2_client(&callback),
        router,
    }
}

async fn call(router: &MultiServiceRouter, method: &str, path: &str, body: Option<Value>) -> Answer {
    let payload = match body {
        Some(value) => bytes::Bytes::from(serde_json::to_vec(&value).expect("serialize body")),
        None => bytes::Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://osis.{REGION}.amazonaws.com{path}"))
        // The credential scope is how a handler learns the Region its ARNs name and the
        // Region the subnets are resolved in.
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/osis/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(['/', ':'])
                .next()
                .unwrap_or(value)
                .trim()
                .to_string()
        })
        .unwrap_or_default();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Answer {
        status,
        error_type,
        body,
    }
}

/// The ARN of a pipeline in the signed Region, as `CreatePipeline` mints it.
fn arn_of(pipeline_name: &str) -> String {
    format!("arn:aws:osis:{REGION}:{ACCOUNT}:pipeline/{pipeline_name}")
}

/// A minimal Data Prepper configuration: one sub-pipeline with an HTTP source, which names no
/// role and no plugin this service refuses, so a create is judged for its subnets alone.
const CONFIGURATION_BODY: &str = "version: \"2\"\nendpoint-pipeline:\n  source:\n    http:\n";

/// One `CreatePipeline`, with `vpc_options` when a row carries a VPC configuration.
async fn create_pipeline(
    router: &MultiServiceRouter,
    name: &str,
    vpc_options: Option<Value>,
) -> Answer {
    let mut body = json!({
        "PipelineName": name,
        "MinUnits": 1,
        "MaxUnits": 2,
        "PipelineConfigurationBody": CONFIGURATION_BODY,
    });
    if let Some(options) = vpc_options {
        body["VpcOptions"] = options;
    }
    call(router, "POST", "/2022-01-01/osis/createPipeline", Some(body)).await
}

/// One `CreatePipelineEndpoint` naming `subnet_ids`.
async fn create_endpoint(
    router: &MultiServiceRouter,
    pipeline_arn: &str,
    subnet_ids: &[String],
) -> Answer {
    call(
        router,
        "POST",
        "/2022-01-01/osis/createPipelineEndpoint",
        Some(json!({
            "PipelineArn": pipeline_arn,
            "VpcOptions": { "SubnetIds": subnet_ids, "SecurityGroupIds": [GROUP] },
        })),
    )
    .await
}

/// The endpoints `ListPipelineEndpoints` reports.
async fn list_endpoints(router: &MultiServiceRouter) -> Vec<Value> {
    let listed = call(
        router,
        "GET",
        "/2022-01-01/osis/listPipelineEndpoints",
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "expected 200 from ListPipelineEndpoints, got {} / {:?}",
        listed.status, listed.body
    );
    listed.body["PipelineEndpoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// One VPC with one subnet per entry of `subnet_cidrs`, created through EC2's own API in the
/// Region the client asks in; the ids are the ones EC2 MINTED.
async fn network(
    ec2: &::aws_sdk_ec2::Client,
    case: &str,
    vpc_cidr: &str,
    subnet_cidrs: &[&str],
) -> Vec<String> {
    let created = ec2
        .create_vpc()
        .cidr_block(vpc_cidr)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: EC2 must create {vpc_cidr}: {error:?}"));
    let vpc_id = created
        .vpc()
        .and_then(::aws_sdk_ec2::types::Vpc::vpc_id)
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc must report the VPC it minted"))
        .to_string();

    let mut subnets = Vec::with_capacity(subnet_cidrs.len());
    for cidr in subnet_cidrs {
        let created = ec2
            .create_subnet()
            .vpc_id(&vpc_id)
            .cidr_block(*cidr)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: EC2 must create the subnet {cidr}: {error:?}")
            });
        subnets.push(
            created
                .subnet()
                .and_then(::aws_sdk_ec2::types::Subnet::subnet_id)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: CreateSubnet must report the subnet it minted")
                })
                .to_string(),
        );
    }
    subnets
}

/// A subnet of the account's DEFAULT network in [`REGION`], read back from EC2 — the network
/// EC2 materialises for every Region without anyone creating one.
///
/// Selected by the flag EC2 reports for exactly those subnets (`DefaultForAz`, "indicates
/// whether this is the default subnet for the Availability Zone"), so a subnet a case created
/// cannot be mistaken for one of them.
async fn default_subnet(ec2: &::aws_sdk_ec2::Client) -> String {
    let described = ec2
        .describe_subnets()
        .send()
        .await
        .expect("EC2 must report the account's subnets");
    let mut reported: Vec<String> = described
        .subnets()
        .iter()
        .filter(|subnet| subnet.default_for_az() == Some(true))
        .filter_map(|subnet| subnet.subnet_id().map(str::to_string))
        .collect();
    reported.sort();
    reported
        .into_iter()
        .next()
        .expect("the account must have a default subnet in this Region")
}

/// The `SubnetIds` an endpoint reports, as the listing carries them.
fn reported_subnets(case: &str, endpoint: &Value) -> Vec<String> {
    endpoint["VpcOptions"]["SubnetIds"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected VpcOptions.SubnetIds in {endpoint:?}"))
        .iter()
        .map(|id| id.as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn an_endpoint_create_naming_subnets_the_account_has_is_stored_and_reports_them() {
    let emulator = emulator();
    let one_vpc = network(
        &emulator.ec2,
        "one VPC",
        "10.41.0.0/16",
        &["10.41.1.0/24", "10.41.2.0/24"],
    )
    .await;
    let default = default_subnet(&emulator.ec2).await;
    let created = create_pipeline(&emulator.router, "endpoint-parent", None).await;
    assert_eq!(
        created.status, 200,
        "the parent pipeline must be created, got {} / {:?}",
        created.status, created.body
    );
    let pipeline_arn = arn_of("endpoint-parent");

    // (case, the subnets the create names)
    let rows: Vec<(&str, Vec<String>)> = vec![
        ("one subnet a client created", vec![one_vpc[0].clone()]),
        ("two subnets of that same VPC", one_vpc.clone()),
        (
            "the same subnet named twice: one subnet, named twice",
            vec![one_vpc[1].clone(), one_vpc[1].clone()],
        ),
        (
            "a subnet of the account's default network, which nobody created",
            vec![default.clone()],
        ),
    ];

    for (case, subnet_ids) in rows {
        let answer = create_endpoint(&emulator.router, &pipeline_arn, &subnet_ids).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200 from CreatePipelineEndpoint, got {} / {:?}",
            answer.status, answer.body
        );
        let endpoint_id = answer.body["EndpointId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a minted EndpointId in {:?}", answer.body))
            .to_string();

        // The round trip: the stored endpoint reports the subnets the create named.
        let listed = list_endpoints(&emulator.router).await;
        let stored = listed
            .iter()
            .find(|endpoint| endpoint["EndpointId"].as_str() == Some(endpoint_id.as_str()))
            .unwrap_or_else(|| {
                panic!("case {case:?}: the listing must report {endpoint_id:?}, got {listed:?}")
            });
        let reported = reported_subnets(case, stored);
        assert_eq!(
            reported, subnet_ids,
            "case {case:?}: expected the stored endpoint to report {subnet_ids:?}, got \
             {reported:?}"
        );
    }
}

#[tokio::test]
async fn an_endpoint_create_naming_a_subnet_the_account_does_not_have_is_refused_as_invalid_input() {
    let emulator = emulator();
    let held = network(&emulator.ec2, "held", "10.42.0.0/16", &["10.42.1.0/24"]).await;
    // A subnet that existed and was then deleted: EC2 stops reporting it at once, so it is no
    // longer one the account has.
    let gone = network(&emulator.ec2, "deleted", "10.43.0.0/16", &["10.43.1.0/24"]).await;
    emulator
        .ec2
        .delete_subnet()
        .subnet_id(&gone[0])
        .send()
        .await
        .expect("EC2 must delete the subnet it minted");
    let created = create_pipeline(&emulator.router, "refusal-parent", None).await;
    assert_eq!(
        created.status, 200,
        "the parent pipeline must be created, got {} / {:?}",
        created.status, created.body
    );
    let pipeline_arn = arn_of("refusal-parent");

    // (case, the subnets the create names, the identifiers the refusal must name)
    let rows: Vec<(&str, Vec<String>, Vec<String>)> = vec![
        (
            "one identifier of the longest published form naming no subnet at all",
            vec![UNKNOWN_LONG_SUBNET.to_string()],
            vec![UNKNOWN_LONG_SUBNET.to_string()],
        ),
        (
            "one identifier of the shortest published form naming no subnet at all",
            vec![UNKNOWN_SHORT_SUBNET.to_string()],
            vec![UNKNOWN_SHORT_SUBNET.to_string()],
        ),
        (
            "an unknown identifier AFTER a subnet the account has",
            vec![held[0].clone(), UNKNOWN_LONG_SUBNET.to_string()],
            vec![UNKNOWN_LONG_SUBNET.to_string()],
        ),
        (
            "an unknown identifier BEFORE a subnet the account has",
            vec![UNKNOWN_LONG_SUBNET.to_string(), held[0].clone()],
            vec![UNKNOWN_LONG_SUBNET.to_string()],
        ),
        (
            "two unknown identifiers, named in that order",
            vec![
                UNKNOWN_SHORT_SUBNET.to_string(),
                UNKNOWN_LONG_SUBNET.to_string(),
            ],
            vec![
                UNKNOWN_SHORT_SUBNET.to_string(),
                UNKNOWN_LONG_SUBNET.to_string(),
            ],
        ),
        (
            "a subnet the account created and then deleted",
            vec![gone[0].clone()],
            vec![gone[0].clone()],
        ),
    ];

    for (case, subnet_ids, named) in rows {
        let answer = create_endpoint(&emulator.router, &pipeline_arn, &subnet_ids).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected 400 from CreatePipelineEndpoint, got {} / {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_type, "ValidationException",
            "case {case:?}: expected ValidationException, got {:?} / {:?}",
            answer.error_type, answer.body
        );
        let expected = format!("{UNDESCRIBABLE}{}", named.join(", "));
        let message = answer.message();
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        let listed = list_endpoints(&emulator.router).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: a refused create must store no endpoint, the listing reports \
             {listed:?}"
        );
    }
}

#[tokio::test]
async fn the_subnets_are_resolved_before_the_pipeline_the_request_names_is_looked_up() {
    let emulator = emulator();
    let held = network(&emulator.ec2, "held", "10.44.0.0/16", &["10.44.1.0/24"]).await;
    // An ARN of the modelled form (`@length(46, 76)`, `^arn:…:osis:.+:pipeline/.+$`) that no
    // stored pipeline carries: nothing was created in this emulator at all.
    let absent = arn_of("no-such-pipeline");

    // A list the account HAS, with an ARN naming no pipeline: the lookup is what answers, and
    // it is the operation's modelled 404.
    let answer = create_endpoint(&emulator.router, &absent, &held).await;
    assert_eq!(
        answer.status, 404,
        "case \"subnets resolve, pipeline does not\": expected 404, got {} / {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_type, "ResourceNotFoundException",
        "case \"subnets resolve, pipeline does not\": expected ResourceNotFoundException, got \
         {:?} / {:?}",
        answer.error_type, answer.body
    );
    assert_eq!(
        answer.message(),
        "The pipeline could not be found",
        "case \"subnets resolve, pipeline does not\": got {:?}",
        answer.body
    );

    // The SAME absent ARN with a subnet the account does not have: the input is refused
    // first, so the answer says what is wrong with the request rather than what the account
    // holds.
    let answer = create_endpoint(
        &emulator.router,
        &absent,
        &[UNKNOWN_LONG_SUBNET.to_string()],
    )
    .await;
    assert_eq!(
        answer.status, 400,
        "case \"neither resolves\": expected 400, got {} / {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_type, "ValidationException",
        "case \"neither resolves\": expected ValidationException, got {:?} / {:?}",
        answer.error_type, answer.body
    );
    assert_eq!(
        answer.message(),
        format!("{UNDESCRIBABLE}{UNKNOWN_LONG_SUBNET}"),
        "case \"neither resolves\": got {:?}",
        answer.body
    );
}

#[tokio::test]
async fn a_pipeline_create_resolves_the_subnets_its_vpc_options_name_the_same_way() {
    let emulator = emulator();
    let held = network(
        &emulator.ec2,
        "held",
        "10.45.0.0/16",
        &["10.45.1.0/24", "10.45.2.0/24"],
    )
    .await;

    // (case, the pipeline name, the VPC configuration the create carries, the identifiers the
    // refusal must name — empty for a create that is accepted)
    let rows: Vec<(&str, &str, Option<Value>, Vec<String>)> = vec![
        ("no VPC configuration at all", "public-pipeline", None, Vec::new()),
        (
            "one subnet the account has",
            "vpc-pipeline-one",
            Some(json!({ "SubnetIds": [held[0].clone()], "SecurityGroupIds": [GROUP] })),
            Vec::new(),
        ),
        (
            "two subnets the account has",
            "vpc-pipeline-two",
            Some(json!({ "SubnetIds": held.clone(), "SecurityGroupIds": [GROUP] })),
            Vec::new(),
        ),
        (
            "one identifier naming no subnet at all",
            "vpc-pipeline-unknown",
            Some(json!({ "SubnetIds": [UNKNOWN_LONG_SUBNET], "SecurityGroupIds": [GROUP] })),
            vec![UNKNOWN_LONG_SUBNET.to_string()],
        ),
        (
            "an unknown identifier beside a subnet the account has",
            "vpc-pipeline-mixed",
            Some(json!({
                "SubnetIds": [held[0].clone(), UNKNOWN_SHORT_SUBNET.to_string()],
                "SecurityGroupIds": [GROUP],
            })),
            vec![UNKNOWN_SHORT_SUBNET.to_string()],
        ),
    ];

    for (case, name, vpc_options, named) in rows {
        let answer = create_pipeline(&emulator.router, name, vpc_options).await;
        let read_back = call(
            &emulator.router,
            "GET",
            &format!("/2022-01-01/osis/getPipeline/{name}"),
            None,
        )
        .await;
        if named.is_empty() {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected 200 from CreatePipeline, got {} / {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                read_back.status, 200,
                "case {case:?}: the created pipeline must read back, got {} / {:?}",
                read_back.status, read_back.body
            );
            continue;
        }
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected 400 from CreatePipeline, got {} / {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_type, "ValidationException",
            "case {case:?}: expected ValidationException, got {:?} / {:?}",
            answer.error_type, answer.body
        );
        let expected = format!("{UNDESCRIBABLE}{}", named.join(", "));
        let message = answer.message();
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert_eq!(
            read_back.status, 404,
            "case {case:?}: a refused create must mint no pipeline, GetPipeline answered {} / \
             {:?}",
            read_back.status, read_back.body
        );
    }
}
