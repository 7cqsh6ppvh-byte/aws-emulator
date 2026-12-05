// SPDX-License-Identifier: CC0-1.0

//! The criteria a FILTERED export is taken with: WHICH items it writes, and which of their
//! attributes.
//!
//! "Contains the filter criteria used to limit which items are included in an export. If
//! you don't include this parameter, all items and attributes are exported"
//! (`FilterSpecification`). The three expression members it carries are the ones a READ of
//! the same table narrows its page with, in the same languages:
//!
//! * `KeyConditionExpression` "filters items by key values ... This parameter uses the same
//!   syntax as `KeyConditionExpression` in `Query`" (`FilterSpecification$KeyConditionExpression`),
//!   so it is read by the one parser this crate has for that member
//!   ([`crate::ops::query::parse_key_condition_expression`]) and bound to the table's own key
//!   schema by the one resolution that binds it ([`crate::ops::query::KeyCondition`]);
//! * `FilterExpression` "uses the same syntax as `FilterExpression` in `Query` and `Scan`"
//!   (`$FilterExpression`), so it is the filter both of those reads state
//!   ([`ReadFilter`]) — and the same RULE holds over it, "when you provide [a
//!   `KeyConditionExpression`], `FilterExpression` can only reference non-key attributes"
//!   ($KeyConditionExpression), while a filtered export that states no key condition "can
//!   also reference key attributes" ($FilterExpression) — refused in the sentence THIS
//!   surface words its own refusals with ([`FILTER_KEY_ATTRIBUTE_CLAUSE`]) rather than in the
//!   one the reads state;
//! * `ProjectionExpression` names "the attributes you want to retrieve for items included in
//!   the export", which is the projection a read reports by
//!   ([`projection_expression_paths`], [`project_paths`]).
//!
//! So nothing about the language of a filtered export is written twice: this file is the
//! ORDER those rules are asked in for this surface and the selection they make of the
//! table's own data, and the export records what the request stated
//! ([`RequestedExportFilter`]) so its readers report the criteria it was taken with.
//!
//! It lives beside [`super`] rather than inside it because it is one concern — which data a
//! filtered export writes — and `super` re-exports it, so every caller still names it
//! `crate::state::…`.

use super::*;

/// The member a filtered export's condition over the items arrives in, which is what its
/// refusals name.
const FILTER_EXPRESSION: &str = "FilterExpression";

/// The member its condition over the KEY values arrives in.
const KEY_CONDITION_EXPRESSION: &str = "KeyConditionExpression";

/// The member the attributes it writes are named in.
const PROJECTION_EXPRESSION: &str = "ProjectionExpression";

/// What one `FilterSpecification` STATED, as the request stated it.
///
/// Held on the export's request record for the reason the incremental period is
/// ([`RequestedIncrementalExport`]): a repeat under the same `ClientToken` has to be told
/// from a changed one, and it is what the export readers report as the criteria the export
/// was taken with ([`Self::describe`]).
#[derive(Debug, Clone)]
pub struct RequestedExportFilter {
    /// "A condition that filters which items are included in the export"
    /// (`FilterSpecification$FilterExpression`).
    pub filter_expression: Option<String>,
    /// "The attributes you want to retrieve for items included in the export"
    /// (`$ProjectionExpression`).
    pub projection_expression: Option<String>,
    /// "A condition expression that filters items by key values" (`$KeyConditionExpression`).
    pub key_condition_expression: Option<String>,
    /// "One or more substitution tokens for attribute names in an expression"
    /// (`$ExpressionAttributeNames`), in name order so one request always compares the same
    /// way.
    pub expression_attribute_names: BTreeMap<String, String>,
    /// "One or more values that can be substituted in an expression"
    /// (`$ExpressionAttributeValues`), in token order for the same reason.
    pub expression_attribute_values: BTreeMap<String, AttributeValue>,
}

impl RequestedExportFilter {
    /// The criteria `stated` states, as the record keeps them.
    pub fn stated(stated: &FilterSpecification) -> Self {
        Self {
            filter_expression: stated.filter_expression.clone(),
            projection_expression: stated.projection_expression.clone(),
            key_condition_expression: stated.key_condition_expression.clone(),
            expression_attribute_names: stated
                .expression_attribute_names
                .iter()
                .flatten()
                .map(|(token, name)| (token.clone(), name.clone()))
                .collect(),
            expression_attribute_values: stated
                .expression_attribute_values
                .iter()
                .flatten()
                .map(|(token, value)| (token.clone(), value.clone()))
                .collect(),
        }
    }

    /// These criteria as the export readers report them
    /// (`ExportDescription$FilterSpecification`): "the filter criteria applied to the
    /// export", read back from the record so every reader reports what the export was taken
    /// with.
    pub fn describe(&self) -> FilterSpecification {
        FilterSpecification {
            filter_expression: self.filter_expression.clone(),
            projection_expression: self.projection_expression.clone(),
            key_condition_expression: self.key_condition_expression.clone(),
            expression_attribute_names: (!self.expression_attribute_names.is_empty()).then(|| {
                self.expression_attribute_names
                    .iter()
                    .map(|(token, name)| (token.clone(), name.clone()))
                    .collect()
            }),
            expression_attribute_values: (!self.expression_attribute_values.is_empty()).then(|| {
                self.expression_attribute_values
                    .iter()
                    .map(|(token, value)| (token.clone(), value.clone()))
                    .collect()
            }),
        }
    }

    /// The substituted VALUES as one comparable rendering: the DynamoDB JSON form of each
    /// ([`attribute_value_json`]), which is how two requests' values are told apart —
    /// `AttributeValue` is a wire union with no equality of its own, and the rendering is the
    /// one form of a value this service already writes.
    fn compared_values(&self) -> BTreeMap<&str, ::serde_json::Value> {
        self.expression_attribute_values
            .iter()
            .map(|(token, value)| (token.as_str(), attribute_value_json(value)))
            .collect()
    }
}

/// Two stated filters are the same ask when every member they state is the same, the
/// substituted values included: what a replayed `ClientToken` is compared on
/// ([`ExportRequest`]).
impl PartialEq for RequestedExportFilter {
    fn eq(&self, other: &Self) -> bool {
        self.filter_expression == other.filter_expression
            && self.projection_expression == other.projection_expression
            && self.key_condition_expression == other.key_condition_expression
            && self.expression_attribute_names == other.expression_attribute_names
            && self.compared_values() == other.compared_values()
    }
}

impl Eq for RequestedExportFilter {}

/// The clause a filtered export refuses a `FilterExpression` that speaks of a primary-key
/// attribute of the exported table with, while a `KeyConditionExpression` selects by that key
/// — "when you provide this parameter, FilterExpression can only reference non-key
/// attributes" (`FilterSpecification$KeyConditionExpression`).
///
/// The rule is the one the READS of this service keep over the same two members, but the
/// SENTENCE is this surface's own: it names the member the criteria state the condition in,
/// the rule as this surface words it, and — appended by [`filter_key_attribute_refusal`] — the
/// key attribute the filter named. Each surface words the refusals it states itself, so an
/// export is never answered with the sentence a read of the same table states.
const FILTER_KEY_ATTRIBUTE_CLAUSE: &str =
    "Invalid FilterExpression: key attributes are not allowed in the filter expression when a \
     KeyConditionExpression is present: ";

/// How a filtered export refuses `key`, a primary-key attribute of the exported table its
/// `FilterExpression` names beside a `KeyConditionExpression`: this surface's own clause for
/// the defect ([`FILTER_KEY_ATTRIBUTE_CLAUSE`]), stated under the opening this surface states
/// its own request refusals with ([`INVALID_REQUEST_PREFIX`]) and ending in the attribute
/// name the filter spoke of, as the criteria resolved it.
fn filter_key_attribute_refusal(key: &str) -> RequestError {
    RequestError::Validation(format!(
        "{INVALID_REQUEST_PREFIX}{FILTER_KEY_ATTRIBUTE_CLAUSE}{key}"
    ))
}

/// How this surface refuses an entry of the expression attribute map that is too long.
///
/// AWS's own sentence for that defect ([`SUBSTITUTION_KEY_TOO_LONG_CLAUSE`]), stated under the
/// opening this surface states its own request refusals with ([`INVALID_REQUEST_PREFIX`]) and
/// carrying no variable part: it names neither the map the entry sat in, nor which half of the
/// entry was too long, nor how long it was.
fn filter_entry_too_long() -> RequestError {
    RequestError::Validation(format!(
        "{INVALID_REQUEST_PREFIX}{SUBSTITUTION_KEY_TOO_LONG_CLAUSE}"
    ))
}

/// Hold every entry of the criteria's expression attribute map to the length an entry of it
/// may carry.
///
/// Each entry maps a token to what it stands for, and this surface bounds the entry rather
/// than one half of it: the KEY is the token an expression writes — "one or more substitution
/// tokens for attribute names in an expression"
/// (`FilterSpecification$ExpressionAttributeNames`), and the same for the values the other
/// table binds (`$ExpressionAttributeValues`) — and the VALUE of a names entry is the
/// attribute name that token stands for, so both are held to the length a substitution token
/// may be ([`substitution_key_too_long`]), counted in BYTES. One bound over both halves is
/// what AWS's sentence for the defect states: it names neither the half that was too long nor
/// its size ([`filter_entry_too_long`]).
///
/// A names entry whose value is past the bound the MODEL declares on an attribute name is
/// refused ahead of this, by the walk that validates the request against the model
/// (`src/service.rs` words that refusal); what is settled here is the tighter bound this
/// surface keeps inside it.
///
/// A values entry's VALUE is an attribute value rather than a name, and is held to the rules
/// every value a request carries is held to ([`check_bare_substituted_value`]).
fn check_filter_expression_attribute_map(
    stated: &FilterSpecification,
) -> Result<(), RequestError> {
    let names_entry_too_long = stated
        .expression_attribute_names
        .iter()
        .flatten()
        .any(|(token, name)| {
            substitution_key_too_long(token) || substitution_key_too_long(name)
        });
    let values_token_too_long = stated
        .expression_attribute_values
        .iter()
        .flatten()
        .any(|(token, _)| substitution_key_too_long(token));
    if names_entry_too_long || values_token_too_long {
        return Err(filter_entry_too_long());
    }
    Ok(())
}

/// What one `FilterSpecification` STATES, read by the languages of the members it states its
/// criteria in: everything about those criteria that the REQUEST alone decides.
///
/// A stage of its own because of WHEN it is asked. None of the rules here depends on the
/// table the criteria are read against, so they are all settled BEFORE the `TableArn` the
/// export addresses is resolved: criteria no table could be exported with are refused as the
/// malformed request they are, rather than reported as a table that is not there. What the
/// TABLE settles about them — the key schema a key condition binds to, and the attributes a
/// path may reach inside — is bound to it afterwards ([`Self::bound_to`]).
#[derive(Debug)]
pub struct StatedExportFilter {
    /// The condition over the items, in the form both reads of this service state it
    /// ([`ReadFilter`]).
    filter: ReadFilter<'static>,
    /// The comparisons the condition over the KEY values states, as its own parser read
    /// them and before any key schema is in hand.
    comparisons: Option<Vec<crate::ops::query::Comparison>>,
    /// The attributes each exported item carries, and none at all where the request named
    /// no projection.
    projection: Vec<DocumentPath>,
}

/// WHICH of a table's items one export writes and which of their attributes: the criteria
/// of [`RequestedExportFilter`] read against the table the export reads.
///
/// An export that states no `FilterSpecification` selects every item and every attribute —
/// "if you don't include this parameter, all items and attributes are exported" — which is
/// what [`StatedExportFilter::unfiltered`] states.
#[derive(Debug)]
pub struct ExportSelection {
    /// The condition over the items, in the form both reads of this service state it
    /// ([`ReadFilter`]).
    filter: ReadFilter<'static>,
    /// The condition over the KEY values, bound to the table's own key schema.
    key_condition: Option<crate::ops::query::KeyCondition>,
    /// The attributes each exported item carries, and every attribute where the request
    /// named none.
    projection: Vec<DocumentPath>,
}

impl StatedExportFilter {
    /// The criteria an export that states none makes: every item, every attribute.
    pub fn unfiltered() -> Self {
        Self {
            filter: ReadFilter::Unfiltered,
            comparisons: None,
            projection: Vec::new(),
        }
    }

    /// The criteria `stated` states, with every rule the REQUEST alone decides asked of them
    /// — in the order a read of the same table asks them in:
    ///
    /// * each entry of the expression attribute map is inside the length its halves may
    ///   carry ([`check_filter_expression_attribute_map`]), which is settled first because an
    ///   entry no expression could write or resolve names nothing whichever expressions were
    ///   sent beside it;
    /// * the VALUES the criteria compare against, held to the documented rules for their
    ///   types exactly as a value a read compares against is;
    /// * each expression, read by the parser of the member it arrived in — so a text none of
    ///   those languages can read is refused before any item is selected;
    /// * both substitution tables, held to the expressions beside them: every token an
    ///   expression dereferences is defined, and every token defined is referenced.
    pub fn of(stated: Option<&FilterSpecification>) -> Result<Self, RequestError> {
        let Some(stated) = stated else {
            return Ok(Self::unfiltered());
        };
        let names = stated.expression_attribute_names.as_ref();
        let values = stated.expression_attribute_values.as_ref();
        check_filter_expression_attribute_map(stated)?;
        for (placeholder, value) in values.iter().copied().flatten() {
            check_bare_substituted_value(placeholder, value)?;
        }
        check_substitution_total(values).map_err(unenveloped)?;
        // The filter over the items: the one both reads of this service state, which is
        // what makes "the same syntax as FilterExpression in Query and Scan" the same
        // syntax. No LEGACY filter reaches this surface — a `FilterSpecification` has no
        // member for one — so this states the expression alone.
        let filter = ReadFilter::resolve(
            FILTER_EXPRESSION,
            stated.filter_expression.as_deref(),
            None,
            None,
            Substitutions::new(names, values),
        )?;
        let comparisons = match stated.key_condition_expression.as_deref() {
            Some(expression) => Some(crate::ops::query::parse_key_condition_expression(
                expression, names, values,
            )?),
            None => None,
        };
        let projection = match stated.projection_expression.as_deref() {
            Some(expression) => projected_paths(
                PROJECTION_EXPRESSION,
                projection_expression_paths(
                    PROJECTION_EXPRESSION,
                    expression,
                    Substitutions::new(names, values),
                )?,
            )?,
            None => Vec::new(),
        };
        // Every token either table defines must be one these expressions reference, and
        // every token they dereference must be one the tables define — the rule every
        // operation that takes expression members is held to. The key condition answers the
        // undefined tokens of its OWN text where it is parsed, in the order that text states
        // its operands' defects, exactly as `Query` leaves them to it.
        Substitutions::new(names, values).check_all_referenced_outside(
            &[
                (FILTER_EXPRESSION, stated.filter_expression.as_deref()),
                (
                    KEY_CONDITION_EXPRESSION,
                    stated.key_condition_expression.as_deref(),
                ),
                (
                    PROJECTION_EXPRESSION,
                    stated.projection_expression.as_deref(),
                ),
            ],
            &[KEY_CONDITION_EXPRESSION],
        )?;
        Ok(Self {
            filter,
            comparisons,
            projection,
        })
    }

    /// The selection these criteria make of `table`'s items: what the TABLE settles about
    /// them, once the table they are read against is in hand.
    ///
    /// * the key condition, bound to the table's own key schema, which is where a condition
    ///   that misses a key schema element or constrains it in a way the member does not take
    ///   is refused ([`crate::ops::query::KeyCondition`]);
    /// * "when you provide this parameter, `FilterExpression` can only reference non-key
    ///   attributes" (`$KeyConditionExpression`), which is the rule the reads of this service
    ///   keep over the same two members, stated in the sentence THIS surface words that
    ///   refusal with ([`filter_key_attribute_refusal`]);
    /// * and the paths either condition addresses, held to the key schema the way a read's
    ///   are ([`check_scalar_key_paths`]).
    pub fn bound_to(self, table: &Table) -> Result<ExportSelection, RequestError> {
        let Self {
            filter,
            comparisons,
            projection,
        } = self;
        let key_condition = match comparisons {
            Some(comparisons) => Some(crate::ops::query::KeyCondition::resolve(
                table,
                &table.key_schema,
                comparisons,
            )?),
            None => None,
        };
        // "When you provide this parameter, FilterExpression can only reference non-key
        // attributes" (`$KeyConditionExpression`): the key attributes in force are the
        // table's own, since an export reads the table itself rather than one of its
        // indexes. A filtered export that states NO key condition is held to no such rule —
        // "if you don't provide KeyConditionExpression, this expression can also reference
        // key attributes" (`$FilterExpression`).
        if let Some(condition) = &key_condition {
            if let Some(key) = condition.key_named_among(&filter.attributes()) {
                // ONE rule, and the sentence the surface that states it words it with: this
                // export's own ([`filter_key_attribute_refusal`]), which is not the one the
                // reads of the same table state over the same two members
                // ([`ReadFilter::key_attribute_refusal`]).
                return Err(filter_key_attribute_refusal(key));
            }
        }
        // A key attribute is declared as a scalar, so a path that reaches inside one
        // addresses no location this table can hold — asked of the attributes the export
        // writes and of the ones its filter reads, which is where a read asks it.
        check_scalar_key_paths(table, projection.iter())?;
        check_scalar_key_paths(table, filter.document_paths())?;
        Ok(ExportSelection {
            filter,
            key_condition,
            projection,
        })
    }
}

impl ExportSelection {
    /// Whether this export writes `item`: "only items that match the key conditions and
    /// filter expressions are exported" (`ExportTableToPointInTime$FilterSpecification`), so
    /// an item has to satisfy both.
    pub fn writes(&self, table: &Table, item: &Item) -> Result<bool, RequestError> {
        if let Some(condition) = &self.key_condition {
            if !condition.matches_entry(table, item)? {
                return Ok(false);
            }
        }
        self.filter.matches(item)
    }

    /// WHICH of a selected item's attributes this export writes: the ones the projection
    /// names, and every one of them where the request named no projection — "if you don't
    /// specify this parameter, all attributes are exported"
    /// (`FilterSpecification$ProjectionExpression`).
    pub fn written(&self, item: &Item) -> Item {
        if self.projection.is_empty() {
            return item.clone();
        }
        project_paths(item, &self.projection)
    }

    /// Whether this export writes the CHANGE `change` reports, and that change with each
    /// image it carries narrowed to the attributes the export writes.
    ///
    /// An incremental export reports what a period did to an item, as the images on either
    /// side of it ([`ItemChange`]) — so the criteria are read against the image the record
    /// reports the item AS: the new one where the period left the item in place, and the old
    /// one where it removed it. The item's KEYS are the record's own member rather than part
    /// of either image, so the projection does not narrow them: a change record addresses
    /// the item it is about.
    pub fn writes_change(
        &self,
        table: &Table,
        change: &ItemChange,
    ) -> Result<Option<ItemChange>, RequestError> {
        let Some(reported) = change.new_image.as_ref().or(change.old_image.as_ref()) else {
            return Ok(None);
        };
        if !self.writes(table, reported)? {
            return Ok(None);
        }
        Ok(Some(ItemChange {
            at: change.at,
            keys: change.keys.clone(),
            old_image: change.old_image.as_ref().map(|image| self.written(image)),
            new_image: change.new_image.as_ref().map(|image| self.written(image)),
        }))
    }
}
