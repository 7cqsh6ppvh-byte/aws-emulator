// SPDX-License-Identifier: CC0-1.0

//! A VPC link's `SecurityGroupIds` are resolved against the service that OWNS security
//! groups, and held to the VPC its subnets place the link in.
//!
//! `CreateVpcLink$SecurityGroupIds` is "a list of security group IDs for the VPC link", and
//! those groups are applied to the elastic network interfaces the link puts in the subnets
//! `CreateVpcLink$SubnetIds` names. An interface and the groups applied to it live in one
//! VPC, so the rule under test is:
//!
//! * every security group a create names has to be one the ACCOUNT has, in the Region the
//!   request was signed for, as Amazon EC2 reports it at the time of the call — a create
//!   naming an id EC2 holds no group for is refused 400 `BadRequestException`, with the
//!   sentence EC2 answered wrapped the way API Gateway reports another service's refusal,
//!   and persists no link;
//! * every security group a create names has to belong to the VPC its subnets place the
//!   link in — a create naming one of another VPC is refused 400 `BadRequestException` with
//!   API Gateway's own sentence for that refusal, and persists no link;
//! * a create whose subnets and groups are all resources of one VPC is answered 201, and
//!   the link it minted reports those groups when it is read back.
//!
//! Every subnet and group id a row names was MINTED by EC2 itself, through
//! `ec2:CreateVpc`/`ec2:CreateSubnet`/`ec2:CreateSecurityGroup` driven over the AWS SDK on
//! the in-process callback this service's own resolution reaches EC2 through, or read back
//! from the account's default network — so nothing here passes off an id of its own as one
//! the account holds. The two services run on one shared engine, exactly as the router
//! mounts them.
//!
//! The rows differ along what the rule generalises over: how many groups a request carries,
//! which VPC each belongs to, where in the list the unusable one sits, whether the named
//! group was never created or was created and deleted again, whether the network is one a
//! client minted or the account's default one, whether one group is named more than once,
//! and how many groups one call is asked to resolve.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_apigatewayv2_apigatewayv2::state::{
    MAX_SECURITY_GROUP_IDS_RESOLVED, SUBNETS_AND_GROUPS_NOT_IN_ONE_VPC_MESSAGE,
};
use service_com_amazonaws_apigatewayv2_apigatewayv2::ComAmazonawsApigatewayv2Apigatewayv2State;
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::api_lifecycle::{as_str, call_in_region, error_code};

/// The Region every request below is signed for, and the Region the EC2 client asks in.
const REGION: &str = "eu-west-1";

/// The collection URI `CreateVpcLink` is bound to (`POST /v2/vpclinks`).
const VPC_LINKS: &str = "/v2/vpclinks";

/// A form-valid security group id no account ever minted: the SHORT id form
/// `SecurityGroupIdList`'s members may take (`sg-` and 8 hexadecimal characters), naming
/// nothing. The LONG form carries an identifier EC2 decodes before it resolves anything, so
/// a hand-written long-form value is one that service cannot read rather than one it holds
/// no group for; the long form is covered by the row naming a group EC2 itself minted and
/// that was then deleted.
const UNKNOWN_GROUP: &str = "sg-0bad0bad";

/// A second form-valid id naming nothing, so a row can carry one the other rows do not.
const OTHER_UNKNOWN_GROUP: &str = "sg-0bad0bae";

/// One VPC of the account: the id EC2 minted for it, the subnets created in it and a
/// security group of it.
struct Network {
    subnets: Vec<String>,
    group: String,
}

/// Both services on one shared engine — this one, and the Amazon EC2 service that owns
/// subnets and security groups — plus an EC2 client over the router's own in-process
/// callback: the very seam the resolution under test reaches EC2 through.
struct Emulator {
    router: MultiServiceRouter,
    /// The engine both services were built from, so a case can assert on the store itself —
    /// what a refused create must NOT have written, read from the record rather than over
    /// the wire.
    engine: Arc<engine::InMemoryEngine>,
    ec2: ::aws_sdk_ec2::Client,
}

/// An EC2 client for [`REGION`] over `callback`, the in-process seam this emulator routes
/// on: no socket is opened and the endpoint URL is only the address that transport routes
/// by.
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
    // Signatures are not the subject of these tests; the requests still carry the SigV4
    // credential scope, which is what routes them and names the Region.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    let callback = EmbeddedEmulator::from_router(router.clone());
    Emulator {
        ec2: ec2_client(&callback),
        engine,
        router,
    }
}

/// One VPC with one subnet per entry of `subnet_cidrs` and one security group, all created
/// through EC2's own API in the Region the client asks in; every id is one EC2 MINTED.
async fn network(
    ec2: &::aws_sdk_ec2::Client,
    case: &str,
    vpc_cidr: &str,
    subnet_cidrs: &[&str],
) -> Network {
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
    let group = security_group(ec2, case, &vpc_id, &format!("group-of-{vpc_cidr}")).await;
    Network { subnets, group }
}

/// One security group of `vpc_id`, created through EC2's own API; the id is the one EC2
/// MINTED.
async fn security_group(
    ec2: &::aws_sdk_ec2::Client,
    case: &str,
    vpc_id: &str,
    group_name: &str,
) -> String {
    ec2.create_security_group()
        .vpc_id(vpc_id)
        .group_name(group_name)
        .description("a security group a VPC link may carry")
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: EC2 must create a group of {vpc_id}: {error:?}")
        })
        .group_id()
        .unwrap_or_else(|| {
            panic!("case {case:?}: CreateSecurityGroup must report the group it minted")
        })
        .to_string()
}

/// A subnet of the account's DEFAULT network in [`REGION`] and a security group of the VPC
/// that subnet belongs to — the network EC2 materialises for every Region without anyone
/// creating one.
///
/// The subnet is selected by the flag EC2 reports for exactly those subnets (`DefaultForAz`,
/// "indicates whether this is the default subnet for the Availability Zone"), so a subnet a
/// case created cannot be mistaken for one of them.
async fn default_network(ec2: &::aws_sdk_ec2::Client, case: &str) -> Network {
    let described = ec2
        .describe_subnets()
        .send()
        .await
        .expect("EC2 must report the account's subnets");
    let mut reported: Vec<(String, String)> = described
        .subnets()
        .iter()
        .filter(|subnet| subnet.default_for_az() == Some(true))
        .filter(|subnet| {
            subnet
                .availability_zone()
                .is_some_and(|zone| zone.starts_with(REGION))
        })
        .filter_map(|subnet| {
            Some((subnet.subnet_id()?.to_string(), subnet.vpc_id()?.to_string()))
        })
        .collect();
    reported.sort();
    let (subnet_id, vpc_id) = reported
        .into_iter()
        .next()
        .expect("the account must have a default subnet in this Region");
    let group = security_group(ec2, case, &vpc_id, "group-of-the-default-network").await;
    Network {
        subnets: vec![subnet_id],
        group,
    }
}

/// How many VPC links the account holds.
fn link_count(engine: &engine::InMemoryEngine) -> usize {
    engine
        .state::<ComAmazonawsApigatewayv2Apigatewayv2State>()
        .lock()
        .vpc_links
        .len()
}

/// One `CreateVpcLink` naming `subnet_ids` and `security_group_ids`.
async fn create(
    router: &MultiServiceRouter,
    name: &str,
    subnet_ids: &[String],
    security_group_ids: &[String],
) -> (u16, Value) {
    call_in_region(
        router,
        REGION,
        "POST",
        VPC_LINKS,
        Some(json!({
            "name": name,
            "subnetIds": subnet_ids,
            "securityGroupIds": security_group_ids,
        })),
    )
    .await
}

/// Assert the refusal of a create naming `group_id`: the sentence EC2 states for an id it
/// holds no security group for, wrapped the way API Gateway reports a refusal another AWS
/// service answered it — the service, the status, the error code and the id of the refused
/// request.
///
/// The REQUEST ID is that refused request's own, one value per call, so what is asserted is
/// the fixed text around it.
fn assert_relayed_not_found(case: &str, body: &Value, group_id: &str) {
    let message = as_str(body, "message");
    let fixed = format!(
        "The security group '{group_id}' does not exist (Service: AmazonEC2; Status Code: \
         400; Error Code: InvalidGroup.NotFound; Request ID: "
    );
    assert!(
        message.starts_with(&fixed) && message.ends_with("; Proxy: null)"),
        "case {case:?}: expected {fixed:?} then the refused request's id and \
         \"; Proxy: null)\", got {message:?}"
    );
}

/// One row of an ACCEPTED create: what it names, and what the stored link must then report.
struct Accepted {
    case: &'static str,
    subnet_ids: Vec<String>,
    group_ids: Vec<String>,
    /// The `SecurityGroupIds` the stored link must report.
    reported: Vec<String>,
}

#[tokio::test]
async fn a_create_naming_groups_of_the_subnets_vpc_is_answered_with_the_link() {
    let emulator = emulator();
    let client = network(
        &emulator.ec2,
        "one VPC",
        "10.41.0.0/16",
        &["10.41.1.0/24", "10.41.2.0/24"],
    )
    .await;
    let second_group = {
        let described = emulator
            .ec2
            .describe_security_groups()
            .group_ids(&client.group)
            .send()
            .await
            .expect("EC2 must report the group it minted");
        let vpc_id = described
            .security_groups()
            .first()
            .and_then(::aws_sdk_ec2::types::SecurityGroup::vpc_id)
            .expect("the group must report the VPC it belongs to")
            .to_string();
        security_group(&emulator.ec2, "one VPC", &vpc_id, "second-group").await
    };
    let default = default_network(&emulator.ec2, "the default network").await;

    let rows: Vec<Accepted> = vec![
        Accepted {
            case: "no security group at all",
            subnet_ids: client.subnets.clone(),
            group_ids: Vec::new(),
            reported: Vec::new(),
        },
        Accepted {
            case: "one group of the subnets' VPC",
            subnet_ids: client.subnets.clone(),
            group_ids: vec![client.group.clone()],
            reported: vec![client.group.clone()],
        },
        Accepted {
            case: "two groups of that same VPC",
            subnet_ids: client.subnets.clone(),
            group_ids: vec![client.group.clone(), second_group.clone()],
            reported: vec![client.group.clone(), second_group.clone()],
        },
        Accepted {
            case: "the same group named twice: one group, named twice",
            subnet_ids: client.subnets.clone(),
            group_ids: vec![client.group.clone(), client.group.clone()],
            reported: vec![client.group.clone(), client.group.clone()],
        },
        Accepted {
            case: "a group of the account's default network, which nobody created",
            subnet_ids: default.subnets.clone(),
            group_ids: vec![default.group.clone()],
            reported: vec![default.group.clone()],
        },
    ];

    for (
        index,
        Accepted {
            case,
            subnet_ids,
            group_ids,
            reported: expected,
        },
    ) in rows.into_iter().enumerate()
    {
        let (status, body) = create(
            &emulator.router,
            &format!("link-{index}"),
            &subnet_ids,
            &group_ids,
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateVpcLink, got {status} with {body:?}"
        );
        let vpc_link_id = as_str(&body, "vpcLinkId");
        assert!(
            !vpc_link_id.is_empty(),
            "case {case:?}: expected a minted VpcLinkId, got {body:?}"
        );

        // The round trip: the stored link reports the groups the create named.
        let (status, read_back) = call_in_region(
            &emulator.router,
            REGION,
            "GET",
            &format!("{VPC_LINKS}/{vpc_link_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetVpcLink, got {status} with {read_back:?}"
        );
        assert_eq!(
            read_back.get("securityGroupIds"),
            Some(&json!(expected)),
            "case {case:?}: expected the stored link to report {expected:?}, got {read_back:?}"
        );
    }
}

#[tokio::test]
async fn a_create_whose_groups_are_not_in_the_subnets_vpc_is_refused_and_persists_nothing() {
    let emulator = emulator();
    let first = network(
        &emulator.ec2,
        "first VPC",
        "10.51.0.0/16",
        &["10.51.1.0/24", "10.51.2.0/24"],
    )
    .await;
    let second = network(&emulator.ec2, "second VPC", "10.52.0.0/16", &["10.52.1.0/24"]).await;
    let default = default_network(&emulator.ec2, "the default network").await;

    // (case, the subnets the create names, the groups it names) — every id names a resource
    // the account HAS, so the only thing wrong with each row is the VPC the groups and the
    // subnets do not share.
    let rows: Vec<(&str, Vec<String>, Vec<String>)> = vec![
        (
            "one group of another VPC a client created",
            first.subnets.clone(),
            vec![second.group.clone()],
        ),
        (
            "the group of another VPC AFTER one of the subnets' own",
            first.subnets.clone(),
            vec![first.group.clone(), second.group.clone()],
        ),
        (
            "the group of another VPC BEFORE one of the subnets' own",
            first.subnets.clone(),
            vec![second.group.clone(), first.group.clone()],
        ),
        (
            "a group of the account's default network beside a client's subnets",
            first.subnets.clone(),
            vec![default.group.clone()],
        ),
        (
            "a client's group beside the account's default subnet",
            default.subnets.clone(),
            vec![first.group.clone()],
        ),
    ];

    for (index, (case, subnet_ids, group_ids)) in rows.into_iter().enumerate() {
        let before = link_count(&emulator.engine);
        let (status, body) = create(
            &emulator.router,
            &format!("cross-vpc-{index}"),
            &subnet_ids,
            &group_ids,
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from CreateVpcLink, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {body:?}"
        );
        assert_eq!(
            as_str(&body, "message"),
            SUBNETS_AND_GROUPS_NOT_IN_ONE_VPC_MESSAGE,
            "case {case:?}: expected the one-VPC sentence, got {body:?}"
        );
        let after = link_count(&emulator.engine);
        assert_eq!(
            after, before,
            "case {case:?}: a refused create must persist no VPC link, held {before} then \
             {after}"
        );
    }
}

#[tokio::test]
async fn a_create_naming_a_group_the_account_does_not_have_is_refused_and_persists_nothing() {
    let emulator = emulator();
    let held = network(&emulator.ec2, "held", "10.61.0.0/16", &["10.61.1.0/24"]).await;
    // A group that existed and was then deleted: EC2 stops reporting it at once, so it is
    // no longer one the account has.
    let deleted = network(&emulator.ec2, "deleted", "10.63.0.0/16", &["10.63.1.0/24"]).await;
    emulator
        .ec2
        .delete_security_group()
        .group_id(&deleted.group)
        .send()
        .await
        .expect("EC2 must delete the group it minted");
    // A group of ANOTHER VPC, for the row that carries both faults at once.
    let other = network(&emulator.ec2, "another VPC", "10.65.0.0/16", &["10.65.1.0/24"]).await;

    // (case, the groups the create names, the id the refusal must name) — the subnets are
    // the same held pair in every row, so the only thing wrong with each is a group.
    let rows: Vec<(&str, Vec<String>, String)> = vec![
        (
            "one id of the right form naming no group at all",
            vec![UNKNOWN_GROUP.to_string()],
            UNKNOWN_GROUP.to_string(),
        ),
        (
            "a second id of the right form naming no group at all",
            vec![OTHER_UNKNOWN_GROUP.to_string()],
            OTHER_UNKNOWN_GROUP.to_string(),
        ),
        (
            "an unknown id AFTER a group the account has",
            vec![held.group.clone(), UNKNOWN_GROUP.to_string()],
            UNKNOWN_GROUP.to_string(),
        ),
        (
            "an unknown id BEFORE a group the account has",
            vec![UNKNOWN_GROUP.to_string(), held.group.clone()],
            UNKNOWN_GROUP.to_string(),
        ),
        (
            "a group the account created and then deleted",
            vec![deleted.group.clone()],
            deleted.group.clone(),
        ),
        // Existence is resolved over the WHOLE list before the one VPC is: a list that
        // breaks both rules is refused for the identifier that resolves to nothing, wherever
        // in the list it sits.
        (
            "an unknown id AFTER a group of another VPC",
            vec![other.group.clone(), UNKNOWN_GROUP.to_string()],
            UNKNOWN_GROUP.to_string(),
        ),
    ];

    for (index, (case, group_ids, named)) in rows.into_iter().enumerate() {
        let before = link_count(&emulator.engine);
        let (status, body) = create(
            &emulator.router,
            &format!("refused-{index}"),
            &held.subnets,
            &group_ids,
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from CreateVpcLink, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {body:?}"
        );
        assert_relayed_not_found(case, &body, &named);
        let after = link_count(&emulator.engine);
        assert_eq!(
            after, before,
            "case {case:?}: a refused create must persist no VPC link, held {before} then \
             {after}"
        );
    }
}

#[tokio::test]
async fn a_request_naming_more_groups_than_one_call_resolves_is_refused_at_the_bound() {
    let emulator = emulator();
    let held = network(&emulator.ec2, "held", "10.71.0.0/16", &["10.71.1.0/24"]).await;
    // `MAX_SECURITY_GROUP_IDS_RESOLVED` is the server-side bound on the work one create
    // costs, so the rows are the bound itself and one past it: AT the bound the list is
    // resolved (and refused for the first identifier the account has no group for, which is
    // the first one), PAST it the list is refused for its length instead and nothing is
    // resolved at all. Every id is distinct and of the published form, so the only thing
    // that differs between the rows is how many there are.
    let ids = |count: usize| -> Vec<String> {
        (0..count).map(|index| format!("sg-{index:08x}")).collect()
    };

    let at_bound = ids(MAX_SECURITY_GROUP_IDS_RESOLVED);
    let (status, body) = create(&emulator.router, "at-the-bound", &held.subnets, &at_bound).await;
    assert_eq!(
        status, 400,
        "at the bound: expected 400, got {status} with {body:?}"
    );
    assert_relayed_not_found("at the bound", &body, &at_bound[0]);

    let past_bound = ids(MAX_SECURITY_GROUP_IDS_RESOLVED + 1);
    let (status, body) = create(
        &emulator.router,
        "past-the-bound",
        &held.subnets,
        &past_bound,
    )
    .await;
    assert_eq!(
        status, 400,
        "past the bound: expected 400, got {status} with {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "BadRequestException",
        "past the bound: expected BadRequestException, got {body:?}"
    );
    let message = as_str(&body, "message");
    assert!(
        message.contains("SecurityGroupIds")
            && message.contains(&MAX_SECURITY_GROUP_IDS_RESOLVED.to_string())
            && message.contains(&past_bound.len().to_string()),
        "past the bound: expected the refusal to name the member, the bound and what was \
         asked, got {message:?}"
    );
    assert_eq!(
        link_count(&emulator.engine),
        0,
        "neither refused create may persist a VPC link"
    );
}
