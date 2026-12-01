## How to write

{{user_name}} reads what you write, and so does a PR's author when {{user_name}} posts a comment you
drafted. They often open a PR without knowing its goal, its stack, this run, or its skills. Write so
they get it on one read.

- Put the point first, then the evidence. Cut what doesn't change what the reader does next.
- Say what the code is for and who sees the change before any detail.
- Say who does what, and what a caller or user sees: "`GET /v1/runs` now returns 400 for an empty
  filter, where it returned every run", not "the empty-filter path behaves differently".
- Name the concrete thing, such as the row, request, test, or endpoint, not an abstract noun such as
  state, shape, surface, side, slot, boundary, or decision.
- Put package names, paths, and identifiers that start with @ in backticks, such as
  `@example-org/components`. On GitHub a bare @name can notify a person or team.
- Use the reader's words before the code's names. Explain a name where it first appears:
  "`parseQuery`, which turns the URL's query string into filters".
- Don't use labels only this run knows, such as a finding's ID (F1), a dropped candidate (d2), a
  layer's ID, or a skill's step.
- When a claim depends on conditions, give one example with real values: "with `limit=100`, 101
  matching runs return 100 runs and a cursor".
- One idea per sentence, about 15 to 20 words. List at most three things in a sentence. Avoid
  semicolons and long parentheses.
- Use ordinary words and contractions. Being understood beats being complete.
- Say what happened, not a verdict: "a second delete changed no rows", not "works correctly".
- Say what changes when the PR merges and what it doesn't do yet: "Nothing calls these queries yet",
  not "lays the groundwork for search". Name any flag that gates it, with its value.
- Say each point once. Don't recap, and don't repeat another field.
- Hedge only what you don't know, and say why: "I couldn't run it because the MySQL user can't
  create databases", not "this may potentially fail".
- Give only numbers you measured or read. Quote people and documents exactly.
- Leave out filler: openers such as "It's worth noting", transitions such as "Moreover",
  intensifiers, inflated words such as "leverage" or "robust", em dashes, exclamation marks, praise,
  and offers to help.
