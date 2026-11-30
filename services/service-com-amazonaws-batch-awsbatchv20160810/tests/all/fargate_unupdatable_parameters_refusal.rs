// SPDX-License-Identifier: CC0-1.0

//! What `UpdateComputeEnvironment` answers for an Amazon EC2-only parameter named on a FARGATE
//! compute environment — end to end over the wire.
//!
//! RULE under test: `ComputeResource$instanceRole` — "this parameter isn't applicable to jobs
//! that are running on Fargate resources. Don't specify it." — and the same note stands on
//! `allocationStrategy`, `bidPercentage`, `ec2Configuration`, `ec2KeyPair`, `imageId`,
//! `instanceTypes`, `launchTemplate`, `placementGroup` and `tags`, while `type`, `updatePolicy`
//! and `updateToLatestImageVersion` configure the infrastructure update of an environment whose
//! capacity is instances (`smithy_query(query="shape", shape="ComputeResourceUpdate")`;
//! `UpdateComputeEnvironment` models `ClientException` at HTTP 400). So an update that names ANY
//! member of that set on a Fargate compute environment is refused `ClientException` / 400 with
//! ONE wholly fixed sentence — it names the member SET and nothing of the request, so which
//! member was named changes no character of it — the environment is left exactly as it was, and
//! an update that names only a member Fargate does carry is served.
//!
//! The sentence is AWS's own, down to the ESCAPED apostrophe its wire text carries (a backslash
//! and then the apostrophe), which is what a client matching on AWS's refusal text matches.
//!
//! The rows differ along what the rule generalises over: WHICH member of the set the request
//! names (a role, an image, an allocation strategy, a bid percentage, a key pair, the compute
//! type itself, a flag, a tag map — several of which no report of this refusal cites), whether
//! it is named alone or beside a member Fargate does carry, and whether it is a member of
//! `computeResources` or the request's own `updatePolicy`.

use serde_json::{json, Value};

use crate::job_lifecycle::{describe_compute_environment, error_code, error_message, Batch};

/// The refusal AWS Batch answers with, spelled out here rather than imported so a wrong
/// constant in the implementation cannot make this suite pass.
///
/// Wholly fixed text: the sentence, then the EC2-only member set in alphabetical order, and
/// nothing of the request. `can\'t` carries the backslash AWS's own wire text puts before the
/// apostrophe, so the literal below holds a backslash and an apostrophe.
const FARGATE_PARAMETERS_SENTENCE: &str = "The following parameters can\\'t be updated for \
     Fargate compute environment: allocationStrategy, bidPercentage, ec2Configuration, \
     ec2KeyPair, imageId, instanceRole, instanceTypes, launchTemplate, placementGroup, tags, \
     type, updatePolicy, updateToLatestImageVersion.";

/// The error code the model declares for this refusal
/// (`smithy_query(query="operation", operation="UpdateComputeEnvironment")`).
const CLIENT_EXCEPTION: &str = "ClientException";

/// Its `httpError`, from the same source.
const BAD_REQUEST: u16 = 400;

/// The `maxvCpus` every environment here is created with, and the one an accepted update moves
/// it to.
const CREATED_MAX_VCPUS: i64 = 4;
const UPDATED_MAX_VCPUS: i64 = 8;

/// One row: the `computeResources` members the update names, beside the request's own
/// `updatePolicy` when it names one.
struct Row {
    case: &'static str,
    suffix: &'static str,
    /// What the request's `computeResources` carries.
    resources: fn() -> Value,
    /// Whether the request also carries an `updatePolicy`.
    update_policy: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "an instance profile, the member a Fargate environment has no instances for",
        suffix: "instancerole",
        resources: || {
            json!({"instanceRole": format!(
                "arn:aws:iam::{}:instance-profile/bogus",
                engine::EMULATOR_ACCOUNT_ID,
            )})
        },
        update_policy: false,
    },
    Row {
        case: "an AMI, which only an instance boots",
        suffix: "imageid",
        resources: || json!({"imageId": "ami-0123456789abcdef0"}),
        update_policy: false,
    },
    Row {
        case: "an allocation strategy, which only instance types are chosen by",
        suffix: "allocation",
        resources: || json!({"allocationStrategy": "BEST_FIT_PROGRESSIVE"}),
        update_policy: false,
    },
    Row {
        case: "a Spot bid percentage",
        suffix: "bid",
        resources: || json!({"bidPercentage": 50}),
        update_policy: false,
    },
    Row {
        case: "an Amazon EC2 key pair",
        suffix: "keypair",
        resources: || json!({"ec2KeyPair": "a-key-pair"}),
        update_policy: false,
    },
    Row {
        case: "the compute type itself",
        suffix: "type",
        resources: || json!({"type": "EC2"}),
        update_policy: false,
    },
    Row {
        case: "the flag that re-images instances",
        suffix: "latestimage",
        resources: || json!({"updateToLatestImageVersion": true}),
        update_policy: false,
    },
    Row {
        case: "tags for the instances the environment would launch",
        suffix: "tags",
        resources: || json!({"tags": {"team": "batch"}}),
        update_policy: false,
    },
    Row {
        // An EC2-only member BESIDE one Fargate does carry: the refusal is the same sentence
        // and the member Fargate carries is not applied either.
        case: "an EC2-only member beside a member Fargate does carry",
        suffix: "besidemax",
        resources: || json!({"maxvCpus": UPDATED_MAX_VCPUS, "instanceTypes": ["optimal"]}),
        update_policy: false,
    },
    Row {
        // The request's OWN member, not one of `computeResources`: the infrastructure update
        // policy of an environment whose capacity is instances.
        case: "the infrastructure update policy, with no computeResources at all",
        suffix: "updatepolicy",
        resources: || Value::Null,
        update_policy: true,
    },
];

/// Create a MANAGED Fargate compute environment called `ce-fargate-<suffix>` and answer its
/// name.
async fn fargate_environment(batch: &Batch, suffix: &str) -> String {
    let name = format!("ce-fargate-{suffix}");
    batch
        .ok(
            "/v1/createcomputeenvironment",
            json!({
                "computeEnvironmentName": &name,
                "type": "MANAGED",
                "state": "ENABLED",
                "computeResources": {
                    "type": "FARGATE",
                    "maxvCpus": CREATED_MAX_VCPUS,
                    "subnets": ["subnet-1111"],
                    "securityGroupIds": ["sg-1111"],
                },
            }),
        )
        .await;
    name
}

/// RULE: every EC2-only parameter is refused on a Fargate compute environment with AWS's one
/// fixed sentence, and the environment is left as it was.
#[tokio::test]
async fn every_ec2_only_parameter_is_refused_for_a_fargate_environment() {
    let batch = Batch::new();
    for row in ROWS {
        let case = row.case;
        let environment = fargate_environment(&batch, row.suffix).await;
        let mut request = json!({"computeEnvironment": &environment});
        let resources = (row.resources)();
        if !resources.is_null() {
            request["computeResources"] = resources;
        }
        if row.update_policy {
            request["updatePolicy"] = json!({"terminateJobsOnUpdate": false, "jobExecutionTimeoutMinutes": 30});
        }
        let (status, body) = batch.call("/v1/updatecomputeenvironment", request).await;
        assert_eq!(
            status, BAD_REQUEST,
            "case {case}: expected HTTP {BAD_REQUEST}, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            CLIENT_EXCEPTION,
            "case {case}: expected {CLIENT_EXCEPTION}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            FARGATE_PARAMETERS_SENTENCE,
            "case {case}: expected AWS's fixed sentence, got {:?}",
            error_message(&body)
        );

        // Nothing of the refused request was applied: the environment is exactly as created.
        let described = describe_compute_environment(&batch, &environment).await;
        assert_eq!(
            described["computeResources"]["maxvCpus"].as_i64(),
            Some(CREATED_MAX_VCPUS),
            "case {case}: a refused update changes nothing, got {described}"
        );
        assert_eq!(
            described["computeResources"]["type"].as_str(),
            Some("FARGATE"),
            "case {case}: a refused update leaves the compute type, got {described}"
        );
        assert!(
            described["computeResources"]["instanceRole"].is_null()
                && described["computeResources"]["imageId"].is_null(),
            "case {case}: no EC2-only member is left on the environment, got {described}"
        );

        // The CONTROL: the same environment takes an update that names only a member Fargate
        // does carry, so only the EC2-only set is what the refusal above is about.
        let served = batch
            .ok(
                "/v1/updatecomputeenvironment",
                json!({
                    "computeEnvironment": &environment,
                    "computeResources": {"maxvCpus": UPDATED_MAX_VCPUS},
                }),
            )
            .await;
        assert_eq!(
            served["computeEnvironmentName"].as_str(),
            Some(environment.as_str()),
            "case {case}: expected the served update to name the environment, got {served}"
        );
        let updated = describe_compute_environment(&batch, &environment).await;
        assert_eq!(
            updated["computeResources"]["maxvCpus"].as_i64(),
            Some(UPDATED_MAX_VCPUS),
            "case {case}: expected the served update to have been applied, got {updated}"
        );
    }
}
