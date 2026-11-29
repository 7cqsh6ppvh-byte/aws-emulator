// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon Polly's PRONUNCIATION LEXICON: the lexicon an
//! `AWS::Polly::Lexicon` declares. One file of [`super`]'s per-type arms, dispatched to by its
//! `Provisioner`.
//!
//! A lexicon is a document stored UNDER A NAME and addressed by nothing else: `PutLexicon`,
//! `GetLexicon` and `DeleteLexicon` each take the lexicon's `Name` as their one `@httpLabel`
//! and that service mints no identifier of its own for one. The identity CLOUDFORMATION holds
//! for the resource is the type's own primary identifier — the lexicon's ARN, which its `Ref`
//! returns and its `Id` return value carries
//! ([`super::template::POLLY_LEXICON`]) — and that ARN is built around the name the
//! declaration states, so every call this module makes addresses the lexicon by the name
//! inside it ([`lexicon_name`]) rather than by the whole identifier.
//!
//! The type publishes exactly one other property, the PLS `Content`, which is the one member
//! `PutLexicon` carries in its body. That call is documented "Stores a pronunciation lexicon in
//! an Amazon Web Services Region. If a lexicon with the same name already exists in the region,
//! it is overwritten by the new lexicon", so it is this type's UPDATE as well as its create: a
//! declaration restating the document reaches the lexicon the stack already stored
//! ([`update_polly_lexicon`]), while a declaration restating the NAME asks for a different
//! lexicon and replaces the resource ([`super::template::name_is_create_only`]).
//!
//! The type publishes no `Tags` property, so CloudFormation propagates no tag to a lexicon and
//! this arm sends none — which is also what keeps the put that applies a CHANGED declaration
//! from disturbing the tags a client set, since "You can't replace the tags of an existing
//! lexicon by overwriting it with `PutLexicon`".

use super::*;

/// Amazon Polly's signing name, from its model (`sigv4Name: polly`), which speaks `restJson1`
/// — so its calls ride on [`call_rest_json_named`], each on the URI its own operation's
/// `@http` binding declares, naming the operation so a refusal is reported the way that
/// service's own SDK raises it.
const POLLY_SIGNING_NAME: &str = "polly";

/// The operations this module calls, as Amazon Polly's own model names them.
const PUT_LEXICON: &str = "PutLexicon";
const GET_LEXICON: &str = "GetLexicon";
const DELETE_LEXICON: &str = "DeleteLexicon";

/// The collection ONE lexicon is addressed under, from those operations' shared `@http` URI
/// (`/v1/lexicons/{Name}`, with `Name` the only label).
const LEXICONS_URI: &str = "/v1/lexicons";

/// The error code Amazon Polly answers for a lexicon it does not hold:
/// `LexiconNotFoundException`, the modelled 404 of its read and its delete.
const LEXICON_NOT_FOUND: &str = "LexiconNotFoundException";

/// The property the PLS document is declared in, which is the member `PutLexicon` takes it as
/// — spelled identically on both sides.
const CONTENT_PROPERTY: &str = "Content";

/// The property the lexicon's name is declared in, which is also the member `GetLexicon`
/// reports it back under.
const NAME_PROPERTY: &str = "Name";

/// The name a lexicon is stored under, read off the ARN that is this resource's physical id:
/// the segment after the resource path that ARN carries
/// (`arn:aws:polly:<region>:<account>:lexicon/<name>`).
///
/// The ONE reading of that direction here, so the create, the update, the delete and the drift
/// read all address the same lexicon. A lexicon's name admits no `/` at all (`LexiconName`:
/// `^[0-9A-Za-z]{1,20}$`), so the tail of the ARN's resource path IS the name; an identifier
/// carrying no such path is passed through as it came, which the owning operation's own
/// validation of its `Name` label is what refuses.
fn lexicon_name(physical_resource_id: &str) -> &str {
    physical_resource_id
        .rsplit_once(&format!("{POLLY_LEXICON_ARN_PATH}/"))
        .map_or(physical_resource_id, |(_, name)| name)
}

/// The member `GetLexicon` reports the stored lexicon itself under.
const REPORTED_LEXICON: &str = "Lexicon";

/// Store the pronunciation lexicon an `AWS::Polly::Lexicon` declares, so a client that
/// deployed the stack and then calls `polly GetLexicon` for that name reads the document back
/// rather than a `LexiconNotFoundException`.
///
/// The lexicon is stored in the service that OWNS it, so everything the declaration states is
/// judged by Amazon Polly exactly as it is for a client's own call: a `Name` outside the
/// pattern that service keys a lexicon by, a document that is not a PLS 1.0 lexicon, an
/// alphabet or a language it does not support and a document or a lexeme past its published
/// limits are all that service's refusals, which fail the RESOURCE and roll the stack back
/// rather than publishing a lexicon nothing holds.
///
/// What the stack publishes for the resource is what the naming rules already computed from the
/// declaration — the lexicon's ARN, which is both the `Ref` and the `Id` — because that call
/// answers no identifier of its own: `PutLexiconOutput` has no members at all.
pub(super) async fn create_polly_lexicon(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    put_polly_lexicon(
        ctx,
        region,
        lexicon_name(&resource.physical_resource_id),
        &resource.properties,
    )
    .await?;
    Ok(Created::default())
}

/// Apply a CHANGED declaration to the lexicon the stack already stored, through the same
/// `PutLexicon` the create made: that call is documented to OVERWRITE a lexicon of the same
/// name in the Region, so it is the call that changes the one property of this type a stored
/// lexicon can take anew.
///
/// The name is not among them — a declaration stating another name asks for a different
/// lexicon, which replaces the resource — so the put is addressed by the name the lexicon was
/// stored under, which is the one the resource's own identifier carries.
pub(super) async fn update_polly_lexicon(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    put_polly_lexicon(
        ctx,
        region,
        lexicon_name(&resource.physical_resource_id),
        declared,
    )
    .await?;
    Ok(Created::default())
}

/// Delete the lexicon a stack stored, addressed by the name it was stored under — the one this
/// resource's own identifier carries. One Amazon Polly no longer holds
/// (`LexiconNotFoundException`, judged
/// on the CODE and never on a message that carries the request's own values) is already in the
/// state the delete asks for.
pub(super) async fn delete_polly_lexicon(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match call_rest_json_named(
        ctx,
        POLLY_SIGNING_NAME,
        region,
        DELETE_LEXICON,
        "DELETE",
        &lexicon_uri(lexicon_name(physical_resource_id)),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == LEXICON_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The lexicon's configuration as Amazon Polly reports it, for drift detection: its own
/// `GetLexicon`, which reports the lexicon under the name it is stored by. A lexicon that
/// service no longer holds (`LexiconNotFoundException`) was deleted, which is what `None`
/// reports.
///
/// Only the NAME is reported. The PLS document is `@sensitive` on both the member and its
/// target (`smithy_query(query="shape", shape="Lexicon,LexiconContent",
/// model_path="services/service-com-amazonaws-polly-parrot-v1/smithy-model/\
/// com-amazonaws-polly-parrot-v1.json")` reports `sensitive: true` for `Lexicon$Content` and
/// for the `LexiconContent` shape itself), so it takes no part in the comparison rather than
/// being copied into a drift report — the position a resource's tags are in everywhere here,
/// and what [`super::drift`] documents: a property the actual document does not carry is not
/// evidence of anything.
pub(super) async fn describe_polly_lexicon(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let answered = match call_rest_json_named(
        ctx,
        POLLY_SIGNING_NAME,
        region,
        GET_LEXICON,
        "GET",
        &lexicon_uri(lexicon_name(physical_resource_id)),
        None,
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == LEXICON_NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let mut actual = Map::new();
    if let Some(name) = answered
        .get(REPORTED_LEXICON)
        .and_then(|lexicon| reported_text(lexicon, NAME_PROPERTY))
    {
        actual.insert(NAME_PROPERTY.to_string(), Value::String(name));
    }
    Ok(Some(Value::Object(actual)))
}

/// The one call both the create and the update make: the declared PLS document stored under
/// `name`.
///
/// The document is sent only where the declaration states it, so a declaration that states none
/// reaches `PutLexicon` without the member it requires and is refused by that operation's own
/// validation — never by a value invented here.
async fn put_polly_lexicon(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
    declared: &Value,
) -> Result<Value, Refusal> {
    let mut request = Map::new();
    if let Some(content) = declared_text(declared, CONTENT_PROPERTY) {
        request.insert(CONTENT_PROPERTY.to_string(), Value::String(content));
    }
    call_rest_json_named(
        ctx,
        POLLY_SIGNING_NAME,
        region,
        PUT_LEXICON,
        "PUT",
        &lexicon_uri(name),
        Some(&Value::Object(request)),
    )
    .await
}

/// The URI one lexicon is addressed at: the collection with the `Name` `@httpLabel` escaped as
/// a single path segment ([`percent_encoded`]), so a name the template states reaches that
/// operation as one value — and a name outside the pattern that operation declares is refused
/// by its own validation rather than addressing a different path.
fn lexicon_uri(name: &str) -> String {
    format!("{LEXICONS_URI}/{}", percent_encoded(name))
}
