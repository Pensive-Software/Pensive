# Glossary

Words that mean something specific in Pensive. Where a term also exists in GPUI or in testing generally, the entry says how ours relates.

| Term | Meaning |
|---|---|
| Model | An entity in `model` that holds app state and does I/O through a backend. Not a GPUI type: GPUI's old `Model<T>` is now `Entity<T>`. |
| View | An entity in `ui` that implements `Render`. Reads models and owns its view state. |
| Component | A reusable piece in `components`, usually `RenderOnce`. Takes app data as props and reports changes through callbacks. It may keep temporary UI state such as open or hovered, but never sees models. |
| Element | What views and components render into, such as `div()` and text. GPUI's lowest level. |
| Mock | A view or component rendered in one named state from fixtures. Mock as in mockup, not a test double. |
| Gallery | A component's mock that shows all its states in a labeled grid. |
| Atlas | Every mock of one subject in a numbered grid. `cargo mocks` writes it to `target/mocks/<subject>.png` when it renders all of them, and continues on `<subject>-2.png` and on when it's too large for one image. A gallery is one mock. An atlas is built from several. |
| Mock browser | A screen in `cargo demo` that lists every mock by subject, with its thumbnail, and opens any of them in the current window. Ctrl Shift M shows it from anywhere. Its grid for one subject matches that subject's atlas. |
| Notice | What Pensive tells the user about how something went: a success, warning or error, tagged with where it came from (UI, Git, Config or Fixture). It shows on the control it's about, or as a toast and in the badge's list. |
| Fixture | Fixed sample data for mocks, tests and `cargo demo`, in `model` behind a `fixtures` feature. |
| Fake | A test double that stands in for backend logic, such as a `GitBackend` that answers from fixtures. Never called a mock. |
| Contract | The checks in `model::fixtures::contract` that every backend of a trait must pass, the real one and its fake alike. A backend's tests call them on a sample worktree or config folder. |
| Document | A changed file open in the main view, in `model`: its text and the committed text it's compared with. An uncommitted file's document edits and saves. A commit's is read-only. |
| Language server | A program that analyzes a language, such as rust-analyzer, which Pensive talks to over the Language Server Protocol. One runs for each worktree and language it covers. It reports diagnostics, inlay hints, semantic tokens, hovers and where symbols are defined for the uncommitted files open there. |
| Diagnostic | A problem a language server reports in a file, such as an error or a warning, with the bytes it's about. The editor underlines it and the hover card shows its message. |
| Inlay hint | Text a language server asks the editor to show in a line without it being in the file, such as a binding's inferred type. It's anchored text in the line's `DisplayLine`. |
| Semantic token | A language server's role for a name or word in a file, such as a parameter where it's used. The editor lays them over tree-sitter's colors on the new side, and tree-sitter's color stays wherever the server gives none. |
| Trusted repository | A repository Pensive may run code from, listed in `trusted.toml` in the config folder. Language servers start only in one, since a server like rust-analyzer runs the repository's build scripts and macros. Pensive only reads a repository that isn't trusted, and Git runs nothing its config names there. |
