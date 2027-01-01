import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import vue from '@vitejs/plugin-vue';

// Each address below its page belongs to that page's router.
const pages = ['vue', 'react', 'alpine'];
const fallback = {
  name: 'pages',
  configurePreviewServer: ({ middlewares }) => {
    middlewares.use((request, _, next) => {
      const page = pages.find((name) => request.url === `/${name}` || request.url.startsWith(`/${name}/`));
      if (page) request.url = `/${page}.html`;
      next();
    });
  },
};

export default {
  plugins: [vue(), react(), tailwindcss(), fallback],
  build: { rollupOptions: { input: pages.map((name) => `${name}.html`) } },
};
