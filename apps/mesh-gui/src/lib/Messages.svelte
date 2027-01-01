<script lang="ts">
  import { meshApi } from './ipc';
  import { FieldBadge } from '@freeborn-labs/field';
  import ChatBubble, { type BubbleGroupPosition } from './ChatBubble.svelte';
  import {
    AlertTriangle,
    ArrowDown,
    ChevronLeft,
    Clock,
    FileKey,
    Laptop,
    Lock,
    Pencil,
    Plus,
    Send,
    SlidersHorizontal,
    Trash2,
    X,
    Zap
  } from '@lucide/svelte';
  import type {
    MessageStorageMode,
    StatusReport,
    StoredMessage
  } from './types';
  import { formatShortPeerId, parsePairingInput } from './pairing';

  interface Props {
    status: StatusReport | null;
    daemonOffline: boolean;
    initialPeerId?: string | null;
    onPrefillConsumed?: () => void;
    storageMode: MessageStorageMode;
    messages: StoredMessage[];
    readByPeer?: Record<string, number>;
    onMarkPeerRead?: (peerId: string, maxId: number) => void;
    onRefreshMessages: () => Promise<void>;
    onCopy: (text: string, label: string) => void;
    onNotify: (msg: string) => void;
    onOpenStorageSettings: () => void;
  }

  let {
    status,
    daemonOffline,
    initialPeerId = null,
    onPrefillConsumed,
    storageMode,
    messages,
    readByPeer = {},
    onMarkPeerRead,
    onRefreshMessages,
    onCopy,
    onNotify,
    onOpenStorageSettings
  }: Props = $props();

  const PETNAME_KEY = 'freeborn-mesh-petnames';

  let petnameVersion = $state(0);

  function getCustomPetname(peerId: string): string | null {
    void petnameVersion;
    if (typeof localStorage === 'undefined') return null;
    try {
      const map = JSON.parse(localStorage.getItem(PETNAME_KEY) || '{}') as Record<string, string>;
      return map[peerId]?.trim() || null;
    } catch {
      return null;
    }
  }

  function savePetname(peerId: string, value: string) {
    if (typeof localStorage === 'undefined') return;
    try {
      const map = JSON.parse(localStorage.getItem(PETNAME_KEY) || '{}') as Record<string, string>;
      const cleaned = value.trim();
      if (cleaned) {
        map[peerId] = cleaned;
      } else {
        delete map[peerId];
      }
      localStorage.setItem(PETNAME_KEY, JSON.stringify(map));
      petnameVersion += 1;
    } catch {
      // Ignore storage errors
    }
  }

  function hasPetname(peerId: string): boolean {
    return Boolean(getCustomPetname(peerId));
  }

  function peerDisplayTitle(peerId: string): string {
    return getCustomPetname(peerId) ?? formatShortPeerId(peerId);
  }

  let selectedPeer = $state<string>('');
  let adhocMode = $state(false);
  let mobileThreadOpen = $state(false);
  let adhocPeerId = $state('');
  let showOverrides = $state(false);
  let overridesWrapEl = $state<HTMLDivElement>();
  let editingName = $state(false);
  let nameDraft = $state('');
  let nameInputEl = $state<HTMLInputElement>();
  let skipBlurSave = false;

  let message = $state('');
  let address = $state('');
  let serverName = $state('');
  let certPem = $state('');
  let certFileName = $state<string | null>(null);
  let showPastePem = $state(false);
  let sending = $state(false);
  let formError = $state<string | null>(null);
  let confirmClear = $state(false);
  let ttlSecs = $state<number>(0);
  let nowTick = $state(Date.now());
  let feedEl = $state<HTMLDivElement>();

  function badgeForMessage(msg: StoredMessage): string {
    if (!msg.expires_at_ms) return msg.transport;
    const rem = Math.max(0, Math.ceil((msg.expires_at_ms - nowTick) / 1000));
    if (rem <= 0) return `${msg.transport} · expiring`;
    const unit =
      rem < 60
        ? `${rem}s`
        : rem < 3600
          ? `${Math.ceil(rem / 60)}m`
          : `${Math.ceil(rem / 3600)}h`;
    return `${msg.transport} · ${unit}`;
  }

  const encoder = new TextEncoder();
  const MAX_FRAME_BYTES = 1800;
  const pairedPeers = $derived(status?.paired_peers ?? []);
  const relayActive = $derived(status?.relay_enabled === true);
  const routes = $derived(status?.tun_peer_routes ?? []);

  const adhocParsed = $derived(parsePairingInput(adhocPeerId));
  const adhocResolvedPeerId = $derived(
    adhocParsed.kind === 'hex' ||
      adhocParsed.kind === 'bech32' ||
      adhocParsed.kind === 'invite'
      ? adhocParsed.peerId
      : ''
  );
  const adhocBadge = $derived(
    adhocParsed.kind === 'hex' ||
      adhocParsed.kind === 'bech32' ||
      adhocParsed.kind === 'invite'
      ? adhocParsed.badge
      : null
  );
  const adhocError = $derived(
    adhocParsed.kind === 'invalid'
      ? adhocParsed.error
      : adhocParsed.kind === 'pake'
        ? 'Enter a Peer ID (fb1..., 64-char hex, or invite link), not a PAKE code.'
        : null
  );
  const hasCustomOverrides = $derived(
    Boolean(address.trim() || serverName.trim() || certPem.trim())
  );

  const activePeerId = $derived(adhocMode ? adhocResolvedPeerId : selectedPeer);
  const activePeerValid = $derived(/^[0-9a-f]{64}$/.test(activePeerId));
  const activeMessages = $derived(
    activePeerId ? messages.filter((m) => m.peer_id === activePeerId) : []
  );
  const hasExpiring = $derived(activeMessages.some((m) => Boolean(m.expires_at_ms)));

  $effect(() => {
    if (!hasExpiring) return;
    const timer = setInterval(() => {
      nowTick = Date.now();
      if (activeMessages.some((m) => m.expires_at_ms && m.expires_at_ms <= nowTick)) {
        void onRefreshMessages();
      }
    }, 1000);
    return () => clearInterval(timer);
  });

  let lastScrolledPeer = '';
  let lastMessageCount = 0;
  let scrolledUp = $state(false);
  let hasNewBelow = $state(false);
  let firstUnreadId = $state<number | null>(null);

  function unreadCountFor(peerId: string): number {
    const cutoff = readByPeer[peerId] ?? 0;
    return messages.filter((m) => m.peer_id === peerId && m.direction === 'in' && m.id > cutoff).length;
  }

  function handleFeedScroll() {
    if (!feedEl) return;
    const dist = feedEl.scrollHeight - feedEl.scrollTop - feedEl.clientHeight;
    scrolledUp = dist > 96;
    if (!scrolledUp) hasNewBelow = false;
  }

  function scrollToBottom() {
    if (!feedEl) return;
    feedEl.scrollTo({ top: feedEl.scrollHeight, behavior: 'smooth' });
    hasNewBelow = false;
  }

  // Auto-scroll to first unread on thread switch (or bottom if caught up)
  $effect(() => {
    const peer = activePeerId;
    const list = activeMessages;
    const len = list.length;
    if (!feedEl) return;

    const switchedPeer = peer !== lastScrolledPeer;
    const wasEmpty = lastMessageCount === 0;
    const grew = len > lastMessageCount;
    const nearBottom =
      feedEl.scrollHeight - feedEl.scrollTop - feedEl.clientHeight < 96;

    lastScrolledPeer = peer;
    lastMessageCount = len;

    if (switchedPeer) {
      hasNewBelow = false;
      scrolledUp = false;
      const cutoff = readByPeer[peer] ?? 0;
      const firstUnread = peer
        ? list.find((m) => m.direction === 'in' && m.id > cutoff)
        : undefined;
      firstUnreadId = firstUnread ? firstUnread.id : null;

      if (peer && len > 0) {
        const maxInbound = list.reduce(
          (max, m) => (m.direction === 'in' && m.id > max ? m.id : max),
          0
        );
        if (maxInbound > cutoff) {
          onMarkPeerRead?.(peer, maxInbound);
        }
      }

      queueMicrotask(() => {
        if (!feedEl) return;
        if (firstUnread) {
          const el = feedEl.querySelector(`[data-msg-id="${firstUnread.id}"]`);
          if (el) {
            el.scrollIntoView({ block: 'center' });
            return;
          }
        }
        feedEl.scrollTop = feedEl.scrollHeight;
      });
    } else if (grew) {
      const cutoff = readByPeer[peer] ?? 0;
      const maxInbound = list.reduce(
        (max, m) => (m.direction === 'in' && m.id > max ? m.id : max),
        0
      );
      if (peer && maxInbound > cutoff && (nearBottom || wasEmpty)) {
        onMarkPeerRead?.(peer, maxInbound);
      }
      if (nearBottom) {
        queueMicrotask(() => {
          if (feedEl) feedEl.scrollTop = feedEl.scrollHeight;
        });
      } else {
        hasNewBelow = true;
      }
    }
  });
  const messageBytes = $derived(encoder.encode(message).length);
  const showByteCount = $derived(messageBytes > MAX_FRAME_BYTES * 0.75);
  const pemHasMarkers = $derived(
    !certPem.trim() ||
      (certPem.includes('-----BEGIN CERTIFICATE-----') &&
        certPem.includes('-----END CERTIFICATE-----'))
  );

  $effect(() => {
    if (initialPeerId) {
      adhocMode = false;
      selectedPeer = initialPeerId;
      mobileThreadOpen = true;
      confirmClear = false;
      onPrefillConsumed?.();
    } else if (!adhocMode && !selectedPeer && pairedPeers.length > 0) {
      selectedPeer = pairedPeers[0];
    }
  });

  $effect(() => {
    if (!showOverrides) return;
    function handleOutsidePointerDown(event: PointerEvent) {
      if (overridesWrapEl && !overridesWrapEl.contains(event.target as Node)) {
        showOverrides = false;
      }
    }
    function handleEscapeKeydown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        showOverrides = false;
      }
    }
    window.addEventListener('pointerdown', handleOutsidePointerDown);
    window.addEventListener('keydown', handleEscapeKeydown);
    return () => {
      window.removeEventListener('pointerdown', handleOutsidePointerDown);
      window.removeEventListener('keydown', handleEscapeKeydown);
    };
  });

  $effect(() => {
    if (editingName) {
      queueMicrotask(() => {
        nameInputEl?.focus();
        nameInputEl?.select();
      });
    }
  });

  function lastMessageFor(peerId: string): StoredMessage | null {
    const list = messages.filter((m) => m.peer_id === peerId);
    return list.length > 0 ? list[list.length - 1] : null;
  }

  function startRename() {
    if (!selectedPeer) return;
    skipBlurSave = false;
    nameDraft = getCustomPetname(selectedPeer) ?? '';
    editingName = true;
  }

  function commitRename() {
    if (skipBlurSave) {
      skipBlurSave = false;
      return;
    }
    if (!editingName || !selectedPeer) return;
    savePetname(selectedPeer, nameDraft);
    editingName = false;
  }

  function cancelRename() {
    skipBlurSave = true;
    editingName = false;
  }

  function handleRenameKeydown(event: KeyboardEvent) {
    if (event.key === 'Enter') {
      event.preventDefault();
      commitRename();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      cancelRename();
    }
  }

  function formatRelativeTime(ms: number): string {
    const diffSec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
    if (diffSec < 60) return 'Now';
    const diffMin = Math.floor(diffSec / 60);
    if (diffMin < 60) return `${diffMin}m`;
    const diffHr = Math.floor(diffMin / 60);
    if (diffHr < 24) return `${diffHr}h`;
    return new Date(ms).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  }

  function collapsePreview(text: string): string {
    return text.replace(/\s+/g, ' ').trim();
  }

  function peerOnlineTone(peerId: string): 'online' | 'relayed' | 'offline' {
    if (daemonOffline) return 'offline';
    const hasRoute = routes.some((r) => r.toLowerCase().includes(peerId.toLowerCase()));
    if (!hasRoute) return 'offline';
    return relayActive ? 'relayed' : 'online';
  }

  const GROUP_WINDOW_MS = 120_000;

  function bubblePosition(list: StoredMessage[], index: number): BubbleGroupPosition {
    const cur = list[index];
    const prev = index > 0 ? list[index - 1] : null;
    const next = index < list.length - 1 ? list[index + 1] : null;
    const samePrev =
      prev !== null &&
      prev.direction === cur.direction &&
      Math.abs(cur.timestamp_ms - prev.timestamp_ms) <= GROUP_WINDOW_MS;
    const sameNext =
      next !== null &&
      next.direction === cur.direction &&
      Math.abs(next.timestamp_ms - cur.timestamp_ms) <= GROUP_WINDOW_MS;
    if (samePrev && sameNext) return 'middle';
    if (samePrev) return 'last';
    if (sameNext) return 'first';
    return 'solo';
  }

  function formatTime(ms: number): string {
    return new Date(ms).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  }

  function selectThread(peerId: string) {
    adhocMode = false;
    selectedPeer = peerId;
    mobileThreadOpen = true;
    editingName = false;
    confirmClear = false;
    formError = null;
  }

  function startAdhoc() {
    adhocMode = true;
    mobileThreadOpen = true;
    showOverrides = false;
    editingName = false;
    confirmClear = false;
    formError = null;
  }

  function closeMobileThread() {
    mobileThreadOpen = false;
    showOverrides = false;
    editingName = false;
    confirmClear = false;
  }

  async function handlePickCert() {
    
    formError = null;
    const res = await meshApi.pickCertFile();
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

  async function handleClearThread() {
    confirmClear = false;
    if (!activePeerId) return;
    const res = await meshApi.clearMessages(activePeerId);
    if (res.ok) {
      onNotify('Thread cleared');
      await onRefreshMessages();
    } else {
      onNotify(res.error || 'Could not clear thread.');
    }
  }

  async function handleSend() {
    formError = null;
    
    if (!activePeerValid) {
      formError = 'Select a paired peer or enter a valid Peer ID (fb1... or 64-char hex).';
      return;
    }
    if (!message.trim()) return;
    if (!relayActive && !pemHasMarkers) {
      formError = 'PEM must include BEGIN and END CERTIFICATE markers.';
      return;
    }

    sending = true;
    try {
      const res = await meshApi.sendMessage({
        peer_id: activePeerId,
        message: message.trim(),
        address: relayActive ? undefined : address.trim() || undefined,
        server_name: relayActive ? undefined : serverName.trim() || undefined,
        peer_certificate_pem: relayActive ? undefined : certPem.trim() || undefined,
        ttl_secs: ttlSecs > 0 ? ttlSecs : undefined
      });

      if (res.ok) {
        message = '';
        await onRefreshMessages();
      } else {
        formError = res.error || 'Send failed.';
        if (!relayActive && formError.toLowerCase().includes('direct mode requires')) {
          showOverrides = true;
        }
        onNotify(formError);
      }
    } finally {
      sending = false;
    }
  }

  function handleComposerKeydown(event: KeyboardEvent) {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      void handleSend();
    }
  }
</script>

<div class={['messages-layout', { 'mobile-thread-open': mobileThreadOpen }]}>
  <!-- Left Pane: Peer Threads -->
  <aside class="surface-card threads-pane">
    <div class="threads-head">
      <button
        type="button"
        class="storage-chip"
        title="Change message storage mode"
        onclick={onOpenStorageSettings}
      >
        {#if storageMode === 'encrypted'}
          <Lock size={11} aria-hidden="true" />
          <span>Encrypted</span>
        {:else if storageMode === 'ram_only'}
          <Zap size={11} aria-hidden="true" />
          <span>RAM-Only</span>
        {:else}
          <AlertTriangle size={11} class="warn-icon" aria-hidden="true" />
          <span>Unencrypted</span>
        {/if}
      </button>

      <button
        type="button"
        class="ui-btn ui-btn-secondary ui-btn-sm adhoc-btn"
        onclick={startAdhoc}
      >
        <Plus size={12} aria-hidden="true" />
        Ad-hoc
      </button>
    </div>

    <div class="threads-list">
      {#if pairedPeers.length === 0}
        <p class="threads-empty">No paired peers yet. Use <strong>+ Ad-hoc</strong> or pair a device first.</p>
      {:else}
        {#each pairedPeers as peer (peer)}
          <button
            type="button"
            class={['thread-item', { active: !adhocMode && selectedPeer === peer }]}
            onclick={() => selectThread(peer)}
          >
            <span class="thread-avatar" aria-hidden="true">
              <Laptop size={15} />
              <span class={['avatar-dot', peerOnlineTone(peer)]}></span>
            </span>

            <span class="thread-body">
              <span class="thread-top">
                <span class={['thread-name', { unnamed: !hasPetname(peer), mono: !hasPetname(peer) }]}>
                  {peerDisplayTitle(peer)}
                </span>
                {#if lastMessageFor(peer)}
                  <span class="thread-time">{formatRelativeTime(lastMessageFor(peer)!.timestamp_ms)}</span>
                {/if}
              </span>
              <span class="thread-bottom">
                {#if lastMessageFor(peer)}
                  <span class="thread-preview">
                    {#if lastMessageFor(peer)?.direction === 'out'}
                      <span class="preview-you">You:</span>&nbsp;{collapsePreview(lastMessageFor(peer)?.text ?? '')}
                    {:else}
                      {collapsePreview(lastMessageFor(peer)?.text ?? '')}
                    {/if}
                  </span>
                {:else}
                  <span class="thread-preview empty">No messages yet</span>
                {/if}
                {#if unreadCountFor(peer) > 0}
                  <span class="unread-pill" aria-label="{unreadCountFor(peer)} unread">
                    {unreadCountFor(peer)}
                  </span>
                {/if}
              </span>
            </span>
          </button>
        {/each}
      {/if}
    </div>
  </aside>

  <!-- Right Pane: Active Thread + Composer -->
  <section class="surface-card chat-pane">
    <header class="chat-head">
      <div class="chat-head-left">
        <button
          type="button"
          class="ui-btn ui-btn-ghost ui-btn-sm mobile-back-btn"
          aria-label="Back to threads"
          onclick={closeMobileThread}
        >
          <ChevronLeft size={16} aria-hidden="true" />
          <span>Threads</span>
        </button>
        {#if adhocMode}
          <span class="chat-title">Ad-hoc Send</span>
          <button
            type="button"
            class="ui-btn ui-btn-ghost ui-btn-sm"
            style="min-height:24px; height:24px; padding:0 8px;"
            aria-label="Close ad-hoc mode"
            onclick={() => {
              adhocMode = false;
              showOverrides = false;
              formError = null;
              if (!selectedPeer && pairedPeers.length > 0) {
                selectedPeer = pairedPeers[0];
              }
            }}
          >
            <X size={13} aria-hidden="true" />
            Close
          </button>
        {:else if selectedPeer}
          {#if editingName}
            <input
              bind:this={nameInputEl}
              class="ui-input rename-input"
              type="text"
              placeholder="Device name..."
              aria-label="Rename peer"
              maxlength={48}
              bind:value={nameDraft}
              onkeydown={handleRenameKeydown}
              onblur={commitRename}
            />
          {:else if hasPetname(selectedPeer)}
            <span class="chat-title">{peerDisplayTitle(selectedPeer)}</span>
            <button
              type="button"
              class="rename-btn"
              title="Rename peer"
              aria-label="Rename peer"
              onclick={startRename}
            >
              <Pencil size={12} aria-hidden="true" />
            </button>
            <button
              type="button"
              class="mono chat-id-btn"
              title="Copy Peer ID"
              onclick={() => onCopy(selectedPeer, 'Peer ID')}
            >
              {formatShortPeerId(selectedPeer)}
            </button>
          {:else}
            <button
              type="button"
              class="chat-title mono chat-title-copy"
              title="Copy Peer ID"
              onclick={() => onCopy(selectedPeer, 'Peer ID')}
            >
              {peerDisplayTitle(selectedPeer)}
            </button>
            <button
              type="button"
              class="rename-btn"
              title="Rename peer"
              aria-label="Rename peer"
              onclick={startRename}
            >
              <Pencil size={12} aria-hidden="true" />
            </button>
          {/if}
          <span class="meta-pill">{relayActive ? 'Relayed' : 'Direct P2P'}</span>
        {:else}
          <span class="chat-title">Select a peer</span>
        {/if}
      </div>

      <div class="chat-head-actions">
        <div class="ttl-pill" title="Auto-delete retention timer">
          <Clock size={12} class="ttl-icon" aria-hidden="true" />
          <select
            class="ui-select ttl-select"
            aria-label="Message retention timer"
            title="Auto-delete retention timer"
            bind:value={ttlSecs}
          >
            <option value={0}>Keep</option>
            <option value={10}>10s</option>
            <option value={60}>1m</option>
            <option value={3600}>1h</option>
            <option value={86400}>24h</option>
          </select>
        </div>
        {#if activePeerId && activeMessages.length > 0}
          {#if confirmClear}
            <button
              type="button"
              class="ui-btn ui-btn-secondary ui-btn-sm danger-btn"
              onclick={handleClearThread}
            >
              Confirm
            </button>
            <button
              type="button"
              class="ui-btn ui-btn-ghost ui-btn-sm icon-only-btn"
              aria-label="Cancel clear"
              onclick={() => (confirmClear = false)}
            >
              <X size={14} aria-hidden="true" />
            </button>
          {:else}
            <button
              type="button"
              class="ui-btn ui-btn-ghost ui-btn-sm"
              title="Clear thread messages"
              onclick={() => (confirmClear = true)}
            >
              <Trash2 size={13} aria-hidden="true" />
              Clear
            </button>
          {/if}
        {/if}
        <div class="overrides-anchor" bind:this={overridesWrapEl}>
          <button
            type="button"
            class={['ui-btn ui-btn-sm overrides-trigger', showOverrides ? 'ui-btn-primary' : 'ui-btn-secondary']}
            title="Transport Overrides"
            aria-label="Transport Overrides"
            aria-expanded={showOverrides}
            aria-haspopup="dialog"
            onclick={() => (showOverrides = !showOverrides)}
          >
            <SlidersHorizontal size={13} aria-hidden="true" />
            {#if hasCustomOverrides}
              <span class="overrides-dot" aria-hidden="true"></span>
            {/if}
          </button>

          {#if showOverrides}
            <div class="overrides-popover" role="dialog" aria-label="Transport Overrides">
              {#if relayActive}
                <p class="card-desc" style="margin:0;">
                  Relay mode is active. Direct endpoint and certificate overrides are disabled.
                </p>
              {:else}
                <div class="overrides-fields">
                  <div class="field-group">
                    <label class="field-label" for="msg-endpoint">Endpoint Address</label>
                    <input
                      id="msg-endpoint"
                      class="ui-input mono"
                      type="text"
                      placeholder="127.0.0.1:443"
                      bind:value={address}
                      spellcheck="false"
                    />
                  </div>
                  <div class="field-group">
                    <label class="field-label" for="msg-sni">TLS Server Name (SNI)</label>
                    <input
                      id="msg-sni"
                      class="ui-input mono"
                      type="text"
                      placeholder="peer.local"
                      bind:value={serverName}
                      spellcheck="false"
                    />
                  </div>
                </div>

                <div class="cert-bar">
                  <div class="cert-bar-label">
                    <FileKey size={14} aria-hidden="true" />
                    <span class="cert-text">{certFileName ?? 'TLS Certificate (.pem)'}</span>
                  </div>
                  <div class="cert-bar-actions">
                    {#if certPem.trim()}
                      <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={clearCert}>
                        <X size={13} aria-hidden="true" />
                        Clear
                      </button>
                    {/if}
                    <button
                      type="button"
                      class="ui-btn ui-btn-secondary ui-btn-sm"
                      onclick={() => (showPastePem = !showPastePem)}
                    >
                      {showPastePem ? 'Hide PEM' : 'Paste PEM'}
                    </button>
                    <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={handlePickCert}>
                      Browse
                    </button>
                  </div>
                </div>

                {#if showPastePem}
                  <textarea
                    class="ui-textarea mono"
                    placeholder="-----BEGIN CERTIFICATE-----"
                    bind:value={certPem}
                    spellcheck="false"
                  ></textarea>
                {/if}
              {/if}
            </div>
          {/if}
        </div>
      </div>
    </header>

    {#if adhocMode}
      <div class="adhoc-bar">
        <div class="adhoc-input-wrap">
          <input
            class={['ui-input mono adhoc-input', { 'has-badge': Boolean(adhocBadge), 'is-invalid': Boolean(adhocError) }]}
            type="text"
            placeholder="Recipient Peer ID (fb1... or 64 hex)..."
            aria-label="Recipient Peer ID"
            aria-invalid={Boolean(adhocError)}
            bind:value={adhocPeerId}
            spellcheck="false"
          />
          {#if adhocBadge}
            <span class="adhoc-badge">{adhocBadge}</span>
          {/if}
        </div>
        {#if adhocError}
          <p class="adhoc-error">{adhocError}</p>
        {/if}
      </div>
    {/if}

    <div class="feed-wrap">
      <div class="feed" bind:this={feedEl} onscroll={handleFeedScroll}>
        {#if !activePeerId}
          <div class="feed-empty">
            <p>
              {adhocMode
                ? 'Enter a recipient Peer ID above to send a one-off encrypted message.'
                : 'Select a paired peer to view or send encrypted messages.'}
            </p>
          </div>
        {:else if activeMessages.length === 0}
          <div class="feed-empty">
            <p>
              No messages with <strong>{adhocMode ? 'this peer' : peerDisplayTitle(activePeerId)}</strong> yet.
              Messages are end-to-end encrypted over Weave.
            </p>
          </div>
        {:else}
          {#each activeMessages as msg, i (msg.id)}
            {#if firstUnreadId === msg.id}
              <div class="unread-divider" role="separator" aria-label="New messages">
                <span>New messages</span>
              </div>
            {/if}
            <div data-msg-id={msg.id}>
              <ChatBubble
                direction={msg.direction === 'out' ? 'outgoing' : 'incoming'}
                position={bubblePosition(activeMessages, i)}
                body={msg.text}
                timestamp={formatTime(msg.timestamp_ms)}
                badge={badgeForMessage(msg)}
                copyable
              />
            </div>
          {/each}
        {/if}
      </div>

      <button
        type="button"
        class={['jump-bottom', { visible: scrolledUp }]}
        aria-label={hasNewBelow ? 'Jump to newest messages' : 'Scroll to bottom'}
        title={hasNewBelow ? 'New messages below' : 'Scroll to bottom'}
        tabindex={scrolledUp ? 0 : -1}
        onclick={scrollToBottom}
      >
        <ArrowDown size={15} aria-hidden="true" />
        {#if hasNewBelow}
          <span class="jump-dot" aria-hidden="true"></span>
        {/if}
      </button>
    </div>

    {#if formError}
      <div class="composer-error">
        <FieldBadge label="Error" tone="red" />
        <span class="composer-error-text">{formError}</span>
        <button
          type="button"
          class="ui-btn ui-btn-ghost ui-btn-sm"
          style="min-height:24px; height:24px; padding:0 6px; margin-left:auto;"
          aria-label="Dismiss error"
          onclick={() => (formError = null)}
        >
          <X size={13} aria-hidden="true" />
        </button>
      </div>
    {/if}

    <footer class="composer">
      <textarea
        class="ui-textarea composer-input"
        rows="1"
        placeholder="Write a message..."
        bind:value={message}
        disabled={sending || daemonOffline || (!adhocMode && !activePeerValid)}
        oninput={() => {
          if (formError) formError = null;
        }}
        onkeydown={handleComposerKeydown}
      ></textarea>
      {#if showByteCount}
        <span class="mono byte-count">{messageBytes} B</span>
      {/if}
      <button
        type="button"
        class="ui-btn ui-btn-primary send-btn"
        disabled={sending || daemonOffline || !activePeerValid || !message.trim()}
        onclick={handleSend}
      >
        <Send size={14} aria-hidden="true" />
        {sending ? 'Sending…' : 'Send'}
      </button>
    </footer>
  </section>
</div>

<style>
  .messages-layout {
    display: grid;
    grid-template-columns: 260px minmax(0, 1fr);
    gap: 16px;
    align-items: stretch;
    flex: 1;
    height: 100%;
    min-height: 0;
    min-width: 0;
    overflow: hidden;
  }

  .mobile-back-btn {
    display: none;
    padding: 0 8px 0 4px;
    min-height: 28px;
  }

  @media (max-width: 767px) {
    .messages-layout {
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: minmax(0, 1fr);
      gap: 0;
    }

    .messages-layout .threads-pane {
      display: flex;
      height: 100%;
    }

    .messages-layout .chat-pane {
      display: none;
      height: 100%;
    }

    .messages-layout.mobile-thread-open .threads-pane {
      display: none;
    }

    .messages-layout.mobile-thread-open .chat-pane {
      display: flex;
    }

    .mobile-back-btn {
      display: inline-flex;
    }
  }

  .threads-pane {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 14px;
    height: 100%;
    min-height: 0;
    min-width: 0;
    overflow: hidden;
  }

  .threads-head {
    position: relative;
    z-index: 21;
    -webkit-app-region: no-drag;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-shrink: 0;
  }

  .storage-chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 26px;
    min-height: 26px;
    padding: 0 10px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface-2);
    color: var(--text-secondary);
    font: inherit;
    font-size: 11px;
    font-weight: 560;
    line-height: 1;
    cursor: pointer;
    white-space: nowrap;
  }

  .storage-chip:hover {
    color: var(--text-primary);
    border-color: var(--border-strong);
  }

  .storage-chip :global(.warn-icon) {
    color: var(--warning);
  }

  .adhoc-btn {
    flex: none;
  }

  .threads-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    scrollbar-width: thin;
    scrollbar-color: var(--border-strong) transparent;
    scrollbar-gutter: stable;
    min-width: 0;
  }

  .threads-list::-webkit-scrollbar,
  .feed::-webkit-scrollbar {
    display: block;
    width: 6px;
    height: 6px;
  }

  .threads-list::-webkit-scrollbar-track,
  .feed::-webkit-scrollbar-track {
    background: transparent;
  }

  .threads-list::-webkit-scrollbar-thumb,
  .feed::-webkit-scrollbar-thumb {
    background: var(--border-strong);
    border-radius: 9999px;
  }

  .threads-empty {
    margin: 12px 4px;
    font-size: 12.5px;
    color: var(--text-secondary);
    line-height: 1.45;
  }

  .thread-item {
    position: relative;
    display: flex;
    flex-direction: row;
    align-items: center;
    justify-content: flex-start;
    gap: 10px;
    width: 100%;
    min-width: 0;
    padding: 8px 10px;
    border-radius: min(var(--field-radius, 12px), 12px);
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-primary);
    text-align: left;
    font: inherit;
    cursor: pointer;
    overflow: hidden;
  }

  .thread-item:hover {
    background: var(--bg-surface-2);
  }

  .thread-item.active {
    background: var(--bg-surface-2);
  }

  .thread-item.active::before {
    content: '';
    position: absolute;
    left: 0;
    top: 10px;
    bottom: 10px;
    width: 3px;
    border-radius: 999px;
    background: var(--accent-solid);
  }

  .thread-avatar {
    position: relative;
    width: 32px;
    height: 32px;
    flex: 0 0 32px;
    border-radius: 999px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: color-mix(in srgb, var(--text-primary) 8%, transparent);
    color: var(--text-secondary);
  }

  .avatar-dot {
    position: absolute;
    right: -1px;
    bottom: -1px;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--bg-surface-2);
    border: 1.5px solid var(--text-secondary);
    box-shadow: 0 0 0 2px var(--bg-surface-1);
  }

  .thread-item:hover .avatar-dot,
  .thread-item.active .avatar-dot {
    box-shadow: 0 0 0 2px var(--bg-surface-2);
  }

  .avatar-dot.online {
    background: var(--success);
    border-color: var(--success);
  }

  .avatar-dot.relayed {
    background: var(--accent-solid);
    border-color: var(--accent-solid);
  }

  .thread-body {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .thread-top {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    width: 100%;
    min-width: 0;
  }

  .thread-name {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--text-primary);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .thread-name.unnamed {
    font-size: 12.5px;
    font-weight: 520;
  }

  .thread-time {
    font-size: 11px;
    color: var(--text-secondary);
    font-variant-numeric: tabular-nums;
    flex-shrink: 0;
  }

  .thread-bottom {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    width: 100%;
    min-width: 0;
  }

  .thread-preview {
    flex: 1 1 auto;
    min-width: 0;
    font-size: 12.5px;
    line-height: 1.35;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .thread-preview.empty {
    font-style: italic;
    opacity: 0.72;
  }

  .preview-you {
    opacity: 0.78;
    font-weight: 500;
  }

  .unread-pill {
    flex-shrink: 0;
    min-width: 18px;
    height: 18px;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--accent-solid);
    color: var(--on-accent);
    font-size: 11px;
    font-weight: 620;
    line-height: 18px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }

  .unread-divider {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 10px 0 8px;
    font-size: 11px;
    font-weight: 560;
    color: var(--accent-text);
  }

  .unread-divider::before,
  .unread-divider::after {
    content: '';
    flex: 1;
    height: 1px;
    background: color-mix(in srgb, var(--accent-solid) 40%, transparent);
  }

  .chat-pane {
    display: flex;
    flex-direction: column;
    padding: 0;
    overflow: hidden;
    min-width: 0;
    height: 100%;
    min-height: 0;
  }

  .chat-head {
    position: relative;
    z-index: 21;
    -webkit-app-region: no-drag;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 16px;
    min-height: 48px;
    border-bottom: 1px solid var(--border-subtle);
    flex-shrink: 0;
  }

  .chat-head-left {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    flex-wrap: wrap;
  }

  .chat-title {
    font-size: 14.5px;
    font-weight: 620;
    color: var(--text-primary);
  }

  .chat-title-copy {
    border: 0;
    background: transparent;
    padding: 2px 6px;
    margin-left: -6px;
    border-radius: 6px;
    cursor: pointer;
  }

  .chat-title-copy:hover {
    background: var(--bg-surface-2);
  }

  .rename-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    padding: 0;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-secondary);
    opacity: 0.45;
    cursor: pointer;
    transition: opacity 140ms ease, background-color 140ms ease, color 140ms ease;
  }

  .chat-head-left:hover .rename-btn,
  .rename-btn:hover,
  .rename-btn:focus-visible {
    opacity: 1;
    color: var(--text-primary);
  }

  .rename-btn:hover {
    background: var(--bg-surface-2);
  }

  .rename-input {
    height: 28px;
    min-height: 28px;
    width: 180px;
    max-width: 100%;
    padding: 0 10px;
    font-size: 13px;
  }

  .chat-id-btn {
    border: 0;
    background: transparent;
    color: var(--text-secondary);
    font-size: 11.5px;
    cursor: pointer;
    padding: 2px 6px;
    border-radius: 6px;
  }

  .chat-id-btn:hover {
    background: var(--bg-surface-2);
    color: var(--text-primary);
  }

  .chat-head-actions {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }

  .ttl-pill {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 30px;
    min-height: 30px;
    padding: 0 2px 0 10px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface-2);
    color: var(--text-secondary);
    transition: border-color 140ms ease;
  }

  .ttl-pill:hover,
  .ttl-pill:focus-within {
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .ttl-pill :global(.ttl-icon) {
    flex: none;
    pointer-events: none;
  }

  .ttl-select {
    width: auto;
    min-width: 64px;
    min-height: 28px;
    height: 28px;
    padding: 0 24px 0 4px;
    font-size: 12px;
    background-color: transparent;
    background-position: right 6px center;
    border: 0;
    box-shadow: none;
    border-radius: 999px;
  }

  .ttl-select:focus {
    outline: none;
    box-shadow: none;
  }

  .overrides-anchor {
    position: relative;
    display: inline-flex;
  }

  .overrides-trigger {
    position: relative;
  }

  .overrides-dot {
    position: absolute;
    top: 4px;
    right: 4px;
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--accent-solid);
    box-shadow: 0 0 0 1.5px var(--bg-surface-1);
    pointer-events: none;
  }

  .overrides-popover {
    position: absolute;
    top: calc(100% + 8px);
    right: 0;
    width: 360px;
    max-width: calc(100vw - 48px);
    z-index: 50;
    display: flex;
    flex-direction: column;
    gap: 12px;
    background: var(--bg-surface-2);
    border: 1px solid var(--border-strong);
    border-radius: min(var(--field-radius, 12px), 16px);
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.38);
    padding: 14px;
  }

  .overrides-fields {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .adhoc-bar {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 16px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-surface-2);
    flex-shrink: 0;
  }

  .adhoc-input-wrap {
    position: relative;
    display: flex;
    align-items: center;
  }

  .adhoc-input {
    width: 100%;
  }

  .adhoc-input.has-badge {
    padding-right: 92px;
  }

  .adhoc-input.is-invalid {
    border-color: var(--danger, #e05252);
  }

  .adhoc-badge {
    position: absolute;
    right: 8px;
    padding: 2px 8px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 560;
    line-height: 1.3;
    color: var(--success);
    background: color-mix(in srgb, var(--success) 14%, transparent);
    border: 1px solid color-mix(in srgb, var(--success) 32%, transparent);
    pointer-events: none;
    white-space: nowrap;
  }

  .adhoc-error {
    margin: 0;
    font-size: 11.5px;
    color: var(--danger, #e05252);
  }

  .cert-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 12px;
    border-radius: 12px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface-1);
    flex-wrap: wrap;
  }

  .cert-bar-label {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .cert-bar-actions {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .feed-wrap {
    position: relative;
    flex: 1 1 auto;
    display: flex;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
  }

  .feed {
    flex: 1 1 auto;
    display: flex;
    flex-direction: column;
    padding: 18px;
    overflow-y: auto;
    overscroll-behavior: contain;
    scrollbar-width: thin;
    scrollbar-color: var(--border-strong) transparent;
    scrollbar-gutter: stable;
    min-height: 0;
  }

  .jump-bottom {
    position: absolute;
    right: 16px;
    bottom: 14px;
    width: 32px;
    height: 32px;
    min-width: 32px;
    min-height: 32px;
    padding: 0;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    background: var(--bg-surface-2);
    color: var(--text-primary);
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.35);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    opacity: 0;
    transform: translateY(6px) scale(0.92);
    pointer-events: none;
    transition:
      opacity 160ms ease,
      transform 180ms cubic-bezier(0.22, 0.8, 0.28, 1),
      background-color 140ms ease;
  }

  .jump-bottom.visible {
    opacity: 1;
    transform: translateY(0) scale(1);
    pointer-events: auto;
  }

  .jump-bottom:hover {
    background: var(--bg-surface-1);
  }

  .jump-dot {
    position: absolute;
    top: -2px;
    right: -2px;
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--accent-solid);
    box-shadow: 0 0 0 2px var(--bg-surface-1);
  }

  @media (prefers-reduced-motion: reduce) {
    .jump-bottom {
      transition: none;
    }
  }

  .feed-empty {
    margin: auto;
    text-align: center;
    max-width: 340px;
    font-size: 13px;
    color: var(--text-secondary);
    line-height: 1.5;
  }

  .composer-error {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 14px 8px 18px;
    font-size: 12px;
    color: var(--text-secondary);
    border-top: 1px solid var(--border-subtle);
  }

  .composer-error-text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .composer {
    display: flex;
    align-items: flex-end;
    gap: 8px;
    padding: 12px 16px;
    border-top: 1px solid var(--border-subtle);
    background: var(--bg-surface-1);
    flex-shrink: 0;
  }

  .composer-input {
    flex: 1 1 auto;
    min-height: 38px;
    max-height: 140px;
    resize: none;
    padding: 9px 14px;
  }

  .byte-count {
    font-size: 11px;
    color: var(--text-secondary);
    padding-bottom: 10px;
    font-variant-numeric: tabular-nums;
  }

  .send-btn {
    min-height: 38px;
    flex: none;
  }

  .danger-btn {
    color: #fa7667;
    border-color: rgba(250, 118, 103, 0.35);
  }

  .icon-only-btn {
    padding: 0 8px;
    min-width: 30px;
  }
</style>
