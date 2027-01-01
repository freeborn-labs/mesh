<script lang="ts">
  import { Info } from '@lucide/svelte';

  interface Props {
    text: string;
    label?: string;
    position?: 'top' | 'bottom' | 'right' | 'left';
  }

  let { text, label = 'More information', position = 'right' }: Props = $props();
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
    {text}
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
    transition: background-color 140ms ease, color 140ms ease;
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
    max-width: 260px;
    padding: 8px 12px;
    border-radius: 14px;
    border: 1px solid var(--border-strong, var(--field-border));
    background: var(--bg-surface-2, var(--field-surface));
    color: var(--text-primary, var(--field-ink));
    font-size: 12px;
    font-weight: 450;
    line-height: 1.45;
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.45);
    pointer-events: none;
    white-space: normal;
    opacity: 0;
    visibility: hidden;
  }

  .info-tip.open {
    opacity: 1;
    visibility: visible;
  }

  @supports (corner-shape: superellipse(2)) {
    .info-tip {
      corner-shape: superellipse(2);
    }
  }

  .info-tip.top {
    bottom: calc(100% + 8px);
    left: 50%;
    transform: translateX(-50%) translateY(4px);
  }
  .info-tip.top.open {
    transform: translateX(-50%) translateY(0);
  }

  .info-tip.bottom {
    top: calc(100% + 8px);
    left: 50%;
    transform: translateX(-50%) translateY(-4px);
  }
  .info-tip.bottom.open {
    transform: translateX(-50%) translateY(0);
  }

  .info-tip.right {
    left: calc(100% + 8px);
    top: 50%;
    transform: translateY(-50%) translateX(-4px);
  }
  .info-tip.right.open {
    transform: translateY(-50%) translateX(0);
  }

  .info-tip.left {
    right: calc(100% + 8px);
    top: 50%;
    transform: translateY(-50%) translateX(4px);
  }
  .info-tip.left.open {
    transform: translateY(-50%) translateX(0);
  }

  @media (prefers-reduced-motion: no-preference) {
    .info-tip {
      transition:
        opacity 180ms cubic-bezier(0.22, 0.8, 0.28, 1),
        transform 180ms cubic-bezier(0.22, 0.8, 0.28, 1),
        visibility 180ms cubic-bezier(0.22, 0.8, 0.28, 1);
    }
  }
</style>
