import type { OcrLine } from '../services/ipc'

export function textForTarget(lines: OcrLine[], target: string) {
  const key = (code: string) => target.startsWith('ZH-') ? code.toUpperCase() : code.split('-')[0].toUpperCase()
  return lines.filter(line => !line.language || key(line.language) !== key(target))
    .map(line => line.text).join('\n')
}
