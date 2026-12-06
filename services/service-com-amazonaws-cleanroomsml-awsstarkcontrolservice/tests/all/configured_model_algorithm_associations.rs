// SPDX-License-Identifier: CC0-1.0

//! The Clean Rooms ML configured model algorithm association, end to end over HTTP.
//!
//! The rule under test: `CreateConfiguredModelAlgorithmAssociation` associates a
//! configured model algorithm this regional endpoint holds with the collaboration the
//! membership in its path belongs to — the collaboration is READ from the membership Clean
//! Rooms persisted, never derived from the identifier the request carried — persisting
//! exactly what the request carried under an ARN it mints that nests the association under
//! that membership, so the reads of that association (its own, the collaboration's, the
//! membership-scoped list, the collaboration-scoped list and its tags) all compute their
//! answers from that one record; a membership or an algorithm this endpoint does not hold
//! is refused `ResourceNotFoundException` (404) instead.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. The memberships the cases associate under are created through Clean
//! Rooms' own `CreateCollaboration`/`CreateMembership` on the SAME engine, so an
//! association is only ever created under a membership that service really holds.
//!
//! The rows of each table differ along what the rule generalises over: which optional
//! members the create carries, how many tags there are, the name's and the description's
//! length, which membership and which collaboration the association lands in, and the
//! region the request is signed for.
//!
//! The membership's ML CONFIGURATION is tested here too, at the end of this file, because
//! it is the other resource of this service addressed by a membership alone and it is
//! driven through the same two-service harness: `PutMLConfiguration` assigns the one
//! configuration a membership holds, a second assignment replaces the location the first
//! carried, `GetMLConfiguration` reports that record and `DeleteMLConfiguration` releases
//! it. (It lives beside the association rather than in a suite of its own because this
//! crate still declares its suites by hand in `tests/all.rs`, which a fix may not edit.)

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::ops::types::MLOutputConfiguration;
use service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::state::{
    ComAmazonawsCleanroomsmlAwsstarkcontrolserviceState, MlConfiguration, RESOURCE_QUOTA,
};
use service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// The read of a configured model algorithm and the builder for one of that kind's ARNs,
// both defined once in the suite that owns that resource: the cases below drive the read to
// show the not-found wording is the KIND's and not one operation's.
use crate::configured_model_algorithm::{get_algorithm, unknown_arn};
// The HTTP harness every suite in this crate drives the router through, defined once in
// the sibling suite rather than copied here.
use crate::training_dataset_audience_model_lifecycle::{
    assert_member_round_trips, is_timestamp, label, signed_call, timestamp_seconds, unix_now,
    Answer,
};

/// The region the requests in this suite are signed for, unless a case signs for another.
const REGION: &str = "us-east-1";

/// A second endpoint, for the cases that pin that a Clean Rooms ML endpoint serves the
/// resources created under its own region and no others.
const OTHER_REGION: &str = "ap-northeast-1";

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`),
/// spelled out here rather than imported so a wrong account in the handler fails.
const ACCOUNT: &str = "000000000000";

/// Another account id, twelve digits as `AccountId` declares, for the privacy
/// configuration that allows two accounts to read a log.
const OTHER_ACCOUNT: &str = "210987654321";

/// An IAM role ARN matching `IamRoleArn`'s `^arn:aws[-a-z]*:iam::[0-9]{12}:role/.+$`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/CleanRoomsMLRole";

/// The largest `maxResults` `ListConfiguredModelAlgorithmAssociationsRequest$maxResults`
/// admits (`@range(min: 1, max: 100)`), spelled out rather than imported so a wrong
/// ceiling in the handler fails.
const MAX_RESULTS_CEILING: i64 = 100;

/// One emulator: a router carrying Clean Rooms ML and Clean Rooms over one shared engine.
///
/// Both services are registered because a Clean Rooms ML association is created under a
/// Clean Rooms membership: the membership a case associates under is the one Clean Rooms'
/// own create persisted, not a record written behind the handler's back.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_cleanrooms_awsbastioncontrolplaneservicelambda::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// One request to CLEAN ROOMS (not Clean Rooms ML): the SigV4 credential scope is the
/// routing key, so this one names `cleanrooms` where the sibling harness names
/// `cleanrooms-ml`.
async fn cleanrooms_call(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let host = format!("cleanrooms.{region}.amazonaws.com");
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/cleanrooms/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {path} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// A collaboration and a membership in it, both created through Clean Rooms in `region`.
/// Answers `(collaboration identifier, membership identifier)`.
pub(crate) async fn collaboration_with_membership(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
) -> (String, String) {
    let created = cleanrooms_call(
        router,
        region,
        "POST",
        "/collaborations",
        Some(json!({
            "name": name,
            "creatorDisplayName": "creator",
            "creatorMemberAbilities": ["CAN_QUERY"],
            "members": [],
            "queryLogStatus": "ENABLED",
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "CreateCollaboration {name:?} failed: {:?}",
        created.body
    );
    let collaboration = created.at("collaboration/id").as_str().unwrap().to_string();

    let joined = cleanrooms_call(
        router,
        region,
        "POST",
        "/memberships",
        Some(json!({
            "collaborationIdentifier": collaboration,
            "queryLogStatus": "ENABLED",
        })),
    )
    .await;
    assert_eq!(
        joined.status, 200,
        "CreateMembership in {collaboration} failed: {:?}",
        joined.body
    );
    let membership = joined.at("membership/id").as_str().unwrap().to_string();

    (collaboration, membership)
}

/// `CreateConfiguredModelAlgorithm` in `region`, answering the ARN it minted.
///
/// `pub(crate)` because an association is created from an algorithm, and the sibling suite
/// that drives the inference-job start needs a real association in a collaboration.
pub(crate) async fn create_algorithm(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
) -> String {
    let created = signed_call(
        router,
        region,
        "POST",
        "/configured-model-algorithms",
        Some(json!({ "name": name, "roleArn": ROLE_ARN })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "CreateConfiguredModelAlgorithm {name:?} failed: {:?}",
        created.body
    );
    created
        .at("configuredModelAlgorithmArn")
        .as_str()
        .unwrap()
        .to_string()
}

/// `CreateConfiguredModelAlgorithmAssociation` under `membership`, through `region`'s
/// endpoint. `pub(crate)` for the same reason as [`create_algorithm`].
pub(crate) async fn create_association(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    request: Value,
) -> Answer {
    signed_call(
        router,
        region,
        "POST",
        &format!("/memberships/{membership}/configured-model-algorithm-associations"),
        Some(request),
    )
    .await
}

async fn get_association(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    arn: &str,
) -> Answer {
    signed_call(
        router,
        region,
        "GET",
        &format!(
            "/memberships/{membership}/configured-model-algorithm-associations/{}",
            label(arn)
        ),
        None,
    )
    .await
}

async fn get_collaboration_association(
    router: &MultiServiceRouter,
    region: &str,
    collaboration: &str,
    arn: &str,
) -> Answer {
    signed_call(
        router,
        region,
        "GET",
        &format!(
            "/collaborations/{collaboration}/configured-model-algorithm-associations/{}",
            label(arn)
        ),
        None,
    )
    .await
}

async fn list_associations(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    query: &str,
) -> Answer {
    signed_call(
        router,
        region,
        "GET",
        &format!("/memberships/{membership}/configured-model-algorithm-associations{query}"),
        None,
    )
    .await
}

async fn list_collaboration_associations(
    router: &MultiServiceRouter,
    region: &str,
    collaboration: &str,
) -> Answer {
    signed_call(
        router,
        region,
        "GET",
        &format!("/collaborations/{collaboration}/configured-model-algorithm-associations"),
        None,
    )
    .await
}

async fn list_tags(router: &MultiServiceRouter, region: &str, arn: &str) -> Answer {
    signed_call(router, region, "GET", &format!("/tags/{}", label(arn)), None).await
}

/// The association ARNs a list answered, in the order it answered them.
fn listed_arns(answer: &Answer, member: &str) -> Vec<String> {
    answer.body[member]
        .as_array()
        .unwrap_or_else(|| panic!("a list must return a {member} list: {:?}", answer.body))
        .iter()
        .map(|summary| {
            summary["configuredModelAlgorithmAssociationArn"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The tag set an answer reports, ordered so two answers compare by content.
fn reported_tags(answer: &Answer) -> BTreeMap<String, String> {
    answer
        .at("tags")
        .as_object()
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// True when `value` is the `ConfiguredModelAlgorithmAssociationArn` of an association
/// created under `membership` in `region`, from that shape's pattern
/// `^arn:aws[-a-z]*:cleanrooms-ml:[-a-z0-9]+:[0-9]{12}:membership/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/configured-model-algorithm-association/[-a-zA-Z0-9_/.]+$`.
///
/// Checked here rather than through the crate's own predicate, so a wrong predicate
/// cannot make this test pass.
fn is_association_arn(value: &str, membership: &str, region: &str) -> bool {
    let prefix = format!(
        "arn:aws:cleanrooms-ml:{region}:{ACCOUNT}:membership/{membership}/\
         configured-model-algorithm-association/"
    );
    let Some(id) = value.strip_prefix(&prefix) else {
        return false;
    };
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | '.'))
}

/// A `privacyConfiguration` whose policies name `receivers` for `policies`: the shape is
/// `PrivacyConfiguration$policies` (`trainedModels`, `trainedModelExports`,
/// `trainedModelInferenceJobs`), from
/// `smithy_query(query="shape", shape="PrivacyConfigurationPolicies")`.
fn privacy_configuration(policies: Value) -> Value {
    json!({ "policies": policies })
}

/// `CreateConfiguredModelAlgorithmAssociation` persists what it was given under the
/// collaboration its membership belongs to, and every read of the association computes its
/// answer from that one record.
#[tokio::test]
async fn a_created_association_is_reported_from_what_was_stored() {
    let router = emulator();
    // Two memberships in two different collaborations, so a reported collaboration can
    // only have come from the membership the create named.
    let (collaboration_a, membership_a) =
        collaboration_with_membership(&router, REGION, "assoc-collab-a").await;
    let (collaboration_b, membership_b) =
        collaboration_with_membership(&router, REGION, "assoc-collab-b").await;
    assert_ne!(
        collaboration_a, collaboration_b,
        "the two seeded collaborations must be distinct: {collaboration_a} {collaboration_b}"
    );
    let algorithm = create_algorithm(&router, REGION, "cma-for-associations").await;
    let other_algorithm = create_algorithm(&router, REGION, "cma-second").await;

    let longest_name = "n".repeat(63);
    let longest_description = "d".repeat(255);
    let many_tags: Value = json!((0..5)
        .map(|index| (format!("key-{index}"), json!(format!("value-{index}"))))
        .collect::<serde_json::Map<String, Value>>());

    // Each row: the case name, the membership (hence the collaboration) it lands in, and
    // the request body.
    let cases: Vec<(&str, &str, &str, Value)> = vec![
        (
            "only the required members",
            &membership_a,
            &collaboration_a,
            json!({ "name": "assoc-minimal", "configuredModelAlgorithmArn": algorithm }),
        ),
        (
            "a one-character name and a description",
            &membership_a,
            &collaboration_a,
            json!({
                "name": "a",
                "configuredModelAlgorithmArn": algorithm,
                "description": "the shortest name NameString admits",
            }),
        ),
        (
            "the longest name and description the model admits",
            &membership_a,
            &collaboration_a,
            json!({
                "name": longest_name,
                "configuredModelAlgorithmArn": algorithm,
                "description": longest_description,
            }),
        ),
        (
            "a privacy configuration naming one policy",
            &membership_b,
            &collaboration_b,
            json!({
                "name": "assoc-privacy-one",
                "configuredModelAlgorithmArn": algorithm,
                "privacyConfiguration": privacy_configuration(json!({
                    "trainedModels": {
                        // `LogsConfigurationPolicyList` is bounded @length(min: 1, max: 5)
                        // and `LogsConfigurationPolicy$allowedAccountIds` likewise.
                        "containerLogs": [{
                            "allowedAccountIds": [ACCOUNT],
                            // Named because the model DEFAULTS `logType` to `ALL`, so the
                            // read reports it whether or not the create sent it.
                            "logType": "ALL",
                        }],
                    },
                })),
            }),
        ),
        (
            "a privacy configuration naming every policy, and tags",
            &membership_b,
            &collaboration_b,
            json!({
                "name": "assoc-privacy-all",
                "configuredModelAlgorithmArn": other_algorithm,
                "description": "every optional member present",
                "privacyConfiguration": privacy_configuration(json!({
                    "trainedModels": {
                        "containerLogs": [{
                            "allowedAccountIds": [ACCOUNT],
                            // Catalog: model shape `LogType` (ALL | ERROR_SUMMARY).
                            "logType": "ERROR_SUMMARY",
                            "filterPattern": "ERROR",
                        }],
                        // Catalog: model shape `NoiseLevelType`
                        // (HIGH | MEDIUM | LOW | NONE).
                        "containerMetrics": { "noiseLevel": "MEDIUM" },
                        // `TrainedModelArtifactMaxSizeUnitType` admits only GB, and the
                        // value is @range(min: 0.01, max: 100.0).
                        "maxArtifactSize": { "unit": "GB", "value": 100.0 },
                    },
                    "trainedModelExports": {
                        // `TrainedModelExportsMaxSizeValue` is @range(min: 0.01, max: 50.0).
                        "maxSize": { "unit": "GB", "value": 0.01 },
                        // Catalog: model shape `TrainedModelExportFileType`
                        // (MODEL | OUTPUT).
                        "filesToExport": ["MODEL", "OUTPUT"],
                    },
                    "trainedModelInferenceJobs": {
                        "containerLogs": [{
                            "allowedAccountIds": [ACCOUNT, OTHER_ACCOUNT],
                            "logType": "ALL",
                        }],
                        "maxOutputSize": { "unit": "GB", "value": 2.5 },
                    },
                })),
                "tags": many_tags,
            }),
        ),
        (
            "one tag and nothing else optional",
            &membership_b,
            &collaboration_b,
            json!({
                "name": "assoc-one-tag",
                "configuredModelAlgorithmArn": algorithm,
                "tags": { "owner": "clean-rooms-ml" },
            }),
        ),
    ];

    let mut minted: Vec<String> = Vec::new();
    for (case, membership, collaboration, request) in &cases {
        let before = unix_now();
        let created = create_association(&router, REGION, membership, (*request).clone()).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected 200, got {} with {:?}",
            created.status, created.body
        );
        let arn = created
            .at("configuredModelAlgorithmAssociationArn")
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            is_association_arn(&arn, membership, REGION),
            "case {case:?}: expected an association ARN nested under {membership} in \
             {REGION}, got {arn:?}"
        );
        assert!(
            !minted.contains(&arn),
            "case {case:?}: each create must mint a name of its own, got {arn:?} again"
        );
        minted.push(arn.clone());

        // The association's own read reports every member the create carried, the
        // membership it was created under and the collaboration that membership belongs
        // to — which this case never sent.
        let read = get_association(&router, REGION, membership, &arn).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: GetConfiguredModelAlgorithmAssociation answered {} with {:?}",
            read.status, read.body
        );
        for (member, expected) in request.as_object().unwrap() {
            if member == "tags" {
                continue;
            }
            assert_member_round_trips(case, member, expected, &read.at(member));
        }
        assert_eq!(
            read.at("configuredModelAlgorithmAssociationArn")
                .as_str()
                .unwrap_or_default(),
            arn,
            "case {case:?}: the read must report the ARN the create minted, got {:?}",
            read.at("configuredModelAlgorithmAssociationArn")
        );
        assert_eq!(
            read.at("membershipIdentifier").as_str().unwrap_or_default(),
            *membership,
            "case {case:?}: expected membership {membership}, got {:?}",
            read.at("membershipIdentifier")
        );
        assert_eq!(
            read.at("collaborationIdentifier")
                .as_str()
                .unwrap_or_default(),
            *collaboration,
            "case {case:?}: expected the membership's collaboration {collaboration}, got {:?}",
            read.at("collaborationIdentifier")
        );
        for member in ["createTime", "updateTime"] {
            let reported = read.at(member);
            assert!(
                is_timestamp(&reported),
                "case {case:?}: {member} must be a modelled timestamp, got {reported:?}"
            );
            let seconds = timestamp_seconds(&reported);
            assert!(
                seconds >= before - 1.0 && seconds <= unix_now() + 1.0,
                "case {case:?}: {member} {seconds} is outside the window the create ran in"
            );
        }
        // An optional member the create omitted is reported absent rather than invented.
        for member in ["description", "privacyConfiguration"] {
            if request.get(member).is_none() {
                assert_eq!(
                    read.at(member),
                    Value::Null,
                    "case {case:?}: {member} was never sent but is reported as {:?}",
                    read.at(member)
                );
            }
        }

        // The tags the create carried are the association's own, reported by its read and
        // by `ListTagsForResource` — one copy, two readers.
        let expected_tags: BTreeMap<String, String> = request
            .get("tags")
            .and_then(Value::as_object)
            .map(|tags| {
                tags.iter()
                    .map(|(key, value)| {
                        (key.clone(), value.as_str().unwrap_or_default().to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            reported_tags(&read),
            expected_tags,
            "case {case:?}: the read reported tags {:?}",
            read.at("tags")
        );
        let tags = list_tags(&router, REGION, &arn).await;
        assert_eq!(
            tags.status, 200,
            "case {case:?}: ListTagsForResource answered {} with {:?}",
            tags.status, tags.body
        );
        assert_eq!(
            reported_tags(&tags),
            expected_tags,
            "case {case:?}: ListTagsForResource reported {:?}",
            tags.at("tags")
        );

        // The collaboration's own read sees the same record, plus the account of the
        // member that created it.
        let collaboration_read =
            get_collaboration_association(&router, REGION, collaboration, &arn).await;
        assert_eq!(
            collaboration_read.status, 200,
            "case {case:?}: GetCollaborationConfiguredModelAlgorithmAssociation answered {} \
             with {:?}",
            collaboration_read.status, collaboration_read.body
        );
        assert_eq!(
            collaboration_read.at("name"),
            read.at("name"),
            "case {case:?}: the two reads of one record disagree on name"
        );
        assert_eq!(
            collaboration_read.at("configuredModelAlgorithmArn"),
            read.at("configuredModelAlgorithmArn"),
            "case {case:?}: the two reads of one record disagree on the algorithm"
        );
        assert_eq!(
            collaboration_read
                .at("creatorAccountId")
                .as_str()
                .unwrap_or_default(),
            ACCOUNT,
            "case {case:?}: expected creator account {ACCOUNT}, got {:?}",
            collaboration_read.at("creatorAccountId")
        );
    }

    // Each list reports exactly the associations of the scope it was asked about, in the
    // one stable order the store's ARN keys give.
    for (membership, collaboration) in [
        (&membership_a, &collaboration_a),
        (&membership_b, &collaboration_b),
    ] {
        let expected: Vec<String> = cases
            .iter()
            .zip(&minted)
            .filter(|((_, case_membership, _, _), _)| *case_membership == membership)
            .map(|(_, arn)| arn.clone())
            .collect();

        let listed = list_associations(&router, REGION, membership, "").await;
        assert_eq!(
            listed.status, 200,
            "case membership {membership}: ListConfiguredModelAlgorithmAssociations answered \
             {} with {:?}",
            listed.status, listed.body
        );
        assert_eq!(
            listed_arns(&listed, "configuredModelAlgorithmAssociations"),
            expected,
            "case membership {membership}: expected {expected:?}, got {:?}",
            listed.body
        );

        let collaboration_listed =
            list_collaboration_associations(&router, REGION, collaboration).await;
        assert_eq!(
            collaboration_listed.status, 200,
            "case collaboration {collaboration}: the collaboration-scoped list answered {} \
             with {:?}",
            collaboration_listed.status, collaboration_listed.body
        );
        assert_eq!(
            listed_arns(
                &collaboration_listed,
                "collaborationConfiguredModelAlgorithmAssociations"
            ),
            expected,
            "case collaboration {collaboration}: expected {expected:?}, got {:?}",
            collaboration_listed.body
        );
    }
}

/// The membership-scoped list pages in ARN order: every page size from one to more than
/// the membership holds walks the same records once, and a membership holding none is an
/// empty list rather than a refusal.
#[tokio::test]
async fn the_membership_list_pages_in_arn_order() {
    let router = emulator();
    let (_, membership) = collaboration_with_membership(&router, REGION, "assoc-paging").await;
    let (_, empty_membership) = collaboration_with_membership(&router, REGION, "assoc-empty").await;
    let algorithm = create_algorithm(&router, REGION, "cma-for-paging").await;

    let mut all: Vec<String> = Vec::new();
    for index in 0..5 {
        let created = create_association(
            &router,
            REGION,
            &membership,
            json!({
                "name": format!("paged-{index}"),
                "configuredModelAlgorithmArn": algorithm,
            }),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "seeding association {index} failed: {:?}",
            created.body
        );
        all.push(
            created
                .at("configuredModelAlgorithmAssociationArn")
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    all.sort();

    for page_size in [1i64, 2, 3, 5, 6, MAX_RESULTS_CEILING] {
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let query = match &token {
                Some(token) => format!("?maxResults={page_size}&nextToken={}", label(token)),
                None => format!("?maxResults={page_size}"),
            };
            let page = list_associations(&router, REGION, &membership, &query).await;
            assert_eq!(
                page.status, 200,
                "case maxResults={page_size}: expected 200, got {} with {:?}",
                page.status, page.body
            );
            let arns = listed_arns(&page, "configuredModelAlgorithmAssociations");
            assert!(
                arns.len() as i64 <= page_size,
                "case maxResults={page_size}: a page carried {} rows",
                arns.len()
            );
            seen.extend(arns);
            token = page.at("nextToken").as_str().map(ToString::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            seen, all,
            "case maxResults={page_size}: expected {all:?}, got {seen:?}"
        );
    }

    let empty = list_associations(&router, REGION, &empty_membership, "").await;
    assert_eq!(
        empty.status, 200,
        "case a membership holding none: expected 200, got {} with {:?}",
        empty.status, empty.body
    );
    assert_eq!(
        listed_arns(&empty, "configuredModelAlgorithmAssociations"),
        Vec::<String>::new(),
        "case a membership holding none: expected an empty list, got {:?}",
        empty.body
    );

    // A token this list never issued is refused rather than silently serving page one.
    let refused = list_associations(
        &router,
        REGION,
        &membership,
        "?nextToken=not-an-association-arn",
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "case a token this list never issued: expected 400, got {} with {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "ValidationException",
        "case a token this list never issued: expected ValidationException, got {:?}",
        refused.body
    );
}

/// A create whose membership or whose algorithm this endpoint holds no record for is the
/// modelled `ResourceNotFoundException` (404), naming the kind of resource that was not
/// found and the identifier the request carried — and it persists nothing.
#[tokio::test]
async fn a_create_naming_a_resource_this_endpoint_does_not_hold_is_refused() {
    let router = emulator();
    let (_, membership) = collaboration_with_membership(&router, REGION, "assoc-refusals").await;
    let (_, other_region_membership) =
        collaboration_with_membership(&router, OTHER_REGION, "assoc-other-region").await;
    let algorithm = create_algorithm(&router, REGION, "cma-for-refusals").await;
    let other_region_algorithm =
        create_algorithm(&router, OTHER_REGION, "cma-other-region").await;

    // A `UUID` no Clean Rooms membership was ever created for.
    let unknown_membership = "deadbeef-1111-4222-8333-444444444444";
    // A well-formed `ConfiguredModelAlgorithmArn` naming an algorithm nothing minted.
    let unknown_algorithm = unknown_arn(
        "aws",
        REGION,
        ACCOUNT,
        "00000000-0000-4000-8000-000000000000",
    );

    // Each row: the case, the region the create is signed for, the membership and the
    // algorithm ARN it names, and the message the refusal must carry. The sentence is the
    // KIND's: a membership that was not found is reported `<kind> <id> does not exist.`,
    // and a configured model algorithm `<kind>: <arn> not found.`
    let cases: Vec<(&str, &str, String, String, String)> = vec![
        (
            "a membership no Clean Rooms membership exists for",
            REGION,
            unknown_membership.to_string(),
            algorithm.clone(),
            format!("Membership {unknown_membership} does not exist."),
        ),
        (
            "a membership created in another region",
            REGION,
            other_region_membership.clone(),
            algorithm.clone(),
            format!("Membership {other_region_membership} does not exist."),
        ),
        (
            "an algorithm nothing minted",
            REGION,
            membership.clone(),
            unknown_algorithm.clone(),
            format!("Configured Model Algorithm: {unknown_algorithm} not found."),
        ),
        (
            "an algorithm created in another region",
            REGION,
            membership.clone(),
            other_region_algorithm.clone(),
            format!("Configured Model Algorithm: {other_region_algorithm} not found."),
        ),
        (
            "this region's algorithm, through the other region's endpoint",
            OTHER_REGION,
            other_region_membership.clone(),
            algorithm.clone(),
            format!("Configured Model Algorithm: {algorithm} not found."),
        ),
    ];

    for (case, region, case_membership, case_algorithm, message) in &cases {
        let refused = create_association(
            &router,
            region,
            case_membership,
            json!({
                "name": "assoc-refused",
                "configuredModelAlgorithmArn": case_algorithm,
            }),
        )
        .await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected 404, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            refused.body
        );
        assert_eq!(
            refused.at("message").as_str().unwrap_or_default(),
            *message,
            "case {case:?}: expected the refusal to say {message:?}, got {:?}",
            refused.at("message")
        );
    }

    // Nothing was persisted by any of the refusals: both memberships still hold none.
    for (region, scope) in [(REGION, &membership), (OTHER_REGION, &other_region_membership)] {
        let listed = list_associations(&router, region, scope, "").await;
        assert_eq!(
            listed_arns(&listed, "configuredModelAlgorithmAssociations"),
            Vec::<String>::new(),
            "case membership {scope}: a refused create persisted a record: {:?}",
            listed.body
        );
    }
}

/// An association is addressed by its ARN AND the scope in the path: a read through
/// another membership, another collaboration or another region's endpoint is the modelled
/// `ResourceNotFoundException` (404) rather than the record.
#[tokio::test]
async fn an_association_is_only_read_through_its_own_scope() {
    let router = emulator();
    let (collaboration, membership) =
        collaboration_with_membership(&router, REGION, "assoc-scopes").await;
    let (other_collaboration, other_membership) =
        collaboration_with_membership(&router, REGION, "assoc-other-scope").await;
    let algorithm = create_algorithm(&router, REGION, "cma-for-scopes").await;

    let created = create_association(
        &router,
        REGION,
        &membership,
        json!({ "name": "assoc-scoped", "configuredModelAlgorithmArn": algorithm }),
    )
    .await;
    assert_eq!(created.status, 200, "the create failed: {:?}", created.body);
    let arn = created
        .at("configuredModelAlgorithmAssociationArn")
        .as_str()
        .unwrap()
        .to_string();

    let expected_message =
        format!("Configured Model Algorithm Association: {arn} not found.");
    // Each row: the case, and the answer a read outside the association's own scope gave.
    let cases: Vec<(&str, Answer)> = vec![
        (
            "its own read, through another membership",
            get_association(&router, REGION, &other_membership, &arn).await,
        ),
        (
            "its own read, through another region's endpoint",
            get_association(&router, OTHER_REGION, &membership, &arn).await,
        ),
        (
            "the collaboration read, through another collaboration",
            get_collaboration_association(&router, REGION, &other_collaboration, &arn).await,
        ),
        (
            "the collaboration read, through another region's endpoint",
            get_collaboration_association(&router, OTHER_REGION, &collaboration, &arn).await,
        ),
    ];

    for (case, answer) in &cases {
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected 404, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.at("message").as_str().unwrap_or_default(),
            expected_message,
            "case {case:?}: expected the refusal to say {expected_message:?}, got {:?}",
            answer.at("message")
        );
    }

    // Its own scope still reads it back: the refusals above changed nothing.
    let read = get_association(&router, REGION, &membership, &arn).await;
    assert_eq!(
        read.status, 200,
        "the association must still read back in its own scope, got {} with {:?}",
        read.status, read.body
    );
    assert_eq!(
        read.at("collaborationIdentifier").as_str().unwrap_or_default(),
        collaboration,
        "the association must still report its own collaboration, got {:?}",
        read.at("collaborationIdentifier")
    );
}

/// The longest `ConfiguredModelAlgorithmArn` the model admits, from that shape's
/// `@length(min: 20, max: 2048)`
/// (`smithy_query(query="shape", shape="ConfiguredModelAlgorithmArn")`).
const ALGORITHM_ARN_CEILING: usize = 2048;

/// A `ConfiguredModelAlgorithmArn` naming nothing: every part of it is a row's own, and
/// each one satisfies that shape's pattern
/// `^arn:aws[-a-z]*:cleanrooms-ml:[-a-z0-9]+:[0-9]{12}:configured-model-algorithm/[-a-zA-Z0-9_/.]+$`.
/// The rows below build theirs through `unknown_arn`, the sibling suite's one builder for
/// that shape.
///
/// The `ResourceNotFoundException` wording belongs to the KIND of resource that was looked
/// for, not to the operation that looked for it, and the identifier it states is the one
/// the request carried, character for character.
///
/// So the configured-model-algorithm kind is reported `Configured Model Algorithm: <arn>
/// not found.` wherever an algorithm is resolved — by
/// `CreateConfiguredModelAlgorithmAssociation`, which resolves the algorithm it is asked to
/// associate, exactly as by `GetConfiguredModelAlgorithm`, which resolves the one it is
/// asked about — whatever the shape of the ARN; its ASSOCIATION is reported the same way;
/// and the kinds this service words the other way (a membership among them) keep
/// `<Kind> <identifier> does not exist.`, so one refusal path serves both wordings.
///
/// The rows differ along what the rule generalises over: the form and the length of the
/// resource id, the partition, the account and the region the ARN names, and the operation
/// the lookup runs under.
#[tokio::test]
async fn a_not_found_refusal_is_worded_for_the_kind_and_echoes_the_requested_identifier() {
    let router = emulator();
    let (_, membership) = collaboration_with_membership(&router, REGION, "assoc-wording").await;
    // One real algorithm, so every miss below is a miss on a store that holds a record.
    let present = create_algorithm(&router, REGION, "cma-present-for-wording").await;

    // An id that fills the ARN out to the model's length ceiling exactly.
    let ceiling_prefix = unknown_arn("aws", REGION, ACCOUNT, "");
    let longest = unknown_arn(
        "aws",
        REGION,
        ACCOUNT,
        &"z".repeat(ALGORITHM_ARN_CEILING - ceiling_prefix.len()),
    );

    let cases: Vec<(&str, String)> = vec![
        (
            "thirty-two hex characters and no dashes",
            unknown_arn("aws", REGION, ACCOUNT, "0123456789abcdef0123456789abcdef"),
        ),
        (
            "a UUID this emulator never minted",
            unknown_arn("aws", REGION, ACCOUNT, "7f8e9d0c-1b2a-4c3d-8e5f-60718293a4b5"),
        ),
        (
            "the single-character id the pattern admits",
            unknown_arn("aws", REGION, ACCOUNT, "a"),
        ),
        (
            "a nested id of the dots, slashes and underscores the pattern admits",
            unknown_arn("aws", REGION, ACCOUNT, "team.ml/algorithms_v2/trainer.3"),
        ),
        ("an id filling the model's length ceiling", longest),
        (
            "another account's algorithm",
            unknown_arn("aws", REGION, OTHER_ACCOUNT, "cma-of-another-account"),
        ),
        (
            "another region's algorithm",
            unknown_arn("aws", OTHER_REGION, ACCOUNT, "cma-of-another-region"),
        ),
        (
            "another partition's algorithm",
            unknown_arn(
                "aws-us-gov",
                "us-gov-west-1",
                ACCOUNT,
                "cma-of-another-partition",
            ),
        ),
        (
            "the persisted algorithm's own id under another account",
            unknown_arn(
                "aws",
                REGION,
                OTHER_ACCOUNT,
                present.rsplit('/').next().unwrap_or_default(),
            ),
        ),
    ];

    for (case, arn) in &cases {
        // The kind's sentence, with the ARN the request carried as its only variable part.
        let expected = format!("Configured Model Algorithm: {arn} not found.");

        // Each operation that resolves an algorithm answers that one sentence.
        let refusals = [
            (
                "CreateConfiguredModelAlgorithmAssociation",
                create_association(
                    &router,
                    REGION,
                    &membership,
                    json!({ "name": "assoc-wording", "configuredModelAlgorithmArn": arn }),
                )
                .await,
            ),
            (
                "GetConfiguredModelAlgorithm",
                get_algorithm(&router, REGION, arn).await,
            ),
        ];

        for (operation, refused) in &refusals {
            assert_eq!(
                refused.status, 404,
                "case {case:?} through {operation}: expected 404, got {} with {:?}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_code(),
                "ResourceNotFoundException",
                "case {case:?} through {operation}: expected ResourceNotFoundException, \
                 got {:?}",
                refused.body
            );
            assert_eq!(
                refused.at("message").as_str().unwrap_or_default(),
                expected,
                "case {case:?} through {operation}: expected the refusal to say \
                 {expected:?}, got {:?}",
                refused.at("message")
            );
        }
    }

    // The kinds this service words the other way, through the same refusal path: the
    // sentence changes with the KIND, never with the operation.
    let unknown_membership = "11111111-2222-4333-8444-555555555555";
    let unknown_association = format!(
        "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/{membership}/\
         configured-model-algorithm-association/00000000000000000000000000000000"
    );
    let other_wording: Vec<(&str, String, Answer)> = vec![
        (
            "a membership no Clean Rooms membership exists for",
            format!("Membership {unknown_membership} does not exist."),
            create_association(
                &router,
                REGION,
                unknown_membership,
                json!({ "name": "assoc-wording", "configuredModelAlgorithmArn": present }),
            )
            .await,
        ),
        (
            "an association nothing minted",
            format!("Configured Model Algorithm Association: {unknown_association} not found."),
            get_association(&router, REGION, &membership, &unknown_association).await,
        ),
    ];

    for (case, expected, refused) in &other_wording {
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected 404, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            refused.body
        );
        assert_eq!(
            refused.at("message").as_str().unwrap_or_default(),
            *expected,
            "case {case:?}: expected the refusal to say {expected:?}, got {:?}",
            refused.at("message")
        );
    }

    // None of the refusals persisted anything, and the algorithm every one of them was
    // measured against is still associable: the refusal is about the lookup, not a blanket
    // one.
    let listed = list_associations(&router, REGION, &membership, "").await;
    assert_eq!(
        listed_arns(&listed, "configuredModelAlgorithmAssociations"),
        Vec::<String>::new(),
        "a refused create persisted a record: {:?}",
        listed.body
    );
    let created = create_association(
        &router,
        REGION,
        &membership,
        json!({ "name": "assoc-wording-control", "configuredModelAlgorithmArn": present }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the persisted algorithm must still be associable, got {} with {:?}",
        created.status, created.body
    );
    let arn = created
        .at("configuredModelAlgorithmAssociationArn")
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        listed_arns(
            &list_associations(&router, REGION, &membership, "").await,
            "configuredModelAlgorithmAssociations"
        ),
        vec![arn],
        "the one association created must be the only one listed"
    );
}

// --- the membership's ML configuration ---------------------------------------------

/// One `MLOutputConfiguration`: `roleArn` is required and `destination` optional, and a
/// destination carries one `S3ConfigMap` whose `s3Uri` matches `^s3://.+$`
/// (`smithy_query(query="shape", shape="MLOutputConfiguration,Destination,S3ConfigMap")`).
fn ml_output_location(role_arn: &str, s3_uri: Option<&str>) -> Value {
    match s3_uri {
        Some(uri) => json!({
            "roleArn": role_arn,
            "destination": { "s3Destination": { "s3Uri": uri } },
        }),
        None => json!({ "roleArn": role_arn }),
    }
}

async fn put_ml_configuration(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    output_location: Value,
) -> Answer {
    signed_call(
        router,
        region,
        "PUT",
        &format!("/memberships/{membership}/ml-configurations"),
        Some(json!({ "defaultOutputLocation": output_location })),
    )
    .await
}

async fn get_ml_configuration(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
) -> Answer {
    signed_call(
        router,
        region,
        "GET",
        &format!("/memberships/{membership}/ml-configurations"),
        None,
    )
    .await
}

async fn delete_ml_configuration(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
) -> Answer {
    signed_call(
        router,
        region,
        "DELETE",
        &format!("/memberships/{membership}/ml-configurations"),
        None,
    )
    .await
}

/// Assert `answer` is the refusal a membership holding no ML configuration is answered
/// with: `ResourceNotFoundException` (404) naming the membership the request carried.
fn assert_no_ml_configuration(case: &str, membership: &str, answer: &Answer) {
    assert_eq!(
        (answer.status, answer.error_code()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: a membership holding no ML configuration must be refused as not \
         found, got {} with {:?}",
        answer.status,
        answer.body
    );
    let stated = answer.at("message").as_str().unwrap_or_default().to_string();
    assert!(
        stated.contains(membership),
        "case {case:?}: the refusal must name the membership {membership:?} it holds no \
         configuration for, got {stated:?}"
    );
}

/// A membership holds AT MOST ONE ML configuration: the assignment round-trips through the
/// read, a second assignment replaces the location the first carried under the same
/// `createTime`, the delete releases it, and a membership holding none is refused
/// `ResourceNotFoundException` (404) by both the read and the delete.
///
/// The rows differ along the two locations assigned — whether each names a destination,
/// which Amazon S3 URI it names and which role it carries — so no handler can serve one
/// shape of output configuration, and along the membership each lands in.
#[tokio::test]
async fn a_memberships_ml_configuration_is_assigned_read_replaced_and_released() {
    let router = emulator();

    for (case, first, second) in [
        (
            "destination-then-another-destination",
            ml_output_location(ROLE_ARN, Some("s3://ml-output/first/")),
            ml_output_location(ROLE_ARN, Some("s3://ml-output/second/")),
        ),
        (
            "role-only-then-destination",
            ml_output_location(
                &format!("arn:aws:iam::{ACCOUNT}:role/service-role/reader"),
                None,
            ),
            ml_output_location(
                &format!("arn:aws:iam::{OTHER_ACCOUNT}:role/writer"),
                Some("s3://another-bucket/runs"),
            ),
        ),
        (
            "destination-then-role-only",
            ml_output_location(ROLE_ARN, Some("s3://bucket.with.dots/deep/path/under/it")),
            ml_output_location(ROLE_ARN, None),
        ),
    ] {
        let (_, membership) = collaboration_with_membership(&router, REGION, case).await;

        let before = get_ml_configuration(&router, REGION, &membership).await;
        assert_no_ml_configuration(case, &membership, &before);

        let opened = unix_now();
        let assigned = put_ml_configuration(&router, REGION, &membership, first.clone()).await;
        assert_eq!(
            assigned.status, 200,
            "case {case:?}: expected the assignment of {first:?} to be accepted, got {} with \
             {:?}",
            assigned.status, assigned.body
        );

        let reported = get_ml_configuration(&router, REGION, &membership).await;
        assert_eq!(
            reported.status, 200,
            "case {case:?}: expected the assigned configuration to be reported, got {} with \
             {:?}",
            reported.status, reported.body
        );
        assert_eq!(
            reported.at("membershipIdentifier").as_str().unwrap_or_default(),
            membership,
            "case {case:?}: expected the configuration of membership {membership:?}, got {:?}",
            reported.body
        );
        assert_member_round_trips(
            case,
            "defaultOutputLocation",
            &first,
            &reported.at("defaultOutputLocation"),
        );
        for member in ["createTime", "updateTime"] {
            assert!(
                is_timestamp(&reported.at(member)),
                "case {case:?}: expected {member} to be a modelled timestamp, got {:?}",
                reported.at(member)
            );
        }
        let created = timestamp_seconds(&reported.at("createTime"));
        assert!(
            created >= opened - 1.0,
            "case {case:?}: expected createTime at or after the assignment, got {created} \
             against {opened}"
        );

        let replaced = put_ml_configuration(&router, REGION, &membership, second.clone()).await;
        assert_eq!(
            replaced.status, 200,
            "case {case:?}: expected the assignment of {second:?} to replace the first, got {} \
             with {:?}",
            replaced.status, replaced.body
        );
        let after = get_ml_configuration(&router, REGION, &membership).await;
        assert_member_round_trips(
            case,
            "defaultOutputLocation",
            &second,
            &after.at("defaultOutputLocation"),
        );
        assert_eq!(
            timestamp_seconds(&after.at("createTime")),
            created,
            "case {case:?}: a replacement must keep the createTime of the first assignment, \
             got {:?}",
            after.at("createTime")
        );
        assert!(
            timestamp_seconds(&after.at("updateTime")) >= created,
            "case {case:?}: expected updateTime at or after createTime, got {:?} against \
             {created}",
            after.at("updateTime")
        );

        // Another region's endpoint holds nothing for this membership: a Clean Rooms ML
        // endpoint reports what was assigned through its own region and nothing else.
        assert_no_ml_configuration(
            case,
            &membership,
            &get_ml_configuration(&router, OTHER_REGION, &membership).await,
        );

        let released = delete_ml_configuration(&router, REGION, &membership).await;
        assert_eq!(
            released.status, 200,
            "case {case:?}: expected the configuration to be released, got {} with {:?}",
            released.status, released.body
        );
        assert_no_ml_configuration(
            case,
            &membership,
            &get_ml_configuration(&router, REGION, &membership).await,
        );
        assert_no_ml_configuration(
            case,
            &membership,
            &delete_ml_configuration(&router, REGION, &membership).await,
        );
    }
}

/// The configuration belongs to a membership, so one Clean Rooms does not hold is nothing
/// to configure: the assignment is refused and persists nothing, which the read after it
/// asserts. `PutMLConfiguration` models no not-found error, so the refusal is the modelled
/// `ValidationException` (400) naming the membership the request carried.
///
/// The rows differ along why the membership resolves to nothing: it was never created, and
/// it was created at another region's endpoint.
#[tokio::test]
async fn an_ml_configuration_is_refused_for_a_membership_clean_rooms_does_not_hold() {
    let router = emulator();
    let (_, elsewhere) =
        collaboration_with_membership(&router, OTHER_REGION, "ml-configuration-elsewhere").await;

    for (case, membership) in [
        ("never created", "11111111-2222-4333-8444-555555555555".to_string()),
        ("created at another endpoint", elsewhere),
    ] {
        let refused = put_ml_configuration(
            &router,
            REGION,
            &membership,
            ml_output_location(ROLE_ARN, Some("s3://unreachable/")),
        )
        .await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, "ValidationException"),
            "case {case:?}: expected the assignment to be refused as invalid, got {} with {:?}",
            refused.status,
            refused.body
        );
        let stated = refused.at("message").as_str().unwrap_or_default().to_string();
        assert!(
            stated.contains(&membership),
            "case {case:?}: the refusal must name the membership {membership:?}, got {stated:?}"
        );
        assert_no_ml_configuration(
            case,
            &membership,
            &get_ml_configuration(&router, REGION, &membership).await,
        );
    }
}

/// Whether the service access role an output configuration carries may WRITE the Amazon S3
/// location it names is decided by the ACCOUNT's own records — the role's identity policies and
/// the destination bucket's policy — so an endpoint carrying neither IAM nor an object store to
/// ask establishes nothing about that write and refuses nothing: every assignment here is
/// accepted and reported back, whichever role and destination it carries. A service access role
/// is routinely provisioned out of band, so refusing on evidence this emulator does not have
/// would deny a call AWS permits.
///
/// The rows span the forms a destination takes — a prefix, a bucket root, a deep path, a value
/// naming no Amazon S3 location at all, and no destination at all — and the role ARNs that name
/// them. The DECISION itself, over roles and bucket policies the owning services hold, is
/// `core/router/tests/all/cleanroomsml_ml_configuration_output_write_access.rs`, which needs
/// those services mounted.
#[tokio::test]
async fn an_output_location_nothing_can_be_asked_about_is_assigned() {
    let router = emulator();

    for (case, role_arn, s3_uri) in [
        ("a prefix", ROLE_ARN.to_string(), Some("s3://ml-unasked/runs/")),
        (
            "a bucket root under a role beneath a path",
            format!("arn:aws:iam::{ACCOUNT}:role/service-role/writer"),
            Some("s3://ml-unasked"),
        ),
        (
            "a deep path",
            ROLE_ARN.to_string(),
            Some("s3://bucket.with.dots/deep/path/under/it"),
        ),
        (
            // `S3Path`'s pattern is `^s3://.+$`, which admits an authority Amazon S3 holds no
            // bucket under: there is no location to decide a write for.
            "a value that names no Amazon S3 location",
            ROLE_ARN.to_string(),
            Some("s3://Not-A-Bucket/runs/"),
        ),
        (
            "no destination at all",
            format!("arn:aws:iam::{OTHER_ACCOUNT}:role/writer"),
            None,
        ),
    ] {
        let (_, membership) = collaboration_with_membership(&router, REGION, case).await;
        let location = ml_output_location(&role_arn, s3_uri);

        let assigned = put_ml_configuration(&router, REGION, &membership, location.clone()).await;
        assert_eq!(
            assigned.status, 200,
            "case {case:?}: nothing establishes that {location:?} cannot be written, so the \
             assignment must be accepted, got {} with {:?}",
            assigned.status, assigned.body
        );
        assert_member_round_trips(
            case,
            "defaultOutputLocation",
            &location,
            &get_ml_configuration(&router, REGION, &membership)
                .await
                .at("defaultOutputLocation"),
        );
    }
}

/// One emulator carrying both services over one shared engine, with the handle to that
/// engine: the store the handlers read is the store a case fills or seeds.
///
/// `pub(crate)` because the sibling suites of this integration-test crate address
/// membership-scoped resources through the same two-service fixture rather than copying
/// it.
pub(crate) fn two_service_emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_cleanrooms_awsbastioncontrolplaneservicelambda::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// How many ML configurations the store holds.
fn held_ml_configurations(engine: &engine::InMemoryEngine) -> usize {
    engine
        .state::<ComAmazonawsCleanroomsmlAwsstarkcontrolserviceState>()
        .lock()
        .ml_configurations
        .len()
}

/// The ML configuration store is bounded: an assignment that would add ANOTHER record past
/// the bound is refused — `PutMLConfiguration` models no `ServiceQuotaExceededException`, so
/// the refusal is the modelled `ValidationException` (400), the same answer
/// `CreateTrainingDataset` gives past the same bound — while a REPLACEMENT of a
/// configuration the store already holds adds no record and is accepted at the bound, and
/// releasing one frees room for exactly one more.
#[tokio::test]
async fn the_ml_configuration_store_is_bounded() {
    let (router, engine) = two_service_emulator();
    let (_, first) = collaboration_with_membership(&router, REGION, "ml-quota-first").await;
    let (_, second) = collaboration_with_membership(&router, REGION, "ml-quota-second").await;

    // Fill the store to one short of its bound. The records are written straight into the
    // store the handler reads, so the case does not depend on how many memberships another
    // service's own bound admits.
    {
        let state = engine.state::<ComAmazonawsCleanroomsmlAwsstarkcontrolserviceState>();
        let mut store = state.lock();
        for index in 0..RESOURCE_QUOTA - 1 {
            let membership = format!("{index:08x}-1111-4222-8333-{index:012x}");
            store.ml_configurations.insert(
                (REGION.to_string(), membership.clone()),
                MlConfiguration {
                    membership_identifier: membership,
                    region: REGION.to_string(),
                    default_output_location: MLOutputConfiguration {
                        destination: None,
                        role_arn: ROLE_ARN.to_string(),
                    },
                    create_time: SystemTime::UNIX_EPOCH,
                    update_time: SystemTime::UNIX_EPOCH,
                },
            );
        }
    }

    let at_the_bound = put_ml_configuration(
        &router,
        REGION,
        &first,
        ml_output_location(ROLE_ARN, Some("s3://ml-quota/first/")),
    )
    .await;
    assert_eq!(
        at_the_bound.status, 200,
        "the assignment that fills the store to its bound must be accepted, got {} with {:?}",
        at_the_bound.status, at_the_bound.body
    );
    assert_eq!(
        held_ml_configurations(&engine),
        RESOURCE_QUOTA,
        "the store must hold exactly {RESOURCE_QUOTA} configurations once it is full"
    );

    let refused = put_ml_configuration(
        &router,
        REGION,
        &second,
        ml_output_location(ROLE_ARN, Some("s3://ml-quota/second/")),
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "ValidationException"),
        "an assignment past the bound must be refused, got {} with {:?}",
        refused.status,
        refused.body
    );
    assert_eq!(
        held_ml_configurations(&engine),
        RESOURCE_QUOTA,
        "a refused assignment must add nothing: the store must still hold {RESOURCE_QUOTA}"
    );
    assert_no_ml_configuration(
        "refused past the bound",
        &second,
        &get_ml_configuration(&router, REGION, &second).await,
    );

    // A replacement adds no record, so the bound does not stand in its way.
    let replacement = ml_output_location(ROLE_ARN, Some("s3://ml-quota/first-replaced/"));
    let replaced = put_ml_configuration(&router, REGION, &first, replacement.clone()).await;
    assert_eq!(
        replaced.status, 200,
        "a replacement at the bound must be accepted, got {} with {:?}",
        replaced.status, replaced.body
    );
    assert_member_round_trips(
        "replaced at the bound",
        "defaultOutputLocation",
        &replacement,
        &get_ml_configuration(&router, REGION, &first)
            .await
            .at("defaultOutputLocation"),
    );

    // Releasing one record frees room for exactly one more.
    let released = delete_ml_configuration(&router, REGION, &first).await;
    assert_eq!(
        released.status, 200,
        "releasing a configuration must succeed, got {} with {:?}",
        released.status, released.body
    );
    let accepted = put_ml_configuration(
        &router,
        REGION,
        &second,
        ml_output_location(ROLE_ARN, Some("s3://ml-quota/second/")),
    )
    .await;
    assert_eq!(
        accepted.status, 200,
        "with room freed the next assignment must succeed, got {} with {:?}",
        accepted.status, accepted.body
    );
}

/// `DeleteConfiguredModelAlgorithmAssociation` on `arn`, addressed under `membership` through
/// `region`'s endpoint — the two `@httpLabel`s of that operation's binding.
async fn delete_association(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    arn: &str,
) -> Answer {
    signed_call(
        router,
        region,
        "DELETE",
        &format!(
            "/memberships/{membership}/configured-model-algorithm-associations/{}",
            label(arn)
        ),
        None,
    )
    .await
}

/// `DeleteConfiguredModelAlgorithm` on `arn`, through `region`'s endpoint.
async fn delete_algorithm(router: &MultiServiceRouter, region: &str, arn: &str) -> Answer {
    signed_call(
        router,
        region,
        "DELETE",
        &format!("/configured-model-algorithms/{}", label(arn)),
        None,
    )
    .await
}

/// How one row addresses the delete of an association: the membership it names and the
/// endpoint it is signed for.
struct DeleteAddress {
    case: &'static str,
    /// Whether the row addresses the association under its OWN membership.
    own_membership: bool,
    region: &'static str,
    /// Whether the row's ARN is the association's own, or one naming no record at all.
    own_arn: bool,
    /// The status that delete must answer.
    status: u16,
}

/// An association is removed only by a delete that addresses it where it LIVES: under its own
/// membership, through the endpoint of the region it was created in, by the ARN Clean Rooms ML
/// minted. Anything else is the modelled `ResourceNotFoundException` and leaves the record
/// exactly as it was; the removal takes away only the association it names.
#[tokio::test]
async fn an_association_is_removed_only_by_a_delete_that_addresses_it_where_it_lives() {
    const ROWS: &[DeleteAddress] = &[
        DeleteAddress {
            case: "another membership of the same region",
            own_membership: false,
            region: REGION,
            own_arn: true,
            status: 404,
        },
        DeleteAddress {
            case: "another region's endpoint",
            own_membership: true,
            region: OTHER_REGION,
            own_arn: true,
            status: 404,
        },
        DeleteAddress {
            case: "an ARN naming no association at all",
            own_membership: true,
            region: REGION,
            own_arn: false,
            status: 404,
        },
        // The one address that removes it, last so the rows before it have a record to leave
        // alone.
        DeleteAddress {
            case: "its own membership, through its own region",
            own_membership: true,
            region: REGION,
            own_arn: true,
            status: 200,
        },
    ];

    let router = emulator();
    let (_, membership) = collaboration_with_membership(&router, REGION, "assoc-delete").await;
    let (_, other_membership) =
        collaboration_with_membership(&router, REGION, "assoc-delete-other").await;
    let algorithm = create_algorithm(&router, REGION, "assoc-delete-algorithm").await;

    // Two associations under the one membership, so a removal that takes the wrong record away
    // is visible.
    let mut arns = Vec::new();
    for name in ["assoc-delete-target", "assoc-delete-sibling"] {
        let created = create_association(
            &router,
            REGION,
            &membership,
            json!({"configuredModelAlgorithmArn": algorithm, "name": name}),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "the association {name:?} must be created, got {} with {:?}",
            created.status, created.body
        );
        arns.push(
            created
                .at("configuredModelAlgorithmAssociationArn")
                .as_str()
                .expect("a created association answers its ARN")
                .to_string(),
        );
    }
    let target = arns[0].clone();
    let sibling = arns[1].clone();
    let absent = format!(
        "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:membership/{membership}/\
         configured-model-algorithm-association/00000000-0000-0000-0000-000000000000"
    );

    for row in ROWS {
        let case = row.case;
        let addressed_membership = if row.own_membership {
            membership.clone()
        } else {
            other_membership.clone()
        };
        let addressed_arn = if row.own_arn {
            target.clone()
        } else {
            absent.clone()
        };
        let answered =
            delete_association(&router, row.region, &addressed_membership, &addressed_arn).await;
        assert_eq!(
            answered.status, row.status,
            "case {case:?}: expected HTTP {} from the delete, got {} with {:?}",
            row.status, answered.status, answered.body
        );
        if row.status != 200 {
            assert_eq!(
                answered.error_code(),
                "ResourceNotFoundException",
                "case {case:?}: expected the modelled not-found refusal, got {:?}",
                answered.body
            );
            // ...and the record it did not address is still there.
            let held = get_association(&router, REGION, &membership, &target).await;
            assert_eq!(
                held.status, 200,
                "case {case:?}: expected the association to survive a delete addressed \
                 elsewhere, got {} with {:?}",
                held.status, held.body
            );
        }
    }

    // The removal took away exactly the association it named: the read of it is the kind's own
    // not-found refusal, while its sibling under the same membership is still reported and is
    // the one the membership's listing carries.
    let gone = get_association(&router, REGION, &membership, &target).await;
    assert_eq!(
        (gone.status, gone.error_code()),
        (404, "ResourceNotFoundException"),
        "the removed association must be reported gone, got {} with {:?}",
        gone.status,
        gone.body
    );
    let survivor = get_association(&router, REGION, &membership, &sibling).await;
    assert_eq!(
        survivor.status, 200,
        "the sibling association must survive, got {} with {:?}",
        survivor.status, survivor.body
    );
    let listed = listed_arns(&list_associations(&router, REGION, &membership, "").await, "configuredModelAlgorithmAssociations");
    assert_eq!(
        listed,
        vec![sibling.clone()],
        "the membership's listing must carry only the surviving association"
    );

    // A second delete of the same association is the same not-found refusal: the record it
    // asks about is no longer there.
    let again = delete_association(&router, REGION, &membership, &target).await;
    assert_eq!(
        (again.status, again.error_code()),
        (404, "ResourceNotFoundException"),
        "a repeated delete must answer the not-found refusal, got {} with {:?}",
        again.status,
        again.body
    );
}

/// A configured model algorithm is removed only once nothing is ASSOCIATED with it: a delete
/// while an association points at it is the modelled `ConflictException`, which names the
/// association so the caller knows what to remove first and leaves the algorithm exactly as it
/// was; with the association gone, the same delete removes it and the read of it is the kind's
/// own not-found refusal.
#[tokio::test]
async fn a_configured_model_algorithm_is_removed_only_once_nothing_is_associated_with_it() {
    let router = emulator();
    let (_, membership) = collaboration_with_membership(&router, REGION, "algo-delete").await;
    let associated = create_algorithm(&router, REGION, "algo-delete-associated").await;
    let unassociated = create_algorithm(&router, REGION, "algo-delete-unassociated").await;
    let created = create_association(
        &router,
        REGION,
        &membership,
        json!({"configuredModelAlgorithmArn": associated, "name": "algo-delete-assoc"}),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the association must be created, got {} with {:?}",
        created.status, created.body
    );
    let association = created
        .at("configuredModelAlgorithmAssociationArn")
        .as_str()
        .expect("a created association answers its ARN")
        .to_string();

    // An algorithm an association still points at cannot go.
    let refused = delete_algorithm(&router, REGION, &associated).await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (409, "ConflictException"),
        "an algorithm an association depends on must be refused, got {} with {:?}",
        refused.status,
        refused.body
    );
    let message = refused.at("message").as_str().unwrap_or_default().to_string();
    assert!(
        message.contains(&association),
        "the refusal must name the association that depends on the algorithm, got {message:?}"
    );
    let still_held = get_algorithm(&router, REGION, &associated).await;
    assert_eq!(
        still_held.status, 200,
        "a refused delete must leave the algorithm as it was, got {} with {:?}",
        still_held.status, still_held.body
    );

    // One nothing points at goes, and ONLY it: the read of it is the kind's own not-found
    // refusal while the other algorithm is still reported.
    let removed = delete_algorithm(&router, REGION, &unassociated).await;
    assert_eq!(
        removed.status, 200,
        "an algorithm nothing depends on must be removed, got {} with {:?}",
        removed.status, removed.body
    );
    let gone = get_algorithm(&router, REGION, &unassociated).await;
    assert_eq!(
        (
            gone.status,
            gone.error_code(),
            gone.at("message").as_str().unwrap_or_default().to_string(),
        ),
        (
            404,
            "ResourceNotFoundException",
            format!("Configured Model Algorithm: {unassociated} not found."),
        ),
        "the removed algorithm must be reported gone in the kind's own wording, got {} with \
         {:?}",
        gone.status,
        gone.body
    );
    assert_eq!(
        get_algorithm(&router, REGION, &associated).await.status,
        200,
        "the other algorithm must survive the removal"
    );

    // An ARN this endpoint never minted is the same refusal, and so is a repeat of the delete
    // that succeeded.
    for (case, arn) in [
        (
            "an ARN naming no algorithm",
            unknown_arn("aws", REGION, ACCOUNT, "never-minted"),
        ),
        ("the algorithm already removed", unassociated.clone()),
    ] {
        let answered = delete_algorithm(&router, REGION, &arn).await;
        assert_eq!(
            (answered.status, answered.error_code()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected the not-found refusal, got {} with {:?}",
            answered.status,
            answered.body
        );
    }

    // With the association removed, the algorithm it pointed at goes too.
    let released = delete_association(&router, REGION, &membership, &association).await;
    assert_eq!(
        released.status, 200,
        "the association must be removable, got {} with {:?}",
        released.status, released.body
    );
    let now_removable = delete_algorithm(&router, REGION, &associated).await;
    assert_eq!(
        now_removable.status, 200,
        "with nothing depending on it the algorithm must be removable, got {} with {:?}",
        now_removable.status, now_removable.body
    );
    assert_eq!(
        get_algorithm(&router, REGION, &associated).await.status,
        404,
        "the removed algorithm must be reported gone"
    );
}
