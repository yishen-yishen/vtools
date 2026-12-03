export const sourceLanguages = [
  ['ZH', '中文'], ['EN', '英语'], ['JA', '日语'], ['KO', '韩语'],
  ['FR', '法语'], ['DE', '德语'], ['ES', '西班牙语'],
  ['IT', '意大利语'], ['PT', '葡萄牙语'], ['RU', '俄语'],
] as const

export const targetLanguages = [
  ['ZH-HANS', '简体中文'], ['ZH-HANT', '繁体中文'], ['EN-US', '英语（美国）'],
  ['EN-GB', '英语（英国）'], ['JA', '日语'], ['KO', '韩语'],
  ['FR', '法语'], ['DE', '德语'], ['ES', '西班牙语'],
  ['IT', '意大利语'], ['PT-BR', '葡萄牙语（巴西）'], ['PT-PT', '葡萄牙语（葡萄牙）'], ['RU', '俄语'],
] as const

export function languageLabel(code: string): string {
  return sourceLanguages.find(([value]) => value === code)?.[1] ?? code
}

export function targetForSource(code: string): string {
  return ({ ZH: 'ZH-HANS', EN: 'EN-US', PT: 'PT-BR' } as Record<string, string>)[code] ?? code
}
