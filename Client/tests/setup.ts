// Node 26 exposes a `localStorage` global that throws unless the runtime is started with
// --localstorage-file, and that shadowing global wins over the one jsdom would build.
// So the harness installs a real, ordinary store before the application loads.
class Store {
  private map = new Map<string, string>();

  get length(): number {
    return this.map.size;
  }

  clear(): void {
    this.map.clear();
  }

  getItem(key: string): string | null {
    return this.map.has(key) ? this.map.get(key)! : null;
  }

  key(index: number): string | null {
    return [...this.map.keys()][index] ?? null;
  }

  removeItem(key: string): void {
    this.map.delete(key);
  }

  setItem(key: string, value: string): void {
    this.map.set(key, String(value));
  }
}

const store = new Store();

Object.defineProperty(globalThis, "localStorage", {
  configurable: true,
  value: store,
});

if (typeof window !== "undefined") {
  Object.defineProperty(window, "localStorage", {
    configurable: true,
    value: store,
  });
}
