import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import * as admin from "../api/admin";
import { ApiError } from "../api/client";
import { useAdminReadLifetime } from "../api/adminReadLifetime";
import { clearCsrfToken, MutationSessionChangedError } from "../api/csrf";
import { sessionQuery } from "../api/queries";

/**
 * A4b minimal admin UI (WI-11): API-token list/mint/revoke + audit read + role grants + (builtin-only) user list.
 * The auth mode and cancellable reads share the session query lifecycle. Mutations carry the `X-CSRF-Token` via the
 * SHARED csrf helper (admin.ts → csrf.ts) — the same mechanism the page editor uses; the component no longer threads
 * the token by hand. The server stays authoritative — the UI only HIDES what the API would 403/404 anyway (the user
 * panel is hidden when `auth_mode !== "builtin"`; read 403s render per-panel feedback, while mutation
 * 403s set the shared no-access notice).
 */
export function Admin() {
  const session = useQuery(sessionQuery);
  const { epoch: sessionEpoch } = useAdminReadLifetime();
  const [forbidden, setForbidden] = useState(false);

  useEffect(() => {
    // Drop any prior mutation token; the shared CSRF helper reads the current session on demand.
    clearCsrfToken();
  }, []);
  useEffect(() => setForbidden(false), [sessionEpoch]);

  if (!session.data && session.isError) return <p data-pb-admin-error>Could not load the session.</p>;
  if (!session.data) return <p data-pb-admin-loading>Loading…</p>;

  return (
    <section className="pb-admin flex flex-col gap-8" data-pb-admin>
      <h1 className="text-2xl font-semibold text-ink">Administration</h1>
      {forbidden && (
        <p className="rounded-md border border-edge bg-surface px-4 py-3 text-muted" data-pb-admin-no-access>
          You don't have access to this area.
        </p>
      )}
      <TokenPanel onForbidden={() => setForbidden(true)} onAuthorized={() => setForbidden(false)} />
      <RolePanel onForbidden={() => setForbidden(true)} onAuthorized={() => setForbidden(false)} />
      <AuditPanel />
      {session.data.auth_mode === "builtin" && <UserPanel />}
    </section>
  );
}

/** Routes a thrown error: a 403 flips the no-access state; anything else is surfaced inline. */
function handle(error: unknown, attempt: MutationAttempt, onForbidden: () => void, setError: (m: string) => void) {
  // A local refusal may cross only the retirements its own observations caused, for the latest mounted attempt.
  if (!(error instanceof MutationSessionChangedError ? attempt.mayReport(error) : attempt.mayPublish())) return;
  if (error instanceof ApiError && error.status === 403) onForbidden();
  else setError(error instanceof ApiError || error instanceof MutationSessionChangedError ? error.message : "Request failed.");
}

function useAdminRead<T>(name: string, read: (signal: AbortSignal) => Promise<T>) {
  const { lifetime, epoch, ready } = useAdminReadLifetime();
  const query = useQuery({ queryKey: ["admin", epoch, name], enabled: ready, retry: false,
    queryFn: async ({ signal }) => {
      lifetime.check(epoch);
      const result = await read(signal);
      lifetime.check(epoch);
      return result;
    } });
  return { ...query, data: ready && !query.isError ? query.data : undefined,
    error: ready ? query.error : null, waiting: !ready || query.isPending };
}
interface MutationAttempt {
  epoch: number;
  admit: admin.AdminAdmission;
  mayReport: (error: MutationSessionChangedError) => boolean;
  mayPublish: () => boolean;
}
function useAdminResultGuard() {
  const { lifetime, epoch, ready } = useAdminReadLifetime();
  const current = useRef({ mounted: false, attempt: null as { epoch: number } | null });
  const lease = useRef<{ epoch: number } | null>(null);
  const [pending, setPending] = useState<typeof lease.current>(null);
  const [staleRefusal, setStaleRefusal] = useState<{ epoch: number; message: string } | null>(null);
  useLayoutEffect(() => {
    current.current.mounted = true;
    return () => { current.current.mounted = false; current.current.attempt = null; lease.current = null; };
  }, []);
  const capture = (): MutationAttempt => {
    const accepted = lifetime.getSnapshot();
    const attempt = { epoch: accepted.epoch };
    current.current.attempt = attempt;
    const isLatest = () => current.current.mounted && current.current.attempt === attempt;
    const isCurrent = () => isLatest() && lifetime.getSnapshot().epoch === accepted.epoch;
    const mayPublish = () => accepted.ready && isCurrent() && lifetime.getSnapshot().ready;
    return { epoch: accepted.epoch, mayReport: (error) => isLatest() && lifetime.canReportRefusal(accepted.epoch, error.observations),
      admit: (observations) => { if (!mayPublish()) throw new MutationSessionChangedError(undefined, observations); }, mayPublish };
  };
  const acquire = () => {
    if (!current.current.mounted) return null;
    const live = lifetime.getSnapshot();
    // Acquisition belongs to the invoking render; each panel owns its synchronous lease through refetch.
    if (epoch !== live.epoch) {
      if (current.current.attempt?.epoch !== live.epoch) setStaleRefusal({ epoch: live.epoch, message: new MutationSessionChangedError().message });
      return null;
    }
    if (lease.current?.epoch === live.epoch) return null;
    if (!live.ready) {
      setStaleRefusal({ epoch: live.epoch, message: new MutationSessionChangedError().message });
      return null;
    }
    const owned = { epoch: live.epoch };
    lease.current = owned;
    setStaleRefusal(null); setPending(owned);
    return { owned, attempt: capture() };
  };
  const release = (owned: NonNullable<typeof lease.current>) => {
    if (lease.current !== owned) return;
    lease.current = null;
    if (current.current.mounted) setPending(null);
  };
  return { epoch, ready, acquire, release,
    busy: pending?.epoch === epoch && epoch === lifetime.getSnapshot().epoch,
    staleRefusal: staleRefusal?.epoch === epoch ? staleRefusal.message : null };
}
interface MutationPanelProps {
  onForbidden: () => void;
  onAuthorized: () => void;
}
function AdminReadError({ error, waiting }: { error: unknown; waiting: boolean }) {
  const { anonymous } = useAdminReadLifetime();
  const session = useQuery(sessionQuery);
  if (anonymous) return <p className="text-muted" data-pb-admin-sign-in>{session.data?.auth_mode === "proxy" ?
    "Use your server's external sign-in method to view administration." : "Sign in to view administration."}</p>;
  if (waiting) return <p className="text-muted" data-pb-admin-read-loading>Waiting for current sign-in and administration data.</p>;
  if (!error) return null;
  return error instanceof ApiError && error.status === 403 ?
    <p className="text-muted" data-pb-admin-no-access>You don't have access to this area.</p> :
    <p className="text-broken">{error instanceof ApiError ? error.message : "Request failed."}</p>;
}

function TokenPanel({ onForbidden, onAuthorized }: MutationPanelProps) {
  const { epoch, ready, acquire, release, busy, staleRefusal } = useAdminResultGuard();
  const query = useAdminRead("tokens", admin.listTokens);
  const tokens = query.data?.tokens ?? [];
  const [minted, setMinted] = useState<{ epoch: number; plaintext: string } | null>(null);
  const [label, setLabel] = useState("");
  const [mode, setMode] = useState("read-only");
  const [error, setError] = useState<string | null>(null);
  const refresh = () => query.refetch({ throwOnError: true });
  useEffect(() => { setError(null); setMinted(null); }, [epoch, ready]);

  const mint = async () => {
    const action = acquire();
    if (!action) return;
    const currentSession = action.attempt;
    const submittedLabel = label;
    const submittedMode = mode;
    try {
      const created = await admin.mintToken(submittedLabel, submittedMode, currentSession.admit);
      if (!currentSession.mayPublish()) return;
      onAuthorized(); setError(null);
      setMinted({ epoch: currentSession.epoch, plaintext: created.plaintext }); // shown ONCE
      setLabel((current) => current === submittedLabel ? "" : current);
      await refresh();
    } catch (e) {
      handle(e, currentSession, onForbidden, setError);
    } finally {
      release(action.owned);
    }
  };

  const revoke = async (id: string) => {
    const action = acquire();
    if (!action) return;
    const currentSession = action.attempt;
    try {
      await admin.revokeToken(id, currentSession.admit);
      if (!currentSession.mayPublish()) return;
      onAuthorized(); setError(null);
      await refresh();
    } catch (e) {
      handle(e, currentSession, onForbidden, setError);
    } finally {
      release(action.owned);
    }
  };

  return (
    <div className="pb-admin-tokens flex flex-col gap-3" data-pb-admin-tokens>
      <h2 className="text-lg font-medium text-ink">API tokens</h2>
      <AdminReadError error={query.error} waiting={query.waiting} />
      {(error || staleRefusal) && <p role="alert" className="text-broken">{error ?? staleRefusal}</p>}
      {minted && ready && minted.epoch === epoch && (
        <p className="rounded-md border border-edge bg-surface px-3 py-2 font-mono text-sm text-ink" data-pb-minted-token>
          Copy this now; it is shown once: {minted.plaintext}
        </p>
      )}
      <div className="flex items-center gap-2">
        <input
          className="rounded-md border border-edge bg-surface px-2 py-1 text-sm"
          placeholder="label"
          value={label}
          onChange={(e) => setLabel(e.target.value)}
          data-pb-token-label
        />
        <select className="rounded-md border border-edge bg-surface px-2 py-1 text-sm" value={mode} onChange={(e) => setMode(e.target.value)} data-pb-token-mode>
          <option value="read-only">read-only</option>
          <option value="propose">propose</option>
          <option value="commit">commit</option>
        </select>
        <button type="button" className="rounded-md border border-edge px-3 py-1 text-sm text-ink" disabled={busy} onClick={mint} data-pb-mint-token>
          Mint
        </button>
      </div>
      <ul className="flex flex-col gap-1" data-pb-token-list>
        {tokens.map((t) => (
          <li key={t.id} className="flex items-center justify-between text-sm" data-pb-token-row>
            <span className="font-mono text-muted">
              {t.id} · {t.label} · {t.mode}
              {t.revoked_at ? " · revoked" : ""}
            </span>
            {!t.revoked_at && (
              <button type="button" className="text-broken" disabled={busy} onClick={() => revoke(t.id)} data-pb-revoke-token={t.id}>
                Revoke
              </button>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

function RolePanel({ onForbidden, onAuthorized }: MutationPanelProps) {
  const { epoch, ready, acquire, release, busy, staleRefusal } = useAdminResultGuard();
  const query = useAdminRead("roles", admin.listRoles);
  const roles = query.data?.roles ?? [];
  const [issuer, setIssuer] = useState("proxy");
  const [externalId, setExternalId] = useState("");
  const [role, setRole] = useState("viewer");
  const [error, setError] = useState<string | null>(null);

  const refresh = () => query.refetch({ throwOnError: true });
  useEffect(() => setError(null), [epoch, ready]);

  const grant = async () => {
    const action = acquire();
    if (!action) return;
    const currentSession = action.attempt;
    const submittedSubject = externalId;
    try {
      await admin.grantRole(issuer, submittedSubject, role, currentSession.admit);
      if (!currentSession.mayPublish()) return;
      onAuthorized(); setError(null);
      setExternalId((current) => current === submittedSubject ? "" : current);
      await refresh();
    } catch (e) {
      handle(e, currentSession, onForbidden, setError);
    } finally {
      release(action.owned);
    }
  };

  return (
    <div className="pb-admin-roles flex flex-col gap-3" data-pb-admin-roles>
      <h2 className="text-lg font-medium text-ink">Roles</h2>
      <AdminReadError error={query.error} waiting={query.waiting} />
      {(error || staleRefusal) && <p role="alert" className="text-broken">{error ?? staleRefusal}</p>}
      <div className="flex items-center gap-2">
        <input className="w-24 rounded-md border border-edge bg-surface px-2 py-1 text-sm" placeholder="issuer" value={issuer} onChange={(e) => setIssuer(e.target.value)} data-pb-role-issuer />
        <input className="rounded-md border border-edge bg-surface px-2 py-1 text-sm" placeholder="subject" value={externalId} onChange={(e) => setExternalId(e.target.value)} data-pb-role-subject />
        <select className="rounded-md border border-edge bg-surface px-2 py-1 text-sm" value={role} onChange={(e) => setRole(e.target.value)} data-pb-role-value>
          <option value="viewer">viewer</option>
          <option value="editor">editor</option>
          <option value="admin">admin</option>
        </select>
        <button type="button" className="rounded-md border border-edge px-3 py-1 text-sm text-ink" disabled={busy} onClick={grant} data-pb-grant-role>
          Grant
        </button>
      </div>
      <ul className="flex flex-col gap-1" data-pb-role-list>
        {roles.map((r) => (
          <li key={`${r.issuer}/${r.external_id}`} className="font-mono text-sm text-muted" data-pb-role-row>
            {r.issuer}/{r.external_id} · {r.role}
          </li>
        ))}
      </ul>
    </div>
  );
}

function AuditPanel() {
  const query = useAdminRead("audit", (signal) => admin.listAudit(50, signal));
  const entries = query.data?.entries ?? [];

  return (
    <div className="pb-admin-audit flex flex-col gap-3" data-pb-admin-audit>
      <h2 className="text-lg font-medium text-ink">Audit log</h2>
      <AdminReadError error={query.error} waiting={query.waiting} />
      <ul className="flex flex-col gap-1" data-pb-audit-list>
        {entries.map((a) => (
          <li key={a.id} className="font-mono text-sm text-muted" data-pb-audit-row>
            {a.ts} · {a.principal_kind} · {a.action} · {a.resource} · {a.decision}
          </li>
        ))}
      </ul>
    </div>
  );
}

function UserPanel() {
  const query = useAdminRead("users", admin.listUsers);
  const users = query.data?.users ?? [];

  return (
    <div className="pb-admin-users flex flex-col gap-3" data-pb-admin-users>
      <h2 className="text-lg font-medium text-ink">Users</h2>
      <AdminReadError error={query.error} waiting={query.waiting} />
      <ul className="flex flex-col gap-1" data-pb-user-list>
        {users.map((u) => (
          <li key={u.id} className="font-mono text-sm text-muted" data-pb-user-row>
            {u.username}
            {u.disabled ? " · disabled" : ""}
          </li>
        ))}
      </ul>
    </div>
  );
}
