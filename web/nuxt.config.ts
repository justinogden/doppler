const title = 'Doppler: live weather radar for the Mac'
const description =
  'Doppler is a native Mac app for live NEXRAD radar and National Weather Service warnings.'

export default defineNuxtConfig({
  compatibilityDate: '2026-12-24',
  css: ['@fontsource-variable/geist/index.css', '~/assets/main.css'],
  app: {
    head: {
      htmlAttrs: { lang: 'en' },
      title,
      meta: [
        { name: 'description', content: description },
        { name: 'theme-color', content: '#000000' },
        { name: 'color-scheme', content: 'dark' },
        { property: 'og:title', content: title },
        { property: 'og:description', content: description },
        { property: 'og:type', content: 'website' },
      ],
      link: [{ rel: 'icon', type: 'image/svg+xml', href: '/icon.svg' }],
    },
  },
})
