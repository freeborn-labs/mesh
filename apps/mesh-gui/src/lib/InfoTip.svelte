<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Info } from '@lucide/svelte';

  interface Props {
    text?: string;
    label?: string;
    position?: 'top' | 'bottom' | 'right' | 'left';
    children?: Snippet;
  }

  let { text, label = 'More information', position = 'right', children }: Props = $props();
  let open = $state(false);
  const tipId = $props.id();
</script>

<span class="info-wrap">
  <button
    type="button"
    class="info-trigger"
    aria-label={label}
    aria-describedby={open ? tipId : undefined}
    onpointerenter={() => (open = true)}
    onpointerleave={() => (open = false)}
    onfocus={() => (open = true)}
    onblur={() => (open = false)}
    onkeydown={(event) => {
      if (event.key === 'Escape') open = false;
    }}
  >
    <Info size={14} aria-hidden="true" />
  </button>

  <span
    id={tipId}
    role="tooltip"
    aria-hidden={!open}
    class={['info-tip', position, { open }]}
  >
    {#if children}{@render children()}{:else}{text}{/if}
  </span>
</span>

<style>
  .info-wrap {
    position: relative;
    display: inline-flex;
    align-items: center;
    vertical-align: middle;
  }

  .info-trigger {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 22px;
    height: 22px;
    min-height: 22px !important;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: transparent;
    color: var(--field-secondary);
    cursor: help;
    transition: background-color 120ms ease, color 120ms ease;
  }

  .info-trigger:hover,
  .info-trigger:focus-visible {
    background: color-mix(in srgb, var(--field-mist) 85%, transparent);
    color: var(--field-ink);
  }

  .info-tip {
    position: absolute;
    z-index: 60;
    width: max-content;
    max-width: 240px;
    padding: 6px 10px;
    border-radius: min(var(--field-radius-control, 10px), 10px) !important;
    border: 1px solid var(--border-strong, var(--field-border));
    background: var(--bg-surface-2, var(--field-surface));
    color: var(--text-primary, var(--field-ink));
    font-size: 12px;
    font-weight: 400;
    line-height: 1.4;
    box-shadow: 0 6px 20px oklch(0 0 0 / 0.45);
    pointer-events: none;
    white-space: normal;
    opacity: 0;
    visibility: hidden;
  }

  .info-tip :global(code) {
    font-family: var(--font-mono);
    font-size: 11px;
  }

  .info-tip.open {
    opacity: 1;
    visibility: visible;
  }

  .info-tip.top {
    bottom: calc(100% + 6px);
    left: 50%;
    transform: translateX(-50%) translateY(2px);
  }
  .info-tip.top.open {
    transform: translateX(-50%) translateY(0);
  }

  .info-tip.bottom {
    top: calc(100% + 6px);
    left: 50%;
    transform: translateX(-50%) translateY(-2px);
  }
  .info-tip.bottom.open {
    transform: translateX(-50%) translateY(0);
  }

  .info-tip.right {
    left: calc(100% + 6px);
    top: 50%;
    transform: translateY(-50%) translateX(-2px);
  }
  .info-tip.right.open {
    transform: translateY(-50%) translateX(0);
  }

  .info-tip.left {
    right: calc(100% + 6px);
    top: 50%;
    transform: translateY(-50%) translateX(2px);
  }
  .info-tip.left.open {
    transform: translateY(-50%) translateX(0);
  }

  @media (prefers-reduced-motion: no-preference) {
    .info-tip {
      transition:
        opacity 120ms ease,
        transform 120ms ease,
        visibility 120ms ease;
    }
  }
</style>
