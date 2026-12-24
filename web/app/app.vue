<script setup lang="ts">
const details = [
  {
    name: 'All 155 radars',
    text: 'Click any site on the map, or press ⌘K and type its name.',
  },
  {
    name: 'New data as it’s scanned',
    text: 'Each slice reaches the map a few seconds after the radar scans it, so you don’t wait for a full sweep.',
  },
  {
    name: 'Every tilt',
    text: 'Use the up and down arrows to climb through the storm, one radar angle at a time.',
  },
  {
    name: 'A reading at the pointer',
    text: 'Point anywhere to see the value there, how far it is from the radar, and how high the beam is.',
  },
  {
    name: 'Your location',
    text: 'Press L to fly to where you are. macOS asks for permission the first time.',
  },
  {
    name: 'Nothing piling up',
    text: 'Radar data stays in memory and is never written to your disk.',
  },
]
</script>

<template>
  <a class="skip" href="#main">Skip to content</a>

  <header class="wrap">
    <a href="/" aria-label="Doppler home"><img src="/images/icon.png" width="40" height="40" alt="" /></a>
    <nav aria-label="Page">
      <a href="#views">Views</a>
      <a href="#national">National</a>
      <a href="#warnings">Warnings</a>
    </nav>
    <DownloadButton small />
  </header>

  <main id="main">
    <section class="hero wrap">
      <div class="intro">
        <h1>Doppler</h1>
        <p class="claim">Live weather radar, native on the Mac.</p>
        <p class="lede">
          Watch storms move, see the wind inside them, and read every tornado and severe thunderstorm
          warning on one map.
        </p>
        <div class="action">
          <DownloadButton />
          <span class="muted">For Macs with Apple silicon</span>
        </div>
      </div>
      <picture class="window">
        <source media="(max-width: 767px)" srcset="/images/hero-square.webp" width="1240" height="1240" />
        <img
          src="/images/hero-2560.webp"
          srcset="/images/hero-1280.webp 1280w, /images/hero-2560.webp 2560w"
          sizes="(min-width: 1100px) 64vw, 100vw"
          width="2560"
          height="1640"
          fetchpriority="high"
          alt="Doppler showing a line of storms over Buffalo, New York, inside a severe thunderstorm warning outline."
        />
      </picture>
    </section>

    <section id="views" class="wrap">
      <div class="heading">
        <h2>One storm, four views</h2>
        <p class="lede">
          Severe storms near Buffalo, New York, on December 24, 2026. All four come from the same radar
          at the same moment.
        </p>
      </div>
      <ProductViews />
    </section>

    <section id="national" class="wrap">
      <div class="heading">
        <h2>Start with the whole country</h2>
        <p class="lede">
          Zoom out to see the lower 48 on one map, and press Space to loop the past hour. Zoom in on a
          storm and Doppler switches to a live radar nearby.
        </p>
      </div>
      <NationalLoop />
    </section>

    <section id="warnings" class="wrap blocks">
      <div class="block">
        <img
          class="window"
          src="/images/warning.webp"
          width="1940"
          height="1370"
          loading="lazy"
          alt="A tornado warning outlined in red over Muhlenberg County, Kentucky, with its full text beside the map."
        />
        <h3>Warnings in full</h3>
        <p class="muted">
          Doppler checks the National Weather Service every 20 seconds for tornado and severe
          thunderstorm warnings. Click an outline to read what it says.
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
        <h3>Raw or smooth</h3>
        <p class="muted">
          Press S to switch between the radar’s own bins, on the left, and smoothed echoes, on the
          right.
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
      <img src="/images/icon.png" width="128" height="128" loading="lazy" alt="" />
      <h2>Get Doppler</h2>
      <DownloadButton />
      <p class="muted">For Macs with Apple silicon</p>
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
  gap: 24px;
  height: 64px;
}

header img {
  width: 40px;
}

nav {
  display: flex;
  gap: 24px;
  margin-right: auto;
  font-size: 14px;
}

nav a {
  color: var(--muted);
  text-decoration: none;
  transition: color 0.15s;
}

nav a:hover {
  color: var(--text);
}

section {
  padding-block: var(--section);
}

section + section {
  padding-top: 0;
}

.hero {
  display: grid;
  grid-template-columns: minmax(0, 4fr) minmax(0, 8fr);
  align-items: center;
  gap: 48px;
  min-height: min(calc(100svh - 64px), 860px);
  padding-block: 48px;
}

.hero + section {
  padding-top: var(--section);
  scroll-margin-top: calc(-1 * var(--section));
}

h1 {
  margin-left: -0.05em;
  font-size: clamp(72px, 7.2vw, 104px);
  font-weight: 450;
  line-height: 1;
  letter-spacing: -0.06em;
}

.claim {
  padding-top: 24px;
  font-size: 24px;
  line-height: 32px;
  letter-spacing: -0.04em;
}

.hero .lede {
  padding-top: 12px;
}

.action {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px 16px;
  padding-top: 32px;
  font-size: 14px;
}

.heading {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  align-items: last baseline;
  gap: 24px;
  padding-bottom: 48px;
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
  width: 128px;
}

.closing h2 {
  padding-block: 16px 32px;
}

.closing p {
  padding-top: 16px;
  font-size: 14px;
}

footer {
  display: flex;
  justify-content: space-between;
  gap: 8px 48px;
  padding-block: 32px;
  font-size: 14px;
  line-height: 20px;
}

@media (max-width: 1099px) {
  .hero {
    grid-template-columns: minmax(0, 1fr);
    min-height: 0;
  }
}

@media (max-width: 767px) {
  header {
    justify-content: space-between;
  }

  nav {
    display: none;
  }

  .hero {
    gap: 40px;
    padding-block: 32px 0;
  }

  .heading,
  .blocks,
  .details {
    grid-template-columns: minmax(0, 1fr);
  }

  .heading {
    gap: 16px;
    padding-bottom: 32px;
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
