"use strict";

// node:test suite for bauded/web/removal-controller.js. No package, no browser,
// no build step: `node --test bauded/web/tests/` runs it beside removal.test.js,
// which is what scripts/check-web-suites.sh does for the gate and for CI.
//
// The controller is driven only through what createRemovalController returns.
// Its environment is the six injected deps, and the doubles below stand in for
// them the way app.js binds them: `request` behaves like api() in app.js, which
// resolves parsed JSON on 2xx and rejects with an Error whose `message` is the
// raw response text and whose `status` is the HTTP status.
//
// Every fixture is a daemon shape: the GET /rows body as Manager::rows serves
// it in bauded/src/manager.rs, and RemovalReport as baude-core/src/removal.rs
// serialises it. RowKey and RemovalTarget are externally tagged
// ({"checkout":7}); PersistenceOutcome is internally tagged
// ({"outcome":"saved"}).

const test = require("node:test");
const assert = require("node:assert/strict");

const BaudeRemoval = require("../removal.js");

// Loaded per test, so a missing module or a missing export fails the test that
// needs it by name rather than failing the file before any test is reported.
function controllerModule() {
  return require("../removal-controller.js");
}

const HOME = "/Users/joe";
const REPO_PATH = `${HOME}/code/repo`;
const WORKTREES = `${HOME}/.local/share/baude/worktrees/claude/repository-1`;

// ---- fixture factories: the shapes GET /rows serves ----

// The repository's own main checkout: named for the folder, not managed.
function mainCheckout(overrides = {}) {
  return {
    checkout_key: 5,
    repository_key: 1,
    display_name: "repo",
    branch: "main",
    path: REPO_PATH,
    role: "main",
    managed_by_baude: false,
    archived: false,
    session_id: 2,
    ...overrides,
  };
}

// A worktree baude created: display name is `repo:topic`.
function worktreeCheckout(overrides = {}) {
  return {
    checkout_key: 7,
    repository_key: 1,
    display_name: "repo:topic",
    branch: "topic",
    path: `${WORKTREES}/topic-7`,
    role: "managed_branch",
    managed_by_baude: true,
    archived: false,
    session_id: 3,
    ...overrides,
  };
}

function repositoryRow(overrides = {}) {
  return {
    repository_key: 1,
    display_name: "repo",
    path: REPO_PATH,
    health: { status: "available" },
    checkouts: [mainCheckout(), worktreeCheckout()],
    ...overrides,
  };
}

function standaloneRow(overrides = {}) {
  return {
    standalone_key: 2,
    display_name: "notes",
    path: `${HOME}/notes`,
    archived: false,
    session_id: 4,
    ...overrides,
  };
}

// A GET /rows body: one object, two arrays.
function rowsBody(overrides = {}) {
  return {
    repositories: [repositoryRow()],
    standalone: [standaloneRow()],
    ...overrides,
  };
}

// The POST /removals/preview answer for checkout 7: planned, nothing done yet.
function previewReport(overrides = {}) {
  return {
    target: { checkout: 7 },
    planned: true,
    rows_removed: [{ checkout: 7 }],
    runtimes_killed: [{ row: { checkout: 7 }, agent_pid: 4101, shell_pid: 4102 }],
    paths_deleted: [`${WORKTREES}/topic-7`],
    paths_kept: [REPO_PATH],
    already_removed: [],
    readers_parked: [],
    persistence: { outcome: "planned" },
    cleared: [],
    clearing_failures: [],
    ...overrides,
  };
}

// The POST /removals 200 for the same target: executed and saved.
function executedReport(overrides = {}) {
  return previewReport({
    planned: false,
    persistence: { outcome: "saved" },
    ...overrides,
  });
}

// ---- doubles ----

// The request double records every call and leaves it pending until the test
// answers it, so a test decides the order in which responses land.
function harness() {
  const calls = [];
  const notices = [];
  const gone = [];
  const sources = [];
  // One entry per onChange: how many requests had been made by then and what
  // the confirmation looked like, so a test can assert on order.
  const changes = [];
  const counters = { changes: 0, clock: 1700000000000 };
  let controller = null;

  const deps = {
    removal: BaudeRemoval,
    request(path, opts = {}) {
      const call = { path, method: opts.method || "GET", opts, settled: false };
      call.promise = new Promise((resolve, reject) => {
        call.resolve = (value) => { call.settled = true; resolve(value); };
        call.reject = (error) => { call.settled = true; reject(error); };
      });
      calls.push(call);
      return call.promise;
    },
    openEvents(url) {
      // The parts of an EventSource the page may touch. `emit` is the test's
      // side: it delivers one event to the listeners registered for its name,
      // which is how a browser dispatches a named SSE event. A named event
      // never reaches onmessage, so the slot exists only to be found unset.
      const source = {
        url, listeners: {}, onmessage: null, onopen: null, onerror: null, closed: false, readyState: 1,
      };
      source.addEventListener = (name, handler) => {
        (source.listeners[name] = source.listeners[name] || []).push(handler);
      };
      source.close = () => { source.closed = true; source.readyState = 2; };
      source.emit = (name, data) => {
        for (const handler of source.listeners[name] || []) handler({ type: name, data });
      };
      sources.push(source);
      return source;
    },
    now: () => counters.clock,
    onChange: () => {
      counters.changes += 1;
      const modal = controller ? controller.getModal() : null;
      changes.push({
        calls: calls.length,
        phase: modal ? modal.phase : null,
        html: modal ? modal.html : null,
        errorText: modal ? modal.errorText : null,
      });
    },
    notify: (text) => { notices.push(text); },
    onSessionGone: (sessionId) => { gone.push(sessionId); },
  };

  controller = controllerModule().createRemovalController(deps);

  // The oldest unanswered call for `method path`.
  function pending(method, path) {
    const call = calls.find((c) => !c.settled && c.method === method && c.path === path);
    assert.ok(call, `no pending ${method} ${path}; saw ${describeCalls(calls)}`);
    return call;
  }

  // Answer it 2xx with parsed JSON, then let the controller's handlers run.
  async function reply(method, path, value) {
    pending(method, path).resolve(clone(value));
    await settle();
  }

  // Answer it non-2xx the way api() in app.js rejects.
  async function fail(method, path, status, text) {
    pending(method, path).reject(Object.assign(new Error(text), { status }));
    await settle();
  }

  // Deliver a fresh GET /rows body through the controller's own loadRows.
  async function serveRows(body) {
    const loading = controller.loadRows();
    await reply("GET", "/rows", body);
    await loading;
  }

  function count(method, path) {
    return calls.filter((c) => c.method === method && c.path === path).length;
  }

  // Subscribe to the daemon's event stream and hand back the source double.
  function subscribe() {
    controller.subscribe();
    return sources[sources.length - 1];
  }

  // Every phase the confirmation has been seen in.
  function phases() {
    return changes.map((change) => change.phase).filter((phase) => phase !== null);
  }

  return {
    controller, calls, notices, gone, sources, changes, counters,
    pending, reply, fail, serveRows, count, subscribe, phases,
  };
}

function describeCalls(calls) {
  return calls.map((c) => `${c.method} ${c.path}${c.settled ? "" : " (pending)"}`).join(", ") || "none";
}

// A response body is parsed from the wire, so no test and no controller state
// shares an object with a fixture.
function clone(value) {
  return JSON.parse(JSON.stringify(value));
}

// What was put on the wire, whether the caller serialised it or not.
function sentBody(call) {
  return typeof call.opts.body === "string" ? JSON.parse(call.opts.body) : call.opts.body;
}

function settle() {
  return new Promise((resolve) => setImmediate(resolve));
}

function checkoutKeys(rows) {
  return rows.repositories.flatMap((r) => r.checkouts.map((c) => c.checkout_key));
}

// ---- Task 1: one checkout row, previewed then confirmed or cancelled ----

test("happy_path_preview_then_confirm_drops_the_row_and_closes", async () => {
  const h = harness();
  await h.serveRows(rowsBody());
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);

  const opening = h.controller.openPreview({ checkout: 7 });
  assert.equal(h.controller.getModal().phase, "loading");
  const previewCall = h.pending("POST", "/removals/preview");
  // D-01: the bare RemovalTarget is the whole body, with no wrapper object.
  assert.deepEqual(sentBody(previewCall), { checkout: 7 });

  await h.reply("POST", "/removals/preview", previewReport());
  await opening;
  const modal = h.controller.getModal();
  assert.equal(modal.phase, "preview");
  assert.equal(typeof modal.html, "string");
  assert.notEqual(modal.html, "");
  assert.ok(modal.html.includes("repo:topic"), "the preview names the row from /rows");
  assert.deepEqual(modal.target, { checkout: 7 });

  const confirming = h.controller.confirm();
  assert.equal(h.count("POST", "/removals"), 1);
  await h.reply("POST", "/removals", executedReport());
  await confirming;

  assert.equal(h.controller.getModal(), null);
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  assert.equal(h.controller.getRows().standalone.length, 1);
  assert.equal(h.notices.length, 1);
  assert.equal(h.notices[0], "removed 1 row, killed 1 runtime, deleted 1 path");
});

test("confirm_posts_the_previewed_report_verbatim", async () => {
  const h = harness();
  await h.serveRows(rowsBody());
  // A report with content in every optional array, so "verbatim" is a claim
  // about the whole object and not about three fields.
  const served = previewReport({
    already_removed: [`${WORKTREES}/gone-9`],
    cleared: [{ kind: "suppression_added", path: REPO_PATH }],
  });

  const opening = h.controller.openPreview({ checkout: 7 });
  await h.reply("POST", "/removals/preview", served);
  await opening;
  h.controller.confirm();

  assert.deepEqual(sentBody(h.pending("POST", "/removals")), served);
});

test("load_rows_passes_every_body_through_apply_snapshot", async () => {
  const h = harness();
  await h.serveRows(rowsBody());
  const opening = h.controller.openPreview({ checkout: 7 });
  await h.reply("POST", "/removals/preview", previewReport());
  await opening;
  const confirming = h.controller.confirm();
  await h.reply("POST", "/removals", executedReport());
  await confirming;

  // A later poll whose body was built before the removal still lists the row.
  h.counters.clock += 3000;
  await h.serveRows(rowsBody());

  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  // The same body handed straight to applyRows takes the same single path.
  h.controller.applyRows(rowsBody());
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
});

test("no_state_change_before_the_daemon_answers", async () => {
  const h = harness();
  await h.serveRows(rowsBody());
  const before = clone(h.controller.getRows());
  const opening = h.controller.openPreview({ checkout: 7 });
  await h.reply("POST", "/removals/preview", previewReport());
  await opening;

  const confirming = h.controller.confirm();
  await settle();

  // The request is with the daemon and nothing has come back: no optimistic
  // drop, no notice, and the confirmation is still up.
  assert.equal(h.pending("POST", "/removals").settled, false);
  assert.deepEqual(h.controller.getRows(), before);
  assert.equal(h.controller.getModal().phase, "executing");
  assert.deepEqual(h.notices, []);

  await h.reply("POST", "/removals", executedReport());
  await confirming;
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
});

test("cancel_while_idle_closes_without_mutating", async () => {
  const h = harness();
  await h.serveRows(rowsBody());

  // No modal open: cancel is harmless.
  const callsBefore = h.calls.length;
  assert.doesNotThrow(() => h.controller.cancel());
  assert.equal(h.calls.length, callsBefore);
  assert.deepEqual(h.notices, []);
  assert.equal(h.controller.getModal(), null);

  // A preview is on screen for checkout 7.
  const before = clone(h.controller.getRows());
  const opening = h.controller.openPreview({ checkout: 7 });
  await h.reply("POST", "/removals/preview", previewReport());
  await opening;
  assert.equal(h.controller.getModal().phase, "preview");
  const callsAtPreview = h.calls.length;
  const changesAtPreview = h.counters.changes;

  h.controller.cancel();
  await settle();

  assert.equal(h.controller.getModal(), null);
  assert.equal(h.counters.changes, changesAtPreview + 1, "cancel announces the close");
  assert.deepEqual(h.controller.getRows(), before);
  assert.equal(h.calls.length, callsAtPreview, "cancel sends no request");
  assert.equal(h.count("POST", "/removals"), 0);
  assert.deepEqual(h.notices, []);

  // No tombstone was recorded: a later poll that lists checkout 7 shows it.
  h.counters.clock += 3000;
  await h.serveRows(rowsBody());
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);
});

test("cancel_while_executing_is_a_noop", async () => {
  const h = harness();
  await h.serveRows(rowsBody());
  const opening = h.controller.openPreview({ checkout: 7 });
  await h.reply("POST", "/removals/preview", previewReport());
  await opening;
  const confirming = h.controller.confirm();
  await settle();
  const executing = h.controller.getModal();
  assert.equal(executing.phase, "executing");
  const callsWhileExecuting = h.calls.length;

  h.controller.cancel();
  await settle();

  // The request cannot be recalled, so the confirmation stays up.
  assert.equal(h.controller.getModal().phase, "executing");
  assert.equal(h.controller.getModal().seq, executing.seq);
  assert.equal(h.calls.length, callsWhileExecuting);
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);

  await h.reply("POST", "/removals", executedReport());
  await confirming;

  assert.equal(h.controller.getModal(), null);
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  assert.equal(h.notices.length, 1);
});

// ---- Task 2: arbitration, the event stream and the failure matrix ----

// Rows loaded and the preview for `target` on screen.
async function preview(h, options = {}) {
  await h.serveRows(options.rows || rowsBody());
  const target = options.target || { checkout: 7 };
  const opening = h.controller.openPreview(target);
  await h.reply("POST", "/removals/preview", options.report || previewReport());
  await opening;
  assert.equal(h.controller.getModal().phase, "preview");
}

// ...and Confirm tapped: POST /removals is with the daemon, unanswered.
async function execute(h, options = {}) {
  await preview(h, options);
  h.confirming = h.controller.confirm();
  await settle();
  assert.equal(h.controller.getModal().phase, "executing");
}

// One SSE frame's data line, as the daemon writes it.
function frame(report) {
  return JSON.stringify(report);
}

async function emit(source, name, data) {
  source.emit(name, data);
  await settle();
}

// A repository whose worktree is named `zeta` on branch `feat/zeta`.
function zetaRows(checkoutOverrides = {}) {
  return rowsBody({
    repositories: [
      repositoryRow({
        checkouts: [
          mainCheckout(),
          worktreeCheckout({ display_name: "zeta", branch: "feat/zeta", ...checkoutOverrides }),
        ],
      }),
    ],
  });
}

// The preview of removing repository 1 whole: its children, then the parent.
function repositoryReport(overrides = {}) {
  return previewReport({
    target: { repository: 1 },
    rows_removed: [{ checkout: 5 }, { checkout: 7 }, { repository: 1 }],
    runtimes_killed: [
      { row: { checkout: 5 }, agent_pid: 4001, shell_pid: null },
      { row: { checkout: 7 }, agent_pid: 4101, shell_pid: 4102 },
    ],
    ...overrides,
  });
}

// GET /rows after another client added a worktree to repository 1.
function rowsWithNewChild() {
  return rowsBody({
    repositories: [
      repositoryRow({
        checkouts: [
          mainCheckout(),
          worktreeCheckout(),
          worktreeCheckout({
            checkout_key: 9,
            display_name: "repo:hotfix",
            branch: "hotfix",
            path: `${WORKTREES}/hotfix-9`,
            session_id: 6,
          }),
        ],
      }),
    ],
  });
}

// The 409 body for that drift: a fresh preview report that now lists child 9.
function driftReport() {
  return repositoryReport({
    rows_removed: [{ checkout: 5 }, { checkout: 7 }, { checkout: 9 }, { repository: 1 }],
    paths_deleted: [`${WORKTREES}/topic-7`, `${WORKTREES}/hotfix-9`],
  });
}

const SURVIVED = "row Checkout(CheckoutKey(7)): runtime survived the kill stage: still running";
const BLOCKED = "daemon persistence is blocked after a state load failure";

test("pending_poll_cannot_resurrect_a_removed_row", async () => {
  // Evidence one: the 200 from POST /removals.
  {
    const h = harness();
    await execute(h);
    const poll = h.controller.loadRows(); // leaves before the removal lands
    const pollCall = h.pending("GET", "/rows");

    await h.reply("POST", "/removals", executedReport());
    await h.confirming;
    assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);

    pollCall.resolve(clone(rowsBody())); // built before the removal: lists 7
    await poll;
    assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  }
  // Evidence two: a rows_removed frame, with no modal open in this tab.
  {
    const h = harness();
    const source = h.subscribe();
    await h.serveRows(rowsBody());
    const poll = h.controller.loadRows();
    const pollCall = h.pending("GET", "/rows");

    await emit(source, "rows_removed", frame(executedReport()));
    assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);

    pollCall.resolve(clone(rowsBody()));
    await poll;
    assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  }
});

test("events_subscribe_uses_named_listener_only", () => {
  const h = harness();
  const source = h.subscribe();

  assert.equal(h.sources.length, 1);
  assert.equal(source.url, "/events");
  assert.equal(source.listeners.rows_removed.length, 1);
  // A named event never reaches onmessage, so a handler there would be dead.
  assert.equal(source.onmessage, null);
  assert.equal(source.listeners.message, undefined);
});

test("event_drops_rows_without_a_fetch", async () => {
  const h = harness();
  const source = h.subscribe();
  await h.serveRows(rowsBody());
  const callsBefore = h.calls.length;

  await emit(source, "rows_removed", frame(executedReport()));

  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  assert.equal(h.calls.length, callsBefore, "one frame is enough; nothing is fetched");
  assert.deepEqual(h.gone, [3], "the removed row's live session is reported gone");
  assert.deepEqual(h.notices, [], "no confirmation was open, so there is nothing to say");

  // A repository removal arrives as one frame: children, then the parent.
  await emit(source, "rows_removed", frame(repositoryReport({
    planned: false, persistence: { outcome: "saved" },
  })));
  assert.deepEqual(h.controller.getRows().repositories, []);
  assert.equal(h.controller.getRows().standalone.length, 1);
  assert.equal(h.calls.length, callsBefore);
});

test("own_event_before_post_response_is_not_removed_elsewhere", async () => {
  const h = harness();
  const source = h.subscribe();
  await execute(h);

  // No ordering is promised between the frame and the POST response.
  await emit(source, "rows_removed", frame(executedReport()));

  assert.equal(h.controller.getModal().phase, "executing");
  assert.deepEqual(h.notices, []);

  await h.reply("POST", "/removals", executedReport());
  await h.confirming;

  assert.equal(h.controller.getModal(), null);
  assert.deepEqual(h.notices, ["removed 1 row, killed 1 runtime, deleted 1 path"]);
  assert.ok(!h.notices.some((text) => text.includes("removed elsewhere")));
});

test("event_for_open_preview_target_closes_as_removed_elsewhere", async () => {
  // The confirmation is on screen and another client removes the row.
  {
    const h = harness();
    const source = h.subscribe();
    await preview(h);

    await emit(source, "rows_removed", frame(executedReport()));

    assert.equal(h.controller.getModal(), null);
    assert.deepEqual(h.notices, ["removed elsewhere"]);
    assert.equal(h.count("POST", "/removals"), 0);
    assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  }
  // The same in the error phase, after a failed attempt of our own.
  {
    const h = harness();
    const source = h.subscribe();
    await execute(h);
    await h.fail("POST", "/removals", 500, "failed to terminate exact PTY process group");
    await h.confirming;
    assert.equal(h.controller.getModal().phase, "error");

    await emit(source, "rows_removed", frame(executedReport()));

    assert.equal(h.controller.getModal(), null);
    assert.deepEqual(h.notices, ["removed elsewhere"]);
    assert.equal(h.count("POST", "/removals"), 1, "no second POST was sent");
  }
  // A frame about some other row leaves the confirmation alone.
  {
    const h = harness();
    const source = h.subscribe();
    await preview(h);

    await emit(source, "rows_removed", frame(executedReport({
      target: { standalone: 2 }, rows_removed: [{ standalone: 2 }], runtimes_killed: [],
    })));

    assert.equal(h.controller.getModal().phase, "preview");
    assert.deepEqual(h.notices, []);
  }
});

test("event_then_network_error_settles_as_success", async () => {
  const h = harness();
  const source = h.subscribe();
  await execute(h);

  await emit(source, "rows_removed", frame(executedReport()));
  // fetch itself failed: api() in app.js rejects with a TypeError, no status.
  h.pending("POST", "/removals").reject(new TypeError("Failed to fetch"));
  await settle();
  await h.confirming;

  assert.equal(h.controller.getModal(), null);
  assert.ok(!h.phases().includes("error"));
  assert.deepEqual(h.notices, ["removed 1 row, killed 1 runtime, deleted 1 path"]);
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
});

test("conflict_refetches_rows_before_rerender_and_names_new_child", async () => {
  const h = harness();
  await execute(h, { target: { repository: 1 }, report: repositoryReport() });
  const htmlBefore = h.controller.getModal().html;
  assert.ok(!htmlBefore.includes("repo:hotfix"));
  assert.ok(!JSON.stringify(rowsBody()).includes("repo:hotfix"));
  const rowsCallsBefore = h.count("GET", "/rows");

  await h.fail("POST", "/removals", 409, JSON.stringify(driftReport()));

  // The refetch is with the daemon and the confirmation has not been redrawn.
  assert.equal(h.count("GET", "/rows"), rowsCallsBefore + 1);
  const refetch = h.pending("GET", "/rows");
  const refetchIndex = h.calls.indexOf(refetch);
  assert.ok(refetchIndex > h.calls.findIndex((c) => c.path === "/removals"));
  assert.equal(h.controller.getModal().html, htmlBefore);
  assert.notEqual(h.controller.getModal().phase, "preview");
  // Confirm is not available while the fresh report is being prepared.
  h.controller.confirm();
  assert.equal(h.count("POST", "/removals"), 1);

  await h.reply("GET", "/rows", rowsWithNewChild());
  await h.confirming;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "preview");
  assert.equal(modal.drift, true);
  assert.ok(modal.html.includes("repo:hotfix"), "the new child is named from the fresh /rows");
  assert.ok(modal.html.includes("hotfix"));
  assert.deepEqual(modal.report, driftReport());
  // On recorded order: the html first changed only after the refetch call.
  const firstRedraw = h.changes.find((change) => change.html !== null
    && change.html !== htmlBefore && change.html !== "");
  assert.ok(firstRedraw, "the confirmation was redrawn");
  assert.ok(firstRedraw.calls > refetchIndex, "GET /rows was recorded before the html changed");
  // A conflict removes nothing, and says why the confirmation came back in
  // the words the TUI uses.
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7, 9]);
  assert.deepEqual(h.notices, ["rows changed since the preview; review the refreshed confirmation"]);
  assert.deepEqual(h.gone, []);

  // The re-render never confirms on the user's behalf: one POST so far, and
  // an explicit Confirm sends the fresh report.
  assert.equal(h.count("POST", "/removals"), 1);
  h.controller.confirm();
  assert.equal(h.count("POST", "/removals"), 2);
  assert.deepEqual(sentBody(h.pending("POST", "/removals")), driftReport());
});

// Review 24 iteration 2 WR-01: a daemon poll made the previewed worktree the
// repository's default, so the 409 report differs from the preview only in
// the removed default. The redrawn confirmation shows it and the notice says
// so; Confirm is still the user's to press.
test("drift_to_the_default_names_it_and_says_so", async () => {
  const h = harness();
  await execute(h, { report: previewReport({ primary_suppressed: [] }) });
  assert.ok(!h.controller.getModal().html.includes("default checkout removed"));

  const fresh = previewReport({ primary_suppressed: [{ checkout: 7 }] });
  await h.fail("POST", "/removals", 409, JSON.stringify(fresh));
  await h.reply("GET", "/rows", rowsBody());
  await h.confirming;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "preview");
  assert.deepEqual(modal.report, fresh);
  assert.ok(modal.html.includes("default checkout removed (1)"), modal.html);
  assert.ok(
    modal.html.includes("baude will not recreate it until its folder is opened again"),
    modal.html,
  );
  assert.deepEqual(h.notices, [
    "this row is now the repository's default; review the refreshed confirmation",
  ]);
  assert.equal(h.count("POST", "/removals"), 1, "the re-render confirms nothing");
});

test("drift_refresh_retitles_when_a_folder_will_be_deleted", async () => {
  const h = harness();
  // The first preview deletes nothing: the worktree folder was already gone.
  await execute(h, {
    report: previewReport({ paths_deleted: [], already_removed: [`${WORKTREES}/topic-7`] }),
  });
  const before = h.controller.getModal().html;
  assert.ok(before.startsWith("<h3>Remove this checkout?</h3>"), before.slice(0, 80));

  // Between preview and confirm the folder came back, so the fresh report
  // the daemon answers 409 with now deletes it.
  const fresh = previewReport();
  await h.fail("POST", "/removals", 409, JSON.stringify(fresh));
  await h.reply("GET", "/rows", rowsBody());
  await h.confirming;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "preview");
  assert.equal(modal.drift, true);
  assert.deepEqual(modal.report, fresh);
  const title = BaudeRemoval.escapeHtml("Remove this worktree and delete its folder?");
  assert.ok(modal.html.startsWith(`<h3>${title}</h3>`), modal.html.slice(0, 80));
  assert.equal(h.count("POST", "/removals"), 1, "the re-render confirms nothing");
});

test("conflict_refetch_does_not_reuse_a_poll_already_in_flight", async () => {
  const h = harness();
  await execute(h, { target: { repository: 1 }, report: repositoryReport() });
  const htmlBefore = h.controller.getModal().html;
  // The 3 s poll left before the conflict; its body predates the new child.
  const poll = h.controller.loadRows();
  const stale = h.pending("GET", "/rows");

  await h.fail("POST", "/removals", 409, JSON.stringify(driftReport()));
  stale.resolve(clone(rowsBody()));
  await poll;
  await settle();

  // The stale body is not what the fresh report is rendered against.
  assert.equal(h.controller.getModal().html, htmlBefore);
  assert.notEqual(h.controller.getModal().phase, "preview");

  await h.reply("GET", "/rows", rowsWithNewChild());
  await h.confirming;

  assert.equal(h.controller.getModal().phase, "preview");
  assert.ok(h.controller.getModal().html.includes("repo:hotfix"));
});

test("conflict_with_failed_refetch_lists_unresolved_keys_by_fallback_label", async () => {
  const h = harness();
  await execute(h, { target: { repository: 1 }, report: repositoryReport() });

  await h.fail("POST", "/removals", 409, JSON.stringify(driftReport()));
  await h.fail("GET", "/rows", 503, BLOCKED);
  await h.confirming;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "preview");
  assert.equal(modal.drift, true);
  // Still listed, under the label 21-07 gives a key the index cannot name.
  assert.ok(modal.html.includes("checkout 9"));
  assert.ok(modal.html.includes("repo:topic"));
  assert.deepEqual(modal.report, driftReport());
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);
});

test("conflict_body_that_is_not_json_becomes_error_text", async () => {
  const h = harness();
  await execute(h);
  const body = "removal preview no longer matches the saved state";

  await h.fail("POST", "/removals", 409, body);
  await h.confirming;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "error");
  assert.equal(modal.errorText, body);
  assert.deepEqual(modal.report, previewReport());
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);
});

// A 500 or a 503 on execute: the confirmation stays, nothing is dropped,
// nothing is suppressed, and Retry sends the same report again.
async function assertServerErrorKeepsModalAndRetries(status, body) {
  const h = harness();
  await execute(h);
  const before = clone(h.controller.getRows());
  const first = sentBody(h.pending("POST", "/removals"));

  await h.fail("POST", "/removals", status, body);
  await h.confirming;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "error", `status ${status}`);
  assert.equal(modal.errorText, body);
  assert.deepEqual(h.controller.getRows(), before);
  assert.deepEqual(h.notices, []);
  assert.deepEqual(h.gone, []);
  // No tombstone: a poll that lists the row shows it.
  await h.serveRows(rowsBody());
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);

  h.controller.confirm(); // Retry
  await settle();
  assert.equal(h.count("POST", "/removals"), 2);
  assert.deepEqual(sentBody(h.pending("POST", "/removals")), first);
  assert.equal(h.controller.getModal().phase, "executing");
}

test("server_error_keeps_modal_open_and_retry_reposts_same_report", async () => {
  await assertServerErrorKeepsModalAndRetries(500, "failed to terminate exact PTY process group");
  await assertServerErrorKeepsModalAndRetries(503, "could not persist the removed row set: disk full");
});

test("unknown_target_closes_drops_the_row_and_offers_no_retry", async () => {
  const gone = "removal target Checkout(CheckoutKey(7)) is not in the saved state";
  // On the execute request.
  {
    const h = harness();
    await execute(h);
    const rowsCallsBefore = h.count("GET", "/rows");

    await h.fail("POST", "/removals", 404, gone);
    await h.confirming;

    assert.equal(h.controller.getModal(), null);
    assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
    assert.deepEqual(h.notices, ["already removed"]);
    assert.ok(!h.phases().includes("error"));
    assert.equal(h.count("GET", "/rows"), rowsCallsBefore + 1, "the list converges from the daemon");
    // Nothing to retry: Confirm now sends nothing.
    h.controller.confirm();
    assert.equal(h.count("POST", "/removals"), 1);
    // Tombstoned: a body that still lists the row cannot bring it back.
    await h.reply("GET", "/rows", rowsBody());
    assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  }
  // On the preview request.
  {
    const h = harness();
    await h.serveRows(rowsBody());
    const rowsCallsBefore = h.count("GET", "/rows");
    const opening = h.controller.openPreview({ checkout: 7 });

    await h.fail("POST", "/removals/preview", 404, gone);
    await opening;

    assert.equal(h.controller.getModal(), null);
    assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
    assert.deepEqual(h.notices, ["already removed"]);
    assert.ok(!h.phases().includes("error"));
    assert.equal(h.count("GET", "/rows"), rowsCallsBefore + 1);
    assert.equal(h.count("POST", "/removals"), 0);
    await h.reply("GET", "/rows", rowsBody());
    assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  }
});

test("stale_poll_after_unknown_target_cannot_resurrect_the_row", async () => {
  const h = harness();
  await execute(h);
  const poll = h.controller.loadRows(); // requested before the 404
  const stale = h.pending("GET", "/rows");

  await h.fail("POST", "/removals", 404, "removal target Checkout(CheckoutKey(7)) is not in the saved state");
  await h.confirming;
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);

  stale.resolve(clone(rowsBody())); // still lists checkout 7
  await poll;
  await settle();

  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
});

test("busy_503_keeps_modal_open_with_retry", async () => {
  const h = harness();
  await execute(h);
  const before = clone(h.controller.getRows());
  const body = `repository busy: ${REPO_PATH}`;

  await h.fail("POST", "/removals", 503, body);
  await h.confirming;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "error");
  assert.ok(modal.errorText.startsWith("repository busy:"));
  assert.ok(modal.errorText.includes(REPO_PATH));
  assert.equal(modal.errorText, body, "no key token, so nothing was substituted");
  assert.deepEqual(h.controller.getRows(), before);

  h.controller.confirm(); // Retry
  await settle();
  assert.equal(h.count("POST", "/removals"), 2);
  assert.deepEqual(sentBody(h.pending("POST", "/removals")), previewReport());
});

// errorText after POST /removals answers `status` with `body`.
async function executeErrorText(rows, status, body) {
  const h = harness();
  await execute(h, { rows });
  await h.fail("POST", "/removals", status, body);
  await h.confirming;
  assert.equal(h.controller.getModal().phase, "error");
  return h.controller.getModal().errorText;
}

test("error_text_names_a_known_row_by_label", async () => {
  assert.equal(
    await executeErrorText(zetaRows(), 500, SURVIVED),
    "zeta (feat/zeta): runtime survived the kill stage: still running",
  );

  // The same body on a rejected preview request.
  {
    const h = harness();
    await h.serveRows(zetaRows());
    const opening = h.controller.openPreview({ checkout: 7 });
    await h.fail("POST", "/removals/preview", 500, SURVIVED);
    await opening;
    assert.equal(h.controller.getModal().phase, "error");
    assert.equal(
      h.controller.getModal().errorText,
      "zeta (feat/zeta): runtime survived the kill stage: still running",
    );
    // No report is held, so Retry asks for the preview again.
    h.controller.confirm();
    await settle();
    assert.equal(h.count("POST", "/removals/preview"), 2);
    assert.equal(h.count("POST", "/removals"), 0);
    assert.deepEqual(sentBody(h.pending("POST", "/removals/preview")), { checkout: 7 });
  }

  // A path in the text is the daemon's, byte for byte, with no tilde.
  const path = "/home/dev/.baude/worktrees/zeta";
  const withPath = await executeErrorText(
    zetaRows(), 500, `row Checkout(CheckoutKey(7)): could not remove ${path}: Permission denied`,
  );
  assert.equal(withPath, `zeta (feat/zeta): could not remove ${path}: Permission denied`);
  assert.ok(!withPath.includes("~"));

  // A checkout with no branch is its display name alone.
  assert.equal(
    await executeErrorText(zetaRows({ branch: null }), 500, SURVIVED),
    "zeta: runtime survived the kill stage: still running",
  );

  // A label is literal text: `$&` in a name is not a replacement pattern.
  assert.equal(
    await executeErrorText(zetaRows({ display_name: "ze$&ta", branch: "feat/$1" }), 500, SURVIVED),
    "ze$&ta (feat/$1): runtime survived the kill stage: still running",
  );
});

test("error_text_reads_unknown_row_for_a_key_the_index_cannot_name", async () => {
  assert.equal(
    await executeErrorText(
      zetaRows(), 500, "row Checkout(CheckoutKey(99)): runtime survived the kill stage: still running",
    ),
    "unknown row: runtime survived the kill stage: still running",
  );

  const both = await executeErrorText(
    zetaRows(),
    500,
    "row Repository(RepositoryKey(41)) has a persisted runtime but no live handle was supplied; "
      + "removal target Standalone(StandaloneKey(42)) is not in the saved state",
  );
  assert.equal(
    both,
    "unknown row has a persisted runtime but no live handle was supplied; "
      + "removal target unknown row is not in the saved state",
  );
  assert.ok(!both.includes("Key("));

  // A number too large to be a key is not looked up at all.
  const huge = await executeErrorText(
    zetaRows(), 500, "row Checkout(CheckoutKey(99999999999999999999)): runtime survived the kill stage: x",
  );
  assert.equal(huge, "unknown row: runtime survived the kill stage: x");
});

test("error_text_without_a_key_token_is_unchanged", async () => {
  const bodies = [
    "could not persist the removed row set: disk full",
    "removed state failed validation: missing checkout (stale)",
    `${WORKTREES}/topic-7`,
  ];
  for (const body of bodies) {
    assert.equal(await executeErrorText(zetaRows(), 500, body), body);
  }
});

test("notice_text_names_a_row_removed_by_the_same_response", async () => {
  const h = harness();
  await execute(h, { rows: zetaRows() });
  // Harsher than core emits today: a clearing failure whose error text names
  // the very row this response removes, in Rust debug form.
  const report = executedReport({
    clearing_failures: [{
      kind: "marker",
      path: `${WORKTREES}/topic-7`,
      error: "row Checkout(CheckoutKey(7)): Permission denied (os error 13)",
    }],
  });

  await h.reply("POST", "/removals", report);
  await h.confirming;

  assert.equal(h.notices.length, 1);
  assert.ok(h.notices[0].startsWith("removed 1 row, killed 1 runtime, deleted 1 path"), h.notices[0]);
  // Only holds if the index was taken before the row was dropped.
  assert.ok(h.notices[0].includes("zeta (feat/zeta)"), h.notices[0]);
  assert.ok(h.notices[0].includes(`${WORKTREES}/topic-7`));
  for (const text of h.notices) assert.ok(!text.includes("Key("), text);
});

// What the page's toast still shows after every notify so far. app.js binds
// notify to toast(), which holds one line: each call replaces the text and
// restarts the one timer, so only the last notification is ever readable.
function toastText(h) {
  return h.notices.length === 0 ? "" : h.notices[h.notices.length - 1];
}

test("removal_with_clearing_failures_shows_every_line_in_the_one_toast", async () => {
  const h = harness();
  await execute(h);
  const detail = "state file replaced, but syncing its directory failed: Input/output error (os error 5)";
  // The daemon removed the row and saved with a caveat, and two of the things
  // it then tried to forget would not go.
  const report = executedReport({
    persistence: { outcome: "saved_degraded", detail },
    clearing_failures: [
      { kind: "marker", path: `${WORKTREES}/topic-7`, error: "Permission denied (os error 13)" },
      {
        kind: "binding",
        path: `${HOME}/.config/baude/folder-workspaces.json`,
        error: "Read-only file system (os error 30)",
      },
    ],
  });

  await h.reply("POST", "/removals", report);
  await h.confirming;

  assert.equal(h.controller.getModal(), null);
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  const shown = toastText(h);
  // The counts and the save caveat are still on screen, not replaced by a
  // clearing failure that was notified after them.
  assert.ok(shown.startsWith("removed 1 row, killed 1 runtime, deleted 1 path"), shown);
  assert.ok(shown.includes(detail), shown);
  // Both failures, not only the last one, counted and named.
  assert.ok(
    shown.endsWith(
      `; could not clear 2: marker ${WORKTREES}/topic-7: Permission denied (os error 13); `
        + `binding ${HOME}/.config/baude/folder-workspaces.json: Read-only file system (os error 30)`,
    ),
    shown,
  );
  assert.equal(h.notices.length, 1, "one removal is one notification");
});

test("saved_degraded_200_drops_rows_and_shows_a_notice", async () => {
  const h = harness();
  await execute(h);
  const detail = "state file replaced, but syncing its directory failed: Input/output error (os error 5)";

  await h.reply("POST", "/removals", executedReport({
    persistence: { outcome: "saved_degraded", detail },
  }));
  await h.confirming;

  // It is a success with a caveat, not an error.
  assert.equal(h.controller.getModal(), null);
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
  assert.equal(h.notices.length, 1);
  assert.ok(h.notices[0].startsWith("removed 1 row, killed 1 runtime, deleted 1 path"));
  assert.ok(h.notices[0].includes(detail));
  assert.ok(!h.phases().includes("error"));
  assert.ok(h.changes.every((change) => !change.errorText));
  // No retry: Confirm sends nothing more.
  h.controller.confirm();
  assert.equal(h.count("POST", "/removals"), 1);
  // Tombstoned like any other removal.
  await h.serveRows(rowsBody());
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
});

test("blocked_503_on_execute_keeps_row_and_modal_open", async () => {
  const h = harness();
  // Previewed, then the daemon restarted into blocked persistence. A blocked
  // daemon answers 503 before it looks the target up.
  await execute(h);
  const first = sentBody(h.pending("POST", "/removals"));

  await h.fail("POST", "/removals", 503, BLOCKED);
  await h.confirming;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "error");
  assert.equal(modal.errorText, BLOCKED);
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);
  assert.ok(!h.notices.includes("already removed"));
  assert.deepEqual(h.notices, []);
  // No tombstone: the row is still listed after the next poll.
  await h.serveRows(rowsBody());
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);

  h.controller.confirm(); // Retry
  await settle();
  assert.equal(h.count("POST", "/removals"), 2);
  assert.deepEqual(sentBody(h.pending("POST", "/removals")), first);
});

test("retry_after_503_that_answers_409_rerenders_the_fresh_report", async () => {
  const h = harness();
  await execute(h);
  // The save failed after the worktree was deleted from disk.
  await h.fail("POST", "/removals", 503, "could not persist the removed row set: disk full");
  await h.confirming;
  assert.equal(h.controller.getModal().phase, "error");

  const retrying = h.controller.confirm();
  await settle();
  const fresh = previewReport({
    paths_deleted: [],
    already_removed: [`${WORKTREES}/topic-7`],
  });
  await h.fail("POST", "/removals", 409, JSON.stringify(fresh));
  await h.reply("GET", "/rows", rowsBody());
  await retrying;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "preview");
  assert.equal(modal.drift, true);
  assert.deepEqual(modal.report, fresh);
  assert.ok(modal.html.includes(`${WORKTREES}/topic-7`));
  assert.ok(modal.html.includes("already removed"));
  assert.ok(!modal.errorText);
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);

  // A new explicit Confirm posts the fresh report, not the first one.
  assert.equal(h.count("POST", "/removals"), 2);
  h.controller.confirm();
  await settle();
  assert.equal(h.count("POST", "/removals"), 3);
  assert.deepEqual(sentBody(h.pending("POST", "/removals")), fresh);
});

test("error_bodies_other_than_conflict_are_never_parsed", async () => {
  const h = harness();
  await execute(h);
  const rowsCallsBefore = h.count("GET", "/rows");
  // A 500 whose text happens to be a whole RemovalReport in JSON.
  const body = JSON.stringify(previewReport({ rows_removed: [{ checkout: 5 }, { checkout: 7 }] }));

  await h.fail("POST", "/removals", 500, body);
  await h.confirming;

  const modal = h.controller.getModal();
  assert.equal(modal.phase, "error");
  assert.equal(modal.errorText, body);
  assert.equal(modal.drift, false);
  assert.deepEqual(modal.report, previewReport(), "the held report is still the one on screen");
  assert.equal(h.count("GET", "/rows"), rowsCallsBefore, "no drift refetch was started");
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);
});

test("double_confirm_sends_one_post", async () => {
  const h = harness();
  await preview(h);

  // Two taps in the same tick.
  const first = h.controller.confirm();
  const second = h.controller.confirm();
  await settle();
  assert.equal(h.count("POST", "/removals"), 1);

  await h.reply("POST", "/removals", executedReport());
  await Promise.all([first, second]);
  assert.equal(h.count("POST", "/removals"), 1);
  assert.equal(h.notices.length, 1);
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5]);
});

// What the page draws on the confirmation's action button for the controller's
// current modal. app.js sets the button from exactly this.
function confirmButton(h) {
  return controllerModule().confirmControl(h.controller.getModal());
}

// A preview that never produced a report, in the two shapes api() in app.js
// rejects with: a daemon 500 carrying text and a status, and a request that
// never got an answer, which fetch rejects as a TypeError with no status
// (Safari words it `Load failed`).
async function assertFailedPreviewCanBeRetried(rejection, text) {
  const h = harness();
  await h.serveRows(rowsBody());
  const opening = h.controller.openPreview({ checkout: 7 });
  assert.deepEqual(confirmButton(h), { disabled: true, label: "remove" }, "nothing to press while loading");

  h.pending("POST", "/removals/preview").reject(rejection);
  await opening;

  const failed = h.controller.getModal();
  assert.equal(failed.phase, "error", text);
  assert.equal(failed.errorText, text);
  assert.equal(failed.report, null, "a failed preview holds no report");
  // The button reads retry, so it has to be one the user can press.
  assert.deepEqual(confirmButton(h), { disabled: false, label: "retry" }, text);

  // Pressing it asks for the same preview again and executes nothing.
  const retrying = h.controller.confirm();
  assert.equal(h.count("POST", "/removals/preview"), 2);
  assert.deepEqual(sentBody(h.pending("POST", "/removals/preview")), { checkout: 7 });
  assert.equal(h.count("POST", "/removals"), 0);
  assert.deepEqual(confirmButton(h), { disabled: true, label: "remove" }, "off again while the retry is out");

  await h.reply("POST", "/removals/preview", previewReport());
  await retrying;
  assert.equal(h.controller.getModal().phase, "preview");
  assert.equal(h.controller.getModal().errorText, null);
  assert.deepEqual(confirmButton(h), { disabled: false, label: "remove" });
}

test("failed_preview_leaves_retry_pressable_and_retry_asks_for_the_preview_again", async () => {
  await assertFailedPreviewCanBeRetried(
    Object.assign(new Error("removal plan failed validation: checkout 7 has no repository"), { status: 500 }),
    "removal plan failed validation: checkout 7 has no repository",
  );
  await assertFailedPreviewCanBeRetried(new TypeError("Load failed"), "Load failed");
});

test("confirm_button_follows_the_phase_through_an_execute_and_its_retry", async () => {
  const h = harness();
  assert.deepEqual(confirmButton(h), { disabled: true, label: "remove" }, "no confirmation open");
  await preview(h);
  assert.deepEqual(confirmButton(h), { disabled: false, label: "remove" });

  h.confirming = h.controller.confirm();
  await settle();
  assert.deepEqual(confirmButton(h), { disabled: true, label: "removing…" });

  // A failed execute still holds the report, and retry reposts it.
  await h.fail("POST", "/removals", 503, `repository busy: ${REPO_PATH}`);
  await h.confirming;
  assert.deepEqual(confirmButton(h), { disabled: false, label: "retry" });
});

test("late_preview_response_after_cancel_is_ignored", async () => {
  const h = harness();
  await h.serveRows(rowsBody());
  const opening = h.controller.openPreview({ checkout: 7 });
  assert.equal(h.controller.getModal().phase, "loading");

  h.controller.cancel();
  assert.equal(h.controller.getModal(), null);
  await h.reply("POST", "/removals/preview", previewReport());
  await opening;

  assert.equal(h.controller.getModal(), null, "a cancelled confirmation does not reopen");
  assert.deepEqual(h.notices, []);

  // Nor does a late answer land in the confirmation opened after it.
  const stale = h.controller.openPreview({ checkout: 7 });
  h.controller.cancel();
  const current = h.controller.openPreview({ checkout: 5 });
  const [staleCall, currentCall] = h.calls.filter((c) => c.path === "/removals/preview" && !c.settled);
  staleCall.resolve(clone(previewReport()));
  await stale;
  await settle();
  assert.equal(h.controller.getModal().phase, "loading");
  assert.deepEqual(h.controller.getModal().target, { checkout: 5 });
  const mainReport = previewReport({
    target: { checkout: 5 }, rows_removed: [{ checkout: 5 }], paths_deleted: [],
  });
  currentCall.resolve(clone(mainReport));
  await current;
  assert.deepEqual(h.controller.getModal().report, mainReport);
});

test("duplicate_event_and_response_change_state_once", async () => {
  // The 200, then the matching frame.
  {
    const h = harness();
    const source = h.subscribe();
    await execute(h);
    await h.reply("POST", "/removals", executedReport());
    await h.confirming;
    const afterFirst = clone(h.controller.getRows());

    await emit(source, "rows_removed", frame(executedReport()));

    assert.deepEqual(h.controller.getRows(), afterFirst);
    assert.equal(h.notices.length, 1);
    assert.deepEqual(h.gone, [3]);
  }
  // The frame, then the 200.
  {
    const h = harness();
    const source = h.subscribe();
    await execute(h);
    await emit(source, "rows_removed", frame(executedReport()));
    const afterFirst = clone(h.controller.getRows());
    assert.deepEqual(checkoutKeys(afterFirst), [5]);

    await h.reply("POST", "/removals", executedReport());
    await h.confirming;

    assert.deepEqual(h.controller.getRows(), afterFirst);
    assert.equal(h.notices.length, 1);
    assert.deepEqual(h.gone, [3]);
  }
});

test("reconnect_refetches_rows", async () => {
  const h = harness();
  const source = h.subscribe();

  await emit(source, "open");
  assert.equal(h.count("GET", "/rows"), 0, "the first open has missed nothing");

  // The stream has no replay: whatever committed during the gap was never
  // announced, so the reconnect reconciles through GET /rows.
  await emit(source, "error");
  assert.equal(h.count("GET", "/rows"), 0);
  await emit(source, "open");
  assert.equal(h.count("GET", "/rows"), 1);
  await h.reply("GET", "/rows", rowsBody());
  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);

  await emit(source, "open");
  assert.equal(h.count("GET", "/rows"), 1, "an open with no error before it fetches nothing");
});

test("malformed_event_frame_is_ignored_and_refetches", async () => {
  const h = harness();
  const source = h.subscribe();
  await h.serveRows(rowsBody());
  const rowsCallsBefore = h.count("GET", "/rows");

  await emit(source, "rows_removed", "{\"target\":{\"checkout\":7},\"rows_remo");

  assert.deepEqual(checkoutKeys(h.controller.getRows()), [5, 7]);
  assert.deepEqual(h.notices, []);
  assert.equal(h.count("GET", "/rows"), rowsCallsBefore + 1);
});

// A GET /sessions entry, with the fields SessionInfo serialises.
function sessionInfo(id, name, overrides = {}) {
  return {
    id,
    name,
    title: null,
    status: "idle",
    state_source: "hooks",
    last_tool: null,
    waiting_for_ms: null,
    waiting_reason: null,
    model: "claude-opus-4",
    permission_mode: "default",
    context_used_pct: 12,
    rate_5h_used_pct: null,
    rate_5h_resets_at_unix_s: null,
    branch: null,
    cwd: REPO_PATH,
    repo_root: REPO_PATH,
    is_worktree: false,
    archived: false,
    ...overrides,
  };
}

test("removed_row_session_is_filtered_from_sessions", async () => {
  const h = harness();
  const sessions = [
    sessionInfo(2, "repo", { branch: "main" }),
    sessionInfo(3, "repo:topic", { branch: "topic", cwd: `${WORKTREES}/topic-7`, is_worktree: true }),
    sessionInfo(4, "notes", { cwd: `${HOME}/notes`, repo_root: `${HOME}/notes` }),
  ];
  await execute(h);
  assert.deepEqual(h.controller.filterSessions(sessions), sessions);

  await h.reply("POST", "/removals", executedReport());
  await h.confirming;

  // A /sessions body fetched before the removal still carries session 3.
  assert.deepEqual(h.controller.filterSessions(sessions).map((s) => s.id), [2, 4]);
  assert.deepEqual(h.gone, [3]);
  assert.equal(sessions.length, 3, "the argument is not mutated");

  // The suppression expires, so a session the daemon keeps reporting returns.
  h.counters.clock += 60001;
  assert.deepEqual(h.controller.filterSessions(sessions).map((s) => s.id), [2, 3, 4]);
});

// ---- Task 3: the row list over all four row kinds ----

// The page's card for a live session, in the markup app.js writes for one,
// and a record of every card handed out.
function cards(sessions) {
  const emitted = [];
  const card = (sessionId) => {
    const s = sessions.find((candidate) => candidate.id === sessionId);
    if (!s) return null;
    const html = `<button class="row${s.archived ? " archived" : ""}" data-sid="${s.id}">`
      + `<div class="line1"><span class="dot exited">✗</span><span class="name">${s.name}</span>`
      + `<span class="wait"></span></div>`
      + `<div class="line2">⎇ ${s.branch || "none"}</div></button>`;
    emitted.push(html);
    return html;
  };
  return { card, emitted };
}

function renderList(body, options = {}) {
  return controllerModule().renderRowsList(body, { removal: BaudeRemoval, ...options });
}

// Every remove control in the rendered list, in document order.
function removeControls(html) {
  const controls = [];
  const tag = /<button\b[^>]*\bclass="rm"[^>]*>/g;
  for (const match of html.matchAll(tag)) {
    const kind = /\bdata-kind="([^"]*)"/.exec(match[0]);
    const key = /\bdata-key="([^"]*)"/.exec(match[0]);
    controls.push({
      kind: kind ? kind[1] : null,
      key: key ? key[1] : null,
      at: match.index,
      tag: match[0],
    });
  }
  return controls;
}

function kindsAndKeys(html) {
  return removeControls(html).map((control) => [control.kind, control.key]);
}

// One entry per row wrapper: whether it is marked archived, and its control.
function wrappers(html) {
  return html.split('<div class="rowwrap').slice(1).map((chunk) => {
    const control = removeControls(chunk)[0];
    return {
      archived: chunk.startsWith(' archived"'),
      kind: control ? control.kind : null,
      key: control ? control.key : null,
    };
  });
}

// One repository with its main checkout and one worktree, and one folder.
function fourKindsBody() {
  return rowsBody({
    repositories: [
      repositoryRow({
        checkouts: [
          mainCheckout({ checkout_key: 7 }),
          worktreeCheckout({ checkout_key: 8 }),
        ],
      }),
    ],
    standalone: [standaloneRow({ standalone_key: 3 })],
  });
}

function liveSessions() {
  return [
    sessionInfo(2, "repo", { branch: "main" }),
    sessionInfo(3, "repo:topic", { branch: "topic", cwd: `${WORKTREES}/topic-7`, is_worktree: true }),
    sessionInfo(4, "notes", { cwd: `${HOME}/notes`, repo_root: `${HOME}/notes` }),
  ];
}

test("rows_list_offers_remove_on_all_four_kinds", () => {
  const { card } = cards(liveSessions());
  const html = renderList(fourKindsBody(), { card });

  assert.deepEqual(kindsAndKeys(html), [
    ["repository", "1"],
    ["checkout", "7"],
    ["checkout", "8"],
    ["standalone", "3"],
  ]);
  // The repository heading names the repository and its path.
  const head = html.slice(html.indexOf('class="repohead"'), removeControls(html)[0].at);
  assert.ok(head.includes(">repo<"), head);
  assert.ok(head.includes(REPO_PATH), head);
  // Each checkout says what it is; a folder sits under its own heading.
  assert.ok(html.includes('<span class="role">main</span>'));
  assert.ok(html.includes('<span class="role">worktree</span>'));
  assert.ok(html.indexOf(">folders<") > removeControls(html)[2].at);
  assert.ok(html.indexOf(">folders<") < removeControls(html)[3].at);

  // With no `default` object in the body, primary_default is the default
  // row, never folded into `main` (PIN-05).
  const primary = renderList(rowsBody({
    repositories: [repositoryRow({ checkouts: [mainCheckout({ role: "primary_default" })] })],
    standalone: [],
  }), { card });
  assert.ok(primary.includes('<span class="role">default</span>'));
  assert.ok(!primary.includes('<span class="role">main</span>'));
  assert.ok(!primary.includes('<span class="role">worktree</span>'));
  assert.ok(!primary.includes(">folders<"), "no heading over an empty section");

  // Removing a repository's last checkout leaves the parent with none. It
  // still renders, and can still be removed.
  const emptied = renderList(rowsBody({
    repositories: [repositoryRow({ checkouts: [] })],
    standalone: [],
  }), { card });
  assert.deepEqual(kindsAndKeys(emptied), [["repository", "1"]]);
  assert.ok(emptied.includes(REPO_PATH));
});

test("rows_list_never_nests_remove_inside_a_card_button", () => {
  const sessions = [...liveSessions(), sessionInfo(9, "scratch", { cwd: "/tmp/scratch", repo_root: null })];
  const { card, emitted } = cards(sessions);
  const html = renderList(fourKindsBody(), { card, keyless: [sessions[3]] });

  assert.equal(emitted.length, 4, "two checkouts, one folder, one keyless session");
  const controls = removeControls(html);
  assert.equal(controls.length, 4);
  let from = 0;
  for (const emittedCard of emitted) {
    const start = html.indexOf('<button class="row', from);
    assert.ok(start >= 0, "every card is in the list");
    const end = html.indexOf("</button>", start) + "</button>".length;
    const inside = html.slice(start, end);
    assert.equal(inside, emittedCard, "the card is written as the page built it");
    assert.ok(!inside.includes("data-kind"), inside);
    for (const control of controls) {
      assert.ok(control.at < start || control.at >= end, "a remove control sits outside every card");
    }
    from = end;
  }
});

test("keyless_session_has_no_remove_control", () => {
  const sessions = [...liveSessions(), sessionInfo(9, "scratch", { cwd: "/tmp/scratch", repo_root: null })];
  const { card, emitted } = cards(sessions);
  const html = renderList(fourKindsBody(), { card, keyless: [sessions[3]] });

  const heading = html.indexOf(">other sessions<");
  assert.ok(heading >= 0);
  const tail = html.slice(heading);
  assert.ok(tail.includes(emitted[3]), "the keyless session's card is listed");
  assert.ok(tail.includes('data-sid="9"'));
  assert.ok(!tail.includes("data-kind"), "nothing under that heading can be removed");
  assert.ok(heading > removeControls(html)[3].at, "keyless sessions come last");
  // The same four controls as without it.
  assert.equal(removeControls(html).length, 4);

  // No keyless session, no heading.
  assert.ok(!renderList(fourKindsBody(), { card }).includes(">other sessions<"));
  assert.ok(!renderList(fourKindsBody(), { card, keyless: [] }).includes(">other sessions<"));
});

// The page's /sessions list: the three sessions fourKindsBody's rows claim,
// two the daemon reports with no row, and an archived one with no row, in
// the order the daemon served them.
function sessionsWithUnclaimed() {
  return [
    sessionInfo(10, "old-scratch", { cwd: "/tmp/old", repo_root: null, archived: true }),
    ...liveSessions().slice(0, 1),
    sessionInfo(9, "scratch", { cwd: "/tmp/scratch", repo_root: null }),
    ...liveSessions().slice(1),
    sessionInfo(11, "probe", { cwd: "/tmp/probe", repo_root: null }),
  ];
}

test("unclaimed_sessions_are_the_ones_no_row_names", () => {
  const { unclaimedSessions } = controllerModule();
  const body = fourKindsBody();
  const sessions = sessionsWithUnclaimed();
  const before = clone(sessions);

  // Sessions 2, 3 and 4 belong to the main checkout, the worktree and the
  // folder; the rest keep their served order with the archived one last.
  const unclaimed = unclaimedSessions(body, sessions);
  assert.deepEqual(unclaimed.map((s) => s.id), [9, 11, 10]);
  assert.equal(unclaimed[2].archived, true);
  assert.deepEqual(sessions, before, "the sessions list is not reordered");

  // A claimed session never shows up, archived or not.
  const archivedClaimed = sessions.map((s) => (s.id === 3 ? { ...s, archived: true } : s));
  assert.deepEqual(unclaimedSessions(body, archivedClaimed).map((s) => s.id), [9, 11, 10]);

  // A row with no live session claims nothing.
  const quiet = rowsBody({
    repositories: [repositoryRow({ checkouts: [mainCheckout(), worktreeCheckout({ session_id: null })] })],
    standalone: [standaloneRow({ session_id: null })],
  });
  assert.deepEqual(unclaimedSessions(quiet, sessions).map((s) => s.id), [9, 3, 4, 11, 10]);

  // What can be read is read; nothing throws.
  assert.deepEqual(unclaimedSessions(null, sessions).map((s) => s.id), [2, 9, 3, 4, 11, 10]);
  assert.deepEqual(unclaimedSessions([], sessions).map((s) => s.id), [2, 9, 3, 4, 11, 10]);
  assert.deepEqual(unclaimedSessions(body, null), []);
  assert.deepEqual(unclaimedSessions(body, { 0: sessions[0] }), []);
  const ragged = {
    repositories: [
      null,
      7,
      { repository_key: 1, checkouts: "none" },
      { repository_key: 2, checkouts: [null, "x", mainCheckout({ session_id: 2 })] },
    ],
    standalone: [null, standaloneRow({ session_id: 4 })],
  };
  assert.deepEqual(
    unclaimedSessions(ragged, [null, 5, ...sessions]).map((s) => s.id),
    [9, 3, 11, 10],
  );
});

test("other_sessions_heading_holds_active_and_archived_unclaimed_cards", () => {
  const { unclaimedSessions } = controllerModule();
  const body = fourKindsBody();
  const sessions = sessionsWithUnclaimed();
  const { card } = cards(sessions);

  const html = renderList(body, { card, keyless: unclaimedSessions(body, sessions) });

  const heading = html.indexOf(">other sessions<");
  assert.ok(heading >= 0, "the heading is rendered");
  assert.equal(html.split(">other sessions<").length, 2, "one heading");
  const tail = html.slice(heading);
  const active = tail.indexOf('data-sid="9"');
  const archived = tail.indexOf('data-sid="10"');
  assert.ok(active >= 0, "the active unclaimed card is under the heading");
  assert.ok(archived >= 0, "the archived unclaimed card is under the heading");
  assert.ok(tail.indexOf('data-sid="11"') < archived, "archived comes last");
  assert.ok(active < archived);
  assert.ok(tail.includes('<button class="row archived" data-sid="10">'));
  assert.ok(!tail.includes("data-kind"), "nothing under that heading can be removed");
  assert.ok(!tail.includes('class="rm"'));
  // Every session is listed exactly once.
  for (const s of sessions) {
    assert.equal(html.split(`data-sid="${s.id}"`).length, 2, `session ${s.id} listed once`);
  }
  // Every claimed session sits above the heading, inside its row.
  for (const id of [2, 3, 4]) {
    assert.ok(html.indexOf(`data-sid="${id}"`) < heading, `session ${id} is under its row`);
  }
  assert.equal(removeControls(html).length, 4);
});

test("rows_without_a_live_session_still_offer_remove", () => {
  const { card, emitted } = cards(liveSessions());
  const body = rowsBody({
    repositories: [
      repositoryRow({
        checkouts: [mainCheckout(), worktreeCheckout({ session_id: null })],
      }),
    ],
    standalone: [standaloneRow({ session_id: null })],
  });

  const html = renderList(body, { card });

  assert.deepEqual(kindsAndKeys(html), [
    ["repository", "1"],
    ["checkout", "5"],
    ["checkout", "7"],
    ["standalone", "2"],
  ]);
  assert.equal(emitted.length, 1, "only the row with a live session has a card");
  // A row with nothing to open is still named, with its branch and path.
  assert.ok(html.includes(">repo:topic<"));
  assert.ok(html.includes("topic"));
  assert.ok(html.includes(`${WORKTREES}/topic-7`));
  assert.ok(html.includes(">notes<"));
  assert.ok(html.includes(`${HOME}/notes`));

  // A session id the page holds no session for is the same case.
  const strangers = renderList(fourKindsBody(), { card: () => null });
  assert.equal(removeControls(strangers).length, 4);
  // And so is a caller that passes no card callback at all.
  assert.equal(removeControls(renderList(fourKindsBody())).length, 4);
});

test("rows_list_escapes_daemon_strings", () => {
  const branch = "<img src=x onerror=alert(1)>";
  const body = rowsBody({
    repositories: [
      repositoryRow({
        display_name: "<i>repo</i>",
        path: "/tmp/<b>repo</b>",
        checkouts: [
          worktreeCheckout({
            display_name: "\"><script>alert(2)</script>",
            branch,
            path: "/tmp/<u>wt</u>",
            session_id: null,
          }),
        ],
      }),
    ],
    standalone: [
      standaloneRow({ display_name: "it's <em>notes</em>", path: "/tmp/a&b", session_id: null }),
    ],
  });

  const html = renderList(body);

  assert.ok(html.includes("&lt;img src=x onerror=alert(1)&gt;"), html);
  assert.ok(!html.includes("<img"));
  for (const raw of ["<script", "<i>", "<b>", "<u>", "<em>", "a&b"]) {
    assert.ok(!html.includes(raw), `${raw} reached the list unescaped`);
  }
  // The quote that would close an attribute early is encoded with the rest.
  assert.ok(html.includes("&quot;&gt;&lt;script&gt;alert(2)&lt;/script&gt;"), html);
  assert.ok(html.includes("/tmp/a&amp;b"));
  // The names sit inside an attribute as well, and stay inside it.
  assert.deepEqual(kindsAndKeys(html), [
    ["repository", "1"],
    ["checkout", "7"],
    ["standalone", "2"],
  ]);
  for (const control of removeControls(html)) {
    assert.ok(!/[<>]/.test(control.tag.slice(1, -1)), control.tag);
  }
});

test("archived_siblings_sort_last_and_carry_the_archived_class", () => {
  const { card } = cards(liveSessions());
  const body = rowsBody({
    repositories: [
      repositoryRow({
        checkouts: [
          worktreeCheckout({ checkout_key: 6, display_name: "repo:old", archived: true, session_id: null }),
          mainCheckout(),
          worktreeCheckout({ checkout_key: 9, display_name: "repo:older", archived: true, session_id: null }),
          worktreeCheckout(),
        ],
      }),
    ],
    standalone: [
      standaloneRow({ standalone_key: 4, display_name: "attic", archived: true, session_id: null }),
      standaloneRow(),
    ],
  });

  const html = renderList(body, { card });

  // /rows order within each group, the archived group after the live one.
  assert.deepEqual(wrappers(html), [
    { archived: false, kind: "checkout", key: "5" },
    { archived: false, kind: "checkout", key: "7" },
    { archived: true, kind: "checkout", key: "6" },
    { archived: true, kind: "checkout", key: "9" },
    { archived: false, kind: "standalone", key: "2" },
    { archived: true, kind: "standalone", key: "4" },
  ]);
  // The body handed in is not reordered.
  assert.deepEqual(body.repositories[0].checkouts.map((c) => c.checkout_key), [6, 5, 9, 7]);
});

// ---- Phase 24: the default row ----
//
// GET /rows carries `repositories[].default`, the DefaultRowView the daemon
// serializes from default_row::describe_default: the same description the TUI
// renders. When it is present it is the only source of the `default` label.

const DEFAULT_TAG = '<span class="role">default</span>';

function defaultView(overrides = {}) {
  return {
    state: "checkout",
    checkout_key: 5,
    branch: "main",
    path: REPO_PATH,
    reason: null,
    ...overrides,
  };
}

// One repository with the given default and checkouts, and no folders.
function defaultBody(view, checkouts) {
  return rowsBody({
    repositories: [repositoryRow({ default: view, checkouts })],
    standalone: [],
  });
}

// The rendered wrapper of one checkout row, found by its remove control.
function rowChunk(html, key) {
  const chunk = html.split('<div class="rowwrap').slice(1)
    .find((part) => part.includes(`data-kind="checkout" data-key="${key}"`));
  assert.ok(chunk, `no rendered row for checkout ${key}`);
  return chunk;
}

// What a row says it is: from its role span to its remove control.
function tagOf(chunk) {
  const start = chunk.indexOf('<span class="role">');
  assert.ok(start >= 0, `no role tag in ${chunk}`);
  const end = chunk.indexOf('<button type="button" class="rm"', start);
  return chunk.slice(start, end < 0 ? chunk.length : end);
}

function occurrences(text, needle) {
  return text.split(needle).length - 1;
}

// The words a row shows, markup removed, so a class name never reads as text.
function textOf(html) {
  return html.replace(/<[^>]*>/g, " ");
}

test("default_row_checkout_is_labelled_default", () => {
  const html = renderList(defaultBody(defaultView(), [
    mainCheckout({ role: "primary_default", session_id: null }),
    worktreeCheckout({ session_id: null }),
  ]));

  assert.ok(rowChunk(html, 5).includes(DEFAULT_TAG), rowChunk(html, 5));
  assert.ok(rowChunk(html, 7).includes('<span class="role">worktree</span>'));
  assert.equal(occurrences(html, DEFAULT_TAG), 1);
});

test("default_row_main_checkout_off_default_is_labelled_main", () => {
  const html = renderList(defaultBody(
    defaultView({ state: "not_created", checkout_key: null, path: null }),
    [mainCheckout({ role: "main", branch: "feature", session_id: null }), worktreeCheckout({ session_id: null })],
  ));

  const row = rowChunk(html, 5);
  assert.ok(row.includes('<span class="role">main</span>'), row);
  assert.ok(!row.includes(DEFAULT_TAG), row);
});

test("default_row_unresolved_with_a_retained_checkout_has_one_default_label", () => {
  const reason = "no default branch: run git remote set-head origin -a";
  const html = renderList(defaultBody(
    defaultView({ state: "unresolved", branch: null, reason }),
    [mainCheckout({ role: "primary_default", session_id: null })],
  ));

  assert.equal(occurrences(html, DEFAULT_TAG), 1, html);
  assert.ok(rowChunk(html, 5).includes(DEFAULT_TAG));
  // No pending line: the one checkout is the only row in the block.
  assert.equal(wrappers(html).length, 1, html);
  assert.ok(!html.includes("not created"));
});

test("default_row_live_card_default_tag_carries_the_description_branch", () => {
  const { card, emitted } = cards([sessionInfo(2, "repo", { branch: "feature" })]);
  const html = renderList(defaultBody(defaultView(), [
    mainCheckout({ role: "primary_default", branch: "feature", session_id: 2 }),
  ]), { card });

  const row = rowChunk(html, 5);
  assert.equal(emitted.length, 1, "the live checkout renders as the page's card");
  assert.ok(row.includes(emitted[0]), row);
  const tag = tagOf(row);
  assert.ok(tag.startsWith(DEFAULT_TAG), tag);
  assert.ok(tag.includes("main"), tag);
  assert.ok(!tag.includes("feature"), tag);
  // The session's own branch is the card's, and only the card's.
  assert.equal(occurrences(row, "feature"), occurrences(emitted[0], "feature"));
});

test("default_row_unresolved_retained_row_shows_its_reason_and_no_saved_branch", () => {
  const reason = "no default branch: run git remote set-head origin -a";
  const html = renderList(defaultBody(
    defaultView({ state: "unresolved", branch: null, reason }),
    [mainCheckout({ role: "primary_default", branch: "main", session_id: null })],
  ));

  const row = rowChunk(html, 5);
  assert.ok(row.includes(BaudeRemoval.escapeHtml(reason)), row);
  assert.ok(tagOf(row).includes(DEFAULT_TAG));
  // Neither the tag nor the plain line presents the saved branch.
  assert.ok(!row.includes("⎇ main"), row);
  assert.ok(!/\bmain\b/.test(textOf(row)), row);
});

test("default_row_held_retained_row_shows_the_resolved_branch_and_reason", () => {
  const reason = "/x is locked; unlock it with git worktree unlock to use it as the default";
  const html = renderList(defaultBody(
    defaultView({ state: "held", branch: "release", reason }),
    [mainCheckout({ role: "primary_default", branch: "main", session_id: null })],
  ));

  const row = rowChunk(html, 5);
  const tag = tagOf(row);
  assert.ok(tag.startsWith(DEFAULT_TAG), tag);
  assert.ok(tag.includes("release"), tag);
  assert.ok(row.includes(BaudeRemoval.escapeHtml(reason)), row);
  assert.ok(row.includes("⎇ release"), row);
  assert.ok(!/\bmain\b/.test(textOf(row)), row);
  assert.equal(occurrences(html, DEFAULT_TAG), 1);
});

// The pending default line: the row a description draws when it names no
// checkout. It carries the `default` tag and no control of any kind.
function pendingChunks(html) {
  return html.split('<div class="rowwrap').slice(1).filter((part) => part.startsWith(' pendingdefault"'));
}

function pendingLine(html) {
  const lines = pendingChunks(html);
  assert.equal(lines.length, 1, `expected one pending default line in ${html}`);
  return lines[0];
}

test("default_row_not_created_renders_a_pending_line", () => {
  const html = renderList(defaultBody(
    defaultView({ state: "not_created", checkout_key: null, path: `${WORKTREES}/main-9` }),
    [mainCheckout({ role: "main", branch: "feature", session_id: null }), worktreeCheckout({ session_id: null })],
  ));

  const line = pendingLine(html);
  assert.ok(line.includes(DEFAULT_TAG), line);
  assert.ok(textOf(line).includes("main"), line);
  assert.ok(textOf(line).includes("not created"), line);
  // Display only in Phase 24: no remove control and no button at all.
  assert.ok(!line.includes('class="rm"'), line);
  assert.ok(!line.includes("<button"), line);
  // First in the repository block, before every checkout.
  assert.ok(html.indexOf(' pendingdefault"') < html.indexOf('data-kind="checkout"'));
  assert.ok(html.indexOf(' pendingdefault"') > html.indexOf('class="repohead"'));
  assert.equal(occurrences(html, DEFAULT_TAG), 1);
  // The not-created line is not a row: the remove controls are unchanged.
  assert.deepEqual(kindsAndKeys(html), [["repository", "1"], ["checkout", "5"], ["checkout", "7"]]);
});

test("default_row_held_renders_its_reason", () => {
  const reason = "branch main is checked out in workspace other's worktree /x";
  const html = renderList(defaultBody(
    defaultView({ state: "held", checkout_key: null, path: null, reason }),
    [mainCheckout({ role: "main", branch: "feature", session_id: null })],
  ));

  const line = pendingLine(html);
  assert.ok(line.includes(DEFAULT_TAG), line);
  assert.ok(line.includes(BaudeRemoval.escapeHtml(reason)), line);
  assert.ok(textOf(line.replace(BaudeRemoval.escapeHtml(reason), "")).includes("main"), line);
  assert.ok(!textOf(line).includes("not created"), line);
  assert.ok(!line.includes('class="rm"'), line);
});

test("default_row_held_with_a_retained_checkout_renders_exactly_one_label", () => {
  const reason = "/x is locked; unlock it with git worktree unlock to use it as the default";
  const html = renderList(defaultBody(
    defaultView({ state: "held", checkout_key: 5, branch: "release", reason }),
    [mainCheckout({ role: "primary_default", branch: "main", session_id: null })],
  ));

  assert.equal(occurrences(html, DEFAULT_TAG), 1, html);
  assert.equal(pendingChunks(html).length, 0, html);
  const row = rowChunk(html, 5);
  assert.ok(tagOf(row).startsWith(DEFAULT_TAG));
  assert.ok(tagOf(row).includes("release"));
  assert.ok(row.includes(BaudeRemoval.escapeHtml(reason)), row);
});

test("default_row_unresolved_without_checkout_renders_its_reason", () => {
  const reason = "no default branch: run git remote set-head origin -a";
  const html = renderList(defaultBody(
    defaultView({ state: "unresolved", checkout_key: null, branch: null, path: null, reason }),
    [worktreeCheckout({ session_id: null })],
  ));

  const line = pendingLine(html);
  assert.ok(line.includes(DEFAULT_TAG), line);
  assert.ok(line.includes(BaudeRemoval.escapeHtml(reason)), line);
  assert.ok(!line.includes("⎇"), "an unresolved default has no branch to show");
  assert.ok(!line.includes('class="rm"'), line);
});

test("default_row_unresolved_with_a_checkout_renders_no_line", () => {
  const reason = "no default branch: run git remote set-head origin -a";
  const html = renderList(defaultBody(
    defaultView({ state: "unresolved", checkout_key: 7, branch: null, path: `${WORKTREES}/topic-7`, reason }),
    [mainCheckout({ role: "main", session_id: null }), worktreeCheckout({ role: "primary_default", session_id: null })],
  ));

  assert.equal(pendingChunks(html).length, 0, html);
  assert.equal(occurrences(html, DEFAULT_TAG), 1);
  assert.ok(rowChunk(html, 7).includes(DEFAULT_TAG));
  assert.ok(rowChunk(html, 7).includes(BaudeRemoval.escapeHtml(reason)));
  assert.equal(occurrences(html, BaudeRemoval.escapeHtml(reason)), 1);
});

test("default_row_unresolved_without_a_checkout_beside_a_primary_default_role_has_one_default_label", () => {
  // No current daemon sends this pair: the description names no checkout
  // while a row's role still says primary_default. The page survives it.
  const reason = "no default branch: run git remote set-head origin -a";
  const html = renderList(defaultBody(
    defaultView({ state: "unresolved", checkout_key: null, branch: null, path: null, reason }),
    [mainCheckout({ role: "primary_default", session_id: null })],
  ));

  assert.equal(occurrences(html, DEFAULT_TAG), 1, html);
  assert.ok(pendingLine(html).includes(DEFAULT_TAG));
  assert.ok(rowChunk(html, 5).includes('<span class="role">main</span>'), rowChunk(html, 5));
});

test("default_row_removed_renders_no_line", () => {
  const html = renderList(defaultBody(
    defaultView({ state: "removed", checkout_key: null, path: `${WORKTREES}/main-9` }),
    [mainCheckout({ role: "main", branch: "feature", session_id: null }), worktreeCheckout({ session_id: null })],
  ));

  assert.equal(pendingChunks(html).length, 0, html);
  assert.equal(occurrences(html, DEFAULT_TAG), 0, html);
  assert.equal(wrappers(html).length, 2);
});

test("default_row_null_renders_no_line", () => {
  const html = renderList(defaultBody(null, [
    mainCheckout({ role: "main", session_id: null }),
    worktreeCheckout({ session_id: null }),
  ]));

  assert.equal(pendingChunks(html).length, 0, html);
  assert.equal(occurrences(html, DEFAULT_TAG), 0, html);
  assert.equal(wrappers(html).length, 2);
});

test("default_row_strings_are_escaped", () => {
  const branch = "<script>x</script>";
  const reason = "<img onerror=1>";
  const pending = renderList(defaultBody(
    defaultView({ state: "held", checkout_key: null, branch, path: null, reason }),
    [mainCheckout({ role: "main", branch: "feature", session_id: null })],
  ));
  const retained = renderList(defaultBody(
    defaultView({ state: "held", checkout_key: 5, branch, reason }),
    [mainCheckout({ role: "primary_default", session_id: null })],
  ));

  for (const html of [pending, retained]) {
    assert.ok(!html.includes("<script"), html);
    assert.ok(!html.includes("<img"), html);
    assert.ok(html.includes(BaudeRemoval.escapeHtml(branch)), html);
    assert.ok(html.includes(BaudeRemoval.escapeHtml(reason)), html);
  }
});

function movedFrame(overrides = {}) {
  return JSON.stringify({
    repository_key: 1,
    checkout_key: 7,
    branch: "other",
    default_branch: "main",
    message: "repo: the default worktree is now on other, so it is an ordinary worktree you can remove with D; "
      + "the default row on main is not created yet",
    ...overrides,
  });
}

test("default_row_moved_frame_notifies_and_reloads", async () => {
  const h = harness();
  const source = h.subscribe();
  await h.serveRows(rowsBody());
  assert.equal((source.listeners.default_row_moved || []).length, 1, "one default_row_moved listener");
  const before = h.count("GET", "/rows");

  await emit(source, "default_row_moved", movedFrame());
  assert.deepEqual(h.notices, [JSON.parse(movedFrame()).message]);
  assert.equal(h.count("GET", "/rows"), before + 1);
  await h.reply("GET", "/rows", rowsBody());

  // A frame that cannot be read, or one with no message, does nothing.
  await emit(source, "default_row_moved", "{\"repository_key\":1,\"mess");
  await emit(source, "default_row_moved", movedFrame({ message: undefined }));
  await emit(source, "default_row_moved", movedFrame({ message: "" }));
  await emit(source, "default_row_moved", "null");
  assert.equal(h.notices.length, 1, h.notices.join(" | "));
  assert.equal(h.count("GET", "/rows"), before + 1);

  // A replaced source's frame is not acted on.
  const next = h.subscribe();
  await emit(source, "default_row_moved", movedFrame());
  assert.equal(h.notices.length, 1);
  assert.equal((next.listeners.default_row_moved || []).length, 1);
});

test("default_row_moved_while_a_rows_request_is_in_flight_fetches_again", async () => {
  const h = harness();
  const source = h.subscribe();
  const oldBody = rowsBody({ standalone: [] });
  const newBody = defaultBody(
    defaultView({ state: "not_created", checkout_key: null, path: `${WORKTREES}/main-9` }),
    [mainCheckout({ role: "main", branch: "feature", session_id: null }), worktreeCheckout({ checkout_key: 7, session_id: null })],
  );

  const first = h.controller.loadRows();
  assert.equal(h.count("GET", "/rows"), 1);
  await emit(source, "default_row_moved", movedFrame());
  assert.equal(h.notices.length, 1);
  // The request in flight left before the move: it is not reused as the reload.
  assert.equal(h.count("GET", "/rows"), 1);

  await h.reply("GET", "/rows", oldBody);
  await first;
  assert.equal(h.count("GET", "/rows"), 2, describeCalls(h.calls));
  assert.ok(!renderList(h.controller.getRows()).includes("not created"));

  await h.reply("GET", "/rows", newBody);
  const html = renderList(h.controller.getRows());
  assert.ok(textOf(pendingLine(html)).includes("not created"), html);
  assert.equal(h.count("GET", "/rows"), 2);
});

// The rendered migration line chunks: each starts after `<div class="rowwrap`.
function migrationChunks(html) {
  return html.split('<div class="rowwrap').slice(1).filter((part) => part.includes("migrationleft"));
}

test("migration_left_repository_shows_its_reason_line", () => {
  const reason = "cannot inspect the saved main worktree with Git";
  const left = repositoryRow({
    repository_key: 1,
    display_name: "missing",
    default: null,
    migration: { state: "left", reason },
    checkouts: [mainCheckout({ role: "primary_default", session_id: null })],
  });
  const plain = repositoryRow({
    repository_key: 2,
    display_name: "healthy",
    default: null,
    checkouts: [mainCheckout({ checkout_key: 8, repository_key: 2, session_id: null })],
  });
  const empty = repositoryRow({
    repository_key: 3,
    display_name: "empty",
    default: null,
    migration: { state: "left", reason: "" },
    checkouts: [mainCheckout({ checkout_key: 9, repository_key: 3, session_id: null })],
  });
  const html = renderList(rowsBody({ repositories: [left, plain, empty], standalone: [] }));

  const lines = migrationChunks(html);
  assert.equal(lines.length, 1, html);
  const line = lines[0];
  assert.ok(line.includes('<span class="role">migration</span>left as it was'), line);
  assert.ok(line.includes(reason), line);
  assert.ok(line.indexOf("left as it was") < line.indexOf(reason), line);
  assert.ok(!line.includes('class="rm"'), line);
  // Inside the left repository's block: after its heading, before the next.
  const blocks = html.split('<div class="repo">').slice(1);
  assert.equal(blocks.length, 3, html);
  assert.ok(blocks[0].includes("migrationleft"), blocks[0]);
  assert.ok(blocks[0].indexOf('class="repohead"') < blocks[0].indexOf("migrationleft"));
  assert.ok(!blocks[1].includes("migrationleft"), blocks[1]);
  assert.ok(!blocks[2].includes("migrationleft"), blocks[2]);

  const hostile = renderList(rowsBody({
    repositories: [repositoryRow({ default: null, migration: { state: "left", reason: "<b>x</b>" } })],
    standalone: [],
  }));
  const hostileLine = migrationChunks(hostile)[0] || "";
  assert.ok(hostileLine.includes("&lt;b&gt;x&lt;/b&gt;"), hostile);
  assert.ok(!hostile.includes("<b>x</b>"), hostile);
});

test("migration_demoted_repository_shows_its_reason_line", () => {
  const heldReason = "branch main is checked out in workspace other's worktree "
    + "/home/user/.local/share/baude/worktrees/other/repository-1/primary-1; "
    + "Git checks a branch out in only one worktree, so remove that worktree in workspace other "
    + "or check main out in this repository's main checkout first";
  const reason = `the default branch main is held: ${heldReason}`;
  const demoted = repositoryRow({
    repository_key: 1,
    display_name: "held",
    default: { state: "held", branch: "main", checkout_key: null, path: null, reason: heldReason },
    migration: { state: "demoted", reason },
    checkouts: [mainCheckout({ role: "main", branch: "feature", session_id: null })],
  });
  const plain = repositoryRow({
    repository_key: 2,
    display_name: "healthy",
    default: null,
    checkouts: [mainCheckout({ checkout_key: 8, repository_key: 2, session_id: null })],
  });
  const html = renderList(rowsBody({ repositories: [demoted, plain], standalone: [] }));

  const lines = migrationChunks(html);
  assert.equal(lines.length, 1, html);
  const line = lines[0];
  assert.ok(line.includes('<span class="role">migration</span>demoted'), line);
  assert.ok(!line.includes("left as it was"), line);
  assert.ok(line.includes(BaudeRemoval.escapeHtml(reason)), line);
  assert.ok(line.indexOf("demoted") < line.indexOf("the default branch main is held: "), line);
  assert.ok(!line.includes('class="rm"'), line);
  // Inside the demoted repository's block: after its heading, before the next.
  const blocks = html.split('<div class="repo">').slice(1);
  assert.equal(blocks.length, 2, html);
  assert.ok(blocks[0].includes("migrationleft"), blocks[0]);
  assert.ok(blocks[0].indexOf('class="repohead"') < blocks[0].indexOf("migrationleft"));
  assert.ok(!blocks[1].includes("migrationleft"), blocks[1]);

  // A state the PWA does not know draws the constant left label; the state
  // itself never reaches the page, raw or escaped.
  const hostile = renderList(rowsBody({
    repositories: [repositoryRow({ default: null, migration: { state: "<b>x</b>", reason: "r" } })],
    standalone: [],
  }));
  const hostileLine = migrationChunks(hostile)[0] || "";
  assert.ok(hostileLine.includes('<span class="role">migration</span>left as it was'), hostile);
  assert.ok(!hostileLine.includes("<b>"), hostileLine);
  assert.ok(!hostileLine.includes("&lt;b&gt;x"), hostileLine);
  assert.ok(!hostile.includes("<b>x</b>"), hostile);
});
