import { nativeApi } from "@/lib/api";

/** Copies a secret to the clipboard: the Mac keeps it out of histories and takes it back, and a build that cannot copies it as plain text. */
export async function copySecret(text: string): Promise<void> {
  if (!(await nativeApi.copySecret(text))) await navigator.clipboard.writeText(text);
}
