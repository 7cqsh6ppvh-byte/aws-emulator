// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `ModifyIpamResourceDiscovery` and the
//! `DescribeIpamResourceDiscoveries` that reads it back, driven over the wire the service
//! actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=ModifyIpamResourceDiscovery`, answered with XML (README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! The rules under test:
//!
//! * the modify APPLIES EXACTLY THE MEMBERS THE REQUEST CARRIES to the stored resource
//!   discovery it names and leaves every other member as it was: the description it names
//!   replaces the stored one, the operating Regions are the SET the discovery holds less the
//!   ones removed plus the ones added, the organizational-unit exclusions are that same set
//!   arithmetic over the entity paths, and everything the discovery's own creation derived —
//!   its id, its ARN, its owner, the Region it lives in, whether it is an IPAM's default
//!   discovery and its tags — is untouched;
//! * the modified discovery is answered in the non-terminal `modify-in-progress` state, which
//!   the clock then owes `modify-complete` whether or not anybody calls again;
//! * every member of it reads back through `DescribeIpamResourceDiscoveries`;
//! * a request the documented contract does not admit is refused with the code naming what was
//!   wrong and NOTHING is changed — which a `DryRun` ("If you have the required permissions,
//!   the error response is DryRunOperation") shares.
//!
//! Each table row is a distinct input along what those generalise over: which member the
//! request carries, how many operating Regions and exclusions it adds and removes, whether a
//! value named is one the discovery already holds or one it does not, and how often a value is
//! named — so the one case a recording happens to contain is one row among many rather than the
//! specification.

use std::time::Duration;

use ec2::state::{
    DRY_RUN_OPERATION, INVALID_IPAM_RESOURCE_DISCOVERY_ID_MALFORMED,
    INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND, INVALID_PARAMETER_COMBINATION,
    INVALID_PARAMETER_VALUE, IPAM_STATE_MODIFY_COMPLETE, IPAM_STATE_MODIFY_IN_PROGRESS,
    MAX_IPAM_ORGANIZATIONAL_UNIT_EXCLUSIONS, MISSING_PARAMETER, RESOURCE_LIMIT_EXCEEDED,
    TRANSITION_DELAY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for, which is therefore the Region each discovery
/// lives in and one of its operating Regions.
const REGION: &str = "us-east-1";

/// The action under test.
const ACTION: &str = "ModifyIpamResourceDiscovery";

/// Three Organizations entity paths, written in the form the member documents: "Build the path
/// for the OU(s) using Amazon Web Services Organizations IDs separated by a `/`"
/// (`AddIpamOrganizationalUnitExclusion$OrganizationsEntityPath`). None of the three covers
/// another, so a set may hold all of them at once.
const OU_PATH_ONE: &str = "o-a1b2c3d4e5/r-f6g7h8i9j0example/ou-ghi0-awsccccc/";
const OU_PATH_TWO: &str = "o-a1b2c3d4e5/r-f6g7h8i9j0example/ou-jkl0-awsddddd/";

/// A path ending in `*`, which "Include all child OUs by ending the path with `/*`" makes the
/// WIDER kind of exclusion: it covers the unit its prefix names and every unit below it.
const OU_PATH_WILDCARD: &str = "o-a1b2c3d4e5/r-f6g7h8i9j0example/ou-mno0-awseeeee/*";

/// A path the wildcard above covers, used to drive the overlap refusal.
const OU_PATH_UNDER_WILDCARD: &str =
    "o-a1b2c3d4e5/r-f6g7h8i9j0example/ou-mno0-awseeeee/ou-pqr0-awsfffff/";

/// A second wildcard path, which no case stores, and a path it covers: the pair a request
/// naming two exclusions that exclude the same organizational unit is built from.
const OU_PATH_SECOND_WILDCARD: &str = "o-a1b2c3d4e5/r-f6g7h8i9j0example/ou-vwx0-awshhhhh/*";
const OU_PATH_UNDER_SECOND_WILDCARD: &str =
    "o-a1b2c3d4e5/r-f6g7h8i9j0example/ou-vwx0-awshhhhh/ou-yz00-awsiiiii/";

/// The emulator the tests drive, as [`super::ec2_query::emulator`] builds it: the router and
/// the engine its store lives in.
fn emulator() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    super::ec2_query::emulator()
}

/// One call of `action` signed for the Region above.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One call of `action` requiring success, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The form fields for an operating-Region list: `OperatingRegion.N.RegionName` for the create,
/// `AddOperatingRegion.N.RegionName` / `RemoveOperatingRegion.N.RegionName` for a modify (the
/// names the members are flattened under on the wire — `AddOperatingRegions` carries
/// `xmlName: AddOperatingRegion`).
fn region_params(prefix: &str, regions: &[&str]) -> Vec<Param> {
    regions
        .iter()
        .enumerate()
        .map(|(index, region)| param(&format!("{prefix}.{}.RegionName", index + 1), region))
        .collect()
}

/// The form fields for an organizational-unit exclusion list:
/// `AddOrganizationalUnitExclusion.N.OrganizationsEntityPath` /
/// `RemoveOrganizationalUnitExclusion.N.OrganizationsEntityPath`.
fn exclusion_params(prefix: &str, paths: &[&str]) -> Vec<Param> {
    paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            param(
                &format!("{prefix}.{}.OrganizationsEntityPath", index + 1),
                path,
            )
        })
        .collect()
}

/// One resource discovery as a response reports it: every member read off the wire, with the
/// nested lists flattened into comparable values.
///
/// Comparing WHOLE records is what makes "and nothing else changed" an assertion rather than a
/// list of members somebody remembered to check.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedDiscovery {
    owner_id: Option<String>,
    id: Option<String>,
    arn: Option<String>,
    region: Option<String>,
    description: Option<String>,
    /// The `regionName`s of `operatingRegionSet`, sorted: the Regions are a SET, so the order
    /// they are reported in is not part of the rule, but how many times each appears is —
    /// sorting rather than collecting into a set is what lets a duplicate fail the comparison.
    operating_regions: Vec<String>,
    is_default: Option<String>,
    state: Option<String>,
    tags: Vec<(String, String)>,
    /// The `organizationsEntityPath`s of `organizationalUnitExclusionSet`, sorted, for the same
    /// reason the Regions are.
    organizational_unit_exclusions: Vec<String>,
}

/// One discovery element, read off the wire.
fn read_discovery(node: roxmltree::Node<'_, '_>) -> ReportedDiscovery {
    let mut operating_regions: Vec<String> = set_items(node, "operatingRegionSet")
        .into_iter()
        .filter_map(|region| child_text(region, "regionName"))
        .collect();
    operating_regions.sort();
    let mut organizational_unit_exclusions: Vec<String> =
        set_items(node, "organizationalUnitExclusionSet")
            .into_iter()
            .filter_map(|exclusion| child_text(exclusion, "organizationsEntityPath"))
            .collect();
    organizational_unit_exclusions.sort();
    ReportedDiscovery {
        owner_id: child_text(node, "ownerId"),
        id: child_text(node, "ipamResourceDiscoveryId"),
        arn: child_text(node, "ipamResourceDiscoveryArn"),
        region: child_text(node, "ipamResourceDiscoveryRegion"),
        description: child_text(node, "description"),
        operating_regions,
        is_default: child_text(node, "isDefault"),
        state: child_text(node, "state"),
        tags: set_items(node, "tagSet")
            .into_iter()
            .map(|tag| {
                (
                    child_text(tag, "key").unwrap_or_default(),
                    child_text(tag, "value").unwrap_or_default(),
                )
            })
            .collect(),
        organizational_unit_exclusions,
    }
}

/// The one discovery a create or a modify response carries.
fn answered(case: &str, body: &str) -> ReportedDiscovery {
    let parsed = document(case, body);
    let node = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "ipamResourceDiscoveryId").is_some())
        .unwrap_or_else(|| {
            panic!("case {case:?}: no discovery (no <ipamResourceDiscoveryId>) in {body}")
        });
    read_discovery(node)
}

/// The one discovery a `DescribeIpamResourceDiscoveries` narrowed to `discovery_id` reports.
async fn described(
    case: &str,
    router: &MultiServiceRouter,
    discovery_id: &str,
) -> ReportedDiscovery {
    let body = ok(
        case,
        router,
        "DescribeIpamResourceDiscoveries",
        &[param("IpamResourceDiscoveryId.1", discovery_id)],
    )
    .await;
    let parsed = document(case, &body);
    let items = set_items(parsed.root_element(), "ipamResourceDiscoverySet");
    assert_eq!(
        items.len(),
        1,
        "case {case:?}: expected exactly one resource discovery for {discovery_id}, got {body}"
    );
    read_discovery(items[0])
}

/// The state `DescribeIpamResourceDiscoveries` reports for `discovery_id` once it is `wanted`:
/// the state is looked at AGAIN in a loop until it has moved or a deadline far past
/// [`TRANSITION_DELAY`] passes, so the wait is for the CONDITION rather than for a span of the
/// clock and a loaded host cannot turn "not yet" into a failure.
async fn described_state(
    case: &str,
    router: &MultiServiceRouter,
    discovery_id: &str,
    wanted: &str,
) -> String {
    let deadline = std::time::Instant::now() + TRANSITION_DELAY * 40;
    loop {
        let state = described(case, router, discovery_id)
            .await
            .state
            .unwrap_or_default();
        if state == wanted || std::time::Instant::now() >= deadline {
            break state;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// One resource discovery created for a case to modify, and the record the create answered.
async fn create_discovery(
    case: &str,
    router: &MultiServiceRouter,
    description: Option<&str>,
    regions: &[&str],
    tags: &[(&str, &str)],
) -> ReportedDiscovery {
    let mut params: Vec<Param> = Vec::new();
    if let Some(description) = description {
        params.push(param("Description", description));
    }
    params.extend(region_params("OperatingRegion", regions));
    if !tags.is_empty() {
        params.push(param(
            "TagSpecification.1.ResourceType",
            ec2::state::RESOURCE_TYPE_IPAM_RESOURCE_DISCOVERY,
        ));
        for (index, (key, value)) in tags.iter().enumerate() {
            params.push(param(
                &format!("TagSpecification.1.Tag.{}.Key", index + 1),
                key,
            ));
            params.push(param(
                &format!("TagSpecification.1.Tag.{}.Value", index + 1),
                value,
            ));
        }
    }
    let body = ok(
        case,
        router,
        "CreateIpamResourceDiscovery",
        &params,
    )
    .await;
    answered(case, &body)
}

/// `values` as the sorted list a reported set is compared against.
fn sorted(values: &[&str]) -> Vec<String> {
    let mut sorted: Vec<String> = values.iter().map(|value| (*value).to_string()).collect();
    sorted.sort();
    sorted
}

// ---------------------------------------------------------------------------
// What the modification applies
// ---------------------------------------------------------------------------

/// One row of the modification table: what the discovery is created with, what a first modify
/// leaves it excluding, what the request under test carries, and what the discovery must then
/// hold.
struct ModifyCase {
    case: &'static str,
    created_description: Option<&'static str>,
    created_regions: &'static [&'static str],
    held_exclusions: &'static [&'static str],
    description: Option<&'static str>,
    add_regions: &'static [&'static str],
    remove_regions: &'static [&'static str],
    add_exclusions: &'static [&'static str],
    remove_exclusions: &'static [&'static str],
    expected_description: Option<&'static str>,
    /// Including the Region the calls are signed for, which the discovery always operates in.
    expected_regions: &'static [&'static str],
    expected_exclusions: &'static [&'static str],
}

/// The rule: `ModifyIpamResourceDiscovery` applies exactly the members the request carries to
/// the stored resource discovery it names — the description it names, the operating Regions and
/// the organizational-unit exclusions it adds and removes, each list read as the SET it is —
/// and leaves every member the discovery's creation derived untouched; the record it answers is
/// the one the describe then reports.
#[tokio::test]
async fn modify_ipam_resource_discovery_applies_what_the_request_carries() {
    let (router, _engine) = emulator();

    let cases = [
        ModifyCase {
            case: "nothing but the id",
            created_description: None,
            created_regions: &[],
            held_exclusions: &[],
            description: None,
            add_regions: &[],
            remove_regions: &[],
            add_exclusions: &[],
            remove_exclusions: &[],
            expected_description: None,
            expected_regions: &[REGION],
            expected_exclusions: &[],
        },
        ModifyCase {
            case: "a description where there was none",
            created_description: None,
            created_regions: &[],
            held_exclusions: &[],
            description: Some("the discovery after the modification"),
            add_regions: &[],
            remove_regions: &[],
            add_exclusions: &[],
            remove_exclusions: &[],
            expected_description: Some("the discovery after the modification"),
            expected_regions: &[REGION],
            expected_exclusions: &[],
        },
        ModifyCase {
            case: "a description replacing the one the create gave",
            created_description: Some("the discovery before the modification"),
            created_regions: &["eu-west-1"],
            held_exclusions: &[],
            description: Some("replaced"),
            add_regions: &[],
            remove_regions: &[],
            add_exclusions: &[],
            remove_exclusions: &[],
            expected_description: Some("replaced"),
            expected_regions: &[REGION, "eu-west-1"],
            expected_exclusions: &[],
        },
        ModifyCase {
            case: "one operating Region added",
            created_description: None,
            created_regions: &["eu-west-1"],
            held_exclusions: &[],
            description: None,
            add_regions: &["ap-south-1"],
            remove_regions: &[],
            add_exclusions: &[],
            remove_exclusions: &[],
            expected_description: None,
            expected_regions: &[REGION, "eu-west-1", "ap-south-1"],
            expected_exclusions: &[],
        },
        ModifyCase {
            case: "an operating Region the discovery already holds added again",
            created_description: None,
            created_regions: &["eu-west-1"],
            held_exclusions: &[],
            description: None,
            add_regions: &["eu-west-1"],
            remove_regions: &[],
            add_exclusions: &[],
            remove_exclusions: &[],
            expected_description: None,
            expected_regions: &[REGION, "eu-west-1"],
            expected_exclusions: &[],
        },
        ModifyCase {
            case: "one operating Region named twice in one add list",
            created_description: None,
            created_regions: &[],
            held_exclusions: &[],
            description: None,
            add_regions: &["eu-north-1", "eu-north-1"],
            remove_regions: &[],
            add_exclusions: &[],
            remove_exclusions: &[],
            expected_description: None,
            expected_regions: &[REGION, "eu-north-1"],
            expected_exclusions: &[],
        },
        ModifyCase {
            case: "one operating Region added and another removed",
            created_description: None,
            created_regions: &["eu-west-1", "ap-south-1"],
            held_exclusions: &[],
            description: None,
            add_regions: &["us-west-2"],
            remove_regions: &["eu-west-1"],
            add_exclusions: &[],
            remove_exclusions: &[],
            expected_description: None,
            expected_regions: &[REGION, "ap-south-1", "us-west-2"],
            expected_exclusions: &[],
        },
        ModifyCase {
            case: "an operating Region removed that the discovery does not hold",
            created_description: None,
            created_regions: &["eu-west-1"],
            held_exclusions: &[],
            description: None,
            add_regions: &[],
            remove_regions: &["ca-central-1"],
            add_exclusions: &[],
            remove_exclusions: &[],
            expected_description: None,
            expected_regions: &[REGION, "eu-west-1"],
            expected_exclusions: &[],
        },
        ModifyCase {
            case: "one organizational unit exclusion added",
            created_description: None,
            created_regions: &[],
            held_exclusions: &[],
            description: None,
            add_regions: &[],
            remove_regions: &[],
            add_exclusions: &[OU_PATH_ONE],
            remove_exclusions: &[],
            expected_description: None,
            expected_regions: &[REGION],
            expected_exclusions: &[OU_PATH_ONE],
        },
        ModifyCase {
            case: "three exclusions added, one of them named twice",
            created_description: None,
            created_regions: &[],
            held_exclusions: &[],
            description: None,
            add_regions: &[],
            remove_regions: &[],
            add_exclusions: &[OU_PATH_ONE, OU_PATH_TWO, OU_PATH_ONE, OU_PATH_WILDCARD],
            remove_exclusions: &[],
            expected_description: None,
            expected_regions: &[REGION],
            expected_exclusions: &[OU_PATH_ONE, OU_PATH_TWO, OU_PATH_WILDCARD],
        },
        ModifyCase {
            case: "one of two held exclusions removed",
            created_description: None,
            created_regions: &[],
            held_exclusions: &[OU_PATH_ONE, OU_PATH_TWO],
            description: None,
            add_regions: &[],
            remove_regions: &[],
            add_exclusions: &[],
            remove_exclusions: &[OU_PATH_ONE],
            expected_description: None,
            expected_regions: &[REGION],
            expected_exclusions: &[OU_PATH_TWO],
        },
        ModifyCase {
            case: "an exclusion removed that the discovery does not exclude",
            created_description: None,
            created_regions: &[],
            held_exclusions: &[OU_PATH_ONE],
            description: None,
            add_regions: &[],
            remove_regions: &[],
            add_exclusions: &[],
            remove_exclusions: &[OU_PATH_TWO],
            expected_description: None,
            expected_regions: &[REGION],
            expected_exclusions: &[OU_PATH_ONE],
        },
        ModifyCase {
            case: "an exclusion removed while another is added",
            created_description: None,
            created_regions: &[],
            held_exclusions: &[OU_PATH_ONE],
            description: None,
            add_regions: &[],
            remove_regions: &[],
            add_exclusions: &[OU_PATH_TWO],
            remove_exclusions: &[OU_PATH_ONE],
            expected_description: None,
            expected_regions: &[REGION],
            expected_exclusions: &[OU_PATH_TWO],
        },
        ModifyCase {
            case: "a description, two Regions and an exclusion in one request",
            created_description: Some("before"),
            created_regions: &["eu-west-1"],
            held_exclusions: &[],
            description: Some("after"),
            add_regions: &["us-west-2", "ap-south-1"],
            remove_regions: &["eu-west-1"],
            add_exclusions: &[OU_PATH_WILDCARD],
            remove_exclusions: &[],
            expected_description: Some("after"),
            expected_regions: &[REGION, "us-west-2", "ap-south-1"],
            expected_exclusions: &[OU_PATH_WILDCARD],
        },
    ];

    for row in &cases {
        let case = row.case;
        let created = create_discovery(
            case,
            &router,
            row.created_description,
            row.created_regions,
            &[("Name", case)],
        )
        .await;
        let discovery_id = created
            .id
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: the created discovery has no id"));

        // The exclusions the discovery is to hold BEFORE the request under test, established
        // through the same operation: nothing else in this service writes them.
        if !row.held_exclusions.is_empty() {
            let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
            params.extend(exclusion_params(
                "AddOrganizationalUnitExclusion",
                row.held_exclusions,
            ));
            ok(case, &router, ACTION, &params).await;
        }

        let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
        if let Some(description) = row.description {
            params.push(param("Description", description));
        }
        params.extend(region_params("AddOperatingRegion", row.add_regions));
        params.extend(region_params("RemoveOperatingRegion", row.remove_regions));
        params.extend(exclusion_params(
            "AddOrganizationalUnitExclusion",
            row.add_exclusions,
        ));
        params.extend(exclusion_params(
            "RemoveOrganizationalUnitExclusion",
            row.remove_exclusions,
        ));
        let body = ok(case, &router, ACTION, &params).await;
        let modified = answered(case, &body);

        // What the request decided.
        assert_eq!(
            modified.description.as_deref(),
            row.expected_description,
            "case {case:?}: expected the description the request named, got {modified:?}"
        );
        assert_eq!(
            modified.operating_regions,
            sorted(row.expected_regions),
            "case {case:?}: expected the Regions held less the removed plus the added, \
             got {modified:?}"
        );
        assert_eq!(
            modified.organizational_unit_exclusions,
            sorted(row.expected_exclusions),
            "case {case:?}: expected the exclusions held less the removed plus the added, \
             got {modified:?}"
        );

        // The non-terminal state the modification leaves behind.
        assert_eq!(
            modified.state.as_deref(),
            Some(IPAM_STATE_MODIFY_IN_PROGRESS),
            "case {case:?}: a caller acting straight after the call sees the transient state, \
             got {modified:?}"
        );

        // What the discovery's own creation derived, untouched.
        assert_eq!(
            (
                modified.id.as_deref(),
                modified.arn.as_deref(),
                modified.owner_id.as_deref(),
                modified.region.as_deref(),
                modified.is_default.as_deref(),
            ),
            (
                created.id.as_deref(),
                created.arn.as_deref(),
                created.owner_id.as_deref(),
                created.region.as_deref(),
                created.is_default.as_deref(),
            ),
            "case {case:?}: expected the members the create derived to be untouched, \
             got {modified:?} from {created:?}"
        );
        assert_eq!(
            modified.tags, created.tags,
            "case {case:?}: expected the discovery's tags to be untouched, got {modified:?}"
        );

        // The round trip: the describe reports the record the modify stored. Only the lifecycle
        // state may differ, because the clock may already have moved it on.
        let mut reported = described(case, &router, &discovery_id).await;
        let settled = reported.state.take();
        let mut stored = modified.clone();
        stored.state = None;
        assert_eq!(
            reported, stored,
            "case {case:?}: expected the describe to report the record the modify stored, \
             got {reported:?}"
        );
        assert!(
            settled.as_deref() == Some(IPAM_STATE_MODIFY_IN_PROGRESS)
                || settled.as_deref() == Some(IPAM_STATE_MODIFY_COMPLETE),
            "case {case:?}: expected the described discovery to be being modified or modified, \
             got {settled:?}"
        );
    }
}

/// The rule: the discovery a `ModifyIpamResourceDiscovery` answers is in the non-terminal
/// `modify-in-progress` state and the clock owes it `modify-complete` whether or not anybody
/// calls again.
#[tokio::test]
async fn a_modified_discovery_completes_on_its_own() {
    let case = "the clock completes the modification";
    let (router, _engine) = emulator();

    let created = create_discovery(case, &router, None, &[], &[]).await;
    let discovery_id = created.id.clone().expect("the discovery has an id");

    let body = ok(
        case,
        &router,
        ACTION,
        &[
            param("IpamResourceDiscoveryId", &discovery_id),
            param("Description", "modified once"),
        ],
    )
    .await;
    let modified = answered(case, &body);
    assert_eq!(
        modified.state.as_deref(),
        Some(IPAM_STATE_MODIFY_IN_PROGRESS),
        "case {case:?}: a caller acting straight after the call sees the transient state, \
         got {modified:?}"
    );

    let settled = described_state(case, &router, &discovery_id, IPAM_STATE_MODIFY_COMPLETE).await;
    assert_eq!(
        settled, IPAM_STATE_MODIFY_COMPLETE,
        "case {case:?}: expected the modification to complete once it is due, got {settled:?}"
    );
}

// ---------------------------------------------------------------------------
// What the modification refuses
// ---------------------------------------------------------------------------

/// The rule: a request the documented contract does not admit is refused with the code naming
/// what was wrong — a malformed id and a well-formed id naming nothing are told apart, a value
/// outside what a member admits earns `InvalidParameterValue`, a member given without the one
/// value it needs `MissingParameter`, two members asking incompatible things of one value
/// `InvalidParameterCombination`, and a permission check `DryRunOperation` — and the stored
/// discovery is left exactly as it was.
#[tokio::test]
async fn modify_ipam_resource_discovery_refuses_what_the_contract_does_not_admit() {
    let (router, _engine) = emulator();

    let case = "the discovery every refusal is aimed at";
    let created = create_discovery(
        case,
        &router,
        Some("untouched by every refusal"),
        &["eu-west-1"],
        &[("Name", "refusals")],
    )
    .await;
    let discovery_id = created.id.clone().expect("the discovery has an id");
    // The exclusion a later row has to overlap with.
    ok(
        case,
        &router,
        ACTION,
        &{
            let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
            params.extend(exclusion_params(
                "AddOrganizationalUnitExclusion",
                &[OU_PATH_WILDCARD],
            ));
            params
        },
    )
    .await;
    let before = described(case, &router, &discovery_id).await;

    // (case, form fields, expected error code, expected HTTP status)
    let cases: Vec<(&str, Vec<Param>, &str, u16)> = vec![
        (
            "a value that is no resource discovery id at all",
            vec![param("IpamResourceDiscoveryId", "not-a-discovery")],
            INVALID_IPAM_RESOURCE_DISCOVERY_ID_MALFORMED,
            400,
        ),
        (
            "an id carrying the prefix of the association resource",
            vec![param(
                "IpamResourceDiscoveryId",
                "ipam-res-disco-assoc-0123456789abcdef0",
            )],
            INVALID_IPAM_RESOURCE_DISCOVERY_ID_MALFORMED,
            400,
        ),
        (
            "a well-formed id this account holds no discovery for",
            vec![param(
                "IpamResourceDiscoveryId",
                "ipam-res-disco-0123456789abcdef0",
            )],
            INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
            400,
        ),
        (
            "an operating Region AWS does not publish",
            {
                let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
                params.extend(region_params("AddOperatingRegion", &["mars-north-1"]));
                params
            },
            INVALID_PARAMETER_VALUE,
            400,
        ),
        (
            "an operating Region entry with no Region name",
            vec![
                param("IpamResourceDiscoveryId", &discovery_id),
                param("AddOperatingRegion.1.RegionName", ""),
            ],
            MISSING_PARAMETER,
            400,
        ),
        (
            "one operating Region both added and removed",
            {
                let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
                params.extend(region_params("AddOperatingRegion", &["us-west-2"]));
                params.extend(region_params("RemoveOperatingRegion", &["us-west-2"]));
                params
            },
            INVALID_PARAMETER_COMBINATION,
            400,
        ),
        (
            "the discovery's own Region removed",
            {
                let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
                params.extend(region_params("RemoveOperatingRegion", &[REGION]));
                params
            },
            INVALID_PARAMETER_VALUE,
            400,
        ),
        (
            "an exclusion entry with no entity path",
            vec![
                param("IpamResourceDiscoveryId", &discovery_id),
                param(
                    "AddOrganizationalUnitExclusion.1.OrganizationsEntityPath",
                    "",
                ),
            ],
            MISSING_PARAMETER,
            400,
        ),
        (
            "an entity path that does not begin with an organization id",
            {
                let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
                params.extend(exclusion_params(
                    "AddOrganizationalUnitExclusion",
                    &["r-f6g7h8i9j0example/ou-ghi0-awsccccc/"],
                ));
                params
            },
            INVALID_PARAMETER_VALUE,
            400,
        ),
        (
            "one exclusion both added and removed",
            {
                let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
                params.extend(exclusion_params(
                    "AddOrganizationalUnitExclusion",
                    &[OU_PATH_ONE],
                ));
                params.extend(exclusion_params(
                    "RemoveOrganizationalUnitExclusion",
                    &[OU_PATH_ONE],
                ));
                params
            },
            INVALID_PARAMETER_COMBINATION,
            400,
        ),
        (
            "two exclusions in one request that exclude the same unit",
            {
                let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
                params.extend(exclusion_params(
                    "AddOrganizationalUnitExclusion",
                    &[OU_PATH_SECOND_WILDCARD, OU_PATH_UNDER_SECOND_WILDCARD],
                ));
                params
            },
            INVALID_PARAMETER_COMBINATION,
            400,
        ),
        (
            "an exclusion that the one the discovery already holds covers",
            {
                let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
                params.extend(exclusion_params(
                    "AddOrganizationalUnitExclusion",
                    &[OU_PATH_UNDER_WILDCARD],
                ));
                params
            },
            INVALID_PARAMETER_COMBINATION,
            400,
        ),
        (
            "a permission check for a request that would have succeeded",
            vec![
                param("IpamResourceDiscoveryId", &discovery_id),
                param("DryRun", "true"),
                param("Description", "never stored"),
            ],
            DRY_RUN_OPERATION,
            412,
        ),
    ];

    for (case, params, expected_code, expected_status) in &cases {
        let (status, body) = invoke(&router, ACTION, params).await;
        assert_eq!(
            status, *expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            *expected_code,
            "case {case:?}: expected the {expected_code} code, got body {body}"
        );
        let mut after = described(case, &router, &discovery_id).await;
        let mut expected = before.clone();
        // The lifecycle state is the clock's, not this request's: a refusal writes nothing, so
        // every other member is compared to what the discovery held before it.
        after.state = None;
        expected.state = None;
        assert_eq!(
            after, expected,
            "case {case:?}: expected the refusal to change nothing, got {after:?}"
        );
    }
}

/// The rule: a discovery whose deletion has been asked for no longer exists for a modification
/// either, so the modify is refused with this resource's `NotFound` code — the reading
/// `DeleteIpamResourceDiscovery` has of either delete state — and nothing is stored.
#[tokio::test]
async fn a_discovery_on_its_way_out_cannot_be_modified() {
    let case = "a discovery whose deletion was asked for";
    let (router, _engine) = emulator();

    let created = create_discovery(case, &router, None, &[], &[]).await;
    let discovery_id = created.id.clone().expect("the discovery has an id");
    ok(
        case,
        &router,
        "DeleteIpamResourceDiscovery",
        &[param("IpamResourceDiscoveryId", &discovery_id)],
    )
    .await;

    let (status, body) = invoke(
        &router,
        ACTION,
        &[
            param("IpamResourceDiscoveryId", &discovery_id),
            param("Description", "never stored"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 for a discovery on its way out, got {status} \
         with body {body}"
    );
    assert_eq!(
        error_code(&body),
        INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
        "case {case:?}: expected the {INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND} code, \
         got body {body}"
    );
    let reported = described(case, &router, &discovery_id).await;
    assert_eq!(
        reported.description, None,
        "case {case:?}: expected the refusal to store nothing, got {reported:?}"
    );
}

/// The rule: a discovery excludes at most as many organizational units as one request may name
/// ("There is a limit on the number of exclusions you can create", with the model's
/// `AddIpamOrganizationalUnitExclusionSet` carrying `length 0..10`), so a request that would
/// take it past that bound is refused and the record keeps exactly the exclusions it held.
#[tokio::test]
async fn the_exclusions_one_discovery_holds_are_bounded() {
    let case = "the exclusion bound";
    let (router, _engine) = emulator();

    let created = create_discovery(case, &router, None, &[], &[]).await;
    let discovery_id = created.id.clone().expect("the discovery has an id");

    // Pairwise non-overlapping paths: none ends in `*`, so no one of them covers another.
    let paths: Vec<String> = (0..=MAX_IPAM_ORGANIZATIONAL_UNIT_EXCLUSIONS)
        .map(|index| format!("o-a1b2c3d4e5/r-f6g7h8i9j0example/ou-bulk{index}-awsbbbbb/"))
        .collect();

    // The bound itself: exactly as many as the limit allows is stored.
    let at_the_bound: Vec<&str> = paths[..MAX_IPAM_ORGANIZATIONAL_UNIT_EXCLUSIONS]
        .iter()
        .map(String::as_str)
        .collect();
    let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
    params.extend(exclusion_params(
        "AddOrganizationalUnitExclusion",
        &at_the_bound,
    ));
    let body = ok(case, &router, ACTION, &params).await;
    let modified = answered(case, &body);
    assert_eq!(
        modified.organizational_unit_exclusions,
        sorted(&at_the_bound),
        "case {case:?}: expected every exclusion up to the bound to be stored, got {modified:?}"
    );

    // One past it: refused, and the record keeps what it held.
    let one_more = paths[MAX_IPAM_ORGANIZATIONAL_UNIT_EXCLUSIONS].clone();
    let mut params = vec![param("IpamResourceDiscoveryId", &discovery_id)];
    params.extend(exclusion_params(
        "AddOrganizationalUnitExclusion",
        &[one_more.as_str()],
    ));
    let (status, body) = invoke(&router, ACTION, &params).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 one exclusion past the bound, got {status} \
         with body {body}"
    );
    assert_eq!(
        error_code(&body),
        RESOURCE_LIMIT_EXCEEDED,
        "case {case:?}: expected the {RESOURCE_LIMIT_EXCEEDED} code, got body {body}"
    );
    let reported = described(case, &router, &discovery_id).await;
    assert_eq!(
        reported.organizational_unit_exclusions,
        sorted(&at_the_bound),
        "case {case:?}: expected the refusal to leave the exclusions as they were, \
         got {reported:?}"
    );
}
