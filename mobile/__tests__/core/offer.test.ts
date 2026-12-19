/** @jest-environment node */
import { OfferError, parseOffer } from '../../src/core/offer';
import { base64Url, offer, offerText } from './helpers';

describe('telefon QR teklifi', () => {
  test('nopad base64url teklifini atob olmadan çözer', () => {
    const value = offer();
    const atob = Object.getOwnPropertyDescriptor(globalThis, 'atob');
    Object.defineProperty(globalThis, 'atob', { configurable: true, value: undefined });
    try {
      expect(parseOffer(offerText(value))).toEqual(value);
      expect(offerText(value).split('?d=')[1]).not.toContain('=');
    } finally {
      if (atob) { Object.defineProperty(globalThis, 'atob', atob); }
      else { Reflect.deleteProperty(globalThis, 'atob'); }
    }
  });

  test.each(['', 'https://pair?d=e30', 'nasoframe://pair?d=@@', 'nasoframe://pair?d=e30=', 'nasoframe://pair?d=a', 'nasoframe://pair?d=e31', 'nasoframe://pair?d=__4', offerText([]), offerText(null)])('bozuk veriyi reddeder: %s', text => {
    expect(() => parseOffer(text)).toThrow(OfferError);
  });

  test('geçersiz JSON ve UTF-8 reddedilir', () => {
    for (const bytes of [[0x7b], [0xc0, 0xaf]]) {
      expect(() => parseOffer('nasoframe://pair?d=' + base64Url(bytes))).toThrow(OfferError);
    }
  });

  test('UTF-8 alanları veri kaybı olmadan çözer', () => {
    expect(parseOffer(offerText({ ...offer(), note: 'Klinik çekim — Türkçe' }))).toEqual(offer());
  });

  test.each([{ v: 2, kind: 'seat' }, { v: 2 }, { v: 1, kind: 'phone' }])('telefon dışı sürümü reddeder', changes => {
    expect(() => parseOffer(offerText({ ...offer(), ...changes }))).toThrow(expect.objectContaining({ key: 'offer.version' }));
  });

  test.each([0, Math.floor(Date.now() / 1000) - 1, Math.floor(Date.now() / 1000)])('süresi geçmiş QR reddedilir', exp => {
    expect(() => parseOffer(offerText(offer({ exp })))).toThrow(OfferError);
  });

  test('süre dolumunun Türkçe mesaj anahtarı vardır', () => {
    expect(() => parseOffer(offerText(offer({ exp: Math.floor(Date.now() / 1000) - 1 })))).toThrow(expect.objectContaining({ key: 'offer.expired' }));
  });

  test('5 dakikalık kodu ve saat farkını kabul eder, 1 saatten uzak son tarihi reddeder', () => {
    const now = jest.spyOn(Date, 'now').mockReturnValue(1_800_000_000_000);
    try {
      for (const seconds of [300, 3600]) {
        const value = offer({ exp: 1_800_000_000 + seconds });
        expect(parseOffer(offerText(value))).toEqual(value);
      }
      for (const exp of [1_800_003_601, Number.MAX_SAFE_INTEGER]) {
        expect(() => parseOffer(offerText(offer({ exp })))).toThrow(expect.objectContaining({ key: 'offer.invalid' }));
      }
    } finally { now.mockRestore(); }
  });

  test.each([
    { addrs: [] }, { addrs: ['example.com'] }, { addrs: ['192.168.1.2/evil'] }, { addrs: ['8.8.8.8'] },
    { addrs: ['0.0.0.0'] }, { addrs: ['192.168.01.2'] }, { addrs: ['999.168.1.2'] },
    { addrs: ['fe80:::1'] }, { addrs: ['2001:db8::1'] }, { addrs: ['::ffff:8.8.8.8'] },
    { port: 0 }, { port: 65536 }, { port: 1.5 }, { port: '47821' }, { spki: 'A'.repeat(44) },
    { spki: 'A'.repeat(42) + 'B=' }, { code: 'xyz' }, { id: '12' }, { exp: '123' }, { exp: 1.5 },
  ])('alan doğrulaması: %j', changes => {
    expect(() => parseOffer(offerText({ ...offer(), ...changes }))).toThrow(OfferError);
  });

  test.each(['::1', 'fc00::123', 'fd12:3456:7890::1', 'fe80::123', '127.0.0.1', '172.31.255.1', '169.254.1.2', '::ffff:192.168.1.2'])('yerel IP adresi: %s', address => {
    expect(parseOffer(offerText(offer({ addrs: [address] }))).addrs).toEqual([address]);
  });
});
