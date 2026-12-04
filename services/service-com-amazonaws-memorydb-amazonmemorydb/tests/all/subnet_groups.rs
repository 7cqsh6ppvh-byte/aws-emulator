// SPDX-License-Identifier: CC0-1.0

//! MemoryDB subnet groups, end to end over the wire.
//!
//! Every case drives the SAME path a client does: an `awsJson1_1` `POST /` with
//! `X-Amz-Target: AmazonMemoryDB.<Operation>` through the multi-service router (the shared
//! harness in `cluster_lifecycle`), so what is asserted is the emulator's HTTP behaviour
//! and not a handler called directly.
//!
//! The rules under test, each over a SET of inputs rather than one recorded request:
//!
//! * `CreateSubnetGroup` persists the group and answers the stored record: `Name` folded
//!   to lower case (a MemoryDB resource name is a case-insensitive identifier),
//!   `Description` ONLY where the request supplied one — a group created without one has
//!   none, so no member is reported for it — `Subnets`
//!   carrying the identifiers the request listed in the order it listed them, and an `ARN`
//!   of the form that service's own ARNs take, scoped to the region the request was signed
//!   for;
//! * `DescribeSubnetGroups` answers from that same state — the one group a request names,
//!   or every stored group in name order — so a read reports exactly what the create
//!   persisted, and the tags the create carried are the ones `ListTags` answers for the
//!   ARN it minted;
//! * re-creating a stored group is the modelled already-exists fault; naming a group that
//!   is not stored is the modelled not-found fault, on the read and on the delete; a
//!   subnet identifier that is not an Amazon EC2 subnet id is the modelled `InvalidSubnet`;
//! * `DeleteSubnetGroup` removes the group from that state — it answers the record it
//!   removed and both readers then answer the not-found fault for the name — while a group
//!   a cluster still runs in is refused and left in place;
//! * `UpdateSubnetGroup` applies the mutable members the request carries, and a request
//!   carrying NONE of them asks for no change at all, which is refused with the modelled
//!   `InvalidParameterValueException` and leaves the stored group byte-identical.

use serde_json::{json, Value};
use service_com_amazonaws_memorydb_amazonmemorydb::state::MAX_SUBNETS_PER_GROUP;

use crate::cluster_lifecycle::{call, error_code, error_message, ok, router};

/// The region every request of this suite is signed for, so each ARN it reads back must
/// carry it rather than a constant baked into the service.
const REGION: &str = "us-west-2";

/// The account id every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// A node type MemoryDB publishes, for the cluster that holds a group in use.
const NODE_TYPE: &str = "db.t4g.small";

/// The ACL MemoryDB provides in every account, so a cluster can be created without one
/// being made first (`CreateCluster$ACLName` is required).
const BUILTIN_ACL: &str = "open-access";

/// One `CreateSubnetGroup` request, and what the service must report for it.
///
/// The rows differ along everything the create's rule generalises over: how the name is
/// spelled (lower case, mixed case, digits and hyphens, a long name), whether a
/// description was supplied (one, none, the empty one), how many subnets the group lists
/// and in which order, the identifier LENGTH (the 17-character form AWS mints now and the
/// original 8-character one), and whether tags were supplied.
struct Case {
    case: &'static str,
    /// The name as the REQUEST spells it.
    requested_name: &'static str,
    /// The name the store keys the group under, which every read reports.
    stored_name: &'static str,
    description: Option<&'static str>,
    subnet_ids: &'static [&'static str],
    tags: &'static [(&'static str, &'static str)],
}

const CASES: &[Case] = &[
    Case {
        case: "one subnet, no description and no tags",
        requested_name: "alpha-subnets",
        stored_name: "alpha-subnets",
        description: None,
        subnet_ids: &["subnet-0123456789abcdef0"],
        tags: &[],
    },
    Case {
        case: "a mixed-case name, folded, with a description",
        requested_name: "Beta-Subnets",
        stored_name: "beta-subnets",
        description: Some("the private tier"),
        subnet_ids: &["subnet-00000000000000001", "subnet-00000000000000002"],
        tags: &[],
    },
    Case {
        case: "three subnets whose order is not sorted, with tags",
        requested_name: "gamma-subnets-003",
        stored_name: "gamma-subnets-003",
        description: Some("three zones"),
        subnet_ids: &[
            "subnet-0ccccccccccccccc0",
            "subnet-0aaaaaaaaaaaaaaa0",
            "subnet-0bbbbbbbbbbbbbbb0",
        ],
        tags: &[("team", "platform"), ("env", "test")],
    },
    Case {
        case: "the original 8-character identifier form, and an empty description",
        requested_name: "delta-subnets",
        stored_name: "delta-subnets",
        description: Some(""),
        subnet_ids: &["subnet-1a2b3c4d"],
        tags: &[("only", "one")],
    },
    Case {
        case: "a long name sorting last of these rows",
        requested_name: "zeta-subnets-0042-longer-name",
        stored_name: "zeta-subnets-0042-longer-name",
        description: Some("long name"),
        subnet_ids: &["subnet-0f0f0f0f0f0f0f0f0", "subnet-1a2b3c4d"],
        tags: &[],
    },
];

/// The `CreateSubnetGroup` request body for one case.
fn create_body(case: &Case) -> Value {
    let mut body = json!({
        "SubnetGroupName": case.requested_name,
        "SubnetIds": case.subnet_ids,
    });
    if let Some(description) = case.description {
        body["Description"] = json!(description);
    }
    if !case.tags.is_empty() {
        body["Tags"] = Value::Array(
            case.tags
                .iter()
                .map(|(key, value)| json!({ "Key": key, "Value": value }))
                .collect(),
        );
    }
    body
}

/// The ARN Amazon MemoryDB reports for a subnet group of this name:
/// `arn:<partition>:memorydb:<region>:<account>:subnetgroup/<name>`.
fn subnet_group_arn(name: &str) -> String {
    format!("arn:aws:memorydb:{REGION}:{ACCOUNT}:subnetgroup/{name}")
}

/// What the service must report for one case.
fn expected_group(case: &Case) -> Value {
    stored_record(case.stored_name, case.description, case.subnet_ids)
}

/// The record shape EVERY answer about a subnet group takes, for a group stored under
/// `name` holding `description` and `subnet_ids`.
///
/// ONLY a description the group HAS. A group stored WITHOUT one has none, so the member is
/// absent from every answer about it rather than carrying a value the service invented —
/// which is what lets a client tell "no description" from a description that is the empty
/// string.
fn stored_record(name: &str, description: Option<&str>, subnet_ids: &[&str]) -> Value {
    let mut group = json!({
        "Name": name,
        "Subnets": subnet_ids
            .iter()
            .map(|identifier| json!({ "Identifier": identifier }))
            .collect::<Vec<Value>>(),
        "ARN": subnet_group_arn(name),
    });
    if let Some(description) = description {
        group["Description"] = json!(description);
    }
    group
}

/// `SubnetGroups[*].Name` of a `DescribeSubnetGroups` body, in answer order.
fn group_names(body: &Value, case: &str) -> Vec<String> {
    body.get("SubnetGroups")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected SubnetGroups in {body}"))
        .iter()
        .map(|group| {
            group
                .get("Name")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: expected Name in {group}"))
                .to_string()
        })
        .collect()
}

/// A create persists the group, and a later describe answers from that state: the same
/// name, description, subnets and ARN come back, whichever members the request carried.
#[tokio::test]
async fn a_created_subnet_group_is_reported_by_a_later_describe() {
    let router = router();

    for case in CASES {
        let created = ok(&router, "CreateSubnetGroup", &create_body(case), case.case).await;
        assert_eq!(
            created["SubnetGroup"],
            expected_group(case),
            "case {:?}: the create must answer the record it persisted, got {created}",
            case.case
        );

        // Read back by name — the request's own spelling, which the store folds.
        let described = ok(
            &router,
            "DescribeSubnetGroups",
            &json!({ "SubnetGroupName": case.requested_name }),
            case.case,
        )
        .await;
        assert_eq!(
            described["SubnetGroups"],
            json!([expected_group(case)]),
            "case {:?}: a describe must report the stored group, got {described}",
            case.case
        );

        // And the tags the create carried are the ones the group's ARN answers.
        let listed = ok(
            &router,
            "ListTags",
            &json!({ "ResourceArn": subnet_group_arn(case.stored_name) }),
            case.case,
        )
        .await;
        let mut expected: Vec<Value> = case
            .tags
            .iter()
            .map(|(key, value)| json!({ "Key": key, "Value": value }))
            .collect();
        expected.sort_by_key(|tag| tag["Key"].as_str().unwrap_or_default().to_string());
        assert_eq!(
            listed["TagList"],
            Value::Array(expected),
            "case {:?}: ListTags must answer the tags the create carried, got {listed}",
            case.case
        );
    }

    // The full listing reports every stored group, in name order, and this store starts
    // with none of its own (a default subnet group's subnets would be the default VPC's,
    // which the Amazon EC2 state this emulator serves does not start with either) — so the
    // set is exactly what these rows created.
    let described = ok(&router, "DescribeSubnetGroups", &json!({}), "the full listing").await;
    let mut expected: Vec<String> = CASES
        .iter()
        .map(|case| case.stored_name.to_string())
        .collect();
    expected.sort();
    assert_eq!(
        group_names(&described, "the full listing"),
        expected,
        "the listing must report every stored group in name order, got {described}"
    );
}

/// RULE: an optional `Description` is reported only where the resource HAS one. A subnet
/// group created without the member has no description, so every answer about it — the
/// create's, the update's and the describe's — carries no `Description` at all; one created
/// or updated WITH the member reports exactly the text that was supplied, the empty string
/// included, so a client can tell "no description" from "a description that is empty".
///
/// The rows span what the rule generalises over: the value the create supplied (none, text,
/// the empty string), and then, on each of them, an update that supplies none (which
/// changes nothing about the member) and an update that supplies one (which sets it).
#[tokio::test]
async fn a_description_is_reported_only_where_the_group_has_one() {
    let router = router();
    // (case, the Description the create sends, what every read of the group must report)
    let rows: [(&str, Option<&str>, Option<&str>); 3] = [
        ("no description at all", None, None),
        ("a description of its own", Some("the private tier"), Some("the private tier")),
        ("the empty description", Some(""), Some("")),
    ];
    for (case, supplied, expected) in rows {
        let name = format!("described-{}", case.replace(' ', "-"));
        let mut body = json!({
            "SubnetGroupName": name,
            "SubnetIds": ["subnet-0123456789abcdef0"],
        });
        if let Some(description) = supplied {
            body["Description"] = json!(description);
        }
        let created = ok(&router, "CreateSubnetGroup", &body, case).await;
        assert_eq!(
            created["SubnetGroup"].get("Description").map(Value::as_str),
            expected.map(Some),
            "case {case:?}: the create must report {expected:?}, got {created}"
        );

        // The same answer from the reader, out of what the create persisted.
        let described = ok(
            &router,
            "DescribeSubnetGroups",
            &json!({ "SubnetGroupName": name }),
            case,
        )
        .await;
        assert_eq!(
            described["SubnetGroups"][0]
                .get("Description")
                .map(Value::as_str),
            expected.map(Some),
            "case {case:?}: a describe must report {expected:?}, got {described}"
        );

        // An update that supplies NO description changes nothing about the member: an
        // absent one stays absent, and a stored one is kept.
        let updated = ok(
            &router,
            "UpdateSubnetGroup",
            &json!({ "SubnetGroupName": name, "SubnetIds": ["subnet-1a2b3c4d"] }),
            case,
        )
        .await;
        assert_eq!(
            updated["SubnetGroup"].get("Description").map(Value::as_str),
            expected.map(Some),
            "case {case:?}: an update that supplies no description must leave {expected:?}, \
             got {updated}"
        );

        // And an update that DOES supply one sets it, whichever value the group held.
        let set = ok(
            &router,
            "UpdateSubnetGroup",
            &json!({ "SubnetGroupName": name, "Description": "set by the update" }),
            case,
        )
        .await;
        assert_eq!(
            set["SubnetGroup"]["Description"], json!("set by the update"),
            "case {case:?}: an update must report the description it set, got {set}"
        );
        let described = ok(
            &router,
            "DescribeSubnetGroups",
            &json!({ "SubnetGroupName": name }),
            case,
        )
        .await;
        assert_eq!(
            described["SubnetGroups"][0]["Description"], json!("set by the update"),
            "case {case:?}: the update must be what a later describe reports, got {described}"
        );
    }
}

/// A refused create writes nothing, and the refusal is the modelled fault for the rule
/// the request broke: a name already in state, a subnet identifier of another form, and a
/// list longer than the service stores.
#[tokio::test]
async fn a_refused_create_is_the_modelled_fault_and_stores_nothing() {
    let router = router();
    let name = "refusals-subnets";
    ok(
        &router,
        "CreateSubnetGroup",
        &json!({ "SubnetGroupName": name, "SubnetIds": ["subnet-0123456789abcdef0"] }),
        "the seed",
    )
    .await;

    // (case, the request, the fault it must answer)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "a name already in state",
            json!({ "SubnetGroupName": name, "SubnetIds": ["subnet-0123456789abcdef0"] }),
            "SubnetGroupAlreadyExistsFault",
        ),
        (
            "the same name in another letter case",
            json!({ "SubnetGroupName": "Refusals-Subnets", "SubnetIds": ["subnet-1a2b3c4d"] }),
            "SubnetGroupAlreadyExistsFault",
        ),
        (
            "a value that is no subnet identifier at all",
            json!({ "SubnetGroupName": "bad-subnets", "SubnetIds": ["not-a-subnet"] }),
            "InvalidSubnet",
        ),
        (
            "a subnet identifier of neither published length",
            json!({ "SubnetGroupName": "short-subnets", "SubnetIds": ["subnet-0123"] }),
            "InvalidSubnet",
        ),
        (
            "one well-formed identifier beside one that is not",
            json!({
                "SubnetGroupName": "mixed-subnets",
                "SubnetIds": ["subnet-0123456789abcdef0", "subnet-NOTHEX0123456789"],
            }),
            "InvalidSubnet",
        ),
        (
            "more subnets than the service stores in one group",
            json!({
                "SubnetGroupName": "crowded-subnets",
                "SubnetIds": (0..=MAX_SUBNETS_PER_GROUP)
                    .map(|index| format!("subnet-{index:017x}"))
                    .collect::<Vec<String>>(),
            }),
            "SubnetQuotaExceededFault",
        ),
    ];

    for (case, body, fault) in rows {
        let (status, answered) = call(&router, "CreateSubnetGroup", &body).await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, fault),
            "case {case:?}: expected the modelled {fault}, got {status} with {answered}"
        );
    }

    // Nothing the refusals named is in state: the listing still holds the one seed.
    let described = ok(&router, "DescribeSubnetGroups", &json!({}), "after refusals").await;
    assert_eq!(
        group_names(&described, "after refusals"),
        vec![name.to_string()],
        "a refused create must store nothing, got {described}"
    );
}

/// A name no stored group matches is the modelled not-found fault, whichever operation
/// names it — the read and the delete alike.
///
/// The status is the 400 this service answers every fault about a resource that is not in
/// state with (`fault_http_status.rs` pins that rule for the service as a whole), not the
/// 404 the shape declares.
#[tokio::test]
async fn an_absent_subnet_group_is_the_modelled_not_found_fault() {
    let router = router();
    for operation in ["DescribeSubnetGroups", "DeleteSubnetGroup"] {
        for name in ["no-such-subnets", "Absent-Group"] {
            let case = format!("{operation} names {name:?}");
            let (status, answered) =
                call(&router, operation, &json!({ "SubnetGroupName": name })).await;
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "SubnetGroupNotFoundFault"),
                "case {case:?}: expected the modelled not-found fault, got {status} \
                 with {answered}"
            );
            let message = answered
                .get("message")
                .or_else(|| answered.get("Message"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                message,
                format!("Subnet group {} not found.", name.to_ascii_lowercase()),
                "case {case:?}: expected the service's sentence for an absent group, got \
                 {answered}"
            );
        }
    }
}

/// A delete removes the group from state — and a group a cluster still runs in is refused
/// and left exactly where it was.
#[tokio::test]
async fn a_deleted_subnet_group_is_gone_and_one_in_use_is_refused() {
    let router = router();
    for (name, subnets) in [
        ("spare-subnets", vec!["subnet-0123456789abcdef0"]),
        ("used-subnets", vec!["subnet-0f0f0f0f0f0f0f0f0", "subnet-1a2b3c4d"]),
    ] {
        ok(
            &router,
            "CreateSubnetGroup",
            &json!({ "SubnetGroupName": name, "SubnetIds": subnets }),
            name,
        )
        .await;
    }
    // A cluster placed in the second group, which is what puts it in use.
    ok(
        &router,
        "CreateCluster",
        &json!({
            "ClusterName": "subnet-group-cluster",
            "NodeType": NODE_TYPE,
            "ACLName": BUILTIN_ACL,
            "SubnetGroupName": "Used-Subnets",
        }),
        "a cluster in the group",
    )
    .await;

    // The group nothing runs in goes away: the delete answers the record it removed, and
    // both readers then answer not-found for the name.
    let deleted = ok(
        &router,
        "DeleteSubnetGroup",
        &json!({ "SubnetGroupName": "spare-subnets" }),
        "the spare group",
    )
    .await;
    assert_eq!(
        deleted["SubnetGroup"]["ARN"],
        json!(subnet_group_arn("spare-subnets")),
        "the delete must answer the record it removed, got {deleted}"
    );
    let (status, answered) = call(
        &router,
        "DescribeSubnetGroups",
        &json!({ "SubnetGroupName": "spare-subnets" }),
    )
    .await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "SubnetGroupNotFoundFault"),
        "a deleted group must be gone, got {status} with {answered}"
    );

    // The group the cluster runs in is refused, and stays in state.
    let (status, answered) = call(
        &router,
        "DeleteSubnetGroup",
        &json!({ "SubnetGroupName": "used-subnets" }),
    )
    .await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "SubnetGroupInUseFault"),
        "a group a cluster runs in must be refused, got {status} with {answered}"
    );
    let described = ok(
        &router,
        "DescribeSubnetGroups",
        &json!({ "SubnetGroupName": "used-subnets" }),
        "the group in use",
    )
    .await;
    assert_eq!(
        described["SubnetGroups"][0]["Name"],
        json!("used-subnets"),
        "a refused delete must leave the group in place, got {described}"
    );
}

/// What one `UpdateSubnetGroup` row must answer.
#[derive(Debug, Clone, Copy)]
enum Expected {
    /// The request named no change: the modelled refusal, and a group left exactly as the
    /// create left it.
    Refused,
    /// The change is applied: the description and the subnet identifiers the group holds
    /// afterwards.
    Applied {
        description: Option<&'static str>,
        subnet_ids: &'static [&'static str],
    },
}

/// One stored subnet group, and one `UpdateSubnetGroup` against it.
///
/// The rows differ along everything the rule generalises over: WHICH of the two mutable
/// members the update carries (neither, each alone, both), what the group already held
/// (no description, a description, one subnet, several), whether the change widens or
/// narrows the subnet set, and how the update spells the group's name.
struct UpdateCase {
    case: &'static str,
    /// The name the seeding create uses; the group is stored under its folded form, which
    /// is what the rows below spell in lower case.
    name: &'static str,
    /// How the UPDATE spells that name — the refusal is about the members the request
    /// carries, not about how the group was addressed.
    update_name: &'static str,
    /// The description the seeding create supplies, if any.
    seed_description: Option<&'static str>,
    /// The subnets the seeding create lists.
    seed_subnet_ids: &'static [&'static str],
    /// `Description` as the update carries it, if at all.
    update_description: Option<&'static str>,
    /// `SubnetIds` as the update carries it, if at all.
    update_subnet_ids: Option<&'static [&'static str]>,
    expected: Expected,
}

const UPDATE_CASES: &[UpdateCase] = &[
    UpdateCase {
        case: "neither member, on a group with no description and one subnet",
        name: "noop-plain",
        update_name: "noop-plain",
        seed_description: None,
        seed_subnet_ids: &["subnet-0123456789abcdef0"],
        update_description: None,
        update_subnet_ids: None,
        expected: Expected::Refused,
    },
    UpdateCase {
        case: "neither member, on a group with a description and three subnets",
        name: "noop-described",
        update_name: "noop-described",
        seed_description: Some("three zones"),
        seed_subnet_ids: &[
            "subnet-0aaaaaaaaaaaaaaa0",
            "subnet-0bbbbbbbbbbbbbbb0",
            "subnet-0ccccccccccccccc0",
        ],
        update_description: None,
        update_subnet_ids: None,
        expected: Expected::Refused,
    },
    UpdateCase {
        case: "neither member, with the group named in another letter case",
        name: "Noop-Folded",
        update_name: "nOOp-fOLDED",
        seed_description: Some("the private tier"),
        seed_subnet_ids: &["subnet-1a2b3c4d"],
        update_description: None,
        update_subnet_ids: None,
        expected: Expected::Refused,
    },
    UpdateCase {
        case: "a description alone, on a group that had none",
        name: "change-description",
        update_name: "change-description",
        seed_description: None,
        seed_subnet_ids: &["subnet-0123456789abcdef0"],
        update_description: Some("set by the update"),
        update_subnet_ids: None,
        expected: Expected::Applied {
            description: Some("set by the update"),
            subnet_ids: &["subnet-0123456789abcdef0"],
        },
    },
    UpdateCase {
        case: "the empty description alone, which IS a change",
        name: "change-to-empty",
        update_name: "change-to-empty",
        seed_description: Some("the private tier"),
        seed_subnet_ids: &["subnet-1a2b3c4d"],
        update_description: Some(""),
        update_subnet_ids: None,
        expected: Expected::Applied {
            description: Some(""),
            subnet_ids: &["subnet-1a2b3c4d"],
        },
    },
    UpdateCase {
        case: "subnets alone, widening the set and keeping the description",
        name: "change-widen",
        update_name: "change-widen",
        seed_description: Some("keep me"),
        seed_subnet_ids: &["subnet-0123456789abcdef0"],
        update_description: None,
        update_subnet_ids: Some(&[
            "subnet-0123456789abcdef0",
            "subnet-00000000000000001",
            "subnet-00000000000000002",
        ]),
        expected: Expected::Applied {
            description: Some("keep me"),
            subnet_ids: &[
                "subnet-0123456789abcdef0",
                "subnet-00000000000000001",
                "subnet-00000000000000002",
            ],
        },
    },
    UpdateCase {
        case: "subnets alone, narrowing to one",
        name: "change-narrow",
        update_name: "change-narrow",
        seed_description: None,
        seed_subnet_ids: &["subnet-0f0f0f0f0f0f0f0f0", "subnet-1a2b3c4d"],
        update_description: None,
        update_subnet_ids: Some(&["subnet-1a2b3c4d"]),
        expected: Expected::Applied {
            description: None,
            subnet_ids: &["subnet-1a2b3c4d"],
        },
    },
    UpdateCase {
        case: "both members together",
        name: "change-both",
        update_name: "change-both",
        seed_description: Some("before"),
        seed_subnet_ids: &["subnet-0123456789abcdef0"],
        update_description: Some("after"),
        update_subnet_ids: Some(&["subnet-00000000000000001", "subnet-1a2b3c4d"]),
        expected: Expected::Applied {
            description: Some("after"),
            subnet_ids: &["subnet-00000000000000001", "subnet-1a2b3c4d"],
        },
    },
];

/// RULE: `Description` and `SubnetIds` are the only members a subnet group update can
/// change and both are optional, so a request carrying NEITHER of them asks for no change
/// at all — the service refuses it with HTTP 400 `InvalidParameterValueException` and the
/// sentence below, and the stored group is left exactly as it was; a request carrying
/// either member, or both, is applied and read back through `DescribeSubnetGroups`.
#[tokio::test]
async fn an_update_that_names_no_change_is_refused_and_changes_nothing() {
    let router = router();

    for row in UPDATE_CASES {
        let case = row.case;
        let stored_name = row.name.to_ascii_lowercase();

        let mut seed = json!({
            "SubnetGroupName": row.name,
            "SubnetIds": row.seed_subnet_ids,
        });
        if let Some(description) = row.seed_description {
            seed["Description"] = json!(description);
        }
        ok(&router, "CreateSubnetGroup", &seed, case).await;

        let mut body = json!({ "SubnetGroupName": row.update_name });
        if let Some(description) = row.update_description {
            body["Description"] = json!(description);
        }
        if let Some(subnet_ids) = row.update_subnet_ids {
            body["SubnetIds"] = json!(subnet_ids);
        }
        let (status, answered) = call(&router, "UpdateSubnetGroup", &body).await;

        // What the group must hold once the call is answered: the seed for a refused row,
        // the change for an applied one.
        let expected = match row.expected {
            Expected::Refused => {
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (400, "InvalidParameterValueException"),
                    "case {case:?}: expected the modelled refusal of a change-less update, \
                     got {status} with {answered}"
                );
                assert_eq!(
                    error_message(&answered, case),
                    "No modifications were requested.",
                    "case {case:?}: expected the service's change-less sentence, got \
                     {answered}"
                );
                stored_record(&stored_name, row.seed_description, row.seed_subnet_ids)
            }
            Expected::Applied {
                description,
                subnet_ids,
            } => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the update to be applied, got {status} with \
                     {answered}"
                );
                let expected = stored_record(&stored_name, description, subnet_ids);
                assert_eq!(
                    answered["SubnetGroup"], expected,
                    "case {case:?}: the update must answer the record it persisted, got \
                     {answered}"
                );
                expected
            }
        };

        // And the store itself: a refused update left the group byte-identical, an applied
        // one is what a later read reports.
        let described = ok(
            &router,
            "DescribeSubnetGroups",
            &json!({ "SubnetGroupName": row.name }),
            case,
        )
        .await;
        assert_eq!(
            described["SubnetGroups"],
            json!([expected]),
            "case {case:?}: a later describe must report {expected}, got {described}"
        );
    }
}
