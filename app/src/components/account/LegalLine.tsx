import type { ReactNode } from "react";
import { Trans } from "react-i18next";
import { StatusLine } from "@/components/account/StatusLine";
import { Button } from "@/components/ui/button";
import type { AccountState } from "@/lib/accountApi";
import { api, type LegalPage } from "@/lib/api";

interface Props {
  account: AccountState;
  /** Centres the line, as the one that names the server is centred. */
  centered?: boolean;
  className?: string;
}

/** The link to one legal page, drawn inside the sentence; a page that cannot be opened is left as it is. */
function PageLink({ page, children }: { page: LegalPage; children?: ReactNode }) {
  return (
    <Button
      type="button"
      variant="link"
      size="xs"
      className="h-auto px-0 align-baseline"
      onClick={() => void api.openLegalPage(page).catch(() => {})}
    >
      {children}
    </Button>
  );
}

/** The line saying that using an Rckeep account means accepting the Terms of Use and having read the Privacy Policy, shown only for the hosted service. */
export default function LegalLine({ account, centered, className }: Props) {
  if (!account.hostedServer) return null;
  return (
    <StatusLine kind="note" centered={centered} className={className}>
      <Trans
        i18nKey="account.legal"
        components={{ terms: <PageLink page="terms" />, privacy: <PageLink page="privacy" /> }}
      />
    </StatusLine>
  );
}
