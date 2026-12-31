<script lang="ts">
  import { FieldBadge } from '@freeborn-labs/field';
  import { ChevronRight, FileKey, Send, X } from '@lucide/svelte';
  import type { StatusReport } from '../../electron/types';
  import InfoTip from './InfoTip.svelte';

  interface Props {
    status: StatusReport | null;
    daemonOffline: boolean;
    initialPeerId?: string | null;
    onNotify: (msg: string) => void;
  }

  interface SendLogEntry {
    id: number;
    time: string;
    peerId: string;
    messagePreview: string;
    ok: boolean;
    detail: string;
  }

  let { status, daemonOffline, initialPeerId = null, onNotify }: Props = $props();

  let peerId = $state('');

  $effect(() => {
    if (initialPeerId) {
      peerId = initialPeerId;
    }
  });
  let message = $state('');
  let address = $state('');
  let serverName = $state('');
  let certPem = $state('');
  let certFileName = $state<string | null>(null);
  let showPastePem = $state(false);
  let sending = $state(false);
  let formError = $state<string | null>(null);
  let log = $state<SendLogEntry[]>([]);
  let nextLogId = 1;

  const encoder = new TextEncoder();
  const pairedPeers = $derived(status?.paired_peers ?? []);
  const normalizedPeerId = $derived(peerId.trim().toLowerCase());
  const peerIdValid = $derived(/^[0-9a-f]{64}$/.test(normalizedPeerId));
  const selectedPairedPeer = $derived(pairedPeers.includes(normalizedPeerId) ? normalizedPeerId : '');
  const relayActive = $derived(status?.relay_enabled === true);
  const messageBytes = $derived(encoder.encode(message).length);
  const pemHasMarkers = $derived(
    !certPem.trim() ||
      (certPem.includes('-----BEGIN CERTIFICATE-----') &&
        certPem.includes('-----END CERTIFICATE-----'))
  );
  const pemAreaOpen = $derived(showPastePem || certPem.trim().length > 0);

  function handleSelectPeer(event: Event) {
    const value = (event.currentTarget as HTMLSelectElement).value;
    if (value) {
      peerId = value;
    }
  }

  async function handlePickCert() {
    if (!window.mesh) return;
    formError = null;
    const res = await window.mesh.pickCertFile();
    if (!res.ok) {
      formError = res.error || 'Could not load certificate file.';
      onNotify(formError);
      return;
    }
    if (res.data) {
      certPem = res.data.content;
      certFileName = `${res.data.name} (${res.data.bytes} B)`;
      onNotify(`Loaded ${res.data.name}`);
    }
  }

  function clearCert() {
    certPem = '';
    certFileName = null;
    showPastePem = false;
  }

  async function handleSend(event: SubmitEvent) {
    event.preventDefault();
    formError = null;

    if (!window.mesh) {
      formError = 'Desktop IPC bridge unavailable.';
      return;
    }
    if (!peerIdValid) {
      formError = 'Peer ID must be 64 hex characters.';
      return;
    }
    if (!message.trim()) {
      formError = 'Message cannot be empty.';
      return;
    }
    if (!relayActive && !pemHasMarkers) {
      formError = 'PEM must include BEGIN and END CERTIFICATE markers.';
      return;
    }

    sending = true;
    try {
      const res = await window.mesh.sendMessage({
        peer_id: normalizedPeerId,
        message,
        address: relayActive ? undefined : address.trim() || undefined,
        server_name: relayActive ? undefined : serverName.trim() || undefined,
        peer_certificate_pem: relayActive ? undefined : certPem.trim() || undefined
      });

      const entry: SendLogEntry = {
        id: nextLogId++,
        time: new Date().toLocaleTimeString(),
        peerId: normalizedPeerId,
        messagePreview: message.length > 72 ? `${message.slice(0, 72)}…` : message,
        ok: res.ok,
        detail: res.ok ? res.data || 'Sent.' : res.error || 'Send failed.'
      };
      log = [entry, ...log];

      if (res.ok) {
        message = '';
        onNotify('Message sent.');
      } else {
        formError = res.error || 'Send failed.';
        onNotify(formError);
      }
    } finally {
      sending = false;
    }
  }
</script>

<section class="surface-card">
  <div class="card-head" style="align-items:center;">
    <h2 class="card-title">New Message</h2>
    {#if relayActive}
      <div class="relay-pill-row">
        <FieldBadge label="Relay · fail-closed" tone="blue" />
        <InfoTip
          text="Direct endpoint and TLS cert fields are omitted while relay mode is enabled."
          label="Relay routing info"
          position="right"
        />
      </div>
    {/if}
  </div>

  <form onsubmit={handleSend} class="send-form">
    <div class="ui-field">
      <div class="ui-label-row">
        <label class="ui-label" for="send-peer-id">Recipient</label>
        <span class={['mono', 'field-hint', { valid: peerIdValid }]}>
          {normalizedPeerId.length} / 64
        </span>
      </div>

      {#if pairedPeers.length > 0}
        <select
          id="send-peer-select"
          class="ui-select mono"
          aria-label="Select paired peer"
          value={selectedPairedPeer}
          onchange={handleSelectPeer}
          disabled={sending || daemonOffline}
        >
          <option value="">Select paired peer…</option>
          {#each pairedPeers as peer (peer)}
            <option value={peer}>{peer}</option>
          {/each}
        </select>
      {/if}

      <input
        id="send-peer-id"
        class="ui-input mono"
        type="text"
        placeholder="Recipient Peer ID (64 hex)..."
        bind:value={peerId}
        disabled={sending || daemonOffline}
        maxlength={64}
        autocomplete="off"
        spellcheck="false"
      />
      {#if peerId.trim() && !peerIdValid}
        <span class="field-err">Must be 64 hex characters.</span>
      {/if}
    </div>

    <div class="ui-field">
      <div class="ui-label-row">
        <label class="ui-label" for="send-message">Message</label>
        <span class="mono field-hint">{messageBytes} B</span>
      </div>
      <textarea
        id="send-message"
        class="ui-textarea"
        placeholder="Write message…"
        bind:value={message}
        disabled={sending || daemonOffline}
      ></textarea>
    </div>

    {#if !relayActive}
      <div class="ui-field">
        <div class="cert-bar">
          <div class="cert-bar-label">
            <FileKey size={15} aria-hidden="true" />
            <span>TLS Certificate (.pem)</span>
            {#if certFileName}
              <span class="meta-pill">{certFileName}</span>
            {:else if certPem.trim()}
              <span class="meta-pill">PEM loaded</span>
            {/if}
          </div>
          <div class="cert-bar-actions">
            {#if certPem.trim() || certFileName}
              <button
                type="button"
                class="ui-btn ui-btn-ghost ui-btn-sm"
                onclick={clearCert}
                disabled={sending}
                aria-label="Clear certificate"
              >
                <X size={13} aria-hidden="true" />
                Clear
              </button>
            {/if}
            <button
              type="button"
              class="ui-btn ui-btn-secondary ui-btn-sm"
              onclick={() => (showPastePem = !showPastePem)}
              disabled={sending || daemonOffline}
            >
              {pemAreaOpen && !certFileName ? 'Hide PEM' : 'Paste PEM'}
            </button>
            <button
              type="button"
              class="ui-btn ui-btn-secondary ui-btn-sm"
              onclick={handlePickCert}
              disabled={sending || daemonOffline}
            >
              Browse
            </button>
          </div>
        </div>

        {#if pemAreaOpen}
          <textarea
            id="send-cert-pem"
            class="ui-textarea mono cert-textarea"
            aria-label="Pinned peer TLS certificate PEM"
            placeholder="-----BEGIN CERTIFICATE-----&#10;…&#10;-----END CERTIFICATE-----"
            bind:value={certPem}
            disabled={sending || daemonOffline}
            spellcheck="false"
          ></textarea>
          {#if !pemHasMarkers}
            <span class="field-err">Include BEGIN and END CERTIFICATE markers.</span>
          {/if}
        {/if}
      </div>

      <details class="disclosure">
        <summary class="disclosure-summary">
          <span>Advanced Network Options</span>
          <span class="disclosure-chevron">
            <ChevronRight size={15} aria-hidden="true" />
          </span>
        </summary>
        <div class="disclosure-body">
          <div class="grid-2">
            <div class="ui-field">
              <label class="ui-label" for="send-endpoint">Endpoint Address</label>
              <input
                id="send-endpoint"
                class="ui-input mono"
                type="text"
                placeholder="127.0.0.1:4433"
                bind:value={address}
                disabled={sending || daemonOffline}
                autocomplete="off"
                spellcheck="false"
              />
            </div>
            <div class="ui-field">
              <label class="ui-label" for="send-sni">Server Name (SNI)</label>
              <input
                id="send-sni"
                class="ui-input mono"
                type="text"
                placeholder="peer.test"
                bind:value={serverName}
                disabled={sending || daemonOffline}
                autocomplete="off"
                spellcheck="false"
              />
            </div>
          </div>
        </div>
      </details>
    {/if}

    {#if formError}
      <div class="surface-inset inline-feedback">
        <FieldBadge label="Error" tone="red" />
        <span class="card-desc">{formError}</span>
      </div>
    {/if}

    <div class="form-actions">
      <button
        type="submit"
        class="ui-btn ui-btn-primary"
        disabled={sending || daemonOffline || !peerIdValid || !message.trim() || (!relayActive && !pemHasMarkers)}
      >
        <Send size={14} aria-hidden="true" />
        {sending ? 'Sending…' : 'Send Message'}
      </button>
    </div>
  </form>
</section>

{#if log.length > 0}
  <section class="surface-card">
    <div class="card-head" style="align-items:center;">
      <h2 class="card-title">Recent ({log.length})</h2>
      <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => (log = [])}>
        Clear
      </button>
    </div>

    <div class="row-list">
      {#each log as entry (entry.id)}
        <div class="row-item" style="align-items:flex-start;">
          <div style="min-width:0; flex:1;">
            <div class="log-meta">
              <FieldBadge label={entry.ok ? 'Sent' : 'Error'} tone={entry.ok ? 'green' : 'red'} />
              <span class="field-hint">{entry.time}</span>
              <span class="mono field-hint">{entry.peerId.slice(0, 12)}…</span>
            </div>
            <div class="log-preview">{entry.messagePreview}</div>
            <div class="field-hint" style="word-break:break-word;">{entry.detail}</div>
          </div>
        </div>
      {/each}
    </div>
  </section>
{/if}

<style>
  .send-form {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .relay-pill-row {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .valid {
    color: #77bf69;
  }

  .cert-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 9px 12px;
    border-radius: 12px;
    background: color-mix(in srgb, var(--field-mist) 52%, transparent);
    border: 1px solid color-mix(in srgb, var(--field-divider) 68%, transparent);
    flex-wrap: wrap;
  }

  .cert-bar-label {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    font-weight: 560;
    color: var(--field-ink);
    min-width: 0;
  }

  .cert-bar-actions {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }

  .cert-textarea {
    margin-top: 2px;
  }

  .disclosure-body {
    padding: 12px 14px 14px;
    border-top: 1px solid color-mix(in srgb, var(--field-divider) 55%, transparent);
  }

  .inline-feedback {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .form-actions {
    display: flex;
    justify-content: flex-end;
    padding-top: 2px;
  }

  .log-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 4px;
  }

  .log-preview {
    font-size: 13px;
  }
</style>
