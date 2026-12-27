<script setup>
import { nextTick, reactive, ref, useTemplateRef } from 'vue';
import { useRouter } from 'vue-router';
import { useToasts } from './vue.js';
const { id } = defineProps({ id: String });
const router = useRouter();
const toasts = useToasts();
const asking = ref(false);
const cancel = useTemplateRef('cancel');
const form = reactive({ name: '', role: 'Reader', active: true });
const error = ref('');
const save = () => {
  error.value = form.name.trim() ? '' : 'A name is needed';
  if (!error.value) toasts.text = `Saved ${form.name} as ${form.role}${form.active ? '' : ', inactive'}`;
};
const ask = async () => { asking.value = true; await nextTick(); cancel.value.focus() };
const remove = () => { asking.value = false; toasts.text = `Removed ${id}`; router.push('/') };
</script>
<template>
  <h1 class="text-2xl">Person {{ id }}</h1>
  <form class="space-y-2" @submit.prevent="save">
    <label class="block">Name <input id="name" v-model.trim="form.name" class="border"></label>
    <select id="role" v-model="form.role" class="border"><option>Reader</option><option>Editor</option></select>
    <label><input id="active" v-model="form.active" type="checkbox"> Active</label>
    <p v-if="error" role="alert" class="text-red-600">{{ error }}</p>
    <button class="rounded bg-blue-600 px-3 text-white disabled:opacity-50">Save</button>
    <button id="remove" type="button" @click="ask">Remove</button>
  </form>
  <Teleport to="body">
    <Transition name="fade">
      <div v-if="asking" id="overlay" class="fixed inset-0 z-50 flex items-center justify-center bg-black/50" @click.self="asking = false" @keydown.esc="asking = false">
        <div role="dialog" class="rounded bg-white p-6"><p>Are you sure?</p>
          <button ref="cancel" id="cancel" @click="asking = false">Cancel</button> <button id="confirm" @click="remove">Yes</button></div>
      </div>
    </Transition>
  </Teleport>
</template>
