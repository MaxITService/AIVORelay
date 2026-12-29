// Object identity ties callbacks to the request that rendered them, even when
// consecutive requests have identical command text.
export class CommandGuard {
  private current: object | null = null;
  private claimed = false;

  reset(request: object | null) {
    this.current = request;
    this.claimed = false;
  }

  isCurrent(request: object) {
    return this.current === request;
  }

  claim(request: object) {
    if (!this.isCurrent(request) || this.claimed) return false;
    this.claimed = true;
    return true;
  }

  allowRetry(request: object) {
    if (this.isCurrent(request)) this.claimed = false;
  }
}

export const isCommandControl = (target: Pick<Element, "closest">) =>
  Boolean(target.closest("button, input, textarea, select, a[href], [contenteditable], [role=button]"));
