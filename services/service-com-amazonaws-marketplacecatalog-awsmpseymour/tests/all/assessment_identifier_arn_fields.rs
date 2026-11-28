// SPDX-License-Identifier: CC0-1.0

//! The FIELDS of the ARN alternative of
//! `DescribeAssessmentRequest$AssessmentIdentifier`, driven end to end over HTTP.
//!
//! The rule under test: a member whose boundary validation this service replaces with a
//! predicate of its own stands in for the WHOLE published syntax of that member — every
//! field of it, not only the fields that select the record — so an identifier whose
//! partition, region or account field is outside the character class that syntax states
//! for it is malformed and refused `422 ValidationException` BEFORE the store is read,
//! while one inside every class reaches the lookup (`404 ResourceNotFoundException` for an
//! assessment this catalog does not hold, the record itself for one it does).
//!
//! The rows span what the rule generalises over: WHICH field is mutated (partition, region,
//! account), which character it is mutated with (one per character the published class
//! leaves out, taken from the wider classes the service's OTHER ARN surface and the `ARN`
//! shape admit), and emptiness — the partition's class is a non-empty run while the region
//! and the account may be empty — plus the accepted forms the classes do admit, including
//! letters of either case, so no row passes by refusing everything.
//!
//! `shared_service_arn_fields.rs` pins the question every ARN surface of this service asks
//! first (is this an ARN of this namespace at all?); this suite is the one that pins each
//! remaining FIELD of the assessment identifier against the class the service publishes
//! for it, and the second test pins that the class is the MEMBER's own: the resource-ARN
//! surface keeps the wider classes its own modelled pattern states.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::ops::types::{ControlAssessment, Tag};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::state::{
    service_state, AssessmentRecord, EntityRecord,
};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// This service's `arnNamespace`, the field an ARN of this service carries in its service
/// position. Written out here rather than read from the crate so a wrong implementation
/// cannot make this suite pass by quoting its own constant.
const ARN_NAMESPACE: &str = "aws-marketplace";

/// A SigV4 credential scope naming this service's signing name, which routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The region [`SIGNED_FOR_EU_WEST_1`] signs for.
const REGION: &str = "eu-west-1";

/// The account every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// The syntax the service publishes for an `AssessmentIdentifier`, quoted verbatim in the
/// refusal for one outside it: the two forms the member's doc documents, as two separately
/// anchored alternatives joined by `|`. Its ARN alternative is what states the field
/// classes under test — `[a-zA-Z0-9-]+` for the partition, `[a-zA-Z0-9-]*` for the region
/// — and the modelled `@pattern` states `[0-9]*` for the account
/// (`smithy_query(query="shape", shape="AssessmentIdentifier")`).
const ASSESSMENT_IDENTIFIER_PATTERN: &str = concat!(
    r"(^assessment-[a-zA-Z0-9]+$)|(^arn:[a-zA-Z0-9-]+:[a-zA-Z0-9-]+:[a-zA-Z0-9-]*::",
    r"[a-zA-Z0-9-]+/Assessment/assessment-[a-zA-Z0-9]+$)"
);

/// The syntax the service publishes for a resource ARN, the OTHER ARN-addressed member of
/// this service: the modelled `ResourceARN` `@pattern` (`smithy_query(query="shape",
/// shape="ResourceARN")`). Its partition and region classes (`[\w+=/,.@-]`) are wider than
/// the assessment identifier's, which is why the second test sends the same characters to
/// both surfaces and expects different answers.
const RESOURCE_ARN_PATTERN: &str =
    r"^arn:[\w+=/,.@-]+:aws-marketplace:[\w+=/,.@-]*:[0-9]+:[\w+=,.@-]+(/[\w+=,.@-]+)*$";

/// The characters the published assessment-identifier classes leave OUT of the partition
/// and region fields, each of which a WIDER class of this service admits somewhere — the
/// word, `+`, `=`, `/`, `,`, `.`, `@` and `-` of `ResourceARN`'s own field class, the `*`
/// of the `ARN` shape's `^[a-zA-Z0-9:*/-]+$` — plus a space, which no class admits. The
/// `:` of a field separator is not here: a value carrying one more of those is a value
/// with different FIELDS, which `shared_service_arn_fields.rs` covers.
const OUTSIDE_THE_FIELD_CLASS: [char; 9] = ['_', '+', '=', '/', ',', '.', '@', '*', ' '];

/// The characters the account class (`[0-9]*`) leaves out that a partition or region of
/// this service may carry: letters, and the `-` of a published region name.
const OUTSIDE_THE_ACCOUNT_CLASS: [char; 3] = ['a', 'Z', '-'];

/// The id of the assessment this suite seeds, inside `AssessmentIdentifier`'s
/// `assessment-[a-zA-Z0-9]+` form.
const HELD_ASSESSMENT_ID: &str = "assessment-5fa10b";

/// An assessment id of the same form that the store does NOT hold, so an identifier the
/// rule accepts reaches the lookup and is reported missing.
const UNHELD_ASSESSMENT_ID: &str = "assessment-ab0931";

/// The entity type the seeded entity carries: one of the product types this catalog has.
const ENTITY_TYPE: &str = "AmiProduct";

/// The id of the entity this suite seeds, inside `ResourceId`'s `^[\w\-]+$`.
const ENTITY_ID: &str = "ent-arn-fields-1";

/// The policy document attached to the seeded entity, inside `ResourcePolicyJson`.
const POLICY: &str = r#"{"Version":"2012-10-17","Statement":[]}"#;

/// One emulator whose store already holds the assessment, the entity and the entity's
/// resource-based policy this suite reads back.
///
/// The records are seeded rather than produced by a change set because the rule under test
/// is about the identifier a READ is addressed with, not about how the resource came to
/// exist (`assessment_production.rs` and `resource_policy_lifecycle.rs` drive those paths).
/// Everything asserted after this point goes through the router.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    {
        let state = service_state(&*engine).expect("the marketplace catalog store");
        let mut store = state.lock();
        store.assessments.insert(
            HELD_ASSESSMENT_ID.to_string(),
            AssessmentRecord {
                id: HELD_ASSESSMENT_ID.to_string(),
                arn: spelled_out_assessment_arn("aws", REGION, ACCOUNT, HELD_ASSESSMENT_ID),
                framework_id: "AMISecurity@1".to_string(),
                framework: "AMISecurity".to_string(),
                delivery_option_id: Some("do-1".to_string()),
                entity_id: Some(ENTITY_ID.to_string()),
                change_set_id: None,
                result: "PASS".to_string(),
                created_at: "2026-01-01T00:00:00Z".to_string(),
                expires_at: "2026-02-01T00:00:00Z".to_string(),
                controls: vec![ControlAssessment {
                    control_id: Some("control-1".to_string()),
                    control_assessment_result: Some("PASS".to_string()),
                    verification_source: Some("AWS_VERIFIED".to_string()),
                    errors: None,
                    control_summary: None,
                }],
                // A finished assessment: nothing of it is still running.
                runs_until: None,
                tags: Vec::new(),
            },
        );
        store.entities.insert(
            ENTITY_ID.to_string(),
            EntityRecord {
                id: ENTITY_ID.to_string(),
                entity_type: ENTITY_TYPE.to_string(),
                entity_type_version: Some("1.0".to_string()),
                arn: format!(
                    "arn:aws:{ARN_NAMESPACE}:{REGION}:{ACCOUNT}:{CATALOG}/{ENTITY_TYPE}/{ENTITY_ID}"
                ),
                revision: 1,
                name: Some("a product addressed by ARN".to_string()),
                visibility: "Draft".to_string(),
                last_modified_date: "2026-01-01T00:00:00Z".to_string(),
                details: json!({}),
                tags: vec![Tag {
                    key: "surface".to_string(),
                    value: "fields".to_string(),
                }],
            },
        );
        store
            .resource_policies
            .insert(format!("{ENTITY_TYPE}/{ENTITY_ID}"), POLICY.to_string());
    }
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
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        let raw = self.body["__type"].as_str().unwrap_or_default();
        raw.rsplit('#').next().unwrap_or(raw)
    }

    /// The string at `pointer`, or the empty string.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The fault this answer carries: every error of this service spells it `Message`.
    fn message(&self) -> String {
        self.text("/Message")
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "catalog.marketplace.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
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

async fn describe_assessment(router: &MultiServiceRouter, identifier: &str) -> Answer {
    call(
        router,
        "POST",
        "/DescribeAssessment",
        Some(json!({"Catalog": CATALOG, "AssessmentIdentifier": identifier})),
    )
    .await
}

/// `GetResourcePolicy` as the model binds it: `GET /GetResourcePolicy` with the ARN in the
/// `resourceArn` query parameter (`httpQuery`).
async fn get_resource_policy(router: &MultiServiceRouter, resource_arn: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/GetResourcePolicy?resourceArn={resource_arn}"),
        None,
    )
    .await
}

/// An assessment ARN written field by field, so a case mutates exactly one field and
/// leaves the rest of the identifier alone. Spelled out here rather than taken from the
/// crate's own builder so a wrong implementation cannot make this suite pass.
fn spelled_out_assessment_arn(partition: &str, region: &str, account: &str, id: &str) -> String {
    format!("arn:{partition}:{ARN_NAMESPACE}:{region}:{account}:{CATALOG}/Assessment/{id}")
}

/// The fault the assessment read states for an identifier outside the syntax it publishes,
/// built from the request.
fn invalid_assessment_identifier(identifier: &str) -> String {
    format!(
        "[Requested assessment identifier '{identifier}' is invalid. \
         It should match with {ASSESSMENT_IDENTIFIER_PATTERN}.]"
    )
}

/// The fault the assessment read states for a well-formed identifier naming no assessment.
fn assessment_not_found(id: &str) -> String {
    format!("Requested assessment '{id}' does not exist.")
}

/// One row: the case, the three variable fields it writes, and whether the published
/// syntax admits all three.
struct Row {
    case: String,
    partition: String,
    region: String,
    account: String,
    well_formed: bool,
}

fn row(case: String, partition: &str, region: &str, account: &str, well_formed: bool) -> Row {
    Row {
        case,
        partition: partition.to_string(),
        region: region.to_string(),
        account: account.to_string(),
        well_formed,
    }
}

/// RULE: the predicate that replaces this member's boundary validation stands in for the
/// WHOLE syntax the service publishes for it, so every field of the ARN alternative is held
/// to the class that syntax states — the partition a non-empty run of `[a-zA-Z0-9-]`, the
/// region a possibly empty one, the account digits — and an identifier outside any of them
/// is refused as malformed before the store is read, whatever the store holds.
#[tokio::test]
async fn every_field_of_an_assessment_arn_is_held_to_the_published_class() {
    let router = emulator();

    let mut rows = vec![
        // The classes DO admit these, so each reaches the lookup: the fields they
        // differ along name where an assessment lives, not which one it is.
        row(
            "this partition, region and account".to_string(),
            "aws",
            REGION,
            ACCOUNT,
            true,
        ),
        row("no region".to_string(), "aws", "", ACCOUNT, true),
        row("no account".to_string(), "aws", REGION, "", true),
        row("neither region nor account".to_string(), "aws", "", "", true),
        row(
            "another partition and its region".to_string(),
            "aws-cn",
            "cn-north-1",
            "",
            true,
        ),
        row(
            "a partition of one character".to_string(),
            "a",
            "us-gov-west-1",
            "",
            true,
        ),
        // The class is `[a-zA-Z0-9-]`, which is letters of EITHER case and digits.
        row(
            "an upper-case partition and region".to_string(),
            "AWS",
            "EU-WEST-1",
            "",
            true,
        ),
        row("a region of digits".to_string(), "aws", "1", "", true),
        row(
            "an account of a single digit".to_string(),
            "aws",
            REGION,
            "7",
            true,
        ),
        row(
            "another account of twelve digits".to_string(),
            "aws",
            REGION,
            "123456789012",
            true,
        ),
        // The partition's run is non-empty, so an empty field is outside it — while the
        // very same emptiness is inside the region's and the account's.
        row(
            "an empty partition".to_string(),
            "",
            REGION,
            ACCOUNT,
            false,
        ),
    ];

    // One row per character the two `[a-zA-Z0-9-]` field classes leave out, in each of
    // the two fields they govern.
    for character in OUTSIDE_THE_FIELD_CLASS {
        rows.push(row(
            format!("a partition carrying {character:?}"),
            &format!("aws{character}cn"),
            REGION,
            "",
            false,
        ));
        rows.push(row(
            format!("a region carrying {character:?}"),
            "aws",
            &format!("eu{character}west-1"),
            "",
            false,
        ));
    }
    // And one row per character the account's digit-only class leaves out, both on its
    // own and beside digits.
    for character in OUTSIDE_THE_ACCOUNT_CLASS {
        rows.push(row(
            format!("an account carrying {character:?}"),
            "aws",
            REGION,
            &format!("0000{character}0000"),
            false,
        ));
        rows.push(row(
            format!("an account of {character:?} alone"),
            "aws",
            REGION,
            &character.to_string(),
            false,
        ));
    }

    for Row {
        case,
        partition,
        region,
        account,
        well_formed,
    } in rows
    {
        // The same fields are sent twice: once around the id the store holds and once
        // around one it does not, so a refusal for the FIELDS cannot be mistaken for a
        // lookup result either way.
        for (id, held) in [(HELD_ASSESSMENT_ID, true), (UNHELD_ASSESSMENT_ID, false)] {
            let identifier = spelled_out_assessment_arn(&partition, &region, &account, id);
            let answer = describe_assessment(&router, &identifier).await;
            let (status, code, sentence) = match (well_formed, held) {
                (false, _) => (
                    422,
                    "ValidationException",
                    invalid_assessment_identifier(&identifier),
                ),
                (true, false) => (404, "ResourceNotFoundException", assessment_not_found(id)),
                (true, true) => (200, "", String::new()),
            };
            assert_eq!(
                (answer.status, answer.error_code()),
                (status, code),
                "case {case:?} naming {}held id {id:?}: expected {status} {code:?}, got {} {:?} \
                 with {:?}",
                if held { "the " } else { "an un" },
                answer.status,
                answer.error_code(),
                answer.body
            );
            if status == 200 {
                let actual = answer.text("/AssessmentId");
                assert_eq!(
                    actual, id,
                    "case {case:?}: a well-formed ARN must serve the assessment it names, \
                     got {actual:?} in {:?}",
                    answer.body
                );
            } else {
                let actual = answer.message();
                assert_eq!(
                    actual, sentence,
                    "case {case:?} naming {id:?}: expected the refusal {sentence:?}, \
                     got {actual:?}"
                );
            }
        }
    }
}

/// RULE, the other half: the class each field is held to is the MEMBER's own published
/// one, not one shared across the service — so a character the assessment identifier's
/// `[a-zA-Z0-9-]` fields forbid is inside the wider `[\w+=/,.@-]` fields of the resource
/// ARN, and one and the same partition or region is malformed on the assessment read and
/// no refusal at all on the resource-policy surface.
#[tokio::test]
async fn each_arn_addressed_member_keeps_its_own_field_classes() {
    let router = emulator();

    // Rows differ along a character the resource-ARN classes admit and the assessment
    // identifier's do not, in each of the two fields both members constrain.
    for (case, partition, region) in [
        ("an underscore in the partition", "aws_x", REGION),
        ("a dot in the region", "aws", "eu.west.1"),
        ("a slash in the partition", "aws/x", REGION),
        ("an at sign in the region", "aws", "eu@west"),
    ] {
        let assessment = spelled_out_assessment_arn(partition, region, "", HELD_ASSESSMENT_ID);
        let answer = describe_assessment(&router, &assessment).await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (422, "ValidationException"),
            "case {case:?} on DescribeAssessment: outside this member's published field \
             class, got {} {:?} with {:?}",
            answer.status,
            answer.error_code(),
            answer.body
        );
        let actual = answer.message();
        let sentence = invalid_assessment_identifier(&assessment);
        assert_eq!(
            actual, sentence,
            "case {case:?} on DescribeAssessment: expected {sentence:?}, got {actual:?}"
        );

        let entity = format!(
            "arn:{partition}:{ARN_NAMESPACE}:{region}:{ACCOUNT}:\
             {CATALOG}/{ENTITY_TYPE}/{ENTITY_ID}"
        );
        let answer = get_resource_policy(&router, &entity).await;
        assert_eq!(
            (answer.status, answer.text("/Policy")),
            (200, POLICY.to_string()),
            "case {case:?} on GetResourcePolicy: inside {RESOURCE_ARN_PATTERN}, so the \
             policy of the resource the ARN names is served, got {} with {:?}",
            answer.status,
            answer.body
        );
    }
}
