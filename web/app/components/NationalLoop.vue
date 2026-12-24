<script setup lang="ts">
const video = ref<HTMLVideoElement>()
const playing = ref(false)
let observer: IntersectionObserver | undefined

onMounted(() => {
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return
  // Starts once, the first time it is seen. After that, only the button decides.
  observer = new IntersectionObserver(
    ([entry]) => {
      if (!entry?.isIntersecting) return
      observer?.disconnect()
      video.value?.play().catch(() => {})
    },
    { threshold: 0.4 },
  )
  observer.observe(video.value!)
})

onBeforeUnmount(() => observer?.disconnect())

function toggle() {
  if (video.value?.paused) video.value.play()
  else video.value?.pause()
}
</script>

<template>
  <figure>
    <div class="window">
      <video
        ref="video"
        muted
        loop
        playsinline
        preload="none"
        poster="/video/loop-poster.webp"
        width="2560"
        height="1640"
        aria-label="Doppler looping the past hour of radar across the United States"
        @play="playing = true"
        @pause="playing = false"
      >
        <source src="/video/loop-1280.mp4" type="video/mp4" media="(max-width: 767px)" />
        <source src="/video/loop.mp4" type="video/mp4" />
      </video>
    </div>
    <figcaption class="muted">
      <span>Recorded in Doppler, December 24, 2026.</span>
      <button type="button" @click="toggle">{{ playing ? 'Pause the loop' : 'Play the loop' }}</button>
    </figcaption>
  </figure>
</template>

<style scoped>
video {
  aspect-ratio: 2560 / 1640;
}

figcaption {
  display: flex;
  justify-content: space-between;
  gap: 24px;
  padding-top: 16px;
  font-size: 14px;
  line-height: 20px;
}

button {
  flex: none;
  padding: 0;
  border: 0;
  background: none;
  color: var(--text);
  font: inherit;
  font-weight: 500;
  text-underline-offset: 4px;
  cursor: pointer;
}

button:hover {
  text-decoration: underline;
}
</style>
