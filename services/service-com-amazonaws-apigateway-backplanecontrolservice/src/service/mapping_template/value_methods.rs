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
//! far. Three kinds are outside it, each for a reason of its own:
//!
//! * a method that MUTATES the value it is called on ([`MUTATING_METHODS`]), because this plane
//!   resolves a reference to a COPY of the value, so a mutation would be made to something
//!   nothing reads afterwards;
//! * [`RENDERING_METHOD`], because what an object or a list renders as is what this plane
//!   leaves unresolved everywhere else;
//! * the methods a VARIABLE of the call documents ([`VARIABLE_METHODS`]) — `$input.params('x')`,
//!   `$util.urlEncode(…)`, the `get` every map of the call is read by — which belong to the
//!   variable surface and have to stay with the head of the reference for it to resolve them.
//!
//! The accessors that take a PATTERN (`matches`, `split`, `replaceAll`) are inside the policy
//! too, but they are not the shared reading's to answer: their argument is a REGULAR EXPRESSION
//! rather than text, so this plane evaluates them itself ([`PATTERN_METHODS`]) through the one
//! bounded compile of a caller-stored pattern this crate makes. And the ONE thing a REPLACEMENT
//! adds is a result whose size is the PRODUCT of two sizes the caller chooses — how many
//! occurrences the subject carries and how long the replacement is — so that product is measured
//! against the budget BEFORE it is built ([`replacement_bytes`]) rather than after.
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

/// The methods whose result is a REPLACEMENT of part of the value: one copy of the replacement
/// per occurrence in the subject, so the result's size is the PRODUCT of two sizes a caller
/// chooses — how many occurrences the subject carries, and how long the replacement is.
///
/// A rendering is charged for what it reads and for every value it holds
/// ([`super::MAX_RENDER_WORK`]), and a charge for a result can normally only be made once that
/// result has been built — so these are the calls whose result is MEASURED first
/// ([`replacement_bytes`]) and refused before it is allocated. Every other accessor is bounded
/// by what it was given: one answers a part of the value, and one the value followed by its
/// argument, each of which is already charged.
const REPLACING_METHODS: [&str; 2] = ["replace", "replaceAll"];

/// The methods of `java.lang.String` whose argument is a REGULAR EXPRESSION rather than text:
/// `matches` ("whether or not this string matches the given regular expression"), `split`
/// ("around matches of the given regular expression") and `replaceAll` ("replaces each
/// substring of this string that matches the given regular expression").
///
/// They are evaluated HERE rather than handed to the shared reading of the value model, because
/// the shared reading computes over the language's values and takes each argument as the text it
/// spells — which for these three would answer a plausible wrong document for every pattern a
/// template writes with a metacharacter. The engine is this crate's ONE bounded compile of a
/// caller-stored pattern ([`crate::service::invoke::stored_pattern`]), the maintained
/// linear-time one, so a stored template cannot make a request expensive; a pattern it does not
/// build is this plane's unresolved, like every other call it answers nothing for.
const PATTERN_METHODS: [&str; 3] = ["matches", "split", "replaceAll"];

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
        && method != RENDERING_METHOD
        && !VARIABLE_METHODS.contains(&method)
}

/// How many bytes the result of a REPLACING call ([`REPLACING_METHODS`]) would carry at most, or
/// `None` for a call that is not one — so a caller measures the one result whose size is a
/// product of two sizes it does not choose before that result is built.
///
/// The subject followed by one copy of the replacement per occurrence in it. The occurrence
/// count is the one the method's own argument decides: the LITERAL count for `replace`, whose
/// argument is text, and for `replaceAll`, whose argument is a pattern, the most any pattern can
/// produce over the subject — one match between every pair of characters and at each end — so
/// the measurement is never smaller than the result. Each argument is measured as the TEXT the
/// call takes it as ([`argument_text`], the same reading the call itself applies), so every
/// replacing call is measured rather than some of them skipping the check.
fn replacement_bytes(
    value: &::serde_json::Value,
    method: &str,
    arguments: &[::serde_json::Value],
) -> Option<usize> {
    if !REPLACING_METHODS.contains(&method) {
        return None;
    }
    let ::serde_json::Value::String(subject) = value else {
        return None;
    };
    let searched = argument_text(arguments, 0);
    let replacement = argument_text(arguments, 1);
    let most = subject.chars().count().saturating_add(1);
    let occurrences = match method == "replaceAll" || searched.is_empty() {
        // A pattern's matches are not its text's occurrences, and the empty text occurs between
        // every pair of characters: both are measured by the most the subject admits.
        true => most,
        false => subject.matches(searched.as_str()).count(),
    };
    Some(subject.len().saturating_add(occurrences.saturating_mul(replacement.len())))
}

/// The argument at `index` as the TEXT the value methods take it as: a string as itself and every
/// other value as the language writes it, which is the reading the shared value model applies to
/// an argument of these methods.
fn argument_text(arguments: &[::serde_json::Value], index: usize) -> String {
    arguments
        .get(index)
        .map(::service_common::velocity_template::rendered)
        .unwrap_or_default()
}

/// What one of the PATTERN methods answers on `value`, or `None` for a call this plane answers
/// nothing for: a subject that is no string, a pattern the bounded engine does not build, and a
/// `replaceAll` whose result would pass `budget`.
///
/// `matches` answers whether the WHOLE subject matches, which is what the Java member states, so
/// the pattern is anchored at both ends. `split` answers the parts between the matches, with the
/// trailing empty parts removed as that member states. `replaceAll` answers the subject with
/// every match replaced by the replacement AS IT STANDS, measured against the budget before it
/// is built ([`replacement_bytes`]).
fn pattern_call(
    value: &::serde_json::Value,
    method: &str,
    arguments: &[::serde_json::Value],
    budget: usize,
) -> Option<::serde_json::Value> {
    use ::serde_json::Value;

    let Value::String(subject) = value else {
        return None;
    };
    let pattern = argument_text(arguments, 0);
    if method == "matches" {
        let whole = crate::service::invoke::stored_pattern(&format!("^(?:{pattern})$"))?;
        return Some(Value::Bool(whole.is_match(subject)));
    }
    let compiled = crate::service::invoke::stored_pattern(&pattern)?;
    if method == "split" {
        let mut parts: Vec<&str> = compiled.split(subject).collect();
        // "Trailing empty strings are therefore not included in the resulting array".
        while parts.last().is_some_and(|part| part.is_empty()) {
            parts.pop();
        }
        return Some(Value::Array(
            parts
                .into_iter()
                .map(|part| Value::String(part.to_string()))
                .collect(),
        ));
    }
    if replacement_bytes(value, method, arguments).is_some_and(|produced| produced > budget) {
        return None;
    }
    let replacement = argument_text(arguments, 1);
    // The replacement is emitted LITERALLY (`NoExpand`): every byte of it is a byte of the
    // result, which is what makes the measurement above a true upper bound — an engine that
    // expanded a capture-group reference in it would emit a multiple of the MATCHED text per
    // occurrence instead, which no measurement of the replacement's own length could cover.
    Some(Value::String(
        compiled
            .replace_all(subject, ::regex::NoExpand(replacement.as_str()))
            .into_owned(),
    ))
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
/// call, and `budget` is how many bytes of reading the rendering has left ([`replacement_bytes`]
/// is what spends it before a result is built). The accessors whose argument is a PATTERN are
/// evaluated here, by this plane's own bounded engine ([`pattern_call`]); every other call is the
/// shared reading of the language's value methods, so a method it reports as no method of this
/// value's type, and one that answers nothing at all, are both this plane's unresolved.
pub(super) fn called(
    value: &::serde_json::Value,
    method: &str,
    arguments: &[::serde_json::Value],
    budget: usize,
) -> Option<::serde_json::Value> {
    if !answered(method) {
        return None;
    }
    if PATTERN_METHODS.contains(&method) {
        return pattern_call(value, method, arguments, budget);
    }
    // The one result whose size is a product of two caller-chosen sizes is measured before it
    // is built, so no request makes this emulator allocate what the rendering's own budget
    // would then have refused.
    if replacement_bytes(value, method, arguments).is_some_and(|produced| produced > budget) {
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
    /// mutates the value, renders the value as text, or is one the variable surface owns —
    /// whatever the method's name is, and including the accessors that take a pattern or a
    /// replacement.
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
            ("a replacement over a pattern", "replaceAll", true),
            ("a separation over a pattern", "split", true),
            ("a match against a pattern", "matches", true),
            ("a replacement of every occurrence", "replace", true),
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
            // The accessors taking a PATTERN, which this plane evaluates through its own
            // bounded engine: the argument is a REGULAR EXPRESSION, so a metacharacter form
            // matches what that expression matches rather than its own text.
            (
                "a match against a pattern the whole value satisfies",
                "matches",
                json!("6c3e2a77-0000-4000-8000-9f1c2d3e4f50"),
                vec![json!("[0-9a-f-]+")],
                Some(json!(true)),
            ),
            (
                "a match against a pattern only part of the value satisfies",
                "matches",
                json!("id-42"),
                vec![json!("[0-9]+")],
                Some(json!(false)),
            ),
            (
                "a match against a pattern the engine does not build",
                "matches",
                json!("id-42"),
                vec![json!("[0-9")],
                None,
            ),
            (
                "a separation over a pattern that is one character",
                "split",
                json!("a-b-c"),
                vec![json!("-")],
                Some(json!(["a", "b", "c"])),
            ),
            (
                "a separation over a pattern with a metacharacter",
                "split",
                json!("a, b,c"),
                vec![json!(",\\s*")],
                Some(json!(["a", "b", "c"])),
            ),
            (
                // "Trailing empty strings are therefore not included", so a subject ending in
                // a match separates into the parts before it alone.
                "a separation whose trailing parts are empty",
                "split",
                json!("a-b--"),
                vec![json!("-")],
                Some(json!(["a", "b"])),
            ),
            (
                "a replacement of every occurrence of the searched TEXT",
                "replace",
                json!("a.b.c"),
                vec![json!("."), json!("-")],
                Some(json!("a-b-c")),
            ),
            (
                // The same arguments to the pattern-taking member: `.` matches every
                // character, so every character is replaced.
                "a replacement of every match of the searched PATTERN",
                "replaceAll",
                json!("a.b.c"),
                vec![json!("."), json!("-")],
                Some(json!("-----")),
            ),
            (
                "a replacement whose pattern matches nothing",
                "replaceAll",
                json!("abcd"),
                vec![json!("x"), json!("y")],
                Some(json!("abcd")),
            ),
            (
                // The replacement is emitted as it stands, so a `$` of it is a `$` rather
                // than a reference to what the pattern matched — which is what keeps the
                // result's size the one the budget was measured against.
                "a replacement carrying what another engine would expand",
                "replaceAll",
                json!("ab"),
                vec![json!("[ab]"), json!("$0$0")],
                Some(json!("$0$0$0$0")),
            ),
            (
                "a replacement over a pattern the engine does not build",
                "replaceAll",
                json!("abcd"),
                vec![json!("(a"), json!("y")],
                None,
            ),
            // A pattern method is a member of `String` and of nothing else.
            ("a list carries no matches", "matches", json!([1]), vec![json!("1")], None),
            // Outside the policy: a method that mutates the value, and the rendering of the
            // value — each left unanswered, so the template is left unrendered rather than
            // answered.
            ("a mutation of the value", "put", json!({}), vec![json!("a"), json!(1)], None),
            ("the rendering of the value", "toString", json!([1, 2]), vec![], None),
        ];
        for (case, method, value, arguments, expected) in rows {
            let answered = called(&value, method, &arguments, super::super::MAX_RENDER_WORK);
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
        let answered = called(&value, "size", &[], super::super::MAX_RENDER_WORK);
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

    /// RULE: a result whose size is the PRODUCT of two sizes the caller chose is measured
    /// against the rendering's remaining budget BEFORE it is built, so a replacement past that
    /// budget answers nothing at all rather than being allocated and then refused — and the
    /// measurement is never SMALLER than the result, so a pattern whose matches outnumber its
    /// own text's occurrences cannot slip past it.
    #[test]
    fn a_replacement_past_the_budget_is_refused_before_it_is_built() {
        // Rows differ along WHICH replacing member is called — the one whose argument is text
        // and the one whose argument is a pattern — and along where the product falls relative
        // to the budget the call is given. `aaaa` carries four occurrences of `a` and five
        // places any pattern can match, so the two members are measured differently and both
        // measurements cover their own result.
        type Row<'a> = (&'a str, &'a str, &'a str, usize, Option<::serde_json::Value>);
        let subject = json!("aaaa");
        let rows: &[Row<'_>] = &[
            ("a replacement within the budget", "replace", "a", 64, Some(json!("xxxxxxxx"))),
            ("a replacement exactly at the budget", "replace", "a", 12, Some(json!("xxxxxxxx"))),
            ("a replacement one byte past the budget", "replace", "a", 11, None),
            ("no budget left at all", "replace", "a", 0, None),
            // Every character matches `.`, so the result is five replacements rather than four
            // — which is what the measurement has to allow for.
            (
                "a pattern replacement within the measured bound",
                "replaceAll",
                ".",
                14,
                Some(json!("xxxxxxxx")),
            ),
            ("a pattern replacement past the measured bound", "replaceAll", ".", 13, None),
        ];
        for (case, method, searched, budget, expected) in rows {
            let answered =
                called(&subject, method, &[json!(searched), json!("xx")], *budget);
            assert_eq!(
                answered, *expected,
                "case {case:?}: expected {expected:?} under a budget of {budget}, got \
                 {answered:?}"
            );
        }
    }
}
