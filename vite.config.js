import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

const rootDir = fileURLToPath(new URL('.', import.meta.url));
const VIRTUAL_LOCALE_PREFIX = 'virtual:i18n-locale/';
const RESOLVED_LOCALE_PREFIX = `\0${VIRTUAL_LOCALE_PREFIX}`;

const DEV_LOCALE_EXPORTS = {
  'zh-CN': "export { zhCN as default } from '/src/i18n/locales/zh-CN.ts';",
  'zh-TW': "export { zhTW as default } from '/src/i18n/resources.ts';",
  en: "export { en as default } from '/src/i18n/locales/en.ts';",
  ja: "export { jaOverrides as default } from '/src/i18n/ja.ts';",
  ru: "export { ru as default } from '/src/i18n/ru.ts';",
  tr: "export { tr as default } from '/src/i18n/locales/tr.ts';",
  'pt-BR': "export { ptBR as default } from '/src/i18n/locales/pt-BR.ts';",
};

/**
 * Emits one pure flat JS dictionary chunk per locale during production builds
 * (including build-time precomputed `zh-TW` and English fallbacks baked into
 * `ja`/`ru`/`pt-BR`), while preserving instant HMR in `vite dev`.
 */
function i18nPerLocalePlugin() {
  let isBuild = false;
  let bundledResourcesPromise = null;

  async function loadBuildResources() {
    if (!bundledResourcesPromise) {
      bundledResourcesPromise = (async () => {
        const esbuild = await import('esbuild');
        const built = await esbuild.build({
          entryPoints: [path.resolve(rootDir, 'src/i18n/resources.ts')],
          bundle: true,
          write: false,
          format: 'esm',
          platform: 'node',
        });
        const code = built.outputFiles[0]?.text ?? '';
        const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf8').toString('base64')}`;
        return import(/* @vite-ignore */ dataUrl);
      })();
    }
    return bundledResourcesPromise;
  }

  return {
    name: 'ecpa-i18n-per-locale',
    enforce: 'pre',
    configResolved(config) {
      isBuild = config.command === 'build';
    },
    resolveId(source, importer) {
      if (source === './localeLoader' && importer?.replaceAll('\\', '/').endsWith('/src/i18n/index.tsx')) {
        return path.resolve(rootDir, 'src/i18n/localeLoader.browser.ts');
      }
      if (source.startsWith(VIRTUAL_LOCALE_PREFIX)) {
        return `${RESOLVED_LOCALE_PREFIX}${source.slice(VIRTUAL_LOCALE_PREFIX.length)}`;
      }
      return null;
    },
    async load(id) {
      if (!id.startsWith(RESOLVED_LOCALE_PREFIX)) return null;
      const locale = id.slice(RESOLVED_LOCALE_PREFIX.length);
      if (!isBuild) {
        return DEV_LOCALE_EXPORTS[locale] ?? DEV_LOCALE_EXPORTS.en;
      }
      const resources = await loadBuildResources();
      let dict;
      if (locale === 'zh-CN') dict = resources.zhCN;
      else if (locale === 'zh-TW') dict = resources.zhTW;
      else if (locale === 'en') dict = resources.en;
      else if (locale === 'tr') dict = resources.tr;
      else if (locale === 'ja') dict = { ...resources.en, ...resources.ja };
      else if (locale === 'ru') dict = { ...resources.en, ...resources.ru };
      else if (locale === 'pt-BR') dict = { ...resources.en, ...resources.ptBR };
      else dict = resources.en;
      return `export default ${JSON.stringify(dict)};`;
    },
  };
}

const CODEMIRROR_PKGS = /\/node_modules\/(?:@codemirror\/|@uiw\/|@lezer\/|crelt\/|style-mod\/|w3c-keyname\/)/;
const MARKDOWN_PKGS = /\/node_modules\/(?:react-markdown\/|remark-[^/]+\/|rehype-[^/]+\/|micromark[^/]*\/|mdast-[^/]+\/|hast-[^/]+\/|unist-[^/]+\/|vfile[^/]*\/|unified\/|property-information\/|comma-separated-tokens\/|space-separated-tokens\/|html-url-attributes\/|devlop\/|decode-named-character-reference\/|character-entities[^/]*\/|bail\/|is-plain-obj\/|trough\/|zwitch\/|longest-streak\/|markdown-table\/|trim-lines\/|ccount\/|escape-string-regexp\/|estree-[^/]+\/|html-void-elements\/|stringify-entities\/|parse-entities\/|character-reference-invalid\/|is-(?:alphabetical|alphanumerical|decimal|hexadecimal)\/|style-to-js\/|style-to-object\/|inline-style-parser\/)/;

export default defineConfig({
  plugins: [react(), i18nPerLocalePlugin()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ['**/src-tauri/target/**', '**/bin-web/**', '**/bin-work/**'],
    },
    proxy: {
      '/api': { target: process.env.VITE_ECPA_WEB_URL || 'http://127.0.0.1:9317', changeOrigin: false },
      '/v0': { target: process.env.VITE_ECPA_WEB_URL || 'http://127.0.0.1:9317', changeOrigin: false },
      '/v1': { target: process.env.VITE_ECPA_WEB_URL || 'http://127.0.0.1:9317', changeOrigin: false },
      '/v1beta': { target: process.env.VITE_ECPA_WEB_URL || 'http://127.0.0.1:9317', changeOrigin: false },
      '/v8': { target: process.env.VITE_ECPA_WEB_URL || 'http://127.0.0.1:9317', changeOrigin: false },
      '/openai/v1': { target: process.env.VITE_ECPA_WEB_URL || 'http://127.0.0.1:9317', changeOrigin: false },
      '/backend-api/codex': { target: process.env.VITE_ECPA_WEB_URL || 'http://127.0.0.1:9317', changeOrigin: false },
      '/healthz': { target: process.env.VITE_ECPA_WEB_URL || 'http://127.0.0.1:9317', changeOrigin: false },
    },
  },
  build: {
    target: 'es2020',
    outDir: 'dist',
    chunkSizeWarningLimit: 2048,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.startsWith(RESOLVED_LOCALE_PREFIX)) {
            return `i18n-${id.slice(RESOLVED_LOCALE_PREFIX.length)}`;
          }
          const normalizedId = id.replaceAll('\\', '/');
          if (!normalizedId.includes('/node_modules/')) return undefined;
          if (normalizedId.includes('/node_modules/@tauri-apps/')) return 'tauri-vendor';
          if (normalizedId.includes('/node_modules/@dnd-kit/')) return 'dnd-vendor';
          if (normalizedId.includes('/node_modules/lucide-react/')) return 'icons-vendor';
          if (
            normalizedId.includes('/node_modules/react/')
            || normalizedId.includes('/node_modules/react-dom/')
            || normalizedId.includes('/node_modules/scheduler/')
          ) return 'react-vendor';
          if (CODEMIRROR_PKGS.test(normalizedId)) return 'codemirror-vendor';
          if (MARKDOWN_PKGS.test(normalizedId)) return 'markdown-vendor';
          if (normalizedId.includes('/node_modules/yaml/')) return 'yaml-vendor';
          if (normalizedId.includes('/node_modules/diff/')) return 'diff-vendor';
          return 'vendor';
        },
      },
    },
  },
});
