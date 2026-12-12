import { createApp } from 'vue'
import PrimeVue from 'primevue/config'
import { definePreset } from '@primeuix/themes'
import Aura from '@primeuix/themes/aura'
import App from './App.vue'
import { createBrowserUiRouter } from './router'
import './style.css'
import { initializeTheme } from './theme'

initializeTheme()
const theme = definePreset(Aura, {
  semantic: {
    primary: {
      50: '#f5f8eb',
      100: '#e7efce',
      200: '#d5e7a5',
      300: '#bfd87a',
      400: '#98b747',
      500: '#627e0d',
      600: '#536b0b',
      700: '#455909',
      800: '#374709',
      900: '#2a3608',
      950: '#182004',
    },
    colorScheme: {
      light: {
        primary: {
          color: '{primary.500}',
          contrastColor: '#ffffff',
          hoverColor: '{primary.600}',
          activeColor: '{primary.700}',
        },
      },
      dark: {
        surface: {
          0: '#ffffff',
          50: '#fafafa',
          100: '#f1f1f2',
          200: '#dedee1',
          300: '#bcbcc2',
          400: '#a1a1aa',
          500: '#82828b',
          600: '#585860',
          700: '#38383d',
          800: '#242427',
          900: '#171719',
          950: '#0a0a0b',
        },
        primary: {
          color: '{primary.300}',
          contrastColor: '#0a0a0b',
          hoverColor: '{primary.200}',
          activeColor: '{primary.400}',
        },
      },
    },
  },
  components: {
    button: {
      root: { borderRadius: '6px', label: { fontWeight: '550' } },
      colorScheme: {
        dark: {
          root: {
            primary: {
              background: '{primary.500}',
              hoverBackground: '{primary.600}',
              activeBackground: '{primary.700}',
              borderColor: '{primary.500}',
              hoverBorderColor: '{primary.600}',
              activeBorderColor: '{primary.700}',
              color: '#ffffff',
              hoverColor: '#ffffff',
              activeColor: '#ffffff',
            },
          },
        },
      },
    },
  },
})
createApp(App)
  .use(createBrowserUiRouter())
  .use(PrimeVue, { theme: { preset: theme, options: { darkModeSelector: '.dark' } } })
  .mount('#app')
