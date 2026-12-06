// SPDX-License-Identifier: CC0-1.0

//! End-to-end test for the TWO-ENGINE private-subnet provisioning flow: a DB subnet group
//! over the caller's OWN VPC subnets, a VPC security group per engine, both
//! `CreateDBInstance` calls issued before any wait, then each instance polled to `available`
//! and its published `Endpoint` opened with that engine's own driver for a
//! CREATE / upsert / SELECT round trip in that engine's OWN dialect — PostgreSQL's
//! `ON CONFLICT … DO UPDATE` on the one, MySQL's `ON DUPLICATE KEY UPDATE` on the other.

use std::sync::Arc;

use service_com_amazonaws_rds_amazonrdsv19::EmulatedService;
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::db_instance_engine_endpoint::{
    endpoint_of, mysql_login, postgres_login, Transport, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::{call_in, expect_ok, text, REGION};

/// The CIDR block of the VPC this suite's own private subnets lie in.
const VPC_CIDR: &str = "10.61.0.0/16";

/// Which wire an engine of this table speaks, and so which client opens its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wire {
    Postgres,
    MySql,
}

/// One engine of the flow: the instance it provisions and the port its clients dial.
struct Engine {
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    wire: Wire,
    /// The port the security group admits the caller on, as a client authorises it.
    port: i32,
    database: &'static str,
}

#[tokio::test]
async fn both_engines_created_together_in_private_subnets_serve_their_own_round_trip() {
    let table: &[Engine] = &[
        Engine {
            case: "the postgres instance",
            identifier: "emu-twoengine-postgres",
            engine: "postgres",
            wire: Wire::Postgres,
            port: 5432,
            database: "pgapp",
        },
        Engine {
            case: "the mysql instance",
            identifier: "emu-twoengine-mysql",
            engine: "mysql",
            wire: Wire::MySql,
            port: 3306,
            database: "myapp",
        },
    ];

    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    let callback = EmbeddedEmulator::from_router(router.clone());
    let ec2 = ::aws_sdk_ec2::Client::from_conf(
        ::aws_sdk_ec2::Config::builder()
            .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
            .region(::aws_sdk_ec2::config::Region::new(REGION.to_string()))
            .endpoint_url(format!("https://ec2.{REGION}.amazonaws.com"))
            .credentials_provider(callback.aws_credentials_provider())
            .http_client(callback.http_client())
            .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
            .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
            .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
            .stalled_stream_protection(
                ::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled(),
            )
            .build(),
    );

    // The caller's own network: a VPC of its own and one private subnet in each of two zones,
    // which is the fewest a DB subnet group may cover.
    let zones: Vec<String> = ec2
        .describe_availability_zones()
        .send()
        .await
        .expect("EC2 must report the Region's Availability Zones")
        .availability_zones()
        .iter()
        .filter_map(|zone| zone.zone_name().map(str::to_string))
        .filter(|zone| zone.starts_with(REGION))
        .collect();
    assert!(
        zones.len() >= 2,
        "the Region must have at least two Availability Zones, got {zones:?}"
    );
    let vpc = ec2
        .create_vpc()
        .cidr_block(VPC_CIDR)
        .send()
        .await
        .expect("EC2 must create the VPC")
        .vpc()
        .and_then(::aws_sdk_ec2::types::Vpc::vpc_id)
        .expect("CreateVpc must report the VPC it minted")
        .to_string();
    let mut subnets: Vec<String> = Vec::new();
    for (index, zone) in zones.iter().take(2).enumerate() {
        subnets.push(
            ec2.create_subnet()
                .vpc_id(&vpc)
                .cidr_block(format!("10.61.{index}.0/24"))
                .availability_zone(zone)
                .send()
                .await
                .expect("EC2 must create the subnet")
                .subnet()
                .and_then(::aws_sdk_ec2::types::Subnet::subnet_id)
                .expect("CreateSubnet must report the subnet it minted")
                .to_string(),
        );
    }
    let mut group_params: Vec<(String, String)> = vec![
        (
            "DBSubnetGroupName".to_string(),
            "emu-twoengine-private".to_string(),
        ),
        (
            "DBSubnetGroupDescription".to_string(),
            "the caller's own private subnets".to_string(),
        ),
    ];
    for (index, subnet) in subnets.iter().enumerate() {
        group_params.push((
            format!("SubnetIds.SubnetIdentifier.{}", index + 1),
            subnet.clone(),
        ));
    }
    expect_ok(
        "the subnet group",
        call_in(&router, REGION, "CreateDBSubnetGroup", &group_params).await,
    );

    // One security group per engine, each admitting the caller on that engine's port.
    let mut creates: Vec<Vec<(String, String)>> = Vec::new();
    for row in table {
        let case = row.case;
        let security_group = ec2
            .create_security_group()
            .group_name(format!("{}-sg", row.identifier))
            .description(format!("ingress on {} for {case}", row.port))
            .vpc_id(&vpc)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the security group: {error:?}"))
            .group_id()
            .expect("CreateSecurityGroup must report the group it minted")
            .to_string();
        ec2.authorize_security_group_ingress()
            .group_id(&security_group)
            .ip_protocol("tcp")
            .from_port(row.port)
            .to_port(row.port)
            .cidr_ip(VPC_CIDR)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the ingress rule: {error:?}"));
        // The default engine version this account's catalog reports, which is what a
        // provisioning script reads before it creates an instance.
        let versions = expect_ok(
            case,
            call_in(
                &router,
                REGION,
                "DescribeDBEngineVersions",
                &[
                    ("Engine".to_string(), row.engine.to_string()),
                    ("DefaultOnly".to_string(), "true".to_string()),
                ],
            )
            .await,
        );
        let engine_version = text(&versions, "EngineVersion");
        assert!(
            !engine_version.is_empty(),
            "case {case:?}: the catalog must report a default engine version, got {versions}"
        );
        creates.push(vec![
            ("DBInstanceIdentifier".to_string(), row.identifier.to_string()),
            ("Engine".to_string(), row.engine.to_string()),
            ("EngineVersion".to_string(), engine_version),
            ("DBInstanceClass".to_string(), "db.t3.micro".to_string()),
            ("AllocatedStorage".to_string(), "20".to_string()),
            ("MasterUsername".to_string(), MASTER_USER.to_string()),
            ("MasterUserPassword".to_string(), MASTER_PASSWORD.to_string()),
            ("DBName".to_string(), row.database.to_string()),
            (
                "DBSubnetGroupName".to_string(),
                "emu-twoengine-private".to_string(),
            ),
            ("PubliclyAccessible".to_string(), "false".to_string()),
            (
                "VpcSecurityGroupIds.VpcSecurityGroupId.1".to_string(),
                security_group,
            ),
        ]);
    }

    // BOTH creates are issued before anything is waited for, so the two provisionings
    // overlap exactly as the flow under test runs them.
    let mut published: Vec<(String, u16)> = Vec::new();
    for (row, request) in table.iter().zip(creates.iter()) {
        let created = expect_ok(row.case, call_in(&router, REGION, "CreateDBInstance", request).await);
        published.push(endpoint_of(&created));
    }

    // Then each is polled to `available` — the condition a client waits for — and its
    // endpoint opened with that engine's own driver.
    for (row, endpoint) in table.iter().zip(published.iter()) {
        let case = row.case;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        loop {
            let described = expect_ok(
                case,
                call_in(
                    &router,
                    REGION,
                    "DescribeDBInstances",
                    &[(
                        "DBInstanceIdentifier".to_string(),
                        row.identifier.to_string(),
                    )],
                )
                .await,
            );
            if text(&described, "DBInstanceStatus") == "available" {
                assert_eq!(
                    endpoint_of(&described),
                    *endpoint,
                    "case {case:?}: the endpoint the create published must be the one the \
                     describe reports"
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "case {case:?}: the instance must reach available, last read {described}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let (address, port) = endpoint;
        let read = match row.wire {
            Wire::Postgres => {
                let mut session = postgres_login(
                    address,
                    *port,
                    Transport::Tls,
                    MASTER_USER,
                    MASTER_PASSWORD,
                    Some(row.database),
                )
                .await
                .unwrap_or_else(|refusal| {
                    panic!("case {case:?}: the endpoint must admit the master user, got {refusal:?}")
                });
                session
                    .query("SELECT 1")
                    .await
                    .unwrap_or_else(|refusal| panic!("case {case:?}: SELECT 1: {refusal:?}"));
                // The round trip each engine's own dialect writes: the table, the row, and the
                // UPSERT of that row, which is the form a client writes in the dialect of the
                // endpoint it connected to.
                for statement in [
                    "CREATE TABLE round_trip (id int PRIMARY KEY, note varchar(32))",
                    "INSERT INTO round_trip (id, note) VALUES (1, 'first')",
                    "INSERT INTO round_trip (id, note) VALUES (1, 'two-engine') \
                     ON CONFLICT (id) DO UPDATE SET note = excluded.note",
                ] {
                    session.query(statement).await.unwrap_or_else(|refusal| {
                        panic!("case {case:?}: {statement:?} must run, got {refusal:?}")
                    });
                }
                session
                    .query("SELECT note FROM round_trip WHERE id = 1")
                    .await
                    .unwrap_or_else(|refusal| panic!("case {case:?}: the read: {refusal:?}"))
            }
            Wire::MySql => {
                let mut session = mysql_login(
                    address,
                    *port,
                    Transport::Plaintext,
                    MASTER_USER,
                    MASTER_PASSWORD,
                    Some(row.database),
                )
                .await
                .unwrap_or_else(|refusal| {
                    panic!("case {case:?}: the endpoint must admit the master user, got {refusal:?}")
                });
                session
                    .query("SELECT 1")
                    .await
                    .unwrap_or_else(|refusal| panic!("case {case:?}: SELECT 1: {refusal:?}"));
                for statement in [
                    "CREATE TABLE round_trip (id int PRIMARY KEY, note varchar(32))",
                    "INSERT INTO round_trip (id, note) VALUES (1, 'first')",
                    "INSERT INTO round_trip (id, note) VALUES (1, 'two-engine') \
                     ON DUPLICATE KEY UPDATE note = VALUES(note)",
                ] {
                    session.query(statement).await.unwrap_or_else(|refusal| {
                        panic!("case {case:?}: {statement:?} must run, got {refusal:?}")
                    });
                }
                session
                    .query("SELECT note FROM round_trip WHERE id = 1")
                    .await
                    .unwrap_or_else(|refusal| panic!("case {case:?}: the read: {refusal:?}"))
            }
        };
        assert_eq!(
            read.only(),
            Some("two-engine"),
            "case {case:?}: the row written through the endpoint must read back, got {read:?}"
        );
    }
}
