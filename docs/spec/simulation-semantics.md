# Simulation Semantics — scenarios, mocks, golden traces

> **Status: Normative — under review.** The `lab` is the home of
> simulations and experiments;
> `theorem` is a reserved declaration (§10–§11).
> Lab observes
> every emission once at its source, and `app.<port>` observes only an actual
> App-boundary crossing; discarded
> child emissions are not public App outputs.
> Companion to [execution-model.md](execution-model.md) (virtual time —
> `advance` is defined there, §8) and
> [delivery-semantics.md](delivery-semantics.md) (the journal this doc
> scripts and fingerprints).

The question this doc answers : **how do you specify, exercise and freeze an
app's behavior — before and without touching the real world ?**


## 1. Vocabulary — one word per layer

| Word | Layer | Meaning |
|---|---|---|
| **`lab`** | the App's twin | the never-deployed corpus of the unit's App: direct mocks and scenarios, optional simulation groups, and deferred experiments and theorems. Fragments with the same name merge across the unit's files; it never alters the production graph or its `graph_version` |
| **feature** (Gherkin) | intent | optional business front-end (§8) — never the executable truth |
| **`simulation`** | possibility space | an optional group of mocks and scenarios targeting the unit's App by default, or explicitly with `: App` |
| **`experiment`** | field evidence | the real App run under an external deployment `profile`, with at least one real Connector boundary, in real time (§10) |
| **`scenario`** | region / trajectory | a named slice of that space ; when run, one deterministic trajectory : fixture steps + expectations |
| **fixture** | inside a scenario | **not a first-rank object** — the pre-written outer trace of a Scenario (injections, mock replies, time advances, faults) : the scripted **world-half of the journal** (§2) |
| **expectations** | inside a scenario | the assertions (§5) |
| **`theorem`** *(reserved)* | universal property | a reserved universal-property declaration (§11), not a repeated scenario run |
| **the simulator** | executor | the deterministic runner (virtual clock, mocks, scripted journal) — one, in the runtime |
| **golden trace** | artifact | the run's journal, canonically serialized, byte-frozen (§6) |

The ontology, side by side — production on the left, its twin on the right :

| Production | Lab twin |
|---|---|
| App | Lab |
| Graph | Simulation (closes it) |
| Connector | Mock (replaces its Driver, §5) |
| deployed App + real profile | Experiment |
| a concrete execution | Scenario |
| an observation | Expect |
| Graph + Simulation | ⊨ Theorem (future) |
| Operator | **itself** — pure logic is never mocked : it runs |

```rastok
lab payments {
  mock bank { … }                  // shared by the scenarios below
  scenario happy_path    { … }
  scenario declined_card { … }
  scenario bank_timeout  { … }
}
```

Add `simulation alternate { ... }` inside the Lab when another group needs
its own shared mocks. The default two-level form needs no such group.

The mirror is deliberate :

| Graph side | Simulation side | Reading |
|---|---|---|
| graph | simulation | the declared machine vs. its possibility space |
| Connector boundary | mock | possible behavior of the external system |
| source Connector output | injection | the world sends an envelope into the graph |
| handler guard | expectation predicate | the graph reacts vs. the scenario observes |
| runtime world | fixture | the recorded world-half, written in advance |

Read it as a mirror rather than as a separate test framework : the graph
declares the machine ; the simulation declares the worlds that can surround it.
Shared mocks define common Connector behavior ; each scenario selects a
concrete slice of inputs, time, faults and expectations. Running that scenario
yields one deterministic trace.


## 2. The fixture IS the journal's world-half

The journal-relative contract says `run = f(graph, journal)`, and the journal
has two halves : what **the graph** did (transaction records) and what **the
world** did (inbound, dated supervision decisions, outbound outcomes). In
production the world-half is *recorded* ; in simulation there is no world —
**the fixture plays its role, written in advance** :

| Fixture step | Plays | Journal record produced |
|---|---|---|
| `orders.out = { … }` | the world sends | **INGRESS** (fixture-owned `inbound_seq`) |
| `advance duration("30s")` | time passes | the dated decisions (the sweep, execution-model §8) |
| `mock … { on in … }` | the mock Outbound Driver answers | the **EGRESS closures** |
| `crash node` / `restart node` (deferred) | the process dies | volatile truncation + recovery |
| `expect …` | *(nothing — pure observation)* | *(none)* |

**The same-shape contract** — what makes golden traces mean anything :

> A simulated run produces a journal of the **same shape** as a production
> run. A mocked call still writes its real EGRESS records (`open` with key
> and digest, `closed` with the mock's reply) ; the reply enters through the
> Connector's normal response path (trigger `p:in`, parent = the request).
> The mock replaces the Driver, **not the bookkeeping**.

Mock composition uses the same categorical boundary as production. The Lab
registers one mock factory for each exact Connector contract id used by the
plan, proves its required roles through `RuntimeDrivers`, and reuses that
Contract's pure plan-bound request framing and scheduler-terminal projection.
Only the external interaction is replaced. Consequently a
mock cannot change contract identity, skip binding, choose a different request
digest, weaken a port type, construct an envelope, or write a journal record. One
simulation may mock several Connectors with different Contracts; this does not create a second
machine or a second plan.

Deployment selection of a named physical implementation does not select a Lab
model. Simulation uses its own explicit scripted registry and the same checked
Contract. The catalogue reports physical and Lab bindings separately. A Lab
binding alone does not enable every authored action: an HttpServer `respond`
Node may remain silent beside the simulated flow, but source injection still
requires `ack`. No response model is inferred from a successful binding.

**Executable Contract, not physical Driver** (D-2026-09-09-3). Checking needs
the Contract's types and rules; simulation additionally needs an effectless
exchange model; real execution needs a physical Driver. Pure framing and
deterministic protocol rules belong to the shared Contract implementation,
not to a socket dependency. A missing physical Driver must not block an
available Lab model. Conversely, a bag of mocked outputs cannot make an
unknown Contract or unsupported exchange profile executable.

All four HTTP/WebSocket Contracts have effectless role bindings. Binding alone
does not prove a complete scripted protocol: outgoing Process, File and
HttpClient Calls execute their mocks; `HttpServer` **ack** executes decoded
source injections; source `respond` and WebSocket Session scripting remain
named gates.
A `mock` declared on a Connector whose Session scripting is still a named
gate refuses at check with `E-CHECK-DEFERRED`; it is never accepted and
then ignored.
HttpClient's mock seals the resolved method, URL, lossless headers, body and
idempotency material before the ordinary EGRESS open. HttpServer's Lab
proposes an inbound draft and returns a terminal only after committed acceptance.
Neither needs the physical networking features.

Driver conformance is separate evidence. The inbound Call/Session batteries
and real H1/H2/H3/WebSocket tests qualify correlation, decoding, authentication,
bounded transport and acknowledgements. A decoded Lab injection bypasses the
wire decoder; it cannot demonstrate that malformed JSON, failed authentication
or an excessive HTTP body was refused before admission.

Two-mode equivalence, stated journal-relative : *same world-half and logical
timeline in → byte-identical **causal cores** out*
(delivery-semantics §1 : a record = causal core + observation annotations ;
`committed_at` is an annotation outside the comparison, while a handler's
explicit `now()` observation is causal key 39). This makes the claim
**checkable against production** : fingerprint a prod slice's causal cores and
compare them to the bridge-generated scenario's.

**Boundaries** :
- **Scope is the unit's Lab.** One logical Lab may be split across
  same-named source fragments. Its name is independent of the App name.
  Direct scenarios use the Lab name as their effective simulation name.
  An explicit `simulation name { ... }` groups another mock configuration;
  `: app`, `: App` and the App graph's declared name all select the unit's
  App. Other targets refuse with `E-SIM-TARGET`: closing a sub-graph needs
  a birth recipe for inputs arriving mid-lineage. Until that recipe is
  specified, wrap the sub-graph in an App. Mock and port references resolve
  in the unit's namespace: App children directly and composed children by
  their root-relative path, for example `mock sessions.codex`.
- **Injection at inbound only** : envelopes are injected at source-Connector
  outputs (`orders.out = …`) — born through the root recipe, clean lineage.
  Mid-graph injection is a **compile error** (it would fabricate an envelope
  with no lineage and no id recipe). To unit-test one operator, wrap it in a
  small App with a declared public input or a modeled source Connector.
  App input injections (`app.in = …`) use the separate public-input seam.
- **Observation anywhere** : `expect` may target any port, read-only.
- **Steps run sequentially, each drains to a stable state**
  (execution-model §8) — an expectation never reads an in-between.
  Interactive stepping preserves the batch world's order: drain ready Execution
  transactions, retain outbound acknowledgements, then offer the next scripted
  ingress. A Session with a just-retained opening or frame is not yet at rest
  just because no Operator is ready; confirm a no-progress world poll before
  advancing to the next authored action. Pausing does not offer frames by itself.
  A poll report retained during an advance still reaches its observer, but
  responses whose consequences have already drained do not count as new
  progress or consume a debugger Step.

### 2.1 Executable source model — HttpServer ack

`listener.out = value` supplies a **decoded** request, type-checked against
the resolved `out` pin (`string`, `array<byte>` or `variant` for JSON). It scripts a
successful fixed ACK, not a physical socket write. No `mock listener` is
needed. The fixture may supply `meta.ext` explicitly; absent HTTP metadata is
not invented. `meta.app` and `meta.sys` remain forbidden fixture writes.

The source path and sequence enter the ordinary `IngressProposal`.
`RuntimeDrivers` proves ownership; Execution admission reserves every destination
and commits INGRESS before the Lab receives the `InboundCallId`. The Lab
then reports `Completed { status: 202 }`; the core commits the ordinary
correlated `l:reply` transaction and `exit`. `expect listener.out` reads the
INGRESS root once, including when the explicit disposition is `nothing`.
No EGRESS Call or extra root is manufactured for the acknowledgement.

There is one retained world-side proposal and one terminal slot. Under
pressure, neither changes identity nor acknowledges. If the current injection
cannot settle, the sequential scenario reports pending admission and does not
skip to the next authored action. A refused proposal produces no source
observation or terminal. Source `exit` cannot be injected directly; Operator
ports, outgoing Connector outputs and unmodeled source modes refuse at check.

The fixture [lab-http-source.rkg](../../crates/rastok/tests/fixtures/lab-http-source.rkg)
executes without network features and without any App input. Its Lab changes
neither the production package nor its semantic hash. The separate real
HttpServer conformance tests exercise pre-admission protocol refusals; no
`expect refused` syntax or raw HTTP injection is introduced here.

## 3. Syntax — the graph's own grammar, mirrored

Top-level `val`s belong to the compilation unit and are visible in mock
Dispatch, fixture data and metadata, expectation predicates and `advance`
durations. For example, `val bob_session = "22222222222222222222222222222222"`
may supply both `meta.ext.session_id = bob_session` and its assertion.
Graph/Node bindings do not escape into the Lab; mock-handler `val`s stay local
to their Dispatch. This adds no `val` declarations to `lab`, `simulation` or
`scenario` bodies. Constants used only by the Lab never enter the production
plan or hash; substituting the same scalar literals preserves scenario traces.
Unit constant ordering, type and annotation limits are defined in
[grammar.md, References](grammar.md#references--rastok-expressions-without-interpolation).

A simulation is *"writing the graph's possible worlds, in the graph's
language"*. Almost every simulation construct is an existing graph
construct :

```rastok
// INJECTION = the emission syntax (an inbound emission, scripted)
orders.out = { meta.ext.user_id = "alice", data = { kind = "message" } }

// MOCK = a scripted stand-in whose body is HANDLER grammar — nothing new
mock bank {
  on in where data.attempt == 0 {
    after duration("12s")                                       // ← the ONE addition : dated emission
    out = { data = { status = "charged" } }
  }
  on in { out = { status = "charged", deduplicated = true } }   // §4 : a data record
}
// never answer  = { out = nothing }   → the Connector's `timeout` machinery works
// typed outcome = { exit = PaymentDeclined { reason = "policy" } }

// EXPECTATION = a guard head, read in the mirror
expect ledger.in where data.status == "settled"
//  on   ledger.in where …   → the graph REACTS
//  expect ledger.in where … → the scenario ASSERTS
```

Only ~six words are simulation-specific : `simulation`, `scenario`, `mock`,
`expect`, `advance`, `after`. Everything else — `on`, `where`, `out =`,
ordinary port assignments, `nothing`, the braced builder, Rastok
expressions — is the language the developer
(and the generating LLM) already speaks.


## 4. The braced value — `{ … }`, classified once

In **any envelope position** (handler emissions, fixture injections, mock
replies) a braced value is classified ONCE by its top-level roots
(D-2026-08-09-1) :

- **No reserved root** → a DATA RECORD : `{ status = "charged" }` builds a
  fresh `struct` payload (replacing `data` entirely) ; heritable metadata
  stays the input's (inbound defaults in fixtures).
- **Only reserved roots** (`data`, `meta`) → the ENVELOPE
  form : `{ meta.ext.user_id = "alice", data = { kind = "message" } }`
  patches or builds the envelope itself ; a whole-`data` assignment makes
  the data fresh (`out = { data = "hello", meta.ext.content_type = "text/plain" }`
  is the non-struct spelling).
- **A mix** → `E-BRACE-MIXED`, never a silent reinterpretation. Business
  fields named `data` or `meta` take the explicit escape
  `data = { … }`.

In the envelope form, the whole `data` value is checked against the port's
payload type. This includes a struct port: `{ data = data; meta.app.tag = "copy" }`
copies the input payload and sets the tag on the emitted envelope.

`{}` is the empty record ; the exact re-emission of the current envelope
is `.` (`out = .`).


## 5. Mocks and expectations — the fine rules

### 5.1 Mocks

A mock sees the value the graph sends. A Process JSONL stdout or a schemaless
HttpClient JSON response runs the mock's output through the wire codec:
objects reach the graph as maps, including nested objects. A declared HTTP
response schema still gives the mock its decoded type. Testing a value
supplied exclusively by schemaless JSON outputs with `is` cannot establish
a struct; use `as? T` to read its fields. This also applies to a real JSON
WebSocket output; it does not provide a WebSocket Session mock.

- The `on …` clauses inside a `mock` are **Lab Driver-script syntax**. They
  describe how the simulated external peer answers a Connector request; they
  are not handlers owned by the Connector, are not part of the application
  graph, and are not transported as `Dispatch` in the plan package.
- **Three mock scopes, nearest wins:** Lab defaults apply to its direct
  scenarios and explicit simulations. A simulation replaces a Lab mock
  for the same Connector; a scenario replaces either inherited mock.
  Each override replaces the whole mock, not individual branches.
  Duplicate mocks or scenario names at one level refuse with
  `E-DUP-LAB-IDENTITY`. Simulation names are unique within the Lab, and
  an explicit simulation cannot take the Lab name when direct scenarios
  already use it. Same-named Lab fragments merge before these checks.
- **First match in text order** ; a bare `on in { … }` is the catch-all.
- A selected mock clause may use recursive closed/open `match` and pure
  `val` prefixes. Only the selected path evaluates; a fault does not try a
  later arm or mock clause. The canonical one-predicate/empty-fallback
  filter keeps the same first-matching-clause semantics as `where`.
  For a Call, each possible leaf is either explicit silence or a complete
  response with exactly one final `exit`. A resident Process Session may
  emit zero or more frames without ending the resource; an optional `exit`
  is unique and last. Exits from different arms are never added
  together. This executable Lab syntax is not a package feature: the Lab
  never enters the production plan or its identity. Multi-emission and Loop
  manager commands in mocks remain named deferrals.
- **An uncovered outbound call fails the scenario, loudly** — a call reaching a
  mock with no matching branch, or a Connector with no mock at all, prints
  the request (node, key, digest, data) and fails. Wanting silence is
  *written* : `mock bank { on in { out = nothing } }`. No guessed defaults —
  this is what keeps failure-space coverage (§7) honest.
- **Every mock output is compile-checked** against the resolved type of
  that Connector port. One mock completion may emit several ports
  atomically, exactly like the real boundary.
- **Every Call mock branch is checked against the Contract's Call
  cardinality.** For the terminal case the branch emits, each frame port
  must receive exactly the frames the Contract declares for that case: a
  port produced *exactly once on* that case is assigned once, a port not
  produced on that case is not assigned. `port = nothing` assigns no
  frame. A violation refuses at check with `E-CONTRACT-REQUIRED`. A
  terminal that the source does not spell as a case constructor is
  checked at execution, where the same violation faults the scenario and
  names the case and the port.
- **Deterministic and stateless** : a mock is a pure function of the
  request envelope ; `after <duration>` joins the dated-events queue (swept
  by `advance`). A Loop that needs distinct scripted attempts carries the
  attempt in its explicit `next` state (sim 3); there is no hidden mock or
  `meta.sys` counter. A per-mock invocation counter remains an open point,
  admitted only if a real case demands it.
- Sources need no mock (the fixture injects) ; only calling Connectors do.
- **A mock reply belongs to the instant of its Call.** A mock answer
  without `after` is part of the drain of the logical instant at which
  its Call opens: it is delivered before virtual time moves to the next
  dated event of the same `advance`. One `advance duration("20s")` and
  four `advance duration("5s")` therefore give the same deliveries.
  `now()` in a Call mock observes the civil timestamp `origin + logical
  instant` at that opening. For a Retry attempt it is the timestamp of that
  attempt, wherever the scenario's `advance` steps stop.

`Process(service)` uses the same retained Session open/write/terminal fold as
the real child. The initial input evaluates once and later inputs keep the
resource. A pending terminal cannot overtake earlier frames. `now()` is not
available in Session mock bodies: the write intent has no exact retained
firing time, and an epoch or wall-clock substitute would invent a fact.
A ready Session mock reply is admitted and its consequences drained at the
logical instant of the input it answers, before the next dated event. One
large advance and smaller advances therefore handle those replies at the
same instants, including downstream handlers that observe `now()`.
Unsolicited/delayed service-world actions and system-close acknowledgement
scripts remain named limits. An input such as `quit` can have an explicit
mock `Exited` answer; otherwise a silent system close settles unknown under
the authored Closing policy. See [Process service](../architecture/process-service.md).

### 5.2 Expectations

**The window rule** : an *action step* (injection, `advance`,
`crash`/`restart`) opens a window ; the `expect` lines that follow read **the
deliveries of that window**, without consuming it :

```rastok
orders.out = { … }               // ACTION → window ①
expect pay.in where …            // reads window ①
expect pay.exit == nothing          // reads the SAME window ①
advance duration("30s")                      // ACTION → window ②
expect ledger.in where …         // reads window ②
```

**Five assertion forms, with exact counts:**

| Form | Meaning in the current window |
|---|---|
| `expect app.out` | Exactly one delivery |
| `expect 3 app.out` | Exactly three deliveries |
| `expect app.out == nothing` | No deliveries, equivalent to `expect 0 app.out` |
| `expect app.out == value` | Exactly one delivery equal to the value; a positive prefix count replaces one |
| `expect 3 app.out where predicate` | Exactly three deliveries whose predicate is true; the default count is one |

The count is a nonnegative 64-bit integer. An explicit nonzero count with
`== nothing`, or zero with another equality value, refuses at Check with
`E-EXPR`. Zero with `where` requires no matching delivery. A missing filter
counts every delivery. An evaluation fault fails the expectation, including
one expecting zero matches; it is not a false predicate.

Equality reuses the ordinary value grammar and the observed port's contextual
type checker: scalars, closed records, tagged constructors, maps, frontends
and envelope values. A payload value compares the whole payload. An envelope
pattern such as `{ meta.ext.session_id = session, data.ok = true }` checks
the types and values of the written fields, without requiring other fields
to be absent. Metadata fields named by the pattern must also match.
At a position typed `decimal`, including a nested field or element, the
Lab compares exact mathematical values just as an expression does.
`.` refuses because an expectation has no input envelope to inherit.

A `where` expression reads `data` at the observed port's type and `meta`.
It must have type `bool` or `variant`; runtime evaluation must yield a
boolean. Counts refer to matches, not necessarily the total window size.
The equality or `where` clause must start on the same line as the port.
Scenario names carry their intent; scenarios and expectations have no
string labels.

- **Every typed source emission is observable once by port.** `app` remains
  the pre-bound identifier for the App Graph, so `app.<port>` means that a
  value actually crossed that declared public boundary. Executor outputs use
  their qualified source path (`pay.exit`, `process.err`, …), whether their
  explicit disposition is another input, an App output, or `nothing`. Lab has
  no RootSink policy, implicit journal sink, duplicated `node: None`
  observation, or synthetic root-error port.
- **Expectation types are source-visible.** When an observed port has no type
  annotation available while the Lab source is checked, its predicate sees
  `data: variant`; structural access then requires explicit `is`/`as`
  narrowing. Pinning the port type gives the predicate that precise type.
  This is a check-time ergonomics rule, never a runtime fallback from an
  unresolved validated-plan port (the latter is categorically forbidden).
- **Supervision is not a port observation.** An Execution fault currently fails the
  scenario; the scenario language has no positive `expect fault` form yet.
  A future supervision slice may add one explicitly, but it must not recreate
  a synthetic `err` producer or graph envelope.
- **Black-box only** : expectations target ports ; Node-local `var` state and
  runtime instance context are not directly assertable — the golden trace (§6) sees
  everything anyway, and scenarios stay robust to internal refactorings.

**M1.4 R6 evidence.** Public scenarios exercise all five lifetime profiles,
fresh generations, nested Graph closure, instance-local join correlation, and
typed join expiry through ordinary App ports; they never inspect a mailbox,
key, generation, or private `var`. A partial join is stable retained state, so
an expectation window may close with no output until a matching injection or
`advance` makes its `within` obligation runnable. The canonical trace remains
the independent structural witness: transaction key 18 exposes the selected
instance reference and key 21 exposes join contributions in declared-port
order.

### 5.3 Civil time in scenarios — `origin`

Virtual time starts at zero. A scenario may declare its immutable civil
`origin` as a constant `timestamp`; omission means the Unix epoch. The
declaration configures the run, is not an authored action, and never enters
the production program's semantic hash. Duplicate, nonconstant or wrongly
typed declarations refuse. `now()` uses this origin; slots remain
epoch-aligned, with the origin converting their bounds to logical instants.

`Calendar` (cron) will also need this absolute anchor:

```rastok
scenario monday_report {
  origin = timestamp("2026-01-05T00:00:00Z")     // virtual t=0 ≡ this civil instant (a Monday)
  advance duration("9h")
  expect report.in where …
}
```

Using `Calendar` in a scenario without a declared `origin` is a **warning**
(your cron fires at instants you did not choose).

Implementation status: Calendar remains outside the executable M1 subset;
the warning specified above is not implemented in M1.

### 5.4 Fault injection

The grammar reserves `crash <node>` and `restart <node>` as explicit
fault-injection actions. Both are named deferrals in the current compiler;
they do not execute. Their node-scoped stopping and recovery boundaries
need a separate execution contract before implementation. Existing core
recovery tests exercise committed journal prefixes independently of this
future authored syntax.


## 6. Golden traces — freezing behavior at the byte

The run of a scenario produces a journal (the three record types). The
**golden trace** is that journal, **canonically serialized** ; its **blake3**
is the behavioral fingerprint, versioned next to the scenario :

```
   scenario ──run──► journal ──canonical serialization──► bytes ──blake3──► fingerprint
   golden/happy_path.rkc  ◄── byte compare ── identical → PASS
                                                different → the RECORD-LEVEL DIFF
                                                (first divergent record, both versions shown)
```

### 6.1 Byte-stability conditions (the honest list)

Byte-identical **iff** :

1. same graph — the canonical `.rkg` hash (the `graph_version` manifest) ;
2. same scenario text (the fixture is the world-half, by construction) ;
3. same normative schema revision (the `meta.sys` Avro schema is
   specification-owned) ;
4. same guest-language, compiler/lowering-profile and `GuestRunner` versions
   (jq / SQL pinned in the manifest) ;
5. **the fingerprint covers the CAUSAL CORE only** — `committed_at` and
   scheduler creation/due instants are observation annotations, journaled when
   useful but outside blake3. The transaction-fixed civil timestamp is sealed
   only when a checked handler can observe `now()`; equivalent Lab execution
   must therefore supply the same origin and logical timeline when observed,
   without waiting in real time;
6. **canonical serialization AND evaluation** — field order = spec schemas;
   fixed unsigned CBOR table keys use table order; struct fields and
   state-delta paths use UTF-8 name order; `app_meta` triples use
   UTF-8 `(zone, field)` order; and Rastok `Value::Map` pairs use the
   key's canonical tagged bytes (so `"b"` precedes `"aa"`);
   the homegrown Rastok expression evaluator guarantees **sorted-key iteration inside
   macros** (`map`/`filter`/`exists` over a map) — iteration order is a
   promise *because we own the evaluator*, so a macro-produced list is
   byte-stable too.

Not in the trace : observability spans, real durations, **SNAPSHOT records**
(derived, non-causal — delivery-semantics §3) — the parallel plane and the
index leave no fingerprint.

### 6.2 The three uses

1. **The net under the expectations** : `expect` checks what you thought to
   assert (a few predicates) ; the trace checks *everything* (thousands of
   facts), at zero writing cost. A refactoring that changes behavior where no
   expectation looks → a trace diff.
2. **The determinism leak-detector** : two runs of one scenario must give the
   same bytes — or nondeterminism escaped (an unsorted map, a hidden clock,
   a violated creation order).
3. **The runtime's conformance suite** : the reference simulations' golden
   traces are derived *by hand from the spec* ; every conforming runtime must
   reproduce them byte-for-byte. This gives the specification executable
   teeth. Regulatory corollary : the trace is
   auditable evidence, and every intended behavior change is an explicit,
   reviewed reference update (**`--save <dir>`**, then commit; the git diff is
   a behavior diff). Never a silent regeneration.

`rastok simulate <file.rkg> --compare <dir>` compares the causal traces of
the Lab scenarios with the stored references, without modifying them.
`--save <dir>` instead creates or replaces those references. The two options
are mutually exclusive; without either, simulation checks the scenario's
expectations only. Neither option supplies the Lab's responses. Each scenario
has its own `<simulation>.<scenario>.rkc` in the selected directory. These
reference traces are not the complete diagnostic recordings used by
`run --record` and `replay`.

The M1 opening CLI labels the two sides as **expected** (stored) and **got**
(current), then prints the retained record kind, input sequence or transaction/
Call correlation. It reports evidence, never guesses which source edit caused
it. Recognized canonical tagged DATA can be displayed as an explicitly named
decoded view; raw bytes remain raw when no such view is available. Classified
programs hide diagnostic values and causal details conservatively because the
stored golden carries no independent annotation table. Comparison still uses
the complete canonical bytes. Text rendering does not change any trace seal.

`rastok new <name>` creates a single `<name>.rkg` containing an ordinary typed
Operator and one Lab scenario. It adds no language construct and never
overwrites an existing file. Hyphens in the filename become underscores in the
Graph/Lab name; directory paths and explicit file extensions are refused.


## 7. The outcome-space checklist — enumerable, therefore checkable

In most languages "test all the outcome cases" is hope. In Rastok the closed
outcome surface of an app is **statically enumerable** :

- every effective output port is **typed** → enum/union cases and
  completion combinations form a finite declared set where the type is
  closed;
- the lifecycle events are a **closed registry** → `l:timeout`, `l:evict`,
  `l:close`, `l:recover`… applicable per node, listable ;
- effects are **declared** → every unconfirmed compensable recovery or
  bounded-Closing cancellation has its typed `OutcomeUnknown` case (an
  `irreversible` is always keyed and resolves by recall), every `compensable`
  its failing-compensation case,
  every retry Loop its `LoopExpired`, every saga its `rollback_failed` ;
- the expression checker already emits its **residual obligations** (bare
  `meta.app` reads, `.orValue()` branches, fallible narrows).

So the compiler can print the checklist, and the simulator can score it :

```
   rastok simulate --coverage
   23 enumerated cases · 14 covered by a scenario · 9 silent :
     hold       : OutcomeUnknown        — no scenario   (compensable, no key)
     settle     : JoinExpired           — no scenario
     pay        : LoopExpired           — no scenario   (retry Loop)
     …
```

This is the **generation compass** for the LLM-assisted workflow (§8) — and
"failure-space coverage" is a number that means something, unlike line
coverage. The property-based layer (obligations → generated inputs,
QuickCheck-style with shrinking, replayable by determinism) is deferred.


## 8. The Gherkin bootstrap — optional, never required

The intended authoring flow (LLM-assisted, model-constrained) :

```
   ① the dev/PO writes INTENT — Gherkin, business words
        Feature: checkout        ⇒ engenders ⇒  a simulation in `lab checkout`
        Scenario: declined card  ⇒ engenders ⇒  scenario declined_card
        Given / When / Then      ⇒ fixture prelude / action steps / expectations
   ② the LLM translates into .rkg scenarios — constrained by the model :
      typed ports, declared effects, enumerated err sets, the §7 checklist
   ③ the LLM fills the checklist (happy paths AND every enumerated failure),
      interrogating the dev only where the answer is business
      (« what SHOULD happen when payment declines after the hold ? »)
   ④ the suite runs byte-deterministic ; golden traces freeze it
```

Classic BDD rots at the glue (step definitions, hand-written, silently
stale). Here the glue layer **does not exist** : the LLM emits `.rkg`
directly, the compiler checks it against the model, the simulator verifies at
the byte. Gherkin remains a *front-end convention* — documented, optional,
with `Background` ↔ a simulation-level fixture prelude, `Scenario Outline +
Examples` ↔ parameterized scenarios, `Tags` ↔
`rastok simulate --tag` — all three are deferred sugar candidates. The
`.rkg` scenario is the only executable truth.


## 9. The prod → fixture bridge

The M1 CLI's `run --record` / `replay [--ui]` preserves and reconstructs
retained facts without the world; it does **not** implement the scenario
extraction described below or re-execute the DSL. Its independent diagnostic
format and privacy limits are specified in
[diagnostic-recording.md](../architecture/diagnostic-recording.md).

Because the fixture is the journal's world-half (§2), replaying a production
incident is a **mechanical projection**, not inference :

| Production journal slice | → | Scenario step |
|---|---|---|
| INGRESS records | → | injections (same envelopes, **same `inbound_seq`** — the injection's optional `seq` clause : `ping.out = { … } seq 105` ; hand-written scenarios omit it and use the fixture counter) |
| dated decisions (`l:*` transactions) | → | the `advance` script — **times rebased** (t₀ = first record, deltas preserved) ; the bridge sets the scenario's **`origin` = the slice's first civil instant**, so window/cron arithmetic is preserved (§5.3, execution-model §9.3) |
| EGRESS `closed(response)` | → | generated mock branches: the external system's real replies, **guarded by the recorded request id** (`on in where meta.sys.id == 0x9f42… { out = … }`) — Lab Driver-script grammar, zero new application machinery |
| EGRESS `closed(timeout)` | → | `{ out = nothing }` (the chrono re-does its work) |
| crash + recovery (visible in the journal) | → | `crash node` / `restart node` (deferred) |

The **slice** is well-defined : the transitive closure of a lineage through
the 3-piece provenance (parent chain + join contributions + per-hop logical
instance addresses).

This table is a *completeness contract on the journal* : every row requires
only data the three record types already carry. The extraction tooling itself
is deferred ; it requires `durability = global` and
**redaction hooks** (a prod slice is real data, personal data included ; the export
anonymizes before becoming a committable scenario).

The product loop this closes : a prod incident becomes a scenario ; the fixed
scenario becomes a golden-traced locked test ; the hardening backlog feeds
itself.


## 10. Experiment — the third pillar of the Lab

An `experiment` runs the **real App** — real Drivers, at least one real
Connector boundary, real time — under an **external deployment profile** :

```rastok
lab checkout {
  simulation payments { mock bank { … } ; scenario accepted { … } }

  experiment payment_sandbox {
    mock notifier { … }               // mocks stay legal for boundaries NOT under test
    scenario accepted { … }           // same scenario / injection / expect grammar
    scenario declined { … }
  }
}
```

The deployment profile is external configuration, not a Lab-body attribute.
This mode remains specified but unavailable in the current compiler.

Rules :

- **Same grammar, one exclusion** : injections and expectations are the
  simulation grammar (deliberate — future scenario reuse/extraction stays
  possible) ; **`advance` is a compile error** inside an experiment.
  Virtual time belongs to the simulation ; an experiment waits in *real,
  bounded* time (the bound is a profile-level knob, deliberately not new
  DSL surface).
- **An experiment, never a proof** : an experiment result is evidence
  about *this run against these external systems* — it is never promoted to a
  universal claim.
- **Inbound reality — an open gap in the experiment contract**: an
  injection is *defined* as a write at a source
  Connector's **output** (§2 Boundaries) — in an experiment this
  exercises the graph but **bypasses the real Inbound Connector Driver**
  (listener, codec, auth, transport). Testing a real *inbound* boundary
  therefore requires either an **external client Driver contract** (the
  scenario drives a real client against the real listener) or a
  **profile-specific lowering** of injections into real requests.
  Neither is specified yet ; until then an experiment's *real*
  boundaries are its outbound/callee sides, and inbound stays
  fixture-driven.
- **Same-shape journal** : an experiment produces a production-shaped
  journal, exploitable for audit, diagnosis and reproduction — which is
  exactly what feeds the bridge (§9) :

```
real experiment failure
  → journal
  → mechanical projection of its world-half (§9)
  → deterministic fixture
  → a new simulation Scenario
  → fix
  → new proof obligations, new experiment run
```

**The assurance chain, explicit** : a (future) Theorem proves the Graph
*under the Connectors' declared contracts* (stdlib.md); an Experiment
checks empirically that the real Drivers and external systems honor those
contracts. Neither layer replaces the other.

## 11. Theorem — declarative, reserved

`theorem <name> { ... }` is a reserved Lab declaration. It expresses
the intent to state a universal property, not to run selected scenarios.
Its admissible behaviors and connection to mock assumptions remain
unspecified; the current compiler reports a named deferral.

**The universal quantifier is intent, not yet semantics.** Today's mocks
are deterministic and scenarios are concrete traces — they do not define
the set « all admissible trajectories ». Before the first theorem can
mean anything, the **admissible-behavior system** must be specified :
the transition system a Simulation closes — input domains (not single
injected values), the mocks' nondeterministic choice points, admissible
sequences and interleavings, fault and timing models, bounds, and the
fairness assumptions under which liveness claims hold. Only then does
`∀ trace` quantify over something. That definition is a prerequisite of the
formalization ladder ; the property language comes after it, not before.

The body is a **reserved surface** : parsed for balance, unspecified until
the admissible-behavior system above is defined and the first mechanically
dischargeable theorem lands (the bounded-Loop example,
[loop.md](loop.md) §15). There is **no
`check` block** : `check` is imperative — an *operation*, not a
declaration. The registers are :

```
declarations : lab, simulation, experiment, scenario, mock, theorem
operations   : simulate, experiment, challenge, prove
```

(`rastok check` remains the CLI's static parse/type/validate command.)

Future results are **epistemically exact** — nothing else is admissible :

| Result | Meaning |
|---|---|
| `proved` | holds over ALL admissible trajectories |
| `proved under assumptions […]` | holds, hypotheses listed explicitly |
| `refuted` | a **minimal counterexample**, exported as a replayable Scenario |
| `no counterexample within bounds` | bounded challenge exhausted its bounds — NOT a proof |
| `unknown` | an opaque frontier (guest program, LLM, external system) precisely identified |

A bounded challenge never yields `proved` — unless the verifier establishes
that the bounds cover the entire state space. An opaque guest program (jq,
SQL) or Connector (`Process`, an LLM service) can be: formalized; abstracted by an
explicit contract ; treated as nondeterministic ; or left opaque with
result `unknown`. An opaque block never produces a false `proved` — but a
theorem may still be proved if it holds **for every possible output** of
the opaque block.

## 12. Non-goals of this doc (deferred, with homes)

- **Mock invocation counter / stateful mocks** — open point, admitted on a
  real case only.
- **Internal-state expectations** — black-box expectations + golden traces
  suffice for now ; revisit only with evidence.
- **`Background` / `Scenario Outline` / `Tags` sugars** — deferred
  candidates (§8).
- **Property-based generation** — deferred ; builds on §7's checklist.
- **Extraction tooling + redaction** — deferred (§9).
- **Simulating the cluster** (multi-host) — deferred until the cluster
  contract exists.


## 13. Conformance obligations

- The reference scenario must produce the complete hand-derived, ten-record
  golden trace.
- Identity vectors must cover all six ids, distinguish the four collision
  cases, and reject boundary-shift and embedded-frame ambiguity using the
  pinned framing in envelope.md §2 (domain byte + u32-LE length prefixes +
  blake3/128).
- Repeating the same scenario must produce byte-identical causal cores.


## 14. Related docs

- [execution-model.md](execution-model.md) — virtual time, the `advance`
  sweep, dated events, the node transaction.
- [delivery-semantics.md](delivery-semantics.md) — the journal (INGRESS /
  TRANSACTION / EGRESS), recovery, and boundary completion.
- [envelope.md](envelope.md) — the id recipe the traces fingerprint ;
  storage form (the trace serializes it).
- [grammar.md](grammar.md) — the simulation grammar productions ;
  expectations are Rastok expression predicates and the absent-field grid applies.
