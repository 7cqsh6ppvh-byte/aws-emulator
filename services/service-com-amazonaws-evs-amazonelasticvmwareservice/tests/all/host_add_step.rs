// SPDX-License-Identifier: CC0-1.0

//! The ONE step that materialises an ESX host of an environment, driven through BOTH
//! operations that run it.
//!
//! The rule under test, from the model's own documentation: `CreateEnvironment$hosts` is
//! "The ESX hosts to add to the environment" and `CreateEnvironmentHost` "Creates an ESX
//! host and adds it to an Amazon EVS environment", while a `Host` is "An ESX host that
//! runs on an Amazon EC2 bare metal instance" whose ENIs are provisioned "in the VMkernel
//! management subnet during host creation" (`NetworkInterface` doc). Adding one host is
//! therefore one computation — the next free addresses of the environment's own
//! `vmkManagement` VLAN subnet, the EC2 bare metal instance launched on them from the key
//! pair, instance type and placement the request named, and the `CREATING` record with the
//! build the clock owes it — and BOTH paths run it, so a host of a created environment and
//! a host added afterwards are ONE KIND OF RECORD.
//!
//! What this suite asserts of the two paths, for the same host values:
//!
//! * the `Host` each path reports carries the same MEMBERS, and the same values in the
//!   members that come from the request (`keyName`, `instanceType`, `placementGroupId`,
//!   `dedicatedHostId`) and from the environment (`ipAddress`, taken out of its own
//!   `vmkManagement` VLAN subnet);
//! * each is `CREATING` with the move to `CREATED` still owed, and each reaches `CREATED`;
//! * each runs on its OWN EC2 instance of the account's own Amazon EC2 store, which EC2
//!   describes with the same instance type, key pair, placement and VMkernel management
//!   subnet membership — the host's own address as the instance's primary private address;
//! * the ESX version each host RUNS keeps its per-path source: the VCF version's default
//!   for a create, the request's own version when `CreateEnvironmentHost` names one.
//!
//! Both services are mounted on ONE shared engine here and every call goes over the wire a
//! client makes it on — awsJson1_0 for Amazon EVS, ec2Query for Amazon EC2 — so the
//! placement references the rows name are minted by Amazon EC2 itself and the instances
//! the hosts run on are read back from it.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use service_com_amazonaws_evs_amazonelasticvmwareservice as evs;
use smithy_server_runtime::MultiServiceRouter;

use crate::environment_lifecycle::{
    call, error_type, poll_environment_created, register_key_pair, register_network,
    vlans_with_prefix, HOST_KEY_PAIR_NAME, POLL_DEADLINE, POLL_INTERVAL, REGION, ZONE,
};
use crate::host_instance_type_catalogue::vcf_version_providing;
use crate::vlan_subnet_propagation::{call_ec2, element, elements};

/// How many entries a create's `hosts` carries: the member is modelled `len 4..4`
/// (`smithy_query(query="shape",shape="HostInfoForCreateList")`).
const HOSTS_PER_CREATE: usize = 4;

/// The first usable address of a VLAN subnet block that starts at `10.0.0.0`, which is
/// where every `vmkManagement` block of this suite starts ([`vlans_with_prefix`]): AWS
/// reserves the first four addresses of a subnet, so the first host of an environment
/// holds `10.0.0.4` whichever path added it.
const FIRST_HOST_ADDRESS: &str = "10.0.0.4";

/// How many elastic network interfaces Amazon EVS provisions for one host: "Amazon EVS
/// provisions two identically configured ENIs in the VMkernel management subnet during
/// host creation" (`NetworkInterface` doc), which is also the modelled
/// `@length(max: 2)` on `Host$networkInterfaces`.
const INTERFACES_PER_HOST: usize = 2;

/// One emulator serving BOTH services off one shared engine: Amazon EVS adds the hosts,
/// Amazon EC2 is asked about the instances they run on.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These tests exercise behaviour, not signing.
        router.set_request_authentication(false);
        // An environment is created only for an account holding a Premium Support
        // subscription (`tests/all/premium_support_entitlement.rs` owns that rule).
        crate::premium_support_entitlement::grant_premium_support(&engine);
        router.register_service(evs::EmulatedService::new(Arc::clone(&engine)));
        router.register_service(ec2::EmulatedService::new(Arc::clone(&engine)));
        // The SSH key pair the host fixtures name, in the account's own EC2 key pair
        // store: a host's `keyName` names a key pair of the caller's account. A row that
        // names another pair holds that one too.
        register_key_pair(&engine, HOST_KEY_PAIR_NAME);
        Self { router, engine }
    }

    /// A VPC and a subnet inside it in the account's own EC2 store, as
    /// `CreateEnvironment` requires — a fresh pair per environment, because Amazon EVS
    /// allows one deployed environment per VPC.
    fn fresh_network(&self) -> (String, String) {
        let ec2_state = ec2::state::service_state(&*self.engine)
            .expect("the in-memory engine carries the account's EC2 store");
        let (vpc_id, subnet_id) = {
            let mut store = ec2_state.lock();
            (store.next_id("vpc"), store.next_id("subnet"))
        };
        register_network(&self.engine, &vpc_id, &subnet_id);
        (vpc_id, subnet_id)
    }

    /// Create an environment at `vcf_version` whose VLAN subnets are `/prefix_len`
    /// blocks, carrying `hosts` when the case gives any, and answer its id.
    async fn create_environment(
        &self,
        case: &str,
        environment_name: &str,
        vcf_version: &str,
        prefix_len: u8,
        hosts: Option<&Value>,
    ) -> String {
        let (vpc_id, subnet_id) = self.fresh_network();
        let mut request = json!({
            "vpcId": vpc_id,
            "serviceAccessSubnetId": subnet_id,
            "vcfVersion": vcf_version,
            "termsAccepted": true,
            "environmentName": environment_name,
            "initialVlans": vlans_with_prefix(prefix_len),
        });
        if let Some(hosts) = hosts {
            request["hosts"] = hosts.clone();
        }
        let (status, body) = call(&self.router, "CreateEnvironment", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateEnvironment expected HTTP 200, got {status} ({}) {body}",
            error_type(&body)
        );
        body["environment"]["environmentId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no environmentId in {body}"))
            .to_string()
    }

    /// Add one host through `CreateEnvironmentHost` and answer the whole response body.
    async fn create_host(&self, case: &str, request: &Value) -> Value {
        let (status, body) = call(&self.router, "CreateEnvironmentHost", request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateEnvironmentHost expected HTTP 200, got {status} ({}) {body}",
            error_type(&body)
        );
        body
    }

    /// `ListEnvironmentHosts` again and again until the environment reports `expected`
    /// hosts and every one of them has reached `CREATED`.
    ///
    /// It waits for the state to BE what it waits for, with [`POLL_DEADLINE`] of room,
    /// rather than for a span of wall clock a faster or busier host measures differently.
    async fn hosts_once_created(&self, case: &str, environment: &str, expected: usize) -> Vec<Value> {
        let deadline = std::time::Instant::now() + POLL_DEADLINE;
        loop {
            // A list addressed to an environment that is still initializing is REFUSED
            // (`tests/all/list_while_initializing.rs` owns that rule), so the poll looks
            // again at that answer too rather than failing the case on it.
            let (status, body) = call(
                &self.router,
                "ListEnvironmentHosts",
                &json!({ "environmentId": environment }),
            )
            .await;
            let listed: Vec<Value> = if status == 200 {
                body["environmentHosts"].as_array().cloned().unwrap_or_default()
            } else {
                Vec::new()
            };
            if status == 200
                && listed.len() == expected
                && listed.iter().all(|host| host["hostState"] == json!("CREATED"))
            {
                return listed;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "case {case:?}: expected {expected} host(s), every one CREATED; last read \
                 {status} {body}"
            );
            ::tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// The `subnetId` of the environment's `vmkManagement` VLAN, as
    /// `ListEnvironmentVlans` reports it.
    async fn vmk_management_subnet(&self, case: &str, environment: &str) -> String {
        let (status, body) = call(
            &self.router,
            "ListEnvironmentVlans",
            &json!({ "environmentId": environment }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListEnvironmentVlans expected HTTP 200, got {status} {body}"
        );
        body["environmentVlans"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no environmentVlans in {body}"))
            .iter()
            .find(|vlan| vlan["functionName"] == json!("vmkManagement"))
            .and_then(|vlan| vlan["subnetId"].as_str())
            .unwrap_or_else(|| panic!("case {case:?}: no vmkManagement VLAN in {body}"))
            .to_string()
    }

    /// A placement group the account really holds, minted by Amazon EC2's own
    /// `CreatePlacementGroup`, and its `GroupId`.
    async fn placement_group(&self, group_name: &str) -> String {
        let (status, body) = call_ec2(
            &self.router,
            REGION,
            "CreatePlacementGroup",
            &[("GroupName", group_name), ("Strategy", "cluster")],
        )
        .await;
        assert_eq!(
            status, 200,
            "CreatePlacementGroup {group_name:?}: expected HTTP 200, got {status} {body}"
        );
        elements(&body, "groupId")
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("CreatePlacementGroup {group_name:?}: no groupId in {body}"))
    }

    /// A Dedicated Host the account really holds, allocated by Amazon EC2's own
    /// `AllocateHosts`, and its `HostId`.
    async fn dedicated_host(&self, instance_type: &str) -> String {
        let (status, body) = call_ec2(
            &self.router,
            REGION,
            "AllocateHosts",
            &[
                ("InstanceType", instance_type),
                ("AvailabilityZone", ZONE),
                ("Quantity", "1"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "AllocateHosts {instance_type:?}: expected HTTP 200, got {status} {body}"
        );
        elements(&body, "item")
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("AllocateHosts {instance_type:?}: no host id in {body}"))
    }

    /// The instance the account's EC2 store holds for `instance_id`, as
    /// `DescribeInstances` reports it — filtered to that id, so every member below is
    /// read unambiguously out of it.
    async fn describe_instance(&self, case: &str, instance_id: &str) -> String {
        let (status, body) = call_ec2(
            &self.router,
            REGION,
            "DescribeInstances",
            &[("InstanceId.1", instance_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeInstances {instance_id} expected HTTP 200, got {status} {body}"
        );
        assert_eq!(
            elements(&body, "instanceId"),
            vec![instance_id.to_string()],
            "case {case:?}: expected exactly the instance {instance_id}, got {body}"
        );
        body
    }

    /// What this service's own store holds for every host of the environment, in
    /// hostname order: the facts the modelled `Host` shape carries no member for.
    fn stored_hosts(&self, environment: &str) -> Vec<StoredFacts> {
        let state = evs::state::service_state(&*self.engine)
            .expect("the in-memory engine carries this service's store");
        let store = state.lock();
        store
            .environments
            .get(environment)
            .map(|environment| {
                environment
                    .hosts
                    .values()
                    .map(|host| StoredFacts {
                        host_name: host.host_name.clone(),
                        state: host.state.clone(),
                        owes_a_transition: host.pending.is_some(),
                        esx_version: host.esx_version.clone(),
                        secondary_ips: host.secondary_ips.len(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The facts about a stored host the wire does not report.
#[derive(Debug, Clone)]
struct StoredFacts {
    host_name: String,
    /// The `HostState` the record is in.
    state: String,
    /// Whether the move to `CREATED` the clock owes the host is still outstanding.
    owes_a_transition: bool,
    /// The ESX version the host RUNS — reported by nothing, because the modelled `Host`
    /// shape carries no member for it.
    esx_version: Option<String>,
    /// How many FURTHER addresses of the `vmkManagement` VLAN subnet the host holds: one
    /// per interface beside the active one.
    secondary_ips: usize,
}

/// Which placement mechanism a row's host names — "the unique ID of the placement group
/// where the host is placed" (`HostInfoForCreate$placementGroupId`) or "the unique ID of
/// the Amazon EC2 Dedicated Host" (`HostInfoForCreate$dedicatedHostId`), each a resource
/// of the account that Amazon EVS does not create, and a host may name at most one.
#[derive(Debug, Clone, Copy)]
enum Placement {
    None,
    Group,
    Dedicated,
}

/// One row: the host values both paths are given, so the only difference between the two
/// records is the path that made them.
struct Row {
    case: &'static str,
    /// The EC2 bare metal instance type the host is built on.
    instance_type: &'static str,
    /// The SSH key pair it is reached with.
    key_name: &'static str,
    /// The prefix length of every VLAN subnet block, so the hosts are addressed out of
    /// blocks of different sizes.
    prefix_len: u8,
    /// Where the host is placed, if anywhere.
    placement: Placement,
}

/// The rows: the instance type, the key pair, the VLAN block size and the placement
/// mechanism a host names, which is what the "add one host" step generalises over. The
/// three instance types are every type this service's catalogue provides a VCF version on
/// (`VcfVersionInfo$instanceTypes`, read through [`vcf_version_providing`]), and the three
/// placement forms are every form a host's placement can take — none, a placement group,
/// a Dedicated Host — because a host may name at most one of the two mechanisms.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no placement reference, i4i.metal in /28 blocks",
            instance_type: "i4i.metal",
            key_name: HOST_KEY_PAIR_NAME,
            prefix_len: 28,
            placement: Placement::None,
        },
        Row {
            case: "a placement group the account holds, i7i.metal-48xl in /27 blocks",
            instance_type: "i7i.metal-48xl",
            key_name: "second_key-2",
            prefix_len: 27,
            placement: Placement::Group,
        },
        Row {
            case: "a Dedicated Host the account holds, i7i.metal-24xl in /24 blocks",
            instance_type: "i7i.metal-24xl",
            key_name: "THIRD-KEY",
            prefix_len: 24,
            placement: Placement::Dedicated,
        },
    ]
}

/// The members a `Host` reports a value for, which is the SHAPE of the record: a member
/// one path fills and the other leaves absent would be two kinds of record.
fn reported_members(host: &Value) -> BTreeSet<String> {
    host.as_object()
        .unwrap_or_else(|| panic!("a reported host is an object, got {host}"))
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(member, _)| member.clone())
        .collect()
}

/// The ids of the ENIs a host reports.
fn interface_ids(case: &str, host: &Value) -> Vec<String> {
    host["networkInterfaces"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: a host reports the ENIs attached to it: {host}"))
        .iter()
        .map(|interface| {
            interface["networkInterfaceId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: every ENI carries an id: {interface}"))
                .to_string()
        })
        .collect()
}

/// The `ec2InstanceId` a host reports, which must be there: an ESX host IS that instance.
fn instance_id(case: &str, host: &Value) -> String {
    host["ec2InstanceId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: a host reports the EC2 instance it runs on: {host}")
        })
        .to_string()
}

/// RULE: both operations that add an ESX host run ONE step, so for the same host values
/// the record a create materialises and the record `CreateEnvironmentHost` adds are the
/// same kind of record — the same reported members, the same request and environment
/// facts in them, the same `CREATING` start with the build the clock owes it, and each on
/// its own EC2 bare metal instance of the account's own store.
#[tokio::test]
async fn both_paths_that_add_a_host_materialise_the_same_kind_of_record() {
    let emulator = Emulator::new();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let vcf_version = vcf_version_providing(row.instance_type);
        register_key_pair(&emulator.engine, row.key_name);
        // The placement reference both paths name, minted by Amazon EC2 itself so the
        // account really holds it.
        let placement = match row.placement {
            Placement::None => json!({}),
            Placement::Group => json!({
                "placementGroupId": emulator
                    .placement_group(&format!("add-step-group-{index}"))
                    .await,
            }),
            Placement::Dedicated => json!({
                "dedicatedHostId": emulator.dedicated_host(row.instance_type).await,
            }),
        };
        // The host entry each path is given: the same values, under the name its own
        // environment holds it by, because a `hostName` is unique across environments.
        let entry = |host_name: &str| {
            let mut entry = json!({
                "hostName": host_name,
                "keyName": row.key_name,
                "instanceType": row.instance_type,
            });
            for (member, value) in placement.as_object().expect("the placement is an object") {
                entry[member] = value.clone();
            }
            entry
        };

        // PATH ONE: the hosts a create materialises while Amazon EVS installs VCF.
        let created_entries: Vec<Value> = (1..=HOSTS_PER_CREATE)
            .map(|position| entry(&format!("r{index}-created-{position}")))
            .collect();
        let created_environment = emulator
            .create_environment(
                case,
                &format!("add-step-{index}-create"),
                vcf_version,
                row.prefix_len,
                Some(&Value::Array(created_entries)),
            )
            .await;
        let stored = emulator.stored_hosts(&created_environment);
        assert_eq!(
            stored.len(),
            HOSTS_PER_CREATE,
            "case {case:?}: expected {HOSTS_PER_CREATE} stored hosts, got {stored:?}"
        );
        for facts in &stored {
            assert_eq!(
                (facts.state.as_str(), facts.owes_a_transition),
                ("CREATING", true),
                "case {case:?}: host {}: a just-added host is CREATING with its build still \
                 owed, got {facts:?}",
                facts.host_name
            );
        }

        // PATH TWO: the single host `CreateEnvironmentHost` adds, to an environment of
        // its own at the same version and block size.
        let added_environment = emulator
            .create_environment(
                case,
                &format!("add-step-{index}-add"),
                vcf_version,
                row.prefix_len,
                None,
            )
            .await;
        poll_environment_created(&emulator.router, case, &added_environment).await;
        let added_name = format!("r{index}-added");
        let answer = emulator
            .create_host(
                case,
                &json!({
                    "environmentId": added_environment,
                    "host": entry(&added_name),
                }),
            )
            .await;
        assert_eq!(
            answer["host"]["hostState"],
            json!("CREATING"),
            "case {case:?}: an added host starts CREATING, got {}",
            answer["host"]
        );
        let stored_added = emulator.stored_hosts(&added_environment);
        assert_eq!(
            stored_added.len(),
            1,
            "case {case:?}: expected the one added host, got {stored_added:?}"
        );
        assert_eq!(
            (
                stored_added[0].state.as_str(),
                stored_added[0].owes_a_transition
            ),
            ("CREATING", true),
            "case {case:?}: an added host is CREATING with its build still owed, got {:?}",
            stored_added[0]
        );

        // Both populations reach CREATED, each host on its own clock.
        let created_hosts = emulator
            .hosts_once_created(case, &created_environment, HOSTS_PER_CREATE)
            .await;
        let added_hosts = emulator
            .hosts_once_created(case, &added_environment, 1)
            .await;
        // The first host of the create holds its environment's first host address, as the
        // added host holds its own environment's: the records to compare.
        let from_create = created_hosts
            .iter()
            .find(|host| host["hostName"] == json!(format!("r{index}-created-1")))
            .unwrap_or_else(|| panic!("case {case:?}: the first created host is in {created_hosts:?}"));
        let from_add = &added_hosts[0];

        // The SHAPE of the two records: the same members reported.
        assert_eq!(
            reported_members(from_create),
            reported_members(from_add),
            "case {case:?}: both paths must report one kind of record; the create reported \
             {from_create}, the add reported {from_add}"
        );
        // The members that come from the request, and the address that comes from the
        // environment's own `vmkManagement` VLAN subnet.
        for member in [
            "keyName",
            "instanceType",
            "placementGroupId",
            "dedicatedHostId",
            "ipAddress",
            "hostState",
        ] {
            assert_eq!(
                from_create[member], from_add[member],
                "case {case:?}: {member}: the created host reports {}, the added host {}",
                from_create[member], from_add[member]
            );
        }
        assert_eq!(
            from_add["ipAddress"],
            json!(FIRST_HOST_ADDRESS),
            "case {case:?}: the first host of an environment holds {FIRST_HOST_ADDRESS}, got {}",
            from_add["ipAddress"]
        );

        // Each host runs on its OWN instance, with its own interfaces.
        let created_interfaces = interface_ids(case, from_create);
        let added_interfaces = interface_ids(case, from_add);
        for (path, interfaces) in [
            ("the create", &created_interfaces),
            ("the add", &added_interfaces),
        ] {
            assert_eq!(
                interfaces.len(),
                INTERFACES_PER_HOST,
                "case {case:?}: {path}: expected {INTERFACES_PER_HOST} ENIs, got {interfaces:?}"
            );
        }
        let distinct: BTreeSet<&String> = created_interfaces
            .iter()
            .chain(added_interfaces.iter())
            .collect();
        assert_eq!(
            distinct.len(),
            created_interfaces.len() + added_interfaces.len(),
            "case {case:?}: no two hosts may share an ENI, got {created_interfaces:?} and \
             {added_interfaces:?}"
        );
        let created_instance = instance_id(case, from_create);
        let added_instance = instance_id(case, from_add);
        assert_ne!(
            created_instance, added_instance,
            "case {case:?}: no two hosts may run on one instance, got {created_instance}"
        );

        // What the account's own Amazon EC2 store holds for each instance: the same facts
        // about the host, each in its OWN environment's VMkernel management subnet and on
        // its own host's address.
        let created_subnet = emulator
            .vmk_management_subnet(case, &created_environment)
            .await;
        let added_subnet = emulator.vmk_management_subnet(case, &added_environment).await;
        let created_described = emulator.describe_instance(case, &created_instance).await;
        let added_described = emulator.describe_instance(case, &added_instance).await;
        for (path, described, subnet, host) in [
            ("the create", &created_described, &created_subnet, from_create),
            ("the add", &added_described, &added_subnet, from_add),
        ] {
            for (member, expected) in [
                ("instanceType", row.instance_type.to_string()),
                ("keyName", row.key_name.to_string()),
                // The host's management address IS the instance's primary private
                // address, and it lives in the `vmkManagement` VLAN subnet.
                (
                    "privateIpAddress",
                    host["ipAddress"]
                        .as_str()
                        .unwrap_or_else(|| panic!("case {case:?}: no ipAddress on {host}"))
                        .to_string(),
                ),
                ("subnetId", subnet.clone()),
            ] {
                assert_eq!(
                    element(described, member).as_deref(),
                    Some(expected.as_str()),
                    "case {case:?}: {path}: DescribeInstances {member}: expected {expected:?}, \
                     got {:?}",
                    element(described, member)
                );
            }
        }
        // WHERE each instance was placed, as EC2 reports it: both environments are in one
        // Availability Zone and both hosts named one placement reference, so the whole
        // `Placement` report of the two instances is the same report.
        let created_placement = element(&created_described, "placement")
            .unwrap_or_else(|| panic!("case {case:?}: no placement in {created_described}"));
        let added_placement = element(&added_described, "placement")
            .unwrap_or_else(|| panic!("case {case:?}: no placement in {added_described}"));
        assert_eq!(
            created_placement, added_placement,
            "case {case:?}: both paths must place the host the same way"
        );
        // …and the reference the request named really reached the instance.
        for (member, value) in placement.as_object().expect("the placement is an object") {
            let named = value.as_str().expect("a placement reference is a string");
            assert!(
                created_placement.contains(named),
                "case {case:?}: the {member} {named:?} the request named must reach the \
                 instance, got {created_placement}"
            );
        }

        // The ESX version each host RUNS keeps its per-path source: no member of a create
        // names one, so its hosts run the default of the environment's VCF version —
        // "When Amazon EVS installs VCF, the default ESX version for the selected VCF
        // version will be used" — and so does a host added without one.
        let default_version = evs::state::default_esx_version(vcf_version).map(str::to_string);
        assert!(
            default_version.is_some(),
            "case {case:?}: the catalogue states a default ESX version for {vcf_version}"
        );
        for facts in emulator
            .stored_hosts(&created_environment)
            .iter()
            .chain(emulator.stored_hosts(&added_environment).iter())
        {
            assert_eq!(
                facts.esx_version, default_version,
                "case {case:?}: host {}: expected the default ESX version {default_version:?}, \
                 got {:?}",
                facts.host_name, facts.esx_version
            );
            assert_eq!(
                facts.secondary_ips,
                INTERFACES_PER_HOST - 1,
                "case {case:?}: host {}: a host holds one address per interface, got {facts:?}",
                facts.host_name
            );
        }
    }
}

/// RULE: the ESX version is the part of adding a host that stays with the CALLER, so a
/// `CreateEnvironmentHost` that NAMES a version runs that version — "If you don't specify
/// an ESX version when adding hosts using CreateEnvironmentHost action, Amazon EVS
/// automatically uses the default ESX version for your environment's VCF version" — while
/// the hosts of a create run the default of the environment's VCF version, which no member
/// of a create can name.
#[tokio::test]
async fn the_esx_version_a_host_runs_keeps_its_per_path_source() {
    let emulator = Emulator::new();
    let instance_type = "i4i.metal";
    let vcf_version = vcf_version_providing(instance_type);
    let default_version = evs::state::default_esx_version(vcf_version)
        .expect("the catalogue states a default ESX version for a provided VCF version")
        .to_string();
    // A version the catalogue OFFERS for this VCF version other than its default, so the
    // request's own version is distinguishable from it: "To find the available ESX
    // versions for a particular VCF version, use the GetVersions action".
    let offered: Vec<String> = evs::state::available_esx_versions(vcf_version)
        .into_iter()
        .map(str::to_string)
        .filter(|version| *version != default_version)
        .collect();
    assert!(
        !offered.is_empty(),
        "the catalogue offers {vcf_version} more than one ESX version, got {offered:?}"
    );

    // The create path: no member names a version, so every host runs the default.
    let created_entries: Vec<Value> = (1..=HOSTS_PER_CREATE)
        .map(|position| {
            json!({
                "hostName": format!("esx-version-created-{position}"),
                "keyName": HOST_KEY_PAIR_NAME,
                "instanceType": instance_type,
            })
        })
        .collect();
    let created_environment = emulator
        .create_environment(
            "the hosts of a create",
            "esx-version-create",
            vcf_version,
            28,
            Some(&Value::Array(created_entries)),
        )
        .await;
    for facts in emulator.stored_hosts(&created_environment) {
        assert_eq!(
            facts.esx_version.as_deref(),
            Some(default_version.as_str()),
            "the hosts of a create run the default ESX version of its VCF version, host {} \
             runs {:?}",
            facts.host_name,
            facts.esx_version
        );
    }

    // The single-host path: each row is one `esxVersion` the request names, or none.
    let added_environment = emulator
        .create_environment("the hosts added afterwards", "esx-version-add", vcf_version, 24, None)
        .await;
    poll_environment_created(&emulator.router, "the hosts added afterwards", &added_environment)
        .await;
    let mut rows: Vec<(Option<String>, String)> = vec![(None, default_version.clone())];
    for version in &offered {
        rows.push((Some(version.clone()), version.clone()));
    }
    for (index, (named, expected)) in rows.iter().enumerate() {
        let case = format!("esxVersion {named:?}");
        let host_name = format!("esx-version-added-{index}");
        let mut request = json!({
            "environmentId": added_environment,
            "host": {
                "hostName": host_name,
                "keyName": HOST_KEY_PAIR_NAME,
                "instanceType": instance_type,
            },
        });
        if let Some(named) = named {
            request["esxVersion"] = json!(named);
        }
        emulator.create_host(&case, &request).await;
        let stored = emulator.stored_hosts(&added_environment);
        let facts = stored
            .iter()
            .find(|facts| facts.host_name == host_name)
            .unwrap_or_else(|| panic!("case {case:?}: {host_name} must be stored, got {stored:?}"));
        assert_eq!(
            facts.esx_version.as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected the host to run {expected:?}, got {:?}",
            facts.esx_version
        );
    }
}
