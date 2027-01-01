// Provider errors can carry their code in the description alone.
const explicitCode = /\b(?:HTTP(?:\/\d(?:\.\d)?)?|status(?: code)?)\s*[:=]?\s*[1-5]\d{2}\b|\bcode["']?\s*[:=]\s*["']?[\w.-]+|\[(?:[1-5]\d{2}|[a-z][\w.-]*[_-][\w.-]+|[a-z]+\d+)\]/i;

function codePrefix(message: string, fallback: string): string {
  return explicitCode.test(message) ? "" : `[${fallback}] `;
}

export function withDiagnosticCode(message: string, fallback: string): string {
  return codePrefix(message, fallback) + message;
}

export function noticePrefix(level: "error" | "warning", title: string, detail?: string): string {
  return codePrefix(`${title}\n${detail ?? ""}`, level === "error" ? "E_APP" : "W_APP");
}
