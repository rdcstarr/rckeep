import { useEffect, useState } from "react";
import { accountApi, type AccountState } from "@/lib/accountApi";
import { subscribe } from "@/lib/subscribe";

/** The account as this Mac knows it, kept current by the backend's change event; null until the first answer. */
export function useAccount() {
  const [account, setAccount] = useState<AccountState | null>(null);

  useEffect(() => subscribe(accountApi.onChange(setAccount)), []);

  return [account, setAccount] as const;
}
