<script setup>
import { useToasts } from './vue.js';
const toasts = useToasts();
</script>
<template>
  <nav class="sticky top-0 flex gap-4 bg-slate-800 p-4 text-white"><RouterLink to="/">People</RouterLink></nav>
  <main class="mx-auto max-w-2xl p-6"><RouterView /></main>
  <Transition name="fade"><p v-if="toasts.text" id="toast" class="fixed right-4 bottom-4 rounded bg-green-700/90 p-3 text-white">{{ toasts.text }}</p></Transition>
</template>
<style>
.fade-enter-active, .fade-leave-active { transition: opacity .15s }
.fade-enter-from, .fade-leave-to { opacity: 0 }
</style>
