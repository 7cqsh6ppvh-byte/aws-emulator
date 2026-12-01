// SPDX-License-Identifier: CC0-1.0

//! Which methods a reference may CALL on the value it has reached, as opposed to the methods a
//! VARIABLE of the call documents.
//!
//! A mapping template's variables resolve to the values the call carries, and those values are
//! Java objects: `$input.path(…)` is documented as returning "a JSON object representation of
//! the result", `$input.params(…)` a parameter's string, `#set` binds one of them to a name. The
//! language reaches a method of whatever it is standing on, so a call written after such a
//! value — `$input.path('$.name').length()`, `$name.toUpperCase()`, `$items.size()`,
//! `$map.keySet()` — is a method of the TYPE that value has, and not of the variable the
//! reference opened with. That is why these are read here rather than in the variable surface:
//! the surface resolves the value, and this applies what the value's own type answers.
//!
//! WHAT each method comes to is the LANGUAGE's over its value model, so it is the tree's one
//! reading of it (`::service_common::velocity_template::method`, which the AppSync resolver
//! templates call through as well). What lives here is this plane's own POLICY over that
//! reading: EVERY accessor of `java.lang.String`, `java.util.List` and `java.util.Map` whose
//! result is a function of the value alone is answered — the scalar ones (`length()`, `size()`,
//! `isEmpty()`, `indexOf()`, `contains()`), the ones answering another string (`toUpperCase()`,
//! `trim()`, `substring()`, `concat()`) and a map's collection views and key test (`keySet()`,
//! `values()`, `entrySet()`, `containsKey()`) alike.
//!
//! So the policy is stated by what it LEAVES OUT ([`answered`]) rather than by a list of the
//! names it admits, because a list of names is a list of the templates somebody has written so
//! far. Five kinds are outside it, each for a reason of its own:
//!
//! * a method that MUTATES the value it is called on ([`MUTATING_METHODS`]), because this plane
//!   resolves a reference to a COPY of the value, so a mutation would be made to something
//!   nothing reads afterwards;
//! * a method whose result depends on a regular-expression dialect
//!   ([`REGULAR_EXPRESSION_METHODS`]), which this emulator does not decide;
//! * a method whose result can be a PRODUCT of two sizes the caller chooses
//!   ([`AMPLIFYING_METHODS`]), because the budget one rendering is charged against can only
//!   refuse such a result once it has been built, and one request may cause no allocation this
//!   emulator did not account for first;
//! * [`RENDERING_METHOD`], because what an object or a list renders as is what this plane
//!   leaves unresolved everywhere else;
//! * the methods a VARIABLE of the call documents ([`VARIABLE_METHODS`]) — `$input.params('x')`,
//!   `$util.urlEncode(…)`, the `get` every map of the call is read by — which belong to the
//!   variable surface and have to stay with the head of the reference for it to resolve them.
//!
//! Every other call is handed to the shared reading, and a method it reports as no method of
//! this value's type (or one that answers nothing at all) is this plane's unresolved: the caller
//! then leaves such a template unrendered rather than rendering a guess, which is how this plane
//! answers every reference it resolves no value for.

use super::Step;

/// The methods that CHANGE the value they are called on, over `Map` and `List` alike: outside
/// the policy because a reference resolves to a copy, so the change would be made to something
/// nothing reads afterwards.
const MUTATING_METHODS: [&str; 7] = ["put", "putAll", "add", "addAll", "set", "remove", "clear"];

/// The methods whose result depends on a regular-expression dialect, which this emulator does
/// not decide: `replaceAll` and `matches` take a pattern, and `split` takes one as its
/// separator.
const REGULAR_EXPRESSION_METHODS: [&str; 3] = ["replaceAll", "split", "matches"];

/// The methods whose result can be far LARGER than the value and the arguments it was computed
/// from: `replace` answers one copy of its replacement per occurrence in the subject, so its
/// result is the PRODUCT of two sizes a caller chooses — how often the subject repeats the
/// searched text, and how long the replacement is.
///
/// Outside the policy for the reason the budget exists: a rendering is charged for what it reads
/// and for every value it holds ([`super::MAX_RENDER_WORK`]), but a charge can only be made for
/// a result once that result has been BUILT, so a product of two caller-chosen sizes is the one
/// shape of call this plane cannot account for before it allocates. The accessors that stay are
/// bounded by what they were given: one answers a part of the value, and one the value followed
/// by its argument, each of which is already charged.
const AMPLIFYING_METHODS: [&str; 1] = ["replace"];

/// The method that renders the value as text, outside the policy because what an object or a
/// list renders as is what this plane leaves unresolved everywhere else.
const RENDERING_METHOD: &str = "toString";

/// The methods a VARIABLE of the call documents, which the VARIABLE SURFACE answers against the
/// call rather than against a value: the method request's own readers (`$input.body`,
/// `$input.path`, `$input.json`, `$input.params`), the `$util` transformations, and the `get`
/// every map of the call is read a member by (`$input.params().path.get('id')`,
/// `$stageVariables.get('name')`, `$context.get('requestId')`, a `#set` binding's own). A
/// trailing call naming one of these stays with the head of the reference, because that is where
/// it resolves.
const VARIABLE_METHODS: [&str; 12] = [
    "body",
    "path",
    "json",
    "params",
    "get",
    "urlEncode",
    "urlDecode",
    "escapeJavaScript",
    "base64Encode",
    "base64Decode",
    "parseJson",
    "validateProperty",
];

/// Whether a call naming `method` is one this plane answers on the VALUE a reference reached.
///
/// The rule the module docs state, as the five exclusions it is stated by: everything else is
/// handed to the shared reading of the language's value methods, which answers it when the
/// value's own type carries it.
pub(super) fn answered(method: &str) -> bool {
    !MUTATING_METHODS.contains(&method)
        && !REGULAR_EXPRESSION_METHODS.contains(&method)
        && !AMPLIFYING_METHODS.contains(&method)
        && method != RENDERING_METHOD
        && !VARIABLE_METHODS.contains(&method)
}

/// Split `steps` into the steps that name a value of the call and the trailing method calls
/// this plane answers on that value, in the order they are written.
pub(super) fn split(steps: &[Step]) -> (&[Step], Vec<(&str, &[super::Argument])>) {
    let trailing = steps
        .iter()
        .rev()
        .take_while(|step| matches!(step, Step::Call(method, _) if answered(method)))
        .count();
    let (head, tail) = steps.split_at(steps.len() - trailing);
    let calls = tail
        .iter()
        .filter_map(|step| match step {
            Step::Call(method, arguments) => Some((method.as_str(), arguments.as_slice())),
            Step::Member(_) => None,
        })
        .collect();
    (head, calls)
}

/// The value `method` answers when called on `value` with `arguments`, or `None` for a call this
/// plane does not answer on it — which leaves the template unrendered.
///
/// `arguments` are the arguments the call was written with, each already resolved against this
/// call. The call itself is the shared reading of the language's value methods, so a method it
/// reports as no method of this value's type, and one that answers nothing at all, are both this
/// plane's unresolved.
pub(super) fn called(
    value: &::serde_json::Value,
    method: &str,
    arguments: &[::serde_json::Value],
) -> Option<::serde_json::Value> {
    if !answered(method) {
        return None;
    }
    // The shared reading takes the value MUTABLY, because the language's collection methods
    // mutate the value they are called on. None of the methods this plane answers does, and the
    // copy handed over is dropped here either way, so the value a reference resolved is
    // untouched.
    let mut target = value.clone();
    ::service_common::velocity_template::method(&mut target, method, arguments)
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::serde_json::json;

    /// RULE: a trailing call naming a method this plane answers on a VALUE is split off the
    /// reference, and every call the VARIABLE surface owns — plus every step that is not a call
    /// — stays with it.
    #[test]
    fn only_the_trailing_calls_a_values_type_answers_are_split_off() {
        // Rows differ along what the reference ends with: nothing, one value method, two of
        // them, a method of the variable surface, and a member.
        let rows: [(&str, Vec<Step>, usize, Vec<&str>); 7] = [
            ("no steps at all", vec![], 0, vec![]),
            (
                "a surface method alone",
                vec![Step::Call("path".to_string(), vec![])],
                1,
                vec![],
            ),
            (
                "one value method after a surface method",
                vec![
                    Step::Call("path".to_string(), vec![]),
                    Step::Call("length".to_string(), vec![]),
                ],
                1,
                vec!["length"],
            ),
            (
                "two value methods in a row",
                vec![
                    Step::Call("path".to_string(), vec![]),
                    Step::Call("trim".to_string(), vec![]),
                    Step::Call("toUpperCase".to_string(), vec![]),
                ],
                1,
                vec!["trim", "toUpperCase"],
            ),
            (
                "a value method on the variable itself",
                vec![Step::Call("size".to_string(), vec![])],
                0,
                vec!["size"],
            ),
            (
                "a member after a value method",
                vec![
                    Step::Call("length".to_string(), vec![]),
                    Step::Member("x".to_string()),
                ],
                2,
                vec![],
            ),
            // The `get` a map of the call is read by is the variable surface's, so it stays
            // with the head however it is written.
            (
                "a map's get, which the variable surface owns",
                vec![
                    Step::Call("params".to_string(), vec![]),
                    Step::Member("querystring".to_string()),
                    Step::Call("get".to_string(), vec![]),
                ],
                3,
                vec![],
            ),
        ];
        for (case, steps, kept, split_off) in rows {
            let (head, calls) = split(&steps);
            assert_eq!(
                head.len(),
                kept,
                "case {case:?}: expected {kept} steps left with the variable surface, got {}",
                head.len()
            );
            let names: Vec<&str> = calls.iter().map(|(method, _)| *method).collect();
            assert_eq!(
                names, split_off,
                "case {case:?}: expected the calls {split_off:?} split off, got {names:?}"
            );
        }
    }

    /// RULE: the policy is stated by what it leaves out, so a method is answered unless it
    /// mutates the value, depends on a regular-expression dialect, can answer a product of two
    /// caller-chosen sizes, renders the value as text, or is one the variable surface owns —
    /// whatever the method's name is.
    #[test]
    fn the_policy_is_the_exclusions_rather_than_a_list_of_names() {
        // Rows differ along WHICH exclusion decides, with the names the shared reading computes
        // from the value alone on the answered side — including ones no template of this tree
        // has called yet.
        let rows: &[(&str, &str, bool)] = &[
            ("a scalar accessor", "size", true),
            ("a string accessor", "toUpperCase", true),
            ("a string accessor taking a count", "substring", true),
            ("a string accessor taking an index", "charAt", true),
            ("a string comparison", "equalsIgnoreCase", true),
            ("a string concatenation", "concat", true),
            ("a map's collection view", "entrySet", true),
            ("a map's key test", "containsKey", true),
            ("a name no type of the value model carries", "frobnicate", true),
            ("a map mutation", "put", false),
            ("a list mutation", "add", false),
            ("a removal", "remove", false),
            ("an emptying", "clear", false),
            ("a replacement over a pattern", "replaceAll", false),
            ("a separation over a pattern", "split", false),
            ("a match against a pattern", "matches", false),
            ("a replacement of every occurrence", "replace", false),
            ("the rendering of the value", "toString", false),
            ("the payload reader the variable documents", "path", false),
            ("the parameter reader the variable documents", "params", false),
            ("a map's get, which the variable surface owns", "get", false),
            ("a $util transformation", "escapeJavaScript", false),
        ];
        for (case, method, expected) in rows {
            let answers = answered(method);
            assert_eq!(
                answers, *expected,
                "case {case:?}: expected answered({method:?}) to be {expected}, got {answers}"
            );
        }
    }

    /// RULE: a call this plane answers comes to what the method of the value's own type states,
    /// and a call outside the policy — or one the value's type does not carry — answers nothing
    /// at all, so the template is left unrendered.
    #[test]
    fn each_call_answers_what_the_values_own_type_states() {
        /// One row: the case, the method called, the value it is called on, the arguments it
        /// carries, and what the call answers.
        type Row<'a> = (
            &'a str,
            &'a str,
            ::serde_json::Value,
            Vec<::serde_json::Value>,
            Option<::serde_json::Value>,
        );
        let rows: Vec<Row<'_>> = vec![
            ("a string's length", "length", json!("abcd"), vec![], Some(json!(4))),
            ("an empty string's length", "length", json!(""), vec![], Some(json!(0))),
            // A character outside the basic plane is one character of the string, which is
            // what the shared reading counts.
            ("a character past the basic plane", "length", json!("a\u{1F600}"), vec![], Some(json!(2))),
            ("a list's size", "size", json!([1, 2, 3]), vec![], Some(json!(3))),
            ("a map's size", "size", json!({ "a": 1 }), vec![], Some(json!(1))),
            ("a list has no length", "length", json!([1]), vec![], None),
            ("a number carries none of them", "length", json!(7), vec![], None),
            ("an empty string is empty", "isEmpty", json!(""), vec![], Some(json!(true))),
            ("a filled list is not empty", "isEmpty", json!([1]), vec![], Some(json!(false))),
            ("an empty map is empty", "isEmpty", json!({}), vec![], Some(json!(true))),
            ("upper case", "toUpperCase", json!("aBc"), vec![], Some(json!("ABC"))),
            ("lower case", "toLowerCase", json!("aBc"), vec![], Some(json!("abc"))),
            ("trimmed", "trim", json!("  a b \n"), vec![], Some(json!("a b"))),
            ("a substring present", "contains", json!("abcd"), vec![json!("bc")], Some(json!(true))),
            ("a substring absent", "contains", json!("abcd"), vec![json!("bd")], Some(json!(false))),
            (
                "an element of a list",
                "contains",
                json!(["a", "b"]),
                vec![json!("b")],
                Some(json!(true)),
            ),
            // `contains` is no member of a map at all, so the call answers nothing; the member
            // a map DOES carry for that question is `containsKey`, read in its own rows below.
            ("a map carries no contains", "contains", json!({ "a": 1 }), vec![json!("a")], None),
            ("a prefix", "startsWith", json!("abcd"), vec![json!("ab")], Some(json!(true))),
            ("a suffix", "endsWith", json!("abcd"), vec![json!("cd")], Some(json!(true))),
            ("an index that occurs", "indexOf", json!("abcd"), vec![json!("cd")], Some(json!(2))),
            ("an index that does not", "indexOf", json!("abcd"), vec![json!("x")], Some(json!(-1))),
            // The accessors taking a POSITION, which the policy admits for the same reason:
            // their result is a function of the value and the arguments alone.
            (
                "a substring between two positions",
                "substring",
                json!("abcdef"),
                vec![json!(1), json!(3)],
                Some(json!("bc")),
            ),
            (
                "a substring from one position",
                "substring",
                json!("abcdef"),
                vec![json!(4)],
                Some(json!("ef")),
            ),
            ("a character at a position", "charAt", json!("abcd"), vec![json!(2)], Some(json!("c"))),
            (
                "a position outside the string",
                "substring",
                json!("ab"),
                vec![json!(9)],
                None,
            ),
            (
                "a comparison ignoring case",
                "equalsIgnoreCase",
                json!("Abc"),
                vec![json!("aBC")],
                Some(json!(true)),
            ),
            ("a concatenation", "concat", json!("ab"), vec![json!("cd")], Some(json!("abcd"))),
            // A map's COLLECTION VIEWS and its key test: accessors of the map alone, which is
            // what a template calls to walk a map whose keys it does not know in advance. The
            // rows carry a map of ONE entry, so the expected view is the same whatever order
            // the map holds its entries in.
            ("a map's keys", "keySet", json!({ "a": 1 }), vec![], Some(json!(["a"]))),
            ("an empty map's keys", "keySet", json!({}), vec![], Some(json!([]))),
            ("a map's values", "values", json!({ "a": 2 }), vec![], Some(json!([2]))),
            (
                "a map's entries, each read as its key and its value",
                "entrySet",
                json!({ "a": 1 }),
                vec![],
                Some(json!([{ "key": "a", "value": 1 }])),
            ),
            (
                "a key the map carries",
                "containsKey",
                json!({ "a": 1 }),
                vec![json!("a")],
                Some(json!(true)),
            ),
            (
                "a key the map does not carry",
                "containsKey",
                json!({ "a": 1 }),
                vec![json!("b")],
                Some(json!(false)),
            ),
            // A view is a member of a `Map` and of nothing else, so a list carries none.
            ("a list carries no keySet", "keySet", json!([1]), vec![], None),
            // Outside the policy: a method that mutates the value, one whose result depends on
            // a regular-expression dialect, one whose result is a product of two caller-chosen
            // sizes, and the rendering of the value — each left unanswered, so the template is
            // left unrendered rather than answered.
            ("a mutation of the value", "put", json!({}), vec![json!("a"), json!(1)], None),
            ("a replacement over a pattern", "replaceAll", json!("abcd"), vec![json!("a")], None),
            (
                "a replacement of every occurrence",
                "replace",
                json!("a.b.c"),
                vec![json!("."), json!("-")],
                None,
            ),
            ("the rendering of the value", "toString", json!([1, 2]), vec![], None),
        ];
        for (case, method, value, arguments, expected) in rows {
            let answered = called(&value, method, &arguments);
            assert_eq!(
                answered, expected,
                "case {case:?}: expected {expected:?} from {method} on {value}, got \
                 {answered:?}"
            );
        }
    }

    /// RULE: a call leaves the value the reference resolved exactly as it was — the methods
    /// this plane answers compute over a value rather than change it.
    #[test]
    fn a_call_leaves_the_value_it_was_called_on_unchanged() {
        let value = json!(["a", "b"]);
        let answered = called(&value, "size", &[]);
        assert_eq!(
            answered,
            Some(json!(2)),
            "case \"a list's size\": expected 2, got {answered:?}"
        );
        assert_eq!(
            value,
            json!(["a", "b"]),
            "case \"a list's size\": expected the value unchanged, got {value}"
        );
    }
}
