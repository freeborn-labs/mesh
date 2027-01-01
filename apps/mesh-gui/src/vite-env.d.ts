/// <reference types="svelte" />
/// <reference types="vite/client" />

export type TauriUnlistenFn = () => void;

interface TauriInternals {
  invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
}

interface TauriEventGlobal {
  listen<T = unknown>(
    event: string,
    handler: (event: { event: string; payload: T }) => void
  ): Promise<TauriUnlistenFn>;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
    __TAURI__?: {
      core?: {
        invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
      };
      event?: TauriEventGlobal;
    };
  }
}

export {};
