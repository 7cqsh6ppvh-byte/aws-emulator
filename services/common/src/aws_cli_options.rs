// SPDX-License-Identifier: CC0-1.0

//! The parts of an AWS CLI command line that are the CLI's own rather than one command group's:
//! how a line's NAMED PARAMETERS are read, and the option that decides what the answer to a call
//! is PRINTED as.
//!
//! # The rule this module implements
//!
//! Several emulated services run a command line a client supplied — a container's `command`, a
//! cluster step's arguments, a notebook hook's script — and such a line reaches a service of the
//! account through the AWS CLI, which "provides direct access to the public APIs of Amazon Web
//! Services" one command at a time. Every command of every group is written the same way: the
//! group, the command, and then NAMED parameters only ("you can specify the parameter value with
//! a space or an equals sign", the AWS CLI's command-structure reference), where a parameter that
//! takes a LIST is written as the words after it and a parameter that takes no value at all is a
//! switch. And whatever the command, the CLI prints the service's answer in one of "the following
//! output formats", which `--output` selects (the AWS CLI's "controlling command output"
//! reference).
//!
//! That reading and that printing are therefore the CLI's, so they live here once rather than per
//! command group: two groups must not read a line differently or print an answer differently.
//! What each group keeps is its own — WHICH parameters its command takes and WHICH call carries
//! it ([`crate::aws_cloudwatch_cli`], [`crate::aws_xray_cli`], [`crate::aws_ssm_cli`],
//! [`crate::aws_sns_cli`]). The two SPELLINGS a parameter's value is written in are read through
//! the one function this workspace has always read them with
//! ([`crate::aws_s3_cli::parameter_of`]), which this reader adds the switch and list forms around;
//! and the format an answer is written in is the one rendering of each of the CLI's two output
//! formats ([`printed_answer`], which [`crate::aws_s3_cli::printed_document`] and
//! [`crate::aws_s3_cli::printed_values`] build their member list's document for and render
//! through).
//!
//! A line this module cannot read as named parameters — one carrying an operand, a parameter with
//! no value after it, or a parameter given twice — is answered `None`, which the caller's session
//! reports as a command it could not run rather than as a call: a line the CLI would refuse must
//! not become a call with a member missing or a member of this emulator's choosing.
//!
//! # The SELECTION a line asks for
//!
//! Beside the format, a line decides WHICH PART of the answer is printed: "`--query` (string) A
//! JMESPath query to use in filtering the response data" (the AWS CLI's reference of the options
//! every command takes). So the answer a command prints is the response document filtered through
//! that expression — which is how a program takes ONE member of a service's answer as a word of
//! its own (`MODE=$(aws ssm get-parameter --name … --query Parameter.Value --output text)`), the
//! form such a program is routinely written in.
//!
//! The expression is a JMESPath query, so it is EVALUATED by the maintained implementation of that
//! query language (`jmespath`) over the response document, exactly as this workspace reads
//! caller-supplied shell text with a shell grammar and caller-supplied SQL with a SQL parser:
//! nothing here interprets the expression itself, and no subset of the language is written out.
//! What it is evaluated over is one service's own answer inside this process — no host file, no
//! other document — and what one evaluation may COST is bounded before the engine is handed
//! anything: the length of the text ([`MAX_QUERY_TEXT_BYTES`]), the size of the SHAPE the engine
//! compiled it into ([`MAX_QUERY_SHAPE_BYTES`], which is what bounds an expression written to
//! duplicate what it selected at every stage), and the values and the text one SELECTION may hold
//! ([`MAX_SELECTED_VALUES`], [`MAX_SELECTED_TEXT_BYTES`]), weighed before the selection is
//! converted or printed. An expression that language does not accept, and one past those bounds,
//! is one the CLI refuses before it makes any call, so a line carrying it is not an invocation this
//! program performs, exactly as a format the CLI does not print is not.
//!
//! # The options that decide nothing about the call
//!
//! The rest of the options every command takes are about PRESENTING its answer to a person at a
//! terminal: "`--no-cli-pager` … Disable cli pager for output", "`--no-paginate` … Disable
//! automatic pagination", "`--no-cli-auto-prompt` … Disable auto prompt mode" and "`--color`
//! (string) Turn on/off color output" (the same reference). A session performing a
//! caller-supplied command line is attached to NO TERMINAL and makes exactly the one call its
//! words name, so each of them decides nothing here — and a line that carries one is still the
//! invocation it writes ([`GLOBAL_SWITCHES`], [`COLOR_PARAMETER`]). A non-interactive program is
//! routinely written with them for exactly that reason, so declining such a line would decline
//! the command a script really runs.
//!
//! What stays outside that set is every option that decides something about the call itself —
//! WHERE it goes (`--endpoint-url`), WHO makes it (`--profile`, `--no-sign-request`), HOW a value
//! is read (`--cli-binary-format`), or what is written INSTEAD of making it (`--version`) — and a
//! line carrying one of those is not an invocation this program performs, as every option a
//! command does not take is not.

use ::std::collections::BTreeMap;

/// What the CLI prints the answer to one call as, which `--output` selects: "The AWS CLI supports
/// the following output formats" — `json`, "the output is formatted as a JSON string", and
/// `text`, "the output is formatted as multiple lines of tab-separated string values" (AWS CLI,
/// controlling command output). Every other format is one this program does not print, so a line
/// asking for it is not an invocation it performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputFormat {
    /// `json`, the CLI's default output format.
    #[default]
    Json,
    /// `text`.
    Text,
}

impl OutputFormat {
    /// The format `written` names, or `None` for one this program does not print.
    #[must_use]
    pub fn of(written: &str) -> Option<Self> {
        match written {
            "json" => Some(Self::Json),
            "text" => Some(Self::Text),
            _ => None,
        }
    }
}

/// The option that names the Region a command's calls are addressed to, as the CLI spells it
/// without its dashes: "`--region` (string) The region to use. Overrides config/env settings".
pub const REGION_PARAMETER: &str = "region";

/// `--output`, the format the answer is printed in.
pub const OUTPUT_PARAMETER: &str = "output";

/// `--query`, the JMESPath expression the answer is filtered through before it is printed.
pub const QUERY_PARAMETER: &str = "query";

/// `--color`, "turn on/off color output", whose published values are the three below.
pub const COLOR_PARAMETER: &str = "color";

/// The values `--color` takes: "`on`", "`off`" and "`auto`" (the AWS CLI's reference of the
/// options every command takes). A session attached to no terminal writes no colour either way, so
/// what the value decides here is nothing — but one the CLI does not take is still a line it
/// refuses.
const COLOR_VALUES: [&str; 3] = ["on", "off", "auto"];

/// The options every command takes that TAKE NO VALUE and decide nothing about the call this
/// session makes ([the module docs](self)): the pager, the automatic pagination and the auto
/// prompt the CLI would apply for a person at a terminal.
pub const GLOBAL_SWITCHES: [&str; 3] = [
    "no-cli-pager",
    "no-paginate",
    "no-cli-auto-prompt",
];

/// Every option above: the ones every command of every group takes here, which a group adds to the
/// parameters of its own command. The three that take no value are [`GLOBAL_SWITCHES`], which a
/// group passes to [`CommandLine::read`] as switches.
pub const GLOBAL_PARAMETERS: [&str; 7] = [
    REGION_PARAMETER,
    OUTPUT_PARAMETER,
    QUERY_PARAMETER,
    COLOR_PARAMETER,
    GLOBAL_SWITCHES[0],
    GLOBAL_SWITCHES[1],
    GLOBAL_SWITCHES[2],
];

/// The switches `switches` plus the ones every command takes ([`GLOBAL_SWITCHES`]), which is what
/// a group hands [`CommandLine::read`]: a line that turns the pager, the pagination or the prompt
/// off is the invocation it writes, whichever command group it belongs to.
#[must_use]
pub fn switches_of(switches: &[&'static str]) -> Vec<&'static str> {
    let mut held = switches.to_vec();
    held.extend(GLOBAL_SWITCHES);
    held
}

/// How long an expression [`ResponseQuery::read`] accepts may be, in bytes.
///
/// THIS NUMBER IS THE EMULATOR'S: the expression is a caller's own text handed to a query engine,
/// so what one line may hand it is bounded here rather than by whatever the engine would accept.
/// Far above any projection a program writes over a response document of these groups, which is
/// one service's answer and holds a handful of members.
pub const MAX_QUERY_TEXT_BYTES: usize = 1024;

/// How large the PARSED SHAPE of an expression may be, as the engine itself renders what it
/// compiled the text into.
///
/// THIS NUMBER IS THE EMULATOR'S, and it is the bound that decides how much WORK one expression
/// may cost — which the text's own length does not. The language can DUPLICATE what it selected in
/// a few characters (a multi-select list of the current node, flattened, piped into another), so a
/// short text can describe a selection that grows by a factor per stage; what grows with every
/// stage is the number of nodes the compiled expression holds, and that is what this bounds.
///
/// It is checked BEFORE the engine is handed anything to evaluate, so an expression past it is one
/// the caller's session reports as a command it could not run rather than one that is evaluated at
/// all. At this size such an expression may hold FOUR duplicating stages and no more (the fifth
/// puts its shape past the bound), so one selection can multiply an answer by at most a small
/// factor — which, with the bound on what one selection may hold ([`MAX_SELECTED_VALUES`]),
/// is what keeps the cost of evaluating a caller's expression bounded. Every projection the CLI's
/// own documentation writes is well inside it — the longest of them about half this size — which
/// the cases below pin.
pub const MAX_QUERY_SHAPE_BYTES: usize = 1024;

/// How many VALUES one SELECTION may hold, and how many bytes of TEXT they may carry together.
///
/// BOTH NUMBERS ARE THE EMULATOR'S: the selection is what the engine materialised out of a
/// caller's expression, so what this module converts and prints is weighed before either is done,
/// and a selection past one of them is not printed at all. They are far above any answer of these
/// groups — a parameter's document, a publish's two members, an identity's three, at most ten
/// parameters — and what they bound is an expression that multiplies a small answer rather than
/// the answer itself.
pub const MAX_SELECTED_VALUES: usize = 10_000;
pub const MAX_SELECTED_TEXT_BYTES: usize = 256 * 1024;

/// The SELECTION one line asks its answer to be filtered to: the JMESPath expression
/// [`QUERY_PARAMETER`] named, read once and applied to the response document
/// ([`ResponseQuery::selected`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseQuery {
    /// The expression as the line wrote it.
    written: String,
}

impl ResponseQuery {
    /// The selection `written` asks for, and `None` for text the query language does not accept,
    /// text past [`MAX_QUERY_TEXT_BYTES`], and an expression whose parsed shape is past
    /// [`MAX_QUERY_SHAPE_BYTES`] — each a line the CLI refuses before it makes any call, so the
    /// caller's session reports it as a command it could not run rather than making a call whose
    /// answer is printed unfiltered or evaluating an expression this module will not spend a run
    /// on.
    #[must_use]
    pub fn read(written: &str) -> Option<Self> {
        if written.is_empty() || written.len() > MAX_QUERY_TEXT_BYTES {
            return None;
        }
        let compiled = ::jmespath::compile(written).ok()?;
        if shape_of(&compiled) > MAX_QUERY_SHAPE_BYTES {
            return None;
        }
        Some(Self {
            written: written.to_string(),
        })
    }

    /// The expression as the line wrote it.
    #[must_use]
    pub fn written(&self) -> &str {
        &self.written
    }

    /// `document` filtered through this expression: what the CLI prints the answer of a call this
    /// selection was asked for from.
    ///
    /// A selection the expression finds nothing for is `null`, which is what that language answers
    /// for a member a document does not carry and what the printer then writes for one.
    ///
    /// `Err` is a selection this module does not print, in the words the CLI's own diagnostic
    /// carries: one the engine answered an ERROR for — an expression that compiles and then asks
    /// something of a value the language cannot do, which the CLI reports and fails the command
    /// over — and one past the bounds above. The expression is compiled again here rather than
    /// held, so this type stays a plain value the call it belongs to can carry; one parse of a
    /// bounded text per printed answer is nothing beside the call itself.
    pub fn selected(&self, document: &::serde_json::Value) -> Result<::serde_json::Value, String> {
        let compiled = ::jmespath::compile(&self.written)
            .map_err(|error| format!("Error parsing parameter '--query': {error}"))?;
        let found = compiled.search(document).map_err(|error| {
            format!("Error evaluating parameter '--query': {error}")
        })?;
        // Weighed BEFORE it is converted, so nothing past the bounds is ever expanded into a
        // document of this process or written into an answer.
        if !within_selection_bounds(&found) {
            return Err(format!(
                "Error evaluating parameter '--query': the selection of '{}' holds more than \
                 {MAX_SELECTED_VALUES} values or more than {MAX_SELECTED_TEXT_BYTES} bytes of \
                 text",
                self.written
            ));
        }
        Ok(::serde_json::to_value(&*found).unwrap_or(::serde_json::Value::Null))
    }
}

/// How large the shape of `compiled` is: the size of the syntax tree the engine built for the
/// expression, as the engine itself renders it — a number that grows with every node that tree
/// holds, which is what [`MAX_QUERY_SHAPE_BYTES`] bounds. Read off the engine's own rendering
/// rather than by walking its tree, so no reading of the language's own node kinds is written
/// here.
fn shape_of(compiled: &::jmespath::Expression<'_>) -> usize {
    format!("{:?}", compiled.as_ast()).len()
}

/// Whether `found` is inside the bounds this module states for one selection
/// ([`MAX_SELECTED_VALUES`], [`MAX_SELECTED_TEXT_BYTES`]).
///
/// The walk holds its own stack rather than recursing, so the depth a caller's expression can
/// reach costs no stack of the thread it runs on, and it gives up at the first value past either
/// bound — including before pushing a collection that would carry it past them, so what this walk
/// itself holds is bounded too.
fn within_selection_bounds(found: &::jmespath::Variable) -> bool {
    let mut pending: Vec<&::jmespath::Variable> = vec![found];
    let (mut values, mut text) = (0usize, 0usize);
    while let Some(held) = pending.pop() {
        values += 1;
        if values > MAX_SELECTED_VALUES || text > MAX_SELECTED_TEXT_BYTES {
            return false;
        }
        if let Some(string) = held.as_string() {
            text += string.len();
        }
        if let Some(elements) = held.as_array() {
            if values + pending.len() + elements.len() > MAX_SELECTED_VALUES {
                return false;
            }
            pending.extend(elements.iter().map(|element| &**element));
        }
        if let Some(members) = held.as_object() {
            if values + pending.len() + members.len() > MAX_SELECTED_VALUES {
                return false;
            }
            for (name, value) in members {
                text += name.len();
                pending.push(value);
            }
        }
    }
    text <= MAX_SELECTED_TEXT_BYTES
}

/// What one line asks of the CLI about its ANSWER: the FORMAT it is printed in
/// ([`OutputFormat`]) and the SELECTION it is filtered to ([`ResponseQuery`], and `None` for a
/// line naming none).
pub type Printing = (OutputFormat, Option<ResponseQuery>);

/// What one line asks of the CLI about its ANSWER — the FORMAT it is printed in and the SELECTION
/// it is filtered to — read in the one place, so no two command groups read either option
/// differently.
///
/// `None` for a line naming a format this program does not print or an expression the query
/// language does not accept: each is a line the CLI refuses before it makes any call, so it is not
/// an invocation any of these commands performs.
#[must_use]
pub fn requested_printing(line: &CommandLine) -> Option<Printing> {
    let output = match line.one(OUTPUT_PARAMETER) {
        Some(written) => OutputFormat::of(written)?,
        None => OutputFormat::default(),
    };
    let query = match line.one(QUERY_PARAMETER) {
        Some(written) => Some(ResponseQuery::read(written)?),
        None => None,
    };
    // The colouring decides nothing about the call or what is written for it, but a value the
    // option does not take is still a line the CLI refuses.
    if let Some(written) = line.one(COLOR_PARAMETER) {
        if !COLOR_VALUES.contains(&written) {
            return None;
        }
    }
    Some((output, query))
}

/// How deeply the printer walks the answer it writes.
///
/// THIS NUMBER IS THE EMULATOR'S: the walk below is recursive, so it is bounded explicitly rather
/// than by the stack of the thread it runs on. Far above the nesting of any response document of
/// these groups, which is one service's own answer and no caller's.
pub const MAX_PRINTED_DEPTH: usize = 64;

/// `document` written in the format `output` selects — the ONE rendering of each of the CLI's two
/// output formats in this workspace.
///
/// A group whose response members are KNOWN states them as a member list and prints them through
/// [`crate::aws_s3_cli::printed_document`] / [`crate::aws_s3_cli::printed_values`], which build
/// their document and render it HERE; this one takes the whole document a group built.
#[must_use]
pub fn printed_answer(document: &::serde_json::Value, output: OutputFormat) -> String {
    rendered(document, output)
}

/// What the CLI prints for one call: `document` filtered through the selection the line asked for
/// ([`ResponseQuery`]), written in the format `output` selects — the ONE printing path of these
/// command groups, so a line that selects part of an answer and one that prints all of it are
/// written by the same renderer.
///
/// `Err` is what the CLI reports about a selection it could not make
/// ([`ResponseQuery::selected`]): the group hands that back as the command's own failure rather
/// than printing an answer the line did not ask for, or nothing, with the status of a success.
pub fn printed_selection(
    document: &::serde_json::Value,
    output: OutputFormat,
    query: Option<&ResponseQuery>,
) -> Result<String, String> {
    match query {
        None => Ok(rendered(document, output)),
        Some(query) => Ok(rendered(&query.selected(document)?, output)),
    }
}

/// `document` written in the format `output` selects, whether it is a whole answer or the
/// selection one was filtered to.
fn rendered(document: &::serde_json::Value, output: OutputFormat) -> String {
    match output {
        OutputFormat::Json => printed_json(document),
        OutputFormat::Text => printed_text(document, MAX_PRINTED_DEPTH),
    }
}

/// `selected` in the CLI's default format: "the output is formatted as a JSON string", pretty
/// printed as the CLI prints it. A selection of nothing at all prints nothing, which is what the
/// CLI writes for a command whose response document has no members.
fn printed_json(selected: &::serde_json::Value) -> String {
    if selected.is_null() {
        return String::new();
    }
    if let Some(object) = selected.as_object() {
        if object.is_empty() {
            return String::new();
        }
    }
    ::serde_json::to_string_pretty(selected).unwrap_or_default()
}

/// `selected` in the CLI's `text` format: "multiple lines of tab-separated string values".
///
/// A string, a number and a boolean are written as themselves; the members of an object are
/// written separated by tabs, by member NAME (which is the order this emulator's own response
/// documents hold their members in, and the order that format writes them in); each element of a
/// list is written on its own line; and a value the service answered nothing for is written
/// `None`, which is what that format writes for one.
///
/// `depth_left` is how many levels further this walk goes: the counter that makes the recursion
/// bounded explicitly, rather than by the stack of the thread it runs on. No response document of
/// these groups reaches it, and past it nothing more is written.
fn printed_text(selected: &::serde_json::Value, depth_left: usize) -> String {
    use ::serde_json::Value;

    match selected {
        Value::Null => "None".to_string(),
        Value::Bool(held) => if *held { "True" } else { "False" }.to_string(),
        Value::Number(held) => held.to_string(),
        Value::String(held) => held.clone(),
        Value::Array(_) | Value::Object(_) if depth_left == 0 => String::new(),
        Value::Array(held) => held
            .iter()
            .map(|element| printed_text(element, depth_left - 1))
            .collect::<Vec<String>>()
            .join("\n"),
        Value::Object(held) => held
            .values()
            .map(|member| printed_text(member, depth_left - 1))
            .collect::<Vec<String>>()
            .join("\t"),
    }
}

/// The NAMED parameters of one command line, in the order they were written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandLine {
    /// The values held per parameter, each under the parameter's own name without its dashes. A
    /// switch holds no value, a parameter holds one, and a list parameter holds the words after
    /// it.
    held: BTreeMap<String, Vec<String>>,
}

impl CommandLine {
    /// What the words of one command line AFTER its group and command name — `words` — ask for,
    /// or `None` for a line this program reads no call out of.
    ///
    /// `switches` are the parameters that take no value ("`--with-decryption` … (boolean)"), and
    /// `lists` the ones that take several ("(list)"); every other named parameter takes exactly
    /// one value, in either of the two spellings the CLI takes it in. A line carrying an operand,
    /// a parameter with no value after it, a list with no element, or any parameter twice is
    /// answered `None`: each is a line the CLI would refuse rather than one it would turn into a
    /// call.
    #[must_use]
    pub fn read<'a>(
        words: impl IntoIterator<Item = &'a str>,
        switches: &[&str],
        lists: &[&str],
    ) -> Option<Self> {
        let mut held: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut words = words.into_iter().peekable();
        while let Some(word) = words.next() {
            // An operand is not a form these commands take: every member of the call is named.
            let parameter = word.strip_prefix("--")?;
            let (parameter, attached) = match parameter.split_once('=') {
                Some((parameter, value)) => (parameter, Some(value.to_string())),
                None => (parameter, None),
            };
            let values = match (switches.contains(&parameter), lists.contains(&parameter)) {
                // A switch takes no value; one written with a value attached is not this
                // invocation.
                (true, _) => {
                    if attached.is_some() {
                        return None;
                    }
                    Vec::new()
                }
                // A list takes the words after it, up to the next named parameter.
                (_, true) => {
                    let mut values: Vec<String> = attached.into_iter().collect();
                    while let Some(next) = words.peek() {
                        if next.starts_with("--") {
                            break;
                        }
                        values.push((*next).to_string());
                        words.next();
                    }
                    if values.is_empty() {
                        return None;
                    }
                    values
                }
                // Every other parameter takes exactly one value: the word after it, or the one
                // attached with an equals sign — both read by this workspace's one reading of the
                // two spellings the CLI takes a value in.
                (false, false) => match crate::aws_s3_cli::parameter_of(word, &mut words) {
                    Some((_, value)) => vec![value],
                    None => return None,
                },
            };
            // A parameter given twice is not an invocation either.
            if held.insert(parameter.to_string(), values).is_some() {
                return None;
            }
        }
        Some(Self { held })
    }

    /// Whether every parameter the line names is one of `taken` — a parameter outside that set
    /// changes what the call is, so a line carrying one is not the invocation at all.
    #[must_use]
    pub fn names_only(&self, taken: &[&str]) -> bool {
        self.held
            .keys()
            .all(|named| taken.contains(&named.as_str()))
    }

    /// The one value `parameter` was given, and `None` for a parameter the line does not name or
    /// gave several values to.
    #[must_use]
    pub fn one(&self, parameter: &str) -> Option<&str> {
        match self.held.get(parameter)?.as_slice() {
            [value] => Some(value.as_str()),
            _ => None,
        }
    }

    /// Every value `parameter` was given, and `None` for a parameter the line does not name.
    #[must_use]
    pub fn many(&self, parameter: &str) -> Option<&[String]> {
        self.held.get(parameter).map(Vec::as_slice)
    }

    /// Whether the line carries the switch `parameter`.
    #[must_use]
    pub fn carries(&self, parameter: &str) -> bool {
        self.held.contains_key(parameter)
    }

    /// The Region the line addresses its call to ([`REGION_PARAMETER`]), and `None` for a line
    /// naming none — addressed to the Region its environment is in.
    #[must_use]
    pub fn region(&self) -> Option<String> {
        self.one(REGION_PARAMETER)
            .filter(|region| !region.is_empty())
            .map(ToString::to_string)
    }
}

/// What a call a SERVICE refused reports, as the CLI words a service's own refusal — the one
/// spelling of that sentence in this workspace ([`crate::aws_s3_cli::store_answered`]).
pub use crate::aws_s3_cli::store_answered as service_answered;

/// The status one of these commands answers when the call was made: "0 -- Command was successful"
/// (AWS CLI return codes).
pub use crate::aws_s3_cli::TRANSFER_SUCCEEDED as COMMAND_SUCCEEDED;

/// The status it answers when the service REFUSED the call: "254 -- The command was successfully
/// parsed and a request was made to the specified service but the service returned an error". It
/// is the status a shell reads, so a program written `if aws xray put-trace-segments …; then …
/// else … fi` takes its other branch on a refusal.
pub use crate::aws_s3_cli::API_SERVICE_ERROR as COMMAND_SERVICE_ERROR;

/// The status it answers when the CLI itself could not carry the command out — no credential to
/// sign with, and an answer it could not print, among them: "255 -- General error".
pub use crate::aws_s3_cli::API_COMMAND_ERROR as COMMAND_ERROR;

#[cfg(test)]
mod tests {
    use super::{CommandLine, OutputFormat};

    /// The words of a command line after the group and the command, as a session hands them to a
    /// program.
    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(ToString::to_string).collect()
    }

    /// One line read with the switch and list parameters below.
    fn read(line: &str) -> Option<CommandLine> {
        let held = words(line);
        CommandLine::read(
            held.iter().map(String::as_str),
            &["with-decryption"],
            &["trace-segment-documents"],
        )
    }

    /// One row of the reading cases: the case, the words after the command, and what each
    /// parameter of the line holds — or `None` for a line no call is read out of.
    type ReadingCase = (&'static str, &'static str, Option<Vec<(&'static str, Vec<&'static str>)>>);

    /// RULE: a command line is NAMED parameters only, each written in either of the two spellings
    /// the CLI takes a value in, where a switch takes none and a list takes the words after it —
    /// and a line that is not written that way is one no call is read out of.
    ///
    /// The rows differ along what the rule generalises over: the spelling of a value, the KIND of
    /// parameter (one value, a switch, a list), how many values a list was given, and the four
    /// forms that are no invocation at all.
    #[test]
    fn the_lines_a_call_is_read_out_of() {
        // (case, the words after the command, what each parameter holds)
        let rows: [ReadingCase; 9] = [
            (
                "a value written as the next word",
                "--name /flint/mode",
                Some(vec![("name", vec!["/flint/mode"])]),
            ),
            (
                "a value written with an equals sign",
                "--name=/flint/mode",
                Some(vec![("name", vec!["/flint/mode"])]),
            ),
            (
                "a switch, which takes no value",
                "--name /flint/mode --with-decryption",
                Some(vec![("name", vec!["/flint/mode"]), ("with-decryption", vec![])]),
            ),
            (
                "a list given one element",
                "--trace-segment-documents {}",
                Some(vec![("trace-segment-documents", vec!["{}"])]),
            ),
            (
                "a list given three elements, up to the next parameter",
                "--trace-segment-documents one two three --region us-west-2",
                Some(vec![
                    ("region", vec!["us-west-2"]),
                    ("trace-segment-documents", vec!["one", "two", "three"]),
                ]),
            ),
            ("an operand, which no command here takes", "/flint/mode", None),
            ("a parameter with no value after it", "--name", None),
            ("a parameter given twice", "--name one --name two", None),
            ("a list given no element", "--trace-segment-documents --region us-west-2", None),
        ];
        for (case, line, expected) in rows {
            let read = read(line);
            match expected {
                None => assert!(
                    read.is_none(),
                    "case {case:?}: expected no call to be read, got {read:?}"
                ),
                Some(expected) => {
                    let read =
                        read.unwrap_or_else(|| panic!("case {case:?}: expected a line to be read"));
                    for (parameter, values) in expected {
                        let held = read.many(parameter);
                        let wanted: Vec<String> =
                            values.iter().map(|value| (*value).to_string()).collect();
                        assert_eq!(
                            held,
                            Some(wanted.as_slice()),
                            "case {case:?}: expected {parameter:?} to hold {wanted:?}, got \
                             {held:?}"
                        );
                    }
                }
            }
        }
    }

    /// RULE: the answer to a call is printed in the format `--output` selects, over the response
    /// document the group built — a JSON string, or its values tab-separated, with a member the
    /// service answered nothing for written as that format writes one.
    ///
    /// The rows differ along the SHAPE of what is printed (an object, a nested object, a list, a
    /// number, nothing at all) and the format asked for.
    #[test]
    fn the_answer_is_printed_in_the_format_the_line_asked_for() {
        let document = ::serde_json::json!({
            "Parameter": {
                "Name": "/flint/mode",
                "Type": "String",
                "Value": "degraded",
                "Version": 3,
            },
        });
        // (case, the document, the format, what is printed)
        let rows: [(&str, ::serde_json::Value, OutputFormat, &str); 5] = [
            (
                "a document whose members are written tab-separated, each level in turn",
                document.clone(),
                OutputFormat::Text,
                "/flint/mode\tString\tdegraded\t3",
            ),
            (
                "one member of it, printed as text",
                ::serde_json::json!("degraded"),
                OutputFormat::Text,
                "degraded",
            ),
            (
                "one member of it, printed as JSON",
                ::serde_json::json!("degraded"),
                OutputFormat::Json,
                "\"degraded\"",
            ),
            (
                "a list, whose elements are written one per line",
                ::serde_json::json!(["one", "two"]),
                OutputFormat::Text,
                "one\ntwo",
            ),
            (
                "a response with no member at all, which prints nothing",
                ::serde_json::json!({}),
                OutputFormat::Json,
                "",
            ),
        ];
        for (case, printed, output, expected) in rows {
            let written = super::printed_answer(&printed, output);
            assert_eq!(
                written, expected,
                "case {case:?}: expected {expected:?}, got {written:?}"
            );
        }
        // A member the service answered nothing for is written the way that format writes one.
        let written = super::printed_answer(&::serde_json::json!(null), OutputFormat::Text);
        assert_eq!(
            written, "None",
            "case \"a member answered nothing for\": expected \"None\", got {written:?}"
        );
    }

    /// RULE: the printer's own walk is bounded by a COUNTER rather than by the stack of the thread
    /// it runs on, whatever it is handed.
    #[test]
    fn the_printer_walks_no_deeper_than_its_bound() {
        let mut deeper = ::serde_json::json!("leaf");
        for _ in 0..=super::MAX_PRINTED_DEPTH {
            deeper = ::serde_json::json!([deeper]);
        }
        // Nothing past the counter is walked, so a document nested deeper than the bound is
        // written down to it and no further — the walk ENDS rather than recursing on.
        let written = super::printed_answer(&deeper, OutputFormat::Text);
        assert!(
            written.is_empty(),
            "case \"a document nested past the bound\": expected the walk to stop, got \
             {written:?}"
        );
        let written = super::printed_text(&::serde_json::json!([["leaf"]]), 1);
        assert_eq!(
            written, "",
            "case \"the walk at its last level\": expected it to write nothing more, got \
             {written:?}"
        );
        let written = super::printed_text(&::serde_json::json!([["leaf"]]), 8);
        assert_eq!(
            written, "leaf",
            "case \"the walk inside its bound\": expected the leaf, got {written:?}"
        );
    }

    /// RULE: `--query` names a JMESPath expression, and what the CLI prints is the response
    /// document FILTERED THROUGH it — so a line selects one member, several members, an element
    /// of a list, a projection over one, or a filtered projection, and what the expression finds
    /// nothing for is printed as the format writes a value answered for nothing.
    ///
    /// The rows differ along what the rule generalises over: the SHAPE of the expression (a
    /// member, a path into a nested member, an index, a multi-select list, a projection, a
    /// filtered projection, a function over one), what it selects (text, a number, a list, an
    /// object, nothing), and the format the selection is printed in.
    #[test]
    fn a_selection_is_the_answer_filtered_through_the_expression() {
        let document = ::serde_json::json!({
            "Parameter": { "Name": "/flint/mode", "Value": "degraded", "Version": 3 },
            "Datapoints": [
                { "Sum": 2.0, "Unit": "Count" },
                { "Sum": 5.0, "Unit": "Count" },
            ],
        });
        // (case, the expression, the format, what is printed)
        let rows: [(&str, &str, OutputFormat, &str); 9] = [
            (
                "one member of a nested object, as text — the form a program takes a value in",
                "Parameter.Value",
                OutputFormat::Text,
                "degraded",
            ),
            (
                "the same selection printed as JSON",
                "Parameter.Value",
                OutputFormat::Json,
                "\"degraded\"",
            ),
            (
                "a member whose value is a number",
                "Parameter.Version",
                OutputFormat::Text,
                "3",
            ),
            (
                "a whole nested object, whose members are written tab-separated",
                "Parameter",
                OutputFormat::Text,
                "/flint/mode\tdegraded\t3",
            ),
            (
                "two members selected at once, which is a list",
                "Parameter.[Name,Value]",
                OutputFormat::Text,
                "/flint/mode\ndegraded",
            ),
            (
                "one element of a list, by index",
                "Datapoints[1].Sum",
                OutputFormat::Text,
                "5.0",
            ),
            (
                "a projection over every element of a list",
                "Datapoints[].Sum",
                OutputFormat::Text,
                "2.0\n5.0",
            ),
            (
                "a projection filtered by a comparison",
                "Datapoints[?Sum>`3`].Sum",
                OutputFormat::Text,
                "5.0",
            ),
            (
                "a member the document does not carry, which selects nothing",
                "Parameter.Missing",
                OutputFormat::Text,
                "None",
            ),
        ];
        for (case, expression, output, expected) in rows {
            let query = super::ResponseQuery::read(expression)
                .unwrap_or_else(|| panic!("case {case:?}: expected {expression:?} to be read"));
            let written = super::printed_selection(&document, output, Some(&query));
            assert_eq!(
                written.as_deref(),
                Ok(expected),
                "case {case:?}: expected {expected:?} for {expression:?}, got {written:?}"
            );
        }
        // A function of the language is evaluated by the engine like every other expression.
        let query = super::ResponseQuery::read("length(Datapoints)")
            .expect("case \"a function over a list\": expected the expression to be read");
        let written = super::printed_selection(&document, OutputFormat::Text, Some(&query));
        assert_eq!(
            written.as_deref(),
            Ok("2"),
            "case \"a function over a list\": expected the count, got {written:?}"
        );
        // An expression that COMPILES and then asks something of a value the language cannot do is
        // a command the CLI FAILS rather than an answer: the caller's session reports what it
        // wrote about it instead of printing a selection nothing made.
        let query = super::ResponseQuery::read("length(Parameter.Version)")
            .expect("case \"a function over the wrong kind of value\": expected it to be read");
        let written = super::printed_selection(&document, OutputFormat::Text, Some(&query));
        assert!(
            written.is_err(),
            "case \"a function over the wrong kind of value\": expected the command to fail, got \
             {written:?}"
        );
        // And a line naming NO selection has its whole answer printed, unchanged.
        let written = super::printed_selection(&document, OutputFormat::Json, None);
        assert_eq!(
            written.as_deref(),
            Ok(super::printed_answer(&document, OutputFormat::Json).as_str()),
            "case \"no selection\": expected the whole answer, got {written:?}"
        );
    }

    /// RULE: an expression the query language does not accept, one past the bound this module
    /// states for the text of one, and one whose compiled SHAPE is past the bound on what one
    /// evaluation may cost, are each no selection at all — so the line carrying it is a line the
    /// CLI refuses rather than a call whose answer is printed unfiltered or an expression this
    /// module spends a run evaluating.
    #[test]
    fn the_expressions_no_selection_is_read_out_of() {
        // An expression written to DUPLICATE what it selected at every stage: a multi-select list
        // of the current node, flattened, piped into the next — the shape whose cost grows by a
        // factor per stage while its text grows by a few bytes, which is what the shape bound is
        // for. Well inside the bound on the TEXT, and refused all the same.
        let amplifying = ["[@,@][]"; 12].join(" | ");
        assert!(
            amplifying.len() < super::MAX_QUERY_TEXT_BYTES,
            "case \"an amplifying expression\": the case has to be inside the text bound to say \
             anything, got {} bytes",
            amplifying.len()
        );
        for (case, expression) in [
            ("an empty expression", String::new()),
            ("a path with a missing step", "Parameter..Value".to_string()),
            ("an unterminated literal", "'Arn".to_string()),
            ("an unclosed filter", "Datapoints[?Sum>`3`".to_string()),
            (
                "text one byte past the bound",
                "a".repeat(super::MAX_QUERY_TEXT_BYTES + 1),
            ),
            ("an expression that duplicates what it selects at every stage", amplifying),
        ] {
            let read = super::ResponseQuery::read(&expression);
            assert!(
                read.is_none(),
                "case {case:?}: expected no selection to be read, got {read:?}"
            );
        }
        // A long expression whose SHAPE is inside the bound is still read: what the bounds refuse
        // is the shape that multiplies, not the length of a name.
        let long_name = format!("Parameter.{}", "a".repeat(600));
        assert!(
            long_name.len() < super::MAX_QUERY_TEXT_BYTES,
            "case \"a long name\": the case has to be inside the text bound to say anything"
        );
        assert!(
            super::ResponseQuery::read(&long_name).is_some(),
            "case \"a long name\": expected the selection to be read, got nothing"
        );
        // And every projection the CLI's own documentation writes is inside the shape bound, so
        // the bound refuses the amplifying shapes and not the queries a client really writes.
        for expression in [
            "Parameter.Value",
            "Parameters[*].Value",
            "Parameters[?Type=='String'].Value | [0]",
            "Stacks[0].Outputs[?OutputKey=='Url'].OutputValue | [0]",
            "MetricAlarms[0].StateValue",
            "PublicAccessBlockConfiguration.[BlockPublicAcls,IgnorePublicAcls]",
            "length(Datapoints)",
            "Reservations[].Instances[].[InstanceType,Platform]",
        ] {
            assert!(
                super::ResponseQuery::read(expression).is_some(),
                "case {expression:?}: expected a selection the CLI's own documentation writes to \
                 be read, got nothing"
            );
        }
    }

    /// RULE: a SELECTION past the values or the text one may hold is not printed at all — the
    /// bound is weighed before the selection is converted, so nothing past it is expanded into a
    /// document of this process or written into an answer.
    #[test]
    fn a_selection_past_the_bounds_is_not_printed() {
        // An answer whose own size is ordinary for a read that pages, and an expression that
        // multiplies it: the stages this one holds are inside the shape bound, so what stops it is
        // the bound on the selection itself.
        let document = ::serde_json::json!({
            "Datapoints": (0..2_000).map(|held| ::serde_json::json!({ "Sum": held }))
                .collect::<Vec<::serde_json::Value>>(),
        });
        let query = super::ResponseQuery::read("[@,@][] | [@,@][]")
            .expect("case \"a multiplying selection\": expected the expression to be read");
        let selected = query.selected(&document);
        assert!(
            selected.is_err(),
            "case \"a multiplying selection\": expected the command to fail rather than print it"
        );
        let written = super::printed_selection(&document, OutputFormat::Json, Some(&query));
        assert!(
            written.is_err(),
            "case \"a multiplying selection\": expected nothing printed, got {written:?}"
        );
        // The same answer selected the way a program does is inside the bounds, so what the bound
        // refuses is an expression that multiplies an answer rather than the answer itself.
        let query = super::ResponseQuery::read("Datapoints[*].Sum")
            .expect("case \"a selection of the answer\": expected the expression to be read");
        let selected = query.selected(&document);
        assert_eq!(
            selected.as_ref().ok().and_then(|held| held.as_array()).map(Vec::len),
            Some(2_000),
            "case \"a selection of the answer\": expected every reading"
        );
        // And a selection whose TEXT is past the bound is not printed either, however few values
        // it holds.
        let document = ::serde_json::json!({
            "Value": "v".repeat(super::MAX_SELECTED_TEXT_BYTES + 1),
        });
        let query = super::ResponseQuery::read("Value")
            .expect("case \"a selection of text past the bound\": expected it to be read");
        assert!(
            query.selected(&document).is_err(),
            "case \"a selection of text past the bound\": expected the command to fail"
        );
    }

    /// RULE: the two options every command takes about its ANSWER are read together, so a line
    /// naming either, both or neither asks for exactly what it wrote — and one naming a format or
    /// a selection this program does not perform is no invocation at all.
    #[test]
    fn the_printing_one_line_asks_for() {
        let read = |line: &str| {
            let held: Vec<String> = line.split_whitespace().map(ToString::to_string).collect();
            super::requested_printing(&CommandLine::read(
                held.iter().map(String::as_str),
                &[],
                &[],
            )?)
        };
        let asked = read("--output text --query Parameter.Value");
        assert_eq!(
            asked,
            Some((
                OutputFormat::Text,
                super::ResponseQuery::read("Parameter.Value")
            )),
            "case \"both options\": expected the format and the selection, got {asked:?}"
        );
        let asked = read("--region us-west-2");
        assert_eq!(
            asked,
            Some((OutputFormat::Json, None)),
            "case \"neither option\": expected the default format and no selection, got {asked:?}"
        );
        for (case, line) in [
            ("a format the CLI prints and this program does not", "--output yaml"),
            ("a selection the language does not accept", "--query Parameter..Value"),
        ] {
            let asked = read(line);
            assert!(
                asked.is_none(),
                "case {case:?}: expected the line to be no invocation, got {asked:?}"
            );
        }
    }

    /// RULE: the options every command takes that decide nothing about the call — the pager, the
    /// automatic pagination, the auto prompt and the colouring a person at a terminal would get —
    /// are read like every other option, so a line carrying them is the invocation it writes; and
    /// a `--color` value the option does not take is still a line the CLI refuses.
    #[test]
    fn the_options_that_decide_nothing_leave_the_invocation_as_written() {
        let read = |line: &str| {
            let held: Vec<String> = line.split_whitespace().map(ToString::to_string).collect();
            let line = CommandLine::read(
                held.iter().map(String::as_str),
                &super::switches_of(&[]),
                &[],
            )?;
            if !line.names_only(&super::GLOBAL_PARAMETERS) {
                return None;
            }
            super::requested_printing(&line)
        };
        // (case, the words, what the line still asks for)
        type PrintingCase = (&'static str, &'static str, Option<super::Printing>);
        let rows: [PrintingCase; 6] = [
            (
                "the pager turned off, as a non-interactive program writes every line",
                "--no-cli-pager",
                Some((OutputFormat::Json, None)),
            ),
            (
                "all three switches beside the options that decide something",
                "--no-cli-pager --no-paginate --no-cli-auto-prompt --output text \
                 --query Parameter.Value",
                Some((
                    OutputFormat::Text,
                    super::ResponseQuery::read("Parameter.Value"),
                )),
            ),
            (
                "the colouring turned off",
                "--color off --output text",
                Some((OutputFormat::Text, None)),
            ),
            ("the colouring left to the CLI", "--color auto", Some((OutputFormat::Json, None))),
            ("a colouring the option does not take", "--color maybe", None),
            (
                // One of the options that DO decide something about the call: a line carrying it
                // is not an invocation this program performs.
                "another endpoint for the call to be addressed to",
                "--endpoint-url https://example.invalid",
                None,
            ),
        ];
        for (case, line, expected) in rows {
            let asked = read(line);
            assert_eq!(
                asked, expected,
                "case {case:?}: expected {expected:?}, got {asked:?}"
            );
        }
        // A switch is a switch: one written with a value attached is not this invocation.
        let asked = read("--no-cli-pager=true");
        assert!(
            asked.is_none(),
            "case \"a switch given a value\": expected no invocation, got {asked:?}"
        );
    }
}
