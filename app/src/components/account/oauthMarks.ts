import type { ComponentType } from "react";
import GitHubMark from "@/components/account/GitHubMark";
import GoogleMark from "@/components/account/GoogleMark";
import type { OAuthProvider } from "@/lib/accountApi";

/** The mark each provider's buttons carry. */
export const OAUTH_MARKS: Record<OAuthProvider, ComponentType> = { google: GoogleMark, github: GitHubMark };
