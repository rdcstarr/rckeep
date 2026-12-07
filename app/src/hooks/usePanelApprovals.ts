import { useEffect, useState } from "react";
import { APPROVALS_EVERY_MS } from "@/hooks/useApprovals";
import { accountApi, type ApprovalRequest } from "@/lib/accountApi";
import { subscribe } from "@/lib/subscribe";

/** The requests of new Macs waiting on this one: read when the panel is shown and every five seconds while it stays shown, and kept current by the service's event. */
export function usePanelApprovals(shown: boolean): ApprovalRequest[] {
  const [requests, setRequests] = useState<ApprovalRequest[]>([]);

  useEffect(() => subscribe(accountApi.onApprovals(setRequests)), []);

  useEffect(() => {
    if (!shown) return;
    let stopped = false;
    const read = () =>
      accountApi
        .approvals()
        .then((list) => !stopped && setRequests(list))
        .catch(() => {});
    read();
    const timer = setInterval(read, APPROVALS_EVERY_MS);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  }, [shown]);

  return requests;
}
