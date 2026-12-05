// SPDX-License-Identifier: CC0-1.0

//! Every place a SPOT FLEET request can say what one pool launches TWICE, and the one
//! refusal the Spot Fleet surface answers it with.
//!
//! The rule under test: a Spot Fleet pool description that names both the instance-type
//! member and the instance-requirements member says what that pool launches twice — "if you
//! specify `InstanceRequirements`, you can't specify `InstanceType`"
//! (`SpotFleetLaunchSpecification$InstanceRequirements`, and the same note on
//! `LaunchTemplateOverrides$InstanceRequirements`) — so the Spot Fleet surface refuses the
//! whole call HTTP 400 `InvalidParameterCombinationException` with the one fixed sentence it
//! words that refusal with, wherever that description sits and whichever Spot Fleet operation
//! read it, and stores nothing.
//!
//! `super::fleet_override_refusal_wording` covers the overrides list of the two fleet CREATE
//! APIs. The rows here are the Spot Fleet surface's other two entry points into the same
//! rule: the `LaunchSpecifications` list of `RequestSpotFleet`, which describes its pools
//! without a launch template at all, and the `LaunchTemplateConfigs` list of
//! `ModifySpotFleetRequest`, which re-points an existing fleet's pools. The sentence is
//! spelled out below rather than read from the service, so a change to it is visible here.
//!
//! The rows differ along what the rule generalises over: which operation read the
//! description, where in its list the offending entry sits, which instance type it names and
//! which requirement members it carries beside it. A row that carries the requirements member
//! ALONE is checked NOT to get this refusal, because it is the PAIR that says the pool twice.

use ec2::state::ComAmazonawsEc2Amazonec2State as Ec2State;
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The ARN of the IAM role a Spot Fleet request grants the fleet.
const FLEET_ROLE: &str = "arn:aws:iam::000000000000:role/aws-ec2-spot-fleet-tagging-role";

/// The error code the Spot Fleet surface answers a pool described twice with.
const SPOT_FLEET_CODE: &str = "InvalidParameterCombinationException";

/// The Spot Fleet surface's sentence for such a pool, every word of it fixed text: the second
/// mention of the instance-type member is the two words "Instance Type", which is not a typo
/// of the member name but the wording this surface answers.
const SPOT_FLEET_SENTENCE: &str = "You can specify either InstanceRequirements or InstanceType, \
     but not both. Remove either InstanceRequirements or Instance Type, and try again.";

/// The instance type the launch template itself carries, and the one every entry that is NOT
/// the offending one names.
const PLAIN_TYPE: &str = "c5.large";

/// One request's form parameters.
type Params = Vec<(String, String)>;

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// An AMI of the published catalog a fresh account already sees, read out of the service's own
/// state: a launch specification and a launch template both have to name an image the account
/// can resolve.
fn image_id() -> String {
    Ec2State::default()
        .images
        .keys()
        .next()
        .cloned()
        .expect("a fresh account must publish at least one image")
}

/// The requirement members a row carries, as `InstanceRequirements.<member>` suffixes.
///
/// Taken from the model's own shape (`smithy_query(query="shape",
/// shape="InstanceRequirements")`, which is what both the launch specification's and the
/// override's member targets): it makes NO member required, so a requirement set naming
/// neither vCPUs nor memory is as much a requirement set as one naming both — and the rule is
/// about the member being GIVEN, not about what it holds.
const VCPU_AND_MEMORY: &[(&str, &str)] = &[("VCpuCount.Min", "2"), ("MemoryMiB.Min", "1024")];
const VCPU_AND_MEMORY_RANGES: &[(&str, &str)] = &[
    ("VCpuCount.Min", "4"),
    ("VCpuCount.Max", "8"),
    ("MemoryMiB.Min", "2048"),
    ("MemoryMiB.Max", "8192"),
];
/// A set naming neither vCPUs nor memory: one enum member of the same shape.
const BARE_METAL_ONLY: &[(&str, &str)] = &[("BareMetal", "excluded")];
/// A set naming an accelerator bound and a storage preference, and no vCPU or memory at all.
const ACCELERATORS_AND_STORAGE: &[(&str, &str)] =
    &[("AcceleratorCount.Max", "0"), ("LocalStorage", "included")];

/// One row of the `RequestSpotFleet` table: how many launch specifications the request
/// carries, the instance type the offending one names, and the requirement members beside it.
struct SpecRow {
    case: &'static str,
    /// How many launch specifications the request carries; the LAST of them carries both
    /// members and every earlier one names only an instance type.
    specifications: usize,
    instance_type: &'static str,
    requirements: &'static [(&'static str, &'static str)],
}

const SPEC_ROWS: &[SpecRow] = &[
    SpecRow {
        case: "the only launch specification carries both members",
        specifications: 1,
        instance_type: "t3.micro",
        requirements: VCPU_AND_MEMORY,
    },
    SpecRow {
        case: "the second launch specification carries both members",
        specifications: 2,
        instance_type: "m6i.large",
        requirements: VCPU_AND_MEMORY_RANGES,
    },
    SpecRow {
        case: "the third launch specification carries both members, requirements naming \
               neither vCPUs nor memory",
        specifications: 3,
        instance_type: "c6g.medium",
        requirements: BARE_METAL_ONLY,
    },
    SpecRow {
        case: "the only launch specification carries both members, requirements naming \
               accelerators and local storage",
        specifications: 1,
        instance_type: "r5.large",
        requirements: ACCELERATORS_AND_STORAGE,
    },
];

/// One row of the `ModifySpotFleetRequest` table: where in the replacement overrides list the
/// offending override sits, the instance type it names, and the requirement members beside it.
struct ModifyRow {
    case: &'static str,
    /// How many overrides the modification carries; the LAST carries both members.
    overrides: usize,
    instance_type: &'static str,
    requirements: &'static [(&'static str, &'static str)],
}

const MODIFY_ROWS: &[ModifyRow] = &[
    ModifyRow {
        case: "the only replacement override carries both members",
        overrides: 1,
        instance_type: "t4g.small",
        requirements: VCPU_AND_MEMORY,
    },
    ModifyRow {
        case: "the second replacement override carries both members, requirements naming \
               neither vCPUs nor memory",
        overrides: 2,
        instance_type: "m5.large",
        requirements: BARE_METAL_ONLY,
    },
];

/// A `SpotFleetRequestConfig.<member>` request parameter.
fn c(member: &str, value: impl Into<String>) -> (String, String) {
    p(&format!("SpotFleetRequestConfig.{member}"), value)
}

/// Everything that makes a `RequestSpotFleet` call valid apart from what it launches.
fn fleet_base() -> Params {
    vec![c("IamFleetRole", FLEET_ROLE), c("TargetCapacity", "1")]
}

/// Create the launch template the launch-template rows launch from, and answer its id.
async fn launch_template(case: &str, router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(
        router,
        REGION,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", name),
            p("LaunchTemplateData.ImageId", image_id()),
            p("LaunchTemplateData.InstanceType", PLAIN_TYPE),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplate must succeed, got {status}: {body}"
    );
    element(&body, "launchTemplateId")
        .unwrap_or_else(|| panic!("case {case:?}: no launchTemplateId in {body}"))
}

/// How much this account holds of everything a Spot Fleet request writes.
fn store_counts(engine: &engine::InMemoryEngine) -> (usize, usize, usize, usize) {
    let state = engine.state::<Ec2State>();
    let store = state.lock();
    (
        store.spot_fleet_requests.len(),
        store.spot_instance_requests.len(),
        store.instances.len(),
        store.fleets.len(),
    )
}

/// The pools a stored fleet places its capacity in and the launch template configurations it
/// reports, which is everything a modification of its launch template configurations changes.
fn stored_pools_and_configs(
    case: &str,
    engine: &engine::InMemoryEngine,
    fleet_id: &str,
) -> (String, String) {
    let state = engine.state::<Ec2State>();
    let store = state.lock();
    let record = store
        .spot_fleet_requests
        .get(fleet_id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds no fleet {fleet_id:?}"));
    (
        format!("{:?}", record.pools),
        format!(
            "{:?}",
            record
                .config()
                .and_then(|config| config.launch_template_configs.clone())
        ),
    )
}

/// Assert `body` is the Spot Fleet surface's double-pool refusal.
fn assert_double_pool_refusal(case: &str, status: u16, body: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status}: {body}"
    );
    let code = error_code(body);
    assert_eq!(
        code, SPOT_FLEET_CODE,
        "case {case:?}: expected the error code {SPOT_FLEET_CODE:?}, got {code:?} in {body}"
    );
    let message = error_message(body);
    assert_eq!(
        message, SPOT_FLEET_SENTENCE,
        "case {case:?}: expected the sentence {SPOT_FLEET_SENTENCE:?}, got {message:?}"
    );
}

#[tokio::test]
async fn a_launch_specification_that_names_its_pool_twice_is_refused_alike() {
    for row in SPEC_ROWS {
        let case = row.case;
        // One emulator per row, so what a row stored (or did not) is read against an account
        // only that row wrote to.
        let (router, engine) = super::ec2_query::emulator();

        let mut params = fleet_base();
        for position in 1..=row.specifications {
            let prefix = format!("LaunchSpecifications.{position}");
            params.push(c(&format!("{prefix}.ImageId"), image_id()));
            params.push(c(
                &format!("{prefix}.InstanceType"),
                if position == row.specifications {
                    row.instance_type
                } else {
                    PLAIN_TYPE
                },
            ));
            if position == row.specifications {
                for (member, value) in row.requirements {
                    params.push(c(
                        &format!("{prefix}.InstanceRequirements.{member}"),
                        *value,
                    ));
                }
            }
        }

        let before = store_counts(&engine);
        let (status, body) = call(&router, REGION, "RequestSpotFleet", &params).await;
        assert_double_pool_refusal(case, status, &body);
        let after = store_counts(&engine);
        assert_eq!(
            after, before,
            "case {case:?}: a refused Spot Fleet request stores nothing, got {after:?}"
        );
    }
}

#[tokio::test]
async fn a_modification_that_names_a_pool_twice_is_refused_and_leaves_the_fleet_alone() {
    for row in MODIFY_ROWS {
        let case = row.case;
        let (router, engine) = super::ec2_query::emulator();
        let template_id = launch_template(case, &router, "double-pool-modify").await;

        // A fleet that launches from the template, with ONE override naming only an instance
        // type — the fleet whose pools the modification below tries to re-point.
        let mut created = fleet_base();
        created.push(c(
            "LaunchTemplateConfigs.1.LaunchTemplateSpecification.LaunchTemplateId",
            template_id.clone(),
        ));
        created.push(c("LaunchTemplateConfigs.1.Overrides.1.InstanceType", PLAIN_TYPE));
        let (status, body) = call(&router, REGION, "RequestSpotFleet", &created).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the fleet the modification runs against must be created, \
             got {status}: {body}"
        );
        let fleet_id = element(&body, "spotFleetRequestId")
            .unwrap_or_else(|| panic!("case {case:?}: no spotFleetRequestId in {body}"));

        let mut params = vec![
            p("SpotFleetRequestId", fleet_id.clone()),
            // `ModifySpotFleetRequest` carries the list under the name the model's
            // `ec2QueryName` gives it (`LaunchTemplateConfig`), which is the name a client
            // sends it under.
            p(
                "LaunchTemplateConfig.1.LaunchTemplateSpecification.LaunchTemplateId",
                template_id.clone(),
            ),
        ];
        for position in 1..=row.overrides {
            let prefix = format!("LaunchTemplateConfig.1.Overrides.{position}");
            params.push(p(
                &format!("{prefix}.InstanceType"),
                if position == row.overrides {
                    row.instance_type
                } else {
                    PLAIN_TYPE
                },
            ));
            if position == row.overrides {
                for (member, value) in row.requirements {
                    params.push(p(
                        &format!("{prefix}.InstanceRequirements.{member}"),
                        *value,
                    ));
                }
            }
        }

        let before = stored_pools_and_configs(case, &engine, &fleet_id);
        let (status, body) = call(&router, REGION, "ModifySpotFleetRequest", &params).await;
        assert_double_pool_refusal(case, status, &body);
        let after = stored_pools_and_configs(case, &engine, &fleet_id);
        assert_eq!(
            after, before,
            "case {case:?}: a refused modification leaves the fleet's pools and launch \
             template configurations alone, got {after:?}"
        );
    }
}

#[tokio::test]
async fn the_requirements_member_alone_is_not_the_double_pool_refusal() {
    // It is the PAIR that says what a pool launches twice, so a description carrying the
    // requirements member and NO instance type is not refused in this class — whatever else
    // this service answers it.
    for (case, requirements) in [
        ("a launch specification with requirements alone", VCPU_AND_MEMORY),
        (
            "a launch specification with requirements alone, naming neither vCPUs nor memory",
            BARE_METAL_ONLY,
        ),
    ] {
        let (router, _engine) = super::ec2_query::emulator();
        let mut params = fleet_base();
        params.push(c("LaunchSpecifications.1.ImageId", image_id()));
        for (member, value) in requirements {
            params.push(c(
                &format!("LaunchSpecifications.1.InstanceRequirements.{member}"),
                *value,
            ));
        }
        let (status, body) = call(&router, REGION, "RequestSpotFleet", &params).await;
        let code = error_code(&body);
        let message = error_message(&body);
        assert!(
            code != SPOT_FLEET_CODE && message != SPOT_FLEET_SENTENCE,
            "case {case:?}: expected anything but the double-pool refusal, got \
             {status} ({code:?}, {message:?})"
        );
    }
}
