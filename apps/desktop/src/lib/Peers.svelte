<script lang="ts">
  import { FieldBadge, FieldSwitch } from '@freeborn-labs/field';
  import {
    Check,
    ChevronDown,
    ClipboardPaste,
    Copy,
    Laptop,
    Network,
    Pencil,
    Send,
    Trash2,
    Wifi,
    X
  } from '@lucide/svelte';
  import type { NearbyPeer, StatusReport } from '../../electron/types';
  import InfoTip from './InfoTip.svelte';
  import {
    buildInviteUri,
    buildQrMatrix,
    encodeBech32mPeerId,
    formatShortPeerId,
    generatePakeCode,
    parsePairingInput
  } from './pairing';

  interface Props {
    status: StatusReport | null;
    daemonOffline: boolean;
    shareOpen?: boolean;
    onRefresh: () => Promise<void>;
    onCopy: (text: string, label: string) => void;
    onNotify: (msg: string) => void;
    onSendToPeer: (peerId: string) => void;
  }

  let {
    status,
    daemonOffline,
    shareOpen = $bindable(false),
    onRefresh,
    onCopy,
    onNotify,
    onSendToPeer
  }: Props = $props();

  const PETNAME_KEY = 'freeborn-mesh-petnames';

  function loadPetnames(): Record<string, string> {
    if (typeof localStorage === 'undefined') return {};
    try {
      const raw = localStorage.getItem(PETNAME_KEY);
      if (raw) return JSON.parse(raw) as Record<string, string>;
    } catch {
      // ignore storage errors
    }
    return {};
  }

  let rawInput = $state('');
  let submitting = $state(false);
  let submitError = $state<string | null>(null);
  let petnames = $state<Record<string, string>>(loadPetnames());
  let editingPeer = $state<string | null>(null);
  let editDraft = $state('');
  let copiedPeer = $state<string | null>(null);
  let confirmRemove = $state<string | null>(null);

  // Nearby on LAN discovery state
  let discoverable = $state(false);
  let nearbyPeers = $state<NearbyPeer[]>([]);
  let confirmingNearby = $state<NearbyPeer | null>(null);

  function lanConfirmCode(peerId: string): string {
    const a = localPeerHex || 'local';
    const ordered = [a, peerId].sort().join(':');
    let h = 2166136261;
    for (let i = 0; i < ordered.length; i++) {
      h ^= ordered.charCodeAt(i);
      h = Math.imul(h, 16777619);
    }
    const n = (h >>> 0) % 1000000;
    const s = String(n).padStart(6, '0');
    return `${s.slice(0, 3)}-${s.slice(3)}`;
  }

  async function pollNearby() {
    if (!window.mesh || !discoverable) return;
    const res = await window.mesh.getNearbyPeers();
    if (res.ok && res.data) {
      const pairedSet = new Set(peers ?? []);
      nearbyPeers = res.data.filter((p) => !pairedSet.has(p.peer_id));
    }
  }

  $effect(() => {
    const on = discoverable;
    if (!window.mesh) return;
    void window.mesh.setDiscoverable(on).then((res) => {
      if (!res.ok && on) {
        onNotify(res.error || 'Could not enable LAN discovery.');
      }
      if (on) void pollNearby();
      else nearbyPeers = [];
    });
    if (!on) return;
    const timer = setInterval(() => void pollNearby(), 3000);
    return () => clearInterval(timer);
  });

  async function confirmPairNearby(peer: NearbyPeer) {
    confirmingNearby = null;
    if (!window.mesh) return;
    const res = await window.mesh.pairPeer(peer.peer_id);
    if (res.ok) {
      if (peer.name && peer.name !== 'Mesh Device') {
        petnames = { ...petnames, [peer.peer_id]: peer.name };
      }
      nearbyPeers = nearbyPeers.filter((p) => p.peer_id !== peer.peer_id);
      onNotify('Device paired');
      await onRefresh();
    } else {
      onNotify(res.error || 'Pair failed.');
    }
  }

  // Share My Device modal state
  let pakeCode = $state(generatePakeCode());
  let pakeSeconds = $state(180);
  let showRawHex = $state(false);
  let copiedShare = $state<'pake' | 'invite' | 'hex' | null>(null);

  $effect(() => {
    try {
      localStorage.setItem(PETNAME_KEY, JSON.stringify(petnames));
    } catch {
      // ignore
    }
  });

  $effect(() => {
    if (!shareOpen) return;
    pakeCode = generatePakeCode();
    pakeSeconds = 180;
    showRawHex = false;
    const handleKeydown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        shareOpen = false;
      }
    };
    window.addEventListener('keydown', handleKeydown);
    const timer = setInterval(() => {
      if (pakeSeconds <= 1) {
        pakeCode = generatePakeCode();
        pakeSeconds = 180;
      } else {
        pakeSeconds -= 1;
      }
    }, 1000);
    return () => {
      clearInterval(timer);
      window.removeEventListener('keydown', handleKeydown);
    };
  });

  const parsed = $derived(parsePairingInput(rawInput));
  const policyManaged = $derived(status?.policy_managed === true);
  const peers = $derived(status?.paired_peers ?? null);
  const routes = $derived(status?.tun_peer_routes ?? []);
  const peerCount = $derived(peers ? peers.length : (status?.paired_peer_count ?? 0));
  const relayEnabled = $derived(status?.relay_enabled === true);

  const localPeerHex = $derived(status?.peer_id ?? '');
  const localBech32 = $derived(localPeerHex ? (encodeBech32mPeerId(localPeerHex) ?? localPeerHex) : null);
  const inviteUri = $derived(localPeerHex ? buildInviteUri(localPeerHex, 'This Device') : '');
  const qrMatrix = $derived(inviteUri ? buildQrMatrix(inviteUri) : null);
  const countdownText = $derived(
    `${Math.floor(pakeSeconds / 60)}:${String(pakeSeconds % 60).padStart(2, '0')}`
  );

  function peerRoute(peerId: string): string | null {
    const match = routes.find((route) => route.toLowerCase().includes(peerId.toLowerCase()));
    if (!match) return null;
    return match.split(/\s+/)[0] || 'TUN route';
  }

  function peerStatus(peerId: string): { label: string; tone: 'green' | 'blue' | 'neutral' } {
    if (daemonOffline) return { label: 'Offline', tone: 'neutral' };
    if (peerRoute(peerId)) {
      return relayEnabled
        ? { label: 'Relayed', tone: 'blue' }
        : { label: 'Online · Direct', tone: 'green' };
    }
    return { label: 'Offline', tone: 'neutral' };
  }

  function hasCustomPetname(peerId: string): boolean {
    return Boolean(petnames[peerId]?.trim());
  }

  function peerDisplayName(peerId: string): string {
    return petnames[peerId]?.trim() || formatShortPeerId(peerId);
  }

  function startRename(peerId: string) {
    editingPeer = peerId;
    editDraft = petnames[peerId] ?? '';
  }

  function saveRename(peerId: string) {
    const next = editDraft.trim();
    if (next) {
      petnames = { ...petnames, [peerId]: next };
    } else {
      const copy = { ...petnames };
      delete copy[peerId];
      petnames = copy;
    }
    editingPeer = null;
  }

  function handleCopyPeer(peerId: string) {
    onCopy(encodeBech32mPeerId(peerId) ?? peerId, 'Peer ID');
    copiedPeer = peerId;
    setTimeout(() => {
      if (copiedPeer === peerId) copiedPeer = null;
    }, 1800);
  }

  function handleCopyShare(kind: 'pake' | 'invite' | 'hex', value: string, label: string) {
    onCopy(value, label);
    copiedShare = kind;
    setTimeout(() => {
      if (copiedShare === kind) copiedShare = null;
    }, 1800);
  }

  async function handlePaste() {
    submitError = null;
    try {
      const text = await navigator.clipboard.readText();
      if (text) rawInput = text.trim();
    } catch {
      onNotify('Clipboard unavailable.');
    }
  }

  async function handlePair(event: SubmitEvent) {
    event.preventDefault();
    submitError = null;

    if (!window.mesh) {
      submitError = 'IPC bridge unavailable.';
      return;
    }
    if (!parsed.valid) {
      submitError = parsed.error || 'Enter a valid pairing code or Peer ID.';
      return;
    }
    if (parsed.kind === 'pake') {
      submitError = 'PAKE handshake requires daemon SPAKE2/CPace support.';
      onNotify('PAKE pairing is not enabled on this daemon yet.');
      return;
    }

    const targetPeerId = parsed.peerId;
    const aliasFromInvite = parsed.kind === 'invite' ? parsed.alias : null;

    submitting = true;
    try {
      const res = await window.mesh.pairPeer(targetPeerId);
      if (res.ok) {
        if (aliasFromInvite) {
          petnames = { ...petnames, [targetPeerId]: aliasFromInvite };
        }
        rawInput = '';
        onNotify('Device paired');
        await onRefresh();
      } else {
        submitError = res.error || 'Pair failed.';
        onNotify(submitError);
      }
    } finally {
      submitting = false;
    }
  }

  async function handleRemovePeer(peerId: string) {
    confirmRemove = null;
    if (!window.mesh) {
      onNotify('IPC bridge unavailable.');
      return;
    }
    const res = await window.mesh.unpairPeer(peerId);
    if (res.ok) {
      if (petnames[peerId]) {
        const copy = { ...petnames };
        delete copy[peerId];
        petnames = copy;
      }
      onNotify('Device removed');
      await onRefresh();
    } else {
      onNotify(res.error || 'Could not remove device.');
    }
  }
</script>

<div class="peers-layout">
  <!-- Main Column -->
  <div class="peers-main">
    <section class="surface-card">
      <div class="title-with-tip">
        <h2 class="card-title pair-title">Pair Device</h2>
        <InfoTip
          text="Paste a 1-time PAKE code, freeborn:// invite link, checksummed fb1... Peer ID, or legacy 64-char hex."
          label="Supported pairing formats"
          position="right"
        />
      </div>

      <form onsubmit={handlePair} class="pair-form">
        <div class="pair-row">
          <div class="input-wrap">
            <input
              id="pair-peer-id"
              class="ui-input mono pair-input"
              type="text"
              placeholder="Enter PAKE code, invite link, or Peer ID..."
              bind:value={rawInput}
              disabled={policyManaged || submitting || daemonOffline}
              autocomplete="off"
              spellcheck="false"
              aria-label="Pairing code, invite link, or Peer ID"
            />
            {#if parsed.badge}
              <span class={['format-badge', parsed.valid && 'valid']}>
                {parsed.badge}
              </span>
            {/if}
          </div>

          <button
            type="button"
            class="ui-btn ui-btn-secondary pair-btn"
            onclick={handlePaste}
            disabled={policyManaged || submitting || daemonOffline}
          >
            <ClipboardPaste size={14} aria-hidden="true" />
            Paste
          </button>

          <button
            type="submit"
            class="ui-btn ui-btn-primary pair-btn"
            disabled={!parsed.valid || policyManaged || submitting || daemonOffline}
          >
            {submitting ? 'Pairing…' : 'Pair'}
          </button>
        </div>

        {#if parsed.kind === 'invalid' && parsed.error}
          <span class="field-err">{parsed.error}</span>
        {:else if parsed.kind === 'invite' && parsed.alias}
          <span class="invite-hint">Will save nickname as <strong>{parsed.alias}</strong></span>
        {/if}

        {#if submitError}
          <div class="feedback-line">
            <FieldBadge label="Error" tone="red" />
            <span class="card-desc">{submitError}</span>
          </div>
        {/if}
      </form>
    </section>

    <div class="list-header">
      <h2 class="section-heading">Paired Devices</h2>
      <span class="meta-pill count-pill">{peerCount}</span>
      {#if policyManaged}
        <span class="meta-pill">Policy managed</span>
      {/if}
    </div>

    <section class="surface-card list-card">
      {#if daemonOffline}
        <div class="peers-empty">
          <p class="empty-copy">Daemon offline.</p>
        </div>
      {:else if peers === null}
        <div class="peers-empty">
          <p class="empty-copy">
            {#if (status?.paired_peer_count ?? 0) > 0}
              {status?.paired_peer_count} paired via legacy status.
            {:else}
              No paired devices yet. Enter a code, invite link, or Peer ID above.
            {/if}
          </p>
        </div>
      {:else if peers.length === 0}
        <div class="peers-empty">
          <div class="empty-icon-stack" aria-hidden="true">
            <span class="empty-ring">
              <Network size={20} />
            </span>
            <span class="empty-node">
              <Laptop size={12} />
            </span>
          </div>
          <p class="empty-copy">No paired devices yet. Enter a code, invite link, or Peer ID above.</p>
        </div>
      {:else}
        <div class="device-list">
          {#each peers as peer (peer)}
            <div class="device-row">
              <div class="device-icon-wrap" aria-hidden="true">
                <Laptop size={17} />
              </div>

              <div class="device-meta">
                <div class="device-name-row">
                  {#if editingPeer === peer}
                    <input
                      class="ui-input rename-input"
                      type="text"
                      bind:value={editDraft}
                      placeholder="Device nickname"
                      onkeydown={(e) => {
                        if (e.key === 'Enter') saveRename(peer);
                        if (e.key === 'Escape') editingPeer = null;
                      }}
                      onblur={() => saveRename(peer)}
                    />
                  {:else}
                    <span class={['device-name', { mono: !hasCustomPetname(peer) }]} title={peer}>
                      {peerDisplayName(peer)}
                    </span>
                    <button
                      type="button"
                      class="icon-action"
                      title="Rename device"
                      aria-label="Rename device"
                      onclick={() => startRename(peer)}
                    >
                      <Pencil size={12} aria-hidden="true" />
                    </button>
                  {/if}
                  <FieldBadge label={peerStatus(peer).label} tone={peerStatus(peer).tone} />
                </div>
                {#if hasCustomPetname(peer)}
                  <div class="mono device-id" title={peer}>{formatShortPeerId(peer)}</div>
                {/if}
              </div>

              <div class="device-actions">
                <button
                  type="button"
                  class="ui-btn ui-btn-secondary ui-btn-sm"
                  onclick={() => onSendToPeer(peer)}
                >
                  <Send size={12} aria-hidden="true" />
                  Send
                </button>
                <button
                  type="button"
                  class="ui-btn ui-btn-ghost ui-btn-sm icon-only-btn"
                  title={copiedPeer === peer ? 'Copied' : 'Copy Peer ID'}
                  aria-label="Copy Peer ID"
                  onclick={() => handleCopyPeer(peer)}
                >
                  {#if copiedPeer === peer}
                    <Check size={14} aria-hidden="true" />
                  {:else}
                    <Copy size={14} aria-hidden="true" />
                  {/if}
                </button>
                {#if confirmRemove === peer}
                  <button
                    type="button"
                    class="ui-btn ui-btn-secondary ui-btn-sm danger-btn"
                    onclick={() => handleRemovePeer(peer)}
                  >
                    Confirm
                  </button>
                  <button
                    type="button"
                    class="ui-btn ui-btn-ghost ui-btn-sm icon-only-btn"
                    aria-label="Cancel remove"
                    onclick={() => (confirmRemove = null)}
                  >
                    <X size={14} aria-hidden="true" />
                  </button>
                {:else}
                  <button
                    type="button"
                    class="ui-btn ui-btn-ghost ui-btn-sm icon-only-btn"
                    title="Remove device"
                    aria-label="Remove device"
                    onclick={() => (confirmRemove = peer)}
                  >
                    <Trash2 size={14} aria-hidden="true" />
                  </button>
                {/if}
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </section>
  </div>

  <!-- Right Column: Nearby on LAN -->
  <aside class="peers-side">
    <section class="surface-card nearby-card">
      <div class="nearby-head">
        <div class="nearby-title-wrap">
          <Wifi size={15} aria-hidden="true" />
          <h2 class="card-title nearby-title">Nearby on LAN</h2>
        </div>
      </div>

      <div class="nearby-toggle-row">
        <FieldSwitch bind:checked={discoverable} label="Discoverable" />
      </div>

      <div class="nearby-body">
        {#if !discoverable}
          <p class="nearby-state">Local discovery is off.</p>
        {:else if confirmingNearby}
          <div class="lan-confirm">
            <span class="share-label">Confirm matching code with {confirmingNearby.name}</span>
            <code class="mono lan-code">{lanConfirmCode(confirmingNearby.peer_id)}</code>
            <div class="lan-confirm-actions">
              <button
                type="button"
                class="ui-btn ui-btn-secondary ui-btn-sm"
                onclick={() => (confirmingNearby = null)}
              >
                Cancel
              </button>
              <button
                type="button"
                class="ui-btn ui-btn-primary ui-btn-sm"
                onclick={() => confirmPairNearby(confirmingNearby!)}
              >
                Codes match
              </button>
            </div>
          </div>
        {:else if nearbyPeers.length === 0}
          <p class="nearby-state">No nearby Mesh devices found.</p>
          <span class="nearby-hint">Listening on local Wi-Fi (239.255.77.83:44339).</span>
        {:else}
          <div class="nearby-list">
            {#each nearbyPeers as np (np.peer_id)}
              <div class="nearby-row">
                <div class="nearby-meta">
                  <span class="nearby-name">{np.name}</span>
                  <span class="nearby-sub">Local Wi-Fi · {np.addr}</span>
                </div>
                <button
                  type="button"
                  class="ui-btn ui-btn-primary ui-btn-sm"
                  disabled={policyManaged || daemonOffline}
                  onclick={() => (confirmingNearby = np)}
                >
                  Pair
                </button>
              </div>
            {/each}
          </div>
        {/if}
      </div>
    </section>
  </aside>
</div>

<!-- Share My Device Modal -->
{#if shareOpen}
  <div
    class="modal-backdrop"
    role="presentation"
    onclick={(e) => {
      if (e.target === e.currentTarget) shareOpen = false;
    }}
  >
    <div
      class="surface-card share-modal"
      role="dialog"
      aria-modal="true"
      aria-label="Share My Device"
    >
      <div class="modal-head">
        <h2 class="card-title">Share My Device</h2>
        <button
          type="button"
          class="ui-btn ui-btn-ghost ui-btn-sm icon-only-btn"
          aria-label="Close"
          onclick={() => (shareOpen = false)}
        >
          <X size={16} aria-hidden="true" />
        </button>
      </div>

      <!-- 1-Time PAKE Code -->
      <div class="share-block">
        <div class="share-label-row">
          <span class="share-label">One-time PAKE code</span>
          <span class="mono share-timer">{countdownText}</span>
        </div>
        <div class="pake-row">
          <code class="mono pake-code">{pakeCode}</code>
          <button
            type="button"
            class="ui-btn ui-btn-secondary ui-btn-sm"
            style="padding:0; width:30px; min-width:30px;"
            title={copiedShare === 'pake' ? 'Copied' : 'Copy PAKE code'}
            aria-label={copiedShare === 'pake' ? 'Copied' : 'Copy PAKE code'}
            onclick={() => handleCopyShare('pake', pakeCode, 'PAKE code')}
          >
            {#if copiedShare === 'pake'}
              <Check size={13} aria-hidden="true" />
            {:else}
              <Copy size={13} aria-hidden="true" />
            {/if}
          </button>
        </div>
      </div>

      <!-- QR + Invite Link -->
      {#if qrMatrix && localBech32}
        <div class="share-qr-row">
          <svg
            class="qr-svg"
            viewBox={`0 0 ${qrMatrix.length} ${qrMatrix.length}`}
            shape-rendering="crispEdges"
            role="img"
            aria-label="Invite QR code"
          >
            <rect width={qrMatrix.length} height={qrMatrix.length} fill="#ffffff" />
            {#each qrMatrix as row, r}
              {#each row as cell, c}
                {#if cell}
                  <rect x={c} y={r} width="1" height="1" fill="#111111" />
                {/if}
              {/each}
            {/each}
          </svg>
          <div class="share-qr-actions">
            <p class="card-desc">Scan from another Mesh device or share the invite link.</p>
            <button
              type="button"
              class="ui-btn ui-btn-primary ui-btn-sm"
              onclick={() => handleCopyShare('invite', inviteUri, 'Invite link')}
            >
              {#if copiedShare === 'invite'}
                <Check size={12} aria-hidden="true" />
                Copied
              {:else}
                <Copy size={12} aria-hidden="true" />
                Copy Invite Link
              {/if}
            </button>
          </div>
        </div>

        <button
          type="button"
          class="disclosure-btn"
          onclick={() => (showRawHex = !showRawHex)}
          aria-expanded={showRawHex}
        >
          <span>Peer ID / Raw Hex</span>
          <ChevronDown size={14} class={['chev', showRawHex && 'open']} aria-hidden="true" />
        </button>

        {#if showRawHex}
          <div class="raw-hex-box">
            <code class="mono raw-hex-text">{localPeerHex}</code>
            <button
              type="button"
              class="ui-btn ui-btn-ghost ui-btn-sm icon-only-btn"
              aria-label="Copy raw hex"
              onclick={() => handleCopyShare('hex', localPeerHex, 'Raw hex Peer ID')}
            >
              {#if copiedShare === 'hex'}
                <Check size={13} aria-hidden="true" />
              {:else}
                <Copy size={13} aria-hidden="true" />
              {/if}
            </button>
          </div>
        {/if}
      {:else}
        <div class="surface-inset share-unconfigured">
          <p class="card-desc">
            Local Peer Identity is not configured on <code class="mono">freeborn-meshd</code> yet.
            Set <code class="mono">FREEBORN_MESH_IDENTITY_SEED</code> to generate a shareable QR code and invite link.
          </p>
        </div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .peers-layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 300px;
    gap: 20px;
    align-items: start;
    min-width: 0;
  }

  @media (max-width: 960px) {
    .peers-layout {
      grid-template-columns: minmax(0, 1fr);
    }
  }

  .peers-main {
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-width: 0;
  }

  .peers-side {
    min-width: 0;
  }

  .title-with-tip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin-bottom: 12px;
  }

  .pair-title {
    margin-bottom: 0;
  }

  .pair-form {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .pair-row {
    display: flex;
    align-items: stretch;
    gap: 8px;
    min-width: 0;
  }

  @media (max-width: 640px) {
    .pair-row {
      flex-wrap: wrap;
    }

    .input-wrap {
      flex: 1 1 100%;
    }
  }

  .input-wrap {
    position: relative;
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    align-items: center;
  }

  .pair-input {
    padding-right: 92px;
    min-height: 38px;
  }

  .pair-btn {
    min-height: 38px;
  }

  .format-badge {
    position: absolute;
    right: 10px;
    font-family: var(--font-mono);
    font-size: 10.5px;
    font-weight: 560;
    padding: 3px 8px;
    border-radius: 999px;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    pointer-events: none;
    white-space: nowrap;
  }

  .format-badge.valid {
    color: var(--success);
    border-color: color-mix(in srgb, var(--success) 45%, transparent);
  }

  .invite-hint {
    font-size: 12px;
    color: var(--text-secondary);
  }

  .feedback-line {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .list-header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 2px 0;
  }

  .section-heading {
    margin: 0;
    font-size: 13.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .count-pill {
    font-variant-numeric: tabular-nums;
  }

  .list-card {
    padding: 0;
    overflow: hidden;
  }

  .device-list {
    display: flex;
    flex-direction: column;
  }

  .device-row {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 14px 18px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .device-row:last-child {
    border-bottom: none;
  }

  .device-icon-wrap {
    width: 36px;
    height: 36px;
    flex: none;
    border-radius: 10px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-subtle);
    color: var(--text-primary);
  }

  .device-meta {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .device-name-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    font-size: 13px;
  }

  .device-name {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .rename-input {
    width: 150px;
    min-height: 26px;
    padding: 2px 8px;
    font-size: 12.5px;
  }

  .icon-action {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 22px;
    height: 22px;
    padding: 0;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .icon-action:hover {
    background: var(--bg-surface-2);
    color: var(--text-primary);
  }

  .device-id {
    font-size: 11.5px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .device-actions {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    flex: none;
  }

  .icon-only-btn {
    padding: 0 8px;
    min-width: 30px;
  }

  .danger-btn {
    color: #fa7667;
    border-color: rgba(250, 118, 103, 0.35);
  }

  .peers-empty {
    display: flex;
    flex-direction: row;
    align-items: center;
    justify-content: flex-start;
    gap: 12px;
    padding: 14px 18px;
    min-height: 66px;
    text-align: left;
  }

  .empty-icon-stack {
    position: relative;
    width: 36px;
    height: 36px;
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  .empty-ring {
    width: 36px;
    height: 36px;
    border-radius: 50%;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: color-mix(in srgb, var(--ui-accent) 14%, transparent);
    color: var(--field-focus, #6eb6ff);
  }

  .empty-node {
    display: none;
  }

  .empty-copy {
    margin: 0;
    font-size: 13px;
    color: var(--text-secondary);
  }

  /* Nearby on LAN */
  .nearby-card {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .nearby-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .nearby-title-wrap {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    color: var(--text-primary);
  }

  .nearby-title {
    margin: 0;
  }

  .nearby-toggle-row {
    padding: 8px 14px;
    border-radius: 12px;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-subtle);
  }

  .nearby-toggle-row :global(button[role='switch']) {
    width: 100%;
  }

  .nearby-body {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 12px 4px 4px;
    text-align: center;
  }

  .nearby-state {
    margin: 0;
    font-size: 13px;
    color: var(--text-secondary);
  }

  .nearby-hint {
    font-size: 11px;
    color: var(--text-secondary);
    opacity: 0.75;
  }

  .nearby-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    text-align: left;
  }

  .nearby-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 10px;
    border-radius: 12px;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-subtle);
  }

  .nearby-meta {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }

  .nearby-name {
    font-size: 13px;
    font-weight: 590;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nearby-sub {
    font-size: 11px;
    color: var(--text-secondary);
  }

  .lan-confirm {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    padding: 10px;
    border-radius: 12px;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-subtle);
  }

  .lan-code {
    font-size: 20px;
    font-weight: 700;
    letter-spacing: 0.08em;
    color: var(--text-primary);
    font-variant-numeric: tabular-nums;
  }

  .lan-confirm-actions {
    display: flex;
    gap: 8px;
  }

  /* Share My Device Modal */
  .modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 90;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
    background: rgba(0, 0, 0, 0.58);
  }

  .share-modal {
    width: min(100%, 420px);
    display: flex;
    flex-direction: column;
    gap: 16px;
    background: var(--bg-surface-1);
    border: 1px solid var(--border-strong);
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.55);
  }

  .modal-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .share-block {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .share-label-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .share-label {
    font-size: 12px;
    font-weight: 560;
    color: var(--text-secondary);
  }

  .share-timer {
    font-size: 12px;
    color: var(--text-secondary);
    font-variant-numeric: tabular-nums;
  }

  .pake-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 10px 14px;
    border-radius: 12px;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-subtle);
  }

  .pake-code {
    font-size: 17px;
    font-weight: 600;
    letter-spacing: 0.02em;
    color: var(--text-primary);
  }

  .share-qr-row {
    display: flex;
    align-items: center;
    gap: 16px;
  }

  .qr-svg {
    width: 112px;
    height: 112px;
    flex: none;
    border-radius: 10px;
    padding: 6px;
    background: #ffffff;
  }

  .share-qr-actions {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
  }

  .disclosure-btn {
    display: flex;
    align-items: center;
    justify-content: space-between;
    width: 100%;
    padding: 8px 12px;
    border-radius: 10px;
    border: 1px solid var(--border-subtle);
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: 12.5px;
    cursor: pointer;
  }

  .disclosure-btn:hover {
    color: var(--text-primary);
    background: var(--bg-surface-2);
  }

  .disclosure-btn :global(.chev) {
    transition: transform 160ms ease;
  }

  .disclosure-btn :global(.chev.open) {
    transform: rotate(180deg);
  }

  .raw-hex-box {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 10px;
    border-radius: 10px;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-subtle);
  }

  .raw-hex-text {
    font-size: 11px;
    color: var(--text-secondary);
    word-break: break-all;
    flex: 1;
  }

  .share-unconfigured {
    padding: 12px;
  }
</style>
