import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
const api = process.env.PROKRUST_API_PROXY || 'http://127.0.0.1:8080'
export default defineConfig({
  plugins: [vue()],
  base: '/ui/',
  server: {
    proxy: {
      '/auth/': { target: api, changeOrigin: false },
      '/prokrust.api.v1alpha1.': {
        target: api,
        changeOrigin: false,
      },
      '/prokrust.performance.v1.': {
        target: api,
        changeOrigin: false,
      },
      '/prokrust.profile.v1.': {
        target: api,
        changeOrigin: false,
      },
    },
  },
  build: { sourcemap: false },
})
