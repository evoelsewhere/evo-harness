# 0034. `run_code` programs run in a process of their own

| | |
| --- | --- |
| Status | Accepted |
| Date | 2026-12-26 |
| ADD sections | [5.1 Crate layers](../README.md#51-crate-layers), [9. Cross-cutting concepts](../README.md#9-cross-cutting-concepts) |
| Related | [0025](0025-model-written-code-runs-in-an-embedded-interpreter.md), [0033](0033-the-keelgate-build-is-the-engine-without-its-full-feature.md), [keelgate build](../../features/keelgate-build/spec.md), [code mode](../../features/code-mode/spec.md) |

## Context

[0025](0025-model-written-code-runs-in-an-embedded-interpreter.md) runs a program
that the model wrote in QuickJS, on a thread of the engine. It relies on QuickJS's
interrupt handler to end a program. The product owner of keelgate wants code mode in
`evo-keelgate`.

- There the engine runs in a container that it shares with the runs of other people,
  outside the agent's sandbox. Its environment has the token that speaks for the run.
- Some loops inside QuickJS 0.14 never ask the interrupt handler:
  `Array.prototype.reverse.call({ length: 2 ** 53 - 1 })`, or `join` on such an
  object. The thread then uses a processor until the engine ends, and a stop of the
  turn waits for it for ever.
- QuickJS is C code. In the app a hole in it gives a model little that the shell does
  not give it. In keelgate the shell is in the sandbox, and the hole would be outside.

## Decision

Each program runs in **a process of its own**: the program that has the engine
(`evo-keelgate`, `evo` or `evo-engine`) started again with an empty environment.
`tools/code/process.rs` has both ends. Its `main` offers that before all else.

- It speaks JSON lines with the engine over its standard input and output. It has no
  other way to the engine, and the engine takes nothing it says for true: each call
  goes through the tool program capability as in 0025, and sizes are limited on the
  engine's side too.
- Before it runs the program it lowers its own limits for good: no new file
  descriptor, no new process, no file, 512 MiB (1 GiB in the app), and in the
  keelgate build 35 seconds of processor time. On Linux
  a seccomp filter then allows memory, time and the pipes, and no other system call.
  If any of this fails, the program does not run.
- The engine kills it when the turn is stopped or its time is up. It has a moment to
  say what the program printed until then.
- The engine tells it how long the program's clock stood still, because a person was
  asked.
- On Windows the process has none of these limits, only its end.
- In `evo` and the app the interpreter runs on a thread, as in 0025, when the process
  does not start. In the keelgate build the program does not run then.

## Consequences

- A program always ends, and a crash of the interpreter is an error of one tool call.
- A process start for each program: some milliseconds.
- The rules of 0025 for contributors hold. One more: the interpreter's process gets
  nothing in its environment or arguments, and a system call that it starts to need is
  a decision, not a fix.
- keelgate lets a run execute only a few programs. `evo-keelgate` is one of them
  already, because it starts itself as its engine.
- Two ways to run the same interpreter have to work. The tests of `evo` and
  `evo-keelgate` cover the process, those of the engine the thread.

## Alternatives considered

| Option | Why not |
| --- | --- |
| On a thread of the engine | a program can hold a processor for ever and block the stop of a turn |
| Give up on a thread that does not end | it goes on computing beside other people's runs |
| Change the loops in QuickJS | a fork to maintain, and the next such loop is found by an attacker |
| Run the program in the agent's sandbox | the sandbox may not be there yet, needs the interpreter in every image, and its calls would need a way back that the sandbox's other programs could use |
| No seccomp filter | the limits of a process do not stop signals to the engine or `ptrace`; the filter is 24 allowed calls |
