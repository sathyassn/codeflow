// Builds the reference page into parts/reference/out/. Run it through `npm run page` in ui/.
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';

const ui = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

export default defineConfig({
  root: ui,
  base: './',
  publicDir: false,
  // Vite 8 turns JSX into calls of react/jsx-runtime by itself, as tsconfig.json asks.
  build: {
    outDir: path.join(ui, 'parts', 'reference', 'out'),
    emptyOutDir: true,
    rollupOptions: { input: path.join(ui, 'parts', 'reference', 'index.html') },
  },
});
