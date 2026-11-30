// SPDX-License-Identifier: CC0-1.0

//! The IAM instance profile of a launch assembled from a LAUNCH TEMPLATE, driven over the wire
//! the service speaks (`ec2Query`, through the crate's shared [`super::ec2_query`] harness) with
//! IAM mounted beside EC2 on one engine, so a profile reference is resolved against the records
//! the service that OWNS instance profiles really holds.
//!
//! The rule under test: a launch that names a launch template runs from that version's launch
//! parameters overlaid with the members the request carries itself — "any additional parameters
//! that you specify for the new instance overwrite the corresponding parameters included in the
//! launch template" (`RunInstancesRequest$LaunchTemplate`) — and the EFFECTIVE launch
//! specification is then read exactly as a spelled-out launch is, whichever side of the overlay
//! each member came from. So `IamInstanceProfile` ("the name or Amazon Resource Name (ARN) of an
//! IAM instance profile", `RunInstancesRequest$IamInstanceProfile`, whose template counterpart is
//! `RequestLaunchTemplateData$IamInstanceProfile`) naming by `Name` a profile the account's IAM
//! records hold none of refuses the whole launch — HTTP 400 `InvalidParameterValue`, in EC2's
//! wording for that parameter — and mints no instance and no reservation, while a name IAM does
//! hold launches and gives every instance the launch mints that profile, reported back under the
//! ARN IAM minted for it.
//!
//! The rows span what the rule generalises over: which SIDE of the overlay the reference came
//! from (template only, request only, both with the request winning), which VERSION of the
//! template the effective specification is read from (a number, `$Latest`, the default), which
//! KEY the template is named by (id, name), which SPELLING the reference takes (`Name`, `Arn`)
//! and the FORM of the name itself (one character, the characters IAM's name type admits, the
//! longest name it admits). No row is the specification.

use std::sync::Arc;

use service_com_amazonaws_ec2_amazonec2 as ec2;
use service_com_amazonaws_ec2_amazonec2::state::ComAmazonawsEc2Amazonec2State as Ec2State;
use service_com_amazonaws_ec2_amazonec2::state::MAX_IAM_INSTANCE_PROFILE_NAME_CHARACTERS;
use service_com_amazonaws_iam_awsidentitymanagementv20100508 as iam;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code, error_message, query_call_as};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call here is signed for: the account's default VPC and its default subnets
/// are seeded for it, so a launch that names no network of its own is placed.
const REGION: &str = "us-east-1";

/// The IAM API version a client sends in an awsQuery body.
const IAM_API_VERSION: &str = "2010-05-08";

/// The access key id the IAM calls below are presented under: the account's own published
/// credential.
const ACCOUNT_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// The AMI every template below names: which image an instance comes from has nothing to do with
/// how its instance profile is read.
const AMI: &str = "ami-0123456789abcdef0";

/// The status EC2 refuses a parameter it cannot use on.
const REFUSAL_STATUS: u16 = 400;

/// The code EC2 refuses a parameter whose value it cannot use with.
const REFUSAL_CODE: &str = "InvalidParameterValue";

/// The emulator the rows drive: EC2 beside IAM on ONE shared engine, as the emulator mounts them.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(ec2::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(iam::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// One `LaunchTemplateData.<member>` form field of a create.
fn data(member: &str, value: &str) -> Param {
    param(&format!("LaunchTemplateData.{member}"), value)
}

/// The text of the first `name` element of a response document.
fn first_element(case: &str, body: &str, name: &str) -> Option<String> {
    document(case, body)
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == name)
        .filter_map(|node| node.text().map(str::to_string))
        .next()
}

/// Create the instance profile `name` in IAM, and answer the ARN IAM minted for it — the ARN an
/// instance that runs as it must report, read from the component that owns the record.
async fn create_instance_profile(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, body) = query_call_as(
        router,
        REGION,
        "iam",
        IAM_API_VERSION,
        ACCOUNT_KEY_ID,
        "CreateInstanceProfile",
        &[("InstanceProfileName", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: IAM must hold the profile {name:?}, got {status} with body {body}"
    );
    first_element(case, &body, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: no instance profile ARN in {body}"))
}

/// Create a launch template named `name` whose first version carries `version_data`, and answer
/// its id.
async fn create_template(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    version_data: &[Param],
) -> String {
    let mut params = vec![param("LaunchTemplateName", name)];
    params.extend_from_slice(version_data);
    let (status, body) = call(router, REGION, "CreateLaunchTemplate", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplate must be served, got {status} with body {body}"
    );
    first_element(case, &body, "launchTemplateId")
        .unwrap_or_else(|| panic!("case {case:?}: no launch template id in {body}"))
}

/// Add a version carrying `version_data` to the template `launch_template_id`.
async fn create_version(
    router: &MultiServiceRouter,
    case: &str,
    launch_template_id: &str,
    version_data: &[Param],
) {
    let mut params = vec![param("LaunchTemplateId", launch_template_id)];
    params.extend_from_slice(version_data);
    let (status, body) = call(router, REGION, "CreateLaunchTemplateVersion", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplateVersion must be served, got {status} with body {body}"
    );
}

/// The one instance an `<instancesSet>` carries, as its id and the ARN of the IAM instance
/// profile it reports (`Instance$IamInstanceProfile`).
fn launched(case: &str, body: &str) -> (String, Option<String>) {
    let parsed = document(case, body);
    let item = parsed
        .descendants()
        .find(|node| {
            node.is_element()
                && node.tag_name().name() == "item"
                && child(*node, "instanceId").is_some()
                && child(*node, "instanceState").is_some()
        })
        .unwrap_or_else(|| panic!("case {case:?}: no launched instance in {body}"));
    (
        child_text(item, "instanceId").unwrap_or_default(),
        child(item, "iamInstanceProfile").and_then(|node| child_text(node, "arn")),
    )
}

/// The instance `instance_id` as `DescribeInstances` reports it: the round trip that shows the
/// profile was recorded over the instance rather than only echoed by the launch.
async fn described(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
) -> (String, Option<String>) {
    let (status, body) = call(
        router,
        REGION,
        "DescribeInstances",
        &[param("InstanceId.1", instance_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: reading {instance_id} back must succeed, got {status} with body {body}"
    );
    launched(case, &body)
}

/// What a row's launch must answer.
enum Expected {
    /// Refused `InvalidParameterValue`, the sentence naming this profile NAME.
    Refused(String),
    /// Served, the instance reporting the profile held under this NAME — `None` for a row whose
    /// effective specification names no profile at all.
    Launched(Option<String>),
}

/// One row: the case, version 1's launch parameters, an optional second version's, the request's
/// own members beside the template reference, whether the template is named by its id, which
/// version the request asks for, and what the launch must answer.
struct Row {
    case: String,
    version_one: Vec<Param>,
    version_two: Option<Vec<Param>>,
    request: Vec<Param>,
    by_id: bool,
    version: Option<&'static str>,
    expected: Expected,
}

/// The sentence EC2's parameter layer gives an `iamInstanceProfile.name` that names no instance
/// profile it can use. Fixed text as EC2 words it; the one variable part is the NAME the request
/// sent.
fn unusable_profile_sentence(name: &str) -> String {
    format!(
        "Value ({name}) for parameter iamInstanceProfile.name is invalid. \
         Invalid IAM Instance Profile name"
    )
}

/// RULE: the effective launch specification of a template-driven launch — the template version's
/// parameters overlaid with the request's own — is read exactly as a spelled-out launch's is, so
/// an `iamInstanceProfile.name` IAM holds no profile under refuses the launch
/// `InvalidParameterValue` and mints nothing, and one IAM holds launches and is reported back.
#[tokio::test]
async fn a_template_driven_launch_reads_its_instance_profile_as_a_spelled_out_launch_does() {
    let (router, engine) = emulator();
    let instances = || engine.state::<Ec2State>().lock().instances.len();
    let reservations = || engine.state::<Ec2State>().lock().reservations.len();

    // The profiles IAM really holds, each with the ARN IAM minted for it. The names differ in
    // length and in which of the characters IAM's `instanceProfileNameType` pattern
    // (`^[\w+=,.@-]+$`, len 1..128) they carry, so no row's answer can be another row's value.
    let held_in_template = create_instance_profile(&router, "setup", "TemplateNodeProfile").await;
    let held_in_request = create_instance_profile(&router, "setup", "request+node=1,.@-_x").await;
    let held_shortest = create_instance_profile(&router, "setup", "n").await;
    let longest_name = "p".repeat(MAX_IAM_INSTANCE_PROFILE_NAME_CHARACTERS);
    let held_longest = create_instance_profile(&router, "setup", &longest_name).await;

    // Names no `CreateInstanceProfile` above was made for: each is well formed, so the only
    // reason to refuse it is that the account's IAM records hold no profile under it.
    let unheld_short = "u";
    let unheld_punctuated = "missing+node=2,.@-_y";
    let unheld_longest = "q".repeat(MAX_IAM_INSTANCE_PROFILE_NAME_CHARACTERS);
    let unheld_plain = "sim2real-asgssh-noprofile";

    let rows: Vec<Row> = vec![
        // The reference comes from the TEMPLATE alone — the shape the issue's replay takes.
        Row {
            case: format!("the template names {unheld_plain:?} and the request names none"),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", unheld_plain),
            ],
            version_two: None,
            request: Vec::new(),
            by_id: false,
            version: Some("1"),
            expected: Expected::Refused(unheld_plain.to_string()),
        },
        Row {
            case: format!("the template names the one-character name {unheld_short:?}"),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", unheld_short),
            ],
            version_two: None,
            request: Vec::new(),
            by_id: true,
            version: None,
            expected: Expected::Refused(unheld_short.to_string()),
        },
        Row {
            case: format!("the template names the punctuated name {unheld_punctuated:?}"),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", unheld_punctuated),
            ],
            version_two: None,
            request: Vec::new(),
            by_id: true,
            version: Some("$Latest"),
            expected: Expected::Refused(unheld_punctuated.to_string()),
        },
        Row {
            case: "the template names the longest name IAM admits".to_string(),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", &unheld_longest),
            ],
            version_two: None,
            request: Vec::new(),
            by_id: true,
            version: Some("1"),
            expected: Expected::Refused(unheld_longest.clone()),
        },
        // Which VERSION the effective specification is read from: the version the request names
        // decides, so a template whose other version is fine does not rescue the launch — and a
        // template whose named version is fine is not refused for the other one.
        Row {
            case: "the named version's unheld profile, the other version's held".to_string(),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", "TemplateNodeProfile"),
            ],
            version_two: Some(vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", unheld_plain),
            ]),
            by_id: true,
            request: Vec::new(),
            version: Some("$Latest"),
            expected: Expected::Refused(unheld_plain.to_string()),
        },
        Row {
            case: "version 1's held profile, the latest version's unheld".to_string(),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", "TemplateNodeProfile"),
            ],
            version_two: Some(vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", unheld_plain),
            ]),
            by_id: true,
            request: Vec::new(),
            version: Some("1"),
            expected: Expected::Launched(Some(held_in_template.clone())),
        },
        // The reference comes from the REQUEST, on a launch that is still template-driven.
        Row {
            case: format!("the request names {unheld_plain:?} and the template names none"),
            version_one: vec![data("ImageId", AMI)],
            version_two: None,
            request: vec![param("IamInstanceProfile.Name", unheld_plain)],
            by_id: true,
            version: None,
            expected: Expected::Refused(unheld_plain.to_string()),
        },
        // BOTH sides name one: the request's member overrides the template's, so the request's
        // name is the one judged — in either direction.
        Row {
            case: "the request's unheld name overrides the template's held one".to_string(),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", "TemplateNodeProfile"),
            ],
            version_two: None,
            request: vec![param("IamInstanceProfile.Name", unheld_punctuated)],
            by_id: true,
            version: None,
            expected: Expected::Refused(unheld_punctuated.to_string()),
        },
        Row {
            case: "the request's held name overrides the template's unheld one".to_string(),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", unheld_plain),
            ],
            version_two: None,
            request: vec![param("IamInstanceProfile.Name", "request+node=1,.@-_x")],
            by_id: true,
            version: None,
            expected: Expected::Launched(Some(held_in_request.clone())),
        },
        // Held names of the forms the refused rows take, so the refusal is about the RECORD and
        // not about the shape of the name.
        Row {
            case: "the template names the one-character profile IAM holds".to_string(),
            version_one: vec![data("ImageId", AMI), data("IamInstanceProfile.Name", "n")],
            version_two: None,
            request: Vec::new(),
            by_id: false,
            version: None,
            expected: Expected::Launched(Some(held_shortest.clone())),
        },
        Row {
            case: "the template names the longest profile IAM holds".to_string(),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Name", &longest_name),
            ],
            version_two: None,
            request: Vec::new(),
            by_id: true,
            version: Some("$Default"),
            expected: Expected::Launched(Some(held_longest.clone())),
        },
        // The other SPELLING of a profile: an ARN names a profile that may live in another
        // account or partition, records this emulator holds none of, so it is carried into the
        // launch rather than judged against IAM's.
        Row {
            case: "the template names the held profile by its ARN".to_string(),
            version_one: vec![
                data("ImageId", AMI),
                data("IamInstanceProfile.Arn", &held_in_template),
            ],
            version_two: None,
            request: Vec::new(),
            by_id: true,
            version: None,
            expected: Expected::Launched(Some(held_in_template.clone())),
        },
        // A template that names no profile at all launches an instance that runs as none.
        Row {
            case: "neither side names a profile".to_string(),
            version_one: vec![data("ImageId", AMI)],
            version_two: None,
            request: Vec::new(),
            by_id: true,
            version: None,
            expected: Expected::Launched(None),
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let case = row.case;
        let template_name = format!("profile-overlay-{index}");
        let launch_template_id =
            create_template(&router, &case, &template_name, &row.version_one).await;
        if let Some(version_two) = row.version_two.as_ref() {
            create_version(&router, &case, &launch_template_id, version_two).await;
        }
        let mut params = vec![param("MinCount", "1"), param("MaxCount", "1")];
        if row.by_id {
            params.push(param("LaunchTemplate.LaunchTemplateId", &launch_template_id));
        } else {
            params.push(param("LaunchTemplate.LaunchTemplateName", &template_name));
        }
        if let Some(version) = row.version {
            params.push(param("LaunchTemplate.Version", version));
        }
        params.extend(row.request);

        let before = (instances(), reservations());
        let (status, body) = call(&router, REGION, "RunInstances", &params).await;
        match row.expected {
            Expected::Refused(name) => {
                assert_eq!(
                    status, REFUSAL_STATUS,
                    "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
                );
                let code = error_code(&body);
                assert_eq!(
                    code, REFUSAL_CODE,
                    "case {case:?}: expected {REFUSAL_CODE}, got {code:?} in {body}"
                );
                let expected = unusable_profile_sentence(&name);
                let answered = error_message(&body);
                assert_eq!(
                    answered, expected,
                    "case {case:?}: expected {expected:?}, got {answered:?}"
                );
                let after = (instances(), reservations());
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused launch must mint no instance and no reservation: \
                     the store held {before:?} and now holds {after:?}"
                );
            }
            Expected::Launched(profile_arn) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected HTTP 200, got {status} with body {body}"
                );
                let (instance_id, reported) = launched(&case, &body);
                assert_eq!(
                    reported, profile_arn,
                    "case {case:?}: expected the launch to report {profile_arn:?} as the \
                     instance's IAM instance profile, got {reported:?} in {body}"
                );
                let (read_back, reported) = described(&router, &case, &instance_id).await;
                assert_eq!(
                    read_back, instance_id,
                    "case {case:?}: DescribeInstances must read {instance_id} back, \
                     got {read_back:?}"
                );
                assert_eq!(
                    reported, profile_arn,
                    "case {case:?}: expected {instance_id} to report {profile_arn:?} on a \
                     describe, got {reported:?}"
                );
                let after = (instances(), reservations());
                assert_eq!(
                    after,
                    (before.0 + 1, before.1 + 1),
                    "case {case:?}: a served launch must mint one instance in one reservation: \
                     the store held {before:?} and now holds {after:?}"
                );
            }
        }
    }
}
