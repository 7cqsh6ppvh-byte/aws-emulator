// SPDX-License-Identifier: CC0-1.0

//! The delivery options an entity carries across the change sets applied to it, end to
//! end over HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. Nothing seeds the store: the entities read back are the ones the change
//! sets started below created and changed.
//!
//! RULE under test: applying a change merges the details it submits into the details the
//! entity holds member by member, and the member a product's delivery options live in
//! ACCUMULATES — the options a change submits are added to the ones the entity already
//! carries, in the order the changes that submitted them were applied, and an option
//! whose id the entity already carries is updated where it stands. So an option an entity
//! holds stays held until a change names it, the option the entity delivers now is the
//! last of the accumulated list — which is what an assessment of the ENTITY reads — and
//! every delivery-option id this catalog reports an assessment for is one the entity it
//! assessed still carries.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which
/// is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The prefix of a delivery-option id this catalog assigns itself.
const ASSIGNED_ID_PREFIX: &str = "do-";

/// The control of the AMI Security framework whose finding differs between a scoped and
/// an unscoped ingress rule, which is what tells two delivery options of one entity apart
/// in a finished report.
const INGRESS_CONTROL: &str = "AmiSecurityGroupIngressIsScoped";

/// An ingress rule admitting one private network, which that control passes.
const SCOPED_RANGE: &str = "10.0.0.0/16";

/// An ingress rule admitting every IPv4 address, which that control fails.
const OPEN_RANGE: &str = "0.0.0.0/0";

/// How long a poll waits for a condition the clock owes before giving up: far longer than
/// any span this service schedules, so a loaded host waits rather than failing.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll sleeps between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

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

/// One delivery option, in the form a change submits it: the delivery form's own members
/// wrapped in the member naming that form, under the id the change names it with when it
/// names one at all.
///
/// `marker` is written into the option's usage instructions, which is what tells two
/// options of one entity apart when they are read back.
fn option_of(entity_type: &str, marker: &str, ip_range: &str, id: Option<&str>) -> Value {
    let mut option = if entity_type == "ContainerProduct" {
        json!({"Details": {"EcrDeliveryOptionDetails": {
            "ContainerImages": ["registry.example/product@sha256:feedface"],
            "UsageInstructions": marker,
        }}})
    } else {
        json!({"Details": {"AmiDeliveryOptionDetails": {
            "AmiSource": {
                "AmiId": "ami-0abcdef1234567890",
                "AccessRoleArn": "arn:aws:iam::123456789012:role/MarketplaceScan",
                "UserName": "ec2-user",
            },
            "SecurityGroups": [{
                "IpProtocol": "tcp",
                "IpRanges": [ip_range],
                "FromPort": 22,
                "ToPort": 22,
            }],
            "UsageInstructions": marker,
        }}})
    };
    if let Some(id) = id {
        option["Id"] = json!(id);
    }
    option
}

/// The marker a stored delivery option carries: the usage instructions of whichever
/// delivery form it wraps.
fn marker_of(option: &Value) -> String {
    option
        .pointer("/Details")
        .and_then(Value::as_object)
        .and_then(|forms| forms.values().next())
        .and_then(|form| form.get("UsageInstructions"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The details document `DescribeEntity` reports for `entity_id`.
async fn entity_details(router: &MultiServiceRouter, case: &str, entity_id: &str) -> Value {
    let described = call(
        router,
        "GET",
        &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
        None,
    )
    .await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: the entity {entity_id} must be readable, got {} with {:?}",
        described.status, described.body
    );
    described
        .body
        .pointer("/DetailsDocument")
        .cloned()
        .unwrap_or(Value::Null)
}

/// The `(Id, marker)` pairs of the delivery options the entity `entity_id` carries, in
/// the order its details hold them.
async fn held_options(
    router: &MultiServiceRouter,
    case: &str,
    entity_id: &str,
) -> Vec<(String, String)> {
    entity_details(router, case, entity_id)
        .await
        .get("DeliveryOptions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|option| {
            (
                option
                    .get("Id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                marker_of(option),
            )
        })
        .collect()
}

/// Start a change set of ONE change of `change_type` against `identifier` — a new entity
/// of `entity_type` when it names none — submitting `details`, and answer its id.
async fn start_change_set(
    router: &MultiServiceRouter,
    case: &str,
    change_type: &str,
    entity_type: &str,
    identifier: Option<&str>,
    details: Value,
) -> String {
    let mut entity = json!({"Type": format!("{entity_type}@1.0")});
    if let Some(identifier) = identifier {
        entity["Identifier"] = json!(identifier);
    }
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({
            "Catalog": CATALOG,
            "ChangeSet": [{
                "ChangeType": change_type,
                "Entity": entity,
                "DetailsDocument": details,
            }],
        })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: the {change_type} change set must be accepted, got {} with {:?}",
        started.status, started.body
    );
    started.text("/ChangeSetId")
}

/// Wait until the change set `change_set_id` has SUCCEEDED and answer the entity ids it
/// names.
///
/// A change set is asynchronous, so the wait is for the CONDITION — the status the service
/// reports — under a deadline generous enough for a loaded host.
async fn succeeded_entities(
    router: &MultiServiceRouter,
    case: &str,
    change_set_id: &str,
) -> Vec<String> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = call(
            router,
            "POST",
            "/ListChangeSets",
            Some(json!({"Catalog": CATALOG, "MaxResults": 20})),
        )
        .await;
        let summary = listed
            .list("/ChangeSetSummaryList")
            .into_iter()
            .find(|item| item["ChangeSetId"].as_str() == Some(change_set_id))
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the change set {change_set_id} must be listed, got {:?}",
                    listed.body
                )
            });
        let status = summary["Status"].as_str().unwrap_or_default().to_string();
        if status == "SUCCEEDED" {
            return summary["EntityIdList"]
                .as_array()
                .map(|ids| {
                    ids.iter()
                        .map(|id| id.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default();
        }
        assert!(
            status != "FAILED" && Instant::now() < deadline,
            "case {case:?}: the change set {change_set_id} must succeed, got {status:?} \
             with {summary:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The delivery-option id one assessment summary or report names, whichever framework
/// summarised it.
fn summarised_option_id(assessment: &Value) -> String {
    assessment
        .pointer("/FrameworkSummary")
        .and_then(Value::as_object)
        .and_then(|members| members.values().next())
        .and_then(|summary| summary.get("DeliveryOptionId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Every delivery-option id this catalog reports an assessment of `entity_id` for, read
/// through the target filter the model declares for exactly this.
async fn assessed_option_ids(
    router: &MultiServiceRouter,
    case: &str,
    entity_id: &str,
) -> Vec<String> {
    let listed = call(
        router,
        "POST",
        "/ListAssessments",
        Some(json!({
            "Catalog": CATALOG,
            "MaxResults": 100,
            "AssessmentTargetFilter": {"EntityId": entity_id},
        })),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: listing the assessments of {entity_id} must answer 200, got {} \
         with {:?}",
        listed.status, listed.body
    );
    listed
        .list("/AssessmentSummaryList")
        .iter()
        .map(summarised_option_id)
        .filter(|id| !id.is_empty())
        .collect()
}

/// What one option of a step submits.
#[derive(Clone, Copy, Debug)]
enum Submit {
    /// An option carrying no id, which the catalog names itself.
    Fresh,
    /// A re-submission of the option the entity carries at this position, under the id
    /// that option holds: the change is about the option that id names.
    Held(usize),
    /// An option the change names itself, with an id of the caller's own inside
    /// `ResourceId`'s `^[\w\-]+$` (`smithy_query(query="shape", shape="ResourceId")`).
    Named(&'static str),
}

/// One change set of a row: the change type its one change carries, and the options that
/// change submits — none at all when the list is empty.
struct Step {
    change_type: &'static str,
    options: Vec<Submit>,
}

/// One row of the accumulation table: the case, the product type its entity is, and the
/// change sets applied to that entity in order.
struct Row {
    name: &'static str,
    /// Source: `smithy_query(query="shape", shape="Entity")` leaves `Entity$Type` a
    /// string and points at the per-product reference pages for the values; these are
    /// types this catalog serves.
    entity_type: &'static str,
    steps: Vec<Step>,
}

/// An entity's delivery options accumulate across the change sets applied to it: each
/// change adds the options it submits, updates in place the option whose id it
/// re-submits, and leaves every other option the entity holds exactly where it was —
/// while the details members the catalog reads nothing of a list from are replaced by the
/// change that names them.
///
/// The rows differ along what the rule generalises over: how many change sets reach the
/// entity, how many options one change submits, whether the submitted option is new, a
/// re-submission of a held id or an id the caller named itself, whether a change submits
/// delivery options at all, the change type carrying it, and which delivery form the
/// product's options are written in.
#[tokio::test]
async fn an_entitys_delivery_options_accumulate_across_the_change_sets_applied_to_it() {
    let rows = vec![
        Row {
            name: "two change sets, each adding one option",
            entity_type: "AmiProduct",
            steps: vec![
                Step {
                    change_type: "CreateProduct",
                    options: vec![Submit::Fresh],
                },
                Step {
                    change_type: "AddDeliveryOptions",
                    options: vec![Submit::Fresh],
                },
            ],
        },
        Row {
            name: "three change sets, the last adding two options at once",
            entity_type: "AmiProduct",
            steps: vec![
                Step {
                    change_type: "CreateProduct",
                    options: vec![Submit::Fresh],
                },
                Step {
                    change_type: "AddDeliveryOptions",
                    options: vec![Submit::Fresh],
                },
                Step {
                    change_type: "UpdateDeliveryOptions",
                    options: vec![Submit::Fresh, Submit::Fresh],
                },
            ],
        },
        Row {
            name: "a later change set re-submitting the id of an option the entity holds",
            entity_type: "AmiProduct",
            steps: vec![
                Step {
                    change_type: "CreateProduct",
                    options: vec![Submit::Fresh, Submit::Fresh],
                },
                Step {
                    change_type: "UpdateDeliveryOptions",
                    options: vec![Submit::Held(0)],
                },
            ],
        },
        Row {
            name: "a change set updating a held option and adding one beside it",
            entity_type: "AmiProduct",
            steps: vec![
                Step {
                    change_type: "CreateProduct",
                    options: vec![Submit::Fresh],
                },
                Step {
                    change_type: "AddDeliveryOptions",
                    options: vec![Submit::Held(0), Submit::Fresh],
                },
                Step {
                    change_type: "RestrictDeliveryOptions",
                    options: vec![Submit::Fresh],
                },
            ],
        },
        Row {
            name: "a change set that submits no delivery option at all",
            entity_type: "AmiProduct",
            steps: vec![
                Step {
                    change_type: "CreateProduct",
                    options: vec![Submit::Fresh],
                },
                Step {
                    change_type: "UpdateInformation",
                    options: vec![],
                },
                Step {
                    change_type: "AddDeliveryOptions",
                    options: vec![Submit::Fresh],
                },
            ],
        },
        Row {
            name: "an option the change names itself, beside the ones the catalog named",
            entity_type: "AmiProduct",
            steps: vec![
                Step {
                    change_type: "CreateProduct",
                    options: vec![Submit::Fresh],
                },
                Step {
                    change_type: "AddDeliveryOptions",
                    options: vec![Submit::Named("caller-named-option")],
                },
                Step {
                    change_type: "UpdateDeliveryOptions",
                    options: vec![Submit::Held(1), Submit::Fresh],
                },
            ],
        },
        Row {
            name: "a container product, whose options carry another delivery form",
            entity_type: "ContainerProduct",
            steps: vec![
                Step {
                    change_type: "CreateProduct",
                    options: vec![Submit::Fresh],
                },
                Step {
                    change_type: "AddDeliveryOptions",
                    options: vec![Submit::Fresh],
                },
            ],
        },
    ];

    for row in rows {
        // Each row runs on its own emulator, so what its entity carries is what its own
        // change sets applied to it.
        let router = emulator();
        // The options the entity must carry, in order: the id each one is addressed by —
        // empty until the catalog has named it — beside the marker of the change that
        // last wrote it.
        let mut expected: Vec<(String, String)> = Vec::new();
        // Every delivery-option id this row has seen, so an id the catalog assigns is
        // judged against all of them rather than against the held list alone.
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut entity_id = String::new();

        for (index, step) in row.steps.iter().enumerate() {
            let case = format!("{}, change set {index}", row.name);
            let title = format!("title from change set {index}");

            // What this change submits, and the markers its options carry.
            let mut submitted: Vec<(Option<String>, String)> = Vec::new();
            let options: Vec<Value> = step
                .options
                .iter()
                .enumerate()
                .map(|(position, submit)| {
                    let marker = format!("option {position} of change set {index}");
                    let id = match submit {
                        Submit::Fresh => None,
                        Submit::Held(held) => Some(expected[*held].0.clone()),
                        Submit::Named(named) => Some((*named).to_string()),
                    };
                    submitted.push((id.clone(), marker.clone()));
                    option_of(row.entity_type, &marker, SCOPED_RANGE, id.as_deref())
                })
                .collect();
            let mut details = json!({"ProductTitle": title.clone()});
            if !step.options.is_empty() {
                details["DeliveryOptions"] = json!(options);
            }

            let identifier = (!entity_id.is_empty()).then(|| entity_id.clone());
            let change_set_id = start_change_set(
                &router,
                &case,
                step.change_type,
                row.entity_type,
                identifier.as_deref(),
                details,
            )
            .await;
            let named = succeeded_entities(&router, &case, &change_set_id).await;
            if entity_id.is_empty() {
                entity_id = named
                    .first()
                    .cloned()
                    .unwrap_or_else(|| panic!("case {case:?}: the change set must name its entity"));
            } else {
                assert_eq!(
                    named,
                    vec![entity_id.clone()],
                    "case {case:?}: the change set must name the entity it changed"
                );
            }

            // What the rule says the entity now holds: each submitted option updates the
            // held option its id names, or is added after the ones already held.
            let before: Vec<String> = expected.iter().map(|(id, _)| id.clone()).collect();
            for (id, marker) in &submitted {
                let position = id
                    .as_ref()
                    .and_then(|id| expected.iter().position(|(held, _)| held == id));
                match position {
                    Some(position) => expected[position].1 = marker.clone(),
                    None => expected.push((id.clone().unwrap_or_default(), marker.clone())),
                }
            }

            let held = held_options(&router, &case, &entity_id).await;
            assert_eq!(
                held.len(),
                expected.len(),
                "case {case:?}: the entity must carry the {} options the changes applied \
                 to it submitted, got {held:?}",
                expected.len()
            );
            for (position, (want_id, want_marker)) in expected.iter_mut().enumerate() {
                let (got_id, got_marker) = &held[position];
                assert_eq!(
                    got_marker, want_marker,
                    "case {case:?}: the option at {position} must be the one the last \
                     change to name it wrote, got {held:?}"
                );
                if want_id.is_empty() {
                    assert!(
                        got_id.starts_with(ASSIGNED_ID_PREFIX) && !seen.contains(got_id),
                        "case {case:?}: the option at {position} must carry an id the \
                         catalog assigned it, none of the {seen:?} already in play, got \
                         {got_id:?}"
                    );
                    *want_id = got_id.clone();
                } else {
                    assert_eq!(
                        got_id, want_id,
                        "case {case:?}: the option at {position} must keep the id it is \
                         addressed by, got {held:?}"
                    );
                }
                seen.insert(got_id.clone());
            }

            // Nothing the entity held was dropped: no change named it.
            for id in &before {
                assert!(
                    held.iter().any(|(got, _)| got == id),
                    "case {case:?}: the option {id:?} no change named must still be \
                     carried, got {held:?}"
                );
            }

            // The member the catalog reads no option list from is REPLACED by the change
            // that names it, which is the rest of the merge.
            let details = entity_details(&router, &case, &entity_id).await;
            assert_eq!(
                details.get("ProductTitle").and_then(Value::as_str),
                Some(title.as_str()),
                "case {case:?}: a member carrying no option list must be the value the \
                 last change to name it submitted, got {details:?}"
            );

            // Every delivery-option id this catalog reports an assessment for is one the
            // entity still carries.
            let assessed = assessed_option_ids(&router, &case, &entity_id).await;
            assert!(
                !assessed.is_empty(),
                "case {case:?}: the change sets applied to {entity_id} must have recorded \
                 the assessments of the options they submitted, got {assessed:?}"
            );
            for id in &assessed {
                assert!(
                    held.iter().any(|(got, _)| got == id),
                    "case {case:?}: the delivery option {id:?} an assessment of \
                     {entity_id} names must be one that entity carries, got {held:?}"
                );
            }
        }
    }
}

/// One row of the delivery table: what the entity is created with, what the second change
/// set submits, and the option the entity then delivers.
struct Delivery {
    /// What the row is, named in every assertion.
    name: &'static str,
    /// The ingress range each option the creating change set submits admits, in order.
    created: Vec<&'static str>,
    /// What the second change set submits: the position of the held option it re-submits
    /// (none for an option of its own) and the ingress range that option admits — or no
    /// delivery option at all.
    changed: Option<(Option<usize>, &'static str)>,
    /// The position, in the list the entity then carries, of the option it delivers.
    delivers: usize,
    /// What the ingress control finds on that option.
    ingress: &'static str,
}

/// An assessment of the ENTITY reads the option the entity delivers now: the LAST of the
/// options accumulated in its details, whichever change set submitted it.
///
/// The rows differ along what the rule generalises over: whether the second change set
/// adds an option, updates the last option held, updates an earlier one or submits no
/// option at all, and so whether the option the entity delivers is a new one, a rewritten
/// one or the one it already delivered.
#[tokio::test]
async fn an_assessment_of_the_entity_reads_the_last_of_its_accumulated_options() {
    let rows = vec![
        Delivery {
            name: "a second change set adding an option beside the one held",
            created: vec![SCOPED_RANGE],
            changed: Some((None, OPEN_RANGE)),
            delivers: 1,
            ingress: "FAIL",
        },
        Delivery {
            name: "a second change set updating the last option held",
            created: vec![SCOPED_RANGE, OPEN_RANGE],
            changed: Some((Some(1), SCOPED_RANGE)),
            delivers: 1,
            ingress: "PASS",
        },
        Delivery {
            name: "a second change set updating an earlier option, leaving the last",
            created: vec![SCOPED_RANGE, OPEN_RANGE],
            changed: Some((Some(0), OPEN_RANGE)),
            delivers: 1,
            ingress: "FAIL",
        },
        Delivery {
            name: "a second change set that submits no delivery option",
            created: vec![OPEN_RANGE],
            changed: None,
            delivers: 0,
            ingress: "FAIL",
        },
    ];

    for row in rows {
        let router = emulator();
        let case = row.name;

        let created: Vec<Value> = row
            .created
            .iter()
            .enumerate()
            .map(|(position, range)| {
                option_of("AmiProduct", &format!("created option {position}"), range, None)
            })
            .collect();
        let creating = start_change_set(
            &router,
            case,
            "CreateProduct",
            "AmiProduct",
            None,
            json!({"ProductTitle": "accumulating product", "DeliveryOptions": created}),
        )
        .await;
        let entity_id = succeeded_entities(&router, case, &creating)
            .await
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the creating change set must name its entity"));
        let held = held_options(&router, case, &entity_id).await;
        assert_eq!(
            held.len(),
            row.created.len(),
            "case {case:?}: the entity must carry the options it was created with, got {held:?}"
        );

        // The second change set: it submits the option the row describes, under the id of
        // a held option when the row re-submits one.
        let mut expected = row.created.len();
        if let Some((position, range)) = row.changed {
            let id = position.map(|position| held[position].0.clone());
            if id.is_none() {
                expected += 1;
            }
            let option = option_of("AmiProduct", "the second change set's option", range, id.as_deref());
            let changing = start_change_set(
                &router,
                case,
                "UpdateDeliveryOptions",
                "AmiProduct",
                Some(&entity_id),
                json!({"DeliveryOptions": [option]}),
            )
            .await;
            succeeded_entities(&router, case, &changing).await;
        } else {
            let changing = start_change_set(
                &router,
                case,
                "UpdateInformation",
                "AmiProduct",
                Some(&entity_id),
                json!({"ProductTitle": "renamed by the second change set"}),
            )
            .await;
            succeeded_entities(&router, case, &changing).await;
        }

        let held = held_options(&router, case, &entity_id).await;
        assert_eq!(
            held.len(),
            expected,
            "case {case:?}: the entity must carry {expected} options once the second \
             change set has been applied, got {held:?}"
        );

        // What an assessment of the ENTITY reads: the option it delivers now.
        let started = call(
            &router,
            "POST",
            "/StartAssessment",
            Some(json!({
                "Catalog": CATALOG,
                "EntityId": entity_id,
                "FrameworkId": "AMISecurity",
            })),
        )
        .await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: an assessment of {entity_id} must be served, got {} with {:?}",
            started.status, started.body
        );
        let assessment_id = started.text("/AssessmentId");

        // The run is asynchronous: wait for the report to carry a result rather than for
        // a span to pass.
        let deadline = Instant::now() + POLL_DEADLINE;
        let report = loop {
            let described = call(
                &router,
                "POST",
                "/DescribeAssessment",
                Some(json!({"Catalog": CATALOG, "AssessmentIdentifier": assessment_id})),
            )
            .await;
            assert_eq!(
                described.status, 200,
                "case {case:?}: describing {assessment_id} must answer 200, got {} with {:?}",
                described.status, described.body
            );
            if !described.text("/AssessmentResult").is_empty() {
                break described;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the assessment {assessment_id} must finish and report a \
                 result, got {:?}",
                described.body
            );
            std::thread::sleep(POLL_INTERVAL);
        };

        assert_eq!(
            summarised_option_id(&report.body),
            held[row.delivers].0,
            "case {case:?}: the report must name the option at {} of the accumulated \
             list, the one the entity delivers now, got {:?}",
            row.delivers,
            report.body
        );
        let findings: Vec<(String, String)> = report
            .list("/ControlAssessments")
            .iter()
            .map(|control| {
                (
                    control["ControlId"].as_str().unwrap_or_default().to_string(),
                    control["ControlAssessmentResult"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect();
        assert!(
            findings.contains(&(INGRESS_CONTROL.to_string(), row.ingress.to_string())),
            "case {case:?}: the report must find {INGRESS_CONTROL} {} on the option the \
             entity delivers, got {findings:?}",
            row.ingress
        );
    }
}
