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

Each stdin line enters `app.in` as a string, selecting the exact `string` branch
of a union. Stdin does not decode JSON. An incompatible port and its type
are reported before stdin is read. Drivers perform real I/O; the Lab does not run.

A string prints bare. Any other value prints as one line of JSON, the
same projection the Lab uses in its reports. Protected fields remain redacted.
Raw payloads without a materialized value retain their byte-to-text rendering.
With several declared output ports, every line keeps its `port: value` prefix.

Closing the output reader (for example, piping to `head -1`) stops
printing, **not** the App. With or without `--record`, `run` keeps
processing inputs and external effects. A requested recording continues
until the run ends. Other stdout write failures stop the command with an error.

After EOF, `run` waits for open Calls and Sessions, not deadlines alone.
An `HttpServer` keeps listening; read `listen` in the source.
Ctrl-C stops it without a message.

- `--file-root` enables the physical File Driver within an explicit root.
- `--deployment` reads typed boot settings, secret coordinates, attestations
  and any Driver selection from a deployment JSON file. Secret material is
  supplied out of band, never as a CLI argument.
- `--json-logs` exports structured events on stderr; outputs stay on stdout.
  The bounded exporter can drop observations; these logs are not a complete
  journal. Other diagnostics and the recording summary also use stderr.
- `--record` writes a diagnostic recording and refuses an existing path.
  Personal-data plans, nonempty deployment attestations and boot-dependent
  Connector settings refuse. Recordings are sensitive evidence, not durable
  restart storage.

`run --ui` is not supported. Inspect a supported recording afterward instead.

Set `RUST_LOG=rastok=info` for [host diagnostics](../reference/execution.md#host-diagnostics)
on stderr, independently of journal events. An invalid filter prints a
warning without repeating its contents. The App and `--json-logs` still run.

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
