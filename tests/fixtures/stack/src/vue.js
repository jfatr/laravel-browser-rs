import './style.css';
import { createPinia, defineStore } from 'pinia';
import { createApp } from 'vue';
import { createRouter, createWebHistory } from 'vue-router';
import App from './App.vue';
import People from './People.vue';

export const useToasts = defineStore('toasts', { state: () => ({ text: '' }) });
const router = createRouter({
  history: createWebHistory('/vue'),
  routes: [
    { path: '/', component: People },
    { path: '/people/:id', component: () => import('./Person.vue'), props: true },
  ],
});
createApp(App).use(createPinia()).use(router).mount('#app');
