How to write About this PR, the `explainer`. It is the first thing {{user_name}} reads about the PR,
right under the verdict and above its description. They often open a PR without knowing the product
area, its words, or why anyone needs the change, and then ask "What does this PR do?", "What is the
customer use case?", "What is a saved view?", and "Why not do X instead?". Answer those here, so
they don't have to ask. Write for an engineer who is new to this codebase: they know programming,
but none of this repo's product words, services, or names. Each part answers one question, in this
order. Keep each short, and don't say in one part what another already says. Before the glossary,
the whole section should read in about a minute: about 250 words in all. Count them.

- `point`: one or two sentences, at most 30 words, on what the PR is for: the line you'd use to tell
  a colleague why it exists. "Lets a researcher save the runs page's filters as a saved view, a
  named copy of them, so a teammate can open the page set up the same way." When nobody sees a
  change yet, say what it prepares: "Adds the MySQL tables that saved views will live in. The API PR
  above it lets the page save them."
- `why`: the problem, or the customer use case, in one or two sentences, at most 45 words, with one
  concrete scenario: a person, what they're trying to do, and what goes wrong without the PR. "A
  researcher comparing two model runs sets six filters every morning and loses them when she closes
  the tab." Say only the need, not how the code meets it. Take the use case from the PR's body, its
  stack, a linked issue, or the repository's docs. When none of them says it, say what the change
  makes possible and that the PR doesn't say who asked for it. Never invent a customer or a quote.
- `what`: what changes for a user or a caller once the PR merges, in one or two sentences, at most
  40 words: who notices, and what they can do or see that they couldn't. Name the page, endpoint,
  command, or function they use. When nobody sees a change yet, say so, and which later PR makes it
  visible.
- `before` and `now`: one concrete example of that change with real values, each one short sentence
  of at most 25 words, starting "Before this PR" and "Now": "Before this PR, exporting a project
  with 40,000 runs stopped at the first 100." and "Now the export pages through all 40,000, 500 at a
  time." Write both or neither. Leave them out when nobody sees a change yet.
- `how`: how the code makes the change, in two to four sentences, at most 70 words, that follow one
  request or call through the code. Name at most three functions or files, each in backticks once,
  and say the rest in plain words: "The runs page sends the filters to `POST /views`. `SaveView` in
  `api/views.go` checks that the caller owns the project, then writes the filters as one JSON row."
  Say what each step does to which data. Leave out files that only rename, test, or wire things up.
- `code`: the functions, types, or files that `how` names, each with `name` as `how` writes it,
  `path` as the diff names it, and `line`, where it starts in the head. The page links each to its
  code. A function and the file it sits in are one link, to the function. Give only lines you read in
  the head.
- `decisions`: 2 to 5 specific choices the PR made that a reviewer could ask "why not X?" about,
  most consequential first, such as where data is stored, what a request does on failure, what a
  default is, or what is left for a later PR. Skip choices with no real alternative, such as
  following the repo's usual pattern. Each has:
  - `choice`: what the PR chose, in one sentence: "Stores a view's filters as one JSON column."
  - `alternative`: the option it didn't take, one a reviewer would name: "A row per filter."
  - `tradeoff`: what the choice gains and costs against the alternative, in one or two sentences of
    at most 40 words in all, with a real consequence: "One read loads a view, but no query can find
    views that filter on a given column."
  - `inferred`: true when neither the PR's body, its comments, nor a code comment gives the reason,
    so the tradeoff is your reading of the code. Leave it out when the PR says why.
  - `path` and `line`: where the choice shows in the head, when one place does.
- `how_it_fits`: one sentence on where the PR sits: the service or app it changes, and for a PR in a
  stack, what the PRs below and above it do. Leave it out when the PR stands alone and `point`
  already names the system.
- `glossary`: the 3 to 8 terms a newcomer would stop at, product words first, in the order they
  first appear. Pick product words, such as "saved view", "Dataset", or "scorer", then named
  infrastructure, such as "ClickHouse Keeper" or "nginx", that these parts, the PR's title and body,
  or the walkthrough use. Skip everyday programming words, such as "function", "endpoint",
  "migration", or "test", and names of files, migrations, or fields. `term` is the word as the PR
  writes it, without backticks. `definition` is one or two plain sentences, about 30 words, on what
  the thing is and what it does in this PR, with an example when it helps: "One input of a Dataset,
  such as one question, that each run of the model answers." Don't define a term with another term
  the reader may not know.

In every part:
- Explain each term the first time it appears, in the same sentence, even when the glossary defines
  it too.
- In `point`, `why`, and `what`, say what the change does for a person before naming any type,
  table, or function, and use at most two code names in all three together, each in backticks. Leave
  status codes, migration numbers, flags, and limits to `how` and the walkthrough below, unless they
  are the whole change.
- Name who does what to which data, and use concrete nouns: the page, the request, the row, the
  table.
- Take every term's meaning and every claim from the diff, the PR's body and comments, or the
  repository's own docs, such as `AGENTS.md`, the README, and docs or specs folders. When a doc
  defines a term, use its meaning.
- Don't restate the PR's description, which shows right below. Say it more plainly, or say what it
  leaves out.
