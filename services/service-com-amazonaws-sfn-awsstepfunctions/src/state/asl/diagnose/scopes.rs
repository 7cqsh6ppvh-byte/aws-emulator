// SPDX-License-Identifier: CC0-1.0

//! What a run reaching a state can count on having been ASSIGNED: the scope analysis
//! behind the undefined-variable diagnostics of [`super`].

use super::*;

/// The most distinct variables one state machine's scope analysis follows through its
/// state graph ([`Scopes`]).
///
/// Following one variable costs one walk of the graph and a definition is
/// caller-sized, so the number followed is bounded like every other dimension of this
/// walk, and the bound is the one the reported list already carries
/// ([`DEFAULT_MAX_DIAGNOSTICS`]). A variable NO state assigns needs no walk at all and
/// is not counted against it: it is out of scope wherever it is read. A variable past
/// the bound is taken to be in scope, so the bound can only leave a warning unsaid,
/// never invent one.
///
/// It is also what fits one state's scope in a single [`ScopeMask`], which is what
/// keeps the analysis from holding the PRODUCT of the state count and the variable
/// count.
pub(super) const MAX_SCOPED_VARIABLES: usize = DEFAULT_MAX_DIAGNOSTICS;

/// The most states the variable-scope analysis visits across ONE diagnosis.
///
/// Following one variable costs one walk of its machine's graph, so the analysis's
/// cost is the PRODUCT of the variables it follows and the states it walks, and a
/// definition chooses both — as it chooses how many machines it nests. The product is
/// therefore spent from ONE budget for the whole diagnosis
/// ([`Diagnosis::spend_scope_visits`]) rather than bounded per machine: the budget is
/// the diagnostics one call reports ([`DEFAULT_MAX_DIAGNOSTICS`]) times
/// [`MAX_ANALYSED_STATES`], which is the largest state graph this analysis walks at
/// all. Past it no further variable is followed, and a variable that was not followed
/// is taken to be in scope, so a spent budget can only leave a warning unsaid.
pub(super) const MAX_SCOPE_VISITS: usize = DEFAULT_MAX_DIAGNOSTICS * MAX_ANALYSED_STATES;

/// The most states of one definition this create-time analysis walks.
///
/// Emulator bound on the ANALYSIS, not on a run: a definition is bounded only at the
/// modelled 1 MiB, which is room for more states than following every variable through
/// all of them is worth, so the walk stops here and says nothing further.
pub(super) const MAX_ANALYSED_STATES: usize = 1_000;

/// Which of the variables one machine's analysis followed a state can count on: one
/// BIT each, at the index [`Scopes::assigned`] records for the variable.
///
/// A set of NAMES per state would cost the product of the state count and the variable
/// count, and a definition chooses both, so a state's scope is a mask: the analysis
/// holds one of these per state and nothing that grows with the names.
pub(super) type ScopeMask = u128;

/// [`MAX_SCOPED_VARIABLES`] variables must fit the mask that carries them.
const _: () = assert!(MAX_SCOPED_VARIABLES <= ScopeMask::BITS as usize);

/// The member a state assigns variables in: "Assign".
pub(crate) const ASSIGN_MEMBER: &str = "Assign";

/// The member a JSONata state's own output is built in: "Output".
pub(crate) const OUTPUT_MEMBER: &str = "Output";

/// The member a JSONata `Task`, `Map` or `Parallel` state builds the document it hands
/// its work in: "Arguments".
pub(crate) const ARGUMENTS_MEMBER: &str = "Arguments";

/// The member a JSONPath state builds the document it hands its work in: "Parameters".
pub(crate) const PARAMETERS_MEMBER: &str = "Parameters";

/// The member a `Map` state projects each of its items through: "ItemSelector".
pub(crate) const ITEM_SELECTOR_MEMBER: &str = "ItemSelector";

/// The member a `Task` state names the role its work is made under in: "Credentials",
/// and the two fields of it — the role itself, and the external id the assume of that
/// role presents.
pub(crate) const CREDENTIALS_MEMBER: &str = "Credentials";
/// See [`CREDENTIALS_MEMBER`].
pub(crate) const ROLE_ARN_FIELD: &str = "RoleArn";
/// See [`CREDENTIALS_MEMBER`].
pub(crate) const EXTERNAL_ID_FIELD: &str = "ExternalId";

/// What was already in scope where a state machine is DECLARED, which its states
/// inherit.
///
/// A QUESTION asked up the chain of enclosing states, never a set copied into each
/// level: a copy per level would hold the caller's variable names once per nesting
/// level, and the nesting is the caller's too.
#[derive(Clone, Copy)]
pub(crate) enum Outer<'a> {
    /// The definition itself: a run has assigned nothing where it starts.
    Nothing,
    /// A machine one state declares: what reaching that state had in scope, which is
    /// its own machine's answer for it.
    State {
        machine: &'a Scopes<'a>,
        state: &'a str,
    },
}

impl Outer<'_> {
    /// Whether the enclosing scope holds `name`.
    pub(super) fn holds(&self, name: &str) -> bool {
        match self {
            Outer::Nothing => false,
            Outer::State { machine, state } => machine.holds(state, name),
        }
    }

    /// Whether SOME run reaching the enclosing state had assigned `name`.
    pub(super) fn may_hold(&self, name: &str) -> bool {
        match self {
            Outer::Nothing => false,
            Outer::State { machine, state } => machine.may_hold(state, name),
        }
    }
}

/// Which variables each state of ONE state machine can count on having been assigned
/// by the time it runs: those EVERY path from the machine's entry point to that state
/// assigns, together with the ones inherited from the state that declares the machine.
///
/// A variable is in a state's scope only when no run can reach that state without
/// having assigned it — which is what makes the ones outside it "possibly" undefined:
/// the read resolves on some runs and not on others. A state no run reaches has
/// nothing but the inherited variables in scope.
///
/// It answers the WEAKER question too ([`Scopes::may_hold`]): whether SOME run reaching
/// the state has assigned the variable, which is what tells a read that resolves on some
/// runs from one that could resolve on none.
pub(crate) struct Scopes<'a> {
    /// Every variable some state of this machine assigns, and which bit of a state's
    /// [`ScopeMask`] answers for it. A variable the analysis did NOT follow — the
    /// enclosing scope already holds it, or the bound or the budget is spent — carries
    /// no bit and is taken to be in scope.
    pub(super) assigned: BTreeMap<String, Option<usize>>,
    /// Per state, which of the followed variables every run reaching it has assigned.
    pub(super) masks: BTreeMap<&'a str, ScopeMask>,
    /// Per state, which of them SOME run reaching it has assigned: the weaker question,
    /// and the one that tells a name no run could have assigned from one a run could.
    pub(super) possible: BTreeMap<&'a str, ScopeMask>,
    /// What this machine is declared inside.
    pub(super) outer: Outer<'a>,
}

impl<'a> Scopes<'a> {
    /// Follow each variable `states` assigns through the transition graph from
    /// `start_at`, with `outer` already in scope.
    ///
    /// Each variable is followed with ONE walk of the graph, from the entry point
    /// along the transitions that do NOT assign it, and each walk is spent from the
    /// diagnosis's own [`MAX_SCOPE_VISITS`] budget, so the analysis holds one walk's
    /// states at a time and costs the same whatever the definition declares.
    pub(super) fn of(
        states: &'a Map<String, Value>,
        start_at: Option<&str>,
        outer: Outer<'a>,
        into: &mut Diagnosis,
    ) -> Self {
        // Which assignment block runs on the way along each transition: the state's own
        // when its work completed, a `Catch` catcher's when it did not, and a `Choice`
        // rule's for the rule that matched. The blocks are held ONCE and the transitions
        // name them by index, so a state with many transitions does not hold its block
        // once per transition.
        let mut blocks: Vec<BTreeSet<String>> = Vec::new();
        let mut graph: BTreeMap<&str, Vec<ScopeEdge>> = BTreeMap::new();
        for (name, state) in states {
            let mut out = Vec::new();
            if let Some(state) = state.as_object() {
                let Assignments {
                    own,
                    caught,
                    chosen,
                } = assignments(state);
                let own_block = blocks.len();
                blocks.push(own);
                let mut held = |of: Vec<BTreeSet<String>>| -> Vec<usize> {
                    of.into_iter()
                        .map(|block| {
                            blocks.push(block);
                            blocks.len() - 1
                        })
                        .collect()
                };
                let caught_blocks = held(caught);
                let chosen_blocks = held(chosen);
                for transition in transitions(state) {
                    if !states.contains_key(transition.target.as_str()) {
                        continue;
                    }
                    let assigns = match transition.assigns {
                        AssignedOnTheWay::Own => Some(own_block),
                        AssignedOnTheWay::Catcher(index) => caught_blocks.get(index).copied(),
                        AssignedOnTheWay::ChoiceRule(index) => chosen_blocks.get(index).copied(),
                    };
                    out.push(ScopeEdge {
                        target: transition.target,
                        assigns: assigns.unwrap_or(own_block),
                    });
                }
            }
            graph.insert(name.as_str(), out);
        }
        // Each walk below visits each state at most once, so one walk costs at most
        // this many visits of the budget; following one variable takes TWO of them — one
        // for the states that reach it unassigned and one for the states some
        // assignment of it reaches.
        let per_walk = states.len();
        let per_variable = per_walk.saturating_mul(2);
        let mut scopes = Self {
            assigned: BTreeMap::new(),
            masks: states.keys().map(|name| (name.as_str(), 0)).collect(),
            possible: states.keys().map(|name| (name.as_str(), 0)).collect(),
            outer,
        };
        // Every variable this machine assigns somewhere. One set per MACHINE, so what
        // this holds is the machine's own text rather than that text once per state.
        let declared: BTreeSet<&String> = blocks.iter().flatten().collect();
        if !into.spend_scope_visits(per_walk) {
            // Nothing can be followed, so nothing this machine assigns is judged.
            scopes.assigned = declared.into_iter().map(|name| (name.clone(), None)).collect();
            return scopes;
        }
        // A machine whose entry point names no declared state has no run to reason
        // about, so no state of it reaches a read with anything assigned.
        let entry = start_at.filter(|start_at| states.contains_key(*start_at));
        let entries: Vec<&str> = entry.into_iter().collect();
        // Where a run can be at all: the states a read of a variable is judged in.
        let reachable = reached_from(&entries, &graph, &blocks, None);
        let mut followed = 0_usize;
        for name in declared {
            // A variable the enclosing scope already holds is in scope at every state
            // of this machine whatever this machine does with it, and one the bound or
            // the budget cannot reach is taken to be, so neither is followed.
            if followed >= MAX_SCOPED_VARIABLES
                || scopes.outer.holds(name)
                || !into.spend_scope_visits(per_variable)
            {
                scopes.assigned.insert(name.clone(), None);
                continue;
            }
            let index = followed;
            followed += 1;
            // Where the variable is NOT yet assigned: every state a run can reach
            // without having taken a transition that assigns it.
            let unassigned = reached_from(&entries, &graph, &blocks, Some(name));
            // And where SOME run has assigned it: every state reachable from the far
            // side of a transition that assigns it, which is the states a run could
            // arrive at carrying the variable.
            let assigned_at: Vec<&str> = graph
                .iter()
                .filter(|(state, _)| reachable.contains(**state))
                .flat_map(|(_, edges)| edges.iter())
                .filter(|edge| {
                    blocks
                        .get(edge.assigns)
                        .is_some_and(|block| block.contains(name))
                })
                .map(|edge| edge.target.as_str())
                .collect();
            let assigned_before = reached_from(&assigned_at, &graph, &blocks, None);
            for (state, mask) in &mut scopes.masks {
                if reachable.contains(state) && !unassigned.contains(state) {
                    *mask |= 1 << index;
                }
            }
            for (state, mask) in &mut scopes.possible {
                if reachable.contains(state) && assigned_before.contains(state) {
                    *mask |= 1 << index;
                }
            }
            scopes.assigned.insert(name.clone(), Some(index));
        }
        scopes
    }

    /// Whether `state` can count on `name` having been assigned by the time it runs.
    pub(super) fn holds(&self, state: &str, name: &str) -> bool {
        match self.assigned.get(name) {
            // A variable this machine assigns and the analysis followed: in scope
            // where every run reaching the state has passed an assignment of it.
            Some(Some(index)) => {
                self.masks.get(state).copied().unwrap_or(0) & (1 << index) != 0
            }
            // One it did not follow, which is taken to be in scope.
            Some(None) => true,
            // One no state of this machine assigns: only the enclosing scope can hold
            // it.
            None => self.outer.holds(name),
        }
    }

    /// Whether SOME run reaching `state` has assigned `name` by the time it runs.
    ///
    /// The weaker question [`Scopes::holds`] asks, and the one that tells a read the
    /// definition leaves with NOTHING to resolve from a read that resolves on some runs
    /// of it and not on others: a variable this machine assigns somewhere upstream of
    /// `state` is one a run can arrive carrying, however many other runs arrive without
    /// it.
    pub(super) fn may_hold(&self, state: &str, name: &str) -> bool {
        match self.assigned.get(name) {
            Some(Some(index)) => {
                self.possible.get(state).copied().unwrap_or(0) & (1 << index) != 0
            }
            Some(None) => true,
            None => self.outer.may_hold(name),
        }
    }
}

/// One transition of a machine's graph as the scope analysis walks it: where it goes,
/// and which of the machine's assignment blocks runs on the way there.
pub(super) struct ScopeEdge {
    pub(super) target: String,
    /// Index into the machine's blocks.
    pub(super) assigns: usize,
}

/// The states one run can reach from any of `entries`, following `graph` — past a
/// transition whose own block assigns `without`, that run has assigned it, so such a
/// transition is not followed.
///
/// `without` `None` makes this the states reachable at all. The walk visits each state
/// once, so it costs one pass over the graph whatever it was entered from.
pub(super) fn reached_from<'a>(
    entries: &[&str],
    graph: &BTreeMap<&'a str, Vec<ScopeEdge>>,
    blocks: &[BTreeSet<String>],
    without: Option<&str>,
) -> BTreeSet<&'a str> {
    let mut reached = BTreeSet::new();
    let mut pending: Vec<&str> = entries.to_vec();
    while let Some(state) = pending.pop() {
        let Some((state, edges)) = graph.get_key_value(state) else {
            continue;
        };
        if !reached.insert(*state) {
            continue;
        }
        for edge in edges {
            let assigned = without.is_some_and(|name| {
                blocks
                    .get(edge.assigns)
                    .is_some_and(|block| block.contains(name))
            });
            if !assigned {
                pending.push(edge.target.as_str());
            }
        }
    }
    reached
}

/// What one state ASSIGNS, by the path the assignment runs on.
///
/// A key written as a JSONPath reference field (`"<name>.$"`) assigns the variable
/// `<name>`, the suffix being how that language spells a value read from a path. A
/// state machine NESTED in this state assigns in a scope of its own, so its states'
/// blocks are not read here.
pub(super) struct Assignments {
    /// The keys of the state's own `Assign` block, which the language evaluates when
    /// the state's work completed.
    pub(super) own: BTreeSet<String>,
    /// The keys of each `Catch` catcher's own `Assign`, in the catchers' own order,
    /// which are evaluated INSTEAD when the work failed and that catcher took over.
    pub(super) caught: Vec<BTreeSet<String>>,
    /// The keys of each `Choice` rule's own `Assign`, in the rules' own order, which are
    /// evaluated for the ONE rule that matched — "you can use Assign in a Choice rule" —
    /// so they are the assignments made on the way along that rule's transition.
    pub(super) chosen: Vec<BTreeSet<String>>,
}

/// The ASSIGNMENT rules of one state: every block of assignments it declares is a JSON
/// OBJECT, and every name it assigns is a name the language admits for a variable.
///
/// "Assign […] store values in variables" is a block of name-to-value members, so a
/// value of any other shape declares no assignment at all, and a KEY the language
/// cannot read as a variable name declares a variable nothing could ever read: both are
/// defects of the submitted definition, reported at the block that carries them. A
/// JSONPath block spells a member read from a path as `"<name>.$"`, so the suffix is
/// dropped before the name is judged, exactly as the scope analysis reads it
/// ([`assignments`]).
///
/// The blocks are the state's OWN, each `Catch` catcher's and each rule of a `Choice`
/// state's own `Choices`, which are the three positions the language declares
/// assignments at — the same three the scope analysis reads them from
/// ([`assignments`]); the member is judged only for a state whose TYPE declares it,
/// since a block written where the type carries no `Assign` is reported as the
/// unsupported field it is.
pub(super) fn diagnose_assignments(
    state: &Map<String, Value>,
    state_type: &str,
    here: &str,
    into: &mut Diagnosis,
) {
    if !state_fields(state_type).contains(&ASSIGN_MEMBER) {
        return;
    }
    let mut blocks: Vec<(String, &Value)> = Vec::new();
    if let Some(block) = state.get(ASSIGN_MEMBER) {
        blocks.push((nested_at(here, format_args!("/{ASSIGN_MEMBER}")), block));
    }
    blocks.extend(nested_assignment_blocks(state, here));
    for (at_block, block) in blocks {
        let Some(assigned) = block.as_object() else {
            into.push(error(
                SCHEMA_VALIDATION_FAILED,
                at(&at_block, ""),
                format!("'{ASSIGN_MEMBER}' must be a JSON object of variables"),
            ));
            continue;
        };
        for name in into.order().names(&at_block, assigned) {
            let declared = name.strip_suffix(".$").unwrap_or(name);
            if !super::is_variable_name(declared) {
                into.push(error(
                    SCHEMA_VALIDATION_FAILED,
                    at(&at_block, ""),
                    invalid_variable_name_message(declared),
                ));
            }
        }
    }
}

/// The blocks of assignments one state declares BESIDE its own `Assign`: each `Catch`
/// catcher's and each rule of a `Choice` state's own `Choices`, paired with where that
/// block is.
///
/// The language declares assignments at three positions — the state's own, a catcher's
/// ("you can use Assign in a Catch block") and a `Choice` rule's ("you can use Assign in
/// a Choice rule") — and the scope analysis reads all three ([`assignments`]), so every
/// rule about a block of assignments is applied to all three: the names it declares
/// ([`diagnose_assignments`]) and, for a JSONPath state, the reference fields it reads
/// them from ([`diagnose_reference_fields`]). The state's OWN block is left to each
/// caller, which reports it among the state's other members and so in the order the
/// definition writes them.
pub(super) fn nested_assignment_blocks<'a>(
    state: &'a Map<String, Value>,
    here: &str,
) -> Vec<(String, &'a Value)> {
    let mut blocks: Vec<(String, &Value)> = Vec::new();
    for member in [CATCH_MEMBER, CHOICES_MEMBER] {
        let entries = state
            .get(member)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for (index, entry) in entries.iter().enumerate() {
            if let Some(block) = entry.get(ASSIGN_MEMBER) {
                blocks.push((
                    nested_at(
                        &element_at(here, member, index),
                        format_args!("/{ASSIGN_MEMBER}"),
                    ),
                    block,
                ));
            }
        }
    }
    blocks
}

/// [`Assignments`] of one state.
pub(super) fn assignments(state: &Map<String, Value>) -> Assignments {
    let names = |block: Option<&Value>| -> BTreeSet<String> {
        block
            .and_then(Value::as_object)
            .map(|block| {
                block
                    .keys()
                    .map(|key| key.strip_suffix(".$").unwrap_or(key).to_string())
                    .collect()
            })
            .unwrap_or_default()
    };
    let blocks_of = |member: &str| -> Vec<BTreeSet<String>> {
        state
            .get(member)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|entry| names(entry.get(ASSIGN_MEMBER)))
            .collect()
    };
    Assignments {
        own: names(state.get(ASSIGN_MEMBER)),
        caught: blocks_of(CATCH_MEMBER),
        chosen: blocks_of(CHOICES_MEMBER),
    }
}

/// Every variable one state can assign, on whichever path it runs: what its OWN
/// fields may read, since the language evaluates a state's assignments — its own, or
/// its catcher's where that catcher took over — before the output they feed.
///
/// Which of them a state the transition LEADS TO can count on is a different question,
/// and the one [`Scopes`] answers per transition.
pub(super) fn assigned_variables(state: &Map<String, Value>) -> BTreeSet<String> {
    let Assignments {
        mut own,
        caught,
        chosen: _,
    } = assignments(state);
    for block in caught {
        own.extend(block);
    }
    own
}

/// Every variable one state's own fields READ: the path from the state to the field
/// that reads it, and the variable's name, each pair once and in the order the state
/// — at `state_at`, in the order `order` says the definition writes it — writes those
/// fields.
///
/// A read is what [`super::variable_references`] reports a state referencing a
/// variable through, so the lint below and `DescribeStateMachine`'s
/// `variableReferences` cannot disagree about what a read is: a `$name` term of a
/// JSONata expression (which the language delimits with `{%` and `%}`) or of a
/// JSONPath reference field (a member whose name ends in `.$`). A state machine NESTED
/// in this state is walked as the states it declares, so its reads are reported under
/// their own names.
///
/// The walk is the one [`walk_fields`] does for every field this module reads, so the
/// path a field is reported at is the same one every other diagnostic about it
/// carries.
///
/// A `Choice` state's own rules are entered member by member rather than as one value
/// ([`choice_rule_roots`]), because WHICH of a rule's members resolves a path is the
/// rule's own fact: a generic descent reads only the reference-field suffix, which a
/// rule's `Variable` and its `*Path` operands do not carry.
pub(super) fn variable_reads(
    state: &Map<String, Value>,
    state_at: &str,
    order: &MemberOrder,
) -> Vec<(String, (String, bool))> {
    let mut found: BTreeSet<(String, String, bool)> = BTreeSet::new();
    let mut roots: Vec<(String, &Value, bool)> = Vec::new();
    for (member, value) in state
        .iter()
        .filter(|(member, _)| !NESTED_MACHINE_MEMBERS.contains(&member.as_str()))
    {
        let at_member = nested_at("", format_args!("/{}", echoed(member)));
        match (member.as_str(), value.as_array()) {
            (CHOICES_MEMBER, Some(rules)) => {
                for (index, rule) in rules.iter().enumerate() {
                    choice_rule_roots(
                        rule,
                        &indexed_at(&at_member, index),
                        MAX_EXPRESSION_DEPTH,
                        &mut roots,
                    );
                }
            }
            _ => roots.push((at_member, value, reads_a_path(member))),
        }
    }
    walk_fields(roots, |path, text, reference_field| {
        let mut names = BTreeSet::new();
        for expression in jsonata_expressions(text) {
            scan_expression(expression, &mut names);
        }
        if reference_field {
            scan_expression(text, &mut names);
        }
        for name in names {
            found.insert((path.to_string(), name, reference_field));
        }
    });
    let mut reads: Vec<(String, (String, bool))> = found
        .into_iter()
        .map(|(path, name, reference_field)| (path, (name, reference_field)))
        .collect();
    order.paths(state_at, &mut reads);
    reads
}

/// The roots one `Choice` rule contributes to [`variable_reads`]: each member of the
/// rule, at its own position, paired with whether the language RESOLVES a path at that
/// member ([`reads_a_path`]) — and the same for every rule nested in its `And`, `Or`
/// and `Not`.
///
/// A rule names the value its comparator tests through `Variable` and reads a second
/// operand through a `*Path` comparator, neither of which carries the reference-field
/// suffix a generic descent reads: entering the rule member by member is what makes a
/// variable named THERE a path the language resolves rather than a literal, exactly as
/// it is at a state's own `*Path` member.
///
/// `depth` bounds the nesting this follows, as every other walk of a caller-shaped rule
/// tree here is bounded.
pub(super) fn choice_rule_roots<'a>(
    rule: &'a Value,
    at_rule: &str,
    depth: usize,
    into: &mut Vec<(String, &'a Value, bool)>,
) {
    let Some(depth) = depth.checked_sub(1) else {
        return;
    };
    let Some(members) = rule.as_object() else {
        return;
    };
    for (member, value) in members {
        let at_member = nested_at(at_rule, format_args!("/{}", echoed(member)));
        match (member.as_str(), value.as_array()) {
            (NESTED_RULE_MEMBER_AND | NESTED_RULE_MEMBER_OR, Some(nested)) => {
                for (index, rule) in nested.iter().enumerate() {
                    choice_rule_roots(rule, &indexed_at(&at_member, index), depth, into);
                }
            }
            (NESTED_RULE_MEMBER_NOT, _) => choice_rule_roots(value, &at_member, depth, into),
            _ => into.push((at_member, value, reads_a_path(member))),
        }
    }
}

/// The member a `Choice` state holds its rules in.
pub(super) const CHOICES_MEMBER: &str = "Choices";

/// The three members of a `Choice` rule that carry rules of their own
/// ([`NESTED_RULE_MEMBERS`] is the same three as the set a rule is judged against).
pub(super) const NESTED_RULE_MEMBER_AND: &str = "And";
/// See [`NESTED_RULE_MEMBER_AND`].
pub(super) const NESTED_RULE_MEMBER_OR: &str = "Or";
/// See [`NESTED_RULE_MEMBER_AND`].
pub(super) const NESTED_RULE_MEMBER_NOT: &str = "Not";

/// Whether the value of the state member `member` is a PATH the language resolves,
/// rather than a literal or an expression it evaluates.
///
/// The two ways the JSONPath half of the Amazon States Language writes a path at a
/// member of a state: the `*Path` family, whose value IS the path the member reads its
/// figure or its document from, and the reference field (`"<name>.$"`), which is how a
/// payload template says that a member it renders is read from one. A `Choice` rule's
/// `Variable` names the value its comparator tests the same way.
///
/// What this decides is whether a `$name` term written there is a variable the language
/// RESOLVES — so a variable nothing in scope assigns is an error rather than an
/// expression that evaluates to nothing ([`diagnose_state`]).
pub(super) fn reads_a_path(member: &str) -> bool {
    member.ends_with(".$") || member.ends_with("Path") || member == CHOICE_VARIABLE_MEMBER
}

/// The member a JSONPath `Choice` rule names the value it tests with.
pub(super) const CHOICE_VARIABLE_MEMBER: &str = "Variable";

/// The query language `declared` names, `None` when the member is absent, or why it
/// is not a query language the Amazon States Language defines.
pub(crate) fn declared_language(declared: Option<&Value>) -> Result<Option<&'static str>, String> {
    let Some(declared) = declared else {
        return Ok(None);
    };
    let Some(named) = declared.as_str() else {
        return Err("'QueryLanguage' must be a string".to_string());
    };
    QUERY_LANGUAGES
        .iter()
        .find(|language| **language == named)
        .copied()
        .map(Some)
        .ok_or_else(|| {
            format!(
                "'QueryLanguage' must be one of {}, and this definition names '{}'",
                QUERY_LANGUAGES.join(", "),
                echoed(named)
            )
        })
}

/// The members a state reads its data through in JSONPath, which a state written in
/// JSONata must not carry: that language reads its data through members of its own
/// (`Arguments`, `Output`, `Items`, a `Choice` rule's `Condition`), so each of these
/// is a field of the OTHER query language.
///
/// These are the JSONPath data-flow members the Amazon States Language declares, as
/// [`super::executable_members`] lists them per state type: the `*Path` family, the
/// payload templates and `Pass`'s static `Result`.
pub(crate) const JSONPATH_ONLY_MEMBERS: &[&str] = &[
    "CausePath",
    "ErrorPath",
    "HeartbeatSecondsPath",
    "InputPath",
    "ItemsPath",
    "MaxConcurrencyPath",
    "OutputPath",
    "Parameters",
    "Result",
    "ResultPath",
    "ResultSelector",
    "SecondsPath",
    "TimeoutSecondsPath",
    "TimestampPath",
    "ToleratedFailureCountPath",
    "ToleratedFailurePercentagePath",
];

/// The members that declare a state machine of their own, walked as one rather than
/// scanned as this state's data.
///
/// `pub(in crate::state)`, not private to this module: every reader that has to descend
/// a definition's nested state lists — the diagnostics here, the one that echoes a
/// document the definition wrote, the one that finds the state an event belongs to —
/// descends the SAME members, so there is one statement of which they are. A member
/// naming ONE machine carries it as an object and `Branches` carries a list of them, so
/// a reader takes both shapes.
pub(in crate::state) const NESTED_MACHINE_MEMBERS: &[&str] =
    &["Branches", "ItemProcessor", "Iterator"];

/// The member a state hands a failure to, whose own `Assign` and `Output` are the
/// only ones the error output is in scope in.
pub(crate) const CATCH_MEMBER: &str = "Catch";

/// The member a state declares the retries of its own work in.
pub(crate) const RETRY_MEMBER: &str = "Retry";

/// The member a retrier and a catcher name the errors they take over in.
pub(crate) const ERROR_EQUALS_MEMBER: &str = "ErrorEquals";

/// The reserved term a JSONata expression reads the error of a caught failure
/// through, which the language scopes to a `Catch`: `$states.errorOutput` holds "the
/// error output" of the state that failed, and only that `Catch`'s own `Assign` and
/// `Output` are evaluated with it in scope.
pub(super) const ERROR_OUTPUT: &str = "$states.errorOutput";

/// The reserved term a JSONata expression reads the state's own outcome through,
/// which the language binds only where there IS one: `$states.result` holds what the
/// state's work produced, so it is in scope in a state whose work produces a result
/// ([`RESULT_STATE_TYPES`]) and on that state's success path — never in a `Catch`,
/// which runs because the work produced no result at all.
pub(super) const RESULT: &str = "$states.result";

/// The state types whose work produces a result, which is what binds [`RESULT`]: a
/// `Task`'s own work, and the per-item and per-branch results a `Map` and a
/// `Parallel` gather. Every other type carries its input through, so there is no
/// result for an expression of it to read.
pub(super) const RESULT_STATE_TYPES: &[&str] = &["Map", "Parallel", "Task"];

/// How the service states a field an expression reads that the expression's scope does
/// not bind: the field is not there to read, so it is reported as the field it named.
///
/// `field` is the whole field expression as the definition wrote it — the reserved term
/// together with the member accessors written after it ([`super::field_read`]) —
/// because that, and not the term it starts with, is what the caller has to change.
pub(crate) fn field_does_not_exist(field: &str) -> String {
    format!("Field '{field}' does not exist.")
}

/// The reserved terms of the state's own outcome that a `member` of a state of this
/// type must NOT read.
///
/// One rule, read off the member and the state's type: a term is reported wherever
/// the language does not bind it, so an expression that could never resolve is
/// refused at validation time rather than at run time.
pub(crate) fn out_of_scope_terms(state_type: &str, member: &str) -> Vec<&'static str> {
    let caught = member == CATCH_MEMBER;
    let mut terms = Vec::new();
    if !caught {
        terms.push(ERROR_OUTPUT);
    }
    if caught || !RESULT_STATE_TYPES.contains(&state_type) {
        terms.push(RESULT);
    }
    terms
}
