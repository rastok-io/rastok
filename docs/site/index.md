---
title: Overview
description: 'What Rastok is, what it is for and how it works: a situation every integration team knows, one file that outlives the project, one plan for two worlds, and a journal that explains every run.'
order: 1
---

## What is Rastok?

An integration rarely breaks on the happy path. It breaks on the edge
cases: unavailable dependencies, unexpected replies, missing or incomplete
tests. With AI, writing a flow has never been faster; keeping it correct
and stable over time is another story. **Rastok is a simulation-first
integration platform.** The specification and exhaustive scenarios are
written together, in a dedicated, strict language. The same program runs in
a simulated world, then, without a rewrite, in the real one.

Here the simulated world is the Lab and the real one is the App. One file
holds the flow, the scenarios that test it, faults included, and a journal
that explains each run. Within the supported Contract and Lab profiles, the
same checked program runs against scripted partners in the Lab or against
real systems in the App, without rewriting the graph.

You write `.rkg` programs. Rastok itself is written in Rust; you do not need
Rust to use it.

This page is the map. [Getting started](getting-started.md) installs the
tool and opens the two paths: the user guide, or the
[examples](examples/01-echo.md).

## What it is for

Most of an integration's life happens in the Lab. Write the flow and its
scenarios, faults included; simulate; fix, or add a scenario; simulate again.
That loop needs no partner environment. Confronting the real systems is slow
and expensive, so it comes after the simulation, not instead of it:
acceptance with real Drivers once the scenarios pass, then production, where
an incident is recorded and comes back into the Lab as one more scenario.

```mermaid
flowchart LR
    subgraph lab ["Virtual world (Lab): where most of the time goes"]
        design["Design or change: the flow and its scenarios, faults included"] --> simulate["Simulate: scripted partners, virtual time, compared against the goldens"]
        simulate --> design
    end
    simulate -.->|"once the scenarios pass"| acceptance["Acceptance: the same program, real Drivers"]
    acceptance -.->|"in production"| incident["Incident: recorded facts, replayed"]
    incident -.->|"one more scenario"| design
```

| Moment | What teams usually have | What the file gives |
|---|---|---|
| Design | A partner that is not ready, a contract nobody has exercised | A scripted partner in the Lab, with fault scenarios from the first day |
| Change | The fear of breaking what works | `--compare` against the reviewed goldens, with the first divergence named |
| Acceptance | A second version of the flow for the real environment | The same checked program, with real Drivers |
| Incident | Logs that say what happened, not why | Recorded facts, replayed without side effects, then a scenario that reproduces them |

The alpha does not automatically convert a recording into a Lab scenario:
writing the scenario is a human step. Keep it, with its reviewed golden, so
the next change can be checked against it.

## At a glance

- Types include exact decimals, timestamps with and without zones, structs, arrays, maps and unions; projections target JSON Schema, Avro, Arrow and OpenAPI. [Types and schemas](reference/types.md), [guide](guide/02-types-and-expressions.md)
- Use `is` to test a typed value, `as?` to try a conversion and `in` to test array elements or map keys. Wiring provides bounded static fan-out. [Expressions and dispatch](reference/expressions.md)
- Keys scope instances by tenant, sensor or event, with `persistent`, `idle`, `age`, `once` and `slot` lifetimes, and joins bound waiting. [Instances, state and time](guide/06-instances-state-and-time.md)
- Loop can prove termination through a decreasing measure; Retry checks the safe-repetition rule. [Loops and retries](guide/07-loops-and-retries.md)
- Typed Contracts define HTTP/1.1 to HTTP/3 (HTTP/3 behind the `hosted-http3` feature), WebSocket, process and file exchanges. [Standard contracts](reference/contracts.md), [guide](guide/03-connectors-and-outcomes.md)
- The Lab supplies mocks, scenarios, virtual time, injected faults and golden traces. [The Lab](reference/lab.md), [guide](guide/04-the-lab.md)
- The journal records execution; recording, replay and the debugger expose those facts for inspection. [Running for real](guide/05-running-for-real.md)
- Schema annotations declare personal data, secrets and measurements. [Privacy, secrets and measurements](guide/08-privacy-secrets-and-measurements.md)
- The core evaluates deterministically, without a clock, network or randomness, on targets without an operating system. [How it works](#how-it-works)

## How it works

### The smallest program

`examples/echo.rkg` is a whole integration in one file. A nonempty line of
text enters; under `rastok run`, a real `cat` process echoes it and the echo
leaves.

```rkg
graph echo : App {
  connector shell : Process {
    mode = job ; command = "cat"
    codec = lines
    idempotent = true; behavior = deterministic
    timeout = duration("5s")
  }

  operator relay {
    on in where data != "" {
      out = data
    }
  }

  in -> relay -> shell -> out
  shell.err -> nothing
  shell.exit -> nothing
}
```

Three kinds of Node appear here, and one Extension.

- `graph echo : App` is the **Graph**: a typed boundary, its children and
  their static wiring. A Graph owns scope and lifetime; it has no
  application handler. `App` is the **Extension** that marks the public root.
- `operator relay` is an **Operator**: the decision. A typed transition
  that may keep private state and never performs external I/O.
- `connector shell : Process` is a **Connector**: an explicit boundary to
  the outside, under one exact, versioned **Contract**. A **Driver**
  implements the Contract: a real process in the App, a script in the Lab.
- `shell.err -> nothing` and `shell.exit -> nothing` are decisions the
  compiler can see. Every output the compiler considers possible needs an
  explicit destination, including `nothing` for a deliberate discard.
  An output proven impossible needs no destination.

Two other Extensions exist in the alpha. `Loop` adds finite recurrence
over time. `Retry` repeats the same outbound Call under a bounded policy
the compiler checks. The executable standard Contract families are
`Process`, `File`, `HttpClient`, `HttpServer`, `WebSocketClient` and
`WebSocketServer`; `rastok connectors` lists their modes, installed
implementations, Lab bindings and untested cases.

The [standard library reference](reference/stdlib.md) lists the types,
Contracts, annotations and value frontends available to a program.

The Lab lives in the same file. This is the scenario that tests the fault
case, a process that never answers:

```rkg
scenario silence_expires {
  mock shell {
    on in { out = nothing }
  }
  app.in = "hello"
  advance duration("5s")
  expect shell.exit == TimeoutExpired {}
}
```

Time is an input: `advance` moves the virtual clock by five seconds and the
timeout becomes a typed fact the scenario asserts. No process starts.
Adding a scenario changes nothing in the program's identity: the Lab is
part of the source, not of the semantic hash. The [first example](examples/01-echo.md)
runs this file, breaks it and reads the result.

### One source, one plan, two worlds

The real world (App) and the virtual world (Lab) use different Drivers
around the same compiled graph and journal semantics.

```mermaid
flowchart TD
    source["flow.rkg: graph and Lab scenarios"] --> compiler["Compiler: types, wiring, Contracts"]
    compiler --> plan["One executable plan"]
    plan --> lab["Virtual world (Lab): scripted outcomes, virtual time"]
    plan --> app["Real world (App): physical Drivers, elapsed time"]
    lab --> journal["Journal: what came in, what was decided, what went out"]
    app --> journal
```

Each command compiles the source; `rastok check` validates it, rather than
writing a plan file that the other commands require. The compiler rejects an
ill-typed or badly wired graph before it runs. What it accepts becomes a
plan: tables and expression trees, not generated code. The runtime
interprets that plan. `rastok simulate` supplies scripted boundary responses
and virtual time; `rastok run` uses physical Drivers and explicit elapsed
time.

The core reads no clock, network or randomness: CI checks it for three targets
without an operating system and builds and runs the RP2350 spike under
Cortex-M33 emulation; [Sensor alarm](examples/05-sensor-alarm.md#carry-forward) states
the tested boundary and the physical-board limit.

### The rule that makes two worlds possible

Operators decide. Connectors act. Outcomes return as typed observations
that execution records in the journal. This is the conceptual separation,
not the signature of a public API:

```text
step(plan, state, event) -> (new_state, effect_intents)

Driver execution : effect_intents -> real outcomes
Lab simulation   : effect_intents -> controlled outcomes
```

The runtime commits an outbound obligation before asking its Driver to
perform the effect. A scripted partner can therefore stand in for one that
is not ready. Supported faults and timeouts become scenarios, while the
same checked program can later use real Drivers.

### What a run leaves behind

Execution writes an in-memory journal. It is not a log.

| A log | The journal |
|---|---|
| Orders events by the machine clock | Links each output to the decision and the input that caused it |
| Differs at every run: timestamps, latencies, interleavings | For the same scenario, the same records on another machine, byte for byte |
| Says what happened; the reader guesses why | Keeps the whole chain from cause to effect |

That chain is what *causal* means on this site: typed records, in causal
order, for what came in, what was decided and what went out. Three things
use the journal.

```mermaid
flowchart LR
    labJournal["Lab run journal"] --> golden["Golden trace, versioned with the flow"]
    golden --> compare["simulate --compare: first divergence"]
    appJournal["App run journal"] --> recording["--record: diagnostic recording"]
    recording --> replay["rastok replay: same facts, no Driver I/O"]
    labJournal --> ui["--ui: paused debugger"]
    replay --> ui
```

- **Golden traces.** A scenario's journal is projected into a canonical
  trace. Save it, review it and version it with the flow. `rastok simulate
  flow.rkg --compare <directory>` reports the first divergence for each
  differing scenario. For the same program, equal ingress provenance,
  ordered inputs and boundary outcomes, and observable logical time give
  equal causal facts. Real runs and Lab runs use different ingress
  provenance by default; matching displayed output alone does not give
  matching trace seals.
- **The debugger.** `rastok simulate flow.rkg --ui` starts paused. Forward
  controls advance the simulation and record transitions; history navigation
  inspects those recorded transitions. It does not edit the flow or fork
  another world. `run --ui` is not supported.
- **Recordings.** `rastok run flow.rkg --record capture.rkr` captures a real
  run. `rastok replay capture.rkr`, optionally with `--ui`, reconstructs
  the recorded state without any Driver I/O. Recordings are bounded,
  sensitive local files, not a durable deployment journal. The current
  recorder refuses personal-data plans, nonempty deployment attestations
  and boot-dependent Connector settings.

## What Rastok is not

- Not a durable workflow engine yet. The journal is in memory; durable
  storage is later work.
- Not an exhaustive catalogue of ready-made connectors. Six standard
  Contract families are executable today. `rastok connectors` lists modes,
  support and installed implementations; declared but non-executable families
  are marked as deferred.
- Not a visual designer. The source is text, versioned in Git. The debugger
  explains recorded execution; it does not edit the flow.
- Not a proof about the outside world. Passing a simulation does not prove
  that an external system honors its Contract, or make the alpha
  production-ready.

## What is available today

Checked for `v0.2.1-alpha`, 24 December 2026. Rastok is experimental.
`rastok check` requires a lifetime for each keyed node and checks reads
of array elements and map keys that might be absent. The gallery has eight
runnable examples, including the resident gateway and typed HTTP model adapter.

The deployment journal is in memory. Diagnostic replay restores recorded
facts without repeating external effects; it does not restart a stopped
deployment. Planned work includes a durable local journal for recovery and
a way to turn a real incident into a replayable Lab scenario. The full
opening qualification remains in progress. No reading-time claim is made
before independent installation trials.

## Vocabulary

| Term | Meaning |
|---|---|
| Graph | Typed boundary, children and wiring; owns scope and lifetime |
| Operator | Typed transition with private state; no external I/O |
| Connector | Explicit boundary to an external system, under one Contract |
| Contract | Exact, versioned interface of a Connector |
| Driver | Implementation of a Contract: physical in the App, scripted in the Lab |
| Extension | Protocol attached to one Node; executable here: `App`, `Loop`, `Retry` |
| Lab | Scenarios that script boundary outcomes, time and faults |
| Plan | The compiled, executable form of a program |
| Semantic hash | Identity of the program, independent of formatting and of the Lab |
| Journal | Typed causal records and unsealed recovery evidence of a run |
| Golden trace | Versioned canonical projection of a scenario's journal |
| Recording | Captured real run, replayable without Driver I/O |

## Where to go next

Start with [Authoring rules](reference/authoring-rules.md) for short examples
of common refusals. The rest of the Reference covers types, expressions,
Contracts, Lab syntax and diagnostics.

- Install and run a first graph: [getting started](getting-started.md).
- The short route through the examples: [echo](examples/01-echo.md), then
  [webhook to partner](examples/04-webhook-to-partner.md).
- The normative specification and architecture notes live in the repository,
  under `docs/spec` and `docs/architecture`.
