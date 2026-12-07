// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the ENTITY-TYPE NOUN SageMaker's lineage not-found refusals
//! name, over `QueryLineage`'s `StartArns` and `AddAssociation`'s two ends.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets.
//!
//! RULE: a refusal about a lineage-entity ARN that resolves to no entity names the entity
//! type of the resource KIND the submitted ARN's resource segment carries — the same noun
//! that kind's own reader words its not-found with — and never one kind-agnostic noun for
//! every kind. The recorded case (a deleted context queried through `QueryLineage`) is ONE
//! row of the table below: the rows differ along the entity kind, whether the ARN was never
//! created or created and then deleted, where the ARN sits in the request, and whether the
//! ARN is one this account could hold a resource under at all.

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{error_code, message, str_field, Emulator, ACCOUNT};

/// One lineage entity kind an `AssociationEntityArn` can name: the `<kind>` segment of its
/// ARN, the entity-type noun a not-found sentence about one carries, and the calls that
/// mint and release one.
struct Kind {
    /// The ARN's resource-kind segment.
    segment: &'static str,
    /// The noun the refusal names an ARN of this kind by.
    noun: &'static str,
    /// The `Create*` that mints one, the input member it takes the name in, and the output
    /// member carrying the minted ARN.
    create: &'static str,
    name_member: &'static str,
    arn_member: &'static str,
    /// The kind's own type member and a value for it, for the three kinds whose create
    /// requires a type and a `Source` beside the name; `None` for the two kinds created
    /// from their name alone (an experiment and a trial component).
    entity_type: Option<(&'static str, &'static str)>,
    /// The `Delete*` that releases one, and whether it addresses it by ARN rather than by
    /// the name the create took.
    delete: &'static str,
    delete_by_arn: bool,
}

/// Every lineage entity kind the refusals below can be asked about, with the noun each one
/// is named by.
///
/// Source for the kinds: `AssociationEntityArn`'s modelled pattern
/// (`smithy_query(query="shape", shape="AssociationEntityArn")` —
/// `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:(experiment|experiment-trial-component|artifact|action|context)/`),
/// which is what both operations' ARN members target, so these five are exactly the kinds a
/// request can carry. Source for each noun: the sentence that kind's OWN reader answers,
/// which this crate's `not_found_refusal_wording` and `not_found_message_fidelity` suites
/// pin for `DescribeArtifact`, `DescribeAction`, `DescribeContext`, `DescribeExperiment` and
/// `DescribeTrialComponent` — the trial component's noun is two words there, which is why
/// the noun is taken from the family rather than from the ARN segment's own spelling.
const KINDS: &[Kind] = &[
    Kind {
        segment: "artifact",
        noun: "Artifact",
        create: "CreateArtifact",
        name_member: "ArtifactName",
        arn_member: "ArtifactArn",
        entity_type: Some(("ArtifactType", "DataSet")),
        delete: "DeleteArtifact",
        delete_by_arn: true,
    },
    Kind {
        segment: "action",
        noun: "Action",
        create: "CreateAction",
        name_member: "ActionName",
        arn_member: "ActionArn",
        entity_type: Some(("ActionType", "ModelDeployment")),
        delete: "DeleteAction",
        delete_by_arn: false,
    },
    Kind {
        segment: "context",
        noun: "Context",
        create: "CreateContext",
        name_member: "ContextName",
        arn_member: "ContextArn",
        entity_type: Some(("ContextType", "Endpoint")),
        delete: "DeleteContext",
        delete_by_arn: false,
    },
    Kind {
        segment: "experiment",
        noun: "Experiment",
        create: "CreateExperiment",
        name_member: "ExperimentName",
        arn_member: "ExperimentArn",
        entity_type: None,
        delete: "DeleteExperiment",
        delete_by_arn: false,
    },
    Kind {
        segment: "experiment-trial-component",
        noun: "Trial component",
        create: "CreateTrialComponent",
        name_member: "TrialComponentName",
        arn_member: "TrialComponentArn",
        entity_type: None,
        delete: "DeleteTrialComponent",
        delete_by_arn: false,
    },
];

/// The noun a lineage refusal falls back to for an ARN carrying no entity kind at all: a
/// value naming no kind leaves nothing more specific to report.
const KIND_AGNOSTIC_NOUN: &str = "Resource";

/// The noun a lineage not-found sentence names the ARN `arn` by, read off the ARN the way
/// the rule states it: the noun of the kind its resource segment carries.
///
/// Shared with the suites that assert the same sentence for `AddAssociation`'s ends and for
/// `QueryLineage`'s start, so the expected noun is written once per kind.
pub(crate) fn lineage_entity_noun(arn: &str) -> &'static str {
    let kind = arn
        .splitn(6, ':')
        .nth(5)
        .and_then(|resource| resource.split('/').next())
        .unwrap_or_default();
    KINDS
        .iter()
        .find(|candidate| candidate.segment == kind)
        .map_or(KIND_AGNOSTIC_NOUN, |candidate| candidate.noun)
}

/// The sentence a lineage not-found refusal about `arn` must carry.
fn expected_sentence(arn: &str) -> String {
    format!("{} '{arn}' does not exist.", lineage_entity_noun(arn))
}

/// The body that mints one entity of this kind under `name`, with the members its create
/// requires beside the name.
fn create_body(kind: &Kind, name: &str) -> Value {
    let mut members = serde_json::Map::new();
    members.insert(kind.name_member.to_string(), json!(name));
    if let Some((type_member, type_value)) = kind.entity_type {
        members.insert(
            "Source".to_string(),
            json!({ "SourceUri": format!("s3://bucket/{name}") }),
        );
        members.insert(type_member.to_string(), json!(type_value));
    }
    Value::Object(members)
}

/// Mint one entity of `kind` in `region` under `name`, answering its ARN.
async fn create_entity(emulator: &Emulator, region: &str, kind: &Kind, name: &str) -> String {
    let (status, parsed) = emulator
        .call_in(region, kind.create, &create_body(kind, name))
        .await;
    assert_eq!(
        status, 200,
        "case {}/{name} in {region}: the create must succeed, got {status} with {parsed}",
        kind.segment
    );
    str_field(&parsed, kind.arn_member)
}

/// Release the entity of `kind` named `name` (ARN `arn`) in `region`.
async fn delete_entity(
    emulator: &Emulator,
    region: &str,
    kind: &Kind,
    name: &str,
    arn: &str,
) {
    let (member, value) = if kind.delete_by_arn {
        (kind.arn_member, arn)
    } else {
        (kind.name_member, name)
    };
    let mut members = serde_json::Map::new();
    members.insert(member.to_string(), json!(value));
    let body = Value::Object(members);
    let (status, parsed) = emulator.call_in(region, kind.delete, &body).await;
    assert_eq!(
        status, 200,
        "case {}/{name} in {region}: the delete must succeed, got {status} with {parsed}",
        kind.segment
    );
}

/// An ARN of `kind` in the shape this service mints, for an entity of `name`.
fn arn_of(region: &str, kind: &Kind, account: &str, partition: &str, name: &str) -> String {
    format!(
        "arn:{partition}:sagemaker:{region}:{account}:{}/{name}",
        kind.segment
    )
}

/// Require that `QueryLineage` refuses `arn` as its start with the sentence the rule words
/// for that ARN.
async fn assert_query_refusal(emulator: &Emulator, case: &str, region: &str, arn: &str) {
    let (status, parsed) = emulator
        .call_in(region, "QueryLineage", &json!({ "StartArns": [arn] }))
        .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a start naming no entity must be refused, got {status} with {parsed}"
    );
    assert_eq!(
        error_code(&parsed),
        "ResourceNotFound",
        "case {case:?}: expected ResourceNotFound, got {parsed}"
    );
    assert_eq!(
        message(&parsed),
        expected_sentence(arn),
        "case {case:?}: expected {:?}, got {parsed}",
        expected_sentence(arn)
    );
}

#[tokio::test]
async fn a_query_start_that_resolves_to_nothing_is_refused_by_the_arns_own_entity_kind() {
    let emulator = Emulator::new();

    // Rows: every entity kind a start ARN can name, in two Regions (a lineage entity is
    // regional, so the Region is an axis of the resolution), each asked about twice — for an
    // ARN nothing ever created and for one created and then deleted, which is the recorded
    // case. A stored entity in between proves the refusal is about the store and not about
    // the ARN's shape.
    for region in ["us-east-1", "eu-west-2"] {
        for kind in KINDS {
            let never = arn_of(
                region,
                kind,
                ACCOUNT,
                "aws",
                &format!("{}-never", kind.segment),
            );
            assert_query_refusal(
                &emulator,
                &format!("{}-never-created in {region}", kind.segment),
                region,
                &never,
            )
            .await;

            let name = format!("{}-gone", kind.segment.replace('-', ""));
            let arn = create_entity(&emulator, region, kind, &name).await;
            let (status, answered) = emulator
                .call_in(region, "QueryLineage", &json!({ "StartArns": [arn] }))
                .await;
            assert_eq!(
                status, 200,
                "case {}-stored in {region}: a stored start must be served, got {status} \
                 with {answered}",
                kind.segment
            );

            delete_entity(&emulator, region, kind, &name, &arn).await;
            assert_query_refusal(
                &emulator,
                &format!("{}-deleted in {region}", kind.segment),
                region,
                &arn,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn an_association_end_that_resolves_to_nothing_is_refused_by_the_arns_own_entity_kind() {
    let emulator = Emulator::new();
    let region = "us-east-1";

    // One stored end, so each row has an end that DOES resolve and the refusal is about the
    // other one.
    let stored = create_entity(&emulator, region, &KINDS[0], "association-end-present").await;

    // Rows: every entity kind, in each of the two positions `AddAssociation` resolves — the
    // source first, so a request naming one unknown end reports that end.
    for kind in KINDS {
        let absent = arn_of(
            region,
            kind,
            ACCOUNT,
            "aws",
            &format!("{}-absent-end", kind.segment),
        );
        for (position, source, destination) in [
            ("as-source", absent.clone(), stored.clone()),
            ("as-destination", stored.clone(), absent.clone()),
        ] {
            let case = format!("{}-{position}", kind.segment);
            let (status, parsed) = emulator
                .call_in(
                    region,
                    "AddAssociation",
                    &json!({ "SourceArn": source, "DestinationArn": destination }),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {case:?}: an end naming no entity must be refused, got {status} with \
                 {parsed}"
            );
            assert_eq!(
                error_code(&parsed),
                "ResourceNotFound",
                "case {case:?}: expected ResourceNotFound, got {parsed}"
            );
            assert_eq!(
                message(&parsed),
                expected_sentence(&absent),
                "case {case:?}: expected {:?}, got {parsed}",
                expected_sentence(&absent)
            );
        }
    }
}

#[tokio::test]
async fn the_noun_is_read_off_the_submitted_arn_whatever_else_the_arn_names() {
    let emulator = Emulator::new();
    let region = "us-east-1";

    // Rows differ along WHICH fixed segment of the ARN names something this account cannot
    // hold a resource under — another account, another partition, another Region — crossed
    // with every entity kind: none of those changes what KIND the caller asked about, so the
    // noun is the kind's in every row.
    for kind in KINDS {
        for (case, arn) in [
            (
                "another-account",
                arn_of(region, kind, "210987654321", "aws", "foreign-account"),
            ),
            (
                "another-partition",
                arn_of(region, kind, ACCOUNT, "aws-us-gov", "foreign-partition"),
            ),
            (
                "another-region",
                arn_of("eu-west-2", kind, ACCOUNT, "aws", "foreign-region"),
            ),
        ] {
            assert_query_refusal(
                &emulator,
                &format!("{}-{case}", kind.segment),
                region,
                &arn,
            )
            .await;
            assert_eq!(
                lineage_entity_noun(&arn),
                kind.noun,
                "case {case:?}: the noun must stay the kind's, got {:?}",
                lineage_entity_noun(&arn)
            );
        }
    }
}
