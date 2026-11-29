import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ApiError } from "../api/client";

/** A cached view protects drafts, but never represents a failed read as current access or fresh content. */
export function RetainedReadNotice({ error, subject, fetching, retry }: {
  error: unknown; subject: "page" | "page content" | "page lookup" | "folder listing" | "review"; fetching: boolean; retry: () => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const ownsFocus = useRef(false);
  const wasFailed = useRef(false);
  const [recovered, setRecovered] = useState(false);
  useEffect(() => {
    const moved = (event: FocusEvent) => { if (event.target !== button.current) ownsFocus.current = false; };
    document.addEventListener("focusin", moved);
    return () => document.removeEventListener("focusin", moved);
  }, []);
  useLayoutEffect(() => {
    if (error) setRecovered(false);
    else if (wasFailed.current) {
      setRecovered(true);
      if (ownsFocus.current && (!document.activeElement || document.activeElement === document.body)) {
        const target = host.current?.closest("[data-pb-main]")?.querySelector<HTMLElement>("[data-pb-page-article], [data-pb-folder], [data-pb-review-detail], .cm-content");
        if (target) { if (!target.hasAttribute("tabindex")) target.tabIndex = -1; target.focus({ preventScroll: true }); }
      }
      ownsFocus.current = false;
    }
    wasFailed.current = !!error;
  }, [error]);
  const reason = error instanceof ApiError && error.status === 403 ? `Access to this ${subject} was denied.` :
    error instanceof ApiError && error.status === 401 ? `Sign in to refresh this ${subject}.` :
    error instanceof ApiError && error.status === 429 ? "The server is limiting requests. Wait a moment before retrying." :
    `Could not refresh this ${subject}.`;
  return <div ref={host}>
    {error ? <p role="alert" className="mb-4 text-sm text-muted" data-pb-cached-read>
      {reason} {subject === "page lookup" ? "Showing the previously resolved folder." : "Showing an earlier copy, which may be out of date."} Your open drafts are still here.
      <button ref={button} type="button" className="pb-discussion-action ml-2" disabled={fetching}
        onFocus={() => { ownsFocus.current = true; }} onClick={retry}>Retry {subject}</button>
    </p> : recovered ? <span role="status" className="sr-only">{`${subject[0].toUpperCase()}${subject.slice(1)} refreshed.`}</span> : null}
  </div>;
}
