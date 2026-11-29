// SPDX-License-Identifier: CC0-1.0

//! The AMAZON DETECTIVE behavior graph a stack declares: `AWS::Detective::Graph`, created in
//! Detective itself through that service's own `CreateGraph`, read back through `ListGraphs`
//! and removed by `DeleteGraph`.
//!
//! One file of [`super`]'s per-type arms, dispatched to by its `Provisioner`, because the
//! graph's identity is DETECTIVE's rather than anything a naming rule could compute:
//! `CreateGraph` takes no identifier at all — its one member is the tag map — and answers the
//! `GraphArn` that service drew, whose resource path is `graph:` followed by thirty-two
//! hexadecimal characters (`GraphArn`:
//! `^arn:aws[-\w]{0,10}?:detective:[-\w]{2,20}?:\d{12}?:graph:[abcdef\d]{32}?$`). That ARN is
//! what the type's `Ref` returns, what its one published `Fn::GetAtt` attribute carries and
//! the `GraphArn` every later call on a graph takes, so it is read off the create's own answer
//! and becomes this resource's physical id
//! ([`super::template::identity_is_service_assigned`] names the type), replacing the stand-in
//! the naming rules computed.
//!
//! There is no UPDATE arm and no create-only property
//! ([`super::template::replacement_properties`] carries no entry for the type): "an account
//! can only be the administrator account for one behavior graph within a Region. If the same
//! account calls CreateGraph with the same administrator account, it always returns the same
//! behavior graph ARN. It does not create a new behavior graph" — so no declaration can ask
//! for a DIFFERENT graph in the Region, and replacing one could only hand the stack back the
//! very graph it already has. A changed `Tags` is therefore reported as NOT APPLIED
//! ([`super::in_place_changes::Provisioner::update`]'s `Ok(None)`) until an arm calls that
//! service's own `TagResource`/`UntagResource` for this type.

use super::*;

/// Amazon Detective's signing name, from its own model (`sigv4Name: detective`, which is also
/// its `awsService.arnNamespace`). It speaks `restJson1`, so its calls ride on
/// [`call_rest_json_named`], each on the URI its own operation's `@http` binding declares,
/// naming the operation so a refusal is reported the way that service's own SDK raises it.
pub(super) const DETECTIVE_SIGNING_NAME: &str = "detective";

/// The URI bindings of the three Detective calls a behavior-graph deployment makes — `POST
/// /graph`, `POST /graph/removal` and `POST /graphs/list`
/// (`smithy_query(operation="CreateGraph,DeleteGraph,ListGraphs")` on that service's model).
const CREATE_GRAPH_URI: &str = "/graph";
const DELETE_GRAPH_URI: &str = "/graph/removal";
const LIST_GRAPHS_URI: &str = "/graphs/list";

/// The operations this module calls, as Detective's own model names them.
const CREATE_GRAPH: &str = "CreateGraph";
const DELETE_GRAPH: &str = "DeleteGraph";
const LIST_GRAPHS: &str = "ListGraphs";

/// The member `CreateGraph` answers the ARN it drew in, which is also the member every later
/// call on one graph addresses it by (`CreateGraphResponse$GraphArn`,
/// `DeleteGraphRequest$GraphArn`).
const GRAPH_ARN_MEMBER: &str = "GraphArn";

/// The member `CreateGraph` takes the graph's tags as. Its `TagMap` carries
/// `@length(min: 1, max: 50)`, so an EMPTY map is outside the model: the member travels only
/// when the resource carries tags at all.
const GRAPH_TAGS_MEMBER: &str = "Tags";

/// The member `ListGraphs` reports the account's behavior graphs in, and the member of one
/// such record that carries its ARN (`Graph$Arn`).
const GRAPH_LIST_MEMBER: &str = "GraphList";
const GRAPH_RECORD_ARN: &str = "Arn";

/// The error code Detective answers for a behavior graph it does not hold — the modelled 404
/// of `DeleteGraph` — judged on the CODE and never on a message carrying the request's own
/// values.
const DETECTIVE_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The declared properties this layer applies: the type's own `Tags`, which are the one thing
/// `CreateGraph` takes.
///
/// `AutoEnableMembers` is deliberately NOT here. It is the ORGANIZATION configuration of the
/// graph — whether new organization accounts are automatically enabled as member accounts —
/// which Detective changes only through its own `UpdateOrganizationConfiguration`, an
/// operation this emulator does not serve yet. A declaration asking for it is therefore
/// refused ([`refuse_unmapped_properties`]), which fails the resource, rather than reported as
/// applied by nothing.
const DETECTIVE_GRAPH_PROPERTIES: &[&str] = &[GRAPH_TAGS_MEMBER];

/// Create the behavior graph an `AWS::Detective::Graph` declares, so a client that deployed
/// the stack finds the graph in Detective's own `ListGraphs` — and can call `CreateMembers`,
/// `ListMembers` or `ListTagsForResource` with the identifier the stack published — rather
/// than reading nothing back for it.
///
/// The graph is recorded in the service that OWNS it, so everything about it is that service's
/// to decide: the one graph an account administers in a Region is the whole answer to a second
/// create, and a tag key in the reserved namespace or a tag set past that service's own cap is
/// its refusal, which fails the resource and rolls the stack back rather than publishing an
/// ARN for a graph nothing holds.
///
/// What comes back is the ARN Detective drew, which no naming rule could compute: it is this
/// resource's physical id and the value of its one published attribute, so both are reported
/// off the create's own answer.
pub(super) async fn create_detective_graph(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, DETECTIVE_GRAPH_PROPERTIES)?;
    let mut request = Map::new();
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert(GRAPH_TAGS_MEMBER.to_string(), Value::Object(tags));
    }
    let answered = call_rest_json_named(
        ctx,
        DETECTIVE_SIGNING_NAME,
        region,
        CREATE_GRAPH,
        "POST",
        CREATE_GRAPH_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let Some(graph_arn) = reported_text(&answered, GRAPH_ARN_MEMBER) else {
        // The create answered 2xx without the ARN its output models. Nothing addresses a
        // behavior graph by an identity nothing drew, so this is reported as a failure rather
        // than recorded as a resource with a physical id this module invented.
        return Err(Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: format!("{CREATE_GRAPH} answered no {GRAPH_ARN_MEMBER}"),
        });
    };
    let mut attributes = BTreeMap::new();
    attributes.insert(
        template::DETECTIVE_GRAPH_ARN_ATTRIBUTE.to_string(),
        graph_arn.clone(),
    );
    Ok(Created {
        physical_resource_id: Some(graph_arn),
        attributes,
    })
}

/// Delete the behavior graph a stack created, by the ARN it was created under — this
/// resource's physical id. A graph Detective no longer holds (its modelled 404) is already in
/// the state the delete asks for.
pub(super) async fn delete_detective_graph(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match call_rest_json_named(
        ctx,
        DETECTIVE_SIGNING_NAME,
        region,
        DELETE_GRAPH,
        "POST",
        DELETE_GRAPH_URI,
        Some(&graph_handle(physical_resource_id)),
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == DETECTIVE_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The graph's configuration as Detective reports it, for drift detection.
///
/// Detective publishes no read of ONE graph's configuration at all: `ListGraphs` reports the
/// graphs the calling account administers with each one's ARN and the instant it was created,
/// and nothing else. So a graph that listing still carries is reported as holding no property
/// evidence — a property the actual document does not carry is not evidence of anything
/// ([`super::drift`]) — and a graph it no longer carries was deleted, which for a READ is what
/// [`Provisioner::actual_configuration`] reports as `DELETED`.
///
/// Its `Tags` are not reported for the same reason an `AWS::XRay::Group`'s are not: the type
/// publishes them as a `[{Key, Value}]` list and this read carries none, so they are never
/// read as drift rather than compared against a set it cannot see.
pub(super) async fn describe_detective_graph(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    if !holds_detective_graph(ctx, region, physical_resource_id).await? {
        return Ok(None);
    }
    Ok(Some(Value::Object(Map::new())))
}

/// Whether Detective still holds the behavior graph at `graph_arn`, read out of the listing
/// that service answers its own graphs in.
///
/// The listing is walked page by page on the `NextToken` it answers, so a graph is not read as
/// gone merely because it sits past the first page.
async fn holds_detective_graph(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    graph_arn: &str,
) -> Result<bool, Refusal> {
    let mut next: Option<String> = None;
    // Bounded: a listing that kept answering a token would otherwise spin here, and the
    // account holds one graph per Region, so a handful of pages is already far past it.
    for _ in 0..MOST_GRAPH_PAGES {
        let mut request = Map::new();
        if let Some(token) = next.take() {
            request.insert(PAGINATION_TOKEN_MEMBER.to_string(), Value::String(token));
        }
        let answered = call_rest_json_named(
            ctx,
            DETECTIVE_SIGNING_NAME,
            region,
            LIST_GRAPHS,
            "POST",
            LIST_GRAPHS_URI,
            Some(&Value::Object(request)),
        )
        .await?;
        let listed = answered
            .get(GRAPH_LIST_MEMBER)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if listed
            .iter()
            .any(|graph| reported_text(graph, GRAPH_RECORD_ARN).as_deref() == Some(graph_arn))
        {
            return Ok(true);
        }
        match reported_text(&answered, PAGINATION_TOKEN_MEMBER) {
            Some(token) => next = Some(token),
            None => return Ok(false),
        }
    }
    Ok(false)
}

/// The member a paged Detective listing carries its continuation token in, on the request and
/// on the answer alike (`ListGraphs`'s `@paginated` `inputToken`/`outputToken`).
const PAGINATION_TOKEN_MEMBER: &str = "NextToken";

/// How many pages of `ListGraphs` one existence check reads before it gives up: the account
/// administers at most one behavior graph per Region, so this is already far past what any
/// answer can need, and it is what keeps the walk above finite.
const MOST_GRAPH_PAGES: usize = 8;

/// The request a call on one behavior graph is addressed by: the one member every such call
/// takes, carrying the ARN Detective drew.
fn graph_handle(graph_arn: &str) -> Value {
    let mut request = Map::new();
    request.insert(
        GRAPH_ARN_MEMBER.to_string(),
        Value::String(graph_arn.to_string()),
    );
    Value::Object(request)
}
