// SPDX-License-Identifier: CC0-1.0

//! The MAPPING TEMPLATE half of an integration: rendering one against the call it serves.
//!
//! An integration's `requestTemplates` and an integration response's `responseTemplates`
//! are each "a map of Velocity templates that are applied on the request payload"
//! (`Integration$requestTemplates`), keyed by content type. API Gateway RENDERS the
//! template that keys the call and uses the TEXT it produced — as the integration request
//! (which for a `MOCK` is also what the integration answers) and as the response body — so
//! a template is not a body until it has been rendered.
//!
//! # What is rendered, and what is not
//!
//! A template is made of literal text and REFERENCES. A reference names one of the
//! variables API Gateway documents a mapping template against — the method request
//! (`$input`), the stage's own map (`$stageVariables`) and the call's context
//! (`$context`) — optionally calling one of the methods that variable documents. Those
//! are a CLOSED set of values read off this call, so rendering one is a lookup, not an
//! evaluation: nothing here executes anything the template says.
//!
//! The DIRECTIVES a template is performed for are the ones that state something about those
//! same values ([`directives`]): `#set`, because what it states is a BINDING — "the `#set`
//! directive is used to set the value of a reference", so the name it binds is a value of
//! this same closed set, read once and resolved by the references that name it afterwards —
//! the conditional family (`#if`, `#elseif`, `#else`, `#end`), because what it states is a
//! CHOICE between two pieces of the template decided by a condition over them, and the loop
//! (`#foreach`, `#end`), because what it states is a REPETITION of one piece of the template,
//! once per element of a collection among them. Together they are what lets a template name a
//! SUB-DOCUMENT of the payload (the form every API Gateway mapping-template example opens
//! with), render one document for a request that carries a member and another for one that
//! does not, and render one piece of a document per element of a LIST the call carries. A
//! directive's own line renders nothing, and the text of a branch this call does not take
//! renders nothing and resolves nothing.
//!
//! The one `#set` that binds no name of the template's own is an OVERRIDE of the request or
//! response the template is building (`$context.requestOverride.header.<name>`,
//! `$context.responseOverride.status`, …): it renders no text, and what it states is carried
//! out of the rendering ([`Overrides`]) for the caller to apply to the request or response it
//! holds.
//!
//! Everything else stays unrendered, and the caller of this module answers such a template
//! the way it answers an integration it cannot perform:
//!
//! * a reference naming a variable, a method or a name outside that set — a `$context`
//!   member this call has no value for, a stage variable the stage does not define, or the
//!   one `$util` transformation whose exact output AWS's own documentation does not state
//!   (`validateProperty`), so a rendering of one would be guesswork. The `$util`
//!   transformations whose output a published standard DOES state exactly are performed:
//!   the `application/x-www-form-urlencoded` encode and decode, by the maintained coder for
//!   that format, the base64 encode and decode, by the maintained coder for the alphabet and
//!   padding RFC 4648 states ([`base64_decoded`] states what becomes of text that is not that
//!   encoding), the JavaScript string escape, by the rule that language's
//!   own grammar gives for a string literal, and the JSON parse, by the maintained reader
//!   for that format;
//! * a `$input` reference to the payload where the call has no payload the template can
//!   read (see [`TemplateInputs::payload`]);
//! * a directive that is none of those three (`#macro`, `#parse`, `#break`), which is a
//!   statement whose output this emulator does not decide; the caller checks for one before
//!   rendering. A COMMENT (`## …`, `#* … *#`) is NOT one of them: it states nothing and
//!   renders nothing, which is what this plane renders it as.
//!
//! A `$` that opens no reference at all is literal text, exactly as the language treats it,
//! so a template carrying no reference renders to itself.

use std::collections::BTreeMap;

use ::service_common::velocity_template::Expr;

/// Reading the directives a template is performed for: `#set`, the conditional family and the
/// loop.
mod directives;
/// The methods a reference may CALL on the value it reached — this plane's policy over the
/// shared reading of the language's value methods.
mod value_methods;

/// What a mapping template's references are rendered against: one call, as the method
/// request and the stage present it.
///
/// Built by whatever is serving the call — the `execute-api` data plane off the wire, and
/// `TestInvokeMethod` out of the members a caller simulates a request with — so a template
/// renders the same way for an invocation that reached a socket and one that never did.
#[derive(Debug, Default, Clone)]
pub struct TemplateInputs {
    /// The payload `$input.body`, `$input.json(…)` and `$input.path(…)` read, or `None`
    /// when this call has none they can read.
    ///
    /// `None` is not an empty payload: it says the payload a template would read is not
    /// known here (the response template of an integration whose own request template
    /// could not be rendered, say), so a reference to it resolves to nothing rather than
    /// to the empty string.
    pub payload: Option<Vec<u8>>,
    /// The path parameters the matched resource path binds, by name.
    pub path: BTreeMap<String, String>,
    /// The query-string parameters the request carries, by name — the ONE value a
    /// single-valued reference resolves, which for a name the request sent several times is the
    /// LAST of them ([`query_parameter_view`] states that reading, and
    /// [`every_query_parameter_view`] is the spelling that names them all).
    pub querystring: BTreeMap<String, String>,
    /// EVERY value the request carries under each query-string name, in the order sent.
    ///
    /// A query string may carry one name several times (`?tag=a&tag=b`), and the map
    /// `$input.params()` names exposes what each name carries rather than one of its values,
    /// so a template can read a repeated parameter by occurrence ([`parameters_at`]). The
    /// single-valued [`TemplateInputs::querystring`] stays beside it, because that is what a
    /// reference naming ONE parameter resolves (`$input.params('tag')`).
    ///
    /// An EMPTY map is a call whose repeated values are not known here rather than one that
    /// carried no parameter: the single-valued map is then what every view answers from.
    pub querystring_values: BTreeMap<String, Vec<String>>,
    /// The headers the request carries, by name as sent; looked up case-insensitively,
    /// because a header name is.
    pub header: BTreeMap<String, String>,
    /// The stage's own `variables`, which `$stageVariables` names.
    pub stage_variables: BTreeMap<String, String>,
    /// The `$context` values of this call, keyed by the member path a template writes
    /// (`httpMethod`, `identity.sourceIp`, …).
    pub context: BTreeMap<String, String>,
}

/// A template this emulator does not render, and why in one phrase.
#[derive(Debug)]
pub struct Unrendered {
    /// What about the template is not rendered — the reference nothing resolves, or the
    /// bound the rendering would pass — for the reason the caller logs and reports.
    pub reason: String,
}

/// What rendering one template produced: the TEXT, and what the template's own override
/// directives state about the request or the response it is building.
#[derive(Debug, Default)]
pub struct Rendering {
    /// The text the template rendered to, which is the body its caller sends.
    pub text: String,
    /// What `$context.requestOverride.…` stated about the INTEGRATION REQUEST.
    pub request: Overrides,
    /// What `$context.responseOverride.…` stated about the METHOD RESPONSE.
    pub response: Overrides,
}

/// The parameters of one side of the call a template OVERRODE, by the location each travels
/// in.
///
/// A mapping template may state a parameter of the request or the response it is building
/// rather than only read the call: `$context.requestOverride.header.<name>`,
/// `.querystring.<name>` and `.path.<name>` name the integration request's parameters, and
/// `$context.responseOverride.header.<name>` and `.status` the method response's. What is
/// collected here is WHAT the template stated; applying it is the caller's, because only the
/// caller holds the request or the response it applies to.
///
/// Each name carries the FIRST value stated for it: a template that overrides one parameter
/// twice keeps the value it stated first, and the later statement is not applied.
#[derive(Debug, Default, Clone)]
pub struct Overrides {
    /// The headers overridden, by name as the template spelled it.
    pub header: BTreeMap<String, String>,
    /// The query-string parameters overridden, by name.
    pub querystring: BTreeMap<String, String>,
    /// The path parameters overridden, by name.
    pub path: BTreeMap<String, String>,
    /// The status the response is to be sent with, as the template stated it.
    ///
    /// A status is an INTEGER, where a parameter carries text: an override assigned a value of
    /// any other type — a string that spells a status number and a number that is not integral
    /// among them — states no status, so this stays `None` and the response is sent with the
    /// status its integration response declares.
    pub status: Option<String>,
}

impl Overrides {
    /// State `value` for `target`, unless this side already carries one for it: the FIRST
    /// statement about a parameter is the one kept.
    fn state(&mut self, target: &directives::OverrideTarget, value: String) {
        use directives::OverrideTarget;

        match target {
            OverrideTarget::Header(name) => {
                self.header.entry(name.clone()).or_insert(value);
            }
            OverrideTarget::QueryString(name) => {
                self.querystring.entry(name.clone()).or_insert(value);
            }
            OverrideTarget::Path(name) => {
                self.path.entry(name.clone()).or_insert(value);
            }
            OverrideTarget::Status => {
                self.status.get_or_insert(value);
            }
        }
    }
}

/// Emulator resource guard, NOT an AWS quota: the largest body one template renders to.
///
/// A template is at most [`crate::ops::put_integration::MAX_TEMPLATE_BYTES`] and each
/// reference in it stands for a value of the call, so the rendering is bounded by the
/// PRODUCT of how many references a developer stored and how large the payload one of them
/// names is — which is what this caps, rather than either factor alone. A small multiple of
/// the template cap: generous enough that no body a backend would answer is refused for its
/// size, and close enough to it that what the stage's response cache may come to hold stays
/// the same order as the configuration it was rendered from. Counted in BYTES, so the check
/// is the length of the text built so far rather than a walk over it.
///
/// Derived from the template cap rather than written out, so a template this emulator STORES
/// is always one it can RENDER: a ceiling below the longest stored template would refuse a
/// configuration the service accepted, which reaches the caller as the gateway's own failure
/// for a call the api is configured to serve.
const MAX_RENDERED_BYTES: usize = 8 * crate::ops::put_integration::MAX_TEMPLATE_BYTES;

/// Emulator resource guard, NOT an AWS quota: the work one rendering may do, counted in the
/// bytes it READS.
///
/// Two pieces of work a template can make large are charged against it: the payload read as a
/// document ([`Render::document`], charged once per rendering, whatever names it) and the
/// VALUES a rendering holds — every binding, every loop element and every node a query copies
/// out of that document — so what one request may cause this emulator to read and hold is
/// bounded whatever the stored template asks for. A loop's own re-reading of its body is
/// charged the same way, which is what keeps a template from multiplying its own size by the
/// element count of a collection the call carries.
///
/// DERIVED from the body a rendering may produce ([`MAX_RENDERED_BYTES`]) rather than written
/// out, and a generous multiple of it: a rendering whose OUTPUT is within that cap must not be
/// refused for the reads that produced it, and a loop reads its body again on every pass, so
/// the reads of a rendering are a multiple of its output rather than equal to it.
const MAX_RENDER_WORK: usize = 16 * MAX_RENDERED_BYTES;

/// `template` rendered against `inputs`, refusing outright a template that carries a
/// directive this plane does not perform — the statements of the language whose output it does
/// not decide (see the module docs).
///
/// The ONE entry point for a caller that renders a mapping template and reports both
/// refusals the same way. The REST data plane in this crate checks the two halves
/// separately, because it words them differently per integration type; another plane that
/// renders the same language — the WEBSOCKET data plane of API Gateway v2, whose `MOCK`
/// integration's request and response templates are the same `TemplateMap` values — wants
/// the whole rule in one call, and gets it here rather than keeping a second renderer.
pub fn rendered_without_directives(
    template: &str,
    inputs: &TemplateInputs,
) -> Result<String, Unrendered> {
    if super::invoke::carries_unperformed_directive(template) {
        return Err(Unrendered {
            reason: "it carries a Velocity directive, which is a statement this emulator \
                     does not execute"
                .to_string(),
        });
    }
    rendered(template, inputs).map(|rendering| rendering.text)
}

/// `template` rendered against `inputs`, or the first reason this emulator does not render
/// it.
///
/// The work is one pass over the template: every character is either copied, part of a
/// reference or part of a `#set`, and resolving a reference is a map lookup or one query of
/// the payload — which is read as a document once per rendering. So rendering costs a
/// constant per template character, plus one value per reference, plus the reads
/// [`MAX_RENDER_WORK`] bounds; the body it produces is bounded by [`MAX_RENDERED_BYTES`].
pub fn rendered(template: &str, inputs: &TemplateInputs) -> Result<Rendering, Unrendered> {
    let glyphs: Vec<char> = template.chars().collect();
    let mut render = Render {
        inputs,
        document: None,
        bindings: BTreeMap::new(),
        work: MAX_RENDER_WORK,
        request: Overrides::default(),
        response: Overrides::default(),
        loops: Vec::new(),
        passes: 0,
        stopped: false,
    };
    let mut rendered = String::with_capacity(template.len());
    // The directives this template has opened and not closed yet — a conditional and a loop
    // are both closed by `#end` — which is what decides whether the text being read is
    // rendered at all, and where rendering goes next when a loop has another pass to make.
    let mut blocks: Vec<Block> = Vec::new();
    let mut at = 0usize;
    while at < glyphs.len() {
        // A `#stop` the template performed ends the rendering where it stands: what was
        // built up to it is the body, and the blocks it left open are closed by the end of
        // the template rather than reported as unclosed.
        if render.stopped {
            blocks.clear();
            break;
        }
        // A directive is a statement about the call — a binding, a choice between two pieces
        // of the template, a repetition of one, or a comment — and renders nothing itself; a
        // `#` that opens none is text, which is what the language does with one (a colour, a
        // fragment, a directive the caller already refused).
        if glyphs[at] == '#' {
            match directives::directive_at(&glyphs, at) {
                Some(Ok((directive, next))) => {
                    let resumed = directives::past_gobbled_newline(&glyphs, next);
                    at = render.perform(&directive, &mut blocks, resumed)?;
                    // A loop renders its body once per element, so the text ONE PASS appends
                    // is what carries the rendering towards the cap: checked where a pass
                    // ends, the way it is checked after each resolved reference below. The
                    // check is the length of what has been built, so it stays O(1).
                    if rendered.len() > MAX_RENDERED_BYTES {
                        return Err(too_large());
                    }
                }
                Some(Err(reason)) => {
                    return Err(Unrendered {
                        reason: format!("it carries a directive and {reason}"),
                    })
                }
                None => {
                    if emitting(&blocks) {
                        rendered.push('#');
                    }
                    at += 1;
                }
            }
            continue;
        }
        if glyphs[at] != '$' {
            if emitting(&blocks) {
                rendered.push(glyphs[at]);
            }
            at += 1;
            continue;
        }
        // A `$` that does not open a reference is text: the language renders it as it
        // stands, which is what a price or a shell-looking literal in a body is.
        if !opens_reference(&glyphs, at) {
            if emitting(&blocks) {
                rendered.push('$');
            }
            at += 1;
            continue;
        }
        // The text of a branch this call does NOT take is not rendered at all, so a
        // reference inside it names nothing and resolves nothing: it is stepped over. That
        // is what makes a template whose other branch reads a member this call has no value
        // for renderable — the branch it took is the one that had to resolve. The body of a
        // loop over no elements is stepped over the same way, for the same reason.
        if !emitting(&blocks) {
            at = reference_at(&glyphs, at, 0).map_or(at + 1, |(_, next)| next);
            continue;
        }
        // From here it IS a reference, so a text this module cannot take apart leaves the
        // template unrendered rather than being copied through as if it were literal: a
        // half-read reference would put the template's own source in the body.
        let (reference, next) = reference_at(&glyphs, at, 0).ok_or_else(|| Unrendered {
            reason: format!(
                "the reference {} is not one this emulator reads",
                spelled(&glyphs, at)
            ),
        })?;
        rendered.push_str(&render.resolved(&reference)?);
        // The length of what has been built, not a walk over it: the check is O(1), so the
        // cap cannot itself become the quadratic cost it exists to prevent. One value may
        // carry the total past the cap, which is why it is checked after each one.
        if rendered.len() > MAX_RENDERED_BYTES {
            return Err(too_large());
        }
        at = next;
    }
    if !blocks.is_empty() {
        return Err(Unrendered {
            reason: "it opens a #if or #foreach it does not close".to_string(),
        });
    }
    Ok(Rendering {
        text: rendered,
        request: render.request,
        response: render.response,
    })
}

/// Whether the payload this call carries is NOT the document a mapping template reads it as.
///
/// `$input.json` and `$input.path` are documented over a JSON PAYLOAD — "takes a JSONPath
/// expression string (x) and returns a JSON object representation of the result" — so a
/// template that queries the payload of a request whose body is no document at all
/// ([`Render::document`] reads a JSON one, and an XML one through the tree's one reading of
/// that format) can render nothing from it. That is a fact about what the CALLER sent, which
/// is why the caller of this module reports such a failure as the client's error rather than
/// as the api's own configuration error.
///
/// An EMPTY payload is not an unreadable one: a request that sent no body is not a request
/// that sent a broken one.
pub fn unreadable_payload(inputs: &TemplateInputs) -> bool {
    let Some(payload) = inputs
        .payload
        .as_deref()
        .filter(|payload| !payload.is_empty())
    else {
        return false;
    };
    ::serde_json::from_slice::<::serde_json::Value>(payload).is_err()
        && ::service_common::xml_document::rooted_document(payload).is_none()
}

/// A rendering that would carry more text than one body of this emulator does.
fn too_large() -> Unrendered {
    Unrendered {
        reason: format!(
            "it renders to more than the {MAX_RENDERED_BYTES} bytes this emulator renders"
        ),
    }
}

/// How many conditional and loop directives one template may have open at once.
///
/// The template is caller-stored data, so the nesting this emulator follows is bounded here
/// rather than by that text; it sits far above the one or two levels a mapping template is
/// written with.
const MAX_BRANCH_DEPTH: usize = 16;

/// Emulator resource guard, NOT an AWS quota: how many loop PASSES one rendering may make,
/// counted across every `#foreach` in it.
///
/// What a loop repeats is bounded by the text it appends ([`MAX_RENDERED_BYTES`]) and by what
/// binding each element and reading the body again cost ([`MAX_RENDER_WORK`],
/// [`Render::next_pass`]), but a pass whose body renders nothing and reads nothing costs
/// neither — a loop over a long collection with an empty body, say — so the passes are bounded
/// on their own as well. It sits far above the elements any backend answer a method response
/// may carry has.
const MAX_LOOP_PASSES: usize = 10_000;

/// How many passes ONE `#foreach` of a mapping template makes at most.
///
/// API Gateway's quota table for configuring and running a REST API bounds the "iterations in a
/// `#foreach` … `#end` loop in mapping templates" at 1,000, and lists it among the quotas that
/// cannot be increased — so it is a bound of the SERVICE rather than a guard of this emulator,
/// and it is charged per loop: two loops of a thousand passes each are two loops within it.
///
/// A loop over a collection OF THE CALL stops at it: the thousandth element is the last one
/// iterated and the body rendered up to there is the rendering. A literal RANGE past it is a
/// list of more elements than the service builds at all, and leaves the template unrendered
/// ([`Render::iterated`] holds both readings).
const MAX_FOREACH_PASSES: usize = 1_000;

/// The variable Velocity binds the state of the innermost loop to, which is how a template
/// separates one rendered element from the next (`#if($foreach.hasNext),#end`): its `index`
/// (from zero), its `count` (from one) and `hasNext`, whether another element follows.
const FOREACH_VARIABLE: &str = "foreach";

/// The variable Velocity binds the innermost loop's `count` to on its own, which is the older
/// spelling of the same position.
const COUNT_VARIABLE: &str = "velocityCount";

/// How deeply the expression of a directive may nest before this emulator stops evaluating
/// it.
///
/// The evaluation recurses over the expression tree the language's reader built, and that
/// tree is as deep as the stored template spells it — so the recursion is charged and refused
/// at a bound of its own, the sibling of the one a reference's arguments are read under
/// ([`MAX_REFERENCE_DEPTH`]). The reader bounds the tree it builds too
/// (`::service_common::velocity_template::MAX_NESTING`); this is the bound of the walk over
/// it, so neither rests on the other.
const MAX_EXPRESSION_DEPTH: usize = 16;

/// One directive of a template that is OPEN — one `#end` closes either kind.
#[derive(Debug)]
enum Block {
    /// A conditional (`#if` and its `#elseif`/`#else` branches).
    Branch(Branch),
    /// A loop (`#foreach`), whose state is the frame beside it on [`Render::loops`]:
    /// `emitting` is whether the pass being read now renders, which is false for a loop over
    /// no elements at all and for one inside a branch nothing takes.
    Loop { emitting: bool },
}

impl Block {
    /// Whether the text up to this directive's next branch or `#end` renders.
    fn emitting(&self) -> bool {
        match self {
            Self::Branch(branch) => branch.emitting,
            Self::Loop { emitting } => *emitting,
        }
    }
}

/// One conditional directive of a template that is open: whether the piece being read now is
/// rendered, whether a branch of it has already been taken, and whether the directive itself
/// sits in rendered text.
#[derive(Debug)]
struct Branch {
    /// Whether the text up to the next `#elseif`/`#else`/`#end` is rendered.
    emitting: bool,
    /// Whether a branch of this directive has already been taken, so a later one is not.
    taken: bool,
    /// Whether the `#if` itself was reached in rendered text: a conditional nested inside a
    /// branch nothing takes renders nothing whatever its own condition says.
    inside: bool,
}

/// One `#foreach` of a template that is open: what it iterates, where it is in that
/// collection, where its body begins, and what the names it binds held before it.
#[derive(Debug)]
struct LoopFrame {
    /// The name each pass binds its element to.
    name: String,
    /// The elements the loop iterates, read ONCE where the directive was performed — a
    /// collection the loop's own body may rebind the reference to is still the collection the
    /// loop is iterating, which is what Velocity's `#foreach` does.
    elements: Vec<::serde_json::Value>,
    /// Which element the pass being rendered now is on.
    index: usize,
    /// The index in the template its body begins at, which is where a further pass resumes.
    body: usize,
    /// What the loop variable, `$foreach` and `$velocityCount` were bound to before this
    /// loop, each restored where it closes: the names a loop binds are the loop's own, so a
    /// template reads what it held before it again afterwards, and an inner loop leaves the
    /// outer one's position standing.
    shadowed: [Option<::serde_json::Value>; 3],
}

/// Whether the text being read now is rendered: every directive open over it has to be
/// rendering its current branch or pass.
fn emitting(blocks: &[Block]) -> bool {
    blocks.iter().all(Block::emitting)
}

/// One rendering in progress: the values it resolves against, the payload read as a
/// document at most ONCE, the names this template's own `#set` directives have bound, and
/// what is left of the reads [`MAX_RENDER_WORK`] allows.
struct Render<'i> {
    inputs: &'i TemplateInputs,
    /// The payload as the document its bytes carry ([`Render::document`]): `None` until a
    /// reference needs it, `Some(None)` once it has been read and is no document at all (or
    /// there is no payload to read), so neither the parse nor the refusal happens twice.
    document: Option<Option<::serde_json::Value>>,
    /// What the `#set` directives seen so far have bound, by name.
    bindings: BTreeMap<String, ::serde_json::Value>,
    /// How many more bytes this rendering may READ.
    work: usize,
    /// What the override directives seen so far have stated about the INTEGRATION REQUEST.
    request: Overrides,
    /// What they have stated about the METHOD RESPONSE.
    response: Overrides,
    /// The `#foreach` directives open over the text being read, innermost last: the state of
    /// each, beside the [`Block::Loop`] that holds its place among the open directives.
    loops: Vec<LoopFrame>,
    /// How many loop passes this rendering has made, which [`MAX_LOOP_PASSES`] bounds.
    passes: usize,
    /// Whether a `#stop` the template performed has ended the rendering: what was built up to
    /// it is the body, and nothing after it renders.
    stopped: bool,
}

impl Render<'_> {
    /// Perform one directive and answer where rendering resumes: a `#set` binds a name for
    /// the references that follow it, a conditional opens, moves on or closes the choice it
    /// states, and a loop opens, repeats or closes the repetition it states. `resumed` is the
    /// index just past the directive, which is where rendering goes on for all but a loop
    /// with another pass to make — that one goes back to its body.
    ///
    /// Nothing is bound and no condition is evaluated inside a branch this call does not
    /// take: the piece of template it sits in renders nothing, so what it says about the call
    /// is not asked at all.
    fn perform(
        &mut self,
        directive: &directives::Directive,
        blocks: &mut Vec<Block>,
        resumed: usize,
    ) -> Result<usize, Unrendered> {
        use directives::Directive;

        let inside = emitting(blocks);
        match directive {
            Directive::Set { name, value } => {
                if inside {
                    // A binding may hold a sub-document of the payload, so it is charged the
                    // size of what it came to as well as the read that produced it: the
                    // bindings of one rendering are bounded by the same budget every other
                    // read is charged against, so one cannot be grown by copying it.
                    let bound = self.value_of(value, 0)?;
                    self.spend(weight(&bound))?;
                    self.bindings.insert(name.clone(), bound);
                }
            }
            // An override states a parameter of the request or the response the template is
            // building, so what is kept is the TEXT the expression comes to — the same text a
            // reference to that expression would render ([`Render::written`]), since a
            // parameter carries text and nothing else. The one member that is NOT a parameter
            // is the response's status, which is an integer ([`Overrides::status`]).
            Directive::Override(overriding) => {
                if inside {
                    let stated = self.value_of(&overriding.value, 0)?;
                    // The STATUS a response is sent with is an INTEGER, where every other
                    // parameter an override names carries text: a value of any other type
                    // states no status at all — a quoted literal that happens to spell a
                    // status number, and a number that is not integral, included — so the
                    // response is sent with the status its integration response declares, and
                    // the directive states nothing. Each member of the override object is
                    // stated on its own, so a status discarded here leaves every parameter the
                    // same template states untouched.
                    if overriding.target == directives::OverrideTarget::Status
                        && stated.as_i64().is_none()
                    {
                        return Ok(resumed);
                    }
                    let text = Self::written(&stated);
                    self.spend(text.len())?;
                    let side = if overriding.response {
                        &mut self.response
                    } else {
                        &mut self.request
                    };
                    side.state(&overriding.target, text);
                }
            }
            Directive::If(condition) => {
                if blocks.len() >= MAX_BRANCH_DEPTH {
                    return Err(Unrendered {
                        reason: format!(
                            "it nests conditional directives deeper than the \
                             {MAX_BRANCH_DEPTH} this emulator performs"
                        ),
                    });
                }
                let taken = inside && self.truth(condition, 0)?;
                blocks.push(Block::Branch(Branch {
                    emitting: taken,
                    taken,
                    inside,
                }));
            }
            Directive::ElseIf(condition) => {
                let Some(Block::Branch(open)) = blocks.last() else {
                    return Err(Unrendered {
                        reason: "it carries a #elseif that closes no #if".to_string(),
                    });
                };
                let (already, inside) = (open.taken, open.inside);
                let take = !already && inside && self.truth(condition, 0)?;
                if let Some(Block::Branch(open)) = blocks.last_mut() {
                    open.emitting = take;
                    open.taken = already || take;
                }
            }
            Directive::Else => {
                let Some(Block::Branch(open)) = blocks.last_mut() else {
                    return Err(Unrendered {
                        reason: "it carries a #else that closes no #if".to_string(),
                    });
                };
                open.emitting = open.inside && !open.taken;
                open.taken = true;
            }
            // A loop states a REPETITION of the piece of template up to its `#end`, once per
            // element of the collection it names: the collection is read once, here, and the
            // first pass's element is bound before its body is read. A loop over NO elements
            // renders nothing at all, so its body is stepped over exactly as the text of a
            // branch nothing takes is.
            Directive::ForEach { name, over } => {
                if blocks.len() >= MAX_BRANCH_DEPTH {
                    return Err(Unrendered {
                        reason: format!(
                            "it nests directives deeper than the {MAX_BRANCH_DEPTH} this \
                             emulator performs"
                        ),
                    });
                }
                let elements = match inside {
                    true => self.iterated(over)?,
                    false => Vec::new(),
                };
                let any = !elements.is_empty();
                self.loops.push(LoopFrame {
                    shadowed: [
                        self.bindings.get(name).cloned(),
                        self.bindings.get(FOREACH_VARIABLE).cloned(),
                        self.bindings.get(COUNT_VARIABLE).cloned(),
                    ],
                    name: name.clone(),
                    elements,
                    index: 0,
                    body: resumed,
                });
                blocks.push(Block::Loop { emitting: any });
                if any {
                    self.bound_pass()?;
                }
            }
            Directive::End => match blocks.last() {
                // The `#end` of a loop: the next element, if the collection has one, with
                // rendering resuming at the body it closes; otherwise the loop is done.
                Some(Block::Loop { .. }) => return self.next_pass(blocks, resumed),
                Some(Block::Branch(_)) => {
                    blocks.pop();
                }
                None => {
                    return Err(Unrendered {
                        reason: "it carries a #end that closes no #if or #foreach".to_string(),
                    })
                }
            },
            // A COMMENT says nothing about the call and renders nothing: rendering resumes
            // past it, inside a branch this call takes and outside one alike.
            Directive::Comment => {}
            // `#break` ends the innermost LOOP: the pass being rendered is the last one, and
            // the rest of its body renders nothing — so rendering goes on reading the text up
            // to the `#end` that closes the loop, emitting none of it, and that `#end` then
            // finds the collection exhausted and closes the loop. A `#break` outside a branch
            // this call takes states nothing, exactly as every other directive in unrendered
            // text does, and one outside a loop altogether ends nothing.
            Directive::Break => {
                if inside {
                    if let Some(frame) = self.loops.last_mut() {
                        let last = frame.index.saturating_add(1);
                        frame.elements.truncate(last);
                    }
                    for block in blocks.iter_mut().rev() {
                        if let Block::Loop { emitting } = block {
                            *emitting = false;
                            break;
                        }
                    }
                }
            }
            // `#stop` ends the RENDERING where it stands: nothing after it renders, and what
            // was built up to it is the body. The blocks it leaves open are closed by the end
            // of the template rather than reported as unclosed, because the template did not
            // run that far.
            Directive::Stop => {
                if inside {
                    self.stopped = true;
                }
            }
        }
        Ok(resumed)
    }

    /// The ELEMENTS a `#foreach` over `over` iterates.
    ///
    /// Velocity iterates a collection: a LIST is its elements in order, and a MAP is its
    /// values — which is what makes a template able to walk the items a backend answered
    /// (`$input.path('$.Items')`) and the members of one of them. A reference that names no
    /// collection at all is not iterable, so the loop makes no pass rather than one pass over
    /// the value itself, and a value the call does not carry is no collection either.
    ///
    /// [`MAX_FOREACH_PASSES`] is where the two kinds of collection part. A collection of the
    /// CALL longer than the passes one loop makes is iterated up to that element and no
    /// further: the loop STOPS at the bound, which is what a maximum number of iterations is,
    /// and the body it rendered up to there is the rendering. A literal RANGE is the one
    /// collection the language SPELLS rather than reads off the call, and one longer than that
    /// bound names a list of more elements than the service builds at all, so it leaves the
    /// template unrendered rather than rendering part of what it asked for.
    fn iterated(&mut self, over: &Expr) -> Result<Vec<::serde_json::Value>, Unrendered> {
        use ::serde_json::Value;
        use ::service_common::velocity_template::{range_elements, range_endpoints, range_length};

        if let Expr::Range(from, to) = over {
            let from = self.value_of(from, 0)?;
            let to = self.value_of(to, 0)?;
            // A range between ends that are not whole numbers is no collection, so it
            // iterates nothing — the same answer as a reference that names none.
            let Some((from, to)) = range_endpoints(&from, &to) else {
                return Ok(Vec::new());
            };
            // Bounded before the elements are built, so a range nothing could render is
            // refused rather than allocated.
            if range_length(from, to) > MAX_FOREACH_PASSES {
                return Err(Self::too_many_passes());
            }
            return Ok(range_elements(from, to));
        }
        let value = self.value_of(over, 0)?;
        let mut elements = match value {
            Value::Array(elements) => elements,
            Value::Object(members) => members.into_iter().map(|(_, value)| value).collect(),
            _ => Vec::new(),
        };
        // The bound is on ONE loop, so it is applied where that loop's collection is read
        // rather than against the whole rendering: the passes stop at it, and the elements
        // past it are not iterated.
        elements.truncate(MAX_FOREACH_PASSES);
        Ok(elements)
    }

    /// Bind the names one pass of the innermost loop renders under: its element, under the
    /// loop's own variable, and the position of the pass, under the two variables Velocity
    /// states it in ([`FOREACH_VARIABLE`], [`COUNT_VARIABLE`]).
    fn bound_pass(&mut self) -> Result<(), Unrendered> {
        let Some(frame) = self.loops.last() else {
            return Ok(());
        };
        let Some(element) = frame.elements.get(frame.index).cloned() else {
            return Ok(());
        };
        let (name, index, total) = (frame.name.clone(), frame.index, frame.elements.len());
        self.passes = self.passes.saturating_add(1);
        if self.passes > MAX_LOOP_PASSES {
            return Err(Self::too_many_passes());
        }
        // The element is charged the way a `#set` binding is: a pass holds a value of the
        // call, so the loop's own cost is bounded by the same budget every read is.
        self.spend(weight(&element))?;
        self.bindings.insert(name, element);
        let count = index.saturating_add(1);
        self.bindings.insert(
            FOREACH_VARIABLE.to_string(),
            ::serde_json::json!({
                "index": index,
                "count": count,
                "hasNext": count < total,
            }),
        );
        self.bindings
            .insert(COUNT_VARIABLE.to_string(), ::serde_json::json!(count));
        Ok(())
    }

    /// Close one pass of the innermost loop: either the next element, with rendering going
    /// back to the body the `#end` closes, or the end of the loop, with the names it bound
    /// restored and rendering going on past it.
    ///
    /// A further pass READS the body again, so the pass just finished is charged the body's own
    /// length against this rendering's budget: the whole scanning cost of a loop is then
    /// bounded by [`MAX_RENDER_WORK`], however short the text each pass renders is, which is
    /// what keeps a loop from multiplying the template's size by its element count.
    fn next_pass(
        &mut self,
        blocks: &mut Vec<Block>,
        resumed: usize,
    ) -> Result<usize, Unrendered> {
        let mut again = None;
        let mut scanned = 0usize;
        if let Some(frame) = self.loops.last_mut() {
            frame.index = frame.index.saturating_add(1);
            scanned = resumed.saturating_sub(frame.body);
            if frame.index < frame.elements.len() {
                again = Some(frame.body);
            }
        }
        if let Some(body) = again {
            self.spend(scanned)?;
            self.bound_pass()?;
            return Ok(body);
        }
        if let Some(frame) = self.loops.pop() {
            for (name, held) in [
                (frame.name.as_str(), &frame.shadowed[0]),
                (FOREACH_VARIABLE, &frame.shadowed[1]),
                (COUNT_VARIABLE, &frame.shadowed[2]),
            ] {
                match held {
                    Some(value) => self.bindings.insert(name.to_string(), value.clone()),
                    None => self.bindings.remove(name),
                };
            }
        }
        blocks.pop();
        Ok(resumed)
    }

    /// A rendering whose loops would make more passes than one request may cause.
    fn too_many_passes() -> Unrendered {
        Unrendered {
            reason: format!(
                "its loops iterate more than the {MAX_LOOP_PASSES} times this emulator renders \
                 one template for"
            ),
        }
    }

    /// Whether `condition` holds for this call.
    ///
    /// The truth of a value is the LANGUAGE's rule, so it is the tree's one reading of it
    /// (`::service_common::velocity_template::truthy`): a boolean decides by its own value and
    /// every other value by being there at all, an empty string and a zero among them.
    ///
    /// `depth` is how many expressions this evaluation is already inside
    /// ([`MAX_EXPRESSION_DEPTH`]): an expression nests as deeply as the stored template
    /// spells it, so the recursion over it is charged and refused rather than run as deep as
    /// that text.
    fn truth(&mut self, condition: &Expr, depth: usize) -> Result<bool, Unrendered> {
        let value = self.value_of(condition, depth)?;
        Ok(::service_common::velocity_template::truthy(Some(&value)))
    }

    /// The value one expression of a directive names.
    ///
    /// The operators are the language's own, and what each of them comes to is the shared
    /// reading of its value model; what this plane does not perform is arithmetic over the
    /// call's values and the list and map an expression may build, which name no value of a
    /// method request.
    fn value_of(
        &mut self,
        expression: &Expr,
        depth: usize,
    ) -> Result<::serde_json::Value, Unrendered> {
        use ::serde_json::Value;
        use ::service_common::velocity_template::{
            arithmetic, equal, ordering, truthy, Operator,
        };

        if depth > MAX_EXPRESSION_DEPTH {
            return Err(Unrendered {
                reason: format!(
                    "it carries an expression nested deeper than the {MAX_EXPRESSION_DEPTH} \
                     this emulator evaluates"
                ),
            });
        }
        let unperformed = || Unrendered {
            reason: "it carries an expression this emulator does not evaluate over the values \
                     of a call"
                .to_string(),
        };
        match expression {
            Expr::Literal(value) => Ok(value.clone()),
            // "double quotes […] will render references": the interpolated form is rendered
            // as a template of its own, so its value is the text it renders to — charged
            // against the same budget as every other read.
            Expr::Interpolated(nodes) => {
                let text = self.interpolated(nodes)?;
                self.spend(text.len())?;
                Ok(Value::String(text))
            }
            Expr::Reference(reference) => {
                let reference = named(reference).ok_or_else(unperformed)?;
                self.evaluated(&reference)
            }
            Expr::Not(inner) => Ok(Value::Bool(!self.truth(inner, depth + 1)?)),
            // The ARITHMETIC of the language, over the numbers a call carries: a template folds
            // a count, a sum or an index out of the values it read, which is what a `#set` inside
            // a loop states. What each operator comes to is the shared reading of the language's
            // value model (`::service_common::velocity_template::arithmetic`), so one rule holds
            // wherever this tree renders the language; a pair of values that reading reports as
            // no arithmetic at all leaves the template unrendered rather than rendering a guess.
            Expr::Negate(inner) => {
                let value = self.value_of(inner, depth + 1)?;
                arithmetic('-', &Value::from(0), &value).map_err(|_| unperformed())
            }
            Expr::Binary(operator, left, right) => match operator {
                Operator::And => Ok(Value::Bool(
                    self.truth(left, depth + 1)? && self.truth(right, depth + 1)?,
                )),
                Operator::Or => Ok(Value::Bool(
                    self.truth(left, depth + 1)? || self.truth(right, depth + 1)?,
                )),
                Operator::Equal | Operator::NotEqual => {
                    let left = self.value_of(left, depth + 1)?;
                    let right = self.value_of(right, depth + 1)?;
                    let same = equal(Some(&left), Some(&right));
                    Ok(Value::Bool(if *operator == Operator::Equal {
                        same
                    } else {
                        !same
                    }))
                }
                Operator::Less
                | Operator::LessOrEqual
                | Operator::Greater
                | Operator::GreaterOrEqual => {
                    let left = self.value_of(left, depth + 1)?;
                    let right = self.value_of(right, depth + 1)?;
                    // Two values the language cannot order decide nothing, so the comparison
                    // is false rather than the template being refused: that is what a
                    // condition over a member the call does not carry asks.
                    let Ok(order) = ordering(Some(&left), Some(&right)) else {
                        return Ok(Value::Bool(false));
                    };
                    use ::std::cmp::Ordering;
                    Ok(Value::Bool(match operator {
                        Operator::Less => order == Ordering::Less,
                        Operator::LessOrEqual => order != Ordering::Greater,
                        Operator::Greater => order == Ordering::Greater,
                        _ => order != Ordering::Less,
                    }))
                }
                Operator::Add
                | Operator::Subtract
                | Operator::Multiply
                | Operator::Divide
                | Operator::Remainder => {
                    let left = self.value_of(left, depth + 1)?;
                    let right = self.value_of(right, depth + 1)?;
                    let sign = match operator {
                        Operator::Add => '+',
                        Operator::Subtract => '-',
                        Operator::Multiply => '*',
                        Operator::Divide => '/',
                        _ => '%',
                    };
                    let computed = arithmetic(sign, &left, &right).map_err(|_| unperformed())?;
                    self.spend(weight(&computed))?;
                    Ok(computed)
                }
            },
            // The COLLECTIONS the language spells rather than reads off the call: a list, a
            // range — the list of every whole number between its ends — and a map, each built
            // from the values its elements come to, and each charged against this rendering's
            // budget the way a binding is.
            Expr::List(items) => {
                let mut elements = Vec::with_capacity(items.len());
                for item in items {
                    let value = self.value_of(item, depth + 1)?;
                    self.spend(weight(&value))?;
                    elements.push(value);
                }
                Ok(Value::Array(elements))
            }
            Expr::Range(from, to) => {
                use ::service_common::velocity_template::{
                    range_elements, range_endpoints, range_length,
                };

                let from = self.value_of(from, depth + 1)?;
                let to = self.value_of(to, depth + 1)?;
                // Ends that are not whole numbers name no list at all, which is the answer the
                // language's own range operator gives for them.
                let Some((from, to)) = range_endpoints(&from, &to) else {
                    let _ = truthy(None);
                    return Ok(Value::Array(Vec::new()));
                };
                if range_length(from, to) > MAX_FOREACH_PASSES {
                    return Err(Self::too_many_passes());
                }
                let elements = range_elements(from, to);
                self.spend(elements.len())?;
                Ok(Value::Array(elements))
            }
            Expr::Map(entries) => {
                let mut members = ::serde_json::Map::with_capacity(entries.len());
                for (key, value) in entries {
                    let key = self.value_of(key, depth + 1)?;
                    let value = self.value_of(value, depth + 1)?;
                    self.spend(weight(&value))?;
                    members.insert(::service_common::velocity_template::rendered(&key), value);
                }
                Ok(Value::Object(members))
            }
        }
    }

    /// The text an interpolated literal renders to: the references inside it resolved
    /// against this same call, and everything else as written.
    ///
    /// The literal was parsed as a template of its own, so what it carries are the same
    /// nodes; a directive inside one is not performed — it is a statement about the call in a
    /// place that states a value.
    fn interpolated(
        &mut self,
        nodes: &[::service_common::velocity_template::Node],
    ) -> Result<String, Unrendered> {
        use ::service_common::velocity_template::Node;

        let mut rendered = String::new();
        for node in nodes {
            match node {
                Node::Text(text) => rendered.push_str(text),
                Node::Write { reference, .. } => {
                    let reference = named(reference).ok_or_else(|| Unrendered {
                        reason: "it carries a reference this emulator does not read".to_string(),
                    })?;
                    rendered.push_str(&self.resolved(&reference)?);
                }
                _ => {
                    return Err(Unrendered {
                        reason: "it carries a directive inside a value, which this emulator \
                                 does not perform"
                            .to_string(),
                    })
                }
            }
            if rendered.len() > MAX_RENDERED_BYTES {
                return Err(Unrendered {
                    reason: format!(
                        "it renders to more than the {MAX_RENDERED_BYTES} bytes this emulator \
                         renders"
                    ),
                });
            }
        }
        Ok(rendered)
    }

    /// Charge `cost` bytes of reading to this rendering, or refuse it for having done all
    /// the work one request may cause.
    fn spend(&mut self, cost: usize) -> Result<(), Unrendered> {
        match self.work.checked_sub(cost) {
            Some(left) => {
                self.work = left;
                Ok(())
            }
            None => Err(Unrendered {
                reason: format!(
                    "rendering it reads more than the {MAX_RENDER_WORK} bytes one request \
                     may cause this emulator to read"
                ),
            }),
        }
    }

    /// The payload as the JSON document a `$input.json`/`$input.path` query is applied to,
    /// read on the first reference that needs it and kept for the rest of this rendering;
    /// `None` when there is no payload to read or it is no document at all.
    ///
    /// The payload is read as the document ITS OWN BYTES carry, which is the whole point of
    /// `$input.path` — "takes a JSONPath expression string (x) and returns a JSON object
    /// representation of the result". A JSON payload is that document already; an XML one —
    /// what every AWS QUERY and REST-XML service answers, so what an `AWS` integration to one
    /// of them hands its response template — carries the same object model in its elements,
    /// and is read by the tree's ONE reading of an XML document
    /// ([`::service_common::xml_document::rooted_document`]): a nested element is a member of
    /// its parent, repeated siblings are a list, a text-only element is its text, and the
    /// result is named both through the root element and as the document's own members.
    fn document(&mut self) -> Result<Option<&::serde_json::Value>, Unrendered> {
        if self.document.is_none() {
            let read = match self.inputs.payload.as_deref() {
                Some(payload) => {
                    // The parse looks through the whole payload, so it is charged for it
                    // once — and the queries below are charged again per query, which is
                    // what bounds the product this module could otherwise cost.
                    self.spend(payload.len())?;
                    ::serde_json::from_slice::<::serde_json::Value>(payload)
                        .ok()
                        .or_else(|| ::service_common::xml_document::rooted_document(payload))
                }
                None => None,
            };
            self.document = Some(read);
        }
        Ok(self.document.as_ref().and_then(Option::as_ref))
    }
}

/// How deeply a reference's method arguments may nest before this module stops reading it.
///
/// An argument of a documented method is a quoted literal or one other reference
/// (`$util.urlEncode($input.params('x'))`), so two levels is already past every documented
/// form. The bound is what keeps the reading of a stored template — caller-sized data —
/// from recursing as deeply as that text nests.
const MAX_REFERENCE_DEPTH: usize = 8;

/// How much of a reference is quoted in the reason when nothing resolves it, so one
/// unreadable reference cannot copy a whole template into a log.
const SPELLED_GLYPHS: usize = 64;

/// Whether the `$` at `at` opens a REFERENCE: `$`, optionally `!`, optionally `{`, then a
/// name the language admits.
fn opens_reference(glyphs: &[char], at: usize) -> bool {
    let mut index = at + 1;
    if glyphs.get(index) == Some(&'!') {
        index += 1;
    }
    if glyphs.get(index) == Some(&'{') {
        index += 1;
    }
    glyphs
        .get(index)
        .is_some_and(|first| first.is_ascii_alphabetic() || *first == '_')
}

/// The reference at `at` as the template spells it, clipped to [`SPELLED_GLYPHS`].
fn spelled(glyphs: &[char], at: usize) -> String {
    glyphs
        .iter()
        .skip(at)
        .take(SPELLED_GLYPHS)
        .collect::<String>()
}

/// One reference of a template: the variable it names, the members and methods it reaches
/// through it, and the text the template wrote it as.
#[derive(Debug)]
struct Reference {
    /// The variable the reference opens with (`input`, `context`, `stageVariables`, …).
    variable: String,
    /// What it reaches through that variable, in order.
    steps: Vec<Step>,
    /// The reference exactly as the template wrote it, so a reference nothing resolves is
    /// reported as the developer spelled it.
    source: String,
}

/// One step of a reference: a member of what came before it, or a method called on it.
#[derive(Debug)]
enum Step {
    /// `.name`
    Member(String),
    /// `.name(argument, …)`
    Call(String, Vec<Argument>),
}

/// One argument of a called method: a literal the language spells (a quoted string, a number,
/// a boolean), or another reference.
#[derive(Debug)]
enum Argument {
    Literal(::serde_json::Value),
    Reference(Reference),
}

/// The TEXT a literal argument stands for, which is what the variable surface's methods take:
/// a string as itself, and a number or a boolean as the language spells it.
fn literal_text(value: &::serde_json::Value) -> String {
    match value {
        ::serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The reference the template writes at `at` (the index of its `$`) and the index just
/// past it, or `None` when the text there is not a reference this module reads — which its
/// caller answers as a template it does not render.
///
/// Both spellings of the language are read: the bare `$name.member` and the braced
/// `${name.member}`, each optionally QUIET (`$!name`) — a quiet reference renders the empty
/// string where a plain one renders its own text, and since this module resolves a value or
/// refuses the whole template, the two forms resolve identically here.
///
/// `depth` is how many method arguments this reading is already inside
/// ([`MAX_REFERENCE_DEPTH`]).
fn reference_at(glyphs: &[char], at: usize, depth: usize) -> Option<(Reference, usize)> {
    if depth > MAX_REFERENCE_DEPTH {
        return None;
    }
    let mut index = at + 1;
    if glyphs.get(index) == Some(&'!') {
        index += 1;
    }
    let braced = glyphs.get(index) == Some(&'{');
    if braced {
        index += 1;
    }
    let (variable, next) = identifier_at(glyphs, index)?;
    index = next;
    let mut steps = Vec::new();
    loop {
        if glyphs.get(index) == Some(&'.') {
            let Some((name, after_name)) = identifier_at(glyphs, index + 1) else {
                break;
            };
            if glyphs.get(after_name) == Some(&'(') {
                let (arguments, after_call) = arguments_at(glyphs, after_name + 1, depth + 1)?;
                steps.push(Step::Call(name, arguments));
                index = after_call;
            } else {
                steps.push(Step::Member(name));
                index = after_name;
            }
            continue;
        }
        // The BRACKETED spelling of a member, which is how a key that is not a bare name is
        // reached: `$context.authorizer.claims['cognito:username']` — a Cognito authorizer
        // publishes namespaced claims, whose `:` no identifier admits, so the bracketed form
        // is the only way a template can read one — and `$items[0]`, the POSITION of an
        // element of a list, which is how a template reads one element of a collection it
        // reached.
        if glyphs.get(index) == Some(&'[') {
            let subscript = quoted_key_at(glyphs, index + 1)
                .or_else(|| subscript_position_at(glyphs, index + 1));
            let Some((key, after_key)) = subscript else {
                break;
            };
            if glyphs.get(after_key) != Some(&']') {
                break;
            }
            steps.push(Step::Member(key));
            index = after_key + 1;
            continue;
        }
        break;
    }
    if braced {
        if glyphs.get(index) != Some(&'}') {
            // An unterminated `${…` is a reference this module cannot read.
            return None;
        }
        index += 1;
    }
    let source: String = glyphs.get(at..index)?.iter().collect();
    Some((
        Reference {
            variable,
            steps,
            source,
        },
        index,
    ))
}

/// The `$context` members whose value is a MAP API Gateway fills for the call rather than a
/// fixed set of members.
///
/// `$context.authorizer` is the map an authorizer returned as the context of its decision —
/// its `claims` for a user-pool authorizer, whatever a custom one chose — and
/// `$context.identity` is what the endpoint derived about WHO called: its address and user
/// agent, and the principal an `AWS_IAM` method's authentication named. API Gateway binds both
/// for every call, so a key one of them does not carry is an absent value and a reference to
/// one renders as nothing (see the lookup in [`Render::evaluated_steps`]).
const CONTEXT_MAP_MEMBERS: [&str; 2] = ["authorizer", "identity"];

/// The MAP the `$context` member path `path` names: every entry of `context` UNDER it, keyed
/// by the rest of its own member path — or `None` when the context carries no entry under it.
///
/// The call's context is held as one flat map keyed by the member PATH each value is read
/// through (`authorizer.principalId`, `identity.sourceIp`,
/// `authorizer.claims.cognito:username`), because that is how a reference names one. A
/// reference may also name the map itself, though — a template that reads several entries of
/// one binds it once (`#set($auth = $context.authorizer)`) and then reads `$auth.<key>` — so
/// the path has to resolve to a VALUE a walk can step into, which is the map of what lies
/// under it. The remaining segments of each key are the member path WITHIN that map, so a map
/// of maps (a user pool's `claims`) is rebuilt as the nested map it is read as.
///
/// An entry whose own path a deeper entry also spells is left as it stands: the value a path
/// names exactly is what that path resolves to, and this is only the reading of what is under
/// it.
fn context_map(
    context: &BTreeMap<String, String>,
    path: &str,
) -> Option<::serde_json::Value> {
    let prefix = format!("{path}.");
    let mut map = ::serde_json::Map::new();
    for (key, value) in context {
        let Some(rest) = key.strip_prefix(&prefix) else {
            continue;
        };
        let mut held = &mut map;
        let mut segments = rest.split('.').peekable();
        while let Some(segment) = segments.next() {
            if segments.peek().is_none() {
                held.insert(
                    segment.to_string(),
                    ::serde_json::Value::String(value.clone()),
                );
                break;
            }
            let under = held
                .entry(segment.to_string())
                .or_insert_with(|| ::serde_json::Value::Object(::serde_json::Map::new()));
            match under {
                ::serde_json::Value::Object(under) => held = under,
                // A value this path already names exactly stands: the deeper entry is not
                // written over it.
                _ => break,
            }
        }
    }
    (!map.is_empty()).then_some(::serde_json::Value::Object(map))
}

/// The identifier at `at` and the index just past it: a letter or `_`, then letters,
/// digits, `_` and `-`, which is what the language admits in a name.
fn identifier_at(glyphs: &[char], at: usize) -> Option<(String, usize)> {
    let first = glyphs.get(at)?;
    if !first.is_ascii_alphabetic() && *first != '_' {
        return None;
    }
    let mut index = at;
    let mut name = String::new();
    while let Some(glyph) = glyphs.get(index) {
        if glyph.is_ascii_alphanumeric() || *glyph == '_' || *glyph == '-' {
            name.push(*glyph);
            index += 1;
        } else {
            break;
        }
    }
    Some((name, index))
}

/// The quoted key at `at` and the index just past its closing quote: the subscript of a
/// bracketed member access (`['cognito:username']`, `["cognito:username"]`).
///
/// Either quote, as the language admits both, and the key is taken verbatim — a member name is
/// whatever the value it names is keyed by, which for a token's claim is the claim's own name.
/// `None` for a subscript that is not a quoted string, which leaves the text unread rather
/// than guessed at.
fn quoted_key_at(glyphs: &[char], at: usize) -> Option<(String, usize)> {
    let quote = *glyphs.get(at)?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let mut index = at + 1;
    let mut key = String::new();
    loop {
        let glyph = *glyphs.get(index)?;
        index += 1;
        if glyph == quote {
            break;
        }
        key.push(glyph);
    }
    (!key.is_empty()).then_some((key, index))
}

/// The POSITION a bracketed subscript names at `at` and the index just past it: a run of
/// digits, which is the only subscript that is not a quoted key ([`quoted_key_at`]).
///
/// Answered as the TEXT of the position, so one walk reads both subscripts: a position names
/// the element of a list at it the way a key names the member of a map
/// ([`Render::selected`]). `None` for a subscript that is neither, which leaves the text
/// unread rather than guessed at.
fn subscript_position_at(glyphs: &[char], at: usize) -> Option<(String, usize)> {
    let mut index = at;
    let mut digits = String::new();
    while let Some(digit) = glyphs.get(index).filter(|glyph| glyph.is_ascii_digit()) {
        digits.push(*digit);
        index += 1;
    }
    (!digits.is_empty()).then_some((digits, index))
}

/// The arguments of a method call opened at `at` (just past its `(`), and the index just
/// past the closing `)`.
///
/// Each argument is a literal the language spells — a quoted string, a number, a boolean — or
/// another reference. Those are the forms a mapping template's methods are called with: a
/// variable's own method takes a name or a path as text, and a method of the VALUE a
/// reference reached may take a position as well. Anything else leaves the whole text
/// unread, so a template this module cannot take apart is never rendered from a partial
/// reading of it. `depth` bounds how far a nested argument is followed
/// ([`MAX_REFERENCE_DEPTH`]).
fn arguments_at(glyphs: &[char], at: usize, depth: usize) -> Option<(Vec<Argument>, usize)> {
    if depth > MAX_REFERENCE_DEPTH {
        return None;
    }
    let mut index = at;
    let mut arguments = Vec::new();
    loop {
        while glyphs.get(index).is_some_and(|glyph| glyph.is_whitespace()) {
            index += 1;
        }
        match glyphs.get(index)? {
            ')' => return Some((arguments, index + 1)),
            ',' => index += 1,
            '\'' | '"' => {
                let quote = *glyphs.get(index)?;
                index += 1;
                let mut literal = String::new();
                loop {
                    let glyph = *glyphs.get(index)?;
                    index += 1;
                    if glyph == quote {
                        break;
                    }
                    literal.push(glyph);
                }
                arguments.push(Argument::Literal(::serde_json::Value::String(literal)));
            }
            '$' => {
                let (reference, next) = reference_at(glyphs, index, depth + 1)?;
                arguments.push(Argument::Reference(reference));
                index = next;
            }
            // An UNQUOTED argument, which the language spells a number and a boolean as — what
            // a method taking a POSITION is called with (`substring(1, 3)`, `charAt(0)`). The
            // run of glyphs is read by the one reader of those two forms, the JSON reader,
            // whose number and boolean grammar is the language's, so a run that is neither (a
            // bare name, say) leaves the whole reference unread, exactly as it did before
            // either form was read at all.
            _ => {
                let (spelled, next) = unquoted_at(glyphs, index)?;
                arguments.push(Argument::Literal(spelled));
                index = next;
            }
        }
    }
}

/// The UNQUOTED literal at `at` and the index just past it: the run of glyphs up to the next
/// separator, read as a number or a boolean, or `None` for a run that is neither.
fn unquoted_at(glyphs: &[char], at: usize) -> Option<(::serde_json::Value, usize)> {
    let mut index = at;
    let mut spelled = String::new();
    while let Some(glyph) = glyphs.get(index) {
        if *glyph == ')' || *glyph == ',' || glyph.is_whitespace() {
            break;
        }
        spelled.push(*glyph);
        index += 1;
    }
    let read = ::serde_json::from_str::<::serde_json::Value>(&spelled).ok()?;
    matches!(
        read,
        ::serde_json::Value::Number(_) | ::serde_json::Value::Bool(_)
    )
    .then_some((read, index))
}

impl Render<'_> {
    /// The TEXT `reference` renders to, or the reason this emulator renders none.
    ///
    /// A value renders as the text the language writes it as ([`Render::written`]): a string as
    /// itself, a number or a boolean as it spells, a value the call does not have as nothing,
    /// and a collection as that collection's own text.
    fn resolved(&mut self, reference: &Reference) -> Result<String, Unrendered> {
        let value = self.evaluated(reference)?;
        Ok(Self::written(&value))
    }

    /// The TEXT a value renders as.
    ///
    /// A value renders as the text the LANGUAGE writes it as, which for the values a call
    /// carries is the Java object each one is: a string as itself, a number or a boolean as it
    /// spells, a value the call does not have as nothing, and a COLLECTION as that collection's
    /// own text — a list as its elements between brackets and a map as its entries between
    /// braces ([`collection_text`]), which is what `java.util.List` and `java.util.Map` write
    /// themselves as and so what a template that names one renders.
    fn written(value: &::serde_json::Value) -> String {
        collection_text(value, 0)
    }

    /// The VALUE `reference` names, or the reference itself when this emulator resolves
    /// none.
    ///
    /// A reference may CALL a method on the value it has reached — `$input.path('$.x').length()`,
    /// `$name.toUpperCase()` — because the values a mapping template reads are Java objects and
    /// such a call is a method of the TYPE the selected value has, not of the variable the
    /// reference opened with. So the steps are split: the leading ones name a value of this call
    /// ([`Self::evaluated_steps`]) and the trailing calls this plane answers on a value are
    /// applied to it in order ([`value_methods`]). A reference carrying a call neither the
    /// variable surface nor that policy answers stays unresolved, exactly as before.
    fn evaluated(&mut self, reference: &Reference) -> Result<::serde_json::Value, Unrendered> {
        let (steps, calls) = value_methods::split(&reference.steps);
        let mut value = self.evaluated_steps(&reference.variable, steps, &reference.source)?;
        for (method, arguments) in calls {
            // The arguments the call was written with, each resolved against this same call, as
            // every other method's argument is.
            let arguments = self.argument_values(arguments)?;
            value = value_methods::called(&value, method, &arguments, self.work).ok_or_else(
                || Unrendered {
                    reason: format!(
                        "it names {}, and {method} is no method this emulator evaluates over \
                         the value it reached",
                        reference.source
                    ),
                },
            )?;
            self.spend(weight(&value))?;
        }
        Ok(value)
    }

    /// The VALUE the variable `variable` and the steps `steps` name, or the reason this
    /// emulator resolves none. `source` is the reference as the template wrote it, for the
    /// reason a caller reports.
    ///
    /// Every variable below is one API Gateway documents a mapping template against, or one
    /// this template's own `#set` bound; every method is one that variable documents. A
    /// reference outside that set is answered as unresolved rather than rendered as
    /// something close to it.
    fn evaluated_steps(
        &mut self,
        variable: &str,
        steps: &[Step],
        source: &str,
    ) -> Result<::serde_json::Value, Unrendered> {
        let text = ::serde_json::Value::String;
        let unresolved = || Unrendered {
            reason: format!(
                "it names {source}, which this emulator resolves no value of this call for"
            ),
        };
        match variable {
            // "$input" — "represents the method request payload and parameters to be
            // processed by the mapping template".
            "input" => match steps {
                // `$input.body` — "returns the raw request payload as a string".
                [Step::Member(member)] if member == "body" => {
                    let bytes = self
                        .inputs
                        .payload
                        .as_deref()
                        .map(<[u8]>::len)
                        .ok_or_else(unresolved)?;
                    self.spend(bytes)?;
                    let payload = self.inputs.payload.as_deref().unwrap_or_default();
                    // As TEXT, which is what the reference stands for: a payload that is
                    // not text is left unresolved rather than written out with its
                    // undecodable bytes replaced, which would put a body in the response
                    // that the caller never sent.
                    ::std::str::from_utf8(payload)
                        .map(|payload| text(payload.to_string()))
                        .map_err(|_| Unrendered {
                            reason: format!(
                                "it names {source}, and this call's payload is not text"
                            ),
                        })
                }
                // `$input.json(x)` — "evaluates a JSONPath expression and returns the
                // results as a JSON string": the selected node written as JSON.
                [Step::Call(method, arguments)] if method == "json" => {
                    let path = self.one_argument(arguments)?.ok_or_else(unresolved)?;
                    match self.queried(&path)?.ok_or_else(unresolved)? {
                        Some(node) => Ok(text(node.to_string())),
                        // A path that selects NOTHING has no node to write the JSON text of,
                        // and what API Gateway's own expression comes to for one is the EMPTY
                        // value: this answers a JSON STRING, so that is the JSON text of the
                        // empty string (`""`) — a well-formed JSON value, which keeps the
                        // document a template builds around the expression readable as JSON,
                        // and an empty one, so a member a template fills from an optional path
                        // reaches the client as text rather than as a null of a type its
                        // consumer cannot do string work on.
                        None => Ok(text(
                            ::serde_json::Value::String(String::new()).to_string(),
                        )),
                    }
                }
                // `$input.path(x)` — "takes a JSONPath expression string and returns a
                // JSON object representation of the result": the selected node itself,
                // which a `#set` binds whole and a reference renders when it is a value
                // the language writes as text ([`Render::resolved`]).
                [Step::Call(method, arguments)] if method == "path" => {
                    let path = self.one_argument(arguments)?.ok_or_else(unresolved)?;
                    Ok(self
                        .queried(&path)?
                        .ok_or_else(unresolved)?
                        .unwrap_or(::serde_json::Value::Null))
                }
                // `$input.params(x)` — "returns the method request parameter value from the
                // path, query string, or header (in that order) given a parameter name".
                [Step::Call(method, arguments)] if method == "params" && !arguments.is_empty() => {
                    let name = self.one_argument(arguments)?.ok_or_else(unresolved)?;
                    Ok(text(parameter(self.inputs, &name).unwrap_or_default()))
                }
                // `$input.params()` — "returns a map of all request parameters": the
                // parameters of THIS call keyed by where each came from, which is the value
                // every documented use of this form reads through — a source and a name
                // (`$input.params().path.get('id')`), or the whole map bound by a `#set` and
                // read the same way. So the steps after it are the keys of that map, read
                // the way a reference reads the keys of every other map of the call.
                [Step::Call(method, arguments), read @ ..]
                    if method == "params" && arguments.is_empty() =>
                {
                    // The keys are read first: an argument of a `get` is itself resolved
                    // against this call, which the lookup below holds no borrow for.
                    let mut keys = Vec::with_capacity(read.len());
                    for step in read {
                        match step {
                            Step::Member(name) => keys.push(name.clone()),
                            Step::Call(method, arguments) if method == "get" => {
                                keys.push(self.one_argument(arguments)?.ok_or_else(unresolved)?);
                            }
                            Step::Call(_, _) => return Err(unresolved()),
                        }
                    }
                    let value = parameters_at(self.inputs, &keys).ok_or_else(unresolved)?;
                    self.spend(weight(&value))?;
                    Ok(value)
                }
                _ => Err(unresolved()),
            },
            // "$method.request.<location>.<name>" — one parameter of the METHOD REQUEST, named
            // by the mapping expression that names it everywhere else in this api's records:
            // `method.request.path.<name>`, `method.request.querystring.<name>`,
            // `method.request.header.<name>` and the multi-value spelling beside them, which
            // is what a method's `requestParameters` and an integration's own mappings are
            // written in. It is the same value `$input.params` resolves, read through the
            // other name for it ([`parameters_at`]), so one spelling names one value whether a
            // mapping or a template reads it — and the multi-value spelling is how a template
            // reads EVERY occurrence of a repeated parameter ([`MULTI_VALUE_QUERY_SOURCE`]).
            "method" => {
                let mut named = Vec::with_capacity(steps.len());
                for step in steps {
                    match step {
                        Step::Member(name) => named.push(name.clone()),
                        Step::Call(method, arguments) if method == "get" => {
                            named.push(self.one_argument(arguments)?.ok_or_else(unresolved)?);
                        }
                        Step::Call(_, _) => return Err(unresolved()),
                    }
                }
                let Some((request, read)) = named.split_first() else {
                    return Err(unresolved());
                };
                if request != METHOD_REQUEST_MEMBER || read.is_empty() {
                    return Err(unresolved());
                }
                let value = parameters_at(self.inputs, read).ok_or_else(unresolved)?;
                self.spend(weight(&value))?;
                Ok(value)
            }
            // "$stageVariables" — the stage's own map; `.<name>` and `.get('<name>')` name
            // the same entry. A name the stage defines no value for resolves to nothing at
            // all, which is how the rest of this data plane reads a reference to one.
            "stageVariables" => {
                let name = match steps {
                    [Step::Member(name)] => name.clone(),
                    [Step::Call(method, arguments)] if method == "get" => {
                        self.one_argument(arguments)?.ok_or_else(unresolved)?
                    }
                    _ => return Err(unresolved()),
                };
                self.inputs
                    .stage_variables
                    .get(&name)
                    .cloned()
                    .map(text)
                    .ok_or_else(unresolved)
            }
            // "$context" — "contains the contextual information of your request". Only the
            // members this call has a value for resolve, with the one exception the
            // `authorizer` map below states.
            "context" => {
                let mut named = Vec::with_capacity(steps.len());
                for step in steps {
                    match step {
                        Step::Member(name) => named.push(name.clone()),
                        // `get('name')` is the method a MAP of the context is read by, which
                        // is the other spelling of the bracketed member access above — the
                        // same member, named by its key.
                        Step::Call(method, arguments) if method == "get" => {
                            match self.one_argument(arguments)? {
                                Some(key) => named.push(key),
                                None => return Err(unresolved()),
                            }
                        }
                        Step::Call(_, _) => return Err(unresolved()),
                    }
                }
                let path = named.join(".");
                if let Some(value) = self.inputs.context.get(&path) {
                    return Ok(text(value.clone()));
                }
                // A member path that names no value of its own may still name a MAP of the
                // call: `$context.authorizer` is the map an authorizer published, and
                // `$context.identity` what the endpoint derived about who called. A map is a
                // VALUE of this call like any other, so a reference may name it and a `#set`
                // may bind it — which is what a template that reads several of one map's
                // entries does (`#set($auth = $context.authorizer)` and then `$auth.<key>`),
                // and the entries are then read off the binding exactly as they are read off
                // the path ([`context_map`]).
                if let Some(map) = context_map(&self.inputs.context, &path) {
                    self.spend(weight(&map))?;
                    return Ok(map);
                }
                // Those same two members are not a fixed set of members but a MAP API
                // Gateway fills for the call: `authorizer`, the map an authorizer
                // returned as the context of its decision — its `claims` for a
                // user-pool authorizer, whatever a custom one put there — and
                // `identity`, what the endpoint derived about WHO called (its address
                // and user agent, and the principal an `AWS_IAM` method's
                // authentication named). API Gateway binds both for every call, so a
                // key one of them does not carry is an ABSENT VALUE rather than a
                // reference naming something outside the language: it renders as
                // nothing, the way a lookup in every other map of the call does
                // (`$input.params` of a parameter the request did not send). That is
                // what lets a template read the caller's identity on a method that
                // authenticated nobody, and branch on an authorizer value another
                // caller's authorizer published.
                named
                    .first()
                    .is_some_and(|first| CONTEXT_MAP_MEMBERS.contains(&first.as_str()))
                    .then(String::new)
                    .map(text)
                    .ok_or_else(unresolved)
            }
            // "$util" — "contains utility functions", each documented with the conversion
            // it performs. The conversions whose output a published standard STATES exactly
            // are performed — the two form-encoding conversions and the two base64
            // conversions by the maintained coders for those formats, the JavaScript
            // string escape by the rule that language's own grammar gives
            // ([`escaped_as_javascript`]), and the JSON parse by the maintained reader of
            // that format; a `$util` method outside that set (`validateProperty`) stays
            // unresolved, for the reason the module docs give.
            //
            // What a conversion answers is a VALUE, so the steps written AFTER the call read
            // through it the way they read through a `#set` binding ([`Render::selected`]) —
            // which is what makes `$util.parseJson(…)` navigable, the whole point of parsing
            // a document a header or the payload carries.
            "util" => match steps {
                [Step::Call(method, arguments), read @ ..] => {
                    let argument = self.one_argument(arguments)?.ok_or_else(unresolved)?;
                    self.spend(argument.len())?;
                    let value = match method.as_str() {
                        // "$util.urlEncode(String) — Converts a string into
                        // 'application/x-www-form-urlencoded' format."
                        "urlEncode" => text(
                            ::form_urlencoded::byte_serialize(argument.as_bytes())
                                .collect::<String>(),
                        ),
                        // "$util.urlDecode(String) — Decodes an
                        // 'application/x-www-form-urlencoded' string back into its
                        // original form." The decoder is the framework's one QUERY decoder,
                        // which resolves every escape and folds `+` to a space as that
                        // format's rule is.
                        "urlDecode" => text(::smithy_server_runtime::percent_decode(&argument)),
                        // "$util.escapeJavaScript() — Escapes the characters in a string
                        // using JavaScript string rules", which is what lets a template put
                        // a caller's own text inside a quoted string of the document it
                        // renders.
                        "escapeJavaScript" => text(escaped_as_javascript(&argument)),
                        // "$util.base64Encode(data) — Encodes the data into a base64-encoded
                        // string", by the maintained coder for the format, over the standard
                        // alphabet and padding RFC 4648 states — which is the encoding every
                        // AWS api carrying a blob in a JSON document reads.
                        "base64Encode" => text(::base64::Engine::encode(
                            &::base64::engine::general_purpose::STANDARD,
                            argument.as_bytes(),
                        )),
                        // "$util.base64Decode(data) — Decodes the data from a base64-encoded
                        // string", by the maintained coder for the format, over the alphabet
                        // and padding RFC 4648 states ([`base64_decoded`] states what becomes
                        // of text that is not that encoding).
                        "base64Decode" => text(base64_decoded(&argument)),
                        // "$util.parseJson() — Takes 'stringified' JSON and returns an object
                        // representation of the result", read by the maintained reader of that
                        // format: the members of what it parsed are then reached through the
                        // steps after the call, the way the members of every other object of
                        // the call are. Text that is no JSON document at all parses to nothing
                        // this module can render, so such a reference stays unresolved rather
                        // than rendering a guess.
                        "parseJson" => ::serde_json::from_str::<::serde_json::Value>(&argument)
                            .ok()
                            .ok_or_else(unresolved)?,
                        _ => return Err(unresolved()),
                    };
                    self.spend(weight(&value))?;
                    self.selected(value, read)
                }
                _ => Err(unresolved()),
            },
            // A name this template's own `#set` bound, whose members the references after it
            // read: the value is this call's, read once when it was bound, so what a
            // reference to it names is a lookup like every other one.
            //
            // The lookup COPIES only the node it selects, not the document it selects from,
            // and is charged that much against this rendering's budget: a reference to a
            // member of a bound payload costs the member, so a template carrying many of
            // them costs what it renders rather than the product of the payload's size and
            // how many times it names one.
            //
            // A member the bound value does not carry is an ABSENT VALUE, as it is in every
            // other map of the call ([`CONTEXT_MAP_MEMBERS`]): it renders as nothing, and
            // reading further through it goes on naming nothing.
            bound if self.bindings.contains_key(bound) => {
                // The keys are read FIRST, because resolving an argument of a `get` renders
                // against this same call — and then the walk is made over the binding where it
                // is HELD, so only the node it reaches is copied and charged. Copying the whole
                // binding first would be the product this module exists not to pay: a template
                // may name a bound payload once per loop pass.
                let keys = self.walked_keys(steps)?;
                let reached = reached_through(self.bindings.get(bound), &keys)
                    .cloned()
                    .unwrap_or(::serde_json::Value::Null);
                self.spend(weight(&reached))?;
                Ok(reached)
            }
            _ => Err(unresolved()),
        }
    }

    /// The KEYS the steps `steps` walk, in the order they are written: a member named any way
    /// the language names one (`.name`, `['name']`, `[0]`, `.get('name')`).
    ///
    /// Read before any walk, because the argument of a `get` is itself resolved against this
    /// call — which a walk already holding a borrow of a value could not do. A step that is any
    /// OTHER call names no key, because a method of the value's own type is applied by the
    /// policy over the value methods ([`value_methods`]) rather than by a walk.
    fn walked_keys(&mut self, steps: &[Step]) -> Result<Vec<String>, Unrendered> {
        let unresolved = || Unrendered {
            reason: "it reads through a value by a method this emulator does not evaluate \
                     over it"
                .to_string(),
        };
        let mut keys = Vec::with_capacity(steps.len());
        for step in steps {
            match step {
                Step::Member(name) => keys.push(name.clone()),
                Step::Call(method, arguments) if method == "get" => {
                    keys.push(self.one_argument(arguments)?.ok_or_else(unresolved)?);
                }
                Step::Call(_, _) => return Err(unresolved()),
            }
        }
        Ok(keys)
    }

    /// The value the keys `steps` reach inside `value`, charged against this rendering's
    /// budget.
    ///
    /// A step is a MEMBER of what came before it, written any way the language names one
    /// ([`Render::walked_keys`]). A member the value does not carry is an ABSENT
    /// value rather than a reference naming something outside the language, the way a key no
    /// other map of the call carries is ([`CONTEXT_MAP_MEMBERS`]): it renders as nothing, and
    /// reading further through it goes on naming nothing.
    ///
    /// The walk COPIES only the node it selects, not the document it selects from: a reference
    /// to a member of a parsed payload costs the member, so a template carrying many of them
    /// costs what it renders rather than the product of the document's size and how many times
    /// it names one.
    fn selected(
        &mut self,
        value: ::serde_json::Value,
        steps: &[Step],
    ) -> Result<::serde_json::Value, Unrendered> {
        let keys = self.walked_keys(steps)?;
        let reached = reached_through(Some(&value), &keys)
            .cloned()
            .unwrap_or(::serde_json::Value::Null);
        self.spend(weight(&reached))?;
        Ok(reached)
    }

    /// The single argument a one-argument method was called with, resolved to its text, or
    /// `None` when it was called with no argument or with several.
    fn one_argument(&mut self, arguments: &[Argument]) -> Result<Option<String>, Unrendered> {
        match arguments {
            [Argument::Literal(literal)] => Ok(Some(literal_text(literal))),
            // An argument that is itself a reference is resolved first, so
            // `$input.params($stageVariables.name)` names the parameter that variable
            // names.
            [Argument::Reference(reference)] => self.resolved(reference).map(Some),
            _ => Ok(None),
        }
    }

    /// Every argument a method was called with, each as the VALUE it comes to, in the order the
    /// call wrote them.
    ///
    /// What a method of the value's own type takes is a value rather than text — a position is a
    /// number — so these are the values the shared reading is handed, and each is charged
    /// against this rendering's budget the way a binding is. An argument that is itself a
    /// reference is resolved against this same call first, exactly as a single one is
    /// ([`Self::one_argument`]).
    fn argument_values(
        &mut self,
        arguments: &[Argument],
    ) -> Result<Vec<::serde_json::Value>, Unrendered> {
        let mut values = Vec::with_capacity(arguments.len());
        for argument in arguments {
            let value = match argument {
                Argument::Literal(literal) => literal.clone(),
                Argument::Reference(reference) => self.evaluated(reference)?,
            };
            self.spend(weight(&value))?;
            values.push(value);
        }
        Ok(values)
    }

    /// The node `path` selects in the payload, or `None` for a payload or a path this
    /// emulator cannot query — and `Some(None)` for a path that selects nothing.
    ///
    /// The path is read and evaluated by `service_common`'s ONE bounded single-value JSON
    /// path reader, which is where this emulator's rule for such a path lives: a path is
    /// accepted only as a REFERENCE path (`$`, `.name`, `['name']`, `[index]`, a bounded
    /// number of them), its segments are what the maintained query engine is handed, and a
    /// path naming more than one place is refused rather than evaluated. Each accepted segment
    /// selects at most one node from at most one node, so one query's cost is the NODE IT
    /// COPIES rather than the document it looked through — the document itself is read as a
    /// document once per rendering and charged there ([`Render::document`]), so a template
    /// naming it many times costs what it copies rather than the product of the payload's size
    /// and how many times it names one.
    ///
    /// Three answers, told apart: a path that reader does not evaluate leaves the template
    /// unrendered, a path that selects no place writes nothing, and a path that names one
    /// value writes it.
    fn queried(&mut self, path: &str) -> Result<Option<Option<::serde_json::Value>>, Unrendered> {
        let Some(segments) = ::service_common::json_reference_path::segments(path) else {
            return Ok(None);
        };
        self.spend(path.len())?;
        let Some(document) = self.document()? else {
            return Ok(None);
        };
        let selected =
            ::service_common::json_reference_path::select_segments(&segments, document).cloned();
        if let Some(node) = selected.as_ref() {
            self.spend(weight(node))?;
        }
        Ok(Some(selected))
    }
}

/// The REFERENCE this plane's own reader names, for one the language's reader parsed.
///
/// The two readers describe the same thing — the variable a reference opens with and what it
/// reaches through it — so a reference read out of a directive is resolved by the same
/// resolution a reference of the template body is ([`Render::evaluated`]). `None` for one
/// whose steps this plane does not resolve: an index that is no name, and an argument that is
/// neither a literal nor another reference, which are the two forms a documented method
/// takes.
fn named(reference: &::service_common::velocity_template::Reference) -> Option<Reference> {
    use ::serde_json::Value;
    use ::service_common::velocity_template::{Access, Expr};

    let mut steps = Vec::with_capacity(reference.accesses.len());
    let mut source = format!("${}", reference.root);
    for access in &reference.accesses {
        match access {
            Access::Prop(name) => {
                source.push('.');
                source.push_str(name);
                steps.push(Step::Member(name.clone()));
            }
            // The bracketed spelling of the same member, which is how a key that is not a
            // bare name is reached (`$context.authorizer.claims['cognito:username']`), and
            // the POSITION of an element of a list (`$items[0]`) — read as the text of that
            // position, which is how the walk over a value names one
            // ([`Render::selected`]).
            Access::Index(Expr::Literal(Value::String(key))) => {
                source.push_str(&format!("['{key}']"));
                steps.push(Step::Member(key.clone()));
            }
            Access::Index(Expr::Literal(Value::Number(position))) => {
                source.push_str(&format!("[{position}]"));
                steps.push(Step::Member(position.to_string()));
            }
            Access::Index(_) => return None,
            Access::Call(name, arguments) => {
                source.push('.');
                source.push_str(name);
                source.push_str("(…)");
                let mut taken = Vec::with_capacity(arguments.len());
                for argument in arguments {
                    match argument {
                        Expr::Literal(literal) => {
                            taken.push(Argument::Literal(literal.clone()));
                        }
                        Expr::Reference(inner) => {
                            taken.push(Argument::Reference(named(inner)?));
                        }
                        _ => return None,
                    }
                }
                steps.push(Step::Call(name.clone(), taken));
            }
        }
    }
    Some(Reference {
        variable: reference.root.clone(),
        steps,
        source,
    })
}

/// How deeply the rendering of a COLLECTION follows the collections inside it.
///
/// The value being written came off the call — a payload a request sent, a document an
/// authorizer published — so its nesting is the caller's; the walk over it is charged and
/// stopped at a bound of its own rather than recursing as deeply as that document goes. A
/// collection deeper than this writes nothing for the part below the bound.
const MAX_WRITTEN_DEPTH: usize = 32;

/// `value` as the text the LANGUAGE writes it as.
///
/// The values a mapping template reads are the Java objects of the language's value model, so
/// each writes itself the way that type does: a string is itself, a number and a boolean are
/// what they spell, an absent value writes nothing, a LIST writes its elements between
/// brackets separated by `, ` (`java.util.AbstractCollection`), and a MAP writes its entries
/// between braces, each `key=value`, separated the same way (`java.util.AbstractMap`). That is
/// what a template renders when it names a collection without reading inside it — a repeated
/// query-string parameter, a list a `#foreach` iterates — and it is the same text the
/// collection's own `toString` answers.
fn collection_text(value: &::serde_json::Value, depth: usize) -> String {
    use ::serde_json::Value;

    if depth > MAX_WRITTEN_DEPTH {
        return String::new();
    }
    match value {
        Value::String(text) => text.clone(),
        Value::Number(_) | Value::Bool(_) => value.to_string(),
        Value::Null => String::new(),
        Value::Array(elements) => {
            let written: Vec<String> = elements
                .iter()
                .map(|element| collection_text(element, depth + 1))
                .collect();
            format!("[{}]", written.join(", "))
        }
        Value::Object(members) => {
            let written: Vec<String> = members
                .iter()
                .map(|(key, member)| format!("{key}={}", collection_text(member, depth + 1)))
                .collect();
            format!("{{{}}}", written.join(", "))
        }
    }
}

/// The value the keys `keys` reach inside `value`, as a BORROW of the value they are reached
/// in: a key of a map, or the POSITION of an element of a list.
///
/// Borrowed rather than copied, so a caller that walks a value it HOLDS — a `#set` binding,
/// which a template may name once per loop pass — copies the node it reached and nothing else
/// ([`Render::selected`] is what charges that copy).
fn reached_through<'v>(
    value: Option<&'v ::serde_json::Value>,
    keys: &[String],
) -> Option<&'v ::serde_json::Value> {
    let mut reached = value;
    for key in keys {
        reached = reached.and_then(|value| match value {
            ::serde_json::Value::Object(members) => members.get(key),
            // A POSITION reaches the element of a list at it, which is what a bracketed
            // subscript and a `get` over a collection name ([`subscript_position_at`]).
            ::serde_json::Value::Array(elements) => {
                key.parse::<usize>().ok().and_then(|at| elements.get(at))
            }
            _ => None,
        });
    }
    reached
}

/// How many bytes a value a binding holds is charged.
///
/// The text of it, which is the most a reference to it can render and so the most holding it
/// can cost: a binding is charged that against the same budget every read is charged against
/// ([`MAX_RENDER_WORK`]), so a template cannot grow one binding by copying another.
fn weight(value: &::serde_json::Value) -> usize {
    match value {
        ::serde_json::Value::String(text) => text.len(),
        ::serde_json::Value::Null => 0,
        other => other.to_string().len(),
    }
}

/// The value of the method request parameter `name`: the path parameter, then the query
/// string, then the header, which is the order the method documents. A header is matched
/// case-insensitively, because a header name is.
///
/// The query string is the call's own single-valued reading of it
/// ([`TemplateInputs::querystring`]), so `$input.params('<name>')` and
/// `$input.params().querystring.<name>` answer ONE value for one name however many times the
/// request sent it.
fn parameter(inputs: &TemplateInputs, name: &str) -> Option<String> {
    if let Some(bound) = inputs.path.get(name) {
        return Some(bound.clone());
    }
    if let Some(sent) = inputs.querystring.get(name) {
        return Some(sent.clone());
    }
    inputs
        .header
        .iter()
        .find(|(sent, _)| sent.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

/// The `$method` member every parameter of the METHOD REQUEST is reached through:
/// `$method.request.<location>.<name>`, which is the mapping expression that names one
/// everywhere else in this api's records.
const METHOD_REQUEST_MEMBER: &str = "request";

/// The key the map `$input.params()` names carries the request's HEADERS under: the one
/// source whose names are matched case-insensitively, because a header name is.
const HEADER_SOURCE: &str = "header";

/// The key that map carries the request's QUERY STRING under: the one source a name may
/// appear several times in, so the one whose single-valued reading is stated where the call is
/// read ([`TemplateInputs::querystring`]) and whose every-occurrence reading has a spelling of
/// its own ([`MULTI_VALUE_QUERY_SOURCE`]).
const QUERY_SOURCE: &str = "querystring";

/// The key that map carries EVERY OCCURRENCE of each query-string name under, as the list it
/// was sent as: the multi-value spelling of [`QUERY_SOURCE`], which is the name the rest of
/// this api's records read a repeated parameter by
/// (`method.request.multivaluequerystring.<name>`, the mapping expression a method's
/// `requestParameters` names one with).
const MULTI_VALUE_QUERY_SOURCE: &str = "multivaluequerystring";

/// The four sources a method request parameter comes from, each under the key the map
/// `$input.params()` names carries it under: the three [`parameter`] reads, in the order it
/// reads them, and the multi-value spelling of the query string beside its single-valued one
/// ([`MULTI_VALUE_QUERY_SOURCE`]).
fn parameter_sources(inputs: &TemplateInputs) -> [(&'static str, &BTreeMap<String, String>); 4] {
    [
        ("path", &inputs.path),
        (QUERY_SOURCE, &inputs.querystring),
        (MULTI_VALUE_QUERY_SOURCE, &inputs.querystring),
        (HEADER_SOURCE, &inputs.header),
    ]
}

/// The QUERY STRING a single-valued reference resolves is the call's own
/// [`TemplateInputs::querystring`], which carries the ONE value such a reference names: for a
/// name the request sent SEVERAL times (`?tag=a&tag=b&tag=c`) that is the LAST value sent,
/// which is what `method.request.querystring.<name>` resolves everywhere else in this api's
/// records and what [`parameter`] answers for `$input.params('<name>')` — one reading, so the
/// two spellings of one value cannot disagree. The multi-value spelling beside it is the one
/// that names them all ([`every_query_parameter_view`]).
///
/// The same query string under the MULTI-VALUE spelling ([`MULTI_VALUE_QUERY_SOURCE`]): every
/// name the request sent, under the LIST of what it was sent with, whether it was sent once or
/// several times.
///
/// The list is what that spelling names everywhere else in this api's records — a method's
/// `requestParameters` names a repeated parameter `method.request.multivaluequerystring.<name>`
/// — so a template reading it reads the same values, and reads them as a collection whatever
/// the request repeated.
fn every_query_parameter_view(inputs: &TemplateInputs) -> ::serde_json::Value {
    use ::serde_json::Value;

    Value::Object(
        inputs
            .querystring
            .iter()
            .map(|(name, first)| {
                let sent = match inputs.querystring_values.get(name) {
                    Some(every) => every
                        .iter()
                        .map(|value| Value::String(value.clone()))
                        .collect(),
                    None => vec![Value::String(first.clone())],
                };
                (name.clone(), Value::Array(sent))
            })
            .collect(),
    )
}

/// The value the map `$input.params()` names carries at `keys`, or `None` for a reference
/// that reads PAST the shape of that map.
///
/// With no key it is the whole map: one entry per source, each the parameters that source
/// carries by name. With a source it is that source's own map, and with a source and a name
/// it is the value that source carries under that name — every occurrence of a repeated
/// query-string name ([`query_parameter_view`]), which a further POSITION then reads one
/// element of. A source or a name the map does not carry is an ABSENT value rather than a
/// reference naming something outside the language, the way a key no other map of the call
/// carries is ([`Render::evaluated`]): it renders as nothing, exactly as `$input.params` of a
/// parameter the request did not send does. A key BEYOND a single value is neither: a
/// parameter's value is text, which carries no key at all, so such a reference names nothing
/// this call has a value for and leaves the template unrendered rather than rendering the
/// empty string for it.
fn parameters_at(inputs: &TemplateInputs, keys: &[String]) -> Option<::serde_json::Value> {
    use ::serde_json::Value;

    let sources = parameter_sources(inputs);
    let view = |key: &str, entries: &BTreeMap<String, String>| match key {
        MULTI_VALUE_QUERY_SOURCE => every_query_parameter_view(inputs),
        _ => named_parameters(entries),
    };
    let Some((source, rest)) = keys.split_first() else {
        return Some(Value::Object(
            sources
                .iter()
                .map(|(key, entries)| ((*key).to_string(), view(key, entries)))
                .collect(),
        ));
    };
    let Some((key, entries)) = sources.iter().find(|(key, _)| key == source) else {
        return Some(Value::Null);
    };
    let Some((name, rest)) = rest.split_first() else {
        return Some(view(key, entries));
    };
    let sent = if *key == HEADER_SOURCE {
        entries
            .iter()
            .find(|(sent, _)| sent.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .map_or(Value::Null, Value::String)
    } else {
        view(key, entries)
            .get(name)
            .cloned()
            .unwrap_or(Value::Null)
    };
    // A value of the map is a parameter's own text, which carries no further key — except
    // where the name was sent several times, whose occurrences a POSITION reads one of.
    let Some((position, rest)) = rest.split_first() else {
        return Some(sent);
    };
    if !rest.is_empty() {
        return None;
    }
    let Value::Array(occurrences) = sent else {
        return None;
    };
    Some(
        position
            .parse::<usize>()
            .ok()
            .and_then(|at| occurrences.get(at).cloned())
            .unwrap_or(Value::Null),
    )
}

/// One source's parameters as the map a reference reads the names of.
fn named_parameters(entries: &BTreeMap<String, String>) -> ::serde_json::Value {
    ::serde_json::Value::Object(
        entries
            .iter()
            .map(|(name, value)| (name.clone(), ::serde_json::Value::String(value.clone())))
            .collect(),
    )
}

/// `text` decoded from base64, which is what `$util.base64Decode` answers.
///
/// The decoder is the maintained coder for the format, over the standard alphabet RFC 4648
/// states, and it is TOTAL: every text decodes to something, because `$util.base64Decode` is a
/// conversion a template applies to a value a CALLER sent and a template's own `#if` is what
/// then decides about the result. Text that is not that encoding is not an unrendered
/// template: a character outside the alphabet carries no bits, so it is skipped the way the
/// decoders of this format skip one, and a trailing character that completes no byte carries
/// none either, so it is dropped. Bytes that are not text are rendered as the replacement
/// character stands for them, which is what reading bytes as a string does.
///
/// So a template that decodes a token and compares it takes its no-match branch for a token
/// that was never encoded, instead of the whole call being refused.
fn base64_decoded(text: &str) -> String {
    // The coder, configured to accept what a caller may have written: padding or none, and
    // the trailing bits an encoder of unpadded text leaves behind.
    let coder = ::base64::engine::GeneralPurpose::new(
        &::base64::alphabet::STANDARD,
        ::base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(::base64::engine::DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let mut encoded: String = text
        .chars()
        .filter(|glyph| glyph.is_ascii_alphanumeric() || *glyph == '+' || *glyph == '/')
        .collect();
    // A group of ONE character carries no complete byte, so it stands for nothing.
    if encoded.len() % 4 == 1 {
        encoded.pop();
    }
    let bytes = ::base64::Engine::decode(&coder, encoded.as_bytes()).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `text` with the characters a JavaScript string literal cannot carry as they stand
/// replaced by their escapes, which is what `$util.escapeJavaScript` performs.
///
/// The rule is ECMAScript's own string-literal grammar, which states exactly which
/// characters need an escape and what each escape is: the QUOTE CHARACTERS that end a string
/// literal — the double quote and the apostrophe, since the language writes a literal with
/// either — and the escape character itself, the five escapes the grammar names (`\b`, `\t`,
/// `\n`, `\f`, `\r`), and every other control character as the `\uXXXX` the grammar spells it
/// with. The forward slash is escaped too, because a rendering of this is embedded in a
/// document a script may carry and `</` has to stay inert there. Nothing else is touched: a
/// template that escapes text and one that writes it put the same characters on the wire.
fn escaped_as_javascript(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\'' => escaped.push_str("\\'"),
            '\\' => escaped.push_str("\\\\"),
            '/' => escaped.push_str("\\/"),
            '\u{8}' => escaped.push_str("\\b"),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            '\u{c}' => escaped.push_str("\\f"),
            '\r' => escaped.push_str("\\r"),
            other if other.is_control() => {
                escaped.push_str(&format!("\\u{:04X}", u32::from(other)));
            }
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The TEXT `template` renders to against `inputs`, which is what the cases below assert
    /// over; the overrides a rendering also carries have cases of their own
    /// ([`tests::an_override_states_the_parameter_it_names`]).
    fn rendered(template: &str, inputs: &TemplateInputs) -> Result<String, Unrendered> {
        super::rendered(template, inputs).map(|rendering| rendering.text)
    }

    /// The inputs the cases below render against: one of each kind of value a template can
    /// name.
    fn inputs() -> TemplateInputs {
        TemplateInputs {
            payload: Some(br#"{"id":"a1","qty":2,"nested":{"deep":"value"}}"#.to_vec()),
            path: [("pet".to_string(), "fido".to_string())].into_iter().collect(),
            // The ONE value a single-valued reference resolves per name, which for the name
            // the request sent three times is the LAST of them.
            querystring: [
                ("tenant".to_string(), "acme".to_string()),
                ("tag".to_string(), "third".to_string()),
            ]
            .into_iter()
            .collect(),
            // One name sent ONCE and one sent three times, so the occurrences a repeated
            // parameter carries are among the values the cases below read.
            querystring_values: [
                ("tenant".to_string(), vec!["acme".to_string()]),
                (
                    "tag".to_string(),
                    vec!["first".to_string(), "second".to_string(), "third".to_string()],
                ),
            ]
            .into_iter()
            .collect(),
            header: [("X-Trace".to_string(), "t-1".to_string())]
                .into_iter()
                .collect(),
            stage_variables: [("backend".to_string(), "beta".to_string())]
                .into_iter()
                .collect(),
            context: [
                ("httpMethod".to_string(), "POST".to_string()),
                ("stage".to_string(), "test".to_string()),
                (
                    "requestId".to_string(),
                    "6c3e2a77-0000-4000-8000-9f1c2d3e4f50".to_string(),
                ),
                (
                    "authorizer.claims.sub".to_string(),
                    "6b1d0f0e-user".to_string(),
                ),
                (
                    "authorizer.claims.cognito:username".to_string(),
                    "alice".to_string(),
                ),
            ]
            .into_iter()
            .collect(),
        }
    }

    #[test]
    fn every_documented_variable_renders_the_value_the_call_carries() {
        let cases: &[(&str, &str)] = &[
            // Literal text, including a `$` that opens no reference.
            ("{\"literal\":true}", "{\"literal\":true}"),
            ("cost is $12", "cost is $12"),
            // The method request.
            (r#"{"tenant":"$input.params('tenant')"}"#, r#"{"tenant":"acme"}"#),
            (r#"$input.params("X-TRACE")"#, "t-1"),
            ("$input.params('pet')", "fido"),
            ("$input.params('absent')", ""),
            ("${input.params('tenant')}", "acme"),
            ("$!input.params('tenant')", "acme"),
            ("$input.body", r#"{"id":"a1","qty":2,"nested":{"deep":"value"}}"#),
            ("$input.json('$.id')", "\"a1\""),
            ("$input.json('$.qty')", "2"),
            ("$input.path('$.id')", "a1"),
            ("$input.path('$.qty')", "2"),
            ("$input.path('$.nested.deep')", "value"),
            ("$input.json('$.missing')", "\"\""),
            // The two form-encoding conversions and the JavaScript string escape, which is
            // what puts a caller's own text inside a quoted string of a rendered document.
            ("$util.urlEncode('a b&c')", "a+b%26c"),
            ("$util.urlDecode('a+b%26c')", "a b&c"),
            (
                r#"{"lastBody":"$util.escapeJavaScript($input.body)"}"#,
                r#"{"lastBody":"{\"id\":\"a1\",\"qty\":2,\"nested\":{\"deep\":\"value\"}}"}"#,
            ),
            // The two base64 conversions, which is what puts a payload in the blob member of
            // the document an integration request renders, and reads one back out.
            ("$util.base64Encode('a b&c')", "YSBiJmM="),
            ("$util.base64Decode('YSBiJmM=')", "a b&c"),
            ("$util.base64Encode('')", ""),
            (
                "$util.base64Decode($util.base64Encode($input.body))",
                r#"{"id":"a1","qty":2,"nested":{"deep":"value"}}"#,
            ),
            // The stage and the context.
            ("$stageVariables.backend", "beta"),
            ("$stageVariables.get('backend')", "beta"),
            ("$context.httpMethod/$context.stage", "POST/test"),
            // The id the call is answered under, which the data plane carries for every
            // request it serves.
            ("$context.requestId", "6c3e2a77-0000-4000-8000-9f1c2d3e4f50"),
            // An authorizer's claims, by the bare member path and by the two spellings a
            // claim whose name is no bare identifier is reached by.
            ("$context.authorizer.claims.sub", "6b1d0f0e-user"),
            ("$context.authorizer.claims['cognito:username']", "alice"),
            ("$context.authorizer.claims[\"cognito:username\"]", "alice"),
            ("$context.authorizer.claims.get('cognito:username')", "alice"),
            ("${context.authorizer.claims['cognito:username']}", "alice"),
            // A key the authorizer's context map does not carry is an absent VALUE, so it
            // renders as nothing — the same way a parameter the request did not send does.
            ("$context.authorizer.claims.email", ""),
            ("$context.authorizer.principalId", ""),
            // The caller's own identity is the other `$context` map API Gateway fills for
            // every call, so a member of it this call carries no value for renders as
            // nothing rather than leaving the template unrendered.
            ("$context.identity.caller", ""),
            ("$context.identity.sourceIp", ""),
            // A REPEATED query-string parameter: every single-valued spelling names the LAST
            // value sent, and the multi-value spelling names them all — through either name
            // for the method request's parameters.
            ("$input.params('tag')", "third"),
            ("$input.params().querystring.tag", "third"),
            ("$input.params().querystring.get('tag')", "third"),
            ("$method.request.querystring.tag", "third"),
            ("$method.request.multivaluequerystring.tag", "[first, second, third]"),
            ("$input.params().multivaluequerystring.tag", "[first, second, third]"),
            ("$input.params().multivaluequerystring.tag.size()", "3"),
            ("$method.request.multivaluequerystring.tag[1]", "second"),
            ("$method.request.multivaluequerystring.tag.get(2)", "third"),
            // A name the request sent ONCE carries that value under both spellings, the
            // multi-value one as the list of the one value it carries.
            ("$method.request.querystring.tenant", "acme"),
            ("$method.request.multivaluequerystring.tenant", "[acme]"),
            ("$method.request.path.pet", "fido"),
            ("$method.request.header.x-trace", "t-1"),
            // A COLLECTION renders as the collection's own text, which is what a template
            // that names one without reading inside it renders.
            ("$input.path('$.nested')", "{deep=value}"),
            // `#break` ends the innermost loop where the call says so, and `#stop` ends the
            // rendering: both state only how far the template renders.
            (
                "#foreach($i in [1..9])$i#if($i == 3)#break#end#end",
                "123",
            ),
            ("[#foreach($i in [1..4])$i#end]#stop tail", "[1234]"),
        ];
        let inputs = inputs();
        for (template, expected) in cases {
            let rendered = rendered(template, &inputs);
            assert_eq!(
                rendered.as_deref().ok(),
                Some(*expected),
                "case {template:?}: expected {expected:?}, got {rendered:?}"
            );
        }
    }

    /// RULE: a `#set` binds a name to the value its expression names, the references after it
    /// render the members they reach through that name, and the directive itself renders
    /// nothing.
    #[test]
    fn a_set_binds_a_name_the_references_after_it_render() {
        /// (case, the template, what it renders to)
        type Row<'a> = (&'a str, &'a str, &'a str);
        let rows: &[Row<'_>] = &[
            (
                "the form every mapping-template example opens with: a bound payload, read \
                 member by member",
                r#"#set($root = $input.path('$')) {"id":"$root.id","qty":$root.qty}"#,
                r#" {"id":"a1","qty":2}"#,
            ),
            (
                "a bound SUB-document, which is what a reference cannot render on its own",
                r#"#set($n = $input.path('$.nested')) {"deep":"$n.deep"}"#,
                r#" {"deep":"value"}"#,
            ),
            (
                "the directive on a line of its own, whose line break renders nothing",
                "#set($root = $input.path('$'))\n{\"id\":\"$root.id\"}",
                "{\"id\":\"a1\"}",
            ),
            (
                "the formal spelling, and a member reached by the method a map documents",
                "#{set}($root = $input.path('$'))$root.get('id')",
                "a1",
            ),
            (
                "a second binding, read through the first",
                "#set($root = $input.path('$'))#set($q = $root.qty)$q",
                "2",
            ),
            (
                "a bound literal and a bound number",
                "#set($a = 'alpha')#set($b = 7)$a/$b",
                "alpha/7",
            ),
            (
                "a bound literal the language interpolates",
                r#"#set($a = "pet $input.params('pet')")$a"#,
                "pet fido",
            ),
            (
                "a member the bound value does not carry, which is an absent value",
                "#set($root = $input.path('$'))[$root.absent]",
                "[]",
            ),
            (
                "a member reached through one the bound value does not carry",
                "#set($root = $input.path('$'))[$root.absent.deeper]",
                "[]",
            ),
            (
                "a `#` that opens no directive, which is text",
                "#set($a = 1){\"colour\":\"#fff\",\"a\":$a}",
                r##"{"colour":"#fff","a":1}"##,
            ),
            (
                "the binding of a parameter, which is text either way",
                "#set($p = $input.params('tenant'))$p",
                "acme",
            ),
        ];
        let inputs = inputs();
        for (case, template, expected) in rows {
            let actual = rendered(template, &inputs);
            assert_eq!(
                actual.as_deref().ok(),
                Some(*expected),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a `#set` this emulator cannot read, and a reference to a name nothing bound,
    /// leave the template unrendered rather than rendering part of it.
    #[test]
    fn a_set_this_emulator_cannot_read_leaves_the_template_unrendered() {
        let rows: &[(&str, &str)] = &[
            ("a member assignment", "#set($a.b = 1)$a"),
            ("an unterminated directive", "#set($a = 1 $a"),
            (
                "a name nothing bound, which is a variable outside the language",
                "$root.id",
            ),
            (
                "a binding of a reference nothing resolves",
                "#set($a = $whatever.body)$a",
            ),
        ];
        let inputs = inputs();
        for (case, template) in rows {
            let actual = rendered(template, &inputs);
            assert!(
                actual.is_err(),
                "case {case:?}: expected the template to be left unrendered, got {actual:?}"
            );
        }
    }

    /// RULE: a conditional directive renders the ONE branch its condition chooses — and the
    /// branches it does not choose render nothing and resolve nothing.
    #[test]
    fn a_conditional_renders_the_branch_its_condition_chooses() {
        /// (case, the template, what it renders to)
        type Row<'a> = (&'a str, &'a str, &'a str);
        let rows: &[Row<'_>] = &[
            (
                "the comparison the recorded fixture is written with, taking the else branch",
                "#set($d = $input.path('$.qty'))#if($d < 0)[low]#else[$d]#end",
                "[2]",
            ),
            (
                "the same comparison taking the if branch",
                "#set($d = $input.path('$.qty'))#if($d > 0)[$d]#else[low]#end",
                "[2]",
            ),
            (
                "a quoted number against a number, which the language does not equate",
                r#"#set($d = $input.json('$.qty'))#if($d == 2)[two]#else[other]#end"#,
                "[other]",
            ),
            (
                "the same quoted number against its own text, which it does equate",
                r#"#set($d = $input.json('$.qty'))#if($d == '2')[two]#else[other]#end"#,
                "[two]",
            ),
            (
                "an equality of two texts",
                "#if($input.params('tenant') == 'acme')[ours]#else[theirs]#end",
                "[ours]",
            ),
            (
                "a reference this call has a value for, which is true",
                "#if($input.params('tenant'))[named]#else[unnamed]#end",
                "[named]",
            ),
            (
                "a reference this call has no value for, which is false",
                "#if($input.params('absent') != '')[named]#else[unnamed]#end",
                "[unnamed]",
            ),
            (
                "a negation",
                "#if(!$input.params('tenant'))[no]#else[yes]#end",
                "[yes]",
            ),
            (
                "an elseif, whose branch is the one taken",
                "#set($d = $input.path('$.qty'))#if($d > 5)[big]#elseif($d > 1)[some]#else[none]#end",
                "[some]",
            ),
            (
                "an elseif after a branch already taken, which renders nothing",
                "#if(true)[first]#elseif(true)[second]#else[third]#end",
                "[first]",
            ),
            (
                "a conjunction",
                "#set($d = $input.path('$.qty'))#if($d > 1 && $d < 3)[inside]#else[outside]#end",
                "[inside]",
            ),
            (
                "a disjunction",
                "#set($d = $input.path('$.qty'))#if($d < 0 || $d == 2)[either]#else[neither]#end",
                "[either]",
            ),
            (
                "a conditional nested in the branch that is taken",
                "#if(true)[#if(false)a#else b#end]#end",
                "[ b]",
            ),
            (
                "a reference inside the branch NOT taken, which is never resolved",
                "#if(false)$whatever.nothing#else[served]#end",
                "[served]",
            ),
            (
                "a binding inside the branch not taken, which never happens",
                "#if(false)#set($a = 'no')#end#if(true)[kept]#end",
                "[kept]",
            ),
            (
                "the directives on lines of their own, whose line breaks render nothing",
                "#if(true)\n{\"a\":1}\n#end\n",
                "{\"a\":1}\n",
            ),
        ];
        let inputs = inputs();
        for (case, template, expected) in rows {
            let actual = rendered(template, &inputs);
            assert_eq!(
                actual.as_deref().ok(),
                Some(*expected),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a conditional whose directives do not pair up leaves the template unrendered,
    /// rather than rendering a piece of it — and so does one that nests, or asks for work,
    /// past the bounds this emulator renders under.
    #[test]
    fn an_unbalanced_conditional_leaves_the_template_unrendered() {
        let rows: &[(&str, &str)] = &[
            ("a #if nothing closes", "#if(true)[a]"),
            ("a #end that closes nothing", "[a]#end"),
            ("a #else that closes nothing", "[a]#else[b]"),
            ("a #elseif that closes nothing", "[a]#elseif(true)[b]"),
        ];
        let inputs = inputs();
        for (case, template) in rows {
            let actual = rendered(template, &inputs);
            assert!(
                actual.is_err(),
                "case {case:?}: expected the template to be left unrendered, got {actual:?}"
            );
        }
        // OVERSIZED, built rather than written out: conditionals nested past the depth this
        // emulator performs, and a `#set` of the payload repeated past the reads one
        // rendering may do. Neither recurses on the text's own nesting.
        let nested = format!(
            "{}[a]{}",
            "#if(true)".repeat(MAX_BRANCH_DEPTH + 1),
            "#end".repeat(MAX_BRANCH_DEPTH + 1)
        );
        let refused = rendered(&nested, &inputs);
        assert!(
            refused.is_err(),
            "case \"conditionals nested past {MAX_BRANCH_DEPTH}\": expected the template to \
             be left unrendered, got {refused:?}"
        );
        let payload = inputs.payload.as_deref().unwrap_or_default().len();
        let bindings = MAX_RENDER_WORK / payload + 2;
        let repeated = "#set($root = $input.path('$'))".repeat(bindings);
        let refused = rendered(&repeated, &inputs);
        assert!(
            refused.is_err(),
            "case \"{bindings} bindings of the payload\": expected the rendering to be \
             refused past {MAX_RENDER_WORK} bytes read, got {refused:?}"
        );
        // A binding grown by COPYING is charged what it copies, so a template that doubles
        // one runs the same budget down rather than holding copies for free.
        let doubled = format!(
            "#set($a = \"$input.body\"){}",
            "#set($a = \"$a$a\")".repeat(32)
        );
        let refused = rendered(&doubled, &inputs);
        assert!(
            refused.is_err(),
            "case \"a binding doubled 32 times\": expected the rendering to be refused, got \
             {} bytes",
            refused.map(|body| body.len()).unwrap_or_default()
        );
        // And a reference to a MEMBER of a bound document costs that member rather than the
        // document, so a template that names one many times still renders: the budget bounds
        // what is copied, not how often a binding is read.
        let many = format!(
            "#set($root = $input.path('$')){}",
            "$root.id".repeat(1_000)
        );
        let rendered_many = rendered(&many, &inputs);
        assert_eq!(
            rendered_many.as_deref().ok().map(str::len),
            Some(2_000),
            "case \"a thousand references to a bound member\": expected the member rendered \
             each time, got {rendered_many:?}"
        );
        // And the nesting this emulator DOES perform renders, so the bound is a ceiling
        // rather than a refusal of every nested conditional.
        let inside = format!(
            "{}[a]{}",
            "#if(true)".repeat(MAX_BRANCH_DEPTH),
            "#end".repeat(MAX_BRANCH_DEPTH)
        );
        let rendered = rendered(&inside, &inputs);
        assert_eq!(
            rendered.as_deref().ok(),
            Some("[a]"),
            "case \"conditionals nested to {MAX_BRANCH_DEPTH}\": expected [a], got \
             {rendered:?}"
        );
    }

    /// RULE: `$util.escapeJavaScript` replaces exactly the characters a JavaScript string
    /// literal cannot carry as they stand, each with the escape that grammar names.
    #[test]
    fn the_javascript_escape_replaces_what_a_string_literal_cannot_carry() {
        /// (case, the text, its escaping)
        type Row<'a> = (&'a str, &'a str, &'a str);
        let rows: &[Row<'_>] = &[
            ("text needing no escape at all", "a-b_c 1", "a-b_c 1"),
            ("a quoted document", r#"{"a":1}"#, r#"{\"a\":1}"#),
            // The apostrophe is a quote character of the language, so it carries the escape
            // that grammar names for it — even though a JSON string admits no `\'`, because
            // what this performs is the JavaScript escape rather than a JSON one.
            ("an apostrophe", "it's", r"it\'s"),
            ("a backslash", r"a\b", r"a\\b"),
            ("a forward slash", "a/b", r"a\/b"),
            ("the named control escapes", "a\tb\nc\rd", r"a\tb\nc\rd"),
            ("a control character the grammar spells", "a\u{1}b", r"a\u0001b"),
            ("text past ASCII, which needs none", "café", "café"),
            ("nothing at all", "", ""),
        ];
        for (case, text, expected) in rows {
            let actual = escaped_as_javascript(text);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: `$input.params()` names the map of this call's method request parameters keyed
    /// by the source each came from, and a reference reading into it — a source and then a
    /// name, by either spelling of a map's key — resolves to that parameter's value.
    #[test]
    fn the_parameter_map_names_each_parameter_by_the_source_it_came_from() {
        /// (case, the template, what it renders to)
        type Row<'a> = (&'a str, &'a str, &'a str);
        // The rows differ along the SOURCE the parameter came from, the SPELLING of each
        // step (a member, `get(…)`, the braced reference), the CASE a header name is written
        // in, whether the map is read directly or bound by a `#set` first, and whether the
        // name is one this call carries at all.
        let rows: &[Row<'_>] = &[
            (
                "the path parameter, by get",
                "$input.params().path.get('pet')",
                "fido",
            ),
            (
                "the path parameter, by the bare member",
                "$input.params().path.pet",
                "fido",
            ),
            (
                "the query-string parameter",
                "$input.params().querystring.get('tenant')",
                "acme",
            ),
            (
                "the header, by the name as sent",
                "$input.params().header.get('X-Trace')",
                "t-1",
            ),
            (
                "the header, by another case of the same name",
                "$input.params().header.get('x-trace')",
                "t-1",
            ),
            (
                "the source named by get as well",
                "$input.params().get('path').get('pet')",
                "fido",
            ),
            (
                "the braced spelling of the whole reference",
                "${input.params().path.get('pet')}",
                "fido",
            ),
            (
                "the map bound by a #set and read through the binding",
                "#set($all = $input.params())$all.path.pet",
                "fido",
            ),
            (
                "the value carried into a conversion",
                "$util.urlEncode($input.params().path.get('pet'))",
                "fido",
            ),
            (
                "a name the source does not carry, which is an absent value",
                "$input.params().path.get('absent')",
                "",
            ),
            (
                "a key the map does not carry at all",
                "$input.params().elsewhere.get('pet')",
                "",
            ),
            (
                "the same parameter named with no source at all, which is the one-argument \
                 form",
                "$input.params('pet')",
                "fido",
            ),
        ];
        let inputs = inputs();
        for (case, template, expected) in rows {
            let rendered = rendered(template, &inputs);
            assert_eq!(
                rendered.as_deref().ok(),
                Some(*expected),
                "case {case:?}: expected {expected:?}, got {rendered:?}"
            );
        }
    }

    #[test]
    fn a_reference_nothing_resolves_leaves_the_template_unrendered() {
        let cases: &[&str] = &[
            // A variable outside the documented set.
            "$whatever.body",
            // A member of a documented variable that this call has no value for.
            "$context.status",
            "$stageVariables.undefined",
            // A method the variable does not document, and one called wrongly.
            "$input.query('$.id')",
            "$input.params('a', 'b')",
            // A key BEYOND a parameter's own name, which is text and carries none.
            "$input.params().path.pet.deeper",
            "$input.json('$.*')",
            // A path carrying a construct whose work is per node rather than per document
            // — a filter, a descendant segment, a wildcard, a selector list, a slice — one
            // that is not rooted at the payload, and one that is not a path at all: the
            // single-value reader evaluates none of them.
            "$input.json('$[?@.id == \"a1\"]')",
            "$input.json('$..deep')",
            "$input.json('$..nested..deep')",
            "$input.json('$[0,0]')",
            "$input.json('$[0:2]')",
            "$input.json('$[*]')",
            "$input.json('$.*')",
            "$input.json('id')",
            "$input.json('@.id')",
            // A reference this module cannot take apart at all: an unterminated brace, an
            // unterminated argument, an argument in neither documented form, and
            // arguments nested past the bound this reading is done under.
            "${input.params('tenant')",
            "$input.params('tenant",
            "$input.params(tenant)",
            "$a.b($a.b($a.b($a.b($a.b($a.b($a.b($a.b($a.b($a.b('x')))))))))",
        ];
        let inputs = inputs();
        for template in cases {
            let rendered = rendered(template, &inputs);
            assert!(
                rendered.is_err(),
                "case {template:?}: expected the template to be left unrendered, got \
                 {rendered:?}"
            );
        }
        // And a path the single-value reader does not evaluate because of its SIZE: more
        // segments than it reads, built rather than written out.
        let deep = format!(
            "$input.json('${}')",
            ".a".repeat(::service_common::json_reference_path::MAX_SEGMENTS + 1)
        );
        let stepped = rendered(&deep, &inputs);
        assert!(
            stepped.is_err(),
            "case a path past the segments the reader evaluates: expected the template to \
             be left unrendered, got {stepped:?}"
        );
    }

    #[test]
    fn only_the_reference_path_forms_are_applied_to_the_payload() {
        // The forms a mapping template's documented path takes are the REFERENCE paths
        // `service_common`'s single-value reader evaluates, and the constructs it refuses
        // are the ones whose work is per node rather than per document. Asserted through
        // the rendering, which is what this module's cost argument rests on: the rows
        // differ along the step kind (member, index, quoted member), how many steps are
        // chained, and which construct puts a path outside the set.
        let inputs = inputs();
        let applied: &[(&str, &str)] = &[
            ("$input.json('$.id')", "\"a1\""),
            ("$input.json('$.nested.deep')", "\"value\""),
            (r#"$input.json("$['id']")"#, "\"a1\""),
            ("$input.path('$.nested.deep')", "value"),
            // A place the payload does not carry: evaluated, and selected nothing — whose
            // result is the JSON text of the EMPTY value, because what this answers is a
            // JSON string.
            ("$input.json('$.absent')", "\"\""),
            ("$input.json('$.nested.absent')", "\"\""),
        ];
        for (template, expected) in applied {
            let rendered = rendered(template, &inputs);
            assert_eq!(
                rendered.as_deref().ok(),
                Some(*expected),
                "case {template:?}: expected {expected:?}, got {rendered:?}"
            );
        }
    }

    #[test]
    fn a_rendering_past_the_emulators_own_bounds_leaves_the_template_unrendered() {
        // Two bounds, each on the PRODUCT of the references a template carries and the
        // payload one of them names: the BODY it produces, and the bytes it READS and HOLDS. A
        // small template must not be able to amplify one request into an unbounded one either
        // way.
        let inputs = inputs();
        let payload = inputs.payload.as_deref().unwrap_or_default().len();
        // The body: every reference writes the payload out again.
        let references = MAX_RENDERED_BYTES / payload + 2;
        let template = "$input.body".repeat(references);
        let refused = rendered(&template, &inputs);
        assert!(
            refused.is_err(),
            "case {references} payload references: expected the rendering to be refused \
             past {MAX_RENDERED_BYTES} bytes, got {} bytes",
            refused.map(|body| body.len()).unwrap_or_default()
        );
        // The reads: every binding HOLDS the whole payload, and the template writes almost
        // nothing.
        let bindings = MAX_RENDER_WORK / payload + 2;
        let template = "#set($held = $input.path('$'))".repeat(bindings);
        let refused = rendered(&template, &inputs);
        assert!(
            refused.is_err(),
            "case {bindings} payload bindings: expected the rendering to be refused past \
             {MAX_RENDER_WORK} bytes read, got {} bytes",
            refused.map(|body| body.len()).unwrap_or_default()
        );
        // And one that stays inside both renders.
        let template = "$input.body".repeat(2);
        let twice = rendered(&template, &inputs);
        assert_eq!(
            twice.as_deref().ok().map(str::len),
            Some(payload * 2),
            "case two payload references: expected {} characters, got {twice:?}",
            payload * 2
        );
    }

    #[test]
    fn a_payload_that_is_not_text_leaves_a_payload_reference_unrendered() {
        // `$input.body` stands for the payload AS TEXT, so a payload that is not text is
        // left unrendered rather than written out with its undecodable bytes replaced.
        let inputs = TemplateInputs {
            payload: Some(vec![0x7b, 0x22, 0xff, 0xfe, 0x22, 0x7d]),
            ..inputs()
        };
        let refused = rendered("$input.body", &inputs);
        assert!(
            refused.is_err(),
            "case a non-text payload: expected the template to be left unrendered, got \
             {refused:?}"
        );
        // The parameters of the same call are still text to read.
        let parameter = rendered("$input.params('tenant')", &inputs);
        assert_eq!(
            parameter.as_deref().ok(),
            Some("acme"),
            "case params beside a non-text payload: expected acme, got {parameter:?}"
        );
    }

    #[test]
    fn a_payload_reference_is_unresolved_where_the_call_carries_no_payload_to_read() {
        let inputs = TemplateInputs {
            payload: None,
            ..inputs()
        };
        for template in ["$input.body", "$input.json('$.id')", "$input.path('$.id')"] {
            let rendered = rendered(template, &inputs);
            assert!(
                rendered.is_err(),
                "case {template:?}: expected no payload to leave the template unrendered, \
                 got {rendered:?}"
            );
        }
        // The parameters of the same call are still there to read.
        let rendered = rendered("$input.params('tenant')", &inputs);
        assert_eq!(
            rendered.as_deref().ok(),
            Some("acme"),
            "case params without a payload: expected acme, got {rendered:?}"
        );
    }

    /// RULE: an override directive states the parameter it names, with the value its
    /// expression comes to, renders nothing itself, and keeps the FIRST value stated for a
    /// parameter it names twice. The response's STATUS is the one member it states that takes
    /// an integer: an expression coming to a value of any other type states no status at all,
    /// and states nothing about the other members the same template names.
    #[test]
    fn an_override_states_the_parameter_it_names() {
        /// (case, the template, the text it renders to, the parameters it stated as
        /// `side location name=value` lines)
        type Row<'a> = (&'a str, &'a str, &'a str, &'a [&'a str]);
        let rows: &[Row<'_>] = &[
            (
                "a static header value",
                "#set($context.requestOverride.header.x-flow = 'on')body",
                "body",
                &["request header x-flow=on"],
            ),
            (
                "a value read off the call",
                "#set($context.requestOverride.querystring.tenant = $input.params('tenant'))",
                "",
                &["request querystring tenant=acme"],
            ),
            (
                "a value read off a binding",
                "#set($r = $input.path('$'))#set($context.requestOverride.path.id = $r.id)",
                "",
                &["request path id=a1"],
            ),
            (
                "a number, which a parameter carries as the text it spells",
                "#set($context.responseOverride.status = 400)",
                "",
                &["response status=400"],
            ),
            (
                "a double-quoted literal spelling a status, which states no status",
                "#set($context.responseOverride.status = \"201\")",
                "",
                &[],
            ),
            (
                "a single-quoted literal spelling a status, which states no status",
                "#set($context.responseOverride.status = '503')",
                "",
                &[],
            ),
            (
                "a status read off the call as text, which states no status",
                "#set($context.responseOverride.status = $input.params('tenant'))",
                "",
                &[],
            ),
            (
                "a number that is not integral, which is no integer and states no status",
                "#set($context.responseOverride.status = 201.5)",
                "",
                &[],
            ),
            (
                "a status discarded for its type beside a header of the same side, which is \
                 stated all the same",
                "#set($context.responseOverride.status = \"201\")\
                 #set($context.responseOverride.header.x-overridden = 'applied')",
                "",
                &["response header x-overridden=applied"],
            ),
            (
                "a header whose value is a quoted number, which a parameter carries as text",
                "#set($context.responseOverride.header.x-code = \"201\")",
                "",
                &["response header x-code=201"],
            ),
            (
                "the same parameter stated twice, which keeps the first value",
                "#set($context.requestOverride.header.x-flow = 'first')\
                 #set($context.requestOverride.header.x-flow = 'second')",
                "",
                &["request header x-flow=first"],
            ),
            (
                "the same status stated twice",
                "#set($context.responseOverride.status = 400)\
                 #set($context.responseOverride.status = 500)",
                "",
                &["response status=400"],
            ),
            (
                "both sides at once, and a header of each",
                "#set($context.requestOverride.header.a = '1')\
                 #set($context.responseOverride.header.b = '2')",
                "",
                &["request header a=1", "response header b=2"],
            ),
            (
                "an override inside a branch this call does not take, which states nothing",
                "#if($context.stage == 'other')\
                 #set($context.responseOverride.status = 500)\
                 #end",
                "",
                &[],
            ),
            (
                "an override inside the branch this call does take",
                "#if($context.stage == 'test')\
                 #set($context.responseOverride.status = 404)\
                 #end",
                "",
                &["response status=404"],
            ),
        ];
        let inputs = inputs();
        for (case, template, text, stated) in rows {
            let actual = super::rendered(template, &inputs);
            let Ok(actual) = actual else {
                panic!("case {case:?}: expected the template to render, got {actual:?}");
            };
            assert_eq!(
                actual.text, *text,
                "case {case:?}: expected the text {text:?}, got {:?}",
                actual.text
            );
            let mut lines = Vec::new();
            for (side, overrides) in [("request", &actual.request), ("response", &actual.response)]
            {
                for (location, parameters) in [
                    ("header", &overrides.header),
                    ("querystring", &overrides.querystring),
                    ("path", &overrides.path),
                ] {
                    for (name, value) in parameters {
                        lines.push(format!("{side} {location} {name}={value}"));
                    }
                }
                if let Some(status) = &overrides.status {
                    lines.push(format!("{side} status={status}"));
                }
            }
            assert_eq!(
                lines,
                stated.iter().map(|line| (*line).to_string()).collect::<Vec<String>>(),
                "case {case:?}: expected the overrides {stated:?}, got {lines:?}"
            );
        }
    }

    /// RULE: ONE loop makes at most the passes the service states ([`MAX_FOREACH_PASSES`]) —
    /// a collection of the call STOPS there and a literal range past it leaves the template
    /// unrendered — and the whole rendering is bounded beside that: the passes it makes
    /// ([`MAX_LOOP_PASSES`]) and the body each further pass READS ([`MAX_RENDER_WORK`]) are
    /// charged too, so a template a caller stored cannot multiply the work of one request by
    /// the size of a collection it names.
    ///
    /// The rows span the bounds and the case each exists for: a range one element past the
    /// per-loop bound, a range AT it, two sequential loops at it (the bound is per loop, so
    /// both run), a collection of the call past it (which stops at it, and whose rendered
    /// passes are counted), and a loop whose body is large enough that reading it again for
    /// every element passes the work bound.
    #[test]
    fn a_loop_is_bounded_by_the_passes_it_makes_and_the_body_each_one_reads() {
        // (case, the template, whether it renders)
        let rows: &[(&str, String, bool)] = &[
            (
                "a loop over a range one past the passes one loop makes",
                format!("#foreach($i in [1..{}])#end", MAX_FOREACH_PASSES + 1),
                false,
            ),
            (
                "a loop over a range at that bound",
                format!("#foreach($i in [1..{MAX_FOREACH_PASSES}])#end"),
                true,
            ),
            (
                "two sequential loops, each at that bound",
                format!(
                    "#foreach($i in [1..{MAX_FOREACH_PASSES}])#end\
                     #foreach($j in [1..{MAX_FOREACH_PASSES}])#end"
                ),
                true,
            ),
            (
                "a loop whose body is read again for every element",
                format!(
                    "#foreach($i in [1..{MAX_FOREACH_PASSES}]){}#end",
                    "$input.params('absent')".repeat(10_000)
                ),
                false,
            ),
        ];
        let inputs = inputs();
        for (case, template, renders) in rows {
            let actual = rendered(template, &inputs);
            assert_eq!(
                actual.is_ok(),
                *renders,
                "case {case:?}: expected renders == {renders}, got {actual:?}"
            );
        }

        // A collection of the CALL longer than the bound: the loop stops at the thousandth
        // element, which is what the rendered pass count says.
        let payload = format!(
            "{{\"items\":[{}]}}",
            (1..=MAX_FOREACH_PASSES + 1)
                .map(|element| element.to_string())
                .collect::<Vec<String>>()
                .join(",")
        );
        let longer = TemplateInputs {
            payload: Some(payload.into_bytes()),
            ..inputs
        };
        let counted =
            "#set($n = 0)#foreach($i in $input.path('$.items'))#set($n = $n + 1)#end$n";
        let rendered = rendered(counted, &longer);
        assert_eq!(
            rendered.as_deref().ok(),
            Some(MAX_FOREACH_PASSES.to_string().as_str()),
            "case \"a collection one element past the bound\": expected {MAX_FOREACH_PASSES} \
             passes, got {rendered:?}"
        );
    }

    /// RULE: the ARITHMETIC of the language is performed over the numbers a call carries, so a
    /// template folds a count, a sum or an index out of the values it read; and the
    /// collections the language SPELLS (a list, a range, a map) are values a reference may read
    /// through.
    ///
    /// The rows span the operators, where each operand comes from (a literal, a `#set`
    /// binding, a value read off the call, a loop's own position) and the three collections.
    #[test]
    fn the_arithmetic_of_the_language_is_performed_over_the_values_of_the_call() {
        // (case, the template, what it renders)
        let rows: &[(&str, &str, &str)] = &[
            ("a sum of two literals", "#set($a = 1 + 1)$a", "2"),
            ("a difference", "#set($a = 7 - 2)$a", "5"),
            ("a product", "#set($a = 6 * 7)$a", "42"),
            ("a quotient", "#set($a = 9 / 3)$a", "3"),
            ("a remainder", "#set($a = 9 % 4)$a", "1"),
            ("a negation", "#set($a = 3)#set($b = -$a)$b", "-3"),
            // `+` with a string on either side CONCATENATES, which is the Java operator a
            // template reaches for when it builds a key out of parts.
            (
                "a sum where one side is text, which joins them",
                "#set($a = 'x' + 1)$a",
                "x1",
            ),
            (
                "a fold over the values a loop binds",
                "#set($n = 0)#foreach($i in [1..4])#set($n = $n + $i)#end$n",
                "10",
            ),
            (
                "a count of the passes a loop made",
                "#set($n = 0)#foreach($i in [1..5])#set($n = $n + 1)#end{\"passes\": $n}",
                "{\"passes\": 5}",
            ),
            (
                "a condition over a computed number",
                "#if(1 + 1 == 2)yes#{else}no#end",
                "yes",
            ),
            (
                "the size of a list the template spelled",
                "#set($a = [1,2,3])$a.size()",
                "3",
            ),
            (
                "an element of a range the template spelled",
                "#set($a = [2..4])$a.size()",
                "3",
            ),
            (
                "a member of a map the template spelled",
                "#set($m = {'k': 'v'})$m.k",
                "v",
            ),
        ];
        let inputs = inputs();
        for (case, template, expected) in rows {
            let actual = rendered(template, &inputs);
            assert_eq!(
                actual.as_deref().ok(),
                Some(*expected),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
