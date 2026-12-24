<script setup lang="ts">
defineProps<{ small?: boolean }>()

const url =
  'https://github.com/taylorotwell/doppler/releases/latest/download/doppler-macos-aarch64.app.zip'
</script>

<template>
  <a class="button" :class="{ small }" :href="url">{{ small ? 'Download' : 'Download for Mac' }}</a>
</template>

<style scoped>
.button {
  display: inline-flex;
  align-items: center;
  height: 44px;
  padding-inline: 20px;
  border-radius: 999px;
  background: var(--text);
  color: #0a0a0a;
  font-weight: 500;
  text-decoration: none;
  transition: background 0.15s;
}

.button:hover {
  background: #fff;
}

.small {
  height: 36px;
  padding-inline: 16px;
  font-size: 14px;
}
</style>
