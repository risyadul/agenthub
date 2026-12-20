import { readFileSync, writeFileSync } from 'node:fs'

const read = (path) => readFileSync(path, 'utf8')
const html = read('dist/mockup/index.html')
// Vite lists runtime modules. Include the fonts and CSS dependencies separately.
const { devDependencies } = JSON.parse(read('package.json'))
const fonts = Object.keys(devDependencies).filter((name) => name.startsWith('@fontsource'))
const notices = [
  read('dist/mockup/.vite/license.md'),
  ...fonts.map((name) => read('node_modules/' + name + '/LICENSE')),
  read('node_modules/tailwindcss/LICENSE'),
  read('node_modules/shadcn/LICENSE.md'),
]
  .join('\n\n')
  .replaceAll('&', '&amp;')
  .replaceAll('<', '&lt;')
  .replace(/[ \t]+$/gm, '')

writeFileSync(
  'mockup.html',
  html.replace('</body>', () => '<pre hidden id="licenses">' + notices + '</pre>\n</body>'),
)
