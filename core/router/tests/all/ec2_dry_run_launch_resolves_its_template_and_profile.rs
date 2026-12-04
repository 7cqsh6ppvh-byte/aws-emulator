// SPDX-License-Identifier: CC0-1.0

//! What a `DryRun` Amazon EC2 launch answers, across the two services a launch's IAM instance
//! profile spans.
//!
//! RULE: a launch runs from the EFFECTIVE launch specification — the launch template version's
//! parameters overlaid with the members the request carries itself, "any additional parameters
//! that you specify for the new instance overwrite the corresponding parameters included in the
//! launch template" (`RunInstancesRequest$LaunchTemplate`) — and that specification is read the
//! same way whichever side of the overlay each member came from. Two halves of the rule are read
//! here, and the `DryRun` flag is what tells them apart:
//!
//! 1. the effective `IamInstanceProfile` names a profile IAM owns, so a `Name` this account's IAM
//!    records hold no profile under names no profile an instance could ever run as and refuses the
//!    whole launch — HTTP 400 `InvalidParameterValue` carrying `Value (<value>) for parameter
//!    iamInstanceProfile.name is invalid. Invalid IAM Instance Profile name` — a probe included,
//!    because the member is read before the flag is answered;
//! 2. a launch whose members are all usable is answered the permitted outcome under the flag —
//!    "checks whether you have the required permissions for the action, without actually making
//!    the request […] If you have the required permissions, the error response is
//!    DryRunOperation" (`RunInstancesRequest$DryRun`), HTTP 412 — and mints nothing at all, while
//!    the IDENTICAL request without the flag launches and gives every instance it mints that
//!    profile.
//!
//! Every row is therefore sent TWICE, as a probe and then for real, and the probe is required to
//! leave the account exactly as it found it: the instances the account holds, and the instances
//! the launch's own marker tag selects, are counted before and after each call.
//!
//! Both halves need the two services on ONE engine — the profile is created through IAM's own
//! `CreateInstanceProfile` and read back through its own `GetInstanceProfile`, so what Amazon EC2
//! resolves is the record IAM persisted rather than a copy — which is why this suite lives beside
//! the router rather than in either service's crate.
//!
//! The rows differ along what the rule generalises over: WHERE the launch's parameters come from
//! (spelled out on the request, read off a template addressed by id, read off one addressed by
//! name), WHICH version the launch reads (a number, `$Latest`, `$Default`, none at all, and
//! `$Default` on a template whose default was moved), WHICH SIDE of the overlay the profile
//! reference came from (the template only, the request overriding the template's, neither), the
//! SPELLING of that reference (`Name`, `Arn`) and HOW MANY instances the launch asks for.
//!
//! Nothing here waits: an association a launch records is reported from the instant it is
//! written, so every read below is made straight after the call that caused it, and no assertion
//! is made about elapsed time.

use std::collections::BTreeMap;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The percent-encoder that builds the form body of a query call and the readers that pull an
// element's text out of the XML answer are the test crate's own, written once in
// `all/query_wire.rs`: a suite that writes its own drifts from the others.
use crate::query_wire::{block_of, element, elements, form_encode, items_of, opt_element};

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

/// EC2's answer to a `DryRun` request that would otherwise have been served, and the status and
/// sentence it carries ("If you have the required permissions, the error response is
/// DryRunOperation", `RunInstancesRequest$DryRun`).
const DRY_RUN_OPERATION: &str = "DryRunOperation";
const DRY_RUN_STATUS: u16 = 412;
const DRY_RUN_MESSAGE: &str = "Request would have succeeded, but DryRun flag is set.";

/// The two tags Amazon EC2 itself puts on an instance launched from a launch template, naming the
/// template and the version the launch read. Written here because they are the SERVICE's own tags
/// rather than a member of any request: a row reads them back to see which version its launch
/// resolved.
const LAUNCH_TEMPLATE_ID_TAG: &str = "aws:ec2launchtemplate:id";
const LAUNCH_TEMPLATE_VERSION_TAG: &str = "aws:ec2launchtemplate:version";

/// The tag key every launch below puts on the instances it mints, so one launch's instances are
/// discoverable through `DescribeInstances`' own `tag:` filter.
const MARKER_KEY: &str = "Run";

/// The marker the launches that spell their own parameters tag their instances with.
const INLINE_MARKER: &str = "sim2real-ec2-dry-run-inline";

/// An instance profile this account holds.
const HELD_PROFILE: &str = "sim2real-ec2-dry-run-held-profile";

/// The role that profile carries.
const HELD_ROLE: &str = "sim2real-ec2-dry-run-held-role";

/// A profile name nothing at all is created under: a launch naming it names no profile its
/// instances could ever run as.
const ABSENT_PROFILE: &str = "sim2real-ec2-dry-run-absent-profile";

/// One request's form parameters.
type Params = Vec<(String, String)>;

/// One `(name, value)` form parameter.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One emulator carrying both services over ONE shared engine, exactly as the production router
/// builds them.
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

/// The `authorization` header a query call carries: this suite signs nothing, and the envelope
/// only reads the credential scope's Region and service.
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
fn form_body(action: &str, version: &str, parameters: &[(String, String)]) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    body
}

/// One IAM call that must be served, as its XML body.
async fn iam_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    parameters: &[(String, String)],
) -> String {
    let (status, body) = query(
        router,
        "iam.amazonaws.com",
        "iam",
        form_body(action, IAM_API_VERSION, parameters),
    )
    .await;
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
    parameters: &[(String, String)],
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
    parameters: &[(String, String)],
) -> String {
    let (status, body) = ec2(router, action, parameters).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon EC2 {action} must be served, got {status}: {body}"
    );
    body
}

/// The error code of a query failure body.
fn error_code(body: &str) -> String {
    opt_element(body, "Code").unwrap_or_else(|| "<no Code>".to_string())
}

/// The error message of a query failure body.
fn error_message(body: &str) -> String {
    opt_element(body, "Message").unwrap_or_else(|| "<no Message>".to_string())
}

/// The sentence EC2's parameter layer gives an `iamInstanceProfile.name` it cannot use: the value
/// the caller sent, the parameter it sent it as, and what is wrong with it.
fn unusable_profile_name_message(value: &str) -> String {
    format!(
        "Value ({value}) for parameter iamInstanceProfile.name is invalid. Invalid IAM Instance \
         Profile name"
    )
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

/// The two members IAM publishes for one instance profile: the ARN it holds the profile under and
/// the unique id it minted for it — the pair an instance running as that profile has to report.
#[derive(Debug, Clone)]
struct Profile {
    /// `InstanceProfile$Arn`, as IAM reports it.
    arn: String,
    /// `InstanceProfile$InstanceProfileId`, as IAM reports it.
    id: String,
}

/// Build one instance profile the way a client builds one — `CreateRole`,
/// `CreateInstanceProfile`, `AddRoleToInstanceProfile` — and answer the two members IAM published
/// for it, read back through IAM's own `GetInstanceProfile`.
async fn create_profile(router: &MultiServiceRouter, name: &str, role: &str) -> Profile {
    let document = trust_policy(EC2_PRINCIPAL);
    iam_ok(
        router,
        name,
        "CreateRole",
        &[p("RoleName", role), p("AssumeRolePolicyDocument", &document)],
    )
    .await;
    let created = iam_ok(
        router,
        name,
        "CreateInstanceProfile",
        &[p("InstanceProfileName", name)],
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
        &[p("InstanceProfileName", name), p("RoleName", role)],
    )
    .await;

    // Round trip: the profile IAM holds carries the role it was given and still reports the very
    // ARN and id the create answered — the pair Amazon EC2 has to report below.
    let read = iam_ok(
        router,
        name,
        "GetInstanceProfile",
        &[p("InstanceProfileName", name)],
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
    profile
}

/// How a launch template version names the instance profile the instances it launches run as.
#[derive(Debug, Clone)]
enum Reference {
    /// Not at all.
    Nothing,
    /// As `IamInstanceProfile.Name`.
    Name(String),
    /// As `IamInstanceProfile.Arn`.
    Arn(String),
}

/// One stored launch template of this suite.
struct Template {
    /// The `LaunchTemplateId` the create minted.
    id: String,
    /// The name it was created under, so a row can address the same template either way.
    name: String,
    /// The value the marker tag its versions put on their instances carries.
    marker: String,
}

/// The `LaunchTemplateData.<member>` fields of one version: the image, the profile reference it
/// names and the marker tag it puts on the instances it launches.
fn template_data(image: &str, reference: &Reference, marker: &str) -> Params {
    let mut fields = vec![p("LaunchTemplateData.ImageId", image)];
    match reference {
        Reference::Nothing => {}
        Reference::Name(name) => {
            fields.push(p("LaunchTemplateData.IamInstanceProfile.Name", name));
        }
        Reference::Arn(arn) => {
            fields.push(p("LaunchTemplateData.IamInstanceProfile.Arn", arn));
        }
    }
    fields.push(p("LaunchTemplateData.TagSpecification.1.ResourceType", "instance"));
    fields.push(p("LaunchTemplateData.TagSpecification.1.Tag.1.Key", MARKER_KEY));
    fields.push(p("LaunchTemplateData.TagSpecification.1.Tag.1.Value", marker));
    fields
}

/// Create one launch template whose versions carry `references` in order, and answer it.
///
/// A launch template is a set of launch PARAMETERS rather than a launch, so a reference that
/// resolves to nothing is accepted here and refused by the launch that reads it: every create
/// below must be served whatever its reference names. Each version is read back through
/// `DescribeLaunchTemplateVersions`, which reports the reference verbatim.
async fn create_template(
    router: &MultiServiceRouter,
    name: &str,
    image: &str,
    references: &[Reference],
) -> Template {
    let marker = format!("sim2real-ec2-dry-run-{name}");
    let mut versions = references.iter().enumerate();
    let (_, first) = versions
        .next()
        .expect("a launch template is created with its first version");
    let mut params = vec![p("LaunchTemplateName", name)];
    params.extend(template_data(image, first, &marker));
    let created = ec2_ok(router, name, "CreateLaunchTemplate", &params).await;
    let template = Template {
        id: element(&created, "launchTemplateId"),
        name: name.to_string(),
        marker,
    };
    for (index, reference) in versions {
        let mut params = vec![p("LaunchTemplateId", &template.id)];
        params.extend(template_data(image, reference, &template.marker));
        let added = ec2_ok(router, name, "CreateLaunchTemplateVersion", &params).await;
        let number = element(&added, "versionNumber");
        assert_eq!(
            number,
            (index + 1).to_string(),
            "case {name:?}: the {}. version must be numbered {}, got {number:?}",
            index + 1,
            index + 1
        );
    }

    // Read every version back: the reference is stored as the create spelled it, unresolved.
    for (index, reference) in references.iter().enumerate() {
        let number = (index + 1).to_string();
        let read = ec2_ok(
            router,
            name,
            "DescribeLaunchTemplateVersions",
            &[
                p("LaunchTemplateId", &template.id),
                p("LaunchTemplateVersion.1", &number),
            ],
        )
        .await;
        let reported = block_of(&read, "iamInstanceProfile")
            .map(|block| (opt_element(block, "arn"), opt_element(block, "name")));
        let expected = match reference {
            Reference::Nothing => None,
            Reference::Name(value) => Some((None, Some(value.clone()))),
            Reference::Arn(value) => Some((Some(value.clone()), None)),
        };
        assert_eq!(
            reported, expected,
            "case {name:?}: version {number} must report the reference it was created with, got \
             {reported:?} in {read}"
        );
    }
    template
}

/// An AMI of the published catalog this account can already see, read off `DescribeImages` rather
/// than written down here: a launch must name an image the account can resolve, so the suite
/// cannot invent an id.
async fn visible_image(router: &MultiServiceRouter) -> String {
    let body = ec2_ok(router, "the published catalog", "DescribeImages", &[]).await;
    element(&body, "imageId")
}

/// Every instance this account holds, as Amazon EC2's own report of them lists their ids.
async fn held_instances(router: &MultiServiceRouter) -> Vec<String> {
    let body = ec2_ok(router, "every instance", "DescribeInstances", &[]).await;
    elements(&body, "instanceId")
}

/// The instances the marker tag `marker` selects, through `DescribeInstances`' own `tag:` filter.
async fn marked_instances(
    router: &MultiServiceRouter,
    case: &str,
    marker: &str,
) -> Vec<String> {
    let body = ec2_ok(
        router,
        case,
        "DescribeInstances",
        &[
            p("Filter.1.Name", &format!("tag:{MARKER_KEY}")),
            p("Filter.1.Value.1", marker),
        ],
    )
    .await;
    elements(&body, "instanceId")
}

/// The `instancesSet` block Amazon EC2 reports for the one instance `instance_id`.
async fn described_instance(router: &MultiServiceRouter, case: &str, instance_id: &str) -> String {
    let body = ec2_ok(
        router,
        case,
        "DescribeInstances",
        &[p("InstanceId.1", instance_id)],
    )
    .await;
    block_of(&body, "instancesSet")
        .unwrap_or_else(|| panic!("case {case:?}: no instancesSet in {body}"))
        .to_string()
}

/// The `IamInstanceProfile` a described instance reports — the ARN and the id, each as the answer
/// carries it — or `None` for an instance that reports no profile at all.
fn reported_profile(described: &str) -> Option<(Option<String>, Option<String>)> {
    let block = block_of(described, "iamInstanceProfile")?;
    Some((opt_element(block, "arn"), opt_element(block, "id")))
}

/// The tags a described instance reports, as the key-to-value map a client reads them as.
fn reported_tags(described: &str) -> BTreeMap<String, String> {
    let Some(tags) = block_of(described, "tagSet") else {
        return BTreeMap::new();
    };
    items_of(tags)
        .into_iter()
        .filter_map(|item| Some((opt_element(item, "key")?, opt_element(item, "value")?)))
        .collect()
}

/// How a launch names the launch template it reads its parameters off.
#[derive(Debug, Clone, Copy)]
enum Addressed {
    /// As `LaunchTemplate.LaunchTemplateId`.
    ById,
    /// As `LaunchTemplate.LaunchTemplateName`.
    ByName,
}

/// What the launch is answered with.
#[derive(Debug, Clone, Copy)]
enum Expected {
    /// Served: every instance runs as the held profile. `Some(version)` is the launch template
    /// version the launch must have resolved.
    RunsAsHeld(Option<i64>),
    /// Served: every instance runs as no profile at all.
    RunsWithoutProfile(Option<i64>),
    /// Refused for this `iamInstanceProfile.name`, probe or not.
    RefusedProfile(&'static str),
}

/// One row: where the launch's parameters come from, which profile reference the effective launch
/// carries, how many instances it asks for, and what it is answered with.
struct Row<'fixtures> {
    case: &'static str,
    /// The template the launch reads, and how it names it; `None` spells the parameters out.
    reads: Option<(&'fixtures Template, Addressed)>,
    /// The `LaunchTemplate.Version` the launch sends, or none at all.
    version: Option<&'static str>,
    /// The launch's OWN `IamInstanceProfile.Name`, overlaying whatever the template names.
    own_profile: Option<&'static str>,
    /// `MinCount`/`MaxCount`.
    count: usize,
    expected: Expected,
}

impl Row<'_> {
    /// The marker tag the instances of this launch carry: the template's own, or the one the
    /// request writes for a launch that spells its parameters out.
    fn marker(&self) -> &str {
        match self.reads {
            Some((template, _)) => template.marker.as_str(),
            None => INLINE_MARKER,
        }
    }

    /// The form parameters of this launch, as a probe or for real.
    fn launch(&self, image: &str, dry_run: bool) -> Params {
        let count = self.count.to_string();
        let mut params = vec![p("MinCount", &count), p("MaxCount", &count)];
        match self.reads {
            Some((template, Addressed::ById)) => {
                params.push(p("LaunchTemplate.LaunchTemplateId", &template.id));
            }
            Some((template, Addressed::ByName)) => {
                params.push(p("LaunchTemplate.LaunchTemplateName", &template.name));
            }
            None => {
                params.push(p("ImageId", image));
                params.push(p("TagSpecification.1.ResourceType", "instance"));
                params.push(p("TagSpecification.1.Tag.1.Key", MARKER_KEY));
                params.push(p("TagSpecification.1.Tag.1.Value", INLINE_MARKER));
            }
        }
        if let Some(version) = self.version {
            params.push(p("LaunchTemplate.Version", version));
        }
        if let Some(name) = self.own_profile {
            params.push(p("IamInstanceProfile.Name", name));
        }
        if dry_run {
            params.push(p("DryRun", "true"));
        }
        params
    }
}

/// RULE: a launch is read from the template version's parameters overlaid with the request's own,
/// so a `DryRun` of it is answered 412 `DryRunOperation` and mints nothing when every member is
/// usable, and is refused `InvalidParameterValue` for an `iamInstanceProfile.name` IAM holds no
/// profile under whether or not the flag is set — while the identical request without the flag
/// launches and gives every instance it mints that profile.
#[tokio::test]
async fn a_dry_run_launch_reads_its_template_and_profile_and_mints_nothing() {
    let router = emulator();
    let image = visible_image(&router).await;
    let held = create_profile(&router, HELD_PROFILE, HELD_ROLE).await;

    // A template whose first version names a profile nothing holds and whose second names the
    // held one, with its DEFAULT version left where a create puts it (the first).
    let moved_later = create_template(
        &router,
        "unresolvable-first",
        &image,
        &[
            Reference::Name(ABSENT_PROFILE.to_string()),
            Reference::Name(HELD_PROFILE.to_string()),
        ],
    )
    .await;
    // The same two versions on a template whose default has been MOVED to the second, so
    // `$Default` and the version a create defaults to are different versions.
    let moved_default = create_template(
        &router,
        "default-moved",
        &image,
        &[
            Reference::Name(ABSENT_PROFILE.to_string()),
            Reference::Name(HELD_PROFILE.to_string()),
        ],
    )
    .await;
    ec2_ok(
        &router,
        "default-moved",
        "ModifyLaunchTemplate",
        &[
            p("LaunchTemplateId", &moved_default.id),
            p("SetDefaultVersion", "2"),
        ],
    )
    .await;
    // A template naming the held profile by ARN, and one naming no profile at all.
    let by_arn = create_template(
        &router,
        "named-by-arn",
        &image,
        &[Reference::Arn(held.arn.clone())],
    )
    .await;
    let profileless = create_template(&router, "no-profile", &image, &[Reference::Nothing]).await;

    let rows = vec![
        Row {
            case: "a launch spelling its own held profile",
            reads: None,
            version: None,
            own_profile: Some(HELD_PROFILE),
            count: 1,
            expected: Expected::RunsAsHeld(None),
        },
        Row {
            case: "a launch spelling a profile nothing holds",
            reads: None,
            version: None,
            own_profile: Some(ABSENT_PROFILE),
            count: 1,
            expected: Expected::RefusedProfile(ABSENT_PROFILE),
        },
        Row {
            case: "version 1 of a template, by id, naming a profile nothing holds",
            reads: Some((&moved_later, Addressed::ById)),
            version: Some("1"),
            own_profile: None,
            count: 1,
            expected: Expected::RefusedProfile(ABSENT_PROFILE),
        },
        Row {
            case: "version 2 of the same template, by id, naming the held profile",
            reads: Some((&moved_later, Addressed::ById)),
            version: Some("2"),
            own_profile: None,
            count: 1,
            expected: Expected::RunsAsHeld(Some(2)),
        },
        Row {
            case: "$Latest of the same template, by name, for two instances",
            reads: Some((&moved_later, Addressed::ByName)),
            version: Some("$Latest"),
            own_profile: None,
            count: 2,
            expected: Expected::RunsAsHeld(Some(2)),
        },
        Row {
            case: "$Default of the same template, by name, which is still its first version",
            reads: Some((&moved_later, Addressed::ByName)),
            version: Some("$Default"),
            own_profile: None,
            count: 1,
            expected: Expected::RefusedProfile(ABSENT_PROFILE),
        },
        Row {
            case: "no version at all, which is the default version",
            reads: Some((&moved_later, Addressed::ById)),
            version: None,
            own_profile: None,
            count: 1,
            expected: Expected::RefusedProfile(ABSENT_PROFILE),
        },
        Row {
            case: "$Default of a template whose default was moved onto its second version",
            reads: Some((&moved_default, Addressed::ById)),
            version: Some("$Default"),
            own_profile: None,
            count: 1,
            expected: Expected::RunsAsHeld(Some(2)),
        },
        Row {
            case: "the launch's own held profile overriding the template's unresolvable one",
            reads: Some((&moved_later, Addressed::ById)),
            version: Some("1"),
            own_profile: Some(HELD_PROFILE),
            count: 1,
            expected: Expected::RunsAsHeld(Some(1)),
        },
        Row {
            case: "the launch's own unresolvable profile overriding the template's held one",
            reads: Some((&moved_later, Addressed::ById)),
            version: Some("2"),
            own_profile: Some(ABSENT_PROFILE),
            count: 1,
            expected: Expected::RefusedProfile(ABSENT_PROFILE),
        },
        Row {
            case: "a template naming the held profile by ARN",
            reads: Some((&by_arn, Addressed::ById)),
            version: Some("1"),
            own_profile: None,
            count: 1,
            expected: Expected::RunsAsHeld(Some(1)),
        },
        Row {
            case: "a template naming no instance profile at all",
            reads: Some((&profileless, Addressed::ByName)),
            version: Some("$Latest"),
            own_profile: None,
            count: 1,
            expected: Expected::RunsWithoutProfile(Some(1)),
        },
    ];

    let mut probed = 0usize;
    for row in &rows {
        let case = row.case;
        let marker = row.marker();
        let held_before = held_instances(&router).await.len();
        let marked_before = marked_instances(&router, case, marker).await.len();

        // The PROBE first: it is answered without making the request, so it must leave the
        // account exactly as it found it whatever it answers.
        let (status, body) = ec2(&router, "RunInstances", &row.launch(&image, true)).await;
        match row.expected {
            Expected::RunsAsHeld(_) | Expected::RunsWithoutProfile(_) => {
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (DRY_RUN_STATUS, DRY_RUN_OPERATION),
                    "case {case:?}: a probe of a launch that would be served must answer \
                     {DRY_RUN_STATUS} {DRY_RUN_OPERATION}, got {status} {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message, DRY_RUN_MESSAGE,
                    "case {case:?}: expected the sentence EC2 words for an authorized probe, got \
                     {message:?}"
                );
                probed += 1;
            }
            Expected::RefusedProfile(value) => {
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (400, INVALID_PARAMETER_VALUE),
                    "case {case:?}: a probe whose profile reference resolves to nothing must be \
                     refused 400 {INVALID_PARAMETER_VALUE}, got {status} {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message,
                    unusable_profile_name_message(value),
                    "case {case:?}: expected the sentence naming the value the launch carried, \
                     got {message:?}"
                );
            }
        }
        let held_after_probe = held_instances(&router).await.len();
        let marked_after_probe = marked_instances(&router, case, marker).await.len();
        assert_eq!(
            (held_after_probe, marked_after_probe),
            (held_before, marked_before),
            "case {case:?}: a probe must mint nothing, so the account must still hold \
             {held_before} instance(s) and {marked_before} under the marker {marker:?}, got \
             {held_after_probe} and {marked_after_probe}"
        );

        // Then the IDENTICAL request without the flag.
        let (status, body) = ec2(&router, "RunInstances", &row.launch(&image, false)).await;
        let minted = match row.expected {
            Expected::RunsAsHeld(version) | Expected::RunsWithoutProfile(version) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the launch itself must be served, got {status}: {body}"
                );
                let instances = elements(&body, "instanceId");
                assert_eq!(
                    instances.len(),
                    row.count,
                    "case {case:?}: expected {} instance(s) in the reservation, got {:?}",
                    row.count,
                    instances
                );
                let expected_profile = match row.expected {
                    Expected::RunsAsHeld(_) => {
                        Some((Some(held.arn.clone()), Some(held.id.clone())))
                    }
                    _ => None,
                };
                for instance_id in &instances {
                    let described = described_instance(&router, case, instance_id).await;
                    let reported = reported_profile(&described);
                    assert_eq!(
                        reported, expected_profile,
                        "case {case:?}: instance {instance_id} must report the profile IAM holds, \
                         got {reported:?}"
                    );
                    let tags = reported_tags(&described);
                    assert_eq!(
                        tags.get(MARKER_KEY).map(String::as_str),
                        Some(marker),
                        "case {case:?}: instance {instance_id} must carry the launch's marker \
                         tag, got {tags:?}"
                    );
                    // A launch that READ a template is tagged by Amazon EC2 with the template and
                    // the version it read, which is what says which version the launch resolved.
                    let resolved = (
                        tags.get(LAUNCH_TEMPLATE_ID_TAG).map(String::as_str),
                        tags.get(LAUNCH_TEMPLATE_VERSION_TAG).map(String::as_str),
                    );
                    let expected_resolution = match (row.reads, version) {
                        (Some((template, _)), Some(number)) => {
                            (Some(template.id.as_str()), Some(number))
                        }
                        _ => (None, None),
                    };
                    let expected_number = expected_resolution.1.map(|number| number.to_string());
                    assert_eq!(
                        resolved,
                        (expected_resolution.0, expected_number.as_deref()),
                        "case {case:?}: instance {instance_id} must be tagged with the template \
                         and version its launch resolved, got {tags:?}"
                    );
                }
                instances.len()
            }
            Expected::RefusedProfile(value) => {
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (400, INVALID_PARAMETER_VALUE),
                    "case {case:?}: the launch must be refused 400 {INVALID_PARAMETER_VALUE}, got \
                     {status} {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message,
                    unusable_profile_name_message(value),
                    "case {case:?}: expected the sentence naming the value the launch carried, \
                     got {message:?}"
                );
                0
            }
        };

        let held_after = held_instances(&router).await.len();
        let marked_after = marked_instances(&router, case, marker).await.len();
        assert_eq!(
            (held_after, marked_after),
            (held_before + minted, marked_before + minted),
            "case {case:?}: expected {} instance(s) held and {} under the marker {marker:?} after \
             the launch, got {held_after} and {marked_after}",
            held_before + minted,
            marked_before + minted
        );
    }

    assert_eq!(
        probed, 7,
        "the rows must include every launch a probe of which is answered the permitted outcome, \
         got {probed}"
    );
}
