# Freeborn Mesh Desktop Packaging

This directory documents staging the `freeborn-meshd` sidecar binary and building unsigned local Electron + Svelte 5 (`@freeborn-labs/field`) desktop packages from `apps/desktop/`.

> Note: `apps/mesh-gui/` is a legacy Rust prototype and is **not** used for desktop releases.

## Security Model

- All renderer assets (Svelte 5, `@freeborn-labs/field`, self-hosted `.woff2` fonts) are bundled locally in `apps/desktop/dist/`.
- Electron runs with `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true`, strict CSP (`default-src 'self'`, `connect-src 'none'`), and a minimal typed `preload.ts` bridge.
- No cryptographic key handling or peer networking runs in JavaScript; the Electron main process communicates with `freeborn-meshd` over the local Unix IPC socket.
- The update check (`electron/updater.ts`) is **opt-in and read-only**. It fetches `https://downloads.freeborn.dev/mesh/latest.json` only when the user clicks **Check for Updates** in Settings, never auto-downloads or executes artifacts, and displays a `minisign` key verification notice.

## 1. Stage Sidecar Binaries

Packaged builds resolve the daemon from `process.resourcesPath/bin/freeborn-meshd` (or `freeborn-meshd.exe` on Windows), falling back to `process.resourcesPath/freeborn-meshd`.

Build the Rust daemon from the repository root and copy it into `apps/desktop/resources/bin/`:

```bash
cargo build --release -p mesh-daemon -p mesh-cli
mkdir -p apps/desktop/resources/bin
cp target/release/freeborn-meshd apps/desktop/resources/bin/
cp target/release/freeborn-mesh apps/desktop/resources/bin/
chmod 0755 apps/desktop/resources/bin/freeborn-meshd apps/desktop/resources/bin/freeborn-mesh
```

On Windows (PowerShell):

```powershell
cargo build --release -p mesh-daemon -p mesh-cli
New-Item -ItemType Directory -Force apps/desktop/resources/bin | Out-Null
Copy-Item target/release/freeborn-meshd.exe apps/desktop/resources/bin/
Copy-Item target/release/freeborn-mesh.exe apps/desktop/resources/bin/
```

When running unpackaged in development (`npm start`), `apps/desktop/electron/sidecar.ts` automatically falls back to `target/release/freeborn-meshd` and `target/debug/freeborn-meshd` (or `FREEBORN_MESH_DAEMON` if set).

## 2. Build Unsigned Local Packages

Output artifacts are written to `apps/desktop/release/`.

```bash
cd apps/desktop
npm install
npm run typecheck
npm run build
```

Platform-specific unsigned packaging (no Apple/Windows signing certificates required):

```bash
# macOS arm64 (.dmg + .zip)
CSC_IDENTITY_AUTO_DISCOVERY=false npm run dist:mac

# Linux x86_64 & arm64 (.AppImage + .deb)
CSC_IDENTITY_AUTO_DISCOVERY=false npm run dist:linux

# Windows x86_64 (NSIS .exe)
CSC_IDENTITY_AUTO_DISCOVERY=false npm run dist:win

# Unpacked directory only (fast smoke test)
CSC_IDENTITY_AUTO_DISCOVERY=false npm run dist:dir
```

On Windows PowerShell:

```powershell
$env:CSC_IDENTITY_AUTO_DISCOVERY = "false"
npm run dist:win
```

## 3. Verifying Updates with `minisign`

Before trusting or installing any downloaded update referenced by `latest.json`:

1. Download the artifact, `SHA256SUMS.txt`, and `SHA256SUMS.txt.minisig` from the release URL.
2. Verify the signature with the pinned `minisign` public key:
   ```bash
   minisign -Vm SHA256SUMS.txt -P <PINNED_MINISIGN_PUBLIC_KEY>
   ```
3. Verify the artifact checksum:
   ```bash
   sha256sum -c SHA256SUMS.txt
   ```

> Before cutting production releases, replace `PINNED_MINISIGN_PUBLIC_KEY` in `apps/desktop/electron/updater.ts` with the real release signing public key.
