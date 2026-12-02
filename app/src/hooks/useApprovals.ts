import { useCallback, useEffect, useReducer, useRef } from "react";
import { windowShown } from "@/hooks/useListRefresh";
import { accountApi, type ApprovalRequest } from "@/lib/accountApi";
import { subscribe } from "@/lib/subscribe";

/** How often a visible window asks whether a new Mac is waiting to be approved. */
export const APPROVALS_EVERY_MS = 5_000;

/** How many wrong typings a request allows; the one that counts the last ends it. */
export const MAX_TRIES = 5;

/** The request the dialog is open for: its last known copy, and whether the service stopped listing it. */
export interface OpenRequest {
  request: ApprovalRequest;
  gone: boolean;
}

interface State {
  requests: ApprovalRequest[];
  /** The request the dialog is open for; it stays the same until the dialog is closed, whatever the list says. */
  open: OpenRequest | null;
  /** Requests put off, with how many failed tries they had then: one comes back when that number rises. */
  putOff: Record<string, number>;
}

type Action = { type: "list"; requests: ApprovalRequest[] } | { type: "close" } | { type: "reset" };

/** The request a dialog may open for: waiting for words, and not put off since its last failed try; one that is answered or has failed opens nothing. */
function nextToOpen(requests: ApprovalRequest[], putOff: Record<string, number>): OpenRequest | null {
  const request = requests.find(
    (candidate) =>
      candidate.state === "waiting" &&
      (putOff[candidate.id] === undefined || candidate.failedTries > putOff[candidate.id]),
  );
  return request ? { request, gone: false } : null;
}

/** Moves the state on: a new list refreshes the open request or opens the first fitting one, and closing opens the next. */
function reduce(state: State, action: Action): State {
  if (action.type === "reset") return { requests: [], open: null, putOff: {} };
  if (action.type === "list") {
    if (!state.open) return { ...state, requests: action.requests, open: nextToOpen(action.requests, state.putOff) };
    const found = action.requests.find((candidate) => candidate.id === state.open?.request.id);
    // A request the new Mac took is listed emptied: the dialog keeps what it knew of the name and the time.
    const request = found
      ? {
          ...found,
          name: found.name || state.open.request.name,
          createdAt: found.createdAt || state.open.request.createdAt,
        }
      : state.open.request;
    return { ...state, requests: action.requests, open: { request, gone: !found } };
  }
  const putOff = { ...state.putOff };
  const closing = state.open;
  // Even a request that left the list is put off, so an older listing cannot bring it back.
  if (closing) putOff[closing.request.id] = closing.request.failedTries;
  return { ...state, putOff, open: nextToOpen(state.requests, putOff) };
}

/**
 * The request waiting for an answer on this Mac, asked for at once when the window comes to the front and every five seconds while it is shown.
 * The dialog stays on the request it opened for until `close`; an answer that was asked for before a newer one arrived is dropped.
 */
export function useApprovals(enabled: boolean) {
  const [state, dispatch] = useReducer(reduce, { requests: [], open: null, putOff: {} });
  // Bumped by every event and every answer of this Mac, so a poll that started before it cannot bring older data back.
  const generation = useRef(0);
  const refreshNow = useRef<() => void>(() => {});

  useEffect(() => {
    if (!enabled) {
      dispatch({ type: "reset" });
      return;
    }
    let stale = false;

    /** Reads the waiting requests, when the window can be seen. */
    const refresh = async () => {
      if (stale || !(await windowShown())) return;
      const started = generation.current;
      accountApi
        .approvals()
        .then((requests) => !stale && started === generation.current && dispatch({ type: "list", requests }))
        .catch(() => {});
    };

    refreshNow.current = () => void refresh();
    void refresh();
    const timer = setInterval(() => void refresh(), APPROVALS_EVERY_MS);
    const onFocus = () => void refresh();
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onFocus);
    const unlisten = subscribe(
      accountApi.onApprovals((requests) => {
        generation.current += 1;
        dispatch({ type: "list", requests });
      }),
    );

    return () => {
      stale = true;
      clearInterval(timer);
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onFocus);
      unlisten();
    };
  }, [enabled]);

  /** Closes the dialog: the request is put off until another wrong try is counted, and the next one, if any, opens. */
  const close = useCallback(() => dispatch({ type: "close" }), []);
  /** Tells that a command of this Mac is about to be sent or was answered, so a poll that started before is dropped. */
  const answered = useCallback(() => {
    generation.current += 1;
  }, []);

  /** Reads the list again at once, for a command whose reply did not say what became of the request; a reading that started before is dropped, so the one that counts is read after. */
  const refresh = useCallback(() => {
    generation.current += 1;
    refreshNow.current();
  }, []);

  return { open: state.open, close, answered, refresh };
}
