<script lang="ts">
  import { FieldBadge, FieldSwitch } from '@freeborn-labs/field';
  import {
    ChevronRight,
    Copy,
    Laptop,
    Network,
    Plus,
    Radio,
    RefreshCw,
    ShieldCheck,
    Terminal
  } from '@lucide/svelte';
  import type { StatusReport } from './types';
  import InfoTip from './InfoTip.svelte';

  interface Props {
    status: StatusReport | null;
    loading: boolean;
    error: string | null;
    daemonOffline: boolean;
    socketPath: string;
    lastUpdated: Date | null;
    autoPoll: boolean;
    onRefresh: () => void;
    onOpenPeers: () => void;
    onCopy: (text: string, label: string) => void;
  }

  let {
    status,
    loading,
    error,
    daemonOffline,
    socketPath,
    lastUpdated,
    autoPoll = $bindable(),
    onRefresh,
    onOpenPeers,
    onCopy
  }: Props = $props();

  const peerCount = $derived(
    status?.paired_peers ? status.paired_peers.length : (status?.paired_peer_count ?? 0)
  );

  const shortPeerId = $derived.by(() => {
    const id = status?.peer_id;
    if (!id) return null;
    if (id.length <= 12) return id;
    return `${id.slice(0, 4)}…${id.slice(-4)}`;
  });

  const daemonState = $derived.by((): {
    label: string;
    tone: 'ok' | 'err' | 'warn' | 'idle';
    sub: string;
  } => {
    if (daemonOffline) {
      return { label: 'Offline', tone: 'err', sub: 'Unreachable' };
    }
    if (error) {
      return { label: 'Error', tone: 'warn', sub: 'Check failed' };
    }
    if (!status) {
      return { label: 'Connecting', tone: 'idle', sub: 'Waiting…' };
    }
    const raw = (status.state ?? '').trim().toLowerCase();
    const label =
      !raw || raw === 'daemon_ready' || raw === 'ready'
        ? 'Ready'
        : raw.replace(/_/g, ' ').replace(/^\w/, (c) => c.toUpperCase());
    const sub = lastUpdated
      ? `Updated ${lastUpdated.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}`
      : 'Connected';
    return { label, tone: 'ok', sub };
  });

  const daemonBadgeTone = $derived<'green' | 'gold' | 'red' | 'neutral'>(
    daemonState.tone === 'ok'
      ? 'green'
      : daemonState.tone === 'warn'
        ? 'gold'
        : daemonState.tone === 'err'
          ? 'red'
          : 'neutral'
  );

  const daemonTip = $derived.by(() => {
    const proto =
      status?.source === 'legacy_status'
        ? 'legacy'
        : status?.protocol_version !== null && status?.protocol_version !== undefined
          ? `v${status.protocol_version}`
          : 'v1';
    return `Socket: ${socketPath} · Protocol: ${proto}`;
  });

  const transportInfo = $derived.by((): { label: string; active: boolean; meta: string | null } => {
    if (daemonOffline || !status) {
      return { label: 'Not running', active: false, meta: null };
    }
    if (status.relay_enabled === true) {
      return { label: 'Relay', active: true, meta: 'Fail-closed' };
    }
    const session = (status.transport_session ?? '').trim().toLowerCase();
    if (session.startsWith('active')) {
      const count = status.sessions_active;
      return {
        label: status.quic_enabled === false ? 'Direct' : 'QUIC Direct',
        active: true,
        meta: count !== null && count !== undefined ? `${count} active` : null
      };
    }
    if (session.startsWith('inactive')) {
      return { label: 'Not running', active: false, meta: 'Idle' };
    }
    return { label: 'Not running', active: false, meta: null };
  });

  const pqTip = $derived(
    status?.last_negotiated_group
      ? `Negotiated group: ${status.last_negotiated_group}`
      : 'Requires hybrid X25519MLKEM768 key exchange.'
  );

  const tunActive = $derived(!daemonOffline && Boolean(status?.tun_address));
</script>

<div class="hero-grid">
  <!-- Card 1: Daemon -->
  <section class="surface-card hero-card">
    <div class="hero-top">
      <div class="hero-label">
        <span>Daemon</span>
        <InfoTip label="Daemon socket and protocol" text={daemonTip} position="right" />
      </div>
      {#if status?.policy_managed}
        <span class="meta-pill">Policy</span>
      {/if}
    </div>

    <div class="hero-body">
      <div class="daemon-status">
        <FieldBadge label={daemonState.label} tone={daemonBadgeTone} />
      </div>
      <div class="hero-sub">{daemonState.sub}</div>
    </div>

    <div class="hero-foot">
      {#if daemonOffline || error}
        <button
          type="button"
          class="ui-btn ui-btn-secondary ui-btn-sm"
          onclick={onRefresh}
          disabled={loading}
        >
          <RefreshCw size={12} aria-hidden="true" />
          Retry
        </button>
      {:else}
        <div class="autopoll-wrap">
          <FieldSwitch bind:checked={autoPoll} label="Auto-poll" superellipse={4} />
        </div>
      {/if}
    </div>
  </section>

  <!-- Card 2: Local Device -->
  <section class="surface-card hero-card">
    <div class="hero-top">
      <div class="hero-label">
        <Laptop size={13} aria-hidden="true" />
        <span>Local Device</span>
        {#if !status?.peer_id}
          <InfoTip
            label="Configure local identity"
            text="Set FREEBORN_MESH_IDENTITY_SEED on freeborn-meshd to configure."
            position="right"
          />
        {:else}
          <InfoTip
            label="About Local Peer ID"
            text="Ed25519 public identity reported by freeborn-meshd."
            position="right"
          />
        {/if}
      </div>
    </div>

    <div class="hero-body">
      {#if shortPeerId && status?.peer_id}
        <div class="hero-value mono" title={status.peer_id}>{shortPeerId}</div>
        <div class="hero-sub">Peer ID</div>
      {:else}
        <div class="hero-value muted">Not Setup</div>
        <div class="hero-sub">Identity missing</div>
      {/if}
    </div>

    <div class="hero-foot">
      {#if status?.peer_id}
        <button
          type="button"
          class="ui-btn ui-btn-secondary ui-btn-sm"
          style="padding:0; width:30px; min-width:30px;"
          title="Copy Local Peer ID"
          aria-label="Copy Local Peer ID"
          onclick={() => onCopy(status.peer_id!, 'Local Peer ID')}
        >
          <Copy size={13} aria-hidden="true" />
        </button>
      {:else}
        <span class="hero-foot-spacer"></span>
      {/if}
    </div>
  </section>

  <!-- Card 3: Network -->
  <section class="surface-card hero-card">
    <div class="hero-top">
      <div class="hero-label">
        <Network size={13} aria-hidden="true" />
        <span>Network</span>
      </div>
    </div>

    <div class="hero-body">
      <div class="hero-stat">
        <span class="hero-num">{peerCount}</span>
        <span class="hero-sub">Paired {peerCount === 1 ? 'Peer' : 'Peers'}</span>
      </div>
    </div>

    <div class="hero-foot">
      <button type="button" class="ui-btn ui-btn-primary ui-btn-sm" onclick={onOpenPeers}>
        <Plus size={13} aria-hidden="true" />
        Add Peer
      </button>
    </div>
  </section>
</div>

<div class="status-grid">
  <!-- Transport -->
  <section class="surface-card status-tile">
    <div class={['tile-icon', transportInfo.active && 'active']}>
      <Radio size={15} aria-hidden="true" />
    </div>
    <div class="tile-content">
      <div class="tile-label">Transport</div>
      <div class="tile-value-row">
        <span class={['tile-value', !transportInfo.active && 'muted']}>{transportInfo.label}</span>
        {#if transportInfo.meta}
          <span class="meta-pill">{transportInfo.meta}</span>
        {/if}
      </div>
    </div>
  </section>

  <!-- Security -->
  <section class="surface-card status-tile">
    <div class="tile-icon active">
      <ShieldCheck size={15} aria-hidden="true" />
    </div>
    <div class="tile-content">
      <div class="tile-label">
        <span>Security</span>
        <InfoTip label="Post-quantum key exchange" text={pqTip} position="right" />
      </div>
      <div class="tile-value-row">
        <span class="tile-value">Post-Quantum</span>
        <span class="meta-pill">X25519-MLKEM</span>
      </div>
    </div>
  </section>

  <!-- TUN Interface -->
  <section class="surface-card status-tile">
    <div class={['tile-icon', tunActive && 'active']}>
      <Network size={15} aria-hidden="true" />
    </div>
    <div class="tile-content">
      <div class="tile-label">TUN Interface</div>
      <div class="tile-value-row">
        <span class={['tile-value', !tunActive && 'muted']}>{tunActive ? 'Active' : 'Inactive'}</span>
        {#if tunActive && status?.tun_address}
          <span class="meta-pill mono">{status.tun_address}</span>
        {/if}
      </div>
    </div>
  </section>
</div>

{#if status?.raw_status}
  <details class="disclosure">
    <summary class="disclosure-summary">
      <span class="log-summary-left">
        <Terminal size={13} aria-hidden="true" />
        <span>Show Log</span>
      </span>
      <span class="disclosure-chevron" aria-hidden="true">
        <ChevronRight size={14} />
      </span>
    </summary>
    <div class="log-panel">
      <div class="log-toolbar">
        <button
          type="button"
          class="ui-btn ui-btn-secondary ui-btn-sm"
          style="padding:0; width:30px; min-width:30px;"
          title="Copy daemon log"
          aria-label="Copy daemon log"
          onclick={() => onCopy(status.raw_status!, 'Daemon log')}
        >
          <Copy size={13} aria-hidden="true" />
        </button>
      </div>
      <pre class="log-pre mono">{status.raw_status}</pre>
    </div>
  </details>
{/if}

<style>
  .hero-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 14px;
    min-width: 0;
  }

  .status-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 14px;
    min-width: 0;
  }

  @media (max-width: 720px) {
    .hero-grid,
    .status-grid {
      grid-template-columns: 1fr;
    }
  }

  .hero-card {
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    gap: 14px;
    padding: 18px 20px;
    min-height: 142px;
  }

  .hero-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .hero-label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    font-weight: 560;
    color: var(--field-secondary);
  }

  .hero-body {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .daemon-status {
    display: flex;
    align-items: center;
    font-size: 19px;
    font-weight: 650;
    letter-spacing: -0.024em;
    line-height: 1.25;
    color: var(--field-ink);
  }

  .hero-value {
    font-size: 19px;
    font-weight: 650;
    letter-spacing: -0.024em;
    line-height: 1.25;
    color: var(--field-ink);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .hero-value.mono {
    font-family: var(--font-mono);
    font-size: 16.5px;
    letter-spacing: -0.01em;
  }

  .hero-value.muted {
    color: var(--field-secondary);
  }

  .hero-stat {
    display: flex;
    align-items: baseline;
    gap: 8px;
  }

  .hero-num {
    font-size: 28px;
    font-weight: 680;
    letter-spacing: -0.03em;
    line-height: 1;
    color: var(--field-ink);
    font-variant-numeric: tabular-nums;
  }

  .hero-sub {
    font-size: 12px;
    color: var(--field-secondary);
  }

  .hero-foot {
    display: flex;
    align-items: center;
    min-height: 30px;
  }

  .hero-foot-spacer {
    height: 30px;
  }

  .autopoll-wrap {
    transform: scale(0.92);
    transform-origin: left center;
  }

  .status-tile {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 15px 16px;
  }

  .tile-icon {
    width: 34px;
    height: 34px;
    flex: none;
    border-radius: 10px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: color-mix(in srgb, var(--field-mist) 78%, transparent);
    color: var(--field-secondary);
  }

  .tile-icon.active {
    background: color-mix(in srgb, var(--ui-accent) 18%, transparent);
    color: var(--field-focus, #6eb6ff);
  }

  .tile-content {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .tile-label {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 11.5px;
    font-weight: 560;
    color: var(--field-secondary);
  }

  .tile-value-row {
    display: flex;
    align-items: center;
    gap: 7px;
    flex-wrap: wrap;
    min-width: 0;
  }

  .tile-value {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--field-ink);
    white-space: nowrap;
  }

  .tile-value.muted {
    color: var(--field-secondary);
    font-weight: 540;
  }

  .log-summary-left {
    display: inline-flex;
    align-items: center;
    gap: 7px;
  }

  .log-panel {
    position: relative;
    border-top: 1px solid color-mix(in srgb, var(--field-divider) 55%, transparent);
    background: color-mix(in srgb, var(--field-surface) 88%, #000000);
  }

  .log-toolbar {
    position: absolute;
    top: 8px;
    right: 10px;
    display: flex;
    justify-content: flex-end;
    background: transparent;
    user-select: none;
    z-index: 1;
  }

  .log-pre {
    margin: 0;
    padding: 12px 48px 14px 14px;
    font-size: 11.5px;
    line-height: 1.55;
    color: var(--field-secondary);
    white-space: pre-wrap;
    word-break: break-word;
    overflow-x: auto;
    max-height: 240px;
  }
</style>
