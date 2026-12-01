import type { QueryClient } from "@tanstack/react-query";

/** One Account invocation owns one total budget, including body parsing and recovery. */
export class AuthOperation {
  readonly controller = new AbortController();
  private active = true;
  private deadline = performance.now() + 30_000;
  private timer: ReturnType<typeof setTimeout>;
  private cleanups = new Set<() => void>();

  constructor(private ended: (reason?: "timeout" | "unmount") => void) {
    this.timer = setTimeout(() => this.cancel("timeout"), 30_000);
  }

  check() {
    if (this.active && performance.now() >= this.deadline) this.cancel("timeout");
    if (!this.active) throw new DOMException("Account operation ended", "AbortError");
  }

  get live() {
    if (this.active && performance.now() >= this.deadline) this.cancel("timeout");
    return this.active;
  }

  async wait<T>(promise: Promise<T>): Promise<T> {
    // Attach both outcomes even when the deadline was reached before this wait.
    const observed = promise.then((value) => { this.check(); return value; });
    let abort!: () => void;
    const cancelled = new Promise<never>((_resolve, reject) => {
      abort = () => reject(new DOMException("Account operation ended", "AbortError"));
      this.controller.signal.addEventListener("abort", abort, { once: true });
      if (this.controller.signal.aborted) abort();
    });
    const result = Promise.race([observed, cancelled]);
    void result.catch(() => {});
    try { this.check(); const value = await result; this.check(); return value; }
    finally { this.controller.signal.removeEventListener("abort", abort); }
  }

  queries<T>(client: QueryClient, start: () => Promise<T>): Promise<T> {
    this.check();
    const before = new Map(client.getQueryCache().getAll().map((query) => [query, query.promise]));
    const result = start();
    for (const query of client.getQueryCache().getAll()) {
      const promise = query.promise;
      if (promise && promise !== before.get(query)) {
        this.cleanups.add(() => {
          // Query keys can be reused by a newer owner. Check the exact pair without yielding.
          if (query.promise === promise) void query.cancel({ revert: true }).catch(() => {});
        });
      }
    }
    return this.wait(result);
  }

  cancel(reason: "timeout" | "unmount") {
    if (!this.active) return;
    this.active = false;
    clearTimeout(this.timer);
    this.controller.abort();
    for (const cleanup of this.cleanups) cleanup();
    this.cleanups.clear();
    this.ended(reason);
  }

  finish() {
    if (!this.active) return;
    // A delayed timer callback must not allow a completed promise to beat its deadline.
    if (performance.now() >= this.deadline) { this.cancel("timeout"); return; }
    this.active = false;
    clearTimeout(this.timer);
    this.cleanups.clear();
    this.ended();
  }
}
