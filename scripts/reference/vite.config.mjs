import { resolve } from 'node:path'
const home = process.env.HOME
const { default: tailwindcss } = await import(`${home}/projects/shotpoet/desktop-electron/ui/node_modules/@tailwindcss/vite/dist/index.mjs`)
const { default: react } = await import(`${home}/projects/shotpoet/desktop-electron/ui/node_modules/@vitejs/plugin-react/dist/index.js`)

// 参照用的旧客户端渲染层：注入桌面桥的占位，让界面按桌面客户端的布局渲染
const root = `${home}/projects/shotpoet/desktop-electron/ui`
const stub = `<script>
const make = (path) => new Proxy(function () {}, {
  get: (_, key) => {
    if (key === 'platform') return 'darwin'
    if (key === 'then') return undefined
    return make(path + '.' + String(key))
  },
  apply: (_, __, args) => {
    if (/on[A-Z]/.test(path.split('.').pop())) return () => {}
    if (path.endsWith('.info')) return Promise.resolve({ version: '0.7.0', platform: 'darwin', arch: 'arm64' })
    if (path.endsWith('.workspace.get')) return Promise.resolve('/Users/me/ShotPoet')
    if (path.endsWith('.credentials.available')) return Promise.resolve(true)
    if (path.endsWith('.credentials.list')) return Promise.resolve([])
    if (path.endsWith('.runner.status')) return Promise.resolve({ state: 'ready' })
    if (path.endsWith('.updater.status')) return Promise.resolve({ state: 'idle' })
    if (path.endsWith('.files.missing')) return Promise.resolve([])
    return Promise.resolve(undefined)
  },
})
window.shotpoet = make('shotpoet')
</script>`

export default {
  root,
  plugins: [react(), tailwindcss(), { name: 'bridge-stub', transformIndexHtml: (html) => html.replace('<head>', '<head>' + stub) }],
  clearScreen: false,
  server: { port: Number(process.env.REFERENCE_PORT || 2904), strictPort: true, host: '127.0.0.1', proxy: { '/api': { target: process.env.SHOTPOET_BACKEND, changeOrigin: false } } },
}
