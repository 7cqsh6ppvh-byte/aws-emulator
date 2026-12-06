// SPDX-License-Identifier: CC0-1.0

//! The searchable INVENTORY of a domain: the entries an inventory search answers from,
//! the attributes it matches, filters and sorts them on, and the evaluation of one query
//! over them.
//!
//! An inventory search is scoped to one kind of resource (`InventorySearchScope` is ASSET
//! | GLOSSARY | GLOSSARY_TERM | DATA_PRODUCT, smithy_query shape="InventorySearchScope"),
//! so a search walks exactly the store's map of that kind and reports each match as the
//! matching member of the `SearchInventoryResultItem` union. Every entry is projected out
//! of the SAME stored record its own reader reports (`GetAsset`, `GetGlossary`,
//! `GetGlossaryTerm`), so a resource created, updated or deleted through those operations
//! appears in, changes in or disappears from a search with no second copy to keep in step.
//!
//! Beside the result item, an entry carries the ATTRIBUTES a query addresses: the text
//! members the resource holds, keyed by the member name the model gives them, and the two
//! special timestamp attributes DataZone documents for create/update time filtering
//! (smithy_query query="doc" shape="Search"). Free-text search looks at the text members
//! annotated searchable in the real service's index — the resource's name and its
//! descriptions — while a filter or a sort may address any attribute of the scope
//! ([`scope_attributes`]).

use std::cmp::Ordering;
use std::collections::BTreeMap;

use super::{
    date_time, form_output, latest_data_point_forms, name_sort_key, term_relations_output,
    term_usage_restrictions, Asset, Domain, Glossary, GlossaryTerm,
};
use crate::ops::types::{
    AssetItem, AssetItemAdditionalAttributes, DataProductItemAdditionalAttributes, Filter,
    FilterClause, GlossaryItem, GlossaryItemAdditionalAttributes, GlossaryTermItem,
    GlossaryTermItemAdditionalAttributes, MatchOffset, MatchRationaleItem,
    SearchInventoryResultItem, TextMatchItem, FILTER_OPERATOR_VALUES,
};

/// The `InventorySearchScope` members (smithy_query shape="InventorySearchScope"), named
/// so the handler and this projection cannot disagree about which map a scope walks.
pub const SEARCH_SCOPE_ASSET: &str = "ASSET";
pub const SEARCH_SCOPE_GLOSSARY: &str = "GLOSSARY";
pub const SEARCH_SCOPE_GLOSSARY_TERM: &str = "GLOSSARY_TERM";
pub const SEARCH_SCOPE_DATA_PRODUCT: &str = "DATA_PRODUCT";

/// The `SearchOutputAdditionalAttribute` members a search may ask for (smithy_query
/// shape="SearchOutputAdditionalAttribute"): the metadata forms of a matched asset, the
/// latest point of each of its time series forms, and why the match was a match.
pub const ADDITIONAL_ATTRIBUTE_FORMS: &str = "FORMS";
pub const ADDITIONAL_ATTRIBUTE_TIME_SERIES_FORMS: &str = "TIME_SERIES_DATA_POINT_FORMS";
pub const ADDITIONAL_ATTRIBUTE_TEXT_MATCH_RATIONALE: &str = "TEXT_MATCH_RATIONALE";

/// The `FilterOperator` members (smithy_query shape="FilterOperator"). `EQ` is the
/// operator a filter that names none carries (the model declares it as the default), so a
/// filter reaching here with no operator at all is read as that one.
pub const FILTER_OPERATOR_EQ: &str = "EQ";
pub const FILTER_OPERATOR_LE: &str = "LE";
pub const FILTER_OPERATOR_LT: &str = "LT";
pub const FILTER_OPERATOR_GE: &str = "GE";
pub const FILTER_OPERATOR_GT: &str = "GT";
pub const FILTER_OPERATOR_TEXT_SEARCH: &str = "TEXT_SEARCH";

/// The attribute every searchable resource carries its display name under: the `name`
/// member of each result item shape, and the attribute a search sorted "by name" names.
pub const ATTRIBUTE_NAME: &str = "name";

/// The attribute carrying the project that owns the resource, which is what the
/// `owningProjectIdentifier` of a search narrows on.
pub const ATTRIBUTE_OWNING_PROJECT_ID: &str = "owningProjectId";

/// The two special attributes DataZone documents for create/update time filtering
/// ("Create/update timestamp filtering is supported using the special
/// creationTime/lastUpdatedTime attributes", smithy_query query="doc" shape="Search"),
/// held as the instant in epoch milliseconds so an `intValue` filter compares against the
/// same scale the store keeps.
pub const ATTRIBUTE_CREATION_TIME: &str = "creationTime";
pub const ATTRIBUTE_LAST_UPDATED_TIME: &str = "lastUpdatedTime";

/// The special attribute a filter addresses an entry's glossary terms through ("To filter
/// on glossary terms, use the special attribute __DataZoneGlossaryTerms", smithy_query
/// query="doc" shape="Search"): a multi-valued attribute holding every term id attached to
/// the resource.
pub const ATTRIBUTE_GLOSSARY_TERMS: &str = "__DataZoneGlossaryTerms";

/// Every attribute an entry of `scope` carries, which is exactly what a `sort` of that
/// search may name.
///
/// Read off the member names of that scope's result item shape (smithy_query
/// query="closure" operation="Search") plus the two special timestamp attributes, and kept
/// beside the projection below so the catalogue a sort is checked against and the
/// attributes an entry actually holds are one list. A scope whose resources this emulator
/// does not store yet carries the attributes its item shape declares all the same, so a
/// sort naming one is not refused for a reason that is really about the store being empty.
#[must_use]
pub fn scope_attributes(scope: &str) -> &'static [&'static str] {
    match scope {
        SEARCH_SCOPE_ASSET => &[
            "identifier",
            ATTRIBUTE_NAME,
            "description",
            "externalIdentifier",
            "typeIdentifier",
            "typeRevision",
            ATTRIBUTE_OWNING_PROJECT_ID,
            "createdBy",
            ATTRIBUTE_GLOSSARY_TERMS,
            ATTRIBUTE_CREATION_TIME,
            ATTRIBUTE_LAST_UPDATED_TIME,
        ],
        SEARCH_SCOPE_GLOSSARY => &[
            "id",
            ATTRIBUTE_NAME,
            "description",
            "status",
            ATTRIBUTE_OWNING_PROJECT_ID,
            "createdBy",
            ATTRIBUTE_CREATION_TIME,
            ATTRIBUTE_LAST_UPDATED_TIME,
        ],
        SEARCH_SCOPE_GLOSSARY_TERM => &[
            "id",
            ATTRIBUTE_NAME,
            "shortDescription",
            "longDescription",
            "status",
            "glossaryId",
            ATTRIBUTE_OWNING_PROJECT_ID,
            "createdBy",
            ATTRIBUTE_CREATION_TIME,
            ATTRIBUTE_LAST_UPDATED_TIME,
        ],
        SEARCH_SCOPE_DATA_PRODUCT => &[
            "id",
            ATTRIBUTE_NAME,
            "description",
            ATTRIBUTE_OWNING_PROJECT_ID,
            "createdBy",
            ATTRIBUTE_GLOSSARY_TERMS,
            ATTRIBUTE_CREATION_TIME,
            ATTRIBUTE_LAST_UPDATED_TIME,
        ],
        _ => &[],
    }
}

/// One entry of a domain's searchable inventory: the item a match is reported as, and the
/// attributes a query matches it on.
#[derive(Debug, Clone)]
pub struct InventoryEntry {
    /// The resource's own id. The tiebreak of every order this entry takes part in, so
    /// two resources sharing a sorted value still have one stable position each, and the
    /// order a search pages through is TOTAL.
    pub id: String,
    /// The result item this entry is reported as, already carrying whatever additional
    /// attributes the request asked for.
    pub item: SearchInventoryResultItem,
    /// The entry's text attributes, keyed by the member name the model gives them. A
    /// multi-valued attribute (an entry's glossary terms) holds every value.
    pub text: BTreeMap<&'static str, Vec<String>>,
    /// The entry's numeric attributes — the two special timestamp attributes — in epoch
    /// milliseconds.
    pub numbers: BTreeMap<&'static str, i64>,
    /// The attributes FREE-TEXT search looks at: the text members the real service indexes
    /// for it, which are the resource's name and its descriptions. A filter and a sort
    /// reach every attribute above; an unqualified search text reaches only these.
    pub searchable: Vec<&'static str>,
}

impl InventoryEntry {
    /// Whether the entry carries `value` under the text attribute `attribute`.
    #[must_use]
    pub fn holds(&self, attribute: &str, value: &str) -> bool {
        self.text
            .get(attribute)
            .is_some_and(|held| held.iter().any(|held| held == value))
    }

    /// The key this entry takes in the order a search sorted on `attribute` answers in,
    /// or the key of the order a search that sorts on nothing answers in: the resource's
    /// id, which is the order the store keys the map under.
    ///
    /// A numeric attribute is rendered zero-padded so the one STRING order the page token
    /// resumes in is the numeric order; an attribute this entry holds no value for sorts
    /// before every entry that does.
    #[must_use]
    pub fn sort_key(&self, attribute: Option<&str>) -> String {
        let Some(attribute) = attribute else {
            return self.id.clone();
        };
        if let Some(number) = self.numbers.get(attribute) {
            // Epoch milliseconds, so 20 digits hold every instant this emulator is
            // called at, and a negative instant (before the epoch) sorts as zero.
            return name_sort_key(&format!("{:020}", number.max(&0)), &self.id);
        }
        let value = self
            .text
            .get(attribute)
            .and_then(|values| values.first())
            .map(String::as_str)
            .unwrap_or_default();
        name_sort_key(value, &self.id)
    }
}

/// Every searchable entry of `domain` in `scope`, in the order the store keys them under.
///
/// `additional` is the request's `additionalAttributes`: the asset-side members
/// (`FORMS`, `TIME_SERIES_DATA_POINT_FORMS`) are projected here, because they come off the
/// stored record, while the match rationale is attached by the caller once it knows WHY
/// the entry matched ([`set_match_rationale`]).
#[must_use]
pub fn inventory_entries(
    domain: &Domain,
    scope: &str,
    additional: &[String],
) -> Vec<InventoryEntry> {
    match scope {
        SEARCH_SCOPE_ASSET => domain
            .assets
            .values()
            .filter_map(|asset| asset_entry(asset, additional))
            .collect(),
        SEARCH_SCOPE_GLOSSARY => domain.glossaries.values().map(glossary_entry).collect(),
        SEARCH_SCOPE_GLOSSARY_TERM => domain
            .glossary_terms
            .values()
            .map(|term| glossary_term_entry(domain, term))
            .collect(),
        // A data product is created by `CreateDataProduct`, still a scaffold, so this
        // store holds none: the scope is searchable and carries no entry, rather than
        // being refused.
        _ => Vec::new(),
    }
}

/// One asset as a searchable entry, read at its latest revision — the revision `GetAsset`
/// reports when a call names none, so a search and that read describe one asset alike.
fn asset_entry(asset: &Asset, additional: &[String]) -> Option<InventoryEntry> {
    let revision = asset.latest_revision()?;
    let first = asset.first_revision().unwrap_or(revision);
    let wants_forms = additional.iter().any(|a| a == ADDITIONAL_ATTRIBUTE_FORMS);
    let wants_series = additional
        .iter()
        .any(|a| a == ADDITIONAL_ATTRIBUTE_TIME_SERIES_FORMS);
    let additional_attributes = (wants_forms || wants_series).then(|| AssetItemAdditionalAttributes {
        forms_output: wants_forms.then(|| revision.forms.iter().map(form_output).collect()),
        // The forms an asset TYPE defines as read-only: a stored type's form entry
        // carries no read-only flag, so no asset has any — an empty list, the way
        // `GetAsset` reports it.
        read_only_forms_output: wants_forms.then(Vec::new),
        latest_time_series_data_point_forms_output: wants_series
            .then(|| latest_data_point_forms(asset))
            .flatten(),
        match_rationale: None,
    });
    let item = AssetItem {
        domain_id: asset.domain_id.clone(),
        identifier: asset.id.clone(),
        name: revision.name.clone(),
        type_identifier: asset.type_identifier.clone(),
        type_revision: revision.type_revision.clone(),
        external_identifier: asset.external_identifier.clone(),
        description: revision.description.clone(),
        created_at: Some(date_time(revision.created_at_ms)),
        created_by: Some(revision.created_by.clone()),
        first_revision_created_at: Some(date_time(first.created_at_ms)),
        first_revision_created_by: Some(first.created_by.clone()),
        glossary_terms: (!revision.glossary_terms.is_empty())
            .then(|| revision.glossary_terms.clone()),
        owning_project_id: asset.owning_project_id.clone(),
        additional_attributes,
        // Governed terms are attached by `AssociateGovernedTerms`, which this emulator
        // does not serve yet, so no asset carries any.
        governed_glossary_terms: None,
    };
    let mut entry = InventoryEntry {
        id: asset.id.clone(),
        item: SearchInventoryResultItem::assetItem(item),
        text: BTreeMap::new(),
        numbers: BTreeMap::new(),
        searchable: vec![ATTRIBUTE_NAME, "description", "externalIdentifier"],
    };
    put(&mut entry, "identifier", Some(asset.id.clone()));
    put(&mut entry, ATTRIBUTE_NAME, Some(revision.name.clone()));
    put(&mut entry, "description", revision.description.clone());
    put(
        &mut entry,
        "externalIdentifier",
        asset.external_identifier.clone(),
    );
    put(
        &mut entry,
        "typeIdentifier",
        Some(asset.type_identifier.clone()),
    );
    put(
        &mut entry,
        "typeRevision",
        Some(revision.type_revision.clone()),
    );
    put(
        &mut entry,
        ATTRIBUTE_OWNING_PROJECT_ID,
        Some(asset.owning_project_id.clone()),
    );
    put(&mut entry, "createdBy", Some(revision.created_by.clone()));
    entry.text.insert(
        ATTRIBUTE_GLOSSARY_TERMS,
        revision.glossary_terms.clone(),
    );
    // The asset came into being with its FIRST revision and was last changed by its
    // latest one, which is what the two timestamp attributes mean for a revised resource.
    entry
        .numbers
        .insert(ATTRIBUTE_CREATION_TIME, first.created_at_ms);
    entry
        .numbers
        .insert(ATTRIBUTE_LAST_UPDATED_TIME, revision.created_at_ms);
    Some(entry)
}

/// One glossary as a searchable entry.
fn glossary_entry(glossary: &Glossary) -> InventoryEntry {
    let item = GlossaryItem {
        domain_id: glossary.domain_id.clone(),
        id: glossary.id.clone(),
        name: glossary.name.clone(),
        owning_project_id: glossary.owning_project_id.clone(),
        description: glossary.description.clone(),
        status: glossary.status.clone(),
        usage_restrictions: (!glossary.usage_restrictions.is_empty())
            .then(|| glossary.usage_restrictions.clone()),
        created_at: Some(date_time(glossary.created_at_ms)),
        created_by: Some(glossary.created_by.clone()),
        updated_at: glossary.updated_at_ms.map(date_time),
        updated_by: glossary.updated_by.clone(),
        additional_attributes: None,
    };
    let mut entry = InventoryEntry {
        id: glossary.id.clone(),
        item: SearchInventoryResultItem::glossaryItem(item),
        text: BTreeMap::new(),
        numbers: BTreeMap::new(),
        searchable: vec![ATTRIBUTE_NAME, "description"],
    };
    put(&mut entry, "id", Some(glossary.id.clone()));
    put(&mut entry, ATTRIBUTE_NAME, Some(glossary.name.clone()));
    put(&mut entry, "description", glossary.description.clone());
    put(&mut entry, "status", Some(glossary.status.clone()));
    put(
        &mut entry,
        ATTRIBUTE_OWNING_PROJECT_ID,
        Some(glossary.owning_project_id.clone()),
    );
    put(&mut entry, "createdBy", Some(glossary.created_by.clone()));
    entry
        .numbers
        .insert(ATTRIBUTE_CREATION_TIME, glossary.created_at_ms);
    entry.numbers.insert(
        ATTRIBUTE_LAST_UPDATED_TIME,
        glossary.updated_at_ms.unwrap_or(glossary.created_at_ms),
    );
    entry
}

/// One glossary term as a searchable entry.
///
/// A term is an entry OF a glossary and has no owning project of its own, so the project
/// that owns it is the one that owns that glossary — which is what makes a search narrowed
/// to a project report the terms of that project's glossaries.
fn glossary_term_entry(domain: &Domain, term: &GlossaryTerm) -> InventoryEntry {
    let owning_project_id = domain
        .glossaries
        .get(&term.glossary_id)
        .map(|glossary| glossary.owning_project_id.clone());
    let item = GlossaryTermItem {
        domain_id: term.domain_id.clone(),
        glossary_id: term.glossary_id.clone(),
        id: term.id.clone(),
        name: term.name.clone(),
        short_description: term.short_description.clone(),
        usage_restrictions: term_usage_restrictions(domain, &term.glossary_id),
        long_description: term.long_description.clone(),
        term_relations: term_relations_output(&term.term_relations),
        status: term.status.clone(),
        created_at: Some(date_time(term.created_at_ms)),
        created_by: Some(term.created_by.clone()),
        updated_at: term.updated_at_ms.map(date_time),
        updated_by: term.updated_by.clone(),
        additional_attributes: None,
    };
    let mut entry = InventoryEntry {
        id: term.id.clone(),
        item: SearchInventoryResultItem::glossaryTermItem(item),
        text: BTreeMap::new(),
        numbers: BTreeMap::new(),
        searchable: vec![ATTRIBUTE_NAME, "shortDescription", "longDescription"],
    };
    put(&mut entry, "id", Some(term.id.clone()));
    put(&mut entry, ATTRIBUTE_NAME, Some(term.name.clone()));
    put(
        &mut entry,
        "shortDescription",
        term.short_description.clone(),
    );
    put(&mut entry, "longDescription", term.long_description.clone());
    put(&mut entry, "status", Some(term.status.clone()));
    put(&mut entry, "glossaryId", Some(term.glossary_id.clone()));
    put(&mut entry, ATTRIBUTE_OWNING_PROJECT_ID, owning_project_id);
    put(&mut entry, "createdBy", Some(term.created_by.clone()));
    entry
        .numbers
        .insert(ATTRIBUTE_CREATION_TIME, term.created_at_ms);
    entry.numbers.insert(
        ATTRIBUTE_LAST_UPDATED_TIME,
        term.updated_at_ms.unwrap_or(term.created_at_ms),
    );
    entry
}

/// Record one single-valued text attribute, when the resource holds a value for it: an
/// attribute a resource carries nothing under is ABSENT rather than present and empty, so
/// an `EQ` filter on it matches nothing.
fn put(entry: &mut InventoryEntry, attribute: &'static str, value: Option<String>) {
    if let Some(value) = value {
        entry.text.insert(attribute, vec![value]);
    }
}

/// Whether `clause` keeps `entry`.
///
/// `FilterClause` is a union of one `filter` or an `and`/`or` of further clauses
/// (smithy_query shape="FilterClause"), so the clause tree is evaluated as written and
/// filter types can be mixed to any depth.
#[must_use]
pub fn clause_matches(entry: &InventoryEntry, clause: &FilterClause) -> bool {
    match clause {
        FilterClause::Filter(filter) => filter_matches(entry, filter),
        FilterClause::And(clauses) => clauses.iter().all(|c| clause_matches(entry, c)),
        FilterClause::Or(clauses) => clauses.iter().any(|c| clause_matches(entry, c)),
    }
}

/// Whether one filter keeps `entry`.
///
/// A filter carrying an `intValue` is a comparison against the entry's NUMERIC attribute
/// of that name ("To filter on an indexed numeric attribute … provide a filter using the
/// intValue parameter", smithy_query query="doc" shape="Search"); otherwise the filter's
/// `value` is compared against the entry's text attribute — as a containment test under
/// `TEXT_SEARCH`, and as an ordering of the stored value against the requested one under
/// every other operator. An attribute the entry holds no value for keeps nothing: there is
/// no value of it to satisfy the filter.
fn filter_matches(entry: &InventoryEntry, filter: &Filter) -> bool {
    let attribute = filter.attribute.as_str();
    let operator = if filter.operator.is_empty() {
        FILTER_OPERATOR_EQ
    } else {
        filter.operator.as_str()
    };
    if let Some(wanted) = filter.int_value {
        return entry
            .numbers
            .get(attribute)
            .is_some_and(|held| satisfies(held.cmp(&wanted), operator));
    }
    let wanted = filter.value.as_deref().unwrap_or_default();
    let Some(held) = entry.text.get(attribute) else {
        return false;
    };
    held.iter().any(|value| {
        if operator == FILTER_OPERATOR_TEXT_SEARCH {
            carries_term(value, wanted, false)
        } else {
            satisfies(value.as_str().cmp(wanted), operator)
        }
    })
}

/// Whether the ordering of the stored value against the requested one satisfies
/// `operator`. `EQ` is also what a filter naming no operator asks for.
fn satisfies(ordering: Ordering, operator: &str) -> bool {
    match operator {
        FILTER_OPERATOR_LE => ordering.is_le(),
        FILTER_OPERATOR_LT => ordering.is_lt(),
        FILTER_OPERATOR_GE => ordering.is_ge(),
        FILTER_OPERATOR_GT => ordering.is_gt(),
        _ => ordering.is_eq(),
    }
}

/// How deeply a `filters` clause tree may nest before a search refuses it.
///
/// A CHOSEN bound, not a published quota: the model bounds each `and`/`or` list (1..100
/// clauses) but not how far clauses nest, and evaluating a clause tree walks it, so an
/// arbitrarily deep tree from one request would otherwise drive that walk as deep as the
/// request says. Far deeper than a query a caller writes needs.
pub const MAX_FILTER_CLAUSE_DEPTH: usize = 20;

/// How deeply `clause` nests, stopping as soon as it is past `limit` — so the answer says
/// whether the tree is within the bound without measuring a tree that is not.
///
/// Walked with an explicit stack rather than by recursion: this is the check that makes
/// the recursive walks below safe, so it cannot itself be driven onto the call stack by
/// the request it is checking.
#[must_use]
pub fn filter_clause_depth(clause: &FilterClause, limit: usize) -> usize {
    let mut deepest = 0;
    let mut pending = vec![(clause, 1usize)];
    while let Some((clause, depth)) = pending.pop() {
        deepest = deepest.max(depth);
        if depth > limit {
            return depth;
        }
        match clause {
            FilterClause::Filter(_) => {}
            FilterClause::And(clauses) | FilterClause::Or(clauses) => {
                pending.extend(clauses.iter().map(|clause| (clause, depth + 1)));
            }
        }
    }
    deepest
}

/// The first `operator` in `clause` that names no `FilterOperator` member, if the clause
/// tree carries one: what a search refuses the whole request on, since a filter whose
/// operator the service does not define asks nothing answerable.
///
/// Walks the tree as written, which is bounded because a tree deeper than
/// [`MAX_FILTER_CLAUSE_DEPTH`] is refused before anything walks it.
#[must_use]
pub fn unknown_filter_operator(clause: &FilterClause) -> Option<&str> {
    match clause {
        FilterClause::Filter(filter) => {
            let operator = filter.operator.as_str();
            (!operator.is_empty() && !FILTER_OPERATOR_VALUES.contains(&operator))
                .then_some(operator)
        }
        FilterClause::And(clauses) | FilterClause::Or(clauses) => {
            clauses.iter().find_map(unknown_filter_operator)
        }
    }
}

/// Why `entry` matches the free text `search_text`, or `None` when it does not.
///
/// Every term of the text has to be found, in some attribute the search looks at: a text
/// is a conjunction of its terms, and the ATTRIBUTE each term is found in may differ. A
/// text wrapped in double quotes is LEXICAL — "this will disable semantic search … and
/// will only return results that contain the keywords wrapped by double quotes (order of
/// tokens in the query is not enforced)" (smithy_query query="doc" shape="Search") — so
/// each of its keywords has to appear as a whole word rather than inside a longer one.
///
/// `search_in` is the request's `searchIn`: when it names attributes, only those are
/// looked at; otherwise the entry's searchable attributes are.
///
/// `with_rationale` says whether the caller asked WHERE each term was found
/// (`TEXT_MATCH_RATIONALE`): the answer is the same either way, and only a search that
/// asked pays for locating every hit rather than deciding that there is one.
#[must_use]
pub fn text_match_rationale(
    entry: &InventoryEntry,
    search_text: &str,
    search_in: Option<&[String]>,
    with_rationale: bool,
) -> Option<Vec<TextMatchItem>> {
    let (terms, lexical) = search_terms(search_text);
    if terms.is_empty() {
        return Some(Vec::new());
    }
    let looked_at: Vec<&str> = match search_in {
        Some(named) => named.iter().map(String::as_str).collect(),
        None => entry.searchable.clone(),
    };
    let mut matches: Vec<TextMatchItem> = Vec::new();
    for term in &terms {
        let mut found = false;
        for attribute in &looked_at {
            for value in entry.text.get(*attribute).into_iter().flatten() {
                if !with_rationale {
                    found |= carries_term(value, term, lexical);
                    continue;
                }
                let offsets = term_offsets(value, term, lexical);
                if offsets.is_empty() {
                    continue;
                }
                found = true;
                record_offsets(&mut matches, attribute, value, &offsets);
            }
        }
        if !found {
            return None;
        }
    }
    Some(matches)
}

/// Add the offsets a term was found at to the rationale, joining them to the entry that
/// attribute and text already have rather than reporting one attribute twice.
fn record_offsets(
    matches: &mut Vec<TextMatchItem>,
    attribute: &str,
    text: &str,
    offsets: &[(usize, usize)],
) {
    let found = offsets
        .iter()
        .map(|(start, end)| MatchOffset {
            start_offset: i32::try_from(*start).ok(),
            end_offset: i32::try_from(*end).ok(),
        })
        .collect::<Vec<_>>();
    if let Some(existing) = matches
        .iter_mut()
        .find(|item| item.attribute.as_deref() == Some(attribute))
    {
        existing
            .match_offsets
            .get_or_insert_with(Vec::new)
            .extend(found);
        return;
    }
    matches.push(TextMatchItem {
        attribute: Some(attribute.to_string()),
        text: Some(text.to_string()),
        match_offsets: Some(found),
    });
}

/// The terms of a search text, and whether the text asked for a LEXICAL search: the terms
/// of a text wrapped in double quotes, with the quotes taken off.
fn search_terms(search_text: &str) -> (Vec<String>, bool) {
    let trimmed = search_text.trim();
    let lexical = trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"');
    let body = if lexical {
        trimmed.trim_matches('"')
    } else {
        trimmed
    };
    (
        body.split_whitespace().map(str::to_string).collect(),
        lexical,
    )
}

/// Whether `text` carries `term` at all, by the same rule [`term_offsets`] locates one
/// with — the question a search that did not ask for a rationale needs answered.
///
/// A substring search over the lower-cased text, which walks it once however long the
/// term is, so the work one request can ask for stays proportional to the inventory it
/// searches and the lengths the model bounds its text members by.
fn carries_term(text: &str, term: &str, lexical: bool) -> bool {
    if lexical {
        return !term_offsets(text, term, lexical).is_empty();
    }
    if term.is_empty() {
        return false;
    }
    text.to_ascii_lowercase()
        .contains(&term.to_ascii_lowercase())
}

/// Every place `term` is found in `text`, as half-open CHARACTER offsets.
///
/// Case-insensitive over ASCII, which is the alphabet every identifier and keyword this
/// service stores is written in; ASCII case folding leaves every other character and the
/// text's length alone, so a hit found in the folded text stands at the same place in the
/// stored one. `lexical` requires a whole-word hit: the characters around it are not word
/// characters, where a word character is an alphanumeric or an underscore.
fn term_offsets(text: &str, term: &str, lexical: bool) -> Vec<(usize, usize)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let haystack = text.to_ascii_lowercase();
    let needle = term.to_ascii_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (at, hit) in haystack.match_indices(&needle) {
        let end = at + hit.len();
        if lexical {
            let opens = haystack[..at].chars().next_back().is_none_or(|c| !is_word(c));
            let closes = haystack[end..].chars().next().is_none_or(|c| !is_word(c));
            if !(opens && closes) {
                continue;
            }
        }
        // Reported in CHARACTERS, which is what an offset into text means, so the byte
        // position a match was found at is counted out as the characters before it.
        found.push((
            haystack[..at].chars().count(),
            haystack[..end].chars().count(),
        ));
    }
    found
}

/// Attach the rationale of a match to the item it is reported with, whichever kind of
/// resource matched: every result item shape carries its own `additionalAttributes`
/// structure with a `matchRationale` member (smithy_query query="closure"
/// operation="Search"), so the one rationale is written into whichever of them this item
/// is.
pub fn set_match_rationale(item: &mut SearchInventoryResultItem, matches: Vec<TextMatchItem>) {
    let rationale = vec![MatchRationaleItem::textMatches(matches)];
    match item {
        SearchInventoryResultItem::assetItem(asset) => {
            asset
                .additional_attributes
                .get_or_insert_with(AssetItemAdditionalAttributes::default)
                .match_rationale = Some(rationale);
        }
        SearchInventoryResultItem::glossaryItem(glossary) => {
            glossary
                .additional_attributes
                .get_or_insert_with(GlossaryItemAdditionalAttributes::default)
                .match_rationale = Some(rationale);
        }
        SearchInventoryResultItem::glossaryTermItem(term) => {
            term.additional_attributes
                .get_or_insert_with(GlossaryTermItemAdditionalAttributes::default)
                .match_rationale = Some(rationale);
        }
        SearchInventoryResultItem::dataProductItem(product) => {
            product
                .additional_attributes
                .get_or_insert_with(DataProductItemAdditionalAttributes::default)
                .match_rationale = Some(rationale);
        }
    }
}
