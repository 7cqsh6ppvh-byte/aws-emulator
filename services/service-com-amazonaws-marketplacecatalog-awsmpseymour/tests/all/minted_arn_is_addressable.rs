// SPDX-License-Identifier: CC0-1.0

//! Every ARN this service MINTS, as the tagging surface reports it and takes it back, end
//! to end over HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! The rule under test: a value this service mints into an answered member satisfies the
//! constraint of EVERY member that carries it, so a minted ARN stays inside the TIGHTEST of
//! those constraints. For the ARNs of this catalog's resources that is `ResourceARN`'s
//! `@length(min: 1, max: 255)` and its `@pattern` (`smithy_query(query="shape",
//! shape="ResourceARN")`) — the shape `ListTagsForResourceResponse$ResourceArn` targets,
//! tighter than the `@length(max: 2048)` of the `ARN` shape the entity, change set and
//! assessment members target. The consequence the rows below pin: the ARN the service
//! answers for a resource is an ARN that service ACCEPTS BACK, so the resource stays
//! addressable through it.
//!
//! The rows differ along what the rule generalises over: how long and how spelled the one
//! caller-chosen field of a minted ARN is (the region of the request's SigV4 credential
//! scope, which no boundary validator sees), which KIND of resource the ARN names (an
//! entity, a change set, an assessment), and which entity type stands in the type field of
//! an entity's ARN.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// The account every emulated ARN carries.
const ACCOUNT: &str = "000000000000";

/// The region a minted ARN names when the signed one cannot stand in it. Spelled out here
/// rather than taken from the crate so a changed default fails this test instead of
/// following it.
const FALLBACK_REGION: &str = "us-east-1";

/// The entity type the change sets of the first case create, which is also the type segment
/// of the entity ARNs they mint.
const ENTITY_TYPE: &str = "AmiProduct";

/// How long a resource ARN may be: `ResourceARN`'s modelled `@length(min: 1, max: 255)`
/// (`smithy_query(query="shape", shape="ResourceARN")`). Written out here rather than read
/// from the crate so an implementation quoting its own bound cannot make this suite pass.
const RESOURCE_ARN_MAX: usize = 255;

/// How long the longest ARN this catalog mints is, around the region field: the
/// `arn:aws:` head (8 characters) and `aws-marketplace` (15) with the two `:` around the
/// region (2), the account id (12) and its `:` (1), then the resource portion — the
/// `AWSMarketplace` catalog (14), the longest resource type one of these ARNs carries
/// (`ExpressPrivateOfferConfiguration`, 32: the longest entity type this catalog has,
/// longer than `ChangeSet` and `Assessment`), the longest id this catalog mints
/// (`assessment-` and twelve hex digits, 23) and the two `/` separating the three (2).
const MINTED_ARN_FIXED: usize = 8 + 15 + 2 + 12 + 1 + 14 + 32 + 23 + 2;

/// How long the region field of a minted ARN may be: what the tightest member reporting one
/// leaves for it once the longest ARN this catalog mints has taken its other fields.
const REGION_LIMIT: usize = RESOURCE_ARN_MAX - MINTED_ARN_FIXED;

/// Whether `value` satisfies the `ResourceARN` shape every `ResourceArn` member targets:
/// its `@length(min: 1, max: 255)` and its
/// `^arn:[\w+=/,.@-]+:aws-marketplace:[\w+=/,.@-]*:[0-9]+:[\w+=,.@-]+(/[\w+=,.@-]+)*$`,
/// spelled out here rather than taken from the crate's own predicate so a wrong
/// implementation cannot make this test pass.
fn is_resource_arn(value: &str) -> bool {
    if !(1..=RESOURCE_ARN_MAX).contains(&value.chars().count()) {
        return false;
    }
    let field = |c: char| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '=' | '/' | ',' | '.' | '@' | '-')
    };
    let segment = |c: char| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '=' | ',' | '.' | '@' | '-')
    };
    let mut fields = value.splitn(6, ':');
    let (
        Some("arn"),
        Some(partition),
        Some("aws-marketplace"),
        Some(region),
        Some(account),
        Some(resource),
    ) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    )
    else {
        return false;
    };
    !partition.is_empty()
        && partition.chars().all(field)
        && region.chars().all(field)
        && !account.is_empty()
        && account.bytes().all(|byte| byte.is_ascii_digit())
        && resource
            .split('/')
            .all(|part| !part.is_empty() && part.chars().all(segment))
}

/// An `Authorization` header signed for `region`, naming this service's signing name
/// (`aws-marketplace`), which is what routes the request here.
fn authorization(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/aws-marketplace/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// An ARN of this catalog as the service publishes it, built here from the parts rather
/// than through the crate's own builder.
fn spelled_out_arn(region: &str, resource: &str) -> String {
    format!("arn:aws:aws-marketplace:{region}:{ACCOUNT}:{CATALOG}/{resource}")
}

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The string at `pointer`, or the empty string.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The array at `pointer`, or an empty one when the member is absent.
    fn list(&self, pointer: &str) -> Vec<Value> {
        self.body
            .pointer(pointer)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }
}

async fn call(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "catalog.marketplace.us-east-1.amazonaws.com")
        .header("authorization", authorization(region));
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// Read a change set until the clock has carried it to `SUCCEEDED`. The wait is for the
/// CONDITION, bounded by a deadline generous enough for a loaded machine.
async fn poll_until_succeeded(router: &MultiServiceRouter, region: &str, id: &str) -> Answer {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let described = call(
            router,
            region,
            "GET",
            &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={id}"),
            None,
        )
        .await;
        if described.text("/Status") == "SUCCEEDED" {
            return described;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "change set {id} must reach SUCCEEDED, last saw {:?}",
            described.body
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The entity the succeeded change set `change_set_id` created, as the change set itself
/// reports it.
async fn created_entity_id(router: &MultiServiceRouter, region: &str, change_set_id: &str) -> String {
    let listed = call(
        router,
        region,
        "POST",
        "/ListChangeSets",
        Some(json!({"Catalog": CATALOG})),
    )
    .await;
    listed
        .list("/ChangeSetSummaryList")
        .into_iter()
        .find(|item| item["ChangeSetId"] == json!(change_set_id))
        .and_then(|item| item["EntityIdList"][0].as_str().map(str::to_string))
        .unwrap_or_else(|| {
            panic!(
                "change set {change_set_id} must name the entity it created, got {:?}",
                listed.body
            )
        })
}

/// The body of a change set that creates one AMI product WITH a delivery option, so that
/// applying it mints an entity ARN and assessing that option mints an assessment ARN.
fn create_ami_product() -> Value {
    json!({
        "Catalog": CATALOG,
        "ChangeSet": [{
            "ChangeType": "AddDeliveryOptions",
            "Entity": {"Type": format!("{ENTITY_TYPE}@1.0")},
            "Details": json!({
                "Version": {"VersionTitle": "1.0", "ReleaseNotes": "first release"},
                "DeliveryOptions": [{"Details": {"AmiDeliveryOptionDetails": {
                    "AmiSource": {
                        "AmiId": "ami-0abcdef1234567890",
                        "AccessRoleArn": "arn:aws:iam::123456789012:role/MarketplaceScan",
                        "UserName": "ec2-user",
                        "OperatingSystemName": "AMAZONLINUX",
                        "OperatingSystemVersion": "2023",
                    },
                    "RecommendedInstanceType": "t3.medium",
                    "SecurityGroups": [{
                        "IpProtocol": "tcp",
                        "IpRanges": ["10.0.0.0/16"],
                        "FromPort": 22,
                        "ToPort": 22,
                    }],
                    "UsageInstructions": "Connect over SSH and run /opt/product/start.",
                }}}],
            }).to_string(),
        }],
    })
}

/// `ListTagsForResource` for `resource_arn`.
async fn list_tags(router: &MultiServiceRouter, region: &str, resource_arn: &str) -> Answer {
    call(
        router,
        region,
        "POST",
        "/ListTagsForResource",
        Some(json!({"ResourceArn": resource_arn})),
    )
    .await
}

/// Assert the ARN this service minted for one resource satisfies the tightest member that
/// carries it and is accepted back by the operations addressed by one.
///
/// `minted` is the ARN the resource's own read reported, `short` an equivalent ARN written
/// for another region — the region does not identify the resource — which is how a caller
/// reaches a resource whose stored ARN it has never seen.
async fn check_addressable(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    expected: &str,
    minted: &str,
    short: &str,
) {
    assert_eq!(
        minted, expected,
        "case {case:?}: the minted ARN must be {expected:?}, got {minted:?}"
    );
    assert!(
        is_resource_arn(minted),
        "case {case:?}: the minted ARN must satisfy ResourceARN's pattern within \
         {RESOURCE_ARN_MAX} characters, got {} characters: {minted:?}",
        minted.chars().count()
    );

    let reported = list_tags(router, region, short).await;
    assert_eq!(
        reported.status, 200,
        "case {case:?}: ListTagsForResource must serve the resource {short:?} names, got {} \
         with {:?}",
        reported.status, reported.body
    );
    let answered = reported.text("/ResourceArn");
    assert_eq!(
        answered, minted,
        "case {case:?}: ListTagsForResource must answer the ARN the record carries, got \
         {answered:?}"
    );
    assert!(
        is_resource_arn(&answered),
        "case {case:?}: the answered ResourceArn must satisfy ResourceARN's pattern within \
         {RESOURCE_ARN_MAX} characters, got {} characters: {answered:?}",
        answered.chars().count()
    );

    // The ARN the service just answered, sent back in: it addresses the same resource.
    let again = list_tags(router, region, &answered).await;
    assert_eq!(
        (again.status, again.text("/ResourceArn")),
        (200, answered.clone()),
        "case {case:?}: the ARN the service answered must be accepted back and name the \
         same resource, got {} with {:?}",
        again.status,
        again.body
    );

    let tagged = call(
        router,
        region,
        "POST",
        "/TagResource",
        Some(json!({
            "ResourceArn": answered,
            "Tags": [{"Key": "addressed-by", "Value": "the-minted-arn"}],
        })),
    )
    .await;
    assert_eq!(
        tagged.status, 200,
        "case {case:?}: TagResource must act on the resource the minted ARN names, got {} \
         with {:?}",
        tagged.status, tagged.body
    );
    let listed = list_tags(router, region, &answered).await;
    assert_eq!(
        listed.list("/Tags"),
        vec![json!({"Key": "addressed-by", "Value": "the-minted-arn"})],
        "case {case:?}: the tag written through the minted ARN must be read back through \
         it, got {:?}",
        listed.body
    );
}

/// RULE: every ARN this service mints for a resource of this catalog is inside the tightest
/// member that reports it (`ResourceARN`), so it is accepted back by the operations
/// addressed by a resource ARN — whatever region the request that minted it was signed for,
/// and whichever kind of resource it names.
#[tokio::test]
async fn every_minted_arn_is_inside_resource_arn_and_accepted_back() {
    // (case, the region the request is signed for, the region its ARNs must name)
    let rows: Vec<(String, String, String)> = vec![
        (
            "a published region name".to_string(),
            "eu-west-1".to_string(),
            "eu-west-1".to_string(),
        ),
        (
            "a region of one character".to_string(),
            "a".to_string(),
            "a".to_string(),
        ),
        (
            "a region exactly as long as a minted ARN leaves room for".to_string(),
            "a".repeat(REGION_LIMIT),
            "a".repeat(REGION_LIMIT),
        ),
        (
            "a region one character past what a minted ARN leaves room for".to_string(),
            "a".repeat(REGION_LIMIT + 1),
            FALLBACK_REGION.to_string(),
        ),
        (
            "a region far past what a minted ARN leaves room for".to_string(),
            "a".repeat(RESOURCE_ARN_MAX * 2),
            FALLBACK_REGION.to_string(),
        ),
        (
            "a region spelled with an underscore".to_string(),
            "us_east_1".to_string(),
            FALLBACK_REGION.to_string(),
        ),
    ];

    for (case, signed, expected) in rows {
        let region = signed.as_str();
        let router = emulator();

        let started = call(
            &router,
            region,
            "POST",
            "/StartChangeSet",
            Some(create_ami_product()),
        )
        .await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: StartChangeSet must answer 200, got {} with {:?}",
            started.status, started.body
        );
        let change_set_id = started.text("/ChangeSetId");
        let change_set = format!("ChangeSet/{change_set_id}");
        poll_until_succeeded(&router, region, &change_set_id).await;
        check_addressable(
            &router,
            region,
            &format!("{case} / a change set"),
            &spelled_out_arn(&expected, &change_set),
            &started.text("/ChangeSetArn"),
            &spelled_out_arn(FALLBACK_REGION, &change_set),
        )
        .await;

        let entity_id = created_entity_id(&router, region, &change_set_id).await;
        let entity = format!("{ENTITY_TYPE}/{entity_id}");
        let described = call(
            &router,
            region,
            "GET",
            &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
            None,
        )
        .await;
        check_addressable(
            &router,
            region,
            &format!("{case} / an entity"),
            &spelled_out_arn(&expected, &entity),
            &described.text("/EntityArn"),
            &spelled_out_arn(FALLBACK_REGION, &entity),
        )
        .await;

        // The resource-policy surface is documented for an entity, so the minted ARN is
        // also what reaches a resource-based policy of that entity.
        let policy = call(
            &router,
            region,
            "GET",
            &format!(
                "/GetResourcePolicy?resourceArn={}",
                spelled_out_arn(&expected, &entity)
            ),
            None,
        )
        .await;
        assert_eq!(
            policy.status, 200,
            "case {case:?}: GetResourcePolicy must serve the entity the minted ARN names, \
             got {} with {:?}",
            policy.status, policy.body
        );

        let assessments = call(
            &router,
            region,
            "POST",
            "/ListAssessments",
            Some(json!({
                "Catalog": CATALOG,
                "MaxResults": 100,
                "AssessmentTargetFilter": {"ChangeSetId": change_set_id},
            })),
        )
        .await;
        let summary = assessments
            .list("/AssessmentSummaryList")
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the delivery option the change set submitted must be \
                     assessed, got {:?}",
                    assessments.body
                )
            });
        let assessment_id = summary["AssessmentId"].as_str().unwrap_or_default();
        let assessment = format!("Assessment/{assessment_id}");
        check_addressable(
            &router,
            region,
            &format!("{case} / an assessment"),
            &spelled_out_arn(&expected, &assessment),
            summary["AssessmentArn"].as_str().unwrap_or_default(),
            &spelled_out_arn(FALLBACK_REGION, &assessment),
        )
        .await;
    }
}

/// RULE, on the widest entity ARN this catalog mints: the type field of an entity's ARN is
/// filled from the set of entity types this catalog HAS, so even the longest of those types
/// leaves a minted ARN inside `ResourceARN` — at the region maximum as much as for a
/// published region name.
///
/// The types are the valid values `ListEntitiesRequest$EntityType` documents together with
/// the per-type shapes the model declares (`smithy_query(query="doc",
/// shape="ListEntitiesRequest", member="EntityType")`); the rows are the LONGEST of them,
/// one of middling length, and the shortest.
#[tokio::test]
async fn an_entity_arn_of_the_longest_entity_type_is_addressable() {
    for entity_type in [
        "ExpressPrivateOfferConfiguration",
        "SubsidiaryAuthorization",
        "Offer",
    ] {
        for (length_case, signed, expected) in [
            ("a published region name", "eu-west-1".to_string(), "eu-west-1".to_string()),
            (
                "the region maximum",
                "a".repeat(REGION_LIMIT),
                "a".repeat(REGION_LIMIT),
            ),
            (
                "one character past the region maximum",
                "a".repeat(REGION_LIMIT + 1),
                FALLBACK_REGION.to_string(),
            ),
        ] {
            let case = format!("{entity_type} in {length_case}");
            let region = signed.as_str();
            let router = emulator();

            let started = call(
                &router,
                region,
                "POST",
                "/StartChangeSet",
                Some(json!({
                    "Catalog": CATALOG,
                    "ChangeSet": [{
                        "ChangeType": "CreateProduct",
                        "Entity": {"Type": format!("{entity_type}@1.0")},
                        "DetailsDocument": {"Name": "a minted ARN of the widest type"},
                    }],
                })),
            )
            .await;
            assert_eq!(
                started.status, 200,
                "case {case:?}: StartChangeSet must answer 200, got {} with {:?}",
                started.status, started.body
            );
            let change_set_id = started.text("/ChangeSetId");
            poll_until_succeeded(&router, region, &change_set_id).await;
            let entity_id = created_entity_id(&router, region, &change_set_id).await;
            let entity = format!("{entity_type}/{entity_id}");
            let read = call(
                &router,
                region,
                "GET",
                &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
                None,
            )
            .await;
            check_addressable(
                &router,
                region,
                &case,
                &spelled_out_arn(&expected, &entity),
                &read.text("/EntityArn"),
                &spelled_out_arn(FALLBACK_REGION, &entity),
            )
            .await;
        }
    }
}
