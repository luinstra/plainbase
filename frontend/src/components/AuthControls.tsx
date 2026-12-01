import { CancelledError, useQuery, useQueryClient, type Query } from "@tanstack/react-query";
import { useEffect, useLayoutEffect, useRef, useState, type FormEvent } from "react";
import { ApiError, apiError } from "../api/client";
import { authTransitionGeneration, beginAuthTransition, endAuthTransition, logoutWithCsrf, MutationSessionChangedError } from "../api/csrf";
import { sessionQuery } from "../api/queries";
import { useAdminReadLifetime } from "../api/adminReadLifetime";
import { subscribeSessionObservations, type SessionObservationReceipt } from "../api/sessionObservation";
import { AuthOperation } from "./authOperation";
import { contentRetryBlocked, failedReadCurrent, ownsPublication, ownsVerification, readApplicable, type AnonymousPublication, type ContentRead, type SessionSnapshot } from "./authOwnership";

const signedOutMessage = "Signed out. Loaded content and drafts remain visible on this device. Close this tab or window on a shared device.";
const acceptedLogout = "Sign-out was accepted, but your signed-out session could not be confirmed. Retry session to check access.";
const contentFailure = "Signed out. Some content could not be refreshed.";
const contentTimeout = "Signed out. Content refresh timed out.";

type AccountOperation = {
  scope: AuthOperation;
  kind: "login" | "setup" | "logout" | "verification" | "content";
  generation: number;
  verification?: { epoch: number; generation: number };
  sessionRead?: { query: Query; promise: Promise<unknown> | undefined };
  failureReceipt?: SessionObservationReceipt;
  failureDataUpdates?: number;
  stopObservation?: () => void;
  transition?: ReturnType<typeof beginAuthTransition>;
  pendingOwner?: object;
  confirmed: boolean;
  verifying: boolean;
  acknowledged?: boolean;
  publication?: AnonymousPublication;
  recovery?: ContentRead[];
  focus?: { source: Element; serial: number };
};

export function AuthControls() {
  const session = useQuery(sessionQuery);
  const client = useQueryClient();
  const { lifetime: adminReads, epoch, uncertain } = useAdminReadLifetime();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [setupOpen, setSetupOpen] = useState(false);
  const [setupToken, setSetupToken] = useState("");
  const [setupPassword, setSetupPassword] = useState("");
  const [pending, setPending] = useState(false);
  const [notice, setNotice] = useState<{ error: boolean; text: string; content?: boolean; signedIn?: boolean } | null>(null);
  const [contentPending, setContentPending] = useState(false);
  const recovery = useRef<{ publication: AnonymousPublication; reads: ContentRead[] } | null>(null);
  const account = useRef<HTMLElement>(null);
  const usernameInput = useRef<HTMLInputElement>(null);
  const setupInput = useRef<HTMLInputElement>(null);
  const setupTrigger = useRef<HTMLButtonElement>(null);
  const signOutButton = useRef<HTMLButtonElement>(null);
  const focusSerial = useRef(0);
  const focusIntent = useRef<{ target: "username" | "setup" | "trigger" | "signout"; context: { source: Element; serial: number }; operation?: AccountOperation; generation: number } | null>(null);
  const busy = useRef<AccountOperation | null>(null);
  const mounted = useRef(true);
  const scopes = useRef(new Set<AccountOperation>());
  const latest = useRef<AccountOperation | null>(null);
  const [verificationCount, setVerificationCount] = useState(0);
  const verifying = verificationCount > 0;
  const setupApplicable = session.data?.auth_mode === "builtin" && !session.data.authenticated;

  function focusContext() {
    const source = document.activeElement;
    return source && account.current?.contains(source) ? { source, serial: focusSerial.current } : undefined;
  }
  function intendFocus(target: NonNullable<typeof focusIntent.current>["target"], operation?: AccountOperation) {
    const context = operation ? operation.focus : focusContext();
    if (context) focusIntent.current = { target, context, operation, generation: authTransitionGeneration() };
  }
  useEffect(() => {
    const moved = () => { focusSerial.current++; };
    document.addEventListener("focusin", moved);
    return () => document.removeEventListener("focusin", moved);
  }, []);
  useLayoutEffect(() => {
    const intent = focusIntent.current; if (!intent) return;
    const { context, operation } = intent;
    if (!mounted.current || context.serial !== focusSerial.current ||
      (operation ? latest.current !== operation || operation.generation !== authTransitionGeneration() : intent.generation !== authTransitionGeneration()) ||
      document.activeElement !== context.source && (context.source.isConnected || document.activeElement !== document.body)) {
      focusIntent.current = null; return;
    }
    const target = intent.target === "username" ? usernameInput.current : intent.target === "setup" ? setupInput.current :
      intent.target === "trigger" ? setupTrigger.current : signOutButton.current;
    if (target && !target.disabled) { focusIntent.current = null; target.focus(); }
  });

  useEffect(() => {
    // A sign-in announcement belongs to the verified lifetime it was published in; a later clear must not revive it.
    if (adminReads.getSnapshot().uncertain) setNotice((current) => current?.signedIn ? null : current);
    if (recovery.current && !ownsPublication(recovery.current.publication, sessionSnapshot(), true)) {
      recovery.current = null;
      setNotice((current) => current?.content ? null : current);
    }
    const operation = latest.current;
    if (operation?.publication && !ownsPublication(operation.publication, sessionSnapshot(), operation.kind === "content")) {
      operation.scope.cancel("unmount");
      setNotice((current) => current?.content || current?.text === signedOutMessage ? null : current);
    }
  }, [epoch, uncertain, session.data, session.isFetching]);

  useLayoutEffect(() => {
    if (!setupApplicable) { setPassword(""); setSetupOpen(false); setSetupToken(""); setSetupPassword(""); }
  }, [setupApplicable]);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      for (const operation of scopes.current) operation.scope.cancel("unmount");
    };
  }, []);

  // Each ownership decision reads a fresh snapshot: auth transitions and lifetime publication move it between calls.
  function sessionSnapshot(): SessionSnapshot {
    const live = adminReads.getSnapshot();
    const state = client.getQueryState(sessionQuery.queryKey);
    return { epoch: live.epoch, uncertain: live.uncertain, generation: authTransitionGeneration(), data: client.getQueryData(sessionQuery.queryKey),
      updates: state?.dataUpdateCount, status: state?.status, fetchStatus: state?.fetchStatus };
  }
  function eligible(operation: AccountOperation) {
    return mounted.current && latest.current === operation && ownsVerification(operation, sessionSnapshot());
  }
  function published(operation: AccountOperation) {
    return mounted.current && latest.current === operation && operation.confirmed && operation.publication !== undefined && ownsPublication(operation.publication, sessionSnapshot());
  }
  function ownsFailedRead(operation: AccountOperation) {
    // Own failure receipts explain self-retirement for feedback only, never verified authority.
    return mounted.current && latest.current === operation && operation.generation === authTransitionGeneration() &&
      failedReadCurrent(operation.sessionRead, operation.failureDataUpdates) &&
      operation.verification !== undefined && operation.failureReceipt !== undefined &&
      adminReads.canReportRefusal(operation.verification.epoch, [operation.failureReceipt]);
  }
  function check(operation: AccountOperation) {
    operation.scope.check();
    if (!eligible(operation)) throw new CancelledError();
  }
  function start(kind: AccountOperation["kind"]): AccountOperation | undefined {
    if (!mounted.current || kind !== "verification" && busy.current) return;
    if (kind === "content" && contentRetryBlocked({ verifying, fetching: session.isFetching, contentPending },
      () => latest.current?.kind === "content" && latest.current.scope.live,
      () => [...scopes.current].some((scope) => scope.kind === "verification" && scope.scope.live),
      () => !!recovery.current && ownsPublication(recovery.current.publication, sessionSnapshot(), true))) return;
    if (kind !== "content") {
      if (latest.current?.kind === "content") latest.current.scope.cancel("unmount");
      recovery.current = null;
    }
    const operation: AccountOperation = { kind, generation: authTransitionGeneration(), confirmed: false, verifying: false,
      focus: focusContext(),
      scope: new AuthOperation((reason) => {
        const current = eligible(operation) || ownsFailedRead(operation);
        const localCurrent = mounted.current && latest.current === operation && operation.generation === authTransitionGeneration();
        const verificationCurrent = ownsVerification(operation, sessionSnapshot());
        const anonymousCurrent = published(operation);
        if (reason === "timeout" && current) {
          if (kind === "verification" && operation.verification && ownsVerification(operation, sessionSnapshot())) adminReads.prepareVerification();
          setNotice({ error: true, content: kind === "content" || anonymousCurrent, text: kind === "content" || anonymousCurrent ? contentTimeout :
            kind === "login" ? "Sign-in timed out. It may have completed. Retry session to check access." :
            kind === "setup" ? "Account setup timed out. It may have completed. Retry session to check access." :
            kind === "logout" && operation.acknowledged ? acceptedLogout :
            kind === "logout" ? "Sign-out timed out. It may have completed. Retry session to check access." :
            "Session verification or refresh timed out. Retry session to check access." });
        }
        // Only the invocation that acquired this exact transition can release its pending lifetime.
        if (operation.transition) {
          const generation = authTransitionGeneration();
          endAuthTransition(operation.transition);
          adminReads.finish(anonymousCurrent || !reason && operation.confirmed && verificationCurrent, operation.pendingOwner);
          operation.transition = undefined;
          // Only our exact finalization may advance retained anonymous recovery authority.
          if (anonymousCurrent && authTransitionGeneration() === generation + 1 && operation.publication) {
            operation.generation = authTransitionGeneration();
            operation.publication.generation = operation.generation;
            if (operation.recovery?.length && ownsPublication(operation.publication, sessionSnapshot(), true)) {
              recovery.current = { publication: operation.publication, reads: operation.recovery };
            }
          } else if (!reason && operation.confirmed && verificationCurrent && authTransitionGeneration() === generation + 1) operation.generation = authTransitionGeneration();
        }
        if (kind === "content" && mounted.current) setContentPending(false);
        if (busy.current === operation) {
          busy.current = null;
          if (mounted.current) setPending(false);
          if (localCurrent) {
            if (kind === "setup") { setSetupToken(""); setSetupPassword(""); }
            else setPassword("");
          }
        }
        if (operation.verifying && mounted.current) setVerificationCount((count) => count - 1);
        operation.stopObservation?.();
        scopes.current.delete(operation);
      }),
    };
    scopes.current.add(operation); latest.current = operation;
    if (kind === "content") setContentPending(true);
    else if (kind !== "verification") { busy.current = operation; setPending(true); setNotice(null); }
    return operation;
  }

  async function refresh(operation: AccountOperation) {
    check(operation);
    operation.verifying = true;
    setVerificationCount((count) => count + 1);
    const recover = new Set(client.getQueryCache().findAll({ type: "active", predicate: (query) =>
      query.queryKey[0] !== "session" && query.queryKey[0] !== "admin" && (query.state.status !== "success" || query.state.fetchStatus === "fetching"),
    }).map((query) => query.queryHash));
    // Preserve successful data while cancelling prior-auth requests before this verification.
    await operation.scope.wait(client.cancelQueries({ predicate: (query) => recover.has(query.queryHash) })); check(operation);
    await operation.scope.wait(client.cancelQueries({ queryKey: sessionQuery.queryKey })); check(operation);
    adminReads.prepareVerification();
    operation.verification = { epoch: adminReads.getSnapshot().epoch, generation: authTransitionGeneration() };
    operation.stopObservation = subscribeSessionObservations((observation) => {
      const read = operation.sessionRead;
      if (observation.verifyingOwner === adminReads && observation.session === null && read &&
        read.promise !== undefined && read.query.promise === read.promise && operation.generation === authTransitionGeneration()) {
        operation.failureReceipt = observation.receipt;
        operation.failureDataUpdates = read.query.state.dataUpdateCount;
      }
    });
    const verification = operation.scope.queries(client, () => client.fetchQuery({ ...sessionQuery, staleTime: 0 }));
    const query = client.getQueryCache().find({ queryKey: sessionQuery.queryKey });
    if (query) operation.sessionRead = { query, promise: query.promise };
    await verification; check(operation);
    adminReads.checkVerification();
    await operation.scope.queries(client, () => client.refetchQueries({ type: "active", predicate: (query) => recover.has(query.queryHash) ||
      query.queryKey[0] !== "session" && query.queryKey[0] !== "admin" && query.state.status === "error" })); check(operation);
  }

  async function retrySession() {
    const operation = start("verification"); if (!operation) return;
    const hadErrorNotice = notice?.error;
    try { await refresh(operation); check(operation); setNotice(null); }
    catch {
      if (operation.scope.live && (eligible(operation) || ownsFailedRead(operation)) && hadErrorNotice) {
        setNotice({ error: true, text: "Could not refresh this session. Check your connection and retry." });
      }
    } finally { operation.scope.finish(); }
  }

  async function recoverContent(operation: AccountOperation, reads: ContentRead[]) {
    check(operation);
    const selected = reads.filter((read) => read.query.state.status !== "success" && readApplicable(read, client.getQueryCache().get(read.query.queryHash)));
    operation.recovery = selected;
    const results = await operation.scope.wait(Promise.allSettled(selected.map((read) => {
      check(operation);
      return operation.scope.queries<unknown>(client, () => {
        const before = read.query.promise;
        // Paused refetch wrappers resolve early. Keep the library's internal fetch rejection observed too.
        const wrapper = client.refetchQueries({ predicate: (query) => query === read.query }, { throwOnError: false, cancelRefetch: false });
        const promise = read.query.promise;
        if (client.getQueryCache().get(read.query.queryHash) !== read.query || !promise || promise === before) return wrapper;
        read.promise = promise;
        // Attach both outcomes synchronously, before any deadline checkpoint can cancel this exact owned request.
        return Promise.all([wrapper, promise]);
      });
    })));
    check(operation);
    const failed = selected.filter((read, index) => results[index].status === "rejected" &&
      !(read.query.state.error instanceof ApiError && [401, 403].includes(read.query.state.error.status)) && readApplicable(read, client.getQueryCache().get(read.query.queryHash)));
    operation.recovery = failed;
    return failed;
  }
  async function retryContent() {
    const retained = recovery.current;
    const operation = start("content"); if (!operation || !retained) return;
    operation.publication = retained.publication;
    operation.verification = { epoch: retained.publication.epoch, generation: retained.publication.generation };
    try {
      const failed = await recoverContent(operation, retained.reads);
      check(operation);
      if (failed.length) {
        recovery.current = { publication: retained.publication, reads: failed };
        setNotice({ error: true, content: true, text: contentFailure });
      } else {
        recovery.current = null;
        intendFocus("username", operation);
        setNotice({ error: false, text: signedOutMessage });
      }
    } catch {
      if (operation.scope.live && eligible(operation)) setNotice({ error: true, content: true, text: contentFailure });
    } finally { operation.scope.finish(); }
  }

  async function signIn(event: FormEvent) {
    event.preventDefault();
    const operation = start("login"); if (!operation) return;
    let accepted = false;
    try {
      check(operation);
      operation.transition = beginAuthTransition("login");
      operation.generation = authTransitionGeneration();
      operation.pendingOwner = adminReads.begin();
      check(operation);
      const response = await operation.scope.wait(fetch("/api/v1/login", { method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ username, password }), signal: operation.scope.controller.signal })); check(operation);
      if (!response.ok) { const error = await operation.scope.wait(apiError(response)); check(operation); throw error; }
      accepted = true;
      await refresh(operation); check(operation);
      adminReads.checkAuthenticatedVerification();
      operation.confirmed = true;
      intendFocus("signout", operation);
      setNotice({ error: false, signedIn: true, text: "Signed in. Your open drafts are still here." });
    } catch (error) {
      if (operation.scope.live && (eligible(operation) || ownsFailedRead(operation))) setNotice({ error: true, text: error instanceof MutationSessionChangedError ? error.message :
        accepted ? "Sign-in was accepted, but your signed-in session could not be confirmed. Retry session to check access." :
        error instanceof ApiError && error.status === 401 ? "Check your username or password and try again." :
        error instanceof ApiError && error.status === 429 ? "Too many sign-in attempts. Wait a moment and try again." :
        error instanceof ApiError && [400, 403, 415].includes(error.status) ? "The server refused the sign-in request. Retry session to check access." :
        error instanceof ApiError && error.status === 421 ? "Sign-in was refused for this connection. Retry session to check access." :
        error instanceof ApiError && error.status >= 500 && error.status <= 599 ? "The server could not confirm sign-in. Retry session to check access." :
        "Sign-in could not be confirmed. Check your connection and try again." });
    } finally { operation.scope.finish(); }
  }

  async function signOut() {
    const operation = start("logout"); if (!operation) return;
    try {
      check(operation);
      operation.transition = beginAuthTransition("logout");
      operation.generation = authTransitionGeneration();
      operation.pendingOwner = adminReads.begin();
      operation.verification = { epoch: adminReads.getSnapshot().epoch, generation: operation.generation };
      check(operation);
      const response = await operation.scope.wait(logoutWithCsrf(operation.transition, operation.scope.controller.signal,
        () => operation.scope.check(), (context) => {
          operation.scope.check();
          if (!mounted.current || latest.current !== operation || operation.generation !== authTransitionGeneration() ||
            !operation.pendingOwner || !operation.verification) throw new CancelledError();
          operation.verification.epoch = adminReads.checkpointLogout(operation.pendingOwner, operation.verification.epoch, context.observations);
          check(operation);
        })); check(operation);
      if (!response.ok) { const error = await operation.scope.wait(apiError(response)); check(operation); throw error; }
      if (response.status !== 204) {
        setNotice({ error: true, text: "Sign-out returned an unexpected response. Retry session to check access." });
        return;
      }
      operation.acknowledged = true;
      const cancelled = client.getQueryCache().findAll({ predicate: (query) => query.queryKey[0] !== "session" && query.state.fetchStatus === "fetching" })
        .map((query) => ({ query, promise: query.promise, updates: query.state.dataUpdateCount }));
      const content = cancelled.filter(({ query }) => query.queryKey[0] !== "admin" && query.isActive());
      await operation.scope.wait(Promise.all(cancelled.map(({ query, promise }) => {
        // Check the exact pair immediately before cancellation, including inactive and Admin reads.
        if (client.getQueryCache().get(query.queryHash) === query && query.promise === promise) return query.cancel({ revert: true });
      }))); check(operation);
      await operation.scope.wait(client.cancelQueries({ queryKey: sessionQuery.queryKey })); check(operation);
      operation.publication = { ...adminReads.publishLogout(operation.pendingOwner, operation.verification.epoch), generation: operation.generation };
      operation.verification = { epoch: operation.publication.epoch, generation: operation.generation };
      check(operation);
      operation.confirmed = true;
      setUsername(""); setPassword("");
      intendFocus("username", operation);
      setNotice({ error: false, text: signedOutMessage });
      const failed = await recoverContent(operation, content);
      check(operation);
      if (failed.length) setNotice({ error: true, content: true, text: contentFailure });
    } catch (error) {
      if (operation.scope.live && eligible(operation)) setNotice({ error: true, content: published(operation), text: published(operation) ? contentFailure :
        operation.acknowledged ? acceptedLogout : error instanceof MutationSessionChangedError ? error.message :
        error instanceof ApiError ? error.status === 421 ? "Sign-out was refused for this connection. Retry session to check access." :
        error.status === 429 ? "Too many sign-out attempts. Wait a moment, then retry session to check access." :
        error.status >= 500 ? "The server could not confirm sign-out. Try again later or retry session to check access." :
        "The server refused sign-out. Retry session to check access." :
        "Sign-out could not be confirmed. Check your connection and try again." });
    } finally { operation.scope.finish(); }
  }

  async function createAccount(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!event.currentTarget.checkValidity()) return;
    const operation = start("setup"); if (!operation) return;
    let accepted = false;
    try {
      check(operation);
      operation.transition = beginAuthTransition("login");
      operation.generation = authTransitionGeneration();
      operation.pendingOwner = adminReads.begin();
      check(operation);
      const response = await operation.scope.wait(fetch("/api/v1/setup/consume", { method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ token: setupToken, username, password: setupPassword }), signal: operation.scope.controller.signal })); check(operation);
      if (!response.ok) { const error = await operation.scope.wait(apiError(response)); check(operation); throw error; }
      if (response.status !== 201) throw new Error("Unexpected account setup response");
      accepted = true;
      await refresh(operation); check(operation);
      adminReads.checkAuthenticatedVerification();
      operation.confirmed = true;
      intendFocus("signout", operation);
      setNotice({ error: false, signedIn: true, text: "Account created. You are signed in. Your open drafts are still here." });
    } catch (error) {
      if (operation.scope.live && (eligible(operation) || ownsFailedRead(operation))) setNotice({ error: true, text: error instanceof MutationSessionChangedError ? error.message :
        accepted ? "Account setup was accepted, but your signed-in session could not be confirmed. Retry session to check access." :
        error instanceof ApiError && error.status === 400 ? "Setup was refused. Check the token and account details with your administrator." :
        error instanceof ApiError && error.status === 409 ? "That username is already in use. Choose another username." :
        error instanceof ApiError && [401, 403, 415].includes(error.status) ? "The server refused account setup. Retry session to check access." :
        error instanceof ApiError && error.status === 421 ? "Account setup was refused for this connection. Retry session to check access." :
        error instanceof ApiError && error.status === 429 ? "Too many setup attempts. Wait a moment and try again." :
        "Account setup could not be confirmed. It may have completed. Retry session to check access." });
    } finally { operation.scope.finish(); }
  }

  const feedback = <>
    <p role="status" className="mt-3 text-sm text-muted">{notice && !notice.error ? notice.text : ""}</p>
    {notice?.error && <p role="alert" className="mt-3 text-sm text-muted">{notice.text}
      {notice.content ? <button type="button" className="pb-discussion-action ml-2" aria-disabled={contentPending || undefined} disabled={pending || session.isFetching || verifying ||
        !recovery.current || !ownsPublication(recovery.current.publication, sessionSnapshot(), true)} onClick={() => void retryContent()}>Retry content</button> :
        <button type="button" className="pb-discussion-action ml-2" disabled={pending || session.isFetching || verifying}
          onClick={() => void retrySession()}>Retry session</button>}
      {notice.content && contentPending && <span> Refreshing content…</span>}
    </p>}
  </>;

  if (!session.data) {
    const retiredUncached = uncertain && session.isPending && session.fetchStatus === "idle";
    if (session.error instanceof ApiError && session.error.status === 404 || !notice?.error && !verifying && !session.isError && !retiredUncached) return null;
    return <section className="border-b border-edge bg-surface px-6 py-3 text-sm text-muted" aria-label="Account">
      {notice?.error ? feedback : <><p role="alert">Could not check sign-in. Your open drafts are still here.</p>
        <button type="button" className="pb-discussion-action" disabled={verifying || session.isFetching} onClick={() => void retrySession()}>Retry session</button></>}
    </section>;
  }
  const sessionWarning = (session.isRefetchError || uncertain && !pending) && !verifying && !notice?.error && <p role="alert" className="mb-3 text-sm text-muted">Your cached session could not be verified. Your open drafts are still here.
    <button type="button" className="pb-discussion-action ml-2" disabled={pending || session.isFetching || verifying}
      onClick={() => void retrySession()}>Retry session</button>
  </p>;
  if (session.data.auth_mode === "off") return null;
  if (session.data.auth_mode === "proxy") {
    if (session.data.authenticated && !sessionWarning && !verifying && !notice) return null;
    return <section className="border-b border-edge px-6 py-3 text-sm text-muted" aria-label="Account">
      {sessionWarning}
      {(!session.data.authenticated || verifying) && <>This server uses external authentication. Use the sign-in method provided by your server administrator, then retry access.
        {!sessionWarning && !notice?.error && <button type="button" className="pb-discussion-action ml-2" disabled={pending || session.isFetching || verifying}
          onClick={() => void retrySession()}>Retry session</button>}
      </>}
      {feedback}
    </section>;
  }
  if (session.data.auth_mode !== "builtin") return null;
  return <section ref={account} className="border-b border-edge bg-surface px-6 py-4" aria-label="Account">
    {sessionWarning}
    {session.data.authenticated ? <div className="flex flex-wrap items-center gap-3 text-sm">
      {!uncertain && <span className="text-muted">Signed in.</span>}
      <button ref={signOutButton} type="button" className="pb-discussion-action" disabled={pending} onClick={() => void signOut()}>{pending && busy.current?.kind === "logout" ? "Signing out…" : "Sign out"}</button>
      <span className="text-muted">Signing out keeps loaded content and drafts visible on this device. Close this tab or window on a shared device.</span>
    </div> : setupOpen ? <>
      <p className="mb-3 text-sm text-muted">Set up an account with a setup token from your server administrator. Your open drafts stay here.</p>
      <form aria-label="Set up an account" className="flex flex-wrap items-end gap-3" onSubmit={(event) => void createAccount(event)}>
        <label className="min-w-0 text-sm text-muted">Setup token<input ref={setupInput} name="token" type="password" autoComplete="off" required value={setupToken} disabled={pending}
          onChange={(event) => setSetupToken(event.target.value)} className="block max-w-full rounded border border-edge bg-field px-3 py-2 text-ink" /></label>
        <label className="min-w-0 text-sm text-muted">Username<input name="username" autoComplete="username" required value={username} disabled={pending}
          onChange={(event) => setUsername(event.target.value)} className="block max-w-full rounded border border-edge bg-field px-3 py-2 text-ink" /></label>
        <label className="min-w-0 text-sm text-muted">Password<input name="password" type="password" autoComplete="new-password" required value={setupPassword} disabled={pending}
          onChange={(event) => setSetupPassword(event.target.value)} className="block max-w-full rounded border border-edge bg-field px-3 py-2 text-ink" /></label>
        <button type="submit" disabled={pending} className="rounded border border-primary-edge bg-primary px-3 py-2 text-sm text-primary-ink">{pending ? "Creating account…" : "Create account"}</button>
        <button type="button" disabled={pending} className="pb-discussion-action" onClick={() => {
          intendFocus("trigger");
          setSetupOpen(false); setSetupToken(""); setSetupPassword(""); setNotice(null);
        }}>Cancel</button>
      </form>
    </> : <>
      <p className="mb-3 text-sm text-muted">Sign in to this server. Your open drafts stay here.</p>
      <form aria-label="Sign in" className="flex flex-wrap items-end gap-3" onSubmit={(event) => void signIn(event)}>
        <label className="min-w-0 text-sm text-muted">Username<input ref={usernameInput} name="username" autoComplete="username" required value={username} disabled={pending}
          onChange={(event) => setUsername(event.target.value)} className="block max-w-full rounded border border-edge bg-field px-3 py-2 text-ink" /></label>
        <label className="min-w-0 text-sm text-muted">Password<input name="password" type="password" autoComplete="current-password" required value={password} disabled={pending}
          onChange={(event) => setPassword(event.target.value)} className="block max-w-full rounded border border-edge bg-field px-3 py-2 text-ink" /></label>
        <button type="submit" disabled={pending} className="rounded border border-primary-edge bg-primary px-3 py-2 text-sm text-primary-ink">{pending && busy.current?.kind === "login" ? "Signing in…" : "Sign in"}</button>
      </form>
      <button ref={setupTrigger} type="button" disabled={pending} className="pb-discussion-action mt-3" onClick={() => {
        intendFocus("setup");
        setPassword(""); setNotice(null); setSetupOpen(true);
      }}>Set up an account</button>
    </>}
    {feedback}
  </section>;
}
