/** Deduplicate renderer dispatches within one continuous visibility interval.
 * Only IDs are retained. Late failures touch their own token, never a pane,
 * a row, or the replacement request. Core owns the actual job lifetime. */
export class VisibleRequests {
  private readonly current = new Map<string, { rejected: boolean }>();

  get size() {
    return this.current.size;
  }

  clear() {
    this.current.clear();
  }

  replace(ids: Iterable<string>, send: (id: string) => Promise<void> | undefined) {
    const next = new Set(ids);
    for (const id of this.current.keys()) {
      if (!next.has(id)) this.current.delete(id);
    }
    for (const id of next) {
      if (this.current.get(id)?.rejected === false) continue;
      const dispatched = send(id);
      if (!dispatched) continue;
      const token = { rejected: false };
      this.current.set(id, token);
      void dispatched.catch(() => { token.rejected = true; });
    }
  }
}
