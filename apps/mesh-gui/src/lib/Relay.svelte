<script lang="ts">
  import { meshApi } from './ipc';
  import { FieldBadge } from '@freeborn-labs/field';
  import { Laptop, Shield, Waypoints } from '@lucide/svelte';
  import type { StatusReport } from './types';
  import InfoTip from './InfoTip.svelte';

  interface Props {
    status: StatusReport | null;
    daemonOffline: boolean;
    onRefresh: () => Promise<void>;
    onNotify: (msg: string) => void;
  }

  let { status, daemonOffline, onRefresh, onNotify }: Props = $props();

  let updating = $state(false);
  let actionError = $state<string | null>(null);
  let actionOk = $state<string | null>(null);

  const policyManaged = $derived(status?.policy_managed === true);
  const relayEnabled = $derived(status?.relay_enabled === true);
  const controlsDisabled = $derived(policyManaged || updating || daemonOffline || !status);

  function formatRelayState(raw?: string | null, enabled?: boolean): string {
    if (raw && raw.trim()) {
      const normalized = raw.trim().toLowerCase();
      if (normalized === 'enabled') return 'Enabled';
      if (normalized === 'disabled') return 'Disabled';
      const spaced = raw.replace(/_/g, ' ').trim();
      return spaced.charAt(0).toUpperCase() + spaced.slice(1);
    }
    return enabled ? 'Enabled' : 'Disabled';
  }

  const effectiveDaemonState = $derived(
    status ? formatRelayState(status.relay_state, relayEnabled) : 'Unknown'
  );

  const stateDiffersFromPreference = $derived.by(() => {
    if (!status) return false;
    const raw = (status.relay_state ?? '').trim().toLowerCase();
    if (!raw) return false;
    if (relayEnabled && raw === 'disabled') return true;
    if (!relayEnabled && raw === 'enabled') return true;
    return false;
  });

  function selectRelayMode(next: boolean) {
    if (controlsDisabled || next === relayEnabled) return;
    void applyRelay(next);
  }

  async function applyRelay(next: boolean) {
    actionError = null;
    actionOk = null;
    if (!meshApi) {
      actionError = 'Desktop IPC bridge unavailable.';
      return;
    }

    updating = true;
    try {
      const res = await meshApi.setRelay(next);
      if (res.ok) {
        actionOk = res.data || `Relay mode ${next ? 'enabled' : 'disabled'}.`;
        onNotify(actionOk);
        await onRefresh();
      } else {
        actionError = res.error || 'Daemon refused relay mode change.';
        onNotify(actionError);
      }
    } finally {
      updating = false;
    }
  }
</script>

<section class="surface-card">
  <div class="hero-row">
    <div class="hero-title-group">
      <div class={['hero-icon', { active: relayEnabled }]} aria-hidden="true">
        <Waypoints size={18} />
      </div>
      <div>
        <div class="title-with-tip">
          <h2 class="card-title">Relay Mode</h2>
          <InfoTip
            text="Route traffic through encrypted nodes. Fail-closed: never silently falls back to direct while relay mode is enabled."
            label="Fail-closed relay policy"
            position="right"
          />
        </div>
      </div>
    </div>

    <div class="seg-control relay-seg" role="radiogroup" aria-label="Routing mode">
      <button
        type="button"
        class={['seg-option', { active: !relayEnabled }]}
        role="radio"
        aria-checked={!relayEnabled}
        disabled={controlsDisabled}
        onclick={() => selectRelayMode(false)}
      >
        Direct P2P
      </button>
      <button
        type="button"
        class={['seg-option', { active: relayEnabled }]}
        role="radio"
        aria-checked={relayEnabled}
        disabled={controlsDisabled}
        onclick={() => selectRelayMode(true)}
      >
        Relay Mode
      </button>
    </div>
  </div>

  <div
    class="route-diagram"
    aria-label={relayEnabled
      ? 'Traffic routed via encrypted relay (fail-closed)'
      : 'Traffic routed directly to peer (direct E2EE)'}
  >
    <div class="node">
      <Laptop size={15} aria-hidden="true" />
      <span>This Device</span>
    </div>

    <div class={['link', { active: relayEnabled }]}>
      <span class="line"></span>
      <span class={['link-label', { active: relayEnabled }]}>
        {relayEnabled ? 'fail-closed' : 'direct E2EE'}
      </span>
      <span class="line"></span>
    </div>

    {#if relayEnabled}
      <div class="node relay-node">
        <Shield size={15} aria-hidden="true" />
        <span>Encrypted Relay</span>
      </div>
      <div class="link active">
        <span class="line"></span>
        <span class="line"></span>
      </div>
    {/if}

    <div class="node">
      <Laptop size={15} aria-hidden="true" />
      <span>Peer</span>
    </div>
  </div>

  <div class="status-meta-strip">
    <div class="status-meta-item">
      <span class="status-meta-label">Policy</span>
      <span class="status-meta-value">
        {relayEnabled
          ? 'Fail-closed (blocks direct fallback)'
          : 'Direct P2P (end-to-end encrypted)'}
      </span>
    </div>
    <div class="status-meta-item">
      <span class="status-meta-label">Daemon</span>
      <span class="status-meta-value mono">{effectiveDaemonState}</span>
    </div>
  </div>

  {#if policyManaged}
    <div class="surface-inset inline-notice amber">
      <FieldBadge label="Policy-managed" tone="gold" />
      <InfoTip
        text="Relay mode is locked by operator policy."
        label="About policy-managed relay"
        position="right"
      />
    </div>
  {/if}

  {#if stateDiffersFromPreference}
    <div class="surface-inset inline-notice amber">
      <FieldBadge label="Mismatch" tone="gold" />
      <InfoTip
        text={`Preference is ${relayEnabled ? 'Relay' : 'Direct (P2P)'}, daemon reports ${effectiveDaemonState}.`}
        label="About relay state mismatch"
        position="right"
      />
    </div>
  {/if}

  {#if actionError}
    <div class="surface-inset inline-notice">
      <FieldBadge label="Refused" tone="red" />
      <InfoTip text={actionError} label="Why relay mode was refused" position="right" />
    </div>
  {/if}
  {#if actionOk}
    <div class="surface-inset inline-notice">
      <FieldBadge label="Updated" tone="green" />
      <InfoTip text={actionOk} label="Relay update details" position="right" />
    </div>
  {/if}
</section>

<style>
  .hero-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
  }

  .hero-title-group {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }

  .hero-icon {
    width: 38px;
    height: 38px;
    border-radius: 12px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    background: color-mix(in srgb, var(--field-mist) 85%, transparent);
    color: var(--field-secondary);
    border: 1px solid color-mix(in srgb, var(--field-divider) 70%, transparent);
    transition: background-color 180ms ease, color 180ms ease, border-color 180ms ease;
  }

  .hero-icon.active {
    background: color-mix(in srgb, var(--ui-accent) 18%, transparent);
    color: var(--field-focus);
    border-color: color-mix(in srgb, var(--ui-accent) 45%, transparent);
  }

  .title-with-tip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }

  .relay-seg {
    flex: none;
  }

  .relay-seg .seg-option.active {
    background: var(--accent-solid);
    color: var(--on-accent);
  }

  .route-diagram {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 18px;
    padding: 16px 18px;
    border-radius: 16px;
    background: color-mix(in srgb, var(--field-surface) 72%, var(--field-mist));
    border: 1px solid color-mix(in srgb, var(--field-divider) 60%, transparent);
    overflow-x: auto;
  }

  .node {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 9px 14px;
    border-radius: 12px;
    background: color-mix(in srgb, var(--field-mist) 80%, var(--field-surface));
    border: 1px solid color-mix(in srgb, var(--field-divider) 80%, transparent);
    color: var(--field-ink);
    font-size: 12.5px;
    font-weight: 560;
    white-space: nowrap;
    flex: none;
  }

  .relay-node {
    border-color: color-mix(in srgb, var(--ui-accent) 60%, #77bf69);
    background: color-mix(in srgb, var(--ui-accent) 14%, var(--field-surface));
    box-shadow: 0 0 18px color-mix(in srgb, var(--ui-accent) 28%, transparent);
    color: var(--field-ink);
  }

  .link {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 1;
    min-width: 28px;
  }

  .line {
    flex: 1;
    height: 1.5px;
    background: color-mix(in srgb, var(--field-divider) 90%, transparent);
  }

  .link.active .line {
    background: linear-gradient(
      90deg,
      color-mix(in srgb, var(--ui-accent) 55%, transparent),
      color-mix(in srgb, #77bf69 65%, transparent)
    );
  }

  .link-label {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--field-secondary);
    white-space: nowrap;
  }

  .link-label.active {
    color: var(--field-ink);
  }

  .status-meta-strip {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
    margin-top: 12px;
    padding: 10px 14px;
    border-radius: 12px;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-subtle);
  }

  .status-meta-item {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .status-meta-label {
    font-size: 12px;
    font-weight: 560;
    color: var(--field-secondary);
    white-space: nowrap;
  }

  .status-meta-value {
    font-size: 12.5px;
    font-weight: 560;
    color: var(--field-ink);
  }

  .inline-notice {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    width: fit-content;
    margin-top: 12px;
    padding: 6px 10px;
  }

  .inline-notice.amber {
    background: color-mix(in srgb, #ffc047 10%, var(--field-mist));
  }
</style>
