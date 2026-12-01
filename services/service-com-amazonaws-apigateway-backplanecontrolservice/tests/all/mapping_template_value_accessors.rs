// SPDX-License-Identifier: CC0-1.0

//! What a deployed method whose mapping template calls an accessor of a VALUE'S OWN TYPE
//! answers, end to end over the wire — the other half of the rule the sibling suite
//! `mapping_template_map_views` reads over a map's collection views.
//!
//! RULE: the values an integration's `requestTemplates` and an integration response's
//! `responseTemplates` read ("a map of Velocity templates that are applied on the request
//! payload" — `Integration$requestTemplates`) are that language's Java objects, so a call
//! written on a value a reference reached is a method of THAT value's type. Which of them this
//! plane answers is stated by what it LEAVES OUT rather than by a list of method names: every
//! accessor whose result is a function of the value and its arguments alone is answered —
//! including the ones taking a POSITION in the value (`substring()`, `charAt()`), the
//! comparisons (`equalsIgnoreCase()`) and the joins (`concat()`) — while a method that MUTATES
//! the value is not, because a reference resolves to a COPY of it, so the change would be made
//! to something nothing reads afterwards, and neither is one whose result can be a PRODUCT of
//! two sizes the caller chooses (`replace()`, one copy of its replacement per occurrence),
//! because the budget a rendering is charged against could only refuse such a result once it
//! had been built. A template calling an accessor of the first kind is therefore RENDERED,
//! whatever the accessor's name is, and one calling a method of either other kind leaves the
//! template unrendered, which is the api's own `API_CONFIGURATION_ERROR` response.
//!
//! The rows vary what the rule generalises over: the ARGUMENT FORM the accessor is called with
//! (two positions, one position, one quoted string, none at all), the accessor's own result (a
//! substring, a character, a boolean, a joined string), and the two kinds of method the policy
//! leaves out. The value they are all called on is one query-string parameter's text, read
//! through the map `$input.params()` names, so the same wire path the sibling suite drives
//! carries these rows.

use crate::mapping_template_map_views::{assert_rows, Row, STATUS_ONLY, UNPERFORMED};

/// The parameter every row below reads, and the text the request sends it as — long enough that
/// a position inside it names something, and spelled in one case alone so a comparison that
/// ignores case has something to ignore.
const PROBE: &str = "?probe=abcdef";

const ROWS: &[Row] = &[
    Row {
        case: "an accessor taking two positions in the value",
        path_part: "head",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"head\":\"$q.get('probe').substring(0, 3)\"}",
        query: PROBE,
        status: 200,
        body: r#"{"head":"abc"}"#,
    },
    Row {
        case: "an accessor taking one position, which runs to the end of the value",
        path_part: "tail",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"tail\":\"$q.get('probe').substring(4)\"}",
        query: PROBE,
        status: 200,
        body: r#"{"tail":"ef"}"#,
    },
    Row {
        case: "an accessor taking one index in the value",
        path_part: "first",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"first\":\"$q.get('probe').charAt(0)\"}",
        query: PROBE,
        status: 200,
        body: r#"{"first":"a"}"#,
    },
    Row {
        case: "an accessor comparing the value with another string",
        path_part: "compared",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"same\":#if($q.get('probe').equalsIgnoreCase('ABCDEF'))true\
                   #{else}false#end}",
        query: PROBE,
        status: 200,
        body: r#"{"same":true}"#,
    },
    Row {
        case: "an accessor joining the value with another string",
        path_part: "joined",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"joined\":\"$q.get('probe').concat('-x')\"}",
        query: PROBE,
        status: 200,
        body: r#"{"joined":"abcdef-x"}"#,
    },
    Row {
        case: "an accessor taking no argument at all, on the same value",
        path_part: "upper",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"upper\":\"$q.get('probe').toUpperCase()\"}",
        query: PROBE,
        status: 200,
        body: r#"{"upper":"ABCDEF"}"#,
    },
    Row {
        case: "a position outside the value, which the accessor answers nothing for",
        path_part: "outside",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"head\":\"$q.get('probe').substring(0, 99)\"}",
        query: PROBE,
        status: 500,
        body: UNPERFORMED,
    },
    Row {
        case: "a method whose result is a PRODUCT of two sizes the caller chooses",
        path_part: "amplified",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring)\
                   {\"replaced\":\"$q.get('probe').replace('a', 'z')\"}",
        query: PROBE,
        status: 500,
        body: UNPERFORMED,
    },
    Row {
        case: "a method that would MUTATE the value, which a reference resolves a copy of",
        path_part: "mutating",
        answered: STATUS_ONLY,
        template: "#set($q = $input.params().querystring){\"put\":\"$q.put('k', 'v')\"}",
        query: PROBE,
        status: 500,
        body: UNPERFORMED,
    },
];

#[tokio::test]
async fn a_mapping_template_resolves_every_accessor_of_the_value_it_reached() {
    assert_rows("mapping-template-value-accessors", ROWS).await;
}
