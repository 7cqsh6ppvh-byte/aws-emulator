Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 8a3b1d466147198a46f35ec72aea5e8cbc5590c4

# tag_key_list_violation builds a per-position clause that the renderer it hands the violations to always discards, so UntagResource's refusal names neither the position its doc promises nor the element it points at

_Filed: 2026-11-30T20:53:29Z_
_Operation: UntagResource | Class: error-response_

> _Note: this issue was identified against the code base at commit `8a3b1d466147198a46f35ec72aea5e8cbc5590c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UntagResource`'s tag-key check (`crate::state::tag_key_list_violation`) exists to refuse a `tagKeys` element the `TagKey` shape does not admit, and its own documentation states the rule it keeps: the offending element is named by its 1-based POSITION so the refusal "points the caller at the element it sent". It builds exactly such a violation path (`tagKeys.<position>.member`) and then renders it through `crate::service::validation::stated`.

That renderer cannot state what the helper's doc promises. `crate::service::validation::refusal` — the one place `stated` goes through — delegates to the shared grouped renderer with this crate's `quoted_collection`, and that renderer's FIRST branch recognises a list-element path (`list_of_element`) and replaces the per-element clause with ONE clause stated at the COLLECTION member, quoting the list and nesting the element shape's whole constraint set. `UNTAG_RESOURCE_INPUT_SCHEMA` is registered in this crate's `input_schemas()` and `tagKeys` targets `TagKeyList`, a list of the constrained scalar `TagKey`, so the element-constraint set IS found for it and the grouped branch wins. The 1-based position the helper computed is dropped before the message is written: the clause reads `... at 'tagKeys' ...`, never `... at 'tagKeys.1.member' ...`.

So the crate holds two contradictory statements about the same refusal — state.rs says the position is named, service/validation.rs says an element clause is restated at the list member — and a reader of either one cannot predict the wire. Nothing in the crate pins the `tagKeys` wording (the tag-key refusal suite covers the `tags` MAP member only, whose entry paths are not list-element paths and so are NOT grouped), which is why the two statements have been able to drift apart. No response has to change to fix it: the grouped rendering is the rule service/validation.rs states for every list of scalars and the crate's own unit test pins it for `campaignIds`; what is wrong is the helper's doc claiming an element-naming behaviour its own rendering path removes, and the per-element position/dedup work the helper does for a clause that is never stated.

## Evidence

The helper's doc states the rule — services/service-com-amazonaws-connectcampaignsv2-amazonconnectcampaignservicev2/src/state.rs:281-291:

```
/// Why the tag keys of the LIST at `member` are a bad request, or `None` when every one
/// of them is a key `TagKey` admits.
///
/// Same bounds as [`tag_keys_violation`], read from the same place, differing only in
/// how an offending element is named: a list member identifies itself by its 1-based
/// POSITION (`<member>.<position>.member`), the spelling the boundary walk's own path
/// builder produces, so a refusal points the caller at the element it sent.
```

and builds that path, then hands it to this crate's renderer — src/state.rs:296-312:

```
                path: format!(
                    "{member}.{}",
                    ::aws_smithy_schema_server::constraints::path::element(index + 1)
                ),
...
    crate::service::validation::stated(&violations)
```

`path::element` spells exactly the list-element path — vendor/smithy-schema-server/src/constraints.rs:86-89:

```
    /// A list element names its 1-based position, then the collection step.
    pub fn element(position: usize) -> String {
        format!("{position}.{COLLECTION_STEP}")
```

The renderer under it states the opposite rule — src/service/validation.rs:35-38:

```
//! * a violation of a constraint on an ELEMENT of a list of scalars is reported against the
//!   LIST member, quoting the list and nesting the element shape's whole constraint set,
//!   which the shared renderer reads off this service's own input schemas
//!   ([`input_schemas`]);
```

and `stated` reaches it through `refusal` — src/service/validation.rs:261-268 and :282-284:

```
    let stated =
        ::service_common::validation_message::aws_validation_refusal_over_elements_quoting_withholding(
            &Refusal::Invalid(restated.clone()),
            &input_schemas(),
            unanchored,
            |collection| quoted_collection(collection, violations),
...
pub fn stated(violations: &[Violation]) -> Option<String> {
    refusal(&Refusal::Invalid(violations.to_vec())).map(|refused| refused.message)
```

with `UNTAG_RESOURCE_INPUT_SCHEMA` among the schemas the element set is read off — src/service/validation.rs:120:

```
        t::UNTAG_RESOURCE_INPUT_SCHEMA,
```

The shared body drops the position: the list-element branch is tried first and spells the clause at the collection alone — services/common/src/validation_message.rs:2263-2283 and :2357-2363:

```
        let clause = list_of_element(&violation.path)
            .and_then(|collection| {
                let quoted = quoted_collection(collection);
...
fn stated_element_clause(collection: &str, quoted: Option<&str>, requirement: &str) -> String {
    let stated_value = match quoted {
        Some(value) => format!("Value '{value}' at"),
        None => "Value at".to_string(),
    };
    format!("{stated_value} '{collection}' failed to satisfy constraint: {requirement}")
```

and `list_of_element` matches exactly the path the helper built — services/common/src/validation.rs:2536-2541:

```
pub fn list_of_element(leaf_path: &str) -> Option<&str> {
    let head = leaf_path.strip_suffix(".member")?;
    let (list, position) = head.rsplit_once('.')?;
```

Test coverage: the grouping is proven live for a list member of this crate's own input schemas — src/service/validation.rs:339-352 asserts a `campaignIds.1.member` violation renders as `Value '[not a valid id!]' at 'campaignIds' ...`, i.e. the position removed. Nothing pins the `tagKeys` message: tests/all/tag_key_refusal.rs:40 fixes its member to the tag MAP (`const MEMBER` / `'{MEMBER}.{key}.member'` at :213), and no test in tests/all/ asserts a clause at `tagKeys` (grep for `'tagKeys'` finds only request paths in tag_removal.rs:91 and campaign_configuration_is_one_rule.rs:991).

## Steps to Reproduce

1. Onboard a Connect instance (`PUT /v2/connect-instance/{id}/onboarding` with `{"encryptionConfig": {"enabled": false}}`) and wait out `ONBOARDING_JOB_DURATION`.
2. `PUT /v2/campaigns` with that `connectInstanceId`, a `name` and a single-channel `channelSubtypeConfig`; note the returned `arn`.
3. `DELETE /v2/tags/{arn}?tagKeys=aws:reserved` — a key `TagKey`'s `@pattern` refuses, so `tag_key_list_violation` produces a violation at path `tagKeys.1.member`.
4. Read the 400 `ValidationException` message: the clause is stated at `'tagKeys'` and quotes the list, with no `tagKeys.1.member` position in it — the opposite of what src/state.rs:284-288 says this helper's refusal does.
5. Contrast with a bad key sent to `POST /v2/tags/{arn}` (`{"tags": {"aws:reserved": "v"}}`), whose map-entry path is not a list-element path and so keeps the per-key clause tests/all/tag_key_refusal.rs:213 asserts.
