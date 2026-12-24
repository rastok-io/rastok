# Changelog

## Versions

While the version carries the `-alpha` suffix:

- the third number changes for a corrective release. Every program the
  previous release accepted is still accepted with the same meaning,
  apart from the cases listed in the changelog, and no format changes
  its number;
- the second number changes when the language changes in a way that
  breaks programs, when the package format, the recording format or a
  standard Contract changes its number, or when a milestone opens a new
  capability;
- the first number stays at zero until stability is promised.

The package format, the recording format and each standard Contract
carry their own number. Every changelog entry states them.

## v0.2.1-alpha (24 December 2026)

Plan package 2, diagnostic recording 1 and all standard Contract versions
are unchanged from 0.2.0-alpha.

Thanks to Christoph Beberweil for reviewing the Rust runtime and reporting
the File, retry and cancellation issues below.

### Fixed

- Run `rastok check agent-chat.rkg` from the examples directory without
  adding `./`. A bare App filename now resolves `asset()` paths relative
  to the current directory, with the same checks as an explicit path.
- An idle HTTP keep-alive connection can no longer make a new client wait
  indefinitely for a slot. The hosted HttpServer also shares its connection
  limit across listening ports without reserving slots for unused ports.
- `rastok run --json-logs --record run.rkr` can print its recording summary
  and exit while the log exporter is waiting for another event.
- Commands such as `check`, `simulate` and `replay` no longer panic when
  a reader such as `head` closes stdout. As in 0.2.0, `run` continues to
  process inputs and effects with or without `--record`. A closed pipe
  cannot turn a successful recording or replay into a failed command.
  Other stdout write failures now report an error in `run` too.
- A journal read failure just after a timeout or a Driver response no
  longer strands the Call. Retrying completes it once and keeps the same
  retry schedule as an uninterrupted run.
- If routing a cancellation fails at the drain deadline, retrying the
  deadline now requests cancellation before settlement begins.
- A Call waiting for capacity can no longer start after cancellation.
  For example, a queued file replacement cannot start during settlement
  just because another operation released a worker.
- Retrying a cancellation no longer signals the same process group again
  or queues another HTTP cancellation. A late response still follows the
  ordinary close-once rule.
- The File Driver shares up to eight workers across instances. Calls wait
  for capacity instead of starting unbounded threads or reporting a file
  error when the OS cannot start a worker. On Unix, reading a named pipe
  returns `NotAFile` without waiting for a writer.
- Long-running `rastok run` processes release finished journal work and
  displayed outputs after each successful checkpoint. Pending deliveries,
  Calls, Sessions, Loop and Retry steps survive. Live state can still grow
  with the workload. Recordings, the Lab and the debugger keep their history.
  Rust hosts opt in to live retention separately from taking output batches.
- A fast stdin stream no longer has to end before `run` processes a batch.
  For a single pass-through Operator, this prevents a burst of lines from
  filling its input mailbox before the first output. A slow downstream
  step can still stop the run: sending
  to a full mailbox (1,024 pending messages) fails, as in `echo` with
  a sufficiently fast producer. The CLI polls more often after activity
  and backs off when idle.

### Debugger

- Short links use less horizontal space. The graph keeps the same text and
  node sizes and reserves room for four-digit mailbox counts.
- Long simulations keep one copy of the source index. Stepping updates the
  highlighted lines and their values without rebuilding the whole source pane.
  Every transition remains available in history.

### CLI

- Set `RUST_LOG=rastok=info` to see when `rastok run` starts, stops or
  waits for a File worker. These diagnostics are opt-in and go to stderr.
  With `--json-logs` they use JSON alongside the existing journal events.
  An invalid filter produces a warning without revealing its contents.
  App output, recordings and the embedded build are unchanged.

## v0.2.0-alpha (3 December 2026)

Graphs that could pass `check` and then fail on a missing key, a short array or a bad conversion now have to handle that case.
Keyed instances declare when they close, so a key cannot silently keep state forever.
The string, numeric and lifetime names change together, without built-in aliases.
Use this table to port a 0.1.1 graph, or follow the [worked migration](docs/site/migration.md).

| 0.1.1 | 0.2 | Scope |
|---|---|---|
| `text` | `string` | The Unicode string type. Type declarations, casts and type tests use the same spelling. This rename preserves the semantic hash. |
| `text! { … }` | `string! { … }` | The verbatim reader produces the same literal, including its line endings and indentation. |
| `codec = text` | `codec = string` | HttpClient, HttpServer, WebSocketClient and WebSocketServer keep their `@1` identities. The selected word enters the semantic hash; HTTP and WebSocket framing do not change. |
| `kind = fixed; after = D` | `kind = age; max = D` | Lifetime measured from creation. |
| `kind = tumbling; every = D` | `kind = slot; max = D` | Lifetime bounded by the current time slot. Timer periods keep their spelling. |
| `kind = single_pass` | `kind = once` | One admission. |
| `kind = idle; after = D` | `kind = idle; max = D` | Ends after inactivity. For all three timed lifetimes, `D` must be positive. |
| Instance key without a lifetime | Declare `lifetime` | `persistent` keeps the old behavior. Without a key the lifetime can still be omitted. |
| `xs[i]` without proof of the index | `xs[?i]` | Test the result or use `.orValue(default)`. |
| `m[k]` or `m.name` without proof of the key | `m[?k]` or `m.?name` | A missing key yields null. |
| `x as T` when the cast can fail | `x as? T` | Handle null, or first prove the type with `x is T`. |
| `timestamp(s)`, `duration(s)`, `decimal(s)` on runtime strings | Same call, optional result | Handle absence rather than sending the result to a nonoptional port. |
| `media_type(s)` | Use the string itself | The constructor was removed. The reserved Content-Type field still validates MIME syntax. |
| Required `meta.app.f` without a write on every route | Write `f` on every route, or read `meta.app.?f` if only some routes write it | `E-META-ZONE` if a required read can miss. Even an optional read needs a field the graph writes somewhere. |
| HttpClient `DecodeFailed {}` | `DecodeFailed { message = "…" }` | Supply the message in mocks and exact expectations. The empty constructor is refused with `E-PORT-TYPE`; `data is DecodeFailed` is unchanged. |
| `data is Receipt` on an input fed only by schemaless JSON codecs | `val receipt = data as? Receipt`, then test `receipt != null` | A JSON object arrives as a map, not a declared struct (`E-EXPR`). |
| HttpClient mock emits `out` with `Completed { status = 204 }` or `Completed { status = 205 }` | Emit only `exit = Completed { status = 204 }` or its 205 equivalent | Neither status has a response body (`E-CONTRACT-REQUIRED`). |
| Malformed constant, such as `timestamp("not a date")` | Correct the literal | `E-EXPR` at check, even in a reaction. |
| `uint` holding a 64-bit value | `ulong` | Use `uint` for 32 bits. |
| `number` | `decimal` | Exact decimal with no declared scale; use `as? double` to read an approximate number. |
| `bytes`, `bytes(n)` | `array<byte>`, `array<byte,n>` | Binary data keeps its compact encoding. The wire codec is still called `bytes`. |
| `media_type` declarations | `string` | The reserved Content-Type field is a bounded string, not a separate type. |
| `budget`, `capacity` in `OutputOverflow.reason` | `Budget`, `Capacity` | Enum values keep their spelling in JSON. |
| Lowercase protection levels | `Internal`, `Confidential`, `Restricted` | The spelling of `@sensitive` changes, not its protection or identity. |

### Breaking

- Use the new built-in names. An application may still define a local type alias of its own.
- Recompile source to read it with 0.2. The plan package format is **2**; the CLI does not open format 1 packages. The diagnostic recording format remains **1**. Keep the 0.1.1 binary to replay recordings containing an old plan. All six standard Connector Contracts remain **@1**.
- Declare a lifetime for every keyed Graph, Operator or Connector (`E-LIFETIME-REQUIRED`). Explicit `persistent` preserves the old behavior and hash. Without a key, omission still means a persistent singleton. A timed lifetime must have a positive duration. Retry and Loop delays keep their own spelling.
- Initialize every `var`, even an optional one. If the initializer is missing, `check` points to the declaration and suggests a value of the declared type.
- For a required application metadata read, every incoming route must write the field. `E-META-ZONE` identifies a route that can miss; an optional read still needs a writer somewhere. A required read has its declared type and an existing cast to that type keeps its plan.
- Prove an index, key or plain cast is safe, or use optional access. A malformed constant timestamp, duration or decimal is refused even in a handler. The same constructor on a runtime string returns an optional instead of faulting.
- Choose the width of a numeric field explicitly. The integer types are `sbyte`, `byte`, `short`, `ushort`, `int`, `uint`, `long` and `ulong`; the floating types are `half`, `float` and `double`. A suffixed literal such as `7u` is a `uint` if it fits, otherwise a `ulong`. A declared `uint` refuses `4294967296u`.
- Read a JSON number without a schema as `long`, `ulong` or `double`, in that order, without silent rounding. Declared decimals read the exact token. JSON Schema `number` projects to `double` and `integer` to `long`. Neither schema-driven nor schemaless JSON implicitly converts binary data to or from base64.
- Read a struct from schemaless JSON with `as?` and handle null. If every source of an input delivers schemaless JSON, `check` refuses `data is Receipt` (`E-EXPR`). Use `is` for a value that already carries its declared type.
- Remove `out` from an HttpClient mock branch that completes with status 204 or 205. `check` refuses a body in that branch (`E-CONTRACT-REQUIRED`); keep the terminal response on `exit`.
- Keep the complete Content-Type, parameters included, within 255 Unicode scalar values. The reserved field still checks MIME syntax. An overlong inbound header refuses delivery rather than truncating it.
- Update Process consumers and HTTP mocks. Every graph that declares `ProcessExit` changes hash because it describes the renamed overflow reasons. HttpClient reports an unencodable request or an unreadable response with `DecodeFailed { message: string }`. It names the input and codec, or the rejected output or declared field and expected type, never the rejected value. Exact expectations and mocks must supply the message; case tests and WebSocket outcomes do not change.

### Added

- Use `item in xs` for array membership and `key in m` for map keys. Strings support the exact, case-sensitive predicates `contains`, `startsWith` and `endsWith`. Array concatenation, the iteration macro `exists` and regex matching are not shipped.
- Read a possibly absent value with `[?i]`, `.?field` or `as? T`. Test the result or use `.orValue(default)`, which evaluates the default only when needed. An invocation setting can use a plain `data as T` if every producer supplies `T`.
- Bound a string with `string(max)`. The limit counts Unicode scalar values and applies to literals in unions, array elements and map keys and values, including Lab inputs and expectations. On binary data, `size(b)` counts bytes and `b[?i]` returns a byte or null.
- Choose `decimal` for an exact value of any supported scale or `decimal(p,s)` for a fixed precision and scale. Two fixed decimals with no fixed common type within 38 digits share `decimal` without rounding. Decimal arithmetic is not supported. A JSON string can supply an exact decimal, `long` or `ulong`; malformed and out-of-range inputs refuse.
- Write numeric literals for their destination or the other operand when they fit: `7` and `7u` give the same plan at a `uint` destination. Computed values widen only if every value fits (`int` to `double`, but not `long` to `double`). Operators, ternaries, collections and optional defaults infer a common type. With a declared type each arm, element, map value or fallback is checked against it. For example, `int?` fits `long?`; a list of `int` and `long` fits `array<long>`; different fixed decimals can enter `array<decimal>`.
- Use `as?` for conversions that can lose information, including reads from `variant`. It returns null instead of truncating: `7.5 as? int` is null. A floating destination accepts an exact binary fit or a matching displayed value. Both `4.099999904632568359375` and `0.1` fit `float`. A literal that fits `double` also fits if that double is exact in the narrower type: `0.10000000149011612` fits `float`, but `0.1000000015` does not.
- Use `string(x)` to render a scalar, including decimals, UTC timestamps, durations and enum symbols. Narrow an optional first. Neither a cast to string nor concatenation formats numbers implicitly. A whole port payload may be a timestamp, duration or null. A typed HTTP response can declare UTC timestamp fields.
- Read `instance.key` in its owner's handlers, immutable values and instance-bound Connector settings. A Graph can pass its key through a named value. An ancestor's key cannot be read directly and no key can be assigned.
- Inspect the scenario verdict in the debugger header. Select a failed verdict to go to the first failed expectation.
- Name a lost answer on a finite outbound Call's terminal route or in its first direct handler. In a nested match, `W-MATCH-CATCHALL` distinguishes a wildcard that classifies the reply from one that drops it. The warning does not change the plan.
- Find a keyed persistent Operator that can end its first reaction without writing state or stopping: `W-EMPTY-INSTANCE` suggests a delay or an explicit stop. Without a deadline the empty instance never closes by itself, regardless of its `on stop` handler.

### Fixed

- Compare decimals by value, including inside lists, structs, maps and Lab expectations. Seven, `decimal("7.0")` and `decimal("7.00")` are equal; fixed `19.90` and `19.900` compare equal too. `!=` is the complement. Display, stored values, declared scales and allowed key types are unchanged. An optional unsigned seven equals `7`, but null does not. Computed `int` and `uint` compare in their common type, `long`.
- Keep a binding's declared type through later reads and constant expressions. `val seven: decimal = 7u` is a decimal; without the annotation it is a `uint`. A local `json!` binding remains a `variant` when read with `as?`. A graph-level struct can be a shared fallback, or supply a field directly in an expression.
- Get the same numeric result whether you display, emit or reuse it. Each `float` operation rounds to binary32. Widening to `double` or storing a float in `variant` preserves its displayed value. A port reads its declared type without altering the emitted envelope, its identity or the recorded value.
- Read duration components exactly in every unit and in compound durations. `4.1s` is 4,100,000,000 nanoseconds. A component finer than one nanosecond refuses for a constant or returns null for a runtime string. `duration(string(d)) == d`. A previously misread duration changes the hash if its value contributes to the plan.
- Use a map with optional values in a wider union, or a conditional that selects a collection literal or null for an optional collection. A record built under a struct type test keeps its field types. An envelope may set metadata and carry a declared struct in `data`. A checked struct cast converts numeric fields without loss for both typed records and JSON objects.
- A schemaless JSON mock delivers an object as a map, just like the real Driver. The mock still receives the typed request the graph sends. A nested Graph checks its key against its own declared inputs. A missing `closing` policy points to the finite owner, including the root App, when it contains an outbound Connector.
- Get HTTP/1.1 by default for a cleartext URL; select HTTP/2 alone to request its cleartext preface. A real HTTP 204 or 205 now delivers `Completed` on `exit` without a body on `out`, instead of failing to decode an empty body. Other invalid bodies, including malformed declared timestamps, produce `DecodeFailed` without an `out` frame.
- See which field is missing or mistyped, which metadata integer is out of range, or which child lifetime a Loop cannot prove safe. Conflicting port types use the declared port name even with structurally identical aliases. For a dynamic value that may not fit a bounded string or byte, the error suggests `as?` and handling null, including inside an optional or array. An invalid membership test points to that test within a longer condition.
- The expense-approval example closes a decided request, webhook delivery expires after five idle minutes and agent-http releases a session after two idle hours. Five webhook reference traces change; a rejected payload never starts delivery. The [identity inventory](docs/architecture/language-0.2-identity.md) lists affected hashes and causal traces, including Connector and codec changes.

### Security

- Updated rustls to 0.23.46 to address [GHSA-w44r-93j7-qv28](https://github.com/rustls/rustls/security/advisories/GHSA-w44r-93j7-qv28), [GHSA-c8m5-c952-6cm4](https://github.com/rustls/rustls/security/advisories/GHSA-c8m5-c952-6cm4), [GHSA-h2v8-394m-p7vv](https://github.com/rustls/rustls/security/advisories/GHSA-h2v8-394m-p7vv) and [GHSA-2mjx-qc3c-rqvc](https://github.com/rustls/rustls/security/advisories/GHSA-2mjx-qc3c-rqvc).

### CLI

`rastok -V` and `rastok version` print the same line as `rastok --version`.
`run` accepts stdin lines for the exact string branch of an App input union; it does not parse them as JSON.
The column in `file:line:column` starts at 1 and counts Unicode scalar values, not UTF-8 bytes. The underline uses terminal display cells: `界` takes two, a combining accent adds none, and tabs keep the same stops as in the source.
The terminal renders timestamps in UTC and durations as signed seconds.
`rastok connectors --json` reports `string`, `string_list` and `string_map` in `domain.kind` instead of `text`, `text_list` and `text_map`.

### Rust hosts

Recompile with the new public `rastok-core` names. There are no aliases.
CBOR text encodings and WebSocket text frames do not change.

| 0.1.1 Rust API | 0.2 Rust API |
|---|---|
| `DataType::Text`, `DataType::BoundedText`, `DataType::text_map` | `DataType::String`, `DataType::BoundedString`, `DataType::string_map` |
| `Value::Text`, `ValueKind::Text`, `Scalar::Text`, `EvalValue::Text` | `Value::String`, `ValueKind::String`, `Scalar::String`, `EvalValue::String` |
| `PortDataType::Text` | `PortDataType::String` |
| `ValueDomain::Text`, `ValueDomain::TextList`, `ValueDomain::TextMap` | `ValueDomain::String`, `ValueDomain::StringList`, `ValueDomain::StringMap` |
| `NarrowingFailure::NonTextDiscriminator` | `NarrowingFailure::NonStringDiscriminator` |
| `Lifetime::Fixed`, `Lifetime::Tumbling`, `Lifetime::SinglePass` | `Lifetime::Age`, `Lifetime::Slot`, `Lifetime::Once` |
| `InstanceDeadline::Fixed`, `InstanceDeadline::Tumbling` | `InstanceDeadline::Age`, `InstanceDeadline::Slot` |

In the hosted `rastok` crate, match File and Process setting errors as
`FileSettingsError::PathNotString` and `ProcessSettingsError::{CommandNotString, ArgNotString, CwdNotString, EnvValueNotString}`.
Arrow projections use `ArrowStringKind` and `ArrowType::String`. For compiler output, use `ScalarType::{String, BoundedString}`, `SchemaAnnotationConstant::String`, `FrontendReader::String` and `InstanceLifetime::{Age, Slot, Once}`.

Call `Execution::enable_envelope_views()` before driving execution to inspect individual port deliveries. Without it, App outputs and journal records stay the same, but the host does not retain another history of routed envelopes. The Lab and debugger enable this history, including for recordings.

## v0.1.1-alpha (18 November 2026)

A corrective release. It fixes what the first users of 0.1.0-alpha ran
into, moves several failures from execution to `rastok check`, and makes
the first hour easier: installation, help, editors and the debugger.

A program accepted by 0.1.0-alpha keeps its meaning, apart from the cases
listed under "Programs that `check` now refuses". Some golden traces saved
with 0.1.0-alpha must be saved again. The package format
remains 1, the diagnostic recording format remains 1, and all six standard
Connector Contracts remain at `@1`; no terminal case is added or renamed.

### In short

- **Errors come earlier.** Programs that passed `check` and then failed
  while running are now refused by `check`, with a message that says what
  to change.
- **The debugger keeps up with large graphs.** The graph is drawn once and
  reused; a step no longer redraws it. Links run at right angles, cross
  far less, and meet at the same level where they share a pin.
- **Lab time is consistent.** A mock that answers at once is seen at the
  instant of its request, whether a scenario advances time in one step or
  in several.
- **The language accepts what its types already allow.** Enum values where
  the type is known, empty lists and maps, optional values after a test.
- **Messages speak the language you write.** Types and operators appear in
  source notation, and more refusals say what to do next.
- **Installing is cleaner.** Each command has its own help, the examples
  come at the tag of your binary, and syntax highlighting installs in
  VS Code, Vim, Neovim and Emacs.

### Programs that `check` now refuses

Each of these passed `check` in 0.1.0-alpha and then failed while running.
`check` now refuses it and says why:

- **A mock that cannot be a valid answer.** A mock that ends a Call as
  completed without the answer its Contract requires is refused with
  `E-CONTRACT-REQUIRED`. When the way a mock ends is only known while
  running, it is still checked while running.
- **A route into an input that no handler reads.** An Operator handles
  `storage` only, and the program writes `in -> annunciator`. A bare Node
  name now always means its `out` port as a source and its `in` port as a
  destination, never another port picked from its declarations. The route
  is refused with `E-HANDLER-MISSING`, and the message suggests
  `annunciator.storage`. The same applies to an input read by no handler,
  alone or in a join.
- **A value that JSON cannot carry.** A request whose type has no JSON
  form, for example a struct with a timestamp field, sent to a Connector
  that speaks JSON, never left. It is refused with `E-TYPE-INVALID`, and
  the message gives the path of the field. This includes a tagged union
  inside a frame of a resident Process. A payload typed `variant` keeps
  each Contract's checks and refusals while running, and a request with a
  text-valued field behaves as before.
- **A WebSocket Session mock.** The Lab cannot play one yet, so its answer
  was never delivered. It is refused with `E-CHECK-DEFERRED`. A WebSocket
  declaration without a mock, and scripts of a resident Process, are still
  accepted.
- **A value used after its test was overwritten.** A handler tests a state
  cell, `id is text`, assigns that cell, then emits it where a `text` is
  required: the test no longer holds. This is refused with `E-PORT-TYPE`.
  After the assignment, reads use the cell's declared type again, including
  when it stays optional.

Two more refusals are new:

- **An enum symbol that is also a name in scope** is refused with `E-EXPR`,
  instead of silently meaning one or the other.
- **A very deep expression.** The conversions the compiler adds after an
  `is` test count in the depth limit, which is unchanged. An expression at
  that limit can now be refused with `E-PLAN-DEPTH`; it never surfaces as
  the internal error `E-INTERNAL-PLAN`.

### Golden traces saved with 0.1.0-alpha

Scenarios and their expectations pass as before. Two kinds of saved traces
no longer compare equal with `simulate --compare`:

- **A program that reads a value after an `is` test and uses Retry.** The
  compiler now adds a conversion where the value is read. This changes the
  semantic hash that `check` prints, and every Retry record carries that
  hash. The first divergence names a `retry_protocol` record whose expected
  and found values are the old and the new hash.
- **A scenario where one `advance` crosses several deadlines of a mocked
  Connector.** Each answer is now recorded at the instant of its request,
  so the records come in another order. The first divergence names the
  `kind` of a record.

When the expectations pass and the divergences are of these two kinds,
save the traces again with `simulate --save`. The eight published
reference traces are unchanged.

### Debugger

- **The graph is drawn once.** Node placement and link routes are computed
  when the program opens and reused until its structure changes. Stepping,
  selecting and counters no longer recompute or move the drawing; queue
  counters reserve four digits from the start.
- **Links are easier to follow.** Every link runs along horizontal and
  vertical segments with rounded corners. Long links and return links are
  placed before their tracks are allocated, nested Graphs included, which
  leaves far fewer crossings on the published examples. Node placement
  differs from 0.1.0; ports and routes do not change.
- **Links that share a pin meet at its height**, without a small step
  beside the pin. Their vertical segments stay distinct.
- **No link runs through a Node.** Tracks stay clear of every Node of the
  neighbouring column, including wider Nodes and Nodes with no link there.
- **A queue counter keeps its place.** A link between two neighbouring
  columns keeps room for its counter between the two Nodes.
- **Column gaps follow what they carry.** Nested frames no longer repeat
  the App's outer margins. Text and Node sizes are unchanged.
- **Step always shows something.** A response already consumed by a time
  advance no longer counts as progress, so no click is empty. Batch
  results and reference traces are unchanged.
- **The source follows the current line**, including in optimized builds,
  where a second render used to stop the scroll. Scrolling by hand
  afterwards stays under your control. CI now runs the browser suite on
  both build profiles.
- **Readable size follows the current Node.** In the graph's Readable size
  view, the Node of the current transition is centered at the click and
  after each move along the timeline. Panning by hand holds until the next
  move; Fit graph is unchanged.

### Lab and time

- **A mock that answers at once is on time.** In 0.1.0, inside one
  `advance`, a mock answered only at the end of the advance: a Call could
  time out although its mock replied immediately. A ready answer is now
  delivered before time moves to the next deadline, in simulation and in
  hosted execution.
- **The same holds for a resident Process Session mock.** Its reply
  arrives at the instant of the input it answers. Handlers downstream read
  the same `now()` whether the scenario advances once or in several steps,
  in batch simulation and when stepping in the debugger.
- **`now()` inside a Retry mock** is the time at which that attempt
  started, the scenario's civil origin included, wherever the scenario's
  advances stop.
- **`expect` on a Connector's `exit` with Retry.** The documentation now
  says that it sees the end of every attempt, while the ports downstream
  receive only the final batch.
- **Secrets with a mocked Connector.** The Lab still asks for a synthetic
  secret binding when the Connector is mocked, and the documentation says
  why. A missing deployment environment variable has its own message,
  apart from a version mismatch; neither exposes secret material.

A scenario that passed only because a mock reply arrived at the end of a
large `advance` may now fail. A trace saved for a scenario whose advance
crosses several deadlines must be saved again, as described above. The
published reference traces changed: **none**.

### Language and expressions

Enum values:

- **You can write an enum value.** In 0.1.0, `status = Cancelled` was
  refused. A bare symbol now takes its type from the place it is written:
  a port, a field, a binding, a state cell, a Lab value, or the other side
  of an equality test. It also works where the enum is optional, inside
  lists, nested lists and Lab expectations included, and inside list and
  map literals written to an optional collection. A symbol that no enum
  declares, or that is also a name in scope, is still refused. A place
  that accepts several types does not pick the enum for you. In an
  expression, an enum value cannot yet be joined to a text or converted
  to one, and a text cannot be converted to an enum value. On a JSON
  line, an enum value travels as its name.

Lists and maps:

- **Empty lists and maps.** `[]` and `{:}` take the type of the place they
  go to: a port, a nested field, a state cell, a mock, a Lab assertion.
  Written with no type around, they hold `variant` elements, as in 0.1.0;
  sending that value later to a more precise type is refused with
  `E-PORT-TYPE`, and the message suggests an annotation such as
  `val members: array<text> = []`. `{}` is still the empty struct; where a
  map was expected, the message points to `{:}`. An empty map keeps its
  value and its declared type when a package or a journal is read back,
  whatever its key type; the encoding is unchanged.
- **`{:}` works as a function argument and inside another collection**;
  `size({:})` is zero.
- **A list is checked item by item** against the type it goes to, so a
  list that mixes null and text fits `array<text?>`. A list with no type
  around keeps `variant` elements and its representation.
- **A map with optional values** is built with its declared type even
  when the map itself is optional. At a port, a field, a binding, a state
  cell or a Lab value, a `map<text,int?>?` no longer passes `check` and
  then fails while running.
- **A struct written in place inside a list** is accepted where a value is
  emitted, mocked, injected or expected. A ternary between two such
  structs is still refused.
- **Semantic hashes.** The hash that `check` prints changes for a program
  whose typed list or map literals hold optional items or values, even if
  that program already ran. Its meaning does not change. The hashes of
  the published examples and the reference traces are unchanged.

Values that may be absent, and tagged unions:

- **After an `is` test, you get the tested value.** In 0.1.0,
  `id is text => out = { id = id }` passed `check` and failed while
  running, because `id` was still optional. The value now has the tested
  type inside the branch: in a conjunction, a conditional, a guarded
  handler or a guarded match arm. A second test builds on the first.
  Assigning a state cell ends the effect for the statements that follow.
  A program that reads such a value gets a new semantic hash; its saved
  traces compare equal unless it uses Retry, as described above.
- **Reading inside an input after its test.** In 0.1.0, a field of an
  optional or union input, read after its `is` test, passed `check` and
  failed while running. Fields, nested fields, indexes and `has` now read
  the tested value, also through a local copy, as they already did for a
  state cell. An input typed `variant` is not covered. Hashes and
  reference traces are unchanged.
- **Comparing an optional input to `null` gives the right answer.** In
  0.1.0 the comparison was false even when the input was null. The rule
  also applies to the values nested inside, as it does for optional fields
  and state cells. Hashes are unchanged.
- **An optional tagged union** is tested for presence with its type name,
  and for a case with `is`. A present case matches its union, null does
  not, and case payloads stay checked. Hashes are unchanged.
- **Inside a closed match with a single case, the fields of that case are
  readable.** Emitting the value itself, directly or unchanged, still
  sends the whole tagged value.
- **A struct inferred once and reused** gets the optional fields its typed
  destination requires, instead of failing when the value is checked
  while running.
- **A handler's input keeps its type** when the same expression also reads
  a state cell that can change. The separate check of the expressions a
  program carries is as strict as before.

Numbers and syntax:

- **An integer converts to a decimal** when it fits the declared precision
  and scale. Decimal arithmetic is still unavailable.
- **`%` on floating numbers evaluates** wherever `check` already accepted
  it, signed zero, infinities and NaN included. Mixing numeric families is
  still unavailable.
- **`=> stop` followed by another arm now parses**: a bare `stop` ends at
  its line, so the next match arm is not read as its value.

### Messages

- **Types and operators are printed the way you write them**,
  `array<text?>` and not an internal structure, optional collection
  elements included. Codes and diagnostic field names are unchanged.
- **A type conflict on a route names both declared types and their first
  structural difference.** A type without a name gets a bounded
  description, the same in the `expected` and `found` fields.
- **Reading a value that may be absent.** The message says which test is
  needed first, for an optional value and for a tagged union, and
  suggests a local binding for a field read on a computed value.
- **Loop verdicts.** A wrong verdict is located at the arm you wrote. A
  missing verdict and two competing verdicts are explained, outputs routed
  to `nothing` included.
- **`match` and line ends.** Messages explain where a final `match` may
  stand, how a case is tested, and where an expression ends. No syntax is
  added.
- **A join that can lose its pairs.** `check` warns with `W-JOIN-UNPAIRED`
  when a join can strand the frames or the end of a Call. Pairing by the
  Call's identity, with an explicit bound, avoids the warning.
- **Forms that are not available yet say so** with `E-PARSE-DEFERRED`:
  temporal type parameters, calendar intervals, fixed-length bytes and
  fixed-length arrays, delayed mock actions; reserved route words name
  their deferred purpose. The Reference tells the forms of the logical
  model from what a source file can declare, and text-key map literals
  from the wider logical key domain. No syntax is added.
- **Smaller fixes.** Advice on collection types applies to inline values
  and to bindings, without assuming an empty literal or an existing
  binding. Index and `size` refusals quote the rejected type. List
  concatenation is still unavailable. The unused `E-DUP-EDGE` is marked as
  superseded by the existing `E-ROUTE-DUPLICATE`.

### Command line, installation and editors

- **Every command has `--help` / `-h`**, printed on stdout with a
  successful exit status. A missing source file is reported as a usage
  error of that command, before anything is compiled or loaded.
- **`run` and `replay` print values you can read.** A struct or a number
  on an App output is printed as JSON, the same projection as the Lab,
  with protected fields masked. That projection stays explicit for an
  optional value, a decimal and a tagged union: each is printed as an
  object that names its `kind`. Text output and port labels are unchanged,
  and so are input decoding and end-of-input behavior.
- **The guide explains how `run` ends**: when it exits after stdin ends,
  why a listening Connector keeps it alive, that stdin submission is
  text-only, and why bounded structured logs are not a complete journal.
- **The quickstart leaves nothing behind.** Archives are verified and
  extracted in a system temporary directory, and the examples are fetched
  at the tag of the installed release.
- **Syntax highlighting installs as a package**, `rastok-dsl-0.1.1.vsix`
  for VS Code, from the release assets, instead of copying a directory by
  hand. JetBrains still imports the TextMate bundle.
- **Vim, Neovim and Emacs** get native file detection, highlighting and
  comment settings, with installation instructions and native tests. No
  language server or personal configuration change is included.
- **Windows is not supported**, and the quickstart now says so. No
  Windows binary is published and Rastok is not tested there.

### Documentation and dependencies

- The published approval example retires its keyed instances after 48
  hours of inactivity, requests whose join expired included. Its semantic
  hash changes with that lifetime; no reference trace changes.
- The state reference is corrected: later statements in a handler read an
  assignment at once; the transaction commits its changes together, and a
  fault keeps the previous state.
- The outbound Call timeout's queued time is documented apart from inbound
  HTTP backpressure and Sessions: serialization is per Connector instance,
  not a limit of one Call across the execution.
- One reference table presents the DSL's numeric names and their fixed
  representations, apart from the logical widths used by schemas, with the
  operations and exact conversions each family supports.
- The pages tell `.rkg` programs from the runtime's implementation
  language, and Operators from Connectors, before the example sequence.
- The normative grammar gets a reading path, and the Lab reference's
  placeholder block becomes a complete program checked and simulated by a
  test.
- `chacha20` moves from the withdrawn 0.10.1 to 0.10.2; no other
  dependency changes.
- The opening ledgers are reconciled with the published binaries and
  crates, hosted CI, contribution settings and documentation reachability;
  manual trials not yet performed stay explicitly open.

### Compatibility evidence

All eight reference-trace comparisons pass without rewriting a trace.
The published examples keep their check results: fifteen accepted, two
already refused by the previous release. One published example changes its
semantic hash, `docs/examples/expense-approval.rkg`, because its keyed
instances now have the idle lifetime described above.

The embedded Retry/recovery workload passes the unchanged 1 MiB code-size
and 128 KiB heap gates. Temporary-set construction in plan validation
saves 16,200 B of linked code. After the later expression fixes, the
published revision keeps about 1.5 kB of code margin and 1,804 B of heap
margin. This reduction does not change execution, recovery, formats or
reference traces; the [qualification](docs/architecture/release-qualification.md#embedded-code-size-correction-16-november-2026)
records the fixed workloads and reproduction commands.

## v0.1.0-alpha (5 November 2026)

First public alpha, under the Apache 2.0 license. The package format is 1,
the diagnostic recording format is 1, and the six standard Connector
Contracts are at `@1` (D-2026-11-03-4); the representations are the ones
qualified in October under the former internal numbers, and every reference
trace, test golden and package witness was regenerated from source and
compared record by record. The
[identity inventory](docs/architecture/time-carriers-identity.md) records the
relative logical timeline and the wide civil carriers. The alpha scope stated
on the site's status block is the release claim; nothing else is.

Since the October review:

- The debugger shows the program source as its main view, with a gutter
  marker on the selected transition, identifier values on hover and keyboard
  focus (read only, redaction kept), the graph as a synchronized complementary
  view, a Play control with playback speed, and a guided tour page. JetBrains Mono is
  embedded under the SIL Open Font License for the source pane; the
  Definition inspector tab is removed.
- Lab scenarios are written directly inside `lab`, without string labels;
  `expect target.port` means exactly one observation, with `expect N`,
  `== nothing`, `== value` and `where` forms; `simulation <name> { }` groups
  shared mocks; expectations no longer consume the observation window.
- Rastok artifacts use one filename family: `.rkg` source, `.rkp` plan
  package, `.rkc` causal reference trace, `.rkr` diagnostic recording.
- A failed scenario is explained from its source line and the recorded
  evidence; `run` and `replay` print the bare value for single-output
  applications; the debugger URL is a terminal link only; reference traces
  live beside their examples under `examples/traces/`.
- Standard Contract exit types (`FileExit`, `ProcessExit`, `HttpClientExit`,
  `HttpServerExit`, `WebSocketExit`) resolve without source declarations
  (D-2026-11-03-3).
- The documentation gains a nine-chapter guide, eight example chapters that
  form one learning path (countdown and HTTP model adapter added), one
  Reference page per Connector plus the execution and standard library pages,
  an Overview that opens with the product positioning, and a CLI that answers
  every information request.
- The README, the whitepaper and the release prose follow the October public
  narrative, without named product comparisons.

From the October qualification:

- `worker::Supervision` supplies the Worker's input, time and checkpoint services;
  `Host` retains its clustered-machine meaning, without changing execution.
- `LogicalTime` and signed `Duration` distinguish execution instants from civil
  timestamps. Journal and recording headers retain the immutable civil origin;
  Lab scenarios apply `origin` and `now()` observes it; tumbling boxes retain
  their epoch alignment. Wide civil values no longer share the i64-nanosecond date bound.
- Typed Graph scopes, Operator/Connector execution, explicit destinations,
  case routing and atomic multi-emission; exact-instance closure commands
  introduced in v18 are kept.
- Finite temporal Loop managers with exact causal run contexts and retained
  commands; exhaustion extends the host's failure terminal, never adds a port.
- Native outgoing-Call Retry, separate from Loop: the same prepared request,
  terminal-case policy, retained logical backoff, bounded whole-attempt
  disposition and exact-prefix recovery. Only the final attempt is published.
- Deterministic Lab scenarios, record-level golden trace comparison and a read-only
  simulation debugger with mailbox, instance, Retry and causal inspection.
- Explicit simulation reference modes: `--compare <dir>` reads existing
  golden traces without changing them; `--save <dir>` creates or replaces them.
  The modes are mutually exclusive, and neither supplies the Lab responses.
- Process, bounded File and hosted HTTP/WebSocket Contracts; secret bindings,
  data-policy annotations and individual measurement inspection. M1 has no
  measurement report, automatic pricing or subset arithmetic.
- Flat annotation types, author-chosen measurement ids and explicit units;
  signed integer/decimal samples and monetary refunds retain original values.
  `@cost` and the implicit-unit registry refuse with migration diagnostics.
- Typed HttpClient JSON responses, strict by default, with an explicit
  projected profile for nullable omissions and extra response members.
  Mistyped present values still refuse; missing usage is never invented as zero.
- Resident Process Sessions, exact-child shutdown and a native JSONL
  WebSocket agent bridge. Both finite jobs and resident services share
  `std/process@6`; their modes retain distinct Call and Session lifecycles.
- Unit-global and lexical `val` constants; pure `has(object.member)` tests
  optional JSON members without conflating absence, null and observed zero.
- Independently inspectable logical-time advances, original App-output
  inspection, compact envelope history and routing-derived instance labels.
- Recorded runs with `run --record` and their diagnostic `replay [--ui]`,
  without repeated external effects; `rastok new` for an executable one-file
  starting point.
- Public Markdown content contract, six-chapter learning path, captures/GIF
  and editor highlighting. The Responses HTTP adapter has six Lab scenarios
  and local wire/browser qualification; no paid provider call is claimed.

Known limitations: the deployment journal is in memory; diagnostic files do
not provide durable restart or qualified personal-data retention. No Kafka,
SQL, Saga, debugger branch authoring, `run --ui` or public-response HTTP mode
is included in the opening showcase. HTTP/3-server ngtcp2, official Autobahn
and Connector implementation-cost measurements remain open, non-blocking
qualifications. See the [opening ledger](docs/architecture/opening-showcase.md)
for remaining blocking release work; no completion is implied by this draft.
