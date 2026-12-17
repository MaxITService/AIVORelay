export const isProviderLimit = (code?: string | null) =>
  ["rate_limited", "quota_exceeded", "spend_limit"].includes(code ?? "");

export function providerLimitsUrl(provider?: string | null): string | undefined {
  switch (provider) {
    case "OpenAI": return "https://platform.openai.com/settings/organization/limits";
    case "OpenRouter": return "https://openrouter.ai/settings/credits";
    case "Codex": return "https://chatgpt.com/codex/settings/usage";
    case "Claude Code": return "https://claude.ai/settings/usage";
  }
}

// Only link to fixed vendor destinations for app-generated limit messages.
export function limitsUrlForMessage(message: string) {
  const match = message.match(/(?:^|→ |failed: )(OpenAI|OpenRouter|Codex|Claude Code): (?:rate limit reached|usage quota exhausted|spending limit reached)/);
  return providerLimitsUrl(match?.[1]);
}
