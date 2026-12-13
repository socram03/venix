export function padSnowflake(id: string): string {
  return id.padStart(20, "0");
}

export function unpadSnowflake(padded: string): string {
  const trimmed = padded.replace(/^0+/, "");
  return trimmed.length > 0 ? trimmed : "0";
}

export function parseCompositeKey(key: string): [string, string] | null {
  const sep = key.indexOf(":");
  if (sep <= 0 || sep >= key.length - 1) return null;
  return [
    unpadSnowflake(key.slice(0, sep)),
    unpadSnowflake(key.slice(sep + 1)),
  ];
}

export function parseJson<T>(raw: unknown): T | null {
  if (typeof raw !== "string" || raw.length === 0) return null;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return null;
  }
}

export class LruCache<K, V> {
  readonly #limit: number;
  readonly #map = new Map<K, V>();

  constructor(limit: number) {
    this.#limit = limit;
  }

  get(key: K): V | undefined {
    const value = this.#map.get(key);
    if (value === undefined) return undefined;
    this.#map.delete(key);
    this.#map.set(key, value);
    return value;
  }

  has(key: K): boolean {
    return this.#map.has(key);
  }

  set(key: K, value: V): void {
    if (this.#map.has(key)) {
      this.#map.delete(key);
    } else if (this.#map.size >= this.#limit) {
      const oldest = this.#map.keys().next();
      if (!oldest.done) this.#map.delete(oldest.value);
    }
    this.#map.set(key, value);
  }

  delete(key: K): boolean {
    return this.#map.delete(key);
  }

  clear(): void {
    this.#map.clear();
  }
}
