import { execFileSync, spawnSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, renameSync, rmSync, statSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const manifest = fileURLToPath(new URL('../src-tauri/Cargo.toml', import.meta.url))
const layout = fileURLToPath(new URL('./dmg-layout.dsstore', import.meta.url))
const hdiutil = '/usr/bin/hdiutil'

export function dmgOutputs(args) {
  const bundles = args.find((arg) => arg.startsWith('--bundles='))?.slice('--bundles='.length)
    ?? (args.includes('--bundles') ? args[args.indexOf('--bundles') + 1] : null)
  if (bundles && !bundles.split(',').includes('dmg')) return new Map()
  const metadata = JSON.parse(execFileSync('cargo', [
    'metadata', '--manifest-path', manifest, '--no-deps', '--format-version', '1',
  ], { encoding: 'utf8' }))
  const target = args.find((arg) => arg.startsWith('--target='))?.slice('--target='.length)
    ?? (args.includes('--target') ? args[args.indexOf('--target') + 1] : '')
    ?? ''
  const profile = args.includes('--debug') || args.includes('-d') ? 'debug' : 'release'
  const directory = join(metadata.target_directory, target, profile, 'bundle', 'dmg')
  if (!existsSync(directory)) return new Map()
  return new Map(readdirSync(directory).filter((name) => name.endsWith('.dmg')).map((name) => {
    const path = join(directory, name)
    const info = statSync(path, { bigint: true })
    return [path, `${info.ino}:${info.mtimeNs}:${info.size}`]
  }))
}

export function styleDmg(image) {
  // Recompressing a signed disk image would discard its signature.
  if (spawnSync('/usr/bin/codesign', ['--display', image], { stdio: 'ignore' }).status === 0) return
  const scratch = mkdtempSync(join(dirname(image), '.dmg-layout-'))
  const mount = join(scratch, 'mount')
  const working = join(scratch, 'writable.dmg')
  const finished = join(scratch, 'finished.dmg')
  const run = (path, args) => execFileSync(path, args, { stdio: 'inherit' })
  let mounted = false
  try {
    mkdirSync(mount)
    run(hdiutil, ['convert', image, '-format', 'UDRW', '-o', working, '-quiet'])
    run(hdiutil, ['attach', working, '-mountpoint', mount, '-nobrowse', '-noautoopen', '-owners', 'off', '-quiet'])
    mounted = true
    copyFileSync(layout, join(mount, '.DS_Store'))
    copyFileSync(join(mount, 'VTools.app', 'Contents', 'Resources', 'icon.icns'), join(mount, '.VolumeIcon.icns'))
    run('/usr/bin/SetFile', ['-a', 'C', mount])
    run(hdiutil, ['detach', mount, '-quiet'])
    mounted = false
    run(hdiutil, ['convert', working, '-format', 'UDZO', '-o', finished, '-quiet'])
    run(hdiutil, ['verify', finished, '-quiet'])
    renameSync(finished, image)
    console.log(`Applied and verified Finder layout for ${image}`)
  } finally {
    if (mounted) {
      mounted = spawnSync(hdiutil, ['detach', mount], { stdio: 'inherit' }).status !== 0
    }
    if (!mounted) rmSync(scratch, { recursive: true, force: true })
  }
}
