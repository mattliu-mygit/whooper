import type { Approval, AskChat, AskModels, Cause, Connections, DescriptionImage, Drafts, Dot, Examples, FindingsResult, Overview, PrDetails, Processes, QueuedReview, RequestedPr, SavedStack, Shown, StatusItem, StatusReview, StatusWithReviews, TestGaps, WooperStatus } from "./protocol";
import { plural } from "./text";
import type { AgentChoices, Ai } from "solid-ditto/chat";
import REGIONS_PATCH_TEXT from "./regionsFixture.patch?raw";

// Invented reviews for the fake host: made-up repos, people, and code, never a real PR.

/** The record of one review run, as the fake host reads it from the run's directory. */
export interface RunRecord {
  run_id: string;
  repo: string;
  pr: number;
  title: string | null;
  author: string | null;
  head_sha: string;
  outcome: Shown["outcome"];
  /** findings.json, null for a review that runs, waits, or failed without findings. */
  findings: FindingsResult | null;
  /** drafts.json, when the user changed something; wooper-draft computes them otherwise. */
  drafts?: Drafts;
  /** diff.patch, null for a review that waits. */
  patch: string | null;
  failure: string | null;
  cause: Cause | null;
  /** What wooper-show adds for a review that wrote an overview, and its other views; each part left out
   * prints as missing (null, or [] for co_change). */
  extras?: Partial<Pick<Shown, "overview" | "overview_problems" | "overview_dropped" | "commits_since_review" | "co_change" | "connections" | "test_gaps" | "examples" | "places_patch" | "description" | "pr_details" | "stack">>;
}

const PATCH_101 = `diff --git a/internal/cacheconfig/config.go b/internal/cacheconfig/config.go
new file mode 100644
index 0000000..328d4e1
--- /dev/null
+++ b/internal/cacheconfig/config.go
@@ -0,0 +1,25 @@
+package cacheconfig
+
+import (
+	"errors"
+	"time"
+)
+
+// Config is how the server reaches its cache.
+type Config struct {
+	Addr       string
+	TLSMode    string
+	TTL        time.Duration
+	MaxEntries int
+}
+
+// Validate reports the first setting Open cannot use.
+func (c Config) Validate() error {
+	if c.TLSMode == "" && c.Addr != "localhost" {
+		return errors.New("TLSMode must be set for a remote cache")
+	}
+	if c.TTL <= 0 {
+		return errors.New("TTL must be positive")
+	}
+	return nil
+}
diff --git a/internal/cacheconfig/config_test.go b/internal/cacheconfig/config_test.go
index 4558913..4012ccf 100644
--- a/internal/cacheconfig/config_test.go
+++ b/internal/cacheconfig/config_test.go
@@ -9,11 +9,13 @@ import (
 func TestOpenRejectsInvalidConfig(t *testing.T) {
 	cases := []struct {
 		name string
-		cfg  store.Config
+		cfg  Config
 		want string
 	}{
-		{"remote plaintext", remotePlain(), "TLSMode"},
+		{"remote plaintext", remotePlaintext(), "TLSMode"},
 		{"zero ttl", zeroTTL(), "TTL"},
+		// Validate must run before Open dials the cache.
+		{"pool bound", poolBound(), "MaxEntries"},
 	}
 	for _, tc := range cases {
 		t.Run(tc.name, func(t *testing.T) {
@@ -34,3 +36,15 @@ func TestDefaults(t *testing.T) {
 		t.Fatalf("MaxEntries = %d, want 10000", cfg.MaxEntries)
 	}
 }
+
+// TestProductionDoesNotImportStore keeps the store package out of production code.
+//
+//nolint:paralleltest // reads the module graph once
+func TestProductionDoesNotImportStore(t *testing.T) {
+	pkgs := loadPackages(t, "./cmd/...", "./internal/...")
+	for _, p := range pkgs {
+		if imports(p, "example.com/widgets/internal/store") {
+			t.Errorf("%s imports the store package", p.PkgPath)
+		}
+	}
+}
diff --git a/internal/server/server.go b/internal/server/server.go
index 9897331..922830f 100644
--- a/internal/server/server.go
+++ b/internal/server/server.go
@@ -1,11 +1,15 @@
 package server
 
 import (
+	"example.com/widgets/internal/cacheconfig"
 	"example.com/widgets/internal/store"
 )
 
 // New returns a server that reads through the cache.
-func New(cfg store.Config) (*Server, error) {
+func New(cfg cacheconfig.Config) (*Server, error) {
+	if err := cfg.Validate(); err != nil {
+		return nil, err
+	}
 	c, err := store.OpenCache(cfg)
 	if err != nil {
 		return nil, err
`;

const PATCH_107 = `diff --git a/internal/store/writer.go b/internal/store/writer.go
index 252ae41..f1abd4c 100644
--- a/internal/store/writer.go
+++ b/internal/store/writer.go
@@ -2,8 +2,9 @@ package store
 
 // Write stores rows for one table version.
 func (w *Writer) Write(version int, rows []Row) error {
-	if version < w.minVersion {
+	if version <= w.minVersion {
 		return ErrStale
 	}
+	w.minVersion = version
 	return w.db.Insert(rows)
 }
`;

const FINDINGS_101: FindingsResult = {
  status: "reviewed",
  skip_reason: "",
  approval: {
    verdict: "approve_once_ci_passes",
    reason:
      "ran the build, vet, and the changed packages' tests · skipped the integration tests, which need a cache server",
  },
  findings: [
    {
      id: "1",
      path: "internal/cacheconfig/config_test.go",
      line: 18,
      side: "RIGHT",
      in_diff: true,
      title: "The pool bound case repeats a rule TestValidate covers",
      draft:
        "**nit:** The table is here to show that `Open` runs `Config.Validate` before it dials the cache, and one bad config shows that. \"pool bound\" re-checks a rule that `TestValidate` already covers. Could we drop it?",
      kind: "nit",
    },
    {
      id: "2",
      path: "internal/cacheconfig/config_test.go",
      line: 43,
      side: "RIGHT",
      in_diff: true,
      title: "The import test could be a depguard rule",
      draft:
        "**nit:** `TestProductionDoesNotImportStore` could be a `depguard` rule in `.golangci.yaml`, which catches the import at lint time for every package. Keeping the test is fine too.",
      kind: "nit",
    },
  ],
};

const FINDINGS_107: FindingsResult = {
  status: "reviewed",
  skip_reason: "",
  approval: { verdict: "look_first", reason: "ran the store tests · finding 1 needs the author" },
  findings: [
    {
      id: "1",
      path: "internal/store/writer.go",
      line: 5,
      side: "RIGHT",
      in_diff: true,
      title: "A retried write of the same version now fails",
      draft:
        "**issue:** With `<=`, a client that retries a write of the version it just wrote gets `ErrStale`, and the retry loop in `sync.go` gives up after it. `TestWriteRetry` fails at this commit and passes at the merge base.",
      kind: "caller_visible_bug",
    },
    {
      id: "2",
      path: "internal/store/writer.go",
      line: 8,
      side: "RIGHT",
      in_diff: true,
      title: "minVersion changes without the writer's lock",
      draft: "**question:** Two writers share this `Writer` in `server.go`. Should this hold `w.mu` like `Flush` does?",
      kind: "question",
    },
  ],
};

/** An invented two-file patch: a new retry policy in src/retry.rs and the client that starts using it. */
export const RETRY_PATCH = [
  "diff --git a/src/retry.rs b/src/retry.rs",
  "new file mode 100644",
  "--- /dev/null",
  "+++ b/src/retry.rs",
  "@@ -0,0 +1,8 @@",
  "+pub struct RetryPolicy {",
  "+    pub attempts: u32,",
  "+}",
  "+",
  "+impl RetryPolicy {",
  "+    pub fn delay(&self, n: u32) -> u64 {",
  "+        250 * 2u64.pow(n)",
  "+    }",
  "diff --git a/src/client.rs b/src/client.rs",
  "--- a/src/client.rs",
  "+++ b/src/client.rs",
  "@@ -1,4 +1,5 @@",
  " fn send(body: &[u8]) {",
  "-    for _ in 0..3 { try_once(body); }",
  "+    let policy = RetryPolicy { attempts: 5 };",
  "+    retry(&policy, body);",
  " }",
  " ",
  "",
].join("\n");

const RETRY_FINDINGS: FindingsResult = {
  status: "reviewed",
  skip_reason: "",
  approval: { verdict: "approve_once_ci_passes", reason: "Small and tested." },
  findings: [
    { id: "1", path: "src/retry.rs", line: 7, side: "RIGHT", in_diff: true, title: "The delay overflows", draft: "**nit:** `2u64.pow` overflows after 64 attempts.", kind: "nit" },
  ],
};

/**
 * The retry review's findings and drafts with each kind of draft card: finding 1 included, finding 2
 * left out by the user, and two candidates the review left out, which start left out by Wooper.
 */
export function retryLeftOut(): { findings: FindingsResult; drafts: Drafts } {
  return {
    findings: {
      ...structuredClone(RETRY_FINDINGS),
      findings: [
        ...structuredClone(RETRY_FINDINGS.findings),
        { id: "2", path: "src/retry.rs", line: 2, side: "RIGHT", in_diff: true, title: "Attempts could be a u8", draft: "**nit:** No policy needs more than 255 attempts.", kind: "nit" },
      ],
      dropped: [
        { id: "d1", path: "src/client.rs", line: 2, side: "RIGHT", in_diff: true, title: "Five attempts could be a setting", body: "**question:** Should five attempts be a setting?", reason: "The PR's description says the uploads team chose five." },
        { id: "d2", path: "src/retry.rs", line: 3, side: "RIGHT", in_diff: true, title: "Derive Debug", body: "`RetryPolicy` could derive `Debug`.", reason: "No caller prints it." },
      ],
    },
    drafts: { event: "APPROVE", message: "", findings: { "1": { included: true }, "2": { included: false } } },
  };
}

/**
 * The overview of the retry review: two layers (the policy, then the client, to skim), two places to
 * look, and the calls one failed upload makes before and after.
 */
export function retryOverview(): Overview {
  return {
    verdict_reason: "The policy is small and its tests pass.",
    places: [
      {
        id: "p1",
        title: "The delay doubles without a cap",
        context: "The upload client asks `RetryPolicy` how long to wait before it retries a failed upload.",
        does: "Waits twice as long before each retry of an upload.",
        risk: "After 20 attempts the delay is hours.",
        check: "Does `delay` stop growing before the upload's timeout?",
        evidence: { kind: "read", detail: "read `delay`" },
        path: "src/retry.rs",
        start_line: 6,
        end_line: 8,
      },
      { id: "p2", title: "Five attempts, not three", reason: "Uploads now try twice more.", evidence: { kind: "ran", detail: "ran the client tests" }, path: "src/client.rs", start_line: 2, end_line: 3 },
    ],
    layers: [
      { id: "l1", title: "The retry policy", intent: "A new type that says how often to retry.", read_hint: "read", ranges: [{ path: "src/retry.rs", start_line: 1, end_line: 8 }] },
      { id: "l2", title: "The client uses it", intent: "The loop gives way to the policy.", read_hint: "skim", ranges: [{ path: "src/client.rs", start_line: 1, end_line: 4 }] },
    ],
    flow: {
      title: "A failed upload",
      input: 'send(b"x") while the server answers 503',
      calls: [
        { from: "client", to: "server", label: "try_once", status: "removed", old_label: null, path: null, line: null },
        { from: "client", to: "policy", label: "retry", status: "added", old_label: null, path: "src/client.rs", line: 3 },
        { from: "policy", to: "policy", label: "delay(n)", status: "changed", old_label: "sleep(0)", path: "src/retry.rs", line: 7 },
      ],
    },
    checked: ["Ran the client tests at head and base"],
    not_checked: ["Didn't run the upload integration suite"],
  };
}

/**
 * The retry review's About this PR as reviews write it today: the point, why, what with before and
 * now, how with two links to code, two design decisions, one of them inferred, where it fits, and
 * three terms.
 */
export function retryExplainer(): NonNullable<Overview["explainer"]> {
  return {
    point: "Makes the upload client ride out a short server outage instead of losing the upload.",
    why: "Someone on a train uploads a 2 GB file, the connection drops for two seconds, and the upload fails though the server came back.",
    what: "A failed upload, one file sent to the server, now retries up to five times, waiting longer before each try.",
    before: "Before this PR, a server that answered 503 for 2 seconds lost the upload.",
    now: "Now the same outage only delays it by about 3 seconds.",
    how: "`send` in `src/client.rs` asks `RetryPolicy` in `src/retry.rs` how long to wait after each failed try, and stops after the fifth.",
    code: [
      { name: "RetryPolicy", path: "src/retry.rs", line: 1 },
      { name: "send", path: "src/client.rs", line: 2 },
    ],
    decisions: [
      { choice: "Doubles the wait after each try.", alternative: "A fixed one-second wait.", tradeoff: "Backs off fast from a server that is down, but the fifth wait is 16 seconds.", path: "src/retry.rs", line: 7 },
      { choice: "Keeps the policy in the client.", alternative: "Let each caller pass its own policy.", tradeoff: "One rule for every upload, but a caller can't ask for fewer tries.", inferred: true },
    ],
    how_it_fits: "PR 4 of 6 in the widgets stack: the PRs below change storage, and the one above shows each retry's wait.",
    glossary: [
      { term: "upload", definition: "One file the client sends to the server, in one or more requests." },
      { term: "retry policy", definition: "The rule that says how many times to try again and how long to wait before each try." },
      { term: "503", definition: "The HTTP status a server sends when it is overloaded or down for a moment." },
    ],
  };
}

/**
 * The retry review's PR, #131, as PR 4 of a widgets stack of six as stack.json saves it: the four
 * PRs the fake lists in ownStack's order, and #135 above, a draft no review lists.
 */
export function widgetsStack(): SavedStack {
  const prs: [number, string][] = [
    [101, "refactor(cache): separate the cache configuration"],
    [107, "fix(store): make writers honor version constraints"],
    [120, "feat(api): page the orders list"],
    [131, "feat(upload): retry uploads with a policy"],
    [133, "feat(projects): check names before they name a bucket"],
    [135, "feat(upload): show each retry's wait in the upload progress bar"],
  ];
  return {
    prs: prs.map(([pr, title], i) => ({
      pr,
      title,
      state: "open",
      draft: pr === 135,
      base_ref: i === 0 ? "main" : `stack/${prs[i - 1][0]}`,
      head_ref: `stack/${pr}`,
    })),
    cut: false,
    fetched_at: "2031-07-27T09:00:00-07:00",
  };
}

/**
 * The retry review's overview with the parts runs before them lack: before and now with the code
 * line, undo and can-break, a gap with how to check it beside an older one-line gap, and a label for
 * each PR of widgetsStack, in two areas unless areas is false, when #135 has none either.
 */
export function retryOverviewWithExtras(areas = true): Overview {
  const label = (pr: number, words: string, area: string) => ({ pr, label: words, ...(areas ? { area } : {}) });
  return {
    ...retryOverview(),
    undo: { level: "easy", reason: "a revert puts the fixed loop back; nothing is stored." },
    can_break: "Uploads from `src/client.rs` only; downloads keep their own loop.",
    not_checked: [
      "Didn't run the upload integration suite",
      { gap: "Waits past the upload's 30 s timeout: the sandbox has no slow server.", how: "Run `cargo test -p client -- --ignored slow_server` against a server that answers 503 for a minute, and watch for the 30 s timeout." },
    ],
    stack_labels: [
      label(101, "Separate cache settings", "Storage"),
      label(107, "Writers honor versions", "Storage"),
      label(120, "Page the orders list", "API and client"),
      label(131, "Retry uploads with a policy", "API and client"),
      label(133, "Check project names", "Storage"),
      ...(areas ? [label(135, "Show each retry's wait", "API and client")] : []),
    ],
  };
}

/**
 * Calls with long participant names and long labels, in the retry review's files, to see that every
 * name and label stays in its box: the dev host shows them with ?flow=long.
 */
export function longFlow(): NonNullable<Overview["flow"]> {
  return {
    title: "Importing a conversation into a dataset",
    input: "openImport(conversationImportId) from a conversation row's menu",
    calls: [
      { from: "ConversationRowActions", to: "DatasetImportProvider", label: "openImport(conversationImportId)", status: "added", old_label: null, path: "src/client.rs", line: 3 },
      { from: "DatasetImportProvider", to: "datasetImports.run mutation", label: "mutateAsync({ datasetId, conversationImportId, overwriteExistingRows })", status: "changed", old_label: "mutate({ datasetId })", path: "src/retry.rs", line: 7 },
      { from: "datasetImports.run mutation", to: "createDatasetImport run", label: "createDatasetImportRun(input)", status: "same", old_label: null, path: null, line: null },
      { from: "createDatasetImport run", to: "DatasetImportProgressSubscriptionManagerWithRetries", label: "subscribeToProgress(runId)", status: "removed", old_label: null, path: null, line: null },
      { from: "createDatasetImport run", to: "createDatasetImport run", label: "validateRowsAgainstSchema(rows, schemaVersion)", status: "added", old_label: null, path: "src/retry.rs", line: 6 },
      { from: "createDatasetImport run", to: "ConversationRowActions", label: "onImportFinished({ importedRowCount })", status: "added", old_label: null, path: null, line: null },
    ],
  };
}

/**
 * Calls whose labels are whole sentences, as a review's flow may give them, to see each wrap onto as
 * many lines as it needs instead of being cut: the dev host shows them with ?flow=wrap.
 */
export function wrapFlow(): NonNullable<Overview["flow"]> {
  return {
    title: "Running the migration tests",
    input: "go test ./internal/migrate/... against a fresh database",
    calls: [
      { from: "test main", to: "containers", label: "start Redis and PostgreSQL once for the whole suite and share them across every package", status: "changed", old_label: "start one PostgreSQL container for each test package", path: "src/client.rs", line: 3 },
      { from: "test main", to: "migrate", label: "rewrite each CREATE TABLE that names a tablespace to use the default one, then run it on the test server", status: "removed", old_label: null, path: null, line: null },
      { from: "migrate", to: "database", label: "SHOW CREATE TABLE for each table the migration touched, compared column by column", status: "changed", old_label: "SHOW CREATE TABLE for every table in the database", path: "src/retry.rs", line: 7 },
      { from: "migrate", to: "migrate", label: "add the owner comment above each partitioned table, so the schema matches the checked-in dump", status: "changed", old_label: "add a comment above each table", path: "src/retry.rs", line: 6 },
      { from: "database", to: "migrate", label: "createTableStatementWithPartitionSettingsAndOwnerComment(table)", status: "added", old_label: null, path: null, line: null },
      { from: "migrate", to: "test main", label: "ok", status: "same", old_label: null, path: null, line: null },
    ],
  };
}

/**
 * An invented patch in the shape git writes for a review's diff.patch: four changed Go files in one
 * folder, each with git's 12-digit index line and one hunk whose header names the function, as in a
 * review whose Diff once showed nothing.
 */
export const ORDERS_PATCH = [
  "diff --git a/services/shop/internal/orders/sort.go b/services/shop/internal/orders/sort.go",
  "index 0a1b2c3d4e5f..5f4e3d2c1b0a 100644",
  "--- a/services/shop/internal/orders/sort.go",
  "+++ b/services/shop/internal/orders/sort.go",
  "@@ -10,7 +10,6 @@ func (in SortInput) parse() (query, error) {",
  " \tfor _, order := range in.OrderBy {",
  " \t\tpath := order.Path",
  "-\t\tif path[0] != sortRoot {",
  "-\t\t\treturn query{}, errNoVersion",
  "+\t\tif len(path) == 0 || path[0] != sortRoot {",
  " \t\t}",
  " \t}",
  " \treturn q, nil",
  "diff --git a/services/shop/internal/orders/sort_test.go b/services/shop/internal/orders/sort_test.go",
  "index 1b2c3d4e5f6a..6a5f4e3d2c1b 100644",
  "--- a/services/shop/internal/orders/sort_test.go",
  "+++ b/services/shop/internal/orders/sort_test.go",
  "@@ -40,3 +40,6 @@ func TestSortRejects(t *testing.T) {",
  " \t_, err := svc.Sort(ctx, bad)",
  " \trequire.Error(t, err)",
  "+\t_, err = svc.Sort(ctx, SortInput{OrderBy: []Ordering{{}}})",
  "+\trequire.ErrorIs(t, err, ErrInvalid)",
  "+\trequire.ErrorContains(t, err, \"say which version\")",
  " }",
  "diff --git a/services/shop/internal/orders/field.go b/services/shop/internal/orders/field.go",
  "index 2c3d4e5f6a7b..7b6a5f4e3d2c 100644",
  "--- a/services/shop/internal/orders/field.go",
  "+++ b/services/shop/internal/orders/field.go",
  "@@ -20,6 +20,9 @@ const (",
  " )",
  " ",
  " func (r Root) Field(name string, path Path) (Field, error) {",
  "+\tif len(path) == 0 {",
  "+\t\treturn Field{}, keyError(name, \"name a field\")",
  "+\t}",
  " \troot := path[0]",
  " \tvar field Field",
  " \tvar member Root",
  "diff --git a/services/shop/internal/orders/field_test.go b/services/shop/internal/orders/field_test.go",
  "index 3d4e5f6a7b8c..8c7b6a5f4e3d 100644",
  "--- a/services/shop/internal/orders/field_test.go",
  "+++ b/services/shop/internal/orders/field_test.go",
  "@@ -60,3 +60,7 @@ func TestRoots(t *testing.T) {",
  " \t}",
  " }",
  "+",
  "+func TestFieldNeedsAPath(t *testing.T) {",
  "+\t_, err := Roots.Field(\"filter\", nil)",
  "+\trequire.ErrorIs(t, err, ErrInvalid)",
  "+}",
  "",
].join("\n");

/**
 * An invented patch of one changed Go file with three hunks far apart, for Show more lines: its lines
 * between and around the hunks come from the fake host's head file (inventedLines). Review 101's
 * comments sit on lines 18 and 43, inside the first two hunks.
 */
/**
 * An invented diff for regions of code (CodeRegions.tsx): a changed Go handler with changed imports,
 * two new Go files, and a new TypeScript hook file with an import block, types, and helpers that its
 * functions call. regionsFixture.patch holds it as `git diff` writes it.
 */
export const REGIONS_PATCH = REGIONS_PATCH_TEXT;

export const HUNKS_PATCH = [
  "diff --git a/internal/cacheconfig/config_test.go b/internal/cacheconfig/config_test.go",
  "index 1a2b3c4d5e6f..6f5e4d3c2b1a 100644",
  "--- a/internal/cacheconfig/config_test.go",
  "+++ b/internal/cacheconfig/config_test.go",
  "@@ -15,6 +15,7 @@ func TestValidate(t *testing.T) {",
  " \tcases := []struct {",
  " \t\tname string",
  " \t\tcfg  Config",
  "+\t\twant string",
  " \t}{",
  " \t\t{\"remote without TLS\", Config{Addr: \"cache:6379\"}},",
  " \t\t{\"zero TTL\", Config{Addr: \"localhost\"}},",
  "@@ -41,6 +42,6 @@ func TestValidate(t *testing.T) {",
  " \tfor _, c := range cases {",
  " \t\tt.Run(c.name, func(t *testing.T) {",
  "-\t\t\tif err := c.cfg.Validate(); err == nil {",
  "+\t\t\tif err := c.cfg.Validate(); err == nil || err.Error() != c.want {",
  " \t\t\t\tt.Fatalf(\"Validate() = %v\", err)",
  " \t\t\t}",
  " \t\t})",
  "@@ -88,6 +89,10 @@ func TestValidate(t *testing.T) {",
  " ",
  " func TestOpenLocal(t *testing.T) {",
  " \tc := Config{Addr: \"localhost\", TTL: time.Minute}",
  "+\tif err := c.Validate(); err != nil {",
  "+\t\tt.Fatal(err)",
  "+\t}",
  "+",
  " \tif _, err := Open(c); err != nil {",
  " \t\tt.Fatal(err)",
  " \t}",
  "",
].join("\n");

/** An invented Go patch: a new name rule in internal/projects/name.go, and Create, which checks it instead of slugify, removed. */
export const NAME_PATCH = [
  "diff --git a/internal/projects/name.go b/internal/projects/name.go",
  "new file mode 100644",
  "--- /dev/null",
  "+++ b/internal/projects/name.go",
  "@@ -0,0 +1,11 @@",
  "+package projects",
  "+",
  '+import "regexp"',
  "+",
  "+// namePattern is what a bucket name allows.",
  "+var namePattern = regexp.MustCompile(`^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$`)",
  "+",
  "+// ValidateName says why a project name can't name a bucket.",
  "+func ValidateName(name string) error {",
  "+\treturn check(namePattern.MatchString(name))",
  "+}",
  "diff --git a/internal/projects/create.go b/internal/projects/create.go",
  "--- a/internal/projects/create.go",
  "+++ b/internal/projects/create.go",
  "@@ -10,8 +10,6 @@",
  " func Create(name string) (*Project, error) {",
  "-\tbucket := slugify(name)",
  "-\treturn newProject(name, bucket)",
  "+\tif err := ValidateName(name); err != nil {",
  "+\t\treturn nil, err",
  "+\t}",
  "+\treturn newProject(name, name)",
  " }",
  "-",
  "-func slugify(name string) string {",
  "-\treturn strings.ToLower(name)",
  "-}",
  "",
].join("\n");

/**
 * The name review's places.patch: the files its places name with 6 unchanged lines around each change,
 * so create.go also shows the comment above Create, which NAME_PATCH's 3 lines leave out.
 */
export const NAME_PLACES_PATCH = [
  ...NAME_PATCH.split("\n").slice(0, 19),
  "@@ -7,11 +7,9 @@",
  " ",
  " // Create makes a project and the bucket it stores files in.",
  " // It refuses a name ValidateName refuses.",
  ...NAME_PATCH.split("\n").slice(20),
].join("\n");

const NAME_FINDINGS: FindingsResult = {
  status: "reviewed",
  skip_reason: "",
  approval: { verdict: "approve_once_ci_passes", reason: "Small and tested." },
  findings: [{ id: "1", path: "internal/projects/name.go", line: 6, side: "RIGHT", in_diff: true, title: "Two dashes pass", draft: "**nit:** `namePattern` lets `a--b` through.", kind: "nit" }],
};

/** The overview of the name review: two layers and two places to look, and no calls before and after. */
export function nameOverview(): Overview {
  return {
    verdict_reason: "Small and tested.",
    places: [
      { id: "p1", title: "Names with spaces now fail", reason: "`slugify` used to fix them.", evidence: { kind: "read", detail: "read `Create`" }, path: "internal/projects/create.go", start_line: 11, end_line: 13 },
      { id: "p2", title: "Two dashes pass", reason: "`namePattern` lets `a--b` through.", evidence: { kind: "ran", detail: "ran `TestValidateName`" }, path: "internal/projects/name.go", start_line: 6, end_line: 6 },
    ],
    layers: [
      { id: "rule", title: "The name rule", intent: "What a bucket name allows.", read_hint: "read", ranges: [{ path: "internal/projects/name.go", start_line: 1, end_line: 11 }] },
      { id: "create", title: "Create checks names", intent: "The check replaces slugify.", read_hint: "read", ranges: [{ path: "internal/projects/create.go", start_line: 10, end_line: 15 }] },
    ],
    flow: null,
    checked: [
      "Ran go test ./internal/projects/...",
      "Ran `go test -race ./internal/projects -run 'TestValidateName|TestCreateRejectsInvalidNames|TestCreateKeepsValidNames'`",
    ],
    not_checked: ["Didn't create a real bucket"],
  };
}

/**
 * How the changed code of NAME_PATCH connects: ValidateName and namePattern added, Create changed,
 * slugify removed, and two unchanged callers, one of which only a search for ValidateName's name
 * found, so it may call a different ValidateName.
 */
export function nameConnections(): Connections {
  return {
    nodes: [
      { id: "validate", name: "projects.ValidateName", kind: "func", path: "internal/projects/name.go", line: 9, change: "added", lines_changed: 3 },
      { id: "pattern", name: "projects.namePattern", kind: "var", path: "internal/projects/name.go", line: 6, change: "added", lines_changed: 1 },
      { id: "create", name: "projects.Create", kind: "func", path: "internal/projects/create.go", line: 10, change: "changed", lines_changed: 6 },
      { id: "slugify", name: "projects.slugify", kind: "func", path: "internal/projects/create.go", line: 15, change: "removed", lines_changed: 4 },
      { id: "handle", name: "api.handleCreate", kind: "func", path: "internal/api/projects.go", line: 41, change: "unchanged", lines_changed: 0 },
      { id: "signup", name: "api.signup", kind: "func", path: "internal/api/users.go", line: 30, change: "unchanged", lines_changed: 0 },
    ],
    edges: [
      { from: "handle", to: "create", kind: "calls", found_by: "gopls" },
      { from: "create", to: "validate", kind: "calls", found_by: "gopls" },
      { from: "validate", to: "pattern", kind: "uses", found_by: "gopls" },
      { from: "signup", to: "validate", kind: "calls", found_by: "name_search" },
    ],
    limits: ["Callers outside example-org/widgets aren't searched.", "gopls couldn't load internal/legacy, so its callers come from name search."],
  };
}

/**
 * How a TypeScript change connects: the trace sidebar shows token counts from a new formatTokens.
 * TypeScript's language service found every link but exportReport's, in plain JavaScript outside
 * TypeScript's project, which only a search for formatTokens found.
 */
export function typeScriptConnections(): Connections {
  return {
    nodes: [
      { id: "format", name: "formatTokens", kind: "func", path: "web/src/trace/tokens.ts", line: 9, change: "added", lines_changed: 3 },
      { id: "sidebar", name: "TraceSidebar", kind: "func", path: "web/src/trace/TraceSidebar.tsx", line: 8, change: "changed", lines_changed: 2 },
      { id: "page", name: "TracePage", kind: "func", path: "web/src/trace/TracePage.tsx", line: 31, change: "unchanged", lines_changed: 0 },
      { id: "report", name: "exportReport", kind: "func", path: "web/scripts/report.js", line: 14, change: "unchanged", lines_changed: 0 },
    ],
    edges: [
      { from: "page", to: "sidebar", kind: "calls", found_by: "typescript" },
      { from: "sidebar", to: "format", kind: "calls", found_by: "typescript" },
      { from: "report", to: "format", kind: "calls", found_by: "name_search" },
    ],
    limits: ["TypeScript's project leaves out web/scripts, which is plain JavaScript, so its callers come from name search."],
  };
}

/**
 * Which changed lines of NAME_PATCH the tests ran: no test ran lines 11 and 12 of create.go, in the
 * first place to look, nor line 14 after it. TestValidateName ran name.go's lines 6 and 10: it
 * caught the change Wooper made to line 10 on purpose, but no test noticed the one to line 6, the
 * second place to look.
 */
export function nameTestGaps(): TestGaps {
  return {
    measured: true,
    reason: null,
    tool: "go test -coverprofile",
    lines: [
      { path: "internal/projects/create.go", line: 11, status: "not_run" },
      { path: "internal/projects/create.go", line: 12, status: "not_run" },
      { path: "internal/projects/create.go", line: 14, status: "not_run" },
      { path: "internal/projects/name.go", line: 6, status: "survived", change: "`{1,61}` to `{1,62}`" },
      { path: "internal/projects/name.go", line: 10, status: "caught", change: "`namePattern.MatchString(name)` to `!namePattern.MatchString(name)`" },
    ],
    summary: { changed_lines: 15, run: 2, not_run: 3, survived: 1, caught: 1 },
    limits: ["Wooper changed only lines a test ran, one change on each.", "Tests of other packages that call Create didn't run."],
  };
}

/** Example inputs run through NAME_PATCH's functions: Create at base and head, where "a b" now fails, and ValidateName, which only the head has. */
export function nameExamples(): Examples {
  return {
    functions: [
      { name: "projects.Create", path: "internal/projects/create.go", line: 10 },
      { name: "projects.ValidateName", path: "internal/projects/name.go", line: 9 },
    ],
    rows: [
      { function: "projects.Create", input: '"abc"', before: '&Project{Name: "abc", Bucket: "abc"}', after: '&Project{Name: "abc", Bucket: "abc"}', status: "same", label: "ran_base_and_head", note: null },
      { function: "projects.Create", input: '"a b"', before: '&Project{Name: "a b", Bucket: "a b"}', after: 'error: name "a b" can\'t name a bucket', status: "different", label: "ran_base_and_head", note: null },
      { function: "projects.Create", input: '"x"', before: '&Project{Name: "x"}', after: '&Project{Name: "x"}', status: "flaky", label: "ran_base_and_head", note: "the two runs at base gave different results" },
      { function: "projects.Create", input: '""', before: null, after: null, status: "error", label: "ran_base_and_head", note: "the run at base timed out" },
      { function: "projects.ValidateName", input: '"a--b"', before: null, after: "nil", status: "different", label: "ran_head_only", note: "new in this PR" },
      { function: "projects.ValidateName", input: '"Q3"', before: null, after: null, status: "same", label: "not_compared", note: "the test didn't build" },
    ],
    limits: ["Create ran with an in-memory store, not a real bucket."],
  };
}

/** The retry review, which wrote an overview, and the name review, which also saved its connections, test gaps, and examples. */
/** The retry PR's description, in Markdown, as its author wrote it. */
export const RETRY_DESCRIPTION = [
  "## Why",
  "",
  "Uploads gave up after **3** quick tries, so a short outage lost the file.",
  "",
  "## What",
  "",
  "- Adds `RetryPolicy`, which waits twice as long before each try.",
  "- The client tries 5 times.",
  "",
  "Fixes #118.",
].join("\n");

/** A made-up description in Markdown with links of each kind, a badge, a screenshot, and an image
 * GitHub lost, as its author wrote it. */
export const MEDIA_DESCRIPTION = [
  "## Why",
  "",
  "[![CI](https://img.shields.io/badge/CI-passing-green)](https://github.com/example-org/widgets/actions)",
  "",
  "Uploads gave up after **3** quick tries. Fixes #118; see [the retry notes](docs/retries.md) and [the outage report](https://status.example.com/incidents/42).",
  "",
  '<img width="640" height="240" alt="Upload retries" src="https://github.com/user-attachments/assets/1111" />',
  "",
  "![Old chart](https://github.com/user-attachments/assets/2222)",
  "",
  "- [x] Retries back off",
  "- [ ] Docs",
].join("\n");

/** MEDIA_DESCRIPTION as GitHub draws it, with each image's address as Wooper saves it: image 0 the
 * badge, 1 the screenshot, 2 the one GitHub lost. It also holds what the page must drop: a script, an
 * event handler, and a javascript: link. */
export const MEDIA_DESCRIPTION_HTML = `<h2 dir="auto">Why</h2>
<p dir="auto"><a href="https://github.com/example-org/widgets/actions"><img src="wooper-image:0" alt="CI" data-canonical-src="https://img.shields.io/badge/CI-passing-green" style="max-width: 100%;"></a></p>
<p dir="auto" onclick="alert(1)">Uploads gave up after <strong>3</strong> quick tries. Fixes <a class="issue-link js-issue-link" href="https://github.com/example-org/widgets/issues/118">#118</a>; see <a href="docs/retries.md">the retry notes</a> and <a href="https://status.example.com/incidents/42" rel="nofollow">the outage report</a>.<script>window.hacked = true</script></p>
<p dir="auto"><a target="_blank" rel="noopener noreferrer" href="wooper-image:1"><img width="640" height="240" alt="Upload retries" src="wooper-image:1" style="max-width: 100%;"></a></p>
<p dir="auto"><a target="_blank" rel="noopener noreferrer" href="wooper-image:2"><img src="wooper-image:2" alt="Old chart" style="max-width: 100%;"></a></p>
<ul class="contains-task-list">
<li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" checked disabled> Retries back off</li>
<li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled> Docs <a href="javascript:alert(1)">here</a></li>
</ul>`;

/** What became of MEDIA_DESCRIPTION_HTML's images. */
export function mediaDescriptionImages(): DescriptionImage[] {
  return [{ type: "image/svg+xml" }, { type: "image/png" }, { error: "GitHub answered HTTP 404" }];
}

/** A made-up image n of a description as a data URL: a badge for 0, and a chart of upload retries
 * for any other. */
export function fakeImage(n: number): string {
  const svg =
    n === 0
      ? `<svg xmlns="http://www.w3.org/2000/svg" width="90" height="20"><rect width="40" height="20" fill="#555"/><rect x="40" width="50" height="20" fill="#4c1"/><g fill="#fff" font-family="Verdana" font-size="11"><text x="8" y="14">CI</text><text x="45" y="14">passing</text></g></svg>`
      : `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="240" viewBox="0 0 640 240"><rect width="640" height="240" fill="#eef3fb"/><g fill="#3b6fd8">${[1, 2, 4, 8, 16].map((h, i) => `<rect x="${60 + i * 110}" y="${200 - h * 11}" width="60" height="${h * 11}"/>`).join("")}</g><text x="20" y="30" font-family="Helvetica" font-size="18" fill="#223">Wait before each upload try (s)</text></svg>`;
  return `data:image/svg+xml;base64,${btoa(svg)}`;
}

/** What Wooper last read of the retry PR for the PR tab: one failed check, one pending, two passed,
 * and one skipped, on the head after the reviewed one. */
export function retryPrDetails(): PrDetails {
  const run = (n: number) => `https://github.com/example-org/widgets/actions/runs/${n}`;
  return {
    fetched_at: "2031-07-27T17:05:00-07:00",
    head_sha: "cccc2222dddd",
    labels: ["backend", "needs-qa"],
    base_ref: "main",
    head_ref: "sam/upload-retry",
    reviewers: [{ login: "ana", state: "approved" }, { login: "lee", state: "changes_requested" }],
    requested_reviewers: ["example-org/storage"],
    checks: {
      state: "failure",
      total: 5,
      items: [
        { name: "build", workflow: "CI", state: "passed", url: run(1), summary: null },
        { name: "test", workflow: "CI", state: "failed", url: run(2), summary: "1 test failed\nretry::tests::delay_is_capped: assertion failed: delay(64) < Duration::from_secs(600)" },
        { name: "lint", workflow: "CI", state: "pending", url: run(3), summary: null },
        { name: "ci/coverage", workflow: null, state: "passed", url: "https://coverage.example/widgets/131", summary: null },
        { name: "deploy-preview", workflow: "Preview", state: "skipped", url: null, summary: null },
      ],
    },
  };
}

export const RETRY_RUN = "20310727T020000Z-131";
export const NAME_RUN = "20310727T021000Z-133";

const DOCKER: Cause = { id: "docker_unavailable", summary: "Docker isn't running", scope: "all" };
const NO_FINDINGS: Cause = { id: "agent_no_findings", summary: "The review agent left no usable findings", scope: "pr" };
const NOTHING_ELSE = { failure: null, cause: null };

export function reviewRecords(): RunRecord[] {
  return [
    // Listed only when a test adds them to the status.
    ...notReviewed().records,
    {
      run_id: RETRY_RUN,
      repo: "example-org/widgets",
      pr: 131,
      title: "feat(upload): retry uploads with a policy",
      author: "sam",
      head_sha: "2252c0f0a1b2",
      outcome: "reviewed",
      findings: RETRY_FINDINGS,
      patch: RETRY_PATCH,
      ...NOTHING_ELSE,
      extras: {
        overview: retryOverview(),
        commits_since_review: [
          { sha: "aaaa1111bbbb", title: "client: log each retry", author: "sam", at: "2031-07-27T16:00:00-07:00", files: ["src/client.rs"] },
          { sha: "cccc2222dddd", title: "docs: retries", author: "sam", at: "2031-07-27T17:00:00-07:00", files: ["README.md"] },
        ],
        co_change: [{ path: "src/server.rs", partner: "src/client.rs", ratio: 0.8, commits: 10 }],
        description: RETRY_DESCRIPTION,
        pr_details: retryPrDetails(),
      },
    },
    {
      run_id: NAME_RUN,
      repo: "example-org/widgets",
      pr: 133,
      title: "feat(projects): check names before they name a bucket",
      author: "morgan",
      head_sha: "5e8f1a2b3c4d",
      outcome: "reviewed",
      findings: NAME_FINDINGS,
      patch: NAME_PATCH,
      ...NOTHING_ELSE,
      extras: { description: "Projects check their names before they get a bucket.", overview: nameOverview(), commits_since_review: [], connections: nameConnections(), test_gaps: nameTestGaps(), examples: nameExamples(), places_patch: NAME_PLACES_PATCH },
    },
    {
      run_id: "20310727T010246Z-101",
      repo: "example-org/widgets",
      pr: 101,
      title: "refactor(cache): separate the cache configuration",
      author: "alex",
      head_sha: "4012ccf3a9d1",
      outcome: "reviewed",
      findings: FINDINGS_101,
      patch: PATCH_101,
      ...NOTHING_ELSE,
    },
    {
      run_id: "20310727T011502Z-107",
      repo: "example-org/widgets",
      pr: 107,
      title: "fix(store): make writers honor version constraints",
      author: "jordan",
      head_sha: "f1abd4c90b2e",
      outcome: "reviewed",
      findings: FINDINGS_107,
      patch: PATCH_107,
      ...NOTHING_ELSE,
    },
    // The first review of #107, which the one above supersedes.
    {
      run_id: "20310726T120000Z-107",
      repo: "example-org/widgets",
      pr: 107,
      title: "fix(store): make writers honor version constraints",
      author: "jordan",
      head_sha: "0b7e2d91aa40",
      outcome: "reviewed",
      findings: FINDINGS_107,
      patch: PATCH_107,
      ...NOTHING_ELSE,
    },
    {
      run_id: "20310727T005510Z-109",
      repo: "sample-org/gadgets",
      pr: 109,
      title: "keep only shared types in domain",
      author: "riley",
      head_sha: "9c2e71d04b5a",
      outcome: "failed",
      findings: null,
      patch: "",
      failure: "the review run exited 0 without findings; see its stderr.log\n",
      cause: NO_FINDINGS,
    },
    {
      run_id: "20310727T014000Z-120",
      repo: "example-org/widgets",
      pr: 120,
      title: "feat(api): page the orders list",
      author: "casey",
      head_sha: "7a3f09c2d1e8",
      outcome: "running",
      findings: null,
      patch: null,
      ...NOTHING_ELSE,
    },
    {
      run_id: "20310727T013000Z-115",
      repo: "example-org/widgets",
      pr: 115,
      title: null,
      author: null,
      head_sha: "5d1c0a7e33b9",
      outcome: "waiting",
      findings: null,
      patch: null,
      failure: null,
      cause: DOCKER,
    },
  ];
}

/** A review whose PR the user neither parked nor removed. */
const UNMARKED = { hold: null, removed_by_user: false };

/** What a StatusReview says when nothing more happened to it: none of these fields' cases apply. */
export const PLAIN_REVIEW = {
  provider: null, additions: null, deletions: null, changed_files: null, nothing_to_review: null, verdict_reason: null,
  carried_drafts: 0, progress: null, rebased: null, rerun_queued_at: null, rerun_start: null, rerun_ahead: null, rerun_words: null,
  rerun_requested: false, rerun_forced: false, not_reviewed_reason: null, retry: null, next_review: null, stack: null,
} as const;

/** Why the review agent declined each Not reviewed review, by PR, as an older review prompt let it
 * decline an untagged team ask that was not small. */
const DECLINED: Record<number, string> = {
  140: "This untagged team ask is not small or mechanical: it rewrites the invoice exporter (about 420 added and 110 deleted lines) to stream rows in batches.",
  141: "This untagged team ask is not small or mechanical: it moves every report query to the new reader across 18 files.",
};

/** The reviews the review agent declined, which no status lists unless a test adds them: their
 * records, which wooper-show reads, and what wooper-status says of them, in Not reviewed. */
export function notReviewed(): { records: RunRecord[]; reviews: StatusReview[]; items: StatusItem[] } {
  const prs = [
    { pr: 140, title: "feat(billing): stream the invoice export", author: "quinn", head: "e0c41a9b7d22", started: "2031-07-26T17:40:00-07:00", ended: "2031-07-26T17:43:10-07:00" },
    { pr: 141, title: "refactor(reports): read reports through the new reader", author: "taylor", head: "a71f3c0e9b55", started: "2031-07-26T17:30:00-07:00", ended: "2031-07-26T17:32:05-07:00" },
  ];
  const runId = (pr: number) => `20310727T00${pr === 140 ? "40" : "30"}00Z-${pr}`;
  return {
    records: prs.map((p) => ({
      run_id: runId(p.pr),
      repo: "example-org/billing",
      pr: p.pr,
      title: p.title,
      author: p.author,
      head_sha: p.head,
      outcome: "reviewed" as const,
      findings: { status: "skipped" as const, skip_reason: DECLINED[p.pr], approval: { verdict: "look_first" as const, reason: "Skipped before review." }, findings: [] },
      patch: PATCH_101,
      ...NOTHING_ELSE,
    })),
    reviews: prs.map((p) => ({
      ...PLAIN_REVIEW, run_id: runId(p.pr), repo: "example-org/billing", pr: p.pr, title: p.title, author: p.author,
      url: `https://github.com/example-org/billing/pull/${p.pr}`, started_at: p.started, ended_at: p.ended, outcome: "reviewed" as const,
      verdict: "look_first" as const, skipped: true, findings: 0, safe_to_approve: false, submitted: null, needs_you: false, cause: null,
      head_sha: p.head, pr_head_sha: p.head, ...UNMARKED, not_reviewed_reason: DECLINED[p.pr],
    })),
    items: prs.map((p) => ({
      id: runId(p.pr), group: "not-reviewed", title: p.title, detail: `billing#${p.pr} · @${p.author} · ${DECLINED[p.pr]}`, dot: "idle" as const,
      project: null, updated_at: p.ended, route: `/reviews/${runId(p.pr)}`, actions: ["review-anyway", "park", "remove"],
    })),
  };
}

/** One day of wooper-status's rounds_by_day: how many of its rounds ended with each result. */
const day = (date: string, done: number, poll_failed = 0, interrupted = 0, skipped = 0) => ({ date, done, poll_failed, interrupted, skipped });

export function status(): StatusWithReviews {
  return {
    paused: false,
    next_round: "2031-07-27T15:45:00-07:00",
    round: { running: false, started_at: null, step: null, reviewing: [] },
    last_round: {
      started_at: "2031-07-27T15:15:01-07:00",
      ended_at: "2031-07-27T15:22:40-07:00",
      result: "done",
      selected: 2,
      reviews: [
        { pr: "example-org/widgets#101", outcome: "reviewed" },
        { pr: "example-org/widgets#115", outcome: "waiting" },
      ],
    },
    sync: {
      last: { format: 1, started_at: "2031-07-27T15:15:01-07:00", ended_at: "2031-07-27T15:15:03-07:00", result: "done",
        message: "1 with new commits", asked: 7, calls: 1,
        counts: { merged: 0, closed: 0, new_commits: 1, error: 0, open: 6, not_asked: 0 },
        rate_limit: { limit: 5000, remaining: 4990, reset_at: "2031-07-27T16:00:00-07:00", cost: 1 }, errors: [] },
      to_ask: 7,
    },
    blocked: { ...DOCKER, scope: "all", since: "2031-07-27T15:22:40-07:00", waiting: 1 },
    reviews: [
      { ...PLAIN_REVIEW, run_id: NAME_RUN, repo: "example-org/widgets", pr: 133, title: "feat(projects): check names before they name a bucket",
        author: "morgan", url: "https://github.com/example-org/widgets/pull/133", started_at: "2031-07-26T19:10:00-07:00",
        ended_at: "2031-07-26T19:24:12-07:00", outcome: "reviewed", verdict: "approve_once_ci_passes", skipped: false, findings: 1,
        safe_to_approve: true, submitted: null, needs_you: true, cause: null, head_sha: "5e8f1a2b3c4d",
        pr_head_sha: "5e8f1a2b3c4d", ...UNMARKED },
      { ...PLAIN_REVIEW, run_id: RETRY_RUN, repo: "example-org/widgets", pr: 131, title: "feat(upload): retry uploads with a policy",
        author: "sam", url: "https://github.com/example-org/widgets/pull/131", started_at: "2031-07-26T19:00:00-07:00",
        ended_at: "2031-07-26T19:12:30-07:00", outcome: "reviewed", verdict: "approve_once_ci_passes", skipped: false, findings: 1,
        safe_to_approve: true, submitted: null, needs_you: true, cause: null, head_sha: "2252c0f0a1b2",
        pr_head_sha: "cccc2222dddd", ...UNMARKED },
      { ...PLAIN_REVIEW, run_id: "20310727T014000Z-120", repo: "example-org/widgets", pr: 120, title: "feat(api): page the orders list", author: "casey",
        url: "https://github.com/example-org/widgets/pull/120", started_at: "2031-07-26T18:40:00-07:00", ended_at: null,
        outcome: "running", verdict: null, skipped: false, findings: 0, safe_to_approve: false, submitted: null, needs_you: false,
        cause: null, head_sha: "7a3f09c2d1e8", pr_head_sha: "7a3f09c2d1e8", ...UNMARKED },
      { ...PLAIN_REVIEW, run_id: "20310727T013000Z-115", repo: "example-org/widgets", pr: 115, title: null, author: null, url: "https://github.com/example-org/widgets/pull/115",
        started_at: "2031-07-26T18:30:00-07:00", ended_at: null, outcome: "waiting", verdict: null, skipped: false, findings: 0,
        safe_to_approve: false, submitted: null, needs_you: false, cause: DOCKER, head_sha: "5d1c0a7e33b9",
        pr_head_sha: "5d1c0a7e33b9", ...UNMARKED },
      { ...PLAIN_REVIEW, run_id: "20310727T011502Z-107", repo: "example-org/widgets", pr: 107, title: "fix(store): make writers honor version constraints",
        author: "jordan", url: "https://github.com/example-org/widgets/pull/107", started_at: "2031-07-26T18:15:02-07:00",
        ended_at: "2031-07-26T18:31:27-07:00", outcome: "reviewed", verdict: "look_first", skipped: false, findings: 2,
        safe_to_approve: false, submitted: null, needs_you: true, cause: null, head_sha: "f1abd4c90b2e",
        pr_head_sha: "c83d20e7f6a1", ...UNMARKED, pr_state: "open", new_commits: 3 },
      { ...PLAIN_REVIEW, run_id: "20310727T010246Z-101", repo: "example-org/widgets", pr: 101, title: "refactor(cache): separate the cache configuration",
        author: "alex", url: "https://github.com/example-org/widgets/pull/101", started_at: "2031-07-26T18:02:46-07:00",
        ended_at: "2031-07-26T18:14:58-07:00", outcome: "reviewed", verdict: "approve_once_ci_passes", skipped: false, findings: 2,
        safe_to_approve: true, submitted: null, needs_you: true, cause: null, head_sha: "4012ccf3a9d1",
        pr_head_sha: "4012ccf3a9d1", ...UNMARKED },
      { ...PLAIN_REVIEW, run_id: "20310727T005510Z-109", repo: "sample-org/gadgets", pr: 109, title: "keep only shared types in domain",
        author: "riley", url: "https://github.com/sample-org/gadgets/pull/109", started_at: "2031-07-26T17:55:10-07:00",
        ended_at: "2031-07-26T18:02:31-07:00", outcome: "failed", verdict: null, skipped: false, findings: 0, safe_to_approve: false,
        submitted: null, needs_you: true, cause: NO_FINDINGS, head_sha: "9c2e71d04b5a", pr_head_sha: "9c2e71d04b5a", ...UNMARKED },
      { ...PLAIN_REVIEW, run_id: "20310726T120000Z-107", repo: "example-org/widgets", pr: 107, title: "fix(store): make writers honor version constraints",
        author: "jordan", url: "https://github.com/example-org/widgets/pull/107", started_at: "2031-07-26T05:00:00-07:00",
        ended_at: "2031-07-26T05:16:10-07:00", outcome: "reviewed", verdict: "look_first", skipped: false, findings: 2,
        safe_to_approve: false, submitted: null, needs_you: false, cause: null, head_sha: "0b7e2d91aa40",
        pr_head_sha: "c83d20e7f6a1", ...UNMARKED },
    ],
    queued: [],
    cause_reviews: [],
    cleanups: [],
    stuck: 0,
    home: "/Users/sam",
    // Polls that failed two days in a row, Jul 16 and 17, as while GitHub can't be reached; rounds stopped
    // partway on Jul 15 and 24; an afternoon paused on Jul 22; no rounds on Jul 13, 19, and 20; and today,
    // the round above.
    rounds_by_day: [
      day("2031-07-13", 0),
      day("2031-07-14", 28),
      day("2031-07-15", 27, 0, 1),
      day("2031-07-16", 9, 19),
      day("2031-07-17", 0, 29),
      day("2031-07-18", 26, 1),
      day("2031-07-19", 0),
      day("2031-07-20", 0),
      day("2031-07-21", 29),
      day("2031-07-22", 13, 0, 0, 15),
      day("2031-07-23", 28),
      day("2031-07-24", 27, 0, 2),
      day("2031-07-25", 28),
      day("2031-07-26", 3),
      day("2031-07-27", 1),
    ],
    // The same reviews in status format 2, as lib/wooper.py's status_v2 lists them.
    format: 2,
    agent: { words: "Can't review · Docker isn't running", dot: "error" },
    blockers: [{ id: "docker_unavailable", title: "Docker isn't running", dot: "error", route: "/causes/docker_unavailable", action: "check" }],
    items: [
      { id: NAME_RUN, group: "ready", title: "feat(projects): check names before they name a bucket",
        detail: "widgets#133 · @morgan · 1 finding", dot: "success", project: null,
        updated_at: "2031-07-26T19:24:12-07:00", route: `/reviews/${NAME_RUN}`, actions: ["rerun", "park", "remove"] },
      { id: RETRY_RUN, group: "ready", title: "feat(upload): retry uploads with a policy",
        detail: "widgets#131 · @sam · 1 finding", dot: "success", project: null,
        updated_at: "2031-07-26T19:12:30-07:00", route: `/reviews/${RETRY_RUN}`, actions: ["rerun", "park", "remove"] },
      { id: "20310727T014000Z-120", group: "reviewing", title: "feat(api): page the orders list",
        detail: "widgets#120 · @casey · reviewing since Jul 26", dot: "running", project: null,
        updated_at: "2031-07-26T18:40:00-07:00", route: "/reviews/20310727T014000Z-120", actions: ["park"] },
      { id: "20310727T011502Z-107", group: "look", title: "fix(store): make writers honor version constraints",
        detail: "widgets#107 · @jordan · 2 findings · 3 new commits since review", dot: "attention", project: null,
        updated_at: "2031-07-26T18:31:27-07:00", route: "/reviews/20310727T011502Z-107", actions: ["rerun", "park", "remove"] },
      { id: "20310727T013000Z-115", group: "waiting", title: "example-org/widgets#115",
        detail: "widgets#115 · waiting · Docker isn't running", dot: "idle", project: null,
        updated_at: "2031-07-26T18:30:00-07:00", route: "/reviews/20310727T013000Z-115", actions: ["rerun", "park", "remove"] },
      { id: "20310727T010246Z-101", group: "ready", title: "refactor(cache): separate the cache configuration",
        detail: "widgets#101 · @alex · 2 findings", dot: "success", project: null,
        updated_at: "2031-07-26T18:14:58-07:00", route: "/reviews/20310727T010246Z-101", actions: ["rerun", "park", "remove"] },
      { id: "20310727T005510Z-109", group: "failed", title: "keep only shared types in domain",
        detail: "gadgets#109 · @riley · The review agent left no usable findings", dot: "error", project: null,
        updated_at: "2031-07-26T18:02:31-07:00", route: "/reviews/20310727T005510Z-109", actions: ["rerun", "park", "remove"] },
    ],
    truncated: false,
  };
}

/** How each kind of review in manyReviews stands in status format 2: its group, its dot, and its
 * outcome. Reviewing holds a running review and a queued one; Done, the submitted, a merged PR's, and
 * one a newer push made moot. */
const STANDINGS = {
  ready: { group: "ready", dot: "success", outcome: "reviewed" },
  look: { group: "look", dot: "attention", outcome: "reviewed" },
  failed: { group: "failed", dot: "error", outcome: "failed" },
  running: { group: "reviewing", dot: "running", outcome: "running" },
  queued: { group: "reviewing", dot: "idle", outcome: "waiting" },
  waiting: { group: "waiting", dot: "idle", outcome: "waiting" },
  approved: { group: "done", dot: "idle", outcome: "reviewed" },
  commented: { group: "done", dot: "idle", outcome: "reviewed" },
  merged: { group: "done", dot: "idle", outcome: "reviewed" },
  unsubmitted: { group: "done", dot: "idle", outcome: "reviewed" },
} satisfies Record<string, { group: string; dot: Dot; outcome: StatusReview["outcome"] }>;
type Standing = keyof typeof STANDINGS;

const MANY_TITLES = [
  "feat(search): rank exact matches first",
  "fix(billing): stop charging a retried invoice twice",
  "refactor(auth): keep token refresh in one client",
  "perf(export): stream rows instead of buffering the file",
  "fix(queue): release a job's lease when its worker exits",
  "feat(orders): page the orders list by cursor",
  "chore(deps): bump the HTTP client to 4.2",
  "fix(webhooks): retry deliveries with backoff",
  "feat(metrics): count cache hits per tenant",
  "test(schema): cover the migration's rollback",
  "fix(upload): resume an upload after a dropped connection",
  "refactor(cache): split reads from writes",
  "feat(invoices): show the tax line on every invoice",
  "fix(auth): end sessions after a password change",
  "docs(api): document the rate-limit headers",
  "feat(export): export a filtered view as CSV",
  "fix(search): keep the cursor stable across pages",
];
const MANY_AUTHORS = ["alex", "sam", "morgan", "riley", "casey", "jordan", "taylor", "quinn"];
const MANY_REPOS = ["example-org/widgets", "example-org/billing", "sample-org/gadgets"];
const MANY_FAILURES = ["The review ran past its time limit", "The review agent left no usable findings", "The setup script failed"];

/**
 * A busy day of invented reviews, for the dev page's ?reviews=many: today, 6 ready to approve, 9 that
 * need a look, 4 failed, 2 under way and 1 queued, 3 held back by Docker, and 64 done, so Done shows 50
 * and pages; and 3 older reviews that still wait on you. Today's are spread from midnight to now, so
 * the page's Today holds them whatever the time.
 */
/** A review that waits to start, of example-org/widgets's PR pr, never reviewed before: in the running
 * round's queue behind `ahead` others, or for the next round at 10:00. */
export function queuedReview(pr: number, when: "this-round" | "next-round", ahead = 0): QueuedReview {
  const thisRound = when === "this-round";
  return {
    repo: "example-org/widgets",
    pr,
    kind: "first review",
    head_sha: "7e3952299338",
    title: `PR ${pr}`,
    author: null,
    url: `https://github.com/example-org/widgets/pull/${pr}`,
    reason: null,
    run_id: null,
    when,
    start: thisRound ? "waits" : "scheduled",
    ahead,
    starts_at: thisRound ? null : "2031-07-28T10:00:00-07:00",
    words: thisRound ? `first review · ${ahead ? `${ahead} ahead` : "starts next"}` : "first review · starts at 10:00",
    can_start: false,
  };
}

/** The fixture's reviews, with PRs 150, 151, and 152 waiting in the running round's queue, behind PR
 * 120's review, which runs, and PR 160 waiting for the next round. */
export function queuedReviews(): Pick<StatusWithReviews, "reviews" | "items" | "queued"> {
  const base = status();
  return {
    reviews: base.reviews,
    items: base.items,
    queued: [queuedReview(150, "this-round", 0), queuedReview(151, "this-round", 1), queuedReview(152, "this-round", 2), queuedReview(160, "next-round")],
  };
}

/** An approval as Devin's smart mode asks for one (src/answer.rs): a long command, and Devin's
 * options, three of which would allow the call for the session or always. */
export function devinApproval(): Approval {
  return {
    id: "5c0f9e2a7b1d4e3f8a6b9c0d1e2f3a4b",
    title: "Ran git, gh, echo",
    detail: 'cd /Users/sam/.cache/wooper/checkouts/example-org-widgets/0/head && git remote -v; gh api user; echo "EXIT:$?"',
    options: [
      { option_id: "allow_once", label: "Allow", kind: "allow_once" },
      { option_id: "allow_session", label: "Yes, allow `git remote` commands (this session)", kind: "allow_always" },
      { option_id: "allow_always", label: "Yes, always allow `git remote` commands in `head`", kind: "allow_always" },
      { option_id: "allow_always_global", label: "Yes, always allow `git remote` commands in all projects", kind: "allow_always" },
      { option_id: "reject_once", label: "Reject", kind: "reject_once" },
    ],
    asked_at: "2031-07-27T03:07:00Z",
  };
}

/** Each AI's ask model, as wooper show gives it: what a conversation that chooses no model runs on. */
export const ASK_MODELS: AskModels = { claude: "opus", codex: "gpt-5.5", devin: "claude-opus-5-5-medium" };

/** The models and efforts `ai` offers an Ask conversation, as wooper ask-choices lists them:
 * Claude Code's and Codex's one model with efforts apart, Devin's each effort a model of its own. */
export function modelChoices(ai: Ai): AgentChoices {
  const efforts = (model: string, label: string, list: string[], window: number) =>
    list.map((effort) => ({ model, effort, fast: false, label: `${label} ${effort[0].toUpperCase()}${effort.slice(1)}`, window }));
  const families =
    ai === "codex"
      ? [{ id: "gpt-5.5", label: "GPT-5.5", options: efforts("gpt-5.5", "GPT-5.5", ["low", "medium", "high"], 400_000) }]
      : ai === "devin"
        ? [
            {
              id: "claude-opus-5.5",
              label: "Claude Opus 5.5",
              options: ["medium", "high"].map((effort) => ({ model: `claude-opus-5-5-${effort}`, effort, fast: false, label: `Claude Opus 5.5 ${effort[0].toUpperCase()}${effort.slice(1)}`, window: 200_000 })),
            },
            { id: "swe-1.6", label: "SWE-1.6", options: [{ model: "swe-1-6", effort: null, fast: false, label: "SWE-1.6", window: 128_000 }] },
          ]
        : [
            { id: "opus", label: "Opus 5.5", options: efforts("opus", "Opus 5.5", ["low", "medium", "high"], 200_000) },
            { id: "sonnet", label: "Sonnet 5", options: efforts("sonnet", "Sonnet 5", ["medium", "high"], 1_000_000) },
            { id: "haiku", label: "Haiku 4.5", options: [{ model: "haiku", effort: null, fast: false, label: "Haiku 4.5", window: 200_000 }] },
          ];
  return { ai, fetchedAt: "2031-07-27T09:00:00Z", stale: false, families };
}

/** Ask conversations about review `runId`, as wooper show --asks lists them, to see their
 * composers: a question on Claude Code at Opus 5.5 High whose context is 61% full, and a swarm
 * agent's, on this Mac; or, with place "provider", the same on Devin in the review's sandbox. */
export function askChats(runId: string, place: "mac" | "provider" = "mac"): AskChat[] {
  const devin = place === "provider";
  const chat = (n: number, text: string, answer: string, more: Partial<AskChat>): AskChat => {
    const id = n.toString(16).padStart(32, "a");
    return {
      id,
      run_id: runId,
      agent: devin ? "devin" : "claude",
      ai: devin ? "devin" : "claude",
      choice: devin ? { ai: "devin", model: "claude-opus-5-5-high" } : { ai: "claude", model: "opus", effort: "high" },
      level: devin ? "full" : "auto",
      place,
      quote: null,
      from: null,
      finding: null,
      started_at: "2031-07-27T01:00:00Z",
      context: "Wooper review: example-org/widgets#133",
      chat: {
        format: 1,
        id,
        status: "idle",
        items: [
          { kind: "user", id: `${id}-u`, text, at: 0 },
          { kind: "assistant", id: `${id}-a`, text: answer, streaming: false },
          { kind: "ended", id: `${id}-e`, reason: "completed", error: null },
        ],
        queue: [],
        queue_held: false,
        context: { used: 122_000, window: 200_000, compacts_at: 160_000, last_turn: { input: 3_200, cache_read: 118_000, cache_write: 800, output: 900 }, turns_total: { input: 9_100, cache_read: 240_000, cache_write: 5_200, output: 2_700 } },
        first_seq: 0,
        has_older: false,
        has_newer: false,
        total: 3,
      },
      ...more,
    };
  };
  return [
    chat(1, "Who calls ValidateName now?", "Two callers: `CreateProject` and the import job, both through `slugify`.", {}),
    chat(2, "Try to break the PR with edge-case inputs.", "A name of only dashes now gives an empty slug.", { kind: "swarm", angle: "inputs" }),
  ];
}

/** The fixture's reviews with NAME_RUN's as a review of local work (wooper review-local-work) on
 * branch search-v2 of a long checkout path, with uncommitted changes, which ran on CoreWeave and lists
 * in Your local work. */
export function localReviews(): Pick<StatusWithReviews, "reviews" | "items"> {
  const base = status();
  const local = { path: "/Users/sam/src/example-org/widgets-worktrees/search-v2-with-a-long-name", branch: "search-v2", snapshot: true };
  return {
    reviews: base.reviews.map((r) =>
      r.run_id === NAME_RUN ? { ...r, pr: null, url: null, title: "search-v2 · local work", needs_you: false, local, provider: "coreweave" } : r,
    ),
    items: base.items.map((i) =>
      i.id === NAME_RUN ? { ...i, group: "local", title: "search-v2 · local work", detail: "widgets · uncommitted changes · needs a look · 2 comments", actions: ["remove"] } : i,
    ),
  };
}

/** The fixture's reviews with NAME_RUN's review running and its agent waiting on approval. */
export function approvalReviews(approval: Approval = devinApproval(), now = new Date()): Pick<StatusWithReviews, "reviews" | "items"> {
  const base = status();
  const ago = (ms: number) => new Date(now.getTime() - ms).toISOString();
  const words = `Waiting on your approval since 11:58 AM · ${approval.title}`;
  return {
    reviews: base.reviews.map((r) =>
      r.run_id === NAME_RUN
        ? {
            ...r,
            outcome: "running",
            ended_at: null,
            needs_you: false,
            verdict: null,
            findings: 0,
            progress: {
              phase: "agent",
              label: "Agent",
              phase_started_at: ago(12 * 60_000),
              command: null,
              last_output: null,
              provider: null,
              last_activity_at: ago(1_000),
              stall_minutes: 10,
              stalled_since: null,
              offline: false,
              recoveries: [],
              recoveries_left: 2,
              approvals: [approval],
            },
          }
        : r,
    ),
    items: base.items.map((item) =>
      item.id === NAME_RUN
        ? { ...item, group: "reviewing", dot: "attention", detail: `widgets#133 · @ana · ${words}`, progress_words: words, actions: ["skip"] }
        : item,
    ),
  };
}

export function manyReviews(now = new Date()): Pick<StatusWithReviews, "reviews" | "items"> {
  const done: Standing[] = ["approved", "commented", "merged", "approved", "unsubmitted", "merged", "approved", "commented"];
  const standings: Standing[] = [
    ...Array<Standing>(6).fill("ready"),
    ...Array<Standing>(9).fill("look"),
    ...Array<Standing>(4).fill("failed"),
    "running",
    "running",
    "queued",
    ...Array<Standing>(3).fill("waiting"),
    ...Array.from({ length: 64 }, (_, i) => done[i % done.length]),
  ];
  const midnight = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const step = (now.getTime() - midnight) / (standings.length + 1);
  const dated: [Standing, Date][] = [
    ...standings.map((standing, i): [Standing, Date] => [standing, new Date(midnight + step * (i + 1))]),
    ...[2, 3, 5].map((days, i): [Standing, Date] => [i === 1 ? "ready" : "look", new Date(midnight - days * 86_400_000 + 10 * 3_600_000)]),
  ];
  const clock = (iso: string) => new Date(iso).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
  const pairs = dated.map(([standing, started], i): [StatusReview, StatusItem] => {
    const { group, dot, outcome } = STANDINGS[standing];
    const pr = 200 + i;
    const repo = MANY_REPOS[i % MANY_REPOS.length];
    const author = MANY_AUTHORS[i % MANY_AUTHORS.length];
    const title = MANY_TITLES[i % MANY_TITLES.length];
    const runId = `${started.toISOString().replace(/[-:]/g, "").slice(0, 15)}Z-${pr}`;
    const ended = outcome === "running" || outcome === "waiting" ? null : new Date(started.getTime() + 9 * 60_000).toISOString();
    const findings = outcome === "reviewed" ? (i % 4) + (standing === "ready" ? 0 : 1) : 0;
    const submitted = standing === "approved" || standing === "commented" ? { event: standing === "approved" ? ("APPROVE" as const) : ("COMMENT" as const), at: ended! } : null;
    const cause: Cause | null =
      standing === "failed" ? { id: `failed_${pr}`, summary: MANY_FAILURES[i % MANY_FAILURES.length], scope: "pr" } : standing === "waiting" ? DOCKER : null;
    const words: Record<Standing, string> = {
      ready: findings === 0 ? "no findings" : plural(findings, "finding"),
      look: plural(findings, "finding"),
      failed: cause?.summary ?? "",
      running: `reviewing since ${clock(started.toISOString())}`,
      queued: "waiting for the next round",
      waiting: "waiting · Docker isn't running",
      approved: `approved ${clock(ended!)}`,
      commented: `commented ${clock(ended!)}`,
      merged: "merged",
      unsubmitted: "not submitted",
    };
    return [
      { ...PLAIN_REVIEW, run_id: runId, repo, pr, title, author, url: `https://github.com/${repo}/pull/${pr}`, started_at: started.toISOString(), ended_at: ended, outcome,
        verdict: outcome !== "reviewed" ? null : standing === "ready" || standing === "approved" ? "approve_once_ci_passes" : "look_first", skipped: false,
        findings, safe_to_approve: standing === "ready", submitted, needs_you: group === "ready" || group === "look" || group === "failed", cause,
        head_sha: "3c9e5a1f7b20", pr_head_sha: "3c9e5a1f7b20", hold: null, pr_state: standing === "merged" ? "merged" : "open", removed_by_user: false },
      { id: runId, group, title, detail: `${repo.split("/")[1]}#${pr} · @${author} · ${words[standing]}`, dot, project: null,
        updated_at: ended ?? started.toISOString(), route: `/reviews/${runId}`,
        actions: outcome === "running" ? ["park"] : submitted ? ["rerun", "remove"] : ["rerun", "park", "remove"] },
    ];
  });
  // Newest first, as wooper-status lists them.
  pairs.sort((a, b) => Date.parse(b[0].started_at) - Date.parse(a[0].started_at));
  return { reviews: pairs.map(([review]) => review), items: pairs.map(([, item]) => item) };
}

/** manyReviews with two invented stacks among them, each listed bottom first by PR number: four
 * widgets PRs, failed, needs a look, ready, and queued, and three billing PRs, two that need a look and
 * one under review. */
export function stackedReviews(now = new Date()): Pick<StatusWithReviews, "reviews" | "items"> {
  const all = manyReviews(now);
  const stacks: [string, string, number[]][] = [
    ["example-org/widgets", "main", [215, 206, 203, 221]],
    ["example-org/billing", "release/2031-07", [210, 213, 219]],
  ];
  for (const [repo, base, prs] of stacks) {
    prs.forEach((pr, i) => {
      const review = all.reviews.find((r) => r.pr === pr)!;
      review.stack = {
        id: `${repo}#${prs[0]}`,
        position: i + 1,
        size: prs.length,
        parent: i === 0 ? null : `${repo}#${prs[i - 1]}`,
        children: i === prs.length - 1 ? [] : [`${repo}#${prs[i + 1]}`],
        bottom_base_ref: base,
      };
    });
  }
  return all;
}

/** The fake host's own widgets reviews as one stack of five onto main, for the dev page's
 * ?reviews=stack, whose reviews open: 101 ready, 107 needs a look, 120 under review, 131 and 133 ready,
 * bottom first, each with its size and the reason its review gives. */
export function ownStack(): Pick<StatusWithReviews, "reviews" | "items"> {
  const all = status();
  const prs = [101, 107, 120, 131, 133];
  const reasons: Record<number, string> = {
    101: "The cache settings move as they were; the cache tests pass.",
    107: "ran the store tests · finding 1 needs the author",
    131: "The policy is small and its tests pass.",
    133: "Small and tested.",
  };
  const sizes: Record<number, { additions: number; deletions: number; changed_files: number }> = {
    101: { additions: 64, deletions: 41, changed_files: 3 },
    107: { additions: 78, deletions: 1, changed_files: 2 },
    120: { additions: 212, deletions: 18, changed_files: 6 },
    131: { additions: 35, deletions: 4, changed_files: 2 },
    133: { additions: 22, deletions: 9, changed_files: 3 },
  };
  const newest = new Set<string>();
  for (const review of all.reviews) {
    if (review.pr === null) continue;
    const at = prs.indexOf(review.pr);
    if (review.repo !== "example-org/widgets" || at < 0 || newest.has(String(review.pr))) continue;
    newest.add(String(review.pr));
    review.verdict_reason = reasons[review.pr] ?? null;
    Object.assign(review, sizes[review.pr]);
    review.stack = {
      id: "example-org/widgets#101",
      position: at + 1,
      size: prs.length,
      parent: at === 0 ? null : `example-org/widgets#${prs[at - 1]}`,
      children: at === prs.length - 1 ? [] : [`example-org/widgets#${prs[at + 1]}`],
      bottom_base_ref: "main",
    };
  }
  return { reviews: all.reviews, items: all.items };
}

/** What bin/wooper-settings get prints for a config that sets its agents and models and leaves the
 * rest to Wooper's defaults. */
export function settings(): Record<string, unknown> {
  return {
    schedule: { interval_minutes: 15, start: "10:00", end: "18:00", days: ["mon", "tue", "wed", "thu", "fri"] },
    poll: { timeout_minutes: 10 },
    ai: { use: "Claude Code", advanced: { review: "Same as above", ask: "Same as above", poll: "Same as above", rewrite_places: "Same as above", swarm: "Same as above" } },
    agents: {
      claude: { review_model: "opus", poll_model: "sonnet" },
      devin: { review_model: "claude-opus-4-high", poll_model: "claude-sonnet-4" },
    },
    review: { timeout_minutes: 60, local_parallel: 3, provider_parallel: 5, skills: ["code-review"] },
    ask: { timeout_minutes: 10 },
    sync: { interval_minutes: 15 },
    runs_on: { review: "claude", ask: "claude", poll: "claude", rewrite_places: "claude", swarm: "claude" },
  };
}

/** An invented stack of four in example-org/widgets that wooper request finds, bottom first: Jamie's
 * ledger rows change, whose first PR Wooper already reviewed at its head. */
export function requestStack(): RequestedPr[] {
  const titles = ["Add the ledger rows table", "Write ledger rows from the ingest worker", "Read ledger rows in the rows query", "Show ledger rows in the runs table"];
  return titles.map((title, i) => {
    const pr = 301 + i;
    const reviewed = i === 0;
    return {
      repo: "example-org/widgets",
      pr,
      url: `https://github.com/example-org/widgets/pull/${pr}`,
      title,
      author: "jamie",
      state: "open",
      draft: false,
      base_ref: i === 0 ? "main" : `jamie/ledger-rows-${i}`,
      head_ref: `jamie/ledger-rows-${i + 1}`,
      head_sha: `${pr}`.padEnd(40, "a"),
      additions: 40 * (i + 1),
      deletions: 2,
      changed_files: i + 2,
      stack: {
        id: 1,
        position: i + 1,
        size: titles.length,
        parent: i === 0 ? null : `example-org/widgets#${pr - 1}`,
        children: i === titles.length - 1 ? [] : [`example-org/widgets#${pr + 1}`],
        base_sha: i === 0 ? null : `${pr - 1}`.padEnd(40, "a"),
      },
      reviewed_at_head: reviewed,
      queueable: true,
      selected: !reviewed,
      notes: reviewed ? ["reviewed at this head"] : [],
      queued: null,
    };
  });
}

/** A merged PR wooper request finds alone: example-org/widgets#290. */
export function mergedRequest(): RequestedPr {
  return {
    ...requestStack()[0],
    pr: 290,
    url: "https://github.com/example-org/widgets/pull/290",
    title: "Drop the old rows cache",
    author: "jordan",
    state: "merged",
    base_ref: "main",
    head_ref: "jordan/drop-cache",
    stack: { id: 1, position: 1, size: 1, parent: null, children: [], base_sha: null },
    reviewed_at_head: false,
    queueable: false,
    selected: false,
    notes: ["merged on GitHub, so not queued"],
  };
}

/** What wooper processes prints while a round reviews: wooper run, its round, a review on a
 * provider, a fix agent, a kept sandbox's keeper, and a provider cleanup; nothing stuck or left. */
export function processes(): Processes {
  return {
    stuck: [],
    running: [
      { id: "run", kind: "run", title: "wooper run", detail: "", pid: 92857, started_at: "2031-07-26T16:20:00-07:00" },
      { id: "round", kind: "round", title: "Round", detail: "Reviewing widgets#120", pid: 41022, started_at: "2031-07-27T15:15:01-07:00" },
      { id: "review:20310727T014000Z-120", kind: "review", title: "Review · widgets#120", detail: "Agent since 6:41 PM", pid: 41030, started_at: "2031-07-26T18:40:00-07:00", run_id: "20310727T014000Z-120", place: "coreweave" },
      { id: `ask:${RETRY_RUN}/2`, kind: "fix", title: "Fix agent · widgets#131", detail: "Fixes the review's comments", pid: 51100, started_at: "2031-07-26T19:20:00-07:00", run_id: RETRY_RUN },
      { id: "keeper:2a51fc48", kind: "keeper", title: "Sandbox keeper · widgets#131 review sandbox", detail: "", pid: 51200, started_at: "2031-07-26T19:15:00-07:00", ends: "deletes in 8 min", place: "coreweave" },
      { id: "pid:51340", kind: "reaper", title: "Provider cleanup · widgets#107", detail: "Deletes the stopped review's environments", pid: 51340, started_at: "2031-07-27T15:20:00-07:00", run_id: "20310727T011502Z-107", ends: "within 20 s", place: "coreweave" },
    ],
    left_behind: [],
  };
}
