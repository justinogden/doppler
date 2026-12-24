<script setup lang="ts">
const views = [
  {
    id: 'reflectivity',
    name: 'Reflectivity',
    text: 'How strongly the storm echoes, in dBZ. Orange and red mark the heaviest rain and hail.',
    alt: 'Reflectivity: a band of green, yellow and orange echoes runs from Jamestown through Buffalo to Lake Ontario.',
  },
  {
    id: 'velocity',
    name: 'Velocity',
    text: 'Wind toward the radar in green, away from it in red. Doppler unfolds speeds past the radar’s limit.',
    alt: 'Velocity: green to the south and west of Buffalo, red to the north and east.',
  },
  {
    id: 'storm-relative',
    name: 'Storm relative',
    text: 'The same wind with the storm’s own motion taken off, which makes rotation easier to find.',
    alt: 'Storm-relative velocity: the same storm with its own motion removed, leaving a red band through Buffalo beside green.',
  },
  {
    id: 'correlation',
    name: 'Correlation',
    text: 'How alike the targets are. Rain sits close to 1. Lower values can be hail, birds or debris.',
    alt: 'Correlation coefficient: mostly deep red values near 1, with scattered lower values.',
  },
]

// The hero already shows this storm's reflectivity.
const current = ref(1)
const tabs = ref<HTMLButtonElement[]>([])

function move(event: KeyboardEvent) {
  const last = views.length - 1
  const next = {
    ArrowRight: current.value === last ? 0 : current.value + 1,
    ArrowLeft: current.value === 0 ? last : current.value - 1,
    Home: 0,
    End: last,
  }[event.key]
  if (next === undefined) return
  event.preventDefault()
  current.value = next
  tabs.value[next]?.focus()
}
</script>

<template>
  <div>
    <div class="tabs" role="tablist" aria-label="Radar views" @keydown="move">
      <button
        v-for="(view, i) in views"
        :id="`tab-${view.id}`"
        :key="view.id"
        ref="tabs"
        type="button"
        role="tab"
        :aria-selected="i === current"
        :aria-controls="`panel-${view.id}`"
        :tabindex="i === current ? 0 : -1"
        @click="current = i"
      >
        {{ view.name }}
      </button>
    </div>
    <div class="panels">
      <div
        v-for="(view, i) in views"
        :id="`panel-${view.id}`"
        :key="view.id"
        class="panel"
        :class="{ shown: i === current }"
        role="tabpanel"
        :aria-labelledby="`tab-${view.id}`"
        :inert="i !== current"
      >
        <p class="muted">{{ view.text }}</p>
        <div class="window">
          <img
            :src="`/images/${view.id}-2560.webp`"
            :srcset="`/images/${view.id}-1280.webp 1280w, /images/${view.id}-2560.webp 2560w`"
            sizes="(min-width: 1448px) 1400px, 100vw"
            width="2560"
            height="1640"
            loading="lazy"
            :alt="view.alt"
          />
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.tabs {
  display: flex;
  gap: 32px;
  overflow-x: auto;
  border-bottom: 1px solid var(--line);
  scrollbar-width: none;
}

button {
  flex: none;
  padding: 12px 0;
  border: 0;
  border-bottom: 2px solid transparent;
  background: none;
  color: var(--muted);
  font: inherit;
  font-weight: 500;
  cursor: pointer;
  transition: color 0.15s;
}

button:hover {
  color: var(--text);
}

button:focus-visible {
  outline-offset: -2px;
}

button[aria-selected='true'] {
  border-color: var(--text);
  color: var(--text);
}

.panels {
  display: grid;
}

/* Every view stays in place, so switching changes the radar and nothing around it. */
.panel {
  grid-area: 1 / 1;
  display: grid;
  grid-template-rows: 1fr auto;
  gap: 24px;
  min-width: 0;
  padding-top: 24px;
  visibility: hidden;
  opacity: 0;
  transition:
    opacity 0.18s,
    visibility 0.18s;
}

.shown {
  visibility: visible;
  opacity: 1;
}

@media (max-width: 767px) {
  .tabs {
    gap: 24px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .panel {
    transition: none;
  }
}
</style>
