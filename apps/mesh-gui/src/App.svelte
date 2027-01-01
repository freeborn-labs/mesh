<script lang="ts">
  import { onMount } from 'svelte';
  import {
    FieldBadge,
    FieldNavItem,
    FieldToastStack,
    applyThemeToElement,
    migrateAppearanceConfig,
    resolveTheme,
    type AppearanceConfig,
    type ToastItem
  } from '@freeborn-labs/field';
  import type {
    AppConfig,
    StatusReport,
    StorageModeStatus,
    StoredMessage
  } from './lib/types';
  import { meshApi, onMeshEvent } from './lib/ipc';
  import Icons from './lib/Icons.svelte';
  import Overview from './lib/Overview.svelte';
  import Peers from './lib/Peers.svelte';
  import Messages from './lib/Messages.svelte';
  import Relay from './lib/Relay.svelte';
  import Settings from './lib/Settings.svelte';

  type TabId = 'overview' | 'peers' | 'send' | 'relay' | 'settings';

  const APPEARANCE_STORAGE_KEY = 'freeborn-mesh-appearance';
  const LEGACY_THEME_STORAGE_KEY = 'freeborn-mesh-field-theme';

  const navMeta: Record<TabId, { title: string; showRefresh: boolean }> = {
    overview: {
      title: 'Overview',
      showRefresh: true
    },
    peers: {
      title: 'Peers',
      showRefresh: true
    },
    send: {
      title: 'Messages',
      showRefresh: false
    },
    relay: {
      title: 'Relay',
      showRefresh: true
    },
    settings: {
      title: 'Settings & Diagnostics',
      showRefresh: false
    }
  };

  const navItems: { id: TabId; label: string; icon: 'overview' | 'peers' | 'send' | 'relay' | 'settings' }[] = [
    { id: 'overview', label: 'Overview', icon: 'overview' },
    { id: 'peers', label: 'Peers', icon: 'peers' },
    { id: 'send', label: 'Messages', icon: 'send' },
    { id: 'relay', label: 'Relay', icon: 'relay' },
    { id: 'settings', label: 'Settings', icon: 'settings' }
  ];

  function loadInitialAppearance(): AppearanceConfig {
    if (typeof localStorage === 'undefined') {
      return migrateAppearanceConfig('night');
    }
    try {
      const stored = localStorage.getItem(APPEARANCE_STORAGE_KEY);
      if (stored) {
        return migrateAppearanceConfig(JSON.parse(stored));
      }
      const legacy = localStorage.getItem(LEGACY_THEME_STORAGE_KEY);
      if (legacy) {
        return migrateAppearanceConfig(legacy);
      }
    } catch {
      // ignore storage/parse errors and fall back to default
    }
    return migrateAppearanceConfig('night');
  }

  function loadBool(key: string, fallback: boolean): boolean {
    if (typeof localStorage === 'undefined') return fallback;
    try {
      const val = localStorage.getItem(key);
      if (val === 'true') return true;
      if (val === 'false') return false;
    } catch {
      // ignore storage errors
    }
    return fallback;
  }

  function loadReadByPeer(): Record<string, number> {
    if (typeof localStorage === 'undefined') return {};
    try {
      const parsed = JSON.parse(localStorage.getItem('freeborn-mesh-read-by-peer') || '{}');
      if (parsed && typeof parsed === 'object') {
        const out: Record<string, number> = {};
        for (const [k, v] of Object.entries(parsed)) {
          if (typeof v === 'number' && Number.isFinite(v) && v >= 0) out[k] = v;
        }
        return out;
      }
    } catch {
      // ignore storage errors
    }
    return {};
  }

  let activeTab = $state<TabId>('overview');
  let readByPeer = $state<Record<string, number>>(loadReadByPeer());
  let appearance = $state<AppearanceConfig>(loadInitialAppearance());
  let previewAppearance = $state<AppearanceConfig | null>(null);
  const initialCirclify = loadBool('freeborn-mesh-circlify', false);
  let superellipseAll = $state(initialCirclify ? false : loadBool('freeborn-mesh-superellipse', true));
  let circlify = $state(initialCirclify);
  let systemPrefersDark = $state(
    typeof window !== 'undefined'
      ? window.matchMedia('(prefers-color-scheme: dark)').matches
      : true
  );
  let sidebarCollapsed = $state(loadBool('freeborn-mesh-sidebar-collapsed', false));
  let shareModalOpen = $state(false);
  let prefillPeerId = $state<string | null>(null);
  let messages = $state<StoredMessage[]>([]);
  let storageStatus = $state<StorageModeStatus>({ mode: 'encrypted', disk_files_present: false });
  let config = $state<AppConfig | null>(null);
  let status = $state<StatusReport | null>(null);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let daemonOffline = $state(false);
  let lastUpdated = $state<Date | null>(null);
  let autoPoll = $state(loadBool('freeborn-mesh-auto-poll', true));
  let toasts = $state<ToastItem[]>([]);
  let nextToastId = 1;
  let statusInFlight = false;
  let messagesInFlight = false;

  const peerBadgeCount = $derived(
    status?.paired_peers ? status.paired_peers.length : (status?.paired_peer_count ?? null)
  );

  const daemonStatusLabel = $derived(
    daemonOffline ? 'Offline' : status ? 'Connected' : 'Connecting…'
  );

  const daemonBadgeTone = $derived<'green' | 'gold' | 'red' | 'neutral'>(
    daemonOffline ? 'red' : error ? 'gold' : status ? 'green' : 'neutral'
  );

  const activeAppearance = $derived(previewAppearance ?? appearance);
  const resolved = $derived(resolveTheme(activeAppearance, systemPrefersDark));
  const fieldThemeMapping = $derived<'Day' | 'Night' | 'Nothing'>(
    resolved.baseTheme === 'daylight'
      ? 'Day'
      : resolved.baseTheme === 'nothing'
        ? 'Nothing'
        : 'Night'
  );

  function badgeFor(id: TabId): string | number | undefined {
    if (id === 'peers') return peerBadgeCount ?? undefined;
    if (id === 'send') {
      const unread = messages.filter(
        (m) => m.direction === 'in' && m.id > (readByPeer[m.peer_id] ?? 0)
      ).length;
      return unread > 0 ? unread : undefined;
    }
    if (id === 'relay' && status?.relay_enabled) return 'On';
    return undefined;
  }

  async function refreshMessages() {
    if (messagesInFlight) return;
    messagesInFlight = true;
    try {
      const [msgRes, modeRes] = await Promise.all([
        meshApi.listMessages(),
        meshApi.getStorageMode()
      ]);
      if (msgRes.ok && msgRes.data) {
        messages = msgRes.data;
      }
      if (modeRes.ok && modeRes.data) {
        storageStatus = modeRes.data;
      }
    } finally {
      messagesInFlight = false;
    }
  }

  function markPeerRead(peerId: string, maxId: number) {
    if (!peerId || maxId <= (readByPeer[peerId] ?? 0)) return;
    const next = { ...readByPeer, [peerId]: maxId };
    readByPeer = next;
    try {
      localStorage.setItem('freeborn-mesh-read-by-peer', JSON.stringify(next));
    } catch {
      // ignore storage errors
    }
  }

  // Live 60fps CSS variable application (runs for both preview and committed state)
  $effect(() => {
    if (typeof document !== 'undefined') {
      applyThemeToElement(document.documentElement, resolved);
      document.documentElement.dataset.theme = resolved.baseTheme;
      document.documentElement.dataset.fieldTheme = fieldThemeMapping;
      if (activeAppearance.harshAccent) {
        document.documentElement.style.setProperty('--accent-harsh', activeAppearance.harshAccent.hex);
      } else {
        document.documentElement.style.removeProperty('--accent-harsh');
      }
    }
  });

  // Persist committed appearance only (never spam localStorage during live preview drags)
  $effect(() => {
    const serialized = JSON.stringify(appearance);
    try {
      localStorage.setItem(APPEARANCE_STORAGE_KEY, serialized);
    } catch {
      // ignore storage errors
    }
  });

  $effect(() => {
    try {
      localStorage.setItem('freeborn-mesh-superellipse', String(superellipseAll));
      localStorage.setItem('freeborn-mesh-circlify', String(circlify));
    } catch {
      // ignore storage errors
    }
    if (typeof document !== 'undefined') {
      document.documentElement.dataset.superellipse = superellipseAll ? 'on' : 'off';
      document.documentElement.dataset.circlify = circlify ? 'on' : 'off';
    }
  });

  $effect(() => {
    try {
      localStorage.setItem('freeborn-mesh-sidebar-collapsed', String(sidebarCollapsed));
    } catch {
      // ignore storage errors
    }
  });

  $effect(() => {
    try {
      localStorage.setItem('freeborn-mesh-auto-poll', String(autoPoll));
    } catch {
      // ignore storage errors
    }
  });

  function notify(message: string) {
    const id = nextToastId++;
    toasts = [{ id, message, duration: 3600 }, ...toasts];
  }

  async function copyText(text: string, label: string) {
    try {
      await navigator.clipboard.writeText(text);
      notify(`${label} copied.`);
    } catch {
      notify('Clipboard copy unavailable.');
    }
  }

  async function refreshStatus() {
    if (statusInFlight) return;

    statusInFlight = true;
    loading = true;
    try {
      const res = await meshApi.getStatus();
      if (res.ok && res.data) {
        status = res.data;
        error = null;
        daemonOffline = false;
        lastUpdated = new Date();
      } else {
        error = res.error ?? 'Failed to fetch daemon status.';
        daemonOffline = res.daemonOffline === true;
        if (daemonOffline) {
          status = null;
        }
      }
    } catch (err) {
      error = err instanceof Error ? err.message : 'Unexpected IPC error.';
      daemonOffline = true;
    } finally {
      loading = false;
      statusInFlight = false;
    }
  }

  function handleConfigUpdated(cfg: AppConfig) {
    const socketChanged = cfg.socketPath !== config?.socketPath;
    config = cfg;
    if (socketChanged) {
      void refreshStatus();
    }
  }

  onMount(() => {
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    systemPrefersDark = mq.matches;
    const onSchemeChange = (e: MediaQueryListEvent) => {
      systemPrefersDark = e.matches;
    };
    mq.addEventListener('change', onSchemeChange);

    void (async () => {
      const cfgRes = await meshApi.getConfig();
      if (cfgRes.ok && cfgRes.data) {
        config = cfgRes.data;
      }
      await refreshStatus();
      await refreshMessages();
    })();

    let unlisten: (() => void) | null = null;
    void onMeshEvent('mesh://state-changed', () => {
      void refreshStatus();
      void refreshMessages();
    }).then((fn) => {
      unlisten = fn;
    });

    const interval = setInterval(() => {
      if (autoPoll) {
        void refreshStatus();
        void refreshMessages();
      }
    }, 4000);

    return () => {
      clearInterval(interval);
      mq.removeEventListener('change', onSchemeChange);
      unlisten?.();
    };
  });
</script>

<div class="field-root" data-field>
  <div class="window-drag-strip" data-tauri-drag-region aria-hidden="true"></div>
  <div class="field-shell">
    <aside
      class={['sidebar-rail', { collapsed: sidebarCollapsed }]}
      aria-label="Mesh navigation"
    >
      <div class="sidebar-head">
        {#if !sidebarCollapsed}
          <span class="sidebar-brand">Mesh</span>
        {/if}
        <button
          type="button"
          class="sidebar-toggle"
          title={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
          aria-label={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
          aria-expanded={!sidebarCollapsed}
          onclick={() => (sidebarCollapsed = !sidebarCollapsed)}
        >
          <Icons name={sidebarCollapsed ? 'panel-left-open' : 'panel-left'} size={17} />
        </button>
      </div>

      <nav class="nav-stack" aria-label="Primary navigation">
        {#each navItems as item (item.id)}
          {#if sidebarCollapsed}
            <button
              type="button"
              class={['rail-icon-btn', { active: activeTab === item.id }]}
              title={badgeFor(item.id) !== undefined ? `${item.label} (${badgeFor(item.id)})` : item.label}
              aria-label={badgeFor(item.id) !== undefined ? `${item.label}, ${badgeFor(item.id)}` : item.label}
              aria-current={activeTab === item.id ? 'page' : undefined}
              onclick={() => (activeTab = item.id)}
            >
              <Icons name={item.icon} size={17} />
            </button>
          {:else}
            <FieldNavItem
              label={item.label}
              active={activeTab === item.id}
              badge={badgeFor(item.id)}
              onclick={() => (activeTab = item.id)}
            >
              {#snippet icon()}<Icons name={item.icon} size={16} />{/snippet}
            </FieldNavItem>
          {/if}
        {/each}
      </nav>

      <div class="sidebar-foot">
        {#if sidebarCollapsed}
          <div
            class="status-badge-wrap collapsed"
            title={daemonStatusLabel}
            aria-label={daemonStatusLabel}
            role="status"
          >
            <FieldBadge label="" tone={daemonBadgeTone} />
          </div>
        {:else}
          <div class="status-badge-wrap">
            <FieldBadge label={daemonStatusLabel} tone={daemonBadgeTone} />
          </div>
        {/if}
      </div>
    </aside>

    <main class={['main-pane', { locked: activeTab === 'send' }]}>
      <div class={['page-container', { locked: activeTab === 'send' }]}>
        <header class="topbar">
            <div class="topbar-meta">
              <h1>{navMeta[activeTab].title}</h1>
            </div>
            {#if navMeta[activeTab].showRefresh}
              <div class="topbar-actions">
                {#if activeTab === 'peers'}
                  <button
                    type="button"
                    class="ui-btn ui-btn-secondary ui-btn-sm"
                    onclick={() => (shareModalOpen = true)}
                  >
                    Share My Device
                  </button>
                  <button
                    type="button"
                    class="ui-btn ui-btn-secondary ui-btn-sm"
                    style="padding:0 9px; min-width:30px;"
                    title="Refresh peers"
                    aria-label="Refresh peers"
                    onclick={() => void refreshStatus()}
                    disabled={loading}
                  >
                    <Icons name="refresh" size={13} />
                  </button>
                {:else}
                  <button
                    type="button"
                    class="ui-btn ui-btn-secondary ui-btn-sm"
                    onclick={() => void refreshStatus()}
                    disabled={loading}
                  >
                    <Icons name="refresh" size={13} />
                    {loading ? 'Refreshing…' : 'Refresh'}
                  </button>
                {/if}
              </div>
            {/if}
        </header>

        <div class={['page-stack', { locked: activeTab === 'send' }]}>
          {#if activeTab === 'overview'}
            <Overview
              {status}
              {loading}
              {error}
              {daemonOffline}
              socketPath={config?.socketPath ?? '/tmp/freeborn-meshd.sock'}
              {lastUpdated}
              bind:autoPoll
              onRefresh={() => void refreshStatus()}
              onOpenPeers={() => (activeTab = 'peers')}
              onCopy={copyText}
            />
          {:else if activeTab === 'peers'}
            <Peers
              {status}
              {daemonOffline}
              bind:shareOpen={shareModalOpen}
              onRefresh={refreshStatus}
              onCopy={copyText}
              onNotify={notify}
              onSendToPeer={(id) => {
                prefillPeerId = id;
                activeTab = 'send';
              }}
            />
          {:else if activeTab === 'send'}
            <Messages
              {status}
              {daemonOffline}
              initialPeerId={prefillPeerId}
              onPrefillConsumed={() => (prefillPeerId = null)}
              storageMode={storageStatus.mode}
              {messages}
              {readByPeer}
              onMarkPeerRead={markPeerRead}
              onRefreshMessages={refreshMessages}
              onCopy={copyText}
              onNotify={notify}
              onOpenStorageSettings={() => (activeTab = 'settings')}
            />
          {:else if activeTab === 'relay'}
            <Relay {status} {daemonOffline} onRefresh={refreshStatus} onNotify={notify} />
          {:else if activeTab === 'settings'}
            <Settings
              {config}
              bind:appearance
              bind:superellipseAll
              bind:circlify
              {storageStatus}
              onPreviewAppearance={(next) => (previewAppearance = next)}
              onConfigUpdated={handleConfigUpdated}
              onStorageModeUpdated={(next) => {
                storageStatus = next;
                void refreshMessages();
              }}
              onNotify={notify}
            />
          {/if}
        </div>
      </div>
    </main>
  </div>

  <nav class="mobile-tab-bar" aria-label="Mobile navigation">
    {#each navItems as item (item.id)}
      <button
        type="button"
        class={['mobile-tab-btn', { active: activeTab === item.id }]}
        aria-current={activeTab === item.id ? 'page' : undefined}
        onclick={() => (activeTab = item.id)}
      >
        <span class="mobile-tab-icon">
          <Icons name={item.icon} size={18} />
          {#if badgeFor(item.id) !== undefined}
            <span class="mobile-tab-badge">{badgeFor(item.id)}</span>
          {/if}
        </span>
        <span class="mobile-tab-label">{item.label}</span>
      </button>
    {/each}
  </nav>

  <FieldToastStack bind:items={toasts} layout="separate" position="bottom-right" duration={3600} />
</div>
