How to write a place to look. Write each place for a reader who opens only that place, has never
seen this code, and doesn't know what the PR is for. The title tells them whether to read on. The
paragraph tells them why it matters and what to look for. `context`, `does`, `risk`, and `check`
read in that order as one short plain paragraph of about 60 to 100 words in all: about 15 words of
`context`, 20 of `does`, 30 of `risk`, and 20 of `check`. Count them. Keep each sentence under 20
words. Name
at most three identifiers in the whole place, and say the rest in plain words. Leave out a detail
that doesn't change what the reader looks for, such as a second file reference or a count of tests.
State what is true and what happened, not who thought it: "the server takes no slot for this list",
not "the review judged this fits the server".

- `title`: at most 10 plain words saying what goes wrong, or could, and who would notice, as a
  sentence fragment: "An empty search lists every run", or "Two copies of one row type can drift
  apart". When nothing is broken, say what the reader can decide: "Two helpers only rename a field
  and can go". Not a code name and not a description of the code: not "parseQuery empty-string
  branch" and not "RunRow repeats RunSummary fields".
- `context`: one sentence on what this part of the system is and who uses it, in plain words,
  before any identifier: "The runs page's search box sends its text to the server, which turns it
  into database filters."
- `does`: what the PR changes here, as behavior before and after: "Before this PR, an empty search
  returned 400. Now `parseQuery`, the function that reads the search text, returns no filters for
  it, so the request lists every run."
- `risk`: what could go wrong, with one concrete example using real values or a real input: "In a
  project with 40,000 runs, clearing the search box now loads all of them, where it showed an
  error before." When nothing goes wrong yet, say what would break it and who would notice, such as
  "Deleting the check at line 182 still passes every test, so a later change could drop it and
  callers would get wrong results."
- `check`: what to look at in the lines shown and how to tell whether it's right, as a question
  the reader can answer from that code: "At line 41, does the empty-string branch return the 400
  that the API doc promises? If it returns an empty filter list instead, the doc or the code has
  to change." Not a bare "Decide whether ...".
- `suggested_comment`: a comment {{user_name}} could post to the author about these lines, only
  when there's something worth asking or raising there that the code shown backs up and no finding
  already says. `body` is the comment as {{user_name}} would post it, under the same rules as a
  finding's `draft`. `line` is the line it goes on, inside the place's lines; without it, the
  comment goes on the place's last line. {{user_name}} can add it to the review as a draft with
  one click, so leave it out when there's nothing you'd send.

In every part, explain each code name the first time it appears, in the same sentence: "`parseQuery`,
the function that reads the search text".
