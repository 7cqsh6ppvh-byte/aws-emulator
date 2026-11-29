// SPDX-License-Identifier: CC0-1.0

//! WHAT AN `ImageId` OF THE `resolve:ssm:` FORM RESOLVES TO, asserted on BOTH paths that
//! report it: the launch that runs from it, and the describe that is asked to resolve it.
//!
//! The RULE pinned here: **a `resolve:ssm:` `ImageId` is a REFERENCE to a Systems Manager
//! parameter — "the Systems Manager parameter will resolve to an AMI ID on launch"
//! (`RequestLaunchTemplateData$ImageId`) — so wherever Amazon EC2 reports the AMI such a
//! reference resolves to, the id reported is the value Parameter Store holds for that
//! reference AT THAT INSTANT: the AMI an instance launched from the version runs and reports
//! as its own `Instance$ImageId` ("the ID of the AMI used to launch the instance"), and the
//! `imageId` `DescribeLaunchTemplateVersions` reports when `ResolveAlias` asks for it ("if
//! true, and if a Systems Manager parameter is specified for `ImageId`, the AMI ID is
//! displayed in the response for `imageId`"). The two paths read one Parameter Store, so they
//! can never report different AMIs for one stored reference; a parameter the account's own
//! client created resolves, one it deleted stops resolving, and a reference that store
//! produces no value for leaves the stored reference in place for the describe to report and
//! refuses the launch.**
//!
//! Two crates have to agree for the rule to hold — Amazon EC2 stores the reference and
//! resolves it, Systems Manager owns the parameter it names and the version its selector
//! selects — so the suite lives here rather than in either of them.
//! `launch_template_ssm_parameter_image.rs` owns the LAUNCH path's own rows; this suite owns
//! the agreement of the resolved describe with that launch, over the same forms.
//!
//! The rows differ along exactly what the rule generalises over: WHICH documented form the
//! reference takes (a parameter name, that name with a `:<version>` or a `:<label>` selector,
//! the parameter ARN, and that ARN with each selector), WHICH version of the parameter the
//! selector selects (the latest, an older one holding a DIFFERENT AMI), and — for the
//! unresolved rows — WHY Parameter Store produces no value for it. Every AMI id asserted is
//! one `ec2:DescribeImages` reports for this account, and every parameter version is one
//! `ssm:PutParameter` allocated.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The Region every request below is signed for, and the Region the parameter ARNs name.
const REGION: &str = "us-east-1";

/// The account every generated emulator presents, which a parameter ARN of this account names.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The prefix an `ImageId` carries when it names a Systems Manager parameter instead of an AMI
/// — written out here as the member documents it, so a wrong constant in either implementation
/// cannot make this suite pass.
const ALIAS_PREFIX: &str = "resolve:ssm:";

/// The class and the FIXED text Amazon EC2 refuses a launch from an image reference it can
/// resolve no AMI for with, likewise written out rather than imported.
const INVALID_ALIAS_CODE: &str = "SsmInvalidParameter";
const INVALID_ALIASES_PREFIX: &str = "The following aliases are invalid: ";

/// The data type a parameter whose value is an AMI id is created with — "when you create a
/// String parameter and specify aws:ec2:image, Amazon Web Services Systems Manager validates
/// the parameter value is in the required format" (`PutParameter$DataType`).
const IMAGE_DATA_TYPE: &str = "aws:ec2:image";

/// The hierarchical parameter name the references below name, so the ARN rows carry a real
/// path after `parameter`.
const PARAMETER: &str = "/emulator/alias-report/golden-image";

/// The label a `<name>:<label>` reference selects a version by.
const LABEL: &str = "released";

/// Amazon EC2 and Systems Manager over ONE engine, as `core/router/src/lib.rs` mounts them:
/// a `resolve:ssm:` reference is resolved by calling Parameter Store in process, so without
/// both mounted there is no parameter for either path to reach.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope, which
    // is where a service reads the Region from.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One ec2Query action, answered with its HTTP status and its XML body — a refusal included,
/// which is what the rows reading Amazon EC2's own wording off its answer ask for.
async fn ec2_answered(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2"))
        .body(Bytes::from(body))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// The same action, which must answer 200.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = ec2_answered(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon EC2 {action}, got {status} with body \
         {body}"
    );
    body
}

/// One Systems Manager call (`awsJson1_1`, `AmazonSSM.<Operation>`), which must answer 200.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ssm.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AmazonSSM.{operation}"))
        .header("authorization", authorization("ssm"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Systems Manager {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// The processor architectures a launch of this suite can place, each with the instance type
/// that runs it: an instance runs the machine code its AMI holds, so the pair has to agree.
///
/// Source: `smithy_query(query="shape", shape="ArchitectureValues")` for the architectures an
/// image declares, narrowed to the two current ones, since the types below are current
/// generation.
const LAUNCHABLE_ARCHITECTURES: [(&str, &str); 2] = [("x86_64", "t3.micro"), ("arm64", "t4g.micro")];

/// Two AMI ids of ONE processor architecture out of the account's own image catalog, with the
/// instance type that architecture runs.
///
/// Read through `ec2:DescribeImages` narrowed by its own `architecture` filter, the operation
/// that owns the account's images, so the ids the parameter below holds are ones Amazon EC2
/// handed out rather than ones this suite made up — and two of them, so a reference that PINS
/// a version names a different AMI than the one the parameter's latest version holds.
async fn two_images_of_one_architecture(
    router: &MultiServiceRouter,
) -> (String, String, &'static str) {
    for (architecture, instance_type) in LAUNCHABLE_ARCHITECTURES {
        let body = ec2(
            router,
            architecture,
            "DescribeImages",
            &[
                ("Filter.1.Name", "architecture"),
                ("Filter.1.Value.1", architecture),
            ],
        )
        .await;
        let images = elements(&body, "imageId");
        if let [first, second, ..] = images.as_slice() {
            return (first.clone(), second.clone(), instance_type);
        }
    }
    panic!(
        "the account's image catalog must carry two AMIs of one architecture among \
         {LAUNCHABLE_ARCHITECTURES:?}"
    );
}

/// The ARN of the parameter `PARAMETER` names at this endpoint, as Systems Manager's own read
/// of it reports — taken off `GetParameter` rather than written here, so the ARN rows address
/// the parameter by the ARN that service answers for it.
async fn parameter_arn(router: &MultiServiceRouter) -> String {
    let answer = ssm(
        router,
        "the parameter's own ARN",
        "GetParameter",
        &json!({ "Name": PARAMETER }),
    )
    .await;
    answer
        .get("Parameter")
        .and_then(|parameter| parameter.get("ARN"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("no Parameter.ARN in {answer}"))
        .to_string()
}

/// Put `value` as the next version of `PARAMETER`, and answer the version number Systems
/// Manager allocated.
async fn put_image_parameter(router: &MultiServiceRouter, case: &str, value: &str) -> i64 {
    let answer = ssm(
        router,
        case,
        "PutParameter",
        &json!({
            "Name": PARAMETER,
            "Value": value,
            "Type": "String",
            "DataType": IMAGE_DATA_TYPE,
            "Overwrite": true,
        }),
    )
    .await;
    answer
        .get("Version")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case:?}: no Version in {answer}"))
}

/// Create a launch template named `name` whose `ImageId` is `submitted`, and answer its id.
async fn create_template(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    submitted: &str,
    instance_type: &str,
) -> String {
    let body = ec2(
        router,
        case,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", name),
            ("LaunchTemplateData.ImageId", submitted),
            ("LaunchTemplateData.InstanceType", instance_type),
        ],
    )
    .await;
    element(&body, "launchTemplateId")
}

/// The `imageId` `DescribeLaunchTemplateVersions` reports for the only version of
/// `launch_template_id`, with `ResolveAlias` as `asked` names it (`None` leaving the member out
/// of the request altogether, which is the documented default of `false`).
async fn described_image_id(
    router: &MultiServiceRouter,
    case: &str,
    launch_template_id: &str,
    asked: Option<&str>,
) -> String {
    let mut params = vec![("LaunchTemplateId", launch_template_id)];
    if let Some(value) = asked {
        params.push(("ResolveAlias", value));
    }
    let body = ec2(router, case, "DescribeLaunchTemplateVersions", &params).await;
    element(&body, "imageId")
}

/// The `imageId` an instance launched from `launch_template_id` reports as its own, read back
/// through `DescribeInstances` — "the ID of the AMI used to launch the instance"
/// (`Instance$ImageId`), so the resolved AMI is asserted where a client sees it.
async fn launched_image_id(
    router: &MultiServiceRouter,
    case: &str,
    launch_template_id: &str,
) -> String {
    let launched = ec2(
        router,
        case,
        "RunInstances",
        &[
            ("LaunchTemplate.LaunchTemplateId", launch_template_id),
            ("MinCount", "1"),
            ("MaxCount", "1"),
        ],
    )
    .await;
    let instance_id = element(&launched, "instanceId");
    let described = ec2(
        router,
        case,
        "DescribeInstances",
        &[("InstanceId.1", instance_id.as_str())],
    )
    .await;
    element(&described, "imageId")
}

/// RULE: for every documented form of the reference, the AMI the resolved describe reports is
/// the AMI an instance launched from the same stored version reports as its own — and the
/// stored version still reports the reference itself when nothing asks for it to be resolved.
#[tokio::test]
async fn a_resolved_describe_and_a_launch_report_one_ami_for_one_reference() {
    let router = build_router();
    let (older_image, newer_image, instance_type) = two_images_of_one_architecture(&router).await;

    let older_version = put_image_parameter(&router, "the first version", &older_image).await;
    let newer_version = put_image_parameter(&router, "the second version", &newer_image).await;
    assert!(
        newer_version > older_version,
        "the second put must allocate a later version than the first, got {newer_version} \
         after {older_version}"
    );
    ssm(
        &router,
        "the label on the older version",
        "LabelParameterVersion",
        &json!({
            "Name": PARAMETER,
            "ParameterVersion": older_version,
            "Labels": [LABEL],
        }),
    )
    .await;
    let arn = parameter_arn(&router).await;

    // (case, the reference the `ImageId` carries, the AMI it resolves to)
    let rows: Vec<(&str, String, &str)> = vec![
        ("a parameter name", PARAMETER.to_string(), &newer_image),
        (
            "that name with an older version number",
            format!("{PARAMETER}:{older_version}"),
            &older_image,
        ),
        (
            "that name with the latest version number",
            format!("{PARAMETER}:{newer_version}"),
            &newer_image,
        ),
        (
            "that name with a label",
            format!("{PARAMETER}:{LABEL}"),
            &older_image,
        ),
        ("the parameter ARN", arn.clone(), &newer_image),
        (
            "that ARN with an older version number",
            format!("{arn}:{older_version}"),
            &older_image,
        ),
        (
            "that ARN with a label",
            format!("{arn}:{LABEL}"),
            &older_image,
        ),
    ];

    for (index, (case, reference, resolves_to)) in rows.iter().enumerate() {
        let submitted = format!("{ALIAS_PREFIX}{reference}");
        let name = format!("alias.report.{index}");
        let launch_template_id =
            create_template(&router, case, &name, &submitted, instance_type).await;

        // "If false … the parameter is displayed in the response for imageId. Default:
        // false": the stored reference, which is what a request asking for no resolution and
        // one asking for it explicitly off both report.
        for asked in [None, Some("false")] {
            let reported = described_image_id(&router, case, &launch_template_id, asked).await;
            assert_eq!(
                reported, submitted,
                "case {case:?} with ResolveAlias={asked:?}: expected the stored reference \
                 {submitted:?}, got {reported:?}"
            );
        }

        // "If true … the AMI ID is displayed in the response for imageId": the value
        // Parameter Store holds for the reference.
        let resolved = described_image_id(&router, case, &launch_template_id, Some("true")).await;
        assert_eq!(
            &resolved, resolves_to,
            "case {case:?}: expected ResolveAlias=true to report {resolves_to}, got {resolved:?}"
        );

        // And the LAUNCH agrees: the instance runs that same AMI and reports it as its own,
        // never the reference it was launched from.
        let launched = launched_image_id(&router, case, &launch_template_id).await;
        assert_eq!(
            launched, resolved,
            "case {case:?}: expected the launched instance to report the resolved AMI \
             {resolved}, got {launched:?}"
        );
        assert_ne!(
            launched, submitted,
            "case {case:?}: the instance must not report the reference the template stored"
        );

        // Both are READS of the parameter: the template still holds the reference exactly as
        // submitted, so a later caller sees what the first one did.
        let after = described_image_id(&router, case, &launch_template_id, None).await;
        assert_eq!(
            after, submitted,
            "case {case:?}: expected the stored version to still report {submitted:?}, got \
             {after:?}"
        );
    }
}

/// RULE, second half: a reference Parameter Store produces no value for resolves to nothing,
/// so the resolved describe reports the stored reference and the launch is refused; and the
/// resolution is made at the instant of the READ, so the describe follows the parameter's
/// current value — a new value, a deletion and a restore included — with the template never
/// changing.
#[tokio::test]
async fn an_unresolved_reference_is_reported_as_stored_and_follows_the_parameter() {
    let router = build_router();
    let (first_image, second_image, instance_type) = two_images_of_one_architecture(&router).await;
    let version = put_image_parameter(&router, "the parameter under test", &first_image).await;
    let arn = parameter_arn(&router).await;

    // A parameter ARN of another account addresses no parameter this endpoint holds, and a
    // version number this parameter does not carry is derived from the one it does rather than
    // written down.
    let elsewhere = arn.replacen(ACCOUNT, "999999999999", 1);
    let absent_version = version + 7;

    // (case, the reference the `ImageId` carries)
    let rows: Vec<(&str, String)> = vec![
        (
            "a name no parameter of the account has",
            "/emulator/no/such/parameter".to_string(),
        ),
        (
            "a version number the parameter does not carry",
            format!("{PARAMETER}:{absent_version}"),
        ),
        (
            "a label nothing attached to any version",
            format!("{PARAMETER}:never-attached"),
        ),
        ("the parameter ARN of another account", elsewhere),
        (
            "a value that is no parameter reference at all",
            "arn:aws:s3:::a-bucket".to_string(),
        ),
    ];

    for (index, (case, reference)) in rows.iter().enumerate() {
        let submitted = format!("{ALIAS_PREFIX}{reference}");
        let name = format!("alias.unresolved.{index}");
        let launch_template_id =
            create_template(&router, case, &name, &submitted, instance_type).await;

        // Nothing resolves it, so there is no AMI id for the describe to display: the stored
        // reference stands, whatever `ResolveAlias` asks.
        for asked in [None, Some("false"), Some("true")] {
            let reported = described_image_id(&router, case, &launch_template_id, asked).await;
            assert_eq!(
                reported, submitted,
                "case {case:?} with ResolveAlias={asked:?}: expected the stored reference \
                 {submitted:?}, got {reported:?}"
            );
        }

        // And the launch from that same version is refused, naming the reference.
        let (status, body) = ec2_answered(
            &router,
            "RunInstances",
            &[
                ("LaunchTemplate.LaunchTemplateId", launch_template_id.as_str()),
                ("MinCount", "1"),
                ("MaxCount", "1"),
            ],
        )
        .await;
        assert_eq!(
            (status, opt_element(&body, "Code")),
            (400, Some(INVALID_ALIAS_CODE.to_string())),
            "case {case:?}: expected HTTP 400 {INVALID_ALIAS_CODE} from the launch, got \
             {status} with body {body}"
        );
        let expected = format!("{INVALID_ALIASES_PREFIX}{reference}");
        assert_eq!(
            element(&body, "Message"),
            expected,
            "case {case:?}: expected the refusal to read {expected:?}, got body {body}"
        );
    }

    // The reference that DOES resolve: one template, and the describe follows the parameter
    // through every change a client makes to it, the stored reference never changing.
    let case = "the parameter that resolves";
    let submitted = format!("{ALIAS_PREFIX}{PARAMETER}");
    let launch_template_id = create_template(
        &router,
        case,
        "alias.follows.parameter",
        &submitted,
        instance_type,
    )
    .await;
    assert_eq!(
        described_image_id(&router, case, &launch_template_id, Some("true")).await,
        first_image,
        "case {case:?}: expected the AMI the parameter holds, {first_image}"
    );

    // A new value: the SAME stored reference now resolves to the AMI the latest version holds.
    put_image_parameter(&router, case, &second_image).await;
    assert_eq!(
        described_image_id(&router, case, &launch_template_id, Some("true")).await,
        second_image,
        "case {case:?}: expected the resolved describe to follow the parameter to \
         {second_image}"
    );

    // Deleted: nothing resolves the reference, so the stored reference is reported again and
    // the launch is refused.
    ssm(
        &router,
        case,
        "DeleteParameter",
        &json!({ "Name": PARAMETER }),
    )
    .await;
    assert_eq!(
        described_image_id(&router, case, &launch_template_id, Some("true")).await,
        submitted,
        "case {case:?}: with the parameter deleted the stored reference must be reported"
    );
    let (status, body) = ec2_answered(
        &router,
        "RunInstances",
        &[
            ("LaunchTemplate.LaunchTemplateId", launch_template_id.as_str()),
            ("MinCount", "1"),
            ("MaxCount", "1"),
        ],
    )
    .await;
    assert_eq!(
        (status, opt_element(&body, "Code")),
        (400, Some(INVALID_ALIAS_CODE.to_string())),
        "case {case:?}: once the parameter is deleted the launch must be refused \
         {INVALID_ALIAS_CODE}, got {status} with body {body}"
    );

    // Restored: the same reference resolves again, and the launch from it runs that AMI.
    put_image_parameter(&router, case, &first_image).await;
    assert_eq!(
        described_image_id(&router, case, &launch_template_id, Some("true")).await,
        first_image,
        "case {case:?}: the restored parameter must resolve again, to {first_image}"
    );
    let launched = launched_image_id(&router, case, &launch_template_id).await;
    assert_eq!(
        launched, first_image,
        "case {case:?}: expected the launch after the repair to run {first_image}, got \
         {launched:?}"
    );
}

/// RULE, over a request that names no template at all: "to describe all the latest or default
/// launch template versions in your account, you must omit this parameter"
/// (`LaunchTemplateId`) — such a describe resolves each template's own reference, so the
/// resolution is not keyed to a request naming one template.
#[tokio::test]
async fn an_account_wide_describe_resolves_every_templates_own_reference() {
    let case = "every template of the account";
    let router = build_router();
    let (first_image, second_image, instance_type) = two_images_of_one_architecture(&router).await;

    // Two parameters, each holding a different AMI, and one template per parameter: a resolved
    // account-wide describe must report each template's own AMI rather than one for both.
    let mut expected: Vec<String> = Vec::new();
    for (index, image_id) in [&first_image, &second_image].into_iter().enumerate() {
        let parameter = format!("{PARAMETER}-{index}");
        ssm(
            &router,
            case,
            "PutParameter",
            &json!({
                "Name": parameter,
                "Value": image_id,
                "Type": "String",
                "DataType": IMAGE_DATA_TYPE,
                "Overwrite": true,
            }),
        )
        .await;
        create_template(
            &router,
            case,
            &format!("alias.account.{index}"),
            &format!("{ALIAS_PREFIX}{parameter}"),
            instance_type,
        )
        .await;
        expected.push(image_id.clone());
    }

    let body = ec2(
        &router,
        case,
        "DescribeLaunchTemplateVersions",
        // `Versions` is serialized under its own `xmlName`, `LaunchTemplateVersion`
        // (`smithy_query(query="shape", shape="DescribeLaunchTemplateVersionsRequest")`).
        &[
            ("LaunchTemplateVersion.1", "$Latest"),
            ("ResolveAlias", "true"),
        ],
    )
    .await;
    let mut reported = elements(&body, "imageId");
    reported.sort();
    expected.sort();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected each template's own resolved AMI, got {reported:?} in {body}"
    );
}
