<script setup lang="ts">
const views = [
  {
    id: 'reflectivity',
    name: 'Reflectivity',
    text: 'This is the radar picture you know from the evening news. The radar sends out a pulse and measures how much of it bounces back from the rain, snow, or hail it hits. Light rain shows up in greens, and heavier rain moves into yellow, orange, and red.',
    alt: 'Reflectivity: a band of green, yellow and orange echoes runs from Jamestown through Buffalo to Lake Ontario.',
  },
  {
    id: 'velocity',
    name: 'Velocity',
    text: 'Velocity shows how fast the wind is carrying rain toward the radar or away from it. Green is coming toward the radar and red is moving away. When a patch of bright green sits right up against bright red, the wind is changing direction over a very short distance, and that can mean the storm is rotating.',
    alt: 'Velocity: green to the south and west of Buffalo, red to the north and east.',
  },
  {
    id: 'storm-relative',
    name: 'Storm relative',
    text: 'A storm that’s racing along at 50 miles an hour can hide what the wind is doing inside it. This view subtracts the storm’s own movement, so you see the wind as if you were traveling along with it. Rotation that’s hard to pick out in regular velocity is often much easier to see here.',
    alt: 'Storm-relative velocity: the same storm with its own motion removed, leaving a red band through Buffalo beside green.',
  },
  {
    id: 'correlation',
    name: 'Correlation',
    text: 'Correlation tells you how much the things in the air look like each other. Raindrops are all pretty similar, so plain rain fills the map with deep red. Hail, melting snow, birds, and bugs are more of a jumble and show up in other colors.',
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
            sizes="(min-width: 1080px) 1032px, 100vw"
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

.panel p {
  max-width: 46em;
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
