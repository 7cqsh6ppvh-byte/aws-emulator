// SPDX-License-Identifier: CC0-1.0

//! The Velocity DIRECTIVES a mapping template is performed for: `#set`, the conditional
//! family (`#if`, `#elseif`, `#else`, `#end`) and the loop (`#foreach` … `#end`).
//!
//! A mapping template is "a map of Velocity templates" (`Integration$requestTemplates`), and
//! the language has two halves: REFERENCES, which name values of the call, and DIRECTIVES,
//! which are statements about them. Three kinds of statement are decidable from the call alone,
//! and all three are what API Gateway's own mapping-template examples are written with:
//!
//! * `#set` — "the `#set` directive is used to set the value of a reference": a BINDING of a
//!   name to a value of this call, which is what lets a template name a sub-document of the
//!   payload (`#set($inputRoot = $input.path('$'))`) and read its members. The one form of it
//!   that binds no name of the template's own is an OVERRIDE
//!   (`#set($context.requestOverride.header.name = …)`), the way API Gateway documents a
//!   template for stating a parameter of the request or response it is building
//!   ([`Override`]);
//! * `#if` / `#elseif` / `#else` / `#end` — a CHOICE between two pieces of the template,
//!   decided by a condition over those same values, which is how a template renders one
//!   document for a request that carries a member and another for one that does not;
//! * `#foreach` / `#end` — a REPETITION of one piece of the template, once per element of a
//!   collection among those values, which is the only way a template maps a LIST the call
//!   carries (the items a backend answered, say) into the document it builds — and, with it,
//!   the two statements that END one of those: `#break`, which makes the innermost loop take
//!   no further pass, and `#stop`, which ends the rendering where it stands. Both state only
//!   HOW FAR the template renders, which is decided by the same values of the call.
//!
//! The GRAMMAR is not read here: the language is the same one AppSync's resolver templates
//! are written in, so a directive, the expression it takes and the line break that ends its
//! own line are read by the tree's ONE reader of that language
//! ([`::service_common::velocity_template`]). What this module holds is which of its
//! directives THIS plane performs, and what each of them states to the renderer
//! ([`super::Render::perform`]) — evaluating an expression against the call is the renderer's
//! own work, because only the renderer holds the call.
//!
//! The directives that are none of those three (`#macro`, `#parse`) stay
//! unperformed, and a template carrying one is refused before rendering. A COMMENT is not one
//! of them: it states nothing about the call and renders nothing, which is a rendering this
//! plane can produce exactly ([`Directive::Comment`]).

use ::service_common::velocity_template::{Access, Expr, Parse, Reference};

/// One directive of a template, as this plane performs it.
#[derive(Debug)]
pub(super) enum Directive {
    /// `#set($name = expression)`: the name it binds, and the expression bound to it.
    Set { name: String, value: Expr },
    /// `#set($context.requestOverride.header.name = expression)` and its siblings: a
    /// statement about the CALL rather than a name of the template's own.
    Override(Override),
    /// `#foreach($name in collection)`: the name each pass binds, and the expression whose
    /// value is iterated.
    ForEach { name: String, over: Expr },
    /// `#if(condition)`
    If(Expr),
    /// `#elseif(condition)`
    ElseIf(Expr),
    /// `#else`
    Else,
    /// `#end`
    End,
    /// `#break`: the statement that ENDS the innermost `#foreach` — no further pass is made
    /// and the rest of the body renders nothing, which is how a template stops a loop on a
    /// value of the call.
    Break,
    /// `#stop`: the statement that ends the RENDERING — nothing after it renders, which is how
    /// a template stops building its document on a value of the call.
    Stop,
    /// `## …` to the end of the line, or `#* … *#`: a COMMENT, which states nothing about the
    /// call and renders nothing.
    Comment,
}

/// One OVERRIDE a template states: which side of the call it names, which parameter of that
/// side, and the expression whose value the parameter is overridden with.
///
/// `$context.requestOverride` names the parameters of the INTEGRATION request a request
/// template is building, and `$context.responseOverride` those of the METHOD response a
/// response template is building — the two sides API Gateway documents the override
/// variables for.
#[derive(Debug)]
pub(super) struct Override {
    /// Whether it names the METHOD RESPONSE's parameters (`responseOverride`) rather than the
    /// integration request's (`requestOverride`).
    pub(super) response: bool,
    /// Which parameter of that side it names.
    pub(super) target: OverrideTarget,
    /// The expression the parameter is overridden with.
    pub(super) value: Expr,
}

/// The parameter an override names: one of the three locations a request or response
/// parameter travels in, or the status a response is sent with.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum OverrideTarget {
    /// `header.<name>`
    Header(String),
    /// `querystring.<name>`
    QueryString(String),
    /// `path.<name>`
    Path(String),
    /// `status`, which only a response has.
    Status,
}

/// The variable the override namespaces hang off: the call's own context.
const CONTEXT_VARIABLE: &str = "context";
/// `$context.requestOverride`, the integration request's parameters.
const REQUEST_OVERRIDE: &str = "requestOverride";
/// `$context.responseOverride`, the method response's parameters.
const RESPONSE_OVERRIDE: &str = "responseOverride";
/// The three locations a parameter of either side travels in, and the status member of a
/// response, as an override spells them.
const HEADER_LOCATION: &str = "header";
/// See [`HEADER_LOCATION`].
const QUERY_LOCATION: &str = "querystring";
/// See [`HEADER_LOCATION`].
const PATH_LOCATION: &str = "path";
/// See [`HEADER_LOCATION`].
const STATUS_MEMBER: &str = "status";

/// The override `target` names, or `None` for an assignment that names no override at all —
/// which the caller answers as the member assignment it is.
///
/// Both spellings of a member are read, the bare `.name` and the bracketed `['name']`, since
/// a header name need not be a bare name.
fn overridden(target: &Reference) -> Option<(bool, OverrideTarget)> {
    if target.root != CONTEXT_VARIABLE {
        return None;
    }
    let mut steps = target.accesses.iter();
    let response = match member(steps.next()?)?.as_str() {
        REQUEST_OVERRIDE => false,
        RESPONSE_OVERRIDE => true,
        _ => return None,
    };
    let location = member(steps.next()?)?;
    if location == STATUS_MEMBER {
        return steps.next().is_none().then_some((response, OverrideTarget::Status));
    }
    let name = member(steps.next()?)?;
    if steps.next().is_some() || name.is_empty() {
        return None;
    }
    let target = match location.as_str() {
        HEADER_LOCATION => OverrideTarget::Header(name),
        QUERY_LOCATION => OverrideTarget::QueryString(name),
        PATH_LOCATION => OverrideTarget::Path(name),
        _ => return None,
    };
    Some((response, target))
}

/// The member name one step of a reference names, or `None` for a step that names no member
/// (a method call, an index that is not a quoted key).
fn member(access: &Access) -> Option<String> {
    match access {
        Access::Prop(name) => Some(name.clone()),
        Access::Index(Expr::Literal(::serde_json::Value::String(key))) => Some(key.clone()),
        _ => None,
    }
}

/// What the text at `at` (the index of a `#`) is:
///
/// * `None` — not a directive this plane performs, so the `#` is text (or a directive the
///   caller already refused);
/// * `Some(Err(what))` — it IS one and the language's reader cannot read it, carrying what it
///   stopped at, so the caller refuses the template;
/// * `Some(Ok((directive, next)))` — the directive and the index just past it.
///
/// Both spellings are read, the bare `#if` and the formal `#{if}`, because the shared reader
/// reads the language's own grammar.
pub(super) fn directive_at(
    glyphs: &[char],
    at: usize,
) -> Option<Result<(Directive, usize), String>> {
    if let Some(next) = comment_at(glyphs, at) {
        return Some(Ok((Directive::Comment, next)));
    }
    let mut parse = Parse::at(glyphs, at);
    let name = parse.directive_name()?;
    match name.as_str() {
        "set" => Some(match parse.assignment() {
            // A `#set` binds a NAME of its own here: assigning to a member of a value is a
            // write into the call, and the ONE write into a call API Gateway documents is an
            // OVERRIDE of the request or response parameters it is building.
            Ok((target, value)) if target.accesses.is_empty() => Ok((
                Directive::Set {
                    name: target.root,
                    value,
                },
                parse.at,
            )),
            Ok((target, value)) => match overridden(&target) {
                Some((response, overridden)) => Ok((
                    Directive::Override(Override {
                        response,
                        target: overridden,
                        value,
                    }),
                    parse.at,
                )),
                None => Err(
                    "it binds a member of a reference rather than a name of its own or a \
                     parameter of this call, which this emulator does not set"
                        .to_string(),
                ),
            },
            Err(why) => Err(why),
        }),
        "foreach" => Some(
            loop_header(&mut parse)
                .map(|(name, over)| (Directive::ForEach { name, over }, parse.at)),
        ),
        "if" => Some(
            parse
                .parenthesised()
                .map(|condition| (Directive::If(condition), parse.at)),
        ),
        "elseif" => Some(
            parse
                .parenthesised()
                .map(|condition| (Directive::ElseIf(condition), parse.at)),
        ),
        "else" => Some(Ok((Directive::Else, parse.at))),
        "end" => Some(Ok((Directive::End, parse.at))),
        "break" => Some(Ok((Directive::Break, parse.at))),
        "stop" => Some(Ok((Directive::Stop, parse.at))),
        // A directive this plane does not perform is not read as one: the caller refuses a
        // template carrying it before rendering, and a `#` followed by anything else is text.
        _ => None,
    }
}

/// Where the COMMENT that starts at `at` (the index of a `#`) ENDS, or `None` when the text
/// there is no comment.
///
/// The language writes a comment in two forms, and both render nothing: `##` runs to the end
/// of its line, and `#*` runs to the closing `*#`. One that is never closed runs to the end of
/// the template, which is what the language does with it — a template is not refused for it,
/// because the text after an opening marker is comment either way.
///
/// The scanning is the shared reader's own ([`Parse::skip_line`], [`Parse::skip_until`]), so no
/// second reading of where a comment ends exists here.
fn comment_at(glyphs: &[char], at: usize) -> Option<usize> {
    let mut parse = Parse::at(glyphs, at);
    let marker = parse.peek(1)?;
    parse.at = at.saturating_add(2);
    match marker {
        '#' => parse.skip_line(),
        '*' => {
            parse.skip_until(&['*', '#']);
        }
        _ => return None,
    }
    Some(parse.at)
}

/// The HEADER of a `#foreach`: the name each pass binds and the expression it iterates, read
/// off `($name in collection)` — the one form the directive takes.
///
/// The pieces are the shared reader's own (a variable, the `in` keyword, an expression), so
/// the grammar read here is the language's; what this plane does not read is the BODY, which
/// the renderer walks in place rather than parsing into nodes — a loop's body is the same
/// template text every other piece of it is.
fn loop_header(parse: &mut Parse<'_>) -> Result<(String, Expr), String> {
    let malformed = || {
        "its #foreach states no variable and collection to iterate, which is the one form that \
         directive takes"
            .to_string()
    };
    parse.skip_spaces();
    if parse.peek(0) != Some('(') {
        return Err(malformed());
    }
    parse.at += 1;
    parse.skip_spaces();
    if parse.peek(0) != Some('$') {
        return Err(malformed());
    }
    parse.at += 1;
    // Both spellings of the loop variable, the bare `$name` and the formal `${name}`.
    let braced = parse.peek(0) == Some('{');
    if braced {
        parse.at += 1;
    }
    let name = parse.identifier().ok_or_else(malformed)?;
    if braced {
        if parse.peek(0) != Some('}') {
            return Err(malformed());
        }
        parse.at += 1;
    }
    parse.skip_spaces();
    if !parse.matches(&['i', 'n']) {
        return Err(malformed());
    }
    parse.at += 2;
    let over = parse.expression()?;
    parse.skip_spaces();
    if parse.peek(0) != Some(')') {
        return Err(malformed());
    }
    parse.at += 1;
    Ok((name, over))
}

/// The index rendering resumes at after a directive that ended at `at`: past the line break
/// that CLOSES the directive's own line, when nothing but space follows it.
///
/// "the newline after a directive is gobbled" — the language's own rule, so it is read by the
/// language's reader. A directive with text after it on the same line keeps that text, which
/// is what the one-line form (`#set(…) {"a": 1}`) renders.
pub(super) fn past_gobbled_newline(glyphs: &[char], at: usize) -> usize {
    let mut parse = Parse::at(glyphs, at);
    parse.skip_trailing_newline();
    parse.at
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The directive at the start of `template`, as `(its shape, the index just past it)`.
    fn read(template: &str) -> Option<Result<(String, usize), String>> {
        let glyphs: Vec<char> = template.chars().collect();
        directive_at(&glyphs, 0).map(|read| {
            read.map(|(directive, next)| {
                let shape = match directive {
                    Directive::Set { name, .. } => format!("set {name}"),
                    Directive::Override(overriding) => format!(
                        "override {} {}",
                        if overriding.response {
                            "response"
                        } else {
                            "request"
                        },
                        match overriding.target {
                            OverrideTarget::Header(name) => format!("header {name}"),
                            OverrideTarget::QueryString(name) => format!("querystring {name}"),
                            OverrideTarget::Path(name) => format!("path {name}"),
                            OverrideTarget::Status => "status".to_string(),
                        }
                    ),
                    Directive::ForEach { name, .. } => format!("foreach {name}"),
                    Directive::If(_) => "if".to_string(),
                    Directive::ElseIf(_) => "elseif".to_string(),
                    Directive::Else => "else".to_string(),
                    Directive::End => "end".to_string(),
                    Directive::Break => "break".to_string(),
                    Directive::Stop => "stop".to_string(),
                    Directive::Comment => "comment".to_string(),
                };
                (shape, next)
            })
        })
    }

    /// RULE: each directive this plane performs is read as what it states, in both spellings
    /// of a directive and whatever space the developer wrote around it.
    #[test]
    fn each_performed_directive_is_read_as_what_it_states() {
        /// (case, the template, the shape it reads as, the index rendering resumes at)
        type Row<'a> = (&'a str, &'a str, &'a str, usize);
        let rows: &[Row<'_>] = &[
            (
                "the form every mapping-template example opens with",
                "#set($inputRoot = $input.path('$'))",
                "set inputRoot",
                35,
            ),
            (
                "no space around the assignment",
                "#set($i=$input.path('$.Item'))",
                "set i",
                30,
            ),
            (
                "the formal spelling of the directive",
                "#{set}($i = $input.body)",
                "set i",
                24,
            ),
            ("a single-quoted literal", "#set($a = 'text')", "set a", 17),
            ("a double-quoted literal", "#set($a = \"text\")", "set a", 17),
            ("a number", "#set($a = 42)", "set a", 13),
            ("a negative decimal", "#set($a = -1.5)", "set a", 15),
            ("a boolean", "#set($a = true)", "set a", 15),
            (
                "a member of another binding",
                "#set($n = $i.desired.N)",
                "set n",
                23,
            ),
            ("space before the arguments", "#set ($a = 1)", "set a", 13),
            (
                "the comparison the recorded fixture is written with",
                "#if($d < 0)",
                "if",
                11,
            ),
            ("a bare reference", "#if($d)", "if", 7),
            ("a negation", "#if(!$d)", "if", 8),
            ("an equality against a literal", "#if($d == 'x')", "if", 14),
            ("a conjunction", "#if($a && $b)", "if", 13),
            ("a disjunction", "#if($a || $b)", "if", 13),
            ("a parenthesised condition", "#if(($a || $b) && $c)", "if", 21),
            ("space inside the condition", "#if( $d != 1 )", "if", 14),
            ("an elseif", "#elseif($d >= 2)", "elseif", 16),
            // The loop, over the forms its header takes: the one every mapping-template
            // example that maps a list is written with, the formal spelling of the directive
            // and of its variable, a collection the language spells as a literal, and the
            // space a developer writes inside it.
            (
                "the form a loop over a backend's items is written with",
                "#foreach($item in $inputRoot.Items)",
                "foreach item",
                35,
            ),
            (
                "the formal spelling of the directive",
                "#{foreach}($i in $b)",
                "foreach i",
                20,
            ),
            (
                "the formal spelling of the loop variable",
                "#foreach(${i} in $b)",
                "foreach i",
                20,
            ),
            ("a literal range", "#foreach($i in [1..3])", "foreach i", 22),
            ("space inside the header", "#foreach( $i in $b )", "foreach i", 20),
            ("else", "#else", "else", 5),
            ("end", "#end", "end", 4),
            ("the formal spelling of end", "#{end}", "end", 6),
            // The override forms API Gateway documents for a mapping template, over each
            // location a parameter travels in and the status a response is sent with.
            (
                "a request header override",
                "#set($context.requestOverride.header.name = 'x')",
                "override request header name",
                48,
            ),
            (
                "a request header override of a dashed name",
                "#set($context.requestOverride.header.x-trace-id = 'x')",
                "override request header x-trace-id",
                54,
            ),
            (
                "a request header override written as a subscript",
                "#set($context.requestOverride.header['X-Api:Key'] = 'x')",
                "override request header X-Api:Key",
                56,
            ),
            (
                "a request query-string override",
                "#set($context.requestOverride.querystring.q = $input.body)",
                "override request querystring q",
                58,
            ),
            (
                "a request path override",
                "#set($context.requestOverride.path.id = 'a')",
                "override request path id",
                44,
            ),
            (
                "a response header override",
                "#set($context.responseOverride.header.name = 'x')",
                "override response header name",
                49,
            ),
            (
                "a response status override",
                "#set($context.responseOverride.status = 400)",
                "override response status",
                44,
            ),
            // A COMMENT, in both forms the language writes one: it states nothing about the
            // call, and what it covers — the rest of its line, or the text up to the closing
            // marker — renders nothing.
            ("a line comment", "## note\n{\"a\": 1}", "comment", 8),
            ("a line comment ending the template", "## note", "comment", 7),
            ("a block comment", "#* note *#{\"a\": 1}", "comment", 10),
            ("a block comment never closed", "#* note", "comment", 7),
            ("a loop's own break", "#break", "break", 6),
            ("a braced break", "#{break}", "break", 8),
            ("the end of a rendering", "#stop", "stop", 5),
        ];
        for (case, template, shape, next) in rows {
            let actual = read(template);
            assert_eq!(
                actual
                    .as_ref()
                    .map(|read| read.as_ref().map(|read| (read.0.as_str(), read.1))),
                Some(Ok((*shape, *next))),
                "case {case:?}: expected {shape:?} ending at {next}, got {actual:?}"
            );
        }
    }

    /// RULE: text that is not a directive this plane performs is not read as one — a `#` of
    /// the body, and the directives that stay statements.
    #[test]
    fn only_a_performed_directive_is_read_as_one() {
        let rows: &[(&str, &str)] = &[
            ("a colour in the body", "#fff0aa"),
            ("a hash of its own", "# set($a = 1)"),
            ("a macro", "#macro(m)x#end"),
            ("a name that only starts with break", "#breakfast"),
            ("a name that only starts with foreach", "#foreachable"),
            ("a name that only starts with set", "#settle($a = 1)"),
            ("a name that only starts with if", "#ifconfig"),
        ];
        for (case, template) in rows {
            let actual = read(template);
            assert!(
                actual.is_none(),
                "case {case:?}: expected no performed directive to be read, got {actual:?}"
            );
        }
    }

    /// RULE: a directive the language's reader cannot read leaves the template unrendered
    /// rather than being read in part.
    #[test]
    fn a_directive_that_cannot_be_read_is_reported() {
        let rows: &[(&str, &str)] = &[
            ("a member assignment", "#set($a.b = 1)"),
            (
                "an assignment to a context member that is no override",
                "#set($context.requestId = 'x')",
            ),
            (
                "an override of a location no request parameter travels in",
                "#set($context.requestOverride.cookie.a = 'x')",
            ),
            ("no closing parenthesis", "#set($a = 1"),
            ("no value at all", "#set($a)"),
            ("no arguments", "#set"),
            ("a condition that is no expression", "#if(,)"),
            ("an unclosed condition", "#if($a < 1"),
            ("a comparison with nothing to compare", "#if($a <)"),
            ("a condition of its own", "#if"),
            ("a loop over nothing", "#foreach($i in )"),
            ("a loop naming no variable", "#foreach(i in $b)"),
            ("a loop with no `in`", "#foreach($i $b)"),
            ("an unclosed loop header", "#foreach($i in $b"),
            ("a loop with no header at all", "#foreach"),
        ];
        for (case, template) in rows {
            let actual = read(template);
            assert!(
                matches!(actual, Some(Err(_))),
                "case {case:?}: expected the directive to be reported unread, got {actual:?}"
            );
        }
    }

    /// RULE: the line break that closes a directive's own line renders nothing, and text on
    /// the same line as the directive renders as it stands.
    #[test]
    fn a_directives_own_line_renders_nothing() {
        /// (case, the text after the directive, the index rendering resumes at)
        type Row<'a> = (&'a str, &'a str, usize);
        let rows: &[Row<'_>] = &[
            ("a line break of its own", "\n{\"a\": 1}", 1),
            ("spaces and then a line break", "   \n{", 4),
            ("a carriage return and a line break", "\r\n{", 2),
            ("text on the same line", " {\"a\": 1}", 0),
            ("nothing at all", "", 0),
        ];
        for (case, rest, expected) in rows {
            let glyphs: Vec<char> = rest.chars().collect();
            let actual = past_gobbled_newline(&glyphs, 0);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected rendering to resume at {expected}, got {actual}"
            );
        }
    }
}
