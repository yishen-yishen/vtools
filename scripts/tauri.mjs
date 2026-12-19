import { execFileSync, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { delimiter, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import cli from '@tauri-apps/cli'
import { dmgOutputs, styleDmg } from './dmg.mjs'

const local = fileURLToPath(new URL('../.local/', import.meta.url))
const bin = join(local, 'toolchain', 'bin')
const cargo = spawnSync('cargo', ['--version'], { stdio: 'ignore' })

if (cargo.error?.code === 'ENOENT' && existsSync(join(bin, 'cargo'))) {
  process.env.PATH = [bin, process.env.PATH].filter(Boolean).join(delimiter)
  process.env.CARGO_HOME ??= join(local, 'cargo')
}

try {
  const args = process.argv.slice(2)
  const buildsDmg = process.platform === 'darwin' && args[0] === 'build' && !args.includes('--no-bundle')
  const explicitSigning = process.env.APPLE_SIGNING_IDENTITY || process.env.APPLE_CERTIFICATE
  if (buildsDmg && !explicitSigning && !process.env.CI && !args.includes('--ci')) {
    const identities = execFileSync('/usr/bin/security', ['find-identity', '-v', '-p', 'codesigning'], { encoding: 'utf8' })
    const development = [...identities.matchAll(/^\s*\d+\) ([A-Fa-f0-9]{40}) "Apple Development: [^"]+"/gm)]
    if (!development.length) {
      throw new Error('未找到 Apple Development 证书。请在 Xcode → Settings → Apple Accounts → Manage Certificates 中创建。')
    }
    if (development.length > 1) {
      throw new Error('找到多个 Apple Development 证书，请通过 APPLE_SIGNING_IDENTITY 指定证书 SHA-1。')
    }
    process.env.APPLE_SIGNING_IDENTITY = development[0][1]
  }
  const previous = buildsDmg && !explicitSigning ? dmgOutputs(args) : null
  // The layout template works in CI and avoids requiring Finder automation.
  if (previous) process.env.CI = 'true'
  await cli.run(args, 'pnpm exec tauri')
  if (previous) {
    for (const [image, fingerprint] of dmgOutputs(args)) {
      if (previous.get(image) !== fingerprint) styleDmg(image)
    }
  }
} catch (error) {
  console.error(error.message)
  process.exitCode = 1
}
