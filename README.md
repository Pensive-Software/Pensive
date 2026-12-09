# Tarkka

A code editor and Git client for people who spend their day reading code. Written in Rust with [GPUI](https://www.gpui.rs).

Tarkka is in early development, and there's nothing to download yet.

## Why

Most of our day as engineers goes to reading and judging code. We review a branch, check what an agent changed in its worktree, or trace a function back through its history. The tools we have each get part of that right.

IntelliJ comes closest. Its index understands the code, it maps old commits onto the current checkout, and its Git tools are the best I've used. It's also slow. Indexing is meant to run in the background, but the indexing is heavy - with no tuning options - and somehow stalls the main thread. Switch branches or worktrees, and you're starting all over.

Zed is fast and never makes you wait. Its Git support is thin, though, and code navigation stops the moment you open an old commit. History turns into plain text.

Agent apps show their changes as a flat diff. From there you can't jump to a definition, find a function's callers or see how a file got this way.

## What Tarkka is for

Working with agents means working in parallel, across several worktrees, branches and often projects. Tarkka believes that every switch between these should be instant instant. Opening a file, jumping to a commit, and moving to another worktree should never wait on an indexer.

When you get there, the context is already on screen: what changed, the history of the line you're on, where a function is defined and who calls it. That holds on any commit, not only the one checked out. The slow work happens in the background, and the interface never waits for it.

Tarkka also recognizes that indexing isn't binary, and strives to give users more configuration on what their LSP or custom indexer is actually doing. This means less memory, prioritized indexing, and the experience you choose.

## Download

Not available yet.

## Building from source

See [CONTRIBUTING.md](CONTRIBUTING.md).

## Documentation

- [Architecture](docs/architecture.md): how the code is organized
- [Design](docs/design.md): the feel Tarkka aims for
- [Glossary](docs/glossary.md): what terms like view, component and mock mean here

## License

[FSL-1.1-ALv2](LICENSE)
