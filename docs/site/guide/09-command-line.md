---
title: Command line
description: Choose a Rastok command, supply its options, and distinguish read-only checks from real execution and file writes.
order: 9
---

After this chapter you can choose commands and interpret their exit status.
Run examples from the checkout root.

## Help and version

```text
rastok --help | -h | help
rastok --version | -V | version
```

Help and version print to stdout and reject extra arguments.
`rastok --version`, `rastok -V` and `rastok version` print the same package version.
Run `rastok <command> --help` for the options of one command.
`-h` works too.

Brackets mean optional, `|` separates alternatives, and `...` accepts multiple
files in one compilation unit.

## Create a program: new

```text
rastok new <name>
```

`rastok new hello` creates `hello.rkg`: an App, a typed Operator and a Lab
scenario. Names exclude paths and extensions. Existing files are never
overwritten; follow-up commands are printed, not executed.

## Check a program: check

```text
rastok check <file.rkg>...
```

```sh
rastok check examples/echo.rkg
```

Checks types, wiring and Contracts, then prints the Node count and
semantic hash. It neither executes the App nor writes a plan file. Success
does not prove partner availability or compatible physical Drivers.

## Run scenarios: simulate

```text
rastok simulate <file.rkg>... [--deployment <profile.json>] [--compare <dir> | --save <dir>] [--ui [--ui-port <port>]]
```

```sh
rastok simulate examples/echo.rkg --compare examples/traces/echo
```

Simulation uses mocks and virtual time, not physical Drivers. Without `--ui`,
it prints each scenario's `PASS` or `FAIL`, `simulation.scenario`, then totals.
Direct scenarios use their Lab's name.
A unit without a Lab refuses.

- `--compare` reports each scenario's first difference from reviewed traces.
  Missing references fail.
- `--save` creates or replaces reference files named
  `<simulation>.<scenario>.rkc`. Review the semantic reason for the change;
  saving is not proof that expectations pass.
- These options are exclusive. Neither selected: check expectations without
  reading or writing reference traces.
- `--deployment` supplies the graph's boot values and attestations even with mocks.

`--ui` requires `hosted-ui`, prints a token-bearing loopback URL and starts
paused. `--ui-port` requires `--ui` and selects a nonzero TCP port;
otherwise the OS chooses one.

## Execute the App: run

```text
rastok run <file.rkg>... [--file-root <dir>] [--deployment <profile.json>] [--json-logs] [--record <file.rkr>]
```

```sh
printf 'hello\n' | rastok run examples/echo.rkg --record echo.rkr
```

Drivers perform real I/O, without mocks. Each stdin line enters `app.in`
as a string, not JSON. A union needs an exact `string` branch. Incompatible
inputs fail before stdin is read.

If an Operator sends to a full mailbox (1,024 pending messages), `run`
stops. [Limit the input rate](../reference/execution.md#instances-own-state-not-threads)
when a destination is slow.

Strings print bare, raw payloads as text, other values as single-line JSON.
Protected fields stay redacted. With multiple declared output ports,
each line includes the port name: `port: value`.

When `head -1` closes stdout, printing stops. Inputs, effects and any
recording continue. Other stdout errors stop `run`.

After EOF, `run` waits for open Calls and Sessions, not deadlines alone.
An `HttpServer` keeps listening at its configured address. Ctrl-C stops it quietly.

- `--file-root` enables the File Driver inside this root.
- `--deployment` reads typed settings, secret coordinates, attestations
  and Driver selections from JSON. Never pass secrets as arguments.
- `--json-logs` sends structured events to stderr alongside diagnostics and
  recording summaries. The exporter can drop events. App outputs use stdout.
- `--record` writes a diagnostic recording and refuses an existing path.
  Personal-data plans, nonempty deployment attestations and boot-dependent
  Connector settings refuse. Recordings are sensitive evidence, not durable
  restart storage.

`run --ui` is unsupported. Inspect recordings with `rastok replay echo.rkr --ui`.

Set `RUST_LOG=rastok=info` for [host diagnostics](../reference/execution.md#host-diagnostics)
on stderr. An invalid filter triggers a warning without revealing its
contents or disabling `--json-logs`.

## Inspect a recording: replay

```text
rastok replay <file.rkr> [--ui [--ui-port <port>]]
```

`rastok replay echo.rkr` prints App outputs in `run`'s format on stdout and a
record-count/seal summary on stderr, without Driver I/O.
`--ui` uses simulation's port rules and opens read-only recorded history.
Missing source lines are explicit. Replay needs no original source and cannot
execute the program or create a Lab scenario.

## Inspect capabilities: connectors

```text
rastok connectors [--json]
```

Lists Contracts, modes, ports, settings, implementations, Lab bindings and
untested cases, as text or `--json` on stdout. It constructs no Driver and
probes no service; checker support does not prove deployment support.

## Resolve project schemas: --resolve-open-api

```text
rastok --resolve-open-api <project-dir> [--check]
```

This matches static HTTP endpoints to OpenAPI 3.0/3.1 documents and writes
`openapi.generated.rkg` types, leaving authored sources untouched. `--check`
writes nothing and refuses missing or stale output. Unsupported or ambiguous
schemas refuse. Generation cannot prove a live API honors its schema.
The leading double dash is required.

## Exit status and streams

- `0`: the requested operation succeeded, including explicit help or version.
- `1`: compilation, execution, scenario, comparison or file operation failed.
- `2`: a recognized usage error, such as a missing command or invalid option combination.

Usage errors go to stderr, including a bare `rastok` invocation. Scenario
failure details remain in the simulation report on stdout; do not detect
success solely by whether stderr is empty.

## File formats

- `.rkg`: program and Lab source.
- `.rkp`: compiled plan package.
- `.rkc`: causal reference for `simulate --compare`.
- `.rkr`: execution recording for `replay`, without repeating external effects.

## Summary

Check, then simulate before contacting partners; save only intentional baselines.
Read the [alpha limits](../index.md#what-is-available-today), `docs/spec/ui.md`
and `docs/spec/schema-projections.md` §5.

## Next

Practice with [Echo](../examples/01-echo.md). Next: [When the answer is lost](10-when-the-answer-is-lost.md).
Previous: [Privacy](08-privacy-secrets-and-measurements.md). Deployment: [Running for real](05-running-for-real.md).
