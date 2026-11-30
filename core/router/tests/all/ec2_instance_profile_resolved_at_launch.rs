// SPDX-License-Identifier: CC0-1.0

//! The IAM instance profile an Amazon EC2 launch names, across the two services it spans.
//!
//! RULE: the instance profile a launch names is a resource IAM owns, so Amazon EC2 resolves
//! the reference against this account's IAM records when the LAUNCH is made — whether the
//! launch spells the reference itself or reads it off a launch template, a launch template
//! being a set of launch parameters rather than a launch. Two halves follow from that one
//! reading:
//!
//! 1. a reference IAM answers for gives every instance of the launch that profile, and
//!    `DescribeInstances` reports it as `Instance$IamInstanceProfile` with BOTH members the
//!    `IamInstanceProfile` structure publishes — "the Amazon Resource Name (ARN) of the
//!    instance profile" (`$Arn`) and "the ID of the instance profile" (`$Id`), which is the
//!    unique id IAM minted and `iam:GetInstanceProfile` reports, no EC2 call minting one. The
//!    id is the profile's stable identity, so a client joining the instance view to the IAM
//!    view keys on it;
//! 2. an `iamInstanceProfile.name` IAM holds no profile under names no profile an instance
//!    could ever run as, so the launch is refused HTTP 400 `InvalidParameterValue` carrying
//!    `Value (<value>) for parameter iamInstanceProfile.name is invalid. Invalid IAM Instance
//!    Profile name`, and NO instance is created.
//!
//! Both halves need TWO services on one engine — the profile is created through IAM's own
//! `CreateInstanceProfile` and read back through its own `GetInstanceProfile`, so what Amazon
//! EC2 resolves and reports is the record IAM persisted rather than a copy — which is why
//! this suite lives beside the router rather than in either service's crate.
//!
//! The rows differ along what the rule generalises over: HOW the launch names the profile
//! (`IamInstanceProfile.Name`, `IamInstanceProfile.Arn`, a launch template's own
//! `LaunchTemplateData.IamInstanceProfile.Name`, nothing at all), and WHETHER the account
//! holds anything of that name (a profile under the default path, the same profile in another
//! case, a profile created under a path, a name nothing was created under, a name IAM holds a
//! ROLE under, a name that is a prefix of a held one, a value no profile name may carry).
//!
//! Nothing here waits: the association a launch records is reported from the instant it is
//! written, so every read below is made straight after the call that caused it and no
//! assertion is made about elapsed time.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The percent-encoder that builds the form body of a query call and the readers that pull an
// element's text out of the XML answer are the test crate's own, written once in
// `all/query_wire.rs`: a suite that writes its own drifts from the others.
use crate::query_wire::{block_of, element, form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The IAM API version a client sends in an awsQuery body.
const IAM_API_VERSION: &str = "2010-05-08";

/// The service principal a role has to admit for Amazon EC2 to act as it on an instance's
/// behalf, so the profile carrying it is one an instance may run as.
const EC2_PRINCIPAL: &str = "ec2.amazonaws.com";

/// EC2's documented code for a parameter whose VALUE it cannot use.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// IAM's unique-id prefix for an instance profile, under its "unique ID prefixes": the id a
/// profile's `InstanceProfileId` carries, and therefore the id Amazon EC2 has to report.
const INSTANCE_PROFILE_ID_PREFIX: &str = "AIPA";

/// An instance profile this account holds under the default path.
const HELD: &str = "sim2real-ec2-iam-held-profile";

/// An instance profile this account holds under a PATH, whose ARN therefore carries that
/// path: the ARN a report has to come from IAM's record to get right.
const PATHED: &str = "sim2real-ec2-iam-pathed-profile";

/// The path [`PATHED`] is created under.
const PROFILE_PATH: &str = "/service-role/";

/// A name this account holds an IAM ROLE under and no instance profile: a launch names the
/// profile, not the role, so this names nothing it can use.
const ROLE_ONLY: &str = "sim2real-ec2-iam-role-without-profile";

/// A name nothing at all is created under.
const ABSENT: &str = "sim2real-ec2-iam-absent-profile";

/// One emulator carrying both services over ONE shared engine, exactly as the production
/// router builds them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine,
    ));
    router
}

/// The `authorization` header a query call carries: this suite signs nothing, and the
/// envelope only reads the credential scope's Region and service.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One query call to `host`, answered with the HTTP status and the XML body.
async fn query(
    router: &MultiServiceRouter,
    host: &str,
    service: &str,
    body: String,
) -> (u16, String) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    (status, text)
}

/// The form body of one query call: the action, the version and `parameters`.
fn form_body(action: &str, version: &str, parameters: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    body
}

/// One IAM call, answered with the HTTP status and the XML body.
async fn iam(
    router: &MultiServiceRouter,
    action: &str,
    parameters: &[(&str, &str)],
) -> (u16, String) {
    query(
        router,
        "iam.amazonaws.com",
        "iam",
        form_body(action, IAM_API_VERSION, parameters),
    )
    .await
}

/// One IAM call that must be served, as its XML body.
async fn iam_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let (status, body) = iam(router, action, parameters).await;
    assert_eq!(
        status, 200,
        "case {case:?}: IAM {action} must be served, got {status}: {body}"
    );
    body
}

/// One Amazon EC2 call, answered with the HTTP status and the XML body.
async fn ec2(
    router: &MultiServiceRouter,
    action: &str,
    parameters: &[(&str, &str)],
) -> (u16, String) {
    query(
        router,
        &format!("ec2.{REGION}.amazonaws.com"),
        "ec2",
        form_body(action, EC2_API_VERSION, parameters),
    )
    .await
}

/// One Amazon EC2 call that must be served, as its XML body.
async fn ec2_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let (status, body) = ec2(router, action, parameters).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon EC2 {action} must be served, got {status}: {body}"
    );
    body
}

/// The error code of an ec2Query failure body.
fn error_code(body: &str) -> String {
    opt_element(body, "Code").unwrap_or_else(|| "<no Code>".to_string())
}

/// The error message of an ec2Query failure body.
fn error_message(body: &str) -> String {
    opt_element(body, "Message").unwrap_or_else(|| "<no Message>".to_string())
}

/// A trust policy admitting `principal` and nothing else.
fn trust_policy(principal: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": principal },
            "Action": "sts:AssumeRole"
        }]
    })
    .to_string()
}

/// The two members IAM publishes for one instance profile: the ARN it holds the profile under
/// and the unique id it minted for it.
#[derive(Debug, Clone)]
struct Profile {
    /// `InstanceProfile$Arn`, as IAM reports it.
    arn: String,
    /// `InstanceProfile$InstanceProfileId`, as IAM reports it.
    id: String,
}

/// Build one instance profile the way a client builds one — `CreateRole`,
/// `CreateInstanceProfile`, `AddRoleToInstanceProfile` — and answer the two members IAM
/// published for it, read back through IAM's own `GetInstanceProfile`.
async fn create_profile(
    router: &MultiServiceRouter,
    name: &str,
    path: &str,
    role: &str,
) -> Profile {
    let document = trust_policy(EC2_PRINCIPAL);
    iam_ok(
        router,
        name,
        "CreateRole",
        &[("RoleName", role), ("AssumeRolePolicyDocument", &document)],
    )
    .await;
    // Read the profile's own ARN and id off the CREATE, whose answer carries no role at all,
    // so neither is read out of a role's block by accident.
    let created = iam_ok(
        router,
        name,
        "CreateInstanceProfile",
        &[("InstanceProfileName", name), ("Path", path)],
    )
    .await;
    let profile = Profile {
        arn: element(&created, "Arn"),
        id: element(&created, "InstanceProfileId"),
    };
    iam_ok(
        router,
        name,
        "AddRoleToInstanceProfile",
        &[("InstanceProfileName", name), ("RoleName", role)],
    )
    .await;

    // Round trip: the profile IAM holds carries the role it was given and still reports the
    // very ARN and id the create answered — the pair Amazon EC2 has to report below.
    let read = iam_ok(
        router,
        name,
        "GetInstanceProfile",
        &[("InstanceProfileName", name)],
    )
    .await;
    for expected in [
        format!("<RoleName>{role}</RoleName>"),
        format!("<Arn>{}</Arn>", profile.arn),
        format!("<InstanceProfileId>{}</InstanceProfileId>", profile.id),
    ] {
        assert!(
            read.contains(&expected),
            "case {name:?}: GetInstanceProfile must report {expected:?}, got {read}"
        );
    }
    assert!(
        profile.id.starts_with(INSTANCE_PROFILE_ID_PREFIX),
        "case {name:?}: expected an instance-profile id starting {INSTANCE_PROFILE_ID_PREFIX}, \
         got {:?}",
        profile.id
    );
    assert!(
        profile.arn.ends_with(&format!("instance-profile{path}{name}")),
        "case {name:?}: expected an ARN naming the profile under {path:?}, got {:?}",
        profile.arn
    );
    profile
}

/// An AMI of the published catalog this account can already see, read off `DescribeImages`
/// rather than written down here: a launch must name an image the account can resolve, so the
/// suite cannot invent an id.
async fn visible_image(router: &MultiServiceRouter) -> String {
    let body = ec2_ok(router, "the published catalog", "DescribeImages", &[]).await;
    element(&body, "imageId")
}

/// How many instances this account holds, read through Amazon EC2's own report of them.
async fn instance_count(router: &MultiServiceRouter) -> usize {
    let body = ec2_ok(router, "every instance", "DescribeInstances", &[]).await;
    body.matches("<instanceId>").count()
}

/// The `IamInstanceProfile` Amazon EC2 reports for `instance_id` — the ARN and the id, each
/// as the answer carries it — or `None` when the instance reports no profile at all.
async fn reported_profile(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
) -> Option<(Option<String>, Option<String>)> {
    let described = ec2_ok(
        router,
        case,
        "DescribeInstances",
        &[("InstanceId.1", instance_id)],
    )
    .await;
    let block = block_of(&described, "iamInstanceProfile")?;
    Some((opt_element(block, "arn"), opt_element(block, "id")))
}

/// How a launch names the instance profile its instances run as.
#[derive(Debug, Clone, Copy)]
enum Named {
    /// On the launch itself, as `IamInstanceProfile.Name`.
    Name,
    /// On the launch itself, as `IamInstanceProfile.Arn`.
    Arn,
    /// On a launch TEMPLATE, as `LaunchTemplateData.IamInstanceProfile.Name`, which the
    /// launch reads its parameters off.
    TemplateName,
    /// Not at all.
    Nothing,
}

/// What the launch is answered with.
#[derive(Debug, Clone)]
enum Expected {
    /// Served: the instance runs as this profile and reports both of its members.
    Runs(Profile),
    /// Served: the instance runs as no profile, and reports none.
    NoProfile,
    /// Refused for the `iamInstanceProfile.name` it carried.
    Refused,
}

/// One row: how a launch names a profile, which value it names, and what it is answered with.
struct Row {
    case: &'static str,
    named: Named,
    /// The value written on the member [`Row::named`] selects.
    reference: String,
    expected: Expected,
}

/// RULE: a launch's instance-profile reference is resolved against this account's IAM records
/// at LAUNCH time, however the launch spells it; a reference IAM answers for is reported back
/// with both of the profile's members, and one it holds nothing for refuses the launch and
/// creates no instance.
#[tokio::test]
async fn a_launch_resolves_its_instance_profile_against_iam_and_reports_both_members() {
    let router = emulator();
    let image = visible_image(&router).await;

    let held = create_profile(&router, HELD, "/", "sim2real-ec2-iam-held-role").await;
    let pathed =
        create_profile(&router, PATHED, PROFILE_PATH, "sim2real-ec2-iam-pathed-role").await;
    // A name IAM holds a ROLE under and no instance profile at all.
    let document = trust_policy(EC2_PRINCIPAL);
    iam_ok(
        &router,
        ROLE_ONLY,
        "CreateRole",
        &[
            ("RoleName", ROLE_ONLY),
            ("AssumeRolePolicyDocument", &document),
        ],
    )
    .await;

    // A name that is a strict PREFIX of a held profile's name: the lookup is by the whole
    // name, so this names nothing.
    let prefix_of_held = HELD[..HELD.len() - 4].to_string();
    assert!(
        prefix_of_held != HELD && HELD.starts_with(&prefix_of_held),
        "the prefix row must name a strict prefix of {HELD:?}, got {prefix_of_held:?}"
    );

    let rows = vec![
        Row {
            case: "a profile IAM holds, named on the launch",
            named: Named::Name,
            reference: HELD.to_string(),
            expected: Expected::Runs(held.clone()),
        },
        Row {
            case: "the same profile named by the launch template the launch reads",
            named: Named::TemplateName,
            reference: HELD.to_string(),
            expected: Expected::Runs(held.clone()),
        },
        Row {
            // IAM entity names "are not distinguished by case", so this names the same
            // profile — and the report is IAM's record rather than the request's spelling.
            case: "the same profile in another case",
            named: Named::Name,
            reference: HELD.to_uppercase(),
            expected: Expected::Runs(held.clone()),
        },
        Row {
            // The ARN is IAM's own, so a profile held under a PATH reports the ARN that path
            // gives it rather than one built from the default path.
            case: "a profile IAM holds under a path, by name",
            named: Named::Name,
            reference: PATHED.to_string(),
            expected: Expected::Runs(pathed.clone()),
        },
        Row {
            case: "a profile IAM holds, named by ARN",
            named: Named::Arn,
            reference: held.arn.clone(),
            expected: Expected::Runs(held.clone()),
        },
        Row {
            case: "a launch naming no instance profile at all",
            named: Named::Nothing,
            reference: String::new(),
            expected: Expected::NoProfile,
        },
        Row {
            case: "a name nothing was created under, named on the launch",
            named: Named::Name,
            reference: ABSENT.to_string(),
            expected: Expected::Refused,
        },
        Row {
            case: "the same absent name held by the launch template the launch reads",
            named: Named::TemplateName,
            reference: ABSENT.to_string(),
            expected: Expected::Refused,
        },
        Row {
            case: "a name IAM holds a role under but no instance profile",
            named: Named::Name,
            reference: ROLE_ONLY.to_string(),
            expected: Expected::Refused,
        },
        Row {
            case: "a name that is a prefix of a held profile's name",
            named: Named::Name,
            reference: prefix_of_held,
            expected: Expected::Refused,
        },
        Row {
            // A profile NAME is the last segment of its ARN, so `/` — what separates that
            // segment from the path — is a byte no name may carry: the value names no profile
            // IAM could ever hold one under.
            case: "a value carrying the path separator no profile name may",
            named: Named::Name,
            reference: format!("/{HELD}"),
            expected: Expected::Refused,
        },
    ];

    let mut served = 0usize;
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let before = instance_count(&router).await;
        let mut parameters: Vec<(&str, &str)> = vec![("MinCount", "1"), ("MaxCount", "1")];
        // A template-driven launch reads EVERY launch parameter off its template, the image
        // included, so the two spellings differ in nothing but where the parameters live.
        let template_id = match row.named {
            Named::TemplateName => {
                let template_name = format!("sim2real-ec2-iam-template-{index}");
                // A launch template is a set of launch PARAMETERS, so a reference that
                // resolves to nothing is stored here and refused by the launch that uses it:
                // this create is served whatever the reference names.
                let created = ec2_ok(
                    &router,
                    case,
                    "CreateLaunchTemplate",
                    &[
                        ("LaunchTemplateName", &template_name),
                        ("LaunchTemplateData.ImageId", &image),
                        ("LaunchTemplateData.IamInstanceProfile.Name", &row.reference),
                    ],
                )
                .await;
                Some(element(&created, "launchTemplateId"))
            }
            _ => None,
        };
        match (row.named, template_id.as_deref()) {
            (Named::Name, _) => {
                parameters.push(("ImageId", &image));
                parameters.push(("IamInstanceProfile.Name", &row.reference));
            }
            (Named::Arn, _) => {
                parameters.push(("ImageId", &image));
                parameters.push(("IamInstanceProfile.Arn", &row.reference));
            }
            (Named::Nothing, _) => parameters.push(("ImageId", &image)),
            (Named::TemplateName, Some(id)) => {
                parameters.push(("LaunchTemplate.LaunchTemplateId", id));
                parameters.push(("LaunchTemplate.Version", "1"));
            }
            (Named::TemplateName, None) => {
                panic!("case {case:?}: a template-driven row must have created its template")
            }
        }
        let (status, body) = ec2(&router, "RunInstances", &parameters).await;

        match &row.expected {
            Expected::Runs(profile) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: RunInstances must be served, got {status}: {body}"
                );
                let instance_id = element(&body, "instanceId");
                let reported = reported_profile(&router, case, &instance_id).await;
                assert_eq!(
                    reported,
                    Some((Some(profile.arn.clone()), Some(profile.id.clone()))),
                    "case {case:?}: the instance must report the profile's ARN and id as IAM \
                     holds them, got {reported:?}"
                );
                served += 1;
            }
            Expected::NoProfile => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: RunInstances must be served, got {status}: {body}"
                );
                let instance_id = element(&body, "instanceId");
                let reported = reported_profile(&router, case, &instance_id).await;
                assert_eq!(
                    reported, None,
                    "case {case:?}: an instance running as no profile must report none, got \
                     {reported:?}"
                );
                served += 1;
            }
            Expected::Refused => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: RunInstances must be refused, got {status}: {body}"
                );
                let code = error_code(&body);
                assert_eq!(
                    code, INVALID_PARAMETER_VALUE,
                    "case {case:?}: expected the code {INVALID_PARAMETER_VALUE:?}, got {code:?} \
                     in {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message,
                    format!(
                        "Value ({}) for parameter iamInstanceProfile.name is invalid. Invalid \
                         IAM Instance Profile name",
                        row.reference
                    ),
                    "case {case:?}: expected the sentence naming the value the request sent, \
                     got {message:?}"
                );
            }
        }

        let after = instance_count(&router).await;
        let expected = before + usize::from(!matches!(row.expected, Expected::Refused));
        assert_eq!(
            after, expected,
            "case {case:?}: expected {expected} instance(s) held after the launch, got {after}"
        );
    }
    assert_eq!(
        served, 6,
        "the rows must include every launch a resolvable reference serves, got {served}"
    );
}
