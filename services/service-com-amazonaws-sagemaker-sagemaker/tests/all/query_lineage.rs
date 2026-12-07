// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for SageMaker's `QueryLineage`: the READ that walks the ML Lineage
//! graph `AddAssociation` records between the lineage entities the `Create*` calls store.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets.
//!
//! The tests assert RULES over a TABLE of inputs rather than one recorded call:
//!
//! * a query reports the entities a breadth-first walk of the stored associations reaches
//!   from the `StartArns`, following an edge forwards for `Descendants`, backwards for
//!   `Ascendants` and either way for `Both`, each vertex carrying the type and lineage type
//!   of the entity its ARN names;
//! * `MaxDepth` bounds the walk at that many associations from the start;
//! * each member of `Filters` narrows the reported entities by one property of the ENTITY,
//!   with `Properties` matching ANY of the pairs it carries;
//! * `IncludeEdges` is what makes the traversed associations — and the entities on the path —
//!   part of the response, and `IncludeSource` what makes each entity's `Source` part of it;
//! * `MaxResults` plus `NextToken` walk the whole result set exactly once; and
//! * a start ARN naming no entity is refused with the modelled `ResourceNotFound`, and an
//!   input outside a documented constraint with HTTP 400 `ValidationException`, changing
//!   nothing.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use crate::inference_deployment_lifecycle::{
    error_code, f64_field, message, str_field, Emulator, ACCOUNT,
};
use crate::lineage_entity_noun_in_refusals::lineage_entity_noun;

/// Every member of the modelled `Direction` enum, in the order the model lists them
/// (`smithy_query(query="shape", shape="Direction")`, mirrored by the generated
/// `types::DIRECTION_VALUES`).
const DIRECTIONS: &[&str] = &["Both", "Ascendants", "Descendants"];

/// `QueryLineage` in `region` with `body`, requiring a 200.
async fn query(emulator: &Emulator, region: &str, body: &Value) -> Value {
    let (status, parsed) = emulator.call_in(region, "QueryLineage", body).await;
    assert_eq!(
        status, 200,
        "case {body} in {region}: QueryLineage must succeed, got {status} with {parsed}"
    );
    parsed
}

/// Call `target` in `region` and require a 200, returning the parsed output.
async fn ok_in(emulator: &Emulator, region: &str, target: &str, body: &Value) -> Value {
    let (status, parsed) = emulator.call_in(region, target, body).await;
    assert_eq!(
        status, 200,
        "case {target} in {region}: expected HTTP 200, got {status} with {parsed}"
    );
    parsed
}

/// The vertices a response carries, in the order it reports them. The member is always
/// present, so a response without it is a failure rather than an empty answer.
fn vertices(body: &Value) -> Vec<Value> {
    body.get("Vertices")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected a Vertices array in {body}"))
        .clone()
}

/// The ARNs a response reports as vertices, in order.
fn vertex_arns(body: &Value) -> Vec<String> {
    vertices(body)
        .iter()
        .map(|vertex| str_field(vertex, "Arn"))
        .collect()
}

/// The ARNs a response reports as vertices, as a SET: which entities a query reaches is the
/// walk's answer, while the order is the paging rule's business.
fn vertex_set(body: &Value) -> BTreeSet<String> {
    vertex_arns(body).into_iter().collect()
}

/// The edges a response carries, as the set of `(SourceArn, DestinationArn, AssociationType)`
/// triples it reports. The member is always present too.
fn edge_set(body: &Value) -> BTreeSet<(String, String, Option<String>)> {
    body.get("Edges")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected an Edges array in {body}"))
        .iter()
        .map(|edge| {
            (
                str_field(edge, "SourceArn"),
                str_field(edge, "DestinationArn"),
                edge.get("AssociationType")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )
        })
        .collect()
}

/// A set of ARNs, for comparing against what a response reported.
fn set(arns: &[&String]) -> BTreeSet<String> {
    arns.iter().map(|arn| (*arn).clone()).collect()
}

/// One lineage entity of the seeded graph as the test knows it.
#[derive(Debug, Clone)]
struct Entity {
    arn: String,
    /// The entity's own type, absent for the kind that models none (a trial component).
    entity_type: Option<String>,
    /// The member of the modelled `LineageType` enum this entity's kind is.
    lineage_type: String,
    /// The `SourceUri` of the entity's own source, absent for a trial component created
    /// directly, which has no job behind it.
    source_uri: Option<String>,
}

/// The graph every case below walks: a chain of four entities, one per kind an
/// `AssociationEntityArn` admits a create for, plus a branch off the root, so a walk has
/// depth to stop at and a branch to widen over.
///
/// ```text
///   root --Produced--> mid --ContributedTo--> leaf --AssociatedWith--> far
///     \--(no type)--> side
/// ```
struct Graph {
    /// An artifact, type `DataSet`, properties `{stage: raw}`.
    root: Entity,
    /// An action, type `ModelDeployment`, properties `{stage: fit}`.
    mid: Entity,
    /// A context, type `Endpoint`, properties `{tier: silver}`.
    leaf: Entity,
    /// A trial component: the one kind carrying neither a type of its own nor properties.
    far: Entity,
    /// A second artifact, type `Model`, properties `{stage: raw, tier: gold}`.
    side: Entity,
}

impl Graph {
    /// Every entity of the graph, so a case can name the whole walk's answer.
    fn all(&self) -> BTreeSet<String> {
        set(&[
            &self.root.arn,
            &self.mid.arn,
            &self.leaf.arn,
            &self.far.arn,
            &self.side.arn,
        ])
    }

    /// Each entity by ARN, so a vertex a response reports can be checked against what the
    /// create stored for it.
    fn by_arn(&self) -> BTreeMap<String, Entity> {
        [&self.root, &self.mid, &self.leaf, &self.far, &self.side]
            .into_iter()
            .map(|entity| (entity.arn.clone(), entity.clone()))
            .collect()
    }
}

/// Create the graph above in `region`, with `label` prefixing every entity name so two
/// graphs in one emulator cannot collide on a name.
async fn seed(emulator: &Emulator, region: &str, label: &str) -> Graph {
    let root_uri = format!("s3://bucket/{label}-root.csv");
    let root = Entity {
        arn: str_field(
            &ok_in(
                emulator,
                region,
                "CreateArtifact",
                &json!({
                    "ArtifactName": format!("{label}-root"),
                    "Source": { "SourceUri": root_uri },
                    "ArtifactType": "DataSet",
                    "Properties": { "stage": "raw" },
                }),
            )
            .await,
            "ArtifactArn",
        ),
        entity_type: Some("DataSet".to_string()),
        lineage_type: "Artifact".to_string(),
        source_uri: Some(root_uri.clone()),
    };

    let mid_uri = format!("s3://bucket/{label}-mid");
    let mid = Entity {
        arn: str_field(
            &ok_in(
                emulator,
                region,
                "CreateAction",
                &json!({
                    "ActionName": format!("{label}-mid"),
                    "Source": { "SourceUri": mid_uri },
                    "ActionType": "ModelDeployment",
                    "Properties": { "stage": "fit" },
                }),
            )
            .await,
            "ActionArn",
        ),
        entity_type: Some("ModelDeployment".to_string()),
        lineage_type: "Action".to_string(),
        source_uri: Some(mid_uri.clone()),
    };

    let leaf_uri = format!("s3://bucket/{label}-leaf");
    let leaf = Entity {
        arn: str_field(
            &ok_in(
                emulator,
                region,
                "CreateContext",
                &json!({
                    "ContextName": format!("{label}-leaf"),
                    "Source": { "SourceUri": leaf_uri },
                    "ContextType": "Endpoint",
                    "Properties": { "tier": "silver" },
                }),
            )
            .await,
            "ContextArn",
        ),
        entity_type: Some("Endpoint".to_string()),
        lineage_type: "Context".to_string(),
        source_uri: Some(leaf_uri.clone()),
    };

    let far = Entity {
        arn: str_field(
            &ok_in(
                emulator,
                region,
                "CreateTrialComponent",
                &json!({ "TrialComponentName": format!("{label}-far") }),
            )
            .await,
            "TrialComponentArn",
        ),
        // A trial component models no type of its own, and one created directly carries no
        // job source either.
        entity_type: None,
        lineage_type: "TrialComponent".to_string(),
        source_uri: None,
    };

    let side_uri = format!("s3://bucket/{label}-side.tar.gz");
    let side = Entity {
        arn: str_field(
            &ok_in(
                emulator,
                region,
                "CreateArtifact",
                &json!({
                    "ArtifactName": format!("{label}-side"),
                    "Source": { "SourceUri": side_uri },
                    "ArtifactType": "Model",
                    "Properties": { "stage": "raw", "tier": "gold" },
                }),
            )
            .await,
            "ArtifactArn",
        ),
        entity_type: Some("Model".to_string()),
        lineage_type: "Artifact".to_string(),
        source_uri: Some(side_uri.clone()),
    };

    // The last edge carries NO `AssociationType`, so a response has an edge that must report
    // none rather than a default.
    for (source, destination, association_type) in [
        (&root.arn, &mid.arn, Some("Produced")),
        (&mid.arn, &leaf.arn, Some("ContributedTo")),
        (&leaf.arn, &far.arn, Some("AssociatedWith")),
        (&root.arn, &side.arn, None),
    ] {
        let mut body = json!({ "SourceArn": source, "DestinationArn": destination });
        if let Some(association_type) = association_type {
            body["AssociationType"] = json!(association_type);
        }
        ok_in(emulator, region, "AddAssociation", &body).await;
    }

    Graph {
        root,
        mid,
        leaf,
        far,
        side,
    }
}

#[tokio::test]
async fn a_query_reports_the_entities_its_walk_reaches_in_the_requested_direction() {
    let emulator = Emulator::new();
    let region = "us-west-2";
    let graph = seed(&emulator, region, "walk").await;
    // An entity nothing is attached to, so one row can assert that a walk from it reaches
    // the start and nothing else.
    let lonely = str_field(
        &ok_in(
            &emulator,
            region,
            "CreateArtifact",
            &json!({
                "ArtifactName": "walk-lonely",
                "Source": { "SourceUri": "s3://bucket/walk-lonely.csv" },
                "ArtifactType": "DataSet",
            }),
        )
        .await,
        "ArtifactArn",
    );

    // Rows differ along what the rule generalises over: where the walk starts (each kind of
    // entity in the chain, and both ends of it), and the direction it follows — every member
    // of the modelled enum plus the request that names none.
    let cases: Vec<(String, Value, BTreeSet<String>)> = vec![
        (
            "descendants-from-the-root".to_string(),
            json!({ "StartArns": [graph.root.arn], "Direction": "Descendants" }),
            graph.all(),
        ),
        (
            "ascendants-from-the-root".to_string(),
            json!({ "StartArns": [graph.root.arn], "Direction": "Ascendants" }),
            set(&[&graph.root.arn]),
        ),
        (
            "both-from-the-root".to_string(),
            json!({ "StartArns": [graph.root.arn], "Direction": "Both" }),
            graph.all(),
        ),
        (
            // No `Direction`: the walk is restricted to neither side of the start.
            "no-direction-from-the-root".to_string(),
            json!({ "StartArns": [graph.root.arn] }),
            graph.all(),
        ),
        (
            "ascendants-from-the-far-end".to_string(),
            json!({ "StartArns": [graph.far.arn], "Direction": "Ascendants" }),
            set(&[&graph.far.arn, &graph.leaf.arn, &graph.mid.arn, &graph.root.arn]),
        ),
        (
            "descendants-from-the-far-end".to_string(),
            json!({ "StartArns": [graph.far.arn], "Direction": "Descendants" }),
            set(&[&graph.far.arn]),
        ),
        (
            "both-from-the-far-end".to_string(),
            json!({ "StartArns": [graph.far.arn], "Direction": "Both" }),
            graph.all(),
        ),
        (
            "descendants-from-the-middle".to_string(),
            json!({ "StartArns": [graph.mid.arn], "Direction": "Descendants" }),
            set(&[&graph.mid.arn, &graph.leaf.arn, &graph.far.arn]),
        ),
        (
            "ascendants-from-the-middle".to_string(),
            json!({ "StartArns": [graph.mid.arn], "Direction": "Ascendants" }),
            set(&[&graph.mid.arn, &graph.root.arn]),
        ),
        (
            "ascendants-from-the-branch".to_string(),
            json!({ "StartArns": [graph.side.arn], "Direction": "Ascendants" }),
            set(&[&graph.side.arn, &graph.root.arn]),
        ),
        (
            // An entity nothing is attached to is reached by the walk and nothing else is.
            "both-from-an-unconnected-entity".to_string(),
            json!({ "StartArns": [lonely] }),
            set(&[&lonely]),
        ),
        (
            // No starting point: nothing is connected to nothing, and the response reports
            // the EMPTY collections rather than omitting them.
            "no-start-arns".to_string(),
            json!({ "StartArns": [] }),
            BTreeSet::new(),
        ),
    ];

    let known = graph.by_arn();
    for (case, mut body, expected) in cases {
        body["MaxResults"] = json!(50);
        let answered = query(&emulator, region, &body).await;
        let reported = vertex_set(&answered);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the walk to reach {expected:?}, got {answered:?}"
        );
        // Edges are reported only where the request asks for them, and this table does not.
        assert_eq!(
            edge_set(&answered),
            BTreeSet::new(),
            "case {case:?}: no IncludeEdges means no edges, got {answered:?}"
        );
        for vertex in vertices(&answered) {
            let arn = str_field(&vertex, "Arn");
            let Some(entity) = known.get(&arn) else {
                continue;
            };
            assert_eq!(
                vertex.get("Type").and_then(Value::as_str),
                entity.entity_type.as_deref(),
                "case {case:?}: the vertex of {arn} reports its entity's own type, got {vertex:?}"
            );
            assert_eq!(
                vertex.get("LineageType").and_then(Value::as_str),
                Some(entity.lineage_type.as_str()),
                "case {case:?}: the vertex of {arn} reports its lineage type, got {vertex:?}"
            );
            // `IncludeSource` defaults to `False`, so no vertex carries a `Source` here.
            assert!(
                vertex.get("Source").is_none(),
                "case {case:?}: the vertex of {arn} must carry no Source, got {vertex:?}"
            );
        }
    }
}

#[tokio::test]
async fn max_depth_bounds_the_associations_the_walk_follows() {
    let emulator = Emulator::new();
    let region = "eu-west-1";
    let graph = seed(&emulator, region, "depth").await;

    // Rows: every depth from none walked to one past the chain's length, in each direction
    // that has a chain to walk, plus the request that names no `MaxDepth` at all.
    let descendants = [
        set(&[&graph.root.arn]),
        set(&[&graph.root.arn, &graph.mid.arn, &graph.side.arn]),
        set(&[
            &graph.root.arn,
            &graph.mid.arn,
            &graph.side.arn,
            &graph.leaf.arn,
        ]),
        graph.all(),
        graph.all(),
    ];
    let ascendants = [
        set(&[&graph.far.arn]),
        set(&[&graph.far.arn, &graph.leaf.arn]),
        set(&[&graph.far.arn, &graph.leaf.arn, &graph.mid.arn]),
        set(&[
            &graph.far.arn,
            &graph.leaf.arn,
            &graph.mid.arn,
            &graph.root.arn,
        ]),
        set(&[
            &graph.far.arn,
            &graph.leaf.arn,
            &graph.mid.arn,
            &graph.root.arn,
        ]),
    ];

    for (direction, start, expected_by_depth) in [
        ("Descendants", &graph.root.arn, &descendants),
        ("Ascendants", &graph.far.arn, &ascendants),
    ] {
        for (depth, expected) in expected_by_depth.iter().enumerate() {
            let case = format!("{direction}/MaxDepth={depth}");
            let answered = query(
                &emulator,
                region,
                &json!({
                    "StartArns": [start],
                    "Direction": direction,
                    "MaxDepth": depth,
                    "MaxResults": 50,
                }),
            )
            .await;
            assert_eq!(
                &vertex_set(&answered),
                expected,
                "case {case:?}: expected the walk to stop at {depth} association(s) \
                 ({expected:?}), got {answered:?}"
            );
        }

        // No `MaxDepth`: the walk runs to the modelled ceiling, which this graph is well
        // inside, so it reaches everything that direction can reach.
        let answered = query(
            &emulator,
            region,
            &json!({ "StartArns": [start], "Direction": direction, "MaxResults": 50 }),
        )
        .await;
        assert_eq!(
            &vertex_set(&answered),
            expected_by_depth
                .last()
                .expect("the table carries a deepest row"),
            "case {direction:?}: no MaxDepth walks as deep as this operation allows, \
             got {answered:?}"
        );
    }
}

#[tokio::test]
async fn each_filter_selects_only_the_entities_whose_own_property_matches() {
    let emulator = Emulator::new();
    let region = "ap-south-1";
    let graph = seed(&emulator, region, "filter").await;

    /// An instant every seeded entity was created after: the Unix epoch.
    const EPOCH: i64 = 0;
    /// An instant every seeded entity was created before: 2100-01-01T00:00:00Z. Used so the
    /// bounds are exercised without the test depending on how fast the host runs.
    const FAR_FUTURE: i64 = 4_102_444_800;

    // Rows: one per member of `QueryFilters`, each at a value that selects everything, a
    // value that selects some, and a value that selects nothing, plus two rows combining
    // members. The types and lineage types named are the ones the seeded entities hold and
    // the members of the modelled `LineageType` enum.
    let cases: Vec<(&str, Value, BTreeSet<String>)> = vec![
        ("no-filters", json!({}), graph.all()),
        (
            "types-one-value",
            json!({ "Types": ["DataSet"] }),
            set(&[&graph.root.arn]),
        ),
        (
            "types-two-values",
            json!({ "Types": ["DataSet", "Model"] }),
            set(&[&graph.root.arn, &graph.side.arn]),
        ),
        (
            "types-of-the-entity-at-the-chain-end",
            json!({ "Types": ["Endpoint"] }),
            set(&[&graph.leaf.arn]),
        ),
        (
            "types-nothing-holds",
            json!({ "Types": ["NoSuchType"] }),
            BTreeSet::new(),
        ),
        (
            "lineage-types-artifact",
            json!({ "LineageTypes": ["Artifact"] }),
            set(&[&graph.root.arn, &graph.side.arn]),
        ),
        (
            "lineage-types-action",
            json!({ "LineageTypes": ["Action"] }),
            set(&[&graph.mid.arn]),
        ),
        (
            "lineage-types-context",
            json!({ "LineageTypes": ["Context"] }),
            set(&[&graph.leaf.arn]),
        ),
        (
            "lineage-types-trial-component",
            json!({ "LineageTypes": ["TrialComponent"] }),
            set(&[&graph.far.arn]),
        ),
        (
            "lineage-types-three-of-four",
            json!({ "LineageTypes": ["Artifact", "Action", "Context"] }),
            set(&[
                &graph.root.arn,
                &graph.side.arn,
                &graph.mid.arn,
                &graph.leaf.arn,
            ]),
        ),
        (
            "properties-one-pair",
            json!({ "Properties": { "stage": "fit" } }),
            set(&[&graph.mid.arn]),
        ),
        (
            "properties-one-pair-two-holders",
            json!({ "Properties": { "stage": "raw" } }),
            set(&[&graph.root.arn, &graph.side.arn]),
        ),
        (
            // "If multiple pairs are provided, an entity is included in the results if it
            // matches ANY of the provided pairs" (`QueryFilters$Properties`).
            "properties-two-pairs-match-any",
            json!({ "Properties": { "stage": "fit", "tier": "silver" } }),
            set(&[&graph.mid.arn, &graph.leaf.arn]),
        ),
        (
            "properties-no-entity-holds",
            json!({ "Properties": { "stage": "archived" } }),
            BTreeSet::new(),
        ),
        (
            "created-after-the-epoch",
            json!({ "CreatedAfter": EPOCH }),
            graph.all(),
        ),
        (
            "created-before-the-epoch",
            json!({ "CreatedBefore": EPOCH }),
            BTreeSet::new(),
        ),
        (
            "created-before-the-far-future",
            json!({ "CreatedBefore": FAR_FUTURE }),
            graph.all(),
        ),
        (
            "created-after-the-far-future",
            json!({ "CreatedAfter": FAR_FUTURE }),
            BTreeSet::new(),
        ),
        (
            "modified-after-the-epoch",
            json!({ "ModifiedAfter": EPOCH }),
            graph.all(),
        ),
        (
            "modified-before-the-epoch",
            json!({ "ModifiedBefore": EPOCH }),
            BTreeSet::new(),
        ),
        (
            "modified-before-the-far-future",
            json!({ "ModifiedBefore": FAR_FUTURE }),
            graph.all(),
        ),
        (
            "modified-after-the-far-future",
            json!({ "ModifiedAfter": FAR_FUTURE }),
            BTreeSet::new(),
        ),
        (
            // Every member narrows the result, so two of them select what satisfies both.
            "types-and-lineage-types-together",
            json!({ "Types": ["DataSet", "Model"], "LineageTypes": ["Artifact"] }),
            set(&[&graph.root.arn, &graph.side.arn]),
        ),
        (
            "types-and-properties-that-no-entity-satisfies-together",
            json!({ "Types": ["DataSet"], "Properties": { "stage": "fit" } }),
            BTreeSet::new(),
        ),
    ];

    for (case, filters, expected) in &cases {
        let answered = query(
            &emulator,
            region,
            &json!({
                "StartArns": [graph.root.arn],
                "Direction": "Both",
                "Filters": filters,
                "MaxResults": 50,
            }),
        )
        .await;
        assert_eq!(
            &vertex_set(&answered),
            expected,
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
    }

    // A bound placed a second to either side of the instants an entity reports keeps that
    // entity on the expected side of it. The window is wider than the precision the
    // `awsJson1_1` epoch-seconds `Timestamp` carries, so these rows test the BOUND rather
    // than the rounding of one instant, and they need no two entities to be created an
    // observable time apart.
    let described = ok_in(
        &emulator,
        region,
        "DescribeArtifact",
        &json!({ "ArtifactArn": graph.root.arn }),
    )
    .await;
    let created = f64_field(&described, "CreationTime");
    let modified = f64_field(&described, "LastModifiedTime");
    for (case, member, bound, selects) in [
        ("created-before-a-second-later", "CreatedBefore", created + 1.0, true),
        ("created-after-a-second-earlier", "CreatedAfter", created - 1.0, true),
        ("created-before-a-second-earlier", "CreatedBefore", created - 1.0, false),
        ("created-after-a-second-later", "CreatedAfter", created + 1.0, false),
        ("modified-before-a-second-later", "ModifiedBefore", modified + 1.0, true),
        ("modified-after-a-second-earlier", "ModifiedAfter", modified - 1.0, true),
        ("modified-before-a-second-earlier", "ModifiedBefore", modified - 1.0, false),
        ("modified-after-a-second-later", "ModifiedAfter", modified + 1.0, false),
    ] {
        let mut filters = Map::new();
        filters.insert(member.to_string(), json!(bound));
        let answered = query(
            &emulator,
            region,
            &json!({
                "StartArns": [graph.root.arn],
                "Filters": Value::Object(filters),
                "MaxResults": 50,
            }),
        )
        .await;
        assert_eq!(
            vertex_set(&answered).contains(&graph.root.arn),
            selects,
            "case {case:?}: expected {member} {bound} to select the entity: {selects}, \
             got {answered:?}"
        );
    }
}

#[tokio::test]
async fn include_edges_reports_the_traversed_associations_and_the_entities_on_the_path() {
    let emulator = Emulator::new();
    let region = "us-east-2";
    let graph = seed(&emulator, region, "edges").await;

    let every_edge: BTreeSet<(String, String, Option<String>)> = [
        (
            graph.root.arn.clone(),
            graph.mid.arn.clone(),
            Some("Produced".to_string()),
        ),
        (
            graph.mid.arn.clone(),
            graph.leaf.arn.clone(),
            Some("ContributedTo".to_string()),
        ),
        (
            graph.leaf.arn.clone(),
            graph.far.arn.clone(),
            Some("AssociatedWith".to_string()),
        ),
        // Added without an `AssociationType`, so the edge reports none.
        (graph.root.arn.clone(), graph.side.arn.clone(), None),
    ]
    .into_iter()
    .collect();
    let first_hop: BTreeSet<(String, String, Option<String>)> = every_edge
        .iter()
        .filter(|(source, _, _)| source == &graph.root.arn)
        .cloned()
        .collect();

    // Rows differ along what the rule generalises over: how deep the walk goes, which
    // direction it follows, and whether a filter narrows the entities of interest — which,
    // with the associations asked for, still reports the entities on the path.
    let cases: Vec<(&str, Value, BTreeSet<String>, BTreeSet<_>)> = vec![
        (
            "the-whole-graph",
            json!({ "StartArns": [graph.root.arn], "IncludeEdges": true }),
            graph.all(),
            every_edge.clone(),
        ),
        (
            "one-association-deep",
            json!({
                "StartArns": [graph.root.arn],
                "Direction": "Descendants",
                "MaxDepth": 1,
                "IncludeEdges": true,
            }),
            set(&[&graph.root.arn, &graph.mid.arn, &graph.side.arn]),
            first_hop.clone(),
        ),
        (
            "no-association-deep",
            json!({ "StartArns": [graph.root.arn], "MaxDepth": 0, "IncludeEdges": true }),
            set(&[&graph.root.arn]),
            BTreeSet::new(),
        ),
        (
            // With the associations asked for, a query reports "not only the entities of
            // interest but also the Associations and lineage entities on the path".
            "a-filter-still-reports-the-path",
            json!({
                "StartArns": [graph.root.arn],
                "IncludeEdges": true,
                "Filters": { "LineageTypes": ["TrialComponent"] },
            }),
            graph.all(),
            every_edge.clone(),
        ),
        (
            // Without them, "only lineage entities that match your query" — and no edges.
            "the-same-filter-without-the-associations",
            json!({
                "StartArns": [graph.root.arn],
                "IncludeEdges": false,
                "Filters": { "LineageTypes": ["TrialComponent"] },
            }),
            set(&[&graph.far.arn]),
            BTreeSet::new(),
        ),
        (
            "ascendants-only",
            json!({
                "StartArns": [graph.far.arn],
                "Direction": "Ascendants",
                "IncludeEdges": true,
            }),
            set(&[
                &graph.far.arn,
                &graph.leaf.arn,
                &graph.mid.arn,
                &graph.root.arn,
            ]),
            every_edge
                .iter()
                .filter(|(_, destination, _)| destination != &graph.side.arn)
                .cloned()
                .collect(),
        ),
    ];

    for (case, mut body, expected_vertices, expected_edges) in cases {
        body["MaxResults"] = json!(50);
        let answered = query(&emulator, region, &body).await;
        assert_eq!(
            vertex_set(&answered),
            expected_vertices,
            "case {case:?}: expected the vertices {expected_vertices:?}, got {answered:?}"
        );
        assert_eq!(
            edge_set(&answered),
            expected_edges,
            "case {case:?}: expected the edges {expected_edges:?}, got {answered:?}"
        );
    }
}

#[tokio::test]
async fn include_source_reports_each_entitys_own_source_only_when_it_is_asked_for() {
    let emulator = Emulator::new();
    let region = "ca-central-1";
    let graph = seed(&emulator, region, "source").await;
    let known = graph.by_arn();

    // Rows: the member set, absent, and set to False — the documented default.
    for include_source in [Some(true), None, Some(false)] {
        let case = format!("IncludeSource={include_source:?}");
        let mut body = json!({ "StartArns": [graph.root.arn], "MaxResults": 50 });
        if let Some(include_source) = include_source {
            body["IncludeSource"] = json!(include_source);
        }
        let answered = query(&emulator, region, &body).await;
        assert_eq!(
            vertex_set(&answered),
            graph.all(),
            "case {case:?}: the walk reaches the whole graph either way, got {answered:?}"
        );
        for vertex in vertices(&answered) {
            let arn = str_field(&vertex, "Arn");
            let entity = known
                .get(&arn)
                .unwrap_or_else(|| panic!("case {case:?}: unexpected vertex {arn} in {answered}"));
            match include_source {
                Some(true) => {
                    let source = vertex
                        .get("Source")
                        .unwrap_or_else(|| panic!("case {case:?}: expected a Source in {vertex}"));
                    assert_eq!(
                        source.get("SourceUri").and_then(Value::as_str),
                        entity.source_uri.as_deref(),
                        "case {case:?}: the Source of {arn} is the one its create stored, \
                         got {source:?}"
                    );
                }
                _ => assert!(
                    vertex.get("Source").is_none(),
                    "case {case:?}: {arn} must carry no Source, got {vertex:?}"
                ),
            }
        }
    }
}

#[tokio::test]
async fn max_results_and_next_token_walk_every_vertex_once() {
    let emulator = Emulator::new();
    let region = "eu-central-1";
    let graph = seed(&emulator, region, "paging").await;
    let whole = graph.all();

    // Rows: a page size below, at and above the result set's size, in each direction that
    // reaches the whole graph, so the walk is exercised where it must and must not mint a
    // token.
    for page_size in [1usize, 2, whole.len(), whole.len() + 1] {
        for (direction, start) in [("Both", &graph.root.arn), ("Both", &graph.far.arn)] {
            let case = format!("page={page_size}/{direction}");
            let mut seen: Vec<String> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0usize;

            loop {
                let mut body = json!({
                    "StartArns": [start],
                    "Direction": direction,
                    "MaxResults": page_size,
                });
                if let Some(token) = &token {
                    body["NextToken"] = json!(token);
                }
                let answered = query(&emulator, region, &body).await;
                let page = vertex_arns(&answered);
                assert!(
                    page.len() <= page_size,
                    "case {case}: a page holds at most MaxResults, got {answered:?}"
                );
                seen.extend(page);
                pages += 1;
                assert!(
                    pages <= whole.len() + 1,
                    "case {case}: the walk must terminate, got {seen:?}"
                );
                match answered.get("NextToken").and_then(Value::as_str) {
                    Some(next) => token = Some(next.to_string()),
                    None => break,
                }
            }

            assert_eq!(
                seen.len(),
                whole.len(),
                "case {case}: the pages report every vertex exactly once, got {seen:?}"
            );
            let unique: BTreeSet<String> = seen.iter().cloned().collect();
            assert_eq!(
                unique, whole,
                "case {case}: the pages together are the whole result set, got {seen:?}"
            );
        }
    }
}

#[tokio::test]
async fn query_lineage_refuses_what_it_cannot_serve_and_changes_nothing() {
    let emulator = Emulator::new();
    let region = "us-east-1";
    let graph = seed(&emulator, region, "refusal").await;

    // An ARN inside `AssociationEntityArn`'s modelled pattern that names no entity this
    // account holds: the id of an artifact nothing created.
    let absent = format!(
        "arn:aws:sagemaker:{region}:{ACCOUNT}:artifact/{}",
        "0".repeat(32)
    );
    let token_of_the_whole_graph = {
        let page = query(
            &emulator,
            region,
            &json!({ "StartArns": [graph.root.arn], "MaxResults": 1 }),
        )
        .await;
        page.get("NextToken")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("expected a NextToken in {page}"))
            .to_string()
    };

    // Rows: the start naming no entity, then one outside each documented constraint —
    // `Direction` and `Filters.LineageTypes` outside their enums, `MaxDepth` and
    // `MaxResults` one past their published maxima (`range ..10` / `range ..50`),
    // `StartArns` one past `len 0..1`, `NextToken` one past `len 0..8192`, an ARN outside
    // `AssociationEntityArn`'s pattern, a token that names no boundary, and a token minted
    // against another result set.
    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "a-start-that-names-no-entity",
            json!({ "StartArns": [absent] }),
            "ResourceNotFound",
        ),
        (
            "direction-outside-the-enum",
            json!({ "StartArns": [graph.root.arn], "Direction": "Sideways" }),
            "ValidationException",
        ),
        (
            "lineage-type-outside-the-enum",
            json!({
                "StartArns": [graph.root.arn],
                "Filters": { "LineageTypes": ["Experiment"] },
            }),
            "ValidationException",
        ),
        (
            "max-depth-one-past-the-maximum",
            json!({ "StartArns": [graph.root.arn], "MaxDepth": 11 }),
            "ValidationException",
        ),
        (
            "max-results-one-past-the-maximum",
            json!({ "StartArns": [graph.root.arn], "MaxResults": 51 }),
            "ValidationException",
        ),
        (
            "two-start-arns",
            json!({ "StartArns": [graph.root.arn, graph.mid.arn] }),
            "ValidationException",
        ),
        (
            "next-token-one-past-the-maximum",
            json!({ "StartArns": [graph.root.arn], "NextToken": "a".repeat(8193) }),
            "ValidationException",
        ),
        (
            "a-start-outside-the-arn-pattern",
            json!({ "StartArns": ["not-an-arn"] }),
            "ValidationException",
        ),
        (
            "next-token-that-names-no-boundary",
            json!({ "StartArns": [graph.root.arn], "NextToken": "not-a-token" }),
            "ValidationException",
        ),
        (
            // A token minted against the whole graph names a vertex the filtered result set
            // does not hold, so it is refused rather than silently restarting the walk.
            "next-token-of-another-result-set",
            json!({
                "StartArns": [graph.root.arn],
                "NextToken": token_of_the_whole_graph,
                "Filters": { "LineageTypes": ["TrialComponent"] },
                "MaxResults": 1,
            }),
            "ValidationException",
        ),
    ];

    for (case, body, expected_code) in &cases {
        let (status, parsed) = emulator.call_in(region, "QueryLineage", body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: QueryLineage must be refused, got {status} with {parsed}"
        );
        assert_eq!(
            &error_code(&parsed),
            expected_code,
            "case {case:?}: expected {expected_code}, got {parsed}"
        );
    }

    // The refusals name the fact that stopped them: the lineage family's sentence for an
    // identifier nothing answers to — worded with the entity kind the start ARN itself names
    // (`lineage_entity_noun`) — and this operation's own for a token it cannot resolve.
    let (_, not_found) = emulator
        .call_in(region, "QueryLineage", &json!({ "StartArns": [absent] }))
        .await;
    assert_eq!(
        message(&not_found),
        format!("{} '{absent}' does not exist.", lineage_entity_noun(&absent)),
        "case \"a-start-that-names-no-entity\": got {not_found}"
    );
    let (_, bad_token) = emulator
        .call_in(
            region,
            "QueryLineage",
            &json!({ "StartArns": [graph.root.arn], "NextToken": "not-a-token" }),
        )
        .await;
    assert_eq!(
        message(&bad_token),
        "Invalid parameter: NextToken.",
        "case \"next-token-that-names-no-boundary\": got {bad_token}"
    );

    // Nothing the refusals touched changed: the graph still answers in full, and every
    // direction still reaches what it did.
    for direction in DIRECTIONS {
        let answered = query(
            &emulator,
            region,
            &json!({
                "StartArns": [graph.mid.arn],
                "Direction": direction,
                "MaxResults": 50,
            }),
        )
        .await;
        let expected = match *direction {
            "Ascendants" => set(&[&graph.mid.arn, &graph.root.arn]),
            "Descendants" => set(&[&graph.mid.arn, &graph.leaf.arn, &graph.far.arn]),
            _ => graph.all(),
        };
        assert_eq!(
            vertex_set(&answered),
            expected,
            "case {direction:?}: a refused call changed nothing, got {answered:?}"
        );
    }
}
