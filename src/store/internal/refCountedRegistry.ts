import { type Accessor, cleanup, effect } from "nsh";

export interface RefCountedHandleEntry<T> {
  value: T;
  release(): void;
}

/**
 * Instance-scoped ref-counted registry backing shared scoped handles (`observeRun`,
 * `openConversation`). Ties component subscriptions to NSH `cleanup()` while giving
 * short grace periods before evicting entries so rapid view toggles avoid refetch flicker.
 */
export class RefCountedScopeRegistry<T> {
  private entries = new Map<
    string,
    {
      value: T;
      refs: number;
      evictTimer: ReturnType<typeof setTimeout> | null;
      disposeValue: () => void;
    }
  >();
  private disposed = false;

  constructor(private readonly graceMs = 2000) {}

  acquire(key: string, create: () => { value: T; dispose: () => void }): RefCountedHandleEntry<T> {
    let record = this.entries.get(key);
    if (record) {
      if (record.evictTimer !== null) {
        clearTimeout(record.evictTimer);
        record.evictTimer = null;
      }
      record.refs += 1;
    } else {
      const created = create();
      record = {
        value: created.value,
        refs: 1,
        evictTimer: null,
        disposeValue: created.dispose,
      };
      this.entries.set(key, record);
    }

    let released = false;
    return {
      value: record.value,
      release: () => {
        if (released) return;
        released = true;
        this.releaseKey(key);
      },
    };
  }

  private releaseKey(key: string): void {
    const record = this.entries.get(key);
    if (!record) return;
    record.refs = Math.max(0, record.refs - 1);
    if (record.refs > 0) return;

    if (this.disposed || this.graceMs <= 0) {
      if (record.evictTimer !== null) {
        clearTimeout(record.evictTimer);
        record.evictTimer = null;
      }
      this.entries.delete(key);
      record.disposeValue();
      return;
    }

    record.evictTimer = setTimeout(() => {
      record.evictTimer = null;
      const current = this.entries.get(key);
      if (current === record && current.refs === 0) {
        this.entries.delete(key);
        current.disposeValue();
      }
    }, this.graceMs);
  }

  peek(key: string): T | undefined {
    return this.entries.get(key)?.value;
  }

  entriesCount(): number {
    return this.entries.size;
  }

  activeRefCount(key: string): number {
    return this.entries.get(key)?.refs ?? 0;
  }

  dispose(): void {
    this.disposed = true;
    for (const [key, rec] of Array.from(this.entries.entries())) {
      if (rec.evictTimer !== null) {
        clearTimeout(rec.evictTimer);
        rec.evictTimer = null;
      }
      this.entries.delete(key);
      rec.disposeValue();
    }
  }
}

/**
 * Helper for reactive key subscriptions inside NSH components/owners: maintains at most one
 * active release callback at a time as `keyAccessor()` changes and releases automatically on `cleanup`.
 */
export function trackScopedKey<T>(
  keyAccessor: Accessor<string | null>,
  acquire: (key: string) => { value: T; release: () => void },
  onChange: (value: T | null, key: string | null) => void,
): () => void {
  let currentRelease: (() => void) | null = null;
  let active = true;

  const releaseCurrent = () => {
    if (currentRelease) {
      const fn = currentRelease;
      currentRelease = null;
      fn();
    }
  };

  effect(() => {
    if (!active) return;
    const key = keyAccessor();
    releaseCurrent();
    if (!key) {
      onChange(null, null);
      return;
    }
    const acquired = acquire(key);
    currentRelease = acquired.release;
    onChange(acquired.value, key);
  });

  const dispose = () => {
    if (!active) return;
    active = false;
    releaseCurrent();
    onChange(null, null);
  };

  try {
    cleanup(dispose);
  } catch {
    // Allow imperative creation in unit tests without an NSH owner; caller invokes `dispose()`.
  }

  return dispose;
}
