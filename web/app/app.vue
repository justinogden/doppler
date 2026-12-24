<script setup lang="ts">
const details = [
  {
    name: 'Radar sites',
    text: 'View live data from any of 155 NEXRAD sites across the country.',
  },
  {
    name: 'Live updates',
    text: 'New radar data appears on the map a few seconds after it’s scanned.',
  },
  {
    name: 'Tilt selection',
    text: 'View the radar’s higher elevation angles to see further up into a storm.',
  },
  {
    name: 'Pointer readout',
    text: 'See the radar value, distance from the radar, and beam height at any point on the map.',
  },
  {
    name: 'Your location',
    text: 'Center the map on where you are. Doppler only asks for your location when you use this.',
  },
  {
    name: 'Memory only',
    text: 'Radar data is kept in memory and isn’t saved to disk.',
  },
]
</script>

<template>
  <a class="skip" href="#main">Skip to content</a>

  <header class="wrap">
    <a href="/" aria-label="Doppler home"><img src="/images/icon.png" width="40" height="40" alt="" /></a>
    <DownloadButton small />
  </header>

  <main id="main">
    <section class="hero wrap">
      <div class="intro">
        <h1>Doppler</h1>
        <p class="claim">Live weather radar for your Mac.</p>
        <p class="lede">
          View live NEXRAD radar with tornado and severe thunderstorm warnings from the National Weather
          Service.
        </p>
        <div class="action">
          <DownloadButton />
        </div>
      </div>
      <picture class="window">
        <source media="(max-width: 767px)" srcset="/images/hero-square.webp" width="1240" height="1240" />
        <img
          src="/images/hero-2560.webp"
          srcset="/images/hero-1280.webp 1280w, /images/hero-2560.webp 2560w"
          sizes="(min-width: 1080px) 640px, 100vw"
          width="2560"
          height="1640"
          fetchpriority="high"
          alt="Doppler showing a line of storms over Buffalo, New York, inside a severe thunderstorm warning outline."
        />
      </picture>
    </section>

    <section class="wrap">
      <h2>Radar views</h2>
      <ProductViews />
    </section>

    <section class="wrap">
      <h2>National radar</h2>
      <NationalLoop />
    </section>

    <section class="wrap blocks">
      <div class="block">
        <img
          class="window"
          src="/images/warning.webp"
          width="1940"
          height="1370"
          loading="lazy"
          alt="A tornado warning outlined in red over Muhlenberg County, Kentucky, with its full text beside the map."
        />
        <h3>Weather warnings</h3>
        <p class="muted">
          Doppler checks the National Weather Service every 20 seconds for tornado and severe
          thunderstorm warnings. Each one is outlined on the map, with its full text available.
        </p>
      </div>
      <div class="block">
        <img
          class="window"
          src="/images/raw-smooth.webp"
          width="1300"
          height="1300"
          loading="lazy"
          alt="One storm split down the middle: square radar bins on the left, smoothed echoes on the right."
        />
        <h3>Smoothing</h3>
        <p class="muted">
          View the raw radar data (left) or a smoothed version that’s easier on the eyes (right).
        </p>
      </div>
    </section>

    <section class="wrap">
      <dl class="details">
        <div v-for="detail in details" :key="detail.name">
          <dt>{{ detail.name }}</dt>
          <dd class="muted">{{ detail.text }}</dd>
        </div>
      </dl>
    </section>

    <section class="closing wrap">
      <img src="/images/icon.png" width="96" height="96" loading="lazy" alt="" />
      <h2>Get Doppler</h2>
      <DownloadButton />
    </section>
  </main>

  <footer class="wrap muted">
    <p>Don’t rely on Doppler as your only source of warnings.</p>
    <p>
      Radar from NOAA. Warnings from the National Weather Service. Maps from the US Census Bureau and
      Natural Earth.
    </p>
  </footer>
</template>

<style scoped>
.skip {
  position: absolute;
  z-index: 1;
  top: 12px;
  left: -999px;
  padding: 8px 16px;
  background: var(--text);
  color: #0a0a0a;
}

.skip:focus {
  left: 12px;
}

header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 64px;
}

header img {
  width: 40px;
}

section {
  padding-block: var(--section);
}

section + section {
  padding-top: 0;
}

.hero {
  display: grid;
  grid-template-columns: minmax(0, 3fr) minmax(0, 5fr);
  align-items: center;
  gap: 48px;
  padding-block: 72px 96px;
}

h1 {
  margin-left: -0.05em;
  font-size: 64px;
  font-weight: 450;
  line-height: 1;
  letter-spacing: -0.06em;
}

.claim {
  padding-top: 16px;
  font-size: 20px;
  line-height: 28px;
  letter-spacing: -0.04em;
}

.hero .lede {
  padding-top: 12px;
}

.action {
  padding-top: 24px;
}

section > h2 {
  padding-bottom: 32px;
}

.blocks {
  display: grid;
  /* Matches the two pictures' shapes, so they come out the same height. */
  grid-template-columns: minmax(0, 1940fr) minmax(0, 1370fr);
  gap: 24px;
}

.block h3 {
  padding-top: 24px;
}

.block p {
  max-width: 34em;
  padding-top: 8px;
}

.details {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 1px;
  background: var(--line);
  border-block: 1px solid var(--line);
}

.details div {
  padding: 32px 32px 40px 0;
  background: #000;
}

.details div:not(:nth-child(3n + 1)) {
  padding-left: 32px;
}

dt {
  font-weight: 500;
}

dd {
  padding-top: 8px;
}

.closing {
  display: grid;
  justify-items: center;
  text-align: center;
}

.closing img {
  width: 96px;
}

.closing h2 {
  padding-block: 16px 32px;
}

footer {
  display: flex;
  justify-content: space-between;
  gap: 8px 48px;
  padding-block: 32px;
  font-size: 14px;
  line-height: 20px;
}

@media (max-width: 959px) {
  .hero {
    grid-template-columns: minmax(0, 1fr);
  }
}

@media (max-width: 767px) {
  .hero {
    gap: 40px;
    padding-block: 32px 64px;
  }

  .blocks,
  .details {
    grid-template-columns: minmax(0, 1fr);
  }

  section > h2 {
    padding-bottom: 24px;
  }

  .blocks {
    gap: 48px;
  }

  .details div,
  .details div:not(:nth-child(3n + 1)) {
    padding: 24px 0;
  }

  footer {
    flex-direction: column;
  }
}
</style>
