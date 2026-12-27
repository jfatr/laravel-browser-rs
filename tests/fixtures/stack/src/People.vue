<script setup>
import { computed, onMounted, ref } from 'vue';
const people = ref([]);
const filter = ref('');
const descending = ref(false);
const shown = computed(() => {
  const found = people.value.filter(({ name }) => name.toLowerCase().includes(filter.value.toLowerCase()));
  return found.toSorted((a, b) => a.name.localeCompare(b.name) * (descending.value ? -1 : 1));
});
onMounted(async () => { people.value = await (await fetch('/api/people.json')).json() });
</script>
<template>
  <h1 class="text-2xl font-bold">People</h1>
  <input id="filter" v-model="filter" placeholder="Filter" class="my-3 w-full rounded border px-2 focus:ring-2">
  <button id="sort" class="rounded border px-2" @click="descending = !descending">Sort</button>
  <TransitionGroup tag="ul" class="grid grid-cols-1 gap-2 md:grid-cols-3" id="people">
    <li v-for="person in shown" :key="person.id" class="group rounded-lg p-3 shadow">
      <RouterLink :to="`/people/${person.id}`">{{ person.name }}</RouterLink>
      <span class="hidden group-hover:inline">{{ person.role }}</span>
    </li>
  </TransitionGroup>
  <p v-if="shown.length === 0">Nobody</p>
</template>
