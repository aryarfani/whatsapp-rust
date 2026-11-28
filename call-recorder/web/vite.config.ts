import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [react()],
  server: {
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:3030',
        changeOrigin: true,
        configure(proxy) {
          proxy.on('proxyReq', (outgoing, request) => {
            if (request.headers.origin === 'http://127.0.0.1:5173' ||
                request.headers.origin === 'http://localhost:5173') {
              outgoing.setHeader('Origin', 'http://127.0.0.1:3030')
            }
          })
        },
      },
    },
  },
})

