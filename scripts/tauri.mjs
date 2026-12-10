import { spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { delimiter, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import cli from '@tauri-apps/cli'

const local = fileURLToPath(new URL('../.local/', import.meta.url))
const bin = join(local, 'toolchain', 'bin')
const cargo = spawnSync('cargo', ['--version'], { stdio: 'ignore' })

if (cargo.error?.code === 'ENOENT' && existsSync(join(bin, 'cargo'))) {
  process.env.PATH = [bin, process.env.PATH].filter(Boolean).join(delimiter)
  process.env.CARGO_HOME ??= join(local, 'cargo')
}

try {
  await cli.run(process.argv.slice(2), 'pnpm exec tauri')
} catch (error) {
  cli.logError(error.message)
  process.exitCode = 1
}
