import type { VerificationMessage, VerificationSender } from "./auth.ts";

export const MAIL_TIMEOUT_MS = 10_000;

export function verificationText(message: VerificationMessage): string {
  return `Open this link to confirm the email address for your Ardia Cloud Vault:\n\n${message.url}\n\nThe link works for 24 hours. If you didn't create a vault, ignore this email.`;
}

export function webhookSender(url: string, token: string, fetcher: typeof fetch = fetch): VerificationSender {
  return async (message) => {
    const response = await fetcher(url, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
      body: JSON.stringify({ to: message.email, subject: "Confirm your Cloud Vault email", text: verificationText(message) }),
      signal: AbortSignal.timeout(MAIL_TIMEOUT_MS),
    });
    if (!response.ok) throw new Error(`the mail relay answered ${response.status}`);
  };
}
