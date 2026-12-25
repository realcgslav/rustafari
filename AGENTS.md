# Rustafari

A web browser in Rust with its own engine. The openness of Firefox, the rendering quality of Chrome.
Linux first, a Windows port later. Made in Poland.

## Priorities (they apply at every step and to every agent)

The order matters: when two conflict, the higher one wins.

1. **Rendering quality**
2. **Lightness**, especially RAM use and startup time
3. **Design**

Check every change against these three before you make it. If a change makes any of them worse,
tell the user plainly instead of keeping quiet.

In practice:

- Quality: the reference is the specification and what Chrome does. Check the result on a rendered image,
  not only with a unit test.
- Lightness: measure RAM and startup time, don't guess. Add a dependency only with a justification of its cost.
  Load lazily whatever the first frame doesn't need.
- Design: the browser's interface should be polished, but not at the expense of points 1 and 2.

When you start a subagent, paste these three priorities and the working rules into its prompt. Not every agent type reads this file.

## Working rules

- **DRY and KISS everywhere.** One source of truth, the simplest solution that works. No layers or abstractions just in case.
- This is a serious product: it exists because the available browsers are poor. We are not building a toy or a demo.
- **Invent and test unconventional solutions.** Don't copy other browsers' architecture out of habit.
- **Don't repeat other people's mistakes.** Before you build something, find out where others (Chrome, Firefox, WebKit, Servo, Ladybird) tripped at this point and what they later had to rewrite. Start from a solution that avoids the trap.
- **Don't be afraid to rebuild or change the paradigm** when a measurement shows a better way. Then delete the old variant.
- **The goal is not to match Chrome and Firefox but to beat them.** Test, criticise your own solutions and improve them. Prove a lead by comparison: the same page, the same computer, the same conditions.
- Measurements decide which ideas stay. Add the result, including a negative one, to `docs/EKSPERYMENTY.md`.

## Building in public

The project is built in the open: https://github.com/realcgslav/rustafari

- Small commits when the tests pass, pushed as you go. They are signed only with the identity from the local `git config`, with no trailers.
- The README always describes the actual state: what works, what is missing, and measured numbers, including the weak ones.
- An agent in a separate worktree commits on its own branch. The main session merges and pushes.
- Every worktree builds in its own `target/build-dir` (set by `.cargo/config.toml`). In a new worktree start with `tools/zasiew.sh`: it takes over the built dependencies from the main directory.
- Cargo never deletes old builds: `tools/tidy.py` does it for all worktrees. Run it at the end of a longer piece of work, and remove your own test programs and copies of sources from `target/`.
- Check layout and WPT with `--profile pomiar`. Use `--release` (LTO, several minutes) only for the final time and memory measurements. When working in parallel, pass `-j 6`.
- Before a commit, check the exit code of `cargo` itself, not of a command after a pipe.

## The user's decisions

- Our own: HTML, CSS, DOM, layout, painting, HTTP, UI and the JavaScript engine.
- From crates: TLS (`rustls`), windows (`winit`), GPU access (`wgpu`), fonts and shaping, image decoders.
- The JavaScript engine is written from scratch, in parallel with rendering.
- License: MIT OR Apache-2.0.
- The code must stay portable to Windows: keep platform-dependent parts in separate modules.

## Language

Everything in the project is in English: code, comments, tests, documentation, commit messages and the browser's interface.
Older comments and the experiment log are still in Polish. Translate what you touch, and don't add anything new in Polish.
Talk to the user in Polish, with full diacritics.
