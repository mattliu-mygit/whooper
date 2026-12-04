How to write What this PR does, the `explainer`. It is the first thing {{user_name}} reads about the
PR, above its description. They often open a PR without knowing the product area, its words, or why
anyone needs the change, and then ask "What does this PR do?", "What is a saved view?", and "What is
the customer use case? Explain it simply." Answer those questions here, so they don't have to ask.
Write for an engineer who is new to this codebase: they know programming, but none of this repo's
product words, services, or names.

- `what`: at most three short sentences, about 60 words, on what changes for a user or a caller
  once the PR merges. Start with who notices and what they can do or see that they couldn't before,
  and explain the main product word in the same sentence: "Lets someone on the runs page save the
  filters and columns they set as a saved view, a named copy of those settings, so a teammate can open
  the page set up the same way." When nobody sees a change yet, say so, and say what the PR
  prepares and which later PR makes it visible: "Nobody sees a change yet. This PR adds only the
  MySQL tables, and the API PR above it lets the page save views." Leave status codes, migration
  numbers, flags, and limits to the walkthrough below, unless they are the whole change.
- `why`: the problem the PR solves, or the customer use case, in one or two sentences with one
  concrete scenario: a person, what they're trying to do, and what goes wrong without the PR. "A
  researcher comparing two model runs sets six filters every morning and loses them when she closes
  the tab." Say only the need, not how the code meets it. Take the use case from the PR's body, its
  stack, a linked issue, or the repository's docs. When none of them says it, say what the change
  makes possible and that the PR doesn't say who asked for it. Never invent a customer or a quote.
- `how_it_fits`: one sentence on where the PR sits: the service or app it changes, and for a PR in a
  stack, what the PRs below and above it do. Leave it out when the PR stands alone and `what`
  already names the system.
- `glossary`: the 3 to 8 terms a newcomer would stop at, product words first, in the order they
  first appear. Pick product words, such as "saved view", "Dataset", or "scorer", then named
  infrastructure, such as "ClickHouse Keeper" or "nginx", that `what`, `why`, the PR's title and
  body, or the walkthrough use. Skip everyday programming words, such as "function", "endpoint",
  "migration", or "test", and names of files, migrations, or fields. `term` is the word as the PR
  writes it, without backticks. `definition` is one or two plain sentences, about 30 words, on what
  the thing is and what it does in this PR, with an example when it helps: "One input of a Dataset,
  such as one question, that each run of the model answers." Don't define a term with another term
  the reader may not know.

In all four:
- Explain each term the first time it appears, in the same sentence, even when the glossary defines
  it too.
- Say what the change does for a person before naming any type, table, or function. Use at most two
  code names in `what` and `why` together, each in backticks.
- Name who does what to which data, and use concrete nouns: the page, the request, the row, the
  table.
- Take every term's meaning and every claim from the diff, the PR's body, or the repository's own
  docs, such as `AGENTS.md`, the README, and docs or specs folders. When a doc defines a term, use
  its meaning.
- Don't restate the PR's description, which shows right below. Say it more plainly, or say what it
  leaves out.
