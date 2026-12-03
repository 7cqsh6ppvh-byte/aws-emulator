// SPDX-License-Identifier: CC0-1.0

//! The response members the live DataZone wire renders that this checkout's Smithy model
//! does not declare.
//!
//! # The gap this closes
//!
//! The model a service crate is generated from is a SNAPSHOT of the API, and the live wire
//! has moved past it in three places:
//!
//! * The domain listing's 200 body carries its domain summaries under `domains`, while the
//!   model snapshot declares the member as `items`
//!   (`smithy_query(query="operation",operation="ListDomains")` reports `items`, target
//!   `DomainSummaries`, `@required`, with no `jsonName`). A recorded listing of an account
//!   that holds no domain answers `domains` as an empty array — a `@required` list is on
//!   the wire whether or not it has anything in it — so a client that reads the list by the
//!   name the service renders reads nothing from this emulator at all.
//! * Every metadata form an answer reports as an instance of a form TYPE carries, beside
//!   the members `FormOutput` declares (`smithy_query(query="shape",shape="FormOutput")`:
//!   `formName`/`typeName`/`typeRevision`/`content`), the RENDERING configuration of that
//!   type — how a client lays the form's fields out. A client that reads it to decide
//!   between a collapsed and an expanded presentation finds nothing where the live wire
//!   states the setting.
//! * A catalog listing of a published asset carries, beside the members `AssetListing`
//!   declares (`smithy_query(query="shape",shape="AssetListing")`), one entry per metadata
//!   form the published asset revision carries, under `assetFormsMetadata`: the form's
//!   name, the type it is an instance of and that same rendering configuration. A consumer
//!   browsing the catalog discovers from it which forms the published asset carries and how
//!   to lay them out.
//!
//! A member the model does not declare cannot be a field of a generated shape, so it cannot
//! be written from a handler. It is written HERE instead, at the one seam where this service
//! renders a SUCCESS body ([`super::rest_json_error_body::DataZoneRestJson::serialize_output`]),
//! beside the seam that owns what a FAILURE body carries
//! ([`super::rest_json_error_body`]). Being keyed on the SHAPE being reported rather than on
//! one operation, the form rules reach every answer that reports a form — a create, a read,
//! a revision, a subscription request — rather than being restated per handler.
//!
//! # Nothing here invents a value
//!
//! * The domain summaries are the SAME list the modelled member carries, read from the body
//!   the framework renderer just wrote from the handler's own output, so the two names
//!   always report one answer and the modelled name keeps rendering exactly as it did. An
//!   SDK generated from this model reads `items` and ignores the other name; a client that
//!   reads the live wire's name now finds it.
//! * A form's rendering configuration is the FORM TYPE's own, so it is reported for a form
//!   that names a type and for no other. This model declares no member on any call that
//!   sets one — a form type is created from its `name`, `model`, `status`, `description` and
//!   owning project (`smithy_query(query="shape", shape="CreateFormTypeInput")`), and
//!   neither it nor `GetFormType` reports one — so every form type this service stores
//!   declares none, and the configuration resolved for a form typed by one is the
//!   all-defaults object [`rendering_config`] states: nothing collapsed.
//! * A listing's form metadata is the snapshot the LISTING holds: the forms the publish
//!   change set recorded, which a later change to the asset does not rewrite. That is a fact
//!   of the store rather than of the rendered body, so the read that reports the listing
//!   resolves it ([`hold_asset_forms_metadata`]) and this seam — the only layer that can
//!   write the member — writes it.
//!
//! # The invariant the held metadata rests on
//!
//! A handler fills the slot while building its output, and the response that output is
//! rendered into is serialized on the same thread with nothing awaited in between
//! (`smithy_server_runtime::run_operation_http` calls `serialize_output` straight after
//! `handle`). Beyond that, no answer this service writes leaves a resolution behind: EVERY
//! success body takes whatever the thread holds, whichever operation is being answered
//! ([`served_success_body`]), and every FAILURE body drops it
//! ([`forget_asset_forms_metadata`], called from the seam that renders one), so a resolution
//! is gone by the time the next answer is rendered. It also names the listing revision it was
//! resolved for, in full — a body that reports another one, or that names no listing at all,
//! matches nothing — so a body is either written from its own call's resolution or reported
//! without the member, never from another's.
//!
//! The body is re-read and re-written as JSON (a member the model does not declare cannot be
//! written through the schema serializer), which also puts the members of each rewritten
//! object in key order — the order of a JSON object's members carries no meaning on this
//! protocol, and every value is written back as it was read.

use std::cell::RefCell;

use aws_smithy_runtime_api::http::Response;
use serde_json::{Map, Value};

use super::response_body::with_body;

/// The operation whose success body carries the domain summaries under the served name: the
/// domain listing.
const LIST_DOMAINS: &str = "ListDomains";

/// The member name the MODEL declares the domain summaries under.
const MODELLED_DOMAIN_SUMMARIES: &str = "items";

/// The member name the live wire renders them under as well.
const SERVED_DOMAIN_SUMMARIES: &str = "domains";

/// The operation that reports one catalog listing, whose asset listing carries the served
/// form metadata.
const GET_LISTING: &str = "GetListing";

/// The one operation whose success body is a stored PAYLOAD rather than members this service
/// rendered: `GetLineageEvent` serves the posted event back as its `@httpPayload` blob
/// (`smithy_query(query="operation",operation="GetLineageEvent")` reports `event`,
/// `@httpPayload`, type blob). Those bytes are the caller's own document, so no rule here
/// writes into them.
const PAYLOAD_BODY_OPERATIONS: &[&str] = &["GetLineageEvent"];

/// The members a body carries a LIST OF FORMS under.
///
/// SOURCE: the members this model declares with target `FormOutputList` —
/// `assetFormsOutput` (a data source's), `formsOutput` and `readOnlyFormsOutput` (an
/// entity's) and `metadataForms` (a subscription request's) — plus
/// [`SERVED_ASSET_FORMS_METADATA`], the served member this module itself writes, whose
/// entries are forms too and so carry the rendering configuration like any other.
const FORM_LIST_MEMBERS: &[&str] = &[
    SERVED_ASSET_FORMS_METADATA,
    "assetFormsOutput",
    "formsOutput",
    "metadataForms",
    "readOnlyFormsOutput",
];

/// The member name the served wire reports a published asset's form metadata under.
const SERVED_ASSET_FORMS_METADATA: &str = "assetFormsMetadata";

/// The `ListingItem` union member a published ASSET's listing is reported under, inside the
/// listing's `item` (`smithy_query(query="shape",shape="ListingItem")`).
const ITEM: &str = "item";
const ASSET_LISTING: &str = "assetListing";

/// The members a `GetListing` body names its own answer by, which is what says a held
/// resolution belongs to the body being written.
const DOMAIN_ID: &str = "domainId";
const ID: &str = "id";
const LISTING_REVISION: &str = "listingRevision";

/// The member every form carries its name under, which is what says an object in one of the
/// lists above IS a form: `FormOutput$formName` is `@required`, while an asset TYPE's form
/// entries (`FormEntryOutput`: `typeName`/`typeRevision`/`required`) carry no such member.
const FORM_NAME: &str = "formName";

/// The members a form names its type and that type's revision by.
const TYPE_NAME: &str = "typeName";
const TYPE_REVISION: &str = "typeRevision";

/// The member a form's rendering configuration is carried under, and the one setting it
/// holds: whether a client lays the form out collapsed.
const SERVED_RENDERING_CONFIG: &str = "renderingConfig";
const COLLAPSE: &str = "collapse";

/// How deep into a rendered body the form walk descends.
///
/// The bodies this service renders are nested as its own modelled shapes are, which is far
/// shallower than this; the bound is stated here so the walk's depth is this module's own
/// rather than the JSON reader's default recursion limit.
const MAX_REWRITE_DEPTH: usize = 64;

/// The rendering configuration reported for a metadata form: the form TYPE's, which is the
/// all-defaults object for every form type this service stores (see the module docs) —
/// nothing collapsed.
fn rendering_config() -> Value {
    let mut config = Map::new();
    config.insert(COLLAPSE.to_string(), Value::Bool(false));
    Value::Object(config)
}

/// One metadata form of a published asset as the catalog reports it, read off the listing
/// snapshot by the operation that reports the listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedFormMetadata {
    pub form_name: String,
    pub type_name: Option<String>,
    pub type_revision: Option<String>,
}

/// WHICH listing revision a resolution belongs to: the three members a `GetListing` body
/// names its own answer by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedListing {
    pub domain_id: String,
    pub listing_id: String,
    pub listing_revision: String,
}

thread_local! {
    /// The form metadata of the listing revision THIS response reports, and the listing
    /// revision it was resolved for.
    ///
    /// Filled by the read that reports the listing, because the forms a listing recorded are
    /// a fact of the store rather than of the rendered body; see the module docs for the
    /// invariant that makes reading it here sound. Emptied again by the next answer this
    /// service writes, success or failure, so a resolution outlives neither its own call nor
    /// one answer.
    static ASSET_FORMS_METADATA: RefCell<Option<(ServedListing, Vec<ServedFormMetadata>)>> =
        const { RefCell::new(None) };
}

/// Hold the form metadata of `listing` — the forms the listing revision being reported
/// recorded, in the order the published entity carried them.
///
/// Replaces whatever was held, so one call's answer never leaks into another's.
pub fn hold_asset_forms_metadata(listing: ServedListing, forms: Vec<ServedFormMetadata>) {
    ASSET_FORMS_METADATA.with(|slot| *slot.borrow_mut() = Some((listing, forms)));
}

/// TAKE whatever this thread holds, whether or not the body about to be written is the one it
/// was resolved for.
///
/// Single-use by construction, which is what bounds a resolution to the ONE body written after
/// it: whatever is not written is DISCARDED rather than left for a later body to match.
fn take_asset_forms_metadata() -> Option<(ServedListing, Vec<ServedFormMetadata>)> {
    ASSET_FORMS_METADATA.with(|slot| slot.borrow_mut().take())
}

/// Drop whatever resolution this thread may still hold: it belongs to no body being written
/// here.
///
/// Called where this service renders a FAILURE
/// ([`super::rest_json_error_body::DataZoneRestJson::serialize_error`]), so a call that
/// resolved a listing and then raised an error leaves nothing behind either — between them,
/// every answer this service writes empties the slot.
pub fn forget_asset_forms_metadata() {
    let _ = take_asset_forms_metadata();
}

/// The member `name` of `object` as the non-empty text it carries, or `None` — a listing's own
/// identifiers are non-empty strings the renderer always writes, so a body carrying none names
/// no listing a resolution can have been made for.
fn text(object: &Map<String, Value>, name: &str) -> Option<String> {
    let text = object.get(name)?.as_str()?;
    (!text.is_empty()).then(|| text.to_string())
}

/// `body` as this service sends it for `operation` — carrying every member the live wire
/// renders that the model does not declare — or `None` when this rule owns nothing about it:
/// a body that is not JSON, one that already carries the members, or one with nothing for
/// any rule to add.
#[must_use]
pub fn served_success_body(operation: &str, body: &[u8]) -> Option<Vec<u8>> {
    // EVERY body written takes whatever this thread holds, whichever operation is being
    // answered and whether or not the rule below writes anything: a resolution belongs to the
    // one answer written after it, so it is gone by the time the next one is rendered.
    let held = take_asset_forms_metadata();
    if PAYLOAD_BODY_OPERATIONS.contains(&operation) {
        return None;
    }
    let mut document: Value = serde_json::from_slice(body).ok()?;
    // Each rule answers whether it wrote anything; the form metadata is written BEFORE the
    // rendering configurations, so its entries are given one by the same walk every other
    // reported form goes through.
    let mut written = with_served_domain_summaries(operation, &mut document);
    written |= with_served_asset_forms_metadata(operation, &mut document, held);
    written |= with_served_rendering_configs(&mut document, MAX_REWRITE_DEPTH);
    if !written {
        return None;
    }
    serde_json::to_vec(&document).ok()
}

/// The domain summaries, also under the name the live wire renders them.
fn with_served_domain_summaries(operation: &str, document: &mut Value) -> bool {
    if operation != LIST_DOMAINS {
        return false;
    }
    let Some(object) = document.as_object_mut() else {
        return false;
    };
    if object.contains_key(SERVED_DOMAIN_SUMMARIES) {
        return false;
    }
    let Some(listed) = object.get(MODELLED_DOMAIN_SUMMARIES).cloned() else {
        return false;
    };
    object.insert(SERVED_DOMAIN_SUMMARIES.to_string(), listed);
    true
}

/// The form metadata of the published asset the reported listing records, from `held` — what
/// the read that answered THIS body resolved, already taken off the thread by the caller.
///
/// A body this rule owns nothing about — another operation's, one reporting another listing
/// revision, one that names no listing in full, or a data product's — is answered unchanged,
/// and the resolution is discarded with it.
fn with_served_asset_forms_metadata(
    operation: &str,
    document: &mut Value,
    held: Option<(ServedListing, Vec<ServedFormMetadata>)>,
) -> bool {
    if operation != GET_LISTING {
        return false;
    }
    let Some(object) = document.as_object_mut() else {
        return false;
    };
    // All three identifiers, or no listing this body could carry a resolution for: an
    // incomplete identity is never compared against what was held.
    let reported = match (
        text(object, DOMAIN_ID),
        text(object, ID),
        text(object, LISTING_REVISION),
    ) {
        (Some(domain_id), Some(listing_id), Some(listing_revision)) => ServedListing {
            domain_id,
            listing_id,
            listing_revision,
        },
        _ => return false,
    };
    let forms = held
        .filter(|(held_for, _)| held_for == &reported)
        .map(|(_, forms)| forms);
    // Only an ASSET listing carries the member: a data product's listing reports a data
    // product, whose own members the recording says nothing about.
    let Some(listing) = object
        .get_mut(ITEM)
        .and_then(Value::as_object_mut)
        .and_then(|item| item.get_mut(ASSET_LISTING))
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    if listing.contains_key(SERVED_ASSET_FORMS_METADATA) {
        return false;
    }
    let Some(forms) = forms else {
        // An asset listing is reported WITH this member, so a body written without one
        // resolved for it is a gap in this service rather than an answer: it is reported
        // without the member — never with another answer's, and never as an empty list, which
        // would state that the published asset carries no form — and said out loud, because
        // the read that reports a listing resolves one.
        ::tracing::warn!(
            operation = GET_LISTING,
            "no metadata was resolved for the asset listing being reported, so its forms are \
             not on the wire"
        );
        return false;
    };
    let entries: Vec<Value> = forms.iter().map(form_metadata_entry).collect();
    listing.insert(
        SERVED_ASSET_FORMS_METADATA.to_string(),
        Value::Array(entries),
    );
    true
}

/// One form of the published asset as its metadata entry: the form's name, and the type it
/// is an instance of when it names one. The rendering configuration is added by the walk
/// every reported form goes through ([`with_served_rendering_configs`]).
fn form_metadata_entry(form: &ServedFormMetadata) -> Value {
    let mut entry = Map::new();
    entry.insert(
        FORM_NAME.to_string(),
        Value::String(form.form_name.clone()),
    );
    if let Some(type_name) = form.type_name.as_deref() {
        entry.insert(TYPE_NAME.to_string(), Value::String(type_name.to_string()));
    }
    if let Some(type_revision) = form.type_revision.as_deref() {
        entry.insert(
            TYPE_REVISION.to_string(),
            Value::String(type_revision.to_string()),
        );
    }
    Value::Object(entry)
}

/// The rendering configuration of its form type on every metadata form `document` reports as
/// an instance of one, at whatever depth the shape carrying the forms is reported.
///
/// `depth` is how much further the walk may descend, so the recursion is bounded by this
/// module rather than by how deep a document happens to be: the bodies this service renders
/// are nested as its own modelled shapes are, and a document deeper than
/// [`MAX_REWRITE_DEPTH`] keeps whatever it carries below that.
fn with_served_rendering_configs(document: &mut Value, depth: usize) -> bool {
    let Some(depth) = depth.checked_sub(1) else {
        return false;
    };
    let mut written = false;
    match document {
        Value::Object(object) => {
            for (name, child) in object.iter_mut() {
                if FORM_LIST_MEMBERS.contains(&name.as_str()) {
                    if let Some(forms) = child.as_array_mut() {
                        for form in forms.iter_mut() {
                            written |= with_rendering_config(form);
                        }
                    }
                }
                written |= with_served_rendering_configs(child, depth);
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                written |= with_served_rendering_configs(item, depth);
            }
        }
        _ => {}
    }
    written
}

/// `form` carrying the rendering configuration of its type — unless it is not a form at all
/// (an entry of another kind that happens to sit in such a list), names no form type to take
/// a configuration from, or already carries one.
fn with_rendering_config(form: &mut Value) -> bool {
    let Some(object) = form.as_object_mut() else {
        return false;
    };
    if !object.contains_key(FORM_NAME)
        || !object.contains_key(TYPE_NAME)
        || object.contains_key(SERVED_RENDERING_CONFIG)
    {
        return false;
    }
    object.insert(SERVED_RENDERING_CONFIG.to_string(), rendering_config());
    true
}

/// `resp` as this service answers `operation`: a success whose body carries the members the
/// live wire renders ([`served_success_body`]).
///
/// A response this rule owns nothing about is returned untouched — status, headers and every
/// byte of the body exactly as the renderer wrote them.
#[must_use]
pub fn with_served_success_body(operation: &str, resp: Response) -> Response {
    let rewritten = {
        // A success body of this protocol is built in memory by its renderer, so the bytes
        // are readable here; a streamed body carries no member list and is left alone.
        let Some(bytes) = resp.body().bytes() else {
            return resp;
        };
        match served_success_body(operation, bytes) {
            Some(rewritten) => rewritten,
            None => return resp,
        }
    };
    with_body(resp, rewritten)
}

#[cfg(test)]
mod tests {
    use super::{
        forget_asset_forms_metadata, hold_asset_forms_metadata, served_success_body,
        with_served_success_body, ServedFormMetadata, ServedListing, SERVED_ASSET_FORMS_METADATA,
        SERVED_DOMAIN_SUMMARIES, SERVED_RENDERING_CONFIG,
    };
    use aws_smithy_types::body::SdkBody;
    use serde_json::{json, Value};

    /// A 200 response carrying `body`.
    fn response(body: &str) -> aws_smithy_runtime_api::http::Response {
        aws_smithy_runtime_api::http::Response::new(
            aws_smithy_runtime_api::http::StatusCode::try_from(200).expect("a valid status"),
            SdkBody::from(body),
        )
    }

    /// The rewritten body of `operation`, as a JSON document.
    fn rewritten(case: &str, operation: &str, rendered: &Value) -> Value {
        let bytes = serde_json::to_vec(rendered).expect("the row serializes");
        let rewritten = served_success_body(operation, &bytes)
            .unwrap_or_else(|| panic!("case {case:?}: expected a rewritten body"));
        serde_json::from_slice(&rewritten).expect("the rewritten body is JSON")
    }

    /// The rendering configuration every reported form must carry.
    fn expected_config() -> Value {
        json!({ "collapse": false })
    }

    /// RULE over the bodies the framework renderer writes for the domain listing: the
    /// summaries are carried under the served name as well, with the same value — whatever
    /// the list holds, and whatever else the body carries. The rows differ along how many
    /// domains are listed and whether the body carries a pagination token.
    #[test]
    fn the_domain_listing_carries_its_summaries_under_the_served_name() {
        let rows: &[(&str, Value)] = &[
            ("no domains at all", json!({ "items": [] })),
            (
                "one domain",
                json!({ "items": [{ "id": "dzd_1", "name": "a" }] }),
            ),
            (
                "a page with more to come",
                json!({
                    "items": [{ "id": "dzd_1" }, { "id": "dzd_2" }],
                    "nextToken": "647a645f32",
                }),
            ),
        ];

        for (case, rendered) in rows {
            let document = rewritten(case, "ListDomains", rendered);
            assert_eq!(
                document.get(SERVED_DOMAIN_SUMMARIES),
                rendered.get("items"),
                "case {case:?}: expected the served member to carry the summaries, got \
                 {document}"
            );
            assert_eq!(
                document.get("items"),
                rendered.get("items"),
                "case {case:?}: the modelled member must be unchanged, got {document}"
            );
            assert_eq!(
                document.get("nextToken"),
                rendered.get("nextToken"),
                "case {case:?}: every other member must be unchanged, got {document}"
            );
        }
    }

    /// RULE over the bodies the renderer writes for an answer reporting metadata forms:
    /// every form that names a form TYPE carries that type's rendering configuration beside
    /// the members the model declares, which keep their values, and a form naming no type
    /// carries none. The rows differ along which member the forms are listed under, how many
    /// there are, whether each names a type or content, and how deeply the shape carrying
    /// them is nested.
    #[test]
    fn every_reported_form_carries_its_types_rendering_configuration() {
        // (case, the operation, the body the renderer wrote, the path to the form list)
        let rows: &[(&str, &str, Value, &[&str])] = &[
            (
                "an asset's one typed form",
                "CreateAsset",
                json!({
                    "id": "asset1",
                    "formsOutput": [{
                        "formName": "OrderForm",
                        "typeName": "OrderForm",
                        "typeRevision": "1",
                        "content": "{}",
                    }],
                }),
                &["formsOutput"],
            ),
            (
                "three forms, one naming no type at all",
                "GetAsset",
                json!({
                    "formsOutput": [
                        { "formName": "a", "typeName": "T", "typeRevision": "2" },
                        { "formName": "b", "content": "not json" },
                        { "formName": "c" },
                    ],
                    "readOnlyFormsOutput": [],
                }),
                &["formsOutput"],
            ),
            (
                "a subscription request's metadata forms",
                "CreateSubscriptionRequest",
                json!({
                    "metadataForms": [{ "formName": "Justification", "typeName": "J" }],
                }),
                &["metadataForms"],
            ),
            (
                "a data source's asset forms",
                "CreateDataSource",
                json!({
                    "assetFormsOutput": [{ "formName": "GlueForm", "typeName": "GlueForm" }],
                }),
                &["assetFormsOutput"],
            ),
            (
                "forms on a shape nested in a list",
                "Search",
                json!({
                    "items": [{
                        "assetItem": {
                            "formsOutput": [{ "formName": "nested", "typeName": "T" }],
                        },
                    }],
                }),
                &["items", "0", "assetItem", "formsOutput"],
            ),
        ];

        for (case, operation, rendered, path) in rows {
            let document = rewritten(case, operation, rendered);
            let mut listed = &document;
            for step in path.iter() {
                listed = match step.parse::<usize>() {
                    Ok(index) => listed
                        .get(index)
                        .unwrap_or_else(|| panic!("case {case:?}: no element {step} in {document}")),
                    Err(_) => listed
                        .get(*step)
                        .unwrap_or_else(|| panic!("case {case:?}: no member {step} in {document}")),
                };
            }
            let forms = listed
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: expected a form list, got {listed}"));
            let before = rendered_forms(rendered, path);
            assert_eq!(
                forms.len(),
                before.len(),
                "case {case:?}: the form list must keep its length, got {listed}"
            );
            for (form, was) in forms.iter().zip(before.iter()) {
                // The configuration belongs to the form's TYPE, so a form naming none
                // carries no block at all.
                let expected = was.get("typeName").map(|_| expected_config());
                assert_eq!(
                    form.get(SERVED_RENDERING_CONFIG),
                    expected.as_ref(),
                    "case {case:?}: expected rendering configuration {expected:?}, got {form}"
                );
                for (member, value) in was.as_object().expect("a form object") {
                    assert_eq!(
                        form.get(member.as_str()),
                        Some(value),
                        "case {case:?}: member {member:?} must be unchanged, got {form}"
                    );
                }
            }
        }
    }

    /// The form list `path` names in the body as the renderer wrote it.
    fn rendered_forms(rendered: &Value, path: &[&str]) -> Vec<Value> {
        let mut at = rendered;
        for step in path {
            at = match step.parse::<usize>() {
                Ok(index) => &at[index],
                Err(_) => &at[*step],
            };
        }
        at.as_array().cloned().unwrap_or_default()
    }

    /// RULE: the listing read reports the form metadata resolved for exactly the listing
    /// revision in the body, each entry carrying the form's name, its type when it names one
    /// and the rendering configuration. The rows differ along how many forms the snapshot
    /// recorded and whether each names a type.
    #[test]
    fn a_reported_asset_listing_carries_the_metadata_of_the_forms_it_recorded() {
        // (case, the forms the read resolved, the entries expected on the wire)
        let rows: &[(&str, Vec<ServedFormMetadata>, Value)] = &[
            ("a listing of an asset with no form", Vec::new(), json!([])),
            (
                "one typed form",
                vec![ServedFormMetadata {
                    form_name: "OrderForm".to_string(),
                    type_name: Some("OrderForm".to_string()),
                    type_revision: Some("1".to_string()),
                }],
                json!([{
                    "formName": "OrderForm",
                    "typeName": "OrderForm",
                    "typeRevision": "1",
                    "renderingConfig": { "collapse": false },
                }]),
            ),
            (
                "two forms, the second naming no type",
                vec![
                    ServedFormMetadata {
                        form_name: "a".to_string(),
                        type_name: Some("T".to_string()),
                        type_revision: Some("3".to_string()),
                    },
                    ServedFormMetadata {
                        form_name: "b".to_string(),
                        type_name: None,
                        type_revision: None,
                    },
                ],
                json!([
                    {
                        "formName": "a",
                        "typeName": "T",
                        "typeRevision": "3",
                        "renderingConfig": { "collapse": false },
                    },
                    // Naming no form type, this one has no type configuration to report.
                    { "formName": "b" },
                ]),
            ),
        ];

        for (case, resolved, expected) in rows {
            let listing = ServedListing {
                domain_id: "dzd_metadata".to_string(),
                listing_id: "listing1".to_string(),
                listing_revision: "2".to_string(),
            };
            hold_asset_forms_metadata(listing, resolved.clone());
            let rendered = json!({
                "domainId": "dzd_metadata",
                "id": "listing1",
                "listingRevision": "2",
                "item": { "assetListing": { "assetId": "asset1", "forms": "{}" } },
            });
            let document = rewritten(case, "GetListing", &rendered);
            let served = document
                .get("item")
                .and_then(|item| item.get("assetListing"))
                .and_then(|listing| listing.get(SERVED_ASSET_FORMS_METADATA));
            assert_eq!(
                served,
                Some(expected),
                "case {case:?}: expected the served form metadata, got {document}"
            );
            assert_eq!(
                document
                    .get("item")
                    .and_then(|item| item.get("assetListing"))
                    .and_then(|listing| listing.get("assetId")),
                Some(&json!("asset1")),
                "case {case:?}: every modelled member must be unchanged, got {document}"
            );
        }
    }

    /// What one read resolved. Held afresh per row, because a hold is single-use.
    fn hold_one(revision: &str) {
        hold_asset_forms_metadata(
            ServedListing {
                domain_id: "dzd_held".to_string(),
                listing_id: "listing1".to_string(),
                listing_revision: revision.to_string(),
            },
            vec![ServedFormMetadata {
                form_name: "held".to_string(),
                type_name: Some("Held".to_string()),
                type_revision: Some("1".to_string()),
            }],
        );
    }

    /// RULE: a resolution belongs to the ONE listing revision it was made for, and to the ONE
    /// body written after it. A body reporting anything else — another listing, another
    /// revision, a data product, or no complete listing identity at all — is answered without
    /// the member rather than with another call's metadata, and the resolution is gone either
    /// way.
    #[test]
    fn metadata_held_for_another_answer_is_never_written() {
        // (case, the body the renderer wrote for a different answer)
        for (case, rendered) in [
            (
                "another listing of the same domain",
                json!({
                    "domainId": "dzd_held",
                    "id": "listing2",
                    "listingRevision": "1",
                    "item": { "assetListing": { "assetId": "asset1" } },
                }),
            ),
            (
                "another revision of the same listing",
                json!({
                    "domainId": "dzd_held",
                    "id": "listing1",
                    "listingRevision": "2",
                    "item": { "assetListing": { "assetId": "asset1" } },
                }),
            ),
            (
                "a listing of a data product rather than an asset",
                json!({
                    "domainId": "dzd_held",
                    "id": "listing1",
                    "listingRevision": "1",
                    "item": { "dataProductListing": { "dataProductId": "product1" } },
                }),
            ),
            (
                "a body naming no domain",
                json!({
                    "id": "listing1",
                    "listingRevision": "1",
                    "item": { "assetListing": { "assetId": "asset1" } },
                }),
            ),
            (
                "a body whose listing identifier is empty",
                json!({
                    "domainId": "dzd_held",
                    "id": "",
                    "listingRevision": "1",
                    "item": { "assetListing": { "assetId": "asset1" } },
                }),
            ),
        ] {
            hold_one("1");
            let bytes = serde_json::to_vec(&rendered).expect("the row serializes");
            assert!(
                served_success_body("GetListing", &bytes).is_none(),
                "case {case:?}: expected no rewrite"
            );
            // The resolution was taken by that write, so the listing it WAS made for is no
            // longer served from it either: a resolution never outlives one body.
            let its_own = serde_json::to_vec(&json!({
                "domainId": "dzd_held",
                "id": "listing1",
                "listingRevision": "1",
                "item": { "assetListing": { "assetId": "asset1" } },
            }))
            .expect("the row serializes");
            assert!(
                served_success_body("GetListing", &its_own).is_none(),
                "case {case:?}: a taken resolution must not be written onto a later body"
            );
        }
    }

    /// RULE: one resolution serves ONE body — rendering the same listing again without a
    /// fresh resolution reports no form metadata rather than repeating the last one.
    #[test]
    fn a_resolution_serves_one_body_only() {
        hold_one("1");
        let rendered = serde_json::to_vec(&json!({
            "domainId": "dzd_held",
            "id": "listing1",
            "listingRevision": "1",
            "item": { "assetListing": { "assetId": "asset1" } },
        }))
        .expect("the body serializes");
        let first = served_success_body("GetListing", &rendered)
            .expect("the body the resolution was made for is rewritten");
        let document: Value = serde_json::from_slice(&first).expect("the body is JSON");
        assert!(
            document
                .get("item")
                .and_then(|item| item.get("assetListing"))
                .and_then(|listing| listing.get(SERVED_ASSET_FORMS_METADATA))
                .is_some(),
            "the first body must carry the resolved metadata, got {document}"
        );
        assert!(
            served_success_body("GetListing", &rendered).is_none(),
            "a second body must not be written from the same resolution"
        );
    }

    /// RULE: a resolution is gone by the time the NEXT answer is rendered, whatever that
    /// answer is — another operation's success body, a body this rule owns nothing about, or a
    /// failure — so no answer can ever be written from one made for an earlier call. The rows
    /// differ along which answer is rendered in between.
    #[test]
    fn the_next_answer_this_service_writes_drops_an_unused_resolution() {
        // (case, what is answered between the resolution and the listing body)
        let answered_between: &[(&str, fn())] = &[
            ("another operation's success body", || {
                let _ = served_success_body("GetDomain", br#"{"id":"dzd_held"}"#);
            }),
            ("a listing body naming another revision", || {
                let _ = served_success_body(
                    "GetListing",
                    br#"{"domainId":"dzd_held","id":"listing1","listingRevision":"7"}"#,
                );
            }),
            ("the one operation whose body is a stored payload", || {
                let _ = served_success_body("GetLineageEvent", br#"{"eventType":"START"}"#);
            }),
            ("a failure", forget_asset_forms_metadata),
        ];
        let its_own = serde_json::to_vec(&json!({
            "domainId": "dzd_held",
            "id": "listing1",
            "listingRevision": "1",
            "item": { "assetListing": { "assetId": "asset1" } },
        }))
        .expect("the body serializes");

        for (case, answer) in answered_between {
            hold_one("1");
            answer();
            assert!(
                served_success_body("GetListing", &its_own).is_none(),
                "case {case:?}: the resolution must have been dropped by the answer in between"
            );
        }
    }

    /// Nothing to rewrite: another operation's body, a body carrying no summaries, one that
    /// already carries the served member, a form list that is not one, a form naming no form
    /// type, one that is not an object, one that is not JSON, and the one operation whose
    /// body is a stored payload.
    #[test]
    fn a_body_this_rule_does_not_own_is_left_alone() {
        for (case, operation, body) in [
            ("another operation", "GetDomain", r#"{"items":[]}"#),
            ("no summaries member", "ListDomains", r#"{"nextToken":"a"}"#),
            (
                "already served",
                "ListDomains",
                r#"{"items":[],"domains":[]}"#,
            ),
            ("an empty form list", "GetAsset", r#"{"formsOutput":[]}"#),
            (
                "a form already carrying its configuration",
                "GetAsset",
                r#"{"formsOutput":[{"formName":"a","typeName":"T","renderingConfig":{"collapse":true}}]}"#,
            ),
            (
                "a form naming no form type",
                "GetAsset",
                r#"{"formsOutput":[{"formName":"a","content":"{}"}]}"#,
            ),
            (
                "an asset type's form entries, which are no forms",
                "GetAssetType",
                r#"{"formsOutput":{"OrderForm":{"typeName":"OrderForm","required":true}}}"#,
            ),
            (
                "a stored payload served back",
                "GetLineageEvent",
                r#"{"formsOutput":[{"formName":"a","typeName":"T"}]}"#,
            ),
            ("not an object", "ListDomains", "[]"),
            ("not JSON", "ListDomains", "<Error/>"),
        ] {
            assert!(
                served_success_body(operation, body.as_bytes()).is_none(),
                "case {case:?}: expected no rewrite"
            );
            let answered = with_served_success_body(operation, response(body));
            assert_eq!(
                answered.body().bytes().expect("bytes"),
                body.as_bytes(),
                "case {case:?}: the body must be byte-identical"
            );
        }
    }

    /// A rewritten body is described by the `content-length` the renderer advertised.
    #[test]
    fn a_rewritten_body_is_described_by_its_advertised_length() {
        let body = r#"{"items":[]}"#;
        let mut resp = response(body);
        resp.headers_mut()
            .insert("content-length", body.len().to_string());
        let answered = with_served_success_body("ListDomains", resp);
        let bytes = answered.body().bytes().expect("bytes").to_vec();
        let advertised = answered.headers().get("content-length");
        assert_eq!(
            advertised,
            Some(bytes.len().to_string().as_str()),
            "the advertised length must describe the rewritten body, got {advertised:?}"
        );
    }
}
