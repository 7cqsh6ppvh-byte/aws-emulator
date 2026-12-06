// SPDX-License-Identifier: CC0-1.0

//! WHERE A MACHINE IS PLACED, as the program inside it reads it: the placement category of one
//! instance's own metadata service, driven through the one seam a program of a guest runs
//! through (`run_in_instance_guest`, which is what the agent inside a guest delivers a script
//! to) after the launch that placed the machine went over the service's own `ec2Query` wire.
//!
//! THE RULE: a guest's metadata service publishes the placement its instance RECORD carries —
//! the zone the instance is in, the placement group it was launched into and the partition of
//! that group it was placed in ("the number of the partition that the instance is in … valid
//! only if the placement group strategy is set to `partition`", `Placement$PartitionNumber`) —
//! each read off that one record, and publishes nothing at all for a placement fact the
//! instance has none of, which is the `404` of a category it holds no value for rather than an
//! empty answer. So a client that spread its instances over failure domains can confirm inside
//! each machine that the placement reached the machine, and two machines of one partition group
//! read their own distinct partitions.
//!
//! The rows differ along the placement the launch asked for: two partitions of the same
//! partition group (the lowest and the highest it has), a group whose strategy has no partitions
//! at all, and no group whatsoever — so both halves of the rule, the published value and the
//! absence of one, are read on every path.
//!
//! The probe each case runs is the form a client's own probe takes: an IMDSv2 session token, one
//! read presenting it that asks for the response code beside the value (`-w '%{http_code}'`
//! after a marker), and the shell's own parameter expansion separating the two — so what is
//! asserted is what a program inside the machine can actually get at, not just what the reader
//! would answer.
//!
//! Nothing here waits a fixed time: a launch owes its guest's boot at a stored instant, so each
//! case LOOKS AGAIN until the guest can run a program or [`POLL_DEADLINE`] passes, and no
//! assertion is made about elapsed time.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, emulator};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The image every launch names: an id of the form EC2 issues that the account holds no image
/// for, so the launch runs under the facts of the image this crate publishes. Which image an
/// instance came from has no bearing on where it is placed.
const AMI: &str = "ami-0123456789abcdef0";

/// The instance type every launch here names — a type whose published placement strategies
/// include `partition` and `cluster`.
const INSTANCE_TYPE: &str = "t3.micro";

/// The link-local address every documented metadata read of an instance is addressed to.
const METADATA: &str = "http://169.254.169.254";

/// How long a case keeps asking for the guest to come up, and how often it looks. Generous on
/// purpose — many times the span a launch owes its boot — so no case depends on how fast the
/// host runs.
const POLL_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The statuses a metadata read is answered with: the value served, and the category this
/// machine publishes no value at.
const SERVED: &str = "200";
const NOT_FOUND: &str = "404";

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// The placement paths this suite reads, as the metadata service publishes them.
const INSTANCE_ID_PATH: &str = "/latest/meta-data/instance-id";
const ZONE_PATH: &str = "/latest/meta-data/placement/availability-zone";
const GROUP_NAME_PATH: &str = "/latest/meta-data/placement/group-name";
const PARTITION_NUMBER_PATH: &str = "/latest/meta-data/placement/partition-number";

/// The categories the metadata index names those last two by, which is how a program that walks
/// the tree finds them.
const GROUP_NAME_CATEGORY: &str = "placement/group-name";
const PARTITION_NUMBER_CATEGORY: &str = "placement/partition-number";

/// One row of the table: the placement a launch asks for, and what the machine's own metadata
/// service must then publish for the two placement facts a group gives it.
struct Placed {
    /// What the case is called in every assertion of it.
    case: &'static str,
    /// The group to create, and the strategy it is created with — `None` for a case that
    /// launches into no group at all.
    group: Option<(&'static str, &'static str, Option<i32>)>,
    /// The partition the launch asks for, where it asks for one.
    partition: Option<i32>,
}

/// Create the placement group `group_name` with `strategy`, and `partitions` partitions where
/// the strategy has them.
async fn create_group(
    case: &str,
    router: &MultiServiceRouter,
    group_name: &str,
    strategy: &str,
    partitions: Option<i32>,
) {
    let mut params = vec![p("GroupName", group_name), p("Strategy", strategy)];
    if let Some(partitions) = partitions {
        params.push(p("PartitionCount", partitions.to_string()));
    }
    let (status, body) = call(router, REGION, "CreatePlacementGroup", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreatePlacementGroup({group_name}) must be served, got {status} with \
         {body}"
    );
}

/// Launch one instance with the placement `row` asks for, and answer its id.
async fn launch(case: &str, router: &MultiServiceRouter, row: &Placed) -> String {
    let mut params = vec![
        p("ImageId", AMI),
        p("InstanceType", INSTANCE_TYPE),
        p("MinCount", "1"),
        p("MaxCount", "1"),
    ];
    if let Some((group_name, _, _)) = row.group {
        params.push(p("Placement.GroupName", group_name));
    }
    if let Some(partition) = row.partition {
        params.push(p("Placement.PartitionNumber", partition.to_string()));
    }
    let (status, body) = call(router, REGION, "RunInstances", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances must be served, got {status} with {body}"
    );
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances reported no instance: {body}"))
}

/// The Availability Zone the account's own report of the instance names, which is what its guest
/// must read for its zone.
async fn reported_zone(case: &str, router: &MultiServiceRouter, instance_id: &str) -> String {
    let (status, body) = call(
        router,
        REGION,
        "DescribeInstances",
        &[p("InstanceId.1", instance_id.to_string())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances must be served, got {status} with {body}"
    );
    element(&body, "availabilityZone")
        .unwrap_or_else(|| panic!("case {case:?}: no <availabilityZone> in {body}"))
}

/// Look again until the guest of `instance_id` can run a program at all.
async fn until_the_guest_is_up(engine: &engine::InMemoryEngine, case: &str, instance_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let up = {
            let state = ec2::state::service_state(engine).expect("the EC2 store");
            let mut store = state.lock();
            store.materialize_due_transitions();
            store.instance_guest_is_up(instance_id)
        };
        if up {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the guest of {instance_id} never came up"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Run `script` in the guest of `instance_id` and answer the lines it wrote, the run having to
/// succeed — a guest that could not perform the program reports it here rather than silently
/// writing nothing.
fn in_guest(
    engine: &engine::InMemoryEngine,
    case: &str,
    instance_id: &str,
    script: &str,
) -> Vec<String> {
    let state = ec2::state::service_state(engine).expect("the EC2 store");
    let mut store = state.lock();
    let run = store
        .run_in_instance_guest(instance_id, &[script.to_string()])
        .unwrap_or_else(|| panic!("case {case:?}: the guest of {instance_id} must run a program"));
    assert_eq!(
        run.status, 0,
        "case {case:?}: expected the probe to succeed, got status {} with errors {:?} and \
         output {:?}",
        run.status, run.errors, run.output
    );
    run.output
}

/// The probe a client reads one metadata path with: a session token, the read presenting it with
/// the response code asked for after a marker of the script's own, and the two told apart by the
/// shell's parameter expansion — the value before the marker, the status after the last one.
fn probe(path: &str) -> String {
    format!(
        "TOKEN=$(curl -s -X PUT -H \"x-aws-ec2-metadata-token-ttl-seconds: 21600\" \
         {METADATA}/latest/api/token)\n\
         echo \"TOKEN-BYTES ${{#TOKEN}}\"\n\
         ANSWERED=$(curl -s -w \"__http%{{http_code}}\" \
         -H \"x-aws-ec2-metadata-token: $TOKEN\" {METADATA}{path})\n\
         echo \"VALUE ${{ANSWERED%__http*}}\"\n\
         echo \"STATUS ${{ANSWERED##*__http}}\"\n"
    )
}

/// The probe that reads the metadata INDEX, which lists the categories the machine publishes a
/// value for.
fn index_probe() -> String {
    format!(
        "TOKEN=$(curl -s -X PUT -H \"x-aws-ec2-metadata-token-ttl-seconds: 21600\" \
         {METADATA}/latest/api/token)\n\
         curl -s -H \"x-aws-ec2-metadata-token: $TOKEN\" {METADATA}/latest/meta-data/\n"
    )
}

/// What the marker the probe wrote carries, for the marker named `marker`.
fn marked(case: &str, written: &[String], marker: &str) -> String {
    written
        .iter()
        .find_map(|line| line.strip_prefix(&format!("{marker} ")))
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the probe wrote no {marker} line, only {written:?}")
        })
}

/// Read `path` inside the guest of `instance_id`, as `(the value, the status it was answered
/// with)`.
fn read_in_guest(
    engine: &engine::InMemoryEngine,
    case: &str,
    instance_id: &str,
    path: &str,
) -> (String, String) {
    let case = format!("{case}, reading {path}");
    let written = in_guest(engine, &case, instance_id, &probe(path));
    // The token the read presented was issued to this guest, which its own length states: a
    // program that got none would have read with nothing.
    let bytes = marked(&case, &written, "TOKEN-BYTES");
    let bytes: usize = bytes
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: expected a token length, got {bytes:?}"));
    assert!(
        bytes > 0,
        "case {case:?}: expected the guest to be issued a session token, got one of {bytes} \
         characters"
    );
    (
        marked(&case, &written, "VALUE"),
        marked(&case, &written, "STATUS"),
    )
}

/// THE RULE, over the table of placements a launch can ask for.
#[tokio::test]
async fn a_guest_reads_the_placement_its_own_instance_record_carries() {
    let (router, engine) = emulator();

    // (the case, the group the launch names, the partition it asks for)
    let rows: [Placed; 4] = [
        Placed {
            case: "the lowest partition of a partition group",
            group: Some(("spread-over-partitions", "partition", Some(3))),
            partition: Some(1),
        },
        Placed {
            case: "the highest partition of the same group",
            group: Some(("spread-over-partitions", "partition", Some(3))),
            partition: Some(3),
        },
        Placed {
            case: "a group whose strategy has no partitions",
            group: Some(("one-rack", "cluster", None)),
            partition: None,
        },
        Placed {
            case: "no placement group at all",
            group: None,
            partition: None,
        },
    ];

    let mut created: Vec<&str> = Vec::new();
    for row in &rows {
        let case = row.case;
        if let Some((group_name, strategy, partitions)) = row.group {
            if !created.contains(&group_name) {
                create_group(case, &router, group_name, strategy, partitions).await;
                created.push(group_name);
            }
        }
        let instance_id = launch(case, &router, row).await;
        let zone = reported_zone(case, &router, &instance_id).await;
        until_the_guest_is_up(&engine, case, &instance_id).await;

        // The machine's own id, which is what makes every other reading above about THIS
        // machine rather than another one.
        let read = read_in_guest(&engine, case, &instance_id, INSTANCE_ID_PATH);
        assert_eq!(
            read,
            (instance_id.clone(), SERVED.to_string()),
            "case {case:?}: expected the guest to read its own id {instance_id} served, got \
             {read:?}"
        );
        // ... the zone the account's own report names for it ...
        let read = read_in_guest(&engine, case, &instance_id, ZONE_PATH);
        assert_eq!(
            read,
            (zone.clone(), SERVED.to_string()),
            "case {case:?}: expected the guest to read the zone {zone} served, got {read:?}"
        );
        // ... the group it was launched into, and nothing where it was launched into none ...
        let read = read_in_guest(&engine, case, &instance_id, GROUP_NAME_PATH);
        let expected = match row.group {
            Some((group_name, _, _)) => (group_name.to_string(), SERVED.to_string()),
            None => (String::new(), NOT_FOUND.to_string()),
        };
        assert_eq!(
            read, expected,
            "case {case:?}: expected the guest to read {expected:?} for its placement group, \
             got {read:?}"
        );
        // ... and the partition of that group it was placed in, and nothing for a machine in
        // no partition.
        let read = read_in_guest(&engine, case, &instance_id, PARTITION_NUMBER_PATH);
        let expected = match row.partition {
            Some(partition) => (partition.to_string(), SERVED.to_string()),
            None => (String::new(), NOT_FOUND.to_string()),
        };
        assert_eq!(
            read, expected,
            "case {case:?}: expected the guest to read {expected:?} for its partition, got \
             {read:?}"
        );

        // And the index lists exactly the categories this machine publishes a value for, which
        // is how a program that walks the tree finds them.
        let listed = in_guest(&engine, case, &instance_id, &index_probe());
        assert_eq!(
            listed.contains(&GROUP_NAME_CATEGORY.to_string()),
            row.group.is_some(),
            "case {case:?}: the index must name {GROUP_NAME_CATEGORY} exactly when the machine \
             publishes one, got {listed:?}"
        );
        assert_eq!(
            listed.contains(&PARTITION_NUMBER_CATEGORY.to_string()),
            row.partition.is_some(),
            "case {case:?}: the index must name {PARTITION_NUMBER_CATEGORY} exactly when the \
             machine publishes one, got {listed:?}"
        );
    }
}
