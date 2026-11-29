import { describe, expect, it, vi } from "vitest";
import type { Query } from "@tanstack/react-query";
import { contentRetryBlocked, failedReadCurrent, ownsPublication, ownsVerification, readApplicable, type AnonymousPublication, type ContentRead, type SessionSnapshot } from "../components/authOwnership";

// Each row changes exactly one input from its baseline and must flip the result.
const anonymous = { authenticated: false, auth_mode: "builtin", username: null, csrf_token: null };
const publication: AnonymousPublication = { epoch: 3, generation: 5, data: anonymous, updates: 2 };
const snapshot: SessionSnapshot = { epoch: 3, uncertain: false, generation: 5, data: anonymous, updates: 2, status: "success", fetchStatus: "idle" };

describe("ownsPublication", () => {
  it("owns the exact anonymous builtin publication, settled or not", () => {
    expect(ownsPublication(publication, snapshot)).toBe(true);
    expect(ownsPublication(publication, snapshot, true)).toBe(true);
  });

  it.each<[string, Partial<SessionSnapshot>]>([
    ["a newer admin-read epoch", { epoch: 4 }],
    ["a newer auth transition generation", { generation: 6 }],
    ["structurally equal but distinct session data", { data: { ...anonymous } }],
    ["a later session data update", { updates: 3 }],
    ["a failed session query", { status: "error" }],
    ["a fetching session query", { fetchStatus: "fetching" }],
  ])("refuses %s", (_name, change) => {
    expect(ownsPublication(publication, { ...snapshot, ...change })).toBe(false);
  });

  it("refuses an absent session query state", () => {
    expect(ownsPublication(publication, { ...snapshot, updates: undefined, status: undefined, fetchStatus: undefined })).toBe(false);
  });

  // Session evidence derives from the published data, so the data and the publication change together.
  it.each<[string, unknown]>([
    ["authenticated evidence", { authenticated: true, auth_mode: "builtin", username: "u", csrf_token: "t" }],
    ["proxy evidence", { authenticated: false, auth_mode: "proxy", username: null, csrf_token: null }],
    ["malformed evidence", { authenticated: false }],
  ])("refuses %s even when the publication recorded the same data", (_name, data) => {
    expect(ownsPublication({ ...publication, data }, { ...snapshot, data })).toBe(false);
  });

  it("settled ownership refuses an uncertain lifetime", () => {
    expect(ownsPublication(publication, { ...snapshot, uncertain: false }, true)).toBe(true);
    expect(ownsPublication(publication, { ...snapshot, uncertain: true }, true)).toBe(false);
  });

  it("unsettled ownership ignores an uncertain lifetime", () => {
    const uncertain = { ...snapshot, uncertain: true };
    expect(ownsPublication(publication, uncertain, true)).toBe(false);
    expect(ownsPublication(publication, uncertain, false)).toBe(true);
    expect(ownsPublication(publication, uncertain)).toBe(true);
  });
});

describe("ownsVerification", () => {
  const operation = { generation: 5, kind: "logout", publication, verification: { epoch: 3, generation: 5 } };

  it("owns a current operation with an owned publication and current verification", () => {
    expect(ownsVerification(operation, snapshot)).toBe(true);
  });

  it.each<[string, Partial<typeof operation>]>([
    ["a stale operation generation", { generation: 4 }],
    ["a publication it no longer owns", { publication: { ...publication, epoch: 2 } }],
    ["a stale verification epoch", { verification: { epoch: 2, generation: 5 } }],
    ["a stale verification generation", { verification: { epoch: 3, generation: 4 } }],
  ])("refuses %s", (_name, change) => {
    expect(ownsVerification({ ...operation, ...change }, snapshot)).toBe(false);
  });

  it("only a content operation needs its publication settled", () => {
    const uncertain = { ...snapshot, uncertain: true };
    expect(ownsVerification(operation, uncertain)).toBe(true);
    expect(ownsVerification({ ...operation, kind: "content" }, uncertain)).toBe(false);
  });

  it("an operation without a publication skips publication ownership", () => {
    const foreign = { ...operation, publication: { ...publication, epoch: 2 } };
    expect(ownsVerification(foreign, snapshot)).toBe(false);
    expect(ownsVerification({ ...foreign, publication: undefined }, snapshot)).toBe(true);
  });

  it("an operation without a verification skips verification currency", () => {
    const stale = { ...operation, verification: { epoch: 2, generation: 5 } };
    expect(ownsVerification(stale, snapshot)).toBe(false);
    expect(ownsVerification({ ...stale, verification: undefined }, snapshot)).toBe(true);
  });
});

type QueryFake = { promise?: Promise<unknown>; dataUpdateCount?: number; fetchStatus?: "fetching" | "paused" | "idle"; active?: boolean };
function query({ promise, dataUpdateCount = 2, fetchStatus = "idle", active = true }: QueryFake = {}) {
  return { promise, state: { dataUpdateCount, fetchStatus }, isActive: () => active } as unknown as Query;
}

describe("failedReadCurrent", () => {
  const owned = Promise.resolve("owned");
  const foreign = Promise.resolve("foreign");

  it("the read's own promise identifies it regardless of the failure counter", () => {
    expect(failedReadCurrent({ query: query({ promise: owned }), promise: owned }, 2)).toBe(true);
    expect(failedReadCurrent({ query: query({ promise: owned }), promise: owned }, 1)).toBe(true);
  });

  it("a cleared promise is current at the failure's data update count", () => {
    expect(failedReadCurrent({ query: query({ promise: undefined }), promise: owned }, 2)).toBe(true);
  });

  it.each<[string, Parameters<typeof failedReadCurrent>]>([
    ["a foreign promise where the cleared one was", [{ query: query({ promise: foreign }), promise: owned }, 2]],
    ["a later data update count", [{ query: query({ promise: undefined, dataUpdateCount: 3 }), promise: owned }, 2]],
    ["no recorded failure count", [{ query: query({ promise: undefined }), promise: owned }, undefined]],
    ["a read that never captured a promise", [{ query: query({ promise: undefined }), promise: undefined }, 2]],
    ["a missing read", [undefined, 2]],
  ])("refuses %s", (_name, args) => {
    expect(failedReadCurrent(...args)).toBe(false);
  });
});

describe("readApplicable", () => {
  const owned = Promise.resolve("owned");
  const foreign = Promise.resolve("foreign");
  function read(fake: QueryFake = { promise: owned }): ContentRead {
    return { query: query(fake), promise: owned, updates: 2 };
  }

  it("applies to the cached, active, idle read at its update count with its own promise", () => {
    const current = read();
    expect(readApplicable(current, current.query)).toBe(true);
  });

  it("applies when the library cleared the settled promise", () => {
    const current = read({ promise: undefined });
    expect(readApplicable(current, current.query)).toBe(true);
  });

  it("refuses a query the cache no longer holds", () => {
    const current = read();
    expect(readApplicable(current, query({ promise: owned }))).toBe(false);
    expect(readApplicable(current, undefined)).toBe(false);
  });

  it.each<[string, QueryFake]>([
    ["an inactive query", { promise: owned, active: false }],
    ["a fetching query", { promise: owned, fetchStatus: "fetching" }],
    ["a later data update", { promise: owned, dataUpdateCount: 3 }],
    ["a foreign promise", { promise: foreign }],
  ])("refuses %s", (_name, fake) => {
    const current = read(fake);
    expect(readApplicable(current, current.query)).toBe(false);
  });
});

describe("contentRetryBlocked", () => {
  const idle = { verifying: false, fetching: false, contentPending: false };
  const thunks = (content = false, verification = false, owned = true) =>
    [vi.fn(() => content), vi.fn(() => verification), vi.fn(() => owned)] as const;

  it("allows a retry only when every gate is clear and recovery is owned", () => {
    expect(contentRetryBlocked(idle, ...thunks())).toBe(false);
  });

  it.each<[string, Partial<typeof idle>]>([
    ["verifying", { verifying: true }],
    ["fetching the session", { fetching: true }],
    ["a content retry already pending", { contentPending: true }],
  ])("blocks while %s", (_name, change) => {
    expect(contentRetryBlocked({ ...idle, ...change }, ...thunks())).toBe(true);
  });

  it.each<[string, Parameters<typeof thunks>]>([
    ["a live content operation", [true, false, true]],
    ["a live verification", [false, true, true]],
    ["unowned recovery", [false, false, false]],
  ])("blocks for %s", (_name, args) => {
    expect(contentRetryBlocked(idle, ...thunks(...args))).toBe(true);
  });

  it("calls no thunk while verifying", () => {
    const [content, verification, owned] = thunks();
    expect(contentRetryBlocked({ ...idle, verifying: true }, content, verification, owned)).toBe(true);
    expect(content).not.toHaveBeenCalled();
    expect(verification).not.toHaveBeenCalled();
    expect(owned).not.toHaveBeenCalled();
  });

  it("a live content operation skips the verification and recovery thunks", () => {
    const [content, verification, owned] = thunks(true);
    expect(contentRetryBlocked(idle, content, verification, owned)).toBe(true);
    expect(content).toHaveBeenCalledTimes(1);
    expect(verification).not.toHaveBeenCalled();
    expect(owned).not.toHaveBeenCalled();
  });
});
