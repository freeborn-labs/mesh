<script lang="ts">
  import {
    FieldBadge,
    FieldSegmentedToggle,
    FieldSwitch,
    FreebornColorPicker,
    type AppearanceConfig,
    type BaseTheme,
    type ColorSeed,
    type SegmentedToggleItem
  } from '@freeborn-labs/field';
  import {
    Activity,
    AlertTriangle,
    CheckCircle2,
    Monitor,
    Moon,
    RefreshCw,
    Square,
    Sun,
    XCircle
  } from '@lucide/svelte';
  import type {
    AppConfig,
    LauncherMode,
    MessageStorageMode,
    StatusReport,
    StorageModeStatus,
    UpdateCheckResult
  } from '../../electron/types';
  import InfoTip from './InfoTip.svelte';

  interface Props {
    config: AppConfig | null;
    appearance?: AppearanceConfig;
    superellipseAll?: boolean;
    circlify?: boolean;
    storageStatus?: StorageModeStatus;
    onPreviewAppearance?: (next: AppearanceConfig | null) => void;
    onConfigUpdated: (cfg: AppConfig) => void;
    onStorageModeUpdated?: (next: StorageModeStatus) => void;
    onNotify: (msg: string) => void;
  }

  let {
    config,
    appearance = $bindable<AppearanceConfig>({
      baseTheme: 'night',
      normalAccent: null,
      harshAccent: null,
      harshIntensity: 'harsh',
      monoControlsOnHarsh: false
    }),
    superellipseAll = $bindable(true),
    circlify = $bindable(false),
    storageStatus = { mode: 'encrypted', disk_files_present: false },
    onPreviewAppearance,
    onConfigUpdated,
    onStorageModeUpdated,
    onNotify
  }: Props = $props();

  let pendingStorageMode = $state<MessageStorageMode | null>(null);
  let storageSaving = $state(false);

  const storageNote = $derived(
    storageStatus.mode === 'encrypted'
      ? 'Encrypted at rest on this device using your local identity key.'
      : storageStatus.mode === 'ram_only'
        ? 'Stored in memory only. Cleared automatically when the daemon stops.'
        : 'Saved as plaintext JSONL on disk. Anyone with local file access can read messages.'
  );

  function requestStorageMode(next: MessageStorageMode) {
    if (storageSaving || next === storageStatus.mode) return;
    if (
      (storageStatus.mode !== 'ram_only' && next === 'ram_only') ||
      (storageStatus.mode === 'unencrypted' && next === 'encrypted') ||
      (storageStatus.mode === 'encrypted' && next === 'unencrypted')
    ) {
      pendingStorageMode = next;
      return;
    }
    void applyStorageMode(next, false, true);
  }

  async function applyStorageMode(next: MessageStorageMode, migrate: boolean, wipeDisk: boolean) {
    if (!window.mesh) return;
    storageSaving = true;
    pendingStorageMode = null;
    try {
      const res = await window.mesh.setStorageMode(next, migrate, wipeDisk);
      if (res.ok && res.data) {
        onStorageModeUpdated?.(res.data);
        onNotify(`Storage mode: ${next.replace('_', ' ')}`);
      } else {
        onNotify(res.error || 'Could not change storage mode.');
      }
    } finally {
      storageSaving = false;
    }
  }

  const baseThemeOptions: {
    id: BaseTheme;
    label: string;
    description: string;
  }[] = [
    {
      id: 'system',
      label: 'System',
      description: 'Follows your OS light or dark preference.'
    },
    {
      id: 'daylight',
      label: 'Daylight',
      description: 'Crisp, daylight-balanced light surfaces.'
    },
    {
      id: 'night',
      label: 'Night',
      description: 'Deep charcoal dark surfaces with soft contrast.'
    },
    {
      id: 'nothing',
      label: 'Nothing',
      description: 'True OLED pitch-black canvas with sharp contrast.'
    }
  ];

  const baseThemeItems: readonly SegmentedToggleItem<BaseTheme>[] = [
    { value: 'system', label: 'System', icon: Monitor },
    { value: 'daylight', label: 'Daylight', icon: Sun },
    { value: 'night', label: 'Night', icon: Moon },
    { value: 'nothing', label: 'Nothing', icon: Square }
  ];

  const activeThemeMeta = $derived(
    baseThemeOptions.find((option) => option.id === appearance.baseTheme) ?? baseThemeOptions[2]
  );

  function selectBaseTheme(next: BaseTheme) {
    appearance = { ...appearance, baseTheme: next };
    onPreviewAppearance?.(null);
  }

  function handleHarshPreview(seed: ColorSeed | null) {
    onPreviewAppearance?.({ ...appearance, harshAccent: seed });
  }

  function handleHarshChange(seed: ColorSeed | null) {
    appearance = { ...appearance, harshAccent: seed };
    onPreviewAppearance?.(null);
  }

  function handleNormalPreview(seed: ColorSeed | null) {
    onPreviewAppearance?.({ ...appearance, normalAccent: seed });
  }

  function handleNormalChange(seed: ColorSeed | null) {
    appearance = { ...appearance, normalAccent: seed };
    onPreviewAppearance?.(null);
  }

  function getAllowNothingCanvasTint(): boolean {
    return Boolean(appearance.allowNothingCanvasTint);
  }

  function setAllowNothingCanvasTint(checked: boolean) {
    appearance = { ...appearance, allowNothingCanvasTint: checked };
    onPreviewAppearance?.(null);
  }

  let socketInput = $state('');
  let socketSynced = $state(false);
  let saving = $state(false);
  let saveError = $state<string | null>(null);
  let saveOk = $state<string | null>(null);

  let modeTab = $state<'GUI' | 'CLI'>('GUI');
  let modeSynced = $state<'GUI' | 'CLI' | null>(null);
  let modeSaving = $state(false);
  let modeError = $state<string | null>(null);

  let diagRunning = $state(false);
  let diagResult = $state<{
    ok: boolean;
    latencyMs: number;
    details: StatusReport | null;
    error: string | null;
  } | null>(null);

  let updateChecking = $state(false);
  let updateResult = $state<UpdateCheckResult | null>(null);
  let updateError = $state<string | null>(null);

  async function runUpdateCheck() {
    updateError = null;
    if (!window.mesh) {
      updateError = 'Desktop IPC bridge unavailable.';
      return;
    }
    updateChecking = true;
    try {
      const res = await window.mesh.checkForUpdates();
      if (res.ok && res.data) {
        updateResult = res.data;
        onNotify(
          res.data.updateAvailable
            ? `Update available: v${res.data.latestVersion}`
            : `Up to date (v${res.data.currentVersion})`
        );
      } else {
        updateResult = null;
        updateError = res.error || 'Could not check for updates.';
        onNotify(updateError);
      }
    } finally {
      updateChecking = false;
    }
  }

  const socketDirty = $derived(
    socketInput.trim().length > 0 && socketInput.trim() !== (config?.socketPath ?? '')
  );

  $effect(() => {
    if (config && !socketSynced) {
      socketInput = config.socketPath;
      socketSynced = true;
    }
    if (config) {
      const serverTab: 'GUI' | 'CLI' = config.defaultMode === 'cli' ? 'CLI' : 'GUI';
      if (modeSynced !== serverTab && !modeSaving) {
        modeTab = serverTab;
        modeSynced = serverTab;
      }
    }
  });

  function selectMode(nextTab: 'GUI' | 'CLI') {
    if (modeSaving || nextTab === modeTab) return;
    modeTab = nextTab;
    void updateDefaultMode(nextTab === 'CLI' ? 'cli' : 'gui');
  }

  async function saveSocket(event: SubmitEvent) {
    event.preventDefault();
    saveError = null;
    saveOk = null;
    if (!window.mesh) {
      saveError = 'Desktop IPC bridge unavailable.';
      return;
    }
    if (!socketDirty) return;
    saving = true;
    try {
      const res = await window.mesh.setSocketPath(socketInput.trim());
      if (res.ok && res.data) {
        socketInput = res.data.socketPath;
        onConfigUpdated(res.data);
        saveOk = 'Socket updated.';
        onNotify('Socket path saved.');
      } else {
        saveError = res.error || 'Could not update socket path.';
        onNotify(saveError);
      }
    } finally {
      saving = false;
    }
  }

  function resetDefaultSocket() {
    if (config) {
      socketInput = config.defaultSocketPath;
    }
  }

  async function updateDefaultMode(next: LauncherMode) {
    modeError = null;
    if (!window.mesh) {
      modeError = 'Desktop IPC bridge unavailable.';
      modeTab = modeSynced ?? 'GUI';
      return;
    }
    modeSaving = true;
    try {
      const res = await window.mesh.setDefaultMode(next);
      if (res.ok && res.data) {
        modeSynced = next === 'cli' ? 'CLI' : 'GUI';
        onConfigUpdated(res.data);
        onNotify(`Default mode: ${next.toUpperCase()}`);
      } else {
        modeError = res.error || 'Could not save default launch mode.';
        onNotify(modeError);
        modeTab = modeSynced ?? 'GUI';
      }
    } finally {
      modeSaving = false;
    }
  }

  async function runDiagnostic() {
    if (!window.mesh) return;
    diagRunning = true;
    const start = performance.now();
    try {
      const res = await window.mesh.getStatus();
      const latencyMs = Math.round(performance.now() - start);
      if (res.ok && res.data) {
        diagResult = {
          ok: true,
          latencyMs,
          details: res.data,
          error: null
        };
        onNotify(`Connected in ${latencyMs} ms`);
      } else {
        diagResult = {
          ok: false,
          latencyMs,
          details: null,
          error: res.error || 'Socket unreachable.'
        };
        onNotify(`Diagnostics failed (${latencyMs} ms)`);
      }
    } finally {
      diagRunning = false;
    }
  }
</script>

<section class="surface-card">
  <h2 class="card-title" style="margin-bottom:14px;">Appearance</h2>

  <div class="appearance-section">
    <div class="appearance-label-row">
      <div class="label-with-tip">
        <span class="appearance-label">Base Theme</span>
        <InfoTip text={activeThemeMeta.description} label="About base themes" position="right" />
      </div>
      <FieldSegmentedToggle
        label="Base Theme"
        items={baseThemeItems}
        size={38}
        bind:value={() => appearance.baseTheme, (next) => selectBaseTheme(next)}
      />
    </div>
  </div>

  <div class="appearance-divider"></div>

  <div class="appearance-section">
    <div class="appearance-label-row">
      <div class="label-with-tip">
        <span class="appearance-label">Harsh Scheme</span>
        <InfoTip
          text="Tints surfaces, borders, and chrome cohesively."
          label="About Harsh Scheme"
          position="right"
        />
      </div>
    </div>
    <FreebornColorPicker
      mode="harsh"
      bind:value={appearance.harshAccent}
      bind:intensity={appearance.harshIntensity}
      onPreview={handleHarshPreview}
      onChange={handleHarshChange}
      label="Harsh color scheme"
    />

    {#if appearance.harshAccent}
      <div class="compact-toggles">
        <div class="detail-row compact-row">
          <div class="label-with-tip">
            <span class="toggle-title">Mono controls</span>
            <InfoTip
              text="Keep primary buttons monochrome while Harsh tints surfaces."
              label="About Mono controls"
              position="right"
            />
          </div>
          <FieldSwitch bind:checked={appearance.monoControlsOnHarsh} label="Mono controls" />
        </div>
        {#if appearance.baseTheme === 'nothing'}
          <div class="detail-row compact-row">
            <div class="label-with-tip">
              <span class="toggle-title">Tint OLED canvas</span>
              <InfoTip
                text="Allow Harsh scheme to gently lift the #000000 background."
                label="About Tint OLED canvas"
                position="right"
              />
            </div>
            <FieldSwitch
              bind:checked={getAllowNothingCanvasTint, setAllowNothingCanvasTint}
              label="Tint OLED canvas"
            />
          </div>
        {/if}
      </div>
    {/if}
  </div>

  <div class="appearance-divider"></div>

  <div class="appearance-section">
    <div class="appearance-label-row">
      <div class="label-with-tip">
        <span class="appearance-label">Normal Accent</span>
        <InfoTip
          text="Colors primary actions, active states, and focus rings."
          label="About Normal Accent"
          position="right"
        />
      </div>
    </div>
    <FreebornColorPicker
      mode="normal"
      bind:value={appearance.normalAccent}
      onPreview={handleNormalPreview}
      onChange={handleNormalChange}
      label="Normal accent color"
    />
  </div>

  <div class="appearance-divider"></div>

  <div class="detail-list">
    <div class="detail-row" style="grid-template-columns: minmax(0, 1fr) auto; padding: 12px 0;">
      <div class="label-with-tip">
        <span style="font-size:13.5px; font-weight:560;">Superellipse</span>
        <InfoTip
          text="Apply squircle corners across cards, buttons, inputs, and toasts."
          label="About Superellipse"
          position="right"
        />
      </div>
      <FieldSwitch
        bind:checked={
          () => superellipseAll,
          (v) => {
            superellipseAll = v;
            if (v) circlify = false;
          }
        }
        label="Superellipse"
      />
    </div>
    <div class="detail-row" style="grid-template-columns: minmax(0, 1fr) auto; padding: 12px 0 0;">
      <div class="label-with-tip">
        <span style="font-size:13.5px; font-weight:560;">Circlify</span>
        <InfoTip
          text="Use full circular and pill corners across the interface."
          label="About Circlify"
          position="right"
        />
      </div>
      <FieldSwitch
        bind:checked={
          () => circlify,
          (v) => {
            circlify = v;
            if (v) superellipseAll = false;
          }
        }
        label="Circlify"
      />
    </div>
  </div>
</section>

<section class="surface-card">
  <div class="card-head" style="align-items:center; margin-bottom:10px;">
    <div class="title-row">
      <h2 class="card-title">Message Storage</h2>
      <InfoTip
        text="Encrypted uses XChaCha20-Poly1305 with a BLAKE3 key derived from your local identity. RAM-Only writes zero plaintext or ciphertext to disk."
        label="About message storage"
        position="right"
      />
    </div>
    <div class="seg-control" role="radiogroup" aria-label="Message storage mode" style="flex:none;">
      <button
        type="button"
        class={['seg-option', { active: storageStatus.mode === 'encrypted' }]}
        role="radio"
        aria-checked={storageStatus.mode === 'encrypted'}
        disabled={storageSaving}
        onclick={() => requestStorageMode('encrypted')}
      >
        Encrypted
      </button>
      <button
        type="button"
        class={['seg-option', { active: storageStatus.mode === 'ram_only' }]}
        role="radio"
        aria-checked={storageStatus.mode === 'ram_only'}
        disabled={storageSaving}
        onclick={() => requestStorageMode('ram_only')}
      >
        RAM-Only
      </button>
      <button
        type="button"
        class={['seg-option', { active: storageStatus.mode === 'unencrypted' }]}
        role="radio"
        aria-checked={storageStatus.mode === 'unencrypted'}
        disabled={storageSaving}
        onclick={() => requestStorageMode('unencrypted')}
      >
        Unencrypted
      </button>
    </div>
  </div>

  <p class="card-desc storage-note">
    {#if storageStatus.mode === 'unencrypted'}
      <AlertTriangle size={13} class="warn-icon" aria-hidden="true" />
    {/if}
    {storageNote}
  </p>

  {#if pendingStorageMode}
    <div class="surface-inset inline-feedback storage-confirm">
      <span class="card-desc" style="flex:1;">
        {#if pendingStorageMode === 'ram_only'}
          Switch to RAM-Only and wipe existing on-disk message files?
        {:else if pendingStorageMode === 'encrypted'}
          Migrate existing messages to Encrypted storage and delete the plaintext file?
        {:else}
          Switch to Unencrypted JSONL and delete the encrypted store?
        {/if}
      </span>
      <button
        type="button"
        class="ui-btn ui-btn-secondary ui-btn-sm"
        onclick={() => (pendingStorageMode = null)}
      >
        Cancel
      </button>
      <button
        type="button"
        class="ui-btn ui-btn-primary ui-btn-sm"
        onclick={() =>
          applyStorageMode(
            pendingStorageMode!,
            pendingStorageMode !== 'ram_only',
            true
          )}
      >
        Confirm
      </button>
    </div>
  {/if}
</section>

<section class="surface-card">
  <div class="card-head" style="align-items:center; margin-bottom:0;">
    <div class="title-row">
      <h2 class="card-title">Default Terminal Launch Mode</h2>
      <InfoTip
        text="Saved to ~/.config/freeborn-mesh/launcher.json (0600). Override with --gui, --cli, or FREEBORN_MESH_DEFAULT_MODE."
        label="Launch mode details"
        position="right"
      />
      {#if config?.envDefaultModeOverride}
        <span class="meta-pill">ENV override</span>
      {/if}
    </div>
    <div class="seg-control" role="radiogroup" aria-label="Default terminal launch mode" style="flex:none;">
      <button
        type="button"
        class={['seg-option', { active: modeTab === 'GUI' }]}
        role="radio"
        aria-checked={modeTab === 'GUI'}
        disabled={modeSaving}
        onclick={() => selectMode('GUI')}
      >
        GUI
      </button>
      <button
        type="button"
        class={['seg-option', { active: modeTab === 'CLI' }]}
        role="radio"
        aria-checked={modeTab === 'CLI'}
        disabled={modeSaving}
        onclick={() => selectMode('CLI')}
      >
        CLI
      </button>
    </div>
  </div>
  {#if modeError}
    <div class="surface-inset inline-feedback" style="margin-top:12px;">
      <FieldBadge label="Error" tone="red" />
      <span class="card-desc">{modeError}</span>
    </div>
  {/if}
</section>

<section class="surface-card">
  <div class="card-head" style="align-items:center;">
    <div class="title-row">
      <h2 class="card-title">Daemon Socket</h2>
      {#if config?.envSocketOverride}
        <span class="meta-pill">ENV override</span>
        <InfoTip
          text="FREEBORN_MESH_SOCKET is overriding the saved socket path for this session."
          label="Environment override info"
          position="right"
        />
      {/if}
    </div>
  </div>

  <form onsubmit={saveSocket} class="socket-row">
    <input
      id="daemon-socket-path"
      class="ui-input mono"
      type="text"
      aria-label="Daemon socket path"
      bind:value={socketInput}
      disabled={saving}
      placeholder={config?.defaultSocketPath ?? '/tmp/freeborn-meshd.sock'}
      autocomplete="off"
      spellcheck="false"
      style="flex:1; min-width:0;"
    />
    <button
      type="button"
      class="ui-btn ui-btn-secondary"
      onclick={resetDefaultSocket}
      disabled={saving || !config || socketInput.trim() === config.defaultSocketPath}
    >
      Default
    </button>
    <button
      type="submit"
      class="ui-btn ui-btn-primary"
      disabled={saving || !socketDirty}
    >
      {saving ? 'Applying…' : 'Apply'}
    </button>
  </form>

  {#if saveError}
    <div class="surface-inset inline-feedback" style="margin-top:12px;">
      <FieldBadge label="Error" tone="red" />
      <span class="card-desc">{saveError}</span>
    </div>
  {/if}
  {#if saveOk}
    <div class="surface-inset inline-feedback" style="margin-top:12px;">
      <FieldBadge label="Saved" tone="green" />
      <span class="card-desc">{saveOk}</span>
    </div>
  {/if}
</section>

<section class="surface-card">
  <div class="card-head" style="align-items:center;">
    <div class="title-row">
      <h2 class="card-title">Diagnostics</h2>
      {#if diagResult}
        <span class="meta-pill">{diagResult.latencyMs} ms</span>
      {/if}
    </div>
    <button type="button" class="ui-btn ui-btn-primary" onclick={runDiagnostic} disabled={diagRunning}>
      <Activity size={14} aria-hidden="true" />
      {diagRunning ? 'Running…' : 'Run Diagnostics'}
    </button>
  </div>

  {#if diagResult}
    <div class="checklist">
      <div class="check-row">
        <span class="check-label">
          {#if diagResult.ok}
            <CheckCircle2 size={15} class="ok-icon" aria-hidden="true" />
          {:else}
            <XCircle size={15} class="err-icon" aria-hidden="true" />
          {/if}
          Socket
        </span>
        <span class="mono check-val">{diagResult.ok ? 'Reachable' : 'Unreachable'}</span>
      </div>

      <div class="check-row">
        <span class="check-label">
          {#if diagResult.ok}
            <CheckCircle2 size={15} class="ok-icon" aria-hidden="true" />
          {:else}
            <XCircle size={15} class="err-icon" aria-hidden="true" />
          {/if}
          IPC
        </span>
        <span class="mono check-val">
          {#if diagResult.ok && diagResult.details}
            {diagResult.details.source === 'legacy_status' ? 'legacy status' : 'status_json'}
          {:else}
            Failed
          {/if}
        </span>
      </div>

      <div class="check-row">
        <span class="check-label">
          {#if diagResult.ok && diagResult.details?.protocol_version !== undefined}
            <CheckCircle2 size={15} class="ok-icon" aria-hidden="true" />
          {:else}
            <XCircle size={15} class="err-icon" aria-hidden="true" />
          {/if}
          Protocol Version
        </span>
        <span class="mono check-val">
          {diagResult.details?.protocol_version ?? '—'}
        </span>
      </div>

      <div class="check-row">
        <span class="check-label">
          {#if diagResult.ok}
            <CheckCircle2 size={15} class="ok-icon" aria-hidden="true" />
          {:else}
            <XCircle size={15} class="err-icon" aria-hidden="true" />
          {/if}
          Latency
        </span>
        <span class="mono check-val">{diagResult.latencyMs} ms</span>
      </div>
    </div>

    {#if diagResult.error}
      <div class="surface-inset inline-feedback" style="margin-top:12px;">
        <FieldBadge label="Error" tone="red" />
        <span class="card-desc">{diagResult.error}</span>
      </div>
    {/if}
  {:else}
    <div class="field-hint">Run diagnostics to verify daemon connectivity.</div>
  {/if}
</section>

<section class="surface-card">
  <div class="card-head" style="align-items:center;">
    <div class="title-row">
      <h2 class="card-title">Updates</h2>
      <InfoTip
        text="Read-only check against downloads.freeborn.dev/mesh/latest.json. Only runs when clicked; never auto-downloads or executes updates."
        label="About update checks"
        position="right"
      />
      {#if updateResult}
        <span class="meta-pill">
          {updateResult.updateAvailable ? `v${updateResult.latestVersion} available` : 'Up to date'}
        </span>
      {/if}
    </div>
    <button
      type="button"
      class="ui-btn ui-btn-secondary"
      onclick={runUpdateCheck}
      disabled={updateChecking}
    >
      <RefreshCw size={14} aria-hidden="true" />
      {updateChecking ? 'Checking…' : 'Check for Updates'}
    </button>
  </div>

  {#if updateError}
    <div class="surface-inset inline-feedback" style="margin-top:8px;">
      <FieldBadge label="Error" tone="red" />
      <span class="card-desc">{updateError}</span>
    </div>
  {:else if updateResult}
    <div class="checklist">
      <div class="check-row">
        <span class="check-label">Current Version</span>
        <span class="mono check-val">v{updateResult.currentVersion}</span>
      </div>
      <div class="check-row">
        <span class="check-label">Latest Version</span>
        <span class="mono check-val">v{updateResult.latestVersion}</span>
      </div>
      {#if updateResult.publishedAt}
        <div class="check-row">
          <span class="check-label">Published</span>
          <span class="mono check-val">{updateResult.publishedAt}</span>
        </div>
      {/if}
      {#if updateResult.checksumsUrl}
        <div class="check-row">
          <span class="check-label">Checksums</span>
          <span class="mono check-val update-url">{updateResult.checksumsUrl}</span>
        </div>
      {/if}
      {#if updateResult.signatureUrl}
        <div class="check-row">
          <span class="check-label">Signature</span>
          <span class="mono check-val update-url">{updateResult.signatureUrl}</span>
        </div>
      {/if}
      {#if updateResult.notesUrl}
        <div class="check-row">
          <span class="check-label">Release Notes</span>
          <span class="mono check-val update-url">{updateResult.notesUrl}</span>
        </div>
      {/if}
    </div>
    <div class="surface-inset inline-feedback update-notice">
      <FieldBadge
        label={updateResult.minisignKeyPinned ? 'minisign' : 'minisign placeholder'}
        tone={updateResult.minisignKeyPinned ? 'green' : 'neutral'}
      />
      <span class="card-desc">{updateResult.verificationNotice}</span>
    </div>
  {:else}
    <div class="field-hint">
      No automatic background update checks. Click “Check for Updates” to fetch the latest release manifest.
    </div>
  {/if}
</section>

<div class="settings-foot">
  <span class="field-hint">Stage 1 experimental · AGPL-3.0-or-later</span>
  <InfoTip
    text="Unaudited local proof-of-concept. Hybrid-only TLS 1.3 (X25519MLKEM768) with Noise E2EE; Ed25519 identity keys are not post-quantum."
    label="Experimental notice"
    position="right"
  />
</div>

<style>
  .title-row {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    min-width: 0;
  }

  .appearance-section {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .appearance-label-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .label-with-tip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .appearance-label {
    font-size: 13px;
    font-weight: 590;
    color: var(--text-primary);
  }

  .appearance-divider {
    height: 1px;
    margin: 16px 0;
    background: var(--border-subtle);
    opacity: 0.7;
  }

  .compact-toggles {
    margin-top: 6px;
    padding: 0 12px;
    border-radius: 12px;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-subtle);
  }

  .compact-row {
    grid-template-columns: minmax(0, 1fr) auto;
    padding: 10px 0;
  }

  .toggle-title {
    font-size: 13px;
    font-weight: 560;
    color: var(--text-primary);
  }

  .socket-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .inline-feedback {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .checklist {
    display: flex;
    flex-direction: column;
  }

  .check-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 0;
    border-bottom: 1px solid color-mix(in srgb, var(--field-divider) 65%, transparent);
  }

  .check-row:first-child {
    padding-top: 2px;
  }

  .check-row:last-child {
    border-bottom: none;
    padding-bottom: 2px;
  }

  .check-label {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    font-weight: 560;
    color: var(--field-ink);
  }

  .check-val {
    color: var(--field-secondary);
  }

  :global(.ok-icon) {
    color: var(--success);
    flex: none;
  }

  :global(.err-icon) {
    color: #fa7667;
    flex: none;
  }

  .settings-foot {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 2px 4px 0;
  }

  .storage-note {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin: 0;
  }

  .storage-note :global(.warn-icon) {
    color: var(--warning);
    flex: none;
  }

  .storage-confirm {
    margin-top: 12px;
    flex-wrap: wrap;
  }

  .update-notice {
    margin-top: 12px;
    align-items: flex-start;
  }

  .update-url {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 340px;
    font-size: 12px;
  }
</style>
