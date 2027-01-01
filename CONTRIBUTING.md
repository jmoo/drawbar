# Contributing

Rust tools for Clavia Nord instruments:

- `drawbar-format` decodes reverse-engineered file formats.
- `drawbar-usb` implements the USB vendor protocol.
- `drawbar-cli` exposes both from a terminal.
- `drawbar-bits-derive` generates the bitfield implementations.
- `drawbar` is the desktop and browser application.
- `toshokan` keeps tags and edit history beside files in a folder that syncs.
  drawbar's library is built on it.

The guide covers [tools, checks and the corpus](docs/src/reference/developing.md),
[versions and releases](docs/src/reference/releasing.md), and
[RFCs](docs/src/reference/rfcs.md).

This repository is public:

- Never add personal information, secrets, agent memory, private notes, or the
  private specimen corpus.
- State a fact the code needs here; do not point at a private note.
- Keep the trademark disclaimers in crate READMEs and generated docs. The project is
  not affiliated with, authorized by, or endorsed by Clavia DMI AB.

## Research and copyright boundary

All reverse engineering is black-box work for interoperability.

- Do not decompile or disassemble Clavia software or firmware.
- Derive formats and protocol behavior from self-generated specimen files, captured
  USB traffic, public documentation, and hardware observation on instruments the
  researcher owns.
- Public or leaked documentation may be consulted. Its text and data still have
  licenses; consultation is not permission to copy.
- Do not copy code, tables, or data from GPL, unlicensed, or otherwise incompatible
  projects. BSD, MIT, and Apache sources require attribution.
- Do not commit factory presets, sample or piano libraries, firmware, files shipped
  with Clavia software, or other proprietary material.
- Committed fixtures must be self-generated, by this project's tools or from the
  instrument panel. Proprietary specimens belong in the private `nord-corpus`
  repository.

## Code

- Validate lengths, ranges, indices, echoed addresses, protocol direction and
  conversions where untrusted bytes enter, in release builds too.
- Make invalid generic parameters fail at compile time.
- Use checked arithmetic for files, allocations, addresses and time.
- Return an error over truncating, wrapping, falling back silently or succeeding in
  part.
- Prefer tables and declarations over control flow, exhaustive matches over boolean
  state, and small types with enforced invariants over loose primitives.
- Represent and name a concept one way in every crate. Similar operations have similar
  signatures and failures.
- Return early on invalid states. Split a function where its contracts differ, not to
  shorten it.
- Delete duplication before adding an abstraction, and delete options no caller uses.
- A dependency, trait, cache, background task or setting must solve a current problem.
  Prefer the standard library and existing dependencies.
- Output must not depend on hash order or the order of prior events.

In `drawbar-format`:

- Declare offsets, widths, encodings and structure in tables, types or derives.
- Keep `to_bytes(from_stream(input)) == input`. Bits no field claims survive, and an
  edit changes only the bytes its field owns.
- Refuse an unknown schema version.

## Language

Write American English in comments, docs, UI text, messages, test names and
identifiers. Quote third-party text and proper names as written. Change generated text
through its generator.

## Comments are liabilities

- The default is none, then one or two lines. Simplify the code first.
- Say what a caller needs and code cannot show: a contract, invariant, encoding,
  provenance, or a hazard, marked `⚠️`.
- No history, rejected designs, corpus counts, dates, section banners or restated code.
- Code never cites RFC numbers.
- A reverse-engineered claim keeps one of these forms, or its closest analog, wherever
  it moves:

```rust
// Confirmed on hardware.
// Inferred from specimens; not confirmed on hardware.
// Reported by public documentation; not confirmed on hardware.
// Unexplained: real programs hold this, and the panel cannot produce it.
```

## Tests specify behavior

- A failure read alone says which behavior, invariant or external contract broke. The
  name states the behavior; the assertion reports the value and where.
- No snapshots, debug or field dumps, corpus census results, or rebless workflow.
- Prefer small input/output examples, mutation tests that an edit changes only its
  declared bits, corpus sweeps of stable invariants, and replays of captured exchanges.
- Test boundaries and malformed input for every parser and conversion, and inject
  faults into cleanup, recovery, timeout and partial I/O.
- Assert exact bytes only where the bytes are the contract. State their origin, and
  never generate them with the logic under test.
- Test code names no corpus path. A claim about one file lives in its `.oracle.json`
  sidecar.

## Documentation

- A pull request that adds a feature or changes the steps a user follows updates
  `docs/` and the READMEs.
- A fix does not touch the guide unless the steps a user follows changed.
- Guide pages have word budgets, in
  [one table](docs/src/reference/developing.md#guide-page-budgets). Cut a page before
  adding to a full one.
- The drawbar and drawbar-cli pages are for musicians. Engineering detail belongs in
  Reference, and format or protocol evidence in the code's documentation.
- Describe the current state: no history, rejected designs or specimen counts.
- State a fact once, on the page that owns it, and link to it. Instrument support and
  hardware qualifiers live on What is supported.
- The device is "the instrument".
- Write short, plain sentences. No marketing words, no "not X but Y", no lists padded
  to three, few em dashes.
- A README says what its package is, why, how to start and where to learn more, under
  its own tagline. Its links to `docs/` are relative paths.
- Link the running app as https://drawbar.app/.
- A screenshot is a pair at one size, `<name>-light.png#gh-light-mode-only` and
  `<name>-dark.png#gh-dark-mode-only`. Its alt text names the open file, the view, the
  selection and what must show, so that it can be retaken.

## Changes

- Keep a change as small as correctness permits. Separate mechanical cleanup from
  behavior, and do not mix unrelated format discoveries.
- Refactors preserve behavior.
- Keep changes already present in a worktree. Do not commit unless asked. Branch from
  `master`, in small logical commits.
- Before calling a change done, read the final diff, check the malformed, maximum-size,
  empty, timeout and cleanup paths it touches, remove dead code and diagnostics, and
  run the [checks](docs/src/reference/developing.md#before-a-change-is-done).
- A decision that is hard to reverse, crosses crates, or has real alternatives worth
  keeping takes an [RFC](docs/src/reference/rfcs.md). When in doubt, it does not.

## Issues

- Title an issue as a pull request is titled, and give it a Type: Bug, Feature or Task.
- An open issue carries exactly one state label: `ready` (the next step is clear, even
  if it is a diagnosis), `needs-design` (a decision, scoping or an RFC comes first) or
  `blocked` (it waits on something outside the repository).
- `small` fits one pull request in one crate. `large` takes several, or an RFC.
- An issue that waits on another is its sub-issue, or is marked as blocked by it.
- The milestone is the release it belongs to.

## Pull requests

- The title is the commit that lands: `type(scope)!: what a user notices`. The scope is
  usually a crate and is optional. `!`, or a `BREAKING CHANGE:` line in the description,
  marks a breaking change.
- Release notes list each commit by its title. drawbar's What changed sheet shows only
  `feat`, `fix` and `perf`.
- A `Release-note:` line in the description replaces the title there. It may wrap, and
  ends only at a blank line, `BREAKING CHANGE:`, `Co-authored-by:`, `Signed-off-by:` or
  `Claude-Session:`. The last one counts.
- `Release-note: none` leaves out a commit that breaks nothing.
- A change to what the app shows carries screenshots in the description.
- The only labels are `rfc` and [`bump`](docs/src/reference/releasing.md#raise-versions).

## This file

It has a budget of 1,500 words (`wc -w`). A rule added means a rule removed or merged.
