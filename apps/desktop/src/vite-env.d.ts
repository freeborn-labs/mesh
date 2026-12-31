/// <reference types="svelte" />
/// <reference types="vite/client" />

import type { MeshBridgeAPI } from '../electron/types';

declare global {
  interface Window {
    mesh?: MeshBridgeAPI;
  }
}

export {};
