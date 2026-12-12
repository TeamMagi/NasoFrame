import { describe, expect, it } from 'vitest';
import tr from './locales/tr.json';
import en from './locales/en.json';
import { i18n, initI18n } from './index';

function keyTree(value: unknown, prefix = ''): string[] {
  if (typeof value !== 'object' || value === null) return [`${prefix}:${typeof value}`];
  return Object.entries(value).flatMap(([key, child]: [string, unknown]) => keyTree(child, prefix ? `${prefix}.${key}` : key)).sort();
}

describe('Dil kaynakları', () => {
  it('Türkçe ve İngilizce anahtar ağaçları birebir aynıdır', () => {
    expect(keyTree(tr)).toEqual(keyTree(en));
  });

  it('dil değişince metin değişir', async () => {
    await initI18n();
    await i18n.changeLanguage('tr');
    expect(i18n.t('pages.upload.title')).toBe('Yükleme');
    await i18n.changeLanguage('en');
    expect(i18n.t('pages.upload.title')).toBe('Upload');
    await i18n.changeLanguage('tr');
  });
});
